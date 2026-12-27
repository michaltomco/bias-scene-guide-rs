use crate::bias_library::{self, BiasLibrary, PresetInfo};
use crate::gp_parser::{self, PlaybackSlot, SyncAnchor, TabScore};
use crate::hypr::{self, BiasWinState};
use crate::icons;
use crate::instrument_audio::{
    InstrumentAudioState, InstrumentAudioWorker, MAX_INSTRUMENT_PCT,
};
use crate::metronome::{self, PlayMetronome};
use crate::midi::{send_preset_midi, send_scene_midi, send_target, SwitchTarget};
use crate::mpv::MpvPlayer;
use crate::prefs;
use crate::rec_audio::{
    self, PreparedSlotLayout, WaveformPeaks,
};
use crate::rec_engine::{LiveMixParams, LoopRecorderEngine, PreviewPlayer, RecEngineEvent};
use crate::rec_store::{self, RecordingLoop, RecordingSession};
use crate::song_catalog::{
    self, Marker, SavedLoop, SongCatalog, SongInfo, ALL_TRACK_MODES, SUPPORTED_TAB_EXTS,
    TIMELINE_INST_KEYS,
};
use crate::stems::{self, StemEvent, StemJobSpec, StemQuality, StemRunner, StemSource};
use crate::tab_view::{BeatPick, TabCanvas};
use crate::tuner::{NotePitch, TunerEngine, TunerUpdate, DEFAULT_A4_HZ, MAX_A4_HZ, MIN_A4_HZ};
use crate::util::{
    ctl_sock_path, fmt_offset, fmt_time, fmt_time_cs, mtime_secs, parse_offset, parse_time,
    songs_dir_path, songs_file_path, state_file_path,
};
use crate::waveform::{WaveformPlayMode, WaveformWidget};
use crate::RecordLaunchRequest;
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
const DROPDOWN_GAP_Y: f64 = 4.0;
const DROPDOWN_EDGE_PAD: i32 = 12;
const DROPDOWN_BOTTOM_PAD: i32 = 16;
const SOUND_DROPDOWN_W: i32 = 220;
const TRANSPOSE_DROPDOWN_W: i32 = 128;
const EDIT_DROPDOWN_W: i32 = 310;
const EDIT_DROPDOWN_BASE_EXTRA_H: i32 = 100;
const EDIT_DROPDOWN_ROW_H: i32 = 30;
const EDIT_DROPDOWN_SET_BAR_H: i32 = 34;
const EDIT_DROPDOWN_MIN_H: i32 = 84;
const EDIT_DROPDOWN_MAX_H: i32 = 460;
const LOOPER_DROPDOWN_W: i32 = 328;
const LOOPER_DROPDOWN_EXTRA_H: i32 = 234;
const LOOPER_DROPDOWN_MIN_H: i32 = 84;
const LOOPER_DROPDOWN_MAX_H: i32 = 340;
const METRO_DROPDOWN_W: i32 = 232;
const TUNER_DROPDOWN_W: i32 = 248;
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
    if let Some(set) = active_set {
        if set.instrument == inst {
            return set.effective_timeline(&song.timelines).to_vec();
        }
    }
    song.timelines.get(inst).to_vec()
}

fn edit_dropdown_extra_h(member_count: usize, show_set_bar: bool) -> i32 {
    let rows = member_count.clamp(1, song_catalog::MAX_PRESET_SET_MEMBERS) as i32;
    EDIT_DROPDOWN_BASE_EXTRA_H
        + (rows - 1) * EDIT_DROPDOWN_ROW_H
        + if show_set_bar { EDIT_DROPDOWN_SET_BAR_H } else { 0 }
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
    if sc <= max_scenes {
        Some(sc)
    } else {
        None
    }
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

fn reorder_preset_set_members(members: &mut Vec<String>, idx: usize, delta: isize) -> bool {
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

const APP_CSS: &str = r#"
window { background: #191919; color: #efefef; border: 0; border-radius: 0; }
label { font: 14px sans-serif; }
button { background: transparent; color: #cfcfcf; box-shadow: none; border: 0; padding: 0; min-width: 24px; min-height: 24px; }
.bias-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.bias-btn:hover { background: #383838; color: #efefef; }
.bias-btn.bias-on { background: #ea9e24; color: #141414; }
.bias-btn.bias-on:hover { background: #f0ab3a; color: #141414; }
.scene-semaphore { background: #141414; border: 1px solid #2b2b2b; border-radius: 99px; padding: 3px 5px; }
.scene-dot-btn { background: transparent; border-radius: 99px; min-width: 24px; min-height: 24px; padding: 0; }
.scene-dot-btn:hover { background: rgba(255, 255, 255, 0.08); }
.scene-dot-btn:disabled { opacity: 0.45; }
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
.seg-mix { font-size: 11px; min-width: 56px; min-height: 28px; padding: 0; }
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
.song-pill-warn { background: rgba(234, 158, 36, 0.18); color: #f6b84a; }
.song-link-btn { background: #2c2c2c; color: #ea9e24; border-radius: 6px; font: 600 11px sans-serif; min-height: 26px; padding: 4px 8px; }
.song-link-btn:hover { background: #383838; color: #f5b342; }
.song-presets-sub { background: #161616; border: 1px solid #2e2e2e; border-radius: 6px; padding: 6px 8px; margin-left: 8px; }
.song-sub-item { background: #222222; border: 1px solid transparent; border-radius: 5px; padding: 4px 7px; min-height: 24px; }
.song-sub-item:hover { background: #2c2c2c; }
.song-sub-item.song-row-on { background: rgba(234, 158, 36, 0.12); border-color: rgba(234, 158, 36, 0.55); }
.song-sub-new { color: #ea9e24; font: 600 11px sans-serif; }
.pset-row-box { background: transparent; }
.pset-sel-row { background: #222222; border: 1px solid #323232; border-radius: 6px; padding: 4px 6px; }
.pset-avail-row { background: #1e1e1e; border: 1px solid #2b2b2b; border-radius: 6px; padding: 4px 6px; }
.pset-range-pill { font: 700 10px monospace; border-radius: 4px; padding: 1px 5px; background: rgba(234, 158, 36, 0.18); color: #f6b84a; }
.pset-order-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 4px; font: 700 11px sans-serif; min-width: 22px; min-height: 22px; padding: 0 4px; }
.pset-order-btn:hover { background: #3c3c3c; color: #ffffff; }
.pset-order-btn:disabled { opacity: 0.35; }
.pset-err-lbl { font: 600 11px sans-serif; color: #f08a86; }
.preset-hint { font: 10px sans-serif; color: #9a9a9a; }
.tcode { font: 600 11px monospace; color: #888888; }
.tl-hover-pill { background: #141414; color: #efefef; border: 1px solid #484848; border-radius: 5px; font: 700 11px monospace; padding: 2px 6px; box-shadow: 0 2px 6px rgba(0, 0, 0, 0.55); }
.vol-box { background: #222222; border-radius: 8px; padding: 0 8px 0 0; min-height: 30px; }
.vol-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.vol-btn:hover { background: #383838; color: #efefef; }
.vol-box.vol-muted .vol-scale highlight { background: #555555; }
.vol-box.vol-muted .vol-pct { color: #555555; }
.auto-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; min-width: 30px; min-height: 30px; padding: 0; }
.auto-btn:hover { background: #383838; color: #efefef; }
.auto-btn:disabled { opacity: 0.38; }
.auto-btn.auto-on { background: #ea9e24; color: #141414; }
.auto-btn.auto-on:hover { background: #f0ab3a; color: #141414; }
.vol-pct { font: 600 10px monospace; color: #888888; padding: 0; margin: 0; }
.vol-scale { padding: 0; margin: 0; min-height: 16px; border: none; outline: none; }
.vol-scale contents { padding: 0; margin: 0; border: none; }
.vol-scale trough { background: #161616; border: none; outline: none; box-shadow: none; border-radius: 2px; min-height: 4px; margin: 0; }
.vol-scale highlight { background: #ea9e24; border: none; box-shadow: none; border-radius: 2px; min-height: 4px; }
.vol-scale slider { background: #b0b0b0; border: none; outline: none; box-shadow: none; border-radius: 50%; min-width: 10px; min-height: 10px; margin: -3px 0; }
.vol-scale slider:hover { background: #dcdcdc; }
.edit-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.edit-btn:hover { background: #383838; color: #efefef; }
.edit-btn.edit-on { background: #ea9e24; color: #141414; }
.edit-btn.edit-on:hover { background: #f0ab3a; color: #141414; }
.edit-drawer { padding: 8px 10px; }
.edit-hdr { font: 700 10px sans-serif; color: #6e6e6e; }
.edit-ord { font: 600 11px monospace; color: #888888; }
.edit-scene-group { background: transparent; border: 0; padding: 0 2px; }
.edit-sc { background: transparent; border-radius: 99px; min-width: 20px; min-height: 20px; padding: 0; }
.edit-sc:hover { background: rgba(255, 255, 255, 0.08); }
.edit-sc-badge { background: #222222; border: 1px solid #363636; border-radius: 99px; min-width: 34px; min-height: 24px; padding: 0 4px; }
.edit-sc-badge:hover { background: #2d2d2d; border-color: #555555; }
.edit-sc-badge.edit-sc-badge-open { background: #2d2d2d; border-color: #ea9e24; }
.edit-sc-grid { background: #161616; border: 1px solid #2e2e2e; border-radius: 6px; padding: 4px; margin-left: 25px; margin-bottom: 2px; }
.edit-sc-grid-btn { background: transparent; border-radius: 99px; min-width: 26px; min-height: 26px; padding: 0; }
.edit-sc-grid-btn:hover { background: rgba(255, 255, 255, 0.10); }
.edit-set-bar { padding: 0 2px; }
.edit-set-action { background: #262626; color: #cfcfcf; border: 1px solid #363636; border-radius: 6px; font: 600 10px sans-serif; min-height: 24px; padding: 0 8px; }
.edit-set-action:hover { background: #333333; color: #ffffff; }
.edit-set-action:disabled { opacity: 0.4; }
.edit-set-promote { background: rgba(234, 158, 36, 0.16); color: #f6b84a; border: 1px solid rgba(234, 158, 36, 0.45); border-radius: 6px; font: 600 10px sans-serif; min-height: 24px; padding: 0 8px; }
.edit-set-promote:hover { background: rgba(234, 158, 36, 0.28); color: #ffd07a; }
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
.loop-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.loop-btn:hover { background: #383838; color: #efefef; }
.loop-btn.loop-on { background: #ea9e24; color: #141414; }
.loop-btn.loop-on:hover { background: #f0ab3a; color: #141414; }
.loop-drawer { padding: 8px 10px; }
.loop-hdr { font: 700 10px sans-serif; color: #888888; letter-spacing: 0.6px; }
.loop-power-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 6px; min-width: 30px; min-height: 30px; padding: 0; }
.loop-power-btn:hover { background: #383838; color: #ffffff; }
.loop-power-btn.power-on { background: #ea9e24; color: #141414; }
.loop-power-btn.power-on:hover { background: #f0ab3a; color: #141414; }
.loop-toggle-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; font: 700 10px sans-serif; min-height: 24px; padding: 0 9px; }
.loop-toggle-btn:hover { background: #383838; color: #efefef; }
.loop-toggle-btn.loop-toggle-on { background: #ea9e24; color: #141414; }
.loop-toggle-btn.loop-toggle-on:hover { background: #f0ab3a; color: #141414; }
.loop-toggle-btn.dim { opacity: 0.6; }
.loop-speed-row { background: #222222; border-radius: 7px; padding: 4px 6px; }
.loop-speed-row.dim { opacity: 0.55; }
.loop-speed-row.dim .vol-scale highlight { background: #555555; }
.loop-speed-val { background: #2c2c2c; color: #cfcfcf; border-radius: 5px; font: 700 10px monospace; min-width: 40px; min-height: 22px; padding: 0 5px; }
.loop-speed-val:hover { background: #383838; color: #ffffff; }
.loop-speed-val.speed-active { background: #ea9e24; color: #141414; }
.loop-speed-val.speed-active:hover { background: #f0ab3a; color: #141414; }
.count-in-badge { background: #ea9e24; color: #141414; border-radius: 4px; font: 700 11px monospace; padding: 0 8px; }
.count-in-badge.count-in-preroll { background: rgba(234, 158, 36, 0.25); color: #f6b84a; }
.loop-ab-lbl { font: 700 10px sans-serif; color: #888888; }
.loop-time-val { background: #222222; border: 1px solid #363636; border-radius: 5px; font: 600 12px monospace; color: #efefef; min-height: 24px; padding: 0 6px; }
.loop-time-val.dim { color: #6e6e6e; }
.loop-dash { font: 600 12px monospace; color: #6e6e6e; }
.loop-nudge { background: #2c2c2c; color: #b0b0b0; border-radius: 5px; font-size: 13px; font-weight: bold; min-width: 22px; min-height: 24px; padding: 0; }
.loop-nudge:hover { background: #383838; color: #efefef; }
.loop-nudge:disabled { background: #222222; color: #505050; }
.loop-row-box { background: #222222; border: 1px solid transparent; border-radius: 6px; padding: 3px 6px; }
.loop-row-box.in-loop { background: rgba(234, 158, 36, 0.14); border-color: rgba(234, 158, 36, 0.65); }
.loop-select-btn { background: transparent; border-radius: 4px; padding: 1px 2px; min-height: 22px; }
.loop-select-btn:hover { background: rgba(255, 255, 255, 0.05); }
.loop-name { font: 600 12px sans-serif; color: #efefef; }
.loop-row-box.in-loop .loop-name { color: #f6b84a; }
.loop-time-meta { font: 600 10px monospace; color: #888888; }
.loop-rename-btn { background: transparent; color: #7a7a7a; border-radius: 4px; font-size: 11px; min-width: 20px; min-height: 20px; padding: 0; }
.loop-rename-btn:hover { background: #333333; color: #efefef; }
.loop-rename-entry { background: #181818; color: #efefef; border: 1px solid #ea9e24; border-radius: 4px; font: 600 12px sans-serif; min-height: 22px; padding: 0 5px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.loop-scene-hdr { font: 700 9px sans-serif; color: #6e6e6e; letter-spacing: 0.5px; }
.loop-scene-chip { background: #262626; color: #efefef; border-radius: 5px; font: 600 10px monospace; min-height: 22px; padding: 0 7px; }
.loop-scene-chip:hover { background: #343434; }
.loop-scene-dot { border-radius: 3px; font: 700 9px sans-serif; min-width: 14px; min-height: 14px; padding: 0 2px; }
.loop-scene-dot.sc-on-1 { background: #eb9e24; color: #141414; }
.loop-scene-dot.sc-on-2 { background: #e07557; color: #141414; }
.loop-scene-dot.sc-on-3 { background: #5cbdb8; color: #141414; }
.loop-scene-dot.sc-on-4 { background: #eb5752; color: #141414; }
.loop-scene-dot.sc-on-5 { background: #94c752; color: #141414; }
.loop-scene-dot.sc-on-6 { background: #5c94f0; color: #141414; }
.loop-scene-dot.sc-on-7 { background: #b87aeb; color: #141414; }
.loop-scene-dot.sc-on-8 { background: #f0cc42; color: #141414; }
.loop-scene-dot.sc-on-9 { background: #eb70b3; color: #141414; }
.loop-scene-dot.sc-on-10 { background: #47d194; color: #141414; }
.loop-scene-dot.sc-on-11 { background: #f58a3d; color: #141414; }
.loop-scene-dot.sc-on-12 { background: #80a8db; color: #141414; }
.loop-scene-dot.sc-on-13 { background: #d6a870; color: #141414; }
.loop-scene-dot.sc-on-14 { background: #8adbdf; color: #141414; }
.loop-scene-dot.sc-on-15 { background: #cc6685; color: #141414; }
.loop-scene-dot.sc-on-16 { background: #a8d694; color: #141414; }
.tabs-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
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
.rec-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.rec-btn:hover { background: #383838; color: #efefef; }
.rec-btn.rec-on { background: #ea9e24; color: #141414; }
.rec-btn.rec-live { background: #eb5752; color: #141414; }
.rec-drawer { background: #161616; border-radius: 8px; padding: 8px 10px; }
.rec-slot-pill { background: #222222; color: #cfcfcf; border: 1px solid #363636; border-radius: 6px; font: 700 11px sans-serif; min-height: 24px; padding: 0 9px; }
.rec-slot-pill:hover { background: #2d2d2d; color: #efefef; }
.rec-slot-pill.rec-slot-empty { opacity: 0.58; color: #9a9a9a; border-style: dashed; }
.rec-slot-pill.rec-slot-on.rec-slot-empty { opacity: 1.0; color: #141414; border-style: solid; }
.rec-slot-pill.rec-slot-done { border-color: rgba(61, 199, 117, 0.65); color: #67d694; }
.rec-slot-pill.rec-slot-on { background: #ea9e24; border-color: #ea9e24; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-done { background: #3dc775; border-color: #3dc775; color: #141414; }
.rec-slot-pill.rec-slot-drop-hover { border-color: #ffffff; box-shadow: 0 0 0 1px #ffffff; }
.rec-slot-pill:disabled { opacity: 0.45; }
.rec-slot-pill.rec-slot-grp-1 { border-color: #eb9e24; color: #f6b84a; background: rgba(235, 158, 36, 0.16); }
.rec-slot-pill.rec-slot-grp-2 { border-color: #e07557; color: #f0957a; background: rgba(224, 117, 87, 0.16); }
.rec-slot-pill.rec-slot-grp-3 { border-color: #5cbdb8; color: #82d4cf; background: rgba(92, 189, 184, 0.16); }
.rec-slot-pill.rec-slot-grp-4 { border-color: #eb5752; color: #f28480; background: rgba(235, 87, 82, 0.16); }
.rec-slot-pill.rec-slot-grp-5 { border-color: #94c752; color: #b1da7b; background: rgba(148, 199, 82, 0.16); }
.rec-slot-pill.rec-slot-grp-6 { border-color: #5c94f0; color: #86b2f6; background: rgba(92, 148, 240, 0.16); }
.rec-slot-pill.rec-slot-grp-7 { border-color: #b87aeb; color: #cfa2f2; background: rgba(184, 122, 235, 0.16); }
.rec-slot-pill.rec-slot-grp-8 { border-color: #f0cc42; color: #f5db74; background: rgba(240, 204, 66, 0.16); }
.rec-slot-pill.rec-slot-grp-9 { border-color: #eb70b3; color: #f29ac9; background: rgba(235, 112, 179, 0.16); }
.rec-slot-pill.rec-slot-grp-10 { border-color: #47d194; color: #75dfb0; background: rgba(71, 209, 148, 0.16); }
.rec-slot-pill.rec-slot-grp-11 { border-color: #f58a3d; color: #f8ac73; background: rgba(245, 138, 61, 0.16); }
.rec-slot-pill.rec-slot-grp-12 { border-color: #80a8db; color: #a5c3e8; background: rgba(128, 168, 219, 0.16); }
.rec-slot-pill.rec-slot-grp-13 { border-color: #d6a870; color: #e2c299; background: rgba(214, 168, 112, 0.16); }
.rec-slot-pill.rec-slot-grp-14 { border-color: #8adbdf; color: #ade8eb; background: rgba(138, 219, 223, 0.16); }
.rec-slot-pill.rec-slot-grp-15 { border-color: #cc6685; color: #dc8fa6; background: rgba(204, 102, 133, 0.16); }
.rec-slot-pill.rec-slot-grp-16 { border-color: #a8d694; color: #c3e4b4; background: rgba(168, 214, 148, 0.16); }
.rec-slot-pill.rec-slot-on.rec-slot-grp-1 { background: #eb9e24; border-color: #eb9e24; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-2 { background: #e07557; border-color: #e07557; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-3 { background: #5cbdb8; border-color: #5cbdb8; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-4 { background: #eb5752; border-color: #eb5752; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-5 { background: #94c752; border-color: #94c752; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-6 { background: #5c94f0; border-color: #5c94f0; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-7 { background: #b87aeb; border-color: #b87aeb; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-8 { background: #f0cc42; border-color: #f0cc42; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-9 { background: #eb70b3; border-color: #eb70b3; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-10 { background: #47d194; border-color: #47d194; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-11 { background: #f58a3d; border-color: #f58a3d; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-12 { background: #80a8db; border-color: #80a8db; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-13 { background: #d6a870; border-color: #d6a870; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-14 { background: #8adbdf; border-color: #8adbdf; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-15 { background: #cc6685; border-color: #cc6685; color: #141414; }
.rec-slot-pill.rec-slot-on.rec-slot-grp-16 { background: #a8d694; border-color: #a8d694; color: #141414; }
.rec-slot-drop-zone { min-width: 24px; min-height: 24px; border-radius: 6px; border: 1px dashed transparent; padding: 0 6px; font: 700 10px sans-serif; color: transparent; }
.rec-slot-drop-zone.rec-drop-active { border-color: #666666; background: rgba(255, 255, 255, 0.05); color: #9a9a9a; }
.rec-slot-drop-zone.rec-drop-hover { border-color: #ea9e24; background: rgba(234, 158, 36, 0.16); color: #f6b84a; }
.rec-pills-scroll scrollbar, .rec-pills-scroll scrollbar.overlay-indicator, .rec-pills-scroll scrollbar.overlay-indicator.hovering, .rec-pills-scroll scrollbar.overlay-indicator.dragging { background: transparent; border: none; box-shadow: none; margin: 0; padding: 0; transition: none; }
.rec-pills-scroll scrollbar trough { background: transparent; border: none; box-shadow: none; min-height: 4px; }
.rec-pills-scroll scrollbar slider, .rec-pills-scroll scrollbar.hovering slider, .rec-pills-scroll scrollbar.dragging slider { background: #484848; border: none; border-radius: 99px; min-height: 3px; min-width: 20px; margin: 1px 0; transition: none; }
.rec-pills-scroll overshoot, .rec-pills-scroll undershoot { background: none; border: none; box-shadow: none; }
.rec-waveform { background: #161616; border: 1px solid #2b2b2b; border-radius: 6px; }
.rec-rec-btn { background: #2d4c73; color: #efefef; border-radius: 6px; font: 700 12px sans-serif; min-height: 28px; padding: 0 12px; }
.rec-rec-btn:hover { background: #385e8c; }
.rec-rec-btn.rec-live { background: #eb5752; color: #141414; }
.rec-rec-btn.rec-live:hover { background: #f26c67; }
.rec-play-btn { background: #2c2c2c; color: #efefef; border-radius: 6px; font: 600 12px sans-serif; min-height: 28px; padding: 0 10px; }
.rec-play-btn:hover { background: #3a3a3a; }
.rec-play-btn.playing { background: #5cbdb8; color: #141414; }
.rec-toggle-chk { font: 600 11px sans-serif; color: #cfcfcf; }
.rec-bpm-spin { background: #222222; color: #efefef; border: 1px solid #363636; border-radius: 6px; font: 600 11px monospace; min-height: 24px; }
.rec-bpm-spin > text { min-width: 44px; padding: 0 4px; }
.rec-status-lbl { font: 600 11px monospace; color: #a8a8a8; }
.rec-meter trough { background: #222222; border-radius: 4px; min-height: 8px; }
.rec-meter progress { background: #3dc775; border-radius: 4px; min-height: 8px; }
.rec-meter.meter-warn progress { background: #ea9e24; }
.rec-meter.meter-hot progress { background: #eb5752; }
.rec-take-row { background: #222222; border: 1px solid #2e2e2e; border-radius: 6px; padding: 5px 8px; }
.rec-take-row.take-main { background: rgba(61, 199, 117, 0.09); border-color: rgba(61, 199, 117, 0.45); }
.rec-take-title { font: 700 12px monospace; color: #efefef; }
.rec-take-meta { font: 11px monospace; color: #9a9a9a; }
.rec-main-badge { background: rgba(61, 199, 117, 0.22); color: #67d694; border-radius: 4px; padding: 1px 6px; font: 700 10px sans-serif; }
.rec-clip-badge { background: rgba(235, 87, 82, 0.22); color: #f08a86; border-radius: 4px; padding: 1px 5px; font: 700 10px sans-serif; }
.rec-take-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 5px; font: 600 11px sans-serif; min-height: 24px; min-width: 26px; padding: 0 7px; }
.rec-take-btn:hover { background: #3a3a3a; color: #efefef; }
.rec-take-btn.take-playing { background: #5cbdb8; color: #141414; }
.rec-take-del:hover { background: rgba(235, 87, 82, 0.22); color: #eb5752; }
.rec-tabs-frame { background: #121212; border: 1px solid #262626; border-radius: 6px; }
.metro-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.metro-btn:hover { background: #383838; color: #efefef; }
.metro-btn.metro-on { background: #ea9e24; color: #141414; }
.metro-btn.metro-on:hover { background: #f0ab3a; color: #141414; }
.metro-btn.metro-panel-on { background: #ea9e24; color: #141414; }
.metro-btn.metro-panel-on:hover { background: #f0ab3a; color: #141414; }
.loop-btn.loop-panel-on { background: #ea9e24; color: #141414; }
.loop-btn.loop-panel-on:hover { background: #f0ab3a; color: #141414; }
.metro-preset-btn { background: #262626; color: #cfcfcf; border-radius: 6px; min-width: 34px; min-height: 32px; padding: 0; }
.metro-preset-btn:hover { background: #363636; color: #ffffff; }
.metro-preset-btn.metro-preset-on { background: #ea9e24; color: #141414; }
.metro-preset-btn.metro-preset-on:hover { background: #f0ab3a; color: #141414; }
.tuner-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.tuner-btn:hover { background: #383838; color: #efefef; }
.tuner-btn.tuner-on { background: #ea9e24; color: #141414; }
.tuner-btn.tuner-on:hover { background: #f0ab3a; color: #141414; }
.tuner-drawer { padding: 8px 10px; }
.tuner-ref-lbl { font: 600 10px monospace; color: #8c8c8c; padding: 0 2px; }
.tuner-ref-btn { background: #262626; color: #b0b0b0; border-radius: 5px; font: 700 11px monospace; min-width: 22px; min-height: 22px; padding: 0; }
.tuner-ref-btn:hover { background: #363636; color: #efefef; }
.song-add-btn { background: #262626; color: #ea9e24; border: 1px dashed #4a4a4a; border-radius: 6px; font: 600 11px sans-serif; min-height: 28px; padding: 4px 10px; }
.song-add-btn:hover { background: #303030; border-color: #ea9e24; color: #f5b342; }
.song-add-btn.stem-running { background: rgba(234, 158, 36, 0.16); border-style: solid; border-color: rgba(234, 158, 36, 0.65); color: #f5b342; }
.stem-dialog { background: #191919; color: #efefef; }
.stem-progress trough { background: #262626; border-radius: 5px; min-height: 10px; }
.stem-progress progress { background: #ea9e24; border-radius: 5px; min-height: 10px; }
.stem-progress.stem-ok progress { background: #3dc775; }
.stem-progress.stem-err progress { background: #eb5752; }
.stem-log-scroll { background: #121212; border: 1px solid #2e2e2e; border-radius: 6px; }
.stem-log { font: 11px monospace; color: #a8a8a8; padding: 6px 8px; }
.stem-primary-btn { background: #ea9e24; color: #141414; border-radius: 6px; font: 700 12px sans-serif; min-height: 28px; padding: 0 12px; }
.stem-primary-btn:hover { background: #f0ab3a; color: #141414; }
.stem-primary-btn:disabled { background: #2c2c2c; color: #666666; }
.stem-cancel-btn { background: rgba(235, 87, 82, 0.18); color: #f08a86; border-radius: 6px; font: 700 12px sans-serif; min-height: 28px; padding: 0 12px; }
.stem-cancel-btn:hover { background: rgba(235, 87, 82, 0.30); color: #ffffff; }
.vol-btn.sound-on { background: #ea9e24; color: #141414; }
.vol-btn.sound-on:hover { background: #f0ab3a; color: #141414; }
.transpose-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-width: 30px; min-height: 30px; padding: 0; }
.transpose-btn:hover { background: #383838; color: #efefef; }
.transpose-btn.transpose-on { background: #ea9e24; color: #141414; }
.transpose-btn.transpose-on:hover { background: #f0ab3a; color: #141414; }
.transpose-drawer { padding: 6px 8px; }
.transpose-row { background: #222222; border-radius: 7px; padding: 4px 6px; }
.transpose-val { background: #1a1a1a; border: 1px solid #363636; border-radius: 5px; font: 700 12px monospace; color: #efefef; min-width: 44px; min-height: 24px; padding: 0 4px; caret-color: #ea9e24; outline: none; box-shadow: none; }
.transpose-val:focus-within { border-color: #ea9e24; outline: none; box-shadow: none; }
.transpose-val > text { outline: none; }
.transpose-val > text > selection, .transpose-val selection { background-color: #ea9e24; color: #141414; }
.transpose-val.transpose-active { background: rgba(234, 158, 36, 0.14); border-color: rgba(234, 158, 36, 0.65); color: #f6b84a; }
.transpose-val.transpose-active:focus-within { border-color: #ea9e24; }
.bias-win-btn { background: #2c2c2c; color: #cfcfcf; border-radius: 6px; min-width: 30px; min-height: 30px; padding: 0; }
.bias-win-btn:hover { background: #383838; color: #ffffff; }
.bias-win-btn:disabled { opacity: 0.38; }
.bias-win-btn.bias-win-on { background: #ea9e24; color: #141414; }
.bias-win-btn.bias-win-on:hover { background: #f0ab3a; color: #141414; }
.sound-drawer { padding: 8px 10px; }
.sound-row { background: #222222; border-radius: 7px; padding: 5px 8px; }
.sound-row.vol-muted .vol-scale highlight { background: #555555; }
.sound-row.vol-muted .vol-pct { color: #555555; }
.sound-row.sound-row-disabled { opacity: 0.45; }
.sound-row.sound-row-disabled .vol-scale highlight { background: #555555; }
.sound-lbl { font: 700 10px sans-serif; color: #8c8c8c; }
.sound-mute-btn { background: #2c2c2c; color: #b0b0b0; border-radius: 6px; min-width: 24px; min-height: 24px; padding: 0; }
.sound-mute-btn:hover { background: #383838; color: #efefef; }
.toolbar-dropdown { background: #1e1e1e; border: 1px solid #444444; border-radius: 8px; padding: 8px 10px; box-shadow: 0 6px 18px rgba(0, 0, 0, 0.65); }
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum DropdownAlign {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DropdownPos {
    margin_start: i32,
    margin_end: i32,
    margin_top: i32,
    max_height: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolbarDropdown {
    Metronome,
    Tuner,
    Sound,
    Transpose,
    BiasSound,
    Edit,
    Looper,
}

impl ToolbarDropdown {
    const ALL: &'static [ToolbarDropdown] = &[
        ToolbarDropdown::Metronome,
        ToolbarDropdown::Tuner,
        ToolbarDropdown::Sound,
        ToolbarDropdown::Transpose,
        ToolbarDropdown::BiasSound,
        ToolbarDropdown::Edit,
        ToolbarDropdown::Looper,
    ];

    /// Alignment rule: left-side toolbar dropdowns anchor their left edge to the
    /// button's left edge and expand right; right-side toolbar dropdowns anchor
    /// their right edge to the button's right edge and expand left.
    const fn align(self) -> DropdownAlign {
        match self {
            ToolbarDropdown::Sound
            | ToolbarDropdown::Transpose
            | ToolbarDropdown::BiasSound
            | ToolbarDropdown::Metronome
            | ToolbarDropdown::Tuner => DropdownAlign::Start,
            ToolbarDropdown::Edit | ToolbarDropdown::Looper => DropdownAlign::End,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HoverDropdownState {
    open: bool,
    pinned: bool,
    btn_hovered: bool,
    drawer_hovered: bool,
}

impl HoverDropdownState {
    fn on_hover_enter_btn(&mut self, blocked_by_other: bool) -> bool {
        self.btn_hovered = true;
        if !blocked_by_other {
            self.open = true;
        }
        self.open
    }

    fn on_hover_enter_drawer(&mut self) {
        self.drawer_hovered = true;
    }

    fn on_hover_leave_btn(&mut self) -> bool {
        self.btn_hovered = false;
        !self.pinned && !self.drawer_hovered
    }

    fn on_hover_leave_drawer(&mut self) -> bool {
        self.drawer_hovered = false;
        !self.pinned && !self.btn_hovered
    }

    fn on_hover_timer_fire(&mut self) -> bool {
        if !self.pinned && !self.btn_hovered && !self.drawer_hovered && self.open {
            self.open = false;
            return true;
        }
        false
    }

    fn on_click_toggle_pin(&mut self) -> bool {
        if !self.pinned {
            self.pinned = true;
            self.open = true;
        } else {
            self.pinned = false;
            self.open = false;
            self.btn_hovered = false;
            self.drawer_hovered = false;
        }
        self.open
    }

    fn force_close(&mut self) {
        self.open = false;
        self.pinned = false;
        self.btn_hovered = false;
        self.drawer_hovered = false;
    }
}

const HOVER_CLOSE_DELAY_MS: u64 = 160;

fn compute_floating_dropdown_pos(
    anchor_x: f64,
    anchor_y: f64,
    anchor_w: f64,
    anchor_h: f64,
    dropdown_w: i32,
    overlay_w: i32,
    overlay_h: i32,
    extra_h: i32,
    min_h: i32,
    max_h: i32,
    align: DropdownAlign,
) -> DropdownPos {
    let min_pad = if overlay_w >= dropdown_w + 2 * DROPDOWN_EDGE_PAD {
        DROPDOWN_EDGE_PAD
    } else {
        0
    };
    let max_margin = (overlay_w - dropdown_w - min_pad).max(min_pad);
    let (margin_start, margin_end) = match align {
        DropdownAlign::Start => ((anchor_x.round() as i32).clamp(min_pad, max_margin), 0),
        DropdownAlign::End => {
            let raw_end = overlay_w as f64 - (anchor_x + anchor_w);
            (0, (raw_end.round() as i32).clamp(min_pad, max_margin))
        }
        DropdownAlign::Center => {
            let raw_x = anchor_x + (anchor_w - dropdown_w as f64) * 0.5;
            ((raw_x.round() as i32).clamp(min_pad, max_margin), 0)
        }
    };
    let margin_top = ((anchor_y + anchor_h + DROPDOWN_GAP_Y).round() as i32).max(4);
    let eff_min = min_h.min(max_h);
    let max_height = (overlay_h - margin_top - DROPDOWN_BOTTOM_PAD - extra_h).clamp(eff_min, max_h);
    DropdownPos {
        margin_start,
        margin_end,
        margin_top,
        max_height,
    }
}

fn gtk_halign_for_dropdown(align: DropdownAlign) -> Align {
    match align {
        DropdownAlign::End => Align::End,
        DropdownAlign::Start | DropdownAlign::Center => Align::Start,
    }
}

fn configure_floating_dropdown(
    overlay: &Overlay,
    drawer: &gtk4::Box,
    width: i32,
    align: DropdownAlign,
) {
    drawer.add_css_class("toolbar-dropdown");
    drawer.set_halign(gtk_halign_for_dropdown(align));
    drawer.set_valign(Align::Start);
    if width > 0 {
        drawer.set_size_request(width, -1);
    }
    drawer.set_visible(false);
    overlay.add_overlay(drawer);
    overlay.set_measure_overlay(drawer, false);
}

fn position_floating_dropdown(
    a: &App,
    drawer: &gtk4::Box,
    anchor: &Button,
    align: DropdownAlign,
    scroll: Option<(&ScrolledWindow, i32, i32, i32)>,
) {
    let Some(ref ov) = a.card_overlay else {
        return;
    };
    let ov_w = if ov.width() > 0 { ov.width() } else { a.size.0.max(320) };
    let ov_h = if ov.height() > 0 { ov.height() } else { a.size.1.max(260) };
    let nat_w = drawer.measure(Orientation::Horizontal, -1).1;
    let (req_w, _) = drawer.size_request();
    let dropdown_w = if drawer.width() > 0 {
        drawer.width()
    } else if nat_w > 0 {
        nat_w
    } else {
        req_w.max(0)
    };
    let (ax, ay, aw, ah) = if let Some(bounds) = anchor.compute_bounds(ov) {
        (
            bounds.x() as f64,
            bounds.y() as f64,
            bounds.width() as f64,
            bounds.height() as f64,
        )
    } else {
        let aw = anchor.width().max(26) as f64;
        let ah = anchor.height().max(30) as f64;
        let ax = match align {
            DropdownAlign::Start => DROPDOWN_EDGE_PAD as f64,
            DropdownAlign::Center => (ov_w as f64 - aw) * 0.5,
            DropdownAlign::End => (ov_w as f64 - DROPDOWN_EDGE_PAD as f64 - aw).max(0.0),
        };
        (ax, 40.0, aw, ah)
    };
    let (extra_h, min_h, max_h) = scroll.map(|(_, e, mn, mx)| (e, mn, mx)).unwrap_or((0, 0, ov_h));
    let pos = compute_floating_dropdown_pos(
        ax, ay, aw, ah, dropdown_w, ov_w, ov_h, extra_h, min_h, max_h, align,
    );
    let halign = gtk_halign_for_dropdown(align);
    if drawer.halign() != halign {
        drawer.set_halign(halign);
    }
    if drawer.margin_start() != pos.margin_start {
        drawer.set_margin_start(pos.margin_start);
    }
    if drawer.margin_end() != pos.margin_end {
        drawer.set_margin_end(pos.margin_end);
    }
    if drawer.margin_top() != pos.margin_top {
        drawer.set_margin_top(pos.margin_top);
    }
    if let Some((sw, _, _, _)) = scroll {
        sw.set_max_content_height(pos.max_height);
    }
}

fn toolbar_dropdown_is_open(a: &App, which: ToolbarDropdown) -> bool {
    match which {
        ToolbarDropdown::Metronome => a.metro_open,
        ToolbarDropdown::Tuner => a.tuner_open,
        ToolbarDropdown::Sound => a.sound_open,
        ToolbarDropdown::Transpose => a.transpose_open,
        ToolbarDropdown::BiasSound => a.bias_sound_open,
        ToolbarDropdown::Edit => a.edit_open,
        ToolbarDropdown::Looper => a.loop_open,
    }
}

fn toolbar_dropdown_widgets(a: &App, which: ToolbarDropdown) -> (Option<Button>, Option<gtk4::Box>) {
    match which {
        ToolbarDropdown::Metronome => (a.metro_btn.clone(), a.metro_drawer.clone()),
        ToolbarDropdown::Tuner => (a.tuner_btn.clone(), a.tuner_drawer.clone()),
        ToolbarDropdown::Sound => (a.vol_btn.clone(), a.sound_drawer.clone()),
        ToolbarDropdown::Transpose => (a.transpose_btn.clone(), a.transpose_drawer.clone()),
        ToolbarDropdown::BiasSound => (a.bias_btn.clone(), a.bias_drawer.clone()),
        ToolbarDropdown::Edit => (a.edit_btn.clone(), a.edit_drawer.clone()),
        ToolbarDropdown::Looper => (a.loop_btn.clone(), a.loop_drawer.clone()),
    }
}

fn set_toolbar_dropdown_open(app: &Rc<RefCell<App>>, which: ToolbarDropdown, open: bool) {
    match which {
        ToolbarDropdown::Metronome => set_metronome_open(app, open),
        ToolbarDropdown::Tuner => set_tuner_open(app, open),
        ToolbarDropdown::Sound => set_sound_open(app, open),
        ToolbarDropdown::Transpose => set_transpose_open(app, open),
        ToolbarDropdown::BiasSound => set_bias_sound_open(app, open),
        ToolbarDropdown::Edit => set_edit_open(app, open),
        ToolbarDropdown::Looper => set_loop_open(app, open),
    }
}

fn other_pinned_dropdown_open(a: &App, except: ToolbarDropdown) -> bool {
    if a.songs_open || a.app_settings_open {
        return true;
    }
    for &dd in ToolbarDropdown::ALL {
        if dd == except {
            continue;
        }
        let pinned_open = match dd {
            ToolbarDropdown::Metronome => a.metro_open && a.metro_hover.pinned,
            ToolbarDropdown::Tuner => a.tuner_open && a.tuner_hover.pinned,
            ToolbarDropdown::Edit => a.edit_open && a.edit_hover.pinned,
            ToolbarDropdown::Looper => a.loop_open && a.loop_hover.pinned,
            ToolbarDropdown::Sound => a.sound_open && a.sound_hover.pinned,
            ToolbarDropdown::Transpose => a.transpose_open && a.transpose_hover.pinned,
            ToolbarDropdown::BiasSound => a.bias_sound_open && a.bias_hover.pinned,
        };
        if pinned_open {
            return true;
        }
    }
    false
}

fn toolbar_dropdown_is_unpinned_open(a: &App, which: ToolbarDropdown) -> bool {
    match which {
        ToolbarDropdown::Metronome => a.metro_open && !a.metro_hover.pinned,
        ToolbarDropdown::Tuner => a.tuner_open && !a.tuner_hover.pinned,
        ToolbarDropdown::Edit => a.edit_open && !a.edit_hover.pinned,
        ToolbarDropdown::Looper => a.loop_open && !a.loop_hover.pinned,
        ToolbarDropdown::Sound => a.sound_open && !a.sound_hover.pinned,
        ToolbarDropdown::Transpose => a.transpose_open && !a.transpose_hover.pinned,
        ToolbarDropdown::BiasSound => a.bias_sound_open && !a.bias_hover.pinned,
    }
}

fn close_other_unpinned_hover_dropdowns(app: &Rc<RefCell<App>>, except: ToolbarDropdown) {
    let to_close: Vec<ToolbarDropdown> = {
        let a = app.borrow();
        ToolbarDropdown::ALL
            .iter()
            .copied()
            .filter(|&dd| {
                dd != except
                    && toolbar_dropdown_is_unpinned_open(&a, dd)
                    && !(dd == ToolbarDropdown::Transpose && transpose_focus_inside(&a))
            })
            .collect()
    };
    for dd in to_close {
        set_toolbar_dropdown_open(app, dd, false);
    }
}

fn close_other_toolbar_dropdowns(app: &Rc<RefCell<App>>, keep: Option<ToolbarDropdown>) {
    for &dd in ToolbarDropdown::ALL {
        if Some(dd) == keep {
            continue;
        }
        if toolbar_dropdown_is_open(&app.borrow(), dd) {
            set_toolbar_dropdown_open(app, dd, false);
        }
    }
}

fn first_open_toolbar_dropdown(a: &App) -> Option<ToolbarDropdown> {
    ToolbarDropdown::ALL
        .iter()
        .copied()
        .find(|&dd| toolbar_dropdown_is_open(a, dd))
}

fn active_toolbar_dropdown_to_close_on_click(
    a: &App,
    picked: Option<&Widget>,
) -> Option<ToolbarDropdown> {
    for &dd in ToolbarDropdown::ALL {
        if !toolbar_dropdown_is_open(a, dd) {
            continue;
        }
        let (btn, drawer) = toolbar_dropdown_widgets(a, dd);
        if !is_descendant(picked, btn.as_ref().map(|w| w.upcast_ref()))
            && !is_descendant(picked, drawer.as_ref().map(|w| w.upcast_ref()))
        {
            return Some(dd);
        }
    }
    None
}

fn position_toolbar_dropdown(a: &App, which: ToolbarDropdown) {
    let (btn_opt, drawer_opt) = toolbar_dropdown_widgets(a, which);
    let (Some(d), Some(btn)) = (drawer_opt.as_ref(), btn_opt.as_ref()) else {
        return;
    };
    let align = which.align();
    match which {
        ToolbarDropdown::Metronome
        | ToolbarDropdown::Tuner
        | ToolbarDropdown::Sound
        | ToolbarDropdown::Transpose
        | ToolbarDropdown::BiasSound => {
            position_floating_dropdown(a, d, btn, align, None);
        }
        ToolbarDropdown::Edit => {
            let show_set_bar = a.active_preset_set_for_timeline().is_some();
            let extra_h = edit_dropdown_extra_h(a.active_member_count(), show_set_bar);
            position_floating_dropdown(
                a,
                d,
                btn,
                align,
                a.edit_scroll.as_ref().map(|s| {
                    (s, extra_h, EDIT_DROPDOWN_MIN_H, EDIT_DROPDOWN_MAX_H)
                }),
            );
        }
        ToolbarDropdown::Looper => {
            position_floating_dropdown(
                a,
                d,
                btn,
                align,
                a.loop_scroll.as_ref().map(|s| {
                    let scene_h = if a.markers.is_empty() { -42 } else { 0 };
                    (
                        s,
                        LOOPER_DROPDOWN_EXTRA_H + scene_h,
                        LOOPER_DROPDOWN_MIN_H,
                        LOOPER_DROPDOWN_MAX_H,
                    )
                }),
            );
        }
    }
}

fn show_toolbar_dropdown(
    app: &Rc<RefCell<App>>,
    a: &App,
    which: ToolbarDropdown,
    open: bool,
) {
    let (_, drawer_opt) = toolbar_dropdown_widgets(a, which);
    let Some(d) = drawer_opt else {
        return;
    };
    if open {
        position_toolbar_dropdown(a, which);
    }
    d.set_visible(open);
    if open {
        let app_rp = app.clone();
        glib::idle_add_local_once(move || {
            let a = app_rp.borrow();
            if toolbar_dropdown_is_open(&a, which) {
                position_toolbar_dropdown(&a, which);
            }
        });
    }
}

fn reposition_open_toolbar_dropdowns(a: &App) {
    for &dd in ToolbarDropdown::ALL {
        if toolbar_dropdown_is_open(a, dd) {
            position_toolbar_dropdown(a, dd);
        }
    }
}

fn schedule_reposition_toolbar_dropdowns(app: &Rc<RefCell<App>>) {
    let app_rp = app.clone();
    glib::idle_add_local_once(move || {
        reposition_open_toolbar_dropdowns(&app_rp.borrow());
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabsLoadAction {
    Skip,
    RecomputeSlots,
    ParseFile,
}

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
    sound_open: bool,
    sound_hover: HoverDropdownState,
    sound_hover_timer: Option<SourceId>,
    transpose_open: bool,
    transpose_hover: HoverDropdownState,
    transpose_hover_timer: Option<SourceId>,
    bias_sound_open: bool,
    bias_hover: HoverDropdownState,
    bias_hover_timer: Option<SourceId>,
    metro_hover: HoverDropdownState,
    metro_hover_timer: Option<SourceId>,
    tuner_hover: HoverDropdownState,
    tuner_hover_timer: Option<SourceId>,
    edit_hover: HoverDropdownState,
    edit_hover_timer: Option<SourceId>,
    loop_hover: HoverDropdownState,
    loop_hover_timer: Option<SourceId>,
    edit_open: bool,
    loop_open: bool,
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
    metro_open: bool,
    play_metro: PlayMetronome,
    rec_open: bool,
    rec_engine: LoopRecorderEngine,
    rec_preview: PreviewPlayer,
    rec_live: LiveMixParams,
    rec_emit: Option<Arc<dyn Fn(RecEngineEvent) + Send + Sync>>,
    rec_explicit_dir: Option<PathBuf>,
    rec_session: Option<RecordingSession>,
    rec_slot_idx: usize,
    rec_layout: Option<Arc<PreparedSlotLayout>>,
    rec_raw_backing_cache: BTreeMap<(String, String), (Arc<Vec<f32>>, WaveformPeaks)>,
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
    tuner_open: bool,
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

fn refresh_bias_btn(a: &App) {
    if let Some(ref btn) = a.bias_btn {
        if a.bias_hover.pinned {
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
            .map(|s| s.member_uuids.len().clamp(1, song_catalog::MAX_PRESET_SET_MEMBERS))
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

    fn active_timeline_markers(&self) -> Vec<Marker> {
        let Some(ref s) = self.song else {
            return Vec::new();
        };
        resolve_active_timeline_markers(s, self.active_preset_set.as_ref(), &self.timeline_inst)
    }

    fn resolve_active_scene_target(&self, global_scene: i32) -> Option<SwitchTarget> {
        if let Some(ref set) = self.active_preset_set {
            set.resolve_scene(global_scene).map(|(uuid, local_sc)| SwitchTarget {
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
}

fn rebuild_scene_semaphore(app: &Rc<RefCell<App>>) {
    let (sem_box_opt, cap, edit_open) = {
        let a = app.borrow();
        (a.scene_semaphore_box.clone(), a.active_scene_capacity(), a.edit_open)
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
    let a = {
        let mut a = app.borrow_mut();
        a.scene_btns = scene_btns;
        refresh_scene_btns(&a);
        if edit_open {
            Some(a.edit_open)
        } else {
            None
        }
    };
    if a.is_some() {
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
    let (win, ts_opt, td_opt, tl_box_opt, rd_opt, rts_opt, card_w, card_h, tabs_open, rec_open, tl_opt, tc_opt, rtc_opt) = {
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
    let mut pos = if interpolated { a.tab_smooth_pos } else { a.cur_pos };
    let in_preroll = a.play_metro.active_count_in_mode() == Some(metronome::LoopCountInMode::PreRoll);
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
            let in_preroll = a.play_metro.active_count_in_mode() == Some(metronome::LoopCountInMode::PreRoll);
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
        let (r, g, b) = scene_color(sc);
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
        let (r, g, b) = scene_color(sc);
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
    let tab_grid = if a.loop_enabled
        && a.saved_loops
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
    {
        current_tab_beat_grid(a)
    } else {
        None
    };
    let brackets = resolve_timeline_loop_brackets(
        a.loop_enabled,
        &a.saved_loops,
        a.selected_loop_id.as_deref(),
        tab_grid.as_ref(),
    );
    for (la, lb) in brackets.inactive {
        let lx0 = TIMELINE_PAD + (la.clamp(0.0, dur) / dur) * track_w;
        let lx1 = TIMELINE_PAD + (lb.clamp(0.0, dur) / dur) * track_w;
        if lx1 > lx0 {
            icons::rounded_rect(cr, lx0, BAR_Y, (lx1 - lx0).max(2.0), BAR_H, BAR_H / 2.0);
            cr.set_source_rgba(0.68, 0.68, 0.68, 0.12);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(0.68, 0.68, 0.68, 0.58);
            cr.set_line_width(1.3);
            let _ = cr.stroke();
        }
    }
    if let Some((la, lb)) = brackets.active {
        let lx0 = TIMELINE_PAD + (la.clamp(0.0, dur) / dur) * track_w;
        let lx1 = TIMELINE_PAD + (lb.clamp(0.0, dur) / dur) * track_w;
        if lx1 > lx0 {
            icons::rounded_rect(cr, lx0, BAR_Y - 1.0, (lx1 - lx0).max(3.0), BAR_H + 2.0, (BAR_H + 2.0) / 2.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
            cr.set_line_width(1.8);
            let _ = cr.stroke();
        }
    }
    if a.rec_open {
        if let Some(slot) = a.active_rec_loop() {
            if let (Some(ss), Some(se)) = (slot.song_start_s, slot.end_s()) {
                let rx0 = TIMELINE_PAD + (ss.clamp(0.0, dur) / dur) * track_w;
                let rx1 = TIMELINE_PAD + (se.clamp(0.0, dur) / dur) * track_w;
                if rx1 > rx0 {
                    let is_live = a.rec_engine.is_running();
                    let col = if is_live { (0.92, 0.34, 0.32) } else { scene_color(slot.target_scene) };
                    icons::rounded_rect(cr, rx0, BAR_Y - 1.5, (rx1 - rx0).max(3.0), BAR_H + 3.0, (BAR_H + 3.0) / 2.0);
                    cr.set_source_rgba(col.0, col.1, col.2, 0.22);
                    let _ = cr.fill_preserve();
                    cr.set_source_rgba(col.0, col.1, col.2, 0.95);
                    cr.set_line_width(1.6);
                    let _ = cr.stroke();
                }
            }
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
    if open && app.borrow().rec_engine.is_running() {
        return;
    }
    if open {
        close_other_toolbar_dropdowns(app, None);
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
    let extra_h = (if a.songs_link_box.as_ref().map(|b| b.is_visible()).unwrap_or(false) {
        38
    } else {
        0
    }) + 36;
    if open {
        refresh_songs_add_btn(&a);
    }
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
    let (rows_box, link_box, items, prefixes_by_slug, explicit_links_by_slug, auto_rematch_by_slug, expanded_has_copyable, pc_map, cur_uuid, cur_set_id, cur_slug, cur_expand, active_puuid, active_pname, active_bname, active_set_some, active_is_linked_to_cur, active_song_opt) = {
        let a = app.borrow();
        let (Some(rb), Some(lb)) = (a.songs_rows_box.clone(), a.songs_link_box.clone()) else {
            return;
        };
        let all_p = BiasLibrary::global().list_presets();
        let items = a.catalog.list_playable_songs(&all_p);
        let cur_slug = a.song.as_ref().map(|s| s.slug.clone()).unwrap_or_default();
        let mut prefixes_by_slug = std::collections::HashMap::new();
        let mut linked_songs_cache: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        let mut explicit_links_by_slug: std::collections::HashMap<String, std::collections::HashSet<String>> =
            std::collections::HashMap::new();
        let mut auto_rematch_by_slug: std::collections::HashMap<String, std::collections::HashSet<String>> =
            std::collections::HashMap::new();
        for item in &items {
            let prefixes = a.catalog.song_match_prefixes(&item.slug);
            let mut unlinkable = std::collections::HashSet::new();
            let mut auto_rematch = std::collections::HashSet::new();
            for p in item.linked.bass.iter().chain(item.linked.guitar.iter()) {
                let linked_slugs = linked_songs_cache
                    .entry(p.uuid.clone())
                    .or_insert_with(|| a.catalog.preset_linked_songs(&p.uuid));
                if linked_slugs.iter().any(|s| s == &item.slug) {
                    let will_re_auto_match = linked_slugs.len() == 1
                        && linked_slugs[0] == item.slug
                        && bias_library::ai_bank_instrument(&p.bank).is_some()
                        && song_catalog::extract_preset_model_suffix(&p.name, &item.title, &prefixes)
                            .is_some();
                    if will_re_auto_match {
                        auto_rematch.insert(p.uuid.clone());
                    } else {
                        unlinkable.insert(p.uuid.clone());
                    }
                }
            }
            prefixes_by_slug.insert(item.slug.clone(), prefixes);
            explicit_links_by_slug.insert(item.slug.clone(), unlinkable);
            auto_rematch_by_slug.insert(item.slug.clone(), auto_rematch);
        }
        let expanded_has_copyable = a
            .songs_expand
            .as_deref()
            .map(|sl| a.catalog.has_copyable_preset_sets(sl, &all_p))
            .unwrap_or(false);
        let active_is_linked_to_cur = !a.preset_uuid.is_empty()
            && !cur_slug.is_empty()
            && linked_songs_cache
                .entry(a.preset_uuid.clone())
                .or_insert_with(|| a.catalog.preset_linked_songs(&a.preset_uuid))
                .iter()
                .any(|s| s == &cur_slug);
        let pc_m = BiasLibrary::global().load_preset_pc_map();
        (
            rb,
            lb,
            items,
            prefixes_by_slug,
            explicit_links_by_slug,
            auto_rematch_by_slug,
            expanded_has_copyable,
            pc_m,
            a.preset_uuid.clone(),
            a.active_preset_set.as_ref().map(|s| s.id.clone()),
            cur_slug,
            a.songs_expand.clone(),
            a.preset_uuid.clone(),
            a.preset_name.clone(),
            a.preset_bank.clone(),
            a.active_preset_set.is_some(),
            active_is_linked_to_cur,
            a.song.clone(),
        )
    };
    clear_box(&rows_box);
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
            let prefixes = prefixes_by_slug
                .get(&item.slug)
                .cloned()
                .unwrap_or_default();
            let setups = song_catalog::partition_song_setups(&item.linked, &item.preset_sets);
            let sub = gtk4::Box::new(Orientation::Vertical, 3);
            sub.add_css_class("song-presets-sub");
            let mut missing_pc = false;

            for pset in &setups.sets {
                let inst_lbl = if pset.instrument == "guitar" { "Guitar" } else { "Bass" };
                let short = song_catalog::preset_short_label(&pset.label, &item.title, &prefixes);
                let has_all_pc = !pset.has_missing_pc(&pc_map);
                if !has_all_pc {
                    missing_pc = true;
                }
                let ib = Button::new();
                ib.add_css_class("song-sub-item");
                ib.set_focusable(false);
                ib.set_focus_on_click(false);
                if cur_set_id.as_deref() == Some(pset.id.as_str()) {
                    ib.add_css_class("song-row-on");
                }
                let ir = gtk4::Box::new(Orientation::Horizontal, 6);
                let il = Label::builder().label(&short).xalign(0.0).hexpand(true).build();
                il.add_css_class("song-row-title");
                il.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                ir.append(&il);
                let cap_pill = Label::builder()
                    .label(&format!("{} · {}", inst_lbl, pset.scene_count()))
                    .build();
                cap_pill.add_css_class("song-pill");
                ir.append(&cap_pill);
                if !has_all_pc {
                    let warn_pill = Label::builder().label("Sync MIDI").build();
                    warn_pill.add_css_class("song-pill");
                    warn_pill.add_css_class("song-pill-warn");
                    ir.append(&warn_pill);
                }
                ib.set_child(Some(&ir));
                let app_p = app.clone();
                let sl_p = item.slug.clone();
                let set_clone = pset.clone();
                let member0_bank = item
                    .linked
                    .get(&pset.instrument)
                    .iter()
                    .find(|p| pset.member_uuids.first().map(|u| u.as_str()) == Some(p.uuid.as_str()))
                    .map(|p| p.bank.clone())
                    .unwrap_or_else(|| if pset.instrument == "guitar" { "AI Guitar".to_string() } else { "AI Bass".to_string() });
                ib.connect_clicked(move |_| {
                    set_songs_open(&app_p, false);
                    let member0_uuid = set_clone.member_uuids.first().cloned().unwrap_or_default();
                    let ik = set_clone.instrument.clone();
                    let same = {
                        let mut a = app_p.borrow_mut();
                        a.manual_slug = Some(sl_p.clone());
                        a.active_preset_set = Some(set_clone.clone());
                        a.preset_uuid = member0_uuid.clone();
                        a.preset_name = set_clone.label.clone();
                        a.preset_bank = member0_bank.clone();
                        a.active_preset_linked_slug = sl_p.clone();
                        a.last_song = sl_p.clone();
                        a.last_preset_set_id = set_clone.id.clone();
                        a.last_preset_uuid.clear();
                        a.auto_last_key = None;
                        save_current_prefs(&a);
                        a.song.as_ref().map(|s| s.slug == sl_p).unwrap_or(false)
                    };
                    let will_auto_switch = if same {
                        set_timeline_inst(&app_p, &ik);
                        let (edit_open, loop_open, will_auto) = {
                            let mut a = app_p.borrow_mut();
                            let markers = a.active_timeline_markers();
                            a.markers = markers.clone();
                            a.edit_picker_row = None;
                            a.auto_last_key = None;
                            if let Some(ref ab) = a.auto_btn {
                                ab.set_sensitive(!markers.is_empty());
                            }
                            refresh_edit_set_bar(&a);
                            let will_auto = will_auto_switch_for_markers(a.auto_switch, &a.markers);
                            (a.edit_open, a.loop_open, will_auto)
                        };
                        if edit_open {
                            rebuild_edit_rows(&app_p);
                            schedule_reposition_toolbar_dropdowns(&app_p);
                        }
                        if loop_open {
                            rebuild_loop_rows(&app_p);
                        }
                        let pref = {
                            let a = app_p.borrow();
                            let slug = a.song.as_ref().map(|s| s.slug.as_str()).unwrap_or("");
                            a.active_tab_part_key()
                                .and_then(|k| a.catalog.preferred_tabs_part(slug, &k))
                        };
                        if let Some(pi) = pref {
                            let mut a = app_p.borrow_mut();
                            if let Some(ref sc) = a.tab_score {
                                if pi < sc.parts.len() {
                                    a.tab_part_idx = pi;
                                    recompute_tab_slots(&mut a);
                                }
                            }
                        }
                        if app_p.borrow().tabs_open {
                            refresh_tabs_widgets(&app_p);
                        }
                        will_auto
                    } else {
                        let info_opt = {
                            let a = app_p.borrow();
                            a.catalog.load_song_by_slug(&sl_p, &BiasLibrary::global().list_presets(), &ik)
                        };
                        if let Some(info) = info_opt {
                            render_song_info(&app_p, info, true, true, false);
                            let a = app_p.borrow();
                            will_auto_switch_for_markers(a.auto_switch, &a.markers)
                        } else {
                            false
                        }
                    };
                    rebuild_scene_semaphore(&app_p);
                    if !will_auto_switch && !member0_uuid.is_empty() {
                        send_preset_midi(&member0_uuid);
                    }
                    {
                        let mut a = app_p.borrow_mut();
                        if a.bias_state != BiasWinState::Stopped {
                            a.active_scene = Some(BiasLibrary::global().resolve_bias_scene(&member0_uuid));
                            refresh_scene_btns(&a);
                        }
                    }
                    refresh_player_widgets(&app_p.borrow());
                    maybe_auto_switch(&app_p, true);
                });
                if pset.origin == song_catalog::PresetSetOrigin::Manual {
                    let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
                    row_wrap.add_css_class("pset-row-box");
                    ib.set_hexpand(true);
                    row_wrap.append(&ib);
                    let edit_btn = Button::with_label("✎");
                    edit_btn.add_css_class("loop-rename-btn");
                    edit_btn.set_tooltip_text(Some("Edit Preset Set"));
                    edit_btn.set_focusable(false);
                    edit_btn.set_focus_on_click(false);
                    let app_e = app.clone();
                    let sl_e = item.slug.clone();
                    let st_e = item.title.clone();
                    let set_e = pset.clone();
                    edit_btn.connect_clicked(move |_| {
                        set_songs_open(&app_e, false);
                        open_preset_set_dialog(&app_e, &sl_e, &st_e, Some(set_e.clone()), false);
                    });
                    row_wrap.append(&edit_btn);
                    sub.append(&row_wrap);
                } else {
                    sub.append(&ib);
                }
            }

            let mut effects = Vec::new();
            for p in &setups.standalone_bass {
                effects.push(("bass", p.clone()));
            }
            for p in &setups.standalone_guitar {
                effects.push(("guitar", p.clone()));
            }

            for (ik, pinfo) in effects {
                let inst_lbl = if ik == "guitar" { "Guitar" } else { "Bass" };
                let short = song_catalog::preset_short_label(&pinfo.name, &item.title, &prefixes);
                let has_pc = pc_map.contains_key(&pinfo.uuid);
                if !has_pc {
                    missing_pc = true;
                }
                let ib = Button::new();
                ib.add_css_class("song-sub-item");
                ib.set_focusable(false);
                ib.set_focus_on_click(false);
                if cur_set_id.is_none() && pinfo.uuid == cur_uuid {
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
                        a.active_preset_set = None;
                        a.preset_uuid = p_clone.uuid.clone();
                        a.preset_name = p_clone.name.clone();
                        a.preset_bank = p_clone.bank.clone();
                        a.active_preset_linked_slug = sl_p.clone();
                        a.last_song = sl_p.clone();
                        a.last_preset_uuid = u_p.clone();
                        a.last_preset_set_id.clear();
                        a.auto_last_key = None;
                        save_current_prefs(&a);
                        a.song.as_ref().map(|s| s.slug == sl_p).unwrap_or(false)
                    };
                    if same {
                        set_timeline_inst(&app_p, ik);
                        let (edit_open, loop_open) = {
                            let mut a = app_p.borrow_mut();
                            let markers = a.active_timeline_markers();
                            a.markers = markers.clone();
                            a.edit_picker_row = None;
                            a.auto_last_key = None;
                            if let Some(ref ab) = a.auto_btn {
                                ab.set_sensitive(!markers.is_empty());
                            }
                            refresh_edit_set_bar(&a);
                            (a.edit_open, a.loop_open)
                        };
                        if edit_open {
                            rebuild_edit_rows(&app_p);
                            schedule_reposition_toolbar_dropdowns(&app_p);
                        }
                        if loop_open {
                            rebuild_loop_rows(&app_p);
                        }
                    } else {
                        let info_opt = {
                            let a = app_p.borrow();
                            a.catalog.load_song_by_slug(&sl_p, &BiasLibrary::global().list_presets(), ik)
                        };
                        if let Some(info) = info_opt {
                            render_song_info(&app_p, info, true, true, false);
                        }
                    }
                    rebuild_scene_semaphore(&app_p);
                    send_preset_midi(&u_p);
                    {
                        let mut a = app_p.borrow_mut();
                        if a.bias_state != BiasWinState::Stopped {
                            a.active_scene = Some(BiasLibrary::global().resolve_bias_scene(&u_p));
                            refresh_scene_btns(&a);
                        }
                    }
                    refresh_player_widgets(&app_p.borrow());
                    maybe_auto_switch(&app_p, true);
                });
                let is_explicit_link = explicit_links_by_slug
                    .get(&item.slug)
                    .map(|s| s.contains(&pinfo.uuid))
                    .unwrap_or(false);
                let is_auto_rematch = auto_rematch_by_slug
                    .get(&item.slug)
                    .map(|s| s.contains(&pinfo.uuid))
                    .unwrap_or(false);
                if is_auto_rematch {
                    ib.set_tooltip_text(Some(
                        "Auto-matched to this Song by title/prefix (cannot unlink)",
                    ));
                }
                if is_explicit_link {
                    let row_wrap = gtk4::Box::new(Orientation::Horizontal, 4);
                    row_wrap.add_css_class("pset-row-box");
                    ib.set_hexpand(true);
                    row_wrap.append(&ib);
                    let unlink_btn = Button::with_label("×");
                    unlink_btn.add_css_class("edit-del");
                    unlink_btn.set_tooltip_text(Some("Unlink Preset from this Song"));
                    unlink_btn.set_focusable(false);
                    unlink_btn.set_focus_on_click(false);
                    let app_u = app.clone();
                    let sl_u = item.slug.clone();
                    let uuid_u = pinfo.uuid.clone();
                    unlink_btn.connect_clicked(move |_| {
                        let res = {
                            let mut a = app_u.borrow_mut();
                            a.catalog.unlink_preset_from_song(&uuid_u, &sl_u)
                        };
                        match res {
                            Ok(removed) => {
                                if removed {
                                    let mut a = app_u.borrow_mut();
                                    if a.preset_uuid == uuid_u
                                        && a.active_preset_set.is_none()
                                        && a.active_preset_linked_slug == sl_u
                                    {
                                        a.active_preset_linked_slug.clear();
                                    }
                                    a.auto_last_key = None;
                                    drop(a);
                                    rebuild_songs_rows(&app_u);
                                    refresh_player_widgets(&app_u.borrow());
                                }
                            }
                            Err(e) => {
                                eprintln!(
                                    "failed to unlink preset '{uuid_u}' from '{sl_u}': {e}"
                                );
                            }
                        }
                    });
                    row_wrap.append(&unlink_btn);
                    sub.append(&row_wrap);
                } else {
                    sub.append(&ib);
                }
            }

            let pset_actions = gtk4::Box::new(Orientation::Horizontal, 4);
            let new_set_btn = Button::new();
            new_set_btn.add_css_class("song-sub-item");
            new_set_btn.set_hexpand(true);
            new_set_btn.set_focusable(false);
            new_set_btn.set_focus_on_click(false);
            let nsl = Label::builder().label("+ New Preset Set…").xalign(0.0).hexpand(true).build();
            nsl.add_css_class("song-sub-new");
            new_set_btn.set_child(Some(&nsl));
            let app_ns = app.clone();
            let sl_ns = item.slug.clone();
            let st_ns = item.title.clone();
            new_set_btn.connect_clicked(move |_| {
                set_songs_open(&app_ns, false);
                open_preset_set_dialog(&app_ns, &sl_ns, &st_ns, None, false);
            });
            pset_actions.append(&new_set_btn);

            let copy_set_btn = Button::new();
            copy_set_btn.add_css_class("song-sub-item");
            copy_set_btn.set_focusable(false);
            copy_set_btn.set_focus_on_click(false);
            copy_set_btn.set_sensitive(expanded_has_copyable);
            copy_set_btn.set_tooltip_text(Some(if expanded_has_copyable {
                "Copy a Preset Set from another Song"
            } else {
                "No Preset Sets on other Songs to copy."
            }));
            let csl = Label::builder().label("Copy from…").xalign(0.5).build();
            csl.add_css_class("song-row-dur");
            copy_set_btn.set_child(Some(&csl));
            let app_cp = app.clone();
            let sl_cp = item.slug.clone();
            let st_cp = item.title.clone();
            copy_set_btn.connect_clicked(move |_| {
                set_songs_open(&app_cp, false);
                open_preset_set_dialog(&app_cp, &sl_cp, &st_cp, None, true);
            });
            pset_actions.append(&copy_set_btn);
            sub.append(&pset_actions);

            let none_btn = Button::new();
            none_btn.add_css_class("song-sub-item");
            none_btn.set_focusable(false);
            none_btn.set_focus_on_click(false);
            let nl = Label::builder().label("No preset").xalign(0.0).hexpand(true).build();
            nl.add_css_class("song-row-dur");
            none_btn.set_child(Some(&nl));
            let app_n = app.clone();
            let sl_n = item.slug.clone();
            none_btn.connect_clicked(move |_| {
                set_songs_open(&app_n, false);
                let (same, info_opt) = {
                    let mut a = app_n.borrow_mut();
                    a.manual_slug = Some(sl_n.clone());
                    a.active_preset_set = None;
                    a.preset_uuid.clear();
                    a.preset_name.clear();
                    a.preset_bank.clear();
                    a.active_preset_linked_slug.clear();
                    a.last_song = sl_n.clone();
                    a.last_preset_uuid.clear();
                    a.last_preset_set_id.clear();
                    a.auto_last_key = None;
                    save_current_prefs(&a);
                    let same = a.song.as_ref().map(|s| s.slug == sl_n).unwrap_or(false);
                    let info = if same {
                        None
                    } else {
                        let ti = a.timeline_inst.clone();
                        a.catalog.load_song_by_slug(&sl_n, &BiasLibrary::global().list_presets(), &ti)
                    };
                    (same, info)
                };
                if !same {
                    if let Some(info) = info_opt {
                        render_song_info(&app_n, info, false, false, false);
                    }
                } else {
                    let (edit_open, loop_open) = {
                        let mut a = app_n.borrow_mut();
                        let markers = a.active_timeline_markers();
                        a.markers = markers.clone();
                        a.edit_picker_row = None;
                        a.auto_last_key = None;
                        if let Some(ref ab) = a.auto_btn {
                            ab.set_sensitive(!markers.is_empty());
                        }
                        refresh_edit_set_bar(&a);
                        refresh_player_widgets(&a);
                        (a.edit_open, a.loop_open)
                    };
                    if edit_open {
                        rebuild_edit_rows(&app_n);
                        schedule_reposition_toolbar_dropdowns(&app_n);
                    }
                    if loop_open {
                        rebuild_loop_rows(&app_n);
                    }
                }
                rebuild_scene_semaphore(&app_n);
            });
            sub.append(&none_btn);

            let resep_btn = Button::new();
            resep_btn.add_css_class("song-sub-item");
            resep_btn.set_focusable(false);
            resep_btn.set_focus_on_click(false);
            let rl = Label::builder().label("Re-separate Audio Mixes…").xalign(0.0).hexpand(true).build();
            rl.add_css_class("song-row-dur");
            resep_btn.set_child(Some(&rl));
            let app_rs = app.clone();
            let sl_rs = item.slug.clone();
            let tl_rs = item.title.clone();
            resep_btn.connect_clicked(move |_| {
                set_songs_open(&app_rs, false);
                open_stem_dialog(&app_rs, Some((sl_rs.clone(), tl_rs.clone())));
            });
            sub.append(&resep_btn);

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
        if !active_set_some && !active_puuid.is_empty() && !active_is_linked_to_cur {
            link_box.set_visible(true);
            let il = if song_catalog::infer_instrument_from_bank(&active_bname) == "guitar" {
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
            lb.connect_clicked(move |_| {
                let res = {
                    let mut a = app_l.borrow_mut();
                    a.catalog.link_preset_to_song(&pu, &sl)
                };
                match res {
                    Ok(()) => {
                        let mut a = app_l.borrow_mut();
                        if a.preset_uuid == pu {
                            a.active_preset_linked_slug = sl.clone();
                        }
                        a.auto_last_key = None;
                        drop(a);
                        rebuild_songs_rows(&app_l);
                        refresh_player_widgets(&app_l.borrow());
                    }
                    Err(e) => {
                        eprintln!("failed to link preset '{pu}' to '{sl}': {e}");
                    }
                }
            });
            link_box.append(&lb);
        } else {
            link_box.set_visible(false);
        }
    } else {
        link_box.set_visible(false);
    }
}

fn refresh_songs_add_btn(a: &App) {
    let Some(ref btn) = a.songs_add_btn else {
        return;
    };
    if let Some(ref slug) = a.stem_running_slug {
        let pct = (a.stem_progress * 100.0).round().clamp(0.0, 100.0) as i32;
        btn.set_label(&format!("Separating {slug}… {pct}%"));
        btn.add_css_class("stem-running");
    } else {
        btn.set_label("+ Add / Separate Song");
        btn.remove_css_class("stem-running");
    }
}

fn sync_app_after_preset_set_change(
    app: &Rc<RefCell<App>>,
    slug: &str,
    deleted_id: Option<&str>,
    updated_id: Option<&str>,
) {
    let switch_inst: Option<String> = {
        let mut a = app.borrow_mut();
        let all_p = BiasLibrary::global().list_presets();
        let fresh_sets = if a.song.as_ref().map(|s| s.slug == slug).unwrap_or(false) {
            let linked = a.catalog.linked_presets(slug, &all_p);
            let psets = a.catalog.song_preset_sets(slug, &all_p);
            if let Some(ref mut s) = a.song {
                s.linked = linked;
                s.preset_sets = psets.clone();
            }
            psets
        } else {
            Vec::new()
        };

        let mut next_inst = None;
        if let Some(del_id) = deleted_id {
            let active_match = a.active_preset_set.as_ref().map(|s| s.id == del_id).unwrap_or(false);
            let pref_match = a.last_preset_set_id == del_id;
            if active_match {
                a.active_preset_set = None;
                a.preset_uuid.clear();
                a.preset_name.clear();
                a.preset_bank.clear();
                a.active_preset_linked_slug.clear();
                a.auto_last_key = None;
                a.active_scene = None;
                a.edit_picker_row = None;
                let markers = a.active_timeline_markers();
                a.markers = markers.clone();
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!markers.is_empty());
                }
                refresh_edit_set_bar(&a);
            }
            if pref_match {
                a.last_preset_set_id.clear();
            }
            if active_match || pref_match {
                save_current_prefs(&a);
            }
        }
        if let Some(upd_id) = updated_id {
            let active_match = a.active_preset_set.as_ref().map(|s| s.id == upd_id).unwrap_or(false);
            if active_match {
                if let Some(new_set) = fresh_sets.iter().find(|s| s.id == upd_id).cloned() {
                    a.preset_name = new_set.label.clone();
                    if !new_set.member_uuids.iter().any(|u| u == &a.preset_uuid) {
                        a.preset_uuid = new_set.member_uuids.first().cloned().unwrap_or_default();
                    }
                    let cap = new_set.scene_count();
                    a.active_scene = a.active_scene.map(|sc| sc.clamp(1, cap));
                    if new_set.instrument != a.timeline_inst {
                        next_inst = Some(new_set.instrument.clone());
                    }
                    a.active_preset_set = Some(new_set);
                    a.edit_picker_row = None;
                    let markers = a.active_timeline_markers();
                    a.markers = markers.clone();
                    if let Some(ref ab) = a.auto_btn {
                        ab.set_sensitive(!markers.is_empty());
                    }
                    refresh_edit_set_bar(&a);
                    a.auto_last_key = None;
                }
            }
        }
        next_inst
    };
    if let Some(ik) = switch_inst {
        set_timeline_inst(app, &ik);
    }
    if app.borrow().edit_open {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
    }
    rebuild_scene_semaphore(app);
    refresh_player_widgets(&app.borrow());
    if app.borrow().songs_open {
        rebuild_songs_rows(app);
    }
}

fn open_preset_set_dialog(
    app: &Rc<RefCell<App>>,
    slug: &str,
    song_title: &str,
    edit_set: Option<song_catalog::PresetSet>,
    open_copy_picker: bool,
) {
    struct EditorState {
        instrument: String,
        members: Vec<String>,
        show_all: bool,
    }

    let (
        parent,
        editor_ctx,
        linked,
        all_presets,
        shared_other_uuids,
        copyable_sets,
        pc_map,
        default_inst,
    ) = {
        let a = app.borrow();
        let all_presets = BiasLibrary::global().list_presets();
        let editor_ctx = a.catalog.preset_set_editor_context(slug);
        let linked = a.catalog.linked_presets(slug, &all_presets);
        let shared_other_uuids: std::collections::HashSet<String> = all_presets
            .iter()
            .filter(|p| {
                a.catalog
                    .preset_linked_songs(&p.uuid)
                    .iter()
                    .any(|s| s != slug)
            })
            .map(|p| p.uuid.clone())
            .collect();
        let copyable_sets = if edit_set.is_none() {
            a.catalog.copyable_preset_sets(slug, &all_presets)
        } else {
            Vec::new()
        };
        let default_inst = if a.timeline_inst == "guitar" {
            "guitar".to_string()
        } else {
            "bass".to_string()
        };
        (
            a.win.clone(),
            editor_ctx,
            linked,
            all_presets,
            shared_other_uuids,
            copyable_sets,
            BiasLibrary::global().load_preset_pc_map(),
            default_inst,
        )
    };

    let prefixes = editor_ctx.match_prefixes;
    let existing_records = editor_ctx.existing_records;
    let editing_id = edit_set.as_ref().map(|s| s.id.clone());
    let claimed_by_other_manual: std::collections::HashSet<String> = existing_records
        .iter()
        .filter(|r| {
            r.origin == song_catalog::PresetSetOrigin::Manual
                && editing_id.as_deref() != Some(r.id.as_str())
        })
        .flat_map(|r| r.members.iter().cloned())
        .collect();
    let linked_uuids: std::collections::HashSet<String> = linked
        .bass
        .iter()
        .chain(linked.guitar.iter())
        .map(|p| p.uuid.clone())
        .collect();
    let preset_by_uuid: std::collections::HashMap<String, PresetInfo> = all_presets
        .iter()
        .cloned()
        .map(|p| (p.uuid.clone(), p))
        .collect();

    let init_inst = edit_set
        .as_ref()
        .map(|s| {
            if s.instrument == "guitar" {
                "guitar".to_string()
            } else {
                "bass".to_string()
            }
        })
        .unwrap_or(default_inst);
    let init_label = edit_set.as_ref().map(|s| s.label.clone()).unwrap_or_default();
    let init_members = edit_set
        .as_ref()
        .map(|s| s.member_uuids.clone())
        .unwrap_or_default();

    let dwin = Window::builder()
        .title(if editing_id.is_some() {
            "Edit Preset Set"
        } else {
            "New Preset Set"
        })
        .default_width(500)
        .resizable(true)
        .modal(true)
        .transient_for(&parent)
        .build();
    dwin.add_css_class("stem-dialog");

    let key_ctrl = EventControllerKey::new();
    let dwin_esc = dwin.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, _| {
        if key == gtk4::gdk::Key::Escape {
            dwin_esc.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    dwin.add_controller(key_ctrl);

    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.set_margin_start(14);
    root.set_margin_end(14);
    root.set_margin_top(12);
    root.set_margin_bottom(12);

    let song_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let song_lbl = Label::builder()
        .label(&format!("Song: {song_title}"))
        .xalign(0.0)
        .hexpand(true)
        .build();
    song_lbl.add_css_class("song-row-dur");
    song_row.append(&song_lbl);

    let copy_panel = gtk4::Box::new(Orientation::Vertical, 4);
    let copy_btn = if editing_id.is_none() {
        let btn = Button::with_label("Copy from…");
        btn.add_css_class("seg-btn");
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        btn.set_sensitive(!copyable_sets.is_empty());
        btn.set_tooltip_text(Some(if copyable_sets.is_empty() {
            "No Preset Sets on other Songs to copy."
        } else {
            "Pre-fill from another Song's Preset Set"
        }));
        if open_copy_picker && !copyable_sets.is_empty() {
            btn.add_css_class("seg-on");
        }
        let cp_toggle = copy_panel.clone();
        btn.connect_clicked(move |b| {
            let show = !cp_toggle.is_visible();
            cp_toggle.set_visible(show);
            if show {
                b.add_css_class("seg-on");
            } else {
                b.remove_css_class("seg-on");
            }
        });
        song_row.append(&btn);
        Some(btn)
    } else {
        None
    };
    root.append(&song_row);

    let copy_list_box = gtk4::Box::new(Orientation::Vertical, 4);
    if editing_id.is_none() {
        copy_panel.set_visible(open_copy_picker && !copyable_sets.is_empty());
        let copy_hdr = Label::builder()
            .label("COPY FROM ANOTHER SONG")
            .xalign(0.0)
            .build();
        copy_hdr.add_css_class("loop-hdr");
        copy_panel.append(&copy_hdr);

        if copyable_sets.is_empty() {
            let empty = Label::builder()
                .label("No Preset Sets on other Songs to copy.")
                .xalign(0.0)
                .wrap(true)
                .build();
            empty.add_css_class("edit-empty");
            copy_panel.append(&empty);
        } else {
            let copy_scroll = ScrolledWindow::new();
            copy_scroll.add_css_class("edit-scroll");
            copy_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
            copy_scroll.set_propagate_natural_height(true);
            copy_scroll.set_max_content_height(180);
            copy_scroll.set_child(Some(&copy_list_box));
            copy_panel.append(&copy_scroll);
        }
        root.append(&copy_panel);
    }

    let name_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let name_lbl = Label::builder().label("Name").xalign(0.0).build();
    name_lbl.add_css_class("loop-hdr");
    name_lbl.set_size_request(76, -1);
    let name_entry = Entry::builder()
        .placeholder_text("e.g. Live Set")
        .hexpand(true)
        .build();
    name_entry.set_text(&init_label);
    name_entry.add_css_class("edit-time");
    name_row.append(&name_lbl);
    name_row.append(&name_entry);
    root.append(&name_row);

    let inst_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let inst_lbl = Label::builder().label("Instrument").xalign(0.0).build();
    inst_lbl.add_css_class("loop-hdr");
    inst_lbl.set_size_request(76, -1);
    let inst_seg = gtk4::Box::new(Orientation::Horizontal, 2);
    inst_seg.add_css_class("seg-group");
    let bass_btn = Button::with_label("Bass");
    bass_btn.add_css_class("seg-btn");
    bass_btn.set_focusable(false);
    bass_btn.set_focus_on_click(false);
    let guitar_btn = Button::with_label("Guitar");
    guitar_btn.add_css_class("seg-btn");
    guitar_btn.set_focusable(false);
    guitar_btn.set_focus_on_click(false);
    inst_seg.append(&bass_btn);
    inst_seg.append(&guitar_btn);
    inst_row.append(&inst_lbl);
    inst_row.append(&inst_seg);
    root.append(&inst_row);

    let sel_hdr_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let sel_hdr = Label::builder().label("SELECTED PRESETS (2–4)").xalign(0.0).hexpand(true).build();
    sel_hdr.add_css_class("loop-hdr");
    let sel_count_lbl = Label::builder().label("").xalign(1.0).build();
    sel_count_lbl.add_css_class("song-row-dur");
    sel_hdr_row.append(&sel_hdr);
    sel_hdr_row.append(&sel_count_lbl);
    root.append(&sel_hdr_row);

    let sel_box = gtk4::Box::new(Orientation::Vertical, 4);
    root.append(&sel_box);

    let avail_hdr_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let avail_hdr = Label::builder().label("AVAILABLE PRESETS").xalign(0.0).hexpand(true).build();
    avail_hdr.add_css_class("loop-hdr");
    let show_all_chk = CheckButton::with_label("Show all presets");
    show_all_chk.set_focusable(false);
    avail_hdr_row.append(&avail_hdr);
    avail_hdr_row.append(&show_all_chk);
    root.append(&avail_hdr_row);

    let avail_scroll = ScrolledWindow::new();
    avail_scroll.add_css_class("edit-scroll");
    avail_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    avail_scroll.set_propagate_natural_height(true);
    avail_scroll.set_min_content_height(110);
    avail_scroll.set_max_content_height(200);
    let avail_box = gtk4::Box::new(Orientation::Vertical, 4);
    avail_scroll.set_child(Some(&avail_box));
    root.append(&avail_scroll);

    let err_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    err_lbl.add_css_class("pset-err-lbl");
    err_lbl.set_visible(false);
    root.append(&err_lbl);

    let footer = gtk4::Box::new(Orientation::Horizontal, 8);
    let del_btn = Button::with_label("Delete");
    del_btn.add_css_class("stem-cancel-btn");
    del_btn.set_focusable(false);
    del_btn.set_focus_on_click(false);
    del_btn.set_visible(editing_id.is_some());
    footer.append(&del_btn);

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&spacer);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.add_css_class("seg-btn");
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    let dwin_cancel = dwin.clone();
    cancel_btn.connect_clicked(move |_| dwin_cancel.close());
    footer.append(&cancel_btn);

    let save_btn = Button::with_label(if editing_id.is_some() {
        "Save Changes"
    } else {
        "Create Preset Set"
    });
    save_btn.add_css_class("stem-primary-btn");
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    footer.append(&save_btn);
    root.append(&footer);

    dwin.set_child(Some(&root));

    let state = Rc::new(RefCell::new(EditorState {
        instrument: init_inst,
        members: init_members,
        show_all: false,
    }));

    let rebuild_fn: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let sync_save_btn = {
        let name_entry_c = name_entry.clone();
        let save_btn_c = save_btn.clone();
        let state_c = state.clone();
        Rc::new(move || {
            let n = state_c.borrow().members.len();
            let valid_name = !name_entry_c.text().trim().is_empty();
            let valid_count =
                (song_catalog::MIN_PRESET_SET_MEMBERS..=song_catalog::MAX_PRESET_SET_MEMBERS).contains(&n);
            save_btn_c.set_sensitive(valid_name && valid_count);
        })
    };

    let rebuild_cb: Rc<dyn Fn()> = {
        let state_c = state.clone();
        let bass_btn_c = bass_btn.clone();
        let guitar_btn_c = guitar_btn.clone();
        let sel_count_c = sel_count_lbl.clone();
        let sel_box_c = sel_box.clone();
        let avail_box_c = avail_box.clone();
        let err_lbl_c = err_lbl.clone();
        let linked_c = linked.clone();
        let linked_uuids_c = linked_uuids.clone();
        let shared_other_c = shared_other_uuids.clone();
        let all_presets_c = all_presets.clone();
        let preset_by_uuid_c = preset_by_uuid.clone();
        let claimed_c = claimed_by_other_manual.clone();
        let pc_map_c = pc_map.clone();
        let song_title_c = song_title.to_string();
        let prefixes_c = prefixes.clone();
        let sync_save_c = sync_save_btn.clone();
        let rebuild_holder = rebuild_fn.clone();

        Rc::new(move || {
            let (inst, members, show_all) = {
                let st = state_c.borrow();
                (st.instrument.clone(), st.members.clone(), st.show_all)
            };
            if inst == "guitar" {
                guitar_btn_c.add_css_class("seg-on");
                bass_btn_c.remove_css_class("seg-on");
            } else {
                bass_btn_c.add_css_class("seg-on");
                guitar_btn_c.remove_css_class("seg-on");
            }

            let count_txt = if members.len() < song_catalog::MIN_PRESET_SET_MEMBERS {
                format!(
                    "{} / {} selected · need at least {}",
                    members.len(),
                    song_catalog::MAX_PRESET_SET_MEMBERS,
                    song_catalog::MIN_PRESET_SET_MEMBERS
                )
            } else {
                format!(
                    "{} / {} selected · {} Scenes",
                    members.len(),
                    song_catalog::MAX_PRESET_SET_MEMBERS,
                    members.len() * 4
                )
            };
            sel_count_c.set_label(&count_txt);

            clear_box(&sel_box_c);
            if members.is_empty() {
                let empty = Label::builder()
                    .label("Add 2–4 Presets below in the order you want Scenes 1..N.")
                    .xalign(0.0)
                    .build();
                empty.add_css_class("edit-empty");
                sel_box_c.append(&empty);
            } else {
                let len = members.len();
                for (idx, uuid) in members.iter().enumerate() {
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    row.add_css_class("pset-sel-row");
                    let range_lbl = Label::builder()
                        .label(&preset_set_scene_range_label(idx))
                        .build();
                    range_lbl.add_css_class("pset-range-pill");
                    row.append(&range_lbl);

                    let display = preset_by_uuid_c
                        .get(uuid)
                        .map(|p| song_catalog::preset_short_label(&p.name, &song_title_c, &prefixes_c))
                        .unwrap_or_else(|| format!("Missing ({uuid})"));
                    let nl = Label::builder()
                        .label(&display)
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    nl.add_css_class("song-row-title");
                    nl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    row.append(&nl);

                    if !pc_map_c.contains_key(uuid) {
                        let pill = Label::builder().label("Sync MIDI").build();
                        pill.add_css_class("song-pill");
                        pill.add_css_class("song-pill-warn");
                        row.append(&pill);
                    }

                    let up_btn = Button::with_label("↑");
                    up_btn.add_css_class("pset-order-btn");
                    up_btn.set_focusable(false);
                    up_btn.set_focus_on_click(false);
                    up_btn.set_sensitive(idx > 0);
                    let st_u = state_c.clone();
                    let rh_u = rebuild_holder.clone();
                    let err_u = err_lbl_c.clone();
                    up_btn.connect_clicked(move |_| {
                        if reorder_preset_set_members(&mut st_u.borrow_mut().members, idx, -1) {
                            err_u.set_visible(false);
                            if let Some(ref f) = *rh_u.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&up_btn);

                    let dn_btn = Button::with_label("↓");
                    dn_btn.add_css_class("pset-order-btn");
                    dn_btn.set_focusable(false);
                    dn_btn.set_focus_on_click(false);
                    dn_btn.set_sensitive(idx + 1 < len);
                    let st_d = state_c.clone();
                    let rh_d = rebuild_holder.clone();
                    let err_d = err_lbl_c.clone();
                    dn_btn.connect_clicked(move |_| {
                        if reorder_preset_set_members(&mut st_d.borrow_mut().members, idx, 1) {
                            err_d.set_visible(false);
                            if let Some(ref f) = *rh_d.borrow() {
                                f();
                            }
                        }
                    });
                    row.append(&dn_btn);

                    let rm_btn = Button::with_label("×");
                    rm_btn.add_css_class("edit-del");
                    rm_btn.set_focusable(false);
                    rm_btn.set_focus_on_click(false);
                    let st_r = state_c.clone();
                    let rh_r = rebuild_holder.clone();
                    let err_r = err_lbl_c.clone();
                    let uuid_r = uuid.clone();
                    rm_btn.connect_clicked(move |_| {
                        st_r.borrow_mut().members.retain(|u| u != &uuid_r);
                        err_r.set_visible(false);
                        if let Some(ref f) = *rh_r.borrow() {
                            f();
                        }
                    });
                    row.append(&rm_btn);

                    sel_box_c.append(&row);
                }
            }

            clear_box(&avail_box_c);
            let selected_set: std::collections::HashSet<&str> =
                members.iter().map(|s| s.as_str()).collect();
            let mut shown_uuids: std::collections::HashSet<&str> = std::collections::HashSet::new();
            let mut candidates: Vec<(&PresetInfo, bool)> = Vec::new();
            for p in linked_c.get(&inst) {
                if !selected_set.contains(p.uuid.as_str())
                    && !claimed_c.contains(&p.uuid)
                    && shown_uuids.insert(p.uuid.as_str())
                {
                    candidates.push((p, true));
                }
            }
            if show_all {
                for p in &all_presets_c {
                    if song_catalog::infer_instrument_from_bank(&p.bank) == inst
                        && !selected_set.contains(p.uuid.as_str())
                        && !claimed_c.contains(&p.uuid)
                        && shown_uuids.insert(p.uuid.as_str())
                    {
                        let is_linked = linked_uuids_c.contains(&p.uuid);
                        candidates.push((p, is_linked));
                    }
                }
            }

            if candidates.is_empty() {
                let msg = if show_all {
                    "No more available Presets for this Instrument."
                } else {
                    "No more linked Presets for this Song. Enable \"Show all presets\" to include others."
                };
                let empty = Label::builder().label(msg).xalign(0.0).wrap(true).build();
                empty.add_css_class("edit-empty");
                avail_box_c.append(&empty);
            } else {
                let can_add = members.len() < song_catalog::MAX_PRESET_SET_MEMBERS;
                for (p, is_linked) in candidates {
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    row.add_css_class("pset-avail-row");
                    let nl = Label::builder()
                        .label(&p.name)
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    nl.add_css_class("song-row-title");
                    nl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
                    row.append(&nl);

                    if !is_linked {
                        let pill_txt = if shared_other_c.contains(&p.uuid) {
                            "Shared"
                        } else {
                            "Unlinked"
                        };
                        let pill = Label::builder().label(pill_txt).build();
                        pill.add_css_class("song-pill");
                        row.append(&pill);
                    }
                    if !pc_map_c.contains_key(&p.uuid) {
                        let pill = Label::builder().label("Sync MIDI").build();
                        pill.add_css_class("song-pill");
                        pill.add_css_class("song-pill-warn");
                        row.append(&pill);
                    }

                    let add_btn = Button::with_label("+ Add");
                    add_btn.add_css_class("pset-order-btn");
                    add_btn.set_focusable(false);
                    add_btn.set_focus_on_click(false);
                    add_btn.set_sensitive(can_add);
                    let st_a = state_c.clone();
                    let rh_a = rebuild_holder.clone();
                    let err_a = err_lbl_c.clone();
                    let uuid_a = p.uuid.clone();
                    add_btn.connect_clicked(move |_| {
                        let mut st = st_a.borrow_mut();
                        if st.members.len() < song_catalog::MAX_PRESET_SET_MEMBERS
                            && !st.members.iter().any(|u| u == &uuid_a)
                        {
                            st.members.push(uuid_a.clone());
                        }
                        drop(st);
                        err_a.set_visible(false);
                        if let Some(ref f) = *rh_a.borrow() {
                            f();
                        }
                    });
                    row.append(&add_btn);
                    avail_box_c.append(&row);
                }
            }

            sync_save_c();
        })
    };
    *rebuild_fn.borrow_mut() = Some(rebuild_cb.clone());

    if editing_id.is_none() && !copyable_sets.is_empty() {
        for c in &copyable_sets {
            let btn = Button::new();
            btn.add_css_class("song-sub-item");
            btn.set_focusable(false);
            btn.set_focus_on_click(false);

            let col = gtk4::Box::new(Orientation::Vertical, 2);
            let top = gtk4::Box::new(Orientation::Horizontal, 6);
            let lbl = Label::builder()
                .label(&c.label)
                .xalign(0.0)
                .hexpand(true)
                .build();
            lbl.add_css_class("song-row-title");
            lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
            top.append(&lbl);

            let inst_pill = Label::builder()
                .label(if c.instrument == "guitar" {
                    "Guitar"
                } else {
                    "Bass"
                })
                .build();
            inst_pill.add_css_class("song-pill");
            top.append(&inst_pill);

            let origin_pill = Label::builder()
                .label(match c.origin {
                    song_catalog::PresetSetOrigin::AutoGrouped => "Auto",
                    song_catalog::PresetSetOrigin::Manual => "Manual",
                })
                .build();
            origin_pill.add_css_class("song-pill");
            top.append(&origin_pill);

            let count_pill = Label::builder()
                .label(&format!("{} Presets", c.member_uuids.len()))
                .build();
            count_pill.add_css_class("song-pill");
            top.append(&count_pill);

            col.append(&top);

            let detail = format!("{} · {}", c.source_song_title, c.member_names.join(", "));
            let sub_lbl = Label::builder()
                .label(&detail)
                .xalign(0.0)
                .hexpand(true)
                .build();
            sub_lbl.add_css_class("song-row-dur");
            sub_lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
            col.append(&sub_lbl);

            btn.set_child(Some(&col));

            let st_cp = state.clone();
            let ne_cp = name_entry.clone();
            let err_cp = err_lbl.clone();
            let panel_cp = copy_panel.clone();
            let copy_btn_cp = copy_btn.clone();
            let rf_cp = rebuild_cb.clone();
            let copy_label = c.label.clone();
            let copy_inst = if c.instrument == "guitar" {
                "guitar".to_string()
            } else {
                "bass".to_string()
            };
            let copy_members = c.member_uuids.clone();
            btn.connect_clicked(move |_| {
                {
                    let mut st = st_cp.borrow_mut();
                    st.instrument = copy_inst.clone();
                    st.members = copy_members.clone();
                }
                ne_cp.set_text(&copy_label);
                err_cp.set_visible(false);
                panel_cp.set_visible(false);
                if let Some(ref b) = copy_btn_cp {
                    b.remove_css_class("seg-on");
                }
                rf_cp();
            });
            copy_list_box.append(&btn);
        }
    }

    let sync_save_ne = sync_save_btn.clone();
    let err_ne = err_lbl.clone();
    name_entry.connect_changed(move |_| {
        err_ne.set_visible(false);
        sync_save_ne();
    });

    for (btn, target_inst) in [(&bass_btn, "bass"), (&guitar_btn, "guitar")] {
        let st_i = state.clone();
        let rf_i = rebuild_cb.clone();
        let pmap_i = preset_by_uuid.clone();
        let err_i = err_lbl.clone();
        btn.connect_clicked(move |_| {
            let mut st = st_i.borrow_mut();
            if st.instrument == target_inst {
                return;
            }
            st.instrument = target_inst.to_string();
            st.members.retain(|u| {
                pmap_i
                    .get(u)
                    .map(|p| song_catalog::infer_instrument_from_bank(&p.bank) == target_inst)
                    .unwrap_or(false)
            });
            drop(st);
            err_i.set_visible(false);
            rf_i();
        });
    }

    let st_sa = state.clone();
    let rf_sa = rebuild_cb.clone();
    show_all_chk.connect_toggled(move |chk| {
        st_sa.borrow_mut().show_all = chk.is_active();
        rf_sa();
    });

    if let Some(ref id_del_src) = editing_id {
        let app_del = app.clone();
        let slug_del = slug.to_string();
        let id_del = id_del_src.clone();
        let err_del = err_lbl.clone();
        let dwin_del = dwin.clone();
        del_btn.connect_clicked(move |_| {
            let res = {
                let mut a = app_del.borrow_mut();
                a.catalog.delete_manual_preset_set(&slug_del, &id_del)
            };
            match res {
                Ok(()) => {
                    sync_app_after_preset_set_change(&app_del, &slug_del, Some(&id_del), None);
                    dwin_del.close();
                }
                Err(e) => {
                    eprintln!("preset set delete failed: {e}");
                    err_del.set_label(&format!("Delete failed: {e}"));
                    err_del.set_visible(true);
                }
            }
        });
    }

    {
        let app_sv = app.clone();
        let slug_sv = slug.to_string();
        let edit_id_sv = editing_id.clone();
        let all_presets_sv = all_presets.clone();
        let name_entry_sv = name_entry.clone();
        let state_sv = state.clone();
        let err_sv = err_lbl.clone();
        let dwin_sv = dwin.clone();
        save_btn.connect_clicked(move |_| {
            let label = name_entry_sv.text().to_string();
            let (inst, members) = {
                let st = state_sv.borrow();
                (st.instrument.clone(), st.members.clone())
            };
            let res = {
                let mut a = app_sv.borrow_mut();
                if let Some(ref id) = edit_id_sv {
                    a.catalog.update_manual_preset_set(
                        &slug_sv,
                        id,
                        &label,
                        &inst,
                        &members,
                        &all_presets_sv,
                    )
                } else {
                    a.catalog.create_manual_preset_set(
                        &slug_sv,
                        &label,
                        &inst,
                        &members,
                        &all_presets_sv,
                    )
                }
            };
            match res {
                Ok(saved) => {
                    sync_app_after_preset_set_change(
                        &app_sv,
                        &slug_sv,
                        None,
                        Some(&saved.id),
                    );
                    dwin_sv.close();
                }
                Err(e) => {
                    eprintln!("preset set save failed: {e}");
                    err_sv.set_label(&e);
                    err_sv.set_visible(true);
                }
            }
        });
    }

    rebuild_cb();
    dwin.present();
}

fn load_song_by_slug_into_app(app: &Rc<RefCell<App>>, slug: &str) {
    let info_opt = {
        let mut a = app.borrow_mut();
        let ti = a.timeline_inst.clone();
        a.manual_slug = Some(slug.to_string());
        a.last_song = slug.to_string();
        if a.active_preset_set.is_none()
            && !a.preset_uuid.is_empty()
            && a.catalog
                .preset_linked_songs(&a.preset_uuid)
                .iter()
                .any(|s| s == slug)
        {
            a.active_preset_linked_slug = slug.to_string();
        }
        save_current_prefs(&a);
        a.catalog.load_song_by_slug(slug, &BiasLibrary::global().list_presets(), &ti)
    };
    if let Some(info) = info_opt {
        render_song_info(app, info, false, false, true);
    }
}

fn sync_stem_dialog_mode(d: &StemDialogWidgets, slug_override: Option<&str>) {
    let mode = d.mode.get();
    for (btn, active) in [
        (&d.mode_url_btn, mode == StemSourceMode::Url),
        (&d.mode_file_btn, mode == StemSourceMode::LocalFile),
        (&d.mode_resep_btn, mode == StemSourceMode::Reseparate),
    ] {
        if active {
            btn.add_css_class("seg-on");
        } else {
            btn.remove_css_class("seg-on");
        }
    }
    match mode {
        StemSourceMode::Url => {
            d.src_row.set_visible(true);
            d.src_entry.set_placeholder_text(Some("https://www.youtube.com/watch?v=... or video ID"));
            d.browse_btn.set_visible(false);
            d.resep_info_lbl.set_visible(false);
        }
        StemSourceMode::LocalFile => {
            d.src_row.set_visible(true);
            d.src_entry.set_placeholder_text(Some("/path/to/audio.(flac|wav|mp3|m4a|ogg)"));
            d.browse_btn.set_visible(true);
            d.resep_info_lbl.set_visible(false);
        }
        StemSourceMode::Reseparate => {
            d.src_row.set_visible(false);
            d.resep_info_lbl.set_visible(true);
            let sl = slug_override
                .map(|s| s.to_string())
                .unwrap_or_else(|| d.slug_entry.text().trim().to_string());
            let disp = if sl.is_empty() { "<slug>" } else { sl.as_str() };
            d.resep_info_lbl
                .set_label(&format!("Reuses ~/Documents/BIAS-FX2/songs/{disp}/full.flac"));
        }
    }
}

fn sync_stem_dialog_quality(d: &StemDialogWidgets) {
    let q = d.quality.get();
    if q == StemQuality::Sota {
        d.qual_sota_btn.add_css_class("seg-on");
        d.qual_fast_btn.remove_css_class("seg-on");
    } else {
        d.qual_sota_btn.remove_css_class("seg-on");
        d.qual_fast_btn.add_css_class("seg-on");
    }
}

fn ensure_stem_dialog(app: &Rc<RefCell<App>>) -> StemDialogWidgets {
    if let Some(existing) = app.borrow().stem_dialog.clone() {
        return existing;
    }
    let parent = app.borrow().win.clone();
    let dwin = Window::builder()
        .title("Separate Audio Mixes")
        .default_width(520)
        .resizable(true)
        .modal(false)
        .transient_for(&parent)
        .build();
    dwin.add_css_class("stem-dialog");
    dwin.connect_close_request(|w| {
        w.set_visible(false);
        glib::Propagation::Stop
    });

    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.set_margin_top(14);
    root.set_margin_bottom(14);
    root.set_margin_start(14);
    root.set_margin_end(14);

    let mode = Rc::new(Cell::new(StemSourceMode::Url));
    let quality = Rc::new(Cell::new(StemQuality::Sota));
    let slug_manual = Rc::new(Cell::new(false));
    let syncing = Rc::new(Cell::new(false));

    let src_hdr = Label::builder().label("SOURCE").xalign(0.0).build();
    src_hdr.add_css_class("edit-hdr");
    root.append(&src_hdr);

    let mode_row = gtk4::Box::new(Orientation::Horizontal, 2);
    mode_row.add_css_class("seg-group");
    mode_row.set_homogeneous(true);
    let mode_url_btn = Button::with_label("YouTube URL");
    let mode_file_btn = Button::with_label("Local File");
    let mode_resep_btn = Button::with_label("Re-separate");
    for b in [&mode_url_btn, &mode_file_btn, &mode_resep_btn] {
        b.add_css_class("seg-btn");
        b.set_focusable(false);
        b.set_focus_on_click(false);
        mode_row.append(b);
    }
    root.append(&mode_row);

    let src_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let src_entry = Entry::new();
    src_entry.add_css_class("tab-setup-entry");
    src_entry.set_hexpand(true);
    src_row.append(&src_entry);

    let browse_btn = Button::with_label("Browse…");
    browse_btn.add_css_class("tab-small-btn");
    browse_btn.set_focusable(false);
    browse_btn.set_focus_on_click(false);
    browse_btn.set_visible(false);
    src_row.append(&browse_btn);
    root.append(&src_row);

    let resep_info_lbl = Label::builder()
        .label("Reuses ~/Documents/BIAS-FX2/songs/<slug>/full.flac")
        .xalign(0.0)
        .wrap(true)
        .build();
    resep_info_lbl.add_css_class("rec-status-lbl");
    resep_info_lbl.set_visible(false);
    root.append(&resep_info_lbl);

    let title_hdr = Label::builder().label("TITLE").xalign(0.0).build();
    title_hdr.add_css_class("edit-hdr");
    root.append(&title_hdr);
    let title_entry = Entry::new();
    title_entry.add_css_class("tab-setup-entry");
    title_entry.set_placeholder_text(Some("e.g. Tool - Lateralus"));
    root.append(&title_entry);

    let slug_hdr = Label::builder().label("SLUG (FOLDER NAME)").xalign(0.0).build();
    slug_hdr.add_css_class("edit-hdr");
    root.append(&slug_hdr);
    let slug_entry = Entry::new();
    slug_entry.add_css_class("tab-setup-entry");
    slug_entry.set_placeholder_text(Some("e.g. lateralus"));
    root.append(&slug_entry);

    let qual_hdr = Label::builder().label("QUALITY").xalign(0.0).build();
    qual_hdr.add_css_class("edit-hdr");
    root.append(&qual_hdr);
    let qual_row = gtk4::Box::new(Orientation::Horizontal, 2);
    qual_row.add_css_class("seg-group");
    qual_row.set_homogeneous(true);
    let qual_sota_btn = Button::with_label("SOTA (3-Stage, Best)");
    let qual_fast_btn = Button::with_label("Fast (Quick Preview)");
    for b in [&qual_sota_btn, &qual_fast_btn] {
        b.add_css_class("seg-btn");
        b.set_focusable(false);
        b.set_focus_on_click(false);
        qual_row.append(b);
    }
    root.append(&qual_row);

    let sep = gtk4::Box::new(Orientation::Horizontal, 0);
    sep.add_css_class("settings-sep");
    root.append(&sep);

    let status_lbl = Label::builder()
        .label("Ready to separate 9 lossless 48 kHz Audio Mixes.")
        .xalign(0.0)
        .wrap(true)
        .build();
    status_lbl.add_css_class("rec-status-lbl");
    root.append(&status_lbl);

    let progress_bar = ProgressBar::new();
    progress_bar.add_css_class("stem-progress");
    progress_bar.set_fraction(0.0);
    root.append(&progress_bar);

    let log_scroll = ScrolledWindow::new();
    log_scroll.add_css_class("edit-scroll");
    log_scroll.add_css_class("stem-log-scroll");
    log_scroll.set_policy(PolicyType::Automatic, PolicyType::Automatic);
    log_scroll.set_min_content_height(100);
    log_scroll.set_max_content_height(140);
    log_scroll.set_propagate_natural_height(true);
    let log_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .yalign(0.0)
        .wrap(false)
        .selectable(true)
        .build();
    log_lbl.add_css_class("stem-log");
    log_scroll.set_child(Some(&log_lbl));
    root.append(&log_scroll);

    let footer = gtk4::Box::new(Orientation::Horizontal, 8);
    let load_btn = Button::with_label("Load Song");
    load_btn.add_css_class("tab-small-btn");
    load_btn.set_focusable(false);
    load_btn.set_focus_on_click(false);
    load_btn.set_visible(false);
    footer.append(&load_btn);

    let f_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    f_spacer.set_hexpand(true);
    footer.append(&f_spacer);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.add_css_class("stem-cancel-btn");
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    cancel_btn.set_visible(false);
    footer.append(&cancel_btn);

    let start_btn = Button::with_label("Start Separation");
    start_btn.add_css_class("stem-primary-btn");
    start_btn.set_focusable(false);
    start_btn.set_focus_on_click(false);
    footer.append(&start_btn);

    let close_btn = Button::with_label("Close");
    close_btn.add_css_class("tab-small-btn");
    close_btn.set_focusable(false);
    close_btn.set_focus_on_click(false);
    footer.append(&close_btn);
    root.append(&footer);

    dwin.set_child(Some(&root));

    let dw = StemDialogWidgets {
        win: dwin,
        mode,
        quality,
        slug_manual,
        syncing,
        mode_url_btn,
        mode_file_btn,
        mode_resep_btn,
        src_row,
        src_entry,
        browse_btn,
        resep_info_lbl,
        title_entry,
        slug_entry,
        qual_sota_btn,
        qual_fast_btn,
        status_lbl,
        progress_bar,
        log_scroll,
        log_lbl,
        load_btn,
        cancel_btn,
        start_btn,
    };

    sync_stem_dialog_mode(&dw, None);
    sync_stem_dialog_quality(&dw);

    // Title -> auto-slugify unless user manually edited slug
    {
        let dw_c = dw.clone();
        dw.title_entry.connect_changed(move |e| {
            if dw_c.syncing.get() || dw_c.slug_manual.get() {
                return;
            }
            let slug = stems::slugify(&e.text());
            dw_c.syncing.set(true);
            dw_c.slug_entry.set_text(&slug);
            dw_c.syncing.set(false);
            if dw_c.mode.get() == StemSourceMode::Reseparate {
                sync_stem_dialog_mode(&dw_c, Some(&slug));
            }
        });
    }
    // Slug manual edit tracking
    {
        let dw_c = dw.clone();
        dw.slug_entry.connect_changed(move |e| {
            if dw_c.syncing.get() {
                return;
            }
            dw_c.slug_manual.set(!e.text().trim().is_empty());
            if dw_c.mode.get() == StemSourceMode::Reseparate {
                sync_stem_dialog_mode(&dw_c, None);
            }
        });
    }
    // Source mode buttons
    for (btn, target_mode) in [
        (&dw.mode_url_btn, StemSourceMode::Url),
        (&dw.mode_file_btn, StemSourceMode::LocalFile),
        (&dw.mode_resep_btn, StemSourceMode::Reseparate),
    ] {
        let dw_c = dw.clone();
        btn.connect_clicked(move |_| {
            dw_c.mode.set(target_mode);
            sync_stem_dialog_mode(&dw_c, None);
        });
    }
    // Quality buttons
    for (btn, q) in [
        (&dw.qual_sota_btn, StemQuality::Sota),
        (&dw.qual_fast_btn, StemQuality::Fast),
    ] {
        let dw_c = dw.clone();
        btn.connect_clicked(move |_| {
            dw_c.quality.set(q);
            sync_stem_dialog_quality(&dw_c);
        });
    }
    // Browse audio file
    {
        let dw_c = dw.clone();
        dw.browse_btn.connect_clicked(move |_| {
            let dialog = FileDialog::builder().title("Choose Audio File").build();
            let filter = FileFilter::new();
            filter.set_name(Some("Audio (*.flac, *.wav, *.mp3, *.m4a, *.ogg, *.opus, *.aac)"));
            for ext in ["flac", "wav", "mp3", "m4a", "ogg", "opus", "aac"] {
                filter.add_pattern(&format!("*.{ext}"));
                filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
            }
            let filters = gio::ListStore::new::<FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
            let dw_f = dw_c.clone();
            dialog.open(Some(&dw_c.win), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(path) = file.path() {
                        dw_f.src_entry.set_text(&path.to_string_lossy());
                        if dw_f.title_entry.text().trim().is_empty() {
                            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                let clean = stem.replace('_', " ").trim().to_string();
                                dw_f.title_entry.set_text(&clean);
                            }
                        }
                    }
                }
            });
        });
    }
    // Close hides window (keeps running job alive) — handled by connect_close_request above.
    // Cancel running job
    {
        let app_c = app.clone();
        dw.cancel_btn.connect_clicked(move |_| {
            let runner = app_c.borrow().stem_runner.clone();
            runner.cancel();
            if let Some(ref d) = app_c.borrow().stem_dialog {
                d.status_lbl.set_label("Cancelling…");
            }
        });
    }
    // Close button
    {
        let w = dw.win.clone();
        close_btn.connect_clicked(move |_| {
            w.set_visible(false);
        });
    }
    // Load finished song
    {
        let app_c = app.clone();
        dw.load_btn.connect_clicked(move |_| {
            let slug_opt = app_c
                .borrow()
                .stem_last_finished
                .as_ref()
                .and_then(|(s, _, ok)| if *ok { Some(s.clone()) } else { None });
            if let Some(slug) = slug_opt {
                load_song_by_slug_into_app(&app_c, &slug);
            }
        });
    }
    // Start separation
    {
        let app_c = app.clone();
        let dw_c = dw.clone();
        dw.start_btn.connect_clicked(move |_| {
            let raw_slug = dw_c.slug_entry.text().trim().to_string();
            let slug = match stems::validate_slug(&raw_slug) {
                Ok(s) => s,
                Err(msg) => {
                    dw_c.status_lbl.set_label(&msg);
                    dw_c.progress_bar.remove_css_class("stem-ok");
                    dw_c.progress_bar.add_css_class("stem-err");
                    return;
                }
            };
            let title = dw_c.title_entry.text().trim().to_string();
            let source = match dw_c.mode.get() {
                StemSourceMode::Url => {
                    let url = dw_c.src_entry.text().trim().to_string();
                    if url.is_empty() {
                        dw_c.status_lbl.set_label("Please enter a YouTube URL or video ID.");
                        dw_c.progress_bar.remove_css_class("stem-ok");
                        dw_c.progress_bar.add_css_class("stem-err");
                        return;
                    }
                    StemSource::Url(url)
                }
                StemSourceMode::LocalFile => {
                    let raw = dw_c.src_entry.text().trim().to_string();
                    if raw.is_empty() {
                        dw_c.status_lbl.set_label("Please choose a local audio file.");
                        dw_c.progress_bar.remove_css_class("stem-ok");
                        dw_c.progress_bar.add_css_class("stem-err");
                        return;
                    }
                    StemSource::LocalFile(PathBuf::from(raw))
                }
                StemSourceMode::Reseparate => StemSource::Reseparate,
            };
            let spec = StemJobSpec {
                source,
                slug: slug.clone(),
                title,
                quality: dw_c.quality.get(),
                register: true,
            };
            let (runner, emit_opt) = {
                let a = app_c.borrow();
                (a.stem_runner.clone(), a.stem_emit.clone())
            };
            let Some(emit) = emit_opt else {
                dw_c.status_lbl.set_label("Separator channel not initialized.");
                return;
            };
            match runner.start(spec, emit) {
                Ok(()) => {
                    let mut a = app_c.borrow_mut();
                    a.stem_running_slug = Some(slug);
                    a.stem_progress = 0.0;
                    a.stem_stage = "Starting separator…".to_string();
                    a.stem_log_lines.clear();
                    a.stem_last_finished = None;
                    dw_c.progress_bar.remove_css_class("stem-ok");
                    dw_c.progress_bar.remove_css_class("stem-err");
                    dw_c.progress_bar.set_fraction(0.0);
                    dw_c.status_lbl.set_label("Starting separator…");
                    dw_c.log_lbl.set_label("");
                    dw_c.start_btn.set_sensitive(false);
                    dw_c.cancel_btn.set_visible(true);
                    dw_c.load_btn.set_visible(false);
                    refresh_songs_add_btn(&a);
                }
                Err(err) => {
                    dw_c.status_lbl.set_label(&err);
                    dw_c.progress_bar.remove_css_class("stem-ok");
                    dw_c.progress_bar.add_css_class("stem-err");
                }
            }
        });
    }

    app.borrow_mut().stem_dialog = Some(dw.clone());
    dw
}

fn open_stem_dialog(app: &Rc<RefCell<App>>, reseparate_target: Option<(String, String)>) {
    let dw = ensure_stem_dialog(app);
    let running = app.borrow().stem_runner.is_running();
    if !running {
        dw.syncing.set(true);
        if let Some((slug, title)) = reseparate_target {
            dw.mode.set(StemSourceMode::Reseparate);
            dw.title_entry.set_text(&title);
            dw.slug_entry.set_text(&slug);
            dw.slug_manual.set(true);
            sync_stem_dialog_mode(&dw, Some(&slug));
        } else {
            dw.mode.set(StemSourceMode::Url);
            dw.src_entry.set_text("");
            dw.title_entry.set_text("");
            dw.slug_entry.set_text("");
            dw.slug_manual.set(false);
            sync_stem_dialog_mode(&dw, None);
        }
        dw.syncing.set(false);
        dw.quality.set(StemQuality::Sota);
        sync_stem_dialog_quality(&dw);
        dw.progress_bar.remove_css_class("stem-ok");
        dw.progress_bar.remove_css_class("stem-err");
        dw.progress_bar.set_fraction(0.0);
        dw.status_lbl
            .set_label("Ready to separate 9 lossless 48 kHz Audio Mixes.");
        dw.log_lbl.set_label("");
        dw.start_btn.set_sensitive(true);
        dw.cancel_btn.set_visible(false);
        dw.load_btn.set_visible(false);
        let mut a = app.borrow_mut();
        a.stem_log_lines.clear();
        a.stem_last_finished = None;
    }
    dw.win.present();
}

fn handle_stem_event(app: &Rc<RefCell<App>>, ev: StemEvent) {
    match ev {
        StemEvent::Progress { fraction, stage } => {
            let mut a = app.borrow_mut();
            a.stem_progress = fraction;
            a.stem_stage = stage.clone();
            if let Some(ref d) = a.stem_dialog {
                d.progress_bar.remove_css_class("stem-ok");
                d.progress_bar.remove_css_class("stem-err");
                d.progress_bar.set_fraction(fraction);
                d.status_lbl
                    .set_label(&format!("{} ({:.0}%)", stage, (fraction * 100.0).clamp(0.0, 100.0)));
            }
            refresh_songs_add_btn(&a);
        }
        StemEvent::LogLine(line) => {
            let scroll_opt = {
                let mut a = app.borrow_mut();
                a.stem_log_lines.push(line);
                if a.stem_log_lines.len() > 120 {
                    let drop_n = a.stem_log_lines.len() - 120;
                    a.stem_log_lines.drain(0..drop_n);
                }
                if let Some(ref d) = a.stem_dialog {
                    d.log_lbl.set_label(&a.stem_log_lines.join("\n"));
                    Some(d.log_scroll.clone())
                } else {
                    None
                }
            };
            if let Some(sc) = scroll_opt {
                let sc_c = sc.clone();
                glib::idle_add_local_once(move || {
                    let adj = sc_c.vadjustment();
                    adj.set_value((adj.upper() - adj.page_size()).max(0.0));
                });
            }
        }
        StemEvent::Finished {
            slug,
            title,
            ok,
            cancelled,
            message,
        } => {
            let (songs_op, should_reload) = {
                let mut a = app.borrow_mut();
                a.stem_running_slug = None;
                a.stem_last_finished = Some((slug.clone(), title, ok));
                if ok {
                    a.stem_progress = 1.0;
                    a.stem_stage = "Complete".to_string();
                }
                if let Some(ref d) = a.stem_dialog {
                    d.start_btn.set_sensitive(true);
                    d.cancel_btn.set_visible(false);
                    d.load_btn.set_visible(ok);
                    d.status_lbl.set_label(&message);
                    if ok {
                        d.progress_bar.set_fraction(1.0);
                        d.progress_bar.remove_css_class("stem-err");
                        d.progress_bar.add_css_class("stem-ok");
                    } else if cancelled {
                        d.progress_bar.remove_css_class("stem-ok");
                        d.progress_bar.remove_css_class("stem-err");
                    } else {
                        d.progress_bar.remove_css_class("stem-ok");
                        d.progress_bar.add_css_class("stem-err");
                    }
                }
                refresh_songs_add_btn(&a);
                let reload = ok && !a.rec_engine.is_running() && !a.cur_playing;
                (a.songs_open && ok, reload)
            };
            if songs_op {
                rebuild_songs_rows(app);
            }
            if should_reload {
                load_song_by_slug_into_app(app, &slug);
            }
        }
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
        a.edit_picker_row = None;
        if a.song.is_some() {
            let markers = a.active_timeline_markers();
            a.markers = markers.clone();
            a.auto_last_key = None;
            if let Some(ref ab) = a.auto_btn {
                ab.set_sensitive(!markers.is_empty());
            }
        }
        refresh_edit_set_bar(&a);
        (a.edit_open, a.loop_open)
    };
    if edit_open {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
    }
    if loop_open {
        rebuild_loop_rows(app);
    }
    refresh_player_widgets(&app.borrow());
    maybe_auto_switch(app, true);
}

fn refresh_edit_btn(a: &App) {
    if let Some(ref b) = a.edit_btn {
        if a.edit_hover.pinned {
            b.add_css_class("edit-on");
        } else {
            b.remove_css_class("edit-on");
        }
    }
    if let Some(ref ic) = a.edit_icon {
        ic.queue_draw();
    }
}

fn set_edit_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().rec_engine.is_running() {
            return;
        }
        if app.borrow().rec_open {
            set_rec_open(app, false);
        }
        close_other_toolbar_dropdowns(app, Some(ToolbarDropdown::Edit));
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
        rebuild_edit_rows(app);
    } else {
        stop_nudge_repeat(app);
        let a = app.borrow();
        RootExt::set_focus(&a.win, None::<&Widget>);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.edit_hover_timer);
    if open {
        a.edit_hover.open = true;
        a.edit_hover.pinned = true;
        a.edit_open = true;
        refresh_edit_set_bar(&a);
    } else {
        a.edit_hover.force_close();
        a.edit_open = false;
        a.edit_picker_row = None;
        set_edit_error(&a, None);
    }
    show_toolbar_dropdown(app, &a, ToolbarDropdown::Edit, open);
    refresh_edit_btn(&a);
}

fn toggle_edit_pin(app: &Rc<RefCell<App>>) {
    let want_open = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.edit_hover_timer);
        if !a.edit_hover.pinned && a.rec_engine.is_running() {
            return;
        }
        a.edit_hover.on_click_toggle_pin()
    };
    set_edit_open(app, want_open);
}

fn show_edit_hover(app: &Rc<RefCell<App>>) {
    let (blocked, rec_busy) = {
        let a = app.borrow();
        (
            other_pinned_dropdown_open(&a, ToolbarDropdown::Edit),
            a.rec_engine.is_running(),
        )
    };
    if rec_busy {
        app.borrow_mut().edit_hover.on_hover_enter_btn(true);
        return;
    }
    if !blocked {
        close_other_unpinned_hover_dropdowns(app, ToolbarDropdown::Edit);
    }
    let need_rebuild = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.edit_hover_timer);
        let was_open = a.edit_open;
        let should_open = a.edit_hover.on_hover_enter_btn(blocked);
        a.edit_open = should_open;
        if should_open && !was_open {
            show_toolbar_dropdown(app, &a, ToolbarDropdown::Edit, true);
        }
        refresh_edit_btn(&a);
        should_open && !was_open
    };
    if need_rebuild {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
    }
}

fn schedule_edit_hover_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.edit_hover_timer);
    let app_t = app.clone();
    let tid = glib::timeout_add_local_once(
        std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
        move || {
            let should_close = {
                let mut a = app_t.borrow_mut();
                a.edit_hover_timer = None;
                let focus_inside = is_descendant(
                    RootExt::focus(&a.win).as_ref(),
                    a.edit_drawer.as_ref().map(|w| w.upcast_ref()),
                );
                if focus_inside {
                    false
                } else {
                    a.edit_hover.on_hover_timer_fire()
                }
            };
            if should_close {
                stop_nudge_repeat(&app_t);
                let mut a = app_t.borrow_mut();
                a.edit_open = false;
                a.edit_picker_row = None;
                show_toolbar_dropdown(&app_t, &a, ToolbarDropdown::Edit, false);
                refresh_edit_btn(&a);
            }
        },
    );
    a.edit_hover_timer = Some(tid);
}

fn refresh_edit_set_bar(a: &App) {
    let (has_set, has_override, diverged) = match (a.song.as_ref(), a.active_preset_set_for_timeline()) {
        (Some(song), Some(set)) => (
            true,
            set.timeline_override.is_some(),
            song_catalog::preset_set_has_divergence(set, &song.timelines),
        ),
        _ => (false, false, false),
    };
    let (show_reset, show_promote) = edit_set_actions_visibility(has_set, diverged);
    if let Some(ref bar) = a.edit_set_bar {
        bar.set_visible(show_reset);
    }
    if let Some(ref btn) = a.edit_reset_btn {
        btn.set_visible(show_reset);
        btn.set_sensitive(has_override || diverged);
    }
    if let Some(ref btn) = a.edit_promote_btn {
        btn.set_visible(show_promote);
    }
}

fn sync_active_set_override_in_app(a: &mut App, set_id: &str, new_override: Option<Vec<Marker>>) {
    if let Some(ref mut active) = a.active_preset_set {
        if active.id == set_id {
            active.timeline_override = new_override.clone();
        }
    }
    if let Some(ref mut song) = a.song {
        if let Some(entry) = song.preset_sets.iter_mut().find(|s| s.id == set_id) {
            entry.timeline_override = new_override;
        }
    }
}

fn set_edit_error(a: &App, msg: Option<&str>) {
    if let Some(ref lbl) = a.edit_err_lbl {
        match msg {
            Some(m) if !m.is_empty() => {
                lbl.set_label(m);
                lbl.set_visible(true);
            }
            _ => {
                lbl.set_label("");
                lbl.set_visible(false);
            }
        }
    }
}

fn reset_active_set_timeline(app: &Rc<RefCell<App>>) {
    let (saved_opt, edit_open) = {
        let mut a = app.borrow_mut();
        let (Some(slug), Some(set)) = (
            a.song.as_ref().map(|s| s.slug.clone()),
            a.active_preset_set_for_timeline().cloned(),
        ) else {
            return;
        };
        match a.catalog.reset_preset_set_timeline(&slug, &set) {
            Ok(default_markers) => {
                set_edit_error(&a, None);
                sync_active_set_override_in_app(&mut a, &set.id, None);
                a.markers = default_markers.clone();
                a.edit_picker_row = None;
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!default_markers.is_empty());
                }
                refresh_edit_set_bar(&a);
                (Some(default_markers), a.edit_open)
            }
            Err(e) => {
                eprintln!("failed to reset Preset Set '{}' timeline for '{}': {e}", set.id, slug);
                set_edit_error(&a, Some(&format!("Failed to reset timeline: {e}")));
                (None, a.edit_open)
            }
        }
    };
    if saved_opt.is_some() {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
        refresh_player_widgets(&app.borrow());
        maybe_auto_switch(app, true);
    } else if edit_open {
        schedule_reposition_toolbar_dropdowns(app);
    }
}

fn promote_active_set_timeline(app: &Rc<RefCell<App>>) {
    let (saved_opt, edit_open) = {
        let mut a = app.borrow_mut();
        let (Some(slug), Some(set)) = (
            a.song.as_ref().map(|s| s.slug.clone()),
            a.active_preset_set_for_timeline().cloned(),
        ) else {
            return;
        };
        let cur_markers = a.markers.clone();
        match a
            .catalog
            .promote_preset_set_timeline_to_song_default(&slug, &set, &cur_markers)
        {
            Ok(promoted) => {
                set_edit_error(&a, None);
                if let Some(ref mut song) = a.song {
                    song.timelines.set(&set.instrument, promoted.clone());
                }
                sync_active_set_override_in_app(&mut a, &set.id, None);
                a.markers = promoted.clone();
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!promoted.is_empty());
                }
                refresh_edit_set_bar(&a);
                (Some(promoted), a.edit_open)
            }
            Err(e) => {
                eprintln!("failed to promote Preset Set '{}' timeline to Song '{}' default: {e}", set.id, slug);
                set_edit_error(&a, Some(&format!("Failed to save Song default: {e}")));
                (None, a.edit_open)
            }
        }
    };
    if saved_opt.is_some() {
        rebuild_edit_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
        refresh_player_widgets(&app.borrow());
        maybe_auto_switch(app, true);
    } else if edit_open {
        schedule_reposition_toolbar_dropdowns(app);
    }
}

fn apply_markers(app: &Rc<RefCell<App>>, new_markers: Vec<Marker>, rebuild: bool) {
    let (changed, edit_open) = {
        let mut a = app.borrow_mut();
        let Some(ref s) = a.song else {
            return;
        };
        let slug = s.slug.clone();
        let ti = a.timeline_inst.clone();
        let active_set = a.active_preset_set_for_timeline().cloned();
        let saved_res = if let Some(ref set) = active_set {
            a.catalog.save_preset_set_timeline(&slug, set, &new_markers)
        } else {
            a.catalog.save_song_timeline(&slug, &ti, &new_markers)
        };
        match saved_res {
            Ok(saved) => {
                set_edit_error(&a, None);
                if let Some(ref set) = active_set {
                    sync_active_set_override_in_app(&mut a, &set.id, Some(saved.clone()));
                } else if let Some(ref mut sm) = a.song {
                    sm.timelines.set(&ti, saved.clone());
                }
                a.markers = saved.clone();
                a.auto_last_key = None;
                if let Some(ref ab) = a.auto_btn {
                    ab.set_sensitive(!saved.is_empty());
                }
                refresh_edit_set_bar(&a);
                (true, a.edit_open)
            }
            Err(e) => {
                eprintln!("failed to save timeline for '{}': {e}", slug);
                set_edit_error(&a, Some(&format!("Failed to save timeline: {e}")));
                (false, a.edit_open)
            }
        }
    };
    if changed {
        if rebuild {
            rebuild_edit_rows(app);
        }
        if edit_open {
            schedule_reposition_toolbar_dropdowns(app);
        }
        refresh_player_widgets(&app.borrow());
        maybe_auto_switch(app, true);
    } else if edit_open {
        schedule_reposition_toolbar_dropdowns(app);
    }
}

fn rebuild_edit_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, sgs, markers, dur, cap, picker_row) = {
        let mut a = app.borrow_mut();
        let (Some(rb), Some(sgs)) = (a.edit_rows_box.clone(), a.edit_sgs.clone()) else {
            return;
        };
        let d = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        let cap = a.active_scene_capacity();
        if a.edit_picker_row.map(|r| r >= a.markers.len()).unwrap_or(false)
            || edit_scene_picker_mode(cap) != EditScenePickerMode::GridBadge
        {
            a.edit_picker_row = None;
        }
        (rb, sgs, a.markers.clone(), d, cap, a.edit_picker_row)
    };
    clear_box(&rows_box);
    if markers.is_empty() {
        let empty = Label::builder().label("No scene switches yet").xalign(0.5).hexpand(true).build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
        return;
    }
    let picker_mode = edit_scene_picker_mode(cap);
    for (idx, m) in markers.iter().enumerate() {
        let row = gtk4::Box::new(Orientation::Horizontal, 5);
        let ord = Label::builder().label(&format!("{}.", idx + 1)).xalign(1.0).build();
        ord.add_css_class("edit-ord");
        ord.set_size_request(20, -1);
        sgs.0.add_widget(&ord);
        row.append(&ord);

        let sc_grp = gtk4::Box::new(Orientation::Horizontal, 2);
        sc_grp.add_css_class("edit-scene-group");
        sc_grp.set_valign(Align::Center);
        sgs.1.add_widget(&sc_grp);
        match picker_mode {
            EditScenePickerMode::InlineDots => {
                for sc_num in 1..=4 {
                    let selected = m.scene == sc_num;
                    let sb = Button::new();
                    sb.add_css_class("edit-sc");
                    sb.set_focusable(false);
                    sb.set_focus_on_click(false);
                    let dot = DrawingArea::new();
                    dot.set_content_width(20);
                    dot.set_content_height(20);
                    dot.set_halign(Align::Center);
                    dot.set_valign(Align::Center);
                    dot.set_draw_func(move |_da, cr, w, h| {
                        icons::draw_scene_semaphore_dot(
                            cr,
                            w as f64,
                            h as f64,
                            scene_color(sc_num),
                            selected,
                            true,
                        );
                    });
                    sb.set_child(Some(&dot));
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
            }
            EditScenePickerMode::GridBadge => {
                sc_grp.set_halign(Align::Center);
                let is_open = picker_row == Some(idx);
                let sc_cur = m.scene;
                let badge = Button::new();
                badge.add_css_class("edit-sc-badge");
                if is_open {
                    badge.add_css_class("edit-sc-badge-open");
                }
                badge.set_focusable(false);
                badge.set_focus_on_click(false);
                badge.set_tooltip_text(Some(&format!("Scene {} — click to choose (1–{})", sc_cur, cap)));
                let inner = gtk4::Box::new(Orientation::Horizontal, 2);
                inner.set_halign(Align::Center);
                inner.set_valign(Align::Center);
                let dot = DrawingArea::new();
                dot.set_content_width(20);
                dot.set_content_height(20);
                dot.set_halign(Align::Center);
                dot.set_valign(Align::Center);
                dot.set_draw_func(move |_da, cr, w, h| {
                    icons::draw_numbered_scene_dot(
                        cr,
                        w as f64,
                        h as f64,
                        scene_color(sc_cur),
                        sc_cur,
                        true,
                        true,
                    );
                });
                let chev = Label::new(Some(if is_open { "▴" } else { "▾" }));
                chev.add_css_class("edit-ord");
                inner.append(&dot);
                inner.append(&chev);
                badge.set_child(Some(&inner));
                let app_b = app.clone();
                badge.connect_clicked(move |_| {
                    {
                        let mut a = app_b.borrow_mut();
                        a.edit_picker_row = if a.edit_picker_row == Some(idx) {
                            None
                        } else {
                            Some(idx)
                        };
                    }
                    rebuild_edit_rows(&app_b);
                    schedule_reposition_toolbar_dropdowns(&app_b);
                });
                sc_grp.append(&badge);
            }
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
                app_d.borrow_mut().edit_picker_row = None;
                apply_markers(&app_d, ms, true);
            }
        });
        row.append(&del);
        rows_box.append(&row);

        if picker_mode == EditScenePickerMode::GridBadge && picker_row == Some(idx) {
            let grid = gtk4::Grid::new();
            grid.add_css_class("edit-sc-grid");
            grid.set_row_spacing(3);
            grid.set_column_spacing(3);
            grid.set_halign(Align::Start);
            for sc_num in 1..=cap {
                let Some((col, gr_row)) = edit_grid_coords(sc_num) else {
                    continue;
                };
                let selected = m.scene == sc_num;
                let gb = Button::new();
                gb.add_css_class("edit-sc-grid-btn");
                gb.set_focusable(false);
                gb.set_focus_on_click(false);
                gb.set_tooltip_text(Some(&format!("Scene {}", sc_num)));
                let gdot = DrawingArea::new();
                gdot.set_content_width(22);
                gdot.set_content_height(22);
                gdot.set_halign(Align::Center);
                gdot.set_valign(Align::Center);
                gdot.set_draw_func(move |_da, cr, w, h| {
                    icons::draw_numbered_scene_dot(
                        cr,
                        w as f64,
                        h as f64,
                        scene_color(sc_num),
                        sc_num,
                        selected,
                        true,
                    );
                });
                gb.set_child(Some(&gdot));
                let app_g = app.clone();
                gb.connect_clicked(move |_| {
                    let mut ms = app_g.borrow().markers.clone();
                    if idx < ms.len() {
                        ms[idx].scene = sc_num;
                        app_g.borrow_mut().edit_picker_row = None;
                        apply_markers(&app_g, ms, true);
                    }
                });
                grid.attach(&gb, col, gr_row, 1, 1);
            }
            rows_box.append(&grid);
        }
    }
}

fn current_tab_beat_grid(a: &App) -> Option<metronome::BeatGrid> {
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
    };
    if let (Some(score), false) = (a.tab_score.as_ref(), a.tab_slots.is_empty()) {
        Some(metronome::build_beat_grid_from_tabs(score, &a.tab_slots, a.tab_part_idx, dur))
    } else {
        None
    }
}

fn current_beat_grid(a: &App) -> metronome::BeatGrid {
    if let Some(grid) = current_tab_beat_grid(a) {
        return grid;
    }
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
    };
    let beats = a.play_metro.current_beats();
    let grid = metronome::build_beat_grid_from_beats(&beats, dur);
    if grid.is_empty() {
        let fb = metronome::build_beat_schedule(None, &[], 0, resolve_fallback_bpm(a), dur);
        metronome::build_beat_grid_from_beats(&fb, dur)
    } else {
        grid
    }
}

fn selected_saved_loop(a: &App) -> Option<&SavedLoop> {
    let id = a.selected_loop_id.as_deref()?;
    a.saved_loops.iter().find(|l| l.id == id)
}

fn update_loop_controls(a: &App) {
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
    };
    let sel = selected_saved_loop(a);
    let has_sel = sel.is_some();
    let tab_grid = if sel.is_some_and(|l| l.start_coord.is_some() && l.end_coord.is_some()) {
        current_tab_beat_grid(a)
    } else {
        None
    };
    let (start_v, end_v) = sel
        .map(|l| metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref()))
        .unwrap_or((0.0, dur));
    if let Some(ref la) = a.loop_start_lbl {
        la.set_text(&fmt_time_cs(start_v));
        if has_sel {
            la.remove_css_class("dim");
        } else {
            la.add_css_class("dim");
        }
    }
    if let Some(ref lb) = a.loop_end_lbl {
        lb.set_text(&fmt_time_cs(end_v));
        if has_sel {
            lb.remove_css_class("dim");
        } else {
            lb.add_css_class("dim");
        }
    }
    for b_opt in [
        &a.loop_start_minus_btn,
        &a.loop_start_plus_btn,
        &a.loop_end_minus_btn,
        &a.loop_end_plus_btn,
    ] {
        if let Some(b) = b_opt {
            b.set_sensitive(has_sel);
        }
    }
    if let Some(ref pb) = a.loop_power_btn {
        if a.loop_enabled {
            pb.add_css_class("power-on");
        } else {
            pb.remove_css_class("power-on");
        }
    }
    refresh_loop_speed_widgets(a);
    if let Some(ref pi) = a.loop_power_icon {
        pi.queue_draw();
    }
    refresh_loop_count_in_btns(a);
}

fn refresh_loop_speed_widgets(a: &App) {
    let pct = (crate::mpv::clamp_speed(a.loop_speed) * 100.0).round();
    if let Some(ref row) = a.loop_speed_row {
        if a.loop_enabled {
            row.remove_css_class("dim");
        } else {
            row.add_css_class("dim");
        }
    }
    if let Some(ref sc) = a.loop_speed_scale {
        a.syncing_loop_speed.set(true);
        sc.set_value(pct);
        a.syncing_loop_speed.set(false);
    }
    if let Some(ref btn) = a.loop_speed_reset_btn {
        btn.set_label(&format!("{}%", pct as i32));
        if a.loop_enabled && (a.loop_speed - crate::mpv::DEFAULT_SPEED).abs() > 0.001 {
            btn.add_css_class("speed-active");
        } else {
            btn.remove_css_class("speed-active");
        }
    }
}

fn set_loop_speed(app: &Rc<RefCell<App>>, speed: f64) {
    let snapped = crate::mpv::clamp_speed((speed * 20.0).round() / 20.0);
    let mut a = app.borrow_mut();
    a.loop_speed = snapped;
    let eff = effective_playback_speed(a.loop_enabled, a.loop_speed);
    a.player.set_speed(eff);
    refresh_loop_speed_widgets(&a);
}

fn refresh_loop_count_in_btns(a: &App) {
    if let Some(ref b) = a.loop_count_in_btn {
        if a.loop_count_in {
            b.add_css_class("loop-toggle-on");
        } else {
            b.remove_css_class("loop-toggle-on");
        }
    }
    if let Some(ref b) = a.loop_silent_count_in_btn {
        if a.loop_silent_count_in {
            b.add_css_class("loop-toggle-on");
        } else {
            b.remove_css_class("loop-toggle-on");
        }
        if a.loop_count_in {
            b.remove_css_class("dim");
        } else {
            b.add_css_class("dim");
        }
    }
}

fn refresh_count_in_badge(a: &App) {
    let Some(ref lbl) = a.count_in_lbl else {
        return;
    };
    match a.play_metro.count_in_status() {
        Some(st) => {
            let txt = format!("{} / {}", st.beat, st.total_beats);
            if lbl.text().as_str() != txt {
                lbl.set_text(&txt);
            }
            if st.mode == metronome::LoopCountInMode::PreRoll {
                lbl.add_css_class("count-in-preroll");
            } else {
                lbl.remove_css_class("count-in-preroll");
            }
            if !lbl.is_visible() {
                lbl.set_visible(true);
            }
        }
        None => {
            if lbl.is_visible() {
                lbl.set_visible(false);
            }
        }
    }
}

fn stop_count_in_ui_timer(a: &mut App) {
    if let Some(tid) = a.count_in_timer.take() {
        tid.remove();
    }
}

fn cancel_loop_count_in(a: &mut App) {
    let cancelled = a.play_metro.cancel_count_in();
    stop_count_in_ui_timer(a);
    if let Some(mode) = cancelled {
        if mode == metronome::LoopCountInMode::Silent {
            a.cur_playing = a.player.snapshot().playing;
        }
        refresh_count_in_badge(a);
    }
}

fn ensure_count_in_ui_timer(app: &Rc<RefCell<App>>) {
    if app.borrow().count_in_timer.is_some() {
        return;
    }
    let app_c = app.clone();
    let tid = glib::timeout_add_local(std::time::Duration::from_millis(33), move || {
        let (done, playing, open_tabs) = {
            let mut a = app_c.borrow_mut();
            if a.play_metro.is_count_in_active() {
                refresh_count_in_badge(&a);
                return ControlFlow::Continue;
            }
            a.count_in_timer = None;
            let snap = a.player.snapshot();
            a.cur_playing = snap.playing;
            a.cur_pos = snap.pos;
            if snap.playing {
                snap_tab_clock(&mut a, Some(snap.pos));
            }
            refresh_count_in_badge(&a);
            refresh_player_widgets(&a);
            (true, snap.playing, a.tabs_open)
        };
        if done && playing && open_tabs {
            ensure_tab_anim(&app_c);
        }
        ControlFlow::Break
    });
    app.borrow_mut().count_in_timer = Some(tid);
}

fn start_loop_count_in(app: &Rc<RefCell<App>>, loop_start_s: f64) {
    let is_preroll = {
        let mut a = app.borrow_mut();
        ensure_song_tabs_loaded(&mut a);
        let tab_grid = current_tab_beat_grid(&a);
        let (fresh_start_s, fresh_bounds) =
            resolve_count_in_start(loop_start_s, selected_saved_loop(&a), tab_grid.as_ref());
        if let Some(bounds) = fresh_bounds {
            a.loop_range = Some(bounds);
        }
        // Seed check_pos at loop start so short loops that reach lb on the
        // first poll tick after Count-In still wrap instead of latching past lb.
        a.last_loop_check_pos = Some(fresh_start_s);
        let grid = current_beat_grid(&a);
        let plan = metronome::plan_loop_count_in(&grid, fresh_start_s, a.loop_silent_count_in);
        let mode = plan.mode;
        a.player.clear_ab_loop(false);
        a.cur_playing = true;
        if mode == metronome::LoopCountInMode::PreRoll {
            a.cur_pos = plan.pre_roll_start_s;
            snap_tab_clock(&mut a, Some(plan.pre_roll_start_s));
        } else {
            a.cur_pos = plan.loop_start_s;
            snap_tab_clock(&mut a, Some(plan.loop_start_s));
            a.anim_active = false;
        }
        a.play_metro.start_loop_count_in(plan);
        refresh_count_in_badge(&a);
        refresh_player_widgets(&a);
        mode == metronome::LoopCountInMode::PreRoll
    };
    ensure_count_in_ui_timer(app);
    if is_preroll {
        ensure_tab_anim(app);
    }
    maybe_auto_switch(app, true);
}

fn toggle_loop_count_in(app: &Rc<RefCell<App>>) {
    let next_playing_tabs = {
        let mut a = app.borrow_mut();
        a.last_loop_check_pos = None;
        a.loop_count_in = !a.loop_count_in;
        if !a.loop_count_in {
            let cancelled = a.play_metro.cancel_count_in();
            stop_count_in_ui_timer(&mut a);
            if cancelled == Some(metronome::LoopCountInMode::Silent) {
                a.player.resume();
                a.cur_playing = true;
                let p = a.cur_pos;
                snap_tab_clock(&mut a, Some(p));
            }
            refresh_count_in_badge(&a);
        }
        sync_active_loop_to_player(&mut a, false);
        a.last_loop_check_pos = armed_loop_check_pos(a.loop_enabled, a.loop_count_in, a.loop_range);
        refresh_loop_count_in_btns(&a);
        (a.cur_playing, a.tabs_open)
    };
    schedule_prefs_save(app, true);
    if next_playing_tabs.0 && next_playing_tabs.1 {
        ensure_tab_anim(app);
    }
}

fn toggle_loop_silent_count_in(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        a.loop_silent_count_in = !a.loop_silent_count_in;
        refresh_loop_count_in_btns(&a);
    }
    schedule_prefs_save(app, true);
}

fn refresh_loop_btn(a: &App) {
    let active = a.loop_enabled;
    if let Some(ref lb) = a.loop_btn {
        if active {
            lb.add_css_class("loop-on");
        } else {
            lb.remove_css_class("loop-on");
        }
        if a.loop_hover.pinned {
            lb.add_css_class("loop-panel-on");
        } else {
            lb.remove_css_class("loop-panel-on");
        }
    }
    if let Some(ref li) = a.loop_icon {
        li.queue_draw();
    }
}

fn sync_active_loop_to_player(a: &mut App, seek_to_start: bool) {
    if !a.loop_enabled {
        a.loop_range = None;
        a.last_loop_check_pos = None;
        a.player.clear_ab_loop(false);
    } else if let Some(l) = selected_saved_loop(a).cloned() {
        ensure_song_tabs_loaded(a);
        let tab_grid = current_tab_beat_grid(a);
        let (la, lb) = metronome::resolve_saved_loop_bounds(&l, tab_grid.as_ref());
        a.loop_range = Some((la, lb));
        if seek_to_start {
            a.last_loop_check_pos = None;
            a.cur_pos = la;
            snap_tab_clock(a, Some(la));
        }
        if a.loop_count_in {
            // When Count-In is ON, loop wraps are driven by the Count-In scheduler
            // rather than silent mpv A-B wrap.
            a.player.clear_ab_loop(false);
            if seek_to_start {
                a.player.seek(la);
            }
        } else {
            a.player.set_ab_loop(la, lb, false, seek_to_start);
        }
    } else {
        a.loop_range = None;
        a.last_loop_check_pos = None;
        a.player.clear_ab_loop(true);
    }
    a.player.set_speed(effective_playback_speed(a.loop_enabled, a.loop_speed));
    update_loop_controls(a);
    refresh_loop_btn(a);
    refresh_tab_loop_widgets(a);
    refresh_player_widgets(a);
}

fn deselect_active_loop(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        cancel_loop_count_in(&mut a);
        a.last_loop_check_pos = None;
        a.selected_loop_id = None;
        sync_active_loop_to_player(&mut a, false);
    }
    rebuild_loop_rows(app);
}

fn set_looper_enabled(app: &Rc<RefCell<App>>, enabled: bool) {
    {
        let mut a = app.borrow_mut();
        if !enabled {
            cancel_loop_count_in(&mut a);
        }
        a.last_loop_check_pos = None;
        a.loop_enabled = enabled;
        sync_active_loop_to_player(&mut a, false);
        a.last_loop_check_pos = armed_loop_check_pos(a.loop_enabled, a.loop_count_in, a.loop_range);
    }
    rebuild_loop_rows(app);
}

fn select_saved_loop(app: &Rc<RefCell<App>>, loop_id: &str) {
    let start_ci_at = {
        let mut a = app.borrow_mut();
        a.last_loop_check_pos = None;
        if a.loop_enabled && a.selected_loop_id.as_deref() == Some(loop_id) {
            cancel_loop_count_in(&mut a);
            a.selected_loop_id = None;
            sync_active_loop_to_player(&mut a, false);
            None
        } else if let Some(l) = a.saved_loops.iter().find(|l| l.id == loop_id).cloned() {
            cancel_loop_count_in(&mut a);
            a.selected_loop_id = Some(loop_id.to_string());
            a.loop_enabled = true;
            if a.cur_playing && a.loop_count_in {
                ensure_song_tabs_loaded(&mut a);
                let tab_grid = current_tab_beat_grid(&a);
                let (la, _) = metronome::resolve_saved_loop_bounds(&l, tab_grid.as_ref());
                sync_active_loop_to_player(&mut a, false);
                Some(la)
            } else {
                sync_active_loop_to_player(&mut a, true);
                None
            }
        } else {
            return;
        }
    };
    if let Some(la) = start_ci_at {
        start_loop_count_in(app, la);
    }
    rebuild_loop_rows(app);
}

fn add_loop_from_range(
    app: &Rc<RefCell<App>>,
    raw_start: f64,
    raw_end: f64,
    seek: bool,
    custom_label: Option<String>,
) {
    let (added, start_ci_at) = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) else {
            return;
        };
        ensure_song_tabs_loaded(&mut a);
        let grid = current_beat_grid(&a);
        let Some((s_step, e_step)) = grid.snap_range(raw_start, raw_end) else {
            return;
        };
        let label = custom_label
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| metronome::format_default_loop_label(s_step, e_step));
        let start_s = s_step.start_s;
        let item = SavedLoop {
            id: String::new(),
            label,
            start_s,
            end_s: e_step.end_s,
            start_coord: s_step.to_coord(),
            end_coord: e_step.to_coord(),
        };
        match a.catalog.add_song_loop(&slug, item) {
            Ok(saved) => {
                if let Some(ref mut sm) = a.song {
                    sm.loops = saved.clone();
                }
                let new_id = saved.last().map(|l| l.id.clone());
                a.saved_loops = saved;
                a.selected_loop_id = new_id;
                a.loop_enabled = true;
                a.editing_loop_id = None;
                a.editing_loop_entry = None;
                a.last_loop_check_pos = None;
                if seek && a.cur_playing && a.loop_count_in {
                    cancel_loop_count_in(&mut a);
                    sync_active_loop_to_player(&mut a, false);
                    (true, Some(start_s))
                } else {
                    if seek {
                        cancel_loop_count_in(&mut a);
                    }
                    sync_active_loop_to_player(&mut a, seek);
                    (true, None)
                }
            }
            Err(e) => {
                eprintln!("failed to add Loop for '{slug}': {e}");
                (false, None)
            }
        }
    };
    if let Some(la) = start_ci_at {
        start_loop_count_in(app, la);
    }
    if added {
        rebuild_loop_rows(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

fn add_loop_at_playhead(app: &Rc<RefCell<App>>) {
    let span = {
        let mut a = app.borrow_mut();
        ensure_song_tabs_loaded(&mut a);
        let grid = current_beat_grid(&a);
        if grid.is_empty() {
            return;
        }
        let Some(s_step) = grid.snap_start(a.cur_pos) else {
            return;
        };
        let bar_len = s_step.beats_in_bar.max(1);
        let end_idx = (s_step.index + bar_len - 1).min(grid.steps.len() - 1);
        let e_step = &grid.steps[end_idx];
        (s_step.start_s, e_step.end_s)
    };
    add_loop_from_range(app, span.0, span.1, false, None);
}

fn compute_nudged_loop(
    cur: &SavedLoop,
    grid: &metronome::BeatGrid,
    is_start: bool,
    delta_beats: isize,
) -> Option<SavedLoop> {
    let (cur_start, cur_end) = metronome::resolve_saved_loop_bounds(cur, Some(grid));
    let (s_step, e_step) = if is_start {
        grid.step_range_start(cur_start, cur_end, delta_beats)?
    } else {
        grid.step_range_end(cur_start, cur_end, delta_beats)?
    };
    if (s_step.start_s - cur_start).abs() < 1e-4 && (e_step.end_s - cur_end).abs() < 1e-4 {
        return None;
    }
    Some(SavedLoop {
        id: cur.id.clone(),
        label: cur.label.clone(),
        start_s: s_step.start_s,
        end_s: e_step.end_s,
        start_coord: s_step.to_coord(),
        end_coord: e_step.to_coord(),
    })
}

fn nudge_selected_loop(app: &Rc<RefCell<App>>, is_start: bool, delta_beats: isize) {
    let updated = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) else {
            return;
        };
        let Some(cur) = selected_saved_loop(&a).cloned() else {
            return;
        };
        ensure_song_tabs_loaded(&mut a);
        let grid = current_beat_grid(&a);
        let Some(next) = compute_nudged_loop(&cur, &grid, is_start, delta_beats) else {
            return;
        };
        match a.catalog.update_song_loop(&slug, next) {
            Ok(saved) => {
                if let Some(ref mut sm) = a.song {
                    sm.loops = saved.clone();
                }
                a.saved_loops = saved;
                a.last_loop_check_pos = None;
                let seek_now = is_start && a.loop_enabled;
                if seek_now {
                    cancel_loop_count_in(&mut a);
                }
                sync_active_loop_to_player(&mut a, seek_now);
                true
            }
            Err(e) => {
                eprintln!("failed to update Loop '{}' for '{slug}': {e}", cur.id);
                false
            }
        }
    };
    if updated {
        rebuild_loop_rows(app);
    }
}

fn rename_saved_loop(app: &Rc<RefCell<App>>, loop_id: &str, new_label: &str) -> bool {
    let trimmed = new_label.trim();
    let changed = {
        let mut a = app.borrow_mut();
        let mut clear_edit = false;
        let ok = if trimmed.is_empty() {
            clear_edit = true;
            true
        } else if let (Some(slug), Some(mut item)) = (
            a.song.as_ref().map(|s| s.slug.clone()),
            a.saved_loops.iter().find(|l| l.id == loop_id).cloned(),
        ) {
            if item.label == trimmed {
                clear_edit = true;
                true
            } else {
                item.label = trimmed.to_string();
                match a.catalog.update_song_loop(&slug, item) {
                    Ok(saved) => {
                        clear_edit = true;
                        if let Some(ref mut sm) = a.song {
                            sm.loops = saved.clone();
                        }
                        a.saved_loops = saved;
                        true
                    }
                    Err(e) => {
                        eprintln!("failed to rename Loop '{loop_id}' for '{slug}': {e}");
                        false
                    }
                }
            }
        } else {
            clear_edit = true;
            true
        };
        if clear_edit && a.editing_loop_id.as_deref() == Some(loop_id) {
            a.editing_loop_id = None;
            a.editing_loop_entry = None;
        }
        ok
    };
    if changed {
        rebuild_loop_rows(app);
    }
    changed
}

fn delete_saved_loop(app: &Rc<RefCell<App>>, loop_id: &str) {
    let deleted = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) else {
            return;
        };
        match a.catalog.delete_song_loop(&slug, loop_id) {
            Ok(saved) => {
                if let Some(ref mut sm) = a.song {
                    sm.loops = saved.clone();
                }
                a.saved_loops = saved;
                if a.editing_loop_id.as_deref() == Some(loop_id) {
                    a.editing_loop_id = None;
                    a.editing_loop_entry = None;
                }
                if a.selected_loop_id.as_deref() == Some(loop_id) {
                    cancel_loop_count_in(&mut a);
                    a.last_loop_check_pos = None;
                    a.selected_loop_id = None;
                    sync_active_loop_to_player(&mut a, false);
                } else {
                    sync_tab_loops(&a);
                    refresh_player_widgets(&a);
                }
                true
            }
            Err(e) => {
                eprintln!("failed to delete Loop '{loop_id}' for '{slug}': {e}");
                false
            }
        }
    };
    if deleted {
        rebuild_loop_rows(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

fn sync_tab_loops(a: &App) {
    if let Some(ref tc) = a.tab_canvas {
        let tab_grid = if a
            .saved_loops
            .iter()
            .any(|l| l.start_coord.is_some() && l.end_coord.is_some())
        {
            current_tab_beat_grid(a)
        } else {
            None
        };
        let loops: Vec<(f64, f64)> = a
            .saved_loops
            .iter()
            .map(|l| metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref()))
            .collect();
        let active_idx = a
            .selected_loop_id
            .as_deref()
            .and_then(|sid| a.saved_loops.iter().position(|l| l.id == sid));
        tc.set_loops(loops, active_idx, a.loop_enabled);
    }
}

fn refresh_tab_loop_widgets(a: &App) {
    let (btn_lbl, active, clear_vis, pick_active, pending) = match a.tab_loop_pick {
        TabLoopPick::Idle => (
            "Pick Loop".to_string(),
            a.loop_range.is_some(),
            a.loop_range.is_some(),
            false,
            None,
        ),
        TabLoopPick::PickStart => (
            "Pick start beat…".to_string(),
            true,
            false,
            true,
            None,
        ),
        TabLoopPick::PickEnd { bar_num, beat, start_t, end_t } => (
            format!("Bar {}.{} → pick end…", bar_num, beat),
            true,
            false,
            true,
            Some((start_t, end_t)),
        ),
    };
    if let Some(ref b) = a.tab_loop_btn {
        b.set_label(&btn_lbl);
        if active {
            b.add_css_class("tab-on");
        } else {
            b.remove_css_class("tab-on");
        }
    }
    if let Some(ref cb) = a.tab_loop_clear_btn {
        cb.set_visible(clear_vis);
    }
    sync_tab_loops(a);
    if let Some(ref tc) = a.tab_canvas {
        tc.set_bar_pick_mode(pick_active, pending);
    }
}

fn cancel_tab_loop_pick(a: &mut App) {
    if a.tab_loop_pick != TabLoopPick::Idle {
        a.tab_loop_pick = TabLoopPick::Idle;
        refresh_tab_loop_widgets(a);
    }
}

fn handle_tab_beat_pick(app: &Rc<RefCell<App>>, pick: BeatPick) {
    let range_to_apply = {
        let mut a = app.borrow_mut();
        match a.tab_loop_pick {
            TabLoopPick::Idle => None,
            TabLoopPick::PickStart => {
                a.tab_loop_pick = TabLoopPick::PickEnd {
                    bar_num: pick.bar_number,
                    beat: pick.beat,
                    start_t: pick.start_t,
                    end_t: pick.end_t,
                };
                refresh_tab_loop_widgets(&a);
                None
            }
            TabLoopPick::PickEnd {
                start_t: a_s,
                end_t: a_e,
                ..
            } => {
                a.tab_loop_pick = TabLoopPick::Idle;
                let (lo, hi) = (a_s.min(pick.start_t), a_e.max(pick.end_t));
                refresh_tab_loop_widgets(&a);
                Some((lo, hi))
            }
        }
    };
    if let Some((s, e)) = range_to_apply {
        add_loop_from_range(app, s, e, true, None);
    }
}

fn set_loop_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().rec_engine.is_running() {
            return;
        }
        if app.borrow().rec_open {
            set_rec_open(app, false);
        }
        close_other_toolbar_dropdowns(app, Some(ToolbarDropdown::Looper));
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
        {
            let mut a = app.borrow_mut();
            ensure_song_tabs_loaded(&mut a);
            update_loop_controls(&a);
        }
        rebuild_loop_rows(app);
    } else {
        stop_nudge_repeat(app);
        let pending_rename = {
            let mut a = app.borrow_mut();
            a.editing_loop_entry.take().and_then(|ent| {
                a.editing_loop_id
                    .take()
                    .map(|id| (id, ent.text().to_string()))
            })
        };
        if let Some((id, txt)) = pending_rename {
            rename_saved_loop(app, &id, &txt);
        } else {
            let mut a = app.borrow_mut();
            a.editing_loop_id = None;
            a.editing_loop_entry = None;
        }
        RootExt::set_focus(&app.borrow().win, None::<&Widget>);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.loop_hover_timer);
    if open {
        a.loop_hover.open = true;
        a.loop_hover.pinned = true;
        a.loop_open = true;
    } else {
        a.loop_hover.force_close();
        a.loop_open = false;
    }
    show_toolbar_dropdown(app, &a, ToolbarDropdown::Looper, open);
    refresh_loop_btn(&a);
}

fn toggle_loop_pin(app: &Rc<RefCell<App>>) {
    let want_open = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.loop_hover_timer);
        if !a.loop_hover.pinned && a.rec_engine.is_running() {
            return;
        }
        a.loop_hover.on_click_toggle_pin()
    };
    set_loop_open(app, want_open);
}

fn show_loop_hover(app: &Rc<RefCell<App>>) {
    let (blocked, rec_busy) = {
        let a = app.borrow();
        (
            other_pinned_dropdown_open(&a, ToolbarDropdown::Looper),
            a.rec_engine.is_running(),
        )
    };
    if rec_busy {
        app.borrow_mut().loop_hover.on_hover_enter_btn(true);
        return;
    }
    if !blocked {
        close_other_unpinned_hover_dropdowns(app, ToolbarDropdown::Looper);
    }
    let need_rebuild = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.loop_hover_timer);
        let was_open = a.loop_open;
        let should_open = a.loop_hover.on_hover_enter_btn(blocked);
        a.loop_open = should_open;
        if should_open && !was_open {
            ensure_song_tabs_loaded(&mut a);
            update_loop_controls(&a);
            show_toolbar_dropdown(app, &a, ToolbarDropdown::Looper, true);
        }
        refresh_loop_btn(&a);
        should_open && !was_open
    };
    if need_rebuild {
        rebuild_loop_rows(app);
        schedule_reposition_toolbar_dropdowns(app);
    }
}

fn schedule_loop_hover_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.loop_hover_timer);
    let app_t = app.clone();
    let tid = glib::timeout_add_local_once(
        std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
        move || {
            let should_close = {
                let mut a = app_t.borrow_mut();
                a.loop_hover_timer = None;
                let focus_inside = is_descendant(
                    RootExt::focus(&a.win).as_ref(),
                    a.loop_drawer.as_ref().map(|w| w.upcast_ref()),
                );
                if a.editing_loop_id.is_some() || focus_inside {
                    false
                } else {
                    a.loop_hover.on_hover_timer_fire()
                }
            };
            if should_close {
                stop_nudge_repeat(&app_t);
                let mut a = app_t.borrow_mut();
                a.loop_open = false;
                show_toolbar_dropdown(&app_t, &a, ToolbarDropdown::Looper, false);
                refresh_loop_btn(&a);
            }
        },
    );
    a.loop_hover_timer = Some(tid);
}

fn ensure_tabs_for_saved_loops(a: &mut App) {
    if has_coord_saved_loops(&a.saved_loops) {
        ensure_song_tabs_loaded(a);
    }
}

fn rebuild_loop_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, scene_box, scene_row, loops, selected_id, loop_enabled, editing_id, markers, dur, tab_grid) = {
        let mut a = app.borrow_mut();
        let Some(rb) = a.loop_rows_box.clone() else {
            return;
        };
        ensure_tabs_for_saved_loops(&mut a);
        let d = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        let tg = if has_coord_saved_loops(&a.saved_loops) {
            current_tab_beat_grid(&a)
        } else {
            None
        };
        (
            rb,
            a.loop_scene_box.clone(),
            a.loop_scene_row.clone(),
            a.saved_loops.clone(),
            a.selected_loop_id.clone(),
            a.loop_enabled,
            a.editing_loop_id.clone(),
            a.markers.clone(),
            d,
            tg,
        )
    };
    app.borrow_mut().editing_loop_entry = None;
    clear_box(&rows_box);
    if loops.is_empty() {
        let empty = Label::builder()
            .label("No saved loops yet")
            .xalign(0.5)
            .hexpand(true)
            .build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
    } else {
        for item in &loops {
            let is_active = loop_enabled && selected_id.as_deref() == Some(item.id.as_str());
            let is_editing = editing_id.as_deref() == Some(item.id.as_str());
            let rb = gtk4::Box::new(Orientation::Horizontal, 4);
            rb.add_css_class("loop-row-box");
            if is_active {
                rb.add_css_class("in-loop");
            }

            if is_editing {
                let ent = Entry::new();
                ent.add_css_class("loop-rename-entry");
                ent.set_hexpand(true);
                ent.set_text(&item.label);
                let id_a = item.id.clone();
                let app_a = app.clone();
                ent.connect_activate(move |e| {
                    if rename_saved_loop(&app_a, &id_a, &e.text()) {
                        RootExt::set_focus(&app_a.borrow().win, None::<&Widget>);
                    }
                });
                let fctrl = EventControllerFocus::new();
                let id_f = item.id.clone();
                let app_f = app.clone();
                let ent_f = ent.clone();
                fctrl.connect_leave(move |_| {
                    let still_editing = app_f.borrow().editing_loop_id.as_deref() == Some(id_f.as_str());
                    if still_editing {
                        let txt = ent_f.text().to_string();
                        let id_c = id_f.clone();
                        let app_c = app_f.clone();
                        glib::idle_add_local_once(move || {
                            if app_c.borrow().editing_loop_id.as_deref() == Some(id_c.as_str()) {
                                rename_saved_loop(&app_c, &id_c, &txt);
                            }
                        });
                    }
                });
                ent.add_controller(fctrl);
                app.borrow_mut().editing_loop_entry = Some(ent.clone());
                rb.append(&ent);
                let ent_g = ent.clone();
                glib::idle_add_local_once(move || {
                    ent_g.grab_focus();
                    ent_g.select_region(0, -1);
                });
            } else {
                let sel_btn = Button::new();
                sel_btn.add_css_class("loop-select-btn");
                sel_btn.set_hexpand(true);
                sel_btn.set_focusable(false);
                sel_btn.set_focus_on_click(false);
                let inner = gtk4::Box::new(Orientation::Horizontal, 6);
                let name_lbl = Label::builder()
                    .label(&item.label)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                name_lbl.add_css_class("loop-name");
                let (res_s, res_e) =
                    metronome::resolve_saved_loop_bounds(item, tab_grid.as_ref());
                let time_lbl = Label::builder()
                    .label(&format!("{}–{}", fmt_time(res_s), fmt_time(res_e)))
                    .xalign(1.0)
                    .build();
                time_lbl.add_css_class("loop-time-meta");
                inner.append(&name_lbl);
                inner.append(&time_lbl);
                sel_btn.set_child(Some(&inner));
                let id_s = item.id.clone();
                let app_s = app.clone();
                sel_btn.connect_clicked(move |_| {
                    select_saved_loop(&app_s, &id_s);
                });
                rb.append(&sel_btn);

                let ren_btn = Button::with_label("✎");
                ren_btn.add_css_class("loop-rename-btn");
                ren_btn.set_focusable(false);
                ren_btn.set_focus_on_click(false);
                let id_r = item.id.clone();
                let app_r = app.clone();
                ren_btn.connect_clicked(move |_| {
                    app_r.borrow_mut().editing_loop_id = Some(id_r.clone());
                    rebuild_loop_rows(&app_r);
                });
                rb.append(&ren_btn);
            }

            let del_btn = Button::with_label("×");
            del_btn.add_css_class("edit-del");
            del_btn.set_focusable(false);
            del_btn.set_focus_on_click(false);
            let id_d = item.id.clone();
            let app_d = app.clone();
            del_btn.connect_clicked(move |_| {
                delete_saved_loop(&app_d, &id_d);
            });
            rb.append(&del_btn);
            rows_box.append(&rb);
        }
    }

    if let (Some(sb), Some(sr)) = (scene_box, scene_row) {
        clear_box(&sr);
        let has_scenes = !markers.is_empty();
        sb.set_visible(has_scenes);
        if has_scenes {
            for (idx, m) in markers.iter().enumerate() {
                let st_t = if idx == 0 { 0.0 } else { m.time };
                let en_t = markers.get(idx + 1).map(|nm| nm.time).unwrap_or(dur);
                let chip = Button::new();
                chip.add_css_class("loop-scene-chip");
                chip.set_focusable(false);
                chip.set_focus_on_click(false);
                let cbox = gtk4::Box::new(Orientation::Horizontal, 4);
                let dot = Label::builder().label(&m.scene.to_string()).xalign(0.5).build();
                dot.add_css_class("loop-scene-dot");
                dot.add_css_class(&format!("sc-on-{}", m.scene));
                let t_lbl = Label::builder().label(&fmt_time(st_t)).build();
                cbox.append(&dot);
                cbox.append(&t_lbl);
                chip.set_child(Some(&cbox));
                let app_sc = app.clone();
                let sc_label = m.label.clone();
                chip.connect_clicked(move |_| {
                    add_loop_from_range(&app_sc, st_t, en_t, true, Some(sc_label.clone()));
                });
                sr.append(&chip);
            }
        }
    }
}

fn recompute_tab_slots(a: &mut App) {
    recompute_tab_slots_inner(a, true);
}

fn recompute_tab_slots_inner(a: &mut App, sync_loop_player: bool) {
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
    let tcfg = a.catalog.song_tabs_cfg(&song.slug);
    let p_idx = a.tab_part_idx.min(score.parts.len().saturating_sub(1));
    a.tab_part_idx = p_idx;
    let sig = format!(
        "{:?}|{}|{:.2}|{}|{:?}",
        a.tab_score_key, p_idx, tcfg.offset, tcfg.unroll_repeats, tcfg.sync_anchors
    );
    if a.tab_view_sig.as_deref() == Some(sig.as_str()) && !a.tab_slots.is_empty() {
        sync_tab_loops(a);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_state(a.cur_pos);
        }
        return;
    }
    let slots = gp_parser::compute_slot_timings(&a.tab_base_slots, &tcfg.sync_anchors, tcfg.offset);
    a.tab_slots = slots.clone();
    a.tab_view_sig = Some(sig);
    if let (Some(tc), Some(part)) = (&a.tab_canvas, score.parts.get(p_idx)) {
        tc.set_data(Some(part.clone()), slots, tcfg.unroll_repeats);
        tc.set_state(a.cur_pos);
    }
    if sync_loop_player && a.selected_loop_id.is_some() {
        sync_active_loop_to_player(a, false);
    } else {
        sync_tab_loops(a);
    }
    refresh_play_metronome_beats(a);
}

fn set_tab_status(a: &App, msg: &str) {
    if let Some(ref lbl) = a.tab_status_lbl {
        lbl.set_text(msg);
        lbl.set_visible(!msg.is_empty());
    }
}

fn select_active_tabs_part(a: &mut App, part_idx: usize) -> bool {
    let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) else {
        return false;
    };
    let tk_opt = a.active_tab_part_key();
    match a.catalog.select_tabs_part(&slug, tk_opt.as_deref(), part_idx) {
        Ok(()) => {
            a.tab_part_idx = part_idx;
            set_tab_status(a, "");
            if tk_opt.is_none() {
                if let Some(ref mut sm) = a.song {
                    sm.tabs.default_part = Some(part_idx);
                }
            }
            recompute_tab_slots(a);
            true
        }
        Err(e) => {
            eprintln!("failed to save Tabs Part for '{}': {e}", slug);
            let msg = format!("Failed to save Part: {e}");
            set_tab_status(a, &msg);
            if a.rec_open {
                set_rec_status(a, msg);
            }
            false
        }
    }
}

fn load_song_tabs_state(a: &mut App, force_reload: bool) {
    load_song_tabs_state_inner(a, force_reload, true);
}

fn ensure_song_tabs_loaded(a: &mut App) {
    load_song_tabs_state_inner(a, false, false);
}

fn clear_song_tabs_state(a: &mut App, key: Option<(String, PathBuf, Option<u64>)>) {
    a.tab_score = None;
    a.tab_score_key = key;
    a.tab_base_slots.clear();
    a.tab_slots.clear();
    a.tab_view_sig = None;
}

fn load_song_tabs_state_inner(a: &mut App, force_reload: bool, sync_loop_player: bool) {
    let Some(ref song) = a.song.clone() else {
        clear_song_tabs_state(a, None);
        return;
    };
    let tcfg = a.catalog.song_tabs_cfg(&song.slug);
    if tcfg.file.is_empty() {
        clear_song_tabs_state(a, None);
        set_tab_status(a, "");
        return;
    }
    let tab_path = songs_dir_path().join(&tcfg.file);
    let key = (song.slug.clone(), tab_path.clone(), mtime_secs(&tab_path));
    match plan_song_tabs_load(
        force_reload,
        a.tab_score.is_some(),
        a.tab_score_key.as_ref(),
        &key,
    ) {
        TabsLoadAction::Skip => return,
        TabsLoadAction::RecomputeSlots => {
            recompute_tab_slots_inner(a, sync_loop_player);
            return;
        }
        TabsLoadAction::ParseFile => {}
    }
    if !tab_path.is_file() {
        clear_song_tabs_state(a, Some(key));
        set_tab_status(a, &format!("Missing local Tabs: {}", tcfg.file));
        return;
    }
    match gp_parser::parse_tab_file(&tab_path) {
        Ok(score) => {
            let slots = gp_parser::build_playback_slots(&score);
            let pref = a
                .active_tab_part_key()
                .and_then(|k| a.catalog.preferred_tabs_part(&song.slug, &k))
                .or(tcfg.default_part)
                .or_else(|| score.parts.iter().find(|p| p.name.to_ascii_lowercase().contains("bass")).map(|p| p.index))
                .unwrap_or(0);
            a.tab_part_idx = pref.min(score.parts.len().saturating_sub(1));
            a.tab_score = Some(score);
            a.tab_score_key = Some(key);
            a.tab_base_slots = slots;
            a.tab_view_sig = None;
            set_tab_status(a, "");
            recompute_tab_slots_inner(a, sync_loop_player);
        }
        Err(e) => {
            clear_song_tabs_state(a, Some(key));
            set_tab_status(a, &format!("Failed to read Tabs: {}", e));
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
    let (loaded, score_opt, part_idx, parts_open, settings_open, tcfg, parts_list_opt, transpose) = {
        let a = app.borrow();
        let tcfg = a
            .song
            .as_ref()
            .map(|s| a.catalog.song_tabs_cfg(&s.slug))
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
            a.player.transpose(),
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
                    let labels = gp_parser::transpose_tuning_labels(pt, transpose);
                    let meta = Label::builder().label(&gp_parser::format_tuning_short(&labels)).build();
                    meta.add_css_class("tab-part-meta");
                    row.append(&meta);
                }
                ib.set_child(Some(&row));
                let app_c = app.clone();
                let pi = pt.index;
                ib.connect_clicked(move |_| {
                    {
                        let mut a = app_c.borrow_mut();
                        a.tab_parts_open = false;
                        select_active_tabs_part(&mut a, pi);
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
                for anc in &tcfg.sync_anchors {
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
                    let anc_bar = anc.bar;
                    let anc_pass = anc.pass;
                    del.connect_clicked(move |_| {
                        {
                            let mut a = app_d.borrow_mut();
                            if let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) {
                                match a.catalog.remove_sync_anchor(&slug, anc_bar, anc_pass) {
                                    Ok(updated) => {
                                        if let Some(ref mut sm) = a.song {
                                            sm.tabs = updated;
                                        }
                                        set_tab_status(&a, "");
                                        recompute_tab_slots(&mut a);
                                    }
                                    Err(e) => {
                                        eprintln!("failed to remove Sync Anchor for '{}': {e}", slug);
                                        set_tab_status(&a, &format!("Failed to remove Sync Anchor: {e}"));
                                    }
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
    let dialog = FileDialog::builder().title("Choose Guitar Pro Tabs").build();
    let filter = FileFilter::new();
    filter.set_name(Some("Guitar Pro (*.gp, *.gpx, *.gp5, *.gp4, *.gp3)"));
    for ext in SUPPORTED_TAB_EXTS {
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
                    if let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) {
                        match a.catalog.import_song_tab_file(&slug, &path) {
                            Ok(updated) => {
                                if let Some(ref mut sm) = a.song {
                                    sm.tabs = updated;
                                }
                                set_tab_status(&a, "");
                                load_song_tabs_state(&mut a, true);
                                None
                            }
                            Err(e) => {
                                eprintln!("failed to import tab file for '{}': {e}", slug);
                                Some(format!("Could not import Tabs: {e}"))
                            }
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
        if app.borrow().rec_engine.is_running() {
            return;
        }
        if app.borrow().rec_open {
            set_rec_open(app, false);
        }
        if app.borrow().songs_open {
            set_songs_open(app, false);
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
            let live_pos = snap.extrapolated_pos();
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
        cancel_tab_loop_pick(&mut a);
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
    let refresh = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) else {
            return;
        };
        let cur = a.catalog.song_tabs_cfg(&slug);
        if cur.songsterr_url == url {
            false
        } else {
            match a.catalog.update_tabs_songsterr_url(&slug, &url) {
                Ok(updated) => {
                    if let Some(ref mut sm) = a.song {
                        sm.tabs = updated;
                    }
                    set_tab_status(&a, "");
                }
                Err(e) => {
                    eprintln!("failed to save Songsterr URL for '{}': {e}", slug);
                    set_tab_status(&a, &format!("Failed to save Songsterr URL: {e}"));
                }
            }
            true
        }
    };
    if refresh {
        refresh_tabs_widgets(app);
    }
}

fn commit_tab_offset(app: &Rc<RefCell<App>>, text: &str) {
    let Some(off) = parse_offset(text) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) else {
            return;
        };
        let cur = a.catalog.song_tabs_cfg(&slug);
        if (cur.offset - off).abs() < 1e-4 {
            return;
        }
        match a.catalog.update_tabs_offset(&slug, off) {
            Ok(updated) => {
                if let Some(ref mut sm) = a.song {
                    sm.tabs = updated;
                }
                set_tab_status(&a, "");
                recompute_tab_slots(&mut a);
            }
            Err(e) => {
                eprintln!("failed to save Tabs offset for '{}': {e}", slug);
                set_tab_status(&a, &format!("Failed to save offset: {e}"));
            }
        }
    }
    refresh_tabs_widgets(app);
}

fn nudge_tab_offset(app: &Rc<RefCell<App>>, delta: f64) {
    let shown_off = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) else {
            return;
        };
        let cur = a.catalog.song_tabs_cfg(&slug);
        let off = ((cur.offset + delta).clamp(-600.0, 600.0) * 100.0).round() / 100.0;
        match a.catalog.update_tabs_offset(&slug, off) {
            Ok(updated) => {
                if let Some(ref mut sm) = a.song {
                    sm.tabs = updated.clone();
                }
                set_tab_status(&a, "");
                recompute_tab_slots(&mut a);
                updated.offset
            }
            Err(e) => {
                eprintln!("failed to save Tabs offset for '{}': {e}", slug);
                set_tab_status(&a, &format!("Failed to save offset: {e}"));
                cur.offset
            }
        }
    };
    if let Some(ref oe) = app.borrow().tab_offset_entry {
        oe.set_text(&fmt_offset(shown_off));
    }
}

fn toggle_full_song_play(app: &Rc<RefCell<App>>) {
    {
        let a = app.borrow();
        if a.rec_engine.is_running() {
            drop(a);
            toggle_rec_record(app);
            return;
        }
        a.rec_preview.stop();
    }
    let start_ci_at = {
        let mut a = app.borrow_mut();
        if a.play_metro.is_count_in_active() {
            cancel_loop_count_in(&mut a);
            a.last_loop_check_pos = None;
            a.player.pause();
            a.cur_playing = false;
            a.anim_active = false;
            refresh_player_widgets(&a);
            sync_play_metronome(&a);
            return;
        }
        if !a.cur_playing && a.loop_enabled && a.loop_count_in {
            if let Some((la, _lb)) = a.loop_range {
                Some(la)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(la) = start_ci_at {
        start_loop_count_in(app, la);
        return;
    }
    let playing = {
        let mut a = app.borrow_mut();
        a.last_loop_check_pos = None;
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
        sync_play_metronome(&a);
        a.cur_playing
    };
    if playing {
        ensure_tab_anim(app);
        maybe_auto_switch(app, true);
    }
}

fn toggle_play(app: &Rc<RefCell<App>>) {
    {
        let a = app.borrow();
        if a.rec_engine.is_running() {
            drop(a);
            toggle_rec_record(app);
            return;
        }
        if a.rec_open {
            drop(a);
            toggle_rec_backing(app);
            return;
        }
    }
    toggle_full_song_play(app);
}

fn seek_by(app: &Rc<RefCell<App>>, delta: f64) {
    let target = {
        let mut a = app.borrow_mut();
        cancel_loop_count_in(&mut a);
        a.last_loop_check_pos = None;
        let dur = if a.cur_dur > 0.0 {
            a.cur_dur
        } else {
            a.song.as_ref().map(|s| s.duration).unwrap_or(0.0)
        };
        let t = (a.cur_pos + delta).clamp(0.0, if dur > 0.0 { (dur - 0.1).max(0.0) } else { 36000.0 });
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
            cancel_loop_count_in(&mut a);
            a.last_loop_check_pos = None;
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

fn refresh_playback_vol_widgets(a: &App) {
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
    if let Some(ref pi) = a.sound_play_mute_icon {
        pi.queue_draw();
    }
}

fn refresh_instrument_vol_widgets(a: &mut App) {
    let avail = a.inst_available;
    let pct = a.inst_vol_pct.clamp(0.0, MAX_INSTRUMENT_PCT);
    let muted = a.inst_vol_muted;
    if let Some(ref box_w) = a.inst_vol_box {
        box_w.set_sensitive(avail);
        if avail {
            box_w.remove_css_class("sound-row-disabled");
        } else {
            box_w.add_css_class("sound-row-disabled");
        }
        if avail && (muted || pct <= 0.5) {
            box_w.add_css_class("vol-muted");
        } else {
            box_w.remove_css_class("vol-muted");
        }
    }
    if let Some(ref sc) = a.inst_vol_scale {
        a.syncing_inst_vol = true;
        sc.set_value(pct);
        a.syncing_inst_vol = false;
    }
    if let Some(ref lbl) = a.inst_vol_pct_lbl {
        if avail {
            lbl.set_text(&format!("{}%", pct.round() as i32));
        } else {
            lbl.set_text("—");
        }
    }
    if let Some(ref ic) = a.inst_vol_icon {
        ic.queue_draw();
    }
}

fn plan_tuner_open_mute(avail: bool, was_muted: bool) -> (bool, bool) {
    if avail && !was_muted {
        (true, true)
    } else {
        (false, false)
    }
}

fn plan_tuner_close_unmute(tuner_muted_bias: &mut bool) -> bool {
    let should_unmute = *tuner_muted_bias;
    *tuner_muted_bias = false;
    should_unmute
}

fn restore_bias_mute_after_tuner(a: &mut App) {
    if plan_tuner_close_unmute(&mut a.tuner_muted_bias) {
        a.inst_vol_muted = false;
        a.inst_audio.request_set_mute(false);
        refresh_instrument_vol_widgets(a);
    }
}

fn can_open_tuner(rec_running: bool) -> bool {
    !rec_running
}

fn plan_tuner_open_async_mute(
    tuner_open: bool,
    live_muted: bool,
    tuner_muted_bias: &mut bool,
) -> bool {
    if !tuner_open {
        return false;
    }
    let (remember_unmute, send_mute) = plan_tuner_open_mute(true, live_muted);
    if send_mute {
        *tuner_muted_bias = remember_unmute;
        true
    } else {
        false
    }
}

fn apply_instrument_audio_state(a: &mut App, st: InstrumentAudioState) {
    match st {
        InstrumentAudioState::Unavailable => {
            a.inst_available = false;
        }
        InstrumentAudioState::Available { volume, .. } => {
            a.inst_available = true;
            a.inst_vol_pct = volume.percent;
            a.inst_vol_muted = volume.muted;
            if plan_tuner_open_async_mute(
                a.tuner_open,
                volume.muted,
                &mut a.tuner_muted_bias,
            ) {
                a.inst_vol_muted = true;
                a.inst_audio.request_set_mute(true);
            }
        }
    }
    refresh_instrument_vol_widgets(a);
}

fn toggle_instrument_mute(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    if !a.inst_available {
        return;
    }
    a.inst_vol_muted = !a.inst_vol_muted;
    let muted = a.inst_vol_muted;
    a.inst_audio.request_set_mute(muted);
    refresh_instrument_vol_widgets(&mut a);
}

fn toggle_bias_power(app: &Rc<RefCell<App>>) {
    let launch = {
        let mut a = app.borrow_mut();
        match a.bias_state {
            BiasWinState::Stopped => {
                if a.bias_launching {
                    return;
                }
                a.bias_launching = true;
                refresh_bias_btn(&a);
                true
            }
            BiasWinState::Visible | BiasWinState::Hidden => false,
        }
    };
    std::thread::spawn(move || {
        if launch {
            hypr::launch_bias_fx2();
        } else {
            hypr::close_bias_fx2();
        }
    });
}

fn toggle_bias_window(app: &Rc<RefCell<App>>) {
    let st = {
        let mut a = app.borrow_mut();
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
}

fn adjust_instrument_volume(app: &Rc<RefCell<App>>, delta: f64) {
    let mut a = app.borrow_mut();
    if !a.inst_available {
        a.inst_audio.request_refresh();
        return;
    }
    let new_v = (a.inst_vol_pct + delta).round().clamp(0.0, MAX_INSTRUMENT_PCT);
    a.inst_vol_pct = new_v;
    if a.inst_vol_muted && new_v > 0.5 {
        a.inst_vol_muted = false;
        a.inst_audio.request_set_mute(false);
    }
    a.inst_audio.request_set_volume(new_v);
    refresh_instrument_vol_widgets(&mut a);
}

fn cancel_hover_timer(slot: &mut Option<SourceId>) {
    if let Some(tid) = slot.take() {
        tid.remove();
    }
}

fn format_transpose_semitones(semitones: i32) -> String {
    let s = crate::mpv::clamp_transpose(semitones);
    if s > 0 {
        format!("+{s}")
    } else {
        s.to_string()
    }
}

fn parse_transpose_input(s: &str) -> Option<i32> {
    s.trim().parse::<i32>().ok().map(crate::mpv::clamp_transpose)
}

fn refresh_transpose_btn_style(a: &App) {
    if let Some(ref b) = a.transpose_btn {
        if a.transpose_hover.pinned {
            b.add_css_class("transpose-on");
        } else {
            b.remove_css_class("transpose-on");
        }
    }
    if let Some(ref ic) = a.transpose_icon {
        ic.queue_draw();
    }
}

fn refresh_transpose_widgets(a: &App) {
    let s = a.player.transpose();
    if let Some(ref entry) = a.transpose_entry {
        let formatted = format_transpose_semitones(s);
        if entry.text() != formatted {
            entry.set_text(&formatted);
        }
        if s != crate::mpv::DEFAULT_TRANSPOSE {
            entry.add_css_class("transpose-active");
        } else {
            entry.remove_css_class("transpose-active");
        }
    }
    if let Some(ref btn) = a.transpose_minus_btn {
        btn.set_sensitive(s > crate::mpv::MIN_TRANSPOSE);
    }
    if let Some(ref btn) = a.transpose_plus_btn {
        btn.set_sensitive(s < crate::mpv::MAX_TRANSPOSE);
    }
    refresh_transpose_btn_style(a);
}

fn set_transpose(app: &Rc<RefCell<App>>, semitones: i32) {
    let clamped = crate::mpv::clamp_transpose(semitones);
    let refresh_parts = {
        let a = app.borrow();
        a.player.set_transpose(clamped);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_transpose(clamped);
        }
        refresh_transpose_widgets(&a);
        a.tab_parts_open && a.tab_score.is_some()
    };
    if refresh_parts {
        refresh_tabs_widgets(app);
    }
}

fn transpose_focus_inside(a: &App) -> bool {
    is_descendant(
        RootExt::focus(&a.win).as_ref(),
        a.transpose_drawer.as_ref().map(|w| w.upcast_ref()),
    )
}

fn adjust_transpose(app: &Rc<RefCell<App>>, delta: i32) {
    let next = app.borrow().player.transpose() + delta;
    set_transpose(app, next);
}

fn commit_transpose_entry(app: &Rc<RefCell<App>>, raw: &str) {
    if let Some(val) = parse_transpose_input(raw) {
        set_transpose(app, val);
    } else {
        refresh_transpose_widgets(&app.borrow());
    }
}

fn set_transpose_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        close_other_toolbar_dropdowns(app, Some(ToolbarDropdown::Transpose));
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.transpose_hover_timer);
    if open {
        a.transpose_hover.open = true;
        a.transpose_hover.pinned = true;
        a.transpose_open = true;
    } else {
        a.transpose_hover.force_close();
        a.transpose_open = false;
    }
    show_toolbar_dropdown(app, &a, ToolbarDropdown::Transpose, open);
    refresh_transpose_btn_style(&a);
}

fn toggle_transpose_pin(app: &Rc<RefCell<App>>) {
    let want_open = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.transpose_hover_timer);
        a.transpose_hover.on_click_toggle_pin()
    };
    set_transpose_open(app, want_open);
}

fn show_transpose_hover(app: &Rc<RefCell<App>>) {
    let blocked = other_pinned_dropdown_open(&app.borrow(), ToolbarDropdown::Transpose);
    if !blocked {
        close_other_unpinned_hover_dropdowns(app, ToolbarDropdown::Transpose);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.transpose_hover_timer);
    let was_open = a.transpose_open;
    let should_open = a.transpose_hover.on_hover_enter_btn(blocked);
    a.transpose_open = should_open;
    if should_open && !was_open {
        show_toolbar_dropdown(app, &a, ToolbarDropdown::Transpose, true);
    }
    refresh_transpose_btn_style(&a);
}

fn schedule_transpose_hover_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.transpose_hover_timer);
    let app_t = app.clone();
    let tid = glib::timeout_add_local_once(
        std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
        move || {
            let mut a = app_t.borrow_mut();
            a.transpose_hover_timer = None;
            if !transpose_focus_inside(&a) && a.transpose_hover.on_hover_timer_fire() {
                a.transpose_open = false;
                show_toolbar_dropdown(&app_t, &a, ToolbarDropdown::Transpose, false);
                refresh_transpose_btn_style(&a);
            }
        },
    );
    a.transpose_hover_timer = Some(tid);
}

fn refresh_sound_btn_style(a: &App) {
    if let Some(ref b) = a.vol_btn {
        if a.sound_hover.pinned {
            b.add_css_class("sound-on");
        } else {
            b.remove_css_class("sound-on");
        }
    }
    if let Some(ref ic) = a.vol_icon {
        ic.queue_draw();
    }
}

fn set_sound_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        close_other_toolbar_dropdowns(app, Some(ToolbarDropdown::Sound));
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.sound_hover_timer);
    if open {
        a.sound_hover.open = true;
        a.sound_hover.pinned = true;
        a.sound_open = true;
    } else {
        a.sound_hover.force_close();
        a.sound_open = false;
    }
    show_toolbar_dropdown(app, &a, ToolbarDropdown::Sound, open);
    refresh_sound_btn_style(&a);
}

fn set_bias_sound_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        close_other_toolbar_dropdowns(app, Some(ToolbarDropdown::BiasSound));
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
        app.borrow().inst_audio.request_refresh();
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.bias_hover_timer);
    if open {
        a.bias_hover.open = true;
        a.bias_hover.pinned = true;
        a.bias_sound_open = true;
    } else {
        a.bias_hover.force_close();
        a.bias_sound_open = false;
    }
    show_toolbar_dropdown(app, &a, ToolbarDropdown::BiasSound, open);
    refresh_bias_btn(&a);
}

fn toggle_sound_pin(app: &Rc<RefCell<App>>) {
    let want_open = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.sound_hover_timer);
        a.sound_hover.on_click_toggle_pin()
    };
    set_sound_open(app, want_open);
}

fn toggle_bias_sound_pin(app: &Rc<RefCell<App>>) {
    let want_open = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.bias_hover_timer);
        a.bias_hover.on_click_toggle_pin()
    };
    set_bias_sound_open(app, want_open);
}

fn show_sound_hover(app: &Rc<RefCell<App>>) {
    let blocked = other_pinned_dropdown_open(&app.borrow(), ToolbarDropdown::Sound);
    if !blocked {
        close_other_unpinned_hover_dropdowns(app, ToolbarDropdown::Sound);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.sound_hover_timer);
    let was_open = a.sound_open;
    let should_open = a.sound_hover.on_hover_enter_btn(blocked);
    a.sound_open = should_open;
    if should_open && !was_open {
        show_toolbar_dropdown(app, &a, ToolbarDropdown::Sound, true);
    }
    refresh_sound_btn_style(&a);
}

fn show_bias_sound_hover(app: &Rc<RefCell<App>>) {
    let blocked = other_pinned_dropdown_open(&app.borrow(), ToolbarDropdown::BiasSound);
    if !blocked {
        close_other_unpinned_hover_dropdowns(app, ToolbarDropdown::BiasSound);
    }
    let refresh_inst = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.bias_hover_timer);
        let was_open = a.bias_sound_open;
        let should_open = a.bias_hover.on_hover_enter_btn(blocked);
        a.bias_sound_open = should_open;
        if should_open && !was_open {
            show_toolbar_dropdown(app, &a, ToolbarDropdown::BiasSound, true);
        }
        refresh_bias_btn(&a);
        should_open && !was_open
    };
    if refresh_inst {
        app.borrow().inst_audio.request_refresh();
    }
}

fn schedule_sound_hover_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.sound_hover_timer);
    let app_t = app.clone();
    let tid = glib::timeout_add_local_once(
        std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
        move || {
            let mut a = app_t.borrow_mut();
            a.sound_hover_timer = None;
            if a.sound_hover.on_hover_timer_fire() {
                a.sound_open = false;
                show_toolbar_dropdown(&app_t, &a, ToolbarDropdown::Sound, false);
                refresh_sound_btn_style(&a);
            }
        },
    );
    a.sound_hover_timer = Some(tid);
}

fn schedule_bias_hover_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.bias_hover_timer);
    let app_t = app.clone();
    let tid = glib::timeout_add_local_once(
        std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
        move || {
            let mut a = app_t.borrow_mut();
            a.bias_hover_timer = None;
            if a.bias_hover.on_hover_timer_fire() {
                a.bias_sound_open = false;
                show_toolbar_dropdown(&app_t, &a, ToolbarDropdown::BiasSound, false);
                refresh_bias_btn(&a);
            }
        },
    );
    a.bias_hover_timer = Some(tid);
}

fn toggle_mute(app: &Rc<RefCell<App>>) {
    let a = app.borrow();
    let muted = a.player.toggle_mute();
    a.rec_live.muted.store(muted, Ordering::Relaxed);
    refresh_playback_vol_widgets(&a);
}

fn cycle_mode(app: &Rc<RefCell<App>>, delta: i32) {
    let (nxt_opt, rec_open) = {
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
        (Some(nxt.to_string()), a.rec_open)
    };
    if rec_open {
        if let Some(nxt) = nxt_opt {
            request_rec_mix_decode(app, &nxt, false);
        }
    }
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
        let (playing, open_tabs, wrap_to) = {
            let mut a = app_c.borrow_mut();
            if a.song.is_none() {
                a.tick_id = None;
                return ControlFlow::Break;
            }
            if a.dragging {
                refresh_player_widgets(&a);
                return ControlFlow::Continue;
            }
            if let Some(ci_mode) = a.play_metro.active_count_in_mode() {
                a.last_loop_check_pos =
                    armed_loop_check_pos(a.loop_enabled, a.loop_count_in, a.loop_range);
                a.cur_playing = true;
                if ci_mode == metronome::LoopCountInMode::PreRoll {
                    let snap = a.player.snapshot();
                    a.cur_pos = snap.pos;
                    if snap.duration > 0.0 {
                        a.cur_dur = snap.duration;
                    }
                    a.cur_mode = snap.mode.clone();
                } else if let Some((la, _)) = a.loop_range {
                    a.cur_pos = la;
                }
                refresh_count_in_badge(&a);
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
            a.cur_mode = snap.mode.clone();
            let wrap_to = if a.loop_enabled && a.loop_count_in && !a.rec_open {
                if let Some((la, lb)) = a.loop_range {
                    let audio_now = snap.extrapolated_pos();
                    let prev_pos = a.last_loop_check_pos;
                    if should_wrap_loop_count_in(
                        prev_pos,
                        audio_now,
                        snap.pos,
                        snap.playing,
                        was_playing,
                        la,
                        lb,
                    ) {
                        a.last_loop_check_pos = None;
                        Some(la)
                    } else {
                        a.last_loop_check_pos = if snap.playing { Some(audio_now) } else { None };
                        None
                    }
                } else {
                    a.last_loop_check_pos = None;
                    None
                }
            } else {
                a.last_loop_check_pos = None;
                None
            };
            if wrap_to.is_none() {
                if snap.playing && !was_playing {
                    snap_tab_clock(&mut a, Some(snap.pos));
                } else if !snap.playing {
                    a.tab_smooth_pos = snap.pos;
                }
                refresh_count_in_badge(&a);
                refresh_player_widgets(&a);
                sync_play_metronome(&a);
            }
            (snap.playing, a.tabs_open, wrap_to)
        };
        if let Some(la) = wrap_to {
            start_loop_count_in(&app_c, la);
            return ControlFlow::Continue;
        }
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

fn resolve_fallback_bpm(a: &App) -> f64 {
    let Some(ref song) = a.song else {
        return 120.0;
    };
    let song_dir = a
        .rec_explicit_dir
        .clone()
        .unwrap_or_else(|| crate::util::playalong_dir_path().join(&song.slug));
    rec_store::resolve_fallback_bpm(a.rec_session.as_ref(), &song.slug, &song_dir).unwrap_or(120.0)
}

fn refresh_play_metronome_beats(a: &App) {
    let dur = if a.cur_dur > 0.0 {
        a.cur_dur
    } else {
        a.song.as_ref().map(|s| s.duration).unwrap_or(180.0)
    };
    let fb_bpm = resolve_fallback_bpm(a);
    let has_tabs = a.tab_score.is_some() && !a.tab_slots.is_empty();
    let base_beats = metronome::build_beat_schedule(
        a.tab_score.as_ref(),
        &a.tab_slots,
        a.tab_part_idx,
        fb_bpm,
        dur,
    );
    let slug = a.song.as_ref().map(|s| s.slug.clone()).unwrap_or_default();
    let tab_sig = a.tab_view_sig.clone().unwrap_or_default();
    let cache_key = format!("{}|{}|{}", slug, has_tabs, tab_sig);
    let audio_path = a.song.as_ref().and_then(|s| {
        s.tracks
            .get("drums")
            .or_else(|| s.tracks.get("full"))
            .map(PathBuf::from)
    });
    a.play_metro
        .update_song_schedule(cache_key, base_beats, has_tabs, audio_path);
}

fn sync_play_metronome(a: &App) {
    let rec_busy = a.rec_engine.is_running() || a.rec_preview.playing_id().is_some();
    a.play_metro.sync_playback(a.cur_playing, rec_busy);
}

fn refresh_metro_dropdown_widgets(a: &App) {
    let on = a.metronome_enabled;
    if let Some(ref mb) = a.metro_btn {
        if on {
            mb.add_css_class("metro-on");
        } else {
            mb.remove_css_class("metro-on");
        }
        if a.metro_hover.pinned {
            mb.add_css_class("metro-panel-on");
        } else {
            mb.remove_css_class("metro-panel-on");
        }
    }
    if let Some(ref mi) = a.metro_icon {
        mi.queue_draw();
    }
    if let Some(ref vr) = a.metro_vol_row {
        if !on || a.metronome_volume <= 0 {
            vr.add_css_class("vol-muted");
        } else {
            vr.remove_css_class("vol-muted");
        }
    }
    if let Some(ref mi) = a.metro_mute_icon {
        mi.queue_draw();
    }
    for (sound, btn, icon) in &a.metro_preset_btns {
        if *sound == a.metronome_sound {
            btn.add_css_class("metro-preset-on");
        } else {
            btn.remove_css_class("metro-preset-on");
        }
        icon.queue_draw();
    }
}

fn set_metronome_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        close_other_toolbar_dropdowns(app, Some(ToolbarDropdown::Metronome));
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
    } else {
        let a = app.borrow();
        RootExt::set_focus(&a.win, None::<&Widget>);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.metro_hover_timer);
    if open {
        a.metro_hover.open = true;
        a.metro_hover.pinned = true;
        a.metro_open = true;
    } else {
        a.metro_hover.force_close();
        a.metro_open = false;
    }
    refresh_metro_dropdown_widgets(&a);
    show_toolbar_dropdown(app, &a, ToolbarDropdown::Metronome, open);
}

fn toggle_metro_pin(app: &Rc<RefCell<App>>) {
    let want_open = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.metro_hover_timer);
        a.metro_hover.on_click_toggle_pin()
    };
    set_metronome_open(app, want_open);
}

fn show_metro_hover(app: &Rc<RefCell<App>>) {
    let blocked = other_pinned_dropdown_open(&app.borrow(), ToolbarDropdown::Metronome);
    if !blocked {
        close_other_unpinned_hover_dropdowns(app, ToolbarDropdown::Metronome);
    }
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.metro_hover_timer);
    let was_open = a.metro_open;
    let should_open = a.metro_hover.on_hover_enter_btn(blocked);
    a.metro_open = should_open;
    if should_open && !was_open {
        show_toolbar_dropdown(app, &a, ToolbarDropdown::Metronome, true);
    }
    refresh_metro_dropdown_widgets(&a);
}

fn schedule_metro_hover_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.metro_hover_timer);
    let app_t = app.clone();
    let tid = glib::timeout_add_local_once(
        std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
        move || {
            let mut a = app_t.borrow_mut();
            a.metro_hover_timer = None;
            if a.metro_hover.on_hover_timer_fire() {
                a.metro_open = false;
                show_toolbar_dropdown(&app_t, &a, ToolbarDropdown::Metronome, false);
                refresh_metro_dropdown_widgets(&a);
            }
        },
    );
    a.metro_hover_timer = Some(tid);
}

fn set_tuner_a4(app: &Rc<RefCell<App>>, hz: f64) {
    let clamped = hz.round().clamp(MIN_A4_HZ, MAX_A4_HZ);
    let mut a = app.borrow_mut();
    a.tuner_a4_hz = clamped;
    a.tuner_engine.set_a4_hz(clamped);
    if let Some(ref lbl) = a.tuner_ref_lbl {
        lbl.set_text(&format!("A4 {}", clamped as i32));
    }
    if let Some(ref cv) = a.tuner_canvas {
        cv.queue_draw();
    }
}

fn refresh_tuner_btn(a: &App) {
    if let Some(ref btn) = a.tuner_btn {
        if a.tuner_hover.pinned {
            btn.add_css_class("tuner-on");
        } else {
            btn.remove_css_class("tuner-on");
        }
    }
    if let Some(ref ic) = a.tuner_icon {
        ic.queue_draw();
    }
}

fn clear_tuner_readout(a: &mut App) {
    a.tuner_pitch = None;
    a.tuner_active = false;
    a.tuner_level = 0.0;
    a.tuner_error = None;
    if let Some(ref cv) = a.tuner_canvas {
        cv.queue_draw();
    }
}

fn set_tuner_open(app: &Rc<RefCell<App>>, open: bool) {
    let was_open = app.borrow().tuner_open;
    if open {
        if !can_open_tuner(app.borrow().rec_engine.is_running()) {
            return;
        }
        close_other_toolbar_dropdowns(app, Some(ToolbarDropdown::Tuner));
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        if app.borrow().app_settings_open {
            set_app_settings_open(app, false);
        }
        close_tab_popups(app);
    } else {
        let a = app.borrow();
        RootExt::set_focus(&a.win, None::<&Widget>);
    }
    let start_args = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.tuner_hover_timer);
        if open {
            a.tuner_hover.open = true;
            a.tuner_hover.pinned = true;
            a.tuner_open = true;
            if !was_open {
                clear_tuner_readout(&mut a);
                a.inst_audio.request_refresh();
            }
            show_toolbar_dropdown(app, &a, ToolbarDropdown::Tuner, true);
            refresh_tuner_btn(&a);
            if !was_open {
                Some((
                    a.tuner_engine.clone(),
                    a.rec_input_port.clone(),
                    a.tuner_emit.clone(),
                ))
            } else {
                None
            }
        } else {
            a.tuner_hover.force_close();
            a.tuner_open = false;
            clear_tuner_readout(&mut a);
            show_toolbar_dropdown(app, &a, ToolbarDropdown::Tuner, false);
            a.tuner_engine.stop();
            restore_bias_mute_after_tuner(&mut a);
            refresh_tuner_btn(&a);
            None
        }
    };
    if let Some((engine, port, Some(emit))) = start_args {
        engine.start(port, move |u| emit(u));
    }
}

fn toggle_tuner_pin(app: &Rc<RefCell<App>>) {
    let want_open = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.tuner_hover_timer);
        if !a.tuner_hover.pinned && !can_open_tuner(a.rec_engine.is_running()) {
            return;
        }
        a.tuner_hover.on_click_toggle_pin()
    };
    set_tuner_open(app, want_open);
}

fn show_tuner_hover(app: &Rc<RefCell<App>>) {
    let (blocked, was_open, rec_busy) = {
        let a = app.borrow();
        (
            other_pinned_dropdown_open(&a, ToolbarDropdown::Tuner),
            a.tuner_open,
            !can_open_tuner(a.rec_engine.is_running()),
        )
    };
    if rec_busy {
        app.borrow_mut().tuner_hover.on_hover_enter_btn(true);
        return;
    }
    if !blocked {
        close_other_unpinned_hover_dropdowns(app, ToolbarDropdown::Tuner);
    }
    let start_args = {
        let mut a = app.borrow_mut();
        cancel_hover_timer(&mut a.tuner_hover_timer);
        let should_open = a.tuner_hover.on_hover_enter_btn(blocked);
        a.tuner_open = should_open;
        if should_open && !was_open {
            clear_tuner_readout(&mut a);
            a.inst_audio.request_refresh();
            show_toolbar_dropdown(app, &a, ToolbarDropdown::Tuner, true);
            refresh_tuner_btn(&a);
            Some((
                a.tuner_engine.clone(),
                a.rec_input_port.clone(),
                a.tuner_emit.clone(),
            ))
        } else {
            refresh_tuner_btn(&a);
            None
        }
    };
    if let Some((engine, port, Some(emit))) = start_args {
        engine.start(port, move |u| emit(u));
    }
}

fn schedule_tuner_hover_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    cancel_hover_timer(&mut a.tuner_hover_timer);
    let app_t = app.clone();
    let tid = glib::timeout_add_local_once(
        std::time::Duration::from_millis(HOVER_CLOSE_DELAY_MS),
        move || {
            let mut a = app_t.borrow_mut();
            a.tuner_hover_timer = None;
            if a.tuner_hover.on_hover_timer_fire() {
                a.tuner_open = false;
                clear_tuner_readout(&mut a);
                show_toolbar_dropdown(&app_t, &a, ToolbarDropdown::Tuner, false);
                a.tuner_engine.stop();
                restore_bias_mute_after_tuner(&mut a);
                refresh_tuner_btn(&a);
            }
        },
    );
    a.tuner_hover_timer = Some(tid);
}

fn draw_tuner_gauge(cr: &Context, w: f64, h: f64, a: &App) {
    // Card background
    icons::rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 7.0);
    cr.set_source_rgba(0.086, 0.086, 0.086, 1.0);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(0.165, 0.165, 0.165, 1.0);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    if let Some(ref err) = a.tuner_error {
        cr.set_source_rgba(0.922, 0.341, 0.322, 0.95);
        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
        cr.set_font_size(12.0);
        let title = "No DI input found";
        if let Ok(ext) = cr.text_extents(title) {
            cr.move_to((w - ext.width()) * 0.5 - ext.x_bearing(), h * 0.44);
            let _ = cr.show_text(title);
        }
        cr.set_source_rgba(0.65, 0.65, 0.65, 0.9);
        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Normal);
        cr.set_font_size(10.0);
        let first_line = err.lines().next().unwrap_or(err.as_str());
        let clipped: String = if first_line.chars().count() > 36 {
            format!("{}…", first_line.chars().take(35).collect::<String>())
        } else {
            first_line.to_string()
        };
        if let Ok(ext) = cr.text_extents(&clipped) {
            cr.move_to((w - ext.width()) * 0.5 - ext.x_bearing(), h * 0.60);
            let _ = cr.show_text(&clipped);
        }
        return;
    }

    let emerald = (0.239, 0.780, 0.459, 1.0);
    let amber = (0.918, 0.620, 0.141, 1.0);
    let coral = (0.922, 0.341, 0.322, 1.0);
    let dim_hold = (0.467, 0.467, 0.467, 1.0);
    let idle_col = (0.282, 0.282, 0.282, 1.0);

    let pitch = a.tuner_pitch;
    let active = a.tuner_active;
    let status_col = match pitch {
        None => idle_col,
        Some(_) if !active => dim_hold,
        Some(p) if p.cents.abs() <= 5.0 => emerald,
        Some(p) if p.cents.abs() <= 15.0 => amber,
        Some(_) => coral,
    };

    // 1. Large Note + Octave
    let note_y = 48.0;
    cr.set_source_rgba(status_col.0, status_col.1, status_col.2, status_col.3);
    if let Some(p) = pitch {
        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
        cr.set_font_size(44.0);
        let n_ext = cr.text_extents(p.note_name).ok();
        let n_w = n_ext.map(|e| e.x_advance()).unwrap_or(28.0);
        let oct_str = p.octave.to_string();
        cr.set_font_size(18.0);
        let o_ext = cr.text_extents(&oct_str).ok();
        let o_w = o_ext.map(|e| e.x_advance()).unwrap_or(10.0);
        let start_x = (w - (n_w + o_w + 1.0)) * 0.5;
        cr.set_font_size(44.0);
        cr.move_to(start_x, note_y);
        let _ = cr.show_text(p.note_name);
        cr.set_font_size(18.0);
        cr.set_source_rgba(status_col.0, status_col.1, status_col.2, status_col.3 * 0.85);
        cr.move_to(start_x + n_w + 1.0, note_y + 2.0);
        let _ = cr.show_text(&oct_str);
    } else {
        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
        cr.set_font_size(38.0);
        if let Ok(ext) = cr.text_extents("—") {
            cr.move_to((w - ext.width()) * 0.5 - ext.x_bearing(), note_y - 4.0);
            let _ = cr.show_text("—");
        }
    }

    // 2. Precision -50¢ .. +50¢ meter bar
    let meter_y = 76.0;
    let x0 = 26.0;
    let x1 = w - 26.0;
    let cx = w * 0.5;
    let half_w = (x1 - x0) * 0.5;

    // Subtle track
    icons::rounded_rect(cr, x0, meter_y - 3.0, x1 - x0, 6.0, 3.0);
    cr.set_source_rgba(0.145, 0.145, 0.145, 1.0);
    let _ = cr.fill();

    // Emerald center target zone (±5¢)
    let zone_half = half_w * (5.0 / 50.0);
    icons::rounded_rect(cr, cx - zone_half, meter_y - 3.0, zone_half * 2.0, 6.0, 2.0);
    cr.set_source_rgba(emerald.0, emerald.1, emerald.2, 0.28);
    let _ = cr.fill();

    // Tick marks every 10¢
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    for step in -5i32..=5 {
        let tx = cx + (step as f64 / 5.0) * half_w;
        let is_major = step == 0 || step.abs() == 5;
        let tick_h = if step == 0 {
            9.0
        } else if is_major {
            6.5
        } else {
            4.5
        };
        if step == 0 {
            cr.set_source_rgba(emerald.0, emerald.1, emerald.2, 0.85);
            cr.set_line_width(1.6);
        } else {
            cr.set_source_rgba(0.36, 0.36, 0.36, 0.85);
            cr.set_line_width(1.0);
        }
        cr.move_to(tx, meter_y - tick_h);
        cr.line_to(tx, meter_y + tick_h);
        let _ = cr.stroke();
    }

    // Flat / Sharp end symbols (drawn as Cairo vectors to avoid missing font glyphs)
    let flat_lit = active && pitch.map(|p| p.cents < -5.0).unwrap_or(false);
    let sharp_lit = active && pitch.map(|p| p.cents > 5.0).unwrap_or(false);
    let fc = if flat_lit { status_col } else { (0.38, 0.38, 0.38, 1.0) };
    cr.set_source_rgba(fc.0, fc.1, fc.2, fc.3);
    cr.set_line_width(1.3);
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    {
        let fx = 11.0;
        let fy = meter_y;
        cr.move_to(fx, fy - 5.2);
        cr.line_to(fx, fy + 4.2);
        cr.curve_to(fx + 3.8, fy + 3.2, fx + 4.6, fy + 0.0, fx + 2.4, fy - 0.6);
        cr.curve_to(fx + 1.0, fy - 1.0, fx + 0.2, fy - 0.2, fx, fy + 0.4);
        let _ = cr.stroke();
    }
    let sc = if sharp_lit { status_col } else { (0.38, 0.38, 0.38, 1.0) };
    cr.set_source_rgba(sc.0, sc.1, sc.2, sc.3);
    cr.set_line_width(1.2);
    {
        let sx = w - 12.0;
        let sy = meter_y;
        cr.move_to(sx - 1.7, sy - 4.4);
        cr.line_to(sx - 1.7, sy + 4.4);
        cr.move_to(sx + 1.7, sy - 4.4);
        cr.line_to(sx + 1.7, sy + 4.4);
        cr.move_to(sx - 3.6, sy - 1.2);
        cr.line_to(sx + 3.6, sy - 2.4);
        cr.move_to(sx - 3.6, sy + 2.4);
        cr.line_to(sx + 3.6, sy + 1.2);
        let _ = cr.stroke();
    }

    // Indicator needle/pill
    if let Some(p) = pitch {
        let frac = (p.cents / 50.0).clamp(-1.0, 1.0);
        let nx = cx + frac * half_w;
        if active && p.cents.abs() <= 5.0 {
            cr.set_source_rgba(emerald.0, emerald.1, emerald.2, 0.28);
            cr.arc(nx, meter_y, 9.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        icons::rounded_rect(cr, nx - 3.0, meter_y - 11.0, 6.0, 22.0, 3.0);
        cr.set_source_rgba(status_col.0, status_col.1, status_col.2, status_col.3);
        let _ = cr.fill();
    }

    // 3. Numeric readout row (cents left, Hz right)
    let read_y = h - 20.0;
    cr.select_font_face("monospace", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
    cr.set_font_size(11.0);
    let (cents_txt, hz_txt, txt_col) = match pitch {
        Some(p) => (
            format!("{:+.1}¢", p.cents),
            format!("{:.1} Hz", p.freq_hz),
            if active { status_col } else { dim_hold },
        ),
        None => ("—".to_string(), "—".to_string(), (0.40, 0.40, 0.40, 1.0)),
    };
    cr.set_source_rgba(txt_col.0, txt_col.1, txt_col.2, txt_col.3);
    cr.move_to(14.0, read_y);
    let _ = cr.show_text(&cents_txt);
    cr.set_source_rgba(0.62, 0.62, 0.62, if pitch.is_some() { 1.0 } else { 0.55 });
    if let Ok(ext) = cr.text_extents(&hz_txt) {
        cr.move_to(w - 14.0 - ext.width() - ext.x_bearing(), read_y);
        let _ = cr.show_text(&hz_txt);
    }

    // 4. Thin DI input level bar along bottom
    let lvl = a.tuner_level.clamp(0.0, 1.0) as f64;
    let bar_x = 12.0;
    let bar_w = w - 24.0;
    let bar_y = h - 9.0;
    let bar_h = 3.0;
    icons::rounded_rect(cr, bar_x, bar_y, bar_w, bar_h, 1.5);
    cr.set_source_rgba(0.14, 0.14, 0.14, 1.0);
    let _ = cr.fill();
    if lvl > 0.01 {
        let lc = if lvl > 0.78 { amber } else { emerald };
        icons::rounded_rect(cr, bar_x, bar_y, (bar_w * lvl).max(3.0), bar_h, 1.5);
        cr.set_source_rgba(lc.0, lc.1, lc.2, 0.9);
        let _ = cr.fill();
    }
}

fn select_metronome_sound(app: &Rc<RefCell<App>>, sound: rec_audio::MetronomeSound) {
    let vol = {
        let mut a = app.borrow_mut();
        a.metronome_sound = sound;
        a.rec_live.set_metronome_sound(sound);
        if let Some(ref layout) = a.rec_layout {
            let updated = Arc::new(rec_audio::rebuild_slot_overlays(layout, sound));
            a.rec_layout = Some(updated);
        }
        refresh_metro_dropdown_widgets(&a);
        a.metronome_volume
    };
    schedule_prefs_save(app, false);
    crate::metronome::play_click_preview(sound, vol as f32);
}

fn toggle_global_metronome(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    a.metronome_enabled = !a.metronome_enabled;
    let on = a.metronome_enabled;
    a.rec_live.riff_click_enabled.store(on, Ordering::Relaxed);
    a.play_metro.set_enabled(on);
    if on && a.tab_score.is_none() {
        load_song_tabs_state(&mut a, false);
    }
    refresh_play_metronome_beats(&a);
    if let Some(ref wf) = a.rec_waveform {
        wf.set_flags(
            on,
            a.rec_live.count_in_enabled.load(Ordering::Relaxed),
            a.rec_engine.is_running(),
        );
    }
    refresh_metro_dropdown_widgets(&a);
    sync_play_metronome(&a);
}

// =========================================================================
// Record drawer helpers (merged BIAS Loop Recorder)
// =========================================================================

fn set_rec_status(a: &mut App, msg: impl Into<String>) {
    let s = msg.into();
    a.rec_status_text = s.clone();
    if let Some(ref lbl) = a.rec_status_lbl {
        lbl.set_text(&s);
    }
}

fn report_rec_error(a: &mut App, context: &str, err: &str) {
    eprintln!("{}: {}", context, err);
    set_rec_status(a, format!("Error: {}", err));
}

fn refresh_rec_btn(a: &App) {
    let is_live = a.rec_engine.is_running();
    if let Some(ref b) = a.rec_btn {
        if is_live {
            b.add_css_class("rec-live");
            b.remove_css_class("rec-on");
        } else if a.rec_open {
            b.add_css_class("rec-on");
            b.remove_css_class("rec-live");
        } else {
            b.remove_css_class("rec-on");
            b.remove_css_class("rec-live");
        }
    }
    if let Some(ref ic) = a.rec_icon {
        ic.queue_draw();
    }
}

fn refresh_rec_controls(a: &App) {
    let is_live = a.rec_engine.is_running();
    let prev_id = a.rec_preview.playing_id();
    let is_backing_prev = prev_id.as_deref() == Some("__backing__");
    let has_session = a.rec_session.is_some();
    let has_slot = a.active_rec_loop().is_some();

    if let Some(ref rb) = a.rec_record_btn {
        rb.set_sensitive(has_slot && a.rec_layout.is_some());
        if is_live {
            rb.set_label("■ Stop");
            rb.add_css_class("rec-live");
        } else {
            rb.set_label("● Record Loop");
            rb.remove_css_class("rec-live");
        }
    }
    if let Some(ref bb) = a.rec_backing_btn {
        bb.set_sensitive(!is_live && has_slot && a.rec_layout.is_some());
        if is_backing_prev {
            bb.set_label("■ Stop");
            bb.add_css_class("playing");
        } else {
            bb.set_label("▶ Backing");
            bb.remove_css_class("playing");
        }
    }
    if let Some(ref ci) = a.rec_countin_chk {
        ci.set_sensitive(has_session);
    }
    if let Some(ref sp) = a.rec_bpm_spin {
        sp.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref rst) = a.rec_reset_btn {
        rst.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref se) = a.rec_start_entry {
        se.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref ee) = a.rec_end_entry {
        ee.set_sensitive(!is_live && has_slot);
    }
    for nb in &a.rec_nudge_btns {
        nb.set_sensitive(!is_live && has_slot);
    }
    if let Some(ref wf) = a.rec_waveform {
        let show_rf = a.rec_live.riff_click_enabled.load(Ordering::Relaxed);
        let show_ci = a.rec_live.count_in_enabled.load(Ordering::Relaxed);
        wf.set_flags(show_rf, show_ci, is_live);
    }
    if let Some(ref sb) = a.songs_btn {
        sb.set_sensitive(!is_live);
    }
    if let Some(ref lbl) = a.rec_status_lbl {
        lbl.set_text(&a.rec_status_text);
    }
    refresh_rec_btn(a);
}

fn update_rec_meter(a: &App, peak_dbfs: f64) {
    let Some(ref m) = a.rec_meter else {
        return;
    };
    let frac = ((peak_dbfs + 60.0) / 60.0).clamp(0.0, 1.0);
    m.set_fraction(frac);
    m.remove_css_class("meter-warn");
    m.remove_css_class("meter-hot");
    if peak_dbfs >= -1.0 {
        m.add_css_class("meter-hot");
    } else if peak_dbfs >= -9.0 {
        m.add_css_class("meter-warn");
    }
}

fn rec_hotkey_to_slot_idx(key: Key, slot_count: usize) -> Option<usize> {
    let cap = slot_count.min(song_catalog::MAX_SCENES as usize) as i32;
    hotkey_to_scene(key, cap).map(|n| (n - 1) as usize)
}

fn rec_seed_max_scenes(has_active_preset_set: bool, preset_uuid: &str, active_capacity: i32) -> Option<i32> {
    if has_active_preset_set || !preset_uuid.is_empty() {
        Some(active_capacity)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RecPillMeta {
    label: String,
    tooltip: String,
    is_empty: bool,
    is_done: bool,
    group_css_class: Option<String>,
}

fn build_rec_pill_meta(
    loops: &[RecordingLoop],
    idx: usize,
    has_any_take: bool,
    has_main: bool,
    badge: &str,
) -> RecPillMeta {
    let lp = &loops[idx];
    let is_grouped = rec_store::loop_is_grouped(loops, idx);
    let label = if has_main {
        format!("{} ✓", badge)
    } else {
        badge.to_string()
    };
    let mut tooltip = if is_grouped {
        format!(
            "Scene {} ({}, loop {}) — {} ({:.1}s riff · {:.0} BPM)",
            lp.target_scene,
            badge,
            lp.num,
            lp.name,
            lp.riff_duration_s(),
            lp.bpm
        )
    } else {
        format!(
            "Scene {} — {} ({:.1}s riff · {:.0} BPM)",
            lp.target_scene,
            lp.name,
            lp.riff_duration_s(),
            lp.bpm
        )
    };
    if !has_any_take {
        tooltip.push_str(" · Empty (skipped)");
    }
    if is_grouped {
        tooltip.push_str(" · Drag out to ungroup");
    } else {
        tooltip.push_str(" · Drag onto another pill to group");
    }
    let group_css_class = if is_grouped {
        Some(format!(
            "rec-slot-grp-{}",
            lp.target_scene.clamp(1, song_catalog::MAX_SCENES)
        ))
    } else {
        None
    };
    RecPillMeta {
        label,
        tooltip,
        is_empty: !has_any_take,
        is_done: has_main,
        group_css_class,
    }
}

fn mutate_rec_slot_group(
    app: &Rc<RefCell<App>>,
    dragged_idx: usize,
    mutate: impl FnOnce(&RecordingSession, i32) -> Result<bool, String>,
) {
    let send_sc = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let Some(session) = a.rec_session.clone() else {
            return;
        };
        let max_sc = a.active_scene_capacity();
        let prev_target = session.loop_at(dragged_idx).map(|l| l.target_scene);
        match mutate(&session, max_sc) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                report_rec_error(&mut a, "failed to save recording loop group", &e);
                let committed = session.loop_at(dragged_idx).map(|l| l.target_scene) != prev_target;
                if !committed {
                    drop(a);
                    rebuild_rec_slot_pills(app);
                    return;
                }
            }
        }
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        if a.rec_slot_idx == dragged_idx
            && a.auto_switch
            && (a.active_preset_set.is_some() || !a.preset_uuid.is_empty())
        {
            if let Some(lp) = session.loop_at(dragged_idx) {
                let target_sc = lp.target_scene;
                a.active_scene = Some(target_sc);
                refresh_scene_btns(&a);
                Some((target_sc, a.resolve_active_scene_target(target_sc)))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some((sc, target_opt)) = send_sc {
        dispatch_scene_midi(sc, target_opt);
    }
    rebuild_rec_slot_pills(app);
}

fn group_rec_slots(app: &Rc<RefCell<App>>, dragged_idx: usize, target_idx: usize) {
    mutate_rec_slot_group(app, dragged_idx, |session, _max_sc| {
        session.group_loops(dragged_idx, target_idx)
    });
}

fn ungroup_rec_slot(app: &Rc<RefCell<App>>, dragged_idx: usize) {
    mutate_rec_slot_group(app, dragged_idx, |session, max_sc| {
        session.ungroup_loop(dragged_idx, max_sc)
    });
}

fn rebuild_rec_slot_pills(app: &Rc<RefCell<App>>) {
    let (box_opt, drop_zone_opt, session_opt, loops, cur_idx, is_live, can_add) = {
        let a = app.borrow();
        let loops = a
            .rec_session
            .as_ref()
            .map(|s| s.loops())
            .unwrap_or_default();
        let can_add = a.rec_session.is_some()
            && loops.len() < (song_catalog::MAX_SCENES as usize)
            && a.song.is_some();
        (
            a.rec_slot_pills_box.clone(),
            a.rec_slot_drop_zone.clone(),
            a.rec_session.clone(),
            loops,
            a.rec_slot_idx,
            a.rec_engine.is_running(),
            can_add,
        )
    };
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    if let Some(ref dz) = drop_zone_opt {
        dz.remove_css_class("rec-drop-active");
        dz.remove_css_class("rec-drop-hover");
        dz.set_visible(false);
    }
    let badges = rec_store::loop_badges(&loops);
    for (i, lp) in loops.iter().enumerate() {
        let entry_opt = session_opt.as_ref().map(|s| s.loop_takes(&lp.key));
        let has_any_take = entry_opt
            .as_ref()
            .map(|e| !e.takes.is_empty())
            .unwrap_or(false);
        let has_main = entry_opt
            .as_ref()
            .map(|e| e.main_take.is_some())
            .unwrap_or(false);
        let meta = build_rec_pill_meta(&loops, i, has_any_take, has_main, &badges[i]);
        let is_grouped = rec_store::loop_is_grouped(&loops, i);
        let b = Button::with_label(&meta.label);
        b.add_css_class("rec-slot-pill");
        b.set_tooltip_text(Some(&meta.tooltip));
        b.set_focusable(false);
        b.set_focus_on_click(false);
        b.set_sensitive(!is_live);
        if meta.is_empty {
            b.add_css_class("rec-slot-empty");
        }
        if meta.is_done {
            b.add_css_class("rec-slot-done");
        }
        if let Some(ref gcls) = meta.group_css_class {
            b.add_css_class(gcls);
        }
        if i == cur_idx {
            b.add_css_class("rec-slot-on");
        }
        let app_c = app.clone();
        b.connect_clicked(move |_| {
            select_rec_slot(&app_c, i);
        });
        if !is_live {
            let drag_src = DragSource::new();
            drag_src.set_actions(gdk::DragAction::MOVE);
            let drag_idx_i32 = i as i32;
            drag_src.connect_prepare(move |_, _, _| {
                let val = glib::Value::from(&drag_idx_i32);
                Some(gdk::ContentProvider::for_value(&val))
            });
            let dz_begin = drop_zone_opt.clone();
            drag_src.connect_drag_begin(move |_, _| {
                if is_grouped {
                    if let Some(ref dz) = dz_begin {
                        dz.set_visible(true);
                        dz.add_css_class("rec-drop-active");
                    }
                }
            });
            let dz_end = drop_zone_opt.clone();
            drag_src.connect_drag_end(move |_, _, _| {
                if let Some(ref dz) = dz_end {
                    dz.remove_css_class("rec-drop-active");
                    dz.remove_css_class("rec-drop-hover");
                    dz.set_visible(false);
                }
            });
            b.add_controller(drag_src);

            let drop_t = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
            let b_enter = b.clone();
            drop_t.connect_enter(move |_, _, _| {
                b_enter.add_css_class("rec-slot-drop-hover");
                gdk::DragAction::MOVE
            });
            let b_leave = b.clone();
            drop_t.connect_leave(move |_| {
                b_leave.remove_css_class("rec-slot-drop-hover");
            });
            let app_d = app.clone();
            let b_drop = b.clone();
            drop_t.connect_drop(move |_, value, _, _| {
                b_drop.remove_css_class("rec-slot-drop-hover");
                if let Ok(src_idx_i32) = value.get::<i32>() {
                    if src_idx_i32 >= 0 {
                        let src_idx = src_idx_i32 as usize;
                        if src_idx != i {
                            group_rec_slots(&app_d, src_idx, i);
                            return true;
                        }
                    }
                }
                false
            });
            b.add_controller(drop_t);
        }
        bx.append(&b);
    }
    if can_add {
        let add_b = Button::with_label("+");
        add_b.add_css_class("rec-slot-pill");
        add_b.set_focusable(false);
        add_b.set_focus_on_click(false);
        add_b.set_sensitive(!is_live);
        let app_a = app.clone();
        add_b.connect_clicked(move |_| {
            add_rec_slot(&app_a);
        });
        bx.append(&add_b);
    }
    // Trailing empty space inside the pill strip acts as a drag-out-to-ungroup target
    let empty_drop = gtk4::Box::new(Orientation::Horizontal, 0);
    empty_drop.set_hexpand(true);
    empty_drop.add_css_class("rec-slot-drop-zone");
    if !is_live {
        let empty_dt = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let ed_enter = empty_drop.clone();
        empty_dt.connect_enter(move |_, _, _| {
            ed_enter.add_css_class("rec-drop-hover");
            gdk::DragAction::MOVE
        });
        let ed_leave = empty_drop.clone();
        empty_dt.connect_leave(move |_| {
            ed_leave.remove_css_class("rec-drop-hover");
        });
        let app_ug = app.clone();
        let ed_drop = empty_drop.clone();
        empty_dt.connect_drop(move |_, value, _, _| {
            ed_drop.remove_css_class("rec-drop-hover");
            if let Ok(src_idx_i32) = value.get::<i32>() {
                if src_idx_i32 >= 0 {
                    ungroup_rec_slot(&app_ug, src_idx_i32 as usize);
                    return true;
                }
            }
            false
        });
        empty_drop.add_controller(empty_dt);
    }
    bx.append(&empty_drop);
}

fn add_rec_slot(app: &Rc<RefCell<App>>) {
    let (new_idx, preserve_status) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let Some(session) = a.rec_session.clone() else {
            return;
        };
        let prev_loops = session.loops();
        let prev_len = prev_loops.len();
        let start = a.cur_pos.max(0.0);
        let dur = a.song.as_ref().map(|s| s.duration).unwrap_or(start + 20.0);
        match session.add_loop(start, dur, &a.tab_slots) {
            Ok(added) => {
                let idx = session
                    .loops()
                    .iter()
                    .position(|l| l.key == added.key)
                    .unwrap_or(0);
                (idx, false)
            }
            Err(e) => {
                report_rec_error(&mut a, "failed to add recording loop", &e);
                let cur_loops = session.loops();
                if cur_loops.len() > prev_len {
                    let idx = cur_loops
                        .iter()
                        .position(|l| !prev_loops.iter().any(|p| p.key == l.key))
                        .unwrap_or(cur_loops.len() - 1);
                    (idx, true)
                } else {
                    return;
                }
            }
        }
    };
    select_rec_slot_inner(app, new_idx, preserve_status);
}

fn sync_rec_slot_entries(app: &Rc<RefCell<App>>) {
    let (se_opt, ee_opt, sp_opt, rst_opt, ci_opt, lp_opt) = {
        let mut a = app.borrow_mut();
        a.syncing_rec_controls = true;
        (
            a.rec_start_entry.clone(),
            a.rec_end_entry.clone(),
            a.rec_bpm_spin.clone(),
            a.rec_reset_btn.clone(),
            a.rec_countin_chk.clone(),
            a.active_rec_loop(),
        )
    };
    if let Some(lp) = lp_opt {
        if let Some(se) = se_opt {
            se.set_text(&fmt_time_cs(lp.song_start_s.unwrap_or(0.0)));
        }
        if let Some(ee) = ee_opt {
            ee.set_text(&fmt_time_cs(lp.end_s().unwrap_or(lp.duration_s)));
        }
        if let Some(sp) = sp_opt {
            sp.set_value(lp.bpm);
        }
        if let Some(rst) = rst_opt {
            rst.set_label(&format!("Start {:.2}s ↺", lp.recording_start_s));
        }
        if let Some(ci) = ci_opt {
            ci.set_label(Some(&format!("Count-In ({})", lp.count_in_beats)));
        }
    } else {
        if let Some(se) = se_opt {
            se.set_text("");
        }
        if let Some(ee) = ee_opt {
            ee.set_text("");
        }
        if let Some(rst) = rst_opt {
            rst.set_label("Start 0.00s ↺");
        }
        if let Some(ci) = ci_opt {
            ci.set_label(Some("Count-In (4)"));
        }
    }
    app.borrow_mut().syncing_rec_controls = false;
}

fn refresh_rec_tabs(app: &Rc<RefCell<App>>) {
    let (has_tab, has_window, show_strip, part_name, part_opt, sliced_slots, parts_open, parts_list_opt, parts_box_opt, toggle_btn_opt, strip_box_opt, part_btn_opt, rtc_opt, cur_pi, all_parts) = {
        let a = app.borrow();
        let lp_opt = a.active_rec_loop();
        let has_tab = a.tab_score.is_some();
        let win_opt = lp_opt.and_then(|s| s.song_start_s.map(|ss| (ss, ss + s.duration_s)));
        let has_window = win_opt.is_some();
        let show_strip = a.rec_open && a.rec_tabs_visible && has_tab && has_window;
        let part_opt = a
            .tab_score
            .as_ref()
            .and_then(|sc| sc.parts.get(a.tab_part_idx).cloned());
        let part_name = part_opt
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Part".to_string());
        let sliced_slots = match (has_tab, win_opt) {
            (true, Some((ss, se))) => rec_audio::slice_slots_for_window(&a.tab_slots, ss, se),
            _ => Vec::new(),
        };
        let all_parts: Vec<(usize, String)> = a
            .tab_score
            .as_ref()
            .map(|sc| sc.parts.iter().map(|p| (p.index, p.name.clone())).collect())
            .unwrap_or_default();
        (
            has_tab,
            has_window,
            show_strip,
            part_name,
            part_opt,
            sliced_slots,
            a.rec_tab_parts_open,
            a.rec_tab_parts_list.clone(),
            a.rec_tab_parts_box.clone(),
            a.rec_tabs_toggle_btn.clone(),
            a.rec_tabs_box.clone(),
            a.rec_tab_part_btn.clone(),
            a.rec_tab_canvas.clone(),
            a.tab_part_idx,
            all_parts,
        )
    };
    if let Some(tb) = toggle_btn_opt {
        tb.set_visible(has_tab && has_window);
        if show_strip {
            tb.add_css_class("tab-on");
            tb.set_label("Tabs ▾");
        } else {
            tb.remove_css_class("tab-on");
            tb.set_label("Tabs ▸");
        }
    }
    if let Some(sb) = strip_box_opt {
        sb.set_visible(show_strip);
    }
    if let Some(pb) = part_btn_opt {
        pb.set_label(&format!("{} ▾", part_name));
    }
    if let Some(rtc) = rtc_opt {
        if show_strip {
            rtc.set_data(part_opt, sliced_slots, true);
        } else {
            rtc.set_data(None, Vec::new(), true);
        }
    }
    if let Some(pbox) = parts_box_opt {
        pbox.set_visible(show_strip && parts_open);
    }
    if parts_open {
        if let Some(plist) = parts_list_opt {
            clear_box(&plist);
            for (idx, pname) in all_parts {
                let ib = Button::with_label(&pname);
                ib.add_css_class("tab-part-item");
                ib.set_focusable(false);
                ib.set_focus_on_click(false);
                if idx == cur_pi {
                    ib.add_css_class("tab-part-active");
                }
                let app_p = app.clone();
                ib.connect_clicked(move |_| {
                    {
                        let mut a = app_p.borrow_mut();
                        a.rec_tab_parts_open = false;
                        select_active_tabs_part(&mut a, idx);
                    }
                    refresh_rec_tabs(&app_p);
                });
                plist.append(&ib);
            }
        }
    }
}

fn rebuild_rec_layout_from_raw(
    app: &Rc<RefCell<App>>,
    raw_backing: Arc<Vec<f32>>,
    peaks_override: Option<WaveformPeaks>,
) {
    let (lp, wf_opt, show_rf, show_ci, is_live, sound) = {
        let a = app.borrow();
        let Some(lp) = a.active_rec_loop() else {
            return;
        };
        (
            lp,
            a.rec_waveform.clone(),
            a.rec_live.riff_click_enabled.load(Ordering::Relaxed),
            a.rec_live.count_in_enabled.load(Ordering::Relaxed),
            a.rec_engine.is_running(),
            a.metronome_sound,
        )
    };
    let raw_frames = raw_backing.len() / 2;
    let layout = Arc::new(rec_audio::prepare_slot_timing(
        raw_frames,
        lp.recording_start_s,
        lp.bpm,
        lp.count_in_beats,
        sound,
    ));
    let padded = Arc::new(rec_audio::pad_backing_with_prefix(
        &raw_backing,
        layout.prefix_frames,
        layout.total_frames,
    ));
    let peaks = peaks_override.unwrap_or_else(|| rec_audio::compute_waveform_bins(&padded, 3600));
    {
        let mut a = app.borrow_mut();
        a.rec_live.set_backing(padded);
        a.rec_play_total_s = layout.total_s;
        a.rec_layout = Some(layout.clone());
        if let Some(ref rst) = a.rec_reset_btn {
            rst.set_label(&format!("Start {:.2}s ↺", lp.recording_start_s));
        }
        refresh_rec_controls(&a);
    }
    if let Some(wf) = wf_opt {
        wf.set_flags(show_rf, show_ci, is_live);
        wf.set_waveform(
            peaks,
            layout.total_s,
            layout.entry_s,
            layout.prefix_s,
            layout.countin_times.clone(),
            layout.riff_beat_times.clone(),
        );
    }
}

fn request_rec_mix_decode(app: &Rc<RefCell<App>>, mix_mode: &str, keep_status: bool) {
    let (decode_gen, slot, song_opt, cached_opt, emit_opt) = {
        let mut a = app.borrow_mut();
        let Some(slot) = a.active_rec_loop() else {
            return;
        };
        a.rec_decode_gen = a.rec_decode_gen.wrapping_add(1);
        let decode_gen = a.rec_decode_gen;
        let cache_key = (slot.key.clone(), mix_mode.to_string());
        let cached = a.rec_raw_backing_cache.get(&cache_key).cloned();
        (decode_gen, slot, a.song.clone(), cached, a.rec_emit.clone())
    };

    if let Some((raw, _peaks)) = cached_opt {
        rebuild_rec_layout_from_raw(app, raw, None);
        return;
    }

    let flac_path_opt = song_opt
        .as_ref()
        .and_then(|s| s.tracks.get(mix_mode).or_else(|| s.tracks.get("full")))
        .map(PathBuf::from);
    let mode_s = mix_mode.to_string();
    let Some(emit) = emit_opt else {
        return;
    };

    if !keep_status {
        let mut a = app.borrow_mut();
        set_rec_status(&mut a, format!("Loading {} mix…", song_catalog::track_title(mix_mode)));
    }

    std::thread::spawn(move || {
        let res: Result<Vec<f32>, String> = match (slot.song_start_s, flac_path_opt) {
            (Some(ss), Some(fp)) if fp.is_file() => {
                rec_audio::load_flac_window_stereo_f32(&fp, ss, slot.duration_s)
            }
            _ => match slot.backing_wav {
                Some(ref wp) if wp.is_file() => rec_audio::load_wav_stereo_f32(wp),
                _ => Err("No FLAC Audio Mix or backing WAV available for this recording loop.".to_string()),
            },
        };
        match res {
            Ok(raw) => {
                let peaks = rec_audio::compute_waveform_bins(&raw, 3600);
                emit(RecEngineEvent::MixDecoded {
                    slot_key: slot.key,
                    mix_mode: mode_s,
                    decode_gen,
                    backing: Arc::new(raw),
                    peaks,
                });
            }
            Err(e) => {
                emit(RecEngineEvent::MixDecodeError {
                    slot_key: slot.key,
                    mix_mode: mode_s,
                    decode_gen,
                    error: e,
                });
            }
        }
    });
}

fn load_rec_slots_for_song(app: &Rc<RefCell<App>>, explicit_dir: Option<PathBuf>) {
    let (has_loops, mix_mode) = {
        let mut a = app.borrow_mut();
        if explicit_dir.is_some() {
            a.rec_explicit_dir = explicit_dir.clone();
        }
        let Some(song) = a.song.clone() else {
            return;
        };
        if a.tab_score.is_none() {
            load_song_tabs_state(&mut a, false);
        }
        let ti = a.timeline_inst.clone();
        let max_sc = rec_seed_max_scenes(
            a.active_preset_set.is_some(),
            &a.preset_uuid,
            a.active_scene_capacity(),
        );
        let seed = build_rec_seed_input(
            &song,
            a.active_preset_set.as_ref(),
            &ti,
            &a.tab_slots,
            a.loop_range,
            max_sc,
            a.rec_explicit_dir.clone(),
        );
        a.rec_slot_idx = 0;
        a.rec_layout = None;
        a.rec_raw_backing_cache.clear();
        a.rec_decode_gen = a.rec_decode_gen.wrapping_add(1);
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        match RecordingSession::open(seed) {
            Ok(session) => {
                let has_loops = !session.loops().is_empty();
                a.rec_session = Some(session);
                if !has_loops {
                    set_rec_status(&mut a, "Ready");
                }
                refresh_rec_controls(&a);
                (has_loops, a.cur_mode.clone())
            }
            Err(e) => {
                a.rec_session = None;
                if let Some(ref wf) = a.rec_waveform {
                    wf.set_playhead(None, WaveformPlayMode::Idle);
                    wf.set_waveform(
                        WaveformPeaks {
                            peaks: Vec::new(),
                            rms: Vec::new(),
                        },
                        1.0,
                        0.0,
                        0.0,
                        Vec::new(),
                        Vec::new(),
                    );
                }
                report_rec_error(&mut a, "failed to open recording session", &e);
                refresh_rec_controls(&a);
                (false, a.cur_mode.clone())
            }
        }
    };
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
    if has_loops {
        request_rec_mix_decode(app, &mix_mode, false);
    }
}

fn select_rec_slot(app: &Rc<RefCell<App>>, idx: usize) {
    select_rec_slot_inner(app, idx, false);
}

fn select_rec_slot_inner(app: &Rc<RefCell<App>>, idx: usize, preserve_status: bool) {
    let (send_sc, mix_mode) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let Some(lp) = a.rec_session.as_ref().and_then(|s| s.loop_at(idx)) else {
            return;
        };
        a.rec_preview.stop();
        a.rec_slot_idx = idx;
        a.rec_layout = None;
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        let sc_num = lp.target_scene;
        let send_sc = if a.auto_switch && (a.active_preset_set.is_some() || !a.preset_uuid.is_empty()) {
            a.active_scene = Some(sc_num);
            refresh_scene_btns(&a);
            Some((sc_num, a.resolve_active_scene_target(sc_num)))
        } else {
            None
        };
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        if let Some(ref wf) = a.rec_waveform {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        (send_sc, a.cur_mode.clone())
    };
    if let Some((sc, target_opt)) = send_sc {
        dispatch_scene_midi(sc, target_opt);
    }
    rebuild_rec_slot_pills(app);
    sync_rec_slot_entries(app);
    refresh_rec_tabs(app);
    rebuild_rec_takes(app);
    request_rec_mix_decode(app, &mix_mode, preserve_status);
}

fn apply_rec_slot_window(app: &Rc<RefCell<App>>, new_start: f64, new_end: f64) {
    let (changed, keep_status, mix_mode) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        let max_dur = a.song.as_ref().map(|s| s.duration).unwrap_or(0.0);
        let idx = a.rec_slot_idx;
        let Some(session) = a.rec_session.clone() else {
            return;
        };
        let Some(lp) = session.loop_at(idx) else {
            return;
        };
        let prev_start = lp.song_start_s;
        let prev_dur = lp.duration_s;
        match session.update_window(&lp.key, new_start, new_end, max_dur) {
            Ok(true) => {
                a.rec_raw_backing_cache.retain(|(k, _), _| k != &lp.key);
                if let Some(ref tl) = a.timeline {
                    tl.queue_draw();
                }
                (true, false, a.cur_mode.clone())
            }
            Ok(false) => (false, false, a.cur_mode.clone()),
            Err(e) => {
                report_rec_error(&mut a, "failed to save recording loop window", &e);
                let committed = session
                    .loop_at(idx)
                    .map(|after| after.song_start_s != prev_start || after.duration_s != prev_dur)
                    .unwrap_or(false);
                if committed {
                    a.rec_raw_backing_cache.retain(|(k, _), _| k != &lp.key);
                    if let Some(ref tl) = a.timeline {
                        tl.queue_draw();
                    }
                }
                (committed, true, a.cur_mode.clone())
            }
        }
    };
    sync_rec_slot_entries(app);
    if changed {
        refresh_rec_tabs(app);
        request_rec_mix_decode(app, &mix_mode, keep_status);
    }
}

fn rebuild_rec_takes(app: &Rc<RefCell<App>>) {
    let (box_opt, session_opt, slot_key, is_live, prev_id) = {
        let a = app.borrow();
        let sk = a.active_rec_loop().map(|l| l.key).unwrap_or_default();
        (
            a.rec_takes_box.clone(),
            a.rec_session.clone(),
            sk,
            a.rec_engine.is_running(),
            a.rec_preview.playing_id(),
        )
    };
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    let Some(session) = session_opt else {
        return;
    };
    let entry = session.loop_takes(&slot_key);
    if entry.takes.is_empty() {
        let empty = Label::builder()
            .label("No completed takes yet — hit Record Loop to capture dry DI takes.")
            .xalign(0.0)
            .build();
        empty.add_css_class("edit-empty");
        bx.append(&empty);
        return;
    }

    for take in entry.takes.iter().rev() {
        let is_main = entry.main_take.as_deref() == Some(take.id.as_str());
        let is_playing = prev_id.as_deref() == Some(take.id.as_str());

        let row = gtk4::Box::new(Orientation::Horizontal, 8);
        row.add_css_class("rec-take-row");
        if is_main {
            row.add_css_class("take-main");
        }

        let info = gtk4::Box::new(Orientation::Vertical, 1);
        info.set_hexpand(true);
        let top = gtk4::Box::new(Orientation::Horizontal, 6);
        let title = Label::builder().label(&take.id.replace('_', " ").to_uppercase()).xalign(0.0).build();
        title.add_css_class("rec-take-title");
        top.append(&title);
        if is_main {
            let mb = Label::new(Some("★ MAIN TAKE"));
            mb.add_css_class("rec-main-badge");
            top.append(&mb);
        }
        if take.clips > 0 {
            let cb = Label::new(Some(&format!("{} CLIP", take.clips)));
            cb.add_css_class("rec-clip-badge");
            top.append(&cb);
        }
        info.append(&top);

        let meta = Label::builder()
            .label(&format!(
                "{:.1}s  ·  peak {:.1} dBFS  ·  rms {:.1} dBFS  ·  {}",
                take.duration, take.peak_dbfs, take.act_rms_dbfs, take.created_at
            ))
            .xalign(0.0)
            .build();
        meta.add_css_class("rec-take-meta");
        info.append(&meta);
        row.append(&info);

        let play_b = Button::with_label(if is_playing { "■" } else { "▶" });
        play_b.add_css_class("rec-take-btn");
        if is_playing {
            play_b.add_css_class("take-playing");
        }
        play_b.set_focusable(false);
        play_b.set_focus_on_click(false);
        play_b.set_sensitive(!is_live);
        let app_pl = app.clone();
        let take_pl = take.clone();
        play_b.connect_clicked(move |_| {
            toggle_play_take(&app_pl, &take_pl);
        });
        row.append(&play_b);

        if !is_main {
            let use_b = Button::with_label("Use");
            use_b.add_css_class("rec-take-btn");
            use_b.set_focusable(false);
            use_b.set_focus_on_click(false);
            use_b.set_sensitive(!is_live);
            let app_u = app.clone();
            let sk_u = slot_key.clone();
            let tid_u = take.id.clone();
            use_b.connect_clicked(move |_| {
                let s_opt = app_u.borrow().rec_session.clone();
                if let Some(s) = s_opt {
                    if let Err(e) = s.set_main_take(&sk_u, &tid_u) {
                        report_rec_error(&mut app_u.borrow_mut(), "failed to set main take", &e);
                    }
                }
                rebuild_rec_slot_pills(&app_u);
                rebuild_rec_takes(&app_u);
            });
            row.append(&use_b);
        }

        let del_b = Button::with_label("✕");
        del_b.add_css_class("rec-take-btn");
        del_b.add_css_class("rec-take-del");
        del_b.set_focusable(false);
        del_b.set_focus_on_click(false);
        del_b.set_sensitive(!is_live);
        let app_d = app.clone();
        let sk_d = slot_key.clone();
        let tid_d = take.id.clone();
        del_b.connect_clicked(move |_| {
            let (s_opt, stop_prev) = {
                let a = app_d.borrow();
                (a.rec_session.clone(), a.rec_preview.playing_id().as_deref() == Some(tid_d.as_str()))
            };
            if stop_prev {
                app_d.borrow().rec_preview.stop();
            }
            if let Some(s) = s_opt {
                if let Err(e) = s.delete_take(&sk_d, &tid_d) {
                    report_rec_error(&mut app_d.borrow_mut(), "failed to delete take", &e);
                }
            }
            rebuild_rec_slot_pills(&app_d);
            rebuild_rec_takes(&app_d);
        });
        row.append(&del_b);

        bx.append(&row);
    }
}

fn toggle_play_take(app: &Rc<RefCell<App>>, take: &rec_store::TakeRecord) {
    let (already, live, mix_backing, layout_opt, preview, emit_opt) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        a.player.pause();
        a.cur_playing = false;
        a.anim_active = false;
        let already = a.rec_preview.playing_id().as_deref() == Some(take.id.as_str());
        (
            already,
            a.rec_live.clone(),
            a.rec_mix_backing_preview,
            a.rec_layout.clone(),
            a.rec_preview.clone(),
            a.rec_emit.clone(),
        )
    };
    if already {
        preview.stop();
        {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            a.rec_anim_active = false;
            if let Some(ref wf) = a.rec_waveform {
                wf.set_playhead(None, WaveformPlayMode::Idle);
            }
        }
        rebuild_rec_takes(app);
        return;
    }
    let mono = match rec_audio::load_mono_f32(std::path::Path::new(&take.f32_path)) {
        Ok(m) => Arc::new(m),
        Err(e) => {
            set_rec_status(&mut app.borrow_mut(), format!("Preview error: {}", e));
            return;
        }
    };
    let Some(emit) = emit_opt else {
        return;
    };
    // Align take preview using this take's own saved backing_offset_s + current prefix_s
    let prefix_s = layout_opt.as_ref().map(|l| l.prefix_s).unwrap_or(0.0);
    let total_s = layout_opt.as_ref().map(|l| l.total_s).unwrap_or(take.duration);
    let offset_frame = ((take.backing_offset_s + prefix_s).max(0.0) * rec_audio::SR as f64).round() as usize;

    {
        let mut a = app.borrow_mut();
        a.rec_play_pos_s = Some(offset_frame as f64 / rec_audio::SR as f64);
        a.rec_play_pos_mono = Some(Instant::now());
        a.rec_play_total_s = total_s;
        a.rec_play_mode = WaveformPlayMode::Preview;
        set_rec_status(&mut a, format!("Playing {}…", take.id));
    }
    preview.play_take_live(
        take.id.clone(),
        mono,
        offset_frame,
        mix_backing,
        live,
        total_s,
        move |ev| emit(ev),
    );
    sync_play_metronome(&app.borrow());
    rebuild_rec_takes(app);
    ensure_rec_anim(app);
}

fn toggle_rec_backing(app: &Rc<RefCell<App>>) {
    let (already, layout_opt, live, preview, emit_opt) = {
        let mut a = app.borrow_mut();
        if a.rec_engine.is_running() {
            return;
        }
        a.player.pause();
        a.cur_playing = false;
        a.anim_active = false;
        let already = a.rec_preview.playing_id().as_deref() == Some("__backing__");
        (already, a.rec_layout.clone(), a.rec_live.clone(), a.rec_preview.clone(), a.rec_emit.clone())
    };
    if already {
        preview.stop();
        let mut a = app.borrow_mut();
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        a.rec_anim_active = false;
        if let Some(ref wf) = a.rec_waveform {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        refresh_rec_controls(&a);
        return;
    }
    let (Some(layout), Some(emit)) = (layout_opt, emit_opt) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        a.rec_play_pos_s = Some(0.0);
        a.rec_play_pos_mono = Some(Instant::now());
        a.rec_play_total_s = layout.total_s;
        a.rec_play_mode = WaveformPlayMode::Preview;
        set_rec_status(&mut a, "Previewing backing…");
    }
    preview.play_backing_live("__backing__".to_string(), layout, live, move |ev| emit(ev));
    {
        let a = app.borrow();
        sync_play_metronome(&a);
        refresh_rec_controls(&a);
    }
    ensure_rec_anim(app);
}

fn toggle_rec_record(app: &Rc<RefCell<App>>) {
    let running = app.borrow().rec_engine.is_running();
    if running {
        app.borrow().rec_engine.stop();
        set_rec_status(&mut app.borrow_mut(), "Stopping… (discarding partial loop)");
        return;
    }
    let (idx, layout_opt, live, session_opt, port, emit_opt, preview) = {
        let mut a = app.borrow_mut();
        a.player.pause();
        a.cur_playing = false;
        a.anim_active = false;
        (
            a.rec_slot_idx,
            a.rec_layout.clone(),
            a.rec_live.clone(),
            a.rec_session.clone(),
            a.rec_input_port.clone(),
            a.rec_emit.clone(),
            a.rec_preview.clone(),
        )
    };
    preview.stop();
    let (Some(layout), Some(session), Some(emit)) = (layout_opt, session_opt, emit_opt) else {
        return;
    };
    if let Err(e) = session.ensure_persisted() {
        report_rec_error(
            &mut app.borrow_mut(),
            "failed to persist recording session before recording",
            &e,
        );
        return;
    }
    let Some(recording_loop) = session.loop_at(idx) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        set_rec_status(&mut a, "Connecting PipeWire DI input…");
        a.rec_play_pos_s = Some(0.0);
        a.rec_play_pos_mono = Some(Instant::now());
        a.rec_play_total_s = layout.total_s;
        a.rec_play_mode = WaveformPlayMode::Recording;
        sync_play_metronome(&a);
        refresh_rec_controls(&a);
    }
    let engine = app.borrow().rec_engine.clone();
    engine.start(recording_loop, layout, live, session, port, move |ev| emit(ev));
}

fn ensure_rec_anim(app: &Rc<RefCell<App>>) {
    let widget_opt = {
        let mut a = app.borrow_mut();
        if a.rec_anim_active {
            return;
        }
        a.rec_anim_active = true;
        a.rec_waveform.as_ref().map(|w| w.widget())
    };
    if let Some(widget) = widget_opt {
        let app_c = app.clone();
        widget.add_tick_callback(move |_w, _fc| {
            let mut a = app_c.borrow_mut();
            let active = a.rec_open
                && (a.rec_engine.is_running() || a.rec_preview.playing_id().is_some())
                && a.win.is_visible();
            if !active {
                a.rec_anim_active = false;
                return ControlFlow::Break;
            }
            if let (Some(base), Some(mono)) = (a.rec_play_pos_s, a.rec_play_pos_mono) {
                let mut pos = base + mono.elapsed().as_secs_f64().clamp(0.0, 0.25);
                if a.rec_play_total_s > 0.0 {
                    pos = pos.clamp(0.0, a.rec_play_total_s);
                }
                let mode = a.rec_play_mode;
                if let Some(ref wf) = a.rec_waveform {
                    wf.set_playhead(Some(pos), mode);
                }
                // Drive compact Recording Tabs playhead if loop has a song_start_s
                if let (Some(lp), Some(layout), Some(rtc)) = (
                    a.active_rec_loop(),
                    a.rec_layout.as_ref(),
                    a.rec_tab_canvas.as_ref(),
                ) {
                    if let Some(ss) = lp.song_start_s {
                        let song_pos = ss + (pos - layout.prefix_s).max(0.0);
                        rtc.set_state(song_pos);
                    }
                }
            }
            ControlFlow::Continue
        });
    }
}

fn handle_rec_event(app: &Rc<RefCell<App>>, ev: RecEngineEvent) {
    match ev {
        RecEngineEvent::RecordingStarted { slot_key: _, total_s, entry_s: _ } => {
            {
                let mut a = app.borrow_mut();
                a.rec_failed_saves = 0;
                a.rec_last_save_error = None;
                a.rec_play_pos_s = Some(0.0);
                a.rec_play_pos_mono = Some(Instant::now());
                a.rec_play_total_s = total_s;
                a.rec_play_mode = WaveformPlayMode::Recording;
                set_rec_status(&mut a, "Recording loop 1 — Count-In…");
                refresh_rec_controls(&a);
            }
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
            ensure_rec_anim(app);
        }
        RecEngineEvent::RecordingProgress {
            loop_num,
            pos_s,
            total_s,
            entry_s,
            peak_dbfs,
            rms_dbfs: _,
        } => {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = Some(pos_s);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Recording;
            a.rec_di_peak_dbfs = peak_dbfs;
            update_rec_meter(&a, peak_dbfs);
            let mut msg = if pos_s < entry_s {
                format!("Loop {} · Count-In {:.1}s · DI {:.1} dBFS", loop_num, (entry_s - pos_s).max(0.0), peak_dbfs)
            } else {
                format!("Loop {} · REC {:.1}/{:.1}s · DI {:.1} dBFS", loop_num, pos_s - entry_s, (total_s - entry_s).max(0.0), peak_dbfs)
            };
            msg.push_str(&crate::rec_engine::format_failed_saves_suffix(
                a.rec_failed_saves,
                a.rec_last_save_error.as_deref(),
            ));
            set_rec_status(&mut a, msg);
        }
        RecEngineEvent::TakeSaved { slot_key: _, take, count_in_session } => {
            set_rec_status(
                &mut app.borrow_mut(),
                format!("Saved {} (#{} this session) — peak {:.1} dBFS", take.id, count_in_session, take.peak_dbfs),
            );
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecEngineEvent::TakeSaveFailed { slot_key: _, error, failed_in_session } => {
            let mut a = app.borrow_mut();
            a.rec_failed_saves = failed_in_session;
            a.rec_last_save_error = Some(error.clone());
            set_rec_status(
                &mut a,
                format!("Take save failed (#{} this session): {}", failed_in_session, error),
            );
        }
        RecEngineEvent::RecordingStopped { slot_key: _, saved, failed, error } => {
            {
                let mut a = app.borrow_mut();
                let last_save_err = a.rec_last_save_error.take();
                a.rec_failed_saves = 0;
                a.rec_play_pos_s = None;
                a.rec_play_mode = WaveformPlayMode::Idle;
                a.rec_anim_active = false;
                update_rec_meter(&a, -99.0);
                if let Some(ref wf) = a.rec_waveform {
                    wf.set_playhead(None, WaveformPlayMode::Idle);
                }
                let mut stop_msg = crate::rec_engine::format_recording_stopped_status(
                    saved,
                    failed,
                    error.as_deref(),
                );
                if failed > 0 {
                    if let Some(ref save_err) = last_save_err {
                        if !save_err.is_empty() {
                            stop_msg = stop_msg.trim_end_matches('.').to_string();
                            stop_msg.push_str(&format!(": {}", save_err));
                        }
                    }
                }
                set_rec_status(&mut a, stop_msg);
                sync_play_metronome(&a);
                refresh_rec_controls(&a);
            }
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecEngineEvent::PreviewProgress { item_id: _, pos_s, total_s } => {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = Some(pos_s);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Preview;
        }
        RecEngineEvent::PreviewDone { item_id: _ } => {
            {
                let mut a = app.borrow_mut();
                if a.rec_preview.playing_id().is_none() {
                    a.rec_play_pos_s = None;
                    a.rec_play_mode = WaveformPlayMode::Idle;
                    a.rec_anim_active = false;
                    if let Some(ref wf) = a.rec_waveform {
                        wf.set_playhead(None, WaveformPlayMode::Idle);
                    }
                    if !a.rec_engine.is_running() {
                        set_rec_status(&mut a, "Ready");
                    }
                }
                sync_play_metronome(&a);
                refresh_rec_controls(&a);
            }
            rebuild_rec_takes(app);
        }
        RecEngineEvent::MixDecoded { slot_key, mix_mode, decode_gen, backing, peaks } => {
            let should_apply = {
                let mut a = app.borrow_mut();
                a.rec_raw_backing_cache.insert((slot_key.clone(), mix_mode.clone()), (backing.clone(), peaks.clone()));
                let cur_slot = a
                    .active_rec_loop()
                    .map(|l| l.key == slot_key)
                    .unwrap_or(false);
                if cur_slot && decode_gen == a.rec_decode_gen {
                    if !a.rec_status_text.starts_with("Error:") {
                        set_rec_status(
                            &mut a,
                            format!("Ready · {} mix", song_catalog::track_title(&mix_mode)),
                        );
                    }
                    true
                } else {
                    false
                }
            };
            if should_apply {
                rebuild_rec_layout_from_raw(app, backing, None);
            }
        }
        RecEngineEvent::MixDecodeError { slot_key, mix_mode, decode_gen, error } => {
            let mut a = app.borrow_mut();
            let cur_slot = a
                .active_rec_loop()
                .map(|l| l.key == slot_key)
                .unwrap_or(false);
            if cur_slot && decode_gen == a.rec_decode_gen {
                set_rec_status(&mut a, format!("{} mix error: {}", song_catalog::track_title(&mix_mode), error));
                refresh_rec_controls(&a);
            }
        }
    }
}

fn set_rec_open(app: &Rc<RefCell<App>>, open: bool) {
    if !open && app.borrow().rec_engine.is_running() {
        return;
    }
    if open {
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        close_other_toolbar_dropdowns(app, None);
        if app.borrow().tabs_open {
            set_tabs_open(app, false);
        }
        {
            let mut a = app.borrow_mut();
            cancel_loop_count_in(&mut a);
            a.last_loop_check_pos = None;
            a.player.pause();
            a.cur_playing = false;
            a.anim_active = false;
            sync_play_metronome(&a);
            a.rec_open = true;
            if let Some(ref d) = a.rec_drawer {
                d.set_visible(true);
            }
            refresh_rec_btn(&a);
        }
        load_rec_slots_for_song(app, None);
        let send_sc = {
            let mut a = app.borrow_mut();
            if let Some(ref tl) = a.timeline {
                tl.queue_draw();
            }
            if a.auto_switch && (a.active_preset_set.is_some() || !a.preset_uuid.is_empty()) {
                if let Some(sc) = a.active_rec_loop().map(|l| l.target_scene) {
                    a.active_scene = Some(sc);
                    refresh_scene_btns(&a);
                    Some((sc, a.resolve_active_scene_target(sc)))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((sc, target_opt)) = send_sc {
            dispatch_scene_midi(sc, target_opt);
        }
        update_window_geometry(app);
    } else {
        stop_nudge_repeat(app);
        let mut a = app.borrow_mut();
        a.rec_preview.stop();
        a.rec_open = false;
        a.rec_anim_active = false;
        a.rec_tab_parts_open = false;
        a.rec_explicit_dir = None;
        a.rec_play_pos_s = None;
        a.rec_play_mode = WaveformPlayMode::Idle;
        if let Some(ref d) = a.rec_drawer {
            d.set_visible(false);
        }
        if let Some(ref pb) = a.rec_tab_parts_box {
            pb.set_visible(false);
        }
        if let Some(ref tl) = a.timeline {
            tl.queue_draw();
        }
        refresh_rec_btn(&a);
        drop(a);
        update_window_geometry(app);
    }
}

fn apply_record_launch_request(app: &Rc<RefCell<App>>, req: RecordLaunchRequest) {
    if app.borrow().rec_engine.is_running() {
        return;
    }
    let switch_info = {
        let a = app.borrow();
        if let Some(ref slug) = req.slug {
            let same = a.song.as_ref().map(|s| s.slug == *slug).unwrap_or(false);
            if !same {
                let ti = a.timeline_inst.clone();
                a.catalog.load_song_by_slug(slug, &BiasLibrary::global().list_presets(), &ti)
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(song) = switch_info {
        render_song_info(app, song, true, false, false);
    }
    // Default Audio Mix to no_<instrument> when launched via --record
    let preferred_mode = {
        let mut a = app.borrow_mut();
        if let Some(ref s) = a.song {
            let no_inst = format!("no_{}", a.timeline_inst);
            if s.tracks.contains_key(&no_inst) {
                a.cur_mode = no_inst.clone();
                a.player.set_mode(&no_inst);
                refresh_player_widgets(&a);
                Some(no_inst)
            } else {
                None
            }
        } else {
            None
        }
    };
    let _ = preferred_mode;
    app.borrow_mut().rec_explicit_dir = req.explicit_dir.clone();
    set_rec_open(app, true);
    app.borrow().win.present();
}

fn start_ctl_ipc_listener(on_req: impl Fn(RecordLaunchRequest) + Send + 'static) {
    let sock_path = ctl_sock_path();
    let _ = fs::remove_file(&sock_path);
    let Ok(listener) = UnixListener::bind(&sock_path) else {
        return;
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if v.get("cmd").and_then(|c| c.as_str()) == Some("record") {
                        let slug = v
                            .get("slug")
                            .and_then(|s| s.as_str())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string());
                        let explicit_dir = v
                            .get("dir")
                            .and_then(|s| s.as_str())
                            .filter(|s| !s.is_empty())
                            .map(PathBuf::from);
                        on_req(RecordLaunchRequest { slug, explicit_dir });
                    }
                }
            }
        }
    });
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
    seg.set_halign(Align::Center);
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
            let rec_op = {
                let mut a = app_m.borrow_mut();
                if mk_m != "full" {
                    a.mix_inst = mk_m.strip_prefix("no_").unwrap_or(&mk_m).to_string();
                }
                a.player.set_mode(&mk_m);
                a.cur_mode = mk_m.clone();
                refresh_player_widgets(&a);
                a.rec_open
            };
            if rec_op {
                request_rec_mix_decode(&app_m, &mk_m, false);
            }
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
        {
            let mut a = app_de.borrow_mut();
            cancel_loop_count_in(&mut a);
            a.last_loop_check_pos = None;
            if !a.rec_engine.is_running() {
                a.rec_preview.stop();
            }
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

    // Row 3: Timestamps + centered Loop Count-In badge (zero layout shift)
    let meta = CenterBox::new();
    let time_cur = Label::builder().label("0:00").xalign(0.0).build();
    time_cur.add_css_class("tcode");
    let count_in_lbl = Label::builder().label("").xalign(0.5).build();
    count_in_lbl.add_css_class("count-in-badge");
    count_in_lbl.set_valign(Align::Center);
    count_in_lbl.set_visible(false);
    let time_tot = Label::builder().label(&fmt_time(song.duration)).xalign(1.0).build();
    time_tot.add_css_class("tcode");
    meta.set_start_widget(Some(&time_cur));
    meta.set_center_widget(Some(&count_in_lbl));
    meta.set_end_widget(Some(&time_tot));
    panel.append(&meta);

    // Row 4: Controls ([Sound] [Auto] [BIAS] [1 2 3 4] [Metro] | [|◀] [◀◀] [▶] [▶▶] [▶|] | [Edit] [Loop] [Tabs] [Rec])
    let controls = CenterBox::new();
    let left_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);

    // Compact toolbar speaker icon (tooltip-free): hover previews Playback slider,
    // scroll wheel adjusts Playback volume by ±5% and shows slider, click pins open/closed.
    let vol_btn = Button::new();
    vol_btn.add_css_class("vol-btn");
    vol_btn.set_valign(Align::Center);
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
        icons::draw_vol_icon(
            cr,
            w as f64,
            h as f64,
            a.player.volume(),
            a.player.muted(),
            a.sound_hover.pinned,
        );
    });
    vol_btn.set_child(Some(&vol_icon));
    let app_vc = app.clone();
    vol_btn.connect_clicked(move |_| toggle_sound_pin(&app_vc));
    let vol_hover = EventControllerMotion::new();
    let app_vhe = app.clone();
    vol_hover.connect_enter(move |_c, _x, _y| show_sound_hover(&app_vhe));
    let app_vhl = app.clone();
    vol_hover.connect_leave(move |_c| {
        if app_vhl.borrow_mut().sound_hover.on_hover_leave_btn() {
            schedule_sound_hover_close(&app_vhl);
        }
    });
    vol_btn.add_controller(vol_hover);
    let vol_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_vs = app.clone();
    vol_sc.connect_scroll(move |_c, _dx, dy| {
        show_sound_hover(&app_vs);
        adjust_volume(&app_vs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    vol_btn.add_controller(vol_sc);
    left_ctrls.append(&vol_btn);

    // Floating Playback Sound dropdown (0-100%)
    let sound_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    sound_drawer.add_css_class("sound-drawer");
    sound_drawer.set_visible(false);
    let sd_hover = EventControllerMotion::new();
    let app_sdhe = app.clone();
    sd_hover.connect_enter(move |_c, _x, _y| {
        let mut a = app_sdhe.borrow_mut();
        cancel_hover_timer(&mut a.sound_hover_timer);
        a.sound_hover.on_hover_enter_drawer();
    });
    let app_sdhl = app.clone();
    sd_hover.connect_leave(move |_c| {
        if app_sdhl.borrow_mut().sound_hover.on_hover_leave_drawer() {
            schedule_sound_hover_close(&app_sdhl);
        }
    });
    sound_drawer.add_controller(sd_hover);
    let sd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_sds = app.clone();
    sd_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_volume(&app_sds, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    sound_drawer.add_controller(sd_sc);

    // Playback row
    let vol_box = gtk4::Box::new(Orientation::Horizontal, 6);
    vol_box.add_css_class("sound-row");
    if player.muted() || player.volume() <= 0.5 {
        vol_box.add_css_class("vol-muted");
    }
    let sound_play_mute_btn = Button::new();
    sound_play_mute_btn.add_css_class("sound-mute-btn");
    sound_play_mute_btn.set_valign(Align::Center);
    sound_play_mute_btn.set_focusable(false);
    sound_play_mute_btn.set_focus_on_click(false);
    let sound_play_mute_icon = DrawingArea::new();
    sound_play_mute_icon.set_content_width(18);
    sound_play_mute_icon.set_content_height(16);
    sound_play_mute_icon.set_halign(Align::Center);
    sound_play_mute_icon.set_valign(Align::Center);
    let app_pmi = app.clone();
    sound_play_mute_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_pmi.borrow();
        icons::draw_vol_icon(cr, w as f64, h as f64, a.player.volume(), a.player.muted(), false);
    });
    sound_play_mute_btn.set_child(Some(&sound_play_mute_icon));
    let app_pmc = app.clone();
    sound_play_mute_btn.connect_clicked(move |_| toggle_mute(&app_pmc));
    let vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    vol_scale.add_css_class("vol-scale");
    vol_scale.set_size_request(120, -1);
    vol_scale.set_hexpand(true);
    vol_scale.set_valign(Align::Center);
    vol_scale.set_value(player.volume());
    vol_scale.set_focusable(false);
    let vol_pct = Label::builder()
        .label(&format!("{}%", player.volume().round() as i32))
        .xalign(1.0)
        .build();
    vol_pct.add_css_class("vol-pct");
    vol_pct.set_width_chars(5);
    let (app_vv, vp_c) = (app.clone(), vol_pct.clone());
    vol_scale.connect_value_changed(move |sc| {
        let v = sc.value();
        let a = app_vv.borrow();
        a.player.set_volume(v);
        a.rec_live.set_volume((v / 100.0) as f32);
        vp_c.set_text(&format!("{}%", v.round() as i32));
        if a.player.muted() && v > 0.5 {
            a.player.set_mute(false);
            a.rec_live.muted.store(false, Ordering::Relaxed);
        }
        refresh_playback_vol_widgets(&a);
    });
    vol_box.append(&sound_play_mute_btn);
    vol_box.append(&vol_scale);
    vol_box.append(&vol_pct);
    sound_drawer.append(&vol_box);

    // Transpose button (immediately after Playback Sound): hover previews, scroll steps ±1,
    // click pins open/closed, right-click resets to 0.
    let transpose_btn = Button::new();
    transpose_btn.add_css_class("transpose-btn");
    transpose_btn.set_valign(Align::Center);
    transpose_btn.set_focusable(false);
    transpose_btn.set_focus_on_click(false);
    let transpose_icon = DrawingArea::new();
    transpose_icon.set_content_width(18);
    transpose_icon.set_content_height(16);
    transpose_icon.set_halign(Align::Center);
    transpose_icon.set_valign(Align::Center);
    let app_tri = app.clone();
    transpose_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_transpose_icon(
            cr,
            w as f64,
            h as f64,
            app_tri.borrow().transpose_hover.pinned,
        );
    });
    transpose_btn.set_child(Some(&transpose_icon));
    let app_trc = app.clone();
    transpose_btn.connect_clicked(move |_| toggle_transpose_pin(&app_trc));
    let tr_rclick = GestureClick::new();
    tr_rclick.set_button(3);
    let app_trr = app.clone();
    tr_rclick.connect_pressed(move |_g, _n, _x, _y| {
        set_transpose(&app_trr, crate::mpv::DEFAULT_TRANSPOSE);
    });
    transpose_btn.add_controller(tr_rclick);
    let tr_hover = EventControllerMotion::new();
    let app_trhe = app.clone();
    tr_hover.connect_enter(move |_c, _x, _y| show_transpose_hover(&app_trhe));
    let app_trhl = app.clone();
    tr_hover.connect_leave(move |_c| {
        if app_trhl.borrow_mut().transpose_hover.on_hover_leave_btn() {
            schedule_transpose_hover_close(&app_trhl);
        }
    });
    transpose_btn.add_controller(tr_hover);
    let tr_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_trs = app.clone();
    tr_sc.connect_scroll(move |_c, _dx, dy| {
        show_transpose_hover(&app_trs);
        let step = if dy > 0.0 {
            -1
        } else if dy < 0.0 {
            1
        } else {
            0
        };
        if step != 0 {
            adjust_transpose(&app_trs, step);
        }
        glib::Propagation::Stop
    });
    transpose_btn.add_controller(tr_sc);
    left_ctrls.append(&transpose_btn);

    // Floating Transpose dropdown (attached to card_overlay in render_song_info)
    let transpose_drawer = gtk4::Box::new(Orientation::Vertical, 0);
    transpose_drawer.add_css_class("transpose-drawer");
    transpose_drawer.set_visible(false);
    let trd_hover = EventControllerMotion::new();
    let app_trdhe = app.clone();
    trd_hover.connect_enter(move |_c, _x, _y| {
        let mut a = app_trdhe.borrow_mut();
        cancel_hover_timer(&mut a.transpose_hover_timer);
        a.transpose_hover.on_hover_enter_drawer();
    });
    let app_trdhl = app.clone();
    trd_hover.connect_leave(move |_c| {
        if app_trdhl.borrow_mut().transpose_hover.on_hover_leave_drawer() {
            schedule_transpose_hover_close(&app_trdhl);
        }
    });
    transpose_drawer.add_controller(trd_hover);
    let trd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_trds = app.clone();
    trd_sc.connect_scroll(move |_c, _dx, dy| {
        let step = if dy > 0.0 {
            -1
        } else if dy < 0.0 {
            1
        } else {
            0
        };
        if step != 0 {
            adjust_transpose(&app_trds, step);
        }
        glib::Propagation::Stop
    });
    transpose_drawer.add_controller(trd_sc);

    let transpose_row = gtk4::Box::new(Orientation::Horizontal, 4);
    transpose_row.add_css_class("transpose-row");
    transpose_row.set_valign(Align::Center);
    let transpose_minus_btn = Button::with_label("−");
    transpose_minus_btn.add_css_class("loop-nudge");
    transpose_minus_btn.set_focusable(false);
    transpose_minus_btn.set_focus_on_click(false);
    let app_trm = app.clone();
    transpose_minus_btn.connect_clicked(move |_| {
        adjust_transpose(&app_trm, -1);
    });
    let transpose_entry = Entry::new();
    transpose_entry.add_css_class("transpose-val");
    transpose_entry.set_hexpand(true);
    transpose_entry.set_width_chars(3);
    transpose_entry.set_max_width_chars(4);
    EditableExt::set_alignment(&transpose_entry, 0.5);
    transpose_entry.set_text(&format_transpose_semitones(app.borrow().player.transpose()));
    let app_ta = app.clone();
    transpose_entry.connect_activate(move |e| {
        let txt = e.text().to_string();
        commit_transpose_entry(&app_ta, &txt);
        let win = app_ta.borrow().win.clone();
        RootExt::set_focus(&win, None::<&Widget>);
    });
    let tr_focus = EventControllerFocus::new();
    let app_tf = app.clone();
    let ent_tf = transpose_entry.clone();
    tr_focus.connect_leave(move |_| {
        let txt = ent_tf.text().to_string();
        let commit = |app_c: &Rc<RefCell<App>>, raw: &str| {
            commit_transpose_entry(app_c, raw);
            let should_schedule_close = {
                let a = app_c.borrow();
                a.transpose_open
                    && !a.transpose_hover.pinned
                    && !a.transpose_hover.btn_hovered
                    && !a.transpose_hover.drawer_hovered
            };
            if should_schedule_close {
                schedule_transpose_hover_close(app_c);
            }
        };
        if app_tf.try_borrow().is_ok() {
            commit(&app_tf, &txt);
        } else {
            let app_c = app_tf.clone();
            glib::idle_add_local_once(move || commit(&app_c, &txt));
        }
    });
    transpose_entry.add_controller(tr_focus);
    let transpose_plus_btn = Button::with_label("+");
    transpose_plus_btn.add_css_class("loop-nudge");
    transpose_plus_btn.set_focusable(false);
    transpose_plus_btn.set_focus_on_click(false);
    let app_trp = app.clone();
    transpose_plus_btn.connect_clicked(move |_| {
        adjust_transpose(&app_trp, 1);
    });
    transpose_row.append(&transpose_minus_btn);
    transpose_row.append(&transpose_entry);
    transpose_row.append(&transpose_plus_btn);
    transpose_drawer.append(&transpose_row);

    // BIAS FX 2 button: hover previews Instrument volume, scroll adjusts ±5% and shows slider,
    // left-click pins dropdown open/closed, right-click toggles BIAS FX 2 window.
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
            a.bias_hover.pinned,
        );
    });
    bias_btn.set_child(Some(&bias_icon));
    let app_bb = app.clone();
    bias_btn.connect_clicked(move |_| toggle_bias_sound_pin(&app_bb));
    let bias_rclick = GestureClick::new();
    bias_rclick.set_button(3);
    let app_brc = app.clone();
    bias_rclick.connect_pressed(move |_g, _n, _x, _y| toggle_bias_window(&app_brc));
    bias_btn.add_controller(bias_rclick);
    let bias_hover = EventControllerMotion::new();
    let app_bhe = app.clone();
    bias_hover.connect_enter(move |_c, _x, _y| show_bias_sound_hover(&app_bhe));
    let app_bhl = app.clone();
    bias_hover.connect_leave(move |_c| {
        if app_bhl.borrow_mut().bias_hover.on_hover_leave_btn() {
            schedule_bias_hover_close(&app_bhl);
        }
    });
    bias_btn.add_controller(bias_hover);
    let bias_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bs = app.clone();
    bias_sc.connect_scroll(move |_c, _dx, dy| {
        show_bias_sound_hover(&app_bs);
        adjust_instrument_volume(&app_bs, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    bias_btn.add_controller(bias_sc);
    left_ctrls.append(&bias_btn);

    // Floating BIAS FX 2 / Instrument Sound dropdown (0-150% software boost)
    let bias_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    bias_drawer.add_css_class("sound-drawer");
    bias_drawer.set_visible(false);
    let bd_hover = EventControllerMotion::new();
    let app_bdhe = app.clone();
    bd_hover.connect_enter(move |_c, _x, _y| {
        let mut a = app_bdhe.borrow_mut();
        cancel_hover_timer(&mut a.bias_hover_timer);
        a.bias_hover.on_hover_enter_drawer();
    });
    let app_bdhl = app.clone();
    bd_hover.connect_leave(move |_c| {
        if app_bdhl.borrow_mut().bias_hover.on_hover_leave_drawer() {
            schedule_bias_hover_close(&app_bdhl);
        }
    });
    bias_drawer.add_controller(bd_hover);
    let bd_sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_bds = app.clone();
    bd_sc.connect_scroll(move |_c, _dx, dy| {
        adjust_instrument_volume(&app_bds, if dy > 0.0 { -VOL_STEP } else { VOL_STEP });
        glib::Propagation::Stop
    });
    bias_drawer.add_controller(bd_sc);

    let bias_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    bias_ctrl_row.set_homogeneous(true);
    bias_ctrl_row.set_halign(Align::Start);

    let bias_power_btn = Button::new();
    bias_power_btn.add_css_class("bias-win-btn");
    bias_power_btn.set_focusable(false);
    bias_power_btn.set_focus_on_click(false);
    let bias_power_icon = DrawingArea::new();
    bias_power_icon.set_content_width(16);
    bias_power_icon.set_content_height(16);
    bias_power_icon.set_halign(Align::Center);
    bias_power_icon.set_valign(Align::Center);
    let app_bpi = app.clone();
    bias_power_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_power_icon(
            cr,
            w as f64,
            h as f64,
            app_bpi.borrow().bias_state != BiasWinState::Stopped,
        );
    });
    bias_power_btn.set_child(Some(&bias_power_icon));
    let app_bpc = app.clone();
    bias_power_btn.connect_clicked(move |_| toggle_bias_power(&app_bpc));

    let bias_win_btn = Button::new();
    bias_win_btn.add_css_class("bias-win-btn");
    bias_win_btn.set_focusable(false);
    bias_win_btn.set_focus_on_click(false);
    let bias_win_icon = DrawingArea::new();
    bias_win_icon.set_content_width(20);
    bias_win_icon.set_content_height(16);
    bias_win_icon.set_halign(Align::Center);
    bias_win_icon.set_valign(Align::Center);
    let app_bwi = app.clone();
    bias_win_icon.set_draw_func(move |_da, cr, w, h| {
        let st = app_bwi.borrow().bias_state;
        icons::draw_eye_icon(
            cr,
            w as f64,
            h as f64,
            st == BiasWinState::Visible,
            st != BiasWinState::Stopped,
        );
    });
    bias_win_btn.set_child(Some(&bias_win_icon));
    let app_bwc = app.clone();
    bias_win_btn.connect_clicked(move |_| toggle_bias_window(&app_bwc));

    bias_ctrl_row.append(&bias_power_btn);
    bias_ctrl_row.append(&bias_win_btn);
    bias_drawer.append(&bias_ctrl_row);

    // Instrument row (live BIAS FX 2_x64 PipeWire stream, 0-150% software boost)
    let inst_vol_box = gtk4::Box::new(Orientation::Horizontal, 6);
    inst_vol_box.add_css_class("sound-row");
    let inst_vol_btn = Button::new();
    inst_vol_btn.add_css_class("sound-mute-btn");
    inst_vol_btn.set_valign(Align::Center);
    inst_vol_btn.set_focusable(false);
    inst_vol_btn.set_focus_on_click(false);
    let inst_vol_icon = DrawingArea::new();
    inst_vol_icon.set_content_width(18);
    inst_vol_icon.set_content_height(16);
    inst_vol_icon.set_halign(Align::Center);
    inst_vol_icon.set_valign(Align::Center);
    let app_ivi = app.clone();
    inst_vol_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_ivi.borrow();
        let (vol, muted) = if a.inst_available {
            (a.inst_vol_pct, a.inst_vol_muted)
        } else {
            (100.0, false)
        };
        icons::draw_vol_icon(cr, w as f64, h as f64, vol, muted, false);
    });
    inst_vol_btn.set_child(Some(&inst_vol_icon));
    let app_ivc = app.clone();
    inst_vol_btn.connect_clicked(move |_| toggle_instrument_mute(&app_ivc));
    let inst_vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, MAX_INSTRUMENT_PCT, 1.0);
    inst_vol_scale.add_css_class("vol-scale");
    inst_vol_scale.set_size_request(120, -1);
    inst_vol_scale.set_hexpand(true);
    inst_vol_scale.set_valign(Align::Center);
    inst_vol_scale.set_focusable(false);
    let inst_vol_pct_lbl = Label::builder().label("—").xalign(1.0).build();
    inst_vol_pct_lbl.add_css_class("vol-pct");
    inst_vol_pct_lbl.set_width_chars(5);
    let app_ivv = app.clone();
    inst_vol_scale.connect_value_changed(move |sc| {
        let v = sc.value().round().clamp(0.0, MAX_INSTRUMENT_PCT);
        let Ok(mut a) = app_ivv.try_borrow_mut() else {
            return;
        };
        if a.syncing_inst_vol || !a.inst_available {
            return;
        }
        a.inst_vol_pct = v;
        if a.inst_vol_muted && v > 0.5 {
            a.inst_vol_muted = false;
            a.inst_audio.request_set_mute(false);
        }
        a.inst_audio.request_set_volume(v);
        refresh_instrument_vol_widgets(&mut a);
    });
    inst_vol_box.append(&inst_vol_btn);
    inst_vol_box.append(&inst_vol_scale);
    inst_vol_box.append(&inst_vol_pct_lbl);
    bias_drawer.append(&inst_vol_box);

    let metro_btn = Button::new();
    metro_btn.add_css_class("metro-btn");
    if app.borrow().metronome_enabled {
        metro_btn.add_css_class("metro-on");
    }
    metro_btn.set_valign(Align::Center);
    metro_btn.set_focusable(false);
    metro_btn.set_focus_on_click(false);
    let metro_icon = DrawingArea::new();
    metro_icon.set_content_width(18);
    metro_icon.set_content_height(16);
    metro_icon.set_halign(Align::Center);
    metro_icon.set_valign(Align::Center);
    let app_mi = app.clone();
    metro_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_mi.borrow();
        icons::draw_metronome_icon(cr, w as f64, h as f64, a.metronome_enabled || a.metro_hover.pinned);
    });
    metro_btn.set_child(Some(&metro_icon));
    let app_mc = app.clone();
    metro_btn.connect_clicked(move |_| toggle_metro_pin(&app_mc));
    let metro_hover = EventControllerMotion::new();
    let app_mhe = app.clone();
    metro_hover.connect_enter(move |_c, _x, _y| show_metro_hover(&app_mhe));
    let app_mhl = app.clone();
    metro_hover.connect_leave(move |_c| {
        if app_mhl.borrow_mut().metro_hover.on_hover_leave_btn() {
            schedule_metro_hover_close(&app_mhl);
        }
    });
    metro_btn.add_controller(metro_hover);

    // Floating Metronome dropdown (attached to card_overlay in render_song_info)
    let metro_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    metro_drawer.add_css_class("sound-drawer");
    metro_drawer.set_focusable(false);
    let md_hover = EventControllerMotion::new();
    let app_mdhe = app.clone();
    md_hover.connect_enter(move |_c, _x, _y| {
        let mut a = app_mdhe.borrow_mut();
        cancel_hover_timer(&mut a.metro_hover_timer);
        a.metro_hover.on_hover_enter_drawer();
    });
    let app_mdhl = app.clone();
    md_hover.connect_leave(move |_c| {
        if app_mdhl.borrow_mut().metro_hover.on_hover_leave_drawer() {
            schedule_metro_hover_close(&app_mdhl);
        }
    });
    metro_drawer.add_controller(md_hover);

    let init_metro_on = app.borrow().metronome_enabled;
    let init_metro_vol = app.borrow().metronome_volume;
    let metro_vol_row = gtk4::Box::new(Orientation::Horizontal, 6);
    metro_vol_row.add_css_class("sound-row");
    metro_vol_row.set_valign(Align::Center);
    if !init_metro_on || init_metro_vol <= 0 {
        metro_vol_row.add_css_class("vol-muted");
    }
    let metro_mute_btn = Button::new();
    metro_mute_btn.add_css_class("sound-mute-btn");
    metro_mute_btn.set_valign(Align::Center);
    metro_mute_btn.set_focusable(false);
    metro_mute_btn.set_focus_on_click(false);
    let metro_mute_icon = DrawingArea::new();
    metro_mute_icon.set_content_width(18);
    metro_mute_icon.set_content_height(16);
    metro_mute_icon.set_halign(Align::Center);
    metro_mute_icon.set_valign(Align::Center);
    let app_mmi = app.clone();
    metro_mute_icon.set_draw_func(move |_da, cr, w, h| {
        let a = app_mmi.borrow();
        icons::draw_vol_icon(
            cr,
            w as f64,
            h as f64,
            a.metronome_volume as f64,
            !a.metronome_enabled,
            false,
        );
    });
    metro_mute_btn.set_child(Some(&metro_mute_icon));
    let app_mmb = app.clone();
    metro_mute_btn.connect_clicked(move |_| toggle_global_metronome(&app_mmb));

    let metro_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    metro_scale.add_css_class("vol-scale");
    metro_scale.set_hexpand(true);
    metro_scale.set_valign(Align::Center);
    metro_scale.set_draw_value(false);
    metro_scale.set_focusable(false);
    metro_scale.set_value(init_metro_vol as f64);
    let metro_pct = Label::builder()
        .label(&format!("{}%", init_metro_vol))
        .xalign(1.0)
        .width_chars(4)
        .build();
    metro_pct.add_css_class("vol-pct");
    let app_mv = app.clone();
    let mp_c = metro_pct.clone();
    metro_scale.connect_value_changed(move |sc| {
        let v = sc.value().round().clamp(0.0, 100.0);
        mp_c.set_text(&format!("{}%", v as i32));
        {
            let mut a = app_mv.borrow_mut();
            a.metronome_volume = v as i32;
            a.rec_live.set_click_volume_pct(v as f32);
            refresh_metro_dropdown_widgets(&a);
        }
        schedule_prefs_save(&app_mv, false);
    });
    metro_vol_row.append(&metro_mute_btn);
    metro_vol_row.append(&metro_scale);
    metro_vol_row.append(&metro_pct);
    metro_drawer.append(&metro_vol_row);

    let metro_presets_box = gtk4::Box::new(Orientation::Horizontal, 4);
    metro_presets_box.set_homogeneous(true);
    let init_metro_sound = app.borrow().metronome_sound;
    let mut metro_preset_btns = Vec::new();
    for &sound in rec_audio::MetronomeSound::ALL {
        let btn = Button::new();
        btn.add_css_class("metro-preset-btn");
        if sound == init_metro_sound {
            btn.add_css_class("metro-preset-on");
        }
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let icon = DrawingArea::new();
        icon.set_content_width(22);
        icon.set_content_height(18);
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        let app_psi = app.clone();
        icon.set_draw_func(move |_da, cr, w, h| {
            let active = app_psi.borrow().metronome_sound == sound;
            icons::draw_metronome_sound_icon(cr, w as f64, h as f64, sound, active);
        });
        btn.set_child(Some(&icon));
        let app_ps = app.clone();
        btn.connect_clicked(move |_| select_metronome_sound(&app_ps, sound));
        metro_presets_box.append(&btn);
        metro_preset_btns.push((sound, btn, icon));
    }
    metro_drawer.append(&metro_presets_box);
    let md_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let md_c = metro_scale.clone();
    md_scroll.connect_scroll(move |_c, _dx, dy| {
        let nv = (md_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        md_c.set_value(nv);
        glib::Propagation::Stop
    });
    metro_drawer.add_controller(md_scroll);

    // Mouse-wheel over toolbar icon adjusts metronome volume in ±5% steps and previews dropdown.
    let ms_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let ms_c = metro_scale.clone();
    let app_ms = app.clone();
    ms_scroll.connect_scroll(move |_c, _dx, dy| {
        show_metro_hover(&app_ms);
        let nv = (ms_c.value() + if dy > 0.0 { -VOL_STEP } else { VOL_STEP }).clamp(0.0, 100.0);
        ms_c.set_value(nv);
        glib::Propagation::Stop
    });
    metro_btn.add_controller(ms_scroll);
    left_ctrls.append(&metro_btn);

    let tuner_btn = Button::new();
    tuner_btn.add_css_class("tuner-btn");
    if app.borrow().tuner_hover.pinned {
        tuner_btn.add_css_class("tuner-on");
    }
    tuner_btn.set_valign(Align::Center);
    tuner_btn.set_focusable(false);
    tuner_btn.set_focus_on_click(false);
    let tuner_icon = DrawingArea::new();
    tuner_icon.set_content_width(18);
    tuner_icon.set_content_height(16);
    tuner_icon.set_halign(Align::Center);
    tuner_icon.set_valign(Align::Center);
    let app_ti = app.clone();
    tuner_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_tuner_icon(cr, w as f64, h as f64, app_ti.borrow().tuner_hover.pinned);
    });
    tuner_btn.set_child(Some(&tuner_icon));
    let app_tc = app.clone();
    tuner_btn.connect_clicked(move |_| toggle_tuner_pin(&app_tc));
    let tuner_hover = EventControllerMotion::new();
    let app_the = app.clone();
    tuner_hover.connect_enter(move |_c, _x, _y| show_tuner_hover(&app_the));
    let app_thl = app.clone();
    tuner_hover.connect_leave(move |_c| {
        if app_thl.borrow_mut().tuner_hover.on_hover_leave_btn() {
            schedule_tuner_hover_close(&app_thl);
        }
    });
    tuner_btn.add_controller(tuner_hover);
    left_ctrls.append(&tuner_btn);

    // Floating Tuner dropdown (attached to card_overlay in render_song_info)
    let tuner_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    tuner_drawer.add_css_class("tuner-drawer");
    tuner_drawer.set_focusable(false);
    let td_hover = EventControllerMotion::new();
    let app_tdhe = app.clone();
    td_hover.connect_enter(move |_c, _x, _y| {
        let mut a = app_tdhe.borrow_mut();
        cancel_hover_timer(&mut a.tuner_hover_timer);
        a.tuner_hover.on_hover_enter_drawer();
    });
    let app_tdhl = app.clone();
    td_hover.connect_leave(move |_c| {
        if app_tdhl.borrow_mut().tuner_hover.on_hover_leave_drawer() {
            schedule_tuner_hover_close(&app_tdhl);
        }
    });
    tuner_drawer.add_controller(td_hover);

    let tuner_canvas = DrawingArea::new();
    tuner_canvas.set_content_width(228);
    tuner_canvas.set_content_height(124);
    let app_tg = app.clone();
    tuner_canvas.set_draw_func(move |_da, cr, w, h| {
        let a = app_tg.borrow();
        draw_tuner_gauge(cr, w as f64, h as f64, &a);
    });
    tuner_drawer.append(&tuner_canvas);

    let tuner_footer = gtk4::Box::new(Orientation::Horizontal, 4);
    tuner_footer.set_halign(Align::Center);
    tuner_footer.set_valign(Align::Center);

    let tuner_ref_minus = Button::with_label("−");
    tuner_ref_minus.add_css_class("tuner-ref-btn");
    tuner_ref_minus.set_focusable(false);
    tuner_ref_minus.set_focus_on_click(false);
    let app_trm = app.clone();
    tuner_ref_minus.connect_clicked(move |_| {
        let hz = app_trm.borrow().tuner_a4_hz - 1.0;
        set_tuner_a4(&app_trm, hz);
    });

    let init_a4 = app.borrow().tuner_a4_hz;
    let tuner_ref_lbl = Label::builder()
        .label(&format!("A4 {}", init_a4 as i32))
        .build();
    tuner_ref_lbl.add_css_class("tuner-ref-lbl");
    let ref_scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
    let app_trs = app.clone();
    ref_scroll.connect_scroll(move |_c, _dx, dy| {
        let delta = if dy > 0.0 { -1.0 } else { 1.0 };
        let hz = app_trs.borrow().tuner_a4_hz + delta;
        set_tuner_a4(&app_trs, hz);
        glib::Propagation::Stop
    });
    tuner_ref_lbl.add_controller(ref_scroll);
    let ref_dbl = GestureClick::new();
    let app_trd = app.clone();
    ref_dbl.connect_pressed(move |_g, n_press, _x, _y| {
        if n_press == 2 {
            set_tuner_a4(&app_trd, DEFAULT_A4_HZ);
        }
    });
    tuner_ref_lbl.add_controller(ref_dbl);

    let tuner_ref_plus = Button::with_label("+");
    tuner_ref_plus.add_css_class("tuner-ref-btn");
    tuner_ref_plus.set_focusable(false);
    tuner_ref_plus.set_focus_on_click(false);
    let app_trp = app.clone();
    tuner_ref_plus.connect_clicked(move |_| {
        let hz = app_trp.borrow().tuner_a4_hz + 1.0;
        set_tuner_a4(&app_trp, hz);
    });

    tuner_footer.append(&tuner_ref_minus);
    tuner_footer.append(&tuner_ref_lbl);
    tuner_footer.append(&tuner_ref_plus);
    tuner_drawer.append(&tuner_footer);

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
    let (play_btn, play_icon) = make_btn("play-btn", Box::new(move |cr, w, h| icons::draw_play_icon(cr, w, h, app_pi.borrow().cur_playing)), Box::new(move || toggle_full_song_play(&app_pc)));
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
    let (edit_btn, edit_icon) = make_btn("edit-btn", Box::new(move |cr, w, h| {
        let (col, pinned) = {
            let a = app_ei.borrow();
            let c = if a.bias_state != BiasWinState::Stopped {
                let cap = a.active_scene_capacity();
                a.active_scene
                    .filter(|&sc| (1..=cap).contains(&sc))
                    .map(scene_color)
            } else {
                None
            };
            (c, a.edit_hover.pinned)
        };
        icons::draw_edit_icon(cr, w, h, col, pinned);
    }), Box::new(move || {
        toggle_edit_pin(&app_ec);
    }));
    let edit_hover = EventControllerMotion::new();
    let app_ehe = app.clone();
    edit_hover.connect_enter(move |_c, _x, _y| show_edit_hover(&app_ehe));
    let app_ehl = app.clone();
    edit_hover.connect_leave(move |_c| {
        if app_ehl.borrow_mut().edit_hover.on_hover_leave_btn() {
            schedule_edit_hover_close(&app_ehl);
        }
    });
    edit_btn.add_controller(edit_hover);
    let app_li = app.clone();
    let app_lc = app.clone();
    let (loop_btn, loop_icon) = make_btn("loop-btn", Box::new(move |cr, w, h| {
        let a = app_li.borrow();
        icons::draw_loop_icon(cr, w, h, a.loop_enabled || a.loop_hover.pinned);
    }), Box::new(move || {
        toggle_loop_pin(&app_lc);
    }));
    let loop_hover = EventControllerMotion::new();
    let app_lhe = app.clone();
    loop_hover.connect_enter(move |_c, _x, _y| show_loop_hover(&app_lhe));
    let app_lhl = app.clone();
    loop_hover.connect_leave(move |_c| {
        if app_lhl.borrow_mut().loop_hover.on_hover_leave_btn() {
            schedule_loop_hover_close(&app_lhl);
        }
    });
    loop_btn.add_controller(loop_hover);
    let app_ti = app.clone();
    let app_tc = app.clone();
    let (tabs_btn, tabs_icon) = make_btn("tabs-btn", Box::new(move |cr, w, h| icons::draw_tabs_icon(cr, w, h, app_ti.borrow().tabs_open)), Box::new(move || {
        let op = !app_tc.borrow().tabs_open;
        set_tabs_open(&app_tc, op);
    }));
    let app_ri = app.clone();
    let app_rc = app.clone();
    let (rec_btn, rec_icon) = make_btn("rec-btn", Box::new(move |cr, w, h| {
        let a = app_ri.borrow();
        icons::draw_record_icon(cr, w, h, a.rec_open, a.rec_engine.is_running());
    }), Box::new(move || {
        let op = !app_rc.borrow().rec_open;
        set_rec_open(&app_rc, op);
    }));
    right_ctrls.append(&edit_btn);
    right_ctrls.append(&loop_btn);
    right_ctrls.append(&tabs_btn);
    right_ctrls.append(&rec_btn);

    controls.set_start_widget(Some(&left_ctrls));
    controls.set_center_widget(Some(&mid_ctrls));
    controls.set_end_widget(Some(&right_ctrls));
    panel.append(&controls);

    // Edit drawer (15 rows before scrolling)
    let edit_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    edit_drawer.add_css_class("edit-drawer");
    edit_drawer.set_visible(false);
    let ed_hover = EventControllerMotion::new();
    let app_edhe = app.clone();
    ed_hover.connect_enter(move |_c, _x, _y| {
        let mut a = app_edhe.borrow_mut();
        cancel_hover_timer(&mut a.edit_hover_timer);
        a.edit_hover.on_hover_enter_drawer();
    });
    let app_edhl = app.clone();
    ed_hover.connect_leave(move |_c| {
        if app_edhl.borrow_mut().edit_hover.on_hover_leave_drawer() {
            schedule_edit_hover_close(&app_edhl);
        }
    });
    edit_drawer.add_controller(ed_hover);
    let edit_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_ctrl_row.set_halign(Align::Center);
    let auto_btn = Button::new();
    auto_btn.add_css_class("auto-btn");
    auto_btn.set_focusable(false);
    auto_btn.set_focus_on_click(false);
    auto_btn.set_sensitive(!app.borrow().markers.is_empty());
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
    edit_ctrl_row.append(&auto_btn);
    edit_drawer.append(&edit_ctrl_row);

    let scene_semaphore_box = gtk4::Box::new(Orientation::Vertical, 3);
    scene_semaphore_box.set_halign(Align::Center);
    edit_drawer.append(&scene_semaphore_box);
    let edit_set_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    edit_set_bar.add_css_class("edit-set-bar");
    edit_set_bar.set_halign(Align::Center);
    edit_set_bar.set_visible(false);
    let edit_reset_btn = Button::with_label("Reset to Song default");
    edit_reset_btn.add_css_class("edit-set-action");
    edit_reset_btn.set_focusable(false);
    edit_reset_btn.set_focus_on_click(false);
    edit_reset_btn.set_tooltip_text(Some("Discard this Preset Set's timeline override and restore the Song default"));
    let app_rst = app.clone();
    edit_reset_btn.connect_clicked(move |_| {
        reset_active_set_timeline(&app_rst);
    });
    let edit_promote_btn = Button::with_label("Save as Song default");
    edit_promote_btn.add_css_class("edit-set-promote");
    edit_promote_btn.set_focusable(false);
    edit_promote_btn.set_focus_on_click(false);
    edit_promote_btn.set_visible(false);
    edit_promote_btn.set_tooltip_text(Some("Promote this Preset Set's timeline to become the Song's official default"));
    let app_prm = app.clone();
    edit_promote_btn.connect_clicked(move |_| {
        promote_active_set_timeline(&app_prm);
    });
    edit_set_bar.append(&edit_reset_btn);
    edit_set_bar.append(&edit_promote_btn);
    edit_drawer.append(&edit_set_bar);
    let edit_err_lbl = Label::builder()
        .label("")
        .xalign(0.5)
        .wrap(true)
        .visible(false)
        .build();
    edit_err_lbl.add_css_class("pset-err-lbl");
    edit_drawer.append(&edit_err_lbl);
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
            let a = app_so.borrow();
            let s = a.song.as_ref().map(|x| x.slug.as_str()).unwrap_or("");
            a.catalog.song_tabs_cfg(s).songsterr_url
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
        if open_now {
            close_other_toolbar_dropdowns(&app_ptb, None);
            if app_ptb.borrow().app_settings_open {
                set_app_settings_open(&app_ptb, false);
            }
        }
        refresh_tabs_widgets(&app_ptb);
    });
    tab_toolbar.append(&tab_part_btn);

    let tab_loop_btn = Button::with_label("Pick Loop");
    tab_loop_btn.add_css_class("tab-small-btn");
    tab_loop_btn.set_focusable(false);
    tab_loop_btn.set_focus_on_click(false);
    let app_tlb = app.clone();
    tab_loop_btn.connect_clicked(move |_| {
        let mut a = app_tlb.borrow_mut();
        if a.tab_loop_pick == TabLoopPick::Idle {
            a.tab_loop_pick = TabLoopPick::PickStart;
        } else {
            a.tab_loop_pick = TabLoopPick::Idle;
        }
        refresh_tab_loop_widgets(&a);
    });
    tab_toolbar.append(&tab_loop_btn);

    let tab_loop_clear_btn = Button::with_label("✕");
    tab_loop_clear_btn.add_css_class("tab-small-btn");
    tab_loop_clear_btn.set_visible(false);
    tab_loop_clear_btn.set_focusable(false);
    tab_loop_clear_btn.set_focus_on_click(false);
    let app_tlc = app.clone();
    tab_loop_clear_btn.connect_clicked(move |_| {
        deselect_active_loop(&app_tlc);
    });
    tab_toolbar.append(&tab_loop_clear_btn);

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
            let a = app_ou.borrow();
            let s = a.song.as_ref().map(|x| x.slug.as_str()).unwrap_or("");
            a.catalog.song_tabs_cfg(s).songsterr_url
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
        if open_now {
            close_other_toolbar_dropdowns(&app_sc_b, None);
            if app_sc_b.borrow().app_settings_open {
                set_app_settings_open(&app_sc_b, false);
            }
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
            if let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) {
                match a.catalog.remove_song_tab_file(&slug) {
                    Ok(updated) => {
                        if let Some(ref mut sm) = a.song {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        load_song_tabs_state(&mut a, true);
                    }
                    Err(e) => {
                        eprintln!("failed to remove tab file for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to remove tab: {e}"));
                    }
                }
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
            if let Some(slug) = a.song.as_ref().map(|s| s.slug.clone()) {
                let next_unroll = !a.catalog.song_tabs_cfg(&slug).unroll_repeats;
                match a.catalog.update_tabs_unroll_repeats(&slug, next_unroll) {
                    Ok(updated) => {
                        if let Some(ref mut sm) = a.song {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        recompute_tab_slots(&mut a);
                    }
                    Err(e) => {
                        eprintln!("failed to update repeat unroll for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to save unroll setting: {e}"));
                    }
                }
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
            if let (Some(slug), Some(sl)) = (a.song.as_ref().map(|s| s.slug.clone()), slot_opt) {
                let cur_t = (a.cur_pos * 100.0).round() / 100.0;
                match a.catalog.upsert_sync_anchor(
                    &slug,
                    SyncAnchor {
                        bar: sl.bar_number,
                        pass: sl.pass_num,
                        time: cur_t,
                    },
                ) {
                    Ok(updated) => {
                        if let Some(ref mut sm) = a.song {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        recompute_tab_slots(&mut a);
                    }
                    Err(e) => {
                        eprintln!("failed to save Sync Anchor for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to save Sync Anchor: {e}"));
                    }
                }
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
                cancel_loop_count_in(&mut a);
                a.last_loop_check_pos = None;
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
    let app_bp = app.clone();
    tab_canvas.set_beat_pick_handler(move |pick| {
        handle_tab_beat_pick(&app_bp, pick);
    });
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

    // Floating Looper dropdown (anchored below loop_btn via card_overlay)
    let loop_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    loop_drawer.add_css_class("loop-drawer");
    loop_drawer.set_visible(false);
    let ld_hover = EventControllerMotion::new();
    let app_ldhe = app.clone();
    ld_hover.connect_enter(move |_c, _x, _y| {
        let mut a = app_ldhe.borrow_mut();
        cancel_hover_timer(&mut a.loop_hover_timer);
        a.loop_hover.on_hover_enter_drawer();
    });
    let app_ldhl = app.clone();
    ld_hover.connect_leave(move |_c| {
        if app_ldhl.borrow_mut().loop_hover.on_hover_leave_drawer() {
            schedule_loop_hover_close(&app_ldhl);
        }
    });
    loop_drawer.add_controller(ld_hover);

    let lh_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let l_hdr = Label::builder().label("LOOPER").xalign(0.0).hexpand(true).build();
    l_hdr.add_css_class("loop-hdr");
    lh_row.append(&l_hdr);

    let loop_power_btn = Button::new();
    loop_power_btn.add_css_class("loop-power-btn");
    loop_power_btn.set_focusable(false);
    loop_power_btn.set_focus_on_click(false);
    let loop_power_icon = DrawingArea::new();
    loop_power_icon.set_content_width(16);
    loop_power_icon.set_content_height(16);
    loop_power_icon.set_halign(Align::Center);
    loop_power_icon.set_valign(Align::Center);
    let app_lpi = app.clone();
    loop_power_icon.set_draw_func(move |_da, cr, w, h| {
        icons::draw_power_icon(cr, w as f64, h as f64, app_lpi.borrow().loop_enabled);
    });
    loop_power_btn.set_child(Some(&loop_power_icon));
    let app_lpc = app.clone();
    loop_power_btn.connect_clicked(move |_| {
        let next = !app_lpc.borrow().loop_enabled;
        set_looper_enabled(&app_lpc, next);
    });
    lh_row.append(&loop_power_btn);
    loop_drawer.append(&lh_row);

    let loop_ci_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let loop_count_in_btn = Button::with_label("Count-In");
    loop_count_in_btn.add_css_class("loop-toggle-btn");
    loop_count_in_btn.set_hexpand(true);
    loop_count_in_btn.set_focusable(false);
    loop_count_in_btn.set_focus_on_click(false);
    let app_lci = app.clone();
    loop_count_in_btn.connect_clicked(move |_| {
        toggle_loop_count_in(&app_lci);
    });
    let loop_silent_count_in_btn = Button::with_label("Silent Count-In");
    loop_silent_count_in_btn.add_css_class("loop-toggle-btn");
    loop_silent_count_in_btn.set_hexpand(true);
    loop_silent_count_in_btn.set_focusable(false);
    loop_silent_count_in_btn.set_focus_on_click(false);
    let app_lsci = app.clone();
    loop_silent_count_in_btn.connect_clicked(move |_| {
        toggle_loop_silent_count_in(&app_lsci);
    });
    loop_ci_row.append(&loop_count_in_btn);
    loop_ci_row.append(&loop_silent_count_in_btn);
    loop_drawer.append(&loop_ci_row);

    let loop_speed_row = gtk4::Box::new(Orientation::Horizontal, 4);
    loop_speed_row.add_css_class("loop-speed-row");
    loop_speed_row.set_valign(Align::Center);
    let sp_minus = Button::with_label("−");
    sp_minus.add_css_class("loop-nudge");
    sp_minus.set_focusable(false);
    sp_minus.set_focus_on_click(false);
    let app_spm = app.clone();
    sp_minus.connect_clicked(move |_| {
        let next = app_spm.borrow().loop_speed - LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed(&app_spm, next);
    });
    let loop_speed_scale = Scale::with_range(
        Orientation::Horizontal,
        crate::mpv::MIN_SPEED * 100.0,
        crate::mpv::MAX_SPEED * 100.0,
        LOOP_SPEED_STEP_PCT,
    );
    loop_speed_scale.add_css_class("vol-scale");
    loop_speed_scale.set_hexpand(true);
    loop_speed_scale.set_valign(Align::Center);
    loop_speed_scale.set_draw_value(false);
    loop_speed_scale.set_focusable(false);
    loop_speed_scale.set_value(app.borrow().loop_speed * 100.0);
    let app_sps = app.clone();
    loop_speed_scale.connect_value_changed(move |sc| {
        let pct = (sc.value() / LOOP_SPEED_STEP_PCT).round() * LOOP_SPEED_STEP_PCT;
        let snapped = crate::mpv::clamp_speed(pct / 100.0);
        let Ok(mut a) = app_sps.try_borrow_mut() else {
            return;
        };
        if a.syncing_loop_speed.get() {
            return;
        }
        a.loop_speed = snapped;
        let eff = effective_playback_speed(a.loop_enabled, a.loop_speed);
        a.player.set_speed(eff);
        refresh_loop_speed_widgets(&a);
    });
    let sp_plus = Button::with_label("+");
    sp_plus.add_css_class("loop-nudge");
    sp_plus.set_focusable(false);
    sp_plus.set_focus_on_click(false);
    let app_spp = app.clone();
    sp_plus.connect_clicked(move |_| {
        let next = app_spp.borrow().loop_speed + LOOP_SPEED_STEP_PCT / 100.0;
        set_loop_speed(&app_spp, next);
    });
    let loop_speed_reset_btn = Button::with_label("100%");
    loop_speed_reset_btn.add_css_class("loop-speed-val");
    loop_speed_reset_btn.set_focusable(false);
    loop_speed_reset_btn.set_focus_on_click(false);
    let app_spr = app.clone();
    loop_speed_reset_btn.connect_clicked(move |_| {
        set_loop_speed(&app_spr, crate::mpv::DEFAULT_SPEED);
    });
    loop_speed_row.append(&sp_minus);
    loop_speed_row.append(&loop_speed_scale);
    loop_speed_row.append(&sp_plus);
    loop_speed_row.append(&loop_speed_reset_btn);
    loop_drawer.append(&loop_speed_row);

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
    let loop_start_lbl = Label::builder().label("0:00.00").xalign(0.5).hexpand(true).build();
    loop_start_lbl.add_css_class("loop-time-val");
    let ap = Button::with_label("+");
    ap.add_css_class("loop-nudge");
    ap.set_focusable(false);
    ap.set_focus_on_click(false);
    ra_box.append(&am);
    ra_box.append(&loop_start_lbl);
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
    let loop_end_lbl = Label::builder().label("0:00.00").xalign(0.5).hexpand(true).build();
    loop_end_lbl.add_css_class("loop-time-val");
    let bp = Button::with_label("+");
    bp.add_css_class("loop-nudge");
    bp.set_focusable(false);
    bp.set_focus_on_click(false);
    rb_box.append(&bm);
    rb_box.append(&loop_end_lbl);
    rb_box.append(&bp);
    col_b.append(&rb_box);

    ab_bar.append(&col_a);
    ab_bar.append(&dash);
    ab_bar.append(&col_b);
    loop_drawer.append(&ab_bar);

    for (btn, is_start, delta_beats) in [
        (&am, true, -1isize),
        (&ap, true, 1isize),
        (&bm, false, -1isize),
        (&bp, false, 1isize),
    ] {
        let app_n = app.clone();
        attach_hold_repeat(
            btn,
            Rc::new(move || {
                nudge_selected_loop(&app_n, is_start, delta_beats);
            }),
            app.clone(),
            |a| a.loop_open && a.selected_loop_id.is_some(),
        );
    }

    let loop_scroll = ScrolledWindow::new();
    loop_scroll.add_css_class("edit-scroll");
    loop_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    loop_scroll.set_overlay_scrolling(true);
    loop_scroll.set_kinetic_scrolling(false);
    loop_scroll.set_propagate_natural_height(true);
    loop_scroll.set_max_content_height(LOOPER_DROPDOWN_MAX_H);
    loop_scroll.set_focusable(false);
    let loop_rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    loop_rows_box.set_margin_end(8);
    loop_scroll.set_child(Some(&loop_rows_box));
    loop_drawer.append(&loop_scroll);

    let loop_add_btn = Button::with_label("+");
    loop_add_btn.add_css_class("edit-add");
    loop_add_btn.set_focusable(false);
    loop_add_btn.set_focus_on_click(false);
    let app_la = app.clone();
    loop_add_btn.connect_clicked(move |_| {
        add_loop_at_playhead(&app_la);
    });
    loop_drawer.append(&loop_add_btn);

    let loop_scene_box = gtk4::Box::new(Orientation::Vertical, 3);
    loop_scene_box.set_visible(false);
    let ls_hdr = Label::builder().label("ADD FROM SCENE").xalign(0.0).build();
    ls_hdr.add_css_class("loop-scene-hdr");
    loop_scene_box.append(&ls_hdr);
    let ls_scroll = ScrolledWindow::new();
    ls_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
    ls_scroll.set_overlay_scrolling(true);
    ls_scroll.set_kinetic_scrolling(false);
    ls_scroll.set_focusable(false);
    let loop_scene_row = gtk4::Box::new(Orientation::Horizontal, 4);
    ls_scroll.set_child(Some(&loop_scene_row));
    loop_scene_box.append(&ls_scroll);
    loop_drawer.append(&loop_scene_box);

    // Record drawer (merged BIAS Loop Recorder — owns bottom area when open)
    let rec_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    rec_drawer.add_css_class("rec-drawer");
    rec_drawer.set_vexpand(true);
    rec_drawer.set_visible(false);

    // Band 1: Scrollable slot pills (S1-S16, drag-to-group/ungroup) + window Start/End + compact Tabs toggle
    let rec_top_bar = gtk4::Box::new(Orientation::Horizontal, 6);
    let rec_pills_scroll = ScrolledWindow::new();
    rec_pills_scroll.add_css_class("rec-pills-scroll");
    rec_pills_scroll.set_policy(PolicyType::Automatic, PolicyType::Never);
    rec_pills_scroll.set_overlay_scrolling(true);
    rec_pills_scroll.set_kinetic_scrolling(false);
    rec_pills_scroll.set_propagate_natural_width(false);
    rec_pills_scroll.set_min_content_width(64);
    rec_pills_scroll.set_hexpand(true);
    rec_pills_scroll.set_focusable(false);
    let rec_slot_pills_box = gtk4::Box::new(Orientation::Horizontal, 4);
    rec_slot_pills_box.set_hexpand(true);
    rec_pills_scroll.set_child(Some(&rec_slot_pills_box));
    rec_top_bar.append(&rec_pills_scroll);

    // Compact ungroup drop zone shown while dragging a grouped pill (reachable even when 16 pills overflow)
    let rec_slot_drop_zone = gtk4::Box::new(Orientation::Horizontal, 0);
    rec_slot_drop_zone.add_css_class("rec-slot-drop-zone");
    rec_slot_drop_zone.set_valign(Align::Center);
    rec_slot_drop_zone.set_tooltip_text(Some("Drop grouped loop here to ungroup"));
    rec_slot_drop_zone.set_visible(false);
    let dz_lbl = Label::new(Some("Ungroup"));
    dz_lbl.set_valign(Align::Center);
    rec_slot_drop_zone.append(&dz_lbl);
    {
        let dz_dt = DropTarget::new(i32::static_type(), gdk::DragAction::MOVE);
        let dz_enter = rec_slot_drop_zone.clone();
        dz_dt.connect_enter(move |_, _, _| {
            dz_enter.add_css_class("rec-drop-hover");
            gdk::DragAction::MOVE
        });
        let dz_leave = rec_slot_drop_zone.clone();
        dz_dt.connect_leave(move |_| {
            dz_leave.remove_css_class("rec-drop-hover");
        });
        let app_dz = app.clone();
        let dz_drop = rec_slot_drop_zone.clone();
        dz_dt.connect_drop(move |_, value, _, _| {
            dz_drop.remove_css_class("rec-drop-hover");
            dz_drop.remove_css_class("rec-drop-active");
            dz_drop.set_visible(false);
            if let Ok(src_idx_i32) = value.get::<i32>() {
                if src_idx_i32 >= 0 {
                    ungroup_rec_slot(&app_dz, src_idx_i32 as usize);
                    return true;
                }
            }
            false
        });
        rec_slot_drop_zone.add_controller(dz_dt);
    }
    rec_top_bar.append(&rec_slot_drop_zone);

    let rs_lbl = Label::new(Some("START"));
    rs_lbl.add_css_class("loop-ab-lbl");
    let rs_m = Button::with_label("−");
    rs_m.add_css_class("loop-nudge");
    rs_m.set_focusable(false);
    rs_m.set_focus_on_click(false);
    let rec_start_entry = Entry::new();
    rec_start_entry.add_css_class("edit-time");
    rec_start_entry.set_width_chars(8);
    rec_start_entry.set_max_width_chars(8);
    rec_start_entry.set_size_request(76, -1);
    EditableExt::set_alignment(&rec_start_entry, 0.5);
    let rs_p = Button::with_label("+");
    rs_p.add_css_class("loop-nudge");
    rs_p.set_focusable(false);
    rs_p.set_focus_on_click(false);

    let re_lbl = Label::new(Some("END"));
    re_lbl.add_css_class("loop-ab-lbl");
    re_lbl.set_margin_start(4);
    let re_m = Button::with_label("−");
    re_m.add_css_class("loop-nudge");
    re_m.set_focusable(false);
    re_m.set_focus_on_click(false);
    let rec_end_entry = Entry::new();
    rec_end_entry.add_css_class("edit-time");
    rec_end_entry.set_width_chars(8);
    rec_end_entry.set_max_width_chars(8);
    rec_end_entry.set_size_request(76, -1);
    EditableExt::set_alignment(&rec_end_entry, 0.5);
    let re_p = Button::with_label("+");
    re_p.add_css_class("loop-nudge");
    re_p.set_focusable(false);
    re_p.set_focus_on_click(false);

    for (btn, is_start, delta) in [
        (&rs_m, true, -LOOP_NUDGE),
        (&rs_p, true, LOOP_NUDGE),
        (&re_m, false, -LOOP_NUDGE),
        (&re_p, false, LOOP_NUDGE),
    ] {
        let app_rn = app.clone();
        attach_hold_repeat(
            btn,
            Rc::new(move || {
                let (s, e) = {
                    let a = app_rn.borrow();
                    let Some(sl) = a.active_rec_loop() else {
                        return;
                    };
                    let mut ss = sl.song_start_s.unwrap_or(0.0);
                    let mut ee = ss + sl.duration_s;
                    if is_start {
                        ss = (ss + delta).max(0.0).min((ee - 1.0).max(0.0));
                    } else {
                        ee = (ee + delta).max(ss + 1.0);
                    }
                    (ss, ee)
                };
                apply_rec_slot_window(&app_rn, s, e);
            }),
            app.clone(),
            |a| a.rec_open && !a.rec_engine.is_running(),
        );
    }

    let app_rse = app.clone();
    rec_start_entry.connect_activate(move |e| {
        if app_rse.borrow().syncing_rec_controls {
            return;
        }
        let max_d = app_rse.borrow().song.as_ref().map(|s| s.duration).unwrap_or(36000.0);
        if let Some(new_s) = parse_time(&e.text(), max_d) {
            let cur_e = {
                let a = app_rse.borrow();
                a.active_rec_loop()
                    .map(|sl| sl.song_start_s.unwrap_or(0.0) + sl.duration_s)
                    .unwrap_or(new_s + 20.0)
            };
            apply_rec_slot_window(&app_rse, new_s, cur_e.max(new_s + 1.0));
        }
    });
    let app_ree = app.clone();
    rec_end_entry.connect_activate(move |e| {
        if app_ree.borrow().syncing_rec_controls {
            return;
        }
        let max_d = app_ree.borrow().song.as_ref().map(|s| s.duration).unwrap_or(36000.0);
        if let Some(new_e) = parse_time(&e.text(), max_d) {
            let cur_s = {
                let a = app_ree.borrow();
                a.active_rec_loop()
                    .map(|sl| sl.song_start_s.unwrap_or(0.0))
                    .unwrap_or(0.0)
            };
            apply_rec_slot_window(&app_ree, cur_s, new_e.max(cur_s + 1.0));
        }
    });

    let rec_tabs_toggle_btn = Button::with_label("Tabs ▾");
    rec_tabs_toggle_btn.add_css_class("tab-small-btn");
    rec_tabs_toggle_btn.set_margin_start(4);
    rec_tabs_toggle_btn.set_focusable(false);
    rec_tabs_toggle_btn.set_focus_on_click(false);
    let app_rtt = app.clone();
    rec_tabs_toggle_btn.connect_clicked(move |_| {
        {
            let mut a = app_rtt.borrow_mut();
            a.rec_tabs_visible = !a.rec_tabs_visible;
            if !a.rec_tabs_visible {
                a.rec_tab_parts_open = false;
            }
        }
        refresh_rec_tabs(&app_rtt);
    });

    for w in [
        rs_lbl.upcast_ref::<Widget>(),
        rs_m.upcast_ref(),
        rec_start_entry.upcast_ref(),
        rs_p.upcast_ref(),
        re_lbl.upcast_ref(),
        re_m.upcast_ref(),
        rec_end_entry.upcast_ref(),
        re_p.upcast_ref(),
        rec_tabs_toggle_btn.upcast_ref(),
    ] {
        rec_top_bar.append(w);
    }
    rec_drawer.append(&rec_top_bar);

    // Band 2: Compact collapsible slot-sliced Tabs strip
    let rec_tabs_box = gtk4::Box::new(Orientation::Vertical, 4);
    rec_tabs_box.set_visible(false);
    let rec_tabs_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let rt_lbl = Label::builder().label("RECORDING TABS").xalign(0.0).hexpand(true).build();
    rt_lbl.add_css_class("edit-hdr");
    let rec_tab_part_btn = Button::with_label("Part ▾");
    rec_tab_part_btn.add_css_class("tab-part-btn");
    rec_tab_part_btn.set_focusable(false);
    rec_tab_part_btn.set_focus_on_click(false);
    let app_rtpb = app.clone();
    rec_tab_part_btn.connect_clicked(move |_| {
        {
            let mut a = app_rtpb.borrow_mut();
            a.rec_tab_parts_open = !a.rec_tab_parts_open;
        }
        refresh_rec_tabs(&app_rtpb);
    });
    rec_tabs_hdr.append(&rt_lbl);
    rec_tabs_hdr.append(&rec_tab_part_btn);
    rec_tabs_box.append(&rec_tabs_hdr);

    let rec_tabs_overlay = Overlay::new();
    let rec_tabs_frame = gtk4::Box::new(Orientation::Vertical, 0);
    rec_tabs_frame.add_css_class("rec-tabs-frame");
    let rec_tabs_scroll = ScrolledWindow::new();
    rec_tabs_scroll.add_css_class("edit-scroll");
    rec_tabs_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    rec_tabs_scroll.set_overlay_scrolling(true);
    rec_tabs_scroll.set_kinetic_scrolling(false);
    rec_tabs_scroll.set_min_content_height(145);
    rec_tabs_scroll.set_max_content_height(165);
    let rec_tab_canvas = TabCanvas::new(|_t| {}, |_f| {});
    rec_tab_canvas.attach_scroll_window(&rec_tabs_scroll);
    rec_tabs_scroll.set_child(Some(&rec_tab_canvas.widget()));
    rec_tabs_frame.append(&rec_tabs_scroll);
    rec_tabs_overlay.set_child(Some(&rec_tabs_frame));

    let rec_tab_parts_box = gtk4::Box::new(Orientation::Vertical, 3);
    rec_tab_parts_box.add_css_class("tab-parts-box");
    rec_tab_parts_box.set_halign(Align::End);
    rec_tab_parts_box.set_valign(Align::Start);
    rec_tab_parts_box.set_margin_top(2);
    rec_tab_parts_box.set_margin_end(2);
    rec_tab_parts_box.set_visible(false);
    let rec_tab_parts_list = gtk4::Box::new(Orientation::Vertical, 3);
    rec_tab_parts_box.append(&rec_tab_parts_list);
    rec_tabs_overlay.add_overlay(&rec_tab_parts_box);
    rec_tabs_overlay.set_measure_overlay(&rec_tab_parts_box, false);
    rec_tabs_box.append(&rec_tabs_overlay);
    rec_drawer.append(&rec_tabs_box);

    // Band 3: Waveform + transport + Count-In / Metronome / BPM / DI meter
    let app_wfp = app.clone();
    let app_wfc = app.clone();
    let rec_waveform = WaveformWidget::new(
        96,
        move |orig_entry| {
            let a = app_wfp.borrow();
            if let Some(ref rst) = a.rec_reset_btn {
                let preview_s = (orig_entry * 1000.0).round() / 1000.0;
                rst.set_label(&format!("Start {:.2}s ↺", preview_s));
            }
        },
        move |orig_entry| {
            let (raw_opt, failed) = {
                let mut a = app_wfc.borrow_mut();
                let Some(session) = a.rec_session.clone() else {
                    return;
                };
                let idx = a.rec_slot_idx;
                let Some(lp) = session.loop_at(idx) else {
                    return;
                };
                let cur_mode = a.cur_mode.clone();
                let prev_start = lp.recording_start_s;
                let failed = if let Err(e) = session.set_recording_start(&lp.key, orig_entry) {
                    report_rec_error(&mut a, "failed to save recording start", &e);
                    true
                } else {
                    false
                };
                let committed = !failed
                    || session
                        .loop_at(idx)
                        .map(|after| (after.recording_start_s - prev_start).abs() > f64::EPSILON)
                        .unwrap_or(false);
                let raw = if committed {
                    a.rec_raw_backing_cache
                        .get(&(lp.key, cur_mode))
                        .map(|(r, _)| r.clone())
                } else {
                    None
                };
                (raw, failed)
            };
            if failed {
                sync_rec_slot_entries(&app_wfc);
            }
            if let Some(raw) = raw_opt {
                rebuild_rec_layout_from_raw(&app_wfc, raw, None);
            }
        },
    );
    rec_drawer.append(&rec_waveform.widget());

    let rec_ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let rec_record_btn = Button::with_label("● Record Loop");
    rec_record_btn.add_css_class("rec-rec-btn");
    rec_record_btn.set_focusable(false);
    rec_record_btn.set_focus_on_click(false);
    let app_rrb = app.clone();
    rec_record_btn.connect_clicked(move |_| toggle_rec_record(&app_rrb));
    rec_ctrl_row.append(&rec_record_btn);

    let rec_backing_btn = Button::with_label("▶ Backing");
    rec_backing_btn.add_css_class("rec-play-btn");
    rec_backing_btn.set_focusable(false);
    rec_backing_btn.set_focus_on_click(false);
    let app_rbb = app.clone();
    rec_backing_btn.connect_clicked(move |_| toggle_rec_backing(&app_rbb));
    rec_ctrl_row.append(&rec_backing_btn);

    let rec_countin_chk = CheckButton::with_label("Count-In (4)");
    rec_countin_chk.add_css_class("rec-toggle-chk");
    rec_countin_chk.set_active(true);
    rec_countin_chk.set_focusable(false);
    let app_rci = app.clone();
    rec_countin_chk.connect_toggled(move |chk| {
        let on = chk.is_active();
        let a = app_rci.borrow();
        a.rec_live.count_in_enabled.store(on, Ordering::Relaxed);
        if let Some(ref wf) = a.rec_waveform {
            wf.set_flags(a.rec_live.riff_click_enabled.load(Ordering::Relaxed), on, a.rec_engine.is_running());
        }
    });
    rec_ctrl_row.append(&rec_countin_chk);

    let bpm_lbl = Label::new(Some("BPM"));
    bpm_lbl.add_css_class("loop-ab-lbl");
    bpm_lbl.set_margin_start(4);
    let bpm_adj = Adjustment::new(110.0, 50.0, 220.0, 1.0, 5.0, 0.0);
    let rec_bpm_spin = SpinButton::new(Some(&bpm_adj), 1.0, 0);
    rec_bpm_spin.add_css_class("rec-bpm-spin");
    rec_bpm_spin.set_focusable(false);
    let app_rbs = app.clone();
    rec_bpm_spin.connect_value_changed(move |sp| {
        let (syncing, failed, raw_opt) = {
            let mut a = app_rbs.borrow_mut();
            if a.syncing_rec_controls || a.rec_engine.is_running() {
                (true, false, None)
            } else {
                let Some(session) = a.rec_session.clone() else {
                    return;
                };
                let idx = a.rec_slot_idx;
                let Some(lp) = session.loop_at(idx) else {
                    return;
                };
                let bpm = sp.value().clamp(50.0, 220.0);
                let cur_mode = a.cur_mode.clone();
                let prev_bpm = lp.bpm;
                match session.set_bpm(&lp.key, bpm) {
                    Ok(_) => {
                        let raw = a
                            .rec_raw_backing_cache
                            .get(&(lp.key, cur_mode))
                            .map(|(r, _)| r.clone());
                        (false, false, raw)
                    }
                    Err(e) => {
                        report_rec_error(&mut a, "failed to save recording loop BPM", &e);
                        let committed = session
                            .loop_at(idx)
                            .map(|after| (after.bpm - prev_bpm).abs() > f64::EPSILON)
                            .unwrap_or(false);
                        let raw = if committed {
                            a.rec_raw_backing_cache
                                .get(&(lp.key, cur_mode))
                                .map(|(r, _)| r.clone())
                        } else {
                            None
                        };
                        (false, !committed, raw)
                    }
                }
            }
        };
        if !syncing {
            if failed {
                sync_rec_slot_entries(&app_rbs);
            }
            if let Some(raw) = raw_opt {
                rebuild_rec_layout_from_raw(&app_rbs, raw, None);
            }
        }
    });
    rec_ctrl_row.append(&bpm_lbl);
    rec_ctrl_row.append(&rec_bpm_spin);

    let rec_reset_btn = Button::with_label("Start 0.00s ↺");
    rec_reset_btn.add_css_class("tab-small-btn");
    rec_reset_btn.set_focusable(false);
    rec_reset_btn.set_focus_on_click(false);
    let app_rrst = app.clone();
    rec_reset_btn.connect_clicked(move |_| {
        let raw_opt = {
            let mut a = app_rrst.borrow_mut();
            if a.rec_engine.is_running() {
                return;
            }
            let Some(session) = a.rec_session.clone() else {
                return;
            };
            let idx = a.rec_slot_idx;
            let Some(lp) = session.loop_at(idx) else {
                return;
            };
            let cur_mode = a.cur_mode.clone();
            let prev_bpm = lp.bpm;
            let prev_start = lp.recording_start_s;
            let committed = match session.reset_defaults(&lp.key) {
                Ok(_) => true,
                Err(e) => {
                    report_rec_error(&mut a, "failed to reset recording loop defaults", &e);
                    session
                        .loop_at(idx)
                        .map(|after| {
                            (after.bpm - prev_bpm).abs() > f64::EPSILON
                                || (after.recording_start_s - prev_start).abs() > f64::EPSILON
                        })
                        .unwrap_or(false)
                }
            };
            if committed {
                a.rec_raw_backing_cache
                    .get(&(lp.key, cur_mode))
                    .map(|(r, _)| r.clone())
            } else {
                None
            }
        };
        sync_rec_slot_entries(&app_rrst);
        if let Some(raw) = raw_opt {
            rebuild_rec_layout_from_raw(&app_rrst, raw, None);
        }
    });
    rec_ctrl_row.append(&rec_reset_btn);
    rec_drawer.append(&rec_ctrl_row);

    let rec_status_row = gtk4::Box::new(Orientation::Horizontal, 8);
    let rec_status_lbl = Label::builder().label("Ready").xalign(0.0).hexpand(true).build();
    rec_status_lbl.add_css_class("rec-status-lbl");
    let rec_meter = ProgressBar::new();
    rec_meter.add_css_class("rec-meter");
    rec_meter.set_size_request(140, -1);
    rec_meter.set_valign(Align::Center);
    rec_meter.set_fraction(0.0);
    let di_lbl = Label::new(Some("DI"));
    di_lbl.add_css_class("loop-ab-lbl");
    rec_status_row.append(&rec_status_lbl);
    rec_status_row.append(&di_lbl);
    rec_status_row.append(&rec_meter);
    rec_drawer.append(&rec_status_row);

    // Band 4: Takes list (fills remaining bottom area)
    let takes_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let tk_lbl = Label::builder().label("TAKES").xalign(0.0).hexpand(true).build();
    tk_lbl.add_css_class("edit-hdr");
    let rec_mix_prev_chk = CheckButton::with_label("Mix backing in preview");
    rec_mix_prev_chk.add_css_class("rec-toggle-chk");
    rec_mix_prev_chk.set_active(true);
    rec_mix_prev_chk.set_focusable(false);
    let app_rmp = app.clone();
    rec_mix_prev_chk.connect_toggled(move |chk| {
        app_rmp.borrow_mut().rec_mix_backing_preview = chk.is_active();
    });
    takes_hdr.append(&tk_lbl);
    takes_hdr.append(&rec_mix_prev_chk);
    rec_drawer.append(&takes_hdr);

    let rec_takes_scroll = ScrolledWindow::new();
    rec_takes_scroll.add_css_class("edit-scroll");
    rec_takes_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    rec_takes_scroll.set_overlay_scrolling(true);
    rec_takes_scroll.set_kinetic_scrolling(false);
    rec_takes_scroll.set_vexpand(true);
    let rec_takes_box = gtk4::Box::new(Orientation::Vertical, 4);
    rec_takes_box.set_margin_end(10);
    rec_takes_scroll.set_child(Some(&rec_takes_box));
    rec_drawer.append(&rec_takes_scroll);

    panel.append(&rec_drawer);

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
        a.count_in_lbl = Some(count_in_lbl);
        a.time_tot = Some(time_tot);
        a.vol_btn = Some(vol_btn);
        a.vol_icon = Some(vol_icon);
        a.vol_scale = Some(vol_scale);
        a.vol_pct = Some(vol_pct);
        a.vol_box = Some(vol_box);
        a.sound_drawer = Some(sound_drawer);
        a.sound_play_mute_icon = Some(sound_play_mute_icon);
        a.transpose_btn = Some(transpose_btn);
        a.transpose_icon = Some(transpose_icon);
        a.transpose_drawer = Some(transpose_drawer);
        a.transpose_entry = Some(transpose_entry);
        a.transpose_minus_btn = Some(transpose_minus_btn);
        a.transpose_plus_btn = Some(transpose_plus_btn);
        refresh_transpose_widgets(&a);
        a.inst_vol_box = Some(inst_vol_box);
        a.inst_vol_btn = Some(inst_vol_btn);
        a.inst_vol_icon = Some(inst_vol_icon);
        a.inst_vol_scale = Some(inst_vol_scale);
        a.inst_vol_pct_lbl = Some(inst_vol_pct_lbl);
        refresh_instrument_vol_widgets(&mut a);
        a.auto_btn = Some(auto_btn);
        a.auto_icon = Some(auto_icon);
        a.bias_btn = Some(bias_btn);
        a.bias_icon = Some(bias_icon);
        a.bias_drawer = Some(bias_drawer);
        a.bias_power_btn = Some(bias_power_btn);
        a.bias_power_icon = Some(bias_power_icon);
        a.bias_win_btn = Some(bias_win_btn);
        a.bias_win_icon = Some(bias_win_icon);
        a.scene_semaphore_box = Some(scene_semaphore_box);
        refresh_bias_btn(&a);
        a.edit_btn = Some(edit_btn);
        a.edit_icon = Some(edit_icon);
        a.edit_drawer = Some(edit_drawer);
        a.edit_scroll = Some(edit_scroll);
        a.edit_rows_box = Some(edit_rows_box);
        a.edit_sgs = Some((sg_ord, sg_sc, sg_del));
        a.edit_set_bar = Some(edit_set_bar);
        a.edit_reset_btn = Some(edit_reset_btn);
        a.edit_promote_btn = Some(edit_promote_btn);
        a.edit_err_lbl = Some(edit_err_lbl);
        a.loop_btn = Some(loop_btn);
        a.loop_icon = Some(loop_icon);
        a.loop_drawer = Some(loop_drawer);
        a.loop_scroll = Some(loop_scroll);
        a.loop_rows_box = Some(loop_rows_box);
        a.loop_power_btn = Some(loop_power_btn);
        a.loop_power_icon = Some(loop_power_icon);
        a.loop_count_in_btn = Some(loop_count_in_btn);
        a.loop_silent_count_in_btn = Some(loop_silent_count_in_btn);
        a.loop_speed_row = Some(loop_speed_row);
        a.loop_speed_scale = Some(loop_speed_scale);
        a.loop_speed_reset_btn = Some(loop_speed_reset_btn);
        refresh_loop_count_in_btns(&a);
        refresh_loop_speed_widgets(&a);
        a.loop_start_lbl = Some(loop_start_lbl);
        a.loop_end_lbl = Some(loop_end_lbl);
        a.loop_start_minus_btn = Some(am);
        a.loop_start_plus_btn = Some(ap);
        a.loop_end_minus_btn = Some(bm);
        a.loop_end_plus_btn = Some(bp);
        a.loop_scene_box = Some(loop_scene_box);
        a.loop_scene_row = Some(loop_scene_row);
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
        a.tab_loop_btn = Some(tab_loop_btn);
        a.tab_loop_clear_btn = Some(tab_loop_clear_btn);
        refresh_tab_loop_widgets(&a);
        a.rec_btn = Some(rec_btn);
        a.rec_icon = Some(rec_icon);
        a.rec_drawer = Some(rec_drawer);
        a.rec_slot_pills_box = Some(rec_slot_pills_box);
        a.rec_slot_drop_zone = Some(rec_slot_drop_zone);
        a.rec_start_entry = Some(rec_start_entry);
        a.rec_end_entry = Some(rec_end_entry);
        a.rec_nudge_btns = vec![rs_m, rs_p, re_m, re_p];
        a.rec_tabs_toggle_btn = Some(rec_tabs_toggle_btn);
        a.rec_tabs_box = Some(rec_tabs_box);
        a.rec_tabs_scroll = Some(rec_tabs_scroll);
        a.rec_tab_canvas = Some(rec_tab_canvas);
        a.rec_tab_part_btn = Some(rec_tab_part_btn);
        a.rec_tab_parts_box = Some(rec_tab_parts_box);
        a.rec_tab_parts_list = Some(rec_tab_parts_list);
        a.rec_waveform = Some(rec_waveform);
        a.rec_status_lbl = Some(rec_status_lbl);
        a.rec_record_btn = Some(rec_record_btn);
        a.rec_backing_btn = Some(rec_backing_btn);
        a.rec_countin_chk = Some(rec_countin_chk);
        a.rec_bpm_spin = Some(rec_bpm_spin);
        a.rec_reset_btn = Some(rec_reset_btn);
        a.rec_meter = Some(rec_meter);
        a.rec_mix_prev_chk = Some(rec_mix_prev_chk);
        a.rec_takes_scroll = Some(rec_takes_scroll);
        a.rec_takes_box = Some(rec_takes_box);
        a.metro_btn = Some(metro_btn);
        a.metro_icon = Some(metro_icon);
        a.metro_drawer = Some(metro_drawer);
        a.metro_vol_row = Some(metro_vol_row);
        a.metro_mute_icon = Some(metro_mute_icon);
        a.metro_scale = Some(metro_scale);
        a.metro_pct = Some(metro_pct);
        a.metro_preset_btns = metro_preset_btns;
        a.tuner_btn = Some(tuner_btn);
        a.tuner_icon = Some(tuner_icon);
        a.tuner_drawer = Some(tuner_drawer);
        a.tuner_canvas = Some(tuner_canvas);
        a.tuner_ref_lbl = Some(tuner_ref_lbl);
        refresh_play_metronome_beats(&a);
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
            set_edit_error(&a, None);
            if bank_changed {
                a.timeline_inst = song.default_inst.clone();
            }
            let ti = a.timeline_inst.clone();
            let new_markers = resolve_active_timeline_markers(&song, a.active_preset_set.as_ref(), &ti);
            let markers_changed = a.markers != new_markers;
            a.markers = new_markers;
            let loops_changed = a.saved_loops != song.loops;
            if loops_changed {
                a.last_loop_check_pos = None;
                a.saved_loops = song.loops.clone();
                if let Some(ref sid) = a.selected_loop_id.clone() {
                    if !a.saved_loops.iter().any(|x| &x.id == sid) {
                        cancel_loop_count_in(&mut a);
                        a.selected_loop_id = None;
                    }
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
                a.edit_open && markers_changed,
                a.loop_open && (markers_changed || loops_changed),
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
    flush_prefs_save(app);
    let init_card_w = {
        let mut a = app.borrow_mut();
        set_edit_error(&a, None);
        a.anim_active = false;
        a.player.clear_ab_loop(false);
        a.timeline_inst = song.default_inst.clone();
        a.mix_inst = song_catalog::pick_default_mix_instrument(&song.default_inst, &song.tracks);
        a.markers = resolve_active_timeline_markers(&song, a.active_preset_set.as_ref(), &a.timeline_inst);
        a.edit_picker_row = None;
        a.song = Some(song.clone());
        refresh_edit_set_bar(&a);
        a.songs_open = false;
        a.songs_expand = None;
        a.app_settings_open = false;
        a.sound_open = false;
        cancel_hover_timer(&mut a.sound_hover_timer);
        a.sound_hover.force_close();
        a.transpose_open = false;
        cancel_hover_timer(&mut a.transpose_hover_timer);
        a.transpose_hover.force_close();
        a.player.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_transpose(crate::mpv::DEFAULT_TRANSPOSE);
        }
        a.bias_sound_open = false;
        cancel_hover_timer(&mut a.bias_hover_timer);
        a.bias_hover.force_close();
        a.metro_open = false;
        cancel_hover_timer(&mut a.metro_hover_timer);
        a.metro_hover.force_close();
        a.edit_open = false;
        cancel_hover_timer(&mut a.edit_hover_timer);
        a.edit_hover.force_close();
        a.loop_open = false;
        cancel_hover_timer(&mut a.loop_hover_timer);
        a.loop_hover.force_close();
        a.loop_enabled = false;
        a.loop_speed = crate::mpv::DEFAULT_SPEED;
        a.player.set_speed(crate::mpv::DEFAULT_SPEED);
        a.loop_range = None;
        a.saved_loops = song.loops.clone();
        a.selected_loop_id = None;
        a.editing_loop_id = None;
        a.editing_loop_entry = None;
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
        a.tuner_open = false;
        cancel_hover_timer(&mut a.tuner_hover_timer);
        a.tuner_hover.force_close();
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
    let init_card_h = app.borrow().card_height.clamp(prefs::MIN_CARD_H, prefs::MAX_CARD_H);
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
    if let Some(metro_drawer) = app.borrow().metro_drawer.clone() {
        configure_floating_dropdown(
            &card_overlay,
            &metro_drawer,
            METRO_DROPDOWN_W,
            ToolbarDropdown::Metronome.align(),
        );
    }
    if let Some(tuner_drawer) = app.borrow().tuner_drawer.clone() {
        configure_floating_dropdown(
            &card_overlay,
            &tuner_drawer,
            TUNER_DROPDOWN_W,
            ToolbarDropdown::Tuner.align(),
        );
    }
    if let Some(sound_drawer) = app.borrow().sound_drawer.clone() {
        configure_floating_dropdown(
            &card_overlay,
            &sound_drawer,
            SOUND_DROPDOWN_W,
            ToolbarDropdown::Sound.align(),
        );
    }
    if let Some(transpose_drawer) = app.borrow().transpose_drawer.clone() {
        configure_floating_dropdown(
            &card_overlay,
            &transpose_drawer,
            TRANSPOSE_DROPDOWN_W,
            ToolbarDropdown::Transpose.align(),
        );
    }
    if let Some(bias_drawer) = app.borrow().bias_drawer.clone() {
        configure_floating_dropdown(
            &card_overlay,
            &bias_drawer,
            SOUND_DROPDOWN_W,
            ToolbarDropdown::BiasSound.align(),
        );
    }
    if let Some(edit_drawer) = app.borrow().edit_drawer.clone() {
        configure_floating_dropdown(
            &card_overlay,
            &edit_drawer,
            EDIT_DROPDOWN_W,
            ToolbarDropdown::Edit.align(),
        );
    }
    if let Some(loop_drawer) = app.borrow().loop_drawer.clone() {
        configure_floating_dropdown(
            &card_overlay,
            &loop_drawer,
            LOOPER_DROPDOWN_W,
            ToolbarDropdown::Looper.align(),
        );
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

pub fn run(player: MpvPlayer, initial_record: Option<RecordLaunchRequest>) -> glib::MainLoop {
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
    let prefs = prefs::load_prefs(&state_file_path());
    let auto_switch = prefs.auto_switch;
    let init_card_w = prefs.card_width;
    let init_card_h = prefs.card_height;
    let init_bias_state = hypr::query_bias_state();
    win.set_default_size(init_card_w, init_card_h);

    let init_live = LiveMixParams::new(Arc::new(Vec::new()), 0.5, prefs.metronome_volume as f32, false);
    init_live.set_metronome_sound(prefs.metronome_sound);
    let init_metro = PlayMetronome::new(player.clone(), init_live.clone());

    let (inst_tx, inst_rx) = std::sync::mpsc::channel::<InstrumentAudioState>();
    let inst_pending = Arc::new(AtomicBool::new(false));
    let inst_pending_tx = inst_pending.clone();
    let init_inst_audio = InstrumentAudioWorker::new(move |st| {
        let _ = inst_tx.send(st);
        if !inst_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = INST_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let app = Rc::new(RefCell::new(App {
        win: win.clone(),
        main_loop: main_loop.clone(),
        player,
        catalog: SongCatalog::new(songs_file_path(), songs_dir_path()),
        layout: None,
        size: (init_card_w, init_card_h),
        preset_uuid: String::new(),
        preset_name: String::new(),
        preset_bank: String::new(),
        active_preset_set: None,
        active_preset_linked_slug: String::new(),
        manual_slug: None,
        last_song: prefs.last_song.clone(),
        last_preset_uuid: prefs.last_preset_uuid.clone(),
        last_preset_set_id: prefs.last_preset_set_id.clone(),
        bias_state: init_bias_state,
        bias_launching: false,
        launch_bias_on_start: prefs.launch_bias_on_start,
        active_scene: if init_bias_state != BiasWinState::Stopped {
            Some(BiasLibrary::global().resolve_bias_scene(&prefs.last_preset_uuid))
        } else {
            None
        },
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
        sound_open: false,
        sound_hover: HoverDropdownState::default(),
        sound_hover_timer: None,
        transpose_open: false,
        transpose_hover: HoverDropdownState::default(),
        transpose_hover_timer: None,
        bias_sound_open: false,
        bias_hover: HoverDropdownState::default(),
        bias_hover_timer: None,
        metro_hover: HoverDropdownState::default(),
        metro_hover_timer: None,
        tuner_hover: HoverDropdownState::default(),
        tuner_hover_timer: None,
        edit_hover: HoverDropdownState::default(),
        edit_hover_timer: None,
        loop_hover: HoverDropdownState::default(),
        loop_hover_timer: None,
        edit_open: false,
        loop_open: false,
        loop_enabled: false,
        loop_speed: crate::mpv::DEFAULT_SPEED,
        syncing_loop_speed: Cell::new(false),
        loop_count_in: prefs.loop_count_in,
        loop_silent_count_in: prefs.loop_silent_count_in,
        loop_range: None,
        saved_loops: Vec::new(),
        selected_loop_id: None,
        editing_loop_id: None,
        editing_loop_entry: None,
        last_loop_check_pos: None,
        count_in_timer: None,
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
        bias_drawer: None,
        bias_power_btn: None,
        bias_power_icon: None,
        bias_win_btn: None,
        bias_win_icon: None,
        scene_semaphore_box: None,
        scene_btns: Vec::new(),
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
        songs_add_btn: None,
        stem_runner: StemRunner::new(),
        stem_emit: None,
        stem_running_slug: None,
        stem_progress: 0.0,
        stem_stage: String::new(),
        stem_log_lines: Vec::new(),
        stem_last_finished: None,
        stem_dialog: None,
        play_btn: None,
        play_icon: None,
        mode_btns: BTreeMap::new(),
        mode_icons: BTreeMap::new(),
        timeline: None,
        tl_hover_lbl: None,
        time_cur: None,
        count_in_lbl: None,
        time_tot: None,
        vol_btn: None,
        vol_icon: None,
        vol_scale: None,
        vol_pct: None,
        vol_box: None,
        sound_drawer: None,
        sound_play_mute_icon: None,
        transpose_btn: None,
        transpose_icon: None,
        transpose_drawer: None,
        transpose_entry: None,
        transpose_minus_btn: None,
        transpose_plus_btn: None,
        inst_audio: init_inst_audio,
        inst_available: false,
        inst_vol_pct: 100.0,
        inst_vol_muted: false,
        syncing_inst_vol: false,
        inst_vol_box: None,
        inst_vol_btn: None,
        inst_vol_icon: None,
        inst_vol_scale: None,
        inst_vol_pct_lbl: None,
        auto_btn: None,
        auto_icon: None,
        edit_btn: None,
        edit_icon: None,
        edit_drawer: None,
        edit_scroll: None,
        edit_rows_box: None,
        edit_sgs: None,
        edit_picker_row: None,
        edit_set_bar: None,
        edit_reset_btn: None,
        edit_promote_btn: None,
        edit_err_lbl: None,
        loop_btn: None,
        loop_icon: None,
        loop_drawer: None,
        loop_scroll: None,
        loop_rows_box: None,
        loop_power_btn: None,
        loop_power_icon: None,
        loop_count_in_btn: None,
        loop_silent_count_in_btn: None,
        loop_speed_row: None,
        loop_speed_scale: None,
        loop_speed_reset_btn: None,
        loop_start_lbl: None,
        loop_end_lbl: None,
        loop_start_minus_btn: None,
        loop_start_plus_btn: None,
        loop_end_minus_btn: None,
        loop_end_plus_btn: None,
        loop_scene_box: None,
        loop_scene_row: None,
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
        tab_loop_pick: TabLoopPick::Idle,
        tab_loop_btn: None,
        tab_loop_clear_btn: None,
        rec_input_port: prefs.rec_input_port.clone(),
        rec_input_port_shared: Arc::new(Mutex::new(prefs.rec_input_port.clone())),
        metronome_enabled: false,
        metronome_volume: prefs.metronome_volume,
        metronome_sound: prefs.metronome_sound,
        metro_open: false,
        play_metro: init_metro,
        rec_open: false,
        rec_engine: LoopRecorderEngine::new(),
        rec_preview: PreviewPlayer::new(),
        rec_live: init_live,
        rec_emit: None,
        rec_explicit_dir: None,
        rec_session: None,
        rec_slot_idx: 0,
        rec_layout: None,
        rec_raw_backing_cache: BTreeMap::new(),
        rec_decode_gen: 0,
        rec_tabs_visible: true,
        rec_mix_backing_preview: true,
        rec_status_text: "Ready".to_string(),
        rec_failed_saves: 0,
        rec_last_save_error: None,
        rec_play_pos_s: None,
        rec_play_pos_mono: None,
        rec_play_total_s: 1.0,
        rec_play_mode: WaveformPlayMode::Idle,
        rec_anim_active: false,
        rec_di_peak_dbfs: -99.0,
        syncing_rec_controls: false,
        rec_tab_parts_open: false,
        rec_btn: None,
        rec_icon: None,
        rec_drawer: None,
        rec_slot_pills_box: None,
        rec_slot_drop_zone: None,
        rec_start_entry: None,
        rec_end_entry: None,
        rec_nudge_btns: Vec::new(),
        rec_tabs_toggle_btn: None,
        rec_tabs_box: None,
        rec_tabs_scroll: None,
        rec_tab_canvas: None,
        rec_tab_part_btn: None,
        rec_tab_parts_box: None,
        rec_tab_parts_list: None,
        rec_waveform: None,
        rec_status_lbl: None,
        rec_record_btn: None,
        rec_backing_btn: None,
        rec_countin_chk: None,
        rec_bpm_spin: None,
        rec_reset_btn: None,
        rec_meter: None,
        rec_mix_prev_chk: None,
        rec_takes_scroll: None,
        rec_takes_box: None,
        rec_port_entry: None,
        metro_btn: None,
        metro_icon: None,
        metro_drawer: None,
        metro_vol_row: None,
        metro_mute_icon: None,
        metro_scale: None,
        metro_pct: None,
        metro_preset_btns: Vec::new(),
        tuner_open: false,
        tuner_muted_bias: false,
        tuner_a4_hz: DEFAULT_A4_HZ,
        tuner_engine: TunerEngine::new(DEFAULT_A4_HZ),
        tuner_emit: None,
        tuner_pitch: None,
        tuner_active: false,
        tuner_level: 0.0,
        tuner_error: None,
        tuner_btn: None,
        tuner_icon: None,
        tuner_drawer: None,
        tuner_canvas: None,
        tuner_ref_lbl: None,
    }));

    // Click-away dismissal for floating overlays & Entry focus
    let wc = GestureClick::new();
    wc.set_propagation_phase(PropagationPhase::Capture);
    let app_wc = app.clone();
    wc.connect_pressed(move |_g, _n, x, y| {
        let (picked, close_songs, close_app_set, close_dd, close_set, close_parts, close_rec_parts, unfocus) = {
            let a = app_wc.borrow();
            let picked = a.win.pick(x, y, gtk4::PickFlags::DEFAULT);
            let p_ref = picked.as_ref();
            let cs = a.songs_open
                && !is_descendant(p_ref, a.songs_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.songs_drawer.as_ref().map(|w| w.upcast_ref()));
            let cas = a.app_settings_open
                && !is_descendant(p_ref, a.app_settings_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.app_settings_drawer.as_ref().map(|w| w.upcast_ref()));
            let cdd = active_toolbar_dropdown_to_close_on_click(&a, p_ref);
            let ct = a.tabs_settings_open
                && !is_descendant(p_ref, a.tab_settings_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.tab_settings_box.as_ref().map(|w| w.upcast_ref()));
            let cp = a.tab_parts_open
                && !is_descendant(p_ref, a.tab_part_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.tab_parts_box.as_ref().map(|w| w.upcast_ref()));
            let crp = a.rec_tab_parts_open
                && !is_descendant(p_ref, a.rec_tab_part_btn.as_ref().map(|w| w.upcast_ref()))
                && !is_descendant(p_ref, a.rec_tab_parts_box.as_ref().map(|w| w.upcast_ref()));
            let mut uf = false;
            if let Some(fw) = RootExt::focus(&a.win) {
                if fw.is::<Text>() || fw.is::<Entry>() {
                    let fe = if fw.is::<Text>() { fw.parent().unwrap_or_else(|| fw.clone()) } else { fw.clone() };
                    if !is_descendant(p_ref, Some(&fe)) && !is_descendant(p_ref, Some(&fw)) {
                        uf = true;
                    }
                }
            }
            (picked, cs, cas, cdd, ct, cp, crp, uf)
        };
        let _ = picked;
        if close_songs {
            set_songs_open(&app_wc, false);
        }
        if close_app_set {
            set_app_settings_open(&app_wc, false);
        }
        if let Some(dd) = close_dd {
            set_toolbar_dropdown_open(&app_wc, dd, false);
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
        if close_rec_parts {
            app_wc.borrow_mut().rec_tab_parts_open = false;
            refresh_rec_tabs(&app_wc);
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
            if app_k.borrow().tab_loop_pick != TabLoopPick::Idle {
                cancel_tab_loop_pick(&mut app_k.borrow_mut());
                return glib::Propagation::Stop;
            }
            if app_k.borrow().editing_loop_id.is_some() {
                {
                    let mut a = app_k.borrow_mut();
                    a.editing_loop_id = None;
                    a.editing_loop_entry = None;
                }
                rebuild_loop_rows(&app_k);
                return glib::Propagation::Stop;
            }
            let transpose_entry_focused = {
                let a = app_k.borrow();
                a.transpose_entry.as_ref().is_some_and(|e| {
                    is_descendant(RootExt::focus(&a.win).as_ref(), Some(e.upcast_ref()))
                })
            };
            if transpose_entry_focused {
                let win = {
                    let a = app_k.borrow();
                    refresh_transpose_widgets(&a);
                    a.win.clone()
                };
                RootExt::set_focus(&win, None::<&Widget>);
                return glib::Propagation::Stop;
            }
            let a_snap = {
                let a = app_k.borrow();
                (a.tab_parts_open, a.tabs_settings_open, a.rec_tab_parts_open, a.app_settings_open, first_open_toolbar_dropdown(&a), a.songs_open, a.tabs_open, a.rec_open, a.rec_engine.is_running())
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
            if a_snap.2 {
                app_k.borrow_mut().rec_tab_parts_open = false;
                refresh_rec_tabs(&app_k);
                return glib::Propagation::Stop;
            }
            if a_snap.3 { set_app_settings_open(&app_k, false); return glib::Propagation::Stop; }
            if let Some(dd) = a_snap.4 { set_toolbar_dropdown_open(&app_k, dd, false); return glib::Propagation::Stop; }
            if a_snap.5 { set_songs_open(&app_k, false); return glib::Propagation::Stop; }
            if a_snap.6 { set_tabs_open(&app_k, false); return glib::Propagation::Stop; }
            if a_snap.7 && !a_snap.8 { set_rec_open(&app_k, false); return glib::Propagation::Stop; }
        }
        if is_editable_focus {
            return glib::Propagation::Proceed;
        }
        if alt {
            match k {
                Key::h | Key::Left | Key::KP_Left => { cycle_mode(&app_k, -1); return glib::Propagation::Stop; }
                Key::l | Key::Right | Key::KP_Right => { cycle_mode(&app_k, 1); return glib::Propagation::Stop; }
                Key::m => { toggle_auto(&app_k); return glib::Propagation::Stop; }
                Key::Up | Key::KP_Up | Key::k => {
                    adjust_transpose(&app_k, 1);
                    return glib::Propagation::Stop;
                }
                Key::Down | Key::KP_Down | Key::j => {
                    adjust_transpose(&app_k, -1);
                    return glib::Propagation::Stop;
                }
                Key::_0 | Key::KP_0 => {
                    set_transpose(&app_k, crate::mpv::DEFAULT_TRANSPOSE);
                    return glib::Propagation::Stop;
                }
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
        let rec_open_now = app_k.borrow().rec_open;
        if rec_open_now {
            if k == Key::r {
                toggle_rec_record(&app_k);
                return glib::Propagation::Stop;
            }
            let slot_count = app_k
                .borrow()
                .rec_session
                .as_ref()
                .map(|s| s.loops().len())
                .unwrap_or(0);
            if let Some(idx) = rec_hotkey_to_slot_idx(k, slot_count) {
                select_rec_slot(&app_k, idx);
                return glib::Propagation::Stop;
            }
        } else {
            let max_sc = app_k.borrow().active_scene_capacity();
            if let Some(sc) = hotkey_to_scene(k, max_sc) {
                select_scene_manual(&app_k, sc);
                return glib::Propagation::Stop;
            }
        }
        match k {
            Key::space | Key::KP_Space => { toggle_play(&app_k); glib::Propagation::Stop }
            Key::Left | Key::KP_Left | Key::h => { seek_by(&app_k, -SEEK_STEP); glib::Propagation::Stop }
            Key::Right | Key::KP_Right | Key::l => { seek_by(&app_k, SEEK_STEP); glib::Propagation::Stop }
            Key::Up | Key::KP_Up | Key::k => { adjust_volume(&app_k, VOL_STEP); glib::Propagation::Stop }
            Key::Down | Key::KP_Down | Key::j => { adjust_volume(&app_k, -VOL_STEP); glib::Propagation::Stop }
            Key::m => { toggle_mute(&app_k); glib::Propagation::Stop }
            Key::r => {
                if !rec_open_now {
                    set_rec_open(&app_k, true);
                }
                glib::Propagation::Stop
            }
            Key::t => { let op = !app_k.borrow().tabs_open; set_tabs_open(&app_k, op); glib::Propagation::Stop }
            Key::u => {
                let want_open = {
                    let a = app_k.borrow();
                    !a.tuner_open || !a.tuner_hover.pinned
                };
                set_tuner_open(&app_k, want_open);
                glib::Propagation::Stop
            }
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

    let app_dw = app.clone();
    win.connect_default_width_notify(move |_| schedule_reposition_toolbar_dropdowns(&app_dw));
    let app_dh = app.clone();
    win.connect_default_height_notify(move |_| schedule_reposition_toolbar_dropdowns(&app_dh));
    let app_rz = app.clone();
    win.connect_realize(move |w| {
        if let Some(surface) = w.surface() {
            let app_sw = app_rz.clone();
            surface.connect_notify_local(Some("width"), move |_, _| {
                schedule_reposition_toolbar_dropdowns(&app_sw);
            });
            let app_sh = app_rz.clone();
            surface.connect_notify_local(Some("height"), move |_, _| {
                schedule_reposition_toolbar_dropdowns(&app_sh);
            });
        }
    });

    let app_cl = app.clone();
    win.connect_close_request(move |_| {
        flush_prefs_save(&app_cl);
        {
            let mut a = app_cl.borrow_mut();
            a.rec_engine.stop();
            a.rec_preview.stop();
            a.play_metro.stop();
            a.tuner_engine.stop();
            if plan_tuner_close_unmute(&mut a.tuner_muted_bias) {
                if let InstrumentAudioState::Available { id, .. } =
                    crate::instrument_audio::query_bias_audio()
                {
                    let _ = crate::instrument_audio::set_stream_mute(id, false);
                }
            }
            a.stem_runner.cancel();
            if let Some(ref d) = a.stem_dialog {
                d.win.set_visible(false);
            }
            stop_count_in_ui_timer(&mut a);
            a.player.stop_and_close();
            a.main_loop.quit();
        }
        glib::Propagation::Proceed
    });

    // Recording engine event drain -> instant GTK main-thread wakeup via idle_add_once
    let (rtx, rrx) = std::sync::mpsc::channel::<RecEngineEvent>();
    let r_pending = Arc::new(AtomicBool::new(false));
    let app_r = app.clone();
    let r_pending_d = r_pending.clone();
    let r_drain: Rc<dyn Fn()> = Rc::new(move || {
        r_pending_d.store(false, Ordering::Release);
        while let Ok(ev) = rrx.try_recv() {
            handle_rec_event(&app_r, ev);
        }
    });
    REC_DRAIN.with(|s| *s.borrow_mut() = Some(r_drain));
    let r_pending_tx = r_pending;
    let rtx_m = Arc::new(std::sync::Mutex::new(rtx));
    let rec_emit: Arc<dyn Fn(RecEngineEvent) + Send + Sync> = Arc::new(move |ev| {
        if let Ok(g) = rtx_m.lock() {
            let _ = g.send(ev);
        }
        if !r_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = REC_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
    app.borrow_mut().rec_emit = Some(rec_emit);

    // Stem separator event drain -> instant GTK main-thread wakeup via idle_add_once
    let (stx, srx) = std::sync::mpsc::channel::<StemEvent>();
    let s_pending = Arc::new(AtomicBool::new(false));
    let app_s = app.clone();
    let s_pending_d = s_pending.clone();
    let s_drain: Rc<dyn Fn()> = Rc::new(move || {
        s_pending_d.store(false, Ordering::Release);
        while let Ok(ev) = srx.try_recv() {
            handle_stem_event(&app_s, ev);
        }
    });
    STEM_DRAIN.with(|s| *s.borrow_mut() = Some(s_drain));
    let s_pending_tx = s_pending;
    let stx_m = Arc::new(std::sync::Mutex::new(stx));
    let stem_emit: Arc<dyn Fn(StemEvent) + Send + Sync> = Arc::new(move |ev| {
        if let Ok(g) = stx_m.lock() {
            let _ = g.send(ev);
        }
        if !s_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = STEM_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
    app.borrow_mut().stem_emit = Some(stem_emit);

    // Chromatic tuner event drain -> keep latest reading and redraw gauge
    let (ttx, trx) = std::sync::mpsc::channel::<TunerUpdate>();
    let t_pending = Arc::new(AtomicBool::new(false));
    let app_t = app.clone();
    let t_pending_d = t_pending.clone();
    let t_drain: Rc<dyn Fn()> = Rc::new(move || {
        t_pending_d.store(false, Ordering::Release);
        let mut latest = None;
        while let Ok(u) = trx.try_recv() {
            latest = Some(u);
        }
        if let Some(u) = latest {
            let mut a = app_t.borrow_mut();
            if !a.tuner_open {
                return;
            }
            match u {
                TunerUpdate::Reading { pitch, active, level } => {
                    a.tuner_pitch = pitch;
                    a.tuner_active = active;
                    a.tuner_level = level;
                    a.tuner_error = None;
                }
                TunerUpdate::Error(msg) => {
                    a.tuner_error = Some(msg);
                    a.tuner_pitch = None;
                    a.tuner_active = false;
                    a.tuner_level = 0.0;
                }
            }
            if let Some(ref cv) = a.tuner_canvas {
                cv.queue_draw();
            }
        }
    });
    TUNER_DRAIN.with(|s| *s.borrow_mut() = Some(t_drain));
    let t_pending_tx = t_pending;
    let ttx_m = Arc::new(std::sync::Mutex::new(ttx));
    let tuner_emit: Arc<dyn Fn(TunerUpdate) + Send + Sync> = Arc::new(move |u| {
        if let Ok(g) = ttx_m.lock() {
            let _ = g.send(u);
        }
        if !t_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = TUNER_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });
    app.borrow_mut().tuner_emit = Some(tuner_emit);

    // Single-instance control Unix socket IPC (--record forwarding)
    let (itx, irx) = std::sync::mpsc::channel::<RecordLaunchRequest>();
    let i_pending = Arc::new(AtomicBool::new(false));
    let app_i = app.clone();
    let i_pending_d = i_pending.clone();
    let i_drain: Rc<dyn Fn()> = Rc::new(move || {
        i_pending_d.store(false, Ordering::Release);
        while let Ok(req) = irx.try_recv() {
            apply_record_launch_request(&app_i, req);
        }
    });
    IPC_DRAIN.with(|s| *s.borrow_mut() = Some(i_drain));
    let i_pending_tx = i_pending;
    start_ctl_ipc_listener(move |req| {
        let _ = itx.send(req);
        if !i_pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = IPC_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let rec_input_port_shared = app.borrow().rec_input_port_shared.clone();
    crate::bias_audio::start_bias_audio_route_watcher(rec_input_port_shared);

    let app_inst = app.clone();
    let inst_pending_d = inst_pending;
    let inst_drain: Rc<dyn Fn()> = Rc::new(move || {
        inst_pending_d.store(false, Ordering::Release);
        while let Ok(st) = inst_rx.try_recv() {
            let mut a = app_inst.borrow_mut();
            apply_instrument_audio_state(&mut a, st);
        }
    });
    INST_DRAIN.with(|s| *s.borrow_mut() = Some(inst_drain));

    // Background BIAS FX 2 status watcher -> instant GTK main-thread wakeup via idle_add_once.
    enum BiasWatchMsg {
        State(BiasWinState),
        Launching,
        Scene(i32),
    }
    let (tx, rx) = std::sync::mpsc::channel::<BiasWatchMsg>();
    let pending = Arc::new(AtomicBool::new(false));
    let app_w = app.clone();
    let pending_d = pending.clone();
    let drain: Rc<dyn Fn()> = Rc::new(move || {
        pending_d.store(false, Ordering::Release);
        while let Ok(msg) = rx.try_recv() {
            let mut a = app_w.borrow_mut();
            match msg {
                BiasWatchMsg::State(st) => {
                    a.bias_state = st;
                    if st != BiasWinState::Stopped {
                        a.bias_launching = false;
                        if a.active_scene.is_none() {
                            a.active_scene = Some(a.resolve_active_bias_scene());
                        }
                    } else {
                        a.active_scene = None;
                        a.inst_available = false;
                        refresh_instrument_vol_widgets(&mut a);
                    }
                    a.inst_audio.request_refresh();
                    refresh_bias_btn(&a);
                    refresh_scene_btns(&a);
                }
                BiasWatchMsg::Launching => {
                    if a.bias_state == BiasWinState::Stopped {
                        a.bias_launching = true;
                        refresh_bias_btn(&a);
                    }
                }
                BiasWatchMsg::Scene(sc) => {
                    if a.bias_state != BiasWinState::Stopped {
                        if let Some(mapped) = map_footswitch_scene(sc, a.active_preset_set.is_some()) {
                            a.active_scene = Some(mapped);
                            refresh_scene_btns(&a);
                        }
                    }
                }
            }
        }
    });
    WATCH_DRAIN.with(|s| *s.borrow_mut() = Some(drain));

    let tx_watch = tx.clone();
    let pending_tx = pending.clone();
    hypr::start_bias_status_watcher(move |st| {
        let _ = tx_watch.send(BiasWatchMsg::State(st));
        if !pending_tx.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = WATCH_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    let tx_fs = tx.clone();
    let pending_fs = pending.clone();
    crate::midi::start_footswitch_scene_watcher(move |sc| {
        let _ = tx_fs.send(BiasWatchMsg::Scene(sc));
        if !pending_fs.swap(true, Ordering::AcqRel) {
            glib::idle_add_once(|| {
                let cb = WATCH_DRAIN.with(|s| s.borrow().clone());
                if let Some(f) = cb {
                    f();
                }
            });
        }
    });

    if app.borrow().launch_bias_on_start {
        let tx_launch = tx;
        let pending_launch = pending;
        std::thread::spawn(move || {
            if hypr::query_bias_state() == BiasWinState::Stopped && !bias_library::is_bias_process_running() {
                let _ = tx_launch.send(BiasWatchMsg::Launching);
                if !pending_launch.swap(true, Ordering::AcqRel) {
                    glib::idle_add_once(|| {
                        let cb = WATCH_DRAIN.with(|s| s.borrow().clone());
                        if let Some(f) = cb {
                            f();
                        }
                    });
                }
                hypr::launch_bias_fx2();
            }
        });
    }

    // Immediately load last played song (or first playable song) and show window.
    let init_song_opt = {
        let mut a = app.borrow_mut();
        let all_p = BiasLibrary::global().list_presets();
        let list = a.catalog.list_playable_songs(&all_p);
        let target_slug = if !a.last_song.is_empty() && list.iter().any(|s| s.slug == a.last_song) {
            Some(a.last_song.clone())
        } else {
            list.first().map(|s| s.slug.clone())
        };
        target_slug.and_then(|slug| {
            let mut restored_inst = "bass";
            let song_sets = list
                .iter()
                .find(|s| s.slug == slug)
                .map(|s| (s.linked.clone(), s.preset_sets.clone()));
            let mut restored_set = false;
            if !a.last_preset_set_id.is_empty() {
                if let Some((ref linked, ref sets)) = song_sets {
                    if let Some(pset) = sets.iter().find(|s| s.id == a.last_preset_set_id) {
                        let member0_uuid = pset.member_uuids.first().cloned().unwrap_or_default();
                        let member0_bank = linked
                            .get(&pset.instrument)
                            .iter()
                            .find(|p| p.uuid == member0_uuid)
                            .map(|p| p.bank.clone())
                            .unwrap_or_else(|| {
                                if pset.instrument == "guitar" {
                                    "AI Guitar".to_string()
                                } else {
                                    "AI Bass".to_string()
                                }
                            });
                        a.active_preset_set = Some(pset.clone());
                        a.preset_uuid = member0_uuid;
                        a.preset_name = pset.label.clone();
                        a.preset_bank = member0_bank;
                        a.active_preset_linked_slug = slug.clone();
                        restored_inst = if pset.instrument == "guitar" {
                            "guitar"
                        } else {
                            "bass"
                        };
                        restored_set = true;
                    }
                }
            }
            if !restored_set && !a.last_preset_uuid.is_empty() {
                if let Some(p) = all_p.iter().find(|p| p.uuid == a.last_preset_uuid) {
                    let linked_slugs = a.catalog.song_ids_for_preset(&p.name, &p.uuid, &p.bank);
                    if linked_slugs.iter().any(|s| s == &slug) {
                        a.preset_uuid = p.uuid.clone();
                        a.preset_name = p.name.clone();
                        a.preset_bank = p.bank.clone();
                        a.active_preset_linked_slug = slug.clone();
                        restored_inst = song_catalog::infer_instrument_from_bank(&p.bank);
                    }
                }
            }
            if a.bias_state != BiasWinState::Stopped {
                a.active_scene = Some(a.resolve_active_bias_scene());
            }
            a.manual_slug = Some(slug.clone());
            a.catalog.load_song_by_slug(&slug, &all_p, restored_inst)
        })
    };
    if let Some(song) = init_song_opt {
        render_song_info(&app, song, true, false, false);
    }
    if let Some(req) = initial_record {
        apply_record_launch_request(&app, req);
    }
    app.borrow().inst_audio.request_refresh();
    win.present();

    main_loop
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song_catalog::LoopCoord;

    #[test]
    fn test_floating_dropdown_pos_right_aligned_and_clamped() {
        // Alignment rule: left toolbar dropdowns expand right (Start), right ones expand left (End).
        assert_eq!(ToolbarDropdown::Sound.align(), DropdownAlign::Start);
        assert_eq!(ToolbarDropdown::Transpose.align(), DropdownAlign::Start);
        assert_eq!(ToolbarDropdown::BiasSound.align(), DropdownAlign::Start);
        assert_eq!(ToolbarDropdown::Metronome.align(), DropdownAlign::Start);
        assert_eq!(ToolbarDropdown::Tuner.align(), DropdownAlign::Start);
        assert_eq!(ToolbarDropdown::Edit.align(), DropdownAlign::End);
        assert_eq!(ToolbarDropdown::Looper.align(), DropdownAlign::End);

        // Button near right side of an 860x600 window: right edge pins cleanly via margin_end.
        let pos = compute_floating_dropdown_pos(
            750.0, 96.0, 26.0, 30.0, 310, 860, 600, 62, 84, 460, DropdownAlign::End,
        );
        assert_eq!(pos.margin_start, 0);
        assert_eq!(pos.margin_end, 84); // 860 - (750 + 26) = 84
        assert_eq!(pos.margin_top, 130); // 96 + 30 + 4 = 130
        assert_eq!(pos.max_height, 392); // 600 - 130 - 16 - 62 = 392

        // Button flush with right edge: margin_end clamped to edge_pad.
        let clamped_r = compute_floating_dropdown_pos(
            830.0, 96.0, 26.0, 30.0, 310, 860, 600, 62, 84, 460, DropdownAlign::End,
        );
        assert_eq!(clamped_r.margin_start, 0);
        assert_eq!(clamped_r.margin_end, 12);
        assert_eq!(clamped_r.margin_top, 130);
        assert_eq!(clamped_r.max_height, 392);

        // Left-aligned button near left edge: margin_start clamped to edge_pad.
        let clamped_l = compute_floating_dropdown_pos(
            4.0, 96.0, 26.0, 30.0, 220, 860, 600, 0, 84, 320, DropdownAlign::Start,
        );
        assert_eq!(clamped_l.margin_start, 12);
        assert_eq!(clamped_l.margin_end, 0);
        assert_eq!(clamped_l.margin_top, 130);
        assert_eq!(clamped_l.max_height, 320); // capped at max_h

        // End-aligned button near left edge: margin_end clamped so left edge stays >= edge_pad.
        let end_near_left = compute_floating_dropdown_pos(
            20.0, 96.0, 26.0, 30.0, 310, 860, 600, 62, 84, 460, DropdownAlign::End,
        );
        assert_eq!(end_near_left.margin_start, 0);
        assert_eq!(end_near_left.margin_end, 538); // 860 - 310 - 12 = 538

        // Center-aligned button in middle of window.
        let centered = compute_floating_dropdown_pos(
            400.0, 50.0, 30.0, 28.0, 200, 860, 200, 40, 84, 320, DropdownAlign::Center,
        );
        assert_eq!(centered.margin_start, 315); // 400 + 15 - 100 = 315
        assert_eq!(centered.margin_end, 0);
        assert_eq!(centered.margin_top, 82); // 50 + 28 + 4 = 82
        assert_eq!(centered.max_height, 84); // 200 - 82 - 16 - 40 = 62 -> clamped to min_h 84

        // Narrow window barely wider than dropdown: falls back to [0, overlay_w - dropdown_w].
        let narrow = compute_floating_dropdown_pos(
            200.0, 80.0, 26.0, 30.0, 310, 320, 400, 62, 84, 460, DropdownAlign::End,
        );
        assert_eq!(narrow.margin_start, 0);
        assert_eq!(narrow.margin_end, 10);

        // Window narrower than dropdown: margins stay at 0 instead of negative.
        let tiny = compute_floating_dropdown_pos(
            100.0, 0.0, 26.0, 30.0, 310, 250, 400, 62, 84, 460, DropdownAlign::End,
        );
        assert_eq!(tiny.margin_start, 0);
        assert_eq!(tiny.margin_end, 0);
        assert_eq!(tiny.margin_top, 34);
    }

    #[test]
    fn test_resolve_timeline_loop_brackets() {
        let loops = vec![
            SavedLoop {
                id: "l1".to_string(),
                label: "Bars 1–4".to_string(),
                start_s: 0.0,
                end_s: 8.0,
                start_coord: Some(LoopCoord { bar: 1, pass: 1, beat: 1 }),
                end_coord: Some(LoopCoord { bar: 4, pass: 1, beat: 4 }),
            },
            SavedLoop {
                id: "l2".to_string(),
                label: "Bars 9–12".to_string(),
                start_s: 16.0,
                end_s: 24.0,
                start_coord: None,
                end_coord: None,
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
        let on_shifted = resolve_timeline_loop_brackets(true, &loops, Some("l1"), Some(&shifted_grid));
        assert_eq!(on_shifted.active, Some((1.5, 9.5)));
        assert_eq!(on_shifted.inactive, vec![(16.0, 24.0)]);
    }

    #[test]
    fn test_plan_song_tabs_load_cache_and_retry_behavior() {
        let key_v1 = ("schism".to_string(), PathBuf::from("/tmp/schism.gp5"), Some(100));
        let key_v2 = ("schism".to_string(), PathBuf::from("/tmp/schism.gp5"), Some(200));
        let other_song = ("lateralus".to_string(), PathBuf::from("/tmp/lat.gp5"), Some(100));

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
            start_coord: Some(LoopCoord { bar: 1, pass: 1, beat: 1 }),
            end_coord: Some(LoopCoord { bar: 4, pass: 1, beat: 4 }),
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
        let (start_s, bounds) =
            resolve_count_in_start(0.5, Some(&saved), Some(&shifted_grid));
        assert_eq!(start_s, 2.25);
        assert_eq!(bounds, Some((2.25, 10.25)));

        // Without a selected saved Loop, keep the caller's fallback start_s.
        let (fallback_s, no_bounds) = resolve_count_in_start(7.5, None, Some(&shifted_grid));
        assert_eq!(fallback_s, 7.5);
        assert_eq!(no_bounds, None);
    }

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

    #[test]
    fn test_compute_nudged_loop_preserves_coords_on_tabs_grid() {
        // Mixed-meter grid shifted by +1.0s offset (e.g. after a Sync Anchor or offset update)
        let grid = mk_test_tabs_grid(
            &[
                (1, 4, 4, 1.0, 3.0),   // 4 beats @ 0.5s
                (2, 5, 8, 3.0, 4.25),  // 5 beats @ 0.25s
            ],
            5.0,
        );
        // Saved loop has stale unshifted start_s/end_s, but valid bar/beat coords for Bar 1 beat 1 – Bar 2 beat 2
        let cur = SavedLoop {
            id: "l1".to_string(),
            label: "Bar 1.1 – 2.2".to_string(),
            start_s: 0.0,
            end_s: 2.5,
            start_coord: Some(LoopCoord { bar: 1, pass: 1, beat: 1 }),
            end_coord: Some(LoopCoord { bar: 2, pass: 1, beat: 2 }),
        };

        // Nudging end +1 beat steps from Bar 2 beat 2 -> Bar 2 beat 3 on the shifted 5/8 bar
        let nudged_end = compute_nudged_loop(&cur, &grid, false, 1).expect("nudged end");
        assert!((nudged_end.start_s - 1.0).abs() < 1e-6);
        assert!((nudged_end.end_s - 3.75).abs() < 1e-6);
        assert_eq!(
            nudged_end.start_coord,
            Some(LoopCoord { bar: 1, pass: 1, beat: 1 })
        );
        assert_eq!(
            nudged_end.end_coord,
            Some(LoopCoord { bar: 2, pass: 1, beat: 3 })
        );

        // Nudging start +1 beat steps from Bar 1 beat 1 -> Bar 1 beat 2 preserving coords
        let nudged_start = compute_nudged_loop(&nudged_end, &grid, true, 1).expect("nudged start");
        assert!((nudged_start.start_s - 1.5).abs() < 1e-6);
        assert!((nudged_start.end_s - 3.75).abs() < 1e-6);
        assert_eq!(
            nudged_start.start_coord,
            Some(LoopCoord { bar: 1, pass: 1, beat: 2 })
        );
        assert_eq!(
            nudged_start.end_coord,
            Some(LoopCoord { bar: 2, pass: 1, beat: 3 })
        );

        // Fallback drum-onset/default grid continues to work without coords
        let fallback_beats = metronome::build_beat_schedule(None, &[], 0, 120.0, 4.0);
        let fallback_grid = metronome::build_beat_grid_from_beats(&fallback_beats, 4.0);
        let fb_loop = SavedLoop {
            id: "fb1".to_string(),
            label: "0:00 – 0:02".to_string(),
            start_s: 0.0,
            end_s: 2.0,
            start_coord: None,
            end_coord: None,
        };
        let fb_nudged = compute_nudged_loop(&fb_loop, &fallback_grid, false, 1).expect("fb nudge");
        assert!((fb_nudged.end_s - 2.5).abs() < 1e-6);
        assert_eq!(fb_nudged.start_coord, None);
        assert_eq!(fb_nudged.end_coord, None);
    }

    #[test]
    fn test_should_wrap_loop_count_in() {
        let la = 10.0;
        let lb = 20.0;

        // Seeking past lb (prev_pos cleared to None) must NOT snap back into Count-In
        assert!(!should_wrap_loop_count_in(None, lb + 5.0, lb + 5.0, true, true, la, lb));
        assert!(!should_wrap_loop_count_in(None, lb + 0.1, lb + 0.1, true, true, la, lb));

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
        assert_eq!(armed_loop_check_pos(true, true, Some((10.0, 10.2))), Some(10.0));
        assert_eq!(armed_loop_check_pos(false, true, Some((10.0, 20.0))), None);
        assert_eq!(armed_loop_check_pos(true, false, Some((10.0, 20.0))), None);
        assert_eq!(armed_loop_check_pos(true, true, None), None);
    }

    #[test]
    fn test_hover_dropdown_state_lifecycle() {
        // Hover enter -> hover leave -> timer fires -> closes
        let mut st = HoverDropdownState::default();
        assert!(st.on_hover_enter_btn(false));
        assert!(st.open && !st.pinned);
        assert!(st.on_hover_leave_btn());
        assert!(st.on_hover_timer_fire());
        assert!(!st.open);

        // Hover enter -> move into drawer -> timer does not close -> leave drawer -> closes
        let mut st = HoverDropdownState::default();
        assert!(st.on_hover_enter_btn(false));
        assert!(st.on_hover_leave_btn());
        st.on_hover_enter_drawer();
        assert!(!st.on_hover_timer_fire());
        assert!(st.open);
        assert!(st.on_hover_leave_drawer());
        assert!(st.on_hover_timer_fire());
        assert!(!st.open);

        // Hover enter -> click (pins) -> hover leave -> stays open -> click again -> unpins & closes
        let mut st = HoverDropdownState::default();
        assert!(st.on_hover_enter_btn(false));
        assert!(st.on_click_toggle_pin());
        assert!(st.open && st.pinned);
        assert!(!st.on_hover_leave_btn());
        assert!(!st.on_hover_timer_fire());
        assert!(st.open && st.pinned);
        assert!(!st.on_click_toggle_pin());
        assert!(!st.open && !st.pinned);

        // Blocked by another pinned dropdown -> hover enter does not open; click still pins
        let mut st = HoverDropdownState::default();
        assert!(!st.on_hover_enter_btn(true));
        assert!(!st.open);
        assert!(st.on_click_toggle_pin());
        assert!(st.open && st.pinned);
        st.force_close();
        assert!(!st.open && !st.pinned && !st.btn_hovered && !st.drawer_hovered);
    }

    #[test]
    fn test_tuner_auto_mute_preserves_prior_state() {
        // BIAS available & unmuted before tuning -> mutes on open, unmutes once on close
        let (mut remember, send_mute) = plan_tuner_open_mute(true, false);
        assert!(remember);
        assert!(send_mute);
        assert!(plan_tuner_close_unmute(&mut remember));
        assert!(!remember);
        assert!(!plan_tuner_close_unmute(&mut remember));

        // BIAS available & already muted before tuning -> stays muted on close
        let (mut remember, send_mute) = plan_tuner_open_mute(true, true);
        assert!(!remember);
        assert!(!send_mute);
        assert!(!plan_tuner_close_unmute(&mut remember));

        // BIAS unavailable -> neither mutes nor unmutes
        let (mut remember, send_mute) = plan_tuner_open_mute(false, false);
        assert!(!remember);
        assert!(!send_mute);
        assert!(!plan_tuner_close_unmute(&mut remember));
    }

    #[test]
    fn test_tuner_recording_guard_blocks_activation() {
        assert!(!can_open_tuner(true));
        assert!(can_open_tuner(false));
    }

    #[test]
    fn test_tuner_async_mute_respects_open_state_and_preserves_prior_mute() {
        // Refresh arrives after tuner already closed -> never mutes or sets remember flag.
        let mut remember = false;
        assert!(!plan_tuner_open_async_mute(false, false, &mut remember));
        assert!(!remember);

        // Open, BIAS available and unmuted -> mutes and remembers to unmute on close.
        let mut remember = false;
        assert!(plan_tuner_open_async_mute(true, false, &mut remember));
        assert!(remember);

        // Follow-up refresh arrives while tuner is open and stream is now muted -> keeps remember=true.
        assert!(!plan_tuner_open_async_mute(true, true, &mut remember));
        assert!(remember);
        assert!(plan_tuner_close_unmute(&mut remember));
        assert!(!remember);

        // Open, BIAS was already muted externally -> neither mutes nor sets remember=true.
        let mut remember = false;
        assert!(!plan_tuner_open_async_mute(true, true, &mut remember));
        assert!(!remember);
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
    fn test_format_transpose_semitones_signed_and_clamped() {
        assert_eq!(format_transpose_semitones(0), "0");
        assert_eq!(format_transpose_semitones(3), "+3");
        assert_eq!(format_transpose_semitones(-2), "-2");
        assert_eq!(format_transpose_semitones(12), "+12");
        assert_eq!(format_transpose_semitones(-12), "-12");
        assert_eq!(format_transpose_semitones(20), "+12");
        assert_eq!(format_transpose_semitones(-20), "-12");
    }

    #[test]
    fn test_parse_transpose_input_whitespace_clamp_and_invalid() {
        assert_eq!(parse_transpose_input("0"), Some(0));
        assert_eq!(parse_transpose_input("+0"), Some(0));
        assert_eq!(parse_transpose_input("-0"), Some(0));
        assert_eq!(parse_transpose_input("3"), Some(3));
        assert_eq!(parse_transpose_input("+3"), Some(3));
        assert_eq!(parse_transpose_input("-2"), Some(-2));
        assert_eq!(parse_transpose_input("  +4  "), Some(4));
        assert_eq!(parse_transpose_input("\t -5 \n"), Some(-5));
        assert_eq!(parse_transpose_input("12"), Some(12));
        assert_eq!(parse_transpose_input("-12"), Some(-12));
        assert_eq!(parse_transpose_input("20"), Some(12));
        assert_eq!(parse_transpose_input("-25"), Some(-12));
        assert_eq!(parse_transpose_input(""), None);
        assert_eq!(parse_transpose_input("   "), None);
        assert_eq!(parse_transpose_input("+"), None);
        assert_eq!(parse_transpose_input("-"), None);
        assert_eq!(parse_transpose_input("+ 3"), None);
        assert_eq!(parse_transpose_input("--2"), None);
        assert_eq!(parse_transpose_input("1.5"), None);
        assert_eq!(parse_transpose_input("abc"), None);
        assert_eq!(parse_transpose_input("2 semitones"), None);
        assert_eq!(parse_transpose_input("999999999999"), None);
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
                assert_ne!(ci, scene_color(j), "scene {i} and {j} share identical color");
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
        assert_eq!(ToolbarDropdown::Edit.align(), DropdownAlign::End);
        assert_eq!(edit_dropdown_extra_h(1, false), 100);
        assert_eq!(edit_dropdown_extra_h(2, false), 130);
        assert_eq!(edit_dropdown_extra_h(3, false), 160);
        assert_eq!(edit_dropdown_extra_h(4, false), 190);
        // Clamped defensively
        assert_eq!(edit_dropdown_extra_h(0, false), 100);
        assert_eq!(edit_dropdown_extra_h(8, false), 190);

        let pos = compute_floating_dropdown_pos(
            750.0, 96.0, 26.0, 30.0, EDIT_DROPDOWN_W, 860, 600,
            edit_dropdown_extra_h(4, false) - 38, EDIT_DROPDOWN_MIN_H, EDIT_DROPDOWN_MAX_H,
            ToolbarDropdown::Edit.align(),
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
        let non_empty = vec![Marker { time: 0.0, scene: 1, label: "Intro".to_string() }];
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
                Marker { time: 0.0, scene: 1, label: "Default 1".to_string() },
                Marker { time: 20.0, scene: 2, label: "Default 2".to_string() },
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
                Marker { time: 0.0, scene: 1, label: "Intro".to_string() },
                Marker { time: 30.0, scene: 5, label: "Verse P2".to_string() },
                Marker { time: 60.0, scene: 8, label: "Outro P2".to_string() },
            ]),
            origin: song_catalog::PresetSetOrigin::AutoGrouped,
        };
        let tmp = std::env::temp_dir().join(format!(
            "bias_scene_guide_rec_seed_input_{}",
            std::process::id()
        ));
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
        assert_eq!(loops.iter().map(|l| l.num).collect::<Vec<_>>(), vec![1, 5, 8]);
        assert_eq!(loops[1].name, "Verse P2");
        assert_eq!(loops[2].name, "Outro P2");
        assert!(!tmp.exists(), "opening a lazily seeded session must not create dir");

        // Mismatched instrument falls back to song default timeline markers
        let gtr_seed = build_rec_seed_input(&song, Some(&active_set), "guitar", &[], None, Some(4), Some(tmp));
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
    fn test_rec_hotkeys_seed_cap_and_pill_meta() {
        // Record-mode hotkeys 1..=9, 0, -, = map to indices 0..=11 gated by slot_count
        assert_eq!(rec_hotkey_to_slot_idx(Key::_1, 4), Some(0));
        assert_eq!(rec_hotkey_to_slot_idx(Key::_5, 4), None);
        assert_eq!(rec_hotkey_to_slot_idx(Key::_5, 8), Some(4));
        assert_eq!(rec_hotkey_to_slot_idx(Key::_0, 10), Some(9));
        assert_eq!(rec_hotkey_to_slot_idx(Key::minus, 10), None);
        assert_eq!(rec_hotkey_to_slot_idx(Key::minus, 12), Some(10));
        assert_eq!(rec_hotkey_to_slot_idx(Key::equal, 16), Some(11));
        assert_eq!(rec_hotkey_to_slot_idx(Key::q, 16), None);

        // Seed cap respects active setup when selected, otherwise allows full 1..=16
        assert_eq!(rec_seed_max_scenes(false, "", 4), None);
        assert_eq!(rec_seed_max_scenes(false, "uuid-1", 4), Some(4));
        assert_eq!(rec_seed_max_scenes(true, "uuid-1", 12), Some(12));

        let mk_loop = |num: i32, target_scene: i32, name: &str| rec_store::RecordingLoop {
            key: format!("scene_{:02}", num),
            num,
            target_scene,
            name: name.to_string(),
            backing_wav: None,
            song_start_s: Some(0.0),
            duration_s: 12.0,
            recording_start_s: 2.0,
            bpm: 110.0,
            default_recording_start_s: 2.0,
            default_bpm: 110.0,
            count_in_beats: 4,
            persisted: false,
        };
        let loops = vec![mk_loop(1, 1, "Intro"), mk_loop(2, 2, "Verse A"), mk_loop(5, 2, "Verse B")];
        let badges = rec_store::loop_badges(&loops);

        let empty_meta = build_rec_pill_meta(&loops, 0, false, false, &badges[0]);
        assert_eq!(empty_meta.label, "S1");
        assert!(empty_meta.is_empty);
        assert!(!empty_meta.is_done);
        assert_eq!(empty_meta.group_css_class, None);
        assert!(empty_meta.tooltip.contains("skipped"));

        let grp_done = build_rec_pill_meta(&loops, 1, true, true, &badges[1]);
        assert_eq!(grp_done.label, "2a ✓");
        assert!(!grp_done.is_empty);
        assert!(grp_done.is_done);
        assert_eq!(grp_done.group_css_class.as_deref(), Some("rec-slot-grp-2"));
        assert!(grp_done.tooltip.contains("Scene 2"));
        assert!(grp_done.tooltip.contains("2a"));
        assert!(grp_done.tooltip.contains("loop 2"));

        let grp_empty = build_rec_pill_meta(&loops, 2, false, false, &badges[2]);
        assert_eq!(grp_empty.label, "2b");
        assert!(grp_empty.is_empty);
        assert_eq!(grp_empty.group_css_class.as_deref(), Some("rec-slot-grp-2"));
        assert!(grp_empty.tooltip.contains("Scene 2"));
        assert!(grp_empty.tooltip.contains("skipped"));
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
        let default_bass = vec![Marker { time: 0.0, scene: 1, label: "BassDef".to_string() }];
        let default_gtr = vec![Marker { time: 0.0, scene: 2, label: "GtrDef".to_string() }];
        let override_bass = vec![Marker { time: 0.0, scene: 6, label: "BassOvr".to_string() }];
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
        assert_eq!(resolve_active_timeline_markers(&song, Some(&pset), "bass"), override_bass);
        assert_eq!(resolve_active_timeline_markers(&song, Some(&pset), "guitar"), default_gtr);
        assert_eq!(resolve_active_timeline_markers(&song, None, "bass"), default_bass);

        // Edit dropdown stays right-aligned (DropdownAlign::End) at expanded multi-Preset heights with set bar
        let extra_with_bar = edit_dropdown_extra_h(4, true);
        assert!(extra_with_bar > edit_dropdown_extra_h(4, false));
        let pos = compute_floating_dropdown_pos(
            750.0,
            96.0,
            26.0,
            30.0,
            EDIT_DROPDOWN_W,
            860,
            600,
            extra_with_bar,
            EDIT_DROPDOWN_MIN_H,
            EDIT_DROPDOWN_MAX_H,
            ToolbarDropdown::Edit.align(),
        );
        assert_eq!(ToolbarDropdown::Edit.align(), DropdownAlign::End);
        assert_eq!(pos.margin_start, 0);
        assert_eq!(pos.margin_end, 84);
        assert!(pos.max_height >= EDIT_DROPDOWN_MIN_H);
        assert!(pos.max_height <= EDIT_DROPDOWN_MAX_H);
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
