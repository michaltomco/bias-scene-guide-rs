use super::{
    App, click_toggle_toolbar_dropdown, execute_dropdown_plan, execute_setup_plan,
    execute_tabs_plan, kit, refresh_player_widgets, refresh_tabs_widgets, save_current_prefs,
    schedule_prefs_save, set_app_settings_open, set_toolbar_dropdown_open,
    wire_toolbar_dropdown_motion,
};
use crate::audio_io::DryDiHub;
use crate::bias_library::BiasLibrary;
use crate::focusrite_control::{FocusriteSnapshot, check_alsa_mismatch, resolve_focusrite_channel};
use crate::icons::UiIcon;
use crate::instrument_detection::{
    DetectedInstrument, DetectionState, FocusriteAlsaState, InstrumentProfiles, PhysicalState,
    ProfileClass, ProfileTake, load_profiles, plan_instrument_switch, save_profiles,
};
use crate::instrument_detector::{
    CalibrationEvent, CalibrationHandle, DetectorEvent, InstrumentDetector,
};
use crate::playback_coordinator::PlaybackIntent;
use crate::toolbar_dropdowns::OverlayId;
use crate::util::instrument_profiles_file_path;
use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation, ProgressBar};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct InstrumentDetectionUi {
    pub(super) enabled: bool,
    pub(super) focusrite_auto_inst_air: bool,
    pub(super) focusrite_auto_flag: Arc<AtomicBool>,
    pub(super) dry_di_hub: DryDiHub,
    pub(super) profiles: InstrumentProfiles,
    pub(super) state: DetectionState,
    pub(super) focusrite_state: Option<FocusriteAlsaState>,
    pub(super) focusrite_error: Option<String>,
    pub(super) detector: InstrumentDetector,
    pub(super) focusrite_worker: crate::focusrite_control::FocusriteWorker,
    pub(super) applying_switch: bool,
    pub(super) cal_step: ProfileClass,
    pub(super) cal_running: bool,
    pub(super) cal_handle: Option<CalibrationHandle>,
    pub(super) cal_clear_confirm: bool,
    pub(super) cal_message: Option<String>,
    pub(super) cal_warning: Option<String>,
    pub(super) cal_progress: f32,
    pub(super) cal_peak_dbfs: Option<f64>,
    pub(super) cal_emit: Option<std::sync::Arc<dyn Fn(CalibrationEvent) + Send + Sync>>,
    // Live GTK widgets (populated in build_shell)
    pub(super) pill_btn: Option<Button>,
    pub(super) popover: Option<gtk4::Box>,
    pub(super) status_title_lbl: Option<Label>,
    pub(super) status_detail_lbl: Option<Label>,
    pub(super) popover_sw: Option<kit::SwitchRow>,
    pub(super) settings_sw: Option<kit::SwitchRow>,
    pub(super) focusrite_auto_sw: Option<kit::SwitchRow>,
    pub(super) switch_now_btn: Option<Button>,
    pub(super) resume_auto_btn: Option<Button>,
    pub(super) focusrite_lbl: Option<Label>,
    pub(super) mismatch_banner: Option<Label>,
    pub(super) calibrate_btn: Option<Button>,
    // Calibration modal widgets
    pub(super) cal_sheet: Option<kit::SheetFrame>,
    pub(super) cal_step_btns: Vec<(ProfileClass, Button)>,
    pub(super) cal_instruction_lbl: Option<Label>,
    pub(super) cal_counts_lbl: Option<Label>,
    pub(super) cal_progress_bar: Option<ProgressBar>,
    pub(super) cal_peak_lbl: Option<Label>,
    pub(super) cal_msg_lbl: Option<Label>,
    pub(super) cal_warn_banner: Option<Label>,
    pub(super) cal_focusrite_lbl: Option<Label>,
    pub(super) cal_mismatch_banner: Option<Label>,
    pub(super) cal_record_btn: Option<Button>,
    pub(super) cal_cancel_btn: Option<Button>,
    pub(super) cal_clear_btn: Option<Button>,
    pub(super) cal_back_btn: Option<Button>,
    pub(super) cal_next_btn: Option<Button>,
    pub(super) cal_done_btn: Option<Button>,
}

impl InstrumentDetectionUi {
    pub(super) fn new(
        enabled: bool,
        focusrite_auto_inst_air: bool,
        focusrite_auto_flag: Arc<AtomicBool>,
        dry_di_hub: DryDiHub,
        detector: InstrumentDetector,
        focusrite_worker: crate::focusrite_control::FocusriteWorker,
    ) -> Self {
        let profiles = load_profiles(&instrument_profiles_file_path());
        let state = detector.current_state();
        Self {
            enabled,
            focusrite_auto_inst_air,
            focusrite_auto_flag,
            dry_di_hub,
            profiles,
            state,
            focusrite_state: None,
            focusrite_error: None,
            detector,
            focusrite_worker,
            applying_switch: false,
            cal_step: ProfileClass::Unplugged,
            cal_running: false,
            cal_handle: None,
            cal_clear_confirm: false,
            cal_message: None,
            cal_warning: None,
            cal_progress: 0.0,
            cal_peak_dbfs: None,
            cal_emit: None,
            pill_btn: None,
            popover: None,
            status_title_lbl: None,
            status_detail_lbl: None,
            popover_sw: None,
            settings_sw: None,
            focusrite_auto_sw: None,
            switch_now_btn: None,
            resume_auto_btn: None,
            focusrite_lbl: None,
            mismatch_banner: None,
            calibrate_btn: None,
            cal_sheet: None,
            cal_step_btns: Vec::new(),
            cal_instruction_lbl: None,
            cal_counts_lbl: None,
            cal_progress_bar: None,
            cal_peak_lbl: None,
            cal_msg_lbl: None,
            cal_warn_banner: None,
            cal_focusrite_lbl: None,
            cal_mismatch_banner: None,
            cal_record_btn: None,
            cal_cancel_btn: None,
            cal_clear_btn: None,
            cal_back_btn: None,
            cal_next_btn: None,
            cal_done_btn: None,
        }
    }

    pub(super) fn active_channel(&self, di_port: &str) -> u8 {
        resolve_focusrite_channel(di_port)
    }

    pub(super) fn effective_instrument(&self) -> Option<DetectedInstrument> {
        self.state.effective_instrument()
    }
}

fn step_instruction(class: ProfileClass) -> &'static str {
    match class {
        ProfileClass::Unplugged => {
            "Unplug the instrument cable from the interface input and stay quiet for 3 seconds."
        }
        ProfileClass::Guitar => {
            "Plug in your guitar with volume turned up, mute the strings with your hand, and stay quiet for 3 seconds."
        }
        ProfileClass::Bass => {
            "Plug in your bass with volume turned up, mute the strings with your hand, and stay quiet for 3 seconds."
        }
    }
}

fn format_focusrite_status(state: Option<&FocusriteAlsaState>, error: Option<&str>) -> String {
    if let Some(s) = state {
        format!(
            "Focusrite Ch {}: INST {} · AIR {}",
            s.channel,
            if s.inst { "On" } else { "Off" },
            if s.air { "On" } else { "Off" },
        )
    } else if let Some(err) = error {
        format!("Focusrite unavailable: {err}")
    } else {
        "Focusrite: Not detected".to_string()
    }
}

fn pill_presentation(state: &DetectionState) -> (String, kit::Tone, bool) {
    match state {
        DetectionState::Off => ("DI Off".to_string(), kit::Tone::Neutral, true),
        DetectionState::Uncalibrated => ("Calibrate".to_string(), kit::Tone::Warn, false),
        DetectionState::Unavailable(_) => ("DI N/A".to_string(), kit::Tone::Warn, false),
        DetectionState::Active {
            effective_instrument,
            physical_state,
            manual_override,
            pending_switch,
            alsa_mismatch,
        } => {
            if let Some(next) = pending_switch {
                return (format!("Next: {}", next.label()), kit::Tone::Warn, false);
            }
            if *manual_override {
                return ("Override".to_string(), kit::Tone::Warn, false);
            }
            if alsa_mismatch.is_some() {
                let lbl = effective_instrument
                    .map(|i| i.label().to_string())
                    .unwrap_or_else(|| "DI".to_string());
                return (lbl, kit::Tone::Warn, false);
            }
            match (effective_instrument, physical_state) {
                (Some(inst), PhysicalState::Unplugged) => (
                    format!("{} (Muted)", inst.label()),
                    kit::Tone::Neutral,
                    true,
                ),
                (Some(inst), _) => (inst.label().to_string(), kit::Tone::Ok, false),
                (None, PhysicalState::Unplugged) => {
                    ("Unplugged".to_string(), kit::Tone::Neutral, true)
                }
                (None, PhysicalState::Playing) => {
                    ("Listening".to_string(), kit::Tone::Accent, false)
                }
                (None, PhysicalState::Ambiguous) => {
                    ("Ambiguous".to_string(), kit::Tone::Neutral, true)
                }
                (None, PhysicalState::Bass) => ("Bass".to_string(), kit::Tone::Ok, false),
                (None, PhysicalState::Guitar) => ("Guitar".to_string(), kit::Tone::Ok, false),
            }
        }
    }
}

fn popover_status_text(state: &DetectionState) -> (String, String) {
    match state {
        DetectionState::Off => (
            "Instrument Detection Off".to_string(),
            "Background DI monitoring is stopped.".to_string(),
        ),
        DetectionState::Uncalibrated => (
            "Calibration Needed".to_string(),
            "Record Unplugged, Guitar, and Bass takes to enable.".to_string(),
        ),
        DetectionState::Unavailable(reason) => ("DI Input Unavailable".to_string(), reason.clone()),
        DetectionState::Active {
            effective_instrument,
            physical_state,
            manual_override,
            pending_switch,
            ..
        } => {
            let title = match (effective_instrument, physical_state) {
                (Some(inst), PhysicalState::Unplugged) => {
                    format!("{} (held · Unplugged/Muted)", inst.label())
                }
                (Some(inst), _) => format!("Active: {}", inst.label()),
                (None, PhysicalState::Unplugged) => "Unplugged / Muted".to_string(),
                (None, PhysicalState::Playing) => "Listening (playing)".to_string(),
                (None, PhysicalState::Ambiguous) => "Waiting for quiet reading".to_string(),
                (None, PhysicalState::Bass) => "Detected: Bass".to_string(),
                (None, PhysicalState::Guitar) => "Detected: Guitar".to_string(),
            };
            let detail = if let Some(next) = pending_switch {
                format!("{} detected while busy. Ready to switch.", next.label())
            } else if *manual_override {
                "Paused after manual change until cable swap.".to_string()
            } else {
                match physical_state {
                    PhysicalState::Playing => "Ignoring loud audio during playing.".to_string(),
                    PhysicalState::Ambiguous => "Reading below confidence margin.".to_string(),
                    PhysicalState::Unplugged => "Holding last active instrument.".to_string(),
                    PhysicalState::Bass | PhysicalState::Guitar => {
                        "Monitoring quiet DI input.".to_string()
                    }
                }
            };
            (title, detail)
        }
    }
}

pub(super) fn build_instrument_detection_pill(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
) -> Button {
    let btn = kit::action_btn(
        "DI Off",
        None,
        kit::ButtonVariant::Pill,
        Some(kit::HelpSpec {
            title: "Instrument Detection",
            shortcut: None,
            body: Some("Detects Bass or Guitar silently from your dry DI input."),
        }),
        ctx,
    );
    btn.set_valign(Align::Center);
    btn.set_focusable(false);
    btn.set_focus_on_click(false);
    let app_c = app.clone();
    btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_c, OverlayId::InstrumentDetection);
    });
    app.borrow_mut().inst_detect.pill_btn = Some(btn.clone());
    btn
}

pub(super) fn build_instrument_detection_popover(
    app: &Rc<RefCell<App>>,
    anchor_btn: &Button,
    ctx: &kit::UiKitContext,
) -> gtk4::Box {
    let frame = kit::popover_frame(crate::toolbar_dropdowns::DropdownAlign::End, 260);
    frame.root.set_valign(Align::Start);
    frame.root.set_visible(false);

    let status_title_lbl = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&status_title_lbl, kit::UiClass::TextTitle);
    let status_detail_lbl = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&status_detail_lbl, kit::UiClass::TextMuted);

    let init_enabled = app.borrow().inst_detect.enabled;
    let popover_sw = kit::switch_row(
        "Instrument Detection",
        init_enabled,
        Some(kit::HelpSpec {
            title: "Toggle detection",
            shortcut: None,
            body: Some("Turns silent background DI monitoring on or off."),
        }),
        ctx,
        {
            let app_c = app.clone();
            move |on| set_instrument_detection_enabled(&app_c, on)
        },
    );

    let switch_now_btn =
        kit::action_btn("Switch Now", None, kit::ButtonVariant::Primary, None, ctx);
    switch_now_btn.set_visible(false);
    {
        let app_c = app.clone();
        switch_now_btn.connect_clicked(move |_| {
            app_c.borrow().inst_detect.detector.confirm_pending_switch();
        });
    }

    let resume_auto_btn = kit::action_btn(
        "Resume Auto",
        None,
        kit::ButtonVariant::Primary,
        Some(kit::HelpSpec {
            title: "Resume automatic switching",
            shortcut: None,
            body: Some("Clears the manual override pause immediately."),
        }),
        ctx,
    );
    resume_auto_btn.set_visible(false);
    {
        let app_c = app.clone();
        resume_auto_btn.connect_clicked(move |_| {
            app_c.borrow().inst_detect.detector.resume_auto();
        });
    }

    frame.zone_1.append(&status_title_lbl);
    frame.zone_1.append(&status_detail_lbl);
    frame.zone_1.append(&popover_sw.row);
    frame.zone_1.append(&switch_now_btn);
    frame.zone_1.append(&resume_auto_btn);

    let focusrite_lbl = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&focusrite_lbl, kit::UiClass::TextMuted);
    let mismatch_banner = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&mismatch_banner, kit::UiClass::Banner);
    kit::set_tone(&mismatch_banner, kit::Tone::Warn);
    mismatch_banner.set_visible(false);
    frame.zone_2.append(&focusrite_lbl);
    frame.zone_2.append(&mismatch_banner);

    let calibrate_btn = kit::action_btn(
        "Calibrate Profiles",
        Some(UiIcon::Tuner),
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Calibrate Instrument Profiles",
            shortcut: None,
            body: Some("Record quiet Unplugged, Guitar, and Bass signatures."),
        }),
        ctx,
    );
    {
        let app_c = app.clone();
        calibrate_btn.connect_clicked(move |_| {
            set_toolbar_dropdown_open(&app_c, OverlayId::InstrumentDetection, false);
            set_calibration_open(&app_c, true);
        });
    }
    frame.show_zone_3(true);
    frame.zone_3.append(&calibrate_btn);

    {
        let mut a = app.borrow_mut();
        a.inst_detect.popover = Some(frame.root.clone());
        a.inst_detect.status_title_lbl = Some(status_title_lbl);
        a.inst_detect.status_detail_lbl = Some(status_detail_lbl);
        a.inst_detect.popover_sw = Some(popover_sw);
        a.inst_detect.switch_now_btn = Some(switch_now_btn);
        a.inst_detect.resume_auto_btn = Some(resume_auto_btn);
        a.inst_detect.focusrite_lbl = Some(focusrite_lbl);
        a.inst_detect.mismatch_banner = Some(mismatch_banner);
        a.inst_detect.calibrate_btn = Some(calibrate_btn);
    }

    wire_toolbar_dropdown_motion(app, OverlayId::InstrumentDetection, anchor_btn, &frame.root);
    frame.root
}

pub(super) fn append_settings_section(
    app: &Rc<RefCell<App>>,
    settings_body: &gtk4::Box,
    ctx: &kit::UiKitContext,
) {
    let sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sep, kit::UiClass::Divider);
    settings_body.append(&sep);
    settings_body.append(&kit::section_header("INSTRUMENT DETECTION"));

    let (init_enabled, init_fr) = {
        let a = app.borrow();
        (a.inst_detect.enabled, a.inst_detect.focusrite_auto_inst_air)
    };

    let settings_sw = kit::switch_row(
        "Instrument Detection",
        init_enabled,
        Some(kit::HelpSpec {
            title: "Instrument Detection",
            shortcut: None,
            body: Some("Detects Bass or Guitar silently from your dry DI input."),
        }),
        ctx,
        {
            let app_c = app.clone();
            move |on| set_instrument_detection_enabled(&app_c, on)
        },
    );
    settings_body.append(&settings_sw.row);

    let focusrite_auto_sw = kit::switch_row(
        "Auto Focusrite INST & AIR",
        init_fr,
        Some(kit::HelpSpec {
            title: "Focusrite INST & AIR",
            shortcut: None,
            body: Some("Enables INST and AIR via ALSA on startup and hotplug. Never changes 48V."),
        }),
        ctx,
        {
            let app_c = app.clone();
            move |on| {
                let (changed, ch) = {
                    let mut a = app_c.borrow_mut();
                    if a.inst_detect.focusrite_auto_inst_air == on {
                        return;
                    }
                    a.inst_detect.focusrite_auto_inst_air = on;
                    a.inst_detect
                        .focusrite_auto_flag
                        .store(on, Ordering::Release);
                    let ch = a.inst_detect.active_channel(&a.rec_input_port);
                    (true, ch)
                };
                if changed {
                    if on && !app_c.borrow().capture_mode {
                        app_c
                            .borrow()
                            .inst_detect
                            .focusrite_worker
                            .request_enforce(ch);
                    }
                    schedule_prefs_save(&app_c, true);
                }
            }
        },
    );
    settings_body.append(&focusrite_auto_sw.row);

    let cal_btn = kit::action_btn(
        "Calibrate Profiles",
        Some(UiIcon::Tuner),
        kit::ButtonVariant::Action,
        Some(kit::HelpSpec {
            title: "Calibrate Instrument Profiles",
            shortcut: None,
            body: Some("Record quiet Unplugged, Guitar, and Bass signatures."),
        }),
        ctx,
    );
    {
        let app_c = app.clone();
        cal_btn.connect_clicked(move |_| {
            set_app_settings_open(&app_c, false);
            set_calibration_open(&app_c, true);
        });
    }
    settings_body.append(&cal_btn);

    let mut a = app.borrow_mut();
    a.inst_detect.settings_sw = Some(settings_sw);
    a.inst_detect.focusrite_auto_sw = Some(focusrite_auto_sw);
}

pub(super) fn build_calibration_modal(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
) -> kit::SheetFrame {
    let body = gtk4::Box::new(Orientation::Vertical, 10);

    let step_row = gtk4::Box::new(Orientation::Horizontal, 4);
    kit::add_class(&step_row, kit::UiClass::SegmentedWell);
    step_row.set_homogeneous(true);
    let mut step_btns = Vec::new();
    for &class in ProfileClass::ALL {
        let btn = kit::action_btn(
            class.label(),
            None,
            kit::ButtonVariant::Segmented,
            None,
            ctx,
        );
        let app_c = app.clone();
        btn.connect_clicked(move |_| {
            let busy = app_c.borrow().inst_detect.cal_running;
            if busy {
                return;
            }
            {
                let mut a = app_c.borrow_mut();
                a.inst_detect.cal_step = class;
                a.inst_detect.cal_clear_confirm = false;
                a.inst_detect.cal_message = None;
                a.inst_detect.cal_warning = None;
                a.inst_detect.cal_progress = 0.0;
            }
            refresh_instrument_detection_ui(&app_c);
        });
        step_row.append(&btn);
        step_btns.push((class, btn));
    }
    body.append(&step_row);

    let cal_counts_lbl = Label::builder().xalign(0.0).build();
    kit::add_class(&cal_counts_lbl, kit::UiClass::TextMono);
    body.append(&cal_counts_lbl);

    let cal_instruction_lbl = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&cal_instruction_lbl, kit::UiClass::TextBody);
    body.append(&cal_instruction_lbl);

    let cal_focusrite_lbl = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&cal_focusrite_lbl, kit::UiClass::TextMuted);
    body.append(&cal_focusrite_lbl);

    let cal_mismatch_banner = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&cal_mismatch_banner, kit::UiClass::Banner);
    kit::set_tone(&cal_mismatch_banner, kit::Tone::Warn);
    cal_mismatch_banner.set_visible(false);
    body.append(&cal_mismatch_banner);

    let cal_progress_bar = ProgressBar::new();
    cal_progress_bar.set_fraction(0.0);
    body.append(&cal_progress_bar);

    let cal_peak_lbl = Label::builder().xalign(0.0).build();
    kit::add_class(&cal_peak_lbl, kit::UiClass::TextMono);
    body.append(&cal_peak_lbl);

    let cal_warn_banner = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&cal_warn_banner, kit::UiClass::Banner);
    kit::set_tone(&cal_warn_banner, kit::Tone::Warn);
    cal_warn_banner.set_visible(false);
    body.append(&cal_warn_banner);

    let cal_msg_lbl = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&cal_msg_lbl, kit::UiClass::TextSecondary);
    cal_msg_lbl.set_visible(false);
    body.append(&cal_msg_lbl);

    let action_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let cal_record_btn =
        kit::action_btn("Record (3s)", None, kit::ButtonVariant::Primary, None, ctx);
    cal_record_btn.set_hexpand(true);
    {
        let app_c = app.clone();
        cal_record_btn.connect_clicked(move |_| start_calibration_take_ui(&app_c));
    }

    let cal_cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Ghost, None, ctx);
    cal_cancel_btn.set_visible(false);
    {
        let app_c = app.clone();
        cal_cancel_btn.connect_clicked(move |_| {
            if let Some(h) = app_c.borrow_mut().inst_detect.cal_handle.take() {
                h.cancel();
            }
        });
    }

    let cal_clear_btn = kit::action_btn("Clear", None, kit::ButtonVariant::Danger, None, ctx);
    {
        let app_c = app.clone();
        cal_clear_btn.connect_clicked(move |_| {
            let need_confirm = {
                let mut a = app_c.borrow_mut();
                if a.inst_detect.cal_running {
                    return;
                }
                if !a.inst_detect.cal_clear_confirm {
                    a.inst_detect.cal_clear_confirm = true;
                    true
                } else {
                    let step = a.inst_detect.cal_step;
                    a.inst_detect.profiles.clear_class(step);
                    a.inst_detect.cal_clear_confirm = false;
                    let path = instrument_profiles_file_path();
                    if let Err(e) = save_profiles(&path, &a.inst_detect.profiles) {
                        eprintln!(
                            "failed to save instrument profiles to {}: {e}",
                            path.display()
                        );
                    }
                    a.inst_detect
                        .detector
                        .set_profiles(a.inst_detect.profiles.clone());
                    a.inst_detect.state = a.inst_detect.detector.current_state();
                    a.inst_detect.cal_message = Some(format!("Cleared {} takes.", step.label()));
                    false
                }
            };
            let _ = need_confirm;
            refresh_instrument_detection_ui(&app_c);
        });
    }

    action_row.append(&cal_record_btn);
    action_row.append(&cal_cancel_btn);
    action_row.append(&cal_clear_btn);
    body.append(&action_row);

    let sheet = kit::SheetFrame::new("Calibrate Instrument Profiles", &body, ctx);
    sheet.root.set_halign(Align::Center);
    sheet.root.set_valign(Align::Center);
    sheet.root.set_size_request(440, -1);
    sheet.root.set_visible(false);
    {
        let app_c = app.clone();
        sheet.set_close_handler(move || set_calibration_open(&app_c, false));
    }

    let cal_back_btn = kit::action_btn("Back", None, kit::ButtonVariant::Ghost, None, ctx);
    {
        let app_c = app.clone();
        cal_back_btn.connect_clicked(move |_| {
            let mut a = app_c.borrow_mut();
            a.inst_detect.cal_step = match a.inst_detect.cal_step {
                ProfileClass::Unplugged => ProfileClass::Unplugged,
                ProfileClass::Guitar => ProfileClass::Unplugged,
                ProfileClass::Bass => ProfileClass::Guitar,
            };
            a.inst_detect.cal_clear_confirm = false;
            a.inst_detect.cal_message = None;
            drop(a);
            refresh_instrument_detection_ui(&app_c);
        });
    }
    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);

    let cal_next_btn = kit::action_btn("Next", None, kit::ButtonVariant::Action, None, ctx);
    {
        let app_c = app.clone();
        cal_next_btn.connect_clicked(move |_| {
            let mut a = app_c.borrow_mut();
            a.inst_detect.cal_step = match a.inst_detect.cal_step {
                ProfileClass::Unplugged => ProfileClass::Guitar,
                ProfileClass::Guitar => ProfileClass::Bass,
                ProfileClass::Bass => ProfileClass::Bass,
            };
            a.inst_detect.cal_clear_confirm = false;
            a.inst_detect.cal_message = None;
            drop(a);
            refresh_instrument_detection_ui(&app_c);
        });
    }

    let cal_done_btn = kit::action_btn("Done", None, kit::ButtonVariant::Primary, None, ctx);
    {
        let app_c = app.clone();
        cal_done_btn.connect_clicked(move |_| set_calibration_open(&app_c, false));
    }

    sheet.footer.append(&cal_back_btn);
    sheet.footer.append(&spacer);
    sheet.footer.append(&cal_next_btn);
    sheet.footer.append(&cal_done_btn);
    sheet.set_footer_visible(true);

    {
        let mut a = app.borrow_mut();
        a.inst_detect.cal_sheet = Some(sheet.clone());
        a.inst_detect.cal_step_btns = step_btns;
        a.inst_detect.cal_instruction_lbl = Some(cal_instruction_lbl);
        a.inst_detect.cal_counts_lbl = Some(cal_counts_lbl);
        a.inst_detect.cal_progress_bar = Some(cal_progress_bar);
        a.inst_detect.cal_peak_lbl = Some(cal_peak_lbl);
        a.inst_detect.cal_msg_lbl = Some(cal_msg_lbl);
        a.inst_detect.cal_warn_banner = Some(cal_warn_banner);
        a.inst_detect.cal_focusrite_lbl = Some(cal_focusrite_lbl);
        a.inst_detect.cal_mismatch_banner = Some(cal_mismatch_banner);
        a.inst_detect.cal_record_btn = Some(cal_record_btn);
        a.inst_detect.cal_cancel_btn = Some(cal_cancel_btn);
        a.inst_detect.cal_clear_btn = Some(cal_clear_btn);
        a.inst_detect.cal_back_btn = Some(cal_back_btn);
        a.inst_detect.cal_next_btn = Some(cal_next_btn);
        a.inst_detect.cal_done_btn = Some(cal_done_btn);
    }

    sheet
}

pub(super) fn set_instrument_detection_enabled(app: &Rc<RefCell<App>>, enabled: bool) {
    let open_calibration = {
        let mut a = app.borrow_mut();
        if enabled && !a.inst_detect.profiles.is_calibrated() {
            if let Some(ref sw) = a.inst_detect.popover_sw {
                sw.set_active(false);
            }
            if let Some(ref sw) = a.inst_detect.settings_sw {
                sw.set_active(false);
            }
            true
        } else {
            a.inst_detect.enabled = enabled;
            a.inst_detect.detector.set_enabled(enabled);
            a.inst_detect.state = a.inst_detect.detector.current_state();
            false
        }
    };
    if open_calibration {
        set_calibration_open(app, true);
        return;
    }
    refresh_instrument_detection_ui(app);
    schedule_prefs_save(app, true);
}

pub(super) fn set_calibration_open(app: &Rc<RefCell<App>>, open: bool) {
    let (plan, sheet_opt, enforce_ch) = {
        let mut a = app.borrow_mut();
        let ctx = super::dropdown_context(&a);
        let plan = if open {
            a.dropdowns
                .open_overlay(OverlayId::InstrumentCalibration, ctx)
        } else {
            if let Some(h) = a.inst_detect.cal_handle.take() {
                h.cancel();
            }
            a.inst_detect.cal_running = false;
            a.inst_detect.cal_clear_confirm = false;
            a.dropdowns.close_overlay(OverlayId::InstrumentCalibration)
        };
        let enforce_ch = if open && a.inst_detect.focusrite_auto_inst_air && !a.capture_mode {
            Some(a.inst_detect.active_channel(&a.rec_input_port))
        } else {
            None
        };
        (plan, a.inst_detect.cal_sheet.clone(), enforce_ch)
    };
    execute_dropdown_plan(app, plan);
    if let Some(sheet) = sheet_opt {
        sheet.root.set_visible(open);
    }
    if let Some(ch) = enforce_ch {
        app.borrow()
            .inst_detect
            .focusrite_worker
            .request_enforce(ch);
    }
    refresh_instrument_detection_ui(app);
}

fn start_calibration_take_ui(app: &Rc<RefCell<App>>) {
    let handle_opt = {
        let mut a = app.borrow_mut();
        if a.inst_detect.cal_running {
            return;
        }
        let Some(emit) = a.inst_detect.cal_emit.clone() else {
            return;
        };
        a.inst_detect.cal_running = true;
        a.inst_detect.cal_clear_confirm = false;
        a.inst_detect.cal_progress = 0.0;
        a.inst_detect.cal_peak_dbfs = None;
        a.inst_detect.cal_warning = None;
        a.inst_detect.cal_message = Some(format!(
            "Recording {} silence (3s)...",
            a.inst_detect.cal_step.label()
        ));
        let h = a.inst_detect.detector.start_calibration_take(move |ev| {
            emit(ev);
        });
        a.inst_detect.cal_handle = Some(h.clone());
        Some(h)
    };
    let _ = handle_opt;
    refresh_instrument_detection_ui(app);
}

pub(super) fn handle_calibration_event(app: &Rc<RefCell<App>>, ev: CalibrationEvent) {
    let mut should_save_prefs = false;
    {
        let mut a = app.borrow_mut();
        match ev {
            CalibrationEvent::Progress {
                progress,
                peak_dbfs,
                warning,
            } => {
                a.inst_detect.cal_progress = progress;
                a.inst_detect.cal_peak_dbfs = Some(peak_dbfs);
                a.inst_detect.cal_warning = warning;
            }
            CalibrationEvent::Finished(res) => {
                a.inst_detect.cal_running = false;
                a.inst_detect.cal_handle = None;
                match res {
                    Ok(features) => {
                        let was_cal = a.inst_detect.profiles.is_calibrated();
                        let step = a.inst_detect.cal_step;
                        let alsa_state = a.inst_detect.focusrite_state.clone();
                        a.inst_detect.profiles.add_take(
                            step,
                            ProfileTake {
                                features,
                                alsa_state,
                                label: None,
                            },
                        );
                        let path = instrument_profiles_file_path();
                        if let Err(e) = save_profiles(&path, &a.inst_detect.profiles) {
                            eprintln!(
                                "failed to save instrument profiles to {}: {e}",
                                path.display()
                            );
                            a.inst_detect.cal_warning =
                                Some(format!("Failed to save profile: {e}"));
                        }
                        let profiles = a.inst_detect.profiles.clone();
                        a.inst_detect.detector.set_profiles(profiles);
                        if !was_cal && a.inst_detect.profiles.is_calibrated() {
                            a.inst_detect.enabled = true;
                            a.inst_detect.detector.set_enabled(true);
                            should_save_prefs = true;
                        }
                        a.inst_detect.state = a.inst_detect.detector.current_state();
                        a.inst_detect.cal_progress = 1.0;
                        a.inst_detect.cal_warning = None;
                        let count = a.inst_detect.profiles.take_count(step);
                        a.inst_detect.cal_message =
                            Some(format!("Saved {} take #{}!", step.label(), count));
                        // Auto-advance step when recording first take.
                        if count == 1 {
                            a.inst_detect.cal_step = match step {
                                ProfileClass::Unplugged => ProfileClass::Guitar,
                                ProfileClass::Guitar => ProfileClass::Bass,
                                ProfileClass::Bass => ProfileClass::Bass,
                            };
                        }
                    }
                    Err(err) => {
                        a.inst_detect.cal_progress = 0.0;
                        a.inst_detect.cal_warning = Some(err);
                        a.inst_detect.cal_message = None;
                    }
                }
            }
        }
    }
    if should_save_prefs {
        save_current_prefs(&app.borrow());
    }
    refresh_instrument_detection_ui(app);
}

pub(super) fn handle_focusrite_snapshot(app: &Rc<RefCell<App>>, snap: FocusriteSnapshot) {
    {
        let mut a = app.borrow_mut();
        let mismatch = check_alsa_mismatch(
            a.inst_detect.profiles.expected_alsa_state().as_ref(),
            snap.state.as_ref(),
        );
        a.inst_detect.focusrite_state = snap.state;
        a.inst_detect.focusrite_error = snap.last_error;
        a.inst_detect.detector.set_alsa_mismatch(mismatch);
        a.inst_detect.state = a.inst_detect.detector.current_state();
    }
    refresh_instrument_detection_ui(app);
}

pub(super) fn sync_detector_session_busy(a: &App) {
    a.inst_detect
        .detector
        .set_session_busy(a.pb().playing || a.rec_running());
}

pub(super) fn handle_detector_event(app: &Rc<RefCell<App>>, ev: DetectorEvent) {
    if app.borrow().capture_mode {
        return;
    }
    match ev {
        DetectorEvent::StateChanged(state) => {
            app.borrow_mut().inst_detect.state = state;
            refresh_instrument_detection_ui(app);
        }
        DetectorEvent::CommitSwitch(inst) => {
            apply_detected_instrument_switch(app, inst);
            refresh_instrument_detection_ui(app);
        }
    }
}

/// Apply a committed physical `Bass` <-> `Guitar` change across Preset/Preset Set,
/// Audio Mix (`no_bass` <-> `no_guitar`), Tabs Part, Re-Tuning, and default Lick instrument.
pub(super) fn apply_detected_instrument_switch(app: &Rc<RefCell<App>>, inst: DetectedInstrument) {
    let (setup_plan, mix_to_set, next_tuning) = {
        let mut a = app.borrow_mut();
        a.inst_detect.applying_switch = true;
        let all_p = BiasLibrary::global().list_presets();
        let fallback_uuid = match inst {
            DetectedInstrument::Bass => a.last_preset_bass_uuid.clone(),
            DetectedInstrument::Guitar => a.last_preset_guitar_uuid.clone(),
        };
        let setup_plan = a.run_setup_transition(|session, catalog| {
            session.switch_for_detected_instrument(
                catalog,
                &all_p,
                inst.as_str(),
                if fallback_uuid.is_empty() {
                    None
                } else {
                    Some(fallback_uuid.as_str())
                },
                |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
            )
        });
        let cur_mix = a.pb().mix_mode.clone();
        let plan = plan_instrument_switch(
            inst,
            &cur_mix,
            |k| {
                a.setup_session
                    .song()
                    .is_some_and(|s| s.tracks.contains_key(k))
            },
            &a.tuner_tuning_bass_midi,
            &a.tuner_tuning_guitar_midi,
        );
        // Align Tabs Part respecting any per-Preset preference.
        if let Some(song) = a.setup_session.song().cloned() {
            let tcfg = a.catalog.song_tabs_cfg(&song.slug);
            let preset_pref = a
                .active_tab_part_key()
                .and_then(|k| a.catalog.preferred_tabs_part(&song.slug, &k));
            let dur = if a.pb().duration_s > 0.0 {
                a.pb().duration_s
            } else {
                song.duration
            };
            let tabs_plan = a.tabs_session.apply_instrument_part_preference(
                preset_pref,
                inst.as_str(),
                song.tabs.default_part,
                &tcfg,
                dur,
            );
            execute_tabs_plan(&mut a, tabs_plan);
        }
        (setup_plan, plan.next_mix_mode, plan.next_tuning_midi)
    };

    execute_setup_plan(app, setup_plan);

    if let Some(mode) = mix_to_set {
        let _ = super::dispatch_playback(
            app,
            PlaybackIntent::SetAudioMix {
                mix_mode: mode.to_string(),
            },
        );
    }

    if crate::retune::is_valid_tuning(&next_tuning) {
        let fold = app.borrow().tuner_fold_octaves;
        super::tuner_view::apply_tuner_tuning(app, next_tuning, fold);
    }

    refresh_tabs_widgets(app);
    refresh_player_widgets(&app.borrow());
    app.borrow_mut().inst_detect.applying_switch = false;
}

pub(super) fn refresh_instrument_detection_ui(app: &Rc<RefCell<App>>) {
    let (
        pill_btn,
        pill_lbl,
        pill_tone,
        pill_muted,
        title_lbl,
        detail_lbl,
        title_text,
        detail_text,
        popover_sw,
        settings_sw,
        focusrite_auto_sw,
        enabled,
        focusrite_auto,
        switch_now_btn,
        show_switch_now,
        resume_auto_btn,
        show_resume_auto,
        focusrite_lbl,
        cal_focusrite_lbl,
        fr_text,
        mismatch_banner,
        cal_mismatch_banner,
        mismatch_text,
        calibrate_btn,
        is_calibrated,
        cal_step_btns,
        cal_step,
        cal_running,
        cal_instruction_lbl,
        cal_counts_lbl,
        counts_text,
        cal_progress_bar,
        cal_progress,
        cal_peak_lbl,
        peak_text,
        cal_warn_banner,
        cal_warning,
        cal_msg_lbl,
        cal_message,
        cal_record_btn,
        cal_cancel_btn,
        cal_clear_btn,
        cal_clear_confirm,
        step_has_takes,
        cal_back_btn,
        cal_next_btn,
        cal_done_btn,
    ) = {
        let a = app.borrow();
        let d = &a.inst_detect;
        let (pl, pt, pm) = pill_presentation(&d.state);
        let (tt, dt) = popover_status_text(&d.state);
        let (show_sn, show_ra, mismatch) = match &d.state {
            DetectionState::Active {
                pending_switch,
                manual_override,
                alsa_mismatch,
                ..
            } => (
                pending_switch.is_some(),
                *manual_override,
                alsa_mismatch.clone(),
            ),
            _ => (false, false, None),
        };
        let fr_text =
            format_focusrite_status(d.focusrite_state.as_ref(), d.focusrite_error.as_deref());
        let counts_text = format!(
            "Unplugged: {}  ·  Guitar: {}  ·  Bass: {}",
            d.profiles.take_count(ProfileClass::Unplugged),
            d.profiles.take_count(ProfileClass::Guitar),
            d.profiles.take_count(ProfileClass::Bass),
        );
        let peak_text = match d.cal_peak_dbfs {
            Some(db) => format!("Peak: {db:.1} dBFS"),
            None => "Peak: --.- dBFS".to_string(),
        };
        let step_has_takes = d.profiles.take_count(d.cal_step) > 0;
        (
            d.pill_btn.clone(),
            pl,
            pt,
            pm,
            d.status_title_lbl.clone(),
            d.status_detail_lbl.clone(),
            tt,
            dt,
            d.popover_sw.clone(),
            d.settings_sw.clone(),
            d.focusrite_auto_sw.clone(),
            d.enabled,
            d.focusrite_auto_inst_air,
            d.switch_now_btn.clone(),
            show_sn,
            d.resume_auto_btn.clone(),
            show_ra,
            d.focusrite_lbl.clone(),
            d.cal_focusrite_lbl.clone(),
            fr_text,
            d.mismatch_banner.clone(),
            d.cal_mismatch_banner.clone(),
            mismatch,
            d.calibrate_btn.clone(),
            d.profiles.is_calibrated(),
            d.cal_step_btns.clone(),
            d.cal_step,
            d.cal_running,
            d.cal_instruction_lbl.clone(),
            d.cal_counts_lbl.clone(),
            counts_text,
            d.cal_progress_bar.clone(),
            d.cal_progress,
            d.cal_peak_lbl.clone(),
            peak_text,
            d.cal_warn_banner.clone(),
            d.cal_warning.clone(),
            d.cal_msg_lbl.clone(),
            d.cal_message.clone(),
            d.cal_record_btn.clone(),
            d.cal_cancel_btn.clone(),
            d.cal_clear_btn.clone(),
            d.cal_clear_confirm,
            step_has_takes,
            d.cal_back_btn.clone(),
            d.cal_next_btn.clone(),
            d.cal_done_btn.clone(),
        )
    };

    if let Some(btn) = pill_btn {
        kit::set_button_label(&btn, &pill_lbl);
        kit::set_tone(&btn, pill_tone);
        kit::set_state(&btn, kit::UiState::Muted, pill_muted);
    }
    if let Some(lbl) = title_lbl {
        lbl.set_label(&title_text);
    }
    if let Some(lbl) = detail_lbl {
        lbl.set_label(&detail_text);
    }
    if let Some(sw) = popover_sw {
        sw.set_active(enabled);
    }
    if let Some(sw) = settings_sw {
        sw.set_active(enabled);
    }
    if let Some(sw) = focusrite_auto_sw {
        sw.set_active(focusrite_auto);
    }
    if let Some(btn) = switch_now_btn {
        btn.set_visible(show_switch_now);
    }
    if let Some(btn) = resume_auto_btn {
        btn.set_visible(show_resume_auto);
    }
    if let Some(lbl) = focusrite_lbl {
        lbl.set_label(&fr_text);
    }
    if let Some(lbl) = cal_focusrite_lbl {
        lbl.set_label(&fr_text);
    }
    for banner in [mismatch_banner, cal_mismatch_banner].into_iter().flatten() {
        if let Some(ref msg) = mismatch_text {
            banner.set_label(msg);
            banner.set_visible(true);
        } else {
            banner.set_visible(false);
        }
    }
    if let Some(btn) = calibrate_btn {
        kit::set_button_label(
            &btn,
            if is_calibrated {
                "Recalibrate"
            } else {
                "Calibrate Profiles"
            },
        );
    }

    for (cls, btn) in cal_step_btns {
        kit::set_state(&btn, kit::UiState::Active, cls == cal_step);
        btn.set_sensitive(!cal_running);
    }
    if let Some(lbl) = cal_instruction_lbl {
        lbl.set_label(step_instruction(cal_step));
    }
    if let Some(lbl) = cal_counts_lbl {
        lbl.set_label(&counts_text);
    }
    if let Some(pb) = cal_progress_bar {
        pb.set_fraction(cal_progress as f64);
    }
    if let Some(lbl) = cal_peak_lbl {
        lbl.set_label(&peak_text);
    }
    if let Some(banner) = cal_warn_banner {
        if let Some(ref msg) = cal_warning {
            banner.set_label(msg);
            banner.set_visible(true);
        } else {
            banner.set_visible(false);
        }
    }
    if let Some(lbl) = cal_msg_lbl {
        if let Some(ref msg) = cal_message {
            lbl.set_label(msg);
            lbl.set_visible(true);
        } else {
            lbl.set_visible(false);
        }
    }
    if let Some(btn) = cal_record_btn {
        kit::set_button_label(
            &btn,
            if step_has_takes {
                "Add Take"
            } else {
                "Record (3s)"
            },
        );
        btn.set_sensitive(!cal_running);
        btn.set_visible(!cal_running);
    }
    if let Some(btn) = cal_cancel_btn {
        btn.set_visible(cal_running);
    }
    if let Some(btn) = cal_clear_btn {
        kit::set_button_label(
            &btn,
            if cal_clear_confirm {
                "Confirm?"
            } else {
                "Clear"
            },
        );
        btn.set_visible(step_has_takes && !cal_running);
    }
    if let Some(btn) = cal_back_btn {
        btn.set_sensitive(cal_step != ProfileClass::Unplugged && !cal_running);
    }
    if let Some(btn) = cal_next_btn {
        btn.set_visible(cal_step != ProfileClass::Bass);
        btn.set_sensitive(!cal_running);
    }
    if let Some(btn) = cal_done_btn {
        btn.set_sensitive(!cal_running);
    }
}
