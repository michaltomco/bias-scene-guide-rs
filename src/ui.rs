use crate::gp_parser::{self, PlaybackSlot, TabScore};
use crate::hypr::{self, all_presets_list, BiasWinState};
use crate::icons;
use crate::midi::{send_preset_midi, send_scene_midi};
use crate::mpv::MpvPlayer;
use crate::song_store::{
    self, Marker, SongInfo, ALL_TRACK_MODES, TIMELINE_INST_KEYS,
};
use crate::tab_store::{self, SyncAnchor};
use crate::tab_view::TabCanvas;
use crate::util::{
    fmt_offset, fmt_time, fmt_time_cs, mtime_secs, parse_offset, parse_time, songs_dir_path,
    songs_file_path, state_file_path,
};
use gtk4::cairo::Context;
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::gio;
use gtk4::glib::{self, ControlFlow, SourceId};
use gtk4::graphene::Point;
use gtk4::prelude::*;
use gtk4::{
    Align, Button, CenterBox, CssProvider, DrawingArea, Entry, EventControllerFocus, EventControllerKey,
    EventControllerMotion, EventControllerScroll, EventControllerScrollFlags, FileDialog,
    FileFilter, GestureClick, GestureDrag, Label, Orientation, Overlay, PolicyType,
    PropagationPhase, Scale, ScrolledWindow, SizeGroup, SizeGroupMode, Text, Widget,
    Window,
};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

thread_local! {
    static WATCH_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

const TIMELINE_PAD: f64 = 5.5;
const BAR_Y: f64 = 5.5;
const BAR_H: f64 = 11.0;
const SEEK_STEP: f64 = 5.0;
const VOL_STEP: f64 = 5.0;
const LOOP_NUDGE: f64 = 0.25;
const TAB_NUDGE: f64 = 0.05;
const WIDTH_PRESETS: [i32; 4] = [720, 860, 1040, 1260];
const HEIGHT_PRESETS: [i32; 4] = [480, 600, 720, 840];

const SCENE_COLORS: [(f64, f64, f64); 5] = [
    (0.24, 0.24, 0.24),
    (0.92, 0.62, 0.14),
    (0.88, 0.46, 0.34),
    (0.36, 0.74, 0.72),
    (0.92, 0.34, 0.32),
];

const APP_CSS: &str = r#"
window { background: #191919; color: #efefef; border: 0; border-radius: 0; }
label { font: 14px sans-serif; }
button { background: transparent; color: #cfcfcf; box-shadow: none; border: 0; padding: 0; min-width: 24px; min-height: 24px; }
.bias-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 30px; padding: 0; }
.bias-btn:hover { background: #383838; color: #efefef; }
.bias-btn.bias-on { background: #ea9e24; color: #141414; }
.bias-btn.bias-on:hover { background: #f0ab3a; color: #141414; }
.player { background: #222222; border-radius: 10px; padding: 10px 12px; }
.play-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 34px; min-height: 30px; padding: 0; }
.play-btn:hover { background: #383838; color: #efefef; }
.play-btn.playing { background: #ea9e24; color: #141414; }
.step-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 30px; padding: 0; }
.step-btn:hover { background: #383838; color: #efefef; }
.seg-group { background: #161616; border-radius: 8px; padding: 2px; }
.seg-btn { background: transparent; color: #b0b0b0; border-radius: 6px; font-size: 12px; font-weight: bold; min-height: 26px; padding: 0 10px; }
.seg-btn:hover { color: #efefef; background: #2a2a2a; }
.seg-btn:disabled { color: #555555; }
.seg-btn.seg-on { background: #ea9e24; color: #141414; }
.seg-mix { font-size: 11px; min-height: 28px; padding: 0 4px; }
.seg-sep { background: #2a2a2a; min-width: 1px; margin: 4px 2px; }
.auto-btn.auto-unlinked { opacity: 0.45; }
.song-btn { background: transparent; color: #efefef; border: 1px solid transparent; border-radius: 8px; padding: 3px 10px; font-size: 18px; font-weight: bold; }
.song-btn:hover { background: #262626; border-color: #363636; }
.song-btn.songs-open { background: #262626; border-color: #ea9e24; color: #ea9e24; }
.songs-drawer { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 8px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.song-row { background: #222222; border: 1px solid transparent; border-radius: 6px; padding: 6px 8px; }
.song-row:hover { background: #2c2c2c; }
.song-row.song-row-on { background: rgba(234, 158, 36, 0.12); border-color: rgba(234, 158, 36, 0.55); }
.song-row-title { font: 600 12px sans-serif; color: #efefef; }
.song-row-dur { font: 600 11px monospace; color: #888888; }
.song-pill { font: 700 10px sans-serif; border-radius: 4px; padding: 1px 5px; background: #2d2d2d; color: #b0b0b0; }
.song-pill-warn { background: rgba(235, 87, 82, 0.18); color: #f08a86; }
.song-link-btn { background: #2c2c2c; color: #ea9e24; border-radius: 6px; font: 600 11px sans-serif; min-height: 26px; padding: 4px 8px; }
.song-link-btn:hover { background: #383838; color: #f5b342; }
.song-presets-sub { background: #161616; border: 1px solid #2e2e2e; border-radius: 6px; padding: 6px 8px; margin-left: 8px; }
.song-sub-item { background: #222222; border: 1px solid transparent; border-radius: 5px; padding: 4px 7px; min-height: 24px; }
.song-sub-item:hover { background: #2c2c2c; }
.song-sub-item.song-row-on { background: rgba(234, 158, 36, 0.12); border-color: rgba(234, 158, 36, 0.55); }
.preset-hint { font: 10px sans-serif; color: #9a9a9a; }
.tcode { font: 600 11px monospace; color: #888888; }
.tl-hover-pill { background: #141414; color: #efefef; border: 1px solid #484848; border-radius: 5px; font: 700 11px monospace; padding: 2px 6px; box-shadow: 0 2px 6px rgba(0, 0, 0, 0.55); }
.vol-box { background: #222222; border-radius: 8px; padding: 0 8px 0 2px; min-height: 30px; }
.vol-btn { background: transparent; color: #b0b0b0; border-radius: 6px; min-width: 26px; min-height: 26px; padding: 0; }
.vol-btn:hover { background: #2e2e2e; color: #efefef; }
.vol-box.vol-muted .vol-scale highlight { background: #555555; }
.vol-box.vol-muted .vol-pct { color: #555555; }
.auto-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 30px; padding: 0; }
.auto-btn:hover { background: #383838; color: #efefef; }
.auto-btn.auto-on { background: #ea9e24; color: #141414; }
.vol-pct { font: 600 10px monospace; color: #888888; padding: 0; margin: 0; }
.vol-scale { padding: 0; margin: 0; min-height: 16px; border: none; outline: none; }
.vol-scale contents { padding: 0; margin: 0; border: none; }
.vol-scale trough { background: #161616; border: none; outline: none; box-shadow: none; border-radius: 2px; min-height: 4px; margin: 0; }
.vol-scale highlight { background: #ea9e24; border: none; box-shadow: none; border-radius: 2px; min-height: 4px; }
.vol-scale slider { background: #b0b0b0; border: none; outline: none; box-shadow: none; border-radius: 50%; min-width: 10px; min-height: 10px; margin: -3px 0; }
.vol-scale slider:hover { background: #dcdcdc; }
.edit-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 30px; padding: 0; }
.edit-btn:hover { background: #383838; color: #efefef; }
.edit-btn.edit-on { background: #ea9e24; color: #141414; }
.edit-btn.edit-on:hover { background: #f0ab3a; color: #141414; }
.edit-drawer { background: #161616; border-radius: 8px; padding: 8px 10px; }
.edit-hdr { font: 700 10px sans-serif; color: #6e6e6e; }
.edit-ord { font: 600 11px monospace; color: #888888; }
.edit-scene-group { background: #222222; border-radius: 6px; padding: 2px; }
.edit-sc { background: transparent; color: #888888; border-radius: 4px; font-size: 11px; font-weight: bold; min-width: 20px; min-height: 22px; padding: 0; }
.edit-sc:hover { background: #2e2e2e; color: #efefef; }
.edit-sc.sc-on-1 { background: #eb9e24; color: #141414; }
.edit-sc.sc-on-2 { background: #e07557; color: #141414; }
.edit-sc.sc-on-3 { background: #5cbdb8; color: #141414; }
.edit-sc.sc-on-4 { background: #eb5752; color: #141414; }
.edit-time { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 600 12px monospace; min-height: 24px; min-width: 58px; padding: 0 4px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.edit-time:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.edit-time > text { outline: none; }
.edit-time > text > selection, .edit-time selection { background-color: #ea9e24; color: #141414; }
.edit-del { background: transparent; color: #888888; border-radius: 6px; font-size: 13px; font-weight: bold; min-width: 22px; min-height: 24px; padding: 0; }
.edit-del:hover { background: rgba(235, 87, 82, 0.22); color: #eb5752; }
.edit-add { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; font-size: 15px; font-weight: bold; min-height: 26px; padding: 0 10px; }
.edit-add:hover { background: #383838; color: #efefef; }
.edit-empty { font: 12px sans-serif; color: #6e6e6e; padding: 6px 0; }
.edit-scroll scrollbar, .edit-scroll scrollbar.overlay-indicator, .edit-scroll scrollbar.overlay-indicator.hovering, .edit-scroll scrollbar.overlay-indicator.dragging { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; transition: none; }
.edit-scroll scrollbar trough { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; min-width: 6px; }
.edit-scroll scrollbar slider, .edit-scroll scrollbar.hovering slider, .edit-scroll scrollbar.dragging slider { background: #484848; border: none; box-shadow: none; border-radius: 99px; min-width: 4px; min-height: 24px; margin: 2px 1px; transition: none; }
.edit-scroll scrollbar slider:hover { background: #707070; }
.edit-scroll scrollbar slider:active { background: #ea9e24; }
.edit-scroll overshoot, .edit-scroll undershoot { background: none; border: none; box-shadow: none; }
.loop-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 30px; padding: 0; }
.loop-btn:hover { background: #383838; color: #efefef; }
.loop-btn.loop-on { background: #ea9e24; color: #141414; }
.loop-btn.loop-on:hover { background: #f0ab3a; color: #141414; }
.loop-drawer { background: #161616; border-radius: 8px; padding: 8px 10px; }
.loop-ab-lbl { font: 700 10px sans-serif; color: #888888; }
.loop-dash { font: 600 12px monospace; color: #6e6e6e; }
.loop-nudge { background: #2c2c2c; color: #b0b0b0; border-radius: 5px; font-size: 13px; font-weight: bold; min-width: 22px; min-height: 24px; padding: 0; }
.loop-nudge:hover { background: #383838; color: #efefef; }
.loop-row-box { background: #222222; border: 1px solid transparent; border-radius: 6px; padding: 2px 6px; }
.loop-row-box.in-loop { background: rgba(234, 158, 36, 0.10); border-color: rgba(234, 158, 36, 0.35); }
.loop-ab-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 5px; font-size: 11px; font-weight: bold; min-width: 26px; min-height: 22px; padding: 0; }
.loop-ab-btn:hover { background: #383838; color: #efefef; }
.loop-ab-btn.ab-on { background: #ea9e24; color: #141414; }
.loop-badge { border-radius: 4px; font-size: 11px; font-weight: bold; min-width: 22px; min-height: 20px; padding: 0 4px; }
.loop-badge.sc-on-1 { background: #eb9e24; color: #141414; }
.loop-badge.sc-on-2 { background: #e07557; color: #141414; }
.loop-badge.sc-on-3 { background: #5cbdb8; color: #141414; }
.loop-badge.sc-on-4 { background: #eb5752; color: #141414; }
.loop-range { font: 600 12px monospace; color: #efefef; }
.tabs-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 30px; padding: 0; }
.tabs-btn:hover { background: #383838; color: #efefef; }
.tabs-btn.tabs-on { background: #ea9e24; color: #141414; }
.tabs-btn.tabs-on:hover { background: #f0ab3a; color: #141414; }
.tabs-drawer { background: #161616; border-radius: 8px; padding: 8px 10px; }
.tab-frame { background: #161616; border: 1px solid #262626; border-radius: 6px; }
.tab-icon-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; min-width: 26px; min-height: 26px; padding: 0; }
.tab-icon-btn:hover { background: #383838; color: #efefef; }
.tab-icon-btn:disabled { background: #222222; color: #555555; }
.tab-icon-btn.tab-icon-on { background: #ea9e24; color: #141414; }
.tab-part-btn { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 600 12px sans-serif; min-height: 26px; padding: 0 10px; box-shadow: none; }
.tab-part-btn:hover { background: #2d2d2d; border-color: #484848; }
.tab-part-btn.tab-on { background: #ea9e24; color: #141414; border-color: #ea9e24; }
.tab-parts-box { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 5px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.tab-part-item { background: #262626; color: #cfcfcf; border-radius: 5px; font: 600 11px sans-serif; min-height: 24px; padding: 0 8px; }
.tab-part-item:hover { background: #333333; color: #efefef; }
.tab-part-item.tab-part-active { background: #ea9e24; color: #141414; }
.tab-part-meta { font: 600 10px monospace; color: #888888; }
.tab-part-item.tab-part-active .tab-part-meta { color: #2a2010; }
.tab-setup-entry { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 12px sans-serif; min-height: 26px; padding: 0 8px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.tab-setup-entry:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.tab-setup-entry > text { outline: none; }
.tab-setup-entry > text > selection, .tab-setup-entry selection { background-color: #ea9e24; color: #141414; }
.tab-import-btn { background: #2c2c2c; color: #efefef; border-radius: 6px; font: 600 12px sans-serif; min-height: 28px; padding: 0 12px; }
.tab-import-btn:hover { background: #383838; }
.tab-small-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; font: 600 11px sans-serif; min-height: 26px; padding: 0 8px; }
.tab-small-btn:hover { background: #383838; color: #efefef; }
.tab-small-btn.tab-on { background: #ea9e24; color: #141414; }
.tab-settings-box { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 8px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.tab-anchor-bar { font: 600 11px monospace; color: #cfcfcf; }
.tab-status { font: 11px sans-serif; color: #eb5752; }
.app-settings-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 26px; min-height: 26px; padding: 0; }
.app-settings-btn:hover { background: #383838; color: #efefef; }
.app-settings-btn.app-settings-on { background: #ea9e24; color: #141414; }
.app-settings-btn.app-settings-on:hover { background: #f0ab3a; color: #141414; }
.app-settings-drawer { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 10px 12px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
.width-val { font: 600 11px monospace; color: #efefef; }
.width-preset { background: #262626; color: #b0b0b0; border-radius: 6px; font: 600 11px monospace; min-height: 24px; padding: 0 6px; }
.width-preset:hover { background: #333333; color: #efefef; }
.width-preset.width-preset-on { background: #ea9e24; color: #141414; }
.settings-sep { background: #333333; min-height: 1px; margin: 2px 0; }
"#;

#[derive(Clone, PartialEq)]
struct LayoutKey {
    slug: String,
    title: String,
    duration: f64,
    tracks: BTreeMap<String, String>,
}

struct SongsCache {
    mtime: Option<u64>,
    cfg: Value,
}

pub struct App {
    win: Window,
    main_loop: glib::MainLoop,
    player: MpvPlayer,
    songs_cache: SongsCache,
    layout: Option<LayoutKey>,
    size: (i32, i32),

    preset_uuid: String,
    preset_name: String,
    preset_bank: String,
    active_preset_linked_slug: String,
    manual_slug: Option<String>,
    last_song: String,
    last_preset_uuid: String,
    bias_state: BiasWinState,
    bias_launching: bool,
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
    edit_open: bool,
    loop_open: bool,
    loop_range: Option<(f64, f64)>,
    loop_start_idx: Option<usize>,
    loop_end_idx: Option<usize>,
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
    play_btn: Option<Button>,
    play_icon: Option<DrawingArea>,
    mode_btns: BTreeMap<String, Button>,
    mode_icons: BTreeMap<String, DrawingArea>,
    timeline: Option<DrawingArea>,
    tl_hover_lbl: Option<Label>,
    time_cur: Option<Label>,
    time_tot: Option<Label>,
    vol_btn: Option<Button>,
    vol_icon: Option<DrawingArea>,
    vol_scale: Option<Scale>,
    vol_pct: Option<Label>,
    vol_box: Option<gtk4::Box>,
    auto_btn: Option<Button>,
    auto_icon: Option<DrawingArea>,
    edit_btn: Option<Button>,
    edit_icon: Option<DrawingArea>,
    edit_drawer: Option<gtk4::Box>,
    edit_scroll: Option<ScrolledWindow>,
    edit_rows_box: Option<gtk4::Box>,
    edit_sgs: Option<(SizeGroup, SizeGroup, SizeGroup)>,
    loop_btn: Option<Button>,
    loop_icon: Option<DrawingArea>,
    loop_drawer: Option<gtk4::Box>,
    loop_scroll: Option<ScrolledWindow>,
    loop_rows_box: Option<gtk4::Box>,
    loop_sgs: Option<(SizeGroup, SizeGroup, SizeGroup)>,
    loop_a_entry: Option<Entry>,
    loop_b_entry: Option<Entry>,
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
            let alive = held_s.get()
                && gest_s.is_active()
                && btn_s.is_mapped()
                && {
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
                let alive = held_r.get()
                    && gest_r.is_active()
                    && btn_r.is_mapped()
                    && {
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

fn load_songs_cfg(app: &mut App) -> Value {
    let p = songs_file_path();
    let mt = mtime_secs(&p);
    if app.songs_cache.mtime == mt {
        return app.songs_cache.cfg.clone();
    }
    let val = fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or_else(|| serde_json::json!({ "preset_links": {}, "preset_tab_parts": {}, "songs": [] }));
    app.songs_cache = SongsCache { mtime: mt, cfg: val.clone() };
    val
}

fn invalidate_songs_cache(app: &mut App) {
    app.songs_cache.mtime = None;
}

fn refresh_bias_btn(a: &App) {
    if let Some(ref btn) = a.bias_btn {
        if a.bias_state == BiasWinState::Visible {
            btn.add_css_class("bias-on");
        } else {
            btn.remove_css_class("bias-on");
        }
    }
    if let Some(ref icon) = a.bias_icon {
        icon.queue_draw();
    }
}

fn update_window_geometry(app: &Rc<RefCell<App>>) {
    let (win, ts_opt, td_opt, tl_box_opt, ls_opt, es_opt, card_w, card_h, tabs_open, loop_open, edit_open, tl_opt, tc_opt) = {
        let mut a = app.borrow_mut();
        let card_w = a.card_width.clamp(song_store::MIN_CARD_W, song_store::MAX_CARD_W);
        let card_h = a.card_height.clamp(song_store::MIN_CARD_H, song_store::MAX_CARD_H);
        a.size = (card_w, card_h);
        (
            a.win.clone(),
            a.tabs_scroll.clone(),
            a.tabs_drawer.clone(),
            a.tab_loaded_box.clone(),
            a.loop_scroll.clone(),
            a.edit_scroll.clone(),
            card_w,
            card_h,
            a.tabs_open,
            a.loop_open,
            a.edit_open,
            a.timeline.clone(),
            a.tab_canvas.as_ref().map(|t| t.widget()),
        )
    };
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
    if let Some(ls) = ls_opt {
        if tabs_open && loop_open {
            ls.set_propagate_natural_height(true);
            ls.set_vexpand(false);
            ls.set_max_content_height(210);
        } else if loop_open {
            ls.set_propagate_natural_height(false);
            ls.set_vexpand(true);
            ls.set_max_content_height(-1);
        } else {
            ls.set_propagate_natural_height(true);
            ls.set_vexpand(false);
            ls.set_max_content_height(510);
        }
    }
    if let Some(es) = es_opt {
        if edit_open && !tabs_open {
            es.set_propagate_natural_height(false);
            es.set_vexpand(true);
            es.set_max_content_height(-1);
        } else {
            es.set_propagate_natural_height(true);
            es.set_vexpand(false);
            es.set_max_content_height(460);
        }
    }
    win.set_default_size(card_w, card_h);
    win.queue_resize();
    if let Some(tl) = tl_opt {
        tl.queue_draw();
    }
    if let Some(tc) = tc_opt {
        tc.queue_draw();
    }
}

fn cancel_width_save_timer(app: &Rc<RefCell<App>>) {
    if let Some(tid) = app.borrow_mut().width_save_timer.take() {
        tid.remove();
    }
}

fn flush_prefs_save(app: &Rc<RefCell<App>>) {
    let had = app.borrow_mut().width_save_timer.take();
    if let Some(tid) = had {
        tid.remove();
        save_current_prefs(&app.borrow());
    }
}

fn save_current_prefs(a: &App) {
    song_store::save_prefs(
        &state_file_path(),
        &song_store::UserPrefs {
            auto_switch: a.auto_switch,
            card_width: a.card_width,
            card_height: a.card_height,
            last_song: a.last_song.clone(),
            last_preset_uuid: a.last_preset_uuid.clone(),
        },
    );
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
    if let Some(sc) = ws_opt {
        if (sc.value() - w as f64).abs() > 0.5 {
            sc.set_value(w as f64);
        }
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
    if let Some(sc) = hs_opt {
        if (sc.value() - h as f64).abs() > 0.5 {
            sc.set_value(h as f64);
        }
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
    let snapped = ((new_w + 5) / 10 * 10).clamp(song_store::MIN_CARD_W, song_store::MAX_CARD_W);
    {
        let mut a = app.borrow_mut();
        a.card_width = snapped;
    }
    refresh_size_widgets(app);
    update_window_geometry(app);
    schedule_prefs_save(app, save_now);
}

fn set_card_height(app: &Rc<RefCell<App>>, new_h: i32, save_now: bool) {
    let snapped = ((new_h + 5) / 10 * 10).clamp(song_store::MIN_CARD_H, song_store::MAX_CARD_H);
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
        if open {
            if let (Some(ov), Some(btn)) = (ov_opt, btn_opt.as_ref()) {
                let top_y = btn
                    .compute_point(&ov, &Point::new(0.0, btn.height() as f32))
                    .map(|pt| (pt.y() as f64 + 4.0).round() as i32)
                    .unwrap_or(44)
                    .max(4);
                if drawer.margin_top() != top_y {
                    drawer.set_margin_top(top_y);
                }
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
    if a.preset_uuid.is_empty() || a.song.is_none() || a.markers.is_empty() {
        return false;
    }
    let slug = &a.song.as_ref().unwrap().slug;
    if &a.active_preset_linked_slug != slug {
        return false;
    }
    song_store::infer_instrument_from_bank(&a.preset_bank) == a.timeline_inst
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
    let send_sc = {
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
        let slug = a.song.as_ref().unwrap().slug.clone();
        let key = (slug, idx, sc);
        if !force && a.auto_last_key.as_ref() == Some(&key) {
            return;
        }
        a.auto_last_key = Some(key);
        Some(sc)
    };
    if let Some(sc) = send_sc {
        send_scene_midi(sc);
    }
}

fn snap_tab_clock(a: &mut App, pos: Option<f64>) {
    a.tab_smooth_pos = pos.unwrap_or(a.cur_pos);
    a.tab_smooth_frame_us = 0;
    a.tab_clock_rate = 1.0;
}

fn refresh_tab_canvas_pos(a: &App, interpolated: bool) {
    let Some(ref tc) = a.tab_canvas else {
        return;
    };
    if !a.tabs_open || a.tab_score.is_none() {
        return;
    }
    let mut pos = if interpolated { a.tab_smooth_pos } else { a.cur_pos };
    if let Some((la, lb)) = a.loop_range {
        pos = pos.clamp(la, lb);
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
    tc.set_state(pos, a.loop_range);
}

fn ensure_tab_anim(app: &Rc<RefCell<App>>) {
    let tc_opt = {
        let mut a = app.borrow_mut();
        if a.anim_active || !a.tabs_open || !a.cur_playing || !a.win.is_visible() || a.tab_score.is_none() {
            return;
        }
        a.anim_active = true;
        a.tab_canvas.as_ref().map(|tc| tc.widget())
    };
    if let Some(widget) = tc_opt {
        let app_c = app.clone();
        widget.add_tick_callback(move |_w, fc| {
            let mut a = app_c.borrow_mut();
            if !a.anim_active || !a.tabs_open || !a.cur_playing || !a.win.is_visible() || a.tab_score.is_none() {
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
            let audio_pos = match snap.pos_mono {
                Some(m) => snap.pos + m.elapsed().as_secs_f64().clamp(0.0, 0.25),
                None => snap.pos,
            };
            let err = audio_pos - a.tab_smooth_pos;
            if err.abs() > 0.22 {
                a.tab_smooth_pos = audio_pos;
                a.tab_clock_rate = 1.0;
            } else {
                let target_rate = if err.abs() <= 0.018 {
                    1.0
                } else {
                    (1.0 + 0.35 * (err - 0.018f64.copysign(err))).clamp(0.97, 1.03)
                };
                a.tab_clock_rate += 0.08 * (target_rate - a.tab_clock_rate);
                a.tab_smooth_pos += dt * a.tab_clock_rate;
            }
            let mut pos = a.tab_smooth_pos;
            let lr = a.loop_range;
            if let Some((la, lb)) = lr {
                pos = pos.clamp(la, lb);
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
                tc.set_state(pos, lr);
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
    let ov_w = if ov.width() > 0 { ov.width() as f64 } else { tl_w + 24.0 };
    let px = (pt.x() as f64 - pw / 2.0).clamp(4.0, (ov_w - pw - 4.0).max(4.0)).round() as i32;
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
    let dur = if a.cur_dur > 0.0 { a.cur_dur } else { song.duration };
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

fn draw_timeline(cr: &Context, width: f64, a: &App) {
    let Some(ref song) = a.song else {
        return;
    };
    let dur = (if a.cur_dur > 0.0 { a.cur_dur } else { song.duration }).max(1.0);
    let pos = a.cur_pos.clamp(0.0, dur);
    let track_w = (width - 2.0 * TIMELINE_PAD).max(1.0);
    let play_x = TIMELINE_PAD + (pos / dur) * track_w;

    let mut spans = Vec::new();
    for (i, m) in a.markers.iter().enumerate() {
        let s0 = if i == 0 { 0.0 } else { m.time.max(0.0) };
        let s1 = a.markers.get(i + 1).map(|nm| nm.time).unwrap_or(dur);
        if s1 > s0 {
            spans.push((s0, s1.min(dur), m.scene));
        }
    }
    if spans.is_empty() {
        spans.push((0.0, dur, 1));
    }

    let _ = cr.save();
    icons::rounded_rect(cr, TIMELINE_PAD, BAR_Y, track_w, BAR_H, BAR_H / 2.0);
    cr.clip();
    for &(s0, s1, sc) in &spans {
        let x0 = TIMELINE_PAD + (s0 / dur) * track_w;
        let x1 = TIMELINE_PAD + (s1 / dur) * track_w;
        let (r, g, b) = SCENE_COLORS.get(sc as usize).copied().unwrap_or(SCENE_COLORS[0]);
        cr.set_source_rgba(r, g, b, if sc != 0 { 0.34 } else { 0.72 });
        cr.rectangle(x0, BAR_Y, (x1 - x0).max(1.0), BAR_H);
        let _ = cr.fill();
    }
    let _ = cr.save();
    cr.rectangle(TIMELINE_PAD, BAR_Y, (play_x - TIMELINE_PAD).max(0.0), BAR_H);
    cr.clip();
    for &(s0, s1, sc) in &spans {
        let x0 = TIMELINE_PAD + (s0 / dur) * track_w;
        let x1 = TIMELINE_PAD + (s1 / dur) * track_w;
        let (r, g, b) = SCENE_COLORS.get(sc as usize).copied().unwrap_or(SCENE_COLORS[0]);
        cr.set_source_rgba(r, g, b, 0.96);
        cr.rectangle(x0, BAR_Y, (x1 - x0).max(1.0), BAR_H);
        let _ = cr.fill();
    }
    let _ = cr.restore();
    let _ = cr.restore();

    for (idx, m) in a.markers.iter().enumerate() {
        if idx > 0 {
            let tx = TIMELINE_PAD + (m.time.clamp(0.0, dur) / dur) * track_w;
            cr.set_source_rgba(0.08, 0.09, 0.12, 0.88);
            cr.set_line_width(1.6);
            cr.move_to(tx, BAR_Y);
            cr.line_to(tx, BAR_Y + BAR_H);
            let _ = cr.stroke();
        }
    }
    if let Some((la, lb)) = a.loop_range {
        let lx0 = TIMELINE_PAD + (la.clamp(0.0, dur) / dur) * track_w;
        let lx1 = TIMELINE_PAD + (lb.clamp(0.0, dur) / dur) * track_w;
        if lx1 > lx0 {
            icons::rounded_rect(cr, lx0, BAR_Y, (lx1 - lx0).max(2.0), BAR_H, BAR_H / 2.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.85);
            cr.set_line_width(1.5);
            let _ = cr.stroke();
        }
    }
    if let Some(hx) = a.hover_x {
        if hx >= TIMELINE_PAD && hx <= width - TIMELINE_PAD {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
            cr.set_line_width(1.0);
            cr.move_to(hx, BAR_Y - 3.0);
            cr.line_to(hx, BAR_Y + BAR_H + 3.0);
            let _ = cr.stroke();
        }
    }
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.98);
    cr.set_line_width(2.0);
    cr.move_to(play_x, BAR_Y - 3.0);
    cr.line_to(play_x, BAR_Y + BAR_H + 3.0);
    let _ = cr.stroke();
    cr.arc(play_x, BAR_Y + BAR_H / 2.0, 4.5, 0.0, 2.0 * PI);
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(0.09, 0.10, 0.12, 0.9);
    cr.set_line_width(1.2);
    let _ = cr.stroke();
}

fn x_to_time(a: &App, area: &DrawingArea, x: f64) -> f64 {
    let w = (area.width() as f64).max(1.0);
    let dur = (if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(1.0)
    })
    .max(1.0);
    let tw = (w - 2.0 * TIMELINE_PAD).max(1.0);
    ((x - TIMELINE_PAD) / tw).clamp(0.0, 1.0) * dur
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
            if let Some(fw) = RootExt::focus(&a.win) {
                if is_descendant(Some(&fw), a.tab_settings_box.as_ref().map(|b| b.upcast_ref::<Widget>())) {
                    RootExt::set_focus(&a.win, None::<&Widget>);
                }
            }
            ch = true;
        }
        ch
    };
    if need {
        refresh_tabs_widgets(app);
    }
}

fn position_card_popup(a: &App, drawer: &gtk4::Box, scroll: &ScrolledWindow, anchor: &Button, extra_h: i32) {
    let Some(ref ov) = a.card_overlay else {
        return;
    };
    let top_y = anchor
        .compute_point(ov, &Point::new(0.0, anchor.height() as f32))
        .map(|pt| (pt.y() as f64 + 4.0).round() as i32)
        .unwrap_or(44)
        .max(4);
    let ov_h = if ov.height() > 0 { ov.height() } else { a.size.1.max(260) };
    scroll.set_max_content_height((ov_h - top_y - 26 - extra_h).clamp(84, 320));
    if drawer.margin_top() != top_y {
        drawer.set_margin_top(top_y);
    }
}

fn set_songs_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
        rebuild_songs_rows(app);
    } else {
        app.borrow_mut().songs_expand = None;
    }
    let mut a = app.borrow_mut();
    a.songs_open = open;
    let extra_h = if a.songs_link_box.as_ref().map(|b| b.is_visible()).unwrap_or(false) {
        38
    } else {
        0
    };
    if let (Some(drawer), Some(scroll), Some(btn)) = (a.songs_drawer.clone(), a.songs_scroll.clone(), a.songs_btn.clone()) {
        if open {
            position_card_popup(&a, &drawer, &scroll, &btn, extra_h);
        }
        drawer.set_visible(open);
    }
    if let Some(ref btn) = a.songs_btn {
        if let Some(ref s) = a.song {
            btn.set_label(&format!("{} {}", s.title, if open { "▴" } else { "▾" }));
        }
        if open {
            btn.add_css_class("songs-open");
        } else {
            btn.remove_css_class("songs-open");
        }
    }
}

fn rebuild_songs_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, link_box, cfg, presets_all, pc_map, cur_uuid, cur_slug, cur_expand, active_puuid, active_pname, active_bname, active_linked, active_song_opt) = {
        let mut a = app.borrow_mut();
        let (Some(rb), Some(lb)) = (a.songs_rows_box.clone(), a.songs_link_box.clone()) else {
            return;
        };
        let cfg = load_songs_cfg(&mut a);
        let all_p = all_presets_list();
        let pc_m = crate::midi::load_preset_pc_map();
        (
            rb,
            lb,
            cfg,
            all_p,
            pc_m,
            a.preset_uuid.clone(),
            a.song.as_ref().map(|s| s.slug.clone()).unwrap_or_default(),
            a.songs_expand.clone(),
            a.preset_uuid.clone(),
            a.preset_name.clone(),
            a.preset_bank.clone(),
            a.active_preset_linked_slug.clone(),
            a.song.clone(),
        )
    };
    clear_box(&rows_box);
    let items = song_store::list_playable_songs(&cfg, &songs_dir_path(), &presets_all);
    if items.is_empty() {
        let empty = Label::builder().label("No playable songs found").xalign(0.5).hexpand(true).build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
    }
    for item in items {
        let expanded = cur_expand.as_deref() == Some(item.slug.as_str());
        let btn = Button::new();
        btn.add_css_class("song-row");
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        if item.slug == cur_slug {
            btn.add_css_class("song-row-on");
        }
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        row.set_hexpand(true);
        let tl = Label::builder().label(&item.title).xalign(0.0).hexpand(true).build();
        tl.add_css_class("song-row-title");
        tl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
        row.append(&tl);
        if item.duration > 0.0 {
            let dl = Label::builder().label(&fmt_time(item.duration)).build();
            dl.add_css_class("song-row-dur");
            row.append(&dl);
        }
        let ch = Label::builder().label(if expanded { "▴" } else { "▾" }).build();
        ch.add_css_class("song-row-dur");
        row.append(&ch);
        btn.set_child(Some(&row));
        let app_c = app.clone();
        let slug_c = item.slug.clone();
        btn.connect_clicked(move |_| {
            {
                let mut a = app_c.borrow_mut();
                a.songs_expand = if a.songs_expand.as_deref() == Some(slug_c.as_str()) {
                    None
                } else {
                    Some(slug_c.clone())
                };
            }
            rebuild_songs_rows(&app_c);
        });
        rows_box.append(&btn);

        if expanded {
            let entry = cfg
                .get("songs")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.iter().find(|s| s.get("slug").and_then(|x| x.as_str()) == Some(item.slug.as_str())))
                .cloned()
                .unwrap_or_else(|| serde_json::json!({ "slug": item.slug, "title": item.title }));
            let prefixes = song_store::song_match_prefixes(&entry);
            let mut effects = Vec::new();
            for p in &item.linked.bass {
                effects.push(("bass", p.clone()));
            }
            for p in &item.linked.guitar {
                effects.push(("guitar", p.clone()));
            }
            let sub = gtk4::Box::new(Orientation::Vertical, 3);
            sub.add_css_class("song-presets-sub");
            let mut missing_pc = false;

            for (ik, pinfo) in effects {
                let inst_lbl = if ik == "guitar" { "Guitar" } else { "Bass" };
                let short = song_store::preset_short_label(&pinfo.name, &item.title, &prefixes);
                let has_pc = pc_map.contains_key(&pinfo.uuid);
                if !has_pc {
                    missing_pc = true;
                }
                let ib = Button::new();
                ib.add_css_class("song-sub-item");
                ib.set_focusable(false);
                ib.set_focus_on_click(false);
                if pinfo.uuid == cur_uuid {
                    ib.add_css_class("song-row-on");
                }
                let ir = gtk4::Box::new(Orientation::Horizontal, 6);
                let il = Label::builder().label(&short).xalign(0.0).hexpand(true).build();
                il.add_css_class("song-row-title");
                il.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                ir.append(&il);
                let pill = Label::builder().label(if has_pc { inst_lbl } else { "Sync MIDI" }).build();
                pill.add_css_class("song-pill");
                if !has_pc {
                    pill.add_css_class("song-pill-warn");
                }
                ir.append(&pill);
                ib.set_child(Some(&ir));
                let app_p = app.clone();
                let sl_p = item.slug.clone();
                let p_clone = pinfo.clone();
                let u_p = pinfo.uuid.clone();
                ib.connect_clicked(move |_| {
                    set_songs_open(&app_p, false);
                    let same = {
                        let mut a = app_p.borrow_mut();
                        a.manual_slug = Some(sl_p.clone());
                        a.preset_uuid = p_clone.uuid.clone();
                        a.preset_name = p_clone.name.clone();
                        a.preset_bank = p_clone.bank.clone();
                        a.active_preset_linked_slug = sl_p.clone();
                        a.last_song = sl_p.clone();
                        a.last_preset_uuid = u_p.clone();
                        a.auto_last_key = None;
                        save_current_prefs(&a);
                        a.song.as_ref().map(|s| s.slug == sl_p).unwrap_or(false)
                    };
                    if same {
                        set_timeline_inst(&app_p, ik);
                    } else {
                        let info_opt = {
                            let mut a = app_p.borrow_mut();
                            let c = load_songs_cfg(&mut a);
                            song_store::load_song_by_slug(&c, &songs_dir_path(), &sl_p, &all_presets_list(), ik)
                        };
                        if let Some(info) = info_opt {
                            render_song_info(&app_p, info, true, true, false);
                        }
                    }
                    send_preset_midi(&u_p);
                    refresh_player_widgets(&app_p.borrow());
                    maybe_auto_switch(&app_p, true);
                });
                sub.append(&ib);
            }

            let none_btn = Button::new();
            none_btn.add_css_class("song-sub-item");
            none_btn.set_focusable(false);
            none_btn.set_focus_on_click(false);
            let nl = Label::builder().label("No effect").xalign(0.0).hexpand(true).build();
            nl.add_css_class("song-row-dur");
            none_btn.set_child(Some(&nl));
            let app_n = app.clone();
            let sl_n = item.slug.clone();
            none_btn.connect_clicked(move |_| {
                set_songs_open(&app_n, false);
                let (same, info_opt) = {
                    let mut a = app_n.borrow_mut();
                    a.manual_slug = Some(sl_n.clone());
                    a.preset_uuid.clear();
                    a.preset_name.clear();
                    a.preset_bank.clear();
                    a.active_preset_linked_slug.clear();
                    a.last_song = sl_n.clone();
                    a.last_preset_uuid.clear();
                    a.auto_last_key = None;
                    save_current_prefs(&a);
                    let same = a.song.as_ref().map(|s| s.slug == sl_n).unwrap_or(false);
                    let info = if same {
                        None
                    } else {
                        let ti = a.timeline_inst.clone();
                        let c = load_songs_cfg(&mut a);
                        song_store::load_song_by_slug(&c, &songs_dir_path(), &sl_n, &all_presets_list(), &ti)
                    };
                    (same, info)
                };
                if !same {
                    if let Some(info) = info_opt {
                        render_song_info(&app_n, info, false, false, false);
                    }
                } else {
                    refresh_player_widgets(&app_n.borrow());
                }
            });
            sub.append(&none_btn);

            if missing_pc {
                let hint = Label::builder()
                    .label("Close BIAS FX 2, run `./sync-data sync-midi --live`, and relaunch to switch presets via MIDI.")
                    .xalign(0.0)
                    .wrap(true)
                    .build();
                hint.add_css_class("preset-hint");
                hint.set_margin_top(2);
                sub.append(&hint);
            }
            rows_box.append(&sub);
        }
    }

    clear_box(&link_box);
    if let Some(ref s) = active_song_opt {
        if !active_puuid.is_empty() && active_linked != s.slug {
            link_box.set_visible(true);
            let il = if song_store::infer_instrument_from_bank(&active_bname) == "guitar" {
                "Guitar"
            } else {
                "Bass"
            };
            let lb = Button::with_label(&format!("Connect \"{}\" ({}) to this song", active_pname, il));
            lb.add_css_class("song-link-btn");
            lb.set_focusable(false);
            lb.set_focus_on_click(false);
            let app_l = app.clone();
            let pu = active_puuid.clone();
            let sl = s.slug.clone();
            let st = s.title.clone();
            lb.connect_clicked(move |_| {
                let _ = song_store::link_preset_to_song(&songs_file_path(), &pu, &sl, &st);
                {
                    let mut a = app_l.borrow_mut();
                    invalidate_songs_cache(&mut a);
                    if a.preset_uuid == pu {
                        a.active_preset_linked_slug = sl.clone();
                    }
                    a.auto_last_key = None;
                }
                rebuild_songs_rows(&app_l);
                refresh_player_widgets(&app_l.borrow());
            });
            link_box.append(&lb);
        } else {
            link_box.set_visible(false);
        }
    } else {
        link_box.set_visible(false);
    }
}

fn set_timeline_inst(app: &Rc<RefCell<App>>, inst: &str) {
    if !TIMELINE_INST_KEYS.contains(&inst) {
        return;
    }
    let (edit_open, loop_open) = {
        let mut a = app.borrow_mut();
        if a.timeline_inst == inst {
            refresh_player_widgets(&a);
            return;
        }
        a.timeline_inst = inst.to_string();
        if let Some(ref s) = a.song {
            let markers = s.timelines.get(inst).to_vec();
            a.markers = markers.clone();
            a.auto_last_key = None;
            if let Some(ref ab) = a.auto_btn {
                ab.set_visible(!markers.is_empty());
            }
        }
        (a.edit_open, a.loop_open)
    };
    if edit_open {
        rebuild_edit_rows(app);
    }
    if loop_open {
        rebuild_loop_rows(app);
    }
    refresh_player_widgets(&app.borrow());
    maybe_auto_switch(app, true);
}

fn set_edit_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().loop_open {
            set_loop_open(app, false);
        }
        if app.borrow().tabs_open {
            set_tabs_open(app, false);
        }
        rebuild_edit_rows(app);
    } else {
        stop_nudge_repeat(app);
        let a = app.borrow();
        RootExt::set_focus(&a.win, None::<&Widget>);
    }
    let mut a = app.borrow_mut();
    a.edit_open = open;
    if let Some(ref d) = a.edit_drawer {
        d.set_visible(open);
    }
    if let Some(ref b) = a.edit_btn {
        if open {
            b.add_css_class("edit-on");
        } else {
            b.remove_css_class("edit-on");
        }
    }
    if let Some(ref ic) = a.edit_icon {
        ic.queue_draw();
    }
    a.win.queue_resize();
}

fn apply_markers(app: &Rc<RefCell<App>>, new_markers: Vec<Marker>, rebuild: bool) {
    {
        let mut a = app.borrow_mut();
        let Some(ref s) = a.song else {
            return;
        };
        let slug = s.slug.clone();
        let ti = a.timeline_inst.clone();
        if let Ok(saved) = song_store::save_song_timeline_to_file(&songs_file_path(), &slug, &new_markers, &ti) {
            invalidate_songs_cache(&mut a);
            if let Some(ref mut sm) = a.song {
                sm.timelines.set(&ti, saved.clone());
            }
            a.markers = saved.clone();
            a.auto_last_key = None;
            if let Some(ref ab) = a.auto_btn {
                ab.set_visible(!saved.is_empty());
            }
        }
    }
    if rebuild {
        rebuild_edit_rows(app);
    }
    refresh_player_widgets(&app.borrow());
    maybe_auto_switch(app, true);
}

fn rebuild_edit_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, sgs, markers, dur) = {
        let a = app.borrow();
        let (Some(rb), Some(sgs)) = (a.edit_rows_box.clone(), a.edit_sgs.clone()) else {
            return;
        };
        let d = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        (rb, sgs, a.markers.clone(), d)
    };
    clear_box(&rows_box);
    if markers.is_empty() {
        let empty = Label::builder().label("No scene switches yet").xalign(0.5).hexpand(true).build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
        return;
    }
    for (idx, m) in markers.iter().enumerate() {
        let row = gtk4::Box::new(Orientation::Horizontal, 5);
        let ord = Label::builder().label(&format!("{}.", idx + 1)).xalign(1.0).build();
        ord.add_css_class("edit-ord");
        ord.set_size_request(20, -1);
        sgs.0.add_widget(&ord);
        row.append(&ord);

        let sc_grp = gtk4::Box::new(Orientation::Horizontal, 1);
        sc_grp.add_css_class("edit-scene-group");
        sgs.1.add_widget(&sc_grp);
        for sc_num in 1..=4 {
            let sb = Button::with_label(&sc_num.to_string());
            sb.add_css_class("edit-sc");
            sb.set_focusable(false);
            sb.set_focus_on_click(false);
            if m.scene == sc_num {
                sb.add_css_class(&format!("sc-on-{}", sc_num));
            }
            let app_c = app.clone();
            sb.connect_clicked(move |_| {
                let mut ms = app_c.borrow().markers.clone();
                if idx < ms.len() {
                    ms[idx].scene = sc_num;
                    apply_markers(&app_c, ms, true);
                }
            });
            sc_grp.append(&sb);
        }
        row.append(&sc_grp);

        let tbox = gtk4::Box::new(Orientation::Horizontal, 3);
        tbox.set_hexpand(true);
        let minus = Button::with_label("−");
        minus.add_css_class("loop-nudge");
        minus.set_focusable(false);
        minus.set_focus_on_click(false);
        let entry = Entry::new();
        entry.add_css_class("edit-time");
        entry.set_hexpand(true);
        EditableExt::set_alignment(&entry, 0.5);
        entry.set_text(&fmt_time_cs(m.time));
        let plus = Button::with_label("+");
        plus.add_css_class("loop-nudge");
        plus.set_focusable(false);
        plus.set_focus_on_click(false);

        let entry_m = entry.clone();
        let app_m = app.clone();
        attach_hold_repeat(
            &minus,
            Rc::new(move || {
                let mut ms = app_m.borrow().markers.clone();
                if idx >= ms.len() {
                    return;
                }
                let nt = (ms[idx].time - LOOP_NUDGE).clamp(0.0, if dur > 0.0 { dur } else { 36000.0 });
                let nt = (nt * 100.0).round() / 100.0;
                ms[idx].time = nt;
                entry_m.set_text(&fmt_time_cs(nt));
                apply_markers(&app_m, ms, false);
            }),
            app.clone(),
            |a| a.edit_open,
        );
        let entry_p = entry.clone();
        let app_p = app.clone();
        attach_hold_repeat(
            &plus,
            Rc::new(move || {
                let mut ms = app_p.borrow().markers.clone();
                if idx >= ms.len() {
                    return;
                }
                let nt = (ms[idx].time + LOOP_NUDGE).clamp(0.0, if dur > 0.0 { dur } else { 36000.0 });
                let nt = (nt * 100.0).round() / 100.0;
                ms[idx].time = nt;
                entry_p.set_text(&fmt_time_cs(nt));
                apply_markers(&app_p, ms, false);
            }),
            app.clone(),
            |a| a.edit_open,
        );

        let app_e = app.clone();
        entry.connect_activate(move |e| {
            if let Some(nt) = parse_time(&e.text(), dur) {
                let mut ms = app_e.borrow().markers.clone();
                if idx < ms.len() {
                    ms[idx].time = nt;
                    apply_markers(&app_e, ms, true);
                }
            }
            RootExt::set_focus(&app_e.borrow().win, None::<&Widget>);
        });
        let fctrl = EventControllerFocus::new();
        let app_f = app.clone();
        let ent_f = entry.clone();
        fctrl.connect_leave(move |_| {
            if let Some(nt) = parse_time(&ent_f.text(), dur) {
                let mut ms = app_f.borrow().markers.clone();
                if idx < ms.len() && (ms[idx].time - nt).abs() >= 0.005 {
                    ms[idx].time = nt;
                    apply_markers(&app_f, ms, false);
                }
            }
        });
        entry.add_controller(fctrl);

        tbox.append(&minus);
        tbox.append(&entry);
        tbox.append(&plus);
        row.append(&tbox);

        let del = Button::with_label("×");
        del.add_css_class("edit-del");
        del.set_focusable(false);
        del.set_focus_on_click(false);
        sgs.2.add_widget(&del);
        let app_d = app.clone();
        del.connect_clicked(move |_| {
            let mut ms = app_d.borrow().markers.clone();
            if idx < ms.len() {
                ms.remove(idx);
                apply_markers(&app_d, ms, true);
            }
        });
        row.append(&del);
        rows_box.append(&row);
    }
}

fn update_loop_entries(a: &App) {
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
    };
    let (start_v, end_v) = a.loop_range.unwrap_or((0.0, dur));
    if let Some(ref ea) = a.loop_a_entry {
        ea.set_text(&fmt_time_cs(start_v));
    }
    if let Some(ref eb) = a.loop_b_entry {
        eb.set_text(&fmt_time_cs(end_v));
    }
}

fn refresh_loop_btn(a: &App) {
    let active = a.loop_open || a.loop_range.is_some();
    if let Some(ref lb) = a.loop_btn {
        if active {
            lb.add_css_class("loop-on");
        } else {
            lb.remove_css_class("loop-on");
        }
    }
    if let Some(ref li) = a.loop_icon {
        li.queue_draw();
    }
}

fn reset_loop_full(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    a.loop_start_idx = None;
    a.loop_end_idx = None;
    a.loop_range = None;
    if a.loop_open {
        a.player.clear_ab_loop(true);
    } else {
        a.player.clear_ab_loop(false);
    }
    update_loop_entries(&a);
    refresh_loop_btn(&a);
}

fn set_loop_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().edit_open {
            set_edit_open(app, false);
        }
        {
            let mut a = app.borrow_mut();
            a.loop_open = true;
            update_loop_entries(&a);
            if a.loop_range.is_none() {
                a.player.set_file_loop(true);
            }
        }
        rebuild_loop_rows(app);
    } else {
        stop_nudge_repeat(app);
        let mut a = app.borrow_mut();
        a.loop_open = false;
        RootExt::set_focus(&a.win, None::<&Widget>);
        a.loop_start_idx = None;
        a.loop_end_idx = None;
        a.loop_range = None;
        a.player.clear_ab_loop(false);
        update_loop_entries(&a);
        refresh_player_widgets(&a);
    }
    {
        let a = app.borrow();
        if let Some(ref d) = a.loop_drawer {
            d.set_visible(open);
        }
        refresh_loop_btn(&a);
    }
    update_window_geometry(app);
}

fn apply_loop_range(app: &Rc<RefCell<App>>, start_t: f64, end_t: f64, seek: bool) {
    {
        let mut a = app.borrow_mut();
        let dur = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        let s = start_t.max(0.0);
        let e = if dur > 0.0 {
            end_t.min(dur).max(s + 0.2)
        } else {
            end_t.max(s + 0.2)
        };
        a.loop_range = Some((s, e));
        if seek {
            a.cur_pos = s;
            snap_tab_clock(&mut a, Some(s));
        }
        a.player.set_ab_loop(s, e, false, seek);
        update_loop_entries(&a);
        refresh_loop_btn(&a);
        refresh_player_widgets(&a);
    }
    rebuild_loop_rows(app);
}

fn rebuild_loop_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, sgs, markers, dur, l_start, l_end) = {
        let a = app.borrow();
        let (Some(rb), Some(sgs)) = (a.loop_rows_box.clone(), a.loop_sgs.clone()) else {
            return;
        };
        let d = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        (rb, sgs, a.markers.clone(), d, a.loop_start_idx, a.loop_end_idx)
    };
    clear_box(&rows_box);
    if markers.is_empty() {
        let empty = Label::builder().label("No scenes in timeline").xalign(0.5).hexpand(true).build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
        return;
    }
    for (idx, m) in markers.iter().enumerate() {
        let st_t = if idx == 0 { 0.0 } else { m.time };
        let en_t = markers.get(idx + 1).map(|nm| nm.time).unwrap_or(dur);
        let in_sel = match (l_start, l_end) {
            (Some(s), Some(e)) => idx >= s && idx <= e,
            (Some(s), None) => idx == s,
            _ => false,
        };
        let rb = gtk4::Box::new(Orientation::Horizontal, 6);
        rb.add_css_class("loop-row-box");
        if in_sel {
            rb.add_css_class("in-loop");
        }
        let ord = Label::builder().label(&format!("{}.", idx + 1)).xalign(1.0).build();
        ord.add_css_class("edit-ord");
        ord.set_size_request(20, -1);
        sgs.0.add_widget(&ord);
        rb.append(&ord);

        let badge = Label::builder().label(&m.scene.to_string()).xalign(0.5).build();
        badge.add_css_class("loop-badge");
        badge.add_css_class(&format!("sc-on-{}", m.scene));
        sgs.1.add_widget(&badge);
        rb.append(&badge);

        let rng = Label::builder()
            .label(&format!("{} – {}", fmt_time(st_t), fmt_time(en_t)))
            .xalign(0.5)
            .hexpand(true)
            .build();
        rng.add_css_class("loop-range");
        rb.append(&rng);

        let kind = match (l_start, l_end) {
            (Some(s), Some(e)) if s == idx && e == idx => "single",
            (Some(s), _) if s == idx => "start",
            (_, Some(e)) if e == idx => "end",
            _ => "none",
        };
        let sb = Button::new();
        sb.add_css_class("loop-ab-btn");
        if kind != "none" {
            sb.add_css_class("ab-on");
        }
        sb.set_focusable(false);
        sb.set_focus_on_click(false);
        sgs.2.add_widget(&sb);
        let sic = DrawingArea::new();
        sic.set_content_width(18);
        sic.set_content_height(16);
        sic.set_halign(Align::Center);
        sic.set_valign(Align::Center);
        let k_s = kind.to_string();
        sic.set_draw_func(move |_a, cr, w, h| icons::draw_loop_mark_icon(cr, w as f64, h as f64, &k_s));
        sb.set_child(Some(&sic));
        let app_c = app.clone();
        sb.connect_clicked(move |_| {
            let mut action = None;
            {
                let mut a = app_c.borrow_mut();
                match (a.loop_start_idx, a.loop_end_idx) {
                    (None, _) => {
                        a.loop_start_idx = Some(idx);
                        a.loop_end_idx = None;
                    }
                    (Some(s), None) if s == idx => {
                        a.loop_end_idx = Some(idx);
                        let t0 = if idx == 0 { 0.0 } else { a.markers[idx].time };
                        let t1 = a.markers.get(idx + 1).map(|nm| nm.time).unwrap_or(dur);
                        action = Some((t0, t1));
                    }
                    (Some(s), None) => {
                        let (lo, hi) = if idx < s { (idx, s) } else { (s, idx) };
                        a.loop_start_idx = Some(lo);
                        a.loop_end_idx = Some(hi);
                        let t0 = if lo == 0 { 0.0 } else { a.markers[lo].time };
                        let t1 = a.markers.get(hi + 1).map(|nm| nm.time).unwrap_or(dur);
                        action = Some((t0, t1));
                    }
                    (Some(s), Some(e)) if s == idx && e == idx => {
                        action = None;
                        a.loop_start_idx = None;
                        a.loop_end_idx = None;
                        a.loop_range = None;
                        a.player.clear_ab_loop(true);
                    }
                    (Some(s), Some(_e)) if s == idx => {
                        a.loop_start_idx = None;
                        a.loop_end_idx = None;
                        a.loop_range = None;
                        a.player.clear_ab_loop(true);
                    }
                    (Some(_s), Some(e)) if e == idx => {
                        a.loop_end_idx = None;
                        a.loop_range = None;
                        a.player.clear_ab_loop(true);
                    }
                    (Some(s), Some(_e)) => {
                        let (lo, hi) = if idx < s { (idx, s) } else { (s, idx) };
                        a.loop_start_idx = Some(lo);
                        a.loop_end_idx = Some(hi);
                        let t0 = if lo == 0 { 0.0 } else { a.markers[lo].time };
                        let t1 = a.markers.get(hi + 1).map(|nm| nm.time).unwrap_or(dur);
                        action = Some((t0, t1));
                    }
                }
            }
            if let Some((t0, t1)) = action {
                apply_loop_range(&app_c, t0, t1, true);
            } else {
                {
                    let a = app_c.borrow();
                    update_loop_entries(&a);
                    refresh_loop_btn(&a);
                    refresh_player_widgets(&a);
                }
                rebuild_loop_rows(&app_c);
            }
        });
        rb.append(&sb);
        rows_box.append(&rb);
    }
}

fn recompute_tab_slots(a: &mut App) {
    let Some(ref song) = a.song.clone() else {
        a.tab_slots.clear();
        a.tab_view_sig = None;
        return;
    };
    let Some(ref score) = a.tab_score.clone() else {
        a.tab_slots.clear();
        a.tab_view_sig = None;
        return;
    };
    let cfg = load_songs_cfg(a);
    let tcfg = tab_store::get_song_tabs_cfg(&cfg, &song.slug);
    let p_idx = a.tab_part_idx.min(score.parts.len().saturating_sub(1));
    a.tab_part_idx = p_idx;
    let sig = format!(
        "{:?}|{}|{:.2}|{}|{:?}",
        a.tab_score_key, p_idx, tcfg.offset, tcfg.unroll_repeats, tcfg.sync_anchors
    );
    if a.tab_view_sig.as_deref() == Some(sig.as_str()) && !a.tab_slots.is_empty() {
        if let Some(ref tc) = a.tab_canvas {
            tc.set_state(a.cur_pos, a.loop_range);
        }
        return;
    }
    let slots = gp_parser::compute_slot_timings(&a.tab_base_slots, &tcfg.sync_anchors, tcfg.offset);
    a.tab_slots = slots.clone();
    a.tab_view_sig = Some(sig);
    if let (Some(tc), Some(part)) = (&a.tab_canvas, score.parts.get(p_idx)) {
        tc.set_data(Some(part.clone()), slots, tcfg.unroll_repeats);
        tc.set_state(a.cur_pos, a.loop_range);
    }
}

fn set_tab_status(a: &App, msg: &str) {
    if let Some(ref lbl) = a.tab_status_lbl {
        lbl.set_text(msg);
        lbl.set_visible(!msg.is_empty());
    }
}

fn load_song_tabs_state(a: &mut App, force_reload: bool) {
    let Some(ref song) = a.song.clone() else {
        a.tab_score = None;
        a.tab_score_key = None;
        a.tab_base_slots.clear();
        a.tab_slots.clear();
        return;
    };
    let cfg = load_songs_cfg(a);
    let tcfg = tab_store::get_song_tabs_cfg(&cfg, &song.slug);
    if tcfg.file.is_empty() {
        a.tab_score = None;
        a.tab_score_key = None;
        a.tab_base_slots.clear();
        a.tab_slots.clear();
        set_tab_status(a, "");
        return;
    }
    let tab_path = songs_dir_path().join(&tcfg.file);
    let key = (song.slug.clone(), tab_path.clone(), mtime_secs(&tab_path));
    if !force_reload && a.tab_score_key.as_ref() == Some(&key) && a.tab_score.is_some() {
        recompute_tab_slots(a);
        return;
    }
    if !tab_path.is_file() {
        a.tab_score = None;
        a.tab_score_key = Some(key);
        a.tab_base_slots.clear();
        a.tab_slots.clear();
        set_tab_status(a, &format!("Missing local tab file: {}", tcfg.file));
        return;
    }
    match gp_parser::parse_tab_file(&tab_path) {
        Ok(score) => {
            let slots = gp_parser::build_playback_slots(&score);
            let pref = tab_store::get_preset_tab_part(&cfg, &a.preset_uuid)
                .or(tcfg.default_part)
                .or_else(|| score.parts.iter().find(|p| p.name.to_ascii_lowercase().contains("bass")).map(|p| p.index))
                .unwrap_or(0);
            a.tab_part_idx = pref.min(score.parts.len().saturating_sub(1));
            a.tab_score = Some(score);
            a.tab_score_key = Some(key);
            a.tab_base_slots = slots;
            a.tab_view_sig = None;
            set_tab_status(a, "");
            recompute_tab_slots(a);
        }
        Err(e) => {
            a.tab_score = None;
            a.tab_score_key = Some(key);
            a.tab_base_slots.clear();
            a.tab_slots.clear();
            set_tab_status(a, &format!("Failed to read tab: {}", e));
        }
    }
}

fn refresh_tab_follow_btn(a: &App) {
    let detached = a.tab_canvas.as_ref().map(|tc| !tc.get_auto_follow()).unwrap_or(false);
    if let Some(ref b) = a.tab_follow_btn {
        if detached {
            b.add_css_class("tab-icon-on");
        } else {
            b.remove_css_class("tab-icon-on");
        }
    }
    if let Some(ref i) = a.tab_follow_icon {
        i.queue_draw();
    }
}

fn refresh_tabs_widgets(app: &Rc<RefCell<App>>) {
    let (loaded, score_opt, part_idx, parts_open, settings_open, tcfg, parts_list_opt) = {
        let mut a = app.borrow_mut();
        let cfg = load_songs_cfg(&mut a);
        let tcfg = a
            .song
            .as_ref()
            .map(|s| tab_store::get_song_tabs_cfg(&cfg, &s.slug))
            .unwrap_or_default();
        let loaded = a.tab_score.is_some();
        if let Some(ref sb) = a.tab_setup_box {
            sb.set_visible(!loaded);
        }
        if let Some(ref lb) = a.tab_loaded_box {
            lb.set_visible(loaded);
        }
        if let Some(ref sbox) = a.tab_settings_box {
            sbox.set_visible(loaded && a.tabs_settings_open);
        }
        if let Some(ref pbox) = a.tab_parts_box {
            pbox.set_visible(loaded && a.tab_parts_open);
        }
        if let Some(ref pb) = a.tab_part_btn {
            if a.tab_parts_open {
                pb.add_css_class("tab-on");
            } else {
                pb.remove_css_class("tab-on");
            }
            if let Some(ref sc) = a.tab_score {
                if let Some(pt) = sc.parts.get(a.tab_part_idx) {
                    pb.set_label(&format!("{}. {} {}", pt.index + 1, pt.name, if a.tab_parts_open { "▴" } else { "▾" }));
                }
            }
        }
        if let Some(ref ub) = a.tab_unroll_btn {
            if tcfg.unroll_repeats {
                ub.add_css_class("tab-on");
            } else {
                ub.remove_css_class("tab-on");
            }
        }
        if let Some(ref oe) = a.tab_offset_entry {
            if RootExt::focus(&a.win).as_ref().map(|w| !is_descendant(Some(w), Some(oe.upcast_ref()))).unwrap_or(true) {
                oe.set_text(&fmt_offset(tcfg.offset));
            }
        }
        if let Some(ref ue) = a.tab_url_entry {
            if RootExt::focus(&a.win).as_ref().map(|w| !is_descendant(Some(w), Some(ue.upcast_ref()))).unwrap_or(true) {
                ue.set_text(&tcfg.songsterr_url);
            }
        }
        if let Some(ref use_e) = a.tab_url_setup_entry {
            if RootExt::focus(&a.win).as_ref().map(|w| !is_descendant(Some(w), Some(use_e.upcast_ref()))).unwrap_or(true) {
                use_e.set_text(&tcfg.songsterr_url);
            }
        }
        let has_url = !tcfg.songsterr_url.trim().is_empty();
        if let Some(ref b) = a.tab_open_url_btn {
            b.set_sensitive(has_url);
        }
        if let Some(ref b) = a.tab_setup_open_btn {
            b.set_sensitive(has_url);
        }
        if let Some(ref sb) = a.tab_settings_btn {
            if a.tabs_settings_open {
                sb.add_css_class("tab-icon-on");
            } else {
                sb.remove_css_class("tab-icon-on");
            }
        }
        if let Some(ref si) = a.tab_settings_icon {
            si.queue_draw();
        }
        refresh_tab_follow_btn(&a);
        (
            loaded,
            a.tab_score.clone(),
            a.tab_part_idx,
            a.tab_parts_open,
            a.tabs_settings_open,
            tcfg,
            a.tab_parts_list.clone(),
        )
    };

    if loaded && parts_open {
        if let (Some(list), Some(sc)) = (parts_list_opt, score_opt) {
            clear_box(&list);
            for pt in &sc.parts {
                let ib = Button::new();
                ib.add_css_class("tab-part-item");
                if pt.index == part_idx {
                    ib.add_css_class("tab-part-active");
                }
                ib.set_focusable(false);
                ib.set_focus_on_click(false);
                let row = gtk4::Box::new(Orientation::Horizontal, 6);
                let nm = Label::builder().label(&format!("{}. {}", pt.index + 1, pt.name)).xalign(0.0).hexpand(true).build();
                row.append(&nm);
                if pt.is_fretted && !pt.tuning_labels.is_empty() {
                    let meta = Label::builder().label(&gp_parser::format_tuning_short(&pt.tuning_labels)).build();
                    meta.add_css_class("tab-part-meta");
                    row.append(&meta);
                }
                ib.set_child(Some(&row));
                let app_c = app.clone();
                let pi = pt.index;
                ib.connect_clicked(move |_| {
                    {
                        let mut a = app_c.borrow_mut();
                        a.tab_part_idx = pi;
                        a.tab_parts_open = false;
                        if !a.preset_uuid.is_empty() {
                            let _ = tab_store::save_preset_tab_part(&songs_file_path(), &a.preset_uuid, pi);
                        }
                        if let Some(ref s) = a.song.clone() {
                            let cfg = load_songs_cfg(&mut a);
                            let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
                            tc.default_part = Some(pi);
                            let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
                        }
                        invalidate_songs_cache(&mut a);
                        recompute_tab_slots(&mut a);
                    }
                    refresh_tabs_widgets(&app_c);
                });
                list.append(&ib);
            }
        }
    }

    if loaded && settings_open {
        let abox_opt = app.borrow().tab_anchors_box.clone();
        if let Some(abox) = abox_opt {
            clear_box(&abox);
            if tcfg.sync_anchors.is_empty() {
                let empty = Label::builder().label("No sync anchors yet").xalign(0.5).hexpand(true).build();
                empty.add_css_class("edit-empty");
                abox.append(&empty);
            } else {
                for (i, anc) in tcfg.sync_anchors.iter().enumerate() {
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    let lbl = Label::builder()
                        .label(&format!("Bar {}{}", anc.bar, if anc.pass > 1 { format!(" (pass {})", anc.pass) } else { String::new() }))
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    lbl.add_css_class("tab-anchor-bar");
                    row.append(&lbl);
                    let tl = Label::builder().label(&fmt_time_cs(anc.time)).build();
                    tl.add_css_class("tcode");
                    row.append(&tl);
                    let del = Button::with_label("×");
                    del.add_css_class("edit-del");
                    del.set_focusable(false);
                    del.set_focus_on_click(false);
                    let app_d = app.clone();
                    del.connect_clicked(move |_| {
                        {
                            let mut a = app_d.borrow_mut();
                            if let Some(ref s) = a.song.clone() {
                                let cfg = load_songs_cfg(&mut a);
                                let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
                                if i < tc.sync_anchors.len() {
                                    tc.sync_anchors.remove(i);
                                    let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
                                    invalidate_songs_cache(&mut a);
                                    recompute_tab_slots(&mut a);
                                }
                            }
                        }
                        refresh_tabs_widgets(&app_d);
                    });
                    row.append(&del);
                    abox.append(&row);
                }
            }
        }
    }
}

fn open_tab_file_dialog(app: &Rc<RefCell<App>>) {
    let win = app.borrow().win.clone();
    let dialog = FileDialog::builder().title("Choose Guitar Pro Tab File").build();
    let filter = FileFilter::new();
    filter.set_name(Some("Guitar Pro (*.gp, *.gpx, *.gp5, *.gp4, *.gp3)"));
    for ext in tab_store::SUPPORTED_TAB_EXTS {
        filter.add_pattern(&format!("*.{}", ext));
        filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    let filters = gio::ListStore::new::<FileFilter>();
    filters.append(&filter);
    dialog.set_filters(Some(&filters));
    let app_c = app.clone();
    dialog.open(Some(&win), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                let err_opt = {
                    let mut a = app_c.borrow_mut();
                    if let Some(ref s) = a.song.clone() {
                        match tab_store::import_tab_file(&songs_dir_path(), &s.slug, &path) {
                            Ok(rel) => {
                                let cfg = load_songs_cfg(&mut a);
                                let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
                                tc.file = rel;
                                let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
                                invalidate_songs_cache(&mut a);
                                load_song_tabs_state(&mut a, true);
                                None
                            }
                            Err(e) => Some(format!("Could not import tab: {}", e)),
                        }
                    } else {
                        None
                    }
                };
                if let Some(msg) = err_opt {
                    set_tab_status(&app_c.borrow(), &msg);
                }
                refresh_tabs_widgets(&app_c);
                update_window_geometry(&app_c);
            }
        }
    });
}

fn set_tabs_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().edit_open {
            set_edit_open(app, false);
        }
        {
            let mut a = app.borrow_mut();
            a.tabs_open = true;
            load_song_tabs_state(&mut a, false);
        }
        refresh_tabs_widgets(app);
        {
            let mut a = app.borrow_mut();
            let snap = a.player.snapshot();
            let live_pos = match (snap.playing, snap.pos_mono) {
                (true, Some(m)) => snap.pos + m.elapsed().as_secs_f64().clamp(0.0, 0.25),
                _ => snap.pos,
            };
            snap_tab_clock(&mut a, Some(live_pos));
            refresh_tab_canvas_pos(&a, snap.playing);
        }
        ensure_tab_anim(app);
    } else {
        stop_nudge_repeat(app);
        let mut a = app.borrow_mut();
        a.anim_active = false;
        a.tabs_open = false;
        a.tabs_settings_open = false;
        a.tab_parts_open = false;
        if let Some(ref b) = a.tab_settings_box {
            b.set_visible(false);
        }
        if let Some(ref b) = a.tab_parts_box {
            b.set_visible(false);
        }
        if let Some(fw) = RootExt::focus(&a.win) {
            if is_descendant(Some(&fw), a.tabs_drawer.as_ref().map(|d| d.upcast_ref::<Widget>())) {
                RootExt::set_focus(&a.win, None::<&Widget>);
            }
        }
    }
    {
        let a = app.borrow();
        if let Some(ref d) = a.tabs_drawer {
            d.set_visible(open);
        }
        if let Some(ref b) = a.tabs_btn {
            if open {
                b.add_css_class("tabs-on");
            } else {
                b.remove_css_class("tabs-on");
            }
        }
        if let Some(ref i) = a.tabs_icon {
            i.queue_draw();
        }
    }
    update_window_geometry(app);
}

fn commit_tab_url(app: &Rc<RefCell<App>>, text: &str) {
    let url = text.trim().to_string();
    let changed = {
        let mut a = app.borrow_mut();
        let Some(ref s) = a.song.clone() else {
            return;
        };
        let cfg = load_songs_cfg(&mut a);
        let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
        if tc.songsterr_url == url {
            false
        } else {
            tc.songsterr_url = url;
            let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
            invalidate_songs_cache(&mut a);
            true
        }
    };
    if changed {
        refresh_tabs_widgets(app);
    }
}

fn commit_tab_offset(app: &Rc<RefCell<App>>, text: &str) {
    let Some(off) = parse_offset(text) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        let Some(ref s) = a.song.clone() else {
            return;
        };
        let cfg = load_songs_cfg(&mut a);
        let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
        if (tc.offset - off).abs() < 1e-4 {
            return;
        }
        tc.offset = off;
        let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
        invalidate_songs_cache(&mut a);
        recompute_tab_slots(&mut a);
    }
    refresh_tabs_widgets(app);
}

fn nudge_tab_offset(app: &Rc<RefCell<App>>, delta: f64) {
    let new_off = {
        let mut a = app.borrow_mut();
        let Some(ref s) = a.song.clone() else {
            return;
        };
        let cfg = load_songs_cfg(&mut a);
        let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
        let off = ((tc.offset + delta).clamp(-600.0, 600.0) * 100.0).round() / 100.0;
        tc.offset = off;
        let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
        invalidate_songs_cache(&mut a);
        recompute_tab_slots(&mut a);
        off
    };
    if let Some(ref oe) = app.borrow().tab_offset_entry {
        oe.set_text(&fmt_offset(new_off));
    }
}

fn toggle_play(app: &Rc<RefCell<App>>) {
    let playing = {
        let mut a = app.borrow_mut();
        a.player.toggle_play();
        let snap = a.player.snapshot();
        a.cur_playing = snap.playing;
        a.cur_pos = snap.pos;
        if a.cur_playing {
            let p = a.cur_pos;
            snap_tab_clock(&mut a, Some(p));
        } else {
            a.anim_active = false;
        }
        refresh_player_widgets(&a);
        a.cur_playing
    };
    if playing {
        ensure_tab_anim(app);
        maybe_auto_switch(app, true);
    }
}

fn seek_by(app: &Rc<RefCell<App>>, delta: f64) {
    let target = {
        let mut a = app.borrow_mut();
        let dur = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        let t = (a.cur_pos + delta).clamp(0.0, if dur > 0.0 { (dur - 0.1).max(0.0) } else { 36000.0 });
        if let Some((la, lb)) = a.loop_range {
            if t < la - 0.5 || t > lb + 0.5 {
                drop(a);
                reset_loop_full(app);
                let mut a2 = app.borrow_mut();
                a2.cur_pos = t;
                snap_tab_clock(&mut a2, Some(t));
                a2.player.seek(t);
                if let Some(ref tc) = a2.tab_canvas {
                    tc.set_auto_follow(true);
                    refresh_tab_follow_btn(&a2);
                }
                refresh_player_widgets(&a2);
                maybe_auto_switch(app, true);
                return;
            }
        }
        a.cur_pos = t;
        snap_tab_clock(&mut a, Some(t));
        a.player.seek(t);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
        }
        refresh_player_widgets(&a);
        t
    };
    let _ = target;
    maybe_auto_switch(app, true);
}

fn jump_marker(app: &Rc<RefCell<App>>, delta: i32) {
    let target_opt = {
        let a = app.borrow();
        let pos = a.cur_pos;
        let grace = if a.cur_playing { 2.0 } else { 0.5 };
        if a.markers.is_empty() {
            if let Some((la, lb)) = a.loop_range {
                Some(if delta > 0 { lb } else { la })
            } else {
                None
            }
        } else if delta > 0 {
            a.markers.iter().find(|m| m.time > pos + 0.25).map(|m| m.time)
        } else {
            let mut prev = None;
            for m in &a.markers {
                if m.time < pos - grace {
                    prev = Some(m.time);
                } else {
                    break;
                }
            }
            Some(prev.unwrap_or(a.markers[0].time))
        }
    };
    if let Some(t) = target_opt {
        {
            let mut a = app.borrow_mut();
            a.cur_pos = t;
            snap_tab_clock(&mut a, Some(t));
            a.player.seek(t);
            if let Some(ref tc) = a.tab_canvas {
                tc.set_auto_follow(true);
                refresh_tab_follow_btn(&a);
            }
            refresh_player_widgets(&a);
        }
        maybe_auto_switch(app, true);
    }
}

fn adjust_volume(app: &Rc<RefCell<App>>, delta: f64) {
    let (scale_opt, new_v, player) = {
        let a = app.borrow();
        (a.vol_scale.clone(), (a.player.volume() + delta).round().clamp(0.0, 100.0), a.player.clone())
    };
    if let Some(sc) = scale_opt {
        sc.set_value(new_v);
    } else {
        player.set_volume(new_v);
    }
}

fn toggle_mute(app: &Rc<RefCell<App>>) {
    let a = app.borrow();
    a.player.toggle_mute();
    if let Some(ref vb) = a.vol_box {
        if a.player.muted() || a.player.volume() <= 0.5 {
            vb.add_css_class("vol-muted");
        } else {
            vb.remove_css_class("vol-muted");
        }
    }
    if let Some(ref vi) = a.vol_icon {
        vi.queue_draw();
    }
}

fn cycle_mode(app: &Rc<RefCell<App>>, delta: i32) {
    let mut a = app.borrow_mut();
    let Some(ref s) = a.song else {
        return;
    };
    let avail: Vec<&str> = ALL_TRACK_MODES
        .iter()
        .copied()
        .filter(|m| s.tracks.contains_key(*m))
        .collect();
    if avail.len() <= 1 {
        return;
    }
    let idx = avail.iter().position(|m| *m == a.cur_mode.as_str()).unwrap_or(0) as i32;
    let nxt = avail[(idx + delta).rem_euclid(avail.len() as i32) as usize];
    if nxt != "full" {
        a.mix_inst = nxt.strip_prefix("no_").unwrap_or(nxt).to_string();
    }
    a.player.set_mode(nxt);
    a.cur_mode = nxt.to_string();
    refresh_player_widgets(&a);
}

fn toggle_auto(app: &Rc<RefCell<App>>) {
    let force_sw = {
        let mut a = app.borrow_mut();
        if a.markers.is_empty() {
            return;
        }
        a.auto_switch = !a.auto_switch;
        save_current_prefs(&a);
        if !a.auto_switch {
            a.auto_last_key = None;
        }
        refresh_player_widgets(&a);
        a.auto_switch
    };
    if force_sw {
        maybe_auto_switch(app, true);
    }
}

fn ensure_timer(app: &Rc<RefCell<App>>) {
    if app.borrow().tick_id.is_some() {
        return;
    }
    let app_c = app.clone();
    let tid = glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let (playing, open_tabs) = {
            let mut a = app_c.borrow_mut();
            if a.song.is_none() {
                a.tick_id = None;
                return ControlFlow::Break;
            }
            if a.dragging {
                refresh_player_widgets(&a);
                return ControlFlow::Continue;
            }
            let was_playing = a.cur_playing;
            let snap = a.player.snapshot();
            a.cur_playing = snap.playing;
            a.cur_pos = snap.pos;
            if snap.duration > 0.0 {
                a.cur_dur = snap.duration;
            }
            a.cur_mode = snap.mode;
            if snap.playing && !was_playing {
                snap_tab_clock(&mut a, Some(snap.pos));
            } else if !snap.playing {
                a.tab_smooth_pos = snap.pos;
            }
            refresh_player_widgets(&a);
            (snap.playing, a.tabs_open)
        };
        maybe_auto_switch(&app_c, false);
        if playing && open_tabs {
            ensure_tab_anim(&app_c);
        } else if !playing {
            app_c.borrow_mut().anim_active = false;
        }
        ControlFlow::Continue
    });
    app.borrow_mut().tick_id = Some(tid);
}

fn build_player(app: &Rc<RefCell<App>>, song: &SongInfo) -> Overlay {
    let player = app.borrow().player.clone();
    player.load_song(&song.slug, song.tracks.clone(), song.duration);
    {
        let mut a = app.borrow_mut();
        let snap = player.snapshot();
        a.cur_dur = song.duration;
        a.cur_pos = snap.pos;
        a.cur_playing = snap.playing;
        a.cur_mode = snap.mode;
    }

    let panel = gtk4::Box::new(Orientation::Vertical, 6);
    panel.add_css_class("player");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    // Row 1: Single-line 9-icon Audio Mix bar
    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    seg.add_css_class("seg-group");
    seg.set_hexpand(true);
    let mut mode_btns = BTreeMap::new();
    let mut mode_icons = BTreeMap::new();
    for &mk in ALL_TRACK_MODES {
        if matches!(mk, "no_bass" | "no_guitar" | "no_vocals" | "no_drums") {
            let sep = gtk4::Box::new(Orientation::Horizontal, 0);
            sep.add_css_class("seg-sep");
            seg.append(&sep);
        }
        let b = Button::new();
        b.add_css_class("seg-btn");
        b.add_css_class("seg-mix");
        b.set_hexpand(true);
        b.set_focusable(false);
        b.set_focus_on_click(false);
        b.set_sensitive(song.tracks.contains_key(mk));
        if mk == app.borrow().cur_mode {
            b.add_css_class("seg-on");
        }
        let icon = DrawingArea::new();
        icon.set_content_width(24);
        icon.set_content_height(18);
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        let app_i = app.clone();
        let mk_s = mk.to_string();
        icon.set_draw_func(move |_da, cr, w, h| {
            let a = app_i.borrow();
            let active = a.cur_mode == mk_s;
            let en = a.mode_btns.get(&mk_s).map(|bt| bt.is_sensitive()).unwrap_or(true);
            icons::draw_mix_icon(cr, w as f64, h as f64, &mk_s, active, en);
        });
        b.set_child(Some(&icon));
        let app_m = app.clone();
        let mk_m = mk.to_string();
        let has_t = song.tracks.contains_key(mk);
        b.connect_clicked(move |_| {
            if !has_t {
                return;
            }
            let mut a = app_m.borrow_mut();
            if mk_m != "full" {
                a.mix_inst = mk_m.strip_prefix("no_").unwrap_or(&mk_m).to_string();
            }
            a.player.set_mode(&mk_m);
            a.cur_mode = mk_m.clone();
            refresh_player_widgets(&a);
        });
        seg.append(&b);
        mode_btns.insert(mk.to_string(), b);
        mode_icons.insert(mk.to_string(), icon);
    }
    panel.append(&seg);

    // Row 2: Interactive Cairo timeline
    let timeline = DrawingArea::new();
    timeline.set_content_height(22);
    timeline.set_hexpand(true);
    let app_tl = app.clone();
    timeline.set_draw_func(move |_da, cr, w, _h| draw_timeline(cr, w as f64, &app_tl.borrow()));

    let drag = GestureDrag::new();
    drag.set_button(1);
    let (app_db, tl_db) = (app.clone(), timeline.clone());
    drag.connect_drag_begin(move |_g, sx, _sy| {
        let mut a = app_db.borrow_mut();
        a.dragging = true;
        a.drag_start_x = sx;
        a.cur_pos = x_to_time(&a, &tl_db, sx);
        refresh_player_widgets(&a);
    });
    let (app_du, tl_du) = (app.clone(), timeline.clone());
    drag.connect_drag_update(move |_g, ox, _oy| {
        let mut a = app_du.borrow_mut();
        if !a.dragging {
            return;
        }
        let x = a.drag_start_x + ox;
        a.hover_x = Some(x.clamp(TIMELINE_PAD, (tl_du.width() as f64 - TIMELINE_PAD).max(TIMELINE_PAD)));
        a.cur_pos = x_to_time(&a, &tl_du, x);
        refresh_player_widgets(&a);
    });
    let (app_de, tl_de) = (app.clone(), timeline.clone());
    drag.connect_drag_end(move |_g, ox, _oy| {
        let target = {
            let mut a = app_de.borrow_mut();
            if !a.dragging {
                return;
            }
            a.dragging = false;
            let ex = a.drag_start_x + ox;
            if ex < 0.0 || ex > tl_de.width() as f64 {
                a.hover_x = None;
            }
            x_to_time(&a, &tl_de, ex)
        };
        if let Some((la, lb)) = app_de.borrow().loop_range {
            if target < la - 0.5 || target > lb + 0.5 {
                reset_loop_full(&app_de);
            }
        }
        {
            let mut a = app_de.borrow_mut();
            a.cur_pos = target;
            snap_tab_clock(&mut a, Some(target));
            a.player.seek(target);
            if let Some(ref tc) = a.tab_canvas {
                tc.set_auto_follow(true);
                refresh_tab_follow_btn(&a);
            }
            refresh_player_widgets(&a);
        }
        maybe_auto_switch(&app_de, true);
    });
    let app_dc = app.clone();
    drag.connect_cancel(move |_g, _s| {
        app_dc.borrow_mut().dragging = false;
    });
    timeline.add_controller(drag);

    let mot = EventControllerMotion::new();
    let app_mm = app.clone();
    mot.connect_motion(move |_c, x, _y| {
        let mut a = app_mm.borrow_mut();
        a.hover_x = Some(x);
        refresh_player_widgets(&a);
    });
    let app_ml = app.clone();
    mot.connect_leave(move |_c| {
        let mut a = app_ml.borrow_mut();
        a.hover_x = None;
        refresh_player_widgets(&a);
    });
    timeline.add_controller(mot);
    panel.append(&timeline);

    // Row 3: Timestamps
    let meta = gtk4::Box::new(Orientation::Horizontal, 6);
    let time_cur = Label::builder().label("0:00").xalign(0.0).hexpand(true).build();
    time_cur.add_css_class("tcode");
    let time_tot = Label::builder().label(&fmt_time(song.duration)).xalign(1.0).build();
    time_tot.add_css_class("tcode");
    meta.append(&time_cur);
    meta.append(&time_tot);
    panel.append(&meta);

    // Row 4: Controls ([Vol+Slider+%] [Auto] [BIAS] | [|◀] [◀◀] [▶] [▶▶] [▶|] | [Edit] [Loop] [Tabs])
    let controls = CenterBox::new();
    let left_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);

    let vol_box = gtk4::Box::new(Orientation::Horizontal, 6);
    vol_box.add_css_class("vol-box");
    vol_box.set_valign(Align::Center);
    vol_box.set_margin_end(3);
    if player.muted() || player.volume() <= 0.5 {
        vol_box.add_css_class("vol-muted");
    }

    let vol_btn = Button::new();
    vol_btn.add_css_class("vol-btn");
    vol_btn.set_focusable(false);
    vol_btn.set_focus_on_click(false);
    let vol_icon = DrawingArea::new();
    vol_icon.set_content_width(18);
    vol_icon.set_content_height(16);
    vol_icon.set_halign(Align::Center);
    vol_icon.set_valign(Align::Center);
    let app_vi = app.clone();
    vol_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_vi.borrow();
        icons::draw_vol_icon(cr, w as f64, h as f64, a.player.volume(), a.player.muted());
    });
    vol_btn.set_child(Some(&vol_icon));
    let app_vc = app.clone();
    vol_btn.connect_clicked(move |_| toggle_mute(&app_vc));

    let vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    vol_scale.add_css_class("vol-scale");
    vol_scale.set_size_request(92, -1);
    vol_scale.set_valign(Align::Center);
    vol_scale.set_value(player.volume());
    vol_scale.set_focusable(false);
    let vol_pct = Label::builder().label(&format!("{}%", player.volume().round() as i32)).xalign(1.0).build();
    vol_pct.add_css_class("vol-pct");
    vol_pct.set_width_chars(4);
    let (app_vv, vp_c, vb_c) = (app.clone(), vol_pct.clone(), vol_box.clone());
    vol_scale.connect_value_changed(move |sc| {
        let v = sc.value();
        let a = app_vv.borrow();
        a.player.set_volume(v);
        vp_c.set_text(&format!("{}%", v.round() as i32));
        if a.player.muted() && v > 0.5 {
            a.player.set_mute(false);
        }
        if a.player.muted() || v <= 0.5 {
            vb_c.add_css_class("vol-muted");
        } else {
            vb_c.remove_css_class("vol-muted");
        }
        if let Some(ref vi) = a.vol_icon {
            vi.queue_draw();
        }
    });

    vol_box.append(&vol_btn);
    vol_box.append(&vol_scale);
    vol_box.append(&vol_pct);
    let vol_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_vs = app.clone();
    vol_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_volume(&app_vs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    vol_box.add_controller(vol_sc);
    left_ctrls.append(&vol_box);

    let auto_btn = Button::new();
    auto_btn.add_css_class("auto-btn");
    auto_btn.set_focusable(false);
    auto_btn.set_focus_on_click(false);
    auto_btn.set_visible(!app.borrow().markers.is_empty());
    let auto_icon = DrawingArea::new();
    auto_icon.set_content_width(18);
    auto_icon.set_content_height(16);
    auto_icon.set_halign(Align::Center);
    auto_icon.set_valign(Align::Center);
    let app_ai = app.clone();
    auto_icon.set_draw_func(move |_da, cr, w, h| {
        let act = app_ai.borrow().auto_switch;
        icons::draw_auto_icon(cr, w as f64, h as f64, act);
    });
    auto_btn.set_child(Some(&auto_icon));
    let app_ac = app.clone();
    auto_btn.connect_clicked(move |_| toggle_auto(&app_ac));
    left_ctrls.append(&auto_btn);

    let bias_btn = Button::new();
    bias_btn.add_css_class("bias-btn");
    bias_btn.set_valign(Align::Center);
    bias_btn.set_focusable(false);
    bias_btn.set_focus_on_click(false);
    let bias_icon = DrawingArea::new();
    bias_icon.set_content_width(18);
    bias_icon.set_content_height(16);
    bias_icon.set_halign(Align::Center);
    bias_icon.set_valign(Align::Center);
    let app_bi = app.clone();
    bias_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_bi.borrow();
        icons::draw_bias_icon(
            cr,
            w as f64,
            h as f64,
            a.bias_state == BiasWinState::Visible,
            a.bias_state == BiasWinState::Hidden,
            a.bias_launching,
        );
    });
    bias_btn.set_child(Some(&bias_icon));
    let app_bb = app.clone();
    bias_btn.connect_clicked(move |_| {
        let st = {
            let mut a = app_bb.borrow_mut();
            let s = a.bias_state;
            if s == BiasWinState::Stopped {
                a.bias_launching = true;
                refresh_bias_btn(&a);
            }
            s
        };
        std::thread::spawn(move || match st {
            BiasWinState::Stopped => hypr::launch_bias_fx2(),
            BiasWinState::Visible => hypr::hide_bias_fx2(),
            BiasWinState::Hidden => hypr::show_bias_fx2(),
        });
    });
    left_ctrls.append(&bias_btn);

    let mid_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    mid_ctrls.set_halign(Align::Center);

    let make_btn = |cls: &str, draw_fn: Box<dyn Fn(&Context, f64, f64)>, on_click: Box<dyn Fn()>| -> (Button, DrawingArea) {
        let b = Button::new();
        b.add_css_class(cls);
        b.set_focusable(false);
        b.set_focus_on_click(false);
        let ic = DrawingArea::new();
        ic.set_content_width(18);
        ic.set_content_height(16);
        ic.set_halign(Align::Center);
        ic.set_valign(Align::Center);
        ic.set_draw_func(move |_da, cr, w, h| draw_fn(cr, w as f64, h as f64));
        b.set_child(Some(&ic));
        b.connect_clicked(move |_| on_click());
        (b, ic)
    };

    let app_prev = app.clone();
    let (prev_btn, _) = make_btn("step-btn", Box::new(|cr, w, h| icons::draw_step_icon(cr, w, h, -1)), Box::new(move || jump_marker(&app_prev, -1)));
    let app_rew = app.clone();
    let (rew_btn, _) = make_btn("step-btn", Box::new(|cr, w, h| icons::draw_seek_icon(cr, w, h, -1)), Box::new(move || seek_by(&app_rew, -SEEK_STEP)));
    let app_pi = app.clone();
    let app_pc = app.clone();
    let (play_btn, play_icon) = make_btn("play-btn", Box::new(move |cr, w, h| icons::draw_play_icon(cr, w, h, app_pi.borrow().cur_playing)), Box::new(move || toggle_play(&app_pc)));
    let app_fwd = app.clone();
    let (fwd_btn, _) = make_btn("step-btn", Box::new(|cr, w, h| icons::draw_seek_icon(cr, w, h, 1)), Box::new(move || seek_by(&app_fwd, SEEK_STEP)));
    let app_next = app.clone();
    let (next_btn, _) = make_btn("step-btn", Box::new(|cr, w, h| icons::draw_step_icon(cr, w, h, 1)), Box::new(move || jump_marker(&app_next, 1)));
    for b in [&prev_btn, &rew_btn, &play_btn, &fwd_btn, &next_btn] {
        mid_ctrls.append(b);
    }

    let right_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    let app_ei = app.clone();
    let app_ec = app.clone();
    let (edit_btn, edit_icon) = make_btn("edit-btn", Box::new(move |cr, w, h| icons::draw_edit_icon(cr, w, h, app_ei.borrow().edit_open)), Box::new(move || {
        let op = !app_ec.borrow().edit_open;
        set_edit_open(&app_ec, op);
    }));
    let app_li = app.clone();
    let app_lc = app.clone();
    let (loop_btn, loop_icon) = make_btn("loop-btn", Box::new(move |cr, w, h| {
        let a = app_li.borrow();
        icons::draw_loop_icon(cr, w, h, a.loop_open || a.loop_range.is_some());
    }), Box::new(move || {
        let op = !app_lc.borrow().loop_open;
        set_loop_open(&app_lc, op);
    }));
    let app_ti = app.clone();
    let app_tc = app.clone();
    let (tabs_btn, tabs_icon) = make_btn("tabs-btn", Box::new(move |cr, w, h| icons::draw_tabs_icon(cr, w, h, app_ti.borrow().tabs_open)), Box::new(move || {
        let op = !app_tc.borrow().tabs_open;
        set_tabs_open(&app_tc, op);
    }));
    right_ctrls.append(&edit_btn);
    right_ctrls.append(&loop_btn);
    right_ctrls.append(&tabs_btn);

    controls.set_start_widget(Some(&left_ctrls));
    controls.set_center_widget(Some(&mid_ctrls));
    controls.set_end_widget(Some(&right_ctrls));
    panel.append(&controls);

    // Edit drawer (15 rows before scrolling)
    let edit_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    edit_drawer.add_css_class("edit-drawer");
    edit_drawer.set_visible(false);
    let sg_ord = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_sc = SizeGroup::new(SizeGroupMode::Horizontal);
    let sg_del = SizeGroup::new(SizeGroupMode::Horizontal);
    let ehdr = gtk4::Box::new(Orientation::Horizontal, 5);
    ehdr.set_margin_end(12);
    let o_h = Label::builder().label("#").xalign(1.0).build();
    o_h.add_css_class("edit-hdr");
    o_h.set_size_request(20, -1);
    sg_ord.add_widget(&o_h);
    ehdr.append(&o_h);
    let s_h = Label::builder().label("SCENE").xalign(0.5).build();
    s_h.add_css_class("edit-hdr");
    s_h.set_size_request(90, -1);
    sg_sc.add_widget(&s_h);
    ehdr.append(&s_h);
    let t_h = Label::builder().label("TIME").xalign(0.5).hexpand(true).build();
    t_h.add_css_class("edit-hdr");
    ehdr.append(&t_h);
    let dsp = gtk4::Box::new(Orientation::Horizontal, 0);
    dsp.set_size_request(22, -1);
    sg_del.add_widget(&dsp);
    ehdr.append(&dsp);
    edit_drawer.append(&ehdr);
    let edit_scroll = ScrolledWindow::new();
    edit_scroll.add_css_class("edit-scroll");
    edit_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    edit_scroll.set_overlay_scrolling(true);
    edit_scroll.set_kinetic_scrolling(false);
    edit_scroll.set_propagate_natural_height(true);
    edit_scroll.set_max_content_height(460);
    edit_scroll.set_focusable(false);
    let edit_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    edit_rows_box.set_margin_end(12);
    edit_scroll.set_child(Some(&edit_rows_box));
    edit_drawer.append(&edit_scroll);
    let add_btn = Button::with_label("+");
    add_btn.add_css_class("edit-add");
    add_btn.set_focusable(false);
    add_btn.set_focus_on_click(false);
    let app_add = app.clone();
    add_btn.connect_clicked(move |_| {
        let mut ms = app_add.borrow().markers.clone();
        let cur = (app_add.borrow().cur_pos * 100.0).round() / 100.0;
        ms.push(Marker {
            time: cur,
            scene: 1,
            label: "Scene 1".to_string(),
        });
        apply_markers(&app_add, ms, true);
    });
    edit_drawer.append(&add_btn);
    panel.append(&edit_drawer);

    // Tabs drawer
    let tabs_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    tabs_drawer.add_css_class("tabs-drawer");
    tabs_drawer.set_visible(false);
    let tab_status_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    tab_status_lbl.add_css_class("tab-status");
    tab_status_lbl.set_visible(false);
    tabs_drawer.append(&tab_status_lbl);

    let tab_setup_box = gtk4::Box::new(Orientation::Vertical, 6);
    let su_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_url_setup_entry = Entry::new();
    tab_url_setup_entry.add_css_class("tab-setup-entry");
    tab_url_setup_entry.set_placeholder_text(Some("Songsterr URL (optional)"));
    tab_url_setup_entry.set_hexpand(true);
    let app_su = app.clone();
    tab_url_setup_entry.connect_activate(move |e| {
        commit_tab_url(&app_su, &e.text());
        RootExt::set_focus(&app_su.borrow().win, None::<&Widget>);
    });
    su_row.append(&tab_url_setup_entry);
    let setup_open_btn = Button::new();
    setup_open_btn.add_css_class("tab-icon-btn");
    setup_open_btn.set_focusable(false);
    setup_open_btn.set_focus_on_click(false);
    let su_oi = DrawingArea::new();
    su_oi.set_content_width(16);
    su_oi.set_content_height(16);
    let so_c = setup_open_btn.clone();
    su_oi.set_draw_func(move |_da, cr, w, h| icons::draw_extlink_icon(cr, w as f64, h as f64, so_c.is_sensitive()));
    setup_open_btn.set_child(Some(&su_oi));
    let app_so = app.clone();
    setup_open_btn.connect_clicked(move |_| {
        let url = {
            let mut a = app_so.borrow_mut();
            let s = a.song.as_ref().map(|x| x.slug.clone()).unwrap_or_default();
            let c = load_songs_cfg(&mut a);
            tab_store::get_song_tabs_cfg(&c, &s).songsterr_url
        };
        if !url.is_empty() {
            let _ = std::process::Command::new("xdg-open").arg(url).spawn();
        }
    });
    su_row.append(&setup_open_btn);
    tab_setup_box.append(&su_row);
    let import_btn = Button::with_label("Choose .gp file");
    import_btn.add_css_class("tab-import-btn");
    import_btn.set_focusable(false);
    import_btn.set_focus_on_click(false);
    let app_imp = app.clone();
    import_btn.connect_clicked(move |_| open_tab_file_dialog(&app_imp));
    tab_setup_box.append(&import_btn);
    tabs_drawer.append(&tab_setup_box);

    let tab_loaded_box = gtk4::Box::new(Orientation::Vertical, 6);
    let tab_toolbar = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_part_btn = Button::with_label("Part ▾");
    tab_part_btn.add_css_class("tab-part-btn");
    tab_part_btn.set_focusable(false);
    tab_part_btn.set_focus_on_click(false);
    let app_ptb = app.clone();
    tab_part_btn.connect_clicked(move |_| {
        let open_now = {
            let mut a = app_ptb.borrow_mut();
            a.tab_parts_open = !a.tab_parts_open;
            if a.tab_parts_open {
                a.tabs_settings_open = false;
            }
            a.tab_parts_open
        };
        if open_now && app_ptb.borrow().app_settings_open {
            set_app_settings_open(&app_ptb, false);
        }
        refresh_tabs_widgets(&app_ptb);
    });
    tab_toolbar.append(&tab_part_btn);
    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    tab_toolbar.append(&spacer);

    let tab_follow_btn = Button::new();
    tab_follow_btn.add_css_class("tab-icon-btn");
    tab_follow_btn.set_focusable(false);
    tab_follow_btn.set_focus_on_click(false);
    let tab_follow_icon = DrawingArea::new();
    tab_follow_icon.set_content_width(16);
    tab_follow_icon.set_content_height(16);
    let app_fi = app.clone();
    tab_follow_icon.set_draw_func(move |_da, cr, w, h| {
        let det = app_fi.borrow().tab_canvas.as_ref().map(|tc| !tc.get_auto_follow()).unwrap_or(false);
        icons::draw_follow_icon(cr, w as f64, h as f64, det);
    });
    tab_follow_btn.set_child(Some(&tab_follow_icon));
    let app_fc = app.clone();
    tab_follow_btn.connect_clicked(move |_| {
        let a = app_fc.borrow();
        if let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
        }
    });
    tab_toolbar.append(&tab_follow_btn);

    let tab_open_url_btn = Button::new();
    tab_open_url_btn.add_css_class("tab-icon-btn");
    tab_open_url_btn.set_focusable(false);
    tab_open_url_btn.set_focus_on_click(false);
    let tou_i = DrawingArea::new();
    tou_i.set_content_width(16);
    tou_i.set_content_height(16);
    let tou_c = tab_open_url_btn.clone();
    tou_i.set_draw_func(move |_da, cr, w, h| icons::draw_extlink_icon(cr, w as f64, h as f64, tou_c.is_sensitive()));
    tab_open_url_btn.set_child(Some(&tou_i));
    let app_ou = app.clone();
    tab_open_url_btn.connect_clicked(move |_| {
        let url = {
            let mut a = app_ou.borrow_mut();
            let s = a.song.as_ref().map(|x| x.slug.clone()).unwrap_or_default();
            let c = load_songs_cfg(&mut a);
            tab_store::get_song_tabs_cfg(&c, &s).songsterr_url
        };
        if !url.is_empty() {
            let _ = std::process::Command::new("xdg-open").arg(url).spawn();
        }
    });
    tab_toolbar.append(&tab_open_url_btn);

    let tab_settings_btn = Button::new();
    tab_settings_btn.add_css_class("tab-icon-btn");
    tab_settings_btn.set_focusable(false);
    tab_settings_btn.set_focus_on_click(false);
    let tab_settings_icon = DrawingArea::new();
    tab_settings_icon.set_content_width(16);
    tab_settings_icon.set_content_height(16);
    let app_si = app.clone();
    tab_settings_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_gear_icon(cr, w as f64, h as f64, app_si.borrow().tabs_settings_open);
    });
    tab_settings_btn.set_child(Some(&tab_settings_icon));
    let app_sc_b = app.clone();
    tab_settings_btn.connect_clicked(move |_| {
        let open_now = {
            let mut a = app_sc_b.borrow_mut();
            a.tabs_settings_open = !a.tabs_settings_open;
            if a.tabs_settings_open {
                a.tab_parts_open = false;
            }
            a.tabs_settings_open
        };
        if open_now && app_sc_b.borrow().app_settings_open {
            set_app_settings_open(&app_sc_b, false);
        }
        refresh_tabs_widgets(&app_sc_b);
    });
    tab_toolbar.append(&tab_settings_btn);
    tab_loaded_box.append(&tab_toolbar);

    // Floating Part picker overlay
    let tab_parts_box = gtk4::Box::new(Orientation::Vertical, 0);
    tab_parts_box.add_css_class("tab-parts-box");
    tab_parts_box.set_halign(Align::Start);
    tab_parts_box.set_valign(Align::Start);
    tab_parts_box.set_margin_top(2);
    tab_parts_box.set_size_request(260, -1);
    tab_parts_box.set_visible(false);
    let tp_scroll = ScrolledWindow::new();
    tp_scroll.add_css_class("edit-scroll");
    tp_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tp_scroll.set_overlay_scrolling(true);
    tp_scroll.set_kinetic_scrolling(false);
    tp_scroll.set_propagate_natural_height(true);
    tp_scroll.set_max_content_height(210);
    tp_scroll.set_focusable(false);
    let tab_parts_list = gtk4::Box::new(Orientation::Vertical, 3);
    tab_parts_list.set_margin_end(6);
    tp_scroll.set_child(Some(&tab_parts_list));
    tab_parts_box.append(&tp_scroll);

    // Floating Settings overlay
    let tab_settings_box = gtk4::Box::new(Orientation::Vertical, 6);
    tab_settings_box.add_css_class("tab-settings-box");
    tab_settings_box.set_halign(Align::Fill);
    tab_settings_box.set_valign(Align::Start);
    tab_settings_box.set_margin_top(2);
    tab_settings_box.set_margin_start(4);
    tab_settings_box.set_margin_end(4);
    tab_settings_box.set_visible(false);
    let sr_a = gtk4::Box::new(Orientation::Horizontal, 4);
    let tab_url_entry = Entry::new();
    tab_url_entry.add_css_class("tab-setup-entry");
    tab_url_entry.set_placeholder_text(Some("Songsterr URL (optional)"));
    tab_url_entry.set_hexpand(true);
    let app_tu = app.clone();
    tab_url_entry.connect_activate(move |e| {
        commit_tab_url(&app_tu, &e.text());
        RootExt::set_focus(&app_tu.borrow().win, None::<&Widget>);
    });
    sr_a.append(&tab_url_entry);
    let rep_btn = Button::with_label("Replace .gp");
    rep_btn.add_css_class("tab-small-btn");
    rep_btn.set_focusable(false);
    rep_btn.set_focus_on_click(false);
    let app_rep = app.clone();
    rep_btn.connect_clicked(move |_| open_tab_file_dialog(&app_rep));
    sr_a.append(&rep_btn);
    let rm_btn = Button::with_label("×");
    rm_btn.add_css_class("edit-del");
    rm_btn.set_focusable(false);
    rm_btn.set_focus_on_click(false);
    let app_rm = app.clone();
    rm_btn.connect_clicked(move |_| {
        {
            let mut a = app_rm.borrow_mut();
            if let Some(ref s) = a.song.clone() {
                let cfg = load_songs_cfg(&mut a);
                let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
                tab_store::remove_tab_file(&songs_dir_path(), &tc.file);
                tc.file.clear();
                let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
                invalidate_songs_cache(&mut a);
                load_song_tabs_state(&mut a, true);
            }
        }
        refresh_tabs_widgets(&app_rm);
    });
    sr_a.append(&rm_btn);
    tab_settings_box.append(&sr_a);

    let sr_b = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_unroll_btn = Button::with_label("Unroll");
    tab_unroll_btn.add_css_class("tab-small-btn");
    tab_unroll_btn.set_focusable(false);
    tab_unroll_btn.set_focus_on_click(false);
    let app_un = app.clone();
    tab_unroll_btn.connect_clicked(move |_| {
        {
            let mut a = app_un.borrow_mut();
            if let Some(ref s) = a.song.clone() {
                let cfg = load_songs_cfg(&mut a);
                let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
                tc.unroll_repeats = !tc.unroll_repeats;
                let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
                invalidate_songs_cache(&mut a);
                recompute_tab_slots(&mut a);
            }
        }
        refresh_tabs_widgets(&app_un);
    });
    sr_b.append(&tab_unroll_btn);
    let off_lbl = Label::builder().label("OFFSET").xalign(1.0).hexpand(true).build();
    off_lbl.add_css_class("edit-hdr");
    sr_b.append(&off_lbl);
    let off_minus = Button::with_label("−");
    off_minus.add_css_class("loop-nudge");
    off_minus.set_focusable(false);
    off_minus.set_focus_on_click(false);
    let tab_offset_entry = Entry::new();
    tab_offset_entry.add_css_class("edit-time");
    tab_offset_entry.set_width_chars(7);
    EditableExt::set_alignment(&tab_offset_entry, 0.5);
    let app_oe = app.clone();
    tab_offset_entry.connect_activate(move |e| {
        commit_tab_offset(&app_oe, &e.text());
        RootExt::set_focus(&app_oe.borrow().win, None::<&Widget>);
    });
    let off_plus = Button::with_label("+");
    off_plus.add_css_class("loop-nudge");
    off_plus.set_focusable(false);
    off_plus.set_focus_on_click(false);
    let app_om = app.clone();
    attach_hold_repeat(&off_minus, Rc::new(move || nudge_tab_offset(&app_om, -TAB_NUDGE)), app.clone(), |a| a.tabs_open && a.tabs_settings_open);
    let app_op = app.clone();
    attach_hold_repeat(&off_plus, Rc::new(move || nudge_tab_offset(&app_op, TAB_NUDGE)), app.clone(), |a| a.tabs_open && a.tabs_settings_open);
    sr_b.append(&off_minus);
    sr_b.append(&tab_offset_entry);
    sr_b.append(&off_plus);
    tab_settings_box.append(&sr_b);

    let anc_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let anc_l = Label::builder().label("SYNC ANCHORS").xalign(0.0).hexpand(true).build();
    anc_l.add_css_class("edit-hdr");
    anc_hdr.append(&anc_l);
    let anc_add = Button::with_label("+");
    anc_add.add_css_class("loop-nudge");
    anc_add.set_focusable(false);
    anc_add.set_focus_on_click(false);
    let app_aa = app.clone();
    anc_add.connect_clicked(move |_| {
        {
            let mut a = app_aa.borrow_mut();
            let slot_opt = a.tab_canvas.as_ref().and_then(|tc| tc.get_active_slot());
            if let (Some(ref s), Some(sl)) = (a.song.clone(), slot_opt) {
                let cfg = load_songs_cfg(&mut a);
                let mut tc = tab_store::get_song_tabs_cfg(&cfg, &s.slug);
                let cur_t = (a.cur_pos * 100.0).round() / 100.0;
                tc.sync_anchors.retain(|x| !(x.bar == sl.bar_number && x.pass == sl.pass_num));
                tc.sync_anchors.push(SyncAnchor {
                    bar: sl.bar_number,
                    pass: sl.pass_num,
                    time: cur_t,
                });
                tc.sync_anchors.sort_by_key(|x| (x.bar, x.pass));
                let _ = tab_store::save_song_tabs(&songs_file_path(), &s.slug, &tc);
                invalidate_songs_cache(&mut a);
                recompute_tab_slots(&mut a);
            }
        }
        refresh_tabs_widgets(&app_aa);
    });
    anc_hdr.append(&anc_add);
    tab_settings_box.append(&anc_hdr);
    let tab_anchors_box = gtk4::Box::new(Orientation::Vertical, 4);
    tab_settings_box.append(&tab_anchors_box);

    let tab_frame = gtk4::Box::new(Orientation::Vertical, 0);
    tab_frame.add_css_class("tab-frame");
    tab_frame.set_vexpand(true);
    let tabs_scroll = ScrolledWindow::new();
    tabs_scroll.add_css_class("edit-scroll");
    tabs_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tabs_scroll.set_overlay_scrolling(true);
    tabs_scroll.set_kinetic_scrolling(false);
    tabs_scroll.set_propagate_natural_height(false);
    tabs_scroll.set_min_content_height(0);
    tabs_scroll.set_max_content_height(-1);
    tabs_scroll.set_vexpand(true);
    tabs_scroll.set_focusable(false);

    let app_ts = app.clone();
    let app_tf = app.clone();
    let tab_canvas = TabCanvas::new(
        move |target| {
            {
                let mut a = app_ts.borrow_mut();
                RootExt::set_focus(&a.win, None::<&Widget>);
                let dur = if a.cur_dur > 0.0 {
                    a.cur_dur
                } else {
                    a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
                };
                let t = target.clamp(0.0, if dur > 0.0 { (dur - 0.1).max(0.0) } else { target });
                a.cur_pos = t;
                snap_tab_clock(&mut a, Some(t));
                a.player.seek(t);
                refresh_player_widgets(&a);
            }
            maybe_auto_switch(&app_ts, true);
        },
        move |_f| {
            if let Ok(a) = app_tf.try_borrow() {
                refresh_tab_follow_btn(&a);
            } else {
                let app_c = app_tf.clone();
                glib::idle_add_local_once(move || {
                    if let Ok(a) = app_c.try_borrow() {
                        refresh_tab_follow_btn(&a);
                    }
                });
            }
        },
    );
    tab_canvas.attach_scroll_window(&tabs_scroll);
    tabs_scroll.set_child(Some(&tab_canvas.widget()));
    tab_frame.append(&tabs_scroll);

    let tab_overlay = Overlay::new();
    tab_overlay.set_vexpand(true);
    tab_overlay.set_child(Some(&tab_frame));
    tab_overlay.add_overlay(&tab_parts_box);
    tab_overlay.set_measure_overlay(&tab_parts_box, false);
    tab_overlay.add_overlay(&tab_settings_box);
    tab_overlay.set_measure_overlay(&tab_settings_box, false);
    tab_loaded_box.append(&tab_overlay);
    tabs_drawer.append(&tab_loaded_box);
    panel.append(&tabs_drawer);

    // Loop drawer
    let loop_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    loop_drawer.add_css_class("loop-drawer");
    loop_drawer.set_visible(false);
    let ab_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    let col_a = gtk4::Box::new(Orientation::Vertical, 2);
    col_a.set_hexpand(true);
    let la_lbl = Label::builder().label("START").xalign(0.5).build();
    la_lbl.add_css_class("loop-ab-lbl");
    col_a.append(&la_lbl);
    let ra_box = gtk4::Box::new(Orientation::Horizontal, 3);
    let am = Button::with_label("−");
    am.add_css_class("loop-nudge");
    am.set_focusable(false);
    am.set_focus_on_click(false);
    let entry_a = Entry::new();
    entry_a.add_css_class("edit-time");
    entry_a.set_hexpand(true);
    EditableExt::set_alignment(&entry_a, 0.5);
    let ap = Button::with_label("+");
    ap.add_css_class("loop-nudge");
    ap.set_focusable(false);
    ap.set_focus_on_click(false);
    ra_box.append(&am);
    ra_box.append(&entry_a);
    ra_box.append(&ap);
    col_a.append(&ra_box);

    let dash = Label::builder().label("–").valign(Align::End).build();
    dash.add_css_class("loop-dash");
    dash.set_margin_bottom(4);

    let col_b = gtk4::Box::new(Orientation::Vertical, 2);
    col_b.set_hexpand(true);
    let lb_lbl = Label::builder().label("END").xalign(0.5).build();
    lb_lbl.add_css_class("loop-ab-lbl");
    col_b.append(&lb_lbl);
    let rb_box = gtk4::Box::new(Orientation::Horizontal, 3);
    let bm = Button::with_label("−");
    bm.add_css_class("loop-nudge");
    bm.set_focusable(false);
    bm.set_focus_on_click(false);
    let entry_b = Entry::new();
    entry_b.add_css_class("edit-time");
    entry_b.set_hexpand(true);
    EditableExt::set_alignment(&entry_b, 0.5);
    let bp = Button::with_label("+");
    bp.add_css_class("loop-nudge");
    bp.set_focusable(false);
    bp.set_focus_on_click(false);
    rb_box.append(&bm);
    rb_box.append(&entry_b);
    rb_box.append(&bp);
    col_b.append(&rb_box);

    ab_bar.append(&col_a);
    ab_bar.append(&dash);
    ab_bar.append(&col_b);
    loop_drawer.append(&ab_bar);

    for (btn, is_start, delta) in [(&am, true, -LOOP_NUDGE), (&ap, true, LOOP_NUDGE), (&bm, false, -LOOP_NUDGE), (&bp, false, LOOP_NUDGE)] {
        let app_n = app.clone();
        attach_hold_repeat(
            btn,
            Rc::new(move || {
                let (s, e) = {
                    let a = app_n.borrow();
                    let dur = if a.cur_dur > 0.0 { a.cur_dur } else { a.song.as_ref().map(|x| x.duration).unwrap_or(0.0) };
                    let (mut sa, mut eb) = a.loop_range.unwrap_or((0.0, dur));
                    if is_start {
                        sa = (sa + delta).clamp(0.0, (eb - 0.2).max(0.0));
                    } else {
                        eb = (eb + delta).clamp(sa + 0.2, if dur > 0.0 { dur } else { sa + 3600.0 });
                    }
                    (sa, eb)
                };
                apply_loop_range(&app_n, s, e, is_start);
            }),
            app.clone(),
            |a| a.loop_open,
        );
    }

    let lsg_ord = SizeGroup::new(SizeGroupMode::Horizontal);
    let lsg_sc = SizeGroup::new(SizeGroupMode::Horizontal);
    let lsg_sel = SizeGroup::new(SizeGroupMode::Horizontal);
    let loop_scroll = ScrolledWindow::new();
    loop_scroll.add_css_class("edit-scroll");
    loop_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    loop_scroll.set_overlay_scrolling(true);
    loop_scroll.set_kinetic_scrolling(false);
    loop_scroll.set_propagate_natural_height(true);
    loop_scroll.set_max_content_height(510);
    loop_scroll.set_focusable(false);
    let loop_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    loop_rows_box.set_margin_end(12);
    loop_scroll.set_child(Some(&loop_rows_box));
    loop_drawer.append(&loop_scroll);
    panel.append(&loop_drawer);

    // Player Overlay (timeline hover pill + floating Volume drawer)
    let player_overlay = Overlay::new();
    player_overlay.set_child(Some(&panel));
    let tl_hover_lbl = Label::builder().label("").build();
    tl_hover_lbl.add_css_class("tl-hover-pill");
    tl_hover_lbl.set_halign(Align::Start);
    tl_hover_lbl.set_valign(Align::Start);
    tl_hover_lbl.set_can_target(false);
    tl_hover_lbl.set_visible(false);
    player_overlay.add_overlay(&tl_hover_lbl);
    player_overlay.set_measure_overlay(&tl_hover_lbl, false);

    {
        let mut a = app.borrow_mut();
        a.play_btn = Some(play_btn);
        a.play_icon = Some(play_icon);
        a.mode_btns = mode_btns;
        a.mode_icons = mode_icons;
        a.timeline = Some(timeline);
        a.tl_hover_lbl = Some(tl_hover_lbl);
        a.player_overlay = Some(player_overlay.clone());
        a.time_cur = Some(time_cur);
        a.time_tot = Some(time_tot);
        a.vol_btn = Some(vol_btn);
        a.vol_icon = Some(vol_icon);
        a.vol_scale = Some(vol_scale);
        a.vol_pct = Some(vol_pct);
        a.vol_box = Some(vol_box);
        a.auto_btn = Some(auto_btn);
        a.auto_icon = Some(auto_icon);
        a.bias_btn = Some(bias_btn);
        a.bias_icon = Some(bias_icon);
        a.edit_btn = Some(edit_btn);
        a.edit_icon = Some(edit_icon);
        a.edit_drawer = Some(edit_drawer);
        a.edit_scroll = Some(edit_scroll);
        a.edit_rows_box = Some(edit_rows_box);
        a.edit_sgs = Some((sg_ord, sg_sc, sg_del));
        a.loop_btn = Some(loop_btn);
        a.loop_icon = Some(loop_icon);
        a.loop_drawer = Some(loop_drawer);
        a.loop_scroll = Some(loop_scroll);
        a.loop_rows_box = Some(loop_rows_box);
        a.loop_sgs = Some((lsg_ord, lsg_sc, lsg_sel));
        a.loop_a_entry = Some(entry_a);
        a.loop_b_entry = Some(entry_b);
        a.tabs_btn = Some(tabs_btn);
        a.tabs_icon = Some(tabs_icon);
        a.tabs_drawer = Some(tabs_drawer);
        a.tabs_scroll = Some(tabs_scroll);
        a.tab_canvas = Some(tab_canvas);
        a.tab_part_btn = Some(tab_part_btn);
        a.tab_parts_box = Some(tab_parts_box);
        a.tab_parts_list = Some(tab_parts_list);
        a.tab_follow_btn = Some(tab_follow_btn);
        a.tab_follow_icon = Some(tab_follow_icon);
        a.tab_open_url_btn = Some(tab_open_url_btn);
        a.tab_setup_open_btn = Some(setup_open_btn);
        a.tab_url_entry = Some(tab_url_entry);
        a.tab_url_setup_entry = Some(tab_url_setup_entry);
        a.tab_settings_btn = Some(tab_settings_btn);
        a.tab_settings_icon = Some(tab_settings_icon);
        a.tab_settings_box = Some(tab_settings_box);
        a.tab_setup_box = Some(tab_setup_box);
        a.tab_loaded_box = Some(tab_loaded_box);
        a.tab_unroll_btn = Some(tab_unroll_btn);
        a.tab_offset_entry = Some(tab_offset_entry);
        a.tab_anchors_box = Some(tab_anchors_box);
        a.tab_status_lbl = Some(tab_status_lbl);
        refresh_player_widgets(&a);
    }
    ensure_timer(app);
    player_overlay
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
    if same_layout {
        let (songs_op, edit_op, loop_op, tabs_op) = {
            let mut a = app.borrow_mut();
            if bank_changed {
                a.timeline_inst = song.default_inst.clone();
            }
            let ti = a.timeline_inst.clone();
            let new_markers = song.timelines.get(&ti).to_vec();
            let markers_changed = a.markers != new_markers;
            a.markers = new_markers;
            a.song = Some(song);
            if markers_changed {
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_visible(!a.markers.is_empty());
                }
            }
            refresh_player_widgets(&a);
            (
                a.songs_open,
                a.edit_open && markers_changed,
                a.loop_open && markers_changed,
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
                let mut a = app.borrow_mut();
                let cfg = load_songs_cfg(&mut a);
                tab_store::get_preset_tab_part(&cfg, &a.preset_uuid)
            };
            if let Some(pi) = pref {
                let mut a = app.borrow_mut();
                if let Some(ref sc) = a.tab_score {
                    if pi < sc.parts.len() {
                        a.tab_part_idx = pi;
                        recompute_tab_slots(&mut a);
                    }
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
    cancel_width_save_timer(app);
    let init_card_w = {
        let mut a = app.borrow_mut();
        a.anim_active = false;
        a.player.clear_ab_loop(false);
        a.timeline_inst = song.default_inst.clone();
        a.mix_inst = song_store::pick_default_mix_instrument(&song.default_inst, &song.tracks);
        a.markers = song.timelines.get(&a.timeline_inst).to_vec();
        a.song = Some(song.clone());
        a.songs_open = false;
        a.songs_expand = None;
        a.app_settings_open = false;
        a.edit_open = false;
        a.loop_open = false;
        a.loop_range = None;
        a.loop_start_idx = None;
        a.loop_end_idx = None;
        a.tabs_open = false;
        a.tabs_settings_open = false;
        a.tab_parts_open = false;
        a.tab_score = None;
        a.tab_score_key = None;
        a.tab_view_sig = None;
        a.hover_x = None;
        a.dragging = false;
        a.auto_last_key = None;
        a.card_width.clamp(song_store::MIN_CARD_W, song_store::MAX_CARD_W)
    };
    let init_card_h = app.borrow().card_height.clamp(song_store::MIN_CARD_H, song_store::MAX_CARD_H);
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
    let width_title = Label::builder().label("WINDOW WIDTH").xalign(0.0).hexpand(true).build();
    width_title.add_css_class("edit-hdr");
    let width_val_lbl = Label::builder().label(&format!("{} px", init_card_w)).xalign(1.0).width_chars(7).build();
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
        song_store::MIN_CARD_W as f64,
        song_store::MAX_CARD_W as f64,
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
    let height_title = Label::builder().label("WINDOW HEIGHT").xalign(0.0).hexpand(true).build();
    height_title.add_css_class("edit-hdr");
    let height_val_lbl = Label::builder().label(&format!("{} px", init_card_h)).xalign(1.0).width_chars(7).build();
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
        song_store::MIN_CARD_H as f64,
        song_store::MAX_CARD_H as f64,
        10.0,
    );
    height_scale.add_css_class("vol-scale");
    height_scale.set_hexpand(true);
    height_scale.set_draw_value(false);
    height_scale.set_focusable(false);
    height_scale.set_value(init_card_h as f64);
    let app_hs = app.clone();
    height_scale.connect_value_changed(move |sc| {
        let syncing = app_hs.try_borrow().map(|a| a.syncing_height).unwrap_or(true);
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

    let player_ov = build_player(app, &song);
    root_box.append(&player_ov);

    let card_overlay = Overlay::new();
    card_overlay.set_child(Some(&root_box));
    card_overlay.add_overlay(&songs_drawer);
    card_overlay.set_measure_overlay(&songs_drawer, false);
    card_overlay.add_overlay(&app_settings_drawer);
    card_overlay.set_measure_overlay(&app_settings_drawer, false);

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
        a.songs_drawer = Some(songs_drawer);
        a.songs_scroll = Some(songs_scroll);
        a.songs_rows_box = Some(songs_rows_box);
        a.songs_link_box = Some(songs_link_box);
        a.layout = Some(lkey);
        a.size = (init_card_w, init_card_h);
        refresh_bias_btn(&a);
        a.win.set_child(Some(&card_overlay));
    }
}

pub fn run(player: MpvPlayer) -> glib::MainLoop {
    gtk4::init().expect("Failed to initialize GTK4");
    let win = Window::new();
    win.set_title(Some("BIAS Scene Guide"));
    win.set_resizable(true);
    win.set_decorated(false);

    let css = CssProvider::new();
    css.load_from_data(APP_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(&display, &css, 800);
    }

    let main_loop = glib::MainLoop::new(None, false);
    let prefs = song_store::load_prefs(&state_file_path());
    let auto_switch = prefs.auto_switch;
    let init_card_w = prefs.card_width;
    let init_card_h = prefs.card_height;
    let init_bias_state = hypr::query_bias_state();
    win.set_default_size(init_card_w, init_card_h);

    let app = Rc::new(RefCell::new(App {
        win: win.clone(),
        main_loop: main_loop.clone(),
        player,
        songs_cache: SongsCache { mtime: None, cfg: Value::Null },
        layout: None,
        size: (init_card_w, init_card_h),
        preset_uuid: String::new(),
        preset_name: String::new(),
        preset_bank: String::new(),
        active_preset_linked_slug: String::new(),
        manual_slug: None,
        last_song: prefs.last_song.clone(),
        last_preset_uuid: prefs.last_preset_uuid.clone(),
        bias_state: init_bias_state,
        bias_launching: false,
        song: None,
        timeline_inst: "bass".to_string(),
        mix_inst: "bass".to_string(),
        markers: Vec::new(),
        cur_pos: 0.0,
        cur_dur: 0.0,
        cur_playing: false,
        cur_mode: "full".to_string(),
        hover_x: None,
        dragging: false,
        drag_start_x: 0.0,
        auto_switch,
        auto_last_key: None,
        songs_open: false,
        songs_expand: None,
        nudge_timer: None,
        card_width: init_card_w,
        card_height: init_card_h,
        app_settings_open: false,
        syncing_width: false,
        syncing_height: false,
        width_save_timer: None,
        edit_open: false,
        loop_open: false,
        loop_range: None,
        loop_start_idx: None,
        loop_end_idx: None,
        tabs_open: false,
        tabs_settings_open: false,
        tab_parts_open: false,
        tab_score: None,
        tab_score_key: None,
        tab_base_slots: Vec::new(),
        tab_slots: Vec::new(),
        tab_part_idx: 0,
        tab_view_sig: None,
        tab_smooth_pos: 0.0,
        tab_smooth_frame_us: 0,
        tab_clock_rate: 1.0,
        anim_active: false,
        tick_id: None,
        root_box: None,
        card_overlay: None,
        player_overlay: None,
        songs_btn: None,
        bias_btn: None,
        bias_icon: None,
        app_settings_btn: None,
        app_settings_icon: None,
        app_settings_drawer: None,
        width_scale: None,
        width_val_lbl: None,
        width_preset_btns: Vec::new(),
        height_scale: None,
        height_val_lbl: None,
        height_preset_btns: Vec::new(),
        songs_drawer: None,
        songs_scroll: None,
        songs_rows_box: None,
        songs_link_box: None,
        play_btn: None,
        play_icon: None,
        mode_btns: BTreeMap::new(),
        mode_icons: BTreeMap::new(),
        timeline: None,
        tl_hover_lbl: None,
        time_cur: None,
        time_tot: None,
        vol_btn: None,
        vol_icon: None,
        vol_scale: None,
        vol_pct: None,
        vol_box: None,
        auto_btn: None,
        auto_icon: None,
        edit_btn: None,
        edit_icon: None,
        edit_drawer: None,
        edit_scroll: None,
        edit_rows_box: None,
        edit_sgs: None,
        loop_btn: None,
        loop_icon: None,
        loop_drawer: None,
        loop_scroll: None,
        loop_rows_box: None,
        loop_sgs: None,
        loop_a_entry: None,
        loop_b_entry: None,
        tabs_btn: None,
        tabs_icon: None,
        tabs_drawer: None,
        tabs_scroll: None,
        tab_canvas: None,
        tab_part_btn: None,
        tab_parts_box: None,
        tab_parts_list: None,
        tab_follow_btn: None,
        tab_follow_icon: None,
        tab_open_url_btn: None,
        tab_setup_open_btn: None,
        tab_url_entry: None,
        tab_url_setup_entry: None,
        tab_settings_btn: None,
        tab_settings_icon: None,
        tab_settings_box: None,
        tab_setup_box: None,
        tab_loaded_box: None,
        tab_unroll_btn: None,
        tab_offset_entry: None,
        tab_anchors_box: None,
        tab_status_lbl: None,
    }));

    // Click-away dismissal for floating overlays & Entry focus
    let wc = GestureClick::new();
    wc.set_propagation_phase(PropagationPhase::Capture);
    let app_wc = app.clone();
    wc.connect_pressed(move |_g, _n, x, y| {
        let (picked, close_songs, close_app_set, close_set, close_parts, unfocus) = {
            let a = app_wc.borrow();
            let picked = a.win.pick(x, y, gtk4::PickFlags::DEFAULT);
            let p_ref = picked.as_ref();
            let cs = a.songs_open
                && !is_descendant(p_ref, a.songs_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.songs_drawer.as_ref().map(|w| w.upcast_ref()));
            let cas = a.app_settings_open
                && !is_descendant(p_ref, a.app_settings_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.app_settings_drawer.as_ref().map(|w| w.upcast_ref()));
            let ct = a.tabs_settings_open
                && !is_descendant(p_ref, a.tab_settings_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.tab_settings_box.as_ref().map(|w| w.upcast_ref()));
            let cp = a.tab_parts_open
                && !is_descendant(p_ref, a.tab_part_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.tab_parts_box.as_ref().map(|w| w.upcast_ref()));
            let mut uf = false;
            if let Some(fw) = RootExt::focus(&a.win) {
                if fw.is::<Text>() || fw.is::<Entry>() {
                    let fe = if fw.is::<Text>() { fw.parent().unwrap_or_else(|| fw.clone()) } else { fw.clone() };
                    if !is_descendant(p_ref, Some(&fe)) && !is_descendant(p_ref, Some(&fw)) {
                        uf = true;
                    }
                }
            }
            (picked, cs, cas, ct, cp, uf)
        };
        let _ = picked;
        if close_songs {
            set_songs_open(&app_wc, false);
        }
        if close_app_set {
            set_app_settings_open(&app_wc, false);
        }
        if close_set || close_parts {
            {
                let mut a = app_wc.borrow_mut();
                if close_set {
                    a.tabs_settings_open = false;
                }
                if close_parts {
                    a.tab_parts_open = false;
                }
            }
            refresh_tabs_widgets(&app_wc);
        }
        if unfocus {
            RootExt::set_focus(&app_wc.borrow().win, None::<&Widget>);
        }
    });
    let app_wcr = app.clone();
    wc.connect_released(move |_g, _n, _x, _y| stop_nudge_repeat(&app_wcr));
    let app_wcs = app.clone();
    wc.connect_stopped(move |_g| stop_nudge_repeat(&app_wcs));
    let app_wcu = app.clone();
    wc.connect_unpaired_release(move |_g, _x, _y, _b, _s| stop_nudge_repeat(&app_wcu));
    win.add_controller(wc);

    // Keyboard shortcuts (CAPTURE phase)
    let kc = EventControllerKey::new();
    kc.set_propagation_phase(PropagationPhase::Capture);
    let app_k = app.clone();
    kc.connect_key_pressed(move |_c, keyval, _code, state| {
        let (has_song, is_editable_focus) = {
            let a = app_k.borrow();
            let ed = RootExt::focus(&a.win).map(|fw| fw.is_mapped() && (fw.is::<Text>() || fw.is::<Entry>())).unwrap_or(false);
            (a.song.is_some(), ed)
        };
        if !has_song {
            return glib::Propagation::Proceed;
        }
        if state.intersects(ModifierType::CONTROL_MASK | ModifierType::SUPER_MASK) {
            return glib::Propagation::Proceed;
        }
        let alt = state.contains(ModifierType::ALT_MASK);
        let shift = state.contains(ModifierType::SHIFT_MASK);
        let k = keyval.to_lower();
        if k == Key::Escape {
            let a_snap = {
                let a = app_k.borrow();
                (a.tab_parts_open, a.tabs_settings_open, a.app_settings_open, a.edit_open, a.songs_open, a.tabs_open, a.loop_open)
            };
            if a_snap.0 {
                app_k.borrow_mut().tab_parts_open = false;
                refresh_tabs_widgets(&app_k);
                return glib::Propagation::Stop;
            }
            if a_snap.1 {
                app_k.borrow_mut().tabs_settings_open = false;
                refresh_tabs_widgets(&app_k);
                return glib::Propagation::Stop;
            }
            if a_snap.2 { set_app_settings_open(&app_k, false); return glib::Propagation::Stop; }
            if a_snap.3 { set_edit_open(&app_k, false); return glib::Propagation::Stop; }
            if a_snap.4 { set_songs_open(&app_k, false); return glib::Propagation::Stop; }
            if a_snap.5 { set_tabs_open(&app_k, false); return glib::Propagation::Stop; }
            if a_snap.6 { set_loop_open(&app_k, false); return glib::Propagation::Stop; }
        }
        if is_editable_focus {
            return glib::Propagation::Proceed;
        }
        if alt {
            match k {
                Key::h | Key::Left | Key::KP_Left => { cycle_mode(&app_k, -1); return glib::Propagation::Stop; }
                Key::l | Key::Right | Key::KP_Right => { cycle_mode(&app_k, 1); return glib::Propagation::Stop; }
                Key::m => { toggle_auto(&app_k); return glib::Propagation::Stop; }
                _ => return glib::Propagation::Proceed,
            }
        }
        if shift {
            match k {
                Key::h | Key::Left | Key::KP_Left => { jump_marker(&app_k, -1); return glib::Propagation::Stop; }
                Key::l | Key::Right | Key::KP_Right => { jump_marker(&app_k, 1); return glib::Propagation::Stop; }
                _ => {}
            }
        }
        match k {
            Key::space | Key::KP_Space => { toggle_play(&app_k); glib::Propagation::Stop }
            Key::Left | Key::KP_Left | Key::h => { seek_by(&app_k, -SEEK_STEP); glib::Propagation::Stop }
            Key::Right | Key::KP_Right | Key::l => { seek_by(&app_k, SEEK_STEP); glib::Propagation::Stop }
            Key::Up | Key::KP_Up | Key::k => { adjust_volume(&app_k, VOL_STEP); glib::Propagation::Stop }
            Key::Down | Key::KP_Down | Key::j => { adjust_volume(&app_k, -VOL_STEP); glib::Propagation::Stop }
            Key::m => { toggle_mute(&app_k); glib::Propagation::Stop }
            Key::t => { let op = !app_k.borrow().tabs_open; set_tabs_open(&app_k, op); glib::Propagation::Stop }
            Key::s => { let op = !app_k.borrow().songs_open; set_songs_open(&app_k, op); glib::Propagation::Stop }
            Key::p => {
                let (so, exp, cur_sl) = {
                    let a = app_k.borrow();
                    (a.songs_open, a.songs_expand.is_some(), a.song.as_ref().map(|s| s.slug.clone()))
                };
                if so && exp {
                    set_songs_open(&app_k, false);
                } else if let Some(sl) = cur_sl {
                    app_k.borrow_mut().songs_expand = Some(sl);
                    set_songs_open(&app_k, true);
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    win.add_controller(kc);

    let app_cl = app.clone();
    win.connect_close_request(move |_| {
        flush_prefs_save(&app_cl);
        app_cl.borrow().player.stop_and_close();
        app_cl.borrow().main_loop.quit();
        glib::Propagation::Proceed
    });

    // Background BIAS FX 2 status watcher -> instant GTK main-thread wakeup via idle_add_once.
    let (tx, rx) = std::sync::mpsc::channel::<BiasWinState>();
    let pending = Arc::new(AtomicBool::new(false));
    let app_w = app.clone();
    let pending_d = pending.clone();
    let drain: Rc<dyn Fn()> = Rc::new(move || {
        pending_d.store(false, Ordering::Release);
        while let Ok(st) = rx.try_recv() {
            let mut a = app_w.borrow_mut();
            a.bias_state = st;
            if st != BiasWinState::Stopped {
                a.bias_launching = false;
            }
            refresh_bias_btn(&a);
        }
    });
    WATCH_DRAIN.with(|s| *s.borrow_mut() = Some(drain));

    let pending_tx = pending;
    hypr::start_bias_status_watcher(move |st| {
        let _ = tx.send(st);
        if !pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = WATCH_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    // Immediately load last played song (or first playable song) and show window.
    let init_song_opt = {
        let mut a = app.borrow_mut();
        let cfg = load_songs_cfg(&mut a);
        let all_p = all_presets_list();
        let list = song_store::list_playable_songs(&cfg, &songs_dir_path(), &all_p);
        let target_slug = if !a.last_song.is_empty() && list.iter().any(|s| s.slug == a.last_song) {
            Some(a.last_song.clone())
        } else {
            list.first().map(|s| s.slug.clone())
        };
        target_slug.and_then(|slug| {
            let mut restored_inst = "bass";
            if !a.last_preset_uuid.is_empty() {
                if let Some(p) = all_p.iter().find(|p| p.uuid == a.last_preset_uuid) {
                    let linked_slug = song_store::find_song_for_preset(&cfg, &songs_dir_path(), &p.name, &p.uuid, &p.bank, &all_p)
                        .map(|s| s.slug);
                    if linked_slug.as_deref() == Some(slug.as_str()) {
                        a.preset_uuid = p.uuid.clone();
                        a.preset_name = p.name.clone();
                        a.preset_bank = p.bank.clone();
                        a.active_preset_linked_slug = slug.clone();
                        restored_inst = song_store::infer_instrument_from_bank(&p.bank);
                    }
                }
            }
            a.manual_slug = Some(slug.clone());
            song_store::load_song_by_slug(&cfg, &songs_dir_path(), &slug, &all_p, restored_inst)
        })
    };
    if let Some(song) = init_song_opt {
        render_song_info(&app, song, true, false, false);
    }
    win.present();

    main_loop
}
