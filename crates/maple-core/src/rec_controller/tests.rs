use super::*;
use crate::audio_codec::FakeAudioCodec;
use crate::audio_io::CaptureSource;
use crate::audio_io::FakeAudioIo;
use crate::song_catalog::Marker;
use std::f32::consts::PI;
use std::sync::atomic::AtomicUsize;
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "maple-rec-ctrl-{}-{nanos}-{label}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_sine_stereo(secs: f64, freq_hz: f32) -> Vec<f32> {
    let frames = (secs * SR as f64).round() as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        let v = (2.0 * PI * freq_hz * t).sin() * 0.6;
        samples.push(v);
        samples.push(v);
    }
    samples
}

fn read_f32_le_file(path: &Path) -> Vec<f32> {
    let bytes = fs::read(path).expect("read take f32 file");
    assert_eq!(bytes.len() % 4, 0, "f32 file length must be multiple of 4");
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| f32::from_le_bytes(c))
        .collect()
}

fn wait_for<F: Fn() -> bool>(timeout_ms: u64, pred: F) {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if pred() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for condition after {timeout_ms}ms");
}

fn sample_seed(dir: &Path) -> RecordingSeedInput {
    RecordingSeedInput {
        slug: "test-song".to_string(),
        duration_s: 12.0,
        markers: vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "Intro".to_string(),
            },
            Marker {
                time: 4.0,
                scene: 2,
                label: "Verse".to_string(),
            },
        ],
        tab_timing: Default::default(),
        loop_range: None,
        max_scenes: Some(4),
        explicit_dir: Some(dir.to_path_buf()),
    }
}

fn setup_controller(
    dir: &Path,
    slug: &str,
    duration_s: f64,
    markers: Vec<Marker>,
    mix_modes: &[(&str, f32)],
) -> (RecordingController, Arc<FakeAudioIo>, Arc<AudioMixSettings>) {
    let codec = FakeAudioCodec::new();
    let mut mix_paths = BTreeMap::new();
    for &(mode, freq) in mix_modes {
        let p = dir.join(format!("{mode}.flac"));
        fs::write(&p, b"fake").expect("write fake flac");
        codec.insert_stereo_track(&p, make_sine_stereo(duration_s, freq), SR);
        mix_paths.insert(mode.to_string(), p);
    }
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let settings = Arc::new(AudioMixSettings::default());
    let ctrl = RecordingController::with_audio_io_and_codec(
        fake_io.clone(),
        fake_io.clone(),
        settings.clone(),
        None,
        Arc::new(codec),
    );
    ctrl.open_song(OpenSongRecordingRequest {
        seed: RecordingSeedInput {
            slug: slug.to_string(),
            duration_s,
            markers,
            tab_timing: Default::default(),
            loop_range: None,
            max_scenes: Some(4),
            explicit_dir: Some(dir.to_path_buf()),
        },
        mix_paths,
        mix_mode: mix_modes[0].0.to_string(),
    })
    .expect("open song");
    (ctrl, fake_io, settings)
}

struct GatedCodec {
    inner: FakeAudioCodec,
    gate_path: PathBuf,
    entered_tx: Mutex<Option<mpsc::Sender<()>>>,
    release_rx: Mutex<Option<mpsc::Receiver<()>>>,
}

impl AudioCodec for GatedCodec {
    fn probe_duration_s(&self, path: &Path) -> Result<f64, String> {
        self.inner.probe_duration_s(path)
    }

    fn decode_window_stereo_f32(
        &self,
        path: &Path,
        start_s: f64,
        duration_s: f64,
    ) -> Result<Vec<f32>, String> {
        if path == self.gate_path {
            if let Some(tx) = self.entered_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            if let Some(rx) = self.release_rx.lock().unwrap().take() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
        }
        self.inner
            .decode_window_stereo_f32(path, start_s, duration_s)
    }

    fn open_stream(
        &self,
        spec: &AudioDecodeSpec,
    ) -> Result<Box<dyn audio_codec::PcmStream>, String> {
        self.inner.open_stream(spec)
    }

    fn compute_waveform_peaks(
        &self,
        path: &Path,
        duration_hint_s: f64,
        bins: usize,
    ) -> Result<WaveformPeaks, String> {
        self.inner
            .compute_waveform_peaks(path, duration_hint_s, bins)
    }
}

#[test]
fn test_prefix_padding_timing() {
    // At 120 BPM (0.5s/beat), 4 beats need 2.0s Count-In; Recording Start at 0.5s requires exact 1.5s prefix
    let raw_frames = SR as usize * 10;
    let layout = prepare_slot_timing(SlotTimingInput {
        raw_frames,
        orig_entry_s: 0.5,
        bpm: 120.0,
        count_in_beats: 4,
        sound: MetronomeSound::Woodblock,
        song_start_s: None,
        tab_timing: &TabTimingMap::default(),
        silent_count_in: false,
    });
    assert_eq!(layout.prefix_frames, (1.5 * SR as f64).round() as usize);
    assert!((layout.prefix_s - 1.5).abs() < 1e-9);
    assert_eq!(layout.countin_times.len(), 4);
    assert_eq!(layout.total_frames, raw_frames + layout.prefix_frames);
    let raw = vec![0.25f32; raw_frames * 2];
    let padded = pad_backing_with_prefix(&raw, layout.prefix_frames, layout.total_frames);
    assert_eq!(padded.len(), layout.total_frames * 2);
    assert_eq!(padded[0], 0.0);
    assert!((padded[layout.prefix_frames * 2] - 0.25).abs() < 1e-6);
}

#[test]
fn test_prepare_slot_timing_uses_tabs_meter_with_count_in_override() {
    let timing = crate::tab_timing::test_timing(0.0, &[(1, 4, 4), (2, 6, 8), (3, 4, 4)]);
    // Bar 2 starts at 2.0s in 6/8 at 120 BPM -> eighth-note interval = 0.25s.
    let layout = prepare_slot_timing(SlotTimingInput {
        raw_frames: SR as usize * 6,
        orig_entry_s: 2.0,
        bpm: 120.0,
        count_in_beats: 4,
        sound: MetronomeSound::Woodblock,
        song_start_s: Some(0.0),
        tab_timing: &timing,
        silent_count_in: false,
    });
    assert_eq!(layout.countin_times.len(), 4);
    assert_eq!(layout.count_in_mode, CountInMode::PreRoll);
    assert_eq!(layout.prefix_frames, 0);
    assert!((layout.countin_times[1] - layout.countin_times[0] - 0.25).abs() < 1e-6);
    assert!((layout.riff_beat_times[1] - layout.riff_beat_times[0] - 0.25).abs() < 1e-6);
}

#[test]
fn test_prepare_slot_timing_preroll_and_silent_modes() {
    let raw_frames = SR as usize * 6;
    // PreRoll when orig_entry_s (2.0s) >= count-in duration (2.0s at 120 BPM, 4 beats)
    let preroll = prepare_slot_timing(SlotTimingInput {
        raw_frames,
        orig_entry_s: 2.0,
        bpm: 120.0,
        count_in_beats: 4,
        sound: MetronomeSound::Woodblock,
        song_start_s: None,
        tab_timing: &TabTimingMap::default(),
        silent_count_in: false,
    });
    assert_eq!(preroll.count_in_mode, CountInMode::PreRoll);
    assert_eq!(preroll.prefix_frames, 0);
    let backing = vec![0.4f32; preroll.total_frames * 2];
    assert_eq!(backing_sample(&backing, 0, 1.0, true, &preroll), (0.4, 0.4));

    // Automatic Silent fallback when orig_entry_s (0.5s) < count-in duration (2.0s)
    let fallback = prepare_slot_timing(SlotTimingInput {
        raw_frames,
        orig_entry_s: 0.5,
        bpm: 120.0,
        count_in_beats: 4,
        sound: MetronomeSound::Woodblock,
        song_start_s: None,
        tab_timing: &TabTimingMap::default(),
        silent_count_in: false,
    });
    assert_eq!(fallback.count_in_mode, CountInMode::Silent);
    assert_eq!(
        backing_sample(&backing, 0, 1.0, true, &fallback),
        (0.0, 0.0)
    );
    assert_eq!(
        backing_sample(&backing, fallback.entry_frame, 1.0, true, &fallback),
        (0.4, 0.4)
    );
    // Explicit silent_count_in = true mutes backing before entry_frame even with enough lead-in
    let explicit_silent = prepare_slot_timing(SlotTimingInput {
        raw_frames,
        orig_entry_s: 2.0,
        bpm: 120.0,
        count_in_beats: 4,
        sound: MetronomeSound::Woodblock,
        song_start_s: None,
        tab_timing: &TabTimingMap::default(),
        silent_count_in: true,
    });
    assert_eq!(explicit_silent.count_in_mode, CountInMode::Silent);
    assert_eq!(
        backing_sample(&backing, 0, 1.0, true, &explicit_silent),
        (0.0, 0.0)
    );
    assert_eq!(
        backing_sample(
            &backing,
            explicit_silent.entry_frame,
            1.0,
            true,
            &explicit_silent
        ),
        (0.4, 0.4)
    );
    // Clicks remain audible during Silent Count-In
    let mut clicks = LiveClickPlayer::new(&explicit_silent);
    let has_click = (0..explicit_silent.entry_frame).any(|f| {
        clicks
            .next_sample(f, MetronomeSound::Woodblock, true, false, 1.0)
            .abs()
            > 0.01
    });
    assert!(has_click);
}

#[test]
fn test_prepare_slot_timing_manual_bpm_overrides_tab_tempo() {
    let timing = crate::tab_timing::test_timing(0.0, &[(1, 4, 4), (2, 6, 8), (3, 4, 4)]);
    // Tab tempo at 2.0s is 120 BPM (6/8 -> 0.25s). Manual BPM 90 overrides to common-time 60/90s.
    let layout = prepare_slot_timing(SlotTimingInput {
        raw_frames: SR as usize * 6,
        orig_entry_s: 2.0,
        bpm: 90.0,
        count_in_beats: 4,
        sound: MetronomeSound::Woodblock,
        song_start_s: Some(0.0),
        tab_timing: &timing,
        silent_count_in: false,
    });
    assert_eq!(layout.countin_times.len(), 4);
    assert!((layout.countin_times[1] - layout.countin_times[0] - (60.0 / 90.0)).abs() < 1e-4);
}

#[test]
fn test_save_and_load_wav_roundtrip_and_stats() {
    let dir = TempDirGuard::new("wav_roundtrip");
    let f32_p = dir.path().join("take.f32");
    let wav_p = dir.path().join("take.wav");
    let mut mono = Vec::with_capacity(SR as usize);
    for i in 0..SR as usize {
        let t = i as f32 / SR as f32;
        mono.push(0.5 * (2.0 * PI * 110.0 * t).sin());
    }
    mono[100] = 1.0; // 1 clip
    let stats = save_mono_f32_and_wav(&f32_p, &wav_p, &mono).expect("save");
    assert!((stats.duration - 1.0).abs() < 0.002);
    assert!(stats.peak_dbfs > -0.2);
    assert!(stats.act_rms_dbfs > -10.0 && stats.act_rms_dbfs < -7.0);
    assert_eq!(stats.clips, 1);

    let loaded_f32 = load_mono_f32(&f32_p).expect("load f32");
    assert_eq!(loaded_f32.len(), mono.len());
    let loaded_wav = audio_codec::decode_wav_stereo_f32(&wav_p).expect("load wav");
    assert_eq!(loaded_wav.len(), mono.len() * 2);
    assert!((loaded_wav[1000 * 2] - mono[1000]).abs() < 1e-3);
}

#[test]
fn test_detect_entry_and_bpm() {
    let total = SR as usize * 8;
    let mut stereo = vec![0.0f32; total * 2];
    for beat in 0..12 {
        let start = SR as usize + beat * (SR as usize / 2);
        for j in 0..1200 {
            if start + j < total {
                let v = 0.8
                    * (-(j as f32) / 200.0).exp()
                    * (2.0 * PI * 220.0 * j as f32 / SR as f32).sin();
                stereo[(start + j) * 2] = v;
                stereo[(start + j) * 2 + 1] = v;
            }
        }
    }
    let (entry_s, bpm) = detect_entry_and_bpm(&stereo);
    assert!((entry_s - 1.0).abs() < 0.08, "entry_s={}", entry_s);
    assert!((bpm - 120.0).abs() < 4.0, "bpm={}", bpm);
}

#[test]
fn test_live_click_player_switches_sound_in_place() {
    let layout = prepare_slot_timing(SlotTimingInput {
        raw_frames: SR as usize * 4,
        orig_entry_s: 0.5,
        bpm: 120.0,
        count_in_beats: 4,
        sound: MetronomeSound::Woodblock,
        song_start_s: None,
        tab_timing: &TabTimingMap::default(),
        silent_count_in: false,
    });
    let render = |sound: MetronomeSound| {
        let mut player = LiveClickPlayer::new(&layout);
        (0..layout.total_frames)
            .map(|f| player.next_sample(f, sound, true, true, 1.0))
            .collect::<Vec<f32>>()
    };

    let wb = render(MetronomeSound::Woodblock);
    let dg = render(MetronomeSound::Digital);
    let cb = render(MetronomeSound::Cowbell);
    assert_eq!(wb.len(), layout.total_frames);
    assert!(wb.iter().any(|&s| s.abs() > 0.05));
    assert_ne!(wb, dg);
    assert_ne!(dg, cb);
}

#[test]
fn test_format_recording_stopped_status_and_saver_outcomes() {
    assert_eq!(
        format_recording_stopped_status(0, 0, None),
        "Stopped (0 completed takes saved)."
    );
    assert_eq!(
        format_recording_stopped_status(1, 0, None),
        "Stopped (1 completed take saved)."
    );
    assert_eq!(
        format_recording_stopped_status(0, 1, None),
        "Stopped (0 saved; 1 take failed to save)."
    );
    assert_eq!(
        format_recording_stopped_status(2, 1, None),
        "Stopped (2 completed takes saved; 1 failed to save)."
    );
    assert_eq!(
        format_recording_stopped_status(1, 2, Some("port gone")),
        "Error: port gone (1 saved, 2 failed to save)"
    );

    let (tx, rx) = mpsc::channel();
    drop(rx);
    let mut dropped = 0usize;
    enqueue_take(
        &tx,
        ("scene_01".to_string(), vec![0.1; 4], 0.5),
        &mut dropped,
    );
    assert_eq!(dropped, 1);
    assert_eq!(
        merge_dropped_saves(
            SaveOutcomes {
                saved: 1,
                failed: 0
            },
            dropped
        ),
        SaveOutcomes {
            saved: 1,
            failed: 1
        }
    );
    assert_eq!(
        format_failed_saves_suffix(2, Some("disk full")),
        " · 2 saves failed: disk full"
    );
    assert_eq!(format_failed_saves_suffix(0, Some("disk full")), "");
}

#[test]
fn open_song_decodes_off_thread_delivers_padded_peaks_and_swaps_sound() {
    let dir = TempDirGuard::new("open-decode");
    let (ctrl, fake_io, settings) = setup_controller(
        dir.path(),
        "test-song",
        12.0,
        vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "Intro".to_string(),
            },
            Marker {
                time: 4.0,
                scene: 2,
                label: "Verse".to_string(),
            },
        ],
        &[("full", 110.0), ("no_bass", 220.0)],
    );
    assert_eq!(ctrl.snapshot().loops.len(), 2);

    wait_for(3_000, || ctrl.snapshot().padded_peaks.is_some());
    let peaks = ctrl.snapshot().padded_peaks.expect("padded peaks");
    assert_eq!(peaks.peaks.len(), RECORDING_WAVEFORM_BINS);
    assert!(
        peaks.peaks[0] < 1e-4,
        "expected silent prefix peak at bin 0"
    );
    assert!(peaks.peaks.iter().any(|&p| p > 0.5));

    // Live Count-In sound swap updates AudioMixSettings directly with no overlay rebuild.
    ctrl.set_metronome_sound(MetronomeSound::Cowbell);
    wait_for(2_000, || {
        settings.metronome_sound() == MetronomeSound::Cowbell
    });

    // Backing preview streams frames into FakeAudioIo.
    ctrl.start_backing_preview().expect("start backing preview");
    wait_for(2_000, || !fake_io.playback_frames().is_empty());
    ctrl.stop_preview();

    ctrl.shutdown();
}

#[test]
fn e2e_recording_loop_edits_and_scene_grouping_persist_metronome_json() {
    let dir = TempDirGuard::new("loop-edits-grouping");
    let (ctrl, _io, _settings) = setup_controller(
        dir.path(),
        "edit-song",
        20.0,
        vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "Intro".to_string(),
            },
            Marker {
                time: 5.0,
                scene: 2,
                label: "Verse".to_string(),
            },
        ],
        &[("full", 110.0)],
    );
    wait_for(3_000, || ctrl.snapshot().layout.is_some());

    // Recording Loop edits: window, Recording Start, BPM, reset defaults, add loop.
    assert!(ctrl.update_window(0.5, 6.5, 20.0).expect("update window"));
    wait_for(3_000, || ctrl.snapshot().layout.is_some());
    let lp = ctrl.snapshot().selected_loop.unwrap();
    assert_eq!(lp.song_start_s, Some(0.5));
    assert!((lp.duration_s - 6.0).abs() < 1e-6);

    let updated_start = ctrl.set_recording_start(1.25).expect("set recording start");
    assert!((updated_start.recording_start_s - 1.25).abs() < 1e-6);
    let updated_bpm = ctrl.set_bpm(140.0).expect("set bpm");
    assert!((updated_bpm.bpm - 140.0).abs() < 1e-6);
    assert!((ctrl.snapshot().fallback_bpm - 140.0).abs() < 1e-6);

    let met_path = dir.path().join("metronome.json");
    assert!(met_path.is_file(), "metronome.json must be written on disk");
    let met_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&met_path).unwrap()).unwrap();
    let sc1 = met_json
        .get("scene_01")
        .expect("metronome.json must contain scene_01");
    assert!((sc1["entry_s"].as_f64().unwrap() - 1.25).abs() < 1e-6);
    assert!((sc1["bpm"].as_f64().unwrap() - 140.0).abs() < 1e-6);
    assert!((sc1["song_start_s"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    assert!((sc1["duration_s"].as_f64().unwrap() - 6.0).abs() < 1e-6);

    let reset = ctrl.reset_defaults().expect("reset defaults");
    assert!(reset.recording_start_s >= 0.0);

    let added = ctrl
        .add_loop(10.0, 20.0, TabTimingMap::default())
        .expect("add loop");
    assert_eq!(ctrl.snapshot().loops.len(), 3);
    assert_eq!(ctrl.snapshot().selected_loop.unwrap().key, added.key);

    // Scene grouping & ungrouping.
    assert!(ctrl.group_loops(1, 0).expect("group loops 1 -> 0"));
    assert_eq!(
        ctrl.snapshot().loops[1].target_scene,
        ctrl.snapshot().loops[0].target_scene
    );
    let grouped_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&met_path).unwrap()).unwrap();
    assert_eq!(
        grouped_json["scene_02"]["target_scene"].as_i64(),
        Some(ctrl.snapshot().loops[0].target_scene as i64)
    );
    assert!(ctrl.ungroup_loop(1, 4).expect("ungroup loop 1"));
    assert_ne!(
        ctrl.snapshot().loops[1].target_scene,
        ctrl.snapshot().loops[0].target_scene
    );

    ctrl.shutdown();
}

#[test]
fn e2e_take_capture_count_in_strip_main_take_delete_and_preview() {
    let dir = TempDirGuard::new("take-capture-e2e");
    let (ctrl, fake_io, _settings) = setup_controller(
        dir.path(),
        "cap-song",
        2.0,
        vec![Marker {
            time: 0.0,
            scene: 1,
            label: "Main".to_string(),
        }],
        &[("full", 110.0)],
    );
    wait_for(3_000, || ctrl.snapshot().layout.is_some());

    ctrl.set_count_in_enabled(false);
    ctrl.set_riff_click_enabled(false);
    let layout = ctrl.snapshot().layout.unwrap();
    let entry_frame = layout.entry_frame;
    let total_frames = layout.total_frames;
    let take_len = total_frames - entry_frame;

    // Push 2 full loops + 1 partial chunk with distinct Count-In and Take sentinels.
    let mut loop1 = vec![-0.5f32; entry_frame];
    loop1.extend(std::iter::repeat_n(0.25f32, take_len));
    let mut loop2 = vec![-0.75f32; entry_frame];
    loop2.extend(std::iter::repeat_n(0.50f32, take_len));
    for chunk in loop1
        .chunks(REC_CHUNK_FRAMES)
        .chain(loop2.chunks(REC_CHUNK_FRAMES))
    {
        fake_io.push_frames(chunk.to_vec());
    }
    fake_io.push_frames(vec![0.9f32; REC_CHUNK_FRAMES]);
    fake_io.push_eof();

    ctrl.start_capture("override:capture_MONO".to_string())
        .expect("start capture");
    wait_for(5_000, || {
        !ctrl.snapshot().is_capturing
            && ctrl
                .snapshot()
                .takes_summary
                .as_ref()
                .is_some_and(|s| s.takes.len() == 2)
    });

    assert_eq!(
        fake_io.opened_sources(),
        vec![CaptureSource::DryDiMono {
            override_port: "override:capture_MONO".to_string(),
        }]
    );
    assert_eq!(
        fake_io.opened_playback_profiles(),
        vec![PlaybackProfile::Standard]
    );
    assert!(
        ctrl.snapshot()
            .status_text
            .contains("2 completed takes saved")
    );

    let loop_dir = dir.path().join("takes").join("scene_01");
    assert!(loop_dir.join("take_001.f32").is_file());
    assert!(loop_dir.join("take_001.wav").is_file());
    assert!(loop_dir.join("take_002.f32").is_file());
    assert!(loop_dir.join("take_002.wav").is_file());
    assert!(loop_dir.join("main.f32").is_file());
    assert!(loop_dir.join("main.wav").is_file());
    assert!(dir.path().join("takes").join("manifest.json").is_file());

    let s1 = read_f32_le_file(&loop_dir.join("take_001.f32"));
    let s2 = read_f32_le_file(&loop_dir.join("take_002.f32"));
    assert_eq!(s1.len(), take_len);
    assert_eq!(s2.len(), take_len);
    assert!(s1.iter().all(|&v| (v - 0.25).abs() < 1e-6));
    assert!(s2.iter().all(|&v| (v - 0.50).abs() < 1e-6));

    // Select Main Take -> take_002, verify main.f32 updates, preview & delete.
    ctrl.set_main_take("take_002".to_string())
        .expect("set main take");
    let main_samples = read_f32_le_file(&loop_dir.join("main.f32"));
    assert!(main_samples.iter().all(|&v| (v - 0.50).abs() < 1e-6));

    let before_frames = fake_io.playback_frames().len();
    ctrl.start_take_preview("take_002".to_string())
        .expect("start take preview");
    wait_for(3_000, || fake_io.playback_frames().len() > before_frames);
    ctrl.stop_preview();

    ctrl.delete_take("take_001".to_string())
        .expect("delete take_001");
    assert_eq!(ctrl.snapshot().takes_summary.unwrap().takes.len(), 1);
    assert!(!loop_dir.join("take_001.f32").exists());

    ctrl.shutdown();
}

#[test]
fn e2e_save_error_propagation_for_metadata_and_take_writes() {
    let dir = TempDirGuard::new("save-errors-e2e");
    let (ctrl, fake_io, _settings) = setup_controller(
        dir.path(),
        "err-song",
        6.0,
        vec![
            Marker {
                time: 0.0,
                scene: 1,
                label: "A".to_string(),
            },
            Marker {
                time: 3.0,
                scene: 2,
                label: "B".to_string(),
            },
        ],
        &[("full", 110.0)],
    );
    wait_for(3_000, || ctrl.snapshot().layout.is_some());

    // Block takes/scene_01 with a regular file so take saving fails during capture.
    let takes_dir = dir.path().join("takes");
    fs::create_dir_all(&takes_dir).expect("mkdir takes");
    fs::write(takes_dir.join("scene_01"), b"blocker").expect("create blocker file");

    let total_frames = ctrl.snapshot().layout.unwrap().total_frames;
    fake_io.push_frames(vec![0.25f32; total_frames]);
    fake_io.push_eof();
    ctrl.start_capture(String::new()).expect("start capture");
    wait_for(5_000, || {
        !ctrl.snapshot().is_capturing && ctrl.snapshot().status_text.contains("failed to save")
    });
    assert!(
        ctrl.snapshot().status_text.contains("Stopped (0 saved;"),
        "status={}",
        ctrl.snapshot().status_text
    );
    assert!(
        ctrl.drain_events()
            .iter()
            .any(|e| matches!(e, RecordingControllerEvent::TakeSaveFailed))
    );

    // Block metronome.json with a directory so all metadata mutations fail and roll back.
    let met_path = dir.path().join("metronome.json");
    let _ = fs::remove_file(&met_path);
    fs::create_dir_all(&met_path).expect("create blocking metronome.json dir");

    let prev = ctrl.snapshot().selected_loop.unwrap();
    assert!(ctrl.set_recording_start(0.75).is_err());
    assert!(
        ctrl.snapshot()
            .status_text
            .contains("Failed to save Recording Start")
    );
    assert!(
        (ctrl.snapshot().selected_loop.unwrap().recording_start_s - prev.recording_start_s).abs()
            < f64::EPSILON
    );

    assert!(ctrl.set_bpm(155.0).is_err());
    assert!(
        ctrl.snapshot()
            .status_text
            .contains("Failed to save Recording Loop BPM")
    );
    assert!((ctrl.snapshot().selected_loop.unwrap().bpm - prev.bpm).abs() < f64::EPSILON);

    assert!(ctrl.update_window(0.0, 2.5, 6.0).is_err());
    assert!(
        ctrl.snapshot()
            .status_text
            .contains("Failed to save Recording Loop window")
    );

    assert!(ctrl.reset_defaults().is_err());
    assert!(
        ctrl.snapshot()
            .status_text
            .contains("Failed to reset Recording Loop defaults")
    );

    let prev_scene_1 = ctrl.snapshot().loops[1].target_scene;
    assert!(ctrl.group_loops(1, 0).is_err());
    assert_eq!(ctrl.snapshot().loops[1].target_scene, prev_scene_1);
    assert!(
        ctrl.snapshot()
            .status_text
            .contains("Failed to group Recording Loops")
    );

    ctrl.shutdown();
}

#[test]
fn e2e_generation_and_race_cancellation_discards_stale_decodes_and_close() {
    let dir = TempDirGuard::new("gen-cancel-e2e");
    let full_flac = dir.path().join("full.flac");
    let nobass_flac = dir.path().join("no_bass.flac");
    fs::write(&full_flac, b"fake").unwrap();
    fs::write(&nobass_flac, b"fake").unwrap();

    let inner = FakeAudioCodec::new();
    inner.insert_stereo_track(&full_flac, make_sine_stereo(12.0, 110.0), SR);
    inner.insert_stereo_track(&nobass_flac, make_sine_stereo(12.0, 220.0), SR);

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let gated = Arc::new(GatedCodec {
        inner,
        gate_path: full_flac.clone(),
        entered_tx: Mutex::new(Some(entered_tx)),
        release_rx: Mutex::new(Some(release_rx)),
    });

    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let ctrl = RecordingController::with_audio_io_and_codec(
        fake_io.clone(),
        fake_io,
        Arc::new(AudioMixSettings::default()),
        None,
        gated,
    );

    let mut mix_paths = BTreeMap::new();
    mix_paths.insert("full".to_string(), full_flac);
    mix_paths.insert("no_bass".to_string(), nobass_flac);

    ctrl.open_song(OpenSongRecordingRequest {
        seed: sample_seed(dir.path()),
        mix_paths,
        mix_mode: "full".to_string(),
    })
    .expect("open song");

    // Wait until decode of "full" is blocked inside GatedCodec.
    entered_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("full decode should start");

    // Switch to "no_bass" + loop 1 while "full" is still in flight.
    ctrl.set_mix_mode("no_bass".to_string());
    ctrl.select_loop(1, false).expect("select loop 1");
    wait_for(3_000, || {
        let s = ctrl.snapshot();
        s.selected_loop_idx == 1 && !s.is_decoding && s.layout.is_some()
    });

    // Release stale "full" decode and verify active state stays on "no_bass" loop 1.
    let _ = release_tx.send(());
    thread::sleep(Duration::from_millis(80));
    let snap = ctrl.snapshot();
    assert_eq!(snap.active_mix_mode, "no_bass");
    assert_eq!(snap.selected_loop_idx, 1);
    assert!(snap.layout.is_some());

    // Missing take returns explicit error.
    assert!(ctrl.start_take_preview("missing".to_string()).is_err());

    // close_session resets state cleanly.
    ctrl.close_session();
    let closed = ctrl.snapshot();
    assert!(closed.slug.is_none());
    assert!(closed.layout.is_none());
    assert!(!closed.is_decoding);
    assert!(!closed.is_capturing);

    ctrl.shutdown();
}

#[test]
fn injected_non_flac_window_decoder_is_invoked_and_errors_surface() {
    let dir = TempDirGuard::new("injected-decoder");
    let full_m4a = dir.path().join("full.m4a");
    fs::write(&full_m4a, b"fake-m4a").expect("write fake m4a");

    let codec = FakeAudioCodec::new();
    codec.insert_stereo_track(&full_m4a, make_sine_stereo(12.0, 140.0), SR);

    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let ctrl = RecordingController::with_audio_io_and_codec(
        fake_io.clone(),
        fake_io.clone(),
        Arc::new(AudioMixSettings::default()),
        None,
        Arc::new(codec),
    );

    let mut mix_paths = BTreeMap::new();
    mix_paths.insert("full".to_string(), full_m4a.clone());
    ctrl.open_song(OpenSongRecordingRequest {
        seed: sample_seed(dir.path()),
        mix_paths: mix_paths.clone(),
        mix_mode: "full".to_string(),
    })
    .expect("open non-flac song");
    wait_for(3_000, || ctrl.snapshot().padded_peaks.is_some());

    assert!(
        ctrl.drain_events()
            .iter()
            .any(|e| matches!(e, RecordingControllerEvent::LayoutReady))
    );
    let peaks = ctrl.snapshot().padded_peaks.expect("padded peaks");
    assert!(peaks.peaks.iter().any(|&p| p > 0.25));
    ctrl.shutdown();

    let err_codec = FakeAudioCodec::new();
    err_codec.insert_error(&full_m4a, "simulated decode boom");
    let err_ctrl = RecordingController::with_audio_io_and_codec(
        fake_io.clone(),
        fake_io,
        Arc::new(AudioMixSettings::default()),
        None,
        Arc::new(err_codec),
    );
    err_ctrl
        .open_song(OpenSongRecordingRequest {
            seed: sample_seed(dir.path()),
            mix_paths,
            mix_mode: "full".to_string(),
        })
        .expect("open song with failing decoder");
    wait_for(3_000, || {
        err_ctrl
            .snapshot()
            .status_text
            .contains("simulated decode boom")
    });
    assert!(
        err_ctrl
            .drain_events()
            .iter()
            .any(|e| matches!(e, RecordingControllerEvent::Error))
    );
    err_ctrl.shutdown();
}
