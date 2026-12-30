mod build_player;
pub(crate) mod css;
mod dropdowns;
mod edit_drawer;
#[allow(clippy::disallowed_methods)] // Permanent UI kit implementation seam.
pub(crate) mod kit;
mod licks;
mod looper;
mod playlists_tab;
mod practice_rec;
mod recall;
mod recording;
mod repertoire_tab;
mod routines;
mod run;
mod songs_dialog;
mod stem_dialog;
mod tabs_drawer;
mod timeline;
mod transport;
mod tuner_view;

use build_player::*;
#[allow(unused_imports)] // Loaded via theme::build_app_css in run.rs.
use css::*;
use dropdowns::*;
use edit_drawer::*;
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
    OverlayId, ToolbarDropdown, ToolbarDropdownManager, compute_floating_dropdown_pos,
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
    Adjustment, Align, Button, CenterBox, CssProvider, DragSource, DrawingArea, DropTarget, Entry,
    EventControllerFocus, EventControllerKey, EventControllerMotion, EventControllerScroll,
    EventControllerScrollFlags, FileDialog, FileFilter, GestureClick, GestureDrag, Label,
    Orientation, Overlay, PolicyType, ProgressBar, PropagationPhase, Scale, ScrolledWindow,
    SizeGroup, SizeGroupMode, SpinButton, Text, Widget, Window,
};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::f64::consts::PI;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

thread_local! {
    static WATCH_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static INST_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static TIMELINE_WF_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static BIAS_ROUTE_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static REC_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static IPC_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static STEM_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static TUNER_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static PRACTICE_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    static TAB_CONVERT_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

const TIMELINE_PAD: f64 = 5.5;
const BAR_Y: f64 = 4.0;
const BAR_H: f64 = 48.0; // Half of recording WaveformWidget height (96px)
const BAR_RADIUS: f64 = 6.0;
const SEEK_STEP: f64 = 5.0;
const VOL_STEP: f64 = 5.0;
const LOOP_SPEED_STEP_PCT: f64 = 5.0;
const LOOP_NUDGE: f64 = 0.25;
const TAB_NUDGE: f64 = 0.05;
const EDIT_DROPDOWN_BASE_EXTRA_H: i32 = 100;
const EDIT_DROPDOWN_ROW_H: i32 = 30;
const EDIT_DROPDOWN_SET_BAR_H: i32 = 34;
const LOOPER_DROPDOWN_EXTRA_H: i32 = 234;
const COMPACT_WIDTH_THRESHOLD: i32 = 680;
const PLAYER_CARD_MAX_WIDTH: i32 = 780;

#[derive(Default)]
struct ShellUiWidgets {
    player_card: Option<gtk4::Box>,
    tab_ctrl_sep: Option<gtk4::Separator>,
    tab_parts_section: Option<gtk4::Box>,
    tab_file_lbl: Option<Label>,
    tab_delete_btn: Option<Button>,
    metro_power_btn: Option<Button>,
    metro_power_icon: Option<kit::IconView>,
    metro_offset_entry: Option<Entry>,
    bias_preset_chip: Option<Label>,
    bias_preset_btn: Option<Button>,
    bias_preset_chev: Option<kit::IconView>,
    bias_presets_menu: Option<gtk4::Box>,
    bias_presets_scroll: Option<ScrolledWindow>,
    bias_sink_toggle_btn: Option<Button>,
    bias_sink_toggle_lbl: Option<Label>,
    bias_sink_chev: Option<kit::IconView>,
    bias_sinks_menu: Option<gtk4::Box>,
    bias_sinks_scroll: Option<ScrolledWindow>,
    tab_parts_menu: Option<gtk4::Box>,
    tab_parts_scroll: Option<ScrolledWindow>,
    tab_part_toggle_btn: Option<Button>,
    tab_part_chev: Option<kit::IconView>,
    tab_part_lbl: Option<Label>,
    tab_part_tuning_lbl: Option<Label>,
    compact_overflow_btn: Option<Button>,
    compact_overflow_icon: Option<kit::IconView>,
    compact_overflow_drawer: Option<gtk4::Box>,
    compact_overflow_stack: Option<gtk4::Stack>,
    compact_overflow_tr_lbl: Option<Label>,
    compact_overflow_met_toggle: Option<(Button, DrawingArea)>,
    compact_overflow_met_scale: Option<Scale>,
    compact_overflow_met_pct: Option<Label>,
    compact_overflow_met_sound_btns: Vec<(rec_audio::MetronomeSound, Button, DrawingArea)>,
    compact_overflow_open: bool,
    compact_mode: bool,
    sheet_host: Option<kit::SheetHost>,
    top_dock: Option<gtk4::Box>,
    help_mode_switch: Option<kit::SwitchRow>,
}

#[derive(Default)]
struct RecUiWidgets {
    band1_row1: Option<gtk4::Box>,
    band1_row2: Option<gtk4::Box>,
    band1_window_box: Option<gtk4::Box>,
    band3_row1: Option<gtk4::Box>,
    band3_row2: Option<gtk4::Box>,
    band3_status_row: Option<gtk4::Box>,
    band3_bpm_reset_box: Option<gtk4::Box>,
    band3_di_box: Option<gtk4::Box>,
    compact_applied: Option<bool>,
    record_icon: Option<kit::IconView>,
    record_lbl: Option<Label>,
    backing_icon: Option<kit::IconView>,
    backing_lbl: Option<Label>,
    reset_lbl: Option<Label>,
    tabs_toggle_icon: Option<kit::IconView>,
    tab_part_lbl: Option<Label>,
    scene_picker_open: bool,
    scene_picker_btn: Option<Button>,
    scene_picker_lbl: Option<Label>,
    scene_picker_dot: Option<DrawingArea>,
    scene_picker_box: Option<gtk4::Box>,
    scene_picker_list: Option<gtk4::Box>,
    meter_da: Option<DrawingArea>,
    meter_state: Rc<RefCell<(f64, f64)>>,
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
    midi_output_port: String,
    tuner_suppress_unmute: Arc<AtomicBool>,
    bias_route_worker: BiasRouteWorker,
    bias_route_status: BiasRouteStatus,
    bias_sinks: Vec<AudioSinkInfo>,
    bias_route_status_lbl: Option<Label>,
    bias_fix_btn: Option<Button>,
    bias_sinks_box: Option<gtk4::Box>,
    bias_presets_box: Option<gtk4::Box>,
    scene_semaphore_box: Option<gtk4::Box>,
    scene_btns: Vec<(i32, Button, DrawingArea)>,
    app_settings_btn: Option<Button>,
    app_settings_icon: Option<DrawingArea>,
    app_settings_drawer: Option<gtk4::Box>,
    songs_sheet: Option<kit::SheetFrame>,
    songs_drawer: Option<gtk4::Box>,
    songs_scroll: Option<ScrolledWindow>,
    songs_rows_box: Option<gtk4::Box>,
    songs_link_box: Option<gtk4::Box>,
    songs_add_btn: Option<Button>,
    songs_add_lbl: Option<Label>,
    songs_add_icon: Option<kit::IconView>,
    playlists_tab: PlaylistsTabState,
    routines: RoutinesUiState,
    stem_runner: StemRunner,
    stem_emit: Option<Arc<dyn Fn(StemEvent) + Send + Sync>>,
    stem_running_slug: Option<String>,
    stem_progress: f64,
    stem_stage: String,
    stem_log_lines: Vec<String>,
    stem_last_finished: Option<(String, String, bool)>,
    stem_modal_open: bool,
    stem_dialog: Option<StemDialogWidgets>,
    play_btn: Option<Button>,
    play_icon: Option<DrawingArea>,
    mode_btns: BTreeMap<String, Button>,
    mode_icons: BTreeMap<String, DrawingArea>,
    mix_btn: Option<Button>,
    mix_icon: Option<DrawingArea>,
    mix_drawer: Option<gtk4::Box>,
    timeline: Option<DrawingArea>,
    timeline_wf: TimelineWaveformState,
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
    auto_icon: Option<kit::IconView>,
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
    loop_ab_bar: Option<gtk4::Box>,
    tabs_drawer: Option<gtk4::Box>,
    tabs_scroll: Option<ScrolledWindow>,
    tab_canvas: Option<TabCanvas>,
    tab_parts_list: Option<gtk4::Box>,
    tab_settings_btn: Option<Button>,
    tab_settings_icon: Option<kit::IconView>,
    tab_settings_box: Option<gtk4::Box>,
    tab_setup_box: Option<gtk4::Box>,
    tab_loaded_box: Option<gtk4::Box>,
    tab_offset_entry: Option<Entry>,
    tab_status_lbl: Option<Label>,
    tab_loop_btn: Option<Button>,
    tab_archive_dir: String,
    tab_archive_filter: String,
    tab_archive_syncing: bool,
    tab_convert_gen: u64,
    tab_convert_queue: Arc<Mutex<Vec<TabConvertDone>>>,
    tab_sourcing_ui: TabSourcingWidgets,

    // Recording state
    rec_input_port: String,
    rec_input_port_shared: Arc<Mutex<String>>,
    metronome_volume: i32,
    metronome_sound: rec_audio::MetronomeSound,
    metronome_offset_ms: i32,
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
    rec_countin_switch: Option<kit::SwitchRow>,
    rec_bpm_spin: Option<SpinButton>,
    rec_reset_btn: Option<Button>,
    rec_mix_prev_switch: Option<kit::SwitchRow>,
    rec_ui: RecUiWidgets,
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
    practice_audio_io: Arc<crate::audio_io::PlatformAudioIo>,
    practice_wet_hub: crate::audio_io::WetAudioHub,
    practice_engine: Option<crate::practice_rec::PracticeRecEngine>,
    practice_engine_slug: String,
    practice_emit: Option<crate::practice_rec::PracticeEventCallback>,
    practice_banner_override: Option<String>,
    practice_count_in_text: Option<String>,
    practice_error_msg: Option<String>,
    syncing_practice_ui: Rc<Cell<bool>>,
    practice_rec_btn: Option<Button>,
    practice_rec_icon: Option<kit::IconView>,
    practice_btn: Option<Button>,
    practice_drawer: Option<gtk4::Box>,
    practice_scope_chip: Option<Label>,
    practice_summary_lbl: Option<Label>,
    practice_bias_banner: Option<gtk4::Box>,
    practice_pass_pills_box: Option<gtk4::Box>,
    practice_new_pass_btn: Option<Button>,
    practice_new_pass_lbl: Option<Label>,
    practice_clear_btn: Option<kit::ConfirmButton>,
    practice_empty_lbl: Option<Label>,
    practice_plots_box: Option<gtk4::Box>,
    practice_waveform_da: Option<DrawingArea>,
    practice_lollipop_da: Option<DrawingArea>,
    practice_overview_da: Option<DrawingArea>,
    practice_review_btn: Option<Button>,
    practice_review_icon: Option<kit::IconView>,
    practice_review_lbl: Option<Label>,
    practice_solo_group: Option<kit::SegmentedGroup<crate::practice_rec::SoloMode>>,
    practice_mute_rec_btn: Option<Button>,
    practice_mute_rec_icon: Option<kit::IconView>,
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
    root: gtk4::Box,
    mode: Rc<Cell<StemSourceMode>>,
    quality: Rc<Cell<StemQuality>>,
    resep_slug: Rc<RefCell<Option<String>>>,
    slug_manual: Rc<Cell<bool>>,
    syncing: Rc<Cell<bool>>,
    details_open: Rc<Cell<bool>>,
    auto_title: Rc<RefCell<stem_dialog::AutoTitleState>>,
    title_fetch_timer: Rc<RefCell<Option<SourceId>>>,
    mode_seg: kit::SegmentedGroup<StemSourceMode>,
    src_row: gtk4::Box,
    src_entry: Entry,
    browse_btn: Button,
    resep_info_lbl: Label,
    title_entry: Entry,
    slug_entry: Entry,
    qual_seg: kit::SegmentedGroup<StemQuality>,
    details_chev: kit::IconView,
    details_box: gtk4::Box,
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
    }
    if let Some(ref wi) = a.bias_win_icon {
        wi.queue_draw();
    }
    if let Some(ref icon) = a.bias_icon {
        icon.queue_draw();
    }
}

fn update_bias_sink_toggle_label(a: &App) {
    let Some(ref lbl) = a.shell_ui.bias_sink_toggle_lbl else {
        return;
    };
    let text = a
        .bias_route_status
        .output_sink
        .as_deref()
        .and_then(|active| a.bias_sinks.iter().find(|s| s.name == active))
        .or_else(|| {
            if a.bias_output_sink.is_empty() {
                None
            } else {
                a.bias_sinks.iter().find(|s| s.name == a.bias_output_sink)
            }
        })
        .or_else(|| a.bias_sinks.first())
        .map(short_sink_label)
        .unwrap_or_else(|| "No output".to_string());
    lbl.set_text(&text);
}

fn refresh_bias_route_widgets(a: &App) {
    update_bias_sink_toggle_label(a);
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
            kit::set_button_label(fix_btn, label);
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
            kit::add_class(&lbl, kit::UiClass::TextBody);
            lbl.set_xalign(0.0);
            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        }
        let target_pref = if sink.is_focusrite {
            String::new()
        } else {
            sink.name.clone()
        };
        let target_sink = sink.name.clone();
        let chosen_label = label.clone();
        let app_c = app.clone();
        btn.connect_clicked(move |_| {
            {
                let mut a = app_c.borrow_mut();
                a.bias_output_sink = target_pref.clone();
                if let Ok(mut shared) = a.bias_output_sink_shared.lock() {
                    *shared = target_pref.clone();
                }
                if let Some(ref lbl) = a.shell_ui.bias_sink_toggle_lbl {
                    lbl.set_text(&chosen_label);
                }
                a.bias_route_worker
                    .request_switch_output(target_sink.clone(), true, true);
                a.inst_audio.request_refresh();
            }
            set_floating_submenu_open(&app_c, FloatingSubmenu::BiasSinks, false);
            schedule_prefs_save(&app_c, true);
        });
        container.append(&btn);
    }
    update_bias_sink_toggle_label(&app.borrow());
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
        refresh_tabs_sourcing_ui(app);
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
    refresh_bias_btn(&app.borrow());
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
    for sc in 1..=cap {
        let sb = Button::new();
        kit::add_class(&sb, kit::UiClass::MixBtn);
        kit::set_state(&sb, kit::UiState::Compact, true);
        sb.set_halign(Align::Center);
        sb.set_valign(Align::Center);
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
        dot.set_content_height(22);
        dot.set_halign(Align::Center);
        dot.set_valign(Align::Center);
        let app_di = app.clone();
        dot.set_draw_func(move |_da, cr, w, h| {
            let (pal, running, selected) = {
                let a = app_di.borrow();
                let r = a.bias_state != BiasWinState::Stopped;
                (
                    a.theme_registry.palette(),
                    r,
                    r && a.setup_session.active_scene() == Some(sc),
                )
            };
            let idx = (sc as usize)
                .saturating_sub(1)
                .min(pal.scenes.len().saturating_sub(1));
            icons::draw_scene_semaphore_dot(
                cr,
                w as f64,
                h as f64,
                pal.scenes[idx],
                pal.on_scenes[idx],
                selected,
                running,
            );
        });
        ctx.registry.register_area(&dot);
        sb.set_child(Some(&dot));
        let app_sc = app.clone();
        sb.connect_clicked(move |_| select_scene_manual(&app_sc, sc));
        sem_box.append(&sb);
        scene_btns.push((sc, sb, dot));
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
    let mut close_overflow = false;
    {
        let mut a = app.borrow_mut();
        a.shell_ui.compact_mode = is_compact;
        for btn in a.mode_btns.values() {
            kit::set_state(btn, kit::UiState::Compact, is_compact);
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
        if !is_compact && a.shell_ui.compact_overflow_open {
            close_overflow = true;
        }
        refresh_tab_toolbar_btn_visibility(&a);
        refresh_rec_layout(&a);
        if let Some(ref card) = a.shell_ui.player_card {
            let expanded = tabs_open || rec_open;
            kit::set_state(card, kit::UiState::TabsCollapsed, !expanded);
            card.set_vexpand(expanded);
            if expanded {
                card.set_halign(Align::Fill);
                card.set_valign(Align::Fill);
                card.set_size_request(-1, -1);
            } else {
                card.set_halign(Align::Center);
                card.set_valign(Align::Center);
                card.set_size_request(PLAYER_CARD_MAX_WIDTH.min((card_w - 32).max(320)), -1);
            }
        }
        position_playlist_queue_popover(&a);
        if let Some(ref host) = a.shell_ui.sheet_host {
            host.recompute_bounds(card_w, card_h);
        }
    }
    if close_overflow {
        set_compact_overflow_open(app, false);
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
            midi_output_port: a.midi_output_port.clone(),
            metronome_volume: a.metronome_volume,
            launch_bias_on_start: a.launch_bias_on_start,
            metronome_sound: a.metronome_sound,
            metronome_offset_ms: a.metronome_offset_ms,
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
            tab_archive_dir: a.tab_archive_dir.clone(),
            theme_mode: a.theme_mode,
            hover_help_delay: a.help_ctrl.delay(),
            practice_hub_tab: a.licks.tab,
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

fn refresh_app_settings_btn(a: &App) {
    let pinned = a.dropdowns.is_pinned(ToolbarDropdown::AppSettings);
    if let Some(ref btn) = a.app_settings_btn {
        kit::set_state(btn, kit::UiState::Open, pinned);
    }
    if let Some(ref icon) = a.app_settings_icon {
        icon.queue_draw();
    }
}

fn set_app_settings_open(app: &Rc<RefCell<App>>, open: bool) {
    set_toolbar_dropdown_open(app, ToolbarDropdown::AppSettings, open);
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

fn refresh_mix_btn(a: &App) {
    let active = a.dropdowns.is_pinned(ToolbarDropdown::AudioMix);
    if let Some(ref btn) = a.mix_btn {
        kit::set_state(btn, kit::UiState::Active, active);
    }
    if let Some(ref ic) = a.mix_icon {
        ic.queue_draw();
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
    refresh_mix_btn(a);
    let auto_on = a.setup_session.auto_switch();
    if let Some(ref ab) = a.auto_btn {
        ab.set_sensitive(!a.setup_session.markers().is_empty());
        kit::set_state(ab, kit::UiState::Muted, !preset_connected_for_auto(a));
        kit::set_state(ab, kit::UiState::Active, auto_on);
    }
    if let Some(ref ai) = a.auto_icon {
        ai.set_active(auto_on);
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

fn close_tab_popups(_app: &Rc<RefCell<App>>) {}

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
        a.player.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        }
        a.saved_loops = song.loops.clone();
        a.tabs_open = false;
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

    // 36px Header: Recall Buffer (start) | Ellipsized Song (center) | Help pill + Practice Hub + App Settings gear (end)
    let songs_btn = Button::new();
    kit::add_class(&songs_btn, kit::UiClass::BtnGhost);
    let songs_title_lbl = Label::builder()
        .label(&song.title)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(32)
        .build();
    kit::add_class(&songs_title_lbl, kit::UiClass::HeaderTitle);
    songs_btn.set_child(Some(&songs_title_lbl));
    songs_btn.set_halign(Align::Center);
    songs_btn.set_focusable(false);
    songs_btn.set_focus_on_click(false);
    ctx.register_help(
        &songs_btn,
        kit::HelpSpec {
            title: "Song catalog",
            shortcut: None,
            body: Some("Switch songs, repertoire & playlists"),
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
        None,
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

    let (practice_hub_btn, practice_hub_icon) = build_practice_hub_btn(app);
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
            a.dropdowns.is_pinned(ToolbarDropdown::AppSettings),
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
        click_toggle_toolbar_dropdown(&app_asb, ToolbarDropdown::AppSettings);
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
    header_end.append(&app_settings_btn);

    let (recall_pill, recall_icon) = build_recall_pill(app);
    let (recall_drawer, recall_widgets) = build_recall_drawer(app);
    wire_toolbar_dropdown_motion(app, ToolbarDropdown::Recall, &recall_pill, &recall_drawer);

    let header_row = CenterBox::new();
    kit::add_class(&header_row, kit::UiClass::Header);
    header_row.set_hexpand(true);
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
    #[cfg(windows)]
    let theme_choices = &[
        (crate::theme::ThemeMode::Dark, "Dark", None),
        (crate::theme::ThemeMode::Light, "Light", None),
    ];
    #[cfg(not(windows))]
    let theme_choices = &[
        (crate::theme::ThemeMode::System, "System", None),
        (crate::theme::ThemeMode::Dark, "Dark", None),
        (crate::theme::ThemeMode::Light, "Light", None),
    ];
    let theme_seg = kit::segmented_group(theme_choices, init_theme_mode, &ctx, {
        let app_th = app.clone();
        move |mode| {
            run::apply_theme_mode(&app_th, mode);
            schedule_prefs_save(&app_th, true);
        }
    });
    settings_body.append(&theme_seg.widget);

    let init_delay = app.borrow().help_ctrl.delay();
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
    connect_dropdown_entry_focus_leave(
        &rec_port_entry,
        app,
        ToolbarDropdown::AppSettings,
        |_, _| {},
    );
    settings_body.append(&rec_port_entry);

    #[cfg(windows)]
    {
        let midi_hdr = Label::builder()
            .label("MIDI Output Port")
            .xalign(0.0)
            .build();
        kit::add_class(&midi_hdr, kit::UiClass::TextBody);
        settings_body.append(&midi_hdr);

        let midi_entry = Entry::new();
        kit::add_class(&midi_entry, kit::UiClass::Input);
        midi_entry.set_placeholder_text(Some("Auto (Maple MIDI / loopMIDI)"));
        let cur_midi_port = app.borrow().midi_output_port.clone();
        midi_entry.set_text(&cur_midi_port);

        let midi_status_lbl = Label::builder().xalign(0.0).wrap(true).build();
        kit::add_class(&midi_status_lbl, kit::UiClass::TextMuted);
        let update_midi_status = {
            let lbl = midi_status_lbl.clone();
            move |port: &str| {
                if crate::midi::has_virtual_midi_output_port(port) {
                    lbl.set_label("Virtual MIDI port ready for AUTO scene switching.");
                } else {
                    lbl.set_label(
                        "No virtual MIDI port detected. Start loopMIDI (create a port named \"Maple MIDI\") for AUTO scene switching.",
                    );
                }
            }
        };
        update_midi_status(&cur_midi_port);

        let app_mp = app.clone();
        midi_entry.connect_changed(move |e| {
            let txt = e.text().trim().to_string();
            let changed = {
                let mut a = app_mp.borrow_mut();
                if a.midi_output_port != txt {
                    a.midi_output_port = txt.clone();
                    true
                } else {
                    false
                }
            };
            if changed {
                crate::midi::set_midi_output_port(txt.clone());
                update_midi_status(&txt);
                schedule_prefs_save(&app_mp, false);
            }
        });
        connect_dropdown_entry_focus_leave(
            &midi_entry,
            app,
            ToolbarDropdown::AppSettings,
            |_, _| {},
        );
        settings_body.append(&midi_entry);
        settings_body.append(&midi_status_lbl);
    }

    let pending_bundle = crate::util::pending_bundle_dir_path();
    if pending_bundle.join("banks.json").is_file() {
        let bundle_box = gtk4::Box::new(Orientation::Vertical, 6);
        let bundle_sep = gtk4::Separator::new(Orientation::Horizontal);
        kit::add_class(&bundle_sep, kit::UiClass::Divider);
        bundle_box.append(&bundle_sep);
        bundle_box.append(&kit::section_header("BUNDLED PRESETS"));

        let bundle_status = Label::builder()
            .label("Launch BIAS FX 2 once, close it, then click Import.")
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&bundle_status, kit::UiClass::TextMuted);
        bundle_box.append(&bundle_status);

        let import_btn = kit::action_btn(
            "Import Pneuma Presets",
            None,
            kit::ButtonVariant::Primary,
            None,
            &ctx,
        );
        let bundle_box_c = bundle_box.clone();
        let bundle_status_c = bundle_status.clone();
        let app_imp = app.clone();
        import_btn.connect_clicked(move |_| {
            let dir = crate::util::pending_bundle_dir_path();
            let res = crate::sync_data::install_bundle_presets(
                &dir,
                BiasLibrary::global(),
                &dir,
                crate::bias_library::is_bias_process_running,
            );
            match res {
                Ok(crate::sync_data::BundleImportOutcome::Imported { presets_added, .. }) => {
                    BiasLibrary::global().invalidate_cache();
                    songs_dialog::rebuild_bias_presets(&app_imp);
                    songs_dialog::rebuild_songs_rows(&app_imp);
                    bundle_status_c.set_label(&format!(
                        "Imported {presets_added} preset(s) into BIAS FX 2."
                    ));
                    bundle_box_c.set_visible(false);
                }
                Ok(crate::sync_data::BundleImportOutcome::StagedPending { reason }) => {
                    bundle_status_c.set_label(&reason);
                }
                Err(e) => {
                    bundle_status_c.set_label(&format!("Import failed: {e}"));
                }
            }
        });
        bundle_box.append(&import_btn);
        settings_body.append(&bundle_box);
    }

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
                    if let crate::practice_routine::ActiveSession::Routine(r) =
                        a.routines.session_mgr.active_mut()
                    {
                        r.set_cue_chime_enabled(on);
                    }
                }
                schedule_prefs_save(&app_rc, false);
            }
        },
    );
    settings_body.append(&routine_chime_sw.row);

    let sep_tabs = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep_tabs, kit::UiClass::Divider);
    settings_body.append(&sep_tabs);

    // Section: Tabs (optional local archive directory)
    settings_body.append(&kit::section_header("TABS"));
    let tab_arch_hdr = Label::builder()
        .label("Local Tab Archive")
        .xalign(0.0)
        .build();
    kit::add_class(&tab_arch_hdr, kit::UiClass::TextBody);
    settings_body.append(&tab_arch_hdr);

    let tab_arch_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let tab_arch_entry = Entry::new();
    kit::add_class(&tab_arch_entry, kit::UiClass::Input);
    tab_arch_entry.set_hexpand(true);
    tab_arch_entry.set_placeholder_text(Some("Disabled (optional folder)"));
    let init_tab_arch = app.borrow().tab_archive_dir.clone();
    tab_arch_entry.set_text(&init_tab_arch);

    let tab_arch_clear_btn = kit::icon_btn(
        icons::UiIcon::Close,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Clear local archive",
            shortcut: None,
            body: None,
        },
        &ctx,
    )
    .button;
    tab_arch_clear_btn.set_focusable(false);
    tab_arch_clear_btn.set_focus_on_click(false);
    tab_arch_clear_btn.set_visible(!init_tab_arch.is_empty());

    let tab_arch_browse_btn = kit::icon_btn(
        icons::UiIcon::Folder,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Choose archive folder",
            shortcut: None,
            body: Some("Pick a local folder of Guitar Pro files to search offline."),
        },
        &ctx,
    )
    .button;
    tab_arch_browse_btn.set_focusable(false);
    tab_arch_browse_btn.set_focus_on_click(false);

    {
        let app_ta = app.clone();
        let clear_c = tab_arch_clear_btn.clone();
        tab_arch_entry.connect_changed(move |e| {
            let txt = e.text().trim().to_string();
            let changed = {
                let mut a = app_ta.borrow_mut();
                if a.tab_archive_dir != txt {
                    a.tab_archive_dir = txt.clone();
                    true
                } else {
                    false
                }
            };
            clear_c.set_visible(!txt.is_empty());
            if changed {
                schedule_prefs_save(&app_ta, false);
                refresh_tabs_sourcing_ui(&app_ta);
            }
        });
    }
    connect_dropdown_entry_focus_leave(
        &tab_arch_entry,
        app,
        ToolbarDropdown::AppSettings,
        |_, _| {},
    );
    {
        let app_br = app.clone();
        let entry_br = tab_arch_entry.clone();
        let clear_br = tab_arch_clear_btn.clone();
        tab_arch_browse_btn.connect_clicked(move |_| {
            let win = app_br.borrow().win.clone();
            let dialog = FileDialog::builder()
                .title("Choose Local Tab Archive Folder")
                .build();
            let entry_c = entry_br.clone();
            let clear_c = clear_br.clone();
            let app_c = app_br.clone();
            dialog.select_folder(Some(&win), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    let path_str = path.to_string_lossy().to_string();
                    app_c.borrow_mut().tab_archive_dir = path_str.clone();
                    entry_c.set_text(&path_str);
                    clear_c.set_visible(!path_str.is_empty());
                    schedule_prefs_save(&app_c, true);
                    refresh_tabs_sourcing_ui(&app_c);
                }
            });
        });
    }
    {
        let app_cl = app.clone();
        let entry_cl = tab_arch_entry.clone();
        let clear_cl = tab_arch_clear_btn.clone();
        tab_arch_clear_btn.connect_clicked(move |_| {
            entry_cl.set_text("");
            clear_cl.set_visible(false);
            app_cl.borrow_mut().tab_archive_dir.clear();
            schedule_prefs_save(&app_cl, true);
            refresh_tabs_sourcing_ui(&app_cl);
        });
    }
    tab_arch_row.append(&tab_arch_entry);
    tab_arch_row.append(&tab_arch_browse_btn);
    tab_arch_row.append(&tab_arch_clear_btn);
    settings_body.append(&tab_arch_row);

    let sep3 = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep3, kit::UiClass::Divider);
    settings_body.append(&sep3);

    // Section 4: Recall Buffer (header emitted by recall.rs)
    append_recall_settings_section(app, &settings_body);

    let app_settings_drawer = gtk4::Box::new(Orientation::Vertical, 0);
    let settings_scroll = ScrolledWindow::new();
    settings_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    settings_scroll.set_propagate_natural_height(true);
    settings_scroll.set_max_content_height((init_card_h - 96).clamp(180, 720));
    settings_scroll.set_child(Some(&settings_body));
    app_settings_drawer.append(&settings_scroll);
    wire_toolbar_dropdown_motion(
        app,
        ToolbarDropdown::AppSettings,
        &app_settings_btn,
        &app_settings_drawer,
    );

    let songs_body_box = gtk4::Box::new(Orientation::Vertical, 6);
    let (songs_tab_strip, rep_tab_catalog_btn, rep_tab_parts_btn, rep_tab_playlists_btn) =
        build_songs_tab_strip(app);
    songs_body_box.append(&songs_tab_strip);

    let catalog_pane = gtk4::Box::new(Orientation::Vertical, 6);
    let songs_scroll = ScrolledWindow::new();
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
    songs_body_box.append(&catalog_pane);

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
    songs_body_box.append(&parts_pane);

    let playlists_pane = build_playlists_tab(app);
    songs_body_box.append(&playlists_pane);

    let songs_sheet = kit::SheetFrame::new("Songs", &songs_body_box, &ctx);
    songs_sheet.root.set_halign(Align::Center);
    songs_sheet.root.set_valign(Align::Start);
    songs_sheet
        .root
        .set_size_request(songs_drawer_width_for_card(init_card_w), -1);
    songs_sheet.root.set_visible(false);
    {
        let app_sc = app.clone();
        songs_sheet.set_close_handler(move || {
            set_songs_open(&app_sc, false);
        });
    }

    let songs_add_btn = Button::new();
    kit::add_class(&songs_add_btn, kit::UiClass::BtnAction);
    songs_add_btn.set_hexpand(true);
    songs_add_btn.set_focusable(false);
    songs_add_btn.set_focus_on_click(false);
    let songs_add_row = gtk4::Box::new(Orientation::Horizontal, 6);
    songs_add_row.set_halign(Align::Center);
    songs_add_row.set_valign(Align::Center);
    let songs_add_icon = kit::IconView::new(icons::UiIcon::Plus, 14, &ctx.registry);
    let songs_add_lbl = Label::new(Some("Add Song"));
    songs_add_row.append(&songs_add_icon.area);
    songs_add_row.append(&songs_add_lbl);
    songs_add_btn.set_child(Some(&songs_add_row));
    let app_sab = app.clone();
    songs_add_btn.connect_clicked(move |_| {
        set_songs_open(&app_sab, false);
        open_stem_dialog(&app_sab, None);
    });
    songs_sheet.footer.append(&songs_add_btn);
    songs_sheet.set_footer_visible(true);
    let songs_drawer = songs_sheet.root.clone();

    let player_ov = build_player(app, &song, &practice_hub_btn, &recall_pill);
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

    let sheet_host = kit::SheetHost::new(&root_box);
    {
        let app_sc = app.clone();
        sheet_host.set_on_scrim_click(move || {
            if app_sc.borrow().stem_modal_open {
                close_stem_dialog(&app_sc);
                return;
            }
            let plan = app_sc.borrow_mut().dropdowns.on_scrim_click();
            execute_dropdown_plan(&app_sc, plan);
        });
    }

    let playlist_queue_popover = build_playlist_queue_popover(app);
    let session_summary_overlay = build_session_summary_overlay(app);

    let card_overlay = sheet_host.overlay.clone();
    card_overlay.add_overlay(&songs_drawer);
    card_overlay.set_measure_overlay(&songs_drawer, false);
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
        a.shell_ui.sheet_host = Some(sheet_host);
        a.shell_ui.top_dock = Some(top_dock);
        a.shell_ui.help_mode_switch = Some(help_mode_sw);
        a.licks.hub_btn = Some(practice_hub_btn);
        a.licks.hub_icon = Some(practice_hub_icon);
        a.licks.hub_drawer = Some(practice_hub_drawer);
        a.app_settings_btn = Some(app_settings_btn);
        a.app_settings_icon = Some(app_settings_icon);
        a.app_settings_drawer = Some(app_settings_drawer);
        a.licks.header_lick_box = Some(header_lick_box);
        a.licks.header_lick_title = Some(header_lick_title);
        a.licks.header_return_btn = Some(header_return_btn);
        a.recall
            .attach_header_widgets(recall_pill, recall_icon, recall_drawer, recall_widgets);
    }
    for &dd in ToolbarDropdown::ALL {
        let drawer = toolbar_dropdown_widgets(&app.borrow(), dd).1;
        if let Some(d) = drawer {
            let spec = dd.spec();
            if OverlayId::from_toolbar_dropdown(dd).tier()
                == crate::toolbar_dropdowns::OverlayTier::Tier2Sheet
            {
                d.set_halign(gtk_halign_for_dropdown(spec.align));
                d.set_valign(Align::Start);
                if spec.width > 0 {
                    d.set_size_request(spec.width, -1);
                }
                d.set_visible(false);
                card_overlay.add_overlay(&d);
                card_overlay.set_measure_overlay(&d, false);
            } else {
                configure_floating_dropdown(&card_overlay, &d, spec.width, spec.align);
            }
        }
    }
    // Mount floating sub-menus AFTER parent popovers so they stack above them in Z-order.
    for sm in FloatingSubmenu::ALL {
        if let Some(menu) = floating_submenu_widgets(&app.borrow(), sm).1 {
            configure_floating_dropdown(&card_overlay, &menu, 0, sm.parent().spec().align);
        }
    }

    {
        let mut a = app.borrow_mut();
        a.root_box = Some(root_box);
        a.card_overlay = Some(card_overlay.clone());
        a.songs_btn = Some(songs_btn);
        a.rec_port_entry = Some(rec_port_entry);
        a.songs_sheet = Some(songs_sheet);
        a.songs_drawer = Some(songs_drawer);
        a.songs_scroll = Some(songs_scroll);
        a.songs_rows_box = Some(songs_rows_box);
        a.songs_link_box = Some(songs_link_box);
        a.songs_add_btn = Some(songs_add_btn);
        a.songs_add_lbl = Some(songs_add_lbl);
        a.songs_add_icon = Some(songs_add_icon);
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
    set_tabs_open(app, true);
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
        let dark = crate::theme::ThemePalette::dark();
        // All 16 scene colors are distinct and bright enough for dark UI
        for i in 1..=16usize {
            let ci = dark.scenes[i - 1].rgb();
            assert!(ci.0.max(ci.1).max(ci.2) >= 0.65, "scene {i} color too dark");
            for j in (i + 1)..=16usize {
                assert_ne!(
                    ci,
                    dark.scenes[j - 1].rgb(),
                    "scene {i} and {j} share identical color"
                );
            }
        }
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
