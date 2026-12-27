//! THROWAWAY UI PROTOTYPE for #53 — do not merge into main.
//!
//! Three structurally different variants of the Recall Buffer status pill and
//! trim/export popover, switchable via the floating bottom bar or ←/→ keys,
//! mounted inside the real GTK4 Play-mode card shell.

use crate::icons;
use crate::song_catalog::ALL_TRACK_MODES;
use crate::toolbar_dropdowns::{compute_floating_dropdown_pos, DropdownAlign};
use crate::util::fmt_time;
use gtk4::cairo::{Context, LineCap, LineJoin};
use gtk4::gdk::{self, Key, ModifierType};
use gtk4::glib::{self, ControlFlow};
use gtk4::prelude::*;
use gtk4::{
    Align, Button, CenterBox, CssProvider, DrawingArea, Entry, EventControllerKey, GestureClick,
    GestureDrag, Label, Orientation, Overlay, ProgressBar, PropagationPhase, Text, Widget, Window,
};
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

const MAX_BUFFER_S: f64 = 300.0;
const INITIAL_BUFFER_S: f64 = 252.0; // 4:12
const MIN_TRIM_LEN_S: f64 = 1.0;

const AMBER: (f64, f64, f64) = (0.918, 0.620, 0.141);
const GREEN: (f64, f64, f64) = (0.24, 0.78, 0.46);
const RED: (f64, f64, f64) = (0.92, 0.34, 0.32);
const CYAN: (f64, f64, f64) = (0.36, 0.74, 0.72);
const MUTED: (f64, f64, f64) = (0.55, 0.55, 0.55);

const PROTO_CSS: &str = r#"
.proto-body-placeholder {
    background: #141414;
    border: 1px solid #262626;
    border-radius: 10px;
    padding: 16px;
}
.proto-body-hint {
    font: 600 12px sans-serif;
    color: #555555;
}
.proto-harness {
    background: #151518;
    border: 1px dashed #4a4a55;
    border-radius: 10px;
    padding: 10px 12px;
}
.proto-harness-title {
    font: 700 10px monospace;
    color: #f6b84a;
    letter-spacing: 0.8px;
}
.proto-chip {
    background: #232328;
    color: #cfcfcf;
    border: 1px solid #35353e;
    border-radius: 6px;
    font: 600 11px sans-serif;
    min-height: 24px;
    padding: 0 9px;
}
.proto-chip:hover {
    background: #303038;
    color: #ffffff;
}
.proto-chip.proto-chip-on {
    background: #ea9e24;
    border-color: #ea9e24;
    color: #141414;
}
.proto-chip.proto-chip-red {
    background: rgba(235, 87, 82, 0.20);
    border-color: rgba(235, 87, 82, 0.65);
    color: #f28480;
}
.proto-state-box {
    background: #0f0f12;
    border: 1px solid #282830;
    border-radius: 6px;
    padding: 6px 10px;
}
.proto-state-lbl {
    font: 11px monospace;
    color: #a8b0be;
}
.proto-switcher {
    background: rgba(28, 28, 34, 0.96);
    border: 1px solid #ea9e24;
    border-radius: 99px;
    padding: 4px 10px;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.78);
}
.proto-sw-btn {
    background: #2c2c34;
    color: #f0f0f0;
    border-radius: 99px;
    font: 700 13px sans-serif;
    min-width: 28px;
    min-height: 26px;
    padding: 0;
}
.proto-sw-btn:hover {
    background: #ea9e24;
    color: #141414;
}
.proto-sw-lbl {
    font: 700 12px sans-serif;
    color: #efefef;
    padding: 0 8px;
}

/* Recall Buffer pills */
.recall-pill {
    background: #242424;
    color: #d0d0d0;
    border: 1px solid #383838;
    border-radius: 99px;
    font: 700 11px monospace;
    min-height: 28px;
    padding: 0 10px;
}
.recall-pill:hover {
    background: #303030;
    color: #ffffff;
}
.recall-pill.recall-pill-open {
    border-color: #ea9e24;
    background: rgba(234, 158, 36, 0.16);
    color: #f6b84a;
}
.recall-pill.recall-pill-paused {
    color: #9e9e9e;
    border-color: #343434;
}
.recall-pill.recall-pill-bias-off {
    background: rgba(235, 87, 82, 0.12);
    border-color: rgba(235, 87, 82, 0.45);
    color: #f08a86;
}
.recall-pill-compact {
    background: #2c2c2c;
    color: #cfcfcf;
    border: 1px solid transparent;
    border-radius: 8px;
    min-width: 30px;
    min-height: 30px;
    padding: 0 6px;
}
.recall-pill-compact:hover {
    background: #383838;
    color: #ffffff;
}
.recall-pill-compact.recall-pill-open {
    background: #ea9e24;
    color: #141414;
}
.recall-pill-compact.recall-pill-bias-off {
    border-color: rgba(235, 87, 82, 0.65);
    background: rgba(235, 87, 82, 0.14);
}
.recall-meter-pill {
    background: #222222;
    border: 1px solid #353535;
    border-radius: 8px;
    min-height: 30px;
    padding: 0 7px;
}
.recall-meter-pill:hover {
    background: #2e2e2e;
}
.recall-meter-pill.recall-pill-open {
    border-color: #ea9e24;
    background: rgba(234, 158, 36, 0.18);
}
.recall-meter-pill.recall-pill-bias-off {
    border-color: rgba(235, 87, 82, 0.55);
    background: rgba(235, 87, 82, 0.12);
}

/* Recall Buffer popovers */
.recall-popover {
    background: #1c1c1e;
    border: 1px solid #444448;
    border-radius: 10px;
    padding: 10px 12px;
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.72);
}
.recall-title {
    font: 700 12px sans-serif;
    color: #efefef;
}
.recall-meta {
    font: 600 10px monospace;
    color: #909098;
}
.recall-frozen-badge {
    background: rgba(92, 189, 184, 0.18);
    color: #7cd6d1;
    border: 1px solid rgba(92, 189, 184, 0.45);
    border-radius: 4px;
    font: 700 9px monospace;
    padding: 1px 5px;
}
.recall-live-badge {
    background: rgba(234, 158, 36, 0.18);
    color: #f6b84a;
    border: 1px solid rgba(234, 158, 36, 0.45);
    border-radius: 4px;
    font: 700 9px monospace;
    padding: 1px 5px;
}
.recall-bias-banner {
    background: rgba(235, 87, 82, 0.14);
    border: 1px solid rgba(235, 87, 82, 0.45);
    border-radius: 7px;
    padding: 6px 8px;
}
.recall-bias-banner-lbl {
    font: 600 11px sans-serif;
    color: #f49b97;
}
.recall-action-btn {
    background: #2b2b2f;
    color: #d8d8d8;
    border: 1px solid #3c3c42;
    border-radius: 6px;
    font: 600 11px sans-serif;
    min-height: 26px;
    padding: 0 9px;
}
.recall-action-btn:hover {
    background: #38383e;
    color: #ffffff;
}
.recall-action-btn:disabled {
    opacity: 0.4;
}
.recall-action-btn.playing {
    background: #5cbdb8;
    border-color: #5cbdb8;
    color: #141414;
}
.recall-action-btn.chip-on {
    background: rgba(234, 158, 36, 0.22);
    border-color: #ea9e24;
    color: #f6b84a;
}
.recall-export-btn {
    background: #ea9e24;
    color: #141414;
    border-radius: 6px;
    font: 700 11px sans-serif;
    min-height: 26px;
    padding: 0 11px;
}
.recall-export-btn:hover {
    background: #f2ad3c;
}
.recall-export-btn:disabled {
    background: #2c2c2c;
    color: #666666;
}
.recall-entry {
    background: #141416;
    color: #efefef;
    border: 1px solid #36363c;
    border-radius: 6px;
    font: 600 11px monospace;
    min-height: 26px;
    padding: 0 7px;
    caret-color: #ea9e24;
}
.recall-entry:focus-within {
    border-color: #ea9e24;
}
.recall-wave-box {
    background: #121214;
    border: 1px solid #2b2b30;
    border-radius: 6px;
}
.recall-toast {
    font: 600 10px monospace;
    color: #67d694;
}
.recall-progress trough {
    background: #26262a;
    border-radius: 4px;
    min-height: 6px;
}
.recall-progress progress {
    background: #ea9e24;
    border-radius: 4px;
    min-height: 6px;
}
.recall-progress.paused progress {
    background: #707078;
}
.recall-progress.bias-off progress {
    background: #eb5752;
}
.recall-phrase-card {
    background: #222226;
    border: 1px solid #323238;
    border-radius: 6px;
    padding: 4px 8px;
    font: 600 10px monospace;
    color: #cfcfcf;
    min-height: 26px;
}
.recall-phrase-card:hover {
    background: #2d2d33;
    color: #ffffff;
}
.recall-phrase-card.phrase-on {
    background: rgba(234, 158, 36, 0.20);
    border-color: #ea9e24;
    color: #f6b84a;
}
.recall-export-card {
    background: #161619;
    border: 1px solid #2c2c32;
    border-radius: 7px;
    padding: 7px 9px;
}
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    A,
    B,
    C,
}

impl Variant {
    fn from_arg(arg: Option<&str>) -> Self {
        match arg.map(|s| s.trim().to_ascii_uppercase()).as_deref() {
            Some("B") => Variant::B,
            Some("C") => Variant::C,
            _ => Variant::A,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Variant::A => "A",
            Variant::B => "B",
            Variant::C => "C",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Variant::A => "A · Header Pill + Wide Trim Sheet",
            Variant::B => "B · Right Toolbar (End) + Quick-Grab Drawer",
            Variant::C => "C · Left BIAS-Adjacent (Start) + Phrase Inspector",
        }
    }

    fn anchor_desc(self) -> &'static str {
        match self {
            Variant::A => "Header start slot",
            Variant::B => "Row 4 right_ctrls (Loop | [Recall] | Tabs)",
            Variant::C => "Row 4 left_ctrls (BIAS | [Recall] | Metro)",
        }
    }

    fn align(self) -> DropdownAlign {
        match self {
            Variant::A => DropdownAlign::Start,
            Variant::B => DropdownAlign::End,
            Variant::C => DropdownAlign::Start,
        }
    }

    fn popover_width(self) -> i32 {
        match self {
            Variant::A => 480,
            Variant::B => 376,
            Variant::C => 432,
        }
    }

    fn next(self) -> Self {
        match self {
            Variant::A => Variant::B,
            Variant::B => Variant::C,
            Variant::C => Variant::A,
        }
    }

    fn prev(self) -> Self {
        match self {
            Variant::A => Variant::C,
            Variant::B => Variant::A,
            Variant::C => Variant::B,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureState {
    Capturing,
    SilencePaused,
    BiasStopped,
    Empty,
}

impl CaptureState {
    fn label(self) -> &'static str {
        match self {
            CaptureState::Capturing => "Capturing",
            CaptureState::SilencePaused => "Silence Paused",
            CaptureState::BiasStopped => "BIAS FX 2 Stopped",
            CaptureState::Empty => "Empty",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportFormat {
    Flac,
    Wav,
}

impl ExportFormat {
    fn ext(self) -> &'static str {
        match self {
            ExportFormat::Flac => "flac",
            ExportFormat::Wav => "wav",
        }
    }

    fn label(self) -> &'static str {
        match self {
            ExportFormat::Flac => "FLAC",
            ExportFormat::Wav => "WAV",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Phrase {
    idx: usize,
    start: f64,
    end: f64,
}

const DEFAULT_PHRASES: [Phrase; 4] = [
    Phrase { idx: 1, start: 14.0, end: 46.0 },
    Phrase { idx: 2, start: 65.0, end: 112.0 },
    Phrase { idx: 3, start: 148.0, end: 182.0 },
    Phrase { idx: 4, start: 214.0, end: 252.0 },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    None,
    StartHandle,
    EndHandle,
    RangeBody,
}

struct ProtoState {
    variant: Variant,
    popover_open: bool,
    capture: CaptureState,
    manual_paused: bool,
    /// Current rolling buffer length (in seconds)
    buffer_s: f64,
    /// Frozen snapshot length when popover is open
    snapshot_s: f64,
    snapshot_frozen: bool,
    /// Trim window in seconds within `0..=effective_dur()`
    trim_start: f64,
    trim_end: f64,
    /// Audition state
    auditioning: bool,
    audition_loop: bool,
    playhead_s: f64,
    /// Export config & toast
    format: ExportFormat,
    filename: String,
    last_export: Option<String>,
    toast: Option<(String, u32)>, // (message, remaining ticks)
    /// Waveform peaks (synthetic stereo-like L/R envelope, 1 bin per 0.5s up to 300s = 600 bins)
    peaks_l: Vec<f32>,
    peaks_r: Vec<f32>,
    phrases: Vec<Phrase>,
    /// Animation / layout tracking
    tick_phase: f64,
    card_w: i32,
    last_pos: (i32, i32, i32), // (margin_start, margin_end, margin_top)
    /// Drag state for waveform widgets
    drag_mode: DragMode,
    drag_anchor_s: f64,
    drag_orig_start: f64,
    drag_orig_end: f64,
}

impl ProtoState {
    fn new(variant: Variant) -> Self {
        let (peaks_l, peaks_r) = build_synthetic_peaks(INITIAL_BUFFER_S);
        Self {
            variant,
            popover_open: true,
            capture: CaptureState::Capturing,
            manual_paused: false,
            buffer_s: INITIAL_BUFFER_S,
            snapshot_s: INITIAL_BUFFER_S,
            snapshot_frozen: true,
            trim_start: 214.0,
            trim_end: 252.0,
            auditioning: false,
            audition_loop: false,
            playhead_s: 214.0,
            format: ExportFormat::Flac,
            filename: "pneuma-riff-2026-12-27_1938".to_string(),
            last_export: None,
            toast: None,
            peaks_l,
            peaks_r,
            phrases: DEFAULT_PHRASES.to_vec(),
            tick_phase: 0.0,
            card_w: 1040,
            last_pos: (0, 0, 0),
            drag_mode: DragMode::None,
            drag_anchor_s: 0.0,
            drag_orig_start: 214.0,
            drag_orig_end: 252.0,
        }
    }

    fn effective_dur(&self) -> f64 {
        if self.capture == CaptureState::Empty {
            0.0
        } else if self.snapshot_frozen {
            self.snapshot_s
        } else {
            self.buffer_s
        }
    }

    fn behind_delta_s(&self) -> f64 {
        if self.snapshot_frozen {
            (self.buffer_s - self.snapshot_s).max(0.0)
        } else {
            0.0
        }
    }

    fn clamp_trim(&mut self) {
        let dur = self.effective_dur();
        if dur <= 0.1 {
            self.trim_start = 0.0;
            self.trim_end = 0.0;
            self.playhead_s = 0.0;
            return;
        }
        let max_start = (dur - MIN_TRIM_LEN_S).max(0.0);
        self.trim_start = self.trim_start.clamp(0.0, max_start);
        self.trim_end = self.trim_end.clamp((self.trim_start + MIN_TRIM_LEN_S).min(dur), dur);
        self.playhead_s = self.playhead_s.clamp(self.trim_start, self.trim_end);
    }

    fn open_popover(&mut self) {
        self.popover_open = true;
        self.snapshot_s = self.buffer_s;
        self.snapshot_frozen = self.capture != CaptureState::Empty;
        self.clamp_trim();
    }

    fn close_popover(&mut self) {
        self.popover_open = false;
        self.snapshot_frozen = false;
        self.auditioning = false;
    }

    fn add_riff(&mut self) {
        let add = 12.0;
        if self.capture == CaptureState::Empty {
            self.capture = CaptureState::Capturing;
            self.buffer_s = add;
            self.phrases = vec![Phrase { idx: 1, start: 0.0, end: add }];
        } else {
            let old = self.buffer_s;
            let new_len = (old + add).min(MAX_BUFFER_S);
            let shifted = (old + add) - new_len;
            self.buffer_s = new_len;
            if shifted > 0.0 {
                for p in &mut self.phrases {
                    p.start = (p.start - shifted).max(0.0);
                    p.end = (p.end - shifted).max(0.0);
                }
                self.phrases.retain(|p| p.end > p.start + 0.5);
            }
            let start = (new_len - add).max(0.0);
            let next_idx = self.phrases.last().map(|p| p.idx + 1).unwrap_or(1);
            self.phrases.push(Phrase { idx: next_idx, start, end: new_len });
            if !self.snapshot_frozen {
                self.snapshot_s = new_len;
                self.trim_start = start;
                self.trim_end = new_len;
                self.playhead_s = start;
            }
        }
        let (pl, pr) = build_synthetic_peaks_with_phrases(self.buffer_s, &self.phrases);
        self.peaks_l = pl;
        self.peaks_r = pr;
    }

    fn reset(&mut self) {
        let v = self.variant;
        let open = self.popover_open;
        let w = self.card_w;
        *self = Self::new(v);
        self.popover_open = open;
        self.snapshot_frozen = open;
        self.card_w = w;
    }
}

fn build_synthetic_peaks(dur_s: f64) -> (Vec<f32>, Vec<f32>) {
    build_synthetic_peaks_with_phrases(dur_s, &DEFAULT_PHRASES)
}

fn build_synthetic_peaks_with_phrases(dur_s: f64, phrases: &[Phrase]) -> (Vec<f32>, Vec<f32>) {
    let bins = ((dur_s * 2.0).round() as usize).clamp(0, 600);
    let mut l = Vec::with_capacity(bins);
    let mut r = Vec::with_capacity(bins);
    for i in 0..bins {
        let t = i as f64 * 0.5;
        let in_phrase = phrases.iter().find(|p| t >= p.start && t <= p.end);
        if let Some(p) = in_phrase {
            let local = t - p.start;
            let len = (p.end - p.start).max(1.0);
            let env = (local / 1.2).min(1.0) * ((len - local) / 1.8).min(1.0);
            let riff = 0.55 + 0.35 * (local * 1.9 + p.idx as f64).sin().abs()
                + 0.12 * (local * 6.3).cos();
            let stereo = 0.08 * (local * 2.7).sin();
            let lv = (env * riff + stereo).clamp(0.08, 0.96) as f32;
            let rv = (env * riff - stereo).clamp(0.08, 0.96) as f32;
            l.push(lv);
            r.push(rv);
        } else {
            // Very low noise floor during silence
            let floor = 0.025 + 0.01 * (t * 3.1).sin().abs();
            l.push(floor as f32);
            r.push((floor * 0.9) as f32);
        }
    }
    (l, r)
}

fn fmt_time_tenth(sec: f64) -> String {
    let s = sec.max(0.0);
    let m = (s / 60.0).floor() as i32;
    let rem = s - (m as f64 * 60.0);
    format!("{m}:{rem:04.1}")
}

fn draw_recall_icon(cr: &Context, w: f64, h: f64, active: bool, bias_off: bool) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let col = if active {
        (0.08, 0.08, 0.08, 1.0)
    } else if bias_off {
        (RED.0, RED.1, RED.2, 1.0)
    } else {
        (0.76, 0.76, 0.76, 1.0)
    };
    cr.set_source_rgba(col.0, col.1, col.2, col.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    // Counter-clockwise recall arc
    cr.arc(cx, cy, 5.4, -0.35 * PI, 1.18 * PI);
    let _ = cr.stroke();
    // Arrowhead
    let ax = cx + 5.4 * (-0.35 * PI).cos();
    let ay = cy + 5.4 * (-0.35 * PI).sin();
    cr.move_to(ax - 3.6, ay - 0.6);
    cr.line_to(ax, ay);
    cr.line_to(ax + 0.8, ay - 3.6);
    let _ = cr.stroke();
    // Center dot
    cr.arc(cx, cy, 1.35, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

fn draw_status_dot(cr: &Context, cx: f64, cy: f64, r: f64, st: &ProtoState) {
    match st.capture {
        CaptureState::Capturing if !st.manual_paused => {
            let pulse = 0.72 + 0.28 * (st.tick_phase * 3.0).sin().abs();
            cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, pulse);
            cr.arc(cx, cy, r, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        CaptureState::Capturing | CaptureState::SilencePaused => {
            cr.set_source_rgba(MUTED.0, MUTED.1, MUTED.2, 0.9);
            cr.rectangle(cx - r * 0.75, cy - r * 0.85, r * 0.55, r * 1.7);
            cr.rectangle(cx + r * 0.20, cy - r * 0.85, r * 0.55, r * 1.7);
            let _ = cr.fill();
        }
        CaptureState::BiasStopped => {
            cr.set_source_rgba(RED.0, RED.1, RED.2, 0.95);
            cr.arc(cx, cy, r, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_source_rgba(0.10, 0.10, 0.10, 1.0);
            cr.set_line_width(1.3);
            cr.move_to(cx - r * 0.6, cy - r * 0.6);
            cr.line_to(cx + r * 0.6, cy + r * 0.6);
            let _ = cr.stroke();
        }
        CaptureState::Empty => {
            cr.set_source_rgba(0.55, 0.55, 0.55, 0.85);
            cr.set_line_width(1.3);
            cr.arc(cx, cy, r * 0.85, 0.0, 2.0 * PI);
            let _ = cr.stroke();
        }
    }
}

fn draw_micro_meter(cr: &Context, _w: f64, h: f64, st: &ProtoState) {
    let cy = h / 2.0;
    draw_status_dot(cr, 7.0, cy, 3.6, st);
    let x0 = 15.0;
    let bar_w = 3.0;
    let gap = 2.0;
    for i in 0..3 {
        let bx = x0 + i as f64 * (bar_w + gap);
        let max_h = 12.0;
        let level = match st.capture {
            CaptureState::Capturing if !st.manual_paused => {
                let s = (st.tick_phase * (3.5 + i as f64 * 1.7) + i as f64 * 1.1).sin().abs();
                (0.28 + 0.68 * s).clamp(0.18, 1.0)
            }
            CaptureState::SilencePaused | CaptureState::Capturing => 0.18,
            CaptureState::BiasStopped | CaptureState::Empty => 0.12,
        };
        let bh = (max_h * level).max(2.0);
        let by = cy + max_h / 2.0 - bh;
        // Track
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.10);
        cr.rectangle(bx, cy - max_h / 2.0, bar_w, max_h);
        let _ = cr.fill();
        // Fill
        match st.capture {
            CaptureState::Capturing if !st.manual_paused => {
                let col = if i == 2 && level > 0.82 { AMBER } else { GREEN };
                cr.set_source_rgba(col.0, col.1, col.2, 0.95);
            }
            CaptureState::BiasStopped => cr.set_source_rgba(RED.0, RED.1, RED.2, 0.45),
            _ => cr.set_source_rgba(MUTED.0, MUTED.1, MUTED.2, 0.45),
        }
        cr.rectangle(bx, by, bar_w, bh);
        let _ = cr.fill();
    }
}

fn draw_stereo_waveform(cr: &Context, w: f64, h: f64, st: &ProtoState, show_phrases: bool) {
    // Background
    cr.set_source_rgb(0.072, 0.072, 0.080);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let dur = st.effective_dur();
    if dur <= 0.1 || st.peaks_l.is_empty() {
        cr.set_source_rgba(0.55, 0.55, 0.58, 0.9);
        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
        cr.set_font_size(11.0);
        let txt = if st.capture == CaptureState::BiasStopped {
            "No wet audio — BIAS FX 2 stopped"
        } else {
            "Buffer empty — play to capture"
        };
        let ext = cr.text_extents(txt).unwrap();
        cr.move_to((w - ext.width()) / 2.0, (h + ext.height()) / 2.0);
        let _ = cr.show_text(txt);
        return;
    }

    // Center divider
    let mid = h / 2.0;
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
    cr.set_line_width(1.0);
    cr.move_to(0.0, mid);
    cr.line_to(w, mid);
    let _ = cr.stroke();

    // Phrase region shading (Variant C)
    if show_phrases {
        for p in &st.phrases {
            if p.start >= dur {
                continue;
            }
            let x0 = (p.start / dur) * w;
            let x1 = (p.end.min(dur) / dur) * w;
            cr.set_source_rgba(0.28, 0.52, 0.72, 0.12);
            cr.rectangle(x0, 0.0, (x1 - x0).max(1.0), h);
            let _ = cr.fill();
            cr.set_source_rgba(0.75, 0.85, 0.95, 0.45);
            cr.select_font_face("monospace", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
            cr.set_font_size(9.0);
            cr.move_to(x0 + 3.0, 10.0);
            let _ = cr.show_text(&format!("#{}", p.idx));
        }
    }

    // Waveform bars
    let sel_x0 = (st.trim_start / dur).clamp(0.0, 1.0) * w;
    let sel_x1 = (st.trim_end / dur).clamp(0.0, 1.0) * w;
    let bar_count = (w / 2.0).floor().max(1.0) as usize;
    let step_x = w / bar_count as f64;
    let max_idx = (st.peaks_l.len().saturating_sub(1)) as f64;
    for i in 0..bar_count {
        let frac = i as f64 / bar_count as f64;
        let idx = (frac * max_idx).round() as usize;
        let pl = st.peaks_l.get(idx).copied().unwrap_or(0.0) as f64;
        let pr = st.peaks_r.get(idx).copied().unwrap_or(0.0) as f64;
        let x = i as f64 * step_x;
        let in_sel = x >= sel_x0 && x <= sel_x1;
        if in_sel {
            cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.88);
        } else {
            cr.set_source_rgba(0.42, 0.56, 0.70, 0.42);
        }
        let hl = (pl * (mid - 6.0)).max(1.0);
        let hr = (pr * (mid - 6.0)).max(1.0);
        cr.rectangle(x, mid - hl, (step_x - 0.6).max(1.0), hl + hr);
        let _ = cr.fill();
    }

    // Dim regions outside selection
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.48);
    if sel_x0 > 0.0 {
        cr.rectangle(0.0, 0.0, sel_x0, h);
        let _ = cr.fill();
    }
    if sel_x1 < w {
        cr.rectangle(sel_x1, 0.0, w - sel_x1, h);
        let _ = cr.fill();
    }

    // Selection top/bottom highlight
    cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.65);
    cr.set_line_width(1.5);
    cr.move_to(sel_x0, 0.75);
    cr.line_to(sel_x1, 0.75);
    cr.move_to(sel_x0, h - 0.75);
    cr.line_to(sel_x1, h - 0.75);
    let _ = cr.stroke();

    // Trim handles
    for hx in [sel_x0, sel_x1] {
        cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 1.0);
        cr.set_line_width(2.5);
        cr.move_to(hx, 0.0);
        cr.line_to(hx, h);
        let _ = cr.stroke();
        // Grip pill
        let gw = 6.0;
        let gh = 22.0;
        let gx = (hx - gw / 2.0).clamp(0.0, w - gw);
        cr.rectangle(gx, mid - gh / 2.0, gw, gh);
        let _ = cr.fill();
    }

    // Selection length floating pill
    let sel_len = (st.trim_end - st.trim_start).max(0.0);
    let pill_txt = format!("{} – {} ({:.1}s)", fmt_time(st.trim_start), fmt_time(st.trim_end), sel_len);
    cr.select_font_face("monospace", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
    cr.set_font_size(10.0);
    let ext = cr.text_extents(&pill_txt).unwrap();
    let pw = ext.width() + 10.0;
    let ph = 16.0;
    let px = ((sel_x0 + sel_x1) / 2.0 - pw / 2.0).clamp(4.0, (w - pw - 4.0).max(4.0));
    let py = 4.0;
    cr.set_source_rgba(0.08, 0.08, 0.10, 0.88);
    cr.rectangle(px, py, pw, ph);
    let _ = cr.fill();
    cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.95);
    cr.move_to(px + 5.0, py + 11.5);
    let _ = cr.show_text(&pill_txt);

    // Audition playhead
    if st.auditioning || st.playhead_s > st.trim_start + 0.05 {
        let px = (st.playhead_s / dur).clamp(0.0, 1.0) * w;
        cr.set_source_rgba(CYAN.0, CYAN.1, CYAN.2, 1.0);
        cr.set_line_width(2.0);
        cr.move_to(px, 0.0);
        cr.line_to(px, h);
        let _ = cr.stroke();
    }
}

fn draw_minimap(cr: &Context, w: f64, h: f64, st: &ProtoState) {
    cr.set_source_rgb(0.065, 0.065, 0.072);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let dur = st.effective_dur();
    if dur <= 0.1 {
        return;
    }
    for p in &st.phrases {
        if p.start >= dur {
            continue;
        }
        let x0 = (p.start / dur) * w;
        let x1 = (p.end.min(dur) / dur) * w;
        cr.set_source_rgba(0.36, 0.56, 0.72, 0.55);
        cr.rectangle(x0, 5.0, (x1 - x0).max(2.0), h - 10.0);
        let _ = cr.fill();
    }
    let sx0 = (st.trim_start / dur).clamp(0.0, 1.0) * w;
    let sx1 = (st.trim_end / dur).clamp(0.0, 1.0) * w;
    cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.25);
    cr.rectangle(sx0, 1.0, (sx1 - sx0).max(2.0), h - 2.0);
    let _ = cr.fill();
    cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.95);
    cr.set_line_width(1.5);
    cr.rectangle(sx0, 1.0, (sx1 - sx0).max(2.0), h - 2.0);
    let _ = cr.stroke();
}

fn draw_zoomed_waveform(cr: &Context, w: f64, h: f64, st: &ProtoState) {
    cr.set_source_rgb(0.072, 0.072, 0.080);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let dur = st.effective_dur();
    if dur <= 0.1 || st.peaks_l.is_empty() {
        draw_stereo_waveform(cr, w, h, st, false);
        return;
    }
    let pad = 6.0;
    let view_start = (st.trim_start - pad).max(0.0);
    let view_end = (st.trim_end + pad).min(dur);
    let view_len = (view_end - view_start).max(1.0);
    let mid = h / 2.0;

    let bars = (w / 2.5).floor().max(1.0) as usize;
    let bw = w / bars as f64;
    for i in 0..bars {
        let t = view_start + (i as f64 / bars as f64) * view_len;
        let idx = ((t * 2.0).round() as usize).min(st.peaks_l.len() - 1);
        let amp = (st.peaks_l[idx] as f64 + st.peaks_r[idx] as f64) * 0.5;
        let bh = (amp * (h - 14.0)).max(2.0);
        let in_sel = t >= st.trim_start && t <= st.trim_end;
        if in_sel {
            cr.set_source_rgba(CYAN.0, CYAN.1, CYAN.2, 0.85);
        } else {
            cr.set_source_rgba(0.45, 0.45, 0.50, 0.35);
        }
        cr.rectangle(i as f64 * bw, mid - bh / 2.0, (bw - 0.7).max(1.0), bh);
        let _ = cr.fill();
    }
    let hx0 = ((st.trim_start - view_start) / view_len).clamp(0.0, 1.0) * w;
    let hx1 = ((st.trim_end - view_start) / view_len).clamp(0.0, 1.0) * w;
    for hx in [hx0, hx1] {
        cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 1.0);
        cr.set_line_width(2.5);
        cr.move_to(hx, 0.0);
        cr.line_to(hx, h);
        let _ = cr.stroke();
    }
    if st.auditioning || st.playhead_s > st.trim_start + 0.05 {
        let px = ((st.playhead_s - view_start) / view_len).clamp(0.0, 1.0) * w;
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
        cr.set_line_width(2.0);
        cr.move_to(px, 0.0);
        cr.line_to(px, h);
        let _ = cr.stroke();
    }
}

fn wire_waveform_drag(
    area: &DrawingArea,
    st_rc: Rc<RefCell<ProtoState>>,
    zoomed: bool,
    on_change: Rc<dyn Fn()>,
) {
    let drag = GestureDrag::new();
    drag.set_button(1);
    let (s_b, a_b) = (st_rc.clone(), area.clone());
    let oc_b = on_change.clone();
    drag.connect_drag_begin(move |_g, sx, _sy| {
        let mut st = s_b.borrow_mut();
        let dur = st.effective_dur();
        if dur <= 0.1 {
            return;
        }
        let w = (a_b.width() as f64).max(1.0);
        let (v0, v1) = if zoomed {
            ((st.trim_start - 6.0).max(0.0), (st.trim_end + 6.0).min(dur))
        } else {
            (0.0, dur)
        };
        let vlen = (v1 - v0).max(1.0);
        let t = v0 + (sx / w).clamp(0.0, 1.0) * vlen;
        let d_start = (t - st.trim_start).abs();
        let d_end = (t - st.trim_end).abs();
        let handle_tol = vlen * 0.045;
        st.drag_orig_start = st.trim_start;
        st.drag_orig_end = st.trim_end;
        st.drag_anchor_s = t;
        st.drag_mode = if d_start <= handle_tol && d_start <= d_end {
            DragMode::StartHandle
        } else if d_end <= handle_tol {
            DragMode::EndHandle
        } else if t >= st.trim_start && t <= st.trim_end && !zoomed {
            DragMode::RangeBody
        } else if d_start < d_end {
            DragMode::StartHandle
        } else {
            DragMode::EndHandle
        };
        if st.drag_mode == DragMode::StartHandle {
            st.trim_start = t;
        } else if st.drag_mode == DragMode::EndHandle {
            st.trim_end = t;
        }
        st.clamp_trim();
        drop(st);
        oc_b();
    });
    let (s_u, a_u) = (st_rc.clone(), area.clone());
    let oc_u = on_change.clone();
    drag.connect_drag_update(move |_g, ox, _oy| {
        let mut st = s_u.borrow_mut();
        if st.drag_mode == DragMode::None {
            return;
        }
        let dur = st.effective_dur();
        if dur <= 0.1 {
            return;
        }
        let w = (a_u.width() as f64).max(1.0);
        let (v0, v1) = if zoomed {
            ((st.drag_orig_start - 6.0).max(0.0), (st.drag_orig_end + 6.0).min(dur))
        } else {
            (0.0, dur)
        };
        let vlen = (v1 - v0).max(1.0);
        let dt = (ox / w) * vlen;
        match st.drag_mode {
            DragMode::StartHandle => {
                st.trim_start = st.drag_orig_start + dt;
            }
            DragMode::EndHandle => {
                st.trim_end = st.drag_orig_end + dt;
            }
            DragMode::RangeBody => {
                let len = st.drag_orig_end - st.drag_orig_start;
                let ns = (st.drag_orig_start + dt).clamp(0.0, (dur - len).max(0.0));
                st.trim_start = ns;
                st.trim_end = ns + len;
            }
            DragMode::None => {}
        }
        st.clamp_trim();
        drop(st);
        oc_u();
    });
    let s_e = st_rc;
    drag.connect_drag_end(move |_g, _ox, _oy| {
        s_e.borrow_mut().drag_mode = DragMode::None;
    });
    area.add_controller(drag);
}

fn draw_timeline_mock(cr: &Context, w: f64, h: f64) {
    let pad = 6.0;
    let bar_w = (w - 2.0 * pad).max(10.0);
    let cy = h / 2.0;
    let bh = 8.0;
    let spans: &[(f64, f64, (f64, f64, f64))] = &[
        (0.0, 0.22, (0.92, 0.62, 0.14)),
        (0.22, 0.48, (0.88, 0.46, 0.34)),
        (0.48, 0.72, (0.36, 0.74, 0.72)),
        (0.72, 1.0, (0.92, 0.34, 0.32)),
    ];
    for &(a, b, col) in spans {
        cr.set_source_rgba(col.0, col.1, col.2, 0.65);
        cr.rectangle(pad + a * bar_w, cy - bh / 2.0, (b - a) * bar_w - 1.5, bh);
        let _ = cr.fill();
    }
    let px = pad + 0.30 * bar_w;
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
    cr.set_line_width(2.0);
    cr.move_to(px, cy - 8.0);
    cr.line_to(px, cy + 8.0);
    let _ = cr.stroke();
}

fn make_toolbar_icon_btn<F>(cls: &str, draw_fn: F) -> Button
where
    F: Fn(&Context, f64, f64) + 'static,
{
    let b = Button::new();
    b.add_css_class(cls);
    b.set_valign(Align::Center);
    b.set_focusable(false);
    b.set_focus_on_click(false);
    let ic = DrawingArea::new();
    ic.set_content_width(18);
    ic.set_content_height(16);
    ic.set_halign(Align::Center);
    ic.set_valign(Align::Center);
    ic.set_draw_func(move |_da, cr, w, h| draw_fn(cr, w as f64, h as f64));
    b.set_child(Some(&ic));
    b
}

pub fn run(initial_variant: Option<&str>) {
    gtk4::init().expect("Failed to initialize GTK4");
    let win = Window::new();
    win.set_title(Some("PROTOTYPE (#53): Recall Buffer — BIAS Scene Guide"));
    win.set_resizable(true);
    win.set_default_size(1040, 720);

    let app_css = CssProvider::new();
    app_css.load_from_data(crate::ui::APP_CSS);
    let proto_css = CssProvider::new();
    proto_css.load_from_data(PROTO_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(&display, &app_css, 800);
        gtk4::style_context_add_provider_for_display(&display, &proto_css, 850);
    }

    let main_loop = glib::MainLoop::new(None, false);
    let st_rc = Rc::new(RefCell::new(ProtoState::new(Variant::from_arg(initial_variant))));

    // Outer overlay hosts main scroll/column + floating bottom switcher pill
    let window_overlay = Overlay::new();
    let outer_col = gtk4::Box::new(Orientation::Vertical, 10);
    outer_col.set_margin_bottom(58);
    outer_col.set_hexpand(true);
    outer_col.set_vexpand(true);

    // ── Play-mode card shell ───────────────────────────────────────────────
    let card_overlay = Overlay::new();
    card_overlay.set_halign(Align::Center);
    card_overlay.set_size_request(1040, -1);

    let root_box = gtk4::Box::new(Orientation::Vertical, 8);
    root_box.set_margin_top(16);
    root_box.set_margin_bottom(12);
    root_box.set_margin_start(16);
    root_box.set_margin_end(16);
    root_box.set_hexpand(true);

    // Header row: start = Variant A pill, center = song title, end = gear icon
    let header = CenterBox::new();
    let header_start_box = gtk4::Box::new(Orientation::Horizontal, 4);
    header_start_box.set_valign(Align::Center);
    let song_btn = Button::with_label("Tool — Pneuma ▾");
    song_btn.add_css_class("song-btn");
    song_btn.set_focusable(false);
    song_btn.set_focus_on_click(false);
    let gear_btn = make_toolbar_icon_btn("app-settings-btn", |cr, w, h| {
        icons::draw_gear_icon(cr, w, h, false);
    });
    header.set_start_widget(Some(&header_start_box));
    header.set_center_widget(Some(&song_btn));
    header.set_end_widget(Some(&gear_btn));
    root_box.append(&header);

    // Player panel
    let panel = gtk4::Box::new(Orientation::Vertical, 6);
    panel.add_css_class("player");

    // Row 1: 9-icon Audio Mix bar
    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    seg.add_css_class("seg-group");
    seg.set_halign(Align::Center);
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
        if mk == "no_bass" {
            b.add_css_class("seg-on");
        }
        let ic = DrawingArea::new();
        ic.set_content_width(24);
        ic.set_content_height(18);
        let mk_s = mk.to_string();
        ic.set_draw_func(move |_da, cr, w, h| {
            icons::draw_mix_icon(cr, w as f64, h as f64, &mk_s, mk_s == "no_bass", true);
        });
        b.set_child(Some(&ic));
        seg.append(&b);
    }
    panel.append(&seg);

    // Row 2: Cairo Playback Timeline
    let tl = DrawingArea::new();
    tl.set_content_height(22);
    tl.set_hexpand(true);
    tl.set_draw_func(|_da, cr, w, h| draw_timeline_mock(cr, w as f64, h as f64));
    panel.append(&tl);

    // Row 3: Timestamps
    let meta = CenterBox::new();
    let tcur = Label::builder().label("1:42").xalign(0.0).build();
    tcur.add_css_class("tcode");
    let ttot = Label::builder().label("5:42").xalign(1.0).build();
    ttot.add_css_class("tcode");
    meta.set_start_widget(Some(&tcur));
    meta.set_end_widget(Some(&ttot));
    panel.append(&meta);

    // Row 4: Toolbar
    let controls = CenterBox::new();
    let left_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    left_ctrls.append(&make_toolbar_icon_btn("vol-btn", |cr, w, h| icons::draw_vol_icon(cr, w, h, 80.0, false, false)));
    left_ctrls.append(&make_toolbar_icon_btn("transpose-btn", |cr, w, h| icons::draw_transpose_icon(cr, w, h, false)));
    left_ctrls.append(&make_toolbar_icon_btn("bias-btn", |cr, w, h| icons::draw_bias_icon(cr, w, h, true, false, false, false)));
    let variant_c_slot = gtk4::Box::new(Orientation::Horizontal, 0);
    variant_c_slot.set_valign(Align::Center);
    left_ctrls.append(&variant_c_slot);
    left_ctrls.append(&make_toolbar_icon_btn("metro-btn", |cr, w, h| icons::draw_metronome_icon(cr, w, h, false)));
    left_ctrls.append(&make_toolbar_icon_btn("tuner-btn", |cr, w, h| icons::draw_tuner_icon(cr, w, h, false)));

    let mid_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    mid_ctrls.set_halign(Align::Center);
    mid_ctrls.append(&make_toolbar_icon_btn("step-btn", |cr, w, h| icons::draw_step_icon(cr, w, h, -1)));
    mid_ctrls.append(&make_toolbar_icon_btn("step-btn", |cr, w, h| icons::draw_seek_icon(cr, w, h, -1)));
    mid_ctrls.append(&make_toolbar_icon_btn("play-btn", |cr, w, h| icons::draw_play_icon(cr, w, h, false)));
    mid_ctrls.append(&make_toolbar_icon_btn("step-btn", |cr, w, h| icons::draw_seek_icon(cr, w, h, 1)));
    mid_ctrls.append(&make_toolbar_icon_btn("step-btn", |cr, w, h| icons::draw_step_icon(cr, w, h, 1)));

    let right_ctrls = gtk4::Box::new(Orientation::Horizontal, 3);
    right_ctrls.append(&make_toolbar_icon_btn("edit-btn", |cr, w, h| icons::draw_edit_icon(cr, w, h, Some((0.92, 0.62, 0.14)), false)));
    right_ctrls.append(&make_toolbar_icon_btn("loop-btn", |cr, w, h| icons::draw_loop_icon(cr, w, h, false)));
    let variant_b_slot = gtk4::Box::new(Orientation::Horizontal, 0);
    variant_b_slot.set_valign(Align::Center);
    right_ctrls.append(&variant_b_slot);
    right_ctrls.append(&make_toolbar_icon_btn("tabs-btn", |cr, w, h| icons::draw_tabs_icon(cr, w, h, false)));
    right_ctrls.append(&make_toolbar_icon_btn("rec-btn", |cr, w, h| icons::draw_record_icon(cr, w, h, false, false)));

    controls.set_start_widget(Some(&left_ctrls));
    controls.set_center_widget(Some(&mid_ctrls));
    controls.set_end_widget(Some(&right_ctrls));
    panel.append(&controls);
    root_box.append(&panel);

    // Simulated Tabs / card body space so popovers float over realistic app surface
    let body_placeholder = gtk4::Box::new(Orientation::Vertical, 4);
    body_placeholder.add_css_class("proto-body-placeholder");
    body_placeholder.set_size_request(-1, 290);
    body_placeholder.set_valign(Align::Fill);
    body_placeholder.set_halign(Align::Fill);
    let body_hint = Label::builder()
        .label("Simulated Play-mode workspace (Tabs / card body)\nFloating Recall Buffer popover overlays this area.")
        .justify(gtk4::Justification::Center)
        .halign(Align::Center)
        .valign(Align::End)
        .vexpand(true)
        .build();
    body_hint.add_css_class("proto-body-hint");
    body_placeholder.append(&body_hint);
    root_box.append(&body_placeholder);

    card_overlay.set_child(Some(&root_box));

    // ── Recall Buffer Pills (one per variant) ──────────────────────────────
    let pill_a = Button::new();
    pill_a.add_css_class("recall-pill");
    pill_a.set_focusable(false);
    pill_a.set_focus_on_click(false);
    let pill_a_box = gtk4::Box::new(Orientation::Horizontal, 5);
    let pill_a_dot = DrawingArea::new();
    pill_a_dot.set_content_width(10);
    pill_a_dot.set_content_height(10);
    let s_pa = st_rc.clone();
    pill_a_dot.set_draw_func(move |_da, cr, w, h| {
        draw_status_dot(cr, w as f64 / 2.0, h as f64 / 2.0, 3.8, &s_pa.borrow());
    });
    let pill_a_lbl = Label::builder().label("4:12").build();
    pill_a_box.append(&pill_a_dot);
    pill_a_box.append(&pill_a_lbl);
    pill_a.set_child(Some(&pill_a_box));
    header_start_box.append(&pill_a);

    let pill_b = Button::new();
    pill_b.add_css_class("recall-pill-compact");
    pill_b.set_focusable(false);
    pill_b.set_focus_on_click(false);
    let pill_b_box = gtk4::Box::new(Orientation::Horizontal, 4);
    let pill_b_ic = DrawingArea::new();
    pill_b_ic.set_content_width(16);
    pill_b_ic.set_content_height(16);
    let s_pb = st_rc.clone();
    pill_b_ic.set_draw_func(move |_da, cr, w, h| {
        let st = s_pb.borrow();
        draw_recall_icon(cr, w as f64, h as f64, st.popover_open, st.capture == CaptureState::BiasStopped);
    });
    let pill_b_lbl = Label::builder().label("4:12").build();
    pill_b_lbl.add_css_class("tcode");
    pill_b_box.append(&pill_b_ic);
    pill_b_box.append(&pill_b_lbl);
    pill_b.set_child(Some(&pill_b_box));
    variant_b_slot.append(&pill_b);

    let pill_c = Button::new();
    pill_c.add_css_class("recall-meter-pill");
    pill_c.set_focusable(false);
    pill_c.set_focus_on_click(false);
    let pill_c_da = DrawingArea::new();
    pill_c_da.set_content_width(30);
    pill_c_da.set_content_height(16);
    let s_pc = st_rc.clone();
    pill_c_da.set_draw_func(move |_da, cr, w, h| {
        draw_micro_meter(cr, w as f64, h as f64, &s_pc.borrow());
    });
    pill_c.set_child(Some(&pill_c_da));
    variant_c_slot.append(&pill_c);

    // ── Shared Popover Container attached to card_overlay ──────────────────
    let popover_box = gtk4::Box::new(Orientation::Vertical, 8);
    popover_box.add_css_class("recall-popover");
    popover_box.set_valign(Align::Start);
    card_overlay.add_overlay(&popover_box);
    card_overlay.set_measure_overlay(&popover_box, false);

    // We build 3 distinct inner bodies and show only the active variant's body.
    // Refresh callback shared across all controls (defined via Rc<RefCell<Option<...>>>)
    let refresh_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let trigger_refresh: Rc<dyn Fn()> = {
        let rs = refresh_slot.clone();
        Rc::new(move || {
            if let Some(f) = rs.borrow().clone() {
                f();
            }
        })
    };

    // ── Variant A Body: Header Pill + Wide Trim Sheet (480px, Start) ───────
    let body_a = gtk4::Box::new(Orientation::Vertical, 8);
    let a_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let a_title = Label::builder().label("Recall Buffer").xalign(0.0).build();
    a_title.add_css_class("recall-title");
    let a_badge = Label::builder().label("FROZEN 4:12").build();
    a_badge.add_css_class("recall-frozen-badge");
    let a_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    a_spacer.set_hexpand(true);
    let a_pause_btn = Button::with_label("Pause");
    a_pause_btn.add_css_class("recall-action-btn");
    a_pause_btn.set_focusable(false);
    let a_clear_btn = Button::with_label("Clear");
    a_clear_btn.add_css_class("recall-action-btn");
    a_clear_btn.set_focusable(false);
    a_hdr.append(&a_title);
    a_hdr.append(&a_badge);
    a_hdr.append(&a_spacer);
    a_hdr.append(&a_pause_btn);
    a_hdr.append(&a_clear_btn);
    body_a.append(&a_hdr);

    let a_bias_banner = build_bias_banner(&st_rc, &trigger_refresh);
    body_a.append(&a_bias_banner);

    let a_wave = DrawingArea::new();
    a_wave.add_css_class("recall-wave-box");
    a_wave.set_content_height(96);
    a_wave.set_hexpand(true);
    let s_aw = st_rc.clone();
    a_wave.set_draw_func(move |_da, cr, w, h| {
        draw_stereo_waveform(cr, w as f64, h as f64, &s_aw.borrow(), false);
    });
    wire_waveform_drag(&a_wave, st_rc.clone(), false, trigger_refresh.clone());
    body_a.append(&a_wave);

    let a_rail = gtk4::Box::new(Orientation::Horizontal, 6);
    let a_play_btn = Button::with_label("▶ Audition");
    a_play_btn.add_css_class("recall-action-btn");
    a_play_btn.set_focusable(false);
    let a_entry = Entry::new();
    a_entry.add_css_class("recall-entry");
    a_entry.set_hexpand(true);
    a_entry.set_text("pneuma-riff-2026-12-27_1938");
    let a_fmt_flac = Button::with_label("FLAC");
    a_fmt_flac.add_css_class("recall-action-btn");
    a_fmt_flac.set_focusable(false);
    let a_fmt_wav = Button::with_label("WAV");
    a_fmt_wav.add_css_class("recall-action-btn");
    a_fmt_wav.set_focusable(false);
    let a_export_btn = Button::with_label("Export");
    a_export_btn.add_css_class("recall-export-btn");
    a_export_btn.set_focusable(false);
    a_rail.append(&a_play_btn);
    a_rail.append(&a_entry);
    a_rail.append(&a_fmt_flac);
    a_rail.append(&a_fmt_wav);
    a_rail.append(&a_export_btn);
    body_a.append(&a_rail);

    let a_toast = Label::builder().label("").xalign(0.0).build();
    a_toast.add_css_class("recall-toast");
    a_toast.set_visible(false);
    body_a.append(&a_toast);
    popover_box.append(&body_a);

    // ── Variant B Body: Right Toolbar (End) + Quick-Grab Drawer (376px) ────
    let body_b = gtk4::Box::new(Orientation::Vertical, 7);
    let b_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let b_title = Label::builder().label("Quick Recall").xalign(0.0).build();
    b_title.add_css_class("recall-title");
    let b_badge = Label::builder().label("FROZEN").build();
    b_badge.add_css_class("recall-frozen-badge");
    let b_sp = gtk4::Box::new(Orientation::Horizontal, 0);
    b_sp.set_hexpand(true);
    let b_meta = Label::builder().label("4:12 / 5:00").build();
    b_meta.add_css_class("recall-meta");
    b_hdr.append(&b_title);
    b_hdr.append(&b_badge);
    b_hdr.append(&b_sp);
    b_hdr.append(&b_meta);
    body_b.append(&b_hdr);

    let b_bias_banner = build_bias_banner(&st_rc, &trigger_refresh);
    body_b.append(&b_bias_banner);

    let b_presets = gtk4::Box::new(Orientation::Horizontal, 4);
    b_presets.set_homogeneous(true);
    for (lbl, secs) in [("Last 15s", 15.0_f64), ("Last 30s", 30.0), ("Last 60s", 60.0), ("Full", 300.0)] {
        let cb = Button::with_label(lbl);
        cb.add_css_class("recall-action-btn");
        cb.set_focusable(false);
        let s_p = st_rc.clone();
        let tr = trigger_refresh.clone();
        cb.connect_clicked(move |_| {
            {
                let mut st = s_p.borrow_mut();
                let dur = st.effective_dur();
                st.trim_end = dur;
                st.trim_start = (dur - secs).max(0.0);
                st.playhead_s = st.trim_start;
                st.clamp_trim();
            }
            tr();
        });
        b_presets.append(&cb);
    }
    body_b.append(&b_presets);

    let b_minimap = DrawingArea::new();
    b_minimap.add_css_class("recall-wave-box");
    b_minimap.set_content_height(26);
    b_minimap.set_hexpand(true);
    let s_bm = st_rc.clone();
    b_minimap.set_draw_func(move |_da, cr, w, h| {
        draw_minimap(cr, w as f64, h as f64, &s_bm.borrow());
    });
    body_b.append(&b_minimap);

    let b_wave = DrawingArea::new();
    b_wave.add_css_class("recall-wave-box");
    b_wave.set_content_height(76);
    b_wave.set_hexpand(true);
    let s_bw = st_rc.clone();
    b_wave.set_draw_func(move |_da, cr, w, h| {
        draw_zoomed_waveform(cr, w as f64, h as f64, &s_bw.borrow());
    });
    wire_waveform_drag(&b_wave, st_rc.clone(), true, trigger_refresh.clone());
    body_b.append(&b_wave);

    let b_nudge = gtk4::Box::new(Orientation::Horizontal, 4);
    let b_start_lbl = Label::builder().label("In 3:34.0").build();
    b_start_lbl.add_css_class("recall-meta");
    let b_in_m = Button::with_label("−");
    b_in_m.add_css_class("loop-nudge");
    b_in_m.set_focusable(false);
    let b_in_p = Button::with_label("+");
    b_in_p.add_css_class("loop-nudge");
    b_in_p.set_focusable(false);
    let b_nsp = gtk4::Box::new(Orientation::Horizontal, 0);
    b_nsp.set_hexpand(true);
    let b_end_lbl = Label::builder().label("Out 4:12.0").build();
    b_end_lbl.add_css_class("recall-meta");
    let b_out_m = Button::with_label("−");
    b_out_m.add_css_class("loop-nudge");
    b_out_m.set_focusable(false);
    let b_out_p = Button::with_label("+");
    b_out_p.add_css_class("loop-nudge");
    b_out_p.set_focusable(false);
    b_nudge.append(&b_in_m);
    b_nudge.append(&b_start_lbl);
    b_nudge.append(&b_in_p);
    b_nudge.append(&b_nsp);
    b_nudge.append(&b_out_m);
    b_nudge.append(&b_end_lbl);
    b_nudge.append(&b_out_p);
    body_b.append(&b_nudge);

    let b_foot = gtk4::Box::new(Orientation::Horizontal, 6);
    let b_play_btn = Button::with_label("▶ Play");
    b_play_btn.add_css_class("recall-action-btn");
    b_play_btn.set_focusable(false);
    let b_fsp = gtk4::Box::new(Orientation::Horizontal, 0);
    b_fsp.set_hexpand(true);
    let b_exp_flac = Button::with_label("Export FLAC");
    b_exp_flac.add_css_class("recall-export-btn");
    b_exp_flac.set_focusable(false);
    let b_exp_wav = Button::with_label("WAV");
    b_exp_wav.add_css_class("recall-action-btn");
    b_exp_wav.set_focusable(false);
    b_foot.append(&b_play_btn);
    b_foot.append(&b_fsp);
    b_foot.append(&b_exp_flac);
    b_foot.append(&b_exp_wav);
    body_b.append(&b_foot);

    let b_toast = Label::builder().label("").xalign(0.0).build();
    b_toast.add_css_class("recall-toast");
    b_toast.set_visible(false);
    body_b.append(&b_toast);
    popover_box.append(&body_b);

    // ── Variant C Body: Left BIAS-Adjacent (Start) + Phrase Inspector (432px)
    let body_c = gtk4::Box::new(Orientation::Vertical, 7);
    let c_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let c_title = Label::builder().label("Recall Buffer").xalign(0.0).build();
    c_title.add_css_class("recall-title");
    let c_badge = Label::builder().label("Frozen").build();
    c_badge.add_css_class("recall-frozen-badge");
    let c_sp = gtk4::Box::new(Orientation::Horizontal, 0);
    c_sp.set_hexpand(true);
    let c_ring_lbl = Label::builder().label("4:12 / 5:00").build();
    c_ring_lbl.add_css_class("recall-meta");
    let c_pause_btn = Button::with_label("Pause");
    c_pause_btn.add_css_class("recall-action-btn");
    c_pause_btn.set_focusable(false);
    let c_clear_btn = Button::with_label("Clear");
    c_clear_btn.add_css_class("recall-action-btn");
    c_clear_btn.set_focusable(false);
    c_hdr.append(&c_title);
    c_hdr.append(&c_badge);
    c_hdr.append(&c_sp);
    c_hdr.append(&c_ring_lbl);
    c_hdr.append(&c_pause_btn);
    c_hdr.append(&c_clear_btn);
    body_c.append(&c_hdr);

    let c_ring_bar = ProgressBar::new();
    c_ring_bar.add_css_class("recall-progress");
    c_ring_bar.set_fraction(INITIAL_BUFFER_S / MAX_BUFFER_S);
    body_c.append(&c_ring_bar);

    let c_bias_banner = build_bias_banner(&st_rc, &trigger_refresh);
    body_c.append(&c_bias_banner);

    let c_phrases_hdr = Label::builder().label("DETECTED PLAYING PHRASES").xalign(0.0).build();
    c_phrases_hdr.add_css_class("recall-meta");
    body_c.append(&c_phrases_hdr);
    let c_phrases_row = gtk4::Box::new(Orientation::Horizontal, 4);
    body_c.append(&c_phrases_row);

    let c_wave = DrawingArea::new();
    c_wave.add_css_class("recall-wave-box");
    c_wave.set_content_height(78);
    c_wave.set_hexpand(true);
    let s_cw = st_rc.clone();
    c_wave.set_draw_func(move |_da, cr, w, h| {
        draw_stereo_waveform(cr, w as f64, h as f64, &s_cw.borrow(), true);
    });
    wire_waveform_drag(&c_wave, st_rc.clone(), false, trigger_refresh.clone());
    body_c.append(&c_wave);

    let c_exp_card = gtk4::Box::new(Orientation::Vertical, 5);
    c_exp_card.add_css_class("recall-export-card");
    let c_exp_top = gtk4::Box::new(Orientation::Horizontal, 6);
    let c_play_btn = Button::with_label("▶ Audition");
    c_play_btn.add_css_class("recall-action-btn");
    c_play_btn.set_focusable(false);
    let c_loop_btn = Button::with_label("⟳ Loop");
    c_loop_btn.add_css_class("recall-action-btn");
    c_loop_btn.set_focusable(false);
    let c_esp = gtk4::Box::new(Orientation::Horizontal, 0);
    c_esp.set_hexpand(true);
    let c_fmt_flac = Button::with_label("FLAC");
    c_fmt_flac.add_css_class("recall-action-btn");
    c_fmt_flac.set_focusable(false);
    let c_fmt_wav = Button::with_label("WAV");
    c_fmt_wav.add_css_class("recall-action-btn");
    c_fmt_wav.set_focusable(false);
    let c_save_btn = Button::with_label("Save Clip");
    c_save_btn.add_css_class("recall-export-btn");
    c_save_btn.set_focusable(false);
    c_exp_top.append(&c_play_btn);
    c_exp_top.append(&c_loop_btn);
    c_exp_top.append(&c_esp);
    c_exp_top.append(&c_fmt_flac);
    c_exp_top.append(&c_fmt_wav);
    c_exp_top.append(&c_save_btn);
    let c_dest = Label::builder()
        .label("Destination: ~/Documents/BIAS-FX2/recalls/")
        .xalign(0.0)
        .build();
    c_dest.add_css_class("recall-meta");
    c_exp_card.append(&c_exp_top);
    c_exp_card.append(&c_dest);
    body_c.append(&c_exp_card);

    let c_toast = Label::builder().label("").xalign(0.0).build();
    c_toast.add_css_class("recall-toast");
    c_toast.set_visible(false);
    body_c.append(&c_toast);
    popover_box.append(&body_c);

    // ── Harness & Live State Inspector ─────────────────────────────────────
    let harness = gtk4::Box::new(Orientation::Vertical, 6);
    harness.add_css_class("proto-harness");
    harness.set_margin_start(16);
    harness.set_margin_end(16);

    let h_title = Label::builder()
        .label("PROTOTYPE HARNESS (not part of app UI) — #53 Recall Buffer")
        .xalign(0.0)
        .build();
    h_title.add_css_class("proto-harness-title");
    harness.append(&h_title);

    let h_row1 = gtk4::Box::new(Orientation::Horizontal, 6);
    let lbl_sim = Label::builder().label("Capture:").build();
    lbl_sim.add_css_class("recall-meta");
    h_row1.append(&lbl_sim);

    let cap_btns: Vec<(CaptureState, Button)> = [
        (CaptureState::Capturing, "● Capturing"),
        (CaptureState::SilencePaused, "⏸ Silence Paused"),
        (CaptureState::BiasStopped, "⊘ BIAS FX 2 Stopped"),
        (CaptureState::Empty, "∅ Empty (0:00)"),
    ]
    .into_iter()
    .map(|(cs, txt)| {
        let b = Button::with_label(txt);
        b.add_css_class("proto-chip");
        b.set_focusable(false);
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            {
                let mut st = s.borrow_mut();
                st.capture = cs;
                if cs == CaptureState::Empty {
                    st.buffer_s = 0.0;
                    st.snapshot_s = 0.0;
                    st.snapshot_frozen = false;
                    st.peaks_l.clear();
                    st.peaks_r.clear();
                    st.phrases.clear();
                    st.auditioning = false;
                } else if st.buffer_s <= 0.1 {
                    st.buffer_s = INITIAL_BUFFER_S;
                    st.snapshot_s = INITIAL_BUFFER_S;
                    st.phrases = DEFAULT_PHRASES.to_vec();
                    let (pl, pr) = build_synthetic_peaks(INITIAL_BUFFER_S);
                    st.peaks_l = pl;
                    st.peaks_r = pr;
                    st.trim_start = 214.0;
                    st.trim_end = 252.0;
                    st.playhead_s = 214.0;
                    st.snapshot_frozen = st.popover_open;
                }
                st.clamp_trim();
            }
            tr();
        });
        h_row1.append(&b);
        (cs, b)
    })
    .collect();
    harness.append(&h_row1);

    let h_row2 = gtk4::Box::new(Orientation::Horizontal, 6);
    let lbl_w = Label::builder().label("Card width:").build();
    lbl_w.add_css_class("recall-meta");
    h_row2.append(&lbl_w);

    let width_btns: Vec<(i32, Button)> = [(520, "520px (Min)"), (760, "760px (Med)"), (1040, "1040px (Default)")]
        .into_iter()
        .map(|(w, txt)| {
            let b = Button::with_label(txt);
            b.add_css_class("proto-chip");
            b.set_focusable(false);
            let s = st_rc.clone();
            let tr = trigger_refresh.clone();
            let co = card_overlay.clone();
            let wn = win.clone();
            b.connect_clicked(move |_| {
                s.borrow_mut().card_w = w;
                co.set_size_request(w, -1);
                wn.set_default_size(w.max(620), 720);
                tr();
            });
            h_row2.append(&b);
            (w, b)
        })
        .collect();

    let h_sp = gtk4::Box::new(Orientation::Horizontal, 0);
    h_sp.set_hexpand(true);
    h_row2.append(&h_sp);

    let btn_toggle_pop = Button::with_label("Toggle Popover");
    btn_toggle_pop.add_css_class("proto-chip");
    btn_toggle_pop.set_focusable(false);
    let btn_add_riff = Button::with_label("+12s Riff");
    btn_add_riff.add_css_class("proto-chip");
    btn_add_riff.set_focusable(false);
    let btn_reset = Button::with_label("Reset");
    btn_reset.add_css_class("proto-chip");
    btn_reset.set_focusable(false);
    h_row2.append(&btn_toggle_pop);
    h_row2.append(&btn_add_riff);
    h_row2.append(&btn_reset);
    harness.append(&h_row2);

    let state_box = gtk4::Box::new(Orientation::Vertical, 0);
    state_box.add_css_class("proto-state-box");
    let state_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    state_lbl.add_css_class("proto-state-lbl");
    state_box.append(&state_lbl);
    harness.append(&state_box);

    outer_col.append(&card_overlay);
    outer_col.append(&harness);
    window_overlay.set_child(Some(&outer_col));

    // ── Floating Bottom-Center Switcher Bar ────────────────────────────────
    let switcher = gtk4::Box::new(Orientation::Horizontal, 4);
    switcher.add_css_class("proto-switcher");
    switcher.set_halign(Align::Center);
    switcher.set_valign(Align::End);
    switcher.set_margin_bottom(12);
    let sw_prev = Button::with_label("←");
    sw_prev.add_css_class("proto-sw-btn");
    sw_prev.set_focusable(false);
    let sw_lbl = Label::builder().label(Variant::A.label()).build();
    sw_lbl.add_css_class("proto-sw-lbl");
    let sw_next = Button::with_label("→");
    sw_next.add_css_class("proto-sw-btn");
    sw_next.set_focusable(false);
    switcher.append(&sw_prev);
    switcher.append(&sw_lbl);
    switcher.append(&sw_next);
    window_overlay.add_overlay(&switcher);
    window_overlay.set_measure_overlay(&switcher, false);

    win.set_child(Some(&window_overlay));

    // ── Wire Actions ───────────────────────────────────────────────────────
    let toggle_popover = {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        Rc::new(move || {
            {
                let mut st = s.borrow_mut();
                if st.popover_open {
                    st.close_popover();
                } else {
                    st.open_popover();
                }
            }
            tr();
        })
    };
    {
        let tp = toggle_popover.clone();
        pill_a.connect_clicked(move |_| tp());
        let tp = toggle_popover.clone();
        pill_b.connect_clicked(move |_| tp());
        let tp = toggle_popover.clone();
        pill_c.connect_clicked(move |_| tp());
        let tp = toggle_popover.clone();
        btn_toggle_pop.connect_clicked(move |_| tp());
    }
    {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        btn_add_riff.connect_clicked(move |_| {
            s.borrow_mut().add_riff();
            tr();
        });
    }
    {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        let ae = a_entry.clone();
        btn_reset.connect_clicked(move |_| {
            s.borrow_mut().reset();
            ae.set_text("pneuma-riff-2026-12-27_1938");
            tr();
        });
    }

    // Pause / Clear buttons
    for b in [&a_pause_btn, &c_pause_btn] {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            {
                let mut st = s.borrow_mut();
                st.manual_paused = !st.manual_paused;
            }
            tr();
        });
    }
    for b in [&a_clear_btn, &c_clear_btn] {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            {
                let mut st = s.borrow_mut();
                st.capture = CaptureState::Empty;
                st.buffer_s = 0.0;
                st.snapshot_s = 0.0;
                st.snapshot_frozen = false;
                st.peaks_l.clear();
                st.peaks_r.clear();
                st.phrases.clear();
                st.auditioning = false;
                st.clamp_trim();
            }
            tr();
        });
    }

    // Audition buttons
    for b in [&a_play_btn, &b_play_btn, &c_play_btn] {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            {
                let mut st = s.borrow_mut();
                if st.effective_dur() <= 0.1 {
                    return;
                }
                st.auditioning = !st.auditioning;
                if st.auditioning && (st.playhead_s < st.trim_start || st.playhead_s >= st.trim_end) {
                    st.playhead_s = st.trim_start;
                }
            }
            tr();
        });
    }

    // Loop toggle (Variant C)
    {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        c_loop_btn.connect_clicked(move |_| {
            let mut st = s.borrow_mut();
            st.audition_loop = !st.audition_loop;
            drop(st);
            tr();
        });
    }

    // Format toggles
    for (btn, fmt) in [
        (&a_fmt_flac, ExportFormat::Flac),
        (&a_fmt_wav, ExportFormat::Wav),
        (&c_fmt_flac, ExportFormat::Flac),
        (&c_fmt_wav, ExportFormat::Wav),
    ] {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        btn.connect_clicked(move |_| {
            s.borrow_mut().format = fmt;
            tr();
        });
    }

    // Filename entry sync (Variant A)
    {
        let s = st_rc.clone();
        a_entry.connect_changed(move |e| {
            s.borrow_mut().filename = e.text().to_string();
        });
    }

    // Export actions (simulated in-memory only)
    let do_export = {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        Rc::new(move |fmt_override: Option<ExportFormat>| {
            {
                let mut st = s.borrow_mut();
                if st.effective_dur() <= 0.1 {
                    return;
                }
                let fmt = fmt_override.unwrap_or(st.format);
                st.format = fmt;
                let base = st.filename.trim();
                let name = if base.is_empty() { "recall-clip" } else { base };
                let out = format!("{name}.{}", fmt.ext());
                let len = (st.trim_end - st.trim_start).max(0.0);
                st.last_export = Some(format!("{out} ({len:.1}s, in-memory sim)"));
                st.toast = Some((format!("Saved (sim): ~/Documents/BIAS-FX2/recalls/{out}"), 60));
            }
            tr();
        })
    };
    {
        let de = do_export.clone();
        a_export_btn.connect_clicked(move |_| de(None));
        let de = do_export.clone();
        b_exp_flac.connect_clicked(move |_| de(Some(ExportFormat::Flac)));
        let de = do_export.clone();
        b_exp_wav.connect_clicked(move |_| de(Some(ExportFormat::Wav)));
        let de = do_export.clone();
        c_save_btn.connect_clicked(move |_| de(None));
    }

    // Variant B nudge buttons
    for (btn, is_start, delta) in [
        (&b_in_m, true, -0.5_f64),
        (&b_in_p, true, 0.5),
        (&b_out_m, false, -0.5),
        (&b_out_p, false, 0.5),
    ] {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        btn.connect_clicked(move |_| {
            {
                let mut st = s.borrow_mut();
                if is_start {
                    st.trim_start += delta;
                } else {
                    st.trim_end += delta;
                }
                st.clamp_trim();
            }
            tr();
        });
    }

    // Variant switcher
    let cycle_variant = {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        Rc::new(move |dir: i32| {
            {
                let mut st = s.borrow_mut();
                st.variant = if dir < 0 { st.variant.prev() } else { st.variant.next() };
            }
            tr();
        })
    };
    {
        let cv = cycle_variant.clone();
        sw_prev.connect_clicked(move |_| cv(-1));
        let cv = cycle_variant.clone();
        sw_next.connect_clicked(move |_| cv(1));
    }

    // Click-away dismissal inside card_overlay
    {
        let wc = GestureClick::new();
        wc.set_propagation_phase(PropagationPhase::Capture);
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        let wn = win.clone();
        let pb = popover_box.clone();
        let pa = pill_a.clone();
        let pbb = pill_b.clone();
        let pc = pill_c.clone();
        let h_box = harness.clone();
        let sw_box = switcher.clone();
        wc.connect_pressed(move |_g, _n, x, y| {
            if !s.borrow().popover_open {
                return;
            }
            let Some(picked) = wn.pick(x, y, gtk4::PickFlags::DEFAULT) else {
                return;
            };
            let inside = is_desc(&picked, pb.upcast_ref())
                || is_desc(&picked, pa.upcast_ref())
                || is_desc(&picked, pbb.upcast_ref())
                || is_desc(&picked, pc.upcast_ref())
                || is_desc(&picked, h_box.upcast_ref())
                || is_desc(&picked, sw_box.upcast_ref());
            if !inside {
                s.borrow_mut().close_popover();
                tr();
            }
        });
        win.add_controller(wc);
    }

    // Keyboard shortcuts (ignored while Entry/Text has focus)
    {
        let kc = EventControllerKey::new();
        kc.set_propagation_phase(PropagationPhase::Capture);
        let wn = win.clone();
        let s = st_rc.clone();
        let cv = cycle_variant.clone();
        let tr = trigger_refresh.clone();
        kc.connect_key_pressed(move |_c, keyval, _code, state| {
            if state.intersects(ModifierType::CONTROL_MASK | ModifierType::SUPER_MASK) {
                return glib::Propagation::Proceed;
            }
            let editable = RootExt::focus(&wn)
                .map(|fw| fw.is::<Text>() || fw.is::<Entry>())
                .unwrap_or(false);
            if keyval == Key::Escape {
                if editable {
                    RootExt::set_focus(&wn, None::<&Widget>);
                    return glib::Propagation::Stop;
                }
                if s.borrow().popover_open {
                    s.borrow_mut().close_popover();
                    tr();
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            if editable {
                return glib::Propagation::Proceed;
            }
            if keyval == Key::Left {
                cv(-1);
                return glib::Propagation::Stop;
            }
            if keyval == Key::Right {
                cv(1);
                return glib::Propagation::Stop;
            }
            if keyval == Key::space && s.borrow().popover_open {
                {
                    let mut st = s.borrow_mut();
                    if st.effective_dur() > 0.1 {
                        st.auditioning = !st.auditioning;
                    }
                }
                tr();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(kc);
    }

    // ── Master Refresh Function ────────────────────────────────────────────
    let refresh: Rc<dyn Fn()> = {
        let s = st_rc.clone();
        let co = card_overlay.clone();
        let pb = popover_box.clone();
        let pa = pill_a.clone();
        let p_a_dot = pill_a_dot.clone();
        let p_a_lbl = pill_a_lbl.clone();
        let pbb = pill_b.clone();
        let p_b_ic = pill_b_ic.clone();
        let p_b_lbl = pill_b_lbl.clone();
        let pc = pill_c.clone();
        let p_c_da = pill_c_da.clone();
        let ba = body_a.clone();
        let bb = body_b.clone();
        let bc = body_c.clone();
        let sw_l = sw_lbl.clone();
        let st_lbl = state_lbl.clone();
        let a_badge_c = a_badge.clone();
        let a_pause_c = a_pause_btn.clone();
        let a_play_c = a_play_btn.clone();
        let a_clear_c = a_clear_btn.clone();
        let a_export_c = a_export_btn.clone();
        let a_ff = a_fmt_flac.clone();
        let a_fw = a_fmt_wav.clone();
        let a_bb = a_bias_banner.clone();
        let a_wc = a_wave.clone();
        let a_tc = a_toast.clone();
        let b_badge_c = b_badge.clone();
        let b_meta_c = b_meta.clone();
        let b_bb = b_bias_banner.clone();
        let b_mm = b_minimap.clone();
        let b_wc = b_wave.clone();
        let b_sl = b_start_lbl.clone();
        let b_el = b_end_lbl.clone();
        let b_play_c = b_play_btn.clone();
        let b_ef = b_exp_flac.clone();
        let b_ew = b_exp_wav.clone();
        let b_tc = b_toast.clone();
        let c_badge_c = c_badge.clone();
        let c_rl = c_ring_lbl.clone();
        let c_rb = c_ring_bar.clone();
        let c_pause_c = c_pause_btn.clone();
        let c_clear_c = c_clear_btn.clone();
        let c_bb = c_bias_banner.clone();
        let c_pr = c_phrases_row.clone();
        let c_wc = c_wave.clone();
        let c_play_c = c_play_btn.clone();
        let c_loop_c = c_loop_btn.clone();
        let c_ff = c_fmt_flac.clone();
        let c_fw = c_fmt_wav.clone();
        let c_sv = c_save_btn.clone();
        let c_tc = c_toast.clone();
        let cap_btns_c = cap_btns;
        let width_btns_c = width_btns;
        let tr_self = trigger_refresh.clone();
        Rc::new(move || {
            let snap = {
                let st = s.borrow();
                (
                    st.variant,
                    st.popover_open,
                    st.capture,
                    st.manual_paused,
                    st.buffer_s,
                    st.effective_dur(),
                    st.snapshot_frozen,
                    st.behind_delta_s(),
                    st.trim_start,
                    st.trim_end,
                    st.auditioning,
                    st.audition_loop,
                    st.playhead_s,
                    st.format,
                    st.last_export.clone(),
                    st.toast.as_ref().map(|t| t.0.clone()),
                    st.card_w,
                    st.phrases.clone(),
                )
            };
            let (
                variant, open, capture, manual_paused, buffer_s, eff_dur, frozen, behind_s,
                trim_s, trim_e, auditioning, aud_loop, playhead_s, format, last_export,
                toast_msg, card_w, phrases,
            ) = snap;

            // Variant pill visibility
            pa.set_visible(variant == Variant::A);
            pbb.set_visible(variant == Variant::B);
            pc.set_visible(variant == Variant::C);
            sw_l.set_text(variant.label());

            // Pill styling & labels
            let is_paused = manual_paused || capture == CaptureState::SilencePaused;
            let is_bias_off = capture == CaptureState::BiasStopped;
            let is_empty = capture == CaptureState::Empty;
            for w in [pa.upcast_ref::<Widget>(), pbb.upcast_ref::<Widget>(), pc.upcast_ref::<Widget>()] {
                w.remove_css_class("recall-pill-open");
                w.remove_css_class("recall-pill-paused");
                w.remove_css_class("recall-pill-bias-off");
                if open {
                    w.add_css_class("recall-pill-open");
                }
                if is_paused {
                    w.add_css_class("recall-pill-paused");
                }
                if is_bias_off {
                    w.add_css_class("recall-pill-bias-off");
                }
            }
            let pill_txt = if is_bias_off {
                "No BIAS".to_string()
            } else if is_empty {
                "0:00".to_string()
            } else if is_paused {
                format!("{} · Idle", fmt_time(buffer_s))
            } else {
                fmt_time(buffer_s)
            };
            p_a_lbl.set_text(&pill_txt);
            p_b_lbl.set_visible(card_w >= 680);
            p_b_lbl.set_text(&if is_bias_off { "!".to_string() } else { fmt_time(buffer_s) });
            p_a_dot.queue_draw();
            p_b_ic.queue_draw();
            p_c_da.queue_draw();

            // Popover body & alignment
            ba.set_visible(variant == Variant::A);
            bb.set_visible(variant == Variant::B);
            bc.set_visible(variant == Variant::C);
            pb.set_visible(open);
            let align = variant.align();
            let pop_w = variant.popover_width();
            pb.set_size_request(pop_w, -1);
            let gtk_align = match align {
                DropdownAlign::Start => Align::Start,
                DropdownAlign::End => Align::End,
            };
            pb.set_halign(gtk_align);
            if open {
                let anchor: &Button = match variant {
                    Variant::A => &pa,
                    Variant::B => &pbb,
                    Variant::C => &pc,
                };
                let ov_w = if co.width() > 0 { co.width() } else { card_w };
                let ov_h = if co.height() > 0 { co.height() } else { 440 };
                let (ax, ay, aw, ah) = if let Some(b) = anchor.compute_bounds(&co) {
                    (b.x() as f64, b.y() as f64, b.width() as f64, b.height() as f64)
                } else {
                    let ax = match align {
                        DropdownAlign::Start => 16.0,
                        DropdownAlign::End => (ov_w - 140) as f64,
                    };
                    (ax, 120.0, 48.0, 30.0)
                };
                let pos = compute_floating_dropdown_pos(ax, ay, aw, ah, pop_w, ov_w, ov_h, 0, 120, ov_h, align);
                pb.set_margin_start(pos.margin_start);
                pb.set_margin_end(pos.margin_end);
                pb.set_margin_top(pos.margin_top);
                s.borrow_mut().last_pos = (pos.margin_start, pos.margin_end, pos.margin_top);
            }

            // Shared badge & banner states
            let badge_txt = if frozen {
                if behind_s >= 0.5 {
                    format!("FROZEN {} (+{behind_s:.0}s live)", fmt_time(eff_dur))
                } else {
                    format!("FROZEN {}", fmt_time(eff_dur))
                }
            } else {
                format!("LIVE {}", fmt_time(eff_dur))
            };
            for lbl in [&a_badge_c, &b_badge_c, &c_badge_c] {
                lbl.set_text(&badge_txt);
                lbl.remove_css_class("recall-frozen-badge");
                lbl.remove_css_class("recall-live-badge");
                lbl.add_css_class(if frozen { "recall-frozen-badge" } else { "recall-live-badge" });
            }
            for banner in [&a_bb, &b_bb, &c_bb] {
                banner.set_visible(is_bias_off);
            }

            let has_audio = eff_dur > 0.1;
            let pause_lbl = if manual_paused { "Resume" } else { "Pause" };
            a_pause_c.set_label(pause_lbl);
            c_pause_c.set_label(pause_lbl);
            a_clear_c.set_sensitive(has_audio);
            c_clear_c.set_sensitive(has_audio);
            a_export_c.set_sensitive(has_audio);
            b_ef.set_sensitive(has_audio);
            b_ew.set_sensitive(has_audio);
            c_sv.set_sensitive(has_audio);

            for (btn, idle_lbl, live_lbl) in [
                (&a_play_c, "▶ Audition", "■ Stop"),
                (&b_play_c, "▶ Play", "■ Stop"),
                (&c_play_c, "▶ Audition", "■ Stop"),
            ] {
                btn.set_sensitive(has_audio);
                btn.set_label(if auditioning { live_lbl } else { idle_lbl });
                if auditioning {
                    btn.add_css_class("playing");
                } else {
                    btn.remove_css_class("playing");
                }
            }
            if aud_loop {
                c_loop_c.add_css_class("chip-on");
            } else {
                c_loop_c.remove_css_class("chip-on");
            }
            for (btn, f) in [
                (&a_ff, ExportFormat::Flac),
                (&a_fw, ExportFormat::Wav),
                (&c_ff, ExportFormat::Flac),
                (&c_fw, ExportFormat::Wav),
            ] {
                if format == f {
                    btn.add_css_class("chip-on");
                } else {
                    btn.remove_css_class("chip-on");
                }
            }

            // Variant B text & redraw
            b_meta_c.set_text(&format!("{} / {}", fmt_time(eff_dur), fmt_time(MAX_BUFFER_S)));
            b_sl.set_text(&format!("In {}", fmt_time_tenth(trim_s)));
            b_el.set_text(&format!("Out {}", fmt_time_tenth(trim_e)));
            b_mm.queue_draw();
            b_wc.queue_draw();

            // Variant C ring bar & phrases
            c_rl.set_text(&format!("{} / {}", fmt_time(eff_dur), fmt_time(MAX_BUFFER_S)));
            c_rb.set_fraction((eff_dur / MAX_BUFFER_S).clamp(0.0, 1.0));
            c_rb.remove_css_class("paused");
            c_rb.remove_css_class("bias-off");
            if is_bias_off {
                c_rb.add_css_class("bias-off");
            } else if is_paused {
                c_rb.add_css_class("paused");
            }
            while let Some(child) = c_pr.first_child() {
                c_pr.remove(&child);
            }
            for p in &phrases {
                if p.start >= eff_dur {
                    continue;
                }
                let p_end = p.end.min(eff_dur);
                let len = (p_end - p.start).max(0.0);
                let is_latest = Some(p.idx) == phrases.last().map(|x| x.idx);
                let lbl = if is_latest {
                    format!("#{} Latest · {}", p.idx, fmt_time(len))
                } else {
                    format!("#{} {}", p.idx, fmt_time(len))
                };
                let b = Button::with_label(&lbl);
                b.add_css_class("recall-phrase-card");
                b.set_focusable(false);
                if (trim_s - p.start).abs() < 0.8 && (trim_e - p_end).abs() < 0.8 {
                    b.add_css_class("phrase-on");
                }
                let s_ph = s.clone();
                let tr_ph = tr_self.clone();
                let ps = p.start;
                let pe = p_end;
                b.connect_clicked(move |_| {
                    {
                        let mut st = s_ph.borrow_mut();
                        st.trim_start = ps;
                        st.trim_end = pe;
                        st.playhead_s = ps;
                        st.clamp_trim();
                    }
                    tr_ph();
                });
                c_pr.append(&b);
            }
            a_wc.queue_draw();
            c_wc.queue_draw();

            // Toasts
            for tl in [&a_tc, &b_tc, &c_tc] {
                if let Some(ref msg) = toast_msg {
                    tl.set_text(msg);
                    tl.set_visible(true);
                } else {
                    tl.set_visible(false);
                }
            }

            // Harness button highlights
            for (cs, b) in &cap_btns_c {
                b.remove_css_class("proto-chip-on");
                b.remove_css_class("proto-chip-red");
                if capture == *cs {
                    if *cs == CaptureState::BiasStopped {
                        b.add_css_class("proto-chip-red");
                    } else {
                        b.add_css_class("proto-chip-on");
                    }
                }
            }
            for (w, b) in &width_btns_c {
                if card_w == *w {
                    b.add_css_class("proto-chip-on");
                } else {
                    b.remove_css_class("proto-chip-on");
                }
            }

            // Live State Inspector
            let (ms, me, mt) = s.borrow().last_pos;
            let state_text = format!(
                "variant={} ({})  |  anchor={}  |  align={:?}  |  pos=(start={}, end={}, top={})\ncapture={} (manual_pause={})  |  snapshot_frozen={} (+{behind_s:.1}s behind)  |  buffer={}/5:00  |  card_w={}px\ntrim={}..{} ({:.1}s)  |  auditioning={} (playhead={}, loop={})  |  format={}  |  last_export={}",
                variant.key(),
                variant.label(),
                variant.anchor_desc(),
                align,
                ms,
                me,
                mt,
                capture.label(),
                manual_paused,
                frozen,
                fmt_time(buffer_s),
                card_w,
                fmt_time_tenth(trim_s),
                fmt_time_tenth(trim_e),
                (trim_e - trim_s).max(0.0),
                auditioning,
                fmt_time_tenth(playhead_s),
                aud_loop,
                format.label(),
                last_export.as_deref().unwrap_or("none"),
            );
            st_lbl.set_text(&state_text);
        })
    };
    *refresh_slot.borrow_mut() = Some(refresh.clone());
    refresh();

    // 50ms animation & simulated live capture tick
    {
        let s = st_rc.clone();
        let tr = trigger_refresh.clone();
        let p_a_dot = pill_a_dot.clone();
        let p_c_da = pill_c_da.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
            let mut need_full = false;
            let mut need_meter = false;
            {
                let mut st = s.borrow_mut();
                st.tick_phase += 0.05;
                if st.capture == CaptureState::Capturing && !st.manual_paused {
                    need_meter = true;
                    let old_sec = st.buffer_s.floor() as i64;
                    st.buffer_s = (st.buffer_s + 0.05).min(MAX_BUFFER_S);
                    if !st.snapshot_frozen {
                        st.snapshot_s = st.buffer_s;
                    }
                    if st.buffer_s.floor() as i64 != old_sec {
                        need_full = true;
                    }
                }
                if st.auditioning {
                    st.playhead_s += 0.05;
                    if st.playhead_s >= st.trim_end {
                        if st.audition_loop {
                            st.playhead_s = st.trim_start;
                        } else {
                            st.playhead_s = st.trim_start;
                            st.auditioning = false;
                        }
                    }
                    need_full = true;
                }
                if let Some((_, ref mut rem)) = st.toast {
                    if *rem > 0 {
                        *rem -= 1;
                    }
                    if *rem == 0 {
                        st.toast = None;
                        need_full = true;
                    }
                }
            }
            if need_full {
                tr();
            } else if need_meter {
                p_a_dot.queue_draw();
                p_c_da.queue_draw();
            }
            ControlFlow::Continue
        });
    }

    // Re-position popover on window resize / first map
    {
        let tr = trigger_refresh.clone();
        glib::idle_add_local_once(move || tr());
    }

    let ml_c = main_loop.clone();
    win.connect_close_request(move |_| {
        ml_c.quit();
        glib::Propagation::Proceed
    });

    win.present();
    main_loop.run();
}

fn build_bias_banner(st_rc: &Rc<RefCell<ProtoState>>, trigger_refresh: &Rc<dyn Fn()>) -> gtk4::Box {
    let banner = gtk4::Box::new(Orientation::Horizontal, 8);
    banner.add_css_class("recall-bias-banner");
    let lbl = Label::builder()
        .label("BIAS FX 2 not running — wet Recall Buffer paused (no dry DI fallback)")
        .xalign(0.0)
        .wrap(true)
        .hexpand(true)
        .build();
    lbl.add_css_class("recall-bias-banner-lbl");
    let btn = Button::with_label("Launch BIAS FX 2");
    btn.add_css_class("recall-action-btn");
    btn.set_focusable(false);
    let s = st_rc.clone();
    let tr = trigger_refresh.clone();
    btn.connect_clicked(move |_| {
        {
            let mut st = s.borrow_mut();
            st.capture = CaptureState::Capturing;
            st.manual_paused = false;
            st.toast = Some(("BIAS FX 2 simulated online — wet capture resumed".to_string(), 50));
        }
        tr();
    });
    banner.append(&lbl);
    banner.append(&btn);
    banner.set_visible(false);
    banner
}

fn is_desc(node: &Widget, ancestor: &Widget) -> bool {
    let mut cur = Some(node.clone());
    while let Some(w) = cur {
        if &w == ancestor {
            return true;
        }
        cur = w.parent();
    }
    false
}
