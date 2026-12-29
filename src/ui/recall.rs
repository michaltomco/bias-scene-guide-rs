//! Recall Buffer header pill, wide Variant B trim/export/Save-as-Lick popover
//! (`[Export File | Save as Lick]`, persistent `[▶]`/`[⟳]`, inline Undo toast),
//! and Settings drawer section.

use super::*;
use crate::audio_io::{AudioPlayback, WetAudioHub};
use crate::lick_library::{
    Lick, LickInstrument, SaveRecallLickRequest, default_recall_lick_instrument,
    default_recall_lick_title, parse_tags_csv, reconcile_licks_dir, save_recall_slice_as_lick,
    undo_saved_lick,
};
use crate::recall_buffer::{
    DEFAULT_WAVEFORM_BINS, DURATION_PRESETS_MINS, RecallAuditionEvent, RecallAuditionPlayer,
    RecallChangeCallback, RecallEngine, RecallExportFormat, RecallSnapshot, RecallStatus,
    SAMPLE_RATE, default_export_stem, expand_export_dir, export_recall_slice,
    normalize_recall_duration_mins, resolve_export_path,
};
use crate::util::{home_dir, local_timestamp_ymd_hm, recall_dir_path};
use gtk4::cairo::Context;
use gtk4::{Stack, StackTransitionType};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const CLEAR_CONFIRM_TIMEOUT_MS: u64 = 3_000;
const TOAST_SUCCESS_TIMEOUT_MS: u64 = 6_000;
const TOAST_UNDO_TIMEOUT_MS: u64 = 8_000;
const HANDLE_HIT_PX: f64 = 10.0;
const DRAG_SEEK_THRESHOLD_PX: f64 = 4.0;
const RECALL_POPOVER_BASE_W: i32 = 480;
const RECALL_POPOVER_MIN_W: i32 = 280;

const AMBER: (f64, f64, f64) = (0.918, 0.620, 0.141);
const CYAN: (f64, f64, f64) = (0.36, 0.74, 0.72);

thread_local! {
    pub(super) static RECALL_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RecallPopoverMode {
    #[default]
    ExportFile,
    SaveAsLick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecallToast {
    pub(super) message: String,
    pub(super) is_error: bool,
    pub(super) undo_lick_id: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) enum RecallUiEvent {
    EngineUpdated,
    Audition(RecallAuditionEvent),
    ExportDone(Result<PathBuf, String>),
    SaveLickDone(Result<Box<Lick>, String>),
}

pub(super) type RecallUiEmit = Arc<dyn Fn(RecallUiEvent) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecallDragMode {
    None,
    StartHandle,
    EndHandle,
    RangeBody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RecallSessionContext {
    preset: Option<(String, String)>,
    song: Option<(String, String)>,
    instrument: LickInstrument,
}

pub(super) fn format_ctx_chip_label(kind: &str, value: &str, attached: bool) -> String {
    if attached {
        format!("{kind}: {value} ×")
    } else {
        format!("+ {kind}")
    }
}

pub(super) fn format_saved_lick_toast(title: &str) -> String {
    format!("✓ Saved \"{title}\"")
}

fn build_ctx_chip(on_click: impl Fn() + 'static) -> (Button, Label) {
    let btn = Button::new();
    btn.add_css_class("recall-ctx-chip");
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    btn.set_visible(false);
    let lbl = Label::builder()
        .label("")
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(18)
        .build();
    btn.set_child(Some(&lbl));
    btn.connect_clicked(move |_| on_click());
    (btn, lbl)
}

fn refresh_ctx_chip(
    btn: Option<&Button>,
    lbl: Option<&Label>,
    kind: &str,
    ctx: Option<&(String, String)>,
    attached: bool,
    detach_tooltip: &str,
) {
    let (Some(btn), Some(lbl)) = (btn, lbl) else {
        return;
    };
    if let Some((_, value)) = ctx {
        lbl.set_text(&format_ctx_chip_label(kind, value, attached));
        if attached {
            btn.add_css_class("chip-on");
            btn.set_tooltip_text(Some(detach_tooltip));
        } else {
            btn.remove_css_class("chip-on");
            btn.set_tooltip_text(Some(&format!("Click to attach {kind}: {value}")));
        }
        btn.set_visible(true);
    } else {
        btn.set_visible(false);
    }
}

pub(super) fn format_recall_pill_label(status: RecallStatus, duration_s: f64) -> String {
    let ts = fmt_time(duration_s);
    match status {
        RecallStatus::Capturing => format!("● {ts}"),
        RecallStatus::Idle => format!("⏸ {ts} · Idle"),
        RecallStatus::Paused => format!("⏸ {ts} · Paused"),
        RecallStatus::SuppressedReamp => format!("⏸ {ts} · Re-amp"),
        RecallStatus::NoBias => "⊘ No BIAS".to_string(),
        RecallStatus::Empty => "○ 0:00".to_string(),
    }
}

pub(super) fn format_frozen_badge_label(snapshot_dur_s: f64, live_added_s: u64) -> String {
    let ts = fmt_time(snapshot_dur_s);
    if live_added_s > 0 {
        format!("FROZEN {ts} · +{live_added_s}s live")
    } else {
        format!("FROZEN {ts}")
    }
}

pub(super) fn recall_popover_width_for_overlay(overlay_w: i32) -> i32 {
    RECALL_POPOVER_BASE_W.min((overlay_w - 2 * DROPDOWN_EDGE_PAD).max(RECALL_POPOVER_MIN_W))
}

pub(super) fn classify_waveform_drag_target(
    x: f64,
    w: f64,
    dur: f64,
    trim_start: f64,
    trim_end: f64,
) -> RecallDragMode {
    if w <= 1.0 || dur <= 0.0 {
        return RecallDragMode::None;
    }
    let sx0 = (trim_start / dur).clamp(0.0, 1.0) * w;
    let sx1 = (trim_end / dur).clamp(0.0, 1.0) * w;
    let d0 = (x - sx0).abs();
    let d1 = (x - sx1).abs();
    if d0 <= HANDLE_HIT_PX && d0 <= d1 {
        RecallDragMode::StartHandle
    } else if d1 <= HANDLE_HIT_PX {
        RecallDragMode::EndHandle
    } else if x > sx0 && x < sx1 {
        RecallDragMode::RangeBody
    } else {
        RecallDragMode::None
    }
}

pub(super) struct RecallUiState {
    pub(super) enabled: bool,
    pub(super) duration_mins: u16,
    pub(super) export_format: RecallExportFormat,
    pub(super) export_dir: String,
    pub(super) engine: RecallEngine,
    pub(super) audition: RecallAuditionPlayer,
    pub(super) audition_loop: bool,
    pub(super) audition_loop_flag: Arc<AtomicBool>,
    pub(super) audition_bounds: Arc<Mutex<(usize, usize)>>,
    pub(super) audition_active_seq: Option<u64>,
    pub(super) snapshot: Option<RecallSnapshot>,
    pub(super) mode: RecallPopoverMode,
    pub(super) exporting: bool,
    pub(super) saving_lick: bool,
    pub(super) lick_instrument: LickInstrument,
    pub(super) lick_ctx_preset: Option<(String, String)>,
    pub(super) lick_attach_preset: bool,
    pub(super) lick_ctx_song: Option<(String, String)>,
    pub(super) lick_attach_song: bool,
    pub(super) clear_armed: bool,
    pub(super) clear_timer: Option<SourceId>,
    pub(super) toast: Option<RecallToast>,
    pub(super) toast_timer: Option<SourceId>,
    pub(super) ui_emit: Option<RecallUiEmit>,
    pub(super) drag_mode: RecallDragMode,
    pub(super) drag_moved: bool,
    pub(super) drag_start_x: f64,
    pub(super) drag_orig_start: f64,
    pub(super) drag_orig_end: f64,
    pub(super) syncing_settings: bool,
    // Header & popover widget handles (replaced on song layout rebuilds)
    pub(super) pill_btn: Option<Button>,
    pub(super) drawer: Option<gtk4::Box>,
    pub(super) refresh_badge_btn: Option<Button>,
    pub(super) pause_btn: Option<Button>,
    pub(super) clear_btn: Option<Button>,
    pub(super) bias_banner: Option<gtk4::Box>,
    pub(super) reamp_banner: Option<Label>,
    pub(super) wave_da: Option<DrawingArea>,
    pub(super) mode_export_btn: Option<Button>,
    pub(super) mode_lick_btn: Option<Button>,
    pub(super) rail_stack: Option<Stack>,
    pub(super) audition_btn: Option<Button>,
    pub(super) loop_btn: Option<Button>,
    pub(super) filename_entry: Option<Entry>,
    pub(super) fmt_flac_btn: Option<Button>,
    pub(super) fmt_wav_btn: Option<Button>,
    pub(super) export_btn: Option<Button>,
    pub(super) lick_title_entry: Option<Entry>,
    pub(super) lick_inst_bass_btn: Option<Button>,
    pub(super) lick_inst_guitar_btn: Option<Button>,
    pub(super) lick_tags_entry: Option<Entry>,
    pub(super) lick_preset_chip_btn: Option<Button>,
    pub(super) lick_preset_chip_lbl: Option<Label>,
    pub(super) lick_song_chip_btn: Option<Button>,
    pub(super) lick_song_chip_lbl: Option<Label>,
    pub(super) lick_save_btn: Option<Button>,
    pub(super) toast_box: Option<gtk4::Box>,
    pub(super) toast_lbl: Option<Label>,
    pub(super) toast_undo_btn: Option<Button>,
    // Settings drawer widget handles
    pub(super) settings_enable_sw: Option<kit::SwitchRow>,
    pub(super) settings_dur_seg: Option<kit::SegmentedGroup<u16>>,
    pub(super) settings_dir_entry: Option<Entry>,
}

impl RecallUiState {
    pub(super) fn new(
        hub: WetAudioHub,
        playback: Arc<dyn AudioPlayback>,
        enabled: bool,
        duration_mins: u16,
        export_format: RecallExportFormat,
        export_dir: String,
        ui_emit: RecallUiEmit,
    ) -> Self {
        let emit_eng = ui_emit.clone();
        let on_change: RecallChangeCallback = Arc::new(move || {
            emit_eng(RecallUiEvent::EngineUpdated);
        });
        let dur_norm = normalize_recall_duration_mins(duration_mins);
        Self {
            enabled,
            duration_mins: dur_norm,
            export_format,
            export_dir,
            engine: RecallEngine::new(hub, enabled, dur_norm, Some(on_change)),
            audition: RecallAuditionPlayer::new(playback),
            audition_loop: false,
            audition_loop_flag: Arc::new(AtomicBool::new(false)),
            audition_bounds: Arc::new(Mutex::new((0, 0))),
            audition_active_seq: None,
            snapshot: None,
            mode: RecallPopoverMode::ExportFile,
            exporting: false,
            saving_lick: false,
            lick_instrument: LickInstrument::Bass,
            lick_ctx_preset: None,
            lick_attach_preset: false,
            lick_ctx_song: None,
            lick_attach_song: false,
            clear_armed: false,
            clear_timer: None,
            toast: None,
            toast_timer: None,
            ui_emit: Some(ui_emit),
            drag_mode: RecallDragMode::None,
            drag_moved: false,
            drag_start_x: 0.0,
            drag_orig_start: 0.0,
            drag_orig_end: 0.0,
            syncing_settings: false,
            pill_btn: None,
            drawer: None,
            refresh_badge_btn: None,
            pause_btn: None,
            clear_btn: None,
            bias_banner: None,
            reamp_banner: None,
            wave_da: None,
            mode_export_btn: None,
            mode_lick_btn: None,
            rail_stack: None,
            audition_btn: None,
            loop_btn: None,
            filename_entry: None,
            fmt_flac_btn: None,
            fmt_wav_btn: None,
            export_btn: None,
            lick_title_entry: None,
            lick_inst_bass_btn: None,
            lick_inst_guitar_btn: None,
            lick_tags_entry: None,
            lick_preset_chip_btn: None,
            lick_preset_chip_lbl: None,
            lick_song_chip_btn: None,
            lick_song_chip_lbl: None,
            lick_save_btn: None,
            toast_box: None,
            toast_lbl: None,
            toast_undo_btn: None,
            settings_enable_sw: None,
            settings_dur_seg: None,
            settings_dir_entry: None,
        }
    }

    pub(super) fn stop_audition(&mut self) {
        self.audition.stop();
        self.audition_active_seq = None;
    }

    pub(super) fn cancel_clear_timer(&mut self) {
        if let Some(tid) = self.clear_timer.take() {
            tid.remove();
        }
        self.clear_armed = false;
    }

    pub(super) fn cancel_toast_timer(&mut self) {
        if let Some(tid) = self.toast_timer.take() {
            tid.remove();
        }
    }

    pub(super) fn sync_audition_bounds(&self) {
        if let Some(ref snap) = self.snapshot {
            let range = snap.trim_frame_range();
            *self.audition_bounds.lock().unwrap() = range;
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.stop_audition();
        self.cancel_clear_timer();
        self.cancel_toast_timer();
        self.snapshot = None;
        self.engine.shutdown();
    }
}

pub(super) fn build_recall_pill(app: &Rc<RefCell<App>>) -> Button {
    let btn = Button::with_label("○ 0:00");
    btn.add_css_class("recall-pill");
    btn.set_valign(Align::Center);
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    btn.set_tooltip_text(Some("Recall Buffer (wet post-BIAS FX 2)"));
    let app_c = app.clone();
    btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_c, ToolbarDropdown::Recall);
    });
    btn
}

pub(super) fn build_recall_drawer(app: &Rc<RefCell<App>>) -> (gtk4::Box, RecallDrawerWidgets) {
    let drawer = gtk4::Box::new(Orientation::Vertical, 8);
    drawer.add_css_class("recall-popover");
    drawer.set_visible(false);

    // Header strip: title + clickable frozen refresh badge + spacer + Pause/Resume + two-step Clear
    let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let title = Label::builder().label("Recall Buffer").xalign(0.0).build();
    title.add_css_class("recall-title");

    let refresh_badge_btn = Button::with_label("FROZEN 0:00");
    refresh_badge_btn.add_css_class("recall-frozen-badge");
    refresh_badge_btn.set_focusable(false);
    refresh_badge_btn.set_focus_on_click(false);
    refresh_badge_btn.set_tooltip_text(Some("Click to refresh snapshot from live Recall Buffer"));
    let app_rf = app.clone();
    refresh_badge_btn.connect_clicked(move |_| {
        refresh_recall_snapshot(&app_rf);
    });

    let sp = gtk4::Box::new(Orientation::Horizontal, 0);
    sp.set_hexpand(true);

    let pause_btn = Button::with_label("Pause");
    pause_btn.add_css_class("recall-action-btn");
    pause_btn.set_focusable(false);
    pause_btn.set_focus_on_click(false);
    let app_pb = app.clone();
    pause_btn.connect_clicked(move |_| {
        {
            let mut a = app_pb.borrow_mut();
            let _ = a.recall.engine.toggle_manual_paused();
        }
        refresh_recall_ui(&app_pb.borrow());
    });

    let clear_btn = Button::with_label("Clear");
    clear_btn.add_css_class("recall-action-btn");
    clear_btn.set_focusable(false);
    clear_btn.set_focus_on_click(false);
    let app_cb = app.clone();
    clear_btn.connect_clicked(move |_| on_recall_clear_clicked(&app_cb));

    hdr.append(&title);
    hdr.append(&refresh_badge_btn);
    hdr.append(&sp);
    hdr.append(&pause_btn);
    hdr.append(&clear_btn);
    drawer.append(&hdr);

    // Explicit "BIAS FX 2 not running" banner (no silent dry DI fallback)
    let bias_banner = gtk4::Box::new(Orientation::Horizontal, 8);
    bias_banner.add_css_class("recall-bias-banner");
    bias_banner.set_visible(false);
    let bias_msg = Label::builder()
        .label("BIAS FX 2 not running — wet Recall Buffer paused (no dry DI fallback)")
        .xalign(0.0)
        .wrap(true)
        .hexpand(true)
        .build();
    bias_msg.add_css_class("recall-bias-banner-lbl");
    let launch_btn = Button::with_label("Launch BIAS FX 2");
    launch_btn.add_css_class("recall-action-btn");
    launch_btn.set_focusable(false);
    launch_btn.set_focus_on_click(false);
    launch_btn.connect_clicked(move |_| {
        std::thread::spawn(hypr::launch_bias_fx2);
    });
    bias_banner.append(&bias_msg);
    bias_banner.append(&launch_btn);
    drawer.append(&bias_banner);

    // Re-amp suppression notice
    let reamp_banner = Label::builder()
        .label("Offline re-amp active — Recall Buffer paused to protect buffered audio.")
        .xalign(0.0)
        .wrap(true)
        .build();
    reamp_banner.add_css_class("recall-reamp-banner");
    reamp_banner.set_visible(false);
    drawer.append(&reamp_banner);

    // Full-width single-track mirror stereo Cairo waveform
    let wave_da = DrawingArea::new();
    wave_da.add_css_class("recall-wave-box");
    wave_da.set_content_height(84);
    wave_da.set_hexpand(true);
    let app_wd = app.clone();
    wave_da.set_draw_func(move |_da, cr, w, h| {
        draw_recall_waveform(cr, w as f64, h as f64, &app_wd.borrow().recall);
    });
    wire_recall_waveform_drag(&wave_da, app);
    drawer.append(&wave_da);

    // Variant B segmented mode switch: [Export File | Save as Lick]
    let mode_seg = gtk4::Box::new(Orientation::Horizontal, 2);
    mode_seg.add_css_class("seg-group");
    mode_seg.set_homogeneous(true);

    let mode_export_btn = Button::with_label("Export File");
    mode_export_btn.add_css_class("seg-btn");
    mode_export_btn.add_css_class("recall-mode-tab");
    mode_export_btn.add_css_class("seg-on");
    mode_export_btn.set_hexpand(true);
    mode_export_btn.set_focusable(false);
    mode_export_btn.set_focus_on_click(false);
    let app_me = app.clone();
    mode_export_btn.connect_clicked(move |_| {
        app_me.borrow_mut().recall.mode = RecallPopoverMode::ExportFile;
        refresh_recall_ui(&app_me.borrow());
    });

    let mode_lick_btn = Button::with_label("Save as Lick");
    mode_lick_btn.add_css_class("seg-btn");
    mode_lick_btn.add_css_class("recall-mode-tab");
    mode_lick_btn.set_hexpand(true);
    mode_lick_btn.set_focusable(false);
    mode_lick_btn.set_focus_on_click(false);
    let app_ml = app.clone();
    mode_lick_btn.connect_clicked(move |_| {
        app_ml.borrow_mut().recall.mode = RecallPopoverMode::SaveAsLick;
        refresh_recall_ui(&app_ml.borrow());
    });

    mode_seg.append(&mode_export_btn);
    mode_seg.append(&mode_lick_btn);
    drawer.append(&mode_seg);

    // Bottom action row: persistent icon-only [▶] [⟳] + height-stable Stack(Export File | Save as Lick)
    let action_row = gtk4::Box::new(Orientation::Horizontal, 5);

    let aud_box = gtk4::Box::new(Orientation::Horizontal, 4);
    aud_box.set_valign(Align::Start);

    let audition_btn = Button::with_label("▶");
    audition_btn.add_css_class("recall-action-btn");
    audition_btn.add_css_class("recall-icon-btn");
    audition_btn.set_focusable(false);
    audition_btn.set_focus_on_click(false);
    audition_btn.set_tooltip_text(Some("Audition selection (Space)"));
    let app_aud = app.clone();
    audition_btn.connect_clicked(move |_| toggle_recall_audition(&app_aud));

    let loop_btn = Button::with_label("⟳");
    loop_btn.add_css_class("recall-action-btn");
    loop_btn.add_css_class("recall-icon-btn");
    loop_btn.set_focusable(false);
    loop_btn.set_focus_on_click(false);
    loop_btn.set_tooltip_text(Some("Loop audition selection"));
    let app_lp = app.clone();
    loop_btn.connect_clicked(move |_| {
        {
            let mut a = app_lp.borrow_mut();
            a.recall.audition_loop = !a.recall.audition_loop;
            let on = a.recall.audition_loop;
            a.recall.audition_loop_flag.store(on, Ordering::Release);
        }
        refresh_recall_ui(&app_lp.borrow());
    });

    aud_box.append(&audition_btn);
    aud_box.append(&loop_btn);
    action_row.append(&aud_box);

    let rail_stack = Stack::new();
    rail_stack.set_hexpand(true);
    rail_stack.set_vhomogeneous(true);
    rail_stack.set_hhomogeneous(true);
    rail_stack.set_transition_type(StackTransitionType::None);

    // Export File page: [filename Entry] [FLAC | WAV] [Export]
    let export_page = gtk4::Box::new(Orientation::Vertical, 0);
    let export_row = gtk4::Box::new(Orientation::Horizontal, 5);
    export_row.set_valign(Align::Start);

    let filename_entry = Entry::new();
    filename_entry.add_css_class("recall-entry");
    filename_entry.set_hexpand(true);
    filename_entry.set_placeholder_text(Some("recall-filename"));

    let fmt_box = gtk4::Box::new(Orientation::Horizontal, 2);
    let fmt_flac_btn = Button::with_label("FLAC");
    fmt_flac_btn.add_css_class("recall-action-btn");
    fmt_flac_btn.set_focusable(false);
    fmt_flac_btn.set_focus_on_click(false);
    let app_fl = app.clone();
    fmt_flac_btn
        .connect_clicked(move |_| set_recall_export_format(&app_fl, RecallExportFormat::Flac));

    let fmt_wav_btn = Button::with_label("WAV");
    fmt_wav_btn.add_css_class("recall-action-btn");
    fmt_wav_btn.set_focusable(false);
    fmt_wav_btn.set_focus_on_click(false);
    let app_wv = app.clone();
    fmt_wav_btn
        .connect_clicked(move |_| set_recall_export_format(&app_wv, RecallExportFormat::Wav));
    fmt_box.append(&fmt_flac_btn);
    fmt_box.append(&fmt_wav_btn);

    let export_btn = Button::with_label("Export");
    export_btn.add_css_class("recall-export-btn");
    export_btn.set_focusable(false);
    export_btn.set_focus_on_click(false);
    let app_ex = app.clone();
    export_btn.connect_clicked(move |_| start_recall_export(&app_ex));

    export_row.append(&filename_entry);
    export_row.append(&fmt_box);
    export_row.append(&export_btn);
    export_page.append(&export_row);
    rail_stack.add_named(&export_page, Some("export"));

    // Save as Lick page:
    // Row 1: [Title Entry] [Bass | Guitar] [Save]
    // Row 2: [Tags Entry] [Preset chip] [Song chip]
    let lick_page = gtk4::Box::new(Orientation::Vertical, 5);

    let lick_row1 = gtk4::Box::new(Orientation::Horizontal, 5);
    let lick_title_entry = Entry::new();
    lick_title_entry.add_css_class("recall-entry");
    lick_title_entry.set_hexpand(true);
    lick_title_entry.set_placeholder_text(Some("Lick title"));
    let app_lt = app.clone();
    lick_title_entry.connect_activate(move |_| start_recall_save_lick(&app_lt));

    let inst_box = gtk4::Box::new(Orientation::Horizontal, 2);
    let lick_inst_bass_btn = Button::with_label("Bass");
    lick_inst_bass_btn.add_css_class("recall-action-btn");
    lick_inst_bass_btn.add_css_class("recall-inst-btn");
    lick_inst_bass_btn.set_focusable(false);
    lick_inst_bass_btn.set_focus_on_click(false);
    let app_ib = app.clone();
    lick_inst_bass_btn.connect_clicked(move |_| {
        app_ib.borrow_mut().recall.lick_instrument = LickInstrument::Bass;
        refresh_recall_ui(&app_ib.borrow());
    });

    let lick_inst_guitar_btn = Button::with_label("Guitar");
    lick_inst_guitar_btn.add_css_class("recall-action-btn");
    lick_inst_guitar_btn.add_css_class("recall-inst-btn");
    lick_inst_guitar_btn.set_focusable(false);
    lick_inst_guitar_btn.set_focus_on_click(false);
    let app_ig = app.clone();
    lick_inst_guitar_btn.connect_clicked(move |_| {
        app_ig.borrow_mut().recall.lick_instrument = LickInstrument::Guitar;
        refresh_recall_ui(&app_ig.borrow());
    });
    inst_box.append(&lick_inst_bass_btn);
    inst_box.append(&lick_inst_guitar_btn);

    let lick_save_btn = Button::with_label("Save");
    lick_save_btn.add_css_class("recall-export-btn");
    lick_save_btn.set_focusable(false);
    lick_save_btn.set_focus_on_click(false);
    let app_sv = app.clone();
    lick_save_btn.connect_clicked(move |_| start_recall_save_lick(&app_sv));

    lick_row1.append(&lick_title_entry);
    lick_row1.append(&inst_box);
    lick_row1.append(&lick_save_btn);
    lick_page.append(&lick_row1);

    let lick_row2 = gtk4::Box::new(Orientation::Horizontal, 5);
    let lick_tags_entry = Entry::new();
    lick_tags_entry.add_css_class("recall-entry");
    lick_tags_entry.set_hexpand(true);
    lick_tags_entry.set_width_chars(10);
    lick_tags_entry.set_placeholder_text(Some("tags, comma-separated"));
    let app_tg = app.clone();
    lick_tags_entry.connect_activate(move |_| start_recall_save_lick(&app_tg));

    let app_pc = app.clone();
    let (lick_preset_chip_btn, lick_preset_chip_lbl) = build_ctx_chip(move || {
        {
            let mut a = app_pc.borrow_mut();
            a.recall.lick_attach_preset = !a.recall.lick_attach_preset;
        }
        refresh_recall_ui(&app_pc.borrow());
    });

    let app_sc = app.clone();
    let (lick_song_chip_btn, lick_song_chip_lbl) = build_ctx_chip(move || {
        {
            let mut a = app_sc.borrow_mut();
            a.recall.lick_attach_song = !a.recall.lick_attach_song;
        }
        refresh_recall_ui(&app_sc.borrow());
    });

    lick_row2.append(&lick_tags_entry);
    lick_row2.append(&lick_preset_chip_btn);
    lick_row2.append(&lick_song_chip_btn);
    lick_page.append(&lick_row2);
    rail_stack.add_named(&lick_page, Some("lick"));
    rail_stack.set_visible_child_name("export");

    action_row.append(&rail_stack);
    drawer.append(&action_row);

    // Inline confirmation / error / Undo toast row
    let toast_box = gtk4::Box::new(Orientation::Horizontal, 6);
    toast_box.add_css_class("recall-toast-row");
    toast_box.set_visible(false);
    let toast_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .wrap(true)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::Middle)
        .build();
    toast_lbl.add_css_class("recall-toast");
    let toast_undo_btn = Button::with_label("Undo");
    toast_undo_btn.add_css_class("recall-undo-btn");
    toast_undo_btn.set_focusable(false);
    toast_undo_btn.set_focus_on_click(false);
    toast_undo_btn.set_visible(false);
    let app_un = app.clone();
    toast_undo_btn.connect_clicked(move |_| on_recall_undo_saved_lick(&app_un));
    toast_box.append(&toast_lbl);
    toast_box.append(&toast_undo_btn);
    drawer.append(&toast_box);

    let widgets = RecallDrawerWidgets {
        refresh_badge_btn,
        pause_btn,
        clear_btn,
        bias_banner,
        reamp_banner,
        wave_da,
        mode_export_btn,
        mode_lick_btn,
        rail_stack,
        audition_btn,
        loop_btn,
        filename_entry,
        fmt_flac_btn,
        fmt_wav_btn,
        export_btn,
        lick_title_entry,
        lick_inst_bass_btn,
        lick_inst_guitar_btn,
        lick_tags_entry,
        lick_preset_chip_btn,
        lick_preset_chip_lbl,
        lick_song_chip_btn,
        lick_song_chip_lbl,
        lick_save_btn,
        toast_box,
        toast_lbl,
        toast_undo_btn,
    };
    (drawer, widgets)
}

pub(super) struct RecallDrawerWidgets {
    pub(super) refresh_badge_btn: Button,
    pub(super) pause_btn: Button,
    pub(super) clear_btn: Button,
    pub(super) bias_banner: gtk4::Box,
    pub(super) reamp_banner: Label,
    pub(super) wave_da: DrawingArea,
    pub(super) mode_export_btn: Button,
    pub(super) mode_lick_btn: Button,
    pub(super) rail_stack: Stack,
    pub(super) audition_btn: Button,
    pub(super) loop_btn: Button,
    pub(super) filename_entry: Entry,
    pub(super) fmt_flac_btn: Button,
    pub(super) fmt_wav_btn: Button,
    pub(super) export_btn: Button,
    pub(super) lick_title_entry: Entry,
    pub(super) lick_inst_bass_btn: Button,
    pub(super) lick_inst_guitar_btn: Button,
    pub(super) lick_tags_entry: Entry,
    pub(super) lick_preset_chip_btn: Button,
    pub(super) lick_preset_chip_lbl: Label,
    pub(super) lick_song_chip_btn: Button,
    pub(super) lick_song_chip_lbl: Label,
    pub(super) lick_save_btn: Button,
    pub(super) toast_box: gtk4::Box,
    pub(super) toast_lbl: Label,
    pub(super) toast_undo_btn: Button,
}

impl RecallUiState {
    pub(super) fn attach_header_widgets(
        &mut self,
        pill_btn: Button,
        drawer: gtk4::Box,
        w: RecallDrawerWidgets,
    ) {
        self.pill_btn = Some(pill_btn);
        self.drawer = Some(drawer);
        self.refresh_badge_btn = Some(w.refresh_badge_btn);
        self.pause_btn = Some(w.pause_btn);
        self.clear_btn = Some(w.clear_btn);
        self.bias_banner = Some(w.bias_banner);
        self.reamp_banner = Some(w.reamp_banner);
        self.wave_da = Some(w.wave_da);
        self.mode_export_btn = Some(w.mode_export_btn);
        self.mode_lick_btn = Some(w.mode_lick_btn);
        self.rail_stack = Some(w.rail_stack);
        self.audition_btn = Some(w.audition_btn);
        self.loop_btn = Some(w.loop_btn);
        self.filename_entry = Some(w.filename_entry);
        self.fmt_flac_btn = Some(w.fmt_flac_btn);
        self.fmt_wav_btn = Some(w.fmt_wav_btn);
        self.export_btn = Some(w.export_btn);
        self.lick_title_entry = Some(w.lick_title_entry);
        self.lick_inst_bass_btn = Some(w.lick_inst_bass_btn);
        self.lick_inst_guitar_btn = Some(w.lick_inst_guitar_btn);
        self.lick_tags_entry = Some(w.lick_tags_entry);
        self.lick_preset_chip_btn = Some(w.lick_preset_chip_btn);
        self.lick_preset_chip_lbl = Some(w.lick_preset_chip_lbl);
        self.lick_song_chip_btn = Some(w.lick_song_chip_btn);
        self.lick_song_chip_lbl = Some(w.lick_song_chip_lbl);
        self.lick_save_btn = Some(w.lick_save_btn);
        self.toast_box = Some(w.toast_box);
        self.toast_lbl = Some(w.toast_lbl);
        self.toast_undo_btn = Some(w.toast_undo_btn);
    }
}

pub(super) fn append_recall_settings_section(app: &Rc<RefCell<App>>, container: &gtk4::Box) {
    let ctx = app.borrow().kit_ctx();
    container.append(&kit::section_header("RECALL BUFFER"));

    let (init_enabled, init_dur, init_dir) = {
        let a = app.borrow();
        (
            a.recall.enabled,
            a.recall.duration_mins,
            a.recall.export_dir.clone(),
        )
    };

    let app_ec = app.clone();
    let enable_sw = kit::switch_row(
        "Enable Recall Buffer",
        init_enabled,
        None,
        &ctx,
        move |on| {
            let (should_close, follow) = {
                let mut a = app_ec.borrow_mut();
                if a.recall.syncing_settings || a.recall.enabled == on {
                    return;
                }
                a.recall.enabled = on;
                a.recall.engine.set_enabled(on);
                let follow = if !on {
                    let (_, follow) =
                        dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
                    a.recall.snapshot = None;
                    follow
                } else {
                    PlaybackFollowUps::default()
                };
                (!on && a.dropdowns.is_open(ToolbarDropdown::Recall), follow)
            };
            run_playback_followups(&app_ec, follow);
            if should_close {
                set_toolbar_dropdown_open(&app_ec, ToolbarDropdown::Recall, false);
            }
            refresh_recall_ui(&app_ec.borrow());
            schedule_prefs_save(&app_ec, true);
        },
    );
    container.append(&enable_sw.row);

    let app_db = app.clone();
    let dur_seg = kit::segmented_group(
        &[
            (DURATION_PRESETS_MINS[0], "2m", None),
            (DURATION_PRESETS_MINS[1], "5m", None),
            (DURATION_PRESETS_MINS[2], "10m", None),
        ],
        init_dur,
        &ctx,
        move |mins| {
            {
                let mut a = app_db.borrow_mut();
                let norm = a.recall.engine.set_duration_mins(mins);
                a.recall.duration_mins = norm;
            }
            refresh_recall_ui(&app_db.borrow());
            schedule_prefs_save(&app_db, true);
        },
    );
    container.append(&dur_seg.widget);

    container.append(&kit::section_header("RECALL EXPORT DIR"));

    let dir_row = gtk4::Box::new(Orientation::Horizontal, 6);
    dir_row.set_valign(Align::Center);
    let dir_entry = Entry::new();
    kit::add_class(&dir_entry, kit::UiClass::Input);
    dir_entry.set_hexpand(true);
    dir_entry.set_placeholder_text(Some("~/Documents/BIAS-FX2/recalls"));
    dir_entry.set_text(&init_dir);
    let app_de = app.clone();
    dir_entry.connect_changed(move |e| {
        let txt = e.text().trim().to_string();
        let changed = {
            let mut a = app_de.borrow_mut();
            if a.recall.syncing_settings || a.recall.export_dir == txt {
                false
            } else {
                a.recall.export_dir = txt;
                true
            }
        };
        if changed {
            schedule_prefs_save(&app_de, false);
        }
    });
    let browse_btn = kit::icon_btn(
        icons::UiIcon::Folder,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Choose export folder",
            shortcut: None,
            body: None,
        },
        &ctx,
    );
    browse_btn.button.set_focusable(false);
    browse_btn.button.set_focus_on_click(false);
    let app_br = app.clone();
    let dir_entry_br = dir_entry.clone();
    browse_btn.button.connect_clicked(move |_| {
        let win = app_br.borrow().win.clone();
        let dialog = FileDialog::builder()
            .title("Choose Recall Export Folder")
            .build();
        let entry_c = dir_entry_br.clone();
        let app_c = app_br.clone();
        dialog.select_folder(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
            if let Ok(file) = res
                && let Some(path) = file.path()
            {
                let path_str = path.to_string_lossy().to_string();
                entry_c.set_text(&path_str);
                app_c.borrow_mut().recall.export_dir = path_str;
                schedule_prefs_save(&app_c, true);
            }
        });
    });
    dir_row.append(&dir_entry);
    dir_row.append(&browse_btn.button);
    container.append(&dir_row);

    let mut a = app.borrow_mut();
    a.recall.settings_enable_sw = Some(enable_sw);
    a.recall.settings_dur_seg = Some(dur_seg);
    a.recall.settings_dir_entry = Some(dir_entry);
}

pub(super) fn refresh_recall_btn(a: &App) {
    let Some(ref btn) = a.recall.pill_btn else {
        return;
    };
    btn.set_visible(a.recall.enabled);
    if !a.recall.enabled {
        return;
    }
    let snap = a.recall.engine.ui_snapshot();
    btn.set_label(&format_recall_pill_label(snap.status, snap.duration_s));
    btn.set_sensitive(!a.rec_running());

    btn.remove_css_class("recall-pill-open");
    btn.remove_css_class("recall-pill-paused");
    btn.remove_css_class("recall-pill-bias-off");
    if a.dropdowns.is_open(ToolbarDropdown::Recall) {
        btn.add_css_class("recall-pill-open");
    } else {
        match snap.status {
            RecallStatus::NoBias => btn.add_css_class("recall-pill-bias-off"),
            RecallStatus::Idle | RecallStatus::Paused | RecallStatus::SuppressedReamp => {
                btn.add_css_class("recall-pill-paused");
            }
            RecallStatus::Capturing | RecallStatus::Empty => {}
        }
    }
}

pub(super) fn refresh_recall_ui(a: &App) {
    refresh_recall_btn(a);
    let eng_snap = a.recall.engine.ui_snapshot();

    if let Some(ref badge) = a.recall.refresh_badge_btn {
        let snap_dur = a
            .recall
            .snapshot
            .as_ref()
            .map(|s| s.duration_s())
            .unwrap_or(0.0);
        let live_added_s = eng_snap.live_added_frames / SAMPLE_RATE as u64;
        badge.set_label(&format_frozen_badge_label(snap_dur, live_added_s));
    }
    if let Some(ref pb) = a.recall.pause_btn {
        pb.set_label(if eng_snap.manual_paused {
            "Resume"
        } else {
            "Pause"
        });
    }
    if let Some(ref cb) = a.recall.clear_btn {
        if a.recall.clear_armed {
            cb.set_label("Confirm Clear?");
            cb.add_css_class("recall-clear-confirm");
        } else {
            cb.set_label("Clear");
            cb.remove_css_class("recall-clear-confirm");
        }
        let has_audio = eng_snap.filled_frames > 0
            || a.recall
                .snapshot
                .as_ref()
                .is_some_and(|s| s.frame_count() > 0);
        cb.set_sensitive(has_audio);
    }
    if let Some(ref b) = a.recall.bias_banner {
        b.set_visible(eng_snap.status == RecallStatus::NoBias);
    }
    if let Some(ref rb) = a.recall.reamp_banner {
        rb.set_visible(eng_snap.status == RecallStatus::SuppressedReamp);
    }

    let has_snap = a
        .recall
        .snapshot
        .as_ref()
        .is_some_and(|s| s.frame_count() > 0);
    let is_playing = a.recall.audition.is_playing();
    if let Some(ref mb) = a.recall.mode_export_btn {
        if a.recall.mode == RecallPopoverMode::ExportFile {
            mb.add_css_class("seg-on");
        } else {
            mb.remove_css_class("seg-on");
        }
    }
    if let Some(ref mb) = a.recall.mode_lick_btn {
        if a.recall.mode == RecallPopoverMode::SaveAsLick {
            mb.add_css_class("seg-on");
        } else {
            mb.remove_css_class("seg-on");
        }
    }
    if let Some(ref st) = a.recall.rail_stack {
        let target = match a.recall.mode {
            RecallPopoverMode::ExportFile => "export",
            RecallPopoverMode::SaveAsLick => "lick",
        };
        if st.visible_child_name().as_deref() != Some(target) {
            st.set_visible_child_name(target);
        }
    }
    if let Some(ref ab) = a.recall.audition_btn {
        ab.set_sensitive(has_snap);
        if is_playing {
            ab.set_label("■");
            ab.add_css_class("playing");
            ab.set_tooltip_text(Some("Stop audition (Space)"));
        } else {
            ab.set_label("▶");
            ab.remove_css_class("playing");
            ab.set_tooltip_text(Some("Audition selection (Space)"));
        }
    }
    if let Some(ref lb) = a.recall.loop_btn {
        if a.recall.audition_loop {
            lb.add_css_class("chip-on");
        } else {
            lb.remove_css_class("chip-on");
        }
    }
    if let Some(ref fb) = a.recall.fmt_flac_btn {
        if a.recall.export_format == RecallExportFormat::Flac {
            fb.add_css_class("chip-on");
        } else {
            fb.remove_css_class("chip-on");
        }
    }
    if let Some(ref wb) = a.recall.fmt_wav_btn {
        if a.recall.export_format == RecallExportFormat::Wav {
            wb.add_css_class("chip-on");
        } else {
            wb.remove_css_class("chip-on");
        }
    }
    if let Some(ref eb) = a.recall.export_btn {
        eb.set_label(if a.recall.exporting {
            "Exporting…"
        } else {
            "Export"
        });
        eb.set_sensitive(has_snap && !a.recall.exporting);
    }
    if let Some(ref bb) = a.recall.lick_inst_bass_btn {
        if a.recall.lick_instrument == LickInstrument::Bass {
            bb.add_css_class("chip-on");
        } else {
            bb.remove_css_class("chip-on");
        }
    }
    if let Some(ref gb) = a.recall.lick_inst_guitar_btn {
        if a.recall.lick_instrument == LickInstrument::Guitar {
            gb.add_css_class("chip-on");
        } else {
            gb.remove_css_class("chip-on");
        }
    }
    refresh_ctx_chip(
        a.recall.lick_preset_chip_btn.as_ref(),
        a.recall.lick_preset_chip_lbl.as_ref(),
        "Preset",
        a.recall.lick_ctx_preset.as_ref(),
        a.recall.lick_attach_preset,
        "Click to detach active Preset from this Lick",
    );
    refresh_ctx_chip(
        a.recall.lick_song_chip_btn.as_ref(),
        a.recall.lick_song_chip_lbl.as_ref(),
        "Song",
        a.recall.lick_ctx_song.as_ref(),
        a.recall.lick_attach_song,
        "Click to detach loaded Song from this Lick",
    );
    if let Some(ref sb) = a.recall.lick_save_btn {
        sb.set_label(if a.recall.saving_lick {
            "Saving…"
        } else {
            "Save"
        });
        sb.set_sensitive(has_snap && !a.recall.saving_lick);
    }
    if let Some(ref tb) = a.recall.toast_box {
        if let Some(ref toast) = a.recall.toast {
            if let Some(ref tl) = a.recall.toast_lbl {
                tl.set_text(&toast.message);
                if toast.is_error {
                    tl.add_css_class("recall-toast-err");
                } else {
                    tl.remove_css_class("recall-toast-err");
                }
            }
            if let Some(ref ub) = a.recall.toast_undo_btn {
                ub.set_visible(toast.undo_lick_id.is_some());
            }
            tb.set_visible(true);
        } else {
            if let Some(ref tl) = a.recall.toast_lbl {
                tl.set_text("");
            }
            if let Some(ref ub) = a.recall.toast_undo_btn {
                ub.set_visible(false);
            }
            tb.set_visible(false);
        }
    }
    if let Some(ref da) = a.recall.wave_da {
        da.queue_draw();
    }
}

fn resolve_active_recall_context(a: &App) -> RecallSessionContext {
    let in_lick = a.licks.in_lick_mode();
    let preset = if in_lick {
        a.licks.active_lick.as_ref().and_then(|l| {
            let uuid = l.preset_uuid.as_deref().filter(|s| !s.is_empty())?;
            let name = l
                .preset_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(uuid);
            Some((uuid.to_string(), name.to_string()))
        })
    } else {
        None
    }
    .or_else(|| match a.setup_session.active_setup() {
        ActiveSetup::StandalonePreset { uuid, name, .. } if !uuid.is_empty() => {
            Some((uuid.clone(), name.clone()))
        }
        ActiveSetup::PresetSet { set: ps, .. } => ps
            .member_uuids
            .first()
            .filter(|u| !u.is_empty())
            .map(|u| (u.clone(), ps.label.clone())),
        ActiveSetup::NoPreset | ActiveSetup::StandalonePreset { .. } => None,
    });

    let song = if !in_lick {
        a.setup_session
            .song()
            .map(|s| (s.slug.clone(), s.title.clone()))
    } else {
        None
    };

    let preset_inst = if in_lick {
        a.licks
            .active_lick
            .as_ref()
            .and_then(|l| l.instrument.map(|i| i.as_str()))
    } else {
        a.setup_session.active_setup().instrument()
    };
    let song_inst = if !in_lick {
        Some(a.setup_session.timeline_inst())
    } else {
        None
    };
    let instrument = default_recall_lick_instrument(preset_inst, song_inst);

    RecallSessionContext {
        preset,
        song,
        instrument,
    }
}

pub(super) fn on_recall_open(app: &Rc<RefCell<App>>) {
    let (file_entry, default_stem, title_entry, default_title, tags_entry) = {
        let mut a = app.borrow_mut();
        a.recall.cancel_clear_timer();
        let snap = a.recall.engine.take_snapshot(DEFAULT_WAVEFORM_BINS);
        a.recall.snapshot = Some(snap);
        a.recall.sync_audition_bounds();
        let ts = local_timestamp_ymd_hm();
        let slug = a.setup_session.song().map(|s| s.slug.as_str());
        let stem = default_export_stem(slug, &ts);
        let ctx = resolve_active_recall_context(&a);
        let default_title = default_recall_lick_title(
            ctx.song.as_ref().map(|(_, t)| t.as_str()),
            ctx.preset.as_ref().map(|(_, n)| n.as_str()),
            &ts,
        );
        a.recall.lick_instrument = ctx.instrument;
        a.recall.lick_attach_preset = ctx.preset.is_some();
        a.recall.lick_ctx_preset = ctx.preset;
        a.recall.lick_attach_song = ctx.song.is_some();
        a.recall.lick_ctx_song = ctx.song;
        (
            a.recall.filename_entry.clone(),
            stem,
            a.recall.lick_title_entry.clone(),
            default_title,
            a.recall.lick_tags_entry.clone(),
        )
    };
    if let Some(entry) = file_entry {
        entry.set_text(&default_stem);
    }
    if let Some(entry) = title_entry {
        entry.set_text(&default_title);
    }
    if let Some(entry) = tags_entry {
        entry.set_text("");
    }
    refresh_recall_ui(&app.borrow());
}

pub(super) fn on_recall_close(app: &Rc<RefCell<App>>) {
    let mut a = app.borrow_mut();
    let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
    a.recall.cancel_clear_timer();
    a.recall.snapshot = None;
}

fn refresh_recall_snapshot(app: &Rc<RefCell<App>>) {
    let follow = {
        let mut a = app.borrow_mut();
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
        let snap = a.recall.engine.take_snapshot(DEFAULT_WAVEFORM_BINS);
        a.recall.snapshot = Some(snap);
        a.recall.sync_audition_bounds();
        follow
    };
    run_playback_followups(app, follow);
    refresh_recall_ui(&app.borrow());
}

fn set_recall_export_format(app: &Rc<RefCell<App>>, fmt: RecallExportFormat) {
    {
        let mut a = app.borrow_mut();
        if a.recall.export_format == fmt {
            return;
        }
        a.recall.export_format = fmt;
    }
    refresh_recall_ui(&app.borrow());
    schedule_prefs_save(app, true);
}

fn on_recall_clear_clicked(app: &Rc<RefCell<App>>) {
    let already_armed = app.borrow().recall.clear_armed;
    if already_armed {
        let follow = {
            let mut a = app.borrow_mut();
            a.recall.cancel_clear_timer();
            let (_, follow) =
                dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
            a.recall.engine.clear();
            a.recall.snapshot = Some(RecallSnapshot::from_samples(
                Vec::new(),
                DEFAULT_WAVEFORM_BINS,
            ));
            a.recall.sync_audition_bounds();
            follow
        };
        run_playback_followups(app, follow);
        refresh_recall_ui(&app.borrow());
    } else {
        let app_t = app.clone();
        let tid = glib::timeout_add_local_once(
            std::time::Duration::from_millis(CLEAR_CONFIRM_TIMEOUT_MS),
            move || {
                {
                    let mut a = app_t.borrow_mut();
                    a.recall.clear_timer = None;
                    a.recall.clear_armed = false;
                }
                refresh_recall_ui(&app_t.borrow());
            },
        );
        {
            let mut a = app.borrow_mut();
            a.recall.cancel_clear_timer();
            a.recall.clear_armed = true;
            a.recall.clear_timer = Some(tid);
        }
        refresh_recall_ui(&app.borrow());
    }
}

pub(super) fn toggle_recall_audition(app: &Rc<RefCell<App>>) {
    let was_playing = {
        let mut a = app.borrow_mut();
        if a.recall.audition.is_playing() {
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
            true
        } else {
            false
        }
    };
    if was_playing {
        refresh_recall_ui(&app.borrow());
        return;
    }

    // Arbitrate exclusively through PlaybackCoordinator (stops Mpv, Count-In,
    // metronome, Practice, Recording, and Lick preview).
    let (follow, err) = {
        let mut a = app.borrow_mut();
        let has_frames = a
            .recall
            .snapshot
            .as_ref()
            .is_some_and(|s| s.frame_count() > 0);
        if !has_frames {
            return;
        }
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::StartRecallAudition);

        if let Some(ref mut snap) = a.recall.snapshot
            && (snap.playhead_s >= snap.trim_end_s - 0.05 || snap.playhead_s < snap.trim_start_s)
        {
            snap.playhead_s = snap.trim_start_s;
        }
        let err = start_audition_from_snapshot(&mut a);
        if err.is_some() {
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::RecallAuditionEnded);
        }
        (follow, err)
    };
    run_playback_followups(app, follow);
    if let Some(msg) = err {
        eprintln!("recall audition failed: {msg}");
        set_recall_toast(app, format!("Audition failed: {msg}"), true);
    }
    refresh_recall_ui(&app.borrow());
}

fn start_audition_from_snapshot(a: &mut App) -> Option<String> {
    let snap = a.recall.snapshot.as_ref()?;
    let samples = snap.samples.clone();
    let cursor_frame = (snap.playhead_s * SAMPLE_RATE as f64).round().max(0.0) as usize;
    let bounds_range = snap.trim_frame_range();
    let loop_flag = a.recall.audition_loop_flag.clone();
    let bounds = a.recall.audition_bounds.clone();
    *bounds.lock().unwrap() = bounds_range;
    let emit = a.recall.ui_emit.clone();
    match a
        .recall
        .audition
        .start(samples, cursor_frame, loop_flag, bounds, move |ev| {
            if let Some(ref e) = emit {
                e(RecallUiEvent::Audition(ev));
            }
        }) {
        Ok(seq) => {
            a.recall.audition_active_seq = Some(seq);
            None
        }
        Err(e) => Some(e),
    }
}

fn start_recall_export(app: &Rc<RefCell<App>>) {
    let job = {
        let mut a = app.borrow_mut();
        if a.recall.exporting {
            return;
        }
        let Some(ref snap) = a.recall.snapshot else {
            return;
        };
        let slice = snap.slice_samples().to_vec();
        if slice.is_empty() {
            return;
        }
        let format = a.recall.export_format;
        let dir = expand_export_dir(&a.recall.export_dir, &home_dir(), &recall_dir_path());
        let slug = a.setup_session.song().map(|s| s.slug.as_str());
        let fallback = default_export_stem(slug, &local_timestamp_ymd_hm());
        let user_input = a
            .recall
            .filename_entry
            .as_ref()
            .map(|e| e.text().to_string())
            .unwrap_or_default();
        let target = resolve_export_path(&dir, &user_input, &fallback, format);
        let emit = a.recall.ui_emit.clone();
        a.recall.exporting = true;
        (slice, target, format, emit)
    };
    refresh_recall_ui(&app.borrow());

    let (slice, target, format, emit) = job;
    if let Err(e) = std::thread::Builder::new()
        .name("recall-export".to_string())
        .spawn(move || {
            let res = export_recall_slice(&slice, &target, format);
            if let Some(e) = emit {
                e(RecallUiEvent::ExportDone(res));
            }
        })
    {
        app.borrow_mut().recall.exporting = false;
        eprintln!("recall export worker spawn failed: {e}");
        set_recall_toast(app, format!("Export failed: {e}"), true);
    }
}

fn start_recall_save_lick(app: &Rc<RefCell<App>>) {
    let job = {
        let mut a = app.borrow_mut();
        if a.recall.saving_lick {
            return;
        }
        let Some(ref snap) = a.recall.snapshot else {
            return;
        };
        let slice = snap.slice_samples().to_vec();
        if slice.is_empty() {
            return;
        }
        let title = a
            .recall
            .lick_title_entry
            .as_ref()
            .map(|e| e.text().to_string())
            .unwrap_or_default();
        let tags_raw = a
            .recall
            .lick_tags_entry
            .as_ref()
            .map(|e| e.text().to_string())
            .unwrap_or_default();
        let (preset_uuid, preset_name) = if a.recall.lick_attach_preset {
            match a.recall.lick_ctx_preset.clone() {
                Some((u, n)) => (Some(u), Some(n)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        let (song_slug, song_title) = if a.recall.lick_attach_song {
            match a.recall.lick_ctx_song.clone() {
                Some((s, t)) => (Some(s), Some(t)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        let req = SaveRecallLickRequest {
            title,
            instrument: a.recall.lick_instrument,
            tags: parse_tags_csv(&tags_raw),
            preset_uuid,
            preset_name,
            song_slug,
            song_title,
            local_ts: local_timestamp_ymd_hm(),
        };
        let licks_dir = a.licks.licks_dir.clone();
        let licks_json_path = a.licks.licks_json_path.clone();
        let emit = a.recall.ui_emit.clone();
        a.recall.saving_lick = true;
        (slice, licks_dir, licks_json_path, req, emit)
    };
    refresh_recall_ui(&app.borrow());

    let (slice, licks_dir, licks_json_path, req, emit) = job;
    if let Err(e) = std::thread::Builder::new()
        .name("recall-save-lick".to_string())
        .spawn(move || {
            let res = save_recall_slice_as_lick(&licks_dir, &licks_json_path, &slice, &req);
            if let Some(e) = emit {
                e(RecallUiEvent::SaveLickDone(res.map(Box::new)));
            }
        })
    {
        app.borrow_mut().recall.saving_lick = false;
        eprintln!("recall save lick worker spawn failed: {e}");
        set_recall_toast(app, format!("Save failed: {e}"), true);
    }
}

fn on_recall_undo_saved_lick(app: &Rc<RefCell<App>>) {
    let undo_id = {
        let a = app.borrow();
        a.recall.toast.as_ref().and_then(|t| t.undo_lick_id.clone())
    };
    let Some(id) = undo_id else {
        return;
    };

    let was_active_lick = app
        .borrow()
        .licks
        .active_lick
        .as_ref()
        .is_some_and(|l| l.id == id);
    if was_active_lick {
        exit_lick_mode_to_return_song(app);
    }

    let (res, follow) = {
        let mut a = app.borrow_mut();
        let follow = if a.licks.preview.active_lick_id() == Some(id.as_str()) {
            dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview).1
        } else {
            PlaybackFollowUps::default()
        };
        let dir = a.licks.licks_dir.clone();
        let json = a.licks.licks_json_path.clone();
        let r = undo_saved_lick(&dir, &json, &mut a.licks.catalog, &id);
        if r.is_ok() {
            a.licks.reconcile = reconcile_licks_dir(&dir, &a.licks.catalog);
            if a.licks.expanded_edit_id.as_deref() == Some(id.as_str()) {
                a.licks.expanded_edit_id = None;
            }
            a.licks.set_error(None);
        }
        (r, follow)
    };
    run_playback_followups(app, follow);
    match res {
        Ok(removed) => {
            rebuild_lick_rows(app);
            set_recall_toast(app, format!("Undid \"{}\"", removed.title), false);
        }
        Err(err) => {
            eprintln!("recall undo lick failed: {err}");
            set_recall_toast(app, format!("Undo failed: {err}"), true);
        }
    }
}

fn set_recall_toast_state(app: &Rc<RefCell<App>>, toast: RecallToast, timeout_ms: Option<u64>) {
    {
        let mut a = app.borrow_mut();
        a.recall.cancel_toast_timer();
        a.recall.toast = Some(toast);
    }
    if let Some(ms) = timeout_ms {
        let app_t = app.clone();
        let tid = glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
            {
                let mut a = app_t.borrow_mut();
                a.recall.toast_timer = None;
                if a.recall.toast.as_ref().is_some_and(|t| !t.is_error) {
                    a.recall.toast = None;
                }
            }
            refresh_recall_ui(&app_t.borrow());
        });
        app.borrow_mut().recall.toast_timer = Some(tid);
    }
    refresh_recall_ui(&app.borrow());
}

fn set_recall_toast(app: &Rc<RefCell<App>>, msg: String, is_error: bool) {
    let timeout_ms = if is_error {
        None
    } else {
        Some(TOAST_SUCCESS_TIMEOUT_MS)
    };
    set_recall_toast_state(
        app,
        RecallToast {
            message: msg,
            is_error,
            undo_lick_id: None,
        },
        timeout_ms,
    );
}

pub(super) fn handle_recall_ui_event(app: &Rc<RefCell<App>>, ev: RecallUiEvent) {
    match ev {
        RecallUiEvent::EngineUpdated => {
            refresh_recall_ui(&app.borrow());
        }
        RecallUiEvent::Audition(aev) => match aev {
            RecallAuditionEvent::Progress { seq, pos_s } => {
                let mut a = app.borrow_mut();
                if a.recall.audition_active_seq == Some(seq)
                    && let Some(ref mut snap) = a.recall.snapshot
                {
                    snap.playhead_s = pos_s.clamp(snap.trim_start_s, snap.trim_end_s);
                    if let Some(ref da) = a.recall.wave_da {
                        da.queue_draw();
                    }
                }
            }
            RecallAuditionEvent::Finished { seq } => {
                let follow = {
                    let mut a = app.borrow_mut();
                    a.recall.audition.clear_if_finished(seq);
                    if a.recall.audition_active_seq == Some(seq) {
                        a.recall.audition_active_seq = None;
                        if let Some(ref mut snap) = a.recall.snapshot {
                            snap.playhead_s = snap.trim_start_s;
                        }
                    }
                    dispatch_playback_borrowed(&mut a, PlaybackIntent::RecallAuditionEnded).1
                };
                run_playback_followups(app, follow);
                refresh_recall_ui(&app.borrow());
            }
            RecallAuditionEvent::Error { seq, message } => {
                eprintln!("recall audition error: {message}");
                let follow = {
                    let mut a = app.borrow_mut();
                    a.recall.audition.clear_if_finished(seq);
                    if a.recall.audition_active_seq == Some(seq) {
                        a.recall.audition_active_seq = None;
                    }
                    dispatch_playback_borrowed(&mut a, PlaybackIntent::RecallAuditionEnded).1
                };
                run_playback_followups(app, follow);
                set_recall_toast(app, format!("Audition error: {message}"), true);
            }
        },
        RecallUiEvent::ExportDone(res) => {
            app.borrow_mut().recall.exporting = false;
            match res {
                Ok(path) => {
                    set_recall_toast(app, format!("✓ Exported {}", path.display()), false);
                }
                Err(err) => {
                    eprintln!("recall export failed: {err}");
                    set_recall_toast(app, format!("Export failed: {err}"), true);
                }
            }
        }
        RecallUiEvent::SaveLickDone(res) => {
            app.borrow_mut().recall.saving_lick = false;
            match res {
                Ok(lick) => {
                    app.borrow_mut().licks.reload_from_disk();
                    rebuild_lick_rows(app);
                    set_recall_toast_state(
                        app,
                        RecallToast {
                            message: format_saved_lick_toast(&lick.title),
                            is_error: false,
                            undo_lick_id: Some(lick.id),
                        },
                        Some(TOAST_UNDO_TIMEOUT_MS),
                    );
                }
                Err(err) => {
                    eprintln!("recall save as lick failed: {err}");
                    set_recall_toast(app, format!("Save failed: {err}"), true);
                }
            }
        }
    }
}

fn wire_recall_waveform_drag(area: &DrawingArea, app: &Rc<RefCell<App>>) {
    let drag = GestureDrag::new();
    drag.set_button(1);

    let (app_b, da_b) = (app.clone(), area.clone());
    drag.connect_drag_begin(move |_g, sx, _sy| {
        let w = da_b.width() as f64;
        let mut a = app_b.borrow_mut();
        let Some(ref snap) = a.recall.snapshot else {
            return;
        };
        let dur = snap.duration_s();
        if dur <= 0.0 || w <= 1.0 {
            return;
        }
        let mode = classify_waveform_drag_target(sx, w, dur, snap.trim_start_s, snap.trim_end_s);
        let orig_start = snap.trim_start_s;
        let orig_end = snap.trim_end_s;
        a.recall.drag_mode = mode;
        a.recall.drag_moved = false;
        a.recall.drag_start_x = sx;
        a.recall.drag_orig_start = orig_start;
        a.recall.drag_orig_end = orig_end;
    });

    let (app_u, da_u) = (app.clone(), area.clone());
    drag.connect_drag_update(move |_g, ox, _oy| {
        let w = da_u.width() as f64;
        let mut a = app_u.borrow_mut();
        let mode = a.recall.drag_mode;
        if mode == RecallDragMode::None {
            return;
        }
        if mode == RecallDragMode::RangeBody && !a.recall.drag_moved {
            if ox.abs() < DRAG_SEEK_THRESHOLD_PX {
                return;
            }
            a.recall.drag_moved = true;
        }
        let start_x = a.recall.drag_start_x;
        let orig_start = a.recall.drag_orig_start;
        let orig_end = a.recall.drag_orig_end;
        let Some(ref mut snap) = a.recall.snapshot else {
            return;
        };
        let dur = snap.duration_s();
        if dur <= 0.0 || w <= 1.0 {
            return;
        }
        let dt = (ox / w) * dur;
        match mode {
            RecallDragMode::StartHandle => {
                let t = ((start_x + ox) / w).clamp(0.0, 1.0) * dur;
                snap.set_trim_start(t);
            }
            RecallDragMode::EndHandle => {
                let t = ((start_x + ox) / w).clamp(0.0, 1.0) * dur;
                snap.set_trim_end(t);
            }
            RecallDragMode::RangeBody => {
                snap.shift_trim_range(orig_start, orig_end, dt);
            }
            RecallDragMode::None => return,
        }
        a.recall.sync_audition_bounds();
        if let Some(ref da) = a.recall.wave_da {
            da.queue_draw();
        }
    });

    let (app_e, da_e) = (app.clone(), area.clone());
    drag.connect_drag_end(move |_g, _ox, _oy| {
        let w = da_e.width() as f64;
        let restart_seek = {
            let mut a = app_e.borrow_mut();
            let mode = a.recall.drag_mode;
            let moved = a.recall.drag_moved;
            let start_x = a.recall.drag_start_x;
            a.recall.drag_mode = RecallDragMode::None;
            a.recall.drag_moved = false;
            if mode == RecallDragMode::RangeBody && !moved && w > 1.0 {
                let playing = a.recall.audition.is_playing();
                if let Some(ref mut snap) = a.recall.snapshot {
                    let dur = snap.duration_s();
                    if dur > 0.0 {
                        let t = ((start_x / w).clamp(0.0, 1.0) * dur)
                            .clamp(snap.trim_start_s, snap.trim_end_s);
                        snap.playhead_s = t;
                        if let Some(ref da) = a.recall.wave_da {
                            da.queue_draw();
                        }
                        playing
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            }
        };
        if restart_seek {
            let err = {
                let mut a = app_e.borrow_mut();
                start_audition_from_snapshot(&mut a)
            };
            if let Some(msg) = err {
                eprintln!("recall audition seek failed: {msg}");
                set_recall_toast(&app_e, format!("Audition failed: {msg}"), true);
            }
        }
    });

    area.add_controller(drag);
}

fn draw_recall_waveform(cr: &Context, w: f64, h: f64, st: &RecallUiState) {
    cr.set_source_rgb(0.07, 0.07, 0.08);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let Some(ref snap) = st.snapshot else {
        return;
    };
    let dur = snap.duration_s();
    if dur <= 0.001 || snap.waveform.is_empty() {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
        cr.select_font_face(
            "sans-serif",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Normal,
        );
        cr.set_font_size(11.0);
        let msg = "Buffer empty — play through BIAS FX 2 to capture";
        if let Ok(ext) = cr.text_extents(msg) {
            cr.move_to(((w - ext.width()) / 2.0).max(8.0), (h + ext.height()) / 2.0);
            let _ = cr.show_text(msg);
        }
        return;
    }

    let mid = h / 2.0;
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
    cr.set_line_width(1.0);
    cr.move_to(0.0, mid);
    cr.line_to(w, mid);
    let _ = cr.stroke();

    let sel_x0 = (snap.trim_start_s / dur).clamp(0.0, 1.0) * w;
    let sel_x1 = (snap.trim_end_s / dur).clamp(0.0, 1.0) * w;
    let bar_count = (w / 2.0).floor().max(1.0) as usize;
    let step_x = w / bar_count as f64;
    let max_idx = snap.waveform.len().saturating_sub(1) as f64;
    let half_max = (mid - 6.0).max(2.0);

    for i in 0..bar_count {
        let frac = i as f64 / bar_count as f64;
        let idx = (frac * max_idx).round() as usize;
        let bin = snap.waveform[idx];
        let x = i as f64 * step_x;
        let bw = (step_x - 0.6).max(1.0);
        let in_sel = x >= sel_x0 && x <= sel_x1;
        let hl = (bin.peak_l as f64 * half_max).max(1.0);
        let hr = (bin.peak_r as f64 * half_max).max(1.0);
        if in_sel {
            cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.50);
        } else {
            cr.set_source_rgba(0.42, 0.56, 0.70, 0.28);
        }
        cr.rectangle(x, mid - hl, bw, hl + hr);
        let _ = cr.fill();

        let rl = (bin.rms_l as f64 * half_max).max(0.5);
        let rr = (bin.rms_r as f64 * half_max).max(0.5);
        if in_sel {
            cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.92);
        } else {
            cr.set_source_rgba(0.42, 0.56, 0.70, 0.55);
        }
        cr.rectangle(x, mid - rl, bw, rl + rr);
        let _ = cr.fill();
    }

    // Dim outside trim selection.
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.48);
    if sel_x0 > 0.0 {
        cr.rectangle(0.0, 0.0, sel_x0, h);
        let _ = cr.fill();
    }
    if sel_x1 < w {
        cr.rectangle(sel_x1, 0.0, w - sel_x1, h);
        let _ = cr.fill();
    }

    // Amber top/bottom selection highlight.
    cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 0.65);
    cr.set_line_width(1.5);
    cr.move_to(sel_x0, 0.75);
    cr.line_to(sel_x1, 0.75);
    cr.move_to(sel_x0, h - 0.75);
    cr.line_to(sel_x1, h - 0.75);
    let _ = cr.stroke();

    // Trim handles with grip pills.
    for hx in [sel_x0, sel_x1] {
        cr.set_source_rgba(AMBER.0, AMBER.1, AMBER.2, 1.0);
        cr.set_line_width(2.5);
        cr.move_to(hx, 0.0);
        cr.line_to(hx, h);
        let _ = cr.stroke();
        let gw = 6.0;
        let gh = 22.0;
        let gx = (hx - gw / 2.0).clamp(0.0, (w - gw).max(0.0));
        cr.rectangle(gx, mid - gh / 2.0, gw, gh);
        let _ = cr.fill();
    }

    // Floating timestamp / duration pill.
    let sel_len = (snap.trim_end_s - snap.trim_start_s).max(0.0);
    let pill_txt = format!(
        "{} – {} ({sel_len:.1}s)",
        fmt_time(snap.trim_start_s),
        fmt_time(snap.trim_end_s)
    );
    cr.select_font_face(
        "monospace",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Bold,
    );
    cr.set_font_size(10.0);
    if let Ok(ext) = cr.text_extents(&pill_txt) {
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
    }

    // Cyan audition playhead.
    if st.audition.is_playing() || snap.playhead_s > snap.trim_start_s + 0.05 {
        let px = (snap.playhead_s / dur).clamp(0.0, 1.0) * w;
        cr.set_source_rgba(CYAN.0, CYAN.1, CYAN.2, 1.0);
        cr.set_line_width(2.0);
        cr.move_to(px, 0.0);
        cr.line_to(px, h);
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_pill_and_frozen_badge_labels_match_spec() {
        assert_eq!(
            format_recall_pill_label(RecallStatus::Capturing, 252.0),
            "● 4:12"
        );
        assert_eq!(
            format_recall_pill_label(RecallStatus::Idle, 252.0),
            "⏸ 4:12 · Idle"
        );
        assert_eq!(
            format_recall_pill_label(RecallStatus::Paused, 252.0),
            "⏸ 4:12 · Paused"
        );
        assert_eq!(
            format_recall_pill_label(RecallStatus::SuppressedReamp, 252.0),
            "⏸ 4:12 · Re-amp"
        );
        assert_eq!(
            format_recall_pill_label(RecallStatus::NoBias, 252.0),
            "⊘ No BIAS"
        );
        assert_eq!(format_recall_pill_label(RecallStatus::Empty, 0.0), "○ 0:00");

        assert_eq!(format_frozen_badge_label(252.0, 0), "FROZEN 4:12");
        assert_eq!(
            format_frozen_badge_label(252.0, 14),
            "FROZEN 4:12 · +14s live"
        );
    }

    #[test]
    fn recall_popover_width_clamps_to_520px_card() {
        assert_eq!(recall_popover_width_for_overlay(1040), 480);
        assert_eq!(recall_popover_width_for_overlay(520), 480);
        assert_eq!(recall_popover_width_for_overlay(460), 436);
        assert_eq!(recall_popover_width_for_overlay(200), 280);
    }

    #[test]
    fn waveform_drag_target_classification_handles_zones() {
        // Duration 100 s across 500 px; selection [20, 60] => [100 px, 300 px].
        assert_eq!(
            classify_waveform_drag_target(102.0, 500.0, 100.0, 20.0, 60.0),
            RecallDragMode::StartHandle
        );
        assert_eq!(
            classify_waveform_drag_target(298.0, 500.0, 100.0, 20.0, 60.0),
            RecallDragMode::EndHandle
        );
        assert_eq!(
            classify_waveform_drag_target(200.0, 500.0, 100.0, 20.0, 60.0),
            RecallDragMode::RangeBody
        );
        assert_eq!(
            classify_waveform_drag_target(40.0, 500.0, 100.0, 20.0, 60.0),
            RecallDragMode::None
        );
        assert_eq!(
            classify_waveform_drag_target(400.0, 500.0, 100.0, 20.0, 60.0),
            RecallDragMode::None
        );
    }

    #[test]
    fn context_chips_and_saved_lick_toast_format_cleanly() {
        assert_eq!(
            format_ctx_chip_label("Preset", "Wal Bridge", true),
            "Preset: Wal Bridge ×"
        );
        assert_eq!(
            format_ctx_chip_label("Preset", "Wal Bridge", false),
            "+ Preset"
        );
        assert_eq!(
            format_ctx_chip_label("Song", "Schism", true),
            "Song: Schism ×"
        );
        assert_eq!(format_ctx_chip_label("Song", "Schism", false), "+ Song");
        assert_eq!(
            format_saved_lick_toast("Schism — Wal Bridge"),
            "✓ Saved \"Schism — Wal Bridge\""
        );
    }
}
