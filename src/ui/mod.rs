mod build_player;
mod css;
mod dropdowns;
mod edit_drawer;
mod looper;
mod practice_rec;
mod recording;
mod run;
mod songs_dialog;
mod stem_dialog;
mod tabs_drawer;
mod timeline;
mod transport;
mod tuner_view;

use build_player::*;
use css::*;
use dropdowns::*;
use edit_drawer::*;
use looper::*;
use practice_rec::*;
use recording::*;
use songs_dialog::*;
use stem_dialog::*;
use tabs_drawer::*;
use timeline::*;
use transport::*;
use tuner_view::*;

pub use run::run;

use crate::RecordLaunchRequest;
use crate::audio_settings::AudioMixSettings;
use crate::bias_library::{self, BiasLibrary};
use crate::gp_parser::{self, PlaybackSlot, SyncAnchor, TabScore};
use crate::hypr::{self, BiasWinState};
use crate::icons;
use crate::instrument_audio::{InstrumentAudioState, InstrumentAudioWorker, MAX_INSTRUMENT_PCT};
use crate::metronome::{self, PlayMetronome};
use crate::midi::{SwitchTarget, send_scene_midi, send_target};
use crate::mpv::MpvPlayer;
use crate::playback_coordinator::{
    AudioOwner, LoopSpec, PlaybackCoordinator, PlaybackEffect, PlaybackIntent, PlaybackPlan,
    PlaybackState, SpeedChangeSource,
};
use crate::prefs;
use crate::rec_audio::{self, PreparedSlotLayout, WaveformPeaks};
use crate::rec_engine::{LiveMixParams, LoopRecorderEngine, PreviewPlayer, RecEngineEvent};
use crate::rec_store::{self, RecordingLoop, RecordingSession};
use crate::setup_session::{ActiveSetup, SetupPlan, SetupSession};
use crate::song_catalog::{
    self, ALL_TRACK_MODES, Marker, SUPPORTED_TAB_EXTS, SavedLoop, SongCatalog, SongInfo,
    TIMELINE_INST_KEYS,
};
use crate::stems::{self, StemEvent, StemJobSpec, StemQuality, StemRunner, StemSource};
use crate::tab_view::{BeatPick, TabCanvas};
use crate::toolbar_dropdowns::{
    DROPDOWN_EDGE_PAD, DropdownAlign, DropdownContext, DropdownPlan, HOVER_CLOSE_DELAY_MS,
    ToolbarDropdown, ToolbarDropdownManager, compute_floating_dropdown_pos,
};
use crate::tuner::{DEFAULT_A4_HZ, MAX_A4_HZ, MIN_A4_HZ, NotePitch, TunerEngine, TunerUpdate};
use crate::util::{
    ctl_sock_path, fmt_offset, fmt_time, fmt_time_cs, mtime_secs, parse_offset, parse_time,
    songs_dir_path, songs_file_path, state_file_path,
};
use crate::waveform::{WaveformPlayMode, WaveformWidget};
use gtk4::cairo::Context;
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::gio;
use gtk4::glib::{self, ControlFlow, SourceId};
use gtk4::graphene::Point;
use gtk4::prelude::*;
use gtk4::{
    Adjustment, Align, Button, CenterBox, CheckButton, CssProvider, DragSource, DrawingArea,
    DropTarget, Entry, EventControllerFocus, EventControllerKey, EventControllerMotion,
    EventControllerScroll, EventControllerScrollFlags, FileDialog, FileFilter, GestureClick,
    GestureDrag, Label, Orientation, Overlay, PolicyType, ProgressBar, PropagationPhase, Scale,
    ScrolledWindow, SizeGroup, SizeGroupMode, SpinButton, Text, Widget, Window,
};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

thread_local! {
    static WATCH_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static INST_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static REC_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static IPC_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static STEM_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static TUNER_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

const TIMELINE_PAD: f64 = 5.5;
const BAR_Y: f64 = 5.5;
const BAR_H: f64 = 11.0;
const SEEK_STEP: f64 = 5.0;
const VOL_STEP: f64 = 5.0;
const LOOP_SPEED_STEP_PCT: f64 = 5.0;
const LOOP_NUDGE: f64 = 0.25;
const TAB_NUDGE: f64 = 0.05;
const EDIT_DROPDOWN_BASE_EXTRA_H: i32 = 100;
const EDIT_DROPDOWN_ROW_H: i32 = 30;
const EDIT_DROPDOWN_SET_BAR_H: i32 = 34;
const LOOPER_DROPDOWN_EXTRA_H: i32 = 234;
const WIDTH_PRESETS: [i32; 4] = [720, 860, 1040, 1260];
const HEIGHT_PRESETS: [i32; 4] = [480, 600, 720, 840];

const SCENE_COLORS: [(f64, f64, f64); 17] = [
    (0.24, 0.24, 0.24), // 0: inactive
    (0.92, 0.62, 0.14), // 1: amber     #eb9e24
    (0.88, 0.46, 0.34), // 2: coral     #e07557
    (0.36, 0.74, 0.72), // 3: teal      #5cbdb8
    (0.92, 0.34, 0.32), // 4: red       #eb5752
    (0.58, 0.78, 0.32), // 5: lime      #94c752
    (0.36, 0.58, 0.94), // 6: sky       #5c94f0
    (0.72, 0.48, 0.92), // 7: lavender  #b87aeb
    (0.94, 0.80, 0.26), // 8: yellow    #f0cc42
    (0.92, 0.44, 0.70), // 9: pink      #eb70b3
    (0.28, 0.82, 0.58), // 10: mint     #47d194
    (0.96, 0.54, 0.24), // 11: tangerine #f58a3d
    (0.50, 0.66, 0.86), // 12: steel    #80a8db
    (0.84, 0.66, 0.44), // 13: sand     #d6a870
    (0.54, 0.86, 0.88), // 14: aqua     #8adbdf
    (0.80, 0.40, 0.52), // 15: rose     #cc6685
    (0.66, 0.84, 0.58), // 16: sage     #a8d694
];

fn scene_color(scene: i32) -> (f64, f64, f64) {
    if (1..=song_catalog::MAX_SCENES).contains(&scene) {
        SCENE_COLORS[scene as usize]
    } else {
        SCENE_COLORS[0]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditScenePickerMode {
    InlineDots,
    GridBadge,
}

fn edit_scene_picker_mode(scene_capacity: i32) -> EditScenePickerMode {
    if scene_capacity > 4 {
        EditScenePickerMode::GridBadge
    } else {
        EditScenePickerMode::InlineDots
    }
}

fn edit_grid_coords(scene_num: i32) -> Option<(i32, i32)> {
    if !(1..=song_catalog::MAX_SCENES).contains(&scene_num) {
        return None;
    }
    let idx = scene_num - 1;
    Some((idx % 4, idx / 4))
}

fn edit_set_actions_visibility(has_matching_set: bool, diverged: bool) -> (bool, bool) {
    if !has_matching_set {
        (false, false)
    } else {
        (true, diverged)
    }
}

fn resolve_active_timeline_markers(
    song: &SongInfo,
    active_set: Option<&song_catalog::PresetSet>,
    inst: &str,
) -> Vec<Marker> {
    if let Some(set) = active_set
        && set.instrument == inst
    {
        return set.effective_timeline(&song.timelines).to_vec();
    }
    song.timelines.get(inst).to_vec()
}

fn edit_dropdown_extra_h(member_count: usize, show_set_bar: bool) -> i32 {
    let rows = member_count.clamp(1, song_catalog::MAX_PRESET_SET_MEMBERS) as i32;
    EDIT_DROPDOWN_BASE_EXTRA_H
        + (rows - 1) * EDIT_DROPDOWN_ROW_H
        + if show_set_bar {
            EDIT_DROPDOWN_SET_BAR_H
        } else {
            0
        }
}

fn hotkey_to_scene(key: Key, max_scenes: i32) -> Option<i32> {
    let sc = match key {
        Key::_1 => 1,
        Key::_2 => 2,
        Key::_3 => 3,
        Key::_4 => 4,
        Key::_5 => 5,
        Key::_6 => 6,
        Key::_7 => 7,
        Key::_8 => 8,
        Key::_9 => 9,
        Key::_0 => 10,
        Key::minus => 11,
        Key::equal => 12,
        _ => return None,
    };
    if sc <= max_scenes { Some(sc) } else { None }
}

fn scene_hotkey_label(scene: i32) -> Option<&'static str> {
    match scene {
        1 => Some("1"),
        2 => Some("2"),
        3 => Some("3"),
        4 => Some("4"),
        5 => Some("5"),
        6 => Some("6"),
        7 => Some("7"),
        8 => Some("8"),
        9 => Some("9"),
        10 => Some("0"),
        11 => Some("-"),
        12 => Some("="),
        _ => None,
    }
}

fn resolve_tab_part_key<'a>(
    active_set: Option<&'a song_catalog::PresetSet>,
    preset_uuid: &'a str,
) -> Option<&'a str> {
    if let Some(set) = active_set {
        Some(set.tab_part_key())
    } else if !preset_uuid.is_empty() {
        Some(preset_uuid)
    } else {
        None
    }
}

fn map_footswitch_scene(local_sc: i32, has_active_preset_set: bool) -> Option<i32> {
    if has_active_preset_set || !(1..=4).contains(&local_sc) {
        None
    } else {
        Some(local_sc)
    }
}

fn dispatch_scene_midi(sc: i32, target_opt: Option<SwitchTarget>) {
    if let Some(target) = target_opt {
        send_target(target);
    } else if (1..=4).contains(&sc) {
        send_scene_midi(sc);
    }
}

#[cfg(test)]
fn will_auto_switch_for_markers(auto_switch: bool, markers: &[Marker]) -> bool {
    auto_switch && !markers.is_empty()
}

fn build_rec_seed_input(
    song: &song_catalog::SongInfo,
    active_set: Option<&song_catalog::PresetSet>,
    inst: &str,
    tab_slots: &[PlaybackSlot],
    loop_range: Option<(f64, f64)>,
    max_scenes: Option<i32>,
    explicit_dir: Option<PathBuf>,
) -> rec_store::RecordingSeedInput {
    rec_store::RecordingSeedInput {
        slug: song.slug.clone(),
        duration_s: song.duration,
        markers: resolve_active_timeline_markers(song, active_set, inst),
        tab_slots: tab_slots.to_vec(),
        loop_range,
        max_scenes,
        explicit_dir,
    }
}

fn preset_set_scene_range_label(member_idx: usize) -> String {
    let start = member_idx * 4 + 1;
    format!("S{}–{}", start, start + 3)
}

#[cfg(test)]
fn reorder_preset_set_members(members: &mut [String], idx: usize, delta: isize) -> bool {
    if delta == 0 || idx >= members.len() {
        return false;
    }
    let target = idx as isize + delta;
    if target < 0 || target >= members.len() as isize {
        return false;
    }
    members.swap(idx, target as usize);
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabsLoadAction {
    Skip,
    RecomputeSlots,
    ParseFile,
}

type RawBackingCache = BTreeMap<(String, String), (Arc<Vec<f32>>, WaveformPeaks)>;

fn plan_song_tabs_load(
    force_reload: bool,
    has_score: bool,
    cached_key: Option<&(String, PathBuf, Option<u64>)>,
    next_key: &(String, PathBuf, Option<u64>),
) -> TabsLoadAction {
    if !force_reload && cached_key == Some(next_key) {
        return if has_score {
            TabsLoadAction::RecomputeSlots
        } else {
            TabsLoadAction::Skip
        };
    }
    TabsLoadAction::ParseFile
}

#[derive(Clone, Debug, PartialEq)]
struct TimelineLoopBrackets {
    inactive: Vec<(f64, f64)>,
    active: Option<(f64, f64)>,
}

fn resolve_timeline_loop_brackets(
    loop_enabled: bool,
    saved_loops: &[SavedLoop],
    selected_loop_id: Option<&str>,
    grid: Option<&metronome::BeatGrid>,
) -> TimelineLoopBrackets {
    if !loop_enabled {
        return TimelineLoopBrackets {
            inactive: Vec::new(),
            active: None,
        };
    }
    let mut inactive = Vec::new();
    let mut active = None;
    for l in saved_loops {
        let bounds = metronome::resolve_saved_loop_bounds(l, grid);
        if selected_loop_id == Some(l.id.as_str()) {
            active = Some(bounds);
        } else {
            inactive.push(bounds);
        }
    }
    TimelineLoopBrackets { inactive, active }
}

#[allow(dead_code)] // Retained until #102 removes legacy loop-wrap helpers.
fn armed_loop_check_pos(
    loop_enabled: bool,
    loop_count_in: bool,
    loop_range: Option<(f64, f64)>,
) -> Option<f64> {
    if loop_enabled && loop_count_in {
        loop_range.map(|(la, _)| la)
    } else {
        None
    }
}

fn has_coord_saved_loops(loops: &[SavedLoop]) -> bool {
    loops
        .iter()
        .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
}

fn should_resync_loop_after_reload(
    loops_changed: bool,
    tabs_changed: bool,
    loop_enabled: bool,
    has_selected_loop: bool,
) -> bool {
    loops_changed || (tabs_changed && loop_enabled && has_selected_loop)
}

fn resolve_count_in_start(
    fallback_start_s: f64,
    selected_loop: Option<&SavedLoop>,
    tab_grid: Option<&metronome::BeatGrid>,
) -> (f64, Option<(f64, f64)>) {
    if let Some(l) = selected_loop {
        let bounds = metronome::resolve_saved_loop_bounds(l, tab_grid);
        (bounds.0, Some(bounds))
    } else {
        (fallback_start_s, None)
    }
}

#[allow(dead_code)] // Retained until #102 removes legacy loop-wrap helpers.
fn should_wrap_loop_count_in(
    prev_pos: Option<f64>,
    audio_now: f64,
    snap_pos: f64,
    playing: bool,
    was_playing: bool,
    la: f64,
    lb: f64,
) -> bool {
    let Some(prev) = prev_pos else {
        return false;
    };
    if playing {
        prev < lb && audio_now >= lb - 0.04
    } else {
        let stop_floor = (lb - 0.5).max(la + 0.04);
        was_playing && prev >= la && prev < lb + 0.5 && snap_pos >= stop_floor
    }
}

#[derive(Clone, PartialEq)]
struct LayoutKey {
    slug: String,
    title: String,
    duration: f64,
    tracks: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TabLoopPick {
    Idle,
    PickStart,
    PickEnd {
        bar_num: i32,
        beat: usize,
        start_t: f64,
        end_t: f64,
    },
}

pub struct App {
    win: Window,
    main_loop: glib::MainLoop,
    player: MpvPlayer,
    catalog: SongCatalog,
    setup_session: SetupSession,
    layout: Option<LayoutKey>,
    size: (i32, i32),

    preset_uuid: String,
    preset_name: String,
    preset_bank: String,
    active_preset_set: Option<song_catalog::PresetSet>,
    active_preset_linked_slug: String,
    manual_slug: Option<String>,
    last_song: String,
    last_preset_uuid: String,
    last_preset_set_id: String,
    bias_state: BiasWinState,
    bias_launching: bool,
    launch_bias_on_start: bool,
    active_scene: Option<i32>,
    song: Option<SongInfo>,
    timeline_inst: String,
    mix_inst: String,
    markers: Vec<Marker>,

    cur_pos: f64,
    cur_dur: f64,
    cur_playing: bool,
    cur_mode: String,
    hover_x: Option<f64>,
    dragging: bool,
    drag_start_x: f64,
    auto_switch: bool,
    auto_last_key: Option<(String, i32, i32)>,

    songs_open: bool,
    songs_expand: Option<String>,
    nudge_timer: Option<SourceId>,
    card_width: i32,
    card_height: i32,
    app_settings_open: bool,
    syncing_width: bool,
    syncing_height: bool,
    width_save_timer: Option<SourceId>,
    dropdowns: ToolbarDropdownManager,
    dropdown_hover_timers: [Option<SourceId>; ToolbarDropdown::COUNT],
    loop_enabled: bool,
    loop_speed: f64,
    syncing_loop_speed: Cell<bool>,
    loop_count_in: bool,
    loop_silent_count_in: bool,
    loop_range: Option<(f64, f64)>,
    saved_loops: Vec<SavedLoop>,
    selected_loop_id: Option<String>,
    editing_loop_id: Option<String>,
    editing_loop_entry: Option<Entry>,
    last_loop_check_pos: Option<f64>,
    count_in_timer: Option<SourceId>,
    tabs_open: bool,
    tabs_settings_open: bool,
    tab_parts_open: bool,

    tab_score: Option<TabScore>,
    tab_score_key: Option<(String, PathBuf, Option<u64>)>,
    tab_base_slots: Vec<PlaybackSlot>,
    tab_slots: Vec<PlaybackSlot>,
    tab_part_idx: usize,
    tab_view_sig: Option<String>,
    tab_smooth_pos: f64,
    tab_smooth_frame_us: i64,
    tab_clock_rate: f64,
    anim_active: bool,
    tick_id: Option<SourceId>,

    // Widgets
    root_box: Option<gtk4::Box>,
    card_overlay: Option<Overlay>,
    player_overlay: Option<Overlay>,
    songs_btn: Option<Button>,
    bias_btn: Option<Button>,
    bias_icon: Option<DrawingArea>,
    bias_drawer: Option<gtk4::Box>,
    bias_power_btn: Option<Button>,
    bias_power_icon: Option<DrawingArea>,
    bias_win_btn: Option<Button>,
    bias_win_icon: Option<DrawingArea>,
    scene_semaphore_box: Option<gtk4::Box>,
    scene_btns: Vec<(i32, Button, DrawingArea)>,
    app_settings_btn: Option<Button>,
    app_settings_icon: Option<DrawingArea>,
    app_settings_drawer: Option<gtk4::Box>,
    width_scale: Option<Scale>,
    width_val_lbl: Option<Label>,
    width_preset_btns: Vec<(i32, Button)>,
    height_scale: Option<Scale>,
    height_val_lbl: Option<Label>,
    height_preset_btns: Vec<(i32, Button)>,
    songs_drawer: Option<gtk4::Box>,
    songs_scroll: Option<ScrolledWindow>,
    songs_rows_box: Option<gtk4::Box>,
    songs_link_box: Option<gtk4::Box>,
    songs_add_btn: Option<Button>,
    stem_runner: StemRunner,
    stem_emit: Option<Arc<dyn Fn(StemEvent) + Send + Sync>>,
    stem_running_slug: Option<String>,
    stem_progress: f64,
    stem_stage: String,
    stem_log_lines: Vec<String>,
    stem_last_finished: Option<(String, String, bool)>,
    stem_dialog: Option<StemDialogWidgets>,
    play_btn: Option<Button>,
    play_icon: Option<DrawingArea>,
    mode_btns: BTreeMap<String, Button>,
    mode_icons: BTreeMap<String, DrawingArea>,
    timeline: Option<DrawingArea>,
    tl_hover_lbl: Option<Label>,
    time_cur: Option<Label>,
    count_in_lbl: Option<Label>,
    time_tot: Option<Label>,
    vol_btn: Option<Button>,
    vol_icon: Option<DrawingArea>,
    vol_scale: Option<Scale>,
    vol_pct: Option<Label>,
    vol_box: Option<gtk4::Box>,
    sound_drawer: Option<gtk4::Box>,
    sound_play_mute_icon: Option<DrawingArea>,
    transpose_btn: Option<Button>,
    transpose_icon: Option<DrawingArea>,
    transpose_drawer: Option<gtk4::Box>,
    transpose_entry: Option<Entry>,
    transpose_minus_btn: Option<Button>,
    transpose_plus_btn: Option<Button>,
    inst_audio: InstrumentAudioWorker,
    inst_available: bool,
    inst_vol_pct: f64,
    inst_vol_muted: bool,
    syncing_inst_vol: bool,
    inst_vol_box: Option<gtk4::Box>,
    inst_vol_btn: Option<Button>,
    inst_vol_icon: Option<DrawingArea>,
    inst_vol_scale: Option<Scale>,
    inst_vol_pct_lbl: Option<Label>,
    auto_btn: Option<Button>,
    auto_icon: Option<DrawingArea>,
    edit_btn: Option<Button>,
    edit_icon: Option<DrawingArea>,
    edit_drawer: Option<gtk4::Box>,
    edit_scroll: Option<ScrolledWindow>,
    edit_rows_box: Option<gtk4::Box>,
    edit_sgs: Option<(SizeGroup, SizeGroup, SizeGroup)>,
    edit_picker_row: Option<usize>,
    edit_set_bar: Option<gtk4::Box>,
    edit_reset_btn: Option<Button>,
    edit_promote_btn: Option<Button>,
    edit_err_lbl: Option<Label>,
    loop_btn: Option<Button>,
    loop_icon: Option<DrawingArea>,
    loop_drawer: Option<gtk4::Box>,
    loop_scroll: Option<ScrolledWindow>,
    loop_rows_box: Option<gtk4::Box>,
    loop_power_btn: Option<Button>,
    loop_power_icon: Option<DrawingArea>,
    loop_count_in_btn: Option<Button>,
    loop_silent_count_in_btn: Option<Button>,
    loop_speed_row: Option<gtk4::Box>,
    loop_speed_scale: Option<Scale>,
    loop_speed_reset_btn: Option<Button>,
    loop_start_lbl: Option<Label>,
    loop_end_lbl: Option<Label>,
    loop_start_minus_btn: Option<Button>,
    loop_start_plus_btn: Option<Button>,
    loop_end_minus_btn: Option<Button>,
    loop_end_plus_btn: Option<Button>,
    loop_scene_box: Option<gtk4::Box>,
    loop_scene_row: Option<gtk4::Box>,
    tabs_btn: Option<Button>,
    tabs_icon: Option<DrawingArea>,
    tabs_drawer: Option<gtk4::Box>,
    tabs_scroll: Option<ScrolledWindow>,
    tab_canvas: Option<TabCanvas>,
    tab_part_btn: Option<Button>,
    tab_parts_box: Option<gtk4::Box>,
    tab_parts_list: Option<gtk4::Box>,
    tab_follow_btn: Option<Button>,
    tab_follow_icon: Option<DrawingArea>,
    tab_open_url_btn: Option<Button>,
    tab_setup_open_btn: Option<Button>,
    tab_url_entry: Option<Entry>,
    tab_url_setup_entry: Option<Entry>,
    tab_settings_btn: Option<Button>,
    tab_settings_icon: Option<DrawingArea>,
    tab_settings_box: Option<gtk4::Box>,
    tab_setup_box: Option<gtk4::Box>,
    tab_loaded_box: Option<gtk4::Box>,
    tab_unroll_btn: Option<Button>,
    tab_offset_entry: Option<Entry>,
    tab_anchors_box: Option<gtk4::Box>,
    tab_status_lbl: Option<Label>,
    tab_loop_pick: TabLoopPick,
    tab_loop_btn: Option<Button>,
    tab_loop_clear_btn: Option<Button>,

    // Recording state
    rec_input_port: String,
    rec_input_port_shared: Arc<Mutex<String>>,
    metronome_enabled: bool,
    metronome_volume: i32,
    metronome_sound: rec_audio::MetronomeSound,
    play_metro: PlayMetronome,
    audio_settings: Arc<AudioMixSettings>,
    rec_open: bool,
    rec_engine: LoopRecorderEngine,
    rec_preview: PreviewPlayer,
    rec_live: LiveMixParams,
    rec_emit: Option<Arc<dyn Fn(RecEngineEvent) + Send + Sync>>,
    rec_explicit_dir: Option<PathBuf>,
    rec_session: Option<RecordingSession>,
    rec_slot_idx: usize,
    rec_layout: Option<Arc<PreparedSlotLayout>>,
    rec_raw_backing_cache: RawBackingCache,
    rec_decode_gen: u64,
    rec_tabs_visible: bool,
    rec_mix_backing_preview: bool,
    rec_status_text: String,
    rec_failed_saves: usize,
    rec_last_save_error: Option<String>,
    rec_play_pos_s: Option<f64>,
    rec_play_pos_mono: Option<Instant>,
    rec_play_total_s: f64,
    rec_play_mode: WaveformPlayMode,
    rec_anim_active: bool,
    rec_di_peak_dbfs: f64,
    syncing_rec_controls: bool,
    rec_tab_parts_open: bool,

    // Recording widgets
    rec_btn: Option<Button>,
    rec_icon: Option<DrawingArea>,
    rec_drawer: Option<gtk4::Box>,
    rec_slot_pills_box: Option<gtk4::Box>,
    rec_slot_drop_zone: Option<gtk4::Box>,
    rec_start_entry: Option<Entry>,
    rec_end_entry: Option<Entry>,
    rec_nudge_btns: Vec<Button>,
    rec_tabs_toggle_btn: Option<Button>,
    rec_tabs_box: Option<gtk4::Box>,
    rec_tabs_scroll: Option<ScrolledWindow>,
    rec_tab_canvas: Option<TabCanvas>,
    rec_tab_part_btn: Option<Button>,
    rec_tab_parts_box: Option<gtk4::Box>,
    rec_tab_parts_list: Option<gtk4::Box>,
    rec_waveform: Option<WaveformWidget>,
    rec_status_lbl: Option<Label>,
    rec_record_btn: Option<Button>,
    rec_backing_btn: Option<Button>,
    rec_countin_chk: Option<CheckButton>,
    rec_bpm_spin: Option<SpinButton>,
    rec_reset_btn: Option<Button>,
    rec_meter: Option<ProgressBar>,
    rec_mix_prev_chk: Option<CheckButton>,
    rec_takes_scroll: Option<ScrolledWindow>,
    rec_takes_box: Option<gtk4::Box>,
    rec_port_entry: Option<Entry>,
    metro_btn: Option<Button>,
    metro_icon: Option<DrawingArea>,
    metro_drawer: Option<gtk4::Box>,
    metro_vol_row: Option<gtk4::Box>,
    metro_mute_icon: Option<DrawingArea>,
    metro_scale: Option<Scale>,
    metro_pct: Option<Label>,
    metro_preset_btns: Vec<(rec_audio::MetronomeSound, Button, DrawingArea)>,

    // Tuner state & widgets
    tuner_muted_bias: bool,
    tuner_a4_hz: f64,
    tuner_engine: TunerEngine,
    tuner_emit: Option<Arc<dyn Fn(TunerUpdate) + Send + Sync>>,
    tuner_pitch: Option<NotePitch>,
    tuner_active: bool,
    tuner_level: f32,
    tuner_error: Option<String>,
    tuner_btn: Option<Button>,
    tuner_icon: Option<DrawingArea>,
    tuner_drawer: Option<gtk4::Box>,
    tuner_canvas: Option<DrawingArea>,
    tuner_ref_lbl: Option<Label>,

    // Practice Recording state & widgets (Play-mode wet capture & self-review)
    playback_coord: PlaybackCoordinator,
    practice_latency_ms: i32,
    practice_audio_io: Arc<crate::audio_io::PipeWireAudioIo>,
    practice_wet_hub: crate::audio_io::WetAudioHub,
    practice_engine: Option<crate::practice_rec::PracticeRecEngine>,
    practice_engine_slug: String,
    practice_poll_timer: Option<SourceId>,
    practice_banner_override: Option<String>,
    practice_count_in_text: Option<String>,
    practice_error_msg: Option<String>,
    syncing_practice_ui: Rc<Cell<bool>>,
    practice_rec_btn: Option<Button>,
    practice_btn: Option<Button>,
    practice_drawer: Option<gtk4::Box>,
    practice_scope_chip: Option<Label>,
    practice_summary_lbl: Option<Label>,
    practice_bias_banner: Option<gtk4::Box>,
    practice_pass_pills_box: Option<gtk4::Box>,
    practice_new_pass_btn: Option<Button>,
    practice_clear_btn: Option<Button>,
    practice_empty_lbl: Option<Label>,
    practice_plots_box: Option<gtk4::Box>,
    practice_waveform_da: Option<DrawingArea>,
    practice_lollipop_da: Option<DrawingArea>,
    practice_overview_da: Option<DrawingArea>,
    practice_review_btn: Option<Button>,
    practice_solo_mix_btn: Option<Button>,
    practice_solo_both_btn: Option<Button>,
    practice_solo_rec_btn: Option<Button>,
    practice_mute_rec_btn: Option<Button>,
    practice_ab_mix_lbl: Option<Label>,
    practice_ab_scale: Option<Scale>,
    practice_lat_val_lbl: Option<Label>,
    practice_auto_lat_btn: Option<Button>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StemSourceMode {
    Url,
    LocalFile,
    Reseparate,
}

#[derive(Clone)]
struct StemDialogWidgets {
    win: Window,
    mode: Rc<Cell<StemSourceMode>>,
    quality: Rc<Cell<StemQuality>>,
    slug_manual: Rc<Cell<bool>>,
    syncing: Rc<Cell<bool>>,
    mode_url_btn: Button,
    mode_file_btn: Button,
    mode_resep_btn: Button,
    src_row: gtk4::Box,
    src_entry: Entry,
    browse_btn: Button,
    resep_info_lbl: Label,
    title_entry: Entry,
    slug_entry: Entry,
    qual_sota_btn: Button,
    qual_fast_btn: Button,
    status_lbl: Label,
    progress_bar: ProgressBar,
    log_scroll: ScrolledWindow,
    log_lbl: Label,
    load_btn: Button,
    cancel_btn: Button,
    start_btn: Button,
}

fn is_descendant(widget: Option<&Widget>, ancestor: Option<&Widget>) -> bool {
    let (Some(w), Some(anc)) = (widget, ancestor) else {
        return false;
    };
    let mut cur = Some(w.clone());
    while let Some(c) = cur {
        if &c == anc {
            return true;
        }
        cur = c.parent();
    }
    false
}

fn clear_box(bx: &gtk4::Box) {
    while let Some(ch) = bx.first_child() {
        bx.remove(&ch);
    }
}

fn attach_hold_repeat(
    btn: &Button,
    cb: Rc<dyn Fn()>,
    app: Rc<RefCell<App>>,
    active_check: impl Fn(&App) -> bool + 'static,
) {
    let gest = GestureClick::new();
    gest.set_button(1);
    gest.set_propagation_phase(PropagationPhase::Capture);
    let ac = Rc::new(active_check);
    let held = Rc::new(Cell::new(false));

    let app_p = app.clone();
    let cb_p = cb.clone();
    let ac_p = ac.clone();
    let held_p = held.clone();
    let btn_p = btn.clone();
    gest.connect_pressed(move |g, _n, _x, _y| {
        stop_nudge_repeat(&app_p);
        held_p.set(true);
        cb_p();
        if !held_p.get() || !g.is_active() {
            held_p.set(false);
            return;
        }
        let app_s = app_p.clone();
        let cb_s = cb_p.clone();
        let ac_s = ac_p.clone();
        let held_s = held_p.clone();
        let gest_s = g.clone();
        let btn_s = btn_p.clone();
        let tid = glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
            let alive = held_s.get() && gest_s.is_active() && btn_s.is_mapped() && {
                let a = app_s.borrow();
                a.song.is_some() && a.win.is_visible() && ac_s(&a)
            };
            if !alive {
                held_s.set(false);
                app_s.borrow_mut().nudge_timer = None;
                return;
            }
            cb_s();
            if !held_s.get() || !gest_s.is_active() {
                held_s.set(false);
                app_s.borrow_mut().nudge_timer = None;
                return;
            }
            let app_r = app_s.clone();
            let cb_r = cb_s.clone();
            let ac_r = ac_s.clone();
            let held_r = held_s.clone();
            let gest_r = gest_s.clone();
            let btn_r = btn_s.clone();
            let rt = glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                let alive = held_r.get() && gest_r.is_active() && btn_r.is_mapped() && {
                    let a = app_r.borrow();
                    a.song.is_some() && a.win.is_visible() && ac_r(&a)
                };
                if !alive {
                    held_r.set(false);
                    app_r.borrow_mut().nudge_timer = None;
                    return ControlFlow::Break;
                }
                cb_r();
                if !held_r.get() || !gest_r.is_active() {
                    held_r.set(false);
                    app_r.borrow_mut().nudge_timer = None;
                    return ControlFlow::Break;
                }
                ControlFlow::Continue
            });
            app_s.borrow_mut().nudge_timer = Some(rt);
        });
        app_p.borrow_mut().nudge_timer = Some(tid);
    });
    let (app_rel, held_rel) = (app.clone(), held.clone());
    gest.connect_released(move |_g, _n, _x, _y| {
        held_rel.set(false);
        stop_nudge_repeat(&app_rel);
    });
    let (app_can, held_can) = (app.clone(), held.clone());
    gest.connect_cancel(move |_g, _s| {
        held_can.set(false);
        stop_nudge_repeat(&app_can);
    });
    let (app_stp, held_stp) = (app.clone(), held.clone());
    gest.connect_stopped(move |_g| {
        held_stp.set(false);
        stop_nudge_repeat(&app_stp);
    });
    let (app_unp, held_unp) = (app.clone(), held.clone());
    gest.connect_unpaired_release(move |_g, _x, _y, _b, _s| {
        held_unp.set(false);
        stop_nudge_repeat(&app_unp);
    });
    btn.add_controller(gest);

    let mot = EventControllerMotion::new();
    let (app_lv, held_lv) = (app, held);
    mot.connect_leave(move |_m| {
        if held_lv.get() {
            held_lv.set(false);
            stop_nudge_repeat(&app_lv);
        }
    });
    btn.add_controller(mot);
}

fn stop_nudge_repeat(app: &Rc<RefCell<App>>) {
    if let Some(tid) = app.borrow_mut().nudge_timer.take() {
        tid.remove();
    }
}

fn refresh_bias_btn(a: &App) {
    if let Some(ref btn) = a.bias_btn {
        if a.dropdowns.is_pinned(ToolbarDropdown::BiasSound) {
            btn.add_css_class("bias-on");
        } else {
            btn.remove_css_class("bias-on");
        }
    }
    let running = a.bias_state != BiasWinState::Stopped;
    if let Some(ref pb) = a.bias_power_btn {
        if running {
            pb.add_css_class("bias-win-on");
        } else {
            pb.remove_css_class("bias-win-on");
        }
    }
    if let Some(ref pi) = a.bias_power_icon {
        pi.queue_draw();
    }
    if let Some(ref wb) = a.bias_win_btn {
        wb.set_sensitive(running);
        match a.bias_state {
            BiasWinState::Visible => {
                wb.add_css_class("bias-win-on");
            }
            BiasWinState::Hidden | BiasWinState::Stopped => {
                wb.remove_css_class("bias-win-on");
            }
        }
    }
    if let Some(ref wi) = a.bias_win_icon {
        wi.queue_draw();
    }
    if let Some(ref icon) = a.bias_icon {
        icon.queue_draw();
    }
}

fn refresh_scene_btns(a: &App) {
    let running = a.bias_state != BiasWinState::Stopped;
    for (_, btn, dot) in &a.scene_btns {
        btn.set_sensitive(running);
        dot.queue_draw();
    }
    if let Some(ref ic) = a.edit_icon {
        ic.queue_draw();
    }
}

impl App {
    fn active_rec_loop(&self) -> Option<RecordingLoop> {
        self.rec_session
            .as_ref()
            .and_then(|s| s.loop_at(self.rec_slot_idx))
    }

    fn active_member_count(&self) -> usize {
        self.active_preset_set
            .as_ref()
            .map(|s| {
                s.member_uuids
                    .len()
                    .clamp(1, song_catalog::MAX_PRESET_SET_MEMBERS)
            })
            .unwrap_or(1)
    }

    fn active_scene_capacity(&self) -> i32 {
        self.active_preset_set
            .as_ref()
            .map(|s| s.scene_count())
            .unwrap_or(4)
    }

    fn active_preset_set_for_timeline(&self) -> Option<&song_catalog::PresetSet> {
        self.active_preset_set
            .as_ref()
            .filter(|s| s.instrument == self.timeline_inst)
    }

    #[allow(dead_code)] // Legacy helper retained for #98 edit drawer migration.
    fn active_timeline_markers(&self) -> Vec<Marker> {
        let Some(ref s) = self.song else {
            return Vec::new();
        };
        resolve_active_timeline_markers(s, self.active_preset_set.as_ref(), &self.timeline_inst)
    }

    fn resolve_active_scene_target(&self, global_scene: i32) -> Option<SwitchTarget> {
        if let Some(ref set) = self.active_preset_set {
            set.resolve_scene(global_scene)
                .map(|(uuid, local_sc)| SwitchTarget {
                    preset_uuid: uuid.to_string(),
                    local_scene: Some(local_sc),
                })
        } else if !self.preset_uuid.is_empty() && (1..=4).contains(&global_scene) {
            Some(SwitchTarget {
                preset_uuid: self.preset_uuid.clone(),
                local_scene: Some(global_scene),
            })
        } else {
            None
        }
    }

    fn active_tab_part_key(&self) -> Option<String> {
        resolve_tab_part_key(self.active_preset_set.as_ref(), &self.preset_uuid)
            .map(|s| s.to_string())
    }

    fn resolve_active_bias_scene(&self) -> i32 {
        if let Some(ref set) = self.active_preset_set {
            let member_idx = self
                .active_scene
                .filter(|&s| (1..=set.scene_count()).contains(&s))
                .map(|s| ((s - 1) / 4) as usize)
                .unwrap_or(0);
            let uuid = set
                .member_uuids
                .get(member_idx)
                .or_else(|| set.member_uuids.first())
                .map(|s| s.as_str())
                .unwrap_or("");
            (member_idx as i32) * 4 + BiasLibrary::global().resolve_bias_scene(uuid)
        } else {
            BiasLibrary::global().resolve_bias_scene(&self.preset_uuid)
        }
    }

    fn run_setup_transition(
        &mut self,
        f: impl FnOnce(&mut SetupSession, &SongCatalog) -> SetupPlan,
    ) -> SetupPlan {
        let bias_running = self.bias_state != BiasWinState::Stopped;
        self.setup_session
            .sync_runtime_context(self.cur_pos, self.cur_playing, bias_running);
        f(&mut self.setup_session, &self.catalog)
    }

    fn sync_legacy_from_setup_session(&mut self) {
        match self.setup_session.active_setup().clone() {
            ActiveSetup::NoPreset => {
                self.active_preset_set = None;
                self.preset_uuid.clear();
                self.preset_name.clear();
                self.preset_bank.clear();
                self.active_preset_linked_slug.clear();
            }
            ActiveSetup::StandalonePreset {
                uuid,
                name,
                bank,
                linked_song_slug,
            } => {
                self.active_preset_set = None;
                self.preset_uuid = uuid;
                self.preset_name = name;
                self.preset_bank = bank;
                self.active_preset_linked_slug = linked_song_slug.unwrap_or_default();
            }
            ActiveSetup::PresetSet {
                set,
                member0_bank,
                linked_song_slug,
            } => {
                let member0_uuid = set.member_uuids.first().cloned().unwrap_or_default();
                let keep_member_uuid = if !self.preset_uuid.is_empty()
                    && set.member_uuids.iter().any(|u| u == &self.preset_uuid)
                {
                    self.preset_uuid.clone()
                } else {
                    member0_uuid
                };
                self.preset_name = set.label.clone();
                self.preset_bank = member0_bank;
                self.preset_uuid = keep_member_uuid;
                self.active_preset_linked_slug = linked_song_slug.unwrap_or_default();
                self.active_preset_set = Some(set);
            }
        }
        self.timeline_inst = self.setup_session.timeline_inst().to_string();
        self.markers = self.setup_session.markers().to_vec();
        self.active_scene = self.setup_session.active_scene();
        self.auto_switch = self.setup_session.auto_switch();
        self.auto_last_key = self.setup_session.auto_last_key().cloned();
    }
}

pub(super) fn execute_setup_plan(app: &Rc<RefCell<App>>, plan: SetupPlan) {
    let (
        reload_song_opt,
        rebuild_edit,
        rebuild_loops,
        refresh_tabs,
        rebuild_semaphore,
        refresh_scenes,
        refresh_player,
        midi_switch,
        edit_error,
        auto_btn_sensitive,
    ) = {
        let mut a = app.borrow_mut();
        a.sync_legacy_from_setup_session();
        if let Some(ref patch) = plan.prefs_patch {
            a.last_song = patch.last_song.clone();
            a.last_preset_uuid = patch.last_preset_uuid.clone();
            a.last_preset_set_id = patch.last_preset_set_id.clone();
            a.auto_switch = patch.auto_switch;
            save_current_prefs(&a);
        }
        let reload_song_opt = if plan.reload_song_audio_ui {
            plan.song_loaded.clone()
        } else {
            None
        };
        if reload_song_opt.is_none() {
            if let Some(song) = plan.song_loaded.clone() {
                a.song = Some(song);
            }
            if plan.rebuild_edit_rows {
                a.edit_picker_row = None;
            }
            if let Some(ref ab) = a.auto_btn {
                ab.set_sensitive(plan.auto_btn_sensitive);
            }
            if let Some(pi) = plan.preferred_tab_part {
                if let Some(ref sc) = a.tab_score
                    && pi < sc.parts.len()
                    && a.tab_part_idx != pi
                {
                    a.tab_part_idx = pi;
                    recompute_tab_slots(&mut a);
                }
            } else if plan.clear_tab_part_to_default {
                let default_pi = a.tab_score.as_ref().map(|score| {
                    a.song
                        .as_ref()
                        .and_then(|s| s.tabs.default_part)
                        .or_else(|| {
                            score
                                .parts
                                .iter()
                                .find(|p| p.name.to_ascii_lowercase().contains("bass"))
                                .map(|p| p.index)
                        })
                        .unwrap_or(0)
                        .min(score.parts.len().saturating_sub(1))
                });
                if let Some(pi) = default_pi
                    && a.tab_part_idx != pi
                {
                    a.tab_part_idx = pi;
                    recompute_tab_slots(&mut a);
                }
            }
            if plan.refresh_edit_set_bar {
                refresh_edit_set_bar(&a);
            }
        }
        (
            reload_song_opt,
            !plan.reload_song_audio_ui
                && plan.rebuild_edit_rows
                && a.dropdowns.is_open(ToolbarDropdown::Edit),
            !plan.reload_song_audio_ui
                && plan.rebuild_loop_rows
                && a.dropdowns.is_open(ToolbarDropdown::Looper),
            !plan.reload_song_audio_ui && plan.refresh_tabs_widgets && a.tabs_open,
            plan.rebuild_scene_semaphore,
            plan.refresh_scene_buttons,
            plan.refresh_player_widgets,
            plan.midi_switch,
            plan.edit_error,
            plan.auto_btn_sensitive,
        )
    };

    if let Some(info) = reload_song_opt {
        render_song_info(app, info, true, true, false);
        let mut a = app.borrow_mut();
        a.sync_legacy_from_setup_session();
        if let Some(ref ab) = a.auto_btn {
            ab.set_sensitive(auto_btn_sensitive);
        }
        refresh_edit_set_bar(&a);
    }
    if rebuild_edit {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
    }
    if rebuild_loops {
        rebuild_loop_rows(app);
    }
    if refresh_tabs {
        refresh_tabs_widgets(app);
    }
    if rebuild_semaphore {
        rebuild_scene_semaphore(app);
    }
    if let Some(target) = midi_switch {
        send_target(target);
    }
    if refresh_scenes {
        refresh_scene_btns(&app.borrow());
    }
    if refresh_player {
        refresh_player_widgets(&app.borrow());
    }
    if let Some(err) = edit_error {
        set_edit_error(&app.borrow(), Some(&err));
    }
}

fn rebuild_scene_semaphore(app: &Rc<RefCell<App>>) {
    let (sem_box_opt, cap, edit_open) = {
        let a = app.borrow();
        (
            a.scene_semaphore_box.clone(),
            a.active_scene_capacity(),
            a.dropdowns.is_open(ToolbarDropdown::Edit),
        )
    };
    let Some(sem_box) = sem_box_opt else {
        return;
    };
    clear_box(&sem_box);
    let mut scene_btns = Vec::new();
    let mut row_start = 1;
    while row_start <= cap {
        let row_end = (row_start + 3).min(cap);
        let row = gtk4::Box::new(Orientation::Horizontal, 4);
        row.add_css_class("scene-semaphore");
        row.set_halign(Align::Center);
        for sc in row_start..=row_end {
            let sb = Button::new();
            sb.add_css_class("scene-dot-btn");
            sb.set_focusable(false);
            sb.set_focus_on_click(false);
            let tip = match scene_hotkey_label(sc) {
                Some(hk) => format!("Switch BIAS FX 2 to Scene {} ({})", sc, hk),
                None => format!("Switch BIAS FX 2 to Scene {}", sc),
            };
            sb.set_tooltip_text(Some(&tip));
            let dot = DrawingArea::new();
            dot.set_content_width(24);
            dot.set_content_height(24);
            dot.set_halign(Align::Center);
            dot.set_valign(Align::Center);
            let app_di = app.clone();
            dot.set_draw_func(move |_da, cr, w, h| {
                let (running, selected) = {
                    let a = app_di.borrow();
                    let r = a.bias_state != BiasWinState::Stopped;
                    (r, r && a.active_scene == Some(sc))
                };
                icons::draw_numbered_scene_dot(
                    cr,
                    w as f64,
                    h as f64,
                    scene_color(sc),
                    sc,
                    selected,
                    running,
                );
            });
            sb.set_child(Some(&dot));
            let app_sc = app.clone();
            sb.connect_clicked(move |_| select_scene_manual(&app_sc, sc));
            row.append(&sb);
            scene_btns.push((sc, sb, dot));
        }
        sem_box.append(&row);
        row_start += 4;
    }
    let should_reposition = {
        let mut a = app.borrow_mut();
        a.scene_btns = scene_btns;
        refresh_scene_btns(&a);
        edit_open && a.dropdowns.is_open(ToolbarDropdown::Edit)
    };
    if should_reposition {
        position_toolbar_dropdown(&app.borrow(), ToolbarDropdown::Edit);
    }
}

fn select_scene_manual(app: &Rc<RefCell<App>>, scene_num: i32) {
    let dispatch = {
        let mut a = app.borrow_mut();
        if a.bias_state == BiasWinState::Stopped {
            return;
        }
        if !(1..=a.active_scene_capacity()).contains(&scene_num) {
            return;
        }
        a.active_scene = Some(scene_num);
        refresh_scene_btns(&a);
        a.resolve_active_scene_target(scene_num)
    };
    dispatch_scene_midi(scene_num, dispatch);
}

fn update_window_geometry(app: &Rc<RefCell<App>>) {
    let (
        win,
        ts_opt,
        td_opt,
        tl_box_opt,
        rd_opt,
        rts_opt,
        card_w,
        card_h,
        tabs_open,
        rec_open,
        tl_opt,
        tc_opt,
        rtc_opt,
    ) = {
        let mut a = app.borrow_mut();
        let card_w = a.card_width.clamp(prefs::MIN_CARD_W, prefs::MAX_CARD_W);
        let card_h = a.card_height.clamp(prefs::MIN_CARD_H, prefs::MAX_CARD_H);
        a.size = (card_w, card_h);
        (
            a.win.clone(),
            a.tabs_scroll.clone(),
            a.tabs_drawer.clone(),
            a.tab_loaded_box.clone(),
            a.rec_drawer.clone(),
            a.rec_takes_scroll.clone(),
            card_w,
            card_h,
            a.tabs_open,
            a.rec_open,
            a.timeline.clone(),
            a.tab_canvas.as_ref().map(|t| t.widget()),
            a.rec_tab_canvas.as_ref().map(|t| t.widget()),
        )
    };
    if let Some(rd) = rd_opt {
        rd.set_vexpand(rec_open);
    }
    if let Some(rts) = rts_opt {
        rts.set_propagate_natural_height(!rec_open);
        rts.set_vexpand(rec_open);
        rts.set_min_content_height(if rec_open { 90 } else { 0 });
    }
    if let Some(td) = td_opt {
        td.set_vexpand(tabs_open);
    }
    if let Some(tlb) = tl_box_opt {
        tlb.set_vexpand(tabs_open);
    }
    if let Some(ts) = ts_opt {
        ts.set_propagate_natural_height(false);
        ts.set_vexpand(tabs_open);
        ts.set_min_content_height(if tabs_open { 140 } else { 0 });
        ts.set_max_content_height(-1);
    }
    win.set_default_size(card_w, card_h);
    win.queue_resize();
    reposition_open_toolbar_dropdowns(&app.borrow());
    if let Some(tl) = tl_opt {
        tl.queue_draw();
    }
    if let Some(tc) = tc_opt {
        tc.queue_draw();
    }
    if let Some(rtc) = rtc_opt {
        rtc.queue_draw();
    }
}

fn cancel_width_save_timer(app: &Rc<RefCell<App>>) {
    if let Some(tid) = app.borrow_mut().width_save_timer.take() {
        tid.remove();
    }
}

fn flush_pending_save<T, F, G>(pending: &mut Option<T>, cancel: F, save: G) -> bool
where
    F: FnOnce(T),
    G: FnOnce(),
{
    if let Some(tid) = pending.take() {
        cancel(tid);
        save();
        true
    } else {
        false
    }
}

fn flush_prefs_save(app: &Rc<RefCell<App>>) {
    let mut had = app.borrow_mut().width_save_timer.take();
    flush_pending_save(
        &mut had,
        |tid| tid.remove(),
        || save_current_prefs(&app.borrow()),
    );
}

fn save_current_prefs(a: &App) {
    let state_file = state_file_path();
    let repertoire_sort = prefs::load_prefs(&state_file).repertoire_sort;
    if let Err(e) = prefs::save_prefs(
        &state_file,
        &prefs::UserPrefs {
            auto_switch: a.auto_switch,
            card_width: a.card_width,
            card_height: a.card_height,
            last_song: a.last_song.clone(),
            last_preset_uuid: a.last_preset_uuid.clone(),
            last_preset_set_id: a.last_preset_set_id.clone(),
            rec_input_port: a.rec_input_port.clone(),
            metronome_volume: a.metronome_volume,
            launch_bias_on_start: a.launch_bias_on_start,
            metronome_sound: a.metronome_sound,
            loop_count_in: a.loop_count_in,
            loop_silent_count_in: a.loop_silent_count_in,
            practice_latency_ms: a.practice_latency_ms,
            repertoire_sort,
        },
    ) {
        eprintln!("failed to save prefs to {}: {}", state_file.display(), e);
    }
}

fn schedule_prefs_save(app: &Rc<RefCell<App>>, save_now: bool) {
    cancel_width_save_timer(app);
    if save_now {
        save_current_prefs(&app.borrow());
    } else {
        let app_t = app.clone();
        let tid = glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
            let mut a = app_t.borrow_mut();
            a.width_save_timer = None;
            save_current_prefs(&a);
        });
        app.borrow_mut().width_save_timer = Some(tid);
    }
}

fn refresh_size_widgets(app: &Rc<RefCell<App>>) {
    let (w, h, wl_opt, ws_opt, w_presets, hl_opt, hs_opt, h_presets) = {
        let mut a = app.borrow_mut();
        a.syncing_width = true;
        a.syncing_height = true;
        (
            a.card_width,
            a.card_height,
            a.width_val_lbl.clone(),
            a.width_scale.clone(),
            a.width_preset_btns.clone(),
            a.height_val_lbl.clone(),
            a.height_scale.clone(),
            a.height_preset_btns.clone(),
        )
    };
    if let Some(lbl) = wl_opt {
        lbl.set_label(&format!("{} px", w));
    }
    if let Some(sc) = ws_opt
        && (sc.value() - w as f64).abs() > 0.5
    {
        sc.set_value(w as f64);
    }
    for (pw, btn) in w_presets {
        if pw == w {
            btn.add_css_class("width-preset-on");
        } else {
            btn.remove_css_class("width-preset-on");
        }
    }
    if let Some(lbl) = hl_opt {
        lbl.set_label(&format!("{} px", h));
    }
    if let Some(sc) = hs_opt
        && (sc.value() - h as f64).abs() > 0.5
    {
        sc.set_value(h as f64);
    }
    for (ph, btn) in h_presets {
        if ph == h {
            btn.add_css_class("width-preset-on");
        } else {
            btn.remove_css_class("width-preset-on");
        }
    }
    let mut a = app.borrow_mut();
    a.syncing_width = false;
    a.syncing_height = false;
}

fn set_card_width(app: &Rc<RefCell<App>>, new_w: i32, save_now: bool) {
    let snapped = ((new_w + 5) / 10 * 10).clamp(prefs::MIN_CARD_W, prefs::MAX_CARD_W);
    {
        let mut a = app.borrow_mut();
        a.card_width = snapped;
    }
    refresh_size_widgets(app);
    update_window_geometry(app);
    schedule_prefs_save(app, save_now);
}

fn set_card_height(app: &Rc<RefCell<App>>, new_h: i32, save_now: bool) {
    let snapped = ((new_h + 5) / 10 * 10).clamp(prefs::MIN_CARD_H, prefs::MAX_CARD_H);
    {
        let mut a = app.borrow_mut();
        a.card_height = snapped;
    }
    refresh_size_widgets(app);
    update_window_geometry(app);
    schedule_prefs_save(app, save_now);
}

fn set_app_settings_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        close_other_toolbar_dropdowns(app, None);
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        close_tab_popups(app);
        refresh_size_widgets(app);
    } else {
        stop_nudge_repeat(app);
        flush_prefs_save(app);
    }
    let (drawer_opt, btn_opt, icon_opt, ov_opt) = {
        let mut a = app.borrow_mut();
        a.app_settings_open = open;
        (
            a.app_settings_drawer.clone(),
            a.app_settings_btn.clone(),
            a.app_settings_icon.clone(),
            a.card_overlay.clone(),
        )
    };
    if let Some(drawer) = drawer_opt {
        if open && let (Some(ov), Some(btn)) = (ov_opt, btn_opt.as_ref()) {
            let top_y = btn
                .compute_point(&ov, &Point::new(0.0, btn.height() as f32))
                .map(|pt| (pt.y() as f64 + 4.0).round() as i32)
                .unwrap_or(44)
                .max(4);
            if drawer.margin_top() != top_y {
                drawer.set_margin_top(top_y);
            }
        }
        drawer.set_visible(open);
    }
    if let Some(btn) = btn_opt {
        if open {
            btn.add_css_class("app-settings-on");
        } else {
            btn.remove_css_class("app-settings-on");
        }
    }
    if let Some(icon) = icon_opt {
        icon.queue_draw();
    }
}

fn preset_connected_for_auto(a: &App) -> bool {
    if (a.active_preset_set.is_none() && a.preset_uuid.is_empty())
        || a.song.is_none()
        || a.markers.is_empty()
    {
        return false;
    }
    let slug = &a.song.as_ref().unwrap().slug;
    let linked = &a.active_preset_linked_slug == slug
        || (a.active_preset_set.is_none()
            && !a.preset_uuid.is_empty()
            && a.catalog
                .preset_linked_songs(&a.preset_uuid)
                .iter()
                .any(|s| s == slug));
    if !linked {
        return false;
    }
    let inst = a
        .active_preset_set
        .as_ref()
        .map(|s| s.instrument.as_str())
        .unwrap_or_else(|| song_catalog::infer_instrument_from_bank(&a.preset_bank));
    inst == a.timeline_inst
}

fn active_scene_at(markers: &[Marker], pos: f64) -> Option<(i32, i32)> {
    let mut best: Option<(i32, i32)> = None;
    for (idx, m) in markers.iter().enumerate() {
        if idx == 0 || m.time <= pos + 0.05 {
            best = Some((idx as i32, m.scene));
        } else {
            break;
        }
    }
    best
}

fn maybe_auto_switch(app: &Rc<RefCell<App>>, force: bool) {
    let send = {
        let mut a = app.borrow_mut();
        if !a.auto_switch || !preset_connected_for_auto(&a) {
            return;
        }
        if !force && !a.cur_playing {
            return;
        }
        let Some((idx, sc)) = active_scene_at(&a.markers, a.cur_pos) else {
            return;
        };
        if !(1..=a.active_scene_capacity()).contains(&sc) {
            return;
        }
        let slug = a.song.as_ref().unwrap().slug.clone();
        let key = (slug, idx, sc);
        if !force && a.auto_last_key.as_ref() == Some(&key) {
            return;
        }
        a.auto_last_key = Some(key);
        a.active_scene = Some(sc);
        refresh_scene_btns(&a);
        Some((sc, a.resolve_active_scene_target(sc)))
    };
    if let Some((sc, target_opt)) = send {
        dispatch_scene_midi(sc, target_opt);
    }
}

fn effective_playback_speed(loop_enabled: bool, loop_speed: f64) -> f64 {
    if loop_enabled {
        crate::mpv::clamp_speed(loop_speed)
    } else {
        crate::mpv::DEFAULT_SPEED
    }
}

fn snap_tab_clock(a: &mut App, pos: Option<f64>) {
    a.tab_smooth_pos = pos.unwrap_or(a.cur_pos);
    a.tab_smooth_frame_us = 0;
    a.tab_clock_rate = a.player.speed();
}

fn refresh_tab_canvas_pos(a: &App, interpolated: bool) {
    let Some(ref tc) = a.tab_canvas else {
        return;
    };
    if !a.tabs_open || a.tab_score.is_none() {
        return;
    }
    let mut pos = if interpolated {
        a.tab_smooth_pos
    } else {
        a.cur_pos
    };
    let in_preroll =
        a.play_metro.active_count_in_mode() == Some(metronome::LoopCountInMode::PreRoll);
    if let (Some((la, lb)), false) = (a.loop_range, in_preroll) {
        pos = pos.clamp(la, (lb - 0.005).max(la));
    } else {
        let dur = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        if dur > 0.0 {
            pos = pos.clamp(0.0, dur);
        }
    }
    tc.set_state(pos);
}

fn ensure_tab_anim(app: &Rc<RefCell<App>>) {
    let tc_opt = {
        let mut a = app.borrow_mut();
        if a.anim_active
            || !a.tabs_open
            || !a.cur_playing
            || !a.win.is_visible()
            || a.tab_score.is_none()
        {
            return;
        }
        a.anim_active = true;
        a.tab_canvas.as_ref().map(|tc| tc.widget())
    };
    if let Some(widget) = tc_opt {
        let app_c = app.clone();
        widget.add_tick_callback(move |_w, fc| {
            let mut a = app_c.borrow_mut();
            if !a.anim_active
                || !a.tabs_open
                || !a.cur_playing
                || !a.win.is_visible()
                || a.tab_score.is_none()
            {
                a.anim_active = false;
                a.tab_smooth_frame_us = 0;
                a.tab_clock_rate = 1.0;
                return ControlFlow::Break;
            }
            let ft_us = fc.frame_time();
            let dt = if a.tab_smooth_frame_us > 0 {
                ((ft_us - a.tab_smooth_frame_us) as f64 / 1_000_000.0).clamp(0.0, 0.05)
            } else {
                0.0
            };
            a.tab_smooth_frame_us = ft_us;
            let snap = a.player.snapshot();
            if !snap.playing {
                a.anim_active = false;
                a.tab_smooth_frame_us = 0;
                a.tab_clock_rate = 1.0;
                return ControlFlow::Break;
            }
            let base_speed = crate::mpv::clamp_speed(snap.speed);
            let audio_pos = snap.extrapolated_pos();
            let err = audio_pos - a.tab_smooth_pos;
            if err.abs() > 0.22 * base_speed.max(0.5) {
                a.tab_smooth_pos = audio_pos;
                a.tab_clock_rate = base_speed;
            } else {
                let target_rate = if err.abs() <= 0.018 {
                    base_speed
                } else {
                    (base_speed + 0.35 * (err - 0.018f64.copysign(err)))
                        .clamp(base_speed * 0.97, base_speed * 1.03)
                };
                a.tab_clock_rate += 0.08 * (target_rate - a.tab_clock_rate);
                a.tab_smooth_pos += dt * a.tab_clock_rate;
            }
            let mut pos = a.tab_smooth_pos;
            let lr = a.loop_range;
            let in_preroll =
                a.play_metro.active_count_in_mode() == Some(metronome::LoopCountInMode::PreRoll);
            if let (Some((la, lb)), false) = (lr, in_preroll) {
                pos = pos.clamp(la, (lb - 0.005).max(la));
            } else {
                let dur = if snap.duration > 0.0 {
                    snap.duration
                } else if a.cur_dur > 0.0 {
                    a.cur_dur
                } else {
                    a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
                };
                if dur > 0.0 {
                    pos = pos.clamp(0.0, dur);
                }
            }
            if let Some(ref tc) = a.tab_canvas {
                tc.set_state(pos);
            }
            ControlFlow::Continue
        });
    }
}

fn update_hover_pill(a: &App) {
    let (Some(lbl), Some(tl), Some(ov)) = (&a.tl_hover_lbl, &a.timeline, &a.player_overlay) else {
        return;
    };
    let tl_w = tl.width() as f64;
    let Some(hx) = a.hover_x else {
        if lbl.is_visible() {
            lbl.set_visible(false);
        }
        return;
    };
    if hx < TIMELINE_PAD || hx > tl_w - TIMELINE_PAD {
        if lbl.is_visible() {
            lbl.set_visible(false);
        }
        return;
    }
    let dur = (if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(1.0)
    })
    .max(1.0);
    let track_w = (tl_w - 2.0 * TIMELINE_PAD).max(1.0);
    let t = ((hx - TIMELINE_PAD) / track_w).clamp(0.0, 1.0) * dur;
    let txt = fmt_time(t);
    if lbl.text().as_str() != txt {
        lbl.set_text(&txt);
    }
    let (_, raw_w, _, _) = lbl.measure(Orientation::Horizontal, -1);
    let (_, raw_h, _, _) = lbl.measure(Orientation::Vertical, -1);
    let pw = (raw_w - lbl.margin_start() - lbl.margin_end()).max(1) as f64;
    let ph = (raw_h - lbl.margin_top() - lbl.margin_bottom()).max(1) as f64;
    let Some(pt) = tl.compute_point(ov, &Point::new(hx as f32, 0.0)) else {
        lbl.set_visible(false);
        return;
    };
    let ov_w = if ov.width() > 0 {
        ov.width() as f64
    } else {
        tl_w + 24.0
    };
    let px = (pt.x() as f64 - pw / 2.0)
        .clamp(4.0, (ov_w - pw - 4.0).max(4.0))
        .round() as i32;
    let py = (pt.y() as f64 + BAR_Y - ph - 5.0).max(2.0).round() as i32;
    if lbl.margin_start() != px {
        lbl.set_margin_start(px);
    }
    if lbl.margin_top() != py {
        lbl.set_margin_top(py);
    }
    if !lbl.is_visible() {
        lbl.set_visible(true);
    }
}

fn refresh_player_widgets(a: &App) {
    let Some(ref song) = a.song else {
        return;
    };
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        song.duration
    };
    if let Some(ref pb) = a.play_btn {
        if a.cur_playing {
            pb.add_css_class("playing");
        } else {
            pb.remove_css_class("playing");
        }
    }
    if let Some(ref pi) = a.play_icon {
        pi.queue_draw();
    }
    for (mk, btn) in &a.mode_btns {
        btn.set_sensitive(song.tracks.contains_key(mk));
        if &a.cur_mode == mk {
            btn.add_css_class("seg-on");
        } else {
            btn.remove_css_class("seg-on");
        }
    }
    for ic in a.mode_icons.values() {
        ic.queue_draw();
    }
    if let Some(ref ab) = a.auto_btn {
        ab.set_sensitive(!a.markers.is_empty());
        if preset_connected_for_auto(a) {
            ab.remove_css_class("auto-unlinked");
        } else {
            ab.add_css_class("auto-unlinked");
        }
        if a.auto_switch {
            ab.add_css_class("auto-on");
        } else {
            ab.remove_css_class("auto-on");
        }
    }
    if let Some(ref ai) = a.auto_icon {
        ai.queue_draw();
    }
    if let Some(ref tc) = a.time_cur {
        tc.set_text(&fmt_time(a.cur_pos));
    }
    if let Some(ref tt) = a.time_tot {
        tt.set_text(&fmt_time(dur));
    }
    if let Some(ref tl) = a.timeline {
        tl.queue_draw();
    }
    update_hover_pill(a);
    if !(a.cur_playing && a.anim_active) {
        refresh_tab_canvas_pos(a, false);
    }
}

fn close_tab_popups(app: &Rc<RefCell<App>>) {
    let need = {
        let mut a = app.borrow_mut();
        let mut ch = false;
        if a.tab_parts_open {
            a.tab_parts_open = false;
            ch = true;
        }
        if a.tabs_settings_open {
            a.tabs_settings_open = false;
            if let Some(fw) = RootExt::focus(&a.win)
                && is_descendant(
                    Some(&fw),
                    a.tab_settings_box
                        .as_ref()
                        .map(|b| b.upcast_ref::<Widget>()),
                )
            {
                RootExt::set_focus(&a.win, None::<&Widget>);
            }
            ch = true;
        }
        ch
    };
    if need {
        refresh_tabs_widgets(app);
    }
}

fn position_card_popup(
    a: &App,
    drawer: &gtk4::Box,
    scroll: &ScrolledWindow,
    anchor: &Button,
    extra_h: i32,
) {
    let Some(ref ov) = a.card_overlay else {
        return;
    };
    let top_y = anchor
        .compute_point(ov, &Point::new(0.0, anchor.height() as f32))
        .map(|pt| (pt.y() as f64 + 4.0).round() as i32)
        .unwrap_or(44)
        .max(4);
    let ov_h = if ov.height() > 0 {
        ov.height()
    } else {
        a.size.1.max(260)
    };
    scroll.set_max_content_height((ov_h - top_y - 26 - extra_h).clamp(84, 320));
    if drawer.margin_top() != top_y {
        drawer.set_margin_top(top_y);
    }
}

fn render_song_info(
    app: &Rc<RefCell<App>>,
    song: SongInfo,
    bank_changed: bool,
    preset_changed: bool,
    force_rebuild: bool,
) {
    let lkey = LayoutKey {
        slug: song.slug.clone(),
        title: song.title.clone(),
        duration: song.duration,
        tracks: song.tracks.clone(),
    };
    let same_layout = !force_rebuild && app.borrow().layout.as_ref() == Some(&lkey);
    if !same_layout {
        stop_practice_for_song_switch(&mut app.borrow_mut(), &song.slug);
    }
    if same_layout {
        let (songs_op, edit_op, loop_op, tabs_op) = {
            let mut a = app.borrow_mut();
            set_edit_error(&a, None);
            if bank_changed {
                a.timeline_inst = song.default_inst.clone();
            }
            let ti = a.timeline_inst.clone();
            let new_markers =
                resolve_active_timeline_markers(&song, a.active_preset_set.as_ref(), &ti);
            let markers_changed = a.markers != new_markers;
            a.markers = new_markers;
            let loops_changed = a.saved_loops != song.loops;
            if loops_changed {
                a.last_loop_check_pos = None;
                a.saved_loops = song.loops.clone();
                if let Some(ref sid) = a.selected_loop_id.clone()
                    && !a.saved_loops.iter().any(|x| &x.id == sid)
                {
                    cancel_loop_count_in(&mut a);
                    a.selected_loop_id = None;
                }
            }
            a.song = Some(song);
            refresh_edit_set_bar(&a);
            if markers_changed {
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!a.markers.is_empty());
                }
            }
            let prev_tab_sig = a.tab_view_sig.clone();
            let had_tab_score = a.tab_score.is_some();
            ensure_tabs_for_saved_loops(&mut a);
            let tabs_changed =
                a.tab_view_sig != prev_tab_sig || a.tab_score.is_some() != had_tab_score;
            if should_resync_loop_after_reload(
                loops_changed,
                tabs_changed,
                a.loop_enabled,
                a.selected_loop_id.is_some(),
            ) {
                sync_active_loop_to_player(&mut a, false);
            } else {
                refresh_player_widgets(&a);
            }
            (
                a.songs_open,
                a.dropdowns.is_open(ToolbarDropdown::Edit) && markers_changed,
                a.dropdowns.is_open(ToolbarDropdown::Looper) && (markers_changed || loops_changed),
                a.tabs_open && preset_changed,
            )
        };
        if songs_op {
            rebuild_songs_rows(app);
        }
        if edit_op {
            rebuild_edit_rows(app);
        }
        if loop_op {
            rebuild_loop_rows(app);
        }
        if tabs_op {
            let pref = {
                let a = app.borrow();
                let slug = a.song.as_ref().map(|s| s.slug.as_str()).unwrap_or("");
                a.active_tab_part_key()
                    .and_then(|k| a.catalog.preferred_tabs_part(slug, &k))
            };
            if let Some(pi) = pref {
                let mut a = app.borrow_mut();
                if let Some(ref sc) = a.tab_score
                    && pi < sc.parts.len()
                {
                    a.tab_part_idx = pi;
                    recompute_tab_slots(&mut a);
                }
            }
            refresh_tabs_widgets(app);
        }
        if preset_changed {
            maybe_auto_switch(app, true);
        }
        return;
    }

    stop_nudge_repeat(app);
    flush_prefs_save(app);
    let close_plan = {
        let mut a = app.borrow_mut();
        a.editing_loop_id = None;
        a.editing_loop_entry = None;
        a.dropdowns.force_close_all()
    };
    execute_dropdown_plan(app, close_plan);
    let init_card_w = {
        let mut a = app.borrow_mut();
        set_edit_error(&a, None);
        a.anim_active = false;
        a.player.clear_ab_loop(false);
        a.timeline_inst = song.default_inst.clone();
        a.mix_inst = song_catalog::pick_default_mix_instrument(&song.default_inst, &song.tracks);
        a.markers =
            resolve_active_timeline_markers(&song, a.active_preset_set.as_ref(), &a.timeline_inst);
        a.edit_picker_row = None;
        a.song = Some(song.clone());
        refresh_edit_set_bar(&a);
        a.songs_open = false;
        a.songs_expand = None;
        a.app_settings_open = false;
        a.player.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        }
        a.loop_enabled = false;
        a.loop_speed = crate::mpv::DEFAULT_SPEED;
        a.player.set_speed(crate::mpv::DEFAULT_SPEED);
        a.loop_range = None;
        a.saved_loops = song.loops.clone();
        a.selected_loop_id = None;
        a.last_loop_check_pos = None;
        a.tabs_open = false;
        a.tabs_settings_open = false;
        a.tab_parts_open = false;
        a.tab_loop_pick = TabLoopPick::Idle;
        clear_song_tabs_state(&mut a, None);
        a.rec_open = false;
        a.rec_anim_active = false;
        a.rec_tab_parts_open = false;
        a.rec_preview.stop();
        a.rec_session = None;
        a.rec_explicit_dir = None;
        a.rec_slot_idx = 0;
        a.rec_layout = None;
        a.rec_raw_backing_cache.clear();
        a.rec_decode_gen = a.rec_decode_gen.wrapping_add(1);
        a.rec_status_text = "Ready".to_string();
        a.rec_failed_saves = 0;
        a.rec_last_save_error = None;
        a.play_metro.stop();
        a.tuner_engine.stop();
        restore_bias_mute_after_tuner(&mut a);
        a.tuner_pitch = None;
        a.tuner_active = false;
        a.tuner_level = 0.0;
        a.tuner_error = None;
        stop_count_in_ui_timer(&mut a);
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        a.hover_x = None;
        a.dragging = false;
        a.auto_last_key = None;
        a.card_width.clamp(prefs::MIN_CARD_W, prefs::MAX_CARD_W)
    };
    let init_card_h = app
        .borrow()
        .card_height
        .clamp(prefs::MIN_CARD_H, prefs::MAX_CARD_H);
    let root_box = gtk4::Box::new(Orientation::Vertical, 8);
    root_box.set_margin_top(16);
    root_box.set_margin_bottom(16);
    root_box.set_margin_start(16);
    root_box.set_margin_end(16);
    root_box.set_size_request(480, -1);
    root_box.set_hexpand(true);
    root_box.set_vexpand(true);

    let songs_btn = Button::with_label(&format!("{} ▾", song.title));
    songs_btn.add_css_class("song-btn");
    songs_btn.set_halign(Align::Center);
    songs_btn.set_focusable(false);
    songs_btn.set_focus_on_click(false);
    let app_sb = app.clone();
    songs_btn.connect_clicked(move |_| {
        let op = !app_sb.borrow().songs_open;
        set_songs_open(&app_sb, op);
    });

    let app_settings_btn = Button::new();
    app_settings_btn.add_css_class("app-settings-btn");
    app_settings_btn.set_valign(Align::Center);
    app_settings_btn.set_focusable(false);
    app_settings_btn.set_focus_on_click(false);
    let app_settings_icon = DrawingArea::new();
    app_settings_icon.set_content_width(16);
    app_settings_icon.set_content_height(16);
    app_settings_icon.set_halign(Align::Center);
    app_settings_icon.set_valign(Align::Center);
    let app_asi = app.clone();
    app_settings_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_gear_icon(cr, w as f64, h as f64, app_asi.borrow().app_settings_open);
    });
    app_settings_btn.set_child(Some(&app_settings_icon));
    let app_asb = app.clone();
    app_settings_btn.connect_clicked(move |_| {
        let op = !app_asb.borrow().app_settings_open;
        set_app_settings_open(&app_asb, op);
    });

    let header_row = CenterBox::new();
    header_row.set_hexpand(true);
    header_row.set_center_widget(Some(&songs_btn));
    header_row.set_end_widget(Some(&app_settings_btn));
    root_box.append(&header_row);

    let app_settings_drawer = gtk4::Box::new(Orientation::Vertical, 8);
    app_settings_drawer.add_css_class("app-settings-drawer");
    app_settings_drawer.set_halign(Align::End);
    app_settings_drawer.set_valign(Align::Start);
    app_settings_drawer.set_margin_end(16);
    app_settings_drawer.set_size_request(272, -1);
    app_settings_drawer.set_visible(false);

    let width_hdr = gtk4::Box::new(Orientation::Horizontal, 8);
    let width_title = Label::builder()
        .label("WINDOW WIDTH")
        .xalign(0.0)
        .hexpand(true)
        .build();
    width_title.add_css_class("edit-hdr");
    let width_val_lbl = Label::builder()
        .label(format!("{} px", init_card_w))
        .xalign(1.0)
        .width_chars(7)
        .build();
    width_val_lbl.add_css_class("width-val");
    width_hdr.append(&width_title);
    width_hdr.append(&width_val_lbl);
    app_settings_drawer.append(&width_hdr);

    let width_ctrl = gtk4::Box::new(Orientation::Horizontal, 6);
    let w_minus = Button::with_label("−");
    w_minus.add_css_class("loop-nudge");
    w_minus.set_focusable(false);
    w_minus.set_focus_on_click(false);
    let app_wm = app.clone();
    attach_hold_repeat(
        &w_minus,
        Rc::new(move || {
            let nw = app_wm.borrow().card_width - 20;
            set_card_width(&app_wm, nw, false);
        }),
        app.clone(),
        |a| a.app_settings_open,
    );
    let width_scale = Scale::with_range(
        Orientation::Horizontal,
        prefs::MIN_CARD_W as f64,
        prefs::MAX_CARD_W as f64,
        10.0,
    );
    width_scale.add_css_class("vol-scale");
    width_scale.set_hexpand(true);
    width_scale.set_draw_value(false);
    width_scale.set_focusable(false);
    width_scale.set_value(init_card_w as f64);
    let app_ws = app.clone();
    width_scale.connect_value_changed(move |sc| {
        let syncing = app_ws.try_borrow().map(|a| a.syncing_width).unwrap_or(true);
        if syncing {
            return;
        }
        set_card_width(&app_ws, sc.value().round() as i32, false);
    });
    let w_plus = Button::with_label("+");
    w_plus.add_css_class("loop-nudge");
    w_plus.set_focusable(false);
    w_plus.set_focus_on_click(false);
    let app_wp = app.clone();
    attach_hold_repeat(
        &w_plus,
        Rc::new(move || {
            let nw = app_wp.borrow().card_width + 20;
            set_card_width(&app_wp, nw, false);
        }),
        app.clone(),
        |a| a.app_settings_open,
    );
    width_ctrl.append(&w_minus);
    width_ctrl.append(&width_scale);
    width_ctrl.append(&w_plus);
    app_settings_drawer.append(&width_ctrl);

    let preset_row = gtk4::Box::new(Orientation::Horizontal, 4);
    preset_row.set_homogeneous(true);
    let mut width_preset_btns = Vec::new();
    for pw in WIDTH_PRESETS {
        let pb = Button::with_label(&format!("{}", pw));
        pb.add_css_class("width-preset");
        if pw == init_card_w {
            pb.add_css_class("width-preset-on");
        }
        pb.set_focusable(false);
        pb.set_focus_on_click(false);
        let app_pb = app.clone();
        pb.connect_clicked(move |_| {
            set_card_width(&app_pb, pw, true);
        });
        preset_row.append(&pb);
        width_preset_btns.push((pw, pb));
    }
    app_settings_drawer.append(&preset_row);

    let sep = gtk4::Box::new(Orientation::Horizontal, 0);
    sep.add_css_class("settings-sep");
    app_settings_drawer.append(&sep);

    let height_hdr = gtk4::Box::new(Orientation::Horizontal, 8);
    let height_title = Label::builder()
        .label("WINDOW HEIGHT")
        .xalign(0.0)
        .hexpand(true)
        .build();
    height_title.add_css_class("edit-hdr");
    let height_val_lbl = Label::builder()
        .label(format!("{} px", init_card_h))
        .xalign(1.0)
        .width_chars(7)
        .build();
    height_val_lbl.add_css_class("width-val");
    height_hdr.append(&height_title);
    height_hdr.append(&height_val_lbl);
    app_settings_drawer.append(&height_hdr);

    let height_ctrl = gtk4::Box::new(Orientation::Horizontal, 6);
    let h_minus = Button::with_label("−");
    h_minus.add_css_class("loop-nudge");
    h_minus.set_focusable(false);
    h_minus.set_focus_on_click(false);
    let app_hm = app.clone();
    attach_hold_repeat(
        &h_minus,
        Rc::new(move || {
            let nh = app_hm.borrow().card_height - 20;
            set_card_height(&app_hm, nh, false);
        }),
        app.clone(),
        |a| a.app_settings_open,
    );
    let height_scale = Scale::with_range(
        Orientation::Horizontal,
        prefs::MIN_CARD_H as f64,
        prefs::MAX_CARD_H as f64,
        10.0,
    );
    height_scale.add_css_class("vol-scale");
    height_scale.set_hexpand(true);
    height_scale.set_draw_value(false);
    height_scale.set_focusable(false);
    height_scale.set_value(init_card_h as f64);
    let app_hs = app.clone();
    height_scale.connect_value_changed(move |sc| {
        let syncing = app_hs
            .try_borrow()
            .map(|a| a.syncing_height)
            .unwrap_or(true);
        if syncing {
            return;
        }
        set_card_height(&app_hs, sc.value().round() as i32, false);
    });
    let h_plus = Button::with_label("+");
    h_plus.add_css_class("loop-nudge");
    h_plus.set_focusable(false);
    h_plus.set_focus_on_click(false);
    let app_hp = app.clone();
    attach_hold_repeat(
        &h_plus,
        Rc::new(move || {
            let nh = app_hp.borrow().card_height + 20;
            set_card_height(&app_hp, nh, false);
        }),
        app.clone(),
        |a| a.app_settings_open,
    );
    height_ctrl.append(&h_minus);
    height_ctrl.append(&height_scale);
    height_ctrl.append(&h_plus);
    app_settings_drawer.append(&height_ctrl);

    let h_preset_row = gtk4::Box::new(Orientation::Horizontal, 4);
    h_preset_row.set_homogeneous(true);
    let mut height_preset_btns = Vec::new();
    for ph in HEIGHT_PRESETS {
        let pb = Button::with_label(&format!("{}", ph));
        pb.add_css_class("width-preset");
        if ph == init_card_h {
            pb.add_css_class("width-preset-on");
        }
        pb.set_focusable(false);
        pb.set_focus_on_click(false);
        let app_pb = app.clone();
        pb.connect_clicked(move |_| {
            set_card_height(&app_pb, ph, true);
        });
        h_preset_row.append(&pb);
        height_preset_btns.push((ph, pb));
    }
    app_settings_drawer.append(&h_preset_row);

    let sep2 = gtk4::Box::new(Orientation::Horizontal, 0);
    sep2.add_css_class("settings-sep");
    app_settings_drawer.append(&sep2);

    let port_hdr = Label::builder().label("DI INPUT PORT").xalign(0.0).build();
    port_hdr.add_css_class("edit-hdr");
    app_settings_drawer.append(&port_hdr);

    let rec_port_entry = Entry::new();
    rec_port_entry.add_css_class("tab-setup-entry");
    rec_port_entry.set_placeholder_text(Some("Auto (Scarlett Mic1)"));
    rec_port_entry.set_text(&app.borrow().rec_input_port);
    let app_rpe = app.clone();
    rec_port_entry.connect_changed(move |e| {
        let txt = e.text().trim().to_string();
        let mut a = app_rpe.borrow_mut();
        if a.rec_input_port != txt {
            a.rec_input_port = txt.clone();
            if let Ok(mut shared) = a.rec_input_port_shared.lock() {
                *shared = txt;
            }
            drop(a);
            schedule_prefs_save(&app_rpe, false);
        }
    });
    app_settings_drawer.append(&rec_port_entry);

    let sep3 = gtk4::Box::new(Orientation::Horizontal, 0);
    sep3.add_css_class("settings-sep");
    app_settings_drawer.append(&sep3);

    let launch_bias_chk = CheckButton::with_label("Launch BIAS FX 2 on start");
    launch_bias_chk.add_css_class("rec-toggle-chk");
    launch_bias_chk.set_active(app.borrow().launch_bias_on_start);
    launch_bias_chk.set_focusable(false);
    let app_lbc = app.clone();
    launch_bias_chk.connect_toggled(move |chk| {
        let on = chk.is_active();
        {
            let mut a = app_lbc.borrow_mut();
            if a.launch_bias_on_start == on {
                return;
            }
            a.launch_bias_on_start = on;
        }
        schedule_prefs_save(&app_lbc, false);
    });
    app_settings_drawer.append(&launch_bias_chk);

    let songs_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    songs_drawer.add_css_class("songs-drawer");
    songs_drawer.set_halign(Align::Center);
    songs_drawer.set_valign(Align::Start);
    songs_drawer.set_size_request(460, -1);
    songs_drawer.set_visible(false);
    let songs_scroll = ScrolledWindow::new();
    songs_scroll.add_css_class("edit-scroll");
    songs_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    songs_scroll.set_overlay_scrolling(true);
    songs_scroll.set_kinetic_scrolling(false);
    songs_scroll.set_propagate_natural_height(true);
    songs_scroll.set_max_content_height(260);
    songs_scroll.set_focusable(false);
    let songs_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    songs_scroll.set_child(Some(&songs_rows_box));
    songs_drawer.append(&songs_scroll);
    let songs_link_box = gtk4::Box::new(Orientation::Vertical, 4);
    songs_link_box.set_visible(false);
    songs_drawer.append(&songs_link_box);

    let songs_add_btn = Button::with_label("+ Add / Separate Song");
    songs_add_btn.add_css_class("song-add-btn");
    songs_add_btn.set_focusable(false);
    songs_add_btn.set_focus_on_click(false);
    let app_sab = app.clone();
    songs_add_btn.connect_clicked(move |_| {
        set_songs_open(&app_sab, false);
        open_stem_dialog(&app_sab, None);
    });
    songs_drawer.append(&songs_add_btn);

    let player_ov = build_player(app, &song);
    root_box.append(&player_ov);

    let card_overlay = Overlay::new();
    card_overlay.set_child(Some(&root_box));
    card_overlay.add_overlay(&songs_drawer);
    card_overlay.set_measure_overlay(&songs_drawer, false);
    card_overlay.add_overlay(&app_settings_drawer);
    card_overlay.set_measure_overlay(&app_settings_drawer, false);
    for &dd in ToolbarDropdown::ALL {
        let drawer = toolbar_dropdown_widgets(&app.borrow(), dd).1;
        if let Some(d) = drawer {
            let spec = dd.spec();
            configure_floating_dropdown(&card_overlay, &d, spec.width, spec.align);
        }
    }

    {
        let mut a = app.borrow_mut();
        a.root_box = Some(root_box);
        a.card_overlay = Some(card_overlay.clone());
        a.songs_btn = Some(songs_btn);
        a.app_settings_btn = Some(app_settings_btn);
        a.app_settings_icon = Some(app_settings_icon);
        a.app_settings_drawer = Some(app_settings_drawer);
        a.width_scale = Some(width_scale);
        a.width_val_lbl = Some(width_val_lbl);
        a.width_preset_btns = width_preset_btns;
        a.height_scale = Some(height_scale);
        a.height_val_lbl = Some(height_val_lbl);
        a.height_preset_btns = height_preset_btns;
        a.rec_port_entry = Some(rec_port_entry);
        a.songs_drawer = Some(songs_drawer);
        a.songs_scroll = Some(songs_scroll);
        a.songs_rows_box = Some(songs_rows_box);
        a.songs_link_box = Some(songs_link_box);
        a.songs_add_btn = Some(songs_add_btn);
        refresh_songs_add_btn(&a);
        a.layout = Some(lkey);
        a.size = (init_card_w, init_card_h);
        load_song_tabs_state(&mut a, false);
        refresh_bias_btn(&a);
        a.win.set_child(Some(&card_overlay));
    }
    rebuild_scene_semaphore(app);
}

#[cfg(test)]
fn mk_test_tabs_grid(bar_defs: &[(i32, i32, i32, f64, f64)], dur: f64) -> metronome::BeatGrid {
    let mut measures = Vec::new();
    let mut slots = Vec::new();
    for (idx, &(bar_number, num, den, s, e)) in bar_defs.iter().enumerate() {
        measures.push(crate::gp_parser::TabMeasure {
            index: idx,
            bar_number,
            time_num: num,
            time_den: den,
            tempo_bpm: 120.0,
            tempo_changes: vec![],
            repeat_start: false,
            repeat_end: 0,
            alt_endings: vec![],
            section: String::new(),
            beats: vec![],
        });
        slots.push(PlaybackSlot {
            slot_idx: idx,
            measure_idx: idx,
            bar_number,
            pass_num: 1,
            beat_quarters: num as f64 * (4.0 / den as f64),
            nominal_duration: e - s,
            start_time: s,
            end_time: e,
        });
    }
    let score = TabScore {
        title: "Mixed".to_string(),
        artist: "Test".to_string(),
        bar_count: measures.len(),
        source_path: String::new(),
        parts: vec![crate::gp_parser::TabPart {
            index: 0,
            name: "Bass".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 4,
            tuning_midi: vec![43, 38, 33, 28],
            tuning_labels: vec!["G".into(), "D".into(), "A".into(), "E".into()],
            measures,
        }],
    };
    metronome::build_beat_grid_from_tabs(&score, &slots, 0, dur)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song_catalog::LoopCoord;

    #[test]
    fn test_resolve_timeline_loop_brackets() {
        let loops = vec![
            SavedLoop {
                id: "l1".to_string(),
                label: "Bars 1–4".to_string(),
                start_s: 0.0,
                end_s: 8.0,
                start_coord: Some(LoopCoord {
                    bar: 1,
                    pass: 1,
                    beat: 1,
                }),
                end_coord: Some(LoopCoord {
                    bar: 4,
                    pass: 1,
                    beat: 4,
                }),
                mastery: crate::song_catalog::MasteryState::NotStarted,
                best_clean_speed_pct: None,
                practice_time_s: 0,
                last_practiced_at: None,
            },
            SavedLoop {
                id: "l2".to_string(),
                label: "Bars 9–12".to_string(),
                start_s: 16.0,
                end_s: 24.0,
                start_coord: None,
                end_coord: None,
                mastery: crate::song_catalog::MasteryState::NotStarted,
                best_clean_speed_pct: None,
                practice_time_s: 0,
                last_practiced_at: None,
            },
        ];

        // Power OFF hides all Loop brackets even when a Loop was selected
        let off = resolve_timeline_loop_brackets(false, &loops, Some("l1"), None);
        assert!(off.active.is_none());
        assert!(off.inactive.is_empty());

        // Power ON with selected Loop renders active + inactive
        let on_sel = resolve_timeline_loop_brackets(true, &loops, Some("l1"), None);
        assert_eq!(on_sel.active, Some((0.0, 8.0)));
        assert_eq!(on_sel.inactive, vec![(16.0, 24.0)]);

        // Power ON with no selected Loop (whole-song loop) renders all saved Loops as inactive
        let on_whole = resolve_timeline_loop_brackets(true, &loops, None, None);
        assert!(on_whole.active.is_none());
        assert_eq!(on_whole.inactive, vec![(0.0, 8.0), (16.0, 24.0)]);

        // With a shifted Tabs BeatGrid, coord-bearing Loops follow the current grid while
        // timestamp-only Loops keep their saved timestamps.
        let shifted_grid = mk_test_tabs_grid(
            &[
                (1, 4, 4, 1.5, 3.5),
                (2, 4, 4, 3.5, 5.5),
                (3, 4, 4, 5.5, 7.5),
                (4, 4, 4, 7.5, 9.5),
            ],
            25.0,
        );
        let on_shifted =
            resolve_timeline_loop_brackets(true, &loops, Some("l1"), Some(&shifted_grid));
        assert_eq!(on_shifted.active, Some((1.5, 9.5)));
        assert_eq!(on_shifted.inactive, vec![(16.0, 24.0)]);
    }

    #[test]
    fn test_plan_song_tabs_load_cache_and_retry_behavior() {
        let key_v1 = (
            "schism".to_string(),
            PathBuf::from("/tmp/schism.gp5"),
            Some(100),
        );
        let key_v2 = (
            "schism".to_string(),
            PathBuf::from("/tmp/schism.gp5"),
            Some(200),
        );
        let other_song = (
            "lateralus".to_string(),
            PathBuf::from("/tmp/lat.gp5"),
            Some(100),
        );

        // First access before opening Tabs -> parse file
        assert_eq!(
            plan_song_tabs_load(false, false, None, &key_v1),
            TabsLoadAction::ParseFile
        );

        // Cached valid score for same (slug, path, mtime) -> recompute slots only
        assert_eq!(
            plan_song_tabs_load(false, true, Some(&key_v1), &key_v1),
            TabsLoadAction::RecomputeSlots
        );

        // Cached failed/missing attempt for same (slug, path, mtime) -> skip retrying
        assert_eq!(
            plan_song_tabs_load(false, false, Some(&key_v1), &key_v1),
            TabsLoadAction::Skip
        );

        // Force reload retries even when failed attempt was cached
        assert_eq!(
            plan_song_tabs_load(true, false, Some(&key_v1), &key_v1),
            TabsLoadAction::ParseFile
        );

        // Changed mtime or Song slug -> parse again
        assert_eq!(
            plan_song_tabs_load(false, true, Some(&key_v1), &key_v2),
            TabsLoadAction::ParseFile
        );
        assert_eq!(
            plan_song_tabs_load(false, false, Some(&key_v1), &key_v2),
            TabsLoadAction::ParseFile
        );
        assert_eq!(
            plan_song_tabs_load(false, true, Some(&key_v1), &other_song),
            TabsLoadAction::ParseFile
        );
    }

    #[test]
    fn test_should_resync_loop_after_reload() {
        assert!(should_resync_loop_after_reload(true, false, false, false));
        assert!(should_resync_loop_after_reload(false, true, true, true));
        assert!(!should_resync_loop_after_reload(false, true, false, true));
        assert!(!should_resync_loop_after_reload(false, true, true, false));
        assert!(!should_resync_loop_after_reload(false, false, true, true));
    }

    #[test]
    fn test_resolve_count_in_start_prefers_fresh_saved_loop() {
        let saved = SavedLoop {
            id: "l1".to_string(),
            label: "Bars 1–4".to_string(),
            start_s: 0.0,
            end_s: 8.0,
            start_coord: Some(LoopCoord {
                bar: 1,
                pass: 1,
                beat: 1,
            }),
            end_coord: Some(LoopCoord {
                bar: 4,
                pass: 1,
                beat: 4,
            }),
            mastery: crate::song_catalog::MasteryState::NotStarted,
            best_clean_speed_pct: None,
            practice_time_s: 0,
            last_practiced_at: None,
        };
        let shifted_grid = mk_test_tabs_grid(
            &[
                (1, 4, 4, 2.25, 4.25),
                (2, 4, 4, 4.25, 6.25),
                (3, 4, 4, 6.25, 8.25),
                (4, 4, 4, 8.25, 10.25),
            ],
            20.0,
        );

        // Selected saved Loop resolves against freshly loaded grid instead of stale caller start_s.
        let (start_s, bounds) = resolve_count_in_start(0.5, Some(&saved), Some(&shifted_grid));
        assert_eq!(start_s, 2.25);
        assert_eq!(bounds, Some((2.25, 10.25)));

        // Without a selected saved Loop, keep the caller's fallback start_s.
        let (fallback_s, no_bounds) = resolve_count_in_start(7.5, None, Some(&shifted_grid));
        assert_eq!(fallback_s, 7.5);
        assert_eq!(no_bounds, None);
    }

    #[test]
    fn test_should_wrap_loop_count_in() {
        let la = 10.0;
        let lb = 20.0;

        // Seeking past lb (prev_pos cleared to None) must NOT snap back into Count-In
        assert!(!should_wrap_loop_count_in(
            None,
            lb + 5.0,
            lb + 5.0,
            true,
            true,
            la,
            lb
        ));
        assert!(!should_wrap_loop_count_in(
            None,
            lb + 0.1,
            lb + 0.1,
            true,
            true,
            la,
            lb
        ));

        // Already playing past lb (e.g. after seeking past lb) must NOT snap back
        assert!(!should_wrap_loop_count_in(
            Some(lb + 0.2),
            lb + 0.3,
            lb + 0.3,
            true,
            true,
            la,
            lb
        ));

        // Playing across lb from inside/before lb DOES trigger wrap
        assert!(should_wrap_loop_count_in(
            Some(lb - 0.2),
            lb,
            lb,
            true,
            true,
            la,
            lb
        ));
        assert!(should_wrap_loop_count_in(
            Some(lb - 0.15),
            lb - 0.03,
            lb - 0.03,
            true,
            true,
            la,
            lb
        ));

        // Still well before lb does NOT wrap
        assert!(!should_wrap_loop_count_in(
            Some(la + 1.0),
            la + 1.1,
            la + 1.1,
            true,
            true,
            la,
            lb
        ));

        // Stopped right at loop/EOF end while playing inside loop DOES wrap
        assert!(should_wrap_loop_count_in(
            Some(lb - 0.1),
            lb,
            lb,
            false,
            true,
            la,
            lb
        ));
        // Stopped after seeking past lb does NOT wrap
        assert!(!should_wrap_loop_count_in(
            None,
            lb + 5.0,
            lb + 5.0,
            false,
            true,
            la,
            lb
        ));
        assert!(!should_wrap_loop_count_in(
            Some(lb + 2.0),
            lb + 2.0,
            lb + 2.0,
            false,
            true,
            la,
            lb
        ));

        // Short 1-beat loop (e.g. 200 BPM at 1.5x speed = 0.2s) seeded at la after Count-In:
        let s_la = 10.0;
        let s_lb = 10.2;
        // Reached or crossed lb on first tick after Count-In -> wraps
        assert!(should_wrap_loop_count_in(
            Some(s_la),
            s_lb - 0.03,
            s_lb - 0.03,
            true,
            true,
            s_la,
            s_lb
        ));
        assert!(should_wrap_loop_count_in(
            Some(s_la),
            s_lb + 0.15,
            s_lb + 0.15,
            true,
            true,
            s_la,
            s_lb
        ));
        // Still well inside short loop -> does not wrap yet
        assert!(!should_wrap_loop_count_in(
            Some(s_la),
            s_la + 0.08,
            s_la + 0.08,
            true,
            true,
            s_la,
            s_lb
        ));
        // Brief pause right at la before resume takes effect must NOT spuriously wrap
        assert!(!should_wrap_loop_count_in(
            Some(s_la),
            s_la,
            s_la,
            false,
            true,
            s_la,
            s_lb
        ));
        // Stopped at EOF of short loop -> wraps
        assert!(should_wrap_loop_count_in(
            Some(s_la),
            s_lb,
            s_lb,
            false,
            true,
            s_la,
            s_lb
        ));

        // Enabling Looper power while already playing past lb with seeded check_pos -> wraps
        assert!(should_wrap_loop_count_in(
            Some(la),
            lb + 15.0,
            lb + 15.0,
            true,
            true,
            la,
            lb
        ));
        // Enabling Looper power while paused past lb -> must NOT wrap/auto-start
        assert!(!should_wrap_loop_count_in(
            Some(la),
            lb + 15.0,
            lb + 15.0,
            false,
            false,
            la,
            lb
        ));
        // Enabling Looper power while playing before or inside loop -> must NOT wrap early
        assert!(!should_wrap_loop_count_in(
            Some(la),
            la - 5.0,
            la - 5.0,
            true,
            true,
            la,
            lb
        ));
        assert!(!should_wrap_loop_count_in(
            Some(la),
            la + 5.0,
            la + 5.0,
            true,
            true,
            la,
            lb
        ));
    }

    #[test]
    fn test_armed_loop_check_pos() {
        assert_eq!(
            armed_loop_check_pos(true, true, Some((10.0, 10.2))),
            Some(10.0)
        );
        assert_eq!(armed_loop_check_pos(false, true, Some((10.0, 20.0))), None);
        assert_eq!(armed_loop_check_pos(true, false, Some((10.0, 20.0))), None);
        assert_eq!(armed_loop_check_pos(true, true, None), None);
    }

    #[test]
    fn test_effective_playback_speed_scoped_to_loop() {
        assert_eq!(effective_playback_speed(false, 0.75), 1.0);
        assert_eq!(effective_playback_speed(false, 1.35), 1.0);
        assert_eq!(effective_playback_speed(true, 0.75), 0.75);
        assert_eq!(effective_playback_speed(true, 1.35), 1.35);
        assert_eq!(effective_playback_speed(true, 0.2), crate::mpv::MIN_SPEED);
        assert_eq!(effective_playback_speed(true, 2.5), crate::mpv::MAX_SPEED);
    }

    #[test]
    fn test_scene_color_16_palette_and_css_coverage() {
        // Scenes 1..=4 preserve original RGB triples
        assert_eq!(scene_color(0), (0.24, 0.24, 0.24));
        assert_eq!(scene_color(1), (0.92, 0.62, 0.14));
        assert_eq!(scene_color(2), (0.88, 0.46, 0.34));
        assert_eq!(scene_color(3), (0.36, 0.74, 0.72));
        assert_eq!(scene_color(4), (0.92, 0.34, 0.32));
        // Out of range falls back to inactive gray
        assert_eq!(scene_color(-1), scene_color(0));
        assert_eq!(scene_color(17), scene_color(0));

        // All 16 scene colors are distinct and bright enough for dark UI
        for i in 1..=16 {
            let ci = scene_color(i);
            assert!(ci.0.max(ci.1).max(ci.2) >= 0.65, "scene {i} color too dark");
            for j in (i + 1)..=16 {
                assert_ne!(
                    ci,
                    scene_color(j),
                    "scene {i} and {j} share identical color"
                );
            }
            assert!(
                APP_CSS.contains(&format!(".loop-scene-dot.sc-on-{i} ")),
                "APP_CSS missing .loop-scene-dot.sc-on-{i}"
            );
        }
        // Amber Sync MIDI warning pill (not red)
        assert!(APP_CSS.contains(".song-pill-warn { background: rgba(234, 158, 36,"));
    }

    #[test]
    fn test_hotkey_to_scene_gating_1_to_12() {
        let keys = [
            (Key::_1, 1),
            (Key::_2, 2),
            (Key::_3, 3),
            (Key::_4, 4),
            (Key::_5, 5),
            (Key::_6, 6),
            (Key::_7, 7),
            (Key::_8, 8),
            (Key::_9, 9),
            (Key::_0, 10),
            (Key::minus, 11),
            (Key::equal, 12),
        ];
        // Single preset caps at 4
        for (k, sc) in keys {
            if sc <= 4 {
                assert_eq!(hotkey_to_scene(k, 4), Some(sc));
            } else {
                assert_eq!(hotkey_to_scene(k, 4), None);
            }
        }
        // 2-preset set caps at 8
        assert_eq!(hotkey_to_scene(Key::_8, 8), Some(8));
        assert_eq!(hotkey_to_scene(Key::_9, 8), None);
        // 3-preset set supports full 1..=12
        for (k, sc) in keys {
            assert_eq!(hotkey_to_scene(k, 12), Some(sc));
        }
        // 4-preset set supports 1..=12 (13..=16 have no hotkeys)
        assert_eq!(hotkey_to_scene(Key::equal, 16), Some(12));
        assert_eq!(hotkey_to_scene(Key::q, 16), None);
    }

    #[test]
    fn test_edit_dropdown_extra_h_and_right_align_with_multi_row_semaphore() {
        let spec = ToolbarDropdown::Edit.spec();
        let (min_h, max_h) = spec.scroll_bounds.expect("Edit scroll bounds");
        assert_eq!(spec.align, DropdownAlign::End);
        assert_eq!(edit_dropdown_extra_h(1, false), 100);
        assert_eq!(edit_dropdown_extra_h(2, false), 130);
        assert_eq!(edit_dropdown_extra_h(3, false), 160);
        assert_eq!(edit_dropdown_extra_h(4, false), 190);
        // Clamped defensively
        assert_eq!(edit_dropdown_extra_h(0, false), 100);
        assert_eq!(edit_dropdown_extra_h(8, false), 190);

        let pos = compute_floating_dropdown_pos(
            750.0,
            96.0,
            26.0,
            30.0,
            spec.width,
            860,
            600,
            edit_dropdown_extra_h(4, false) - 38,
            min_h,
            max_h,
            spec.align,
        );
        assert_eq!(pos.margin_start, 0);
        assert_eq!(pos.margin_end, 84);
    }

    #[test]
    fn test_resolve_tab_part_key_and_footswitch_mapping() {
        let set = song_catalog::PresetSet {
            id: "auto:u1,u2".to_string(),
            label: "Band - Song - Rig".to_string(),
            instrument: "bass".to_string(),
            member_uuids: vec!["u1".to_string(), "u2".to_string()],
            timeline_override: None,
            origin: song_catalog::PresetSetOrigin::AutoGrouped,
        };
        assert_eq!(resolve_tab_part_key(Some(&set), "u1"), Some("auto:u1,u2"));
        assert_eq!(resolve_tab_part_key(Some(&set), "u2"), Some("auto:u1,u2"));
        assert_eq!(resolve_tab_part_key(None, "u1"), Some("u1"));
        assert_eq!(resolve_tab_part_key(None, ""), None);

        // Physical footswitch multi-Preset mapping is deferred out of scope (ADR-0005):
        // update 1..=4 only when no Preset Set is active.
        assert_eq!(map_footswitch_scene(1, false), Some(1));
        assert_eq!(map_footswitch_scene(4, false), Some(4));
        assert_eq!(map_footswitch_scene(5, false), None);
        assert_eq!(map_footswitch_scene(1, true), None);
        assert_eq!(map_footswitch_scene(2, true), None);
        assert_eq!(map_footswitch_scene(4, true), None);
    }

    #[test]
    fn test_will_auto_switch_for_markers_transitions() {
        let non_empty = vec![Marker {
            time: 0.0,
            scene: 1,
            label: "Intro".to_string(),
        }];
        // empty -> non-empty
        assert!(!will_auto_switch_for_markers(true, &[]));
        assert!(will_auto_switch_for_markers(true, &non_empty));
        // non-empty -> empty
        assert!(!will_auto_switch_for_markers(true, &[]));
        // auto-switch disabled always returns false
        assert!(!will_auto_switch_for_markers(false, &non_empty));
        assert!(!will_auto_switch_for_markers(false, &[]));
    }

    #[test]
    fn test_build_rec_seed_input_uses_active_preset_set_timeline_override() {
        let mut timelines = song_catalog::Timelines::default();
        timelines.set(
            "bass",
            vec![
                Marker {
                    time: 0.0,
                    scene: 1,
                    label: "Default 1".to_string(),
                },
                Marker {
                    time: 20.0,
                    scene: 2,
                    label: "Default 2".to_string(),
                },
            ],
        );
        let song = song_catalog::SongInfo {
            slug: "pneuma-rec-seed-input".to_string(),
            title: "Pneuma".to_string(),
            duration: 240.0,
            tracks: std::collections::BTreeMap::new(),
            timelines,
            default_inst: "bass".to_string(),
            linked: song_catalog::LinkedPresets::default(),
            preset_sets: Vec::new(),
            loops: Vec::new(),
            tabs: crate::song_catalog::TabsCfg::default(),
        };
        let active_set = song_catalog::PresetSet {
            id: "auto:u1,u2".to_string(),
            label: "Pneuma Live Set".to_string(),
            instrument: "bass".to_string(),
            member_uuids: vec!["u1".to_string(), "u2".to_string()],
            timeline_override: Some(vec![
                Marker {
                    time: 0.0,
                    scene: 1,
                    label: "Intro".to_string(),
                },
                Marker {
                    time: 30.0,
                    scene: 5,
                    label: "Verse P2".to_string(),
                },
                Marker {
                    time: 60.0,
                    scene: 8,
                    label: "Outro P2".to_string(),
                },
            ]),
            origin: song_catalog::PresetSetOrigin::AutoGrouped,
        };
        let tmp =
            std::env::temp_dir().join(format!("fretline_rec_seed_input_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        let seed = build_rec_seed_input(
            &song,
            Some(&active_set),
            "bass",
            &[],
            Some((10.0, 25.0)),
            Some(8),
            Some(tmp.clone()),
        );
        assert_eq!(seed.slug, "pneuma-rec-seed-input");
        assert_eq!(seed.duration_s, 240.0);
        assert_eq!(seed.loop_range, Some((10.0, 25.0)));
        assert_eq!(seed.max_scenes, Some(8));
        assert_eq!(seed.explicit_dir.as_deref(), Some(tmp.as_path()));
        let session = rec_store::RecordingSession::open(seed).expect("lazy seed open must succeed");
        let loops = session.loops();
        assert_eq!(
            loops.iter().map(|l| l.num).collect::<Vec<_>>(),
            vec![1, 5, 8]
        );
        assert_eq!(loops[1].name, "Verse P2");
        assert_eq!(loops[2].name, "Outro P2");
        assert!(
            !tmp.exists(),
            "opening a lazily seeded session must not create dir"
        );

        // Mismatched instrument falls back to song default timeline markers
        let gtr_seed = build_rec_seed_input(
            &song,
            Some(&active_set),
            "guitar",
            &[],
            None,
            Some(4),
            Some(tmp),
        );
        assert!(gtr_seed.markers.is_empty());
    }

    #[test]
    fn test_preset_set_editor_reorder_and_scene_range_labels() {
        assert_eq!(preset_set_scene_range_label(0), "S1–4");
        assert_eq!(preset_set_scene_range_label(1), "S5–8");
        assert_eq!(preset_set_scene_range_label(2), "S9–12");
        assert_eq!(preset_set_scene_range_label(3), "S13–16");

        let mut members = vec!["u1".to_string(), "u2".to_string(), "u3".to_string()];
        assert!(!reorder_preset_set_members(&mut members, 0, -1));
        assert!(!reorder_preset_set_members(&mut members, 2, 1));
        assert!(!reorder_preset_set_members(&mut members, 5, -1));
        assert!(reorder_preset_set_members(&mut members, 2, -1));
        assert_eq!(members, vec!["u1", "u3", "u2"]);
        assert!(reorder_preset_set_members(&mut members, 0, 1));
        assert_eq!(members, vec!["u3", "u1", "u2"]);
        assert!(!reorder_preset_set_members(&mut members, 1, 0));
    }

    #[test]
    fn test_edit_per_set_picker_mode_grid_coords_actions_and_right_align() {
        // <= 4 scenes keeps fast 4 inline dots; > 4 switches to numbered badge + 4-column grid
        assert_eq!(edit_scene_picker_mode(4), EditScenePickerMode::InlineDots);
        assert_eq!(edit_scene_picker_mode(8), EditScenePickerMode::GridBadge);
        assert_eq!(edit_scene_picker_mode(12), EditScenePickerMode::GridBadge);
        assert_eq!(edit_scene_picker_mode(16), EditScenePickerMode::GridBadge);

        // 4-column grid coordinates for 1..=16
        assert_eq!(edit_grid_coords(0), None);
        assert_eq!(edit_grid_coords(1), Some((0, 0)));
        assert_eq!(edit_grid_coords(4), Some((3, 0)));
        assert_eq!(edit_grid_coords(5), Some((0, 1)));
        assert_eq!(edit_grid_coords(12), Some((3, 2)));
        assert_eq!(edit_grid_coords(13), Some((0, 3)));
        assert_eq!(edit_grid_coords(16), Some((3, 3)));
        assert_eq!(edit_grid_coords(17), None);

        // Action bar visibility: Reset shown whenever matching Preset Set active; Promote only when diverged
        assert_eq!(edit_set_actions_visibility(false, false), (false, false));
        assert_eq!(edit_set_actions_visibility(false, true), (false, false));
        assert_eq!(edit_set_actions_visibility(true, false), (true, false));
        assert_eq!(edit_set_actions_visibility(true, true), (true, true));

        // Active timeline resolves Preset Set override only on matching instrument
        let default_bass = vec![Marker {
            time: 0.0,
            scene: 1,
            label: "BassDef".to_string(),
        }];
        let default_gtr = vec![Marker {
            time: 0.0,
            scene: 2,
            label: "GtrDef".to_string(),
        }];
        let override_bass = vec![Marker {
            time: 0.0,
            scene: 6,
            label: "BassOvr".to_string(),
        }];
        let song = SongInfo {
            slug: "pneuma".to_string(),
            title: "Pneuma".to_string(),
            duration: 600.0,
            tracks: std::collections::BTreeMap::new(),
            timelines: song_catalog::Timelines {
                bass: default_bass.clone(),
                guitar: default_gtr.clone(),
            },
            default_inst: "bass".to_string(),
            linked: song_catalog::LinkedPresets::default(),
            preset_sets: Vec::new(),
            loops: Vec::new(),
            tabs: crate::song_catalog::TabsCfg::default(),
        };
        let pset = song_catalog::PresetSet {
            id: "set-1".to_string(),
            label: "Rig".to_string(),
            instrument: "bass".to_string(),
            member_uuids: vec!["u1".to_string(), "u2".to_string()],
            timeline_override: Some(override_bass.clone()),
            origin: song_catalog::PresetSetOrigin::Manual,
        };
        assert_eq!(
            resolve_active_timeline_markers(&song, Some(&pset), "bass"),
            override_bass
        );
        assert_eq!(
            resolve_active_timeline_markers(&song, Some(&pset), "guitar"),
            default_gtr
        );
        assert_eq!(
            resolve_active_timeline_markers(&song, None, "bass"),
            default_bass
        );

        // Edit dropdown stays right-aligned (DropdownAlign::End) at expanded multi-Preset heights with set bar
        let spec = ToolbarDropdown::Edit.spec();
        let (min_h, max_h) = spec.scroll_bounds.expect("Edit scroll bounds");
        let extra_with_bar = edit_dropdown_extra_h(4, true);
        assert!(extra_with_bar > edit_dropdown_extra_h(4, false));
        let pos = compute_floating_dropdown_pos(
            750.0,
            96.0,
            26.0,
            30.0,
            spec.width,
            860,
            600,
            extra_with_bar,
            min_h,
            max_h,
            spec.align,
        );
        assert_eq!(spec.align, DropdownAlign::End);
        assert_eq!(pos.margin_start, 0);
        assert_eq!(pos.margin_end, 84);
        assert!(pos.max_height >= min_h);
        assert!(pos.max_height <= max_h);
    }

    #[test]
    fn test_tabs_initial_playhead_extrapolates_with_loop_speed() {
        let base_mono = std::time::Instant::now() - std::time::Duration::from_millis(120);
        let mk = |playing: bool, speed: f64| crate::mpv::MpvSnapshot {
            playing,
            pos: 5.0,
            duration: 120.0,
            mode: "full".to_string(),
            speed,
            pos_mono: Some(base_mono),
        };
        assert!((mk(false, 0.75).extrapolated_pos() - 5.0).abs() < 1e-9);
        let d_half = mk(true, 0.5).extrapolated_pos() - 5.0;
        let d_one = mk(true, 1.0).extrapolated_pos() - 5.0;
        let d_fast = mk(true, 1.5).extrapolated_pos() - 5.0;
        assert!(d_half < d_one && d_one < d_fast);
        assert!((d_half / d_one - 0.5).abs() < 0.05);
        assert!((d_fast / d_one - 1.5).abs() < 0.05);
    }

    #[test]
    fn test_flush_pending_save_cancels_and_runs_once() {
        let mut pending = Some(42u32);
        let mut canceled = None;
        let mut saved = 0usize;
        assert!(flush_pending_save(
            &mut pending,
            |tid| canceled = Some(tid),
            || saved += 1,
        ));
        assert!(pending.is_none());
        assert_eq!(canceled, Some(42));
        assert_eq!(saved, 1);

        // Calling again with no pending timer is a no-op.
        assert!(!flush_pending_save(
            &mut pending,
            |_| panic!("should not cancel when no timer is pending"),
            || saved += 1,
        ));
        assert_eq!(saved, 1);
    }
}
