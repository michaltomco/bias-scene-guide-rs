//! Recall Buffer header pill, wide Variant B trim/export/Save-as-Lick popover
//! (`[Export File | Save as Lick]`, persistent `[▶]`/`[⟳]`, inline Undo toast),
//! and Settings drawer section.

use super::*;
use crate::audio_io::{AudioPlayback, WetAudioHub};
use crate::lick_library::{
    Lick, LickInstrument, SaveRecallLickRequest, default_recall_lick_title, parse_tags_csv,
    reconcile_licks_dir, save_recall_slice_as_lick, undo_saved_lick,
};
use crate::recall_buffer::{
    DEFAULT_WAVEFORM_BINS, DURATION_PRESETS_MINS, RecallAuditionEvent, RecallChangeCallback,
    RecallEngine, RecallExportFormat, RecallSnapshot, RecallStatus, SAMPLE_RATE,
    default_export_stem, expand_export_dir, export_recall_slice, normalize_recall_duration_mins,
    resolve_export_path,
};
use crate::util::{home_dir, local_timestamp_ymd_hm, recall_dir_path};
use gtk4::cairo::Context;
use gtk4::{Stack, StackTransitionType};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const HANDLE_HIT_PX: f64 = 10.0;
const DRAG_SEEK_THRESHOLD_PX: f64 = 4.0;
const RECALL_POPOVER_BASE_W: i32 = 480;
const RECALL_POPOVER_MIN_W: i32 = 280;

const TOAST_SUCCESS_TIMEOUT_MS: u64 = 6_000;
const TOAST_UNDO_TIMEOUT_MS: u64 = 8_000;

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
        format!("{kind}: {value}")
    } else {
        format!("+ {kind}")
    }
}

pub(super) fn format_saved_lick_toast(title: &str) -> String {
    format!("Saved \"{title}\"")
}

fn build_ctx_chip(ctx: &kit::UiKitContext, on_click: impl Fn() + 'static) -> (Button, Label) {
    let btn = Button::new();
    kit::add_class(&btn, kit::UiClass::BtnPill);
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    btn.set_visible(false);
    let lbl = Label::builder()
        .label("")
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(18)
        .build();
    kit::add_class(&lbl, kit::UiClass::TextMono);
    btn.set_child(Some(&lbl));
    ctx.register_help(
        &btn,
        kit::HelpSpec {
            title: "Attach context",
            shortcut: None,
            body: Some("Toggle linking the active preset or song to this saved lick"),
        },
    );
    btn.connect_clicked(move |_| on_click());
    (btn, lbl)
}

fn refresh_ctx_chip(
    btn: Option<&Button>,
    lbl: Option<&Label>,
    kind: &str,
    ctx: Option<&(String, String)>,
    attached: bool,
) {
    let (Some(btn), Some(lbl)) = (btn, lbl) else {
        return;
    };
    if let Some((_, value)) = ctx {
        lbl.set_text(&format_ctx_chip_label(kind, value, attached));
        kit::set_state(btn, kit::UiState::Active, attached);
        btn.set_visible(true);
    } else {
        btn.set_visible(false);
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

/// GTK widget handles for Recall Buffer header pill, popover, and settings section,
/// stored on [`UiShell::widgets`] outside `RefCell<App>`.
#[derive(Default)]
pub(super) struct RecallWidgets {
    pub(super) pill_btn: Option<Button>,
    pub(super) pill_icon: Option<kit::IconView>,
    pub(super) drawer: Option<gtk4::Box>,
    pub(super) refresh_badge_lbl: Option<Label>,
    pub(super) pause_lbl: Option<Label>,
    pub(super) clear_confirm: Option<kit::ConfirmButton>,
    pub(super) bias_banner: Option<gtk4::Box>,
    pub(super) reamp_banner: Option<Label>,
    pub(super) empty_state: Option<gtk4::Box>,
    pub(super) wave_da: Option<DrawingArea>,
    pub(super) mode_seg: Option<kit::SegmentedGroup<RecallPopoverMode>>,
    pub(super) action_row: Option<gtk4::Box>,
    pub(super) rail_stack: Option<Stack>,
    pub(super) audition_btn: Option<kit::IconButton>,
    pub(super) loop_btn: Option<kit::IconButton>,
    pub(super) filename_entry: Option<Entry>,
    pub(super) fmt_seg: Option<kit::SegmentedGroup<RecallExportFormat>>,
    pub(super) export_btn: Option<Button>,
    pub(super) export_lbl: Option<Label>,
    pub(super) lick_title_entry: Option<Entry>,
    pub(super) lick_inst_seg: Option<kit::SegmentedGroup<LickInstrument>>,
    pub(super) lick_tags_entry: Option<Entry>,
    pub(super) lick_chips_row: Option<gtk4::Box>,
    pub(super) lick_preset_chip_btn: Option<Button>,
    pub(super) lick_preset_chip_lbl: Option<Label>,
    pub(super) lick_song_chip_btn: Option<Button>,
    pub(super) lick_song_chip_lbl: Option<Label>,
    pub(super) lick_save_btn: Option<Button>,
    pub(super) lick_save_lbl: Option<Label>,
    pub(super) toast_box: Option<gtk4::Box>,
    pub(super) toast_lbl: Option<Label>,
    pub(super) toast_undo_btn: Option<Button>,
    // Settings drawer widget handles
    pub(super) settings_enable_sw: Option<kit::SwitchRow>,
    pub(super) settings_dur_seg: Option<kit::SegmentedGroup<u16>>,
    pub(super) settings_dir_entry: Option<Entry>,
}

pub(super) struct RecallUiState {
    pub(super) enabled: bool,
    pub(super) duration_mins: u16,
    pub(super) export_format: RecallExportFormat,
    pub(super) export_dir: String,
    pub(super) engine: RecallEngine,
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
    pub(super) toast: Option<RecallToast>,
    pub(super) ui_emit: Option<RecallUiEmit>,
    pub(super) drag_mode: RecallDragMode,
    pub(super) drag_moved: bool,
    pub(super) drag_start_x: f64,
    pub(super) drag_orig_start: f64,
    pub(super) drag_orig_end: f64,
    pub(super) syncing_settings: bool,
}

impl RecallUiState {
    pub(super) fn new(
        hub: WetAudioHub,
        _playback: Arc<dyn AudioPlayback>,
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
            toast: None,
            ui_emit: Some(ui_emit),
            drag_mode: RecallDragMode::None,
            drag_moved: false,
            drag_start_x: 0.0,
            drag_orig_start: 0.0,
            drag_orig_end: 0.0,
            syncing_settings: false,
        }
    }

    pub(super) fn stop_audition(&mut self) {
        self.audition_active_seq = None;
    }

    pub(super) fn cancel_clear_confirm(&mut self) {
        if let Some(sw) = shell::ui_widgets()
            && let Some(ref confirm) = sw.recall.borrow().clear_confirm
        {
            confirm.cancel();
        }
    }

    pub(super) fn cancel_toast_timer(&mut self) {
        if let Some(rt) = shell::try_ui_runtime()
            && let Some(tid) = rt.borrow_mut().recall_toast_timer.take()
        {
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
        self.cancel_clear_confirm();
        self.cancel_toast_timer();
        self.snapshot = None;
        self.engine.shutdown();
    }
}

pub(super) fn build_recall_pill(app: &Rc<RefCell<App>>) -> (Button, kit::IconView) {
    let ctx = app.borrow().kit_ctx();
    let ib = kit::icon_btn(
        crate::icons::UiIcon::Recall,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Recall Buffer",
            shortcut: None,
            body: Some("Rewind & capture recent wet BIAS FX 2 audio"),
        },
        &ctx,
    );
    ib.button.set_valign(Align::Center);
    ib.button.set_focusable(false);
    ib.button.set_focus_on_click(false);
    let app_c = app.clone();
    ib.button.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_c, OverlayId::Recall);
    });
    (ib.button, ib.icon)
}

pub(super) fn build_recall_drawer(app: &Rc<RefCell<App>>) -> (gtk4::Box, RecallDrawerWidgets) {
    let (ctx, init_fmt) = {
        let a = app.borrow();
        (a.kit_ctx(), a.recall.export_format)
    };

    let body = gtk4::Box::new(Orientation::Vertical, 8);
    let sheet = kit::SheetFrame::new("Recall Buffer", &body, &ctx);
    sheet.root.set_visible(false);
    let app_close = app.clone();
    sheet.set_close_handler(move || {
        set_toolbar_dropdown_open(&app_close, OverlayId::Recall, false);
    });

    // Header actions: live/frozen refresh pill, Pause/Resume, inline two-step Clear -> Confirm?, Gear -> App Settings
    let refresh_badge_btn = Button::new();
    kit::add_class(&refresh_badge_btn, kit::UiClass::BtnPill);
    refresh_badge_btn.set_focusable(false);
    refresh_badge_btn.set_focus_on_click(false);
    let refresh_badge_lbl = Label::builder()
        .label("FROZEN 0:00")
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .max_width_chars(22)
        .build();
    kit::add_class(&refresh_badge_lbl, kit::UiClass::TextMono);
    refresh_badge_btn.set_child(Some(&refresh_badge_lbl));
    ctx.register_help(
        &refresh_badge_btn,
        kit::HelpSpec {
            title: "Refresh snapshot",
            shortcut: None,
            body: Some("Capture a fresh snapshot from the live Recall Buffer"),
        },
    );
    let app_rf = app.clone();
    refresh_badge_btn.connect_clicked(move |_| {
        refresh_recall_snapshot(&app_rf);
    });

    let pause_btn = Button::new();
    kit::add_class(&pause_btn, kit::UiClass::BtnAction);
    pause_btn.set_focusable(false);
    pause_btn.set_focus_on_click(false);
    let pause_lbl = Label::new(Some("Pause"));
    kit::add_class(&pause_lbl, kit::UiClass::TextBody);
    pause_btn.set_child(Some(&pause_lbl));
    ctx.register_help(
        &pause_btn,
        kit::HelpSpec {
            title: "Pause capture",
            shortcut: None,
            body: Some("Freeze or resume background wet audio capture"),
        },
    );
    let app_pb = app.clone();
    pause_btn.connect_clicked(move |_| {
        {
            let mut a = app_pb.borrow_mut();
            let _ = a.recall.engine.toggle_manual_paused();
        }
        refresh_recall_ui(&app_pb.borrow());
    });

    let app_cb = app.clone();
    let clear_confirm = kit::confirm_btn(
        "Clear",
        "Confirm?",
        None,
        Some(kit::HelpSpec {
            title: "Clear buffer",
            shortcut: None,
            body: Some("Discard captured audio"),
        }),
        &ctx,
        move || on_recall_clear_confirmed(&app_cb),
    );
    clear_confirm.button.set_focusable(false);
    clear_confirm.button.set_focus_on_click(false);

    let settings_ib = kit::icon_btn(
        icons::UiIcon::Gear,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Recall settings",
            shortcut: None,
            body: Some("Open App Settings to configure buffer length & export folder"),
        },
        &ctx,
    );
    settings_ib.button.set_focusable(false);
    settings_ib.button.set_focus_on_click(false);
    let app_gs = app.clone();
    settings_ib.button.connect_clicked(move |_| {
        set_toolbar_dropdown_open(&app_gs, OverlayId::Recall, false);
        set_toolbar_dropdown_open(&app_gs, OverlayId::AppSettings, true);
    });

    sheet.action_slot.append(&refresh_badge_btn);
    sheet.action_slot.append(&pause_btn);
    sheet.action_slot.append(&clear_confirm.button);
    sheet.action_slot.append(&settings_ib.button);

    // Explicit "BIAS FX 2 not running" banner (no silent dry DI fallback)
    let bias_banner = gtk4::Box::new(Orientation::Horizontal, 8);
    kit::add_class(&bias_banner, kit::UiClass::Banner);
    kit::set_tone(&bias_banner, kit::Tone::Warn);
    bias_banner.set_visible(false);
    let bias_msg = Label::builder()
        .label("BIAS FX 2 not running - wet Recall Buffer paused (no dry DI fallback)")
        .xalign(0.0)
        .wrap(true)
        .hexpand(true)
        .build();
    kit::add_class(&bias_msg, kit::UiClass::TextBody);
    let launch_btn = kit::action_btn(
        "Launch BIAS FX 2",
        None,
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    launch_btn.set_focusable(false);
    launch_btn.set_focus_on_click(false);
    launch_btn.connect_clicked(move |_| {
        std::thread::spawn(hypr::launch_bias_fx2);
    });
    bias_banner.append(&bias_msg);
    bias_banner.append(&launch_btn);
    body.append(&bias_banner);

    // Re-amp suppression notice
    let reamp_banner = Label::builder()
        .label("Offline re-amp active - Recall Buffer paused to protect buffered audio.")
        .xalign(0.0)
        .wrap(true)
        .build();
    kit::add_class(&reamp_banner, kit::UiClass::Banner);
    kit::set_tone(&reamp_banner, kit::Tone::Warn);
    reamp_banner.set_visible(false);
    body.append(&reamp_banner);

    // Clean prose-free empty state shown at 0:00 (hides blank waveform and disabled tabs)
    let empty_state = gtk4::Box::new(Orientation::Vertical, 6);
    kit::add_class(&empty_state, kit::UiClass::EmptyState);
    empty_state.set_halign(Align::Fill);
    empty_state.set_valign(Align::Center);
    let empty_icon = kit::IconView::new(icons::UiIcon::Recall, 24, &ctx.registry);
    empty_icon.area.set_halign(Align::Center);
    let empty_lbl = Label::builder()
        .label("Play through BIAS FX 2 to capture")
        .justify(gtk4::Justification::Center)
        .wrap(true)
        .build();
    kit::add_class(&empty_lbl, kit::UiClass::TextSecondary);
    empty_state.append(&empty_icon.area);
    empty_state.append(&empty_lbl);
    body.append(&empty_state);

    // Full-width single-track mirror stereo Cairo waveform (theme-reactive)
    let wave_da = DrawingArea::new();
    wave_da.set_content_height(84);
    wave_da.set_hexpand(true);
    ctx.registry.register_area(&wave_da);
    let app_wd = app.clone();
    let reg_wd = ctx.registry.clone();
    wave_da.set_draw_func(move |_da, cr, w, h| {
        let palette = reg_wd.palette();
        draw_recall_waveform(cr, w as f64, h as f64, &app_wd.borrow().recall, &palette);
    });
    wire_recall_waveform_drag(&wave_da, app);
    body.append(&wave_da);

    // Variant B segmented mode switch: [Export File | Save as Lick]
    let app_ms = app.clone();
    let mode_seg = kit::segmented_group(
        &[
            (RecallPopoverMode::ExportFile, "Export File", None),
            (RecallPopoverMode::SaveAsLick, "Save as Lick", None),
        ],
        RecallPopoverMode::ExportFile,
        &ctx,
        move |mode| {
            app_ms.borrow_mut().recall.mode = mode;
            refresh_recall_ui(&app_ms.borrow());
        },
    );
    mode_seg.widget.set_halign(Align::Fill);
    mode_seg.widget.set_hexpand(true);
    mode_seg.widget.set_homogeneous(true);
    body.append(&mode_seg.widget);

    // Bottom action row: persistent audition icon buttons + Stack(Export File | Save as Lick)
    let action_row = gtk4::Box::new(Orientation::Horizontal, 6);

    let aud_box = gtk4::Box::new(Orientation::Horizontal, 4);
    aud_box.set_valign(Align::Start);

    let audition_btn = kit::icon_btn(
        icons::UiIcon::Play { playing: false },
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Audition selection",
            shortcut: Some("Space"),
            body: None,
        },
        &ctx,
    );
    audition_btn.button.set_focusable(false);
    audition_btn.button.set_focus_on_click(false);
    let app_aud = app.clone();
    audition_btn
        .button
        .connect_clicked(move |_| toggle_recall_audition(&app_aud));

    let loop_btn = kit::icon_btn(
        icons::UiIcon::Loop,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Loop audition",
            shortcut: None,
            body: Some("Repeat playback within the trim selection"),
        },
        &ctx,
    );
    loop_btn.button.set_focusable(false);
    loop_btn.button.set_focus_on_click(false);
    let app_lp = app.clone();
    loop_btn.button.connect_clicked(move |_| {
        {
            let mut a = app_lp.borrow_mut();
            a.recall.audition_loop = !a.recall.audition_loop;
            let on = a.recall.audition_loop;
            a.recall.audition_loop_flag.store(on, Ordering::Release);
        }
        refresh_recall_ui(&app_lp.borrow());
    });

    aud_box.append(&audition_btn.button);
    aud_box.append(&loop_btn.button);
    action_row.append(&aud_box);

    let rail_stack = Stack::new();
    rail_stack.set_hexpand(true);
    rail_stack.set_vhomogeneous(false);
    rail_stack.set_hhomogeneous(false);
    rail_stack.set_transition_type(StackTransitionType::None);

    // Export File page: [filename Entry] [FLAC | WAV] [Export]
    let export_page = gtk4::Box::new(Orientation::Vertical, 0);
    let export_row = gtk4::Box::new(Orientation::Horizontal, 5);
    export_row.set_valign(Align::Start);

    let filename_entry = Entry::new();
    kit::add_class(&filename_entry, kit::UiClass::Input);
    filename_entry.set_hexpand(true);
    filename_entry.set_width_chars(8);
    filename_entry.set_placeholder_text(Some("recall-filename"));

    let app_fm = app.clone();
    let fmt_seg = kit::segmented_group(
        &[
            (RecallExportFormat::Flac, "FLAC", None),
            (RecallExportFormat::Wav, "WAV", None),
        ],
        init_fmt,
        &ctx,
        move |fmt| set_recall_export_format(&app_fm, fmt),
    );

    let export_btn = Button::new();
    kit::add_class(&export_btn, kit::UiClass::BtnPrimary);
    export_btn.set_focusable(false);
    export_btn.set_focus_on_click(false);
    let export_lbl = Label::new(Some("Export"));
    kit::add_class(&export_lbl, kit::UiClass::TextBody);
    export_btn.set_child(Some(&export_lbl));
    let app_ex = app.clone();
    export_btn.connect_clicked(move |_| start_recall_export(&app_ex));

    export_row.append(&filename_entry);
    export_row.append(&fmt_seg.widget);
    export_row.append(&export_btn);
    export_page.append(&export_row);
    rail_stack.add_named(&export_page, Some("export"));

    // Save as Lick page:
    // Row 1: [Title Entry] [Bass | Guitar] [Save]
    // Row 2: [Tags Entry]
    // Row 3: [Preset chip] [Song chip] (wraps cleanly below 480px, never overflows 520px)
    let lick_page = gtk4::Box::new(Orientation::Vertical, 5);

    let lick_row1 = gtk4::Box::new(Orientation::Horizontal, 5);
    let lick_title_entry = Entry::new();
    kit::add_class(&lick_title_entry, kit::UiClass::Input);
    lick_title_entry.set_hexpand(true);
    lick_title_entry.set_width_chars(8);
    lick_title_entry.set_placeholder_text(Some("Lick title"));
    let app_lt = app.clone();
    lick_title_entry.connect_activate(move |_| start_recall_save_lick(&app_lt));

    let app_in = app.clone();
    let lick_inst_seg = kit::segmented_group(
        &[
            (LickInstrument::Bass, "Bass", None),
            (LickInstrument::Guitar, "Guitar", None),
        ],
        LickInstrument::Bass,
        &ctx,
        move |inst| {
            app_in.borrow_mut().recall.lick_instrument = inst;
            refresh_recall_ui(&app_in.borrow());
        },
    );

    let lick_save_btn = Button::new();
    kit::add_class(&lick_save_btn, kit::UiClass::BtnPrimary);
    lick_save_btn.set_focusable(false);
    lick_save_btn.set_focus_on_click(false);
    let lick_save_lbl = Label::new(Some("Save"));
    kit::add_class(&lick_save_lbl, kit::UiClass::TextBody);
    lick_save_btn.set_child(Some(&lick_save_lbl));
    let app_sv = app.clone();
    lick_save_btn.connect_clicked(move |_| start_recall_save_lick(&app_sv));

    lick_row1.append(&lick_title_entry);
    lick_row1.append(&lick_inst_seg.widget);
    lick_row1.append(&lick_save_btn);
    lick_page.append(&lick_row1);

    let lick_row2 = gtk4::Box::new(Orientation::Vertical, 4);
    let lick_tags_entry = Entry::new();
    kit::add_class(&lick_tags_entry, kit::UiClass::Input);
    lick_tags_entry.set_hexpand(true);
    lick_tags_entry.set_width_chars(10);
    lick_tags_entry.set_placeholder_text(Some("tags, comma-separated"));
    let app_tg = app.clone();
    lick_tags_entry.connect_activate(move |_| start_recall_save_lick(&app_tg));

    let lick_chips_row = gtk4::Box::new(Orientation::Horizontal, 4);
    lick_chips_row.set_halign(Align::Start);
    lick_chips_row.set_visible(false);

    let app_pc = app.clone();
    let (lick_preset_chip_btn, lick_preset_chip_lbl) = build_ctx_chip(&ctx, move || {
        {
            let mut a = app_pc.borrow_mut();
            a.recall.lick_attach_preset = !a.recall.lick_attach_preset;
        }
        refresh_recall_ui(&app_pc.borrow());
    });

    let app_sc = app.clone();
    let (lick_song_chip_btn, lick_song_chip_lbl) = build_ctx_chip(&ctx, move || {
        {
            let mut a = app_sc.borrow_mut();
            a.recall.lick_attach_song = !a.recall.lick_attach_song;
        }
        refresh_recall_ui(&app_sc.borrow());
    });

    lick_chips_row.append(&lick_preset_chip_btn);
    lick_chips_row.append(&lick_song_chip_btn);
    lick_row2.append(&lick_tags_entry);
    lick_row2.append(&lick_chips_row);
    lick_page.append(&lick_row2);
    rail_stack.add_named(&lick_page, Some("lick"));
    rail_stack.set_visible_child_name("export");

    action_row.append(&rail_stack);
    body.append(&action_row);

    // Inline confirmation / error / Undo toast row
    let toast_box = gtk4::Box::new(Orientation::Horizontal, 6);
    kit::add_class(&toast_box, kit::UiClass::Banner);
    toast_box.set_visible(false);
    let toast_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .wrap(true)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::Middle)
        .build();
    kit::add_class(&toast_lbl, kit::UiClass::TextMono);
    let toast_undo_btn = kit::action_btn("Undo", None, kit::ButtonVariant::Action, None, &ctx);
    toast_undo_btn.set_focusable(false);
    toast_undo_btn.set_focus_on_click(false);
    toast_undo_btn.set_visible(false);
    let app_un = app.clone();
    toast_undo_btn.connect_clicked(move |_| on_recall_undo_saved_lick(&app_un));
    toast_box.append(&toast_lbl);
    toast_box.append(&toast_undo_btn);
    body.append(&toast_box);

    let widgets = RecallDrawerWidgets {
        refresh_badge_lbl,
        pause_lbl,
        clear_confirm,
        bias_banner,
        reamp_banner,
        empty_state,
        wave_da,
        mode_seg,
        action_row,
        rail_stack,
        audition_btn,
        loop_btn,
        filename_entry,
        fmt_seg,
        export_btn,
        export_lbl,
        lick_title_entry,
        lick_inst_seg,
        lick_tags_entry,
        lick_chips_row,
        lick_preset_chip_btn,
        lick_preset_chip_lbl,
        lick_song_chip_btn,
        lick_song_chip_lbl,
        lick_save_btn,
        lick_save_lbl,
        toast_box,
        toast_lbl,
        toast_undo_btn,
    };
    (sheet.root, widgets)
}

pub(super) struct RecallDrawerWidgets {
    pub(super) refresh_badge_lbl: Label,
    pub(super) pause_lbl: Label,
    pub(super) clear_confirm: kit::ConfirmButton,
    pub(super) bias_banner: gtk4::Box,
    pub(super) reamp_banner: Label,
    pub(super) empty_state: gtk4::Box,
    pub(super) wave_da: DrawingArea,
    pub(super) mode_seg: kit::SegmentedGroup<RecallPopoverMode>,
    pub(super) action_row: gtk4::Box,
    pub(super) rail_stack: Stack,
    pub(super) audition_btn: kit::IconButton,
    pub(super) loop_btn: kit::IconButton,
    pub(super) filename_entry: Entry,
    pub(super) fmt_seg: kit::SegmentedGroup<RecallExportFormat>,
    pub(super) export_btn: Button,
    pub(super) export_lbl: Label,
    pub(super) lick_title_entry: Entry,
    pub(super) lick_inst_seg: kit::SegmentedGroup<LickInstrument>,
    pub(super) lick_tags_entry: Entry,
    pub(super) lick_chips_row: gtk4::Box,
    pub(super) lick_preset_chip_btn: Button,
    pub(super) lick_preset_chip_lbl: Label,
    pub(super) lick_song_chip_btn: Button,
    pub(super) lick_song_chip_lbl: Label,
    pub(super) lick_save_btn: Button,
    pub(super) lick_save_lbl: Label,
    pub(super) toast_box: gtk4::Box,
    pub(super) toast_lbl: Label,
    pub(super) toast_undo_btn: Button,
}

impl RecallUiState {
    pub(super) fn attach_header_widgets(
        &mut self,
        pill_btn: Button,
        pill_icon: kit::IconView,
        drawer: gtk4::Box,
        w: RecallDrawerWidgets,
    ) {
        if let Some(sw) = shell::ui_widgets() {
            let mut rw = sw.recall.borrow_mut();
            rw.pill_btn = Some(pill_btn);
            rw.pill_icon = Some(pill_icon);
            rw.drawer = Some(drawer);
            rw.refresh_badge_lbl = Some(w.refresh_badge_lbl);
            rw.pause_lbl = Some(w.pause_lbl);
            rw.clear_confirm = Some(w.clear_confirm);
            rw.bias_banner = Some(w.bias_banner);
            rw.reamp_banner = Some(w.reamp_banner);
            rw.empty_state = Some(w.empty_state);
            rw.wave_da = Some(w.wave_da);
            rw.mode_seg = Some(w.mode_seg);
            rw.action_row = Some(w.action_row);
            rw.rail_stack = Some(w.rail_stack);
            rw.audition_btn = Some(w.audition_btn);
            rw.loop_btn = Some(w.loop_btn);
            rw.filename_entry = Some(w.filename_entry);
            rw.fmt_seg = Some(w.fmt_seg);
            rw.export_btn = Some(w.export_btn);
            rw.export_lbl = Some(w.export_lbl);
            rw.lick_title_entry = Some(w.lick_title_entry);
            rw.lick_inst_seg = Some(w.lick_inst_seg);
            rw.lick_tags_entry = Some(w.lick_tags_entry);
            rw.lick_chips_row = Some(w.lick_chips_row);
            rw.lick_preset_chip_btn = Some(w.lick_preset_chip_btn);
            rw.lick_preset_chip_lbl = Some(w.lick_preset_chip_lbl);
            rw.lick_song_chip_btn = Some(w.lick_song_chip_btn);
            rw.lick_song_chip_lbl = Some(w.lick_song_chip_lbl);
            rw.lick_save_btn = Some(w.lick_save_btn);
            rw.lick_save_lbl = Some(w.lick_save_lbl);
            rw.toast_box = Some(w.toast_box);
            rw.toast_lbl = Some(w.toast_lbl);
            rw.toast_undo_btn = Some(w.toast_undo_btn);
        }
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
                let deferred = if !on {
                    let outcome =
                        dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
                    a.recall.snapshot = None;
                    apply_dirty_ui_borrowed(&mut a, &outcome)
                } else {
                    DeferredUiActions::default()
                };
                (!on && a.core.dropdowns.is_open(OverlayId::Recall), deferred)
            };
            run_deferred_ui_actions(&app_ec, follow);
            if should_close {
                set_toolbar_dropdown_open(&app_ec, OverlayId::Recall, false);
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
        let win = shell::try_ui_shell()
            .expect("UiShell installed")
            .win
            .clone();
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

    if let Some(sw) = shell::ui_widgets() {
        let mut rw = sw.recall.borrow_mut();
        rw.settings_enable_sw = Some(enable_sw);
        rw.settings_dur_seg = Some(dur_seg);
        rw.settings_dir_entry = Some(dir_entry);
    }
}

pub(super) fn refresh_recall_btn(a: &App) {
    let Some(sw) = shell::ui_widgets() else {
        return;
    };
    let rw = sw.recall.borrow();
    let Some(ref btn) = rw.pill_btn else {
        return;
    };
    btn.set_visible(a.recall.enabled);
    if !a.recall.enabled {
        return;
    }
    btn.set_sensitive(!a.rec_running());
    let pinned = a.core.dropdowns.is_pinned(OverlayId::Recall);
    kit::set_state(btn, kit::UiState::Open, pinned);
    if let Some(ref ic) = rw.pill_icon {
        ic.set_active(pinned);
    }
}

pub(super) fn refresh_recall_ui(a: &App) {
    refresh_recall_btn(a);
    let Some(sw) = shell::ui_widgets() else {
        return;
    };
    let rw = sw.recall.borrow();
    let eng_snap = a.recall.engine.ui_snapshot();

    if let Some(ref badge_lbl) = rw.refresh_badge_lbl {
        let snap_dur = a
            .recall
            .snapshot
            .as_ref()
            .map(|s| s.duration_s())
            .unwrap_or(0.0);
        let live_added_s = eng_snap.live_added_frames / SAMPLE_RATE as u64;
        badge_lbl.set_text(&format_frozen_badge_label(snap_dur, live_added_s));
    }
    if let Some(ref pl) = rw.pause_lbl {
        pl.set_text(if eng_snap.manual_paused {
            "Resume"
        } else {
            "Pause"
        });
    }
    let has_snap = a
        .recall
        .snapshot
        .as_ref()
        .is_some_and(|s| s.frame_count() > 0 && s.duration_s() > 0.001);
    if let Some(ref cc) = rw.clear_confirm {
        let has_audio = eng_snap.filled_frames > 0 || has_snap;
        cc.button.set_sensitive(has_audio);
        if !has_audio {
            cc.cancel();
        }
    }
    if let Some(ref b) = rw.bias_banner {
        b.set_visible(eng_snap.status == RecallStatus::NoBias);
    }
    if let Some(ref rb) = rw.reamp_banner {
        rb.set_visible(eng_snap.status == RecallStatus::SuppressedReamp);
    }
    if let Some(ref es) = rw.empty_state {
        es.set_visible(!has_snap);
    }
    if let Some(ref da) = rw.wave_da {
        da.set_visible(has_snap);
    }
    if let Some(ref ms) = rw.mode_seg {
        ms.set_active(a.recall.mode);
        ms.widget.set_visible(has_snap);
    }
    if let Some(ref ar) = rw.action_row {
        ar.set_visible(has_snap);
    }
    let is_playing = a.recall_audition().is_playing();
    if let Some(ref st) = rw.rail_stack {
        let target = match a.recall.mode {
            RecallPopoverMode::ExportFile => "export",
            RecallPopoverMode::SaveAsLick => "lick",
        };
        if st.visible_child_name().as_deref() != Some(target) {
            st.set_visible_child_name(target);
        }
    }
    if let Some(ref ab) = rw.audition_btn {
        ab.button.set_sensitive(has_snap);
        ab.set_icon(icons::UiIcon::Play {
            playing: is_playing,
        });
        ab.set_active(is_playing);
    }
    if let Some(ref lb) = rw.loop_btn {
        lb.set_active(a.recall.audition_loop);
    }
    if let Some(ref fs) = rw.fmt_seg {
        fs.set_active(a.recall.export_format);
    }
    if let Some(ref el) = rw.export_lbl {
        el.set_text(if a.recall.exporting {
            "Exporting..."
        } else {
            "Export"
        });
    }
    if let Some(ref eb) = rw.export_btn {
        eb.set_sensitive(has_snap && !a.recall.exporting);
    }
    if let Some(ref iseg) = rw.lick_inst_seg {
        iseg.set_active(a.recall.lick_instrument);
    }
    refresh_ctx_chip(
        rw.lick_preset_chip_btn.as_ref(),
        rw.lick_preset_chip_lbl.as_ref(),
        "Preset",
        a.recall.lick_ctx_preset.as_ref(),
        a.recall.lick_attach_preset,
    );
    refresh_ctx_chip(
        rw.lick_song_chip_btn.as_ref(),
        rw.lick_song_chip_lbl.as_ref(),
        "Song",
        a.recall.lick_ctx_song.as_ref(),
        a.recall.lick_attach_song,
    );
    if let Some(ref cr) = rw.lick_chips_row {
        cr.set_visible(a.recall.lick_ctx_preset.is_some() || a.recall.lick_ctx_song.is_some());
    }
    if let Some(ref sl) = rw.lick_save_lbl {
        sl.set_text(if a.recall.saving_lick {
            "Saving..."
        } else {
            "Save"
        });
    }
    if let Some(ref sb) = rw.lick_save_btn {
        sb.set_sensitive(has_snap && !a.recall.saving_lick);
    }
    if let Some(ref tb) = rw.toast_box {
        if let Some(ref toast) = a.recall.toast {
            if let Some(ref tl) = rw.toast_lbl {
                tl.set_text(&toast.message);
            }
            kit::set_tone(
                tb,
                if toast.is_error {
                    kit::Tone::Danger
                } else {
                    kit::Tone::Ok
                },
            );
            if let Some(ref ub) = rw.toast_undo_btn {
                ub.set_visible(toast.undo_lick_id.is_some());
            }
            tb.set_visible(true);
        } else {
            if let Some(ref tl) = rw.toast_lbl {
                tl.set_text("");
            }
            if let Some(ref ub) = rw.toast_undo_btn {
                ub.set_visible(false);
            }
            tb.set_visible(false);
        }
    }
    if let Some(ref da) = rw.wave_da
        && has_snap
    {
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
    .or_else(|| match a.core.setup_session.active_setup() {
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
        a.core
            .setup_session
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
        a.core.setup_session.active_setup().instrument()
    };
    let song_inst = if !in_lick {
        Some(a.core.setup_session.timeline_inst())
    } else {
        None
    };
    let detected_inst = a
        .core
        .inst_detect
        .snapshot()
        .effective_instrument()
        .map(|i| i.as_str());
    let instrument = crate::lick_library::default_recall_lick_instrument_with_detected(
        detected_inst,
        preset_inst,
        song_inst,
    );

    RecallSessionContext {
        preset,
        song,
        instrument,
    }
}

pub(super) fn on_recall_open(app: &Rc<RefCell<App>>) {
    let (file_entry, default_stem, title_entry, default_title, tags_entry) = {
        let mut a = app.borrow_mut();
        a.recall.cancel_clear_confirm();
        let snap = a.recall.engine.take_snapshot(DEFAULT_WAVEFORM_BINS);
        a.recall.snapshot = Some(snap);
        a.recall.sync_audition_bounds();
        let ts = local_timestamp_ymd_hm();
        let slug = a.core.setup_session.song().map(|s| s.slug.as_str());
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
        let rw_opt = shell::ui_widgets();
        let rw = rw_opt.as_ref().map(|sw| sw.recall.borrow());
        (
            rw.as_ref().and_then(|r| r.filename_entry.clone()),
            stem,
            rw.as_ref().and_then(|r| r.lick_title_entry.clone()),
            default_title,
            rw.as_ref().and_then(|r| r.lick_tags_entry.clone()),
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
    let deferred = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
        a.recall.cancel_clear_confirm();
        a.recall.snapshot = None;
        apply_dirty_ui_borrowed(&mut a, &outcome)
    };
    run_deferred_ui_actions(app, deferred);
}

fn refresh_recall_snapshot(app: &Rc<RefCell<App>>) {
    let deferred = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
        let snap = a.recall.engine.take_snapshot(DEFAULT_WAVEFORM_BINS);
        a.recall.snapshot = Some(snap);
        a.recall.sync_audition_bounds();
        apply_dirty_ui_borrowed(&mut a, &outcome)
    };
    run_deferred_ui_actions(app, deferred);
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

fn on_recall_clear_confirmed(app: &Rc<RefCell<App>>) {
    let deferred = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopRecallAudition);
        a.recall.engine.clear();
        a.recall.snapshot = Some(RecallSnapshot::from_samples(
            Vec::new(),
            DEFAULT_WAVEFORM_BINS,
        ));
        a.recall.sync_audition_bounds();
        apply_dirty_ui_borrowed(&mut a, &outcome)
    };
    run_deferred_ui_actions(app, deferred);
    refresh_recall_ui(&app.borrow());
}

pub(super) fn toggle_recall_audition(app: &Rc<RefCell<App>>) {
    let was_playing = app.borrow().recall_audition().is_playing();
    if was_playing {
        let _ = dispatch_playback(app, PlaybackIntent::StopRecallAudition);
        refresh_recall_ui(&app.borrow());
        return;
    }

    // Arbitrate exclusively through PlaybackRuntime (stops Mpv, Count-In,
    // metronome, Practice, Recording, and Lick preview).
    let (deferred, err) = {
        let mut a = app.borrow_mut();
        let has_frames = a
            .recall
            .snapshot
            .as_ref()
            .is_some_and(|s| s.frame_count() > 0);
        if !has_frames {
            return;
        }
        if let Some(ref mut snap) = a.recall.snapshot
            && (snap.playhead_s >= snap.trim_end_s - 0.05 || snap.playhead_s < snap.trim_start_s)
        {
            snap.playhead_s = snap.trim_start_s;
        }
        let Some(req) = build_audition_request(&a) else {
            return;
        };
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::StartRecallAudition(req));
        if let Some(seq) = outcome.recall_seq {
            a.recall.audition_active_seq = Some(seq);
        }
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        (deferred, outcome.error)
    };
    run_deferred_ui_actions(app, deferred);
    if let Some(msg) = err {
        eprintln!("recall audition failed: {msg}");
        set_recall_toast(app, format!("Audition failed: {msg}"), true);
    }
    refresh_recall_ui(&app.borrow());
}

fn build_audition_request(a: &App) -> Option<crate::playback_coordinator::RecallAuditionRequest> {
    let snap = a.recall.snapshot.as_ref()?;
    let samples = snap.samples.clone();
    let cursor_frame = (snap.playhead_s * SAMPLE_RATE as f64).round().max(0.0) as usize;
    let bounds_range = snap.trim_frame_range();
    let loop_flag = a.recall.audition_loop_flag.clone();
    let bounds = a.recall.audition_bounds.clone();
    *bounds.lock().unwrap() = bounds_range;
    let emit = a.recall.ui_emit.clone();
    Some(crate::playback_coordinator::RecallAuditionRequest {
        samples,
        cursor_frame,
        loop_flag,
        bounds,
        emit: Arc::new(move |ev| {
            if let Some(ref e) = emit {
                e(RecallUiEvent::Audition(ev));
            }
        }),
    })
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
        let slug = a.core.setup_session.song().map(|s| s.slug.as_str());
        let fallback = default_export_stem(slug, &local_timestamp_ymd_hm());
        let user_input = shell::ui_widgets()
            .and_then(|sw| {
                sw.recall
                    .borrow()
                    .filename_entry
                    .as_ref()
                    .map(|e| e.text().to_string())
            })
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
        let (title, tags_raw) = shell::ui_widgets()
            .map(|sw| {
                let rw = sw.recall.borrow();
                (
                    rw.lick_title_entry
                        .as_ref()
                        .map(|e| e.text().to_string())
                        .unwrap_or_default(),
                    rw.lick_tags_entry
                        .as_ref()
                        .map(|e| e.text().to_string())
                        .unwrap_or_default(),
                )
            })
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

    let (res, deferred) = {
        let mut a = app.borrow_mut();
        let deferred = if a.lick_preview().active_lick_id() == Some(id.as_str()) {
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
            apply_dirty_ui_borrowed(&mut a, &outcome)
        } else {
            DeferredUiActions::default()
        };
        let dir = a.licks.licks_dir.clone();
        let json = a.licks.licks_json_path.clone();
        let r = undo_saved_lick(&dir, &json, &mut a.core.lick_catalog, &id);
        if r.is_ok() {
            a.licks.reconcile = reconcile_licks_dir(&dir, &a.core.lick_catalog);
            if a.licks.expanded_edit_id.as_deref() == Some(id.as_str()) {
                a.licks.expanded_edit_id = None;
            }
            a.licks.set_error(None);
        }
        (r, deferred)
    };
    run_deferred_ui_actions(app, deferred);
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
                if let Some(rt) = shell::try_ui_runtime() {
                    rt.borrow_mut().recall_toast_timer = None;
                }
                let mut a = app_t.borrow_mut();
                if a.recall.toast.as_ref().is_some_and(|t| !t.is_error) {
                    a.recall.toast = None;
                }
            }
            refresh_recall_ui(&app_t.borrow());
        });
        if let Some(rt) = shell::try_ui_runtime() {
            rt.borrow_mut().recall_toast_timer = Some(tid);
        }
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
                    if let Some(sw) = shell::ui_widgets()
                        && let Some(ref da) = sw.recall.borrow().wave_da
                    {
                        da.queue_draw();
                    }
                }
            }
            RecallAuditionEvent::Finished { seq } => {
                let deferred = {
                    let mut a = app.borrow_mut();
                    a.core
                        .playback
                        .engines_mut()
                        .recall_audition
                        .clear_if_finished(seq);
                    if a.recall.audition_active_seq == Some(seq) {
                        a.recall.audition_active_seq = None;
                        if let Some(ref mut snap) = a.recall.snapshot {
                            snap.playhead_s = snap.trim_start_s;
                        }
                    }
                    let outcome =
                        dispatch_playback_borrowed(&mut a, PlaybackIntent::RecallAuditionEnded);
                    apply_dirty_ui_borrowed(&mut a, &outcome)
                };
                run_deferred_ui_actions(app, deferred);
                refresh_recall_ui(&app.borrow());
            }
            RecallAuditionEvent::Error { seq, message } => {
                eprintln!("recall audition error: {message}");
                let deferred = {
                    let mut a = app.borrow_mut();
                    a.core
                        .playback
                        .engines_mut()
                        .recall_audition
                        .clear_if_finished(seq);
                    if a.recall.audition_active_seq == Some(seq) {
                        a.recall.audition_active_seq = None;
                    }
                    let outcome =
                        dispatch_playback_borrowed(&mut a, PlaybackIntent::RecallAuditionEnded);
                    apply_dirty_ui_borrowed(&mut a, &outcome)
                };
                run_deferred_ui_actions(app, deferred);
                set_recall_toast(app, format!("Audition error: {message}"), true);
            }
        },
        RecallUiEvent::ExportDone(res) => {
            app.borrow_mut().recall.exporting = false;
            match res {
                Ok(path) => {
                    set_recall_toast(app, format!("Exported {}", path.display()), false);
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
                    {
                        let mut a = app.borrow_mut();
                        let App { core, licks, .. } = &mut *a;
                        licks.reload_from_disk(&mut core.lick_catalog);
                    }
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
        if let Some(sw) = shell::ui_widgets()
            && let Some(ref da) = sw.recall.borrow().wave_da
        {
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
                let playing = a.recall_audition().is_playing();
                if let Some(ref mut snap) = a.recall.snapshot {
                    let dur = snap.duration_s();
                    if dur > 0.0 {
                        let t = ((start_x / w).clamp(0.0, 1.0) * dur)
                            .clamp(snap.trim_start_s, snap.trim_end_s);
                        snap.playhead_s = t;
                        if let Some(sw) = shell::ui_widgets()
                            && let Some(ref da) = sw.recall.borrow().wave_da
                        {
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
            let (deferred, err) = {
                let mut a = app_e.borrow_mut();
                let Some(req) = build_audition_request(&a) else {
                    return;
                };
                let outcome =
                    dispatch_playback_borrowed(&mut a, PlaybackIntent::StartRecallAudition(req));
                if let Some(seq) = outcome.recall_seq {
                    a.recall.audition_active_seq = Some(seq);
                }
                let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
                (deferred, outcome.error)
            };
            run_deferred_ui_actions(&app_e, deferred);
            if let Some(msg) = err {
                eprintln!("recall audition seek failed: {msg}");
                set_recall_toast(&app_e, format!("Audition failed: {msg}"), true);
            }
        }
    });

    area.add_controller(drag);
}

fn draw_recall_waveform(
    cr: &Context,
    w: f64,
    h: f64,
    st: &RecallUiState,
    palette: &crate::theme::ThemePalette,
) {
    kit::cairo_set_rgb(cr, palette.wave_bg);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    // Subtle border frame so the waveform well reads cleanly on both dark and light themes.
    kit::cairo_set_color(cr, palette.border, 0.9);
    cr.set_line_width(1.0);
    cr.rectangle(0.5, 0.5, (w - 1.0).max(0.0), (h - 1.0).max(0.0));
    let _ = cr.stroke();

    let Some(ref snap) = st.snapshot else {
        return;
    };
    let dur = snap.duration_s();
    if dur <= 0.001 || snap.waveform.is_empty() {
        return;
    }

    let mid = h / 2.0;
    kit::cairo_set_color(cr, palette.tab_string, 0.45);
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
            kit::cairo_set_color(cr, palette.accent, 0.50);
        } else {
            kit::cairo_set_color(cr, palette.wave_peak, 0.45);
        }
        cr.rectangle(x, mid - hl, bw, hl + hr);
        let _ = cr.fill();

        let rl = (bin.rms_l as f64 * half_max).max(0.5);
        let rr = (bin.rms_r as f64 * half_max).max(0.5);
        if in_sel {
            kit::cairo_set_color(cr, palette.accent, 0.92);
        } else {
            kit::cairo_set_color(cr, palette.wave_rms, 0.70);
        }
        cr.rectangle(x, mid - rl, bw, rl + rr);
        let _ = cr.fill();
    }

    // Dim outside trim selection.
    kit::cairo_set_color(cr, palette.surface_well, 0.56);
    if sel_x0 > 0.0 {
        cr.rectangle(0.0, 0.0, sel_x0, h);
        let _ = cr.fill();
    }
    if sel_x1 < w {
        cr.rectangle(sel_x1, 0.0, w - sel_x1, h);
        let _ = cr.fill();
    }

    // Accent top/bottom selection highlight.
    kit::cairo_set_color(cr, palette.accent, 0.72);
    cr.set_line_width(1.5);
    cr.move_to(sel_x0, 0.75);
    cr.line_to(sel_x1, 0.75);
    cr.move_to(sel_x0, h - 0.75);
    cr.line_to(sel_x1, h - 0.75);
    let _ = cr.stroke();

    // Trim handles with grip pills.
    for hx in [sel_x0, sel_x1] {
        kit::cairo_set_color(cr, palette.accent, 1.0);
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
        "{} - {} ({sel_len:.1}s)",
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
        kit::cairo_set_color(cr, palette.surface_raised, 0.90);
        cr.rectangle(px, py, pw, ph);
        let _ = cr.fill();
        kit::cairo_set_color(cr, palette.border_strong, 0.75);
        cr.set_line_width(1.0);
        cr.rectangle(px, py, pw, ph);
        let _ = cr.stroke();
        kit::cairo_set_color(cr, palette.accent, 1.0);
        cr.move_to(px + 5.0, py + 11.5);
        let _ = cr.show_text(&pill_txt);
    }

    // Audition playhead.
    if snap.playhead_s > snap.trim_start_s + 0.05 {
        let px = (snap.playhead_s / dur).clamp(0.0, 1.0) * w;
        kit::cairo_set_color(cr, palette.wave_cyan, 1.0);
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
            "Preset: Wal Bridge"
        );
        assert_eq!(
            format_ctx_chip_label("Preset", "Wal Bridge", false),
            "+ Preset"
        );
        assert_eq!(
            format_ctx_chip_label("Song", "Schism", true),
            "Song: Schism"
        );
        assert_eq!(format_ctx_chip_label("Song", "Schism", false), "+ Song");
        assert_eq!(
            format_saved_lick_toast("Schism — Wal Bridge"),
            "Saved \"Schism — Wal Bridge\""
        );
    }
}
