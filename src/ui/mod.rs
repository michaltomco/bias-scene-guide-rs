mod build_player;
pub(crate) mod css;
mod dropdowns;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod edit_drawer;
#[allow(clippy::disallowed_methods)] // Permanent UI kit implementation seam.
pub(crate) mod kit;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod legacy_css;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod licks;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod looper;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod playlists_tab;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod practice_rec;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod recall;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod recording;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod repertoire_tab;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod routines;
mod run;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod songs_dialog;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod stem_dialog;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod tabs_drawer;
mod timeline;
mod transport;
#[allow(clippy::disallowed_methods)] // legacy UI exemption
mod tuner_view;

use build_player::*;
#[allow(unused_imports)] // Loaded via theme::build_app_css in run.rs.
use css::*;
use dropdowns::*;
use edit_drawer::*;
use legacy_css::*;
use licks::*;
use looper::*;
use playlists_tab::*;
use practice_rec::*;
use recall::*;
use recording::*;
use repertoire_tab::*;
use routines::*;
use songs_dialog::*;
use stem_dialog::*;
use tabs_drawer::*;
use timeline::*;
use transport::*;
use tuner_view::*;

pub use run::run;

use crate::RecordLaunchRequest;
use crate::audio_codec::WaveformPeaks;
use crate::audio_settings::AudioMixSettings;
use crate::bias_audio::{
    AudioSinkInfo, BiasRouteSnapshot, BiasRouteStatus, BiasRouteWorker, is_focusrite_name,
    short_sink_label,
};
use crate::bias_library::{self, BiasLibrary};
use crate::gp_parser::SyncAnchor;
use crate::hypr::{self, BiasWinState};
use crate::icons;
use crate::instrument_audio::{InstrumentAudioState, InstrumentAudioWorker, MAX_INSTRUMENT_PCT};
use crate::metronome::{self, PlayMetronome};
use crate::midi::{SwitchTarget, send_scene_midi, send_target};
use crate::mpv::MpvPlayer;
use crate::playback_coordinator::{
    LoopSpec, PlaybackCoordinator, PlaybackEffect, PlaybackIntent, PlaybackPlan, PlaybackState,
    SongSnapshot, SpeedChangeSource,
};
use crate::prefs;
use crate::rec_audio;
use crate::rec_controller::{
    OpenSongRecordingRequest, RecordingController, RecordingControllerEvent,
};
use crate::rec_store::{self, RecordingLoop};
use crate::setup_session::{ActiveSetup, SetupPlan, SetupSession};
use crate::song_catalog::{
    self, ALL_TRACK_MODES, Marker, SUPPORTED_TAB_EXTS, SavedLoop, SongCatalog, SongInfo,
};
use crate::stems::{self, StemEvent, StemJobSpec, StemQuality, StemRunner, StemSource};
use crate::tab_view::{BeatPick, TabCanvas};
use crate::tabs_session::{
    TabsLoadRequest, TabsScoreKey, TabsSession, TabsUpdatePlan, clamp_playhead_pos,
    map_record_playhead,
};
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
    static BIAS_ROUTE_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static REC_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static IPC_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static STEM_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static TUNER_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static PRACTICE_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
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
const WIDTH_PRESETS: [i32; 4] = [520, 720, 1040, 1260];
const HEIGHT_PRESETS: [i32; 4] = [480, 600, 720, 840];
const COMPACT_WIDTH_THRESHOLD: i32 = 680;
const WIDE_HEADER_SUBTITLE_THRESHOLD: i32 = 960;
const PLAYER_CARD_MAX_WIDTH: i32 = 780;

#[derive(Default)]
struct ShellUiWidgets {
    player_card: Option<gtk4::Box>,
    header_subtitle: Option<Label>,
    transpose_reset_btn: Option<Button>,
    bias_preset_chip: Option<Label>,
    compact_overflow_btn: Option<Button>,
    compact_overflow_drawer: Option<gtk4::Box>,
    compact_overflow_stack: Option<gtk4::Stack>,
    compact_overflow_open: bool,
    compact_mode: bool,
    settings_scrim: Option<gtk4::Box>,
    top_dock: Option<gtk4::Box>,
    help_mode_switch: Option<kit::SwitchRow>,
}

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

fn dispatch_scene_midi(sc: i32, target_opt: Option<SwitchTarget>) {
    if let Some(target) = target_opt {
        send_target(target);
    } else if (1..=4).contains(&sc) {
        send_scene_midi(sc);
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

fn has_coord_saved_loops(loops: &[SavedLoop]) -> bool {
    loops
        .iter()
        .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
}

#[derive(Clone, PartialEq)]
struct LayoutKey {
    slug: String,
    title: String,
    duration: f64,
    tracks: BTreeMap<String, String>,
}

pub struct App {
    win: Window,
    main_loop: glib::MainLoop,
    player: MpvPlayer,
    catalog: SongCatalog,
    setup_session: SetupSession,
    layout: Option<LayoutKey>,
    size: (i32, i32),

    bias_state: BiasWinState,
    bias_launching: bool,
    launch_bias_on_start: bool,
    mix_inst: String,

    drag_preview_pos: Option<f64>,
    hover_x: Option<f64>,
    dragging: bool,
    drag_start_x: f64,

    songs_open: bool,
    songs_tab: SongsDialogTab,
    songs_expand: Option<String>,
    repertoire: crate::repertoire::RepertoireViewState,
    repertoire_ui: RepertoireUiWidgets,
    shell_ui: ShellUiWidgets,
    nudge_timer: Option<SourceId>,
    card_width: i32,
    card_height: i32,
    app_settings_open: bool,
    syncing_width: bool,
    syncing_height: bool,
    width_save_timer: Option<SourceId>,
    capture_mode: bool,
    #[allow(dead_code)] // Consumed by Phase 2 App Settings theme picker.
    theme_mode: crate::theme::ThemeMode,
    theme_registry: kit::ThemeRegistry,
    help_ctrl: kit::HelpController,
    #[allow(dead_code)] // Kept alive for live Omarchy file monitoring.
    omarchy_monitor: Option<gtk4::gio::FileMonitor>,
    omarchy_debounce: Option<SourceId>,
    last_omarchy_gen: String,
    live_theme_slug: String,
    css_provider: Option<CssProvider>,
    dropdowns: ToolbarDropdownManager,
    dropdown_hover_timers: [Option<SourceId>; ToolbarDropdown::COUNT],
    syncing_loop_speed: Cell<bool>,
    saved_loops: Vec<SavedLoop>,
    editing_loop_id: Option<String>,
    editing_loop_entry: Option<Entry>,
    count_in_timer: Option<SourceId>,
    tabs_open: bool,
    tabs_settings_open: bool,
    tab_parts_open: bool,

    tabs_session: TabsSession,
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
    bias_output_sink: String,
    bias_output_sink_shared: Arc<Mutex<String>>,
    tuner_suppress_unmute: Arc<AtomicBool>,
    bias_route_worker: BiasRouteWorker,
    bias_route_status: BiasRouteStatus,
    bias_sinks: Vec<AudioSinkInfo>,
    bias_route_status_lbl: Option<Label>,
    bias_fix_btn: Option<Button>,
    bias_sinks_box: Option<gtk4::Box>,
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
    playlists_tab: PlaylistsTabState,
    routines: RoutinesUiState,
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
    loop_ci_row: Option<gtk4::Box>,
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
    loop_add_btn: Option<Button>,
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
    tab_loop_btn: Option<Button>,
    tab_loop_clear_btn: Option<Button>,

    // Recording state
    rec_input_port: String,
    rec_input_port_shared: Arc<Mutex<String>>,
    metronome_volume: i32,
    metronome_sound: rec_audio::MetronomeSound,
    play_metro: PlayMetronome,
    audio_settings: Arc<AudioMixSettings>,
    rec_controller: RecordingController,
    rec_explicit_dir: Option<PathBuf>,
    rec_tabs_visible: bool,
    rec_play_pos_s: Option<f64>,
    rec_play_pos_mono: Option<Instant>,
    rec_play_total_s: f64,
    rec_play_mode: WaveformPlayMode,
    rec_anim_active: bool,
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
    practice_emit: Option<crate::practice_rec::PracticeEventCallback>,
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
    licks: LickModeState,
    recall: RecallUiState,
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
                a.setup_session.song().is_some() && a.win.is_visible() && ac_s(&a)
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
                    a.setup_session.song().is_some() && a.win.is_visible() && ac_r(&a)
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

fn bias_has_alert(a: &App) -> bool {
    if a.bias_state == BiasWinState::Stopped || a.bias_route_status.reamp_active {
        return false;
    }
    if a.inst_available && a.inst_vol_muted {
        return true;
    }
    a.bias_route_status.bias_running
        && (!a.bias_route_status.input_linked || !a.bias_route_status.output_linked)
}

fn active_preset_display_label(a: &App) -> Option<String> {
    if let Some(ps) = a.setup_session.active_preset_set_for_timeline()
        && !ps.label.is_empty()
    {
        return Some(ps.label.clone());
    }
    let uuid = a.setup_session.active_setup().primary_preset_uuid()?;
    BiasLibrary::global()
        .list_presets()
        .into_iter()
        .find(|p| p.uuid == uuid)
        .map(|p| p.name)
        .filter(|n| !n.is_empty())
}

fn refresh_bias_btn(a: &App) {
    let alert = bias_has_alert(a);
    if let Some(ref btn) = a.bias_btn {
        kit::set_state(
            btn,
            kit::UiState::Open,
            a.dropdowns.is_pinned(ToolbarDropdown::BiasSound),
        );
        kit::set_state(btn, kit::UiState::Warn, alert);
    }
    let running = a.bias_state != BiasWinState::Stopped;
    if let Some(ref pb) = a.bias_power_btn {
        kit::set_state(pb, kit::UiState::Active, running);
    }
    if let Some(ref pi) = a.bias_power_icon {
        pi.queue_draw();
    }
    if let Some(ref wb) = a.bias_win_btn {
        wb.set_sensitive(running);
        kit::set_state(
            wb,
            kit::UiState::Active,
            a.bias_state == BiasWinState::Visible,
        );
    }
    if let Some(ref chip) = a.shell_ui.bias_preset_chip {
        let name = active_preset_display_label(a);
        chip.set_text(name.as_deref().unwrap_or("No preset"));
        kit::set_tone(
            chip,
            if running {
                kit::Tone::Accent
            } else {
                kit::Tone::Neutral
            },
        );
    }
    if let Some(ref wi) = a.bias_win_icon {
        wi.queue_draw();
    }
    if let Some(ref icon) = a.bias_icon {
        icon.queue_draw();
    }
}

fn refresh_bias_route_widgets(a: &App) {
    let st = &a.bias_route_status;
    let (status_txt, status_tone) = if st.reamp_active {
        ("Re-amping…", kit::Tone::Warn)
    } else if !st.bias_running {
        ("Offline", kit::Tone::Neutral)
    } else if a.inst_available && a.inst_vol_muted {
        ("Muted", kit::Tone::Warn)
    } else if !st.input_linked || !st.output_linked {
        ("Not routed", kit::Tone::Warn)
    } else if let Some(ref sink) = st.output_sink {
        let lbl = a
            .bias_sinks
            .iter()
            .find(|s| s.name == *sink)
            .map(short_sink_label)
            .unwrap_or_else(|| sink.clone());
        return refresh_bias_route_labels(
            a,
            &lbl,
            if is_focusrite_name(sink) {
                kit::Tone::Ok
            } else {
                kit::Tone::Neutral
            },
        );
    } else {
        ("Not routed", kit::Tone::Warn)
    };
    refresh_bias_route_labels(a, status_txt, status_tone);
}

fn refresh_bias_route_labels(a: &App, status_txt: &str, status_tone: kit::Tone) {
    if let Some(ref lbl) = a.bias_route_status_lbl {
        lbl.set_text(status_txt);
        kit::set_tone(lbl, status_tone);
    }
    if let Some(ref fix_btn) = a.bias_fix_btn {
        let st = &a.bias_route_status;
        let muted = a.inst_available && a.inst_vol_muted;
        let needs_route = st.bias_running
            && !st.reamp_active
            && (!st.input_linked
                || !st.output_linked
                || (st.focusrite_available && !st.routed_to_focusrite));
        let show_fix = !st.reamp_active && (muted || needs_route);
        fix_btn.set_visible(show_fix);
        if show_fix {
            let label = if muted && st.routed_to_focusrite {
                "Unmute BIAS FX 2"
            } else if muted {
                "Unmute & Play Focusrite"
            } else {
                "Route to Focusrite"
            };
            if let Some(lbl) = fix_btn.child().and_then(|c| c.downcast::<Label>().ok()) {
                lbl.set_text(label);
            }
        }
    }
}

fn rebuild_bias_sinks_list(app: &Rc<RefCell<App>>) {
    let (sinks_box, sinks, active_sink, ctx) = {
        let a = app.borrow();
        (
            a.bias_sinks_box.clone(),
            a.bias_sinks.clone(),
            a.bias_route_status.output_sink.clone(),
            a.kit_ctx(),
        )
    };
    let Some(container) = sinks_box else {
        return;
    };
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    for sink in sinks {
        let is_active = active_sink.as_deref() == Some(sink.name.as_str());
        let label = short_sink_label(&sink);
        let btn = kit::action_btn(&label, None, kit::ButtonVariant::CardRow, None, &ctx);
        kit::set_state(&btn, kit::UiState::Selected, is_active);
        btn.set_halign(Align::Fill);
        btn.set_hexpand(true);
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        if let Some(lbl) = btn.child().and_then(|c| c.downcast::<Label>().ok()) {
            lbl.set_xalign(0.0);
            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        }
        let target_pref = if sink.is_focusrite {
            String::new()
        } else {
            sink.name.clone()
        };
        let target_sink = sink.name.clone();
        let app_c = app.clone();
        btn.connect_clicked(move |_| {
            {
                let mut a = app_c.borrow_mut();
                a.bias_output_sink = target_pref.clone();
                if let Ok(mut shared) = a.bias_output_sink_shared.lock() {
                    *shared = target_pref.clone();
                }
                a.bias_route_worker
                    .request_switch_output(target_sink.clone(), true, true);
                a.inst_audio.request_refresh();
            }
            schedule_prefs_save(&app_c, true);
        });
        container.append(&btn);
    }
}

fn apply_bias_route_snapshot(app: &Rc<RefCell<App>>, snap: BiasRouteSnapshot) {
    let mut needs_rebuild = false;
    {
        let mut a = app.borrow_mut();
        if a.bias_sinks != snap.sinks || a.bias_route_status.output_sink != snap.status.output_sink
        {
            a.bias_sinks = snap.sinks;
            needs_rebuild = true;
        }
        a.bias_route_status = snap.status;
        if let Some(err) = snap.last_error {
            eprintln!("[bias-audio] {err}");
        }
        refresh_bias_btn(&a);
        refresh_bias_route_widgets(&a);
    }
    if needs_rebuild {
        rebuild_bias_sinks_list(app);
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
    pub(super) fn kit_ctx(&self) -> kit::UiKitContext {
        let ctx = kit::UiKitContext::new(self.theme_registry.clone());
        ctx.set_help_hook(self.help_ctrl.as_hook());
        ctx
    }

    pub(super) fn pb(&self) -> &PlaybackState {
        self.playback_coord.state()
    }

    pub(super) fn display_pos(&self) -> f64 {
        self.drag_preview_pos.unwrap_or(self.pb().position_s)
    }

    pub(super) fn rec_open(&self) -> bool {
        self.pb().rec_drawer_open
    }

    fn rec_running(&self) -> bool {
        self.rec_controller.snapshot().is_capturing
    }

    fn active_rec_loop(&self) -> Option<RecordingLoop> {
        self.rec_controller.snapshot().selected_loop
    }

    fn active_member_count(&self) -> usize {
        self.setup_session.active_member_count()
    }

    fn active_scene_capacity(&self) -> i32 {
        self.setup_session.scene_capacity()
    }

    fn active_preset_set_for_timeline(&self) -> Option<&song_catalog::PresetSet> {
        self.setup_session.active_preset_set_for_timeline()
    }

    fn active_tab_part_key(&self) -> Option<String> {
        self.setup_session
            .active_tab_part_key()
            .map(|s| s.to_string())
    }

    fn run_setup_transition(
        &mut self,
        f: impl FnOnce(&mut SetupSession, &SongCatalog) -> SetupPlan,
    ) -> SetupPlan {
        f(&mut self.setup_session, &self.catalog)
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
        clear_edit_error,
        auto_btn_sensitive,
    ) = {
        let mut a = app.borrow_mut();
        if plan.prefs_patch.is_some() {
            save_current_prefs(&a);
        }
        let reload_song_opt = if plan.reload_song_audio_ui {
            plan.song_loaded.clone()
        } else {
            None
        };
        if reload_song_opt.is_none() {
            let marker_times = a.setup_session.markers().iter().map(|m| m.time).collect();
            a.playback_coord.handle(PlaybackIntent::UpdateSceneMarkers {
                times: marker_times,
            });
            if plan.rebuild_edit_rows {
                a.edit_picker_row = None;
            }
            if let Some(ref ab) = a.auto_btn {
                ab.set_sensitive(plan.auto_btn_sensitive);
            }
            if (plan.preferred_tab_part.is_some() || plan.clear_tab_part_to_default)
                && let Some(song) = a.setup_session.song().cloned()
            {
                let tcfg = a.catalog.song_tabs_cfg(&song.slug);
                let dur = if a.pb().duration_s > 0.0 {
                    a.pb().duration_s
                } else {
                    song.duration
                };
                let tabs_plan = a.tabs_session.apply_part_preference(
                    plan.preferred_tab_part,
                    song.tabs.default_part,
                    &tcfg,
                    dur,
                );
                execute_tabs_plan(&mut a, tabs_plan);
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
            plan.refresh_edit_set_bar,
            plan.auto_btn_sensitive,
        )
    };

    if let Some(info) = reload_song_opt {
        render_song_info(app, info, true, true, false);
        let a = app.borrow();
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
    } else if clear_edit_error {
        set_edit_error(&app.borrow(), None);
    }
}

fn rebuild_scene_semaphore(app: &Rc<RefCell<App>>) {
    let (sem_box_opt, cap, edit_open, ctx) = {
        let a = app.borrow();
        (
            a.scene_semaphore_box.clone(),
            a.active_scene_capacity(),
            a.dropdowns.is_open(ToolbarDropdown::Edit),
            a.kit_ctx(),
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
        kit::add_class(&row, kit::UiClass::ToolbarGroup);
        row.set_halign(Align::Center);
        for sc in row_start..=row_end {
            let sb = Button::new();
            kit::add_class(&sb, kit::UiClass::BtnFlatIcon);
            sb.set_focusable(false);
            sb.set_focus_on_click(false);
            ctx.register_help(
                &sb,
                kit::HelpSpec {
                    title: "Switch BIAS FX 2 scene",
                    shortcut: scene_hotkey_label(sc),
                    body: None,
                },
            );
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
                    (r, r && a.setup_session.active_scene() == Some(sc))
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
    let plan = {
        let mut a = app.borrow_mut();
        if a.bias_state == BiasWinState::Stopped {
            return;
        }
        a.setup_session.select_scene_manual(scene_num)
    };
    if plan.refresh_scene_buttons {
        let midi_switch = plan.midi_switch.clone();
        execute_setup_plan(
            app,
            SetupPlan {
                midi_switch: None,
                ..plan
            },
        );
        dispatch_scene_midi(scene_num, midi_switch);
    }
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
            a.rec_open(),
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
    let is_compact = card_w < COMPACT_WIDTH_THRESHOLD;
    let show_subtitle = card_w >= WIDE_HEADER_SUBTITLE_THRESHOLD;
    {
        let mut a = app.borrow_mut();
        a.shell_ui.compact_mode = is_compact;
        for btn in a.mode_btns.values() {
            kit::set_state(btn, kit::UiState::Compact, is_compact);
        }
        if let Some(ref b) = a.transpose_btn {
            b.set_visible(!is_compact);
        }
        if let Some(ref b) = a.metro_btn {
            b.set_visible(!is_compact);
        }
        if let Some(ref b) = a.tuner_btn {
            b.set_visible(!is_compact);
        }
        if let Some(ref b) = a.edit_btn {
            b.set_visible(!is_compact);
        }
        if let Some(ref b) = a.shell_ui.compact_overflow_btn {
            b.set_visible(is_compact);
        }
        if !is_compact {
            a.shell_ui.compact_overflow_open = false;
            if let Some(ref d) = a.shell_ui.compact_overflow_drawer {
                d.set_visible(false);
            }
        }
        if let Some(ref sub) = a.shell_ui.header_subtitle {
            sub.set_visible(show_subtitle && !sub.text().is_empty());
        }
        if let Some(ref card) = a.shell_ui.player_card {
            kit::set_state(card, kit::UiState::TabsCollapsed, !tabs_open);
            card.set_vexpand(tabs_open);
            if tabs_open {
                card.set_halign(Align::Fill);
                card.set_valign(Align::Fill);
                card.set_size_request(-1, -1);
            } else {
                card.set_halign(Align::Center);
                card.set_valign(Align::Center);
                card.set_size_request(PLAYER_CARD_MAX_WIDTH.min((card_w - 32).max(320)), -1);
            }
        }
        if let Some(ref pop) = a.routines.queue_popover
            && let (Some(dock), Some(ov)) = (&a.shell_ui.top_dock, &a.card_overlay)
            && dock.is_visible()
        {
            let top_y = dock
                .compute_point(ov, &Point::new(0.0, dock.height() as f32))
                .map(|pt| (pt.y() as f64 + 6.0).round() as i32)
                .unwrap_or(44)
                .max(4);
            pop.set_margin_top(top_y);
        }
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
    if a.capture_mode {
        return;
    }
    let state_file = state_file_path();
    let (last_song, last_preset_uuid, last_preset_set_id) = a.setup_session.prefs_identity();
    let existing = prefs::load_prefs(&state_file);
    if let Err(e) = prefs::save_prefs(
        &state_file,
        &prefs::UserPrefs {
            auto_switch: a.setup_session.auto_switch(),
            card_width: a.card_width,
            card_height: a.card_height,
            last_song,
            last_preset_uuid,
            last_preset_set_id,
            rec_input_port: a.rec_input_port.clone(),
            bias_output_sink: a.bias_output_sink.clone(),
            metronome_volume: a.metronome_volume,
            launch_bias_on_start: a.launch_bias_on_start,
            metronome_sound: a.metronome_sound,
            loop_count_in: a.pb().loop_count_in,
            loop_silent_count_in: a.pb().loop_silent_count_in,
            practice_latency_ms: a.practice_latency_ms,
            routine_cue_chime: a.routines.routine_cue_chime,
            last_routine_id: a.routines.last_routine_id.clone(),
            repertoire_sort: a.repertoire.sort,
            recall_enabled: a.recall.enabled,
            recall_duration_mins: a.recall.duration_mins,
            recall_export_format: a.recall.export_format,
            recall_export_dir: a.recall.export_dir.clone(),
            theme_mode: a.theme_mode,
            hover_help_delay: match a.help_ctrl.delay_ms() {
                0 => prefs::HoverHelpDelay::Off,
                2000 => prefs::HoverHelpDelay::TwoSeconds,
                _ => prefs::HoverHelpDelay::FiveSeconds,
            },
            practice_hub_tab: existing.practice_hub_tab,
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
        lbl.set_text(&format!("{} px", w));
    }
    if let Some(sc) = ws_opt
        && (sc.value() - w as f64).abs() > 0.5
    {
        sc.set_value(w as f64);
    }
    for (pw, btn) in w_presets {
        kit::set_state(&btn, kit::UiState::Active, pw == w);
    }
    if let Some(lbl) = hl_opt {
        lbl.set_text(&format!("{} px", h));
    }
    if let Some(sc) = hs_opt
        && (sc.value() - h as f64).abs() > 0.5
    {
        sc.set_value(h as f64);
    }
    for (ph, btn) in h_presets {
        kit::set_state(&btn, kit::UiState::Active, ph == h);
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
    refresh_top_dock(&app.borrow());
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
    let (drawer_opt, btn_opt, icon_opt, ov_opt, scrim_opt) = {
        let mut a = app.borrow_mut();
        a.app_settings_open = open;
        (
            a.app_settings_drawer.clone(),
            a.app_settings_btn.clone(),
            a.app_settings_icon.clone(),
            a.card_overlay.clone(),
            a.shell_ui.settings_scrim.clone(),
        )
    };
    if let Some(scrim) = scrim_opt {
        scrim.set_visible(open);
    }
    if let Some(drawer) = drawer_opt {
        if open && let (Some(ov), Some(btn)) = (ov_opt, btn_opt.as_ref()) {
            let top_y = btn
                .compute_point(&ov, &Point::new(0.0, btn.height() as f32))
                .map(|pt| (pt.y() as f64 + 4.0).round() as i32)
                .unwrap_or(42)
                .max(42);
            if drawer.margin_top() != top_y {
                drawer.set_margin_top(top_y);
            }
        }
        drawer.set_visible(open);
    }
    if let Some(btn) = btn_opt {
        kit::set_state(&btn, kit::UiState::Open, open);
    }
    if let Some(icon) = icon_opt {
        icon.queue_draw();
    }
}

fn preset_connected_for_auto(a: &App) -> bool {
    a.setup_session.preset_connected_for_auto(&a.catalog)
}

fn maybe_auto_switch(app: &Rc<RefCell<App>>, force: bool) {
    let plan = {
        let mut a = app.borrow_mut();
        if a.licks.in_lick_mode() {
            return;
        }
        let pos = a.pb().position_s;
        let playing = a.pb().playing;
        a.run_setup_transition(|ss, cat| ss.on_playhead_tick(cat, pos, playing, force))
    };
    if let Some(target) = plan.midi_switch {
        refresh_scene_btns(&app.borrow());
        send_target(target);
    }
}

fn snap_tab_clock(a: &mut App, pos: Option<f64>) {
    let target = pos.unwrap_or(a.pb().position_s);
    let speed = a.player.speed();
    a.tabs_session.snap_playhead(target, speed);
}

fn refresh_tab_canvas_pos(a: &App, interpolated: bool) {
    let Some(ref tc) = a.tab_canvas else {
        return;
    };
    if !a.tabs_open || !a.tabs_session.has_score() {
        return;
    }
    let raw_pos = if interpolated {
        a.tabs_session.smooth_pos()
    } else {
        a.display_pos()
    };
    let in_preroll =
        a.play_metro.active_count_in_mode() == Some(metronome::LoopCountInMode::PreRoll);
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
    };
    let pos = clamp_playhead_pos(raw_pos, dur, a.pb().loop_range, in_preroll);
    tc.set_state(pos);
}

fn ensure_tab_anim(app: &Rc<RefCell<App>>) {
    let tc_opt = {
        let mut a = app.borrow_mut();
        if a.anim_active
            || !a.tabs_open
            || !a.pb().playing
            || !a.win.is_visible()
            || !a.tabs_session.has_score()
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
                || !a.pb().playing
                || !a.win.is_visible()
                || !a.tabs_session.has_score()
            {
                a.anim_active = false;
                a.tabs_session.reset_playhead_clock();
                return ControlFlow::Break;
            }
            let snap = a.player.snapshot();
            if !snap.playing {
                a.anim_active = false;
                a.tabs_session.reset_playhead_clock();
                return ControlFlow::Break;
            }
            let base_speed = crate::mpv::clamp_speed(snap.speed);
            let raw_pos =
                a.tabs_session
                    .step_playhead(fc.frame_time(), snap.extrapolated_pos(), base_speed);
            let in_preroll =
                a.play_metro.active_count_in_mode() == Some(metronome::LoopCountInMode::PreRoll);
            let dur = if snap.duration > 0.0 {
                snap.duration
            } else if a.pb().duration_s > 0.0 {
                a.pb().duration_s
            } else {
                a.setup_session.song().map(|s| s.duration).unwrap_or(0.0)
            };
            let pos = clamp_playhead_pos(raw_pos, dur, a.pb().loop_range, in_preroll);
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
    let min_dur = if a.licks.in_lick_mode() { 0.1 } else { 1.0 };
    let dur = (if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        a.setup_session
            .song()
            .map(|s| s.duration)
            .unwrap_or(min_dur)
    })
    .max(min_dur);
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
    let Some(song) = a.setup_session.song() else {
        return;
    };
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        song.duration
    };
    if let Some(ref pb) = a.play_btn {
        kit::set_state(pb, kit::UiState::Active, a.pb().playing);
    }
    if let Some(ref pi) = a.play_icon {
        pi.queue_draw();
    }
    for (mk, btn) in &a.mode_btns {
        btn.set_sensitive(song.tracks.contains_key(mk));
        kit::set_state(btn, kit::UiState::Active, &a.pb().mix_mode == mk);
    }
    for ic in a.mode_icons.values() {
        ic.queue_draw();
    }
    if let Some(ref ab) = a.auto_btn {
        ab.set_sensitive(!a.setup_session.markers().is_empty());
        kit::set_state(ab, kit::UiState::Muted, !preset_connected_for_auto(a));
        kit::set_state(ab, kit::UiState::Active, a.setup_session.auto_switch());
    }
    if let Some(ref ai) = a.auto_icon {
        ai.queue_draw();
    }
    if let Some(ref tc) = a.time_cur {
        tc.set_text(&fmt_time(a.display_pos()));
    }
    if let Some(ref tt) = a.time_tot {
        tt.set_text(&fmt_time(dur));
    }
    if let Some(ref tl) = a.timeline {
        tl.queue_draw();
    }
    update_hover_pill(a);
    if !(a.pb().playing && a.anim_active) {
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
        let follow = {
            let mut a = app.borrow_mut();
            let snapshot = SongSnapshot {
                slug: song.slug.clone(),
                duration_s: song.duration,
                available_mixes: ALL_TRACK_MODES
                    .iter()
                    .filter(|m| song.tracks.contains_key(**m))
                    .map(|m| (*m).to_string())
                    .collect(),
                scene_marker_times: a.setup_session.markers().iter().map(|m| m.time).collect(),
                loops: song
                    .loops
                    .iter()
                    .map(|l| LoopSpec {
                        id: l.id.clone(),
                        start_s: l.start_s,
                        end_s: l.end_s,
                    })
                    .collect(),
            };
            let (_, follow) =
                dispatch_playback_borrowed(&mut a, PlaybackIntent::SwitchSong { song: snapshot });
            let slug_changed = a.practice_engine_slug != song.slug;
            if let Some(ref eng) = a.practice_engine {
                let tracks_map: BTreeMap<String, PathBuf> = song
                    .tracks
                    .iter()
                    .map(|(k, v)| (k.clone(), PathBuf::from(v)))
                    .collect();
                eng.update_tracks(Arc::new(
                    crate::ffmpeg_decoder::FileBackingSourceFactory::new(tracks_map),
                ));
            }
            if slug_changed {
                a.practice_engine_slug = song.slug.clone();
                a.practice_count_in_text = None;
                a.practice_error_msg = None;
            }
            follow
        };
        run_playback_followups(app, follow);
    }
    if same_layout {
        let (songs_op, edit_op, loop_op, tabs_op) = {
            let mut a = app.borrow_mut();
            set_edit_error(&a, None);
            let loops_changed = a.saved_loops != song.loops;
            if loops_changed {
                a.saved_loops = song.loops.clone();
            }
            if bank_changed {
                let def_inst = song.default_inst.clone();
                let _ = a.run_setup_transition(|ss, cat| ss.set_timeline_inst(cat, &def_inst));
            }
            if let Some(sm) = a.setup_session.song_mut() {
                *sm = song;
            }
            refresh_edit_set_bar(&a);
            if let Some(ref ab) = a.auto_btn {
                ab.set_sensitive(!a.setup_session.markers().is_empty());
            }
            let prev_tab_sig = a.tabs_session.view_sig().map(|s| s.to_string());
            let had_tab_score = a.tabs_session.has_score();
            ensure_tabs_for_saved_loops(&mut a);
            let tabs_changed = a.tabs_session.view_sig() != prev_tab_sig.as_deref()
                || a.tabs_session.has_score() != had_tab_score;
            if loops_changed
                || (tabs_changed && a.pb().loop_enabled && a.pb().selected_loop_id.is_some())
            {
                let loops = resolved_loop_specs(&a);
                let _ = dispatch_playback_borrowed(
                    &mut a,
                    PlaybackIntent::SyncLoops {
                        loops,
                        seek_to_start: false,
                    },
                );
            } else {
                refresh_player_widgets(&a);
            }
            (
                a.songs_open,
                a.dropdowns.is_open(ToolbarDropdown::Edit),
                a.dropdowns.is_open(ToolbarDropdown::Looper) && loops_changed,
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
            {
                let mut a = app.borrow_mut();
                if let Some(song) = a.setup_session.song().cloned() {
                    let tcfg = a.catalog.song_tabs_cfg(&song.slug);
                    let pref = a
                        .active_tab_part_key()
                        .and_then(|k| a.catalog.preferred_tabs_part(&song.slug, &k));
                    let dur = if a.pb().duration_s > 0.0 {
                        a.pb().duration_s
                    } else {
                        song.duration
                    };
                    let tabs_plan =
                        a.tabs_session
                            .apply_part_preference(pref, tcfg.default_part, &tcfg, dur);
                    execute_tabs_plan(&mut a, tabs_plan);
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
        a.mix_inst = song_catalog::pick_default_mix_instrument(&song.default_inst, &song.tracks);
        a.edit_picker_row = None;
        if let Some(sm) = a.setup_session.song_mut() {
            *sm = song.clone();
        }
        refresh_edit_set_bar(&a);
        a.songs_open = false;
        a.songs_expand = None;
        a.app_settings_open = false;
        a.player.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        }
        a.saved_loops = song.loops.clone();
        a.tabs_open = false;
        a.tabs_settings_open = false;
        a.tab_parts_open = false;
        clear_song_tabs_state(&mut a, None);
        a.rec_anim_active = false;
        a.rec_tab_parts_open = false;
        a.rec_controller.close_session();
        a.rec_explicit_dir = None;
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
        a.card_width.clamp(prefs::MIN_CARD_W, prefs::MAX_CARD_W)
    };
    let init_card_h = app
        .borrow()
        .card_height
        .clamp(prefs::MIN_CARD_H, prefs::MAX_CARD_H);
    let ctx = app.borrow().kit_ctx();
    let root_box = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&root_box, kit::UiClass::Win);
    root_box.set_size_request(480, -1);
    root_box.set_hexpand(true);
    root_box.set_vexpand(true);

    // 36px Header: Recall Buffer (start) | Ellipsized Song · Preset/Set (center) | Help pill + Practice Hub + App Settings gear (end)
    let songs_btn = Button::new();
    kit::add_class(&songs_btn, kit::UiClass::BtnGhost);
    let songs_btn_row = gtk4::Box::new(Orientation::Horizontal, 4);
    songs_btn_row.set_valign(Align::Center);
    let songs_title_lbl = Label::builder()
        .label(&song.title)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(32)
        .build();
    kit::add_class(&songs_title_lbl, kit::UiClass::HeaderTitle);
    let active_preset_suffix = {
        let a = app.borrow();
        active_preset_display_label(&a)
            .map(|n| format!("· {n}"))
            .unwrap_or_default()
    };
    let header_subtitle = Label::builder()
        .label(&active_preset_suffix)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(24)
        .build();
    kit::add_class(&header_subtitle, kit::UiClass::HeaderSubtitle);
    header_subtitle.set_visible(
        init_card_w >= WIDE_HEADER_SUBTITLE_THRESHOLD && !active_preset_suffix.is_empty(),
    );
    let songs_chev = kit::IconView::new(icons::UiIcon::ChevronDown, 12, &ctx.registry);
    songs_btn_row.append(&songs_title_lbl);
    songs_btn_row.append(&header_subtitle);
    songs_btn_row.append(&songs_chev.area);
    songs_btn.set_child(Some(&songs_btn_row));
    songs_btn.set_halign(Align::Center);
    songs_btn.set_focusable(false);
    songs_btn.set_focus_on_click(false);
    ctx.register_help(
        &songs_btn,
        kit::HelpSpec {
            title: "Song catalog",
            shortcut: None,
            body: Some("Switch songs, parts & playlists"),
        },
    );
    let app_sb = app.clone();
    songs_btn.connect_clicked(move |_| {
        let op = !app_sb.borrow().songs_open;
        set_songs_open(&app_sb, op);
    });

    // Lick Mode header center: LICK badge + title + return pill
    let header_lick_box = gtk4::Box::new(Orientation::Horizontal, 6);
    header_lick_box.set_halign(Align::Center);
    header_lick_box.set_valign(Align::Center);
    header_lick_box.set_visible(false);
    let lick_badge = kit::pill_label("LICK", kit::Tone::Accent, None, &ctx);
    let header_lick_title = Label::builder()
        .label("")
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    kit::add_class(&header_lick_title, kit::UiClass::HeaderTitle);
    let header_return_btn = kit::action_btn(
        "Song",
        Some(icons::UiIcon::Back),
        kit::ButtonVariant::Pill,
        Some(kit::HelpSpec {
            title: "Return to song",
            shortcut: None,
            body: None,
        }),
        &ctx,
    );
    header_return_btn.set_focusable(false);
    header_return_btn.set_focus_on_click(false);
    let app_ret = app.clone();
    header_return_btn.connect_clicked(move |_| exit_lick_mode_to_return_song(&app_ret));
    header_lick_box.append(&lick_badge);
    header_lick_box.append(&header_lick_title);
    header_lick_box.append(&header_return_btn);

    let header_center = gtk4::Box::new(Orientation::Horizontal, 0);
    header_center.set_halign(Align::Center);
    header_center.append(&songs_btn);
    header_center.append(&header_lick_box);

    let practice_hub_btn = build_practice_hub_btn(app);
    let practice_hub_drawer = build_practice_hub_drawer(app, &practice_hub_btn);

    let app_settings_btn = Button::new();
    kit::add_class(&app_settings_btn, kit::UiClass::BtnFlatIcon);
    app_settings_btn.set_valign(Align::Center);
    app_settings_btn.set_focusable(false);
    app_settings_btn.set_focus_on_click(false);
    let app_settings_icon = DrawingArea::new();
    app_settings_icon.set_content_width(16);
    app_settings_icon.set_content_height(16);
    app_settings_icon.set_halign(Align::Center);
    app_settings_icon.set_valign(Align::Center);
    app_settings_icon.set_can_target(false);
    let app_asi = app.clone();
    app_settings_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_asi.borrow();
        let pal = a.theme_registry.palette();
        icons::draw_ui_icon(
            cr,
            w as f64,
            h as f64,
            icons::UiIcon::Gear,
            &pal,
            a.app_settings_open,
        );
    });
    ctx.registry.register_area(&app_settings_icon);
    app_settings_btn.set_child(Some(&app_settings_icon));
    ctx.register_help(
        &app_settings_btn,
        kit::HelpSpec {
            title: "App settings",
            shortcut: None,
            body: Some("Theme, help, window size & audio"),
        },
    );
    let app_asb = app.clone();
    app_settings_btn.connect_clicked(move |_| {
        let op = !app_asb.borrow().app_settings_open;
        set_app_settings_open(&app_asb, op);
    });

    let help_pill = app.borrow().help_ctrl.help_pill.clone();
    if let Some(parent) = help_pill.parent()
        && let Ok(bx) = parent.downcast::<gtk4::Box>()
    {
        bx.remove(&help_pill);
    }

    let header_end = gtk4::Box::new(Orientation::Horizontal, 4);
    header_end.set_valign(Align::Center);
    header_end.append(&help_pill);
    header_end.append(&practice_hub_btn);
    header_end.append(&app_settings_btn);

    let recall_pill = build_recall_pill(app);
    let (recall_drawer, recall_widgets) = build_recall_drawer(app);

    let header_row = CenterBox::new();
    kit::add_class(&header_row, kit::UiClass::Header);
    header_row.set_hexpand(true);
    header_row.set_start_widget(Some(&recall_pill));
    header_row.set_center_widget(Some(&header_center));
    header_row.set_end_widget(Some(&header_end));
    root_box.append(&header_row);

    let top_dock = build_top_dock(app);
    root_box.append(&top_dock);

    // Tier 2 App Settings sheet (End, max 300px, scrollable, custom switch_row)
    let settings_body = gtk4::Box::new(Orientation::Vertical, 8);

    // Section 1: Appearance & Help
    settings_body.append(&kit::section_header("APPEARANCE & HELP"));
    let init_theme_mode = app.borrow().theme_mode;
    let theme_seg = kit::segmented_group(
        &[
            (crate::theme::ThemeMode::System, "System", None),
            (crate::theme::ThemeMode::Dark, "Dark", None),
            (crate::theme::ThemeMode::Light, "Light", None),
        ],
        init_theme_mode,
        &ctx,
        {
            let app_th = app.clone();
            move |mode| {
                run::apply_theme_mode(&app_th, mode);
                schedule_prefs_save(&app_th, true);
            }
        },
    );
    settings_body.append(&theme_seg.widget);

    let init_delay = match app.borrow().help_ctrl.delay_ms() {
        0 => prefs::HoverHelpDelay::Off,
        2000 => prefs::HoverHelpDelay::TwoSeconds,
        _ => prefs::HoverHelpDelay::FiveSeconds,
    };
    let delay_seg = kit::segmented_group(
        &[
            (prefs::HoverHelpDelay::FiveSeconds, "5s", None),
            (prefs::HoverHelpDelay::TwoSeconds, "2s", None),
            (prefs::HoverHelpDelay::Off, "Off", None),
        ],
        init_delay,
        &ctx,
        {
            let app_dl = app.clone();
            move |delay| {
                app_dl.borrow().help_ctrl.set_delay(delay);
                schedule_prefs_save(&app_dl, true);
            }
        },
    );
    let delay_row = gtk4::Box::new(Orientation::Horizontal, 8);
    delay_row.set_valign(Align::Center);
    let delay_lbl = Label::builder()
        .label("Hover Help")
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&delay_lbl, kit::UiClass::TextBody);
    delay_row.append(&delay_lbl);
    delay_row.append(&delay_seg.widget);
    settings_body.append(&delay_row);

    let help_mode_sw = kit::switch_row(
        "Help Mode (F1)",
        app.borrow().help_ctrl.is_help_mode(),
        None,
        &ctx,
        {
            let app_hm = app.clone();
            move |on| {
                app_hm.borrow().help_ctrl.set_help_mode(on);
                if on {
                    set_app_settings_open(&app_hm, false);
                }
            }
        },
    );
    settings_body.append(&help_mode_sw.row);
    {
        let sw_sync = help_mode_sw.clone();
        app.borrow().help_ctrl.set_on_mode_change(move |on| {
            sw_sync.set_active(on);
        });
    }

    let sep0 = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep0, kit::UiClass::Divider);
    settings_body.append(&sep0);

    // Section 2: Window Size
    settings_body.append(&kit::section_header("WINDOW SIZE"));
    let width_hdr = gtk4::Box::new(Orientation::Horizontal, 8);
    let width_title = Label::builder()
        .label("Width")
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&width_title, kit::UiClass::TextBody);
    let width_val_lbl = Label::builder()
        .label(format!("{} px", init_card_w))
        .xalign(1.0)
        .width_chars(7)
        .build();
    kit::add_class(&width_val_lbl, kit::UiClass::TextMono);
    width_hdr.append(&width_title);
    width_hdr.append(&width_val_lbl);
    settings_body.append(&width_hdr);

    let width_ctrl = gtk4::Box::new(Orientation::Horizontal, 4);
    let w_minus_ib = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Narrower window",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let w_minus = w_minus_ib.button;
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
    kit::add_class(&width_scale, kit::UiClass::Slider);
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
    let w_plus_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Wider window",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let w_plus = w_plus_ib.button;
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
    settings_body.append(&width_ctrl);

    let preset_row = gtk4::Box::new(Orientation::Horizontal, 4);
    preset_row.set_homogeneous(true);
    let mut width_preset_btns = Vec::new();
    for pw in WIDTH_PRESETS {
        let pb = kit::action_btn(
            &format!("{}", pw),
            None,
            kit::ButtonVariant::Segmented,
            None,
            &ctx,
        );
        kit::set_state(&pb, kit::UiState::Active, pw == init_card_w);
        pb.set_focusable(false);
        pb.set_focus_on_click(false);
        let app_pb = app.clone();
        pb.connect_clicked(move |_| {
            set_card_width(&app_pb, pw, true);
        });
        preset_row.append(&pb);
        width_preset_btns.push((pw, pb));
    }
    settings_body.append(&preset_row);

    let height_hdr = gtk4::Box::new(Orientation::Horizontal, 8);
    let height_title = Label::builder()
        .label("Height")
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&height_title, kit::UiClass::TextBody);
    let height_val_lbl = Label::builder()
        .label(format!("{} px", init_card_h))
        .xalign(1.0)
        .width_chars(7)
        .build();
    kit::add_class(&height_val_lbl, kit::UiClass::TextMono);
    height_hdr.append(&height_title);
    height_hdr.append(&height_val_lbl);
    settings_body.append(&height_hdr);

    let height_ctrl = gtk4::Box::new(Orientation::Horizontal, 4);
    let h_minus_ib = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Shorter window",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let h_minus = h_minus_ib.button;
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
    kit::add_class(&height_scale, kit::UiClass::Slider);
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
    let h_plus_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Taller window",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    let h_plus = h_plus_ib.button;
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
    settings_body.append(&height_ctrl);

    let h_preset_row = gtk4::Box::new(Orientation::Horizontal, 4);
    h_preset_row.set_homogeneous(true);
    let mut height_preset_btns = Vec::new();
    for ph in HEIGHT_PRESETS {
        let pb = kit::action_btn(
            &format!("{}", ph),
            None,
            kit::ButtonVariant::Segmented,
            None,
            &ctx,
        );
        kit::set_state(&pb, kit::UiState::Active, ph == init_card_h);
        pb.set_focusable(false);
        pb.set_focus_on_click(false);
        let app_pb = app.clone();
        pb.connect_clicked(move |_| {
            set_card_height(&app_pb, ph, true);
        });
        h_preset_row.append(&pb);
        height_preset_btns.push((ph, pb));
    }
    settings_body.append(&h_preset_row);

    let sep2 = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep2, kit::UiClass::Divider);
    settings_body.append(&sep2);

    // Section 3: Audio & BIAS FX 2
    settings_body.append(&kit::section_header("AUDIO & BIAS FX 2"));
    let port_hdr = Label::builder().label("DI Input Port").xalign(0.0).build();
    kit::add_class(&port_hdr, kit::UiClass::TextBody);
    settings_body.append(&port_hdr);

    let rec_port_entry = Entry::new();
    kit::add_class(&rec_port_entry, kit::UiClass::Input);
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
    settings_body.append(&rec_port_entry);

    let launch_bias_sw = kit::switch_row(
        "Launch BIAS FX 2 on start",
        app.borrow().launch_bias_on_start,
        None,
        &ctx,
        {
            let app_lbc = app.clone();
            move |on| {
                {
                    let mut a = app_lbc.borrow_mut();
                    if a.launch_bias_on_start == on {
                        return;
                    }
                    a.launch_bias_on_start = on;
                }
                schedule_prefs_save(&app_lbc, false);
            }
        },
    );
    settings_body.append(&launch_bias_sw.row);

    let routine_chime_sw = kit::switch_row(
        "Routine Cue Chime",
        app.borrow().routines.routine_cue_chime,
        None,
        &ctx,
        {
            let app_rc = app.clone();
            move |on| {
                {
                    let mut a = app_rc.borrow_mut();
                    if a.routines.routine_cue_chime == on {
                        return;
                    }
                    a.routines.routine_cue_chime = on;
                }
                schedule_prefs_save(&app_rc, false);
            }
        },
    );
    settings_body.append(&routine_chime_sw.row);

    let sep3 = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep3, kit::UiClass::Divider);
    settings_body.append(&sep3);

    // Section 4: Recall Buffer (header emitted by recall.rs)
    append_recall_settings_section(app, &settings_body);

    let settings_sheet = kit::SheetFrame::new("App Settings", &settings_body, &ctx);
    settings_sheet.set_max_content_height((init_card_h - 96).clamp(180, 720));
    {
        let app_sc = app.clone();
        settings_sheet.set_close_handler(move || {
            set_app_settings_open(&app_sc, false);
        });
    }
    let app_settings_drawer = settings_sheet.root.clone();
    app_settings_drawer.set_halign(Align::End);
    app_settings_drawer.set_valign(Align::Start);
    app_settings_drawer.set_margin_end(12);
    app_settings_drawer.set_size_request(292, -1);
    app_settings_drawer.set_visible(false);

    let songs_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    kit::add_class(&songs_drawer, kit::UiClass::SheetFrame);
    songs_drawer.set_halign(Align::Center);
    songs_drawer.set_valign(Align::Start);
    songs_drawer.set_size_request(songs_drawer_width_for_card(init_card_w), -1);
    songs_drawer.set_visible(false);

    let (songs_tab_strip, rep_tab_catalog_btn, rep_tab_parts_btn, rep_tab_playlists_btn) =
        build_songs_tab_strip(app);
    songs_drawer.append(&songs_tab_strip);

    let catalog_pane = gtk4::Box::new(Orientation::Vertical, 6);
    let songs_scroll = ScrolledWindow::new();
    kit::add_class(&songs_scroll, kit::UiClass::SheetBody);
    songs_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    songs_scroll.set_overlay_scrolling(true);
    songs_scroll.set_kinetic_scrolling(false);
    songs_scroll.set_propagate_natural_height(true);
    songs_scroll.set_max_content_height(260);
    songs_scroll.set_focusable(false);
    let songs_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    songs_scroll.set_child(Some(&songs_rows_box));
    catalog_pane.append(&songs_scroll);
    let songs_link_box = gtk4::Box::new(Orientation::Vertical, 4);
    songs_link_box.set_visible(false);
    catalog_pane.append(&songs_link_box);

    let songs_add_btn = kit::action_btn(
        "Add / Separate Song",
        Some(icons::UiIcon::Plus),
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    songs_add_btn.set_focusable(false);
    songs_add_btn.set_focus_on_click(false);
    let app_sab = app.clone();
    songs_add_btn.connect_clicked(move |_| {
        set_songs_open(&app_sab, false);
        open_stem_dialog(&app_sab, None);
    });
    catalog_pane.append(&songs_add_btn);
    songs_drawer.append(&catalog_pane);

    let init_rep_sort = app.borrow().repertoire.sort;
    let PartsPaneWidgets {
        pane: parts_pane,
        scroll: parts_scroll,
        rows_box: parts_rows_box,
        filter_btns: parts_filter_btns,
        sort_btn: parts_sort_btn,
        quick_queue_btn: parts_quick_queue_btn,
        error_lbl: parts_error_lbl,
    } = build_parts_pane(app, init_rep_sort);
    songs_drawer.append(&parts_pane);

    let playlists_pane = build_playlists_tab(app);
    songs_drawer.append(&playlists_pane);

    let player_ov = build_player(app, &song);
    player_ov.set_vexpand(true);
    root_box.append(&player_ov);

    // 26px bottom Help Mode Info Strip (hidden during normal play)
    let info_strip = app.borrow().help_ctrl.info_strip.clone();
    if let Some(parent) = info_strip.parent()
        && let Ok(bx) = parent.downcast::<gtk4::Box>()
    {
        bx.remove(&info_strip);
    }
    root_box.append(&info_strip);

    let settings_scrim = gtk4::Box::new(Orientation::Vertical, 0);
    settings_scrim.set_hexpand(true);
    settings_scrim.set_vexpand(true);
    kit::add_class(&settings_scrim, kit::UiClass::Scrim);
    settings_scrim.set_visible(false);
    {
        let click = GestureClick::new();
        let app_sc = app.clone();
        click.connect_released(move |g, _, _, _| {
            g.set_state(gtk4::EventSequenceState::Claimed);
            set_app_settings_open(&app_sc, false);
        });
        settings_scrim.add_controller(click);
    }

    let playlist_queue_popover = build_playlist_queue_popover(app);
    let session_summary_overlay = build_session_summary_overlay(app);

    let card_overlay = Overlay::new();
    card_overlay.set_child(Some(&root_box));
    card_overlay.add_overlay(&settings_scrim);
    card_overlay.set_measure_overlay(&settings_scrim, false);
    card_overlay.add_overlay(&songs_drawer);
    card_overlay.set_measure_overlay(&songs_drawer, false);
    card_overlay.add_overlay(&app_settings_drawer);
    card_overlay.set_measure_overlay(&app_settings_drawer, false);
    card_overlay.add_overlay(&playlist_queue_popover);
    card_overlay.set_measure_overlay(&playlist_queue_popover, false);
    card_overlay.add_overlay(&session_summary_overlay);
    card_overlay.set_measure_overlay(&session_summary_overlay, false);

    // Mount reusable HelpCard + F1 / Ctrl+? / Esc key handling
    app.borrow()
        .help_ctrl
        .attach_window(&card_overlay, &root_box);

    // Mount CompactOverflow popover onto card_overlay
    if let Some(ov_drawer) = app.borrow().shell_ui.compact_overflow_drawer.clone() {
        configure_floating_dropdown(&card_overlay, &ov_drawer, 236, DropdownAlign::Start);
    }

    {
        let mut a = app.borrow_mut();
        a.shell_ui.header_subtitle = Some(header_subtitle);
        a.shell_ui.settings_scrim = Some(settings_scrim);
        a.shell_ui.top_dock = Some(top_dock);
        a.shell_ui.help_mode_switch = Some(help_mode_sw);
        a.licks.hub_btn = Some(practice_hub_btn);
        a.licks.hub_drawer = Some(practice_hub_drawer);
        a.licks.header_lick_box = Some(header_lick_box);
        a.licks.header_lick_title = Some(header_lick_title);
        a.licks.header_return_btn = Some(header_return_btn);
        a.recall
            .attach_header_widgets(recall_pill, recall_drawer, recall_widgets);
    }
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
        a.repertoire_ui = RepertoireUiWidgets {
            tab_catalog_btn: Some(rep_tab_catalog_btn),
            tab_parts_btn: Some(rep_tab_parts_btn),
            tab_playlists_btn: Some(rep_tab_playlists_btn),
            catalog_pane: Some(catalog_pane),
            parts_pane: Some(parts_pane),
            parts_scroll: Some(parts_scroll),
            parts_rows_box: Some(parts_rows_box),
            filter_btns: parts_filter_btns,
            sort_btn: Some(parts_sort_btn),
            quick_queue_btn: Some(parts_quick_queue_btn),
            error_lbl: Some(parts_error_lbl),
        };
        sync_songs_dialog_tab_visibility(&a);
        refresh_songs_add_btn(&a);
        a.layout = Some(lkey);
        a.size = (init_card_w, init_card_h);
        load_song_tabs_state(&mut a, false);
        refresh_bias_btn(&a);
        refresh_recall_ui(&a);
        a.win.set_child(Some(&card_overlay));
    }
    rebuild_scene_semaphore(app);
}

#[cfg(test)]
fn mk_test_tabs_grid(bar_defs: &[(i32, i32, i32, f64, f64)], dur: f64) -> metronome::BeatGrid {
    use crate::gp_parser::{PlaybackSlot, TabScore};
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
                LEGACY_APP_CSS.contains(&format!(".loop-scene-dot.sc-on-{i} ")),
                "LEGACY_APP_CSS missing .loop-scene-dot.sc-on-{i}"
            );
        }
        // Amber Sync MIDI warning pill (not red)
        assert!(LEGACY_APP_CSS.contains(".song-pill-warn { background: rgba(234, 158, 36,"));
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
            eof_seq: 0,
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
