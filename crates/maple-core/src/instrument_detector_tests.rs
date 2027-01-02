use super::*;
use crate::audio_io::{BiasPortStatus, FakeAudioIo};
use crate::util::wait_until;
use std::f64::consts::PI;
use std::fs;
use std::sync::mpsc;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "maple-detector-{}-{}-{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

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
                alsa_state: Some(FocusriteAlsaState {
                    channel: 1,
                    inst: true,
                    air: true,
                }),
                label: None,
            },
        );
    }
    p
}

struct FakeFocusrite {
    state: Mutex<FocusriteAlsaState>,
    read_calls: Mutex<Vec<u8>>,
    enforce_calls: Mutex<Vec<u8>>,
}

impl FakeFocusrite {
    fn new(inst: bool, air: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FocusriteAlsaState {
                channel: 1,
                inst,
                air,
            }),
            read_calls: Mutex::new(Vec::new()),
            enforce_calls: Mutex::new(Vec::new()),
        })
    }
}

impl FocusriteControl for FakeFocusrite {
    fn read_state(&self, channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
        self.read_calls.lock().unwrap().push(channel);
        let mut s = self.state.lock().unwrap().clone();
        s.channel = channel;
        Ok(Some(s))
    }

    fn enable_inst_and_air(&self, channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
        self.enforce_calls.lock().unwrap().push(channel);
        let mut s = self.state.lock().unwrap();
        s.channel = channel;
        s.inst = true;
        s.air = true;
        Ok(Some(s.clone()))
    }
}

fn push_calibration_pcm(
    det: &InstrumentDetector,
    fake: &FakeAudioIo,
    hub: &DryDiHub,
    expected_opens: usize,
    class: ProfileClass,
    pcm: Vec<f32>,
) -> Result<CalibrationSuccess, String> {
    let (tx, rx) = mpsc::channel();
    let _h = det.start_calibration_take(class, move |ev| {
        let _ = tx.send(ev);
    });
    assert!(
        wait_until(Duration::from_secs(2), || {
            hub.subscriber_count() >= 1 && fake.open_capture_count() >= expected_opens
        }),
        "timed out waiting for calibration take to subscribe to dry DI hub"
    );
    for chunk in pcm.chunks(8_192) {
        fake.push_frames(chunk.to_vec());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if let Ok(CalibrationEvent::Finished { result, .. }) =
            rx.recv_timeout(Duration::from_millis(100))
        {
            return result;
        }
    }
    panic!("timed out waiting for calibration finish for {class:?}");
}

#[test]
fn detector_opens_no_stream_when_disabled_or_uncalibrated() {
    let dir = temp_dir("uncal");
    let path = dir.join("instrument_profiles.json");
    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let fr = FakeFocusrite::new(true, true);
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(fake.clone(), 768, port, Duration::from_millis(20));

    let det = InstrumentDetector::new(
        hub,
        fr,
        path,
        false,
        true,
        "Scarlett:capture_MONO".into(),
        |_| {},
    );
    assert_eq!(det.snapshot().state, DetectionState::Off);
    assert_eq!(fake.open_capture_count(), 0);
    // Attempting to enable before calibration returns false and stays Off.
    assert!(!det.set_enabled(true));
    assert_eq!(det.snapshot().state, DetectionState::Off);
    assert_eq!(fake.open_capture_count(), 0);
    det.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn detector_shares_dry_hub_with_tuner_and_commits_debounced_switch() {
    let dir = temp_dir("switch");
    let path = dir.join("instrument_profiles.json");
    save_profiles(&path, &calibrated_profiles()).unwrap();

    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let fr = FakeFocusrite::new(true, true);
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(fake.clone(), 768, port, Duration::from_millis(20));
    let (tx, rx) = mpsc::channel();

    let det = InstrumentDetector::new(
        hub.clone(),
        fr,
        path,
        true,
        true,
        "Scarlett:capture_MONO".into(),
        move |ev| {
            let _ = tx.send(ev);
        },
    );
    let tuner_sub = hub.subscribe().expect("tuner shares dry hub");
    assert!(
        wait_until(Duration::from_secs(2), || {
            hub.subscriber_count() == 2 && fake.open_capture_count() == 1
        }),
        "timed out waiting for detector and tuner to share one DI stream"
    );
    assert_eq!(fake.open_capture_count(), 1);
    assert_eq!(hub.subscriber_count(), 2);

    det.seed_effective_instrument(Some(DetectedInstrument::Bass));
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
        "timed out waiting for detector and tuner to unsubscribe from dry DI hub"
    );
    assert_eq!(hub.subscriber_count(), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn calibration_persists_auto_enables_and_clears_step() {
    let dir = temp_dir("cal-auto-enable");
    let path = dir.join("instrument_profiles.json");
    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let fr = FakeFocusrite::new(true, true);
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(fake.clone(), 768, port, Duration::from_millis(20));

    let det = InstrumentDetector::new(
        hub.clone(),
        fr,
        path.clone(),
        false,
        true,
        "Scarlett:capture_MONO".into(),
        |_| {},
    );
    // Noisy take rejected.
    let mut loud = synth_guitar(CALIBRATION_SAMPLES, 9);
    add_sine(&mut loud, 440.0, 0.25);
    assert!(push_calibration_pcm(&det, &fake, &hub, 1, ProfileClass::Unplugged, loud).is_err());

    // First two valid classes stay uncalibrated & disabled.
    let r1 = push_calibration_pcm(
        &det,
        &fake,
        &hub,
        2,
        ProfileClass::Unplugged,
        synth_unplugged(CALIBRATION_SAMPLES, 10),
    )
    .unwrap();
    assert!(!r1.auto_enabled);
    assert_eq!(r1.warning, None);
    assert!(!det.snapshot().enabled);

    let r2 = push_calibration_pcm(
        &det,
        &fake,
        &hub,
        3,
        ProfileClass::Guitar,
        synth_guitar(CALIBRATION_SAMPLES, 11),
    )
    .unwrap();
    assert!(!r2.auto_enabled);
    assert!(!det.snapshot().enabled);

    // Third class completes calibration -> auto-enables immediately & persists to disk.
    let r3 = push_calibration_pcm(
        &det,
        &fake,
        &hub,
        4,
        ProfileClass::Bass,
        synth_bass(CALIBRATION_SAMPLES, 12),
    )
    .unwrap();
    assert!(r3.auto_enabled);
    assert_eq!(r3.warning, None);
    let snap = det.snapshot();
    assert!(snap.enabled);
    assert!(snap.is_calibrated);
    assert_eq!(snap.take_counts, [1, 1, 1]);
    assert!(load_profiles(&path).is_calibrated());

    // Clearing a step updates disk & snapshot.
    assert!(det.clear_calibration_step(ProfileClass::Bass).is_ok());
    assert!(!det.snapshot().is_calibrated);
    assert_eq!(det.snapshot().take_count(ProfileClass::Bass), 0);
    assert!(!load_profiles(&path).is_calibrated());

    det.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn calibration_write_error_is_preserved_in_warning() {
    let dir = temp_dir("cal-write-err");
    // Point profiles_path at an existing directory so atomic write fails deterministically.
    let bad_path = dir.join("is-a-directory");
    fs::create_dir_all(&bad_path).unwrap();

    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let fr = FakeFocusrite::new(true, true);
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(fake.clone(), 768, port, Duration::from_millis(20));

    let det = InstrumentDetector::new(
        hub.clone(),
        fr,
        bad_path,
        false,
        true,
        "Scarlett:capture_MONO".into(),
        |_| {},
    );
    let res = push_calibration_pcm(
        &det,
        &fake,
        &hub,
        1,
        ProfileClass::Guitar,
        synth_guitar(CALIBRATION_SAMPLES, 21),
    )
    .unwrap();
    let warn = res.warning.expect("disk write error must be preserved");
    assert!(warn.contains("Failed to save profile:"));
    assert_eq!(det.snapshot().take_count(ProfileClass::Guitar), 1);

    det.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn focusrite_hotplug_and_mismatch_reconcile_without_touching_48v() {
    let dir = temp_dir("fr-hotplug");
    let path = dir.join("instrument_profiles.json");
    save_profiles(&path, &calibrated_profiles()).unwrap();

    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let fr = FakeFocusrite::new(false, false);
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(fake, 768, port, Duration::from_millis(20));

    let det = InstrumentDetector::new(
        hub,
        fr.clone(),
        path,
        true,
        false, // independent toggle starts OFF
        "alsa_input.usb-Focusrite_Scarlett_2i2.HiFi__Mic1__source:capture_MONO".into(),
        |_| {},
    );

    // Hotplug with auto toggle OFF refreshes and reports ALSA mismatch vs calibrated (inst=on, air=on).
    det.on_focusrite_hotplug();
    assert!(
        wait_until(Duration::from_secs(2), || {
            !fr.read_calls.lock().unwrap().is_empty()
                && matches!(
                    det.snapshot().state,
                    DetectionState::Active {
                        alsa_mismatch: Some(_),
                        ..
                    }
                )
        }),
        "timed out waiting for Focusrite hotplug refresh and ALSA mismatch"
    );
    assert!(fr.enforce_calls.lock().unwrap().is_empty());
    assert_eq!(*fr.read_calls.lock().unwrap(), vec![1]);

    // Switching DI port to Mic2 resolves channel 2.
    det.on_di_port_changed(
        "alsa_input.usb-Focusrite_Scarlett_2i2.HiFi__Mic2__source:capture_MONO".into(),
    );
    assert!(
        wait_until(Duration::from_secs(2), || {
            fr.read_calls.lock().unwrap().as_slice() == [1, 2]
        }),
        "timed out waiting for Focusrite read on channel 2 after DI port change"
    );

    // Enabling Focusrite auto toggle enforces INST+AIR and clears mismatch.
    det.set_focusrite_auto(true);
    assert!(
        wait_until(Duration::from_secs(2), || {
            det.snapshot().focusrite_state
                == Some(FocusriteAlsaState {
                    channel: 2,
                    inst: true,
                    air: true,
                })
        }),
        "timed out waiting for Focusrite auto toggle to enforce INST+AIR on channel 2"
    );
    assert_eq!(*fr.enforce_calls.lock().unwrap(), vec![2]);

    det.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn manual_override_checks_opposing_instrument_and_respects_apply_guard() {
    let dir = temp_dir("override");
    let path = dir.join("instrument_profiles.json");
    save_profiles(&path, &calibrated_profiles()).unwrap();

    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let fr = FakeFocusrite::new(true, true);
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(fake, 768, port, Duration::from_millis(20));

    let det = InstrumentDetector::new(
        hub,
        fr,
        path,
        true,
        false,
        "Scarlett:capture_MONO".into(),
        |_| {},
    );
    det.seed_effective_instrument(Some(DetectedInstrument::Bass));

    // Same instrument and neutral mixes do not pause auto-switching.
    det.notify_user_override_if_opposing(UserOverrideKind::PresetSwitch {
        instrument: "bass".into(),
    });
    det.notify_user_override_if_opposing(UserOverrideKind::AudioMix {
        mix_mode: "full".into(),
    });
    det.notify_user_override_if_opposing(UserOverrideKind::AudioMix {
        mix_mode: "no_bass".into(),
    });
    det.notify_user_override_if_opposing(UserOverrideKind::Retuning {
        instrument: "bass".into(),
    });
    assert!(matches!(
        det.snapshot().state,
        DetectionState::Active {
            manual_override: false,
            ..
        }
    ));

    // Programmatic switch guard suppresses opposing callbacks.
    {
        let _guard = det.enter_apply_switch();
        det.notify_user_override_if_opposing(UserOverrideKind::PresetSwitch {
            instrument: "guitar".into(),
        });
        det.notify_user_override_if_opposing(UserOverrideKind::AudioMix {
            mix_mode: "no_guitar".into(),
        });
        det.notify_user_override_if_opposing(UserOverrideKind::Retuning {
            instrument: "guitar".into(),
        });
    }
    assert!(matches!(
        det.snapshot().state,
        DetectionState::Active {
            manual_override: false,
            ..
        }
    ));

    // Opposing PresetSwitch pauses auto-switching.
    det.notify_user_override_if_opposing(UserOverrideKind::PresetSwitch {
        instrument: "guitar".into(),
    });
    assert!(matches!(
        det.snapshot().state,
        DetectionState::Active {
            manual_override: true,
            ..
        }
    ));

    // Resume clears pause; opposing AudioMix pauses again.
    det.resume_auto();
    det.notify_user_override_if_opposing(UserOverrideKind::AudioMix {
        mix_mode: "no_guitar".into(),
    });
    assert!(matches!(
        det.snapshot().state,
        DetectionState::Active {
            manual_override: true,
            ..
        }
    ));

    // Resume clears pause; opposing Retuning pauses again.
    det.resume_auto();
    det.notify_user_override_if_opposing(UserOverrideKind::Retuning {
        instrument: "guitar".into(),
    });
    assert!(matches!(
        det.snapshot().state,
        DetectionState::Active {
            manual_override: true,
            ..
        }
    ));

    det.stop();
    let _ = fs::remove_dir_all(&dir);
}
