//! Background silent **Instrument Detection** monitor and 3-second calibration
//! worker built on the shared [`DryDiHub`].

use crate::audio_io::{DryDiEvent, DryDiHub};
use crate::instrument_detection::{
    CALIBRATION_SAMPLES, DETECTION_SAMPLE_RATE, DetectedInstrument, DetectionState,
    DetectorStateMachine, EVAL_WINDOW_SAMPLES, InstrumentProfiles, NoiseFeatures,
    classify_features, evaluate_quiet_gate, extract_noise_features,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectorEvent {
    StateChanged(DetectionState),
    CommitSwitch(DetectedInstrument),
}

#[derive(Clone, Debug)]
pub enum CalibrationEvent {
    Progress {
        progress: f32,
        peak_dbfs: f64,
        warning: Option<String>,
    },
    Finished(Result<NoiseFeatures, String>),
}

#[derive(Clone)]
pub struct CalibrationHandle {
    cancel: Arc<AtomicBool>,
}

impl CalibrationHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct MonitorShared {
    enabled: bool,
    profiles: InstrumentProfiles,
    machine: DetectorStateMachine,
    monitor_running: bool,
    monitor_stop: Option<Arc<AtomicBool>>,
    emit: Option<Arc<dyn Fn(DetectorEvent) + Send + Sync>>,
}

#[derive(Clone)]
pub struct InstrumentDetector {
    dry_hub: DryDiHub,
    shared: Arc<Mutex<MonitorShared>>,
}

impl InstrumentDetector {
    pub fn new(
        dry_hub: DryDiHub,
        enabled: bool,
        profiles: InstrumentProfiles,
        emit: impl Fn(DetectorEvent) + Send + Sync + 'static,
    ) -> Self {
        let calibrated = profiles.is_calibrated();
        let detector = Self {
            dry_hub,
            shared: Arc::new(Mutex::new(MonitorShared {
                enabled,
                profiles,
                machine: DetectorStateMachine::new(enabled, calibrated),
                monitor_running: false,
                monitor_stop: None,
                emit: Some(Arc::new(emit)),
            })),
        };
        detector.sync_monitor_lifecycle();
        detector
    }

    pub fn current_state(&self) -> DetectionState {
        self.shared.lock().unwrap().machine.state()
    }

    pub fn set_enabled(&self, enabled: bool) {
        let (changed, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            let changed = g.machine.set_enabled(enabled);
            g.enabled = enabled;
            (changed, g.machine.state(), g.emit.clone())
        };
        self.sync_monitor_lifecycle();
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::StateChanged(state));
        }
    }

    pub fn set_profiles(&self, profiles: InstrumentProfiles) {
        let calibrated = profiles.is_calibrated();
        let (changed, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            g.profiles = profiles;
            let changed = g.machine.set_calibrated(calibrated);
            (changed, g.machine.state(), g.emit.clone())
        };
        self.sync_monitor_lifecycle();
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::StateChanged(state));
        }
    }

    pub fn set_session_busy(&self, busy: bool) {
        let (tr, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            let tr = g.machine.set_session_busy(busy);
            (tr, g.machine.state(), g.emit.clone())
        };
        Self::dispatch_transition(emit, tr, state);
    }

    pub fn notify_manual_override(&self) {
        let (changed, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            let changed = g.machine.on_manual_override();
            (changed, g.machine.state(), g.emit.clone())
        };
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::StateChanged(state));
        }
    }

    pub fn resume_auto(&self) {
        let (tr, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            let tr = g.machine.resume_auto();
            (tr, g.machine.state(), g.emit.clone())
        };
        Self::dispatch_transition(emit, tr, state);
    }

    pub fn confirm_pending_switch(&self) {
        let (tr, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            let tr = g.machine.confirm_pending_switch();
            (tr, g.machine.state(), g.emit.clone())
        };
        Self::dispatch_transition(emit, tr, state);
    }

    pub fn set_alsa_mismatch(&self, mismatch: Option<String>) {
        let (changed, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            let changed = g.machine.set_alsa_mismatch(mismatch);
            (changed, g.machine.state(), g.emit.clone())
        };
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::StateChanged(state));
        }
    }

    pub fn seed_effective_instrument(&self, inst: Option<DetectedInstrument>) {
        let (changed, state, emit) = {
            let mut g = self.shared.lock().unwrap();
            let changed = g.machine.seed_effective_instrument(inst);
            (changed, g.machine.state(), g.emit.clone())
        };
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::StateChanged(state));
        }
    }

    #[cfg(test)]
    pub fn stop(&self) {
        let stop_flag = {
            let mut g = self.shared.lock().unwrap();
            g.monitor_running = false;
            g.monitor_stop.take()
        };
        if let Some(f) = stop_flag {
            f.store(true, Ordering::Release);
        }
    }

    /// Capture 3.0 seconds of silent dry-DI audio via the shared [`DryDiHub`],
    /// reporting progress and peak levels, and return extracted [`NoiseFeatures`]
    /// if the take passes the quiet gate.
    pub fn start_calibration_take(
        &self,
        on_event: impl Fn(CalibrationEvent) + Send + 'static,
    ) -> CalibrationHandle {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = cancel.clone();
        let dry_hub = self.dry_hub.clone();

        thread::spawn(move || {
            let sub = dry_hub.subscribe_persistent();
            let mut captured = Vec::<f32>::with_capacity(CALIBRATION_SAMPLES);
            let mut last_report_len = 0usize;
            let report_step = (DETECTION_SAMPLE_RATE * 0.1) as usize; // ~100 ms
            let mut had_noise_warning = false;

            while !cancel_worker.load(Ordering::Acquire) && captured.len() < CALIBRATION_SAMPLES {
                match sub.recv_timeout(Duration::from_millis(50)) {
                    Ok(DryDiEvent::Frames(samples)) => {
                        let rem = CALIBRATION_SAMPLES.saturating_sub(captured.len());
                        let take = rem.min(samples.len());
                        captured.extend_from_slice(&samples[..take]);

                        if captured.len() - last_report_len >= report_step
                            || captured.len() >= CALIBRATION_SAMPLES
                        {
                            last_report_len = captured.len();
                            let win_start = captured.len().saturating_sub(report_step);
                            let gate = evaluate_quiet_gate(&captured[win_start..]);
                            let warning = if gate.clipping {
                                had_noise_warning = true;
                                Some("Input clipping — lower gain or stay quiet.".to_string())
                            } else if !gate.is_quiet {
                                had_noise_warning = true;
                                Some("Sound detected — stay quiet and still.".to_string())
                            } else {
                                None
                            };
                            let progress = (captured.len() as f32 / CALIBRATION_SAMPLES as f32)
                                .clamp(0.0, 1.0);
                            on_event(CalibrationEvent::Progress {
                                progress,
                                peak_dbfs: gate.peak_dbfs,
                                warning,
                            });
                        }
                    }
                    Ok(DryDiEvent::Unavailable(reason)) | Ok(DryDiEvent::PortLost(reason)) => {
                        drop(sub);
                        on_event(CalibrationEvent::Finished(Err(format!(
                            "DI input unavailable: {reason}"
                        ))));
                        return;
                    }
                    Ok(DryDiEvent::Eof) => {
                        drop(sub);
                        on_event(CalibrationEvent::Finished(Err(
                            "DI stream ended before 3 s capture completed.".to_string(),
                        )));
                        return;
                    }
                    Ok(DryDiEvent::Reconnected) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(sub);

            if cancel_worker.load(Ordering::Acquire) {
                on_event(CalibrationEvent::Finished(Err(
                    "Calibration cancelled.".to_string()
                )));
                return;
            }
            if captured.len() < CALIBRATION_SAMPLES {
                on_event(CalibrationEvent::Finished(Err(
                    "DI stream ended before 3 s capture completed.".to_string(),
                )));
                return;
            }

            let full_gate = evaluate_quiet_gate(&captured);
            if !full_gate.is_quiet || had_noise_warning {
                on_event(CalibrationEvent::Finished(Err(format!(
                    "Take too noisy (peak {:.1} dBFS). Stay completely quiet and retry.",
                    full_gate.peak_dbfs
                ))));
                return;
            }

            match extract_noise_features(&captured, DETECTION_SAMPLE_RATE) {
                Some(features) => on_event(CalibrationEvent::Finished(Ok(features))),
                None => on_event(CalibrationEvent::Finished(Err(
                    "Could not extract features from captured audio.".to_string(),
                ))),
            }
        });

        CalibrationHandle { cancel }
    }

    fn dispatch_transition(
        emit: Option<Arc<dyn Fn(DetectorEvent) + Send + Sync>>,
        tr: crate::instrument_detection::StateTransition,
        state: DetectionState,
    ) {
        if let Some(cb) = emit {
            if tr.state_changed {
                cb(DetectorEvent::StateChanged(state));
            }
            if let Some(inst) = tr.commit_switch {
                cb(DetectorEvent::CommitSwitch(inst));
            }
        }
    }

    fn sync_monitor_lifecycle(&self) {
        let stop_old = {
            let mut g = self.shared.lock().unwrap();
            let should_run = g.enabled && g.profiles.is_calibrated();
            if should_run && !g.monitor_running {
                let stop_flag = Arc::new(AtomicBool::new(false));
                g.monitor_running = true;
                g.monitor_stop = Some(stop_flag.clone());
                drop(g);
                self.spawn_monitor(stop_flag);
                return;
            } else if !should_run && g.monitor_running {
                g.monitor_running = false;
                let _ = g.machine.set_unavailable(None);
                g.monitor_stop.take()
            } else {
                None
            }
        };
        if let Some(flag) = stop_old {
            flag.store(true, Ordering::Release);
        }
    }

    fn spawn_monitor(&self, stop_flag: Arc<AtomicBool>) {
        let dry_hub = self.dry_hub.clone();
        let shared = self.shared.clone();

        thread::spawn(move || {
            let sub = dry_hub.subscribe_persistent();
            let mut buf = Vec::<f32>::with_capacity(EVAL_WINDOW_SAMPLES * 2);

            while !stop_flag.load(Ordering::Acquire) {
                match sub.recv_timeout(Duration::from_millis(50)) {
                    Ok(DryDiEvent::Frames(samples)) => {
                        buf.extend_from_slice(&samples);
                        while buf.len() >= EVAL_WINDOW_SAMPLES && !stop_flag.load(Ordering::Acquire)
                        {
                            let window: Vec<f32> = buf.drain(..EVAL_WINDOW_SAMPLES).collect();
                            let gate = evaluate_quiet_gate(&window);
                            let (tr, state, emit) = if !gate.is_quiet {
                                let mut g = shared.lock().unwrap();
                                let _ = g.machine.set_unavailable(None);
                                let tr = g.machine.on_playing_window();
                                (tr, g.machine.state(), g.emit.clone())
                            } else {
                                let features =
                                    extract_noise_features(&window, DETECTION_SAMPLE_RATE);
                                let mut g = shared.lock().unwrap();
                                let _ = g.machine.set_unavailable(None);
                                let cls = features
                                    .as_ref()
                                    .and_then(|f| classify_features(f, &g.profiles).class);
                                let tr = g.machine.on_quiet_classification(cls);
                                (tr, g.machine.state(), g.emit.clone())
                            };
                            Self::dispatch_transition(emit, tr, state);
                        }
                    }
                    Ok(DryDiEvent::Unavailable(reason)) | Ok(DryDiEvent::PortLost(reason)) => {
                        buf.clear();
                        let (changed, state, emit) = {
                            let mut g = shared.lock().unwrap();
                            let changed = g.machine.set_unavailable(Some(reason));
                            (changed, g.machine.state(), g.emit.clone())
                        };
                        if changed && let Some(cb) = emit {
                            cb(DetectorEvent::StateChanged(state));
                        }
                    }
                    Ok(DryDiEvent::Eof) => {
                        buf.clear();
                        let (changed, state, emit) = {
                            let mut g = shared.lock().unwrap();
                            let changed = g
                                .machine
                                .set_unavailable(Some("DI stream ended".to_string()));
                            (changed, g.machine.state(), g.emit.clone())
                        };
                        if changed && let Some(cb) = emit {
                            cb(DetectorEvent::StateChanged(state));
                        }
                    }
                    Ok(DryDiEvent::Reconnected) => {
                        buf.clear();
                        let (changed, state, emit) = {
                            let mut g = shared.lock().unwrap();
                            let changed = g.machine.set_unavailable(None);
                            (changed, g.machine.state(), g.emit.clone())
                        };
                        if changed && let Some(cb) = emit {
                            cb(DetectorEvent::StateChanged(state));
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }

            drop(sub);
            let mut g = shared.lock().unwrap();
            if let Some(ref f) = g.monitor_stop
                && Arc::ptr_eq(f, &stop_flag)
            {
                g.monitor_running = false;
                g.monitor_stop = None;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::{BiasPortStatus, FakeAudioIo};
    use crate::instrument_detection::{ProfileClass, ProfileTake};
    use crate::util::wait_until;
    use std::f64::consts::PI;
    use std::sync::mpsc;

    fn db_to_amp(db: f64) -> f64 {
        10.0f64.powf(db / 20.0)
    }

    fn synth_lcg_noise(len: usize, seed: u64, amp: f64) -> Vec<f32> {
        let mut s = seed;
        (0..len)
            .map(|_| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let u = ((s >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0;
                (u * amp) as f32
            })
            .collect()
    }

    fn add_sine(buf: &mut [f32], freq_hz: f64, amp: f64) {
        for (i, sample) in buf.iter_mut().enumerate() {
            let t = i as f64 / DETECTION_SAMPLE_RATE;
            *sample += (amp * (2.0 * PI * freq_hz * t).sin()) as f32;
        }
    }

    fn synth_unplugged(len: usize, seed: u64) -> Vec<f32> {
        synth_lcg_noise(len, seed, db_to_amp(-105.0))
    }

    fn synth_guitar(len: usize, seed: u64) -> Vec<f32> {
        let mut v = synth_lcg_noise(len, seed, db_to_amp(-90.0));
        add_sine(&mut v, 50.0, db_to_amp(-72.0));
        add_sine(&mut v, 150.0, db_to_amp(-82.0));
        add_sine(&mut v, 4_500.0, db_to_amp(-83.0));
        v
    }

    fn synth_bass(len: usize, seed: u64) -> Vec<f32> {
        let mut v = synth_lcg_noise(len, seed, db_to_amp(-80.0));
        add_sine(&mut v, 9_000.0, db_to_amp(-76.0));
        v
    }

    fn calibrated_profiles() -> InstrumentProfiles {
        let mut p = InstrumentProfiles::default();
        for (class, pcm) in [
            (
                ProfileClass::Unplugged,
                synth_unplugged(EVAL_WINDOW_SAMPLES, 1),
            ),
            (ProfileClass::Guitar, synth_guitar(EVAL_WINDOW_SAMPLES, 2)),
            (ProfileClass::Bass, synth_bass(EVAL_WINDOW_SAMPLES, 3)),
        ] {
            let f = extract_noise_features(&pcm, DETECTION_SAMPLE_RATE).unwrap();
            p.add_take(
                class,
                ProfileTake {
                    features: f,
                    alsa_state: None,
                    label: None,
                },
            );
        }
        p
    }

    #[test]
    fn detector_opens_no_stream_when_disabled_or_uncalibrated() {
        let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
        let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
        let hub = DryDiHub::with_poll_interval(fake.clone(), 768, port, Duration::from_millis(20));
        let (tx, _rx) = mpsc::channel();

        let det = InstrumentDetector::new(hub, false, InstrumentProfiles::default(), move |ev| {
            let _ = tx.send(ev);
        });
        assert_eq!(det.current_state(), DetectionState::Off);
        assert_eq!(fake.open_capture_count(), 0);

        det.set_enabled(true);
        assert_eq!(det.current_state(), DetectionState::Uncalibrated);
        assert_eq!(fake.open_capture_count(), 0);
        det.stop();
    }

    #[test]
    fn detector_shares_dry_hub_with_tuner_and_commits_debounced_switch() {
        let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
        let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
        let hub = DryDiHub::with_poll_interval(fake.clone(), 768, port, Duration::from_millis(20));
        let (tx, rx) = mpsc::channel();

        let det = InstrumentDetector::new(hub.clone(), true, calibrated_profiles(), move |ev| {
            let _ = tx.send(ev);
        });
        let tuner_sub = hub.subscribe().expect("tuner shares dry hub");
        // Single underlying DI stream shared between detector and tuner.
        assert!(
            wait_until(Duration::from_secs(2), || {
                hub.subscriber_count() == 2 && fake.open_capture_count() == 1
            }),
            "timed out waiting for detector and tuner to share one DI stream"
        );
        assert_eq!(fake.open_capture_count(), 1);
        assert_eq!(hub.subscriber_count(), 2);

        det.seed_effective_instrument(Some(DetectedInstrument::Bass));
        // Push 2 seconds of passive guitar silent noise floor in chunks.
        let gtr = synth_guitar(EVAL_WINDOW_SAMPLES * 2, 77);
        for chunk in gtr.chunks(4_096) {
            fake.push_frames(chunk.to_vec());
        }

        let mut committed = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(DetectorEvent::CommitSwitch(inst)) => {
                    committed = Some(inst);
                    break;
                }
                Ok(_) => {}
                Err(_) => {}
            }
        }
        assert_eq!(committed, Some(DetectedInstrument::Guitar));

        drop(tuner_sub);
        det.stop();
        assert!(
            wait_until(Duration::from_secs(2), || hub.subscriber_count() == 0),
            "timed out waiting for dry DI hub subscribers to drain after stop"
        );
        assert_eq!(hub.subscriber_count(), 0);
    }

    #[test]
    fn calibration_take_rejects_noisy_audio_and_accepts_quiet_floor() {
        let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
        let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
        let hub = DryDiHub::with_poll_interval(fake.clone(), 768, port, Duration::from_millis(20));
        let det =
            InstrumentDetector::new(hub.clone(), false, InstrumentProfiles::default(), |_| {});

        // Noisy take should fail quiet gate.
        let (tx_bad, rx_bad) = mpsc::channel();
        let _h_bad = det.start_calibration_take(move |ev| {
            let _ = tx_bad.send(ev);
        });
        assert!(
            wait_until(Duration::from_secs(2), || {
                hub.subscriber_count() == 1 && fake.open_capture_count() == 1
            }),
            "timed out waiting for noisy calibration take to subscribe to dry DI hub"
        );
        assert_eq!(hub.subscriber_count(), 1);
        assert_eq!(fake.open_capture_count(), 1);
        let mut loud = synth_guitar(CALIBRATION_SAMPLES, 9);
        add_sine(&mut loud, 440.0, 0.25);
        for chunk in loud.chunks(8_192) {
            fake.push_frames(chunk.to_vec());
        }
        let mut bad_res = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Ok(CalibrationEvent::Finished(res)) =
                rx_bad.recv_timeout(Duration::from_millis(100))
            {
                bad_res = Some(res);
                break;
            }
        }
        assert!(bad_res.expect("bad result").is_err());

        // Quiet take should succeed and return features.
        let (tx_ok, rx_ok) = mpsc::channel();
        let _h_ok = det.start_calibration_take(move |ev| {
            let _ = tx_ok.send(ev);
        });
        assert!(
            wait_until(Duration::from_secs(2), || {
                hub.subscriber_count() == 1 && fake.open_capture_count() == 2
            }),
            "timed out waiting for quiet calibration take to subscribe to dry DI hub"
        );
        assert_eq!(hub.subscriber_count(), 1);
        assert_eq!(fake.open_capture_count(), 2);
        let quiet = synth_bass(CALIBRATION_SAMPLES, 11);
        for chunk in quiet.chunks(8_192) {
            fake.push_frames(chunk.to_vec());
        }
        let mut ok_res = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Ok(CalibrationEvent::Finished(res)) =
                rx_ok.recv_timeout(Duration::from_millis(100))
            {
                ok_res = Some(res);
                break;
            }
        }
        assert!(ok_res.expect("ok result").is_ok());
    }
}
