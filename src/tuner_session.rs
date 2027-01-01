use crate::audio_io::{DryDiHub, InstrumentAudio, InstrumentAudioState};
use crate::bias_audio::InstrumentAudioWorker;
use crate::prefs::{remove_custom_tuning_in, upsert_custom_tuning_in};
use crate::retune::{
    CustomTuning, InstrumentTab, PartRetuneCfg, TuningDetector, is_valid_tuning,
    tuning_instrument_class,
};
use crate::tuner::{DEFAULT_A4_HZ, MAX_A4_HZ, MIN_A4_HZ, NotePitch, TunerEngine, TunerUpdate};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug)]
pub struct TunerSessionConfig {
    pub custom_tunings: Vec<CustomTuning>,
    pub tuning_midi: Vec<i32>,
    pub tuning_bass_midi: Vec<i32>,
    pub tuning_guitar_midi: Vec<i32>,
    pub fold_octaves: bool,
    pub a4_hz: f64,
}

impl Default for TunerSessionConfig {
    fn default() -> Self {
        Self {
            custom_tunings: Vec::new(),
            tuning_midi: vec![43, 38, 33, 28],
            tuning_bass_midi: vec![43, 38, 33, 28],
            tuning_guitar_midi: vec![64, 59, 55, 50, 45, 40],
            fold_octaves: false,
            a4_hz: DEFAULT_A4_HZ,
        }
    }
}

/// Deep coordinator owning Tuner pitch tracking, automatic tuning detection,
/// active and per-Instrument (`Bass` / `Guitar`) global Re-Tuning slots,
/// custom tuning CRUD, and the complete BIAS FX 2 auto-mute / route-healer
/// suppression / close & shutdown restore lifecycle.
pub struct TunerSession {
    engine: TunerEngine,
    bias_audio: Arc<dyn InstrumentAudio>,
    inst_audio: InstrumentAudioWorker,
    suppress_unmute: Arc<AtomicBool>,
    emit: Option<Arc<dyn Fn(TunerUpdate) + Send + Sync>>,
    detector: TuningDetector,
    custom_tunings: Vec<CustomTuning>,
    tuning_midi: Vec<i32>,
    tuning_bass_midi: Vec<i32>,
    tuning_guitar_midi: Vec<i32>,
    fold_octaves: bool,
    tuning_tab: Option<InstrumentTab>,
    save_open: bool,
    draft_name: String,
    a4_hz: f64,
    muted_bias: bool,
    open: bool,
    pitch: Option<NotePitch>,
    active: bool,
    level: f32,
    error: Option<String>,
}

impl TunerSession {
    pub fn new(
        config: TunerSessionConfig,
        dry_hub: DryDiHub,
        bias_audio: Arc<dyn InstrumentAudio>,
        inst_audio: InstrumentAudioWorker,
    ) -> Self {
        let a4_hz = config.a4_hz.clamp(MIN_A4_HZ, MAX_A4_HZ);
        Self {
            engine: TunerEngine::with_dry_hub(a4_hz, dry_hub),
            bias_audio,
            inst_audio,
            suppress_unmute: Arc::new(AtomicBool::new(false)),
            emit: None,
            detector: TuningDetector::default(),
            custom_tunings: config.custom_tunings,
            tuning_midi: config.tuning_midi,
            tuning_bass_midi: config.tuning_bass_midi,
            tuning_guitar_midi: config.tuning_guitar_midi,
            fold_octaves: config.fold_octaves,
            tuning_tab: None,
            save_open: false,
            draft_name: String::new(),
            a4_hz,
            muted_bias: false,
            open: false,
            pitch: None,
            active: false,
            level: 0.0,
            error: None,
        }
    }

    pub fn set_emit(&mut self, emit: Arc<dyn Fn(TunerUpdate) + Send + Sync>) {
        self.emit = Some(emit);
    }

    pub fn bias_mute_suppressed_flag(&self) -> Arc<AtomicBool> {
        self.suppress_unmute.clone()
    }

    #[cfg(test)]
    pub fn bias_mute_suppressed(&self) -> bool {
        self.suppress_unmute.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn muted_bias(&self) -> bool {
        self.muted_bias
    }

    pub fn a4_hz(&self) -> f64 {
        self.a4_hz
    }

    pub fn set_a4_hz(&mut self, hz: f64) -> f64 {
        let clamped = hz.round().clamp(MIN_A4_HZ, MAX_A4_HZ);
        self.a4_hz = clamped;
        self.engine.set_a4_hz(clamped);
        clamped
    }

    pub fn pitch(&self) -> Option<NotePitch> {
        self.pitch
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn tuning_midi(&self) -> &[i32] {
        &self.tuning_midi
    }

    pub fn tuning_bass_midi(&self) -> &[i32] {
        &self.tuning_bass_midi
    }

    pub fn tuning_guitar_midi(&self) -> &[i32] {
        &self.tuning_guitar_midi
    }

    pub fn fold_octaves(&self) -> bool {
        self.fold_octaves
    }

    pub fn custom_tunings(&self) -> &[CustomTuning] {
        &self.custom_tunings
    }

    pub fn tuning_tab(&self) -> Option<InstrumentTab> {
        self.tuning_tab
    }

    pub fn set_tuning_tab(&mut self, tab: Option<InstrumentTab>) {
        self.tuning_tab = tab;
    }

    pub fn save_open(&self) -> bool {
        self.save_open
    }

    pub fn set_save_open(&mut self, open: bool) {
        self.save_open = open;
        if !open {
            self.draft_name.clear();
        }
    }

    pub fn draft_name(&self) -> &str {
        &self.draft_name
    }

    pub fn set_draft_name(&mut self, name: String) {
        self.draft_name = name;
    }

    pub fn reset_tuning_ui_transient(&mut self) {
        self.tuning_tab = None;
        self.save_open = false;
        self.draft_name.clear();
    }

    pub fn clear_readout(&mut self) {
        self.pitch = None;
        self.active = false;
        self.level = 0.0;
        self.error = None;
    }

    /// Opens the Tuner: suppresses route-healer unmute, clears readout,
    /// requests a live BIAS audio state refresh (to auto-mute if unmuted),
    /// and starts `TunerEngine` if an event sink has been registered.
    pub fn open(&mut self, override_port: String) {
        self.open = true;
        self.suppress_unmute.store(true, Ordering::Release);
        self.clear_readout();
        self.inst_audio.request_refresh();
        if let Some(emit) = self.emit.clone() {
            self.engine.start(override_port, move |u| emit(u));
        }
    }

    /// Handles a live BIAS FX 2 audio state update. If the Tuner is open and
    /// BIAS is available and currently unmuted, requests mute and remembers to
    /// restore unmute on close or shutdown. Returns `true` if a mute was issued.
    pub fn on_bias_audio_state(&mut self, state: &InstrumentAudioState) -> bool {
        if !self.open {
            return false;
        }
        if let InstrumentAudioState::Available { volume, .. } = state
            && !volume.muted
        {
            self.muted_bias = true;
            self.inst_audio.request_set_mute(true);
            return true;
        }
        false
    }

    /// Closes the Tuner UI: clears transient preset/draft state, stops pitch
    /// capture, lifts route-healer unmute suppression, and asynchronously
    /// restores BIAS FX 2 mute state if this session muted it.
    /// Returns `true` if an unmute request was sent.
    pub fn close(&mut self) -> bool {
        self.open = false;
        self.reset_tuning_ui_transient();
        self.detector.reset_pending();
        self.clear_readout();
        self.engine.stop();
        self.restore_bias_mute_async()
    }

    /// Stops Tuner capture and asynchronously restores BIAS FX 2 mute state
    /// (e.g. during a Song switch). Returns `true` if an unmute was requested.
    pub fn stop_and_restore_bias_mute(&mut self) -> bool {
        self.open = false;
        self.engine.stop();
        self.clear_readout();
        self.restore_bias_mute_async()
    }

    fn restore_bias_mute_async(&mut self) -> bool {
        self.suppress_unmute.store(false, Ordering::Release);
        if std::mem::take(&mut self.muted_bias) {
            self.inst_audio.request_set_mute(false);
            true
        } else {
            false
        }
    }

    /// Window-close shutdown path: stops `TunerEngine`, clears route-healer
    /// suppression, and synchronously unmutes BIAS FX 2 through the injected
    /// `InstrumentAudio` adapter if this session muted it.
    pub fn shutdown(&mut self) {
        self.open = false;
        self.engine.stop();
        self.suppress_unmute.store(false, Ordering::Release);
        if std::mem::take(&mut self.muted_bias)
            && let InstrumentAudioState::Available { id, .. } = self.bias_audio.query_bias_audio()
            && let Err(err) = self.bias_audio.set_stream_mute(id, false)
        {
            eprintln!("maple: failed to restore BIAS FX 2 mute on shutdown: {err}");
        }
    }

    /// Feeds a `TunerUpdate` from `TunerEngine` directly into `TuningDetector`
    /// and updates the readout. Returns `true` if detected tuning notes changed.
    pub fn on_tuner_update(&mut self, update: TunerUpdate) -> bool {
        match update {
            TunerUpdate::Reading {
                pitch,
                active,
                level,
            } => {
                let changed = self
                    .detector
                    .observe(pitch.map(|p| (p.midi, p.cents)), active);
                self.pitch = pitch;
                self.active = active;
                self.level = level;
                self.error = None;
                changed
            }
            TunerUpdate::Error(msg) => {
                self.detector.reset_pending();
                self.error = Some(msg);
                self.pitch = None;
                self.active = false;
                self.level = 0.0;
                false
            }
        }
    }

    pub fn infer_detected_tuning(&self) -> Option<Vec<i32>> {
        self.detector.infer_tuning_high_to_low(&self.tuning_midi)
    }

    pub fn captured_detected_low_to_high(&self) -> &[i32] {
        self.detector.captured_low_to_high()
    }

    pub fn clear_detected_tuning(&mut self) {
        self.detector.clear();
    }

    pub fn seed_detected_tuning(&mut self, midi_low_to_high: &[i32]) {
        self.detector
            .seed_captured_low_to_high(midi_low_to_high.to_vec());
    }

    /// Validates and updates active global Re-Tuning, persisting it to the
    /// matching `Bass` or `Guitar` slot. Returns the new `PartRetuneCfg` to
    /// pass to `TabsSession::set_instrument_tuning`, or `None` if invalid.
    pub fn apply_tuning(
        &mut self,
        tuning_midi: Vec<i32>,
        fold_octaves: bool,
    ) -> Option<PartRetuneCfg> {
        if !is_valid_tuning(&tuning_midi) {
            return None;
        }
        self.tuning_midi = tuning_midi.clone();
        self.fold_octaves = fold_octaves;
        if tuning_instrument_class(&tuning_midi) == "bass" {
            self.tuning_bass_midi = tuning_midi.clone();
        } else {
            self.tuning_guitar_midi = tuning_midi.clone();
        }
        Some(PartRetuneCfg {
            tuning_midi,
            fold_octaves,
        })
    }

    /// Adds or updates a custom tuning using the currently active `tuning_midi`.
    /// Clears the save draft form on success.
    pub fn upsert_custom_tuning(&mut self, name: &str) -> bool {
        let tuning = CustomTuning {
            name: name.to_string(),
            tuning_midi: self.tuning_midi.clone(),
        };
        if !upsert_custom_tuning_in(&mut self.custom_tunings, tuning) {
            return false;
        }
        self.save_open = false;
        self.draft_name.clear();
        true
    }

    /// Removes a custom tuning by name (case-insensitive).
    pub fn remove_custom_tuning(&mut self, name: &str) -> bool {
        remove_custom_tuning_in(&mut self.custom_tunings, name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::FakeAudioIo;
    use crate::tuner::{HOP_48K, INPUT_SR};
    use std::f64::consts::PI;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    fn synth_sine(freq_hz: f64, sr: f64, len: usize, amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (2.0 * PI * freq_hz * i as f64 / sr).sin() as f32)
            .collect()
    }

    fn make_session(
        fake: Arc<FakeAudioIo>,
    ) -> (
        TunerSession,
        mpsc::Receiver<TunerUpdate>,
        mpsc::Receiver<InstrumentAudioState>,
    ) {
        let dry_hub = DryDiHub::new(fake.clone(), HOP_48K, Arc::new(Mutex::new(String::new())));
        let (st_tx, st_rx) = mpsc::channel();
        let inst_audio = InstrumentAudioWorker::with_adapter(fake.clone(), move |st| {
            let _ = st_tx.send(st);
        });
        let (tuner_tx, tuner_rx) = mpsc::channel();
        let mut session =
            TunerSession::new(TunerSessionConfig::default(), dry_hub, fake, inst_audio);
        session.set_emit(Arc::new(move |u| {
            let _ = tuner_tx.send(u);
        }));
        (session, tuner_rx, st_rx)
    }

    fn wait_for_muted(fake: &FakeAudioIo, expected: bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let InstrumentAudioState::Available { volume, .. } = fake.query_bias_audio()
                && volume.muted == expected
            {
                return;
            }
            std::thread::yield_now();
        }
        panic!("timed out waiting for BIAS muted={expected}");
    }

    #[test]
    fn tuner_session_end_to_end_open_lock_detect_retune_mute_close_and_shutdown() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 42,
            volume: crate::audio_io::InstrumentVolume {
                percent: 100.0,
                muted: false,
            },
        });
        let (mut session, tuner_rx, st_rx) = make_session(fake.clone());

        // 1. Open suppresses route-healer unmute and triggers BIAS auto-mute.
        session.open("Scarlett:capture_MONO".to_string());
        assert!(session.is_open());
        assert!(session.bias_mute_suppressed());

        let initial_state = st_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("initial BIAS audio state");
        assert!(session.on_bias_audio_state(&initial_state));
        assert!(session.muted_bias());
        wait_for_muted(&fake, true);

        // Follow-up refresh arriving while muted preserves remember-to-unmute.
        let muted_state = fake.query_bias_audio();
        assert!(!session.on_bias_audio_state(&muted_state));
        assert!(session.muted_bias());

        // 2. Push 110 Hz (A2) sine frames; engine locks and feeds TuningDetector
        // (needs >= 6 hops to fill WIN_24K + 2 * DETECT_LOCK_FRAMES emitted updates).
        let samples = synth_sine(110.0, INPUT_SR, HOP_48K * 50, 0.35);
        for chunk in samples.chunks(HOP_48K) {
            fake.push_frames(chunk.to_vec());
        }
        fake.push_eof();

        let mut locked = false;
        while let Ok(u) = tuner_rx.recv_timeout(Duration::from_secs(2)) {
            let _ = session.on_tuner_update(u);
            if session.active()
                && session.pitch().is_some_and(|p| p.midi == 45)
                && session.captured_detected_low_to_high().contains(&45)
            {
                locked = true;
                break;
            }
        }
        assert!(
            locked,
            "expected A2 (MIDI 45) pitch lock and detector capture"
        );

        // 3. Re-Tuning updates active and per-Instrument slots independently.
        let drop_d_bass = vec![43, 38, 33, 26];
        let cfg_bass = session
            .apply_tuning(drop_d_bass.clone(), true)
            .expect("valid bass tuning");
        assert_eq!(cfg_bass.tuning_midi, drop_d_bass);
        assert!(cfg_bass.fold_octaves);
        assert_eq!(session.tuning_bass_midi(), drop_d_bass.as_slice());
        assert_eq!(session.tuning_guitar_midi(), &[64, 59, 55, 50, 45, 40]);

        let drop_d_guitar = vec![64, 59, 55, 50, 45, 38];
        let cfg_guitar = session
            .apply_tuning(drop_d_guitar.clone(), false)
            .expect("valid guitar tuning");
        assert_eq!(cfg_guitar.tuning_midi, drop_d_guitar);
        assert_eq!(session.tuning_guitar_midi(), drop_d_guitar.as_slice());
        assert_eq!(session.tuning_bass_midi(), drop_d_bass.as_slice());

        // Reject invalid tuning
        assert!(session.apply_tuning(vec![43, 38], false).is_none());

        // 4. Custom tuning CRUD
        session.set_save_open(true);
        session.set_draft_name("Custom Drop D".to_string());
        assert!(session.upsert_custom_tuning(" Custom Drop D "));
        assert!(!session.save_open());
        assert_eq!(session.draft_name(), "");
        assert_eq!(session.custom_tunings().len(), 1);
        assert_eq!(session.custom_tunings()[0].tuning_midi, drop_d_guitar);
        assert!(session.remove_custom_tuning("custom drop d"));
        assert!(!session.remove_custom_tuning("missing"));
        assert!(session.custom_tunings().is_empty());

        // 5. Close lifts suppression and restores prior unmuted BIAS state.
        assert!(session.close());
        assert!(!session.is_open());
        assert!(!session.bias_mute_suppressed());
        assert!(!session.muted_bias());
        wait_for_muted(&fake, false);

        // 6. Re-open, auto-mute, and verify synchronous shutdown() restores unmute.
        session.open("Scarlett:capture_MONO".to_string());
        let st2 = st_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("second BIAS audio state");
        assert!(session.on_bias_audio_state(&st2));
        wait_for_muted(&fake, true);
        session.shutdown();
        assert!(!session.is_open());
        assert!(!session.bias_mute_suppressed());
        assert!(!session.muted_bias());
        assert!(
            matches!(
                fake.query_bias_audio(),
                InstrumentAudioState::Available { volume, .. } if !volume.muted
            ),
            "shutdown must synchronously restore BIAS unmute"
        );
    }

    #[test]
    fn tuner_session_preserves_external_bias_mute_and_ignores_late_refresh() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 42,
            volume: crate::audio_io::InstrumentVolume {
                percent: 100.0,
                muted: true,
            },
        });
        let (mut session, _tuner_rx, st_rx) = make_session(fake.clone());

        // Late refresh before open -> never mutes or sets muted_bias.
        assert!(
            !session.on_bias_audio_state(&InstrumentAudioState::Available {
                id: 42,
                volume: crate::audio_io::InstrumentVolume {
                    percent: 100.0,
                    muted: false,
                },
            })
        );
        assert!(!session.muted_bias());

        // Already muted externally -> close leaves it muted.
        session.open(String::new());
        let st = st_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!session.on_bias_audio_state(&st));
        assert!(!session.muted_bias());
        assert!(!session.close());
        assert!(matches!(
            fake.query_bias_audio(),
            InstrumentAudioState::Available { volume, .. } if volume.muted
        ));
    }

    #[test]
    fn tuner_session_bias_unavailable_never_mutes_or_unmutes() {
        let fake = Arc::new(FakeAudioIo::ready_bias());
        fake.set_bias_audio_state(InstrumentAudioState::Unavailable);
        let (mut session, _tuner_rx, st_rx) = make_session(fake);

        session.open(String::new());
        let st = st_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!session.on_bias_audio_state(&st));
        assert!(!session.muted_bias());
        assert!(!session.close());
    }
}
