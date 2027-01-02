//! Coordinator for silent **Instrument Detection**, machine-local **Instrument Profile**
//! persistence, 3-second calibration capture, Focusrite Scarlett `INST`/`AIR` hotplug &
//! ALSA mismatch reconciliation, and opposing-**Instrument** manual override classification.
//!
//! Backed by the existing [`DryDiHub`] and [`FocusriteControl`] seams. Emits one
//! authoritative [`InstrumentDetectionSnapshot`] and [`DetectorEvent::CommitSwitch`] stream.

use crate::audio_io::{DryDiEvent, DryDiHub};
use crate::focusrite_control::{
    FocusriteControl, FocusriteSnapshot, FocusriteWorker, check_alsa_mismatch,
    resolve_focusrite_channel,
};
use crate::instrument_detection::{
    CALIBRATION_SAMPLES, DETECTION_SAMPLE_RATE, DetectedInstrument, DetectionState,
    DetectorStateMachine, EVAL_WINDOW_SAMPLES, FocusriteAlsaState, InstrumentProfiles,
    ProfileClass, ProfileTake, StateTransition, classify_features, evaluate_quiet_gate,
    extract_noise_features, load_profiles, save_profiles,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstrumentDetectionSnapshot {
    pub enabled: bool,
    pub focusrite_auto_inst_air: bool,
    pub is_calibrated: bool,
    pub take_counts: [usize; 3],
    pub state: DetectionState,
    pub focusrite_state: Option<FocusriteAlsaState>,
    pub focusrite_error: Option<String>,
}

impl InstrumentDetectionSnapshot {
    pub const fn effective_instrument(&self) -> Option<DetectedInstrument> {
        self.state.effective_instrument()
    }

    pub const fn take_count(&self, class: ProfileClass) -> usize {
        match class {
            ProfileClass::Unplugged => self.take_counts[0],
            ProfileClass::Guitar => self.take_counts[1],
            ProfileClass::Bass => self.take_counts[2],
        }
    }

    pub const fn has_takes(&self, class: ProfileClass) -> bool {
        self.take_count(class) > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectorEvent {
    SnapshotChanged(InstrumentDetectionSnapshot),
    CommitSwitch(DetectedInstrument),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalibrationSuccess {
    pub take_count: usize,
    pub auto_enabled: bool,
    /// Non-fatal persistence error warning (e.g., disk write failure) that callers
    /// must preserve until the next calibration attempt or explicit clear.
    pub warning: Option<String>,
}

#[derive(Clone, Debug)]
pub enum CalibrationEvent {
    Progress {
        progress: f32,
        peak_dbfs: f64,
        warning: Option<String>,
    },
    Finished {
        class: ProfileClass,
        result: Result<CalibrationSuccess, String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserOverrideKind {
    PresetSwitch { instrument: String },
    AudioMix { mix_mode: String },
    Retuning { instrument: String },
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

/// RAII re-entrancy guard held while applying an automatic detected-instrument switch,
/// ensuring coordinator-triggered Preset, Audio Mix, and Re-Tuning updates never pause
/// automatic switching as if they were manual user overrides.
pub struct ApplySwitchGuard {
    shared: Arc<Mutex<MonitorShared>>,
}

impl Drop for ApplySwitchGuard {
    fn drop(&mut self) {
        self.shared.lock().unwrap().applying_switch = false;
    }
}

struct MonitorShared {
    enabled: bool,
    focusrite_auto_inst_air: bool,
    di_port: String,
    profiles_path: PathBuf,
    profiles: InstrumentProfiles,
    machine: DetectorStateMachine,
    focusrite_state: Option<FocusriteAlsaState>,
    focusrite_error: Option<String>,
    applying_switch: bool,
    monitor_running: bool,
    monitor_stop: Option<Arc<AtomicBool>>,
    emit: Option<Arc<dyn Fn(DetectorEvent) + Send + Sync>>,
}

impl MonitorShared {
    fn snapshot_locked(&self) -> InstrumentDetectionSnapshot {
        InstrumentDetectionSnapshot {
            enabled: self.enabled,
            focusrite_auto_inst_air: self.focusrite_auto_inst_air,
            is_calibrated: self.profiles.is_calibrated(),
            take_counts: [
                self.profiles.take_count(ProfileClass::Unplugged),
                self.profiles.take_count(ProfileClass::Guitar),
                self.profiles.take_count(ProfileClass::Bass),
            ],
            state: self.machine.state(),
            focusrite_state: self.focusrite_state.clone(),
            focusrite_error: self.focusrite_error.clone(),
        }
    }

    fn sync_alsa_mismatch_locked(&mut self) -> bool {
        let mismatch = check_alsa_mismatch(
            self.profiles.expected_alsa_state().as_ref(),
            self.focusrite_state.as_ref(),
        );
        self.machine.set_alsa_mismatch(mismatch)
    }

    fn active_channel_locked(&self) -> u8 {
        resolve_focusrite_channel(&self.di_port)
    }
}

#[derive(Clone)]
pub struct InstrumentDetector {
    dry_hub: DryDiHub,
    focusrite_worker: FocusriteWorker,
    shared: Arc<Mutex<MonitorShared>>,
}

impl InstrumentDetector {
    pub fn new(
        dry_hub: DryDiHub,
        focusrite: Arc<dyn FocusriteControl>,
        profiles_path: PathBuf,
        enabled: bool,
        focusrite_auto_inst_air: bool,
        initial_di_port: String,
        emit: impl Fn(DetectorEvent) + Send + Sync + 'static,
    ) -> Self {
        let profiles = load_profiles(&profiles_path);
        let calibrated = profiles.is_calibrated();
        let shared = Arc::new(Mutex::new(MonitorShared {
            enabled,
            focusrite_auto_inst_air,
            di_port: initial_di_port,
            profiles_path,
            profiles,
            machine: DetectorStateMachine::new(enabled, calibrated),
            focusrite_state: None,
            focusrite_error: None,
            applying_switch: false,
            monitor_running: false,
            monitor_stop: None,
            emit: Some(Arc::new(emit)),
        }));

        let shared_fr = shared.clone();
        let focusrite_worker = FocusriteWorker::with_adapter(focusrite, move |snap| {
            Self::apply_focusrite_snapshot(&shared_fr, snap);
        });

        let detector = Self {
            dry_hub,
            focusrite_worker,
            shared,
        };
        detector.sync_monitor_lifecycle();
        detector
    }

    pub fn snapshot(&self) -> InstrumentDetectionSnapshot {
        self.shared.lock().unwrap().snapshot_locked()
    }

    /// Enable or disable background Instrument Detection.
    /// Returns `false` without enabling when profiles are not yet calibrated so the UI
    /// can open the calibration dialog.
    pub fn set_enabled(&self, enabled: bool) -> bool {
        let (accepted, changed, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            if enabled && !g.profiles.is_calibrated() {
                return false;
            }
            let changed = g.machine.set_enabled(enabled);
            let flag_changed = g.enabled != enabled;
            g.enabled = enabled;
            (
                true,
                changed || flag_changed,
                g.snapshot_locked(),
                g.emit.clone(),
            )
        };
        self.sync_monitor_lifecycle();
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::SnapshotChanged(snap));
        }
        accepted
    }

    pub fn set_focusrite_auto(&self, enabled: bool) {
        let (changed, ch, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            if g.focusrite_auto_inst_air == enabled {
                return;
            }
            g.focusrite_auto_inst_air = enabled;
            (
                true,
                g.active_channel_locked(),
                g.snapshot_locked(),
                g.emit.clone(),
            )
        };
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::SnapshotChanged(snap));
        }
        if enabled {
            self.focusrite_worker.request_enforce(ch);
        }
    }

    pub fn on_di_port_changed(&self, port: String) {
        self.dry_hub.set_override_port(port.clone());
        let (ch, auto_enforce) = {
            let mut g = self.shared.lock().unwrap();
            g.di_port = port;
            (g.active_channel_locked(), g.focusrite_auto_inst_air)
        };
        if auto_enforce {
            self.focusrite_worker.request_enforce(ch);
        } else {
            self.focusrite_worker.request_refresh(ch);
        }
    }

    pub fn on_focusrite_hotplug(&self) {
        let (ch, auto_enforce) = {
            let g = self.shared.lock().unwrap();
            (g.active_channel_locked(), g.focusrite_auto_inst_air)
        };
        if auto_enforce {
            self.focusrite_worker.request_enforce(ch);
        } else {
            self.focusrite_worker.request_refresh(ch);
        }
    }

    pub fn request_focusrite_enforce_if_auto(&self) {
        let (ch, auto_enforce) = {
            let g = self.shared.lock().unwrap();
            (g.active_channel_locked(), g.focusrite_auto_inst_air)
        };
        if auto_enforce {
            self.focusrite_worker.request_enforce(ch);
        }
    }

    pub fn set_session_busy(&self, busy: bool) {
        let (tr, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            let tr = g.machine.set_session_busy(busy);
            (tr, g.snapshot_locked(), g.emit.clone())
        };
        Self::dispatch_transition(emit, tr, snap);
    }

    pub fn enter_apply_switch(&self) -> ApplySwitchGuard {
        self.shared.lock().unwrap().applying_switch = true;
        ApplySwitchGuard {
            shared: self.shared.clone(),
        }
    }

    /// Pause automatic switching if the user manually selects an opposing Instrument via
    /// Preset/Preset Set switch, `No <Instrument>` Audio Mix, or Re-Tuning.
    /// Ignored while [`Self::enter_apply_switch`] is held.
    pub fn notify_user_override_if_opposing(&self, kind: UserOverrideKind) {
        let (changed, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            if g.applying_switch {
                return;
            }
            let Some(eff) = g.machine.state().effective_instrument() else {
                return;
            };
            let opposes = match kind {
                UserOverrideKind::PresetSwitch { ref instrument }
                | UserOverrideKind::Retuning { ref instrument } => {
                    DetectedInstrument::from_str_lossy(instrument)
                        .is_some_and(|chosen| chosen != eff)
                }
                UserOverrideKind::AudioMix { ref mix_mode } => matches!(
                    (eff, mix_mode.as_str()),
                    (DetectedInstrument::Bass, "no_guitar")
                        | (DetectedInstrument::Guitar, "no_bass")
                ),
            };
            if !opposes {
                return;
            }
            let changed = g.machine.on_manual_override();
            (changed, g.snapshot_locked(), g.emit.clone())
        };
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::SnapshotChanged(snap));
        }
    }

    pub fn resume_auto(&self) {
        let (tr, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            let tr = g.machine.resume_auto();
            (tr, g.snapshot_locked(), g.emit.clone())
        };
        Self::dispatch_transition(emit, tr, snap);
    }

    pub fn confirm_pending_switch(&self) {
        let (tr, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            let tr = g.machine.confirm_pending_switch();
            (tr, g.snapshot_locked(), g.emit.clone())
        };
        Self::dispatch_transition(emit, tr, snap);
    }

    /// Seed the detector without starting a background capture in GTK tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn seed_active_for_test(&self, inst: DetectedInstrument) {
        let mut g = self.shared.lock().unwrap();
        g.machine = DetectorStateMachine::new(true, true);
        g.machine.seed_effective_instrument(Some(inst));
    }

    pub fn seed_effective_instrument(&self, inst: Option<DetectedInstrument>) {
        let (changed, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            let changed = g.machine.seed_effective_instrument(inst);
            (changed, g.snapshot_locked(), g.emit.clone())
        };
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::SnapshotChanged(snap));
        }
    }

    /// Clear all saved calibration takes for `class`, persist to disk, update detector
    /// state, and emit a fresh snapshot. Returns an error string if persistence fails.
    pub fn clear_calibration_step(&self, class: ProfileClass) -> Result<(), String> {
        let (save_res, snap, emit) = {
            let mut g = self.shared.lock().unwrap();
            g.profiles.clear_class(class);
            let save_res = save_profiles(&g.profiles_path, &g.profiles).map_err(|e| {
                eprintln!(
                    "failed to save instrument profiles to {}: {e}",
                    g.profiles_path.display()
                );
                format!("Failed to save profile: {e}")
            });
            let calibrated = g.profiles.is_calibrated();
            let _ = g.machine.set_calibrated(calibrated);
            let _ = g.sync_alsa_mismatch_locked();
            (save_res, g.snapshot_locked(), g.emit.clone())
        };
        self.sync_monitor_lifecycle();
        if let Some(cb) = emit {
            cb(DetectorEvent::SnapshotChanged(snap));
        }
        save_res
    }

    /// Capture 3.0 seconds of silent dry-DI audio via [`DryDiHub`], validate the quiet
    /// gate, extract [`NoiseFeatures`], persist the take to the machine-local profile file,
    /// auto-enable detection on first complete calibration, and emit the authoritative snapshot.
    pub fn start_calibration_take(
        &self,
        class: ProfileClass,
        on_event: impl Fn(CalibrationEvent) + Send + 'static,
    ) -> CalibrationHandle {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = cancel.clone();
        let coordinator = self.clone();

        thread::spawn(move || {
            let sub = coordinator.dry_hub.subscribe_persistent();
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
                        on_event(CalibrationEvent::Finished {
                            class,
                            result: Err(format!("DI input unavailable: {reason}")),
                        });
                        return;
                    }
                    Ok(DryDiEvent::Eof) => {
                        drop(sub);
                        on_event(CalibrationEvent::Finished {
                            class,
                            result: Err("DI stream ended before 3 s capture completed.".to_string()),
                        });
                        return;
                    }
                    Ok(DryDiEvent::Reconnected) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(sub);

            if cancel_worker.load(Ordering::Acquire) {
                on_event(CalibrationEvent::Finished {
                    class,
                    result: Err("Calibration cancelled.".to_string()),
                });
                return;
            }
            if captured.len() < CALIBRATION_SAMPLES {
                on_event(CalibrationEvent::Finished {
                    class,
                    result: Err("DI stream ended before 3 s capture completed.".to_string()),
                });
                return;
            }

            let full_gate = evaluate_quiet_gate(&captured);
            if !full_gate.is_quiet || had_noise_warning {
                on_event(CalibrationEvent::Finished {
                    class,
                    result: Err(format!(
                        "Take too noisy (peak {:.1} dBFS). Stay completely quiet and retry.",
                        full_gate.peak_dbfs
                    )),
                });
                return;
            }

            let Some(features) = extract_noise_features(&captured, DETECTION_SAMPLE_RATE) else {
                on_event(CalibrationEvent::Finished {
                    class,
                    result: Err("Could not extract features from captured audio.".to_string()),
                });
                return;
            };

            let (success, snap, emit) = {
                let mut g = coordinator.shared.lock().unwrap();
                let was_calibrated = g.profiles.is_calibrated();
                let alsa_state = g.focusrite_state.clone();
                g.profiles.add_take(
                    class,
                    ProfileTake {
                        features,
                        alsa_state,
                        label: None,
                    },
                );
                let save_warning = match save_profiles(&g.profiles_path, &g.profiles) {
                    Ok(()) => None,
                    Err(e) => {
                        eprintln!(
                            "failed to save instrument profiles to {}: {e}",
                            g.profiles_path.display()
                        );
                        Some(format!("Failed to save profile: {e}"))
                    }
                };
                let is_calibrated = g.profiles.is_calibrated();
                let _ = g.machine.set_calibrated(is_calibrated);
                let mut auto_enabled = false;
                if !was_calibrated && is_calibrated {
                    g.enabled = true;
                    let _ = g.machine.set_enabled(true);
                    auto_enabled = true;
                }
                let _ = g.sync_alsa_mismatch_locked();
                let take_count = g.profiles.take_count(class);
                (
                    CalibrationSuccess {
                        take_count,
                        auto_enabled,
                        warning: save_warning,
                    },
                    g.snapshot_locked(),
                    g.emit.clone(),
                )
            };

            coordinator.sync_monitor_lifecycle();
            if let Some(cb) = emit {
                cb(DetectorEvent::SnapshotChanged(snap));
            }
            on_event(CalibrationEvent::Finished {
                class,
                result: Ok(success),
            });
        });

        CalibrationHandle { cancel }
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

    fn apply_focusrite_snapshot(shared: &Arc<Mutex<MonitorShared>>, snap: FocusriteSnapshot) {
        let (changed, full_snap, emit) = {
            let mut g = shared.lock().unwrap();
            let hw_changed =
                g.focusrite_state != snap.state || g.focusrite_error != snap.last_error;
            g.focusrite_state = snap.state;
            g.focusrite_error = snap.last_error;
            let mismatch_changed = g.sync_alsa_mismatch_locked();
            (
                hw_changed || mismatch_changed,
                g.snapshot_locked(),
                g.emit.clone(),
            )
        };
        if changed && let Some(cb) = emit {
            cb(DetectorEvent::SnapshotChanged(full_snap));
        }
    }

    fn dispatch_transition(
        emit: Option<Arc<dyn Fn(DetectorEvent) + Send + Sync>>,
        tr: StateTransition,
        snap: InstrumentDetectionSnapshot,
    ) {
        if let Some(cb) = emit {
            if tr.state_changed {
                cb(DetectorEvent::SnapshotChanged(snap));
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
                            let (tr, snap, emit) = if !gate.is_quiet {
                                let mut g = shared.lock().unwrap();
                                let _ = g.machine.set_unavailable(None);
                                let tr = g.machine.on_playing_window();
                                (tr, g.snapshot_locked(), g.emit.clone())
                            } else {
                                let features =
                                    extract_noise_features(&window, DETECTION_SAMPLE_RATE);
                                let mut g = shared.lock().unwrap();
                                let _ = g.machine.set_unavailable(None);
                                let cls = features
                                    .as_ref()
                                    .and_then(|f| classify_features(f, &g.profiles).class);
                                let tr = g.machine.on_quiet_classification(cls);
                                (tr, g.snapshot_locked(), g.emit.clone())
                            };
                            Self::dispatch_transition(emit, tr, snap);
                        }
                    }
                    Ok(DryDiEvent::Unavailable(reason)) | Ok(DryDiEvent::PortLost(reason)) => {
                        buf.clear();
                        let (changed, snap, emit) = {
                            let mut g = shared.lock().unwrap();
                            let changed = g.machine.set_unavailable(Some(reason));
                            (changed, g.snapshot_locked(), g.emit.clone())
                        };
                        if changed && let Some(cb) = emit {
                            cb(DetectorEvent::SnapshotChanged(snap));
                        }
                    }
                    Ok(DryDiEvent::Eof) => {
                        buf.clear();
                        let (changed, snap, emit) = {
                            let mut g = shared.lock().unwrap();
                            let changed = g
                                .machine
                                .set_unavailable(Some("DI stream ended".to_string()));
                            (changed, g.snapshot_locked(), g.emit.clone())
                        };
                        if changed && let Some(cb) = emit {
                            cb(DetectorEvent::SnapshotChanged(snap));
                        }
                    }
                    Ok(DryDiEvent::Reconnected) => {
                        buf.clear();
                        let (changed, snap, emit) = {
                            let mut g = shared.lock().unwrap();
                            let changed = g.machine.set_unavailable(None);
                            (changed, g.snapshot_locked(), g.emit.clone())
                        };
                        if changed && let Some(cb) = emit {
                            cb(DetectorEvent::SnapshotChanged(snap));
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
#[path = "instrument_detector_tests.rs"]
mod tests;
