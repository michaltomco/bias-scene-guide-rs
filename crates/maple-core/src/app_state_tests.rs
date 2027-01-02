use super::*;
use crate::audio_codec::FakeAudioCodec;
use crate::audio_io::FakeAudioIo;
use crate::focusrite_control::FocusriteControl;
use crate::instrument_detection::FocusriteAlsaState;
use crate::practice_routine::Playlist;
use crate::toolbar_dropdowns::{DropdownContext, OverlayId};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let n = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "maple-app-state-{label}-{}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct FakeFocusrite;

impl FocusriteControl for FakeFocusrite {
    fn read_state(&self, _channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
        Ok(None)
    }
    fn enable_inst_and_air(&self, _channel: u8) -> Result<Option<FocusriteAlsaState>, String> {
        Ok(None)
    }
}

#[derive(Clone, Default)]
struct FakePlayer {
    log: Rc<RefCell<Vec<String>>>,
    pos_s: f64,
    transpose: i32,
}

impl PlayModePlayerAdapter for FakePlayer {
    fn load_song(
        &mut self,
        slug: &str,
        _tracks: BTreeMap<String, String>,
        _fallback_duration_s: f64,
    ) {
        self.log.borrow_mut().push(format!("load({slug})"));
    }
    fn runtime_snapshot(&self) -> crate::playback_coordinator::PlayerRuntimeSnapshot {
        crate::playback_coordinator::PlayerRuntimeSnapshot {
            pos_s: self.pos_s,
            mix_mode: "full".to_string(),
            volume: 100.0,
            transpose: self.transpose,
            ..Default::default()
        }
    }
    fn play(&mut self) -> Result<Option<f64>, String> {
        self.log.borrow_mut().push("play".to_string());
        Ok(Some(self.pos_s))
    }
    fn pause(&mut self) {
        self.log.borrow_mut().push("pause".to_string());
    }
    fn pause_at(&mut self, pos_s: f64) -> Option<f64> {
        self.pos_s = pos_s;
        self.log.borrow_mut().push(format!("pause_at({pos_s:.1})"));
        Some(pos_s)
    }
    fn seek(&mut self, pos_s: f64) -> Option<f64> {
        self.pos_s = pos_s;
        self.log.borrow_mut().push(format!("seek({pos_s:.1})"));
        Some(pos_s)
    }
    fn set_ab_loop(&mut self, start_s: f64, end_s: f64, seek: bool) -> Option<f64> {
        self.log
            .borrow_mut()
            .push(format!("ab_loop({start_s:.1},{end_s:.1},{seek})"));
        seek.then_some(start_s)
    }
    fn clear_ab_loop(&mut self, resume_if_paused: bool) {
        self.log
            .borrow_mut()
            .push(format!("clear_ab_loop({resume_if_paused})"));
    }
    fn set_mix(&mut self, mix_mode: &str) {
        self.log.borrow_mut().push(format!("mix({mix_mode})"));
    }
    fn set_volume(&mut self, volume: f64) {
        self.log.borrow_mut().push(format!("vol({volume:.0})"));
    }
    fn set_mute(&mut self, muted: bool) {
        self.log.borrow_mut().push(format!("mute({muted})"));
    }
    fn set_speed(&mut self, speed: f64) {
        self.log.borrow_mut().push(format!("speed({speed:.2})"));
    }
    fn set_transpose(&mut self, semitones: i32) {
        self.transpose = semitones;
        self.log
            .borrow_mut()
            .push(format!("transpose({semitones})"));
    }
}

fn seed_catalog_base(root: &std::path::Path) -> (std::path::PathBuf, serde_json::Value) {
    let songs_dir = root.join("songs");
    fs::create_dir_all(songs_dir.join("song-a")).expect("song-a dir");
    fs::create_dir_all(songs_dir.join("song-b")).expect("song-b dir");
    fs::write(songs_dir.join("song-a/full.wav"), b"stub").expect("full a");
    fs::write(songs_dir.join("song-a/no_bass.wav"), b"stub").expect("nb a");
    fs::write(songs_dir.join("song-a/no_guitar.wav"), b"stub").expect("ng a");
    fs::write(songs_dir.join("song-b/full.wav"), b"stub").expect("full b");

    let songs_json = serde_json::json!({
        "songs": [
            {
                "slug": "song-a",
                "title": "Song A",
                "duration": 180.0,
                "tracks": {
                    "full": "song-a/full.wav",
                    "no_bass": "song-a/no_bass.wav",
                    "no_guitar": "song-a/no_guitar.wav"
                }
            },
            {
                "slug": "song-b",
                "title": "Song B",
                "duration": 210.0,
                "tracks": {
                    "full": "song-b/full.wav"
                }
            }
        ]
    });
    (songs_dir, songs_json)
}

fn seed_catalog(root: &std::path::Path) -> SongCatalog {
    let (songs_dir, songs_json) = seed_catalog_base(root);
    let songs_file = root.join("songs.json");
    fs::write(
        &songs_file,
        serde_json::to_string_pretty(&songs_json).unwrap(),
    )
    .expect("write songs.json");
    SongCatalog::new(songs_file, songs_dir)
}

fn seed_catalog_with_tabs(
    root: &std::path::Path,
    preset_tab_parts: serde_json::Value,
) -> SongCatalog {
    let (songs_dir, mut songs_json) = seed_catalog_base(root);
    crate::tabs_session::write_minimal_gp_fixture(&songs_dir.join("song-a/tab.gp"));
    crate::tabs_session::write_minimal_gp_fixture(&songs_dir.join("song-b/tab.gp"));

    let songs = songs_json["songs"].as_array_mut().expect("songs array");
    songs[0]["tabs"] = serde_json::json!({
        "file": "song-a/tab.gp",
        "default_part": 0
    });
    songs[1]["tabs"] = serde_json::json!({
        "file": "song-b/tab.gp",
        "default_part": 1
    });
    songs_json["preset_tab_parts"] = preset_tab_parts;

    let songs_file = root.join("songs.json");
    fs::write(
        &songs_file,
        serde_json::to_string_pretty(&songs_json).unwrap(),
    )
    .expect("write songs.json");
    SongCatalog::new(songs_file, songs_dir)
}

fn make_headless_state_with_catalog(
    catalog: SongCatalog,
    codec: Arc<FakeAudioCodec>,
) -> (TempDir, AppState<FakePlayer>) {
    let tmp = TempDir::new("headless");
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let bias_library = BiasLibrarySnapshot {
        presets: vec![
            PresetInfo {
                name: "Bass Tone".to_string(),
                uuid: "bass-uuid".to_string(),
                bank: "AI Bass".to_string(),
            },
            PresetInfo {
                name: "Guitar Tone".to_string(),
                uuid: "guitar-uuid".to_string(),
                bank: "AI Guitar".to_string(),
            },
        ],
        active_scenes: HashMap::from([
            ("bass-uuid".to_string(), 2),
            ("guitar-uuid".to_string(), 3),
        ]),
    };
    let state = AppState::new_headless(HeadlessAppDeps {
        catalog,
        bias_library,
        capture_io: fake_io.clone(),
        playback_io: fake_io.clone(),
        instrument_audio: fake_io,
        codec,
        focusrite: Arc::new(FakeFocusrite),
        player: FakePlayer::default(),
        profiles_path: tmp.0.join("profiles.json"),
        di_port: String::new(),
        auto_switch: true,
    });
    (tmp, state)
}

fn make_headless_state_with_codec(
    root: &std::path::Path,
    codec: Arc<FakeAudioCodec>,
) -> (TempDir, AppState<FakePlayer>) {
    make_headless_state_with_catalog(seed_catalog(root), codec)
}

fn make_headless_state_with_tabs(
    root: &std::path::Path,
    preset_tab_parts: serde_json::Value,
) -> (TempDir, AppState<FakePlayer>) {
    let codec = Arc::new(FakeAudioCodec::with_default_duration_s(10.0));
    make_headless_state_with_catalog(seed_catalog_with_tabs(root, preset_tab_parts), codec)
}

fn active_part_summary(state: &AppState<FakePlayer>) -> Option<(usize, String)> {
    state
        .tabs_session
        .active_part()
        .map(|part| (part.index, part.name.clone()))
}

fn player_load_count(state: &AppState<FakePlayer>) -> usize {
    player_log(state)
        .iter()
        .filter(|call| call.starts_with("load("))
        .count()
}

fn make_headless_state(root: &std::path::Path) -> (TempDir, AppState<FakePlayer>) {
    let codec = Arc::new(FakeAudioCodec::with_default_duration_s(10.0));
    make_headless_state_with_codec(root, codec)
}

fn enter_test_lick(
    state: &mut AppState<FakePlayer>,
    id: &str,
    file: &str,
) -> crate::lick_library::Lick {
    let dir = state.licks.licks_dir().to_path_buf();
    fs::create_dir_all(&dir).expect("create licks dir");
    fs::write(dir.join(file), b"stub").expect("write stub lick");
    let lick = crate::lick_library::Lick {
        id: id.to_string(),
        title: format!("Lick {id}"),
        file: file.to_string(),
        duration_s: 4.0,
        created_at: "2027-01-01T00:00:00Z".to_string(),
        instrument: Some(crate::lick_library::LickInstrument::Bass),
        tuning: None,
        key: None,
        bpm: None,
        tags: Vec::new(),
        notes: String::new(),
        favorite: false,
        preset_uuid: None,
        preset_name: None,
        song_slug: None,
    };
    state
        .enter_lick_mode(&lick)
        .expect("enter_lick_mode should succeed");
    lick
}

#[test]
fn headless_song_switch_exits_lick_mode_and_closes_overlays() {
    let root = TempDir::new("switch-song");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = enter_test_lick(&mut state, "lick-1", "lick-1.wav");
    let _ = state
        .dropdowns
        .set_open(OverlayId::AudioMix, true, DropdownContext::default());
    assert!(state.dropdowns.is_open(OverlayId::AudioMix));

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: false,
        },
        NavigationOrigin::UserNavigation,
        false,
        false,
    );

    assert!(plan.ran);
    assert!(plan.exited_lick_mode);
    assert!(!state.in_lick_mode());
    assert_eq!(
        plan.loaded_song.as_ref().map(|s| s.slug.as_str()),
        Some("song-a")
    );
    assert_eq!(
        state.loaded_song.as_ref().map(|s| s.slug.as_str()),
        Some("song-a")
    );
    assert!(
        plan.dropdown_plan
            .as_ref()
            .unwrap()
            .to_close
            .contains(&OverlayId::AudioMix)
    );
    assert!(!state.dropdowns.is_open(OverlayId::AudioMix));
}

fn activate_song_default(state: &mut AppState<FakePlayer>, slug: &str) -> SongSwitchPlan {
    state.switch_song(
        slug,
        ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: false,
        },
        NavigationOrigin::UserNavigation,
        false,
        false,
    )
}

fn player_log(state: &AppState<FakePlayer>) -> Vec<String> {
    state.playback.engines().player.log.borrow().clone()
}

#[test]
fn headless_switching_from_song_a_to_song_b_loads_song_b_into_player() {
    let root = TempDir::new("switch-a-b");
    let (_tmp, mut state) = make_headless_state(&root.0);

    let _ = activate_song_default(&mut state, "song-a");
    let plan = activate_song_default(&mut state, "song-b");

    assert_eq!(plan.activation.kind, SongActivationKind::Switch);
    assert!(
        player_log(&state).iter().any(|c| c == "load(song-b)"),
        "player must receive a load of Song B, got {:?}",
        player_log(&state)
    );
    assert_eq!(
        state.loaded_song.as_ref().map(|s| s.slug.as_str()),
        Some("song-b")
    );
}

/// Puts the engines the previous **Song** owns into a live state: an open
/// **Recording Session**, a running silent **Count-In** on the Play-mode
/// metronome, a Tuner that muted BIAS FX 2, and a non-zero **Transpose**.
fn make_previous_song_live(state: &mut AppState<FakePlayer>, rec_dir: &std::path::Path) {
    use crate::audio_io::{InstrumentAudioState, InstrumentVolume};
    use crate::rec_controller::OpenSongRecordingRequest;
    use crate::rec_store::RecordingSeedInput;

    let song = state.setup_session.song().cloned().expect("active song");
    state
        .playback
        .engines()
        .recording
        .open_song(OpenSongRecordingRequest {
            seed: RecordingSeedInput {
                slug: song.slug.clone(),
                duration_s: song.duration,
                markers: Vec::new(),
                tab_timing: Default::default(),
                loop_range: None,
                max_scenes: Some(4),
                explicit_dir: Some(rec_dir.to_path_buf()),
            },
            mix_paths: BTreeMap::new(),
            mix_mode: "full".to_string(),
        })
        .expect("open Recording Session");
    assert_eq!(
        state
            .playback
            .engines()
            .recording
            .snapshot()
            .slug
            .as_deref(),
        Some(song.slug.as_str())
    );

    let plan = state.count_in_source().plan(20., 20., true, 1., None);
    state
        .playback
        .engines_mut()
        .metronome
        .start_loop_count_in(plan);
    assert!(state.playback.engines().metronome.is_count_in_active());
    assert!(state.playback.engines().metronome.is_running());

    state.tuner.open(String::new());
    assert!(
        state
            .tuner
            .on_bias_audio_state(&InstrumentAudioState::Available {
                id: 42,
                volume: InstrumentVolume {
                    percent: 100.0,
                    muted: false,
                },
            })
    );
    assert!(state.tuner.muted_bias());

    let _ = state
        .playback
        .handle(PlaybackIntent::SetTranspose { semitones: 3 });
    assert_eq!(state.playback.state().transpose, 3);
}

#[test]
fn headless_song_switch_tears_down_previous_song_and_loads_new_one() {
    let root = TempDir::new("switch-teardown");
    let (tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    make_previous_song_live(&mut state, &tmp.0.join("rec"));
    state.mix_inst = "drums".to_string();

    let plan = activate_song_default(&mut state, "song-b");

    let outcome = &plan.activation;
    assert_eq!(outcome.kind, SongActivationKind::Switch);
    assert!(player_log(&state).iter().any(|c| c == "load(song-b)"));
    assert_eq!(
        state.playback.engines().recording.snapshot().slug,
        None,
        "Recording Session of the previous Song must be closed"
    );
    let metronome = &state.playback.engines().metronome;
    assert!(!metronome.is_running(), "Play-mode metronome must stop");
    assert!(
        !metronome.is_count_in_active(),
        "Count-In must be cancelled"
    );
    assert!(!state.tuner.is_open());
    assert!(!state.tuner.muted_bias(), "BIAS FX 2 mute must be restored");
    assert!(outcome.tuner_restored_bias_mute);
    assert_eq!(state.playback.state().transpose, 0);
    assert!(
        player_log(&state).iter().any(|c| c == "transpose(0)"),
        "player must receive transpose(0) reset, got {:?}",
        player_log(&state)
    );
    assert_eq!(state.playback.state().duration_s, 210.0);
    assert_eq!(
        state.tabs_session.score().map(|s| s.title.as_str()),
        Some("Song B"),
        "Tabs must be reloaded for the new Song"
    );
    assert!(outcome.tabs_plan.is_some());
    assert_eq!(state.mix_inst, "bass");
    assert_eq!(
        state.loaded_song.as_ref().map(|s| s.slug.as_str()),
        Some("song-b")
    );
}

#[test]
fn headless_same_song_refresh_leaves_previous_song_engines_untouched() {
    let root = TempDir::new("refresh-untouched");
    let (tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    make_previous_song_live(&mut state, &tmp.0.join("rec"));
    let mut meta_only = state.setup_session.song().cloned().expect("song-a active");
    meta_only.default_inst = "guitar".to_string();

    let outcome = state.activate_loaded_song(&meta_only);

    assert_eq!(outcome.kind, SongActivationKind::Refresh);
    assert!(!outcome.tuner_restored_bias_mute);
    assert!(state.tuner.muted_bias());
    assert!(state.playback.engines().metronome.is_count_in_active());
    assert_eq!(
        state
            .playback
            .engines()
            .recording
            .snapshot()
            .slug
            .as_deref(),
        Some("song-a")
    );
    assert_eq!(state.playback.state().transpose, 3);
    state.playback.engines().metronome.stop();
}

#[test]
fn headless_reselecting_loaded_song_with_skip_if_same_is_noop() {
    let root = TempDir::new("reselect-skip");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let loads_before = player_log(&state)
        .iter()
        .filter(|c| c.starts_with("load("))
        .count();

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: true,
        },
        NavigationOrigin::UserNavigation,
        true,
        false,
    );

    assert!(!plan.ran);
    assert_eq!(plan.activation.kind, SongActivationKind::NotRun);
    let loads_after = player_log(&state)
        .iter()
        .filter(|c| c.starts_with("load("))
        .count();
    assert_eq!(loads_before, 1);
    assert_eq!(
        loads_after, 1,
        "re-selecting the loaded Song must not reload"
    );
}

#[test]
fn headless_activating_loaded_song_decides_switch_vs_refresh() {
    let root = TempDir::new("switch-vs-refresh");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let song_a = state.setup_session.song().cloned().expect("song-a active");

    let mut meta_only = song_a.clone();
    meta_only.default_inst = "guitar".to_string();
    let refresh = state.activate_loaded_song(&meta_only);
    assert_eq!(refresh.kind, SongActivationKind::Refresh);
    assert!(refresh.playback.is_none());

    let mut renamed = song_a.clone();
    renamed.title = "Song A (Remastered)".to_string();
    let mut longer = song_a.clone();
    longer.duration = 185.0;
    let mut fewer_mixes = song_a;
    fewer_mixes.tracks.remove("no_bass");
    for changed in [renamed, longer, fewer_mixes] {
        let outcome = state.activate_loaded_song(&changed);
        assert_eq!(outcome.kind, SongActivationKind::Switch);
        assert!(outcome.playback.is_some());
    }
    let loads = player_log(&state)
        .iter()
        .filter(|c| c.as_str() == "load(song-a)")
        .count();
    assert_eq!(loads, 4, "initial load plus one per identity change");
}

#[test]
fn headless_playlist_advance_steps_forward_and_backward() {
    let root = TempDir::new("playlist-advance");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let playlist = Playlist {
        id: "pl-1".to_string(),
        name: "Warmup".to_string(),
        song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
    };
    {
        let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
        let _ = state.session_mgr.start_playlist(&playlist, 0, &resolver);
    }

    let next = state.advance_active_session(1);
    assert!(next.refresh_dock);
    assert!(next.refresh_practice_hub_btn);
    assert!(next.routine_effects.is_empty());
    assert!(next.playlist_effects.iter().any(|e| matches!(
        e,
        PlaylistEffect::LoadSongAndPlay { song_slug, .. } if song_slug == "song-b"
    )));

    let prev = state.advance_active_session(-1);
    assert!(prev.refresh_dock);
    assert!(prev.playlist_effects.iter().any(|e| matches!(
        e,
        PlaylistEffect::LoadSongAndPlay { song_slug, .. } if song_slug == "song-a"
    )));
}

#[test]
fn headless_instrument_detection_switch_aligns_mix_and_tuning() {
    let root = TempDir::new("inst-switch");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = state.switch_song(
        "song-a",
        ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: false,
        },
        NavigationOrigin::UserNavigation,
        false,
        false,
    );
    let _ = state.playback.handle(PlaybackIntent::SwitchSong {
        song: crate::playback_coordinator::SongSnapshot {
            slug: "song-a".to_string(),
            duration_s: 180.0,
            available_mixes: vec![
                "full".to_string(),
                "no_bass".to_string(),
                "no_guitar".to_string(),
            ],
            scene_marker_times: Vec::new(),
            loops: Vec::new(),
        },
    });
    let _ = state.playback.handle(PlaybackIntent::SetAudioMix {
        mix_mode: "no_guitar".to_string(),
    });

    let bass_plan = state.apply_detected_instrument_switch(DetectedInstrument::Bass);
    assert_eq!(bass_plan.instrument, Some(DetectedInstrument::Bass));
    assert_eq!(bass_plan.next_mix_mode.as_deref(), Some("no_bass"));
    assert_eq!(bass_plan.next_tuning_midi, Some(vec![43, 38, 33, 28]));
    assert!(bass_plan.refresh_tabs_widgets);
    assert!(bass_plan.refresh_player_widgets);

    let _ = state.playback.handle(PlaybackIntent::SetAudioMix {
        mix_mode: "no_bass".to_string(),
    });
    let gtr_plan = state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
    assert_eq!(gtr_plan.instrument, Some(DetectedInstrument::Guitar));
    assert_eq!(gtr_plan.next_mix_mode.as_deref(), Some("no_guitar"));
    assert_eq!(
        gtr_plan.next_tuning_midi,
        Some(vec![64, 59, 55, 50, 45, 40])
    );
}

#[test]
fn headless_stop_take_preview_returns_outcome_without_gtk() {
    let root = TempDir::new("stop-preview");
    let (_tmp, mut state) = make_headless_state(&root.0);

    let outcome = state.stop_take_preview();
    assert!(outcome.error.is_none());
    assert!(!state.playback.state().owner.is_recording_active());
}

#[test]
fn headless_cross_tier_overlay_dismissal_closes_popovers_and_cancels_tasks() {
    let root = TempDir::new("overlay-dismiss");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let ctx = DropdownContext::default();

    // Opening cross-tier overlays closes any active toolbar popover.
    for cross_tier in [
        OverlayId::RecScenePicker,
        OverlayId::RecTabParts,
        OverlayId::Songs,
        OverlayId::SeparateAudioMixes,
    ] {
        let _ = state.dropdowns.set_open(OverlayId::AudioMix, true, ctx);
        assert!(state.dropdowns.is_open(OverlayId::AudioMix));

        let plan = state.dropdowns.set_open(cross_tier, true, ctx);
        assert!(
            plan.to_close.contains(&OverlayId::AudioMix),
            "opening {cross_tier:?} must close AudioMix popover"
        );
        assert!(!state.dropdowns.is_open(OverlayId::AudioMix));
        assert!(state.dropdowns.is_open(cross_tier));

        let _ = state.dropdowns.force_close_all();
    }

    // force_close_all() closes modal/sheet overlays so callers cancel background tasks.
    for modal in [
        OverlayId::InstrumentCalibration,
        OverlayId::SeparateAudioMixes,
        OverlayId::SessionSummary,
    ] {
        let _ = state.dropdowns.set_open(modal, true, ctx);
        assert!(state.dropdowns.is_open(modal));
        let plan = state.dropdowns.force_close_all();
        assert!(
            plan.to_close.contains(&modal),
            "force_close_all must close {modal:?}"
        );
        assert!(!state.dropdowns.is_open(modal));
    }

    // on_recording_started() closes blocked popovers and all modals.
    let _ = state.dropdowns.set_open(OverlayId::Tuner, true, ctx);
    let rec_tuner_plan = state.dropdowns.on_recording_started();
    assert!(rec_tuner_plan.to_close.contains(&OverlayId::Tuner));
    assert!(!state.dropdowns.is_open(OverlayId::Tuner));

    let _ = state
        .dropdowns
        .set_open(OverlayId::InstrumentCalibration, true, ctx);
    let rec_cal_plan = state.dropdowns.on_recording_started();
    assert!(
        rec_cal_plan
            .to_close
            .contains(&OverlayId::InstrumentCalibration)
    );
    assert!(!state.dropdowns.is_open(OverlayId::InstrumentCalibration));
}

#[test]
fn headless_playback_runtime_preemption_over_fake_audio_io() {
    use crate::playback_coordinator::{AudioOwner, LickPreviewRequest, RecallAuditionRequest};
    use std::sync::atomic::AtomicBool;

    let root = TempDir::new("playback-preempt");
    let lick_path = root.0.join("lick.wav");
    fs::write(&lick_path, b"stub").expect("write stub lick");
    let codec = Arc::new(FakeAudioCodec::with_default_duration_s(10.0));
    codec.insert_stereo_track(&lick_path, vec![0.0_f32; 960 * 2], 48_000);
    let (_tmp, mut state) = make_headless_state_with_codec(&root.0, codec);
    let _ = state.playback.handle(PlaybackIntent::SwitchSong {
        song: crate::playback_coordinator::SongSnapshot {
            slug: "song-a".to_string(),
            duration_s: 180.0,
            available_mixes: vec!["full".to_string(), "no_bass".to_string()],
            scene_marker_times: vec![10.0, 40.0],
            loops: Vec::new(),
        },
    });

    // Shared AudioMixSettings propagates directly via PlaybackRuntime.
    let vol_out = state
        .playback
        .handle(PlaybackIntent::SetVolume { volume: 65.0 });
    assert!(vol_out.error.is_none());
    assert_eq!(state.playback.state().volume, 65.0);

    let mute_out = state.playback.handle(PlaybackIntent::ToggleMute);
    assert!(mute_out.error.is_none());
    assert!(state.playback.state().muted);

    // Start a Lick preview via typed payload, then preempt with Recall audition.
    let lick_out = state
        .playback
        .handle(PlaybackIntent::StartLickPreview(LickPreviewRequest {
            lick_id: "lick-1".to_string(),
            path: lick_path,
            emit: Arc::new(|_| {}),
        }));
    assert!(
        lick_out.error.is_none(),
        "unexpected lick error: {:?}",
        lick_out.error
    );
    assert_eq!(state.playback.state().owner, AudioOwner::LickPreview);

    let recall_out =
        state
            .playback
            .handle(PlaybackIntent::StartRecallAudition(RecallAuditionRequest {
                samples: Arc::new(vec![0i16; 960]),
                cursor_frame: 0,
                loop_flag: Arc::new(AtomicBool::new(false)),
                bounds: Arc::new(Mutex::new((0, 480))),
                emit: Arc::new(|_| {}),
            }));
    assert!(recall_out.error.is_none());
    assert_eq!(state.playback.state().owner, AudioOwner::RecallAudition);

    // Explicit StopRecallAudition returns owner to Idle; SeekTo emits snap_pos.
    let stop_recall = state.playback.handle(PlaybackIntent::StopRecallAudition);
    assert!(stop_recall.error.is_none());
    assert_eq!(state.playback.state().owner, AudioOwner::Idle);

    let seek_out = state
        .playback
        .handle(PlaybackIntent::SeekTo { target_s: 12.5 });
    assert!(seek_out.error.is_none());
    assert_eq!(seek_out.snap_pos, Some(12.5));
}

#[test]
fn headless_instrument_switch_uses_setup_session_fallback_preset_and_retuning() {
    let root = TempDir::new("inst-fallback");
    let (_tmp, mut state) = make_headless_state(&root.0);
    // Seed per-instrument fallback presets on SetupSession.
    state
        .setup_session
        .set_last_preset_fallbacks("bass-uuid", "guitar-uuid");

    // Switch to song-b (no linked preset on song-b).
    let _ = state.switch_song(
        "song-b",
        ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: false,
        },
        NavigationOrigin::UserNavigation,
        false,
        false,
    );

    let bass_plan = state.apply_detected_instrument_switch(DetectedInstrument::Bass);
    assert_eq!(bass_plan.instrument, Some(DetectedInstrument::Bass));
    assert_eq!(state.setup_session.last_preset_bass_uuid(), "bass-uuid");
    assert_eq!(bass_plan.next_tuning_midi, Some(vec![43, 38, 33, 28]));

    let gtr_plan = state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
    assert_eq!(gtr_plan.instrument, Some(DetectedInstrument::Guitar));
    assert_eq!(state.setup_session.last_preset_guitar_uuid(), "guitar-uuid");
    assert_eq!(
        gtr_plan.next_tuning_midi,
        Some(vec![64, 59, 55, 50, 45, 40])
    );
}

#[test]
fn headless_unified_activation_oob_and_lick_teardown() {
    let root = TempDir::new("oob-lick");
    let (_tmp, mut state) = make_headless_state(&root.0);

    // Start a playlist session so we can verify OOB stop on user navigation.
    let playlist = Playlist {
        id: "pl-oob".to_string(),
        name: "Setlist".to_string(),
        song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
    };
    {
        let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
        let _ = state.session_mgr.start_playlist(&playlist, 0, &resolver);
    }
    assert!(matches!(
        state.session_mgr.active(),
        ActiveSession::Playlist(_)
    ));

    // In-band playlist advance keeps the playlist active.
    let adv = state.advance_active_session(1);
    assert!(adv.playlist_effects.iter().any(|e| matches!(
        e,
        PlaylistEffect::LoadSongAndPlay { song_slug, .. } if song_slug == "song-b"
    )));
    assert!(matches!(
        state.session_mgr.active(),
        ActiveSession::Playlist(p) if !p.is_stopped()
    ));

    // User-origin song/preset switch tears down Lick mode and notifies playlist OOB directly.
    let _ = enter_test_lick(&mut state, "lick-2", "lick-2.wav");
    let plan = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(PresetInfo {
            uuid: "bass-uuid".to_string(),
            name: "Bass Tone".to_string(),
            bank: "AI Bass".to_string(),
        }),
        NavigationOrigin::UserNavigation,
        true,
        false,
    );
    assert!(plan.ran);
    assert!(plan.oob_changed);
    assert!(plan.oob_close_queue);
    assert!(plan.exited_lick_mode);
    assert!(!state.in_lick_mode());
    assert!(matches!(
        state.session_mgr.active(),
        ActiveSession::Playlist(p) if p.is_stopped()
    ));
}

#[test]
fn headless_preset_only_change_refreshes_without_reload_or_teardown() {
    let root = TempDir::new("preset-only-refresh");
    let (tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    make_previous_song_live(&mut state, &tmp.0.join("rec"));
    let loads_before = player_log(&state)
        .iter()
        .filter(|c| c.starts_with("load("))
        .count();

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(PresetInfo {
            uuid: "guitar-uuid".to_string(),
            name: "Guitar Tone".to_string(),
            bank: "AI Guitar".to_string(),
        }),
        NavigationOrigin::UserNavigation,
        false,
        false,
    );

    assert!(plan.ran);
    assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
    assert!(
        plan.activation.tabs_plan.is_some(),
        "preset change must re-apply Tabs Part preference"
    );
    let loads_after = player_log(&state)
        .iter()
        .filter(|c| c.starts_with("load("))
        .count();
    assert_eq!(
        loads_after, loads_before,
        "changing only the Preset of the loaded Song must not reload the player"
    );
    assert_eq!(
        state
            .playback
            .engines()
            .recording
            .snapshot()
            .slug
            .as_deref(),
        Some("song-a"),
        "Recording Session must stay open on same-Song Preset switch"
    );
    assert!(
        state.playback.engines().metronome.is_count_in_active(),
        "Count-In / metronome must stay running on same-Song Preset switch"
    );
    assert!(
        state.tuner.muted_bias(),
        "Tuner BIAS mute must stay untouched on same-Song Preset switch"
    );
    assert!(!plan.activation.tuner_restored_bias_mute);
    assert_eq!(state.playback.state().transpose, 3);
    state.playback.engines().metronome.stop();
}

#[test]
fn headless_leaving_lick_mode_on_same_song_runs_full_switch() {
    let root = TempDir::new("lick-exit-same-song");
    let (tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    make_previous_song_live(&mut state, &tmp.0.join("rec"));
    let loads_before = player_log(&state)
        .iter()
        .filter(|c| c.starts_with("load("))
        .count();

    // Enter Lick mode via AppState (unifies LickSession, SetupSession, and PlaybackState).
    let _ = enter_test_lick(&mut state, "lick-3", "lick-3.wav");

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: false,
        },
        NavigationOrigin::UserNavigation,
        true,
        false,
    );

    assert!(plan.ran);
    assert!(plan.exited_lick_mode);
    assert!(!state.in_lick_mode());
    assert_eq!(
        plan.activation.kind,
        SongActivationKind::Switch,
        "leaving Lick mode onto the same Song must run a full Switch activation"
    );
    let loads_after = player_log(&state)
        .iter()
        .filter(|c| c.as_str() == "load(song-a)")
        .count();
    assert_eq!(loads_after, loads_before + 1);
    assert_eq!(state.playback.engines().recording.snapshot().slug, None);
    assert!(!state.playback.engines().metronome.is_running());
    assert!(!state.playback.engines().metronome.is_count_in_active());
    assert!(!state.tuner.is_open());
    assert!(!state.tuner.muted_bias());
    assert!(plan.activation.tuner_restored_bias_mute);
    assert_eq!(state.playback.state().transpose, 0);
}

#[test]
fn headless_playlist_advance_to_different_song_matches_manual_pick_teardown() {
    let root = TempDir::new("playlist-teardown");
    let (tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let playlist = Playlist {
        id: "pl-teardown".to_string(),
        name: "Set".to_string(),
        song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
    };
    {
        let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
        let _ = state.session_mgr.start_playlist(&playlist, 0, &resolver);
    }
    make_previous_song_live(&mut state, &tmp.0.join("rec"));

    let adv = state.advance_active_session(1);
    let next_slug = adv
        .playlist_effects
        .iter()
        .find_map(|e| match e {
            PlaylistEffect::LoadSongAndPlay { song_slug, .. } => Some(song_slug.clone()),
            _ => None,
        })
        .expect("playlist advance must emit LoadSongAndPlay for song-b");

    let plan = state.switch_song(
        &next_slug,
        ActivationTarget::ResolveSongDefault {
            prefer_current_if_linked: true,
        },
        NavigationOrigin::InBandRoutine,
        false,
        false,
    );

    assert!(plan.ran);
    assert_eq!(plan.activation.kind, SongActivationKind::Switch);
    assert!(player_log(&state).iter().any(|c| c == "load(song-b)"));
    assert_eq!(state.playback.engines().recording.snapshot().slug, None);
    assert!(!state.playback.engines().metronome.is_running());
    assert!(!state.playback.engines().metronome.is_count_in_active());
    assert!(!state.tuner.is_open());
    assert!(!state.tuner.muted_bias());
    assert!(plan.activation.tuner_restored_bias_mute);
    assert_eq!(state.playback.state().transpose, 0);
    assert_eq!(
        state.tabs_session.score().map(|s| s.title.as_str()),
        Some("Song B")
    );
    assert_eq!(
        state.loaded_song.as_ref().map(|s| s.slug.as_str()),
        Some("song-b")
    );
    assert!(
        matches!(state.session_mgr.active(), ActiveSession::Playlist(p) if !p.is_stopped()),
        "in-band Playlist advance must keep the Playlist active"
    );
}

#[test]
fn headless_instrument_detection_switch_uses_activation_for_refresh_and_switch() {
    let root = TempDir::new("inst-detect-activation");
    let (tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    make_previous_song_live(&mut state, &tmp.0.join("rec"));
    let loads_before = player_log(&state)
        .iter()
        .filter(|c| c.starts_with("load("))
        .count();

    // Same-Song Instrument Detection switch refreshes without reload or teardown.
    let refresh_plan = state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
    assert_eq!(refresh_plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        player_log(&state)
            .iter()
            .filter(|c| c.starts_with("load("))
            .count(),
        loads_before,
        "same-Song Instrument Detection switch must not reload player"
    );
    assert_eq!(
        state
            .playback
            .engines()
            .recording
            .snapshot()
            .slug
            .as_deref(),
        Some("song-a"),
        "same-Song Instrument Detection switch must keep Recording Session open"
    );

    // Exiting Lick mode via Instrument Detection runs a full Switch activation.
    let _ = enter_test_lick(&mut state, "lick-4", "lick-4.wav");
    let switch_plan = state.apply_detected_instrument_switch(DetectedInstrument::Bass);
    assert!(switch_plan.exited_lick_mode);
    assert_eq!(switch_plan.activation.kind, SongActivationKind::Switch);
    assert!(!state.in_lick_mode());
    assert_eq!(
        player_log(&state)
            .iter()
            .filter(|c| c.as_str() == "load(song-a)")
            .count(),
        loads_before + 1
    );
    assert_eq!(state.playback.engines().recording.snapshot().slug, None);
    assert!(!state.playback.engines().metronome.is_running());
    assert!(!state.playback.engines().metronome.is_count_in_active());
    assert!(!state.tuner.is_open());
    assert!(!state.tuner.muted_bias());
    assert!(switch_plan.activation.tuner_restored_bias_mute);
    assert_eq!(state.playback.state().transpose, 0);
}

#[test]
fn plan_practice_count_in_respects_toggle_silent_speed_and_fallback() {
    let root = TempDir::new("practice-ci-plan");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");

    // Disabled by default -> None.
    assert!(state.plan_practice_count_in(8.0, 1.0).is_none());

    // Enable Count-In with no real Tabs loaded -> common-time 4/4 at 120 BPM fallback.
    let _ = state.playback.handle(PlaybackIntent::ToggleCountIn);
    let plan = state
        .plan_practice_count_in(8.0, 1.0)
        .expect("count-in enabled");
    assert_eq!(plan.beats.len(), 4);
    assert_eq!(plan.mode, crate::count_in::CountInMode::PreRoll);
    assert_eq!(plan.duration_song_s, 2.0);
    assert_eq!(plan.total_frames, 96_000);

    // Speed scaling (0.5x doubles wall duration and frame count).
    let slow = state
        .plan_practice_count_in(8.0, 0.5)
        .expect("slow count-in");
    assert_eq!(slow.duration_song_s, 2.0);
    assert_eq!(slow.duration_wall_s, 4.0);
    assert_eq!(slow.total_frames, 192_000);

    // Silent Count-In preference propagates to the plan.
    let _ = state.playback.handle(PlaybackIntent::ToggleSilentCountIn);
    let silent = state
        .plan_practice_count_in(8.0, 1.0)
        .expect("silent count-in");
    assert_eq!(silent.mode, crate::count_in::CountInMode::Silent);
    assert!(!silent.auto_fallback_silent);
    assert_eq!(silent.pre_roll_start_s, 8.0);
}

#[test]
fn headless_initial_song_switch_resolves_tabs_part_or_default() {
    let root = TempDir::new("tabs-initial-switch");
    let (_tmp, mut state) = make_headless_state_with_tabs(
        &root.0,
        serde_json::json!({
            "song-a": {
                "bass-uuid": 1
            }
        }),
    );

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(PresetInfo {
            uuid: "bass-uuid".to_string(),
            name: "Bass Tone".to_string(),
            bank: "AI Bass".to_string(),
        }),
        NavigationOrigin::UserNavigation,
        false,
        false,
    );
    assert_eq!(plan.activation.kind, SongActivationKind::Switch);
    assert_eq!(
        active_part_summary(&state),
        Some((1, "Bass".to_string())),
        "initial Song switch must select the Preset's preferred Part"
    );
    assert_eq!(player_load_count(&state), 1);

    let plan = activate_song_default(&mut state, "song-b");
    assert_eq!(plan.activation.kind, SongActivationKind::Switch);
    assert_eq!(
        active_part_summary(&state),
        Some((1, "Bass".to_string())),
        "initial Song switch without preset_tab_parts must fall back to default_part"
    );
    assert_eq!(player_load_count(&state), 2);

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(PresetInfo {
            uuid: "guitar-uuid".to_string(),
            name: "Guitar Tone".to_string(),
            bank: "AI Guitar".to_string(),
        }),
        NavigationOrigin::UserNavigation,
        false,
        false,
    );
    assert_eq!(plan.activation.kind, SongActivationKind::Switch);
    assert_eq!(
        active_part_summary(&state),
        Some((0, "Lead Guitar".to_string())),
        "initial Song switch with unmapped Preset must fall back to default_part"
    );
    assert_eq!(player_load_count(&state), 3);
}

#[test]
fn headless_same_song_preset_refresh_switches_and_clears_tabs_part() {
    let root = TempDir::new("tabs-preset-refresh");
    let (_tmp, mut state) = make_headless_state_with_tabs(
        &root.0,
        serde_json::json!({
            "song-a": {
                "bass-uuid": 1,
                "guitar-uuid": 0
            }
        }),
    );
    let neutral_preset = PresetInfo {
        uuid: "neutral-uuid".to_string(),
        name: "Neutral Tone".to_string(),
        bank: "AI Guitar".to_string(),
    };
    state.bias_library.presets.push(neutral_preset.clone());

    let _ = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(PresetInfo {
            uuid: "bass-uuid".to_string(),
            name: "Bass Tone".to_string(),
            bank: "AI Bass".to_string(),
        }),
        NavigationOrigin::UserNavigation,
        false,
        false,
    );
    assert_eq!(active_part_summary(&state), Some((1, "Bass".to_string())));
    let loads_before = player_load_count(&state);
    assert_eq!(loads_before, 1);

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(PresetInfo {
            uuid: "guitar-uuid".to_string(),
            name: "Guitar Tone".to_string(),
            bank: "AI Guitar".to_string(),
        }),
        NavigationOrigin::UserNavigation,
        false,
        false,
    );
    assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        active_part_summary(&state),
        Some((0, "Lead Guitar".to_string())),
        "same-Song Preset refresh must switch to newly preferred Part"
    );
    assert_eq!(player_load_count(&state), loads_before);

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(PresetInfo {
            uuid: "bass-uuid".to_string(),
            name: "Bass Tone".to_string(),
            bank: "AI Bass".to_string(),
        }),
        NavigationOrigin::UserNavigation,
        false,
        false,
    );
    assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        active_part_summary(&state),
        Some((1, "Bass".to_string())),
        "same-Song Preset refresh must switch back to Bass preferred Part"
    );
    assert_eq!(player_load_count(&state), loads_before);

    let plan = state.switch_song(
        "song-a",
        ActivationTarget::StandalonePreset(neutral_preset),
        NavigationOrigin::UserNavigation,
        false,
        false,
    );
    assert_eq!(plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        active_part_summary(&state),
        Some((0, "Lead Guitar".to_string())),
        "same-Song Preset refresh to unmapped Preset must clear back to default_part"
    );
    assert_eq!(player_load_count(&state), loads_before);
}

#[test]
fn headless_instrument_detection_switch_updates_tabs_part_preferred_and_fallback() {
    // Preferred Part path: intentionally inverted mapping proves preset_tab_parts wins.
    let pref_root = TempDir::new("tabs-inst-detect-pref");
    let (_tmp, mut pref_state) = make_headless_state_with_tabs(
        &pref_root.0,
        serde_json::json!({
            "song-a": {
                "bass-uuid": 0,
                "guitar-uuid": 1
            }
        }),
    );
    pref_state
        .setup_session
        .set_last_preset_fallbacks("bass-uuid", "guitar-uuid");
    let _ = activate_song_default(&mut pref_state, "song-a");
    let pref_loads = player_load_count(&pref_state);

    let bass_plan = pref_state.apply_detected_instrument_switch(DetectedInstrument::Bass);
    assert_eq!(bass_plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        active_part_summary(&pref_state),
        Some((0, "Lead Guitar".to_string())),
        "Bass Instrument Detection switch must honor bass-uuid preferred Part"
    );
    assert_eq!(player_load_count(&pref_state), pref_loads);

    let gtr_plan = pref_state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
    assert_eq!(gtr_plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        active_part_summary(&pref_state),
        Some((1, "Bass".to_string())),
        "Guitar Instrument Detection switch must honor guitar-uuid preferred Part"
    );
    assert_eq!(player_load_count(&pref_state), pref_loads);

    // Fallback path: with no preset_tab_parts entry, Instrument name selects Part.
    let fallback_root = TempDir::new("tabs-inst-detect-fallback");
    let (_tmp, mut fallback_state) =
        make_headless_state_with_tabs(&fallback_root.0, serde_json::json!({}));
    let _ = activate_song_default(&mut fallback_state, "song-a");
    let fallback_loads = player_load_count(&fallback_state);

    let bass_plan = fallback_state.apply_detected_instrument_switch(DetectedInstrument::Bass);
    assert_eq!(bass_plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        active_part_summary(&fallback_state),
        Some((1, "Bass".to_string())),
        "Bass Instrument Detection without preset_tab_parts must fall back to Bass Part"
    );
    assert_eq!(player_load_count(&fallback_state), fallback_loads);

    let gtr_plan = fallback_state.apply_detected_instrument_switch(DetectedInstrument::Guitar);
    assert_eq!(gtr_plan.activation.kind, SongActivationKind::Refresh);
    assert_eq!(
        active_part_summary(&fallback_state),
        Some((0, "Lead Guitar".to_string())),
        "Guitar Instrument Detection without preset_tab_parts must fall back to Guitar Part"
    );
    assert_eq!(player_load_count(&fallback_state), fallback_loads);
}

#[test]
fn headless_reload_catalog_non_matching_slug_refreshes_catalog_only() {
    let root = TempDir::new("reload-non-matching");
    let (_tmp, mut state) = make_headless_state_with_tabs(&root.0, serde_json::json!({}));
    let _ = activate_song_default(&mut state, "song-a");
    let loads_before = player_load_count(&state);

    let plan = state.reload_catalog(Some("song-b"));
    assert!(plan.catalog_error.is_none());
    assert!(plan.refresh_songs_dialog);
    assert!(!plan.active_song_reloaded);
    assert!(!plan.active_song_removed);
    assert!(!plan.audio_reloaded);
    assert!(plan.tabs_plan.is_none());
    assert_eq!(player_load_count(&state), loads_before);
}

#[test]
fn headless_reload_catalog_attaches_tabs_updates_anchors_loops_and_markers() {
    let root = TempDir::new("reload-attach-tabs");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    assert!(!state.tabs_session.has_real_score());
    let loads_before = player_load_count(&state);

    // Copy/create a real minimal GP file for song-a using the same helper as seed_catalog_with_tabs.
    let tabs_root = TempDir::new("reload-gp-src");
    let _ = seed_catalog_with_tabs(&tabs_root.0, serde_json::json!({}));
    let src_gp = tabs_root.0.join("songs/song-a/tab.gp");
    let dst_gp = root.0.join("songs/song-a/tab.gp");
    fs::copy(&src_gp, &dst_gp).expect("copy gp fixture");

    let songs_file = root.0.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    json["songs"][0]["tabs"] = serde_json::json!({
        "file": "song-a/tab.gp",
        "default_part": 1,
        "offset": 0.25,
        "sync_anchors": [{ "bar": 1, "pass": 1, "time": 0.25 }]
    });
    json["songs"][0]["timelines"] = serde_json::json!({
        "bass": [{ "time": 12.0, "scene": 2, "label": "Chorus" }],
        "guitar": []
    });
    json["songs"][0]["loops"] = serde_json::json!([
        { "id": "loop-1", "name": "Intro", "start_s": 1.0, "end_s": 8.0 }
    ]);
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();

    let plan = state.reload_catalog(Some("song-a"));
    assert!(plan.catalog_error.is_none());
    assert!(plan.refresh_songs_dialog);
    assert!(plan.active_song_reloaded);
    assert!(!plan.active_song_removed);
    assert!(!plan.audio_reloaded);
    assert!(plan.tabs_plan.is_some());
    assert!(plan.playback.is_some());
    assert!(plan.refresh_player_widgets);
    assert!(plan.auto_btn_sensitive);
    assert_eq!(player_load_count(&state), loads_before);
    assert!(state.tabs_session.has_real_score());
    assert_eq!(active_part_summary(&state), Some((1, "Bass".to_string())));
    assert_eq!(state.setup_session.markers().len(), 1);
    assert!((state.setup_session.markers()[0].time - 12.0).abs() < 1e-6);
    assert_eq!(state.playback.state().loops.len(), 1);
    assert_eq!(state.playback.state().loops[0].id, "loop-1");
}

#[test]
fn headless_reload_catalog_handles_deleted_active_song_and_malformed_json() {
    let root = TempDir::new("reload-deleted-and-bad");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let songs_file = root.0.join("songs.json");

    // 1. Malformed songs.json -> no-op plan, existing state preserved.
    let valid_backup = fs::read_to_string(&songs_file).unwrap();
    fs::write(&songs_file, "{bad json").unwrap();
    let bad_plan = state.reload_catalog(None);
    assert!(bad_plan.catalog_error.is_some());
    assert!(!bad_plan.refresh_songs_dialog);
    assert!(!bad_plan.active_song_reloaded);
    assert!(!bad_plan.active_song_removed);
    assert_eq!(
        state.setup_session.song().map(|s| s.slug.as_str()),
        Some("song-a")
    );

    // 2. Deleted active song (removed from catalog and disk) -> graceful flag, no panic.
    let mut json: serde_json::Value = serde_json::from_str(&valid_backup).unwrap();
    json["songs"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["slug"] != "song-a");
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    fs::remove_dir_all(root.0.join("songs/song-a")).unwrap();

    let del_plan = state.reload_catalog(None);
    assert!(del_plan.catalog_error.is_none());
    assert!(del_plan.refresh_songs_dialog);
    assert!(!del_plan.active_song_reloaded);
    assert!(del_plan.active_song_removed);
    assert!(del_plan.tabs_plan.is_none());
    assert_eq!(
        state.setup_session.song().map(|s| s.slug.as_str()),
        Some("song-a")
    );
}

#[test]
fn headless_reload_catalog_reloads_audio_when_duration_changes() {
    let root = TempDir::new("reload-audio-change");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let loads_before = player_load_count(&state);

    let songs_file = root.0.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    json["songs"][0]["duration"] = serde_json::json!(245.5);
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();

    let plan = state.reload_catalog(None);
    assert!(plan.active_song_reloaded);
    assert!(plan.audio_reloaded);
    assert_eq!(player_load_count(&state), loads_before + 1);
    assert!((state.loaded_song.as_ref().unwrap().duration - 245.5).abs() < 1e-6);
}

#[test]
fn headless_reload_catalog_defers_during_practice_recording_and_flushes_on_stop() {
    let root = TempDir::new("reload-defer-rec");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let loads_before = player_load_count(&state);
    assert!(!state.has_pending_catalog_reload());

    // Update song-a markers, loops, and duration on disk.
    let songs_file = root.0.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    json["songs"][0]["duration"] = serde_json::json!(210.0);
    json["songs"][0]["timelines"] = serde_json::json!({
        "bass": [{ "time": 15.0, "scene": 2, "label": "Verse" }],
        "guitar": []
    });
    json["songs"][0]["loops"] = serde_json::json!([
        { "id": "rec-loop", "name": "Verse", "start_s": 10.0, "end_s": 20.0 }
    ]);
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();

    // Incoming reload while practice capture is active must defer without disturbing active song.
    let deferred = state.reload_catalog_with(Some("song-a"), true);
    assert!(deferred.catalog_error.is_none());
    assert!(deferred.refresh_songs_dialog);
    assert!(deferred.deferred_for_recording);
    assert!(!deferred.active_song_reloaded);
    assert!(!deferred.audio_reloaded);
    assert!(deferred.tabs_plan.is_none());
    assert!(deferred.playback.is_none());
    assert!(state.has_pending_catalog_reload());
    assert_eq!(player_load_count(&state), loads_before);
    assert!(state.setup_session.markers().is_empty());
    assert!(state.playback.state().loops.is_empty());

    // Flush while still capturing must remain pending and return None.
    assert!(state.flush_deferred_catalog_reload(true).is_none());
    assert!(state.has_pending_catalog_reload());

    // Once recording stops, flush applies the deferred reload including audio.
    let flushed = state
        .flush_deferred_catalog_reload(false)
        .expect("deferred reload should flush when recording stops");
    assert!(!flushed.deferred_for_recording);
    assert!(flushed.active_song_reloaded);
    assert!(flushed.audio_reloaded);
    assert!(!state.has_pending_catalog_reload());
    assert_eq!(player_load_count(&state), loads_before + 1);
    assert_eq!(state.setup_session.markers().len(), 1);
    assert!((state.setup_session.markers()[0].time - 15.0).abs() < 1e-6);
    assert_eq!(state.playback.state().loops.len(), 1);
    assert_eq!(state.playback.state().loops[0].id, "rec-loop");
    assert!((state.loaded_song.as_ref().unwrap().duration - 210.0).abs() < 1e-6);

    // Subsequent flush is a no-op.
    assert!(state.flush_deferred_catalog_reload(false).is_none());
}

#[test]
fn headless_reload_catalog_merges_multiple_deferred_slugs_safely() {
    let root = TempDir::new("reload-merge-slugs");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");

    // 1. Two reloads with the same slug stay scoped to that slug.
    let _ = state.reload_catalog_with(Some("song-b"), true);
    let _ = state.reload_catalog_with(Some("song-b"), true);
    let flushed_scoped = state
        .flush_deferred_catalog_reload(false)
        .expect("same-slug deferred reload should flush");
    assert!(!flushed_scoped.active_song_reloaded);
    assert!(flushed_scoped.refresh_songs_dialog);

    // 2. Two reloads with different slugs widen to None (reloads active song-a).
    let _ = state.reload_catalog_with(Some("song-b"), true);
    let _ = state.reload_catalog_with(Some("song-a"), true);
    let flushed_widened = state
        .flush_deferred_catalog_reload(false)
        .expect("differing-slug deferred reload should flush");
    assert!(flushed_widened.active_song_reloaded);

    // 3. A None reload combined with a scoped slug widens to None.
    let _ = state.reload_catalog_with(Some("song-b"), true);
    let _ = state.reload_catalog_with(None, true);
    let flushed_none = state
        .flush_deferred_catalog_reload(false)
        .expect("None-widened deferred reload should flush");
    assert!(flushed_none.active_song_reloaded);
}

#[test]
fn headless_reload_catalog_during_playback_preserves_audio_and_defers_audio_reload() {
    let root = TempDir::new("reload-during-playback");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");

    // Start playback and advance playhead so we can assert continuity.
    let _ = state
        .playback
        .handle(PlaybackIntent::SeekTo { target_s: 42.5 });
    let _ = state.playback.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert!(state.playback.state().playing);
    let loads_before = player_load_count(&state);
    let pos_before = state.playback.engines().player.runtime_snapshot().pos_s;

    // Modify metadata (markers, loops) AND audio-affecting field (duration).
    let songs_file = root.0.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    json["songs"][0]["duration"] = serde_json::json!(260.0);
    json["songs"][0]["timelines"] = serde_json::json!({
        "bass": [{ "time": 20.0, "scene": 2, "label": "Solo" }],
        "guitar": []
    });
    json["songs"][0]["loops"] = serde_json::json!([
        { "id": "pb-loop", "name": "Solo", "start_s": 18.0, "end_s": 30.0 }
    ]);
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();

    // Reload during playback refreshes non-disruptive metadata immediately,
    // keeps playing and playhead intact, and defers player.load_song.
    let plan = state.reload_catalog_with(Some("song-a"), false);
    assert!(plan.catalog_error.is_none());
    assert!(plan.refresh_songs_dialog);
    assert!(plan.active_song_reloaded);
    assert!(!plan.deferred_for_recording);
    assert!(!plan.audio_reloaded);
    assert!(plan.deferred_audio_reload);
    assert!(plan.tabs_plan.is_some());
    assert!(plan.playback.is_some());
    assert_eq!(player_load_count(&state), loads_before);
    assert!(state.playback.state().playing);
    assert!((state.playback.engines().player.runtime_snapshot().pos_s - pos_before).abs() < 1e-6);
    assert_eq!(state.setup_session.markers().len(), 1);
    assert!((state.setup_session.markers()[0].time - 20.0).abs() < 1e-6);
    assert_eq!(state.playback.state().loops.len(), 1);
    assert_eq!(state.playback.state().loops[0].id, "pb-loop");
    assert!(state.has_pending_catalog_reload());

    // Flushing while still playing must keep the audio reload deferred.
    assert!(state.flush_deferred_catalog_reload(false).is_none());
    assert_eq!(player_load_count(&state), loads_before);
    assert!(state.has_pending_catalog_reload());

    // Stop playback and flush -> deferred audio reload executes now.
    let _ = state.playback.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert!(!state.playback.state().playing);
    let flushed = state
        .flush_deferred_catalog_reload(false)
        .expect("deferred audio reload should flush when playback stops");
    assert!(flushed.audio_reloaded);
    assert!(!flushed.deferred_audio_reload);
    assert!(!state.has_pending_catalog_reload());
    assert_eq!(player_load_count(&state), loads_before + 1);
    assert!((state.loaded_song.as_ref().unwrap().duration - 260.0).abs() < 1e-6);
}

#[test]
fn headless_reload_catalog_deleted_active_song_preserves_playback_and_recording() {
    let root = TempDir::new("reload-deleted-live");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let _ = state.playback.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert!(state.playback.state().playing);
    let loads_before = player_load_count(&state);

    let songs_file = root.0.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    json["songs"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["slug"] != "song-a");
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    fs::remove_dir_all(root.0.join("songs/song-a")).unwrap();

    // 1. Deleted during active playback: no panic, playback stays running, catalog refreshed.
    let pb_del = state.reload_catalog_with(None, false);
    assert!(pb_del.catalog_error.is_none());
    assert!(pb_del.refresh_songs_dialog);
    assert!(!pb_del.active_song_reloaded);
    assert!(pb_del.active_song_removed);
    assert!(state.playback.state().playing);
    assert_eq!(player_load_count(&state), loads_before);
    assert_eq!(
        state.setup_session.song().map(|s| s.slug.as_str()),
        Some("song-a")
    );

    // 2. Deleted during live recording session: deferred safely, then handled gracefully on flush.
    let rec_del = state.reload_catalog_with(None, true);
    assert!(rec_del.catalog_error.is_none());
    assert!(rec_del.refresh_songs_dialog);
    assert!(rec_del.deferred_for_recording);
    assert!(!rec_del.active_song_reloaded);
    assert!(state.playback.state().playing);

    let flushed = state
        .flush_deferred_catalog_reload(false)
        .expect("deferred reload after recording should flush");
    assert!(flushed.active_song_removed);
    assert!(!flushed.active_song_reloaded);
    assert!(state.playback.state().playing);
    assert_eq!(
        state.setup_session.song().map(|s| s.slug.as_str()),
        Some("song-a")
    );
}

#[test]
fn headless_reload_catalog_refreshes_bias_library_from_source() {
    let root = TempDir::new("bias-source-refresh");
    let fake_io = Arc::new(FakeAudioIo::ready_bias());
    let initial = BiasLibrarySnapshot {
        presets: vec![PresetInfo {
            name: "Initial Tone".to_string(),
            uuid: "init-uuid".to_string(),
            bank: "AI Bass".to_string(),
        }],
        active_scenes: HashMap::from([("init-uuid".to_string(), 1)]),
    };
    let source = Arc::new(StaticBiasLibrarySource::new(initial.clone()));
    let mut state = AppState::new_headless_with_bias_source(
        HeadlessAppDeps {
            catalog: seed_catalog(&root.0),
            bias_library: initial,
            capture_io: fake_io.clone(),
            playback_io: fake_io.clone(),
            instrument_audio: fake_io,
            codec: Arc::new(FakeAudioCodec::with_default_duration_s(10.0)),
            focusrite: Arc::new(FakeFocusrite),
            player: FakePlayer::default(),
            profiles_path: root.0.join("profiles.json"),
            di_port: String::new(),
            auto_switch: true,
        },
        source.clone(),
    );

    source.replace(BiasLibrarySnapshot {
        presets: vec![PresetInfo {
            name: "Updated Tone".to_string(),
            uuid: "updated-uuid".to_string(),
            bank: "AI Guitar".to_string(),
        }],
        active_scenes: HashMap::from([("updated-uuid".to_string(), 4)]),
    });

    let plan = state.reload_catalog(None);
    assert!(plan.catalog_error.is_none());
    assert_eq!(state.bias_library.presets.len(), 1);
    assert_eq!(state.bias_library.presets[0].uuid, "updated-uuid");
    assert_eq!(state.bias_library.resolve_bias_scene("updated-uuid"), 4);
}

#[test]
fn headless_activate_loaded_song_resolves_coord_loops_against_tabs() {
    let root = TempDir::new("coord-loop-activate");
    let catalog = seed_catalog_with_tabs(&root.0, serde_json::json!({}));
    let songs_file = root.0.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    // Deliberately stale raw seconds (99.0..120.0) with valid measure coords.
    json["songs"][0]["loops"] = serde_json::json!([
        {
            "id": "coord-loop",
            "name": "Intro",
            "start_s": 99.0,
            "end_s": 120.0,
            "start_coord": { "bar": 1, "pass": 1, "beat": 1 },
            "end_coord": { "bar": 1, "pass": 1, "beat": 2 }
        }
    ]);
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    catalog.try_refresh().expect("refresh catalog");
    let (_tmp, mut state) = make_headless_state_with_catalog(
        catalog,
        Arc::new(FakeAudioCodec::with_default_duration_s(10.0)),
    );

    let song = state
        .catalog
        .load_song_by_slug("song-a", &state.bias_library.presets, "bass")
        .expect("song-a");
    let _ = state.activate_loaded_song(&song);

    let active_specs = state.active_loop_specs();
    assert_eq!(active_specs.len(), 1);
    assert_eq!(active_specs[0].id, "coord-loop");
    // Tab beat grid resolves measure 0 beat 0..1 away from stale raw 99.0..120.0.
    assert!(
        (active_specs[0].start_s - 99.0).abs() > 1.0,
        "expected tab-resolved start_s, got {}",
        active_specs[0].start_s
    );
    assert_eq!(state.playback.state().loops, active_specs);
}

#[test]
fn headless_active_song_loop_mutations_sync_catalog_setup_and_playback() {
    let root = TempDir::new("loop-mutations");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");

    // Add
    let item = crate::song_catalog::SavedLoop {
        id: String::new(),
        label: "Chorus".to_string(),
        start_s: 10.0,
        end_s: 20.0,
        start_coord: None,
        end_coord: None,
        mastery: crate::song_catalog::MasteryState::NotStarted,
        best_clean_speed_pct: None,
        practice_time_s: 0,
        last_practiced_at: None,
    };
    let added = state
        .add_active_song_loop(item, false)
        .expect("add loop should succeed");
    assert!(added.is_some(), "should return playback outcome");
    let loop_id = state.setup_session.song().unwrap().loops[0].id.clone();
    assert_eq!(state.catalog.song_loops("song-a").len(), 1);
    assert_eq!(state.playback.state().loops.len(), 1);
    assert_eq!(state.playback.state().loops[0].id, loop_id);

    // Update (nudge)
    let mut updated = state.setup_session.song().unwrap().loops[0].clone();
    updated.start_s = 12.0;
    updated.end_s = 22.0;
    let nudge_outcome = state
        .update_active_song_loop(updated, true)
        .expect("update loop should succeed");
    assert!(nudge_outcome.is_some());
    assert!((state.catalog.song_loops("song-a")[0].start_s - 12.0).abs() < 1e-6);
    assert!((state.setup_session.song().unwrap().loops[0].start_s - 12.0).abs() < 1e-6);
    assert!((state.playback.state().loops[0].start_s - 12.0).abs() < 1e-6);

    // Rename (empty or unchanged is no-op returning Ok(false))
    assert!(!state.rename_active_song_loop(&loop_id, "   ").unwrap());
    assert!(!state.rename_active_song_loop(&loop_id, "Chorus").unwrap());
    assert!(state.rename_active_song_loop(&loop_id, "Verse").unwrap());
    assert_eq!(state.catalog.song_loops("song-a")[0].label, "Verse");
    assert_eq!(state.setup_session.song().unwrap().loops[0].label, "Verse");

    // Cycle mastery on active song refreshes setup_session
    let (new_mastery, is_active) = state
        .cycle_loop_mastery("song-a", &loop_id)
        .expect("cycle mastery");
    assert!(is_active);
    assert_eq!(new_mastery, crate::song_catalog::MasteryState::InProgress);
    assert_eq!(
        state.setup_session.song().unwrap().loops[0].mastery,
        crate::song_catalog::MasteryState::InProgress
    );

    // Delete
    let del_outcome = state
        .delete_active_song_loop(&loop_id)
        .expect("delete loop");
    assert!(del_outcome.is_some());
    assert!(state.catalog.song_loops("song-a").is_empty());
    assert!(state.setup_session.song().unwrap().loops.is_empty());
    assert!(state.playback.state().loops.is_empty());
}

#[test]
fn headless_sync_after_setup_plan_updates_markers_and_tab_part() {
    let root = TempDir::new("sync-setup-plan");
    let (_tmp, mut state) = make_headless_state_with_tabs(&root.0, serde_json::json!({}));
    let _ = activate_song_default(&mut state, "song-a");

    let plan = SetupPlan {
        preferred_tab_part: Some(1),
        ..SetupPlan::default()
    };
    let outcome = state.sync_after_setup_plan(&plan);
    assert!(outcome.tabs_plan.is_some());
    assert_eq!(
        state.playback.state().scene_marker_times,
        state
            .setup_session
            .markers()
            .iter()
            .map(|m| m.time)
            .collect::<Vec<_>>()
    );
}

#[test]
fn headless_lick_mode_enter_exit_clear_and_ephemeral_loop() {
    let root = TempDir::new("lick-mode-full");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let _ = state.playback.handle(PlaybackIntent::SetAudioMix {
        mix_mode: "no_bass".to_string(),
    });
    let _ = state
        .playback
        .handle(PlaybackIntent::SeekTo { target_s: 25.0 });

    // Missing file rejected cleanly without entering Lick Mode.
    let missing = crate::lick_library::Lick {
        id: "missing".to_string(),
        title: "Missing".to_string(),
        file: "nope.wav".to_string(),
        duration_s: 2.0,
        created_at: "2027-01-01T00:00:00Z".to_string(),
        instrument: None,
        tuning: None,
        key: None,
        bpm: None,
        tags: Vec::new(),
        notes: String::new(),
        favorite: false,
        preset_uuid: None,
        preset_name: None,
        song_slug: None,
    };
    assert!(state.enter_lick_mode(&missing).is_err());
    assert!(!state.in_lick_mode());

    // Enter Lick Mode loads single-track audio and updates all state projections.
    let _lick = enter_test_lick(&mut state, "riff-1", "riff-1.wav");
    assert!(state.in_lick_mode());
    assert!(state.loaded_song.is_none());
    assert!(state.setup_session.in_lick_mode());
    assert!(state.playback.state().lick_mode);
    assert!(player_log(&state).contains(&"load(lick:riff-1)".to_string()));

    // Ephemeral A-B loop through AppState.
    state.playback.engines_mut().player.pos_s = 0.5;
    let _ = state.playback.handle(PlaybackIntent::SyncPlayerInit {
        pos_s: 0.5,
        duration_s: 4.0,
        playing: false,
        mix_mode: "full".to_string(),
        volume: 100.0,
        muted: false,
        transpose: 0,
    });
    assert!(state.lick_set_loop_a().is_none());
    assert_eq!(state.licks.ephemeral_loop_draft().mark_a, Some(0.5));
    let _ = state.playback.handle(PlaybackIntent::SyncPlayerInit {
        pos_s: 2.5,
        duration_s: 4.0,
        playing: false,
        mix_mode: "full".to_string(),
        volume: 100.0,
        muted: false,
        transpose: 0,
    });
    let _ = state.lick_set_loop_b();
    assert!(state.playback.state().loop_range.is_some());
    let _ = state.lick_clear_loop();
    assert!(state.playback.state().loop_range.is_none());

    // Exit restores return Song into FakePlayer, loaded_song, and mix_mode.
    let exit = state.exit_lick_mode_to_return_song();
    assert!(exit.restored_song);
    assert!(!state.in_lick_mode());
    assert!(!state.setup_session.in_lick_mode());
    assert!(!state.playback.state().lick_mode);
    assert_eq!(
        state.loaded_song.as_ref().map(|s| s.slug.as_str()),
        Some("song-a")
    );
    assert_eq!(state.playback.state().mix_mode, "no_bass");
    assert!(
        player_log(&state).ends_with(&["load(song-a)".to_string()])
            || player_log(&state)
                .iter()
                .filter(|c| c.as_str() == "load(song-a)")
                .count()
                >= 2
    );

    // Clear Lick Mode clears LickSession, SetupSession, and PlaybackState.
    let _ = enter_test_lick(&mut state, "riff-2", "riff-2.wav");
    assert!(state.in_lick_mode());
    let _ = state.clear_lick_mode();
    assert!(!state.in_lick_mode());
    assert!(!state.setup_session.in_lick_mode());
    assert!(!state.playback.state().lick_mode);
}

#[test]
fn headless_jump_to_repertoire_loop_avoids_toggle_off_and_preserves_count_in() {
    let root = TempDir::new("rep-jump-toggle");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = state.catalog.add_song_loop(
        "song-a",
        crate::song_catalog::SavedLoop {
            id: "lp-1".to_string(),
            label: "Verse".to_string(),
            start_s: 5.0,
            end_s: 15.0,
            start_coord: None,
            end_coord: None,
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        },
    );
    let _ = activate_song_default(&mut state, "song-a");

    // First jump selects & enables loop and starts playback.
    let _ = state.jump_to_repertoire_loop("song-a", "lp-1", 5.0);
    assert!(state.playback.state().loop_enabled);
    assert_eq!(
        state.playback.state().selected_loop_id.as_deref(),
        Some("lp-1")
    );
    assert!(state.playback.state().playing);

    // Pause, then jump to the SAME loop again: must NOT toggle the loop off!
    let _ = state.playback.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    assert!(!state.playback.state().playing);
    let _ = state.jump_to_repertoire_loop("song-a", "lp-1", 5.0);
    assert!(
        state.playback.state().loop_enabled,
        "jumping to the already-selected loop must not toggle it off"
    );
    assert_eq!(
        state.playback.state().selected_loop_id.as_deref(),
        Some("lp-1")
    );
    assert!(state.playback.state().playing);

    // With Count-In enabled, RuntimeOutcome::merge preserves start_count_in_at.
    let _ = state.playback.handle(PlaybackIntent::TogglePlay {
        practice_popover_open: false,
    });
    let _ = state.playback.handle(PlaybackIntent::ToggleCountIn);
    let ci_jump = state.jump_to_repertoire_loop("song-a", "lp-1", 5.0);
    assert!(
        ci_jump.playback.start_count_in_at.is_some(),
        "RuntimeOutcome::merge must preserve start_count_in_at"
    );
}

#[test]
fn headless_playlist_load_uses_lowercase_full_fallback_and_in_band_origin() {
    let root = TempDir::new("playlist-full-fallback");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    let _ = state.playback.handle(PlaybackIntent::SetAudioMix {
        mix_mode: "no_bass".to_string(),
    });
    assert_eq!(state.playback.state().mix_mode, "no_bass");

    // Start a Playlist so we can verify InBandRoutine does NOT stop it.
    let pl = Playlist {
        id: "pl-1".to_string(),
        name: "Gig".to_string(),
        song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
    };
    let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
    let _ = state.session_mgr.start_playlist(&pl, 0, &resolver);

    // song-b only has "full" (no "no_bass"); fallback MUST be lowercase "full".
    let out = state.load_playlist_song_and_play("song-b", true, true, true, true);
    assert!(out.switch_plan.ran);
    assert_eq!(
        state.playback.state().mix_mode,
        "full",
        "Playlist mix fallback must be canonical lowercase 'full'"
    );
    assert!(state.playback.state().playing);
    assert!(matches!(
        state.session_mgr.active(),
        ActiveSession::Playlist(p) if !p.is_stopped()
    ));
}

#[test]
fn headless_poll_sessions_and_routine_item_load_and_repertoire_jump() {
    let root = TempDir::new("routine-poll-jump");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = state.catalog.add_song_loop(
        "song-a",
        crate::song_catalog::SavedLoop {
            id: "lp-1".to_string(),
            label: "Intro".to_string(),
            start_s: 5.0,
            end_s: 15.0,
            start_coord: None,
            end_coord: None,
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        },
    );

    // Start a Playlist and verify poll_sessions fires EOF only on rising eof_seq edge.
    let pl = Playlist {
        id: "pl-eof".to_string(),
        name: "Set".to_string(),
        song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
    };
    let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
    let _ = state.session_mgr.start_playlist(&pl, 0, &resolver);
    let p0 = state.poll_sessions(0.1, 0);
    assert!(p0.playlist_effects.is_empty());
    let p1 = state.poll_sessions(0.1, 1);
    assert_eq!(p1.playlist_effects.len(), 1);
    let p1_dup = state.poll_sessions(0.1, 1);
    assert!(p1_dup.playlist_effects.is_empty());

    // Routine item load paused uses InBandRoutine origin (does not auto-pause).
    let rt = crate::practice_routine::PracticeRoutine {
        id: "rt-1".to_string(),
        name: "Daily".to_string(),
        items: vec![crate::practice_routine::RoutineItem {
            id: "i1".to_string(),
            target: RoutineItemTarget::Loop {
                song_slug: "song-a".to_string(),
                loop_id: "lp-1".to_string(),
                start_ramp: false,
            },
            target_duration_s: Some(60),
            note: String::new(),
            preset_override: None,
            fallback_title: None,
        }],
    };
    let resolver = SongCatalogResolver::new(&state.catalog, &state.bias_library.presets);
    let _ = state
        .session_mgr
        .start_routine(&rt, false, false, &resolver);
    let load_out = state.load_routine_item_paused(
        &RoutineItemTarget::Loop {
            song_slug: "song-a".to_string(),
            loop_id: "lp-1".to_string(),
            start_ramp: false,
        },
        None,
    );
    assert!(load_out.switch_plan.is_some());
    assert!(state.playback.state().loop_enabled);
    assert!(!state.playback.state().playing);
    assert!(matches!(
        state.session_mgr.active(),
        ActiveSession::Routine(r) if r.auto_pause_reasons().is_empty()
    ));

    // Repertoire jump switches to target loop and starts playback.
    let jump = state.jump_to_repertoire_loop("song-b", "missing-loop", 2.0);
    assert!(jump.switch_plan.is_some());
    assert!(state.playback.state().playing);
    assert_eq!(
        state.loaded_song.as_ref().map(|s| s.slug.as_str()),
        Some("song-b")
    );
}

#[test]
fn headless_refresh_play_metronome_beats_and_start_loop_count_in() {
    let root = TempDir::new("count-in-app-state");
    let (_tmp, mut state) = make_headless_state_with_tabs(&root.0, serde_json::json!({}));
    let _ = activate_song_default(&mut state, "song-a");

    state.refresh_play_metronome_beats();
    assert!(
        !state
            .playback
            .engines()
            .metronome
            .current_beats()
            .is_empty(),
        "refresh_play_metronome_beats should populate beat schedule"
    );

    let (mode, _tabs_plan) = state.start_loop_count_in(5.0);
    assert_eq!(mode, crate::count_in::CountInMode::PreRoll);
    assert!(state.playback.engines().metronome.is_count_in_active());
    state.playback.engines().metronome.stop();
}

#[test]
fn headless_practice_engine_tracks_sync_on_activate_reload_and_lick_exit() {
    let root = TempDir::new("practice-tracks-sync");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");
    {
        let eng = state
            .playback
            .engines()
            .practice
            .as_ref()
            .expect("eager practice engine");
        assert!(eng.has_backing_track("full"));
        assert!(eng.has_backing_track("no_bass"));
    }

    // Add a new Audio Mix to song-a and reload catalog -> tracks sync automatically.
    let songs_file = root.0.join("songs.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&songs_file).unwrap()).unwrap();
    let iso_path = root.0.join("songs/song-a/bass.wav");
    fs::write(&iso_path, b"stub").unwrap();
    json["songs"][0]["tracks"]["bass"] = serde_json::json!(iso_path);
    fs::write(&songs_file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    let plan = state.reload_catalog_with(Some("song-a"), false);
    assert!(plan.catalog_error.is_none());
    assert!(
        state
            .playback
            .engines()
            .practice
            .as_ref()
            .unwrap()
            .has_backing_track("bass")
    );

    // Switch to song-b, enter Lick Mode, exit back to song-b -> tracks match song-b.
    let _ = activate_song_default(&mut state, "song-b");
    let _ = enter_test_lick(&mut state, "pk-lick", "pk-lick.wav");
    let exit = state.exit_lick_mode_to_return_song();
    assert!(exit.restored_song);
    let eng = state.playback.engines().practice.as_ref().unwrap();
    assert!(eng.has_backing_track("full"));
    assert!(!eng.has_backing_track("no_bass"));
}

#[test]
fn headless_resolve_recall_context_song_and_lick_mode() {
    let root = TempDir::new("recall-context");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let _ = activate_song_default(&mut state, "song-a");

    let song_ctx = state.resolve_recall_context();
    assert_eq!(
        song_ctx.song.as_ref().map(|(s, _)| s.as_str()),
        Some("song-a")
    );

    let _ = enter_test_lick(&mut state, "rc-lick", "rc-lick.wav");
    let lick_ctx = state.resolve_recall_context();
    assert!(lick_ctx.song.is_none(), "Lick mode must not attribute Song");
    assert_eq!(
        lick_ctx.instrument,
        crate::lick_library::LickInstrument::Bass
    );
}

#[test]
fn headless_tabs_import_offset_part_and_remove_through_app_state() {
    let root = TempDir::new("tabs-orchestration");
    let (_tmp, mut state) = make_headless_state_with_tabs(&root.0, serde_json::json!({}));
    let _ = activate_song_default(&mut state, "song-a");

    // Offset commit clamps & rounds; nudge adds delta; snap aligns nearest edge.
    let (committed, _) = state
        .commit_active_tabs_offset(1.234)
        .expect("commit offset")
        .expect("active song");
    assert!((committed - 1.23).abs() < 1e-6);
    assert!((state.catalog.song_tabs_cfg("song-a").offset - 1.23).abs() < 1e-6);

    let (nudged, _) = state
        .nudge_active_tabs_offset(0.5)
        .expect("nudge offset")
        .expect("active song");
    assert!((nudged - 1.73).abs() < 1e-6);

    let (snapped, _) = state
        .snap_active_tabs_offset_for_slot(10.2, 10.0, 12.0)
        .expect("snap offset")
        .expect("active song");
    assert!((snapped - 1.93).abs() < 1e-6);

    // Part selection updates catalog & returns TabsUpdatePlan.
    let part_plan = state
        .select_active_tabs_part(1)
        .expect("select part")
        .expect("active song");
    assert!(part_plan.refresh_play_canvas_data || part_plan.refresh_play_canvas_pos);

    // Native tab import & removal both go through AppState.
    let new_gp = root.0.join("imported.gp");
    crate::tabs_session::write_minimal_gp_fixture(&new_gp);
    let _import_plan = state
        .import_native_tab("song-a", &new_gp)
        .expect("import native tab");

    let rm_plan = state
        .remove_active_song_tab_file()
        .expect("remove tab")
        .expect("active song");
    assert!(rm_plan.refresh_play_canvas_data || rm_plan.refresh_play_canvas_pos);
    assert!(state.catalog.song_tabs_cfg("song-a").file.is_empty());

    // Unified convertible tab import via AppState::import_tab_file + FakeTabConverter.
    struct FakeTabConverter;
    impl crate::tabs_sourcing::ExternalTabConverter for FakeTabConverter {
        fn converter_name(&self) -> &str {
            "fake"
        }
        fn is_available(&self) -> bool {
            true
        }
        fn convert_to_gp(
            &self,
            _src_path: &std::path::Path,
            out_dir: &std::path::Path,
        ) -> Result<std::path::PathBuf, crate::tabs_sourcing::TabConvertError> {
            let out = out_dir.join("converted.gp");
            crate::tabs_session::write_minimal_gp_fixture(&out);
            Ok(out)
        }
    }
    let fake_src = root.0.join("song.ptb");
    fs::write(&fake_src, b"stub").unwrap();
    state.tab_converter = Arc::new(FakeTabConverter);
    let _conv_plan = state
        .import_tab_file("song-a", &fake_src)
        .expect("convertible import via FakeTabConverter");
    assert!(!state.catalog.song_tabs_cfg("song-a").file.is_empty());
}

#[test]
fn app_state_metronome_volume_and_auto_unmute() {
    let root = TempDir::new("metro-unmute");
    let (_tmp, state) = make_headless_state(&root.0);

    state.audio_settings.set_click_muted(true);
    assert_eq!(state.set_metronome_volume_pct(0.4), 0);
    assert!(state.audio_settings.is_click_muted());

    assert_eq!(state.set_metronome_volume_pct(72.0), 72);
    assert!(!state.audio_settings.is_click_muted());
    assert_eq!(state.metronome_volume(), 72);

    assert_eq!(state.set_metronome_volume_pct(150.0), 100);
    assert_eq!(state.metronome_volume(), 100);
}

#[test]
fn app_state_device_config_shares_handles_and_propagates_di_port() {
    let root = TempDir::new("device-config");
    let (_tmp, mut state) = make_headless_state(&root.0);
    let shared_di = state.devices.rec_input_port_handle();
    let shared_sink = state.devices.bias_output_sink_handle();

    assert!(state.set_rec_input_port("Scarlett:capture_1".to_string(), true));
    assert_eq!(shared_di.lock().unwrap().as_str(), "Scarlett:capture_1");
    assert_eq!(state.devices.rec_input_port(), "Scarlett:capture_1");
    assert!(!state.set_rec_input_port("Scarlett:capture_1".to_string(), true));

    state.set_bias_output_sink("alsa_output.scarlett".to_string());
    assert_eq!(shared_sink.lock().unwrap().as_str(), "alsa_output.scarlett");
    assert_eq!(state.devices.bias_output_sink(), "alsa_output.scarlett");

    assert!(state.set_midi_output_port("Maple MIDI".to_string()));
    assert_eq!(state.devices.midi_output_port(), "Maple MIDI");
    assert!(!state.set_midi_output_port("Maple MIDI".to_string()));
}

#[test]
fn app_state_core_prefs_round_trip_preserves_ui_chrome() {
    use crate::click_audio::MetronomeSound;
    use crate::prefs::{HoverHelpDelay, PracticeHubTab, UserPrefs, load_prefs, save_prefs};
    use crate::repertoire::RepertoireSort;
    use crate::theme::ThemeMode;

    let root = TempDir::new("core-prefs-rt");
    let prefs_path = root.0.join("state.json");

    let (_tmp_src, mut src) = make_headless_state(&root.0);
    src.set_rec_input_port("Scarlett:capture_2".to_string(), false);
    src.set_bias_output_sink("alsa_output.test_sink".to_string());
    src.set_midi_output_port("Maple MIDI Out".to_string());
    src.set_metronome_volume_pct(42.0);
    src.audio_settings
        .set_metronome_sound(MetronomeSound::Cowbell);
    src.audio_settings.set_metronome_offset_ms(-35);
    src.playback.set_loop_count_in_prefs(true, true);
    src.routines.routine_cue_chime = false;
    src.routines.last_routine_id = "warmup-1".to_string();
    src.inst_detect.set_focusrite_auto(false);
    // Uncalibrated headless profile cannot enable live detection.
    assert!(!src.inst_detect.set_enabled(true));

    // Seed pure UI-chrome fields separately and confirm core export/apply leaves them intact.
    let mut disk = UserPrefs {
        card_width: 980,
        card_height: 640,
        theme_mode: ThemeMode::Light,
        hover_help_delay: HoverHelpDelay::TwoSeconds,
        hover_dropdowns: true,
        repertoire_sort: RepertoireSort::Title,
        practice_hub_tab: PracticeHubTab::Licks,
        ..UserPrefs::default()
    };
    disk.apply_core_prefs(&src.export_core_prefs());
    save_prefs(&prefs_path, &disk).expect("save prefs");

    let loaded = load_prefs(&prefs_path);
    assert_eq!(loaded.card_width, 980);
    assert_eq!(loaded.card_height, 640);
    assert_eq!(loaded.theme_mode, ThemeMode::Light);
    assert_eq!(loaded.hover_help_delay, HoverHelpDelay::TwoSeconds);
    assert!(loaded.hover_dropdowns);
    assert_eq!(loaded.repertoire_sort, RepertoireSort::Title);
    assert_eq!(loaded.practice_hub_tab, PracticeHubTab::Licks);

    let (_tmp_dst, mut dst) = make_headless_state(&root.0);
    dst.apply_core_prefs(&loaded.core_prefs(), true);
    assert_eq!(dst.devices.rec_input_port(), "Scarlett:capture_2");
    assert_eq!(dst.devices.bias_output_sink(), "alsa_output.test_sink");
    assert_eq!(dst.devices.midi_output_port(), "Maple MIDI Out");
    assert_eq!(dst.metronome_volume(), 42);
    assert_eq!(
        dst.audio_settings.metronome_sound(),
        MetronomeSound::Cowbell
    );
    assert_eq!(dst.audio_settings.metronome_offset_ms(), -35);
    assert!(dst.playback.state().loop_count_in);
    assert!(dst.playback.state().loop_silent_count_in);
    assert!(!dst.routines.routine_cue_chime);
    assert_eq!(dst.routines.last_routine_id, "warmup-1");
    assert!(!dst.inst_detect.snapshot().focusrite_auto_inst_air);
    assert!(!dst.inst_detect.snapshot().enabled);
}
