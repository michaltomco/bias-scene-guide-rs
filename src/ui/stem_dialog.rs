use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
enum UrlChangeAction {
    Noop,
    CancelFetch,
    ScheduleFetch { generation: u64, video_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TitleFetchOutcome {
    Ignore,
    Apply { title: String, slug: Option<String> },
    Failed { error: String },
}

#[derive(Default)]
pub(super) struct AutoTitleState {
    title_manual: bool,
    fetch_gen: u64,
    in_flight_gen: Option<u64>,
    last_video_id: Option<String>,
}

impl AutoTitleState {
    fn invalidate_fetch(&mut self) {
        self.fetch_gen = self.fetch_gen.wrapping_add(1);
        self.in_flight_gen = None;
        self.last_video_id = None;
    }

    fn cancel_pending_fetch(&mut self) {
        if self.in_flight_gen.is_some() {
            self.invalidate_fetch();
        }
    }

    fn reset(&mut self, prefilled_manual: bool) {
        self.invalidate_fetch();
        self.title_manual = prefilled_manual;
    }

    fn on_title_edited(&mut self, title_text: &str) -> bool {
        if title_text.trim().is_empty() {
            self.title_manual = false;
            self.last_video_id = None;
            false
        } else {
            self.title_manual = true;
            self.invalidate_fetch();
            true
        }
    }

    fn on_mode_changed(
        &mut self,
        target: StemSourceMode,
        current_src_text: &str,
    ) -> UrlChangeAction {
        if target != StemSourceMode::Url {
            self.invalidate_fetch();
            UrlChangeAction::CancelFetch
        } else {
            self.on_url_changed(target, current_src_text)
        }
    }

    fn on_url_changed(&mut self, mode: StemSourceMode, raw_src: &str) -> UrlChangeAction {
        if mode != StemSourceMode::Url || self.title_manual {
            return UrlChangeAction::Noop;
        }
        let Some(video_id) = stems::extract_youtube_video_id(raw_src) else {
            let had_active = self.in_flight_gen.is_some() || self.last_video_id.is_some();
            self.invalidate_fetch();
            return if had_active {
                UrlChangeAction::CancelFetch
            } else {
                UrlChangeAction::Noop
            };
        };
        if self.last_video_id.as_deref() == Some(video_id.as_str()) {
            return UrlChangeAction::Noop;
        }
        self.fetch_gen = self.fetch_gen.wrapping_add(1);
        let generation = self.fetch_gen;
        self.in_flight_gen = Some(generation);
        self.last_video_id = Some(video_id.clone());
        UrlChangeAction::ScheduleFetch {
            generation,
            video_id,
        }
    }

    fn is_current_fetch(&self, generation: u64) -> bool {
        self.in_flight_gen == Some(generation) && self.fetch_gen == generation
    }

    fn on_fetch_completed(
        &mut self,
        mode: StemSourceMode,
        slug_manual: bool,
        generation: u64,
        video_id: &str,
        result: Result<String, String>,
    ) -> TitleFetchOutcome {
        if mode != StemSourceMode::Url
            || self.title_manual
            || !self.is_current_fetch(generation)
            || self.last_video_id.as_deref() != Some(video_id)
        {
            return TitleFetchOutcome::Ignore;
        }
        self.in_flight_gen = None;
        match result {
            Ok(title) => {
                let slug = auto_slug_on_title_change(mode, slug_manual, &title);
                TitleFetchOutcome::Apply { title, slug }
            }
            Err(error) => {
                self.last_video_id = None;
                TitleFetchOutcome::Failed { error }
            }
        }
    }
}

fn auto_slug_on_title_change(
    mode: StemSourceMode,
    slug_manual: bool,
    title: &str,
) -> Option<String> {
    if slug_manual || mode == StemSourceMode::Reseparate {
        None
    } else {
        Some(stems::slugify(title))
    }
}

fn auto_slug_on_mode_change(
    target: StemSourceMode,
    slug_manual: bool,
    title: &str,
    resep_slug: Option<&str>,
) -> Option<String> {
    if slug_manual {
        return None;
    }
    match target {
        StemSourceMode::Reseparate => resep_slug.map(str::to_string),
        StemSourceMode::Url | StemSourceMode::LocalFile => Some(stems::slugify(title)),
    }
}

pub(super) fn is_lossy_reseparate_source(
    mode: StemSourceMode,
    slug: &str,
    has_full: bool,
    has_lossless_full: bool,
) -> bool {
    mode == StemSourceMode::Reseparate && !slug.trim().is_empty() && has_full && !has_lossless_full
}

fn stem_start_allowed(lossy_blocked: bool, allow_lossy: bool) -> bool {
    !lossy_blocked || allow_lossy
}

fn format_stem_finished_status(
    message: &str,
    export_path: Option<&std::path::Path>,
    export_warning: Option<&str>,
) -> String {
    let mut parts = vec![message.to_string()];
    if let Some(path) = export_path {
        let display = path.display().to_string();
        if !message.contains(&display) {
            parts.push(format!("Song Bundle: {display}"));
        }
    }
    if let Some(warn) = export_warning {
        let trimmed = warn.trim();
        if !trimmed.is_empty() && !message.contains(trimmed) {
            parts.push(format!("Warning: {trimmed}"));
        }
    }
    parts.join("\n")
}

fn sync_stem_resep_lossy_guard(app: &Rc<RefCell<App>>, d: &StemDialogWidgets) {
    let slug = d.slug_entry.text().trim().to_string();
    let (has_full, has_lossless_full, running) = {
        let a = app.borrow();
        let has_full = if slug.is_empty() {
            false
        } else {
            a.catalog.song_track_paths(&slug).contains_key("full")
        };
        let has_lossless = if slug.is_empty() {
            false
        } else {
            a.catalog.song_has_lossless_full(&slug)
        };
        (has_full, has_lossless, a.stem_runner.is_running())
    };
    let lossy = is_lossy_reseparate_source(d.mode.get(), &slug, has_full, has_lossless_full);
    d.lossy_blocked.set(lossy);
    if !lossy {
        d.allow_lossy_switch.set_active(false);
    }
    d.lossy_banner.set_visible(lossy);
    d.allow_lossy_switch.row.set_visible(lossy);
    let allow = d.allow_lossy_switch.is_active();
    d.start_btn
        .set_sensitive(!running && stem_start_allowed(lossy, allow));
}

pub(super) fn bundle_format_items() -> [(
    crate::song_bundle::BundleFormat,
    &'static str,
    Option<kit::HelpSpec>,
); 3] {
    use crate::song_bundle::BundleFormat;
    [
        (BundleFormat::M4a, "M4A 192k", None),
        (BundleFormat::Opus, "Opus 128k", None),
        (BundleFormat::Mp3, "MP3 V2", None),
    ]
}

pub(super) fn sync_stem_dialog_mode(d: &StemDialogWidgets, slug_override: Option<&str>) {
    let mode = d.mode.get();
    d.mode_seg.set_active(mode);
    match mode {
        StemSourceMode::Url => {
            d.src_row.set_visible(true);
            d.src_entry
                .set_placeholder_text(Some("https://www.youtube.com/watch?v=... or video ID"));
            d.browse_btn.set_visible(false);
            d.resep_info_lbl.set_visible(false);
        }
        StemSourceMode::LocalFile => {
            d.src_row.set_visible(true);
            d.src_entry
                .set_placeholder_text(Some("/path/to/audio.(flac|wav|mp3|m4a|ogg)"));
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
            d.resep_info_lbl.set_label(&format!(
                "Reuses ~/Documents/BIAS-FX2/songs/{disp}/full.flac"
            ));
        }
    }
}

pub(super) fn sync_stem_dialog_quality(d: &StemDialogWidgets) {
    d.qual_seg.set_active(d.quality.get());
}

fn sync_stem_details_disclosure(d: &StemDialogWidgets) {
    let open = d.details_open.get();
    d.details_box.set_visible(open);
    d.details_chev.set_icon(if open {
        icons::UiIcon::ChevronDown
    } else {
        icons::UiIcon::ChevronRight
    });
}

const TITLE_PLACEHOLDER_DEFAULT: &str = "e.g. Tool - Lateralus";
const TITLE_PLACEHOLDER_FETCHING: &str = "Fetching title from YouTube…";
const TITLE_FETCH_DEBOUNCE_MS: u64 = 250;

fn clear_title_fetch_timer(d: &StemDialogWidgets) {
    if let Some(id) = d.title_fetch_timer.borrow_mut().take() {
        id.remove();
    }
}

fn restore_title_placeholder(d: &StemDialogWidgets) {
    d.title_entry
        .set_placeholder_text(Some(TITLE_PLACEHOLDER_DEFAULT));
}

fn cancel_title_fetch_timer(d: &StemDialogWidgets) {
    clear_title_fetch_timer(d);
    restore_title_placeholder(d);
}

fn apply_url_change_action(app: &Rc<RefCell<App>>, d: &StemDialogWidgets, action: UrlChangeAction) {
    match action {
        UrlChangeAction::Noop => {}
        UrlChangeAction::CancelFetch => {
            cancel_title_fetch_timer(d);
        }
        UrlChangeAction::ScheduleFetch {
            generation,
            video_id,
        } => {
            clear_title_fetch_timer(d);
            d.title_entry
                .set_placeholder_text(Some(TITLE_PLACEHOLDER_FETCHING));
            let app_t = app.clone();
            let dw_t = d.clone();
            let tid = glib::timeout_add_local_once(
                std::time::Duration::from_millis(TITLE_FETCH_DEBOUNCE_MS),
                move || {
                    dw_t.title_fetch_timer.borrow_mut().take();
                    if dw_t.mode.get() != StemSourceMode::Url
                        || !dw_t.auto_title.borrow().is_current_fetch(generation)
                    {
                        restore_title_placeholder(&dw_t);
                        return;
                    }
                    let emit_opt = app_t.borrow().stem_emit.clone();
                    let Some(emit) = emit_opt else {
                        restore_title_placeholder(&dw_t);
                        return;
                    };
                    let vid = video_id.clone();
                    std::thread::spawn(move || {
                        let result = stems::fetch_youtube_title(&vid);
                        emit(StemEvent::TitleFetched {
                            generation,
                            video_id: vid,
                            result,
                        });
                    });
                },
            );
            *d.title_fetch_timer.borrow_mut() = Some(tid);
        }
    }
}

fn set_stem_status(d: &StemDialogWidgets, text: &str, tone: kit::Tone) {
    d.status_lbl.set_label(text);
    kit::set_tone(&d.status_lbl, tone);
    kit::set_tone(&d.progress_bar, tone);
}

pub(super) fn close_stem_dialog(app: &Rc<RefCell<App>>) {
    let (host_opt, dw_opt) = {
        let mut a = app.borrow_mut();
        let _ = a.dropdowns.close_overlay(OverlayId::SeparateAudioMixes);
        (
            a.shell.as_ref().map(|s| s.header.sheet_host.clone()),
            a.stem_dialog.clone(),
        )
    };
    if let Some(ref dw) = dw_opt {
        cancel_title_fetch_timer(dw);
        dw.auto_title.borrow_mut().cancel_pending_fetch();
    }
    if let Some(host) = host_opt {
        host.dismiss();
    }
}

pub(super) fn ensure_stem_dialog(app: &Rc<RefCell<App>>) -> StemDialogWidgets {
    if let Some(existing) = app.borrow().stem_dialog.clone() {
        return existing;
    }
    let ctx = app.borrow().kit_ctx();

    let root = gtk4::Box::new(Orientation::Vertical, 10);
    kit::add_class(&root, kit::UiClass::ModalFrame);

    let mode = Rc::new(Cell::new(StemSourceMode::Url));
    let quality = Rc::new(Cell::new(StemQuality::Sota));
    let resep_slug: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let slug_manual = Rc::new(Cell::new(false));
    let syncing = Rc::new(Cell::new(false));
    let details_open = Rc::new(Cell::new(false));
    let lossy_blocked = Rc::new(Cell::new(false));
    let portable_format = Rc::new(Cell::new(crate::song_bundle::BundleFormat::M4a));
    let auto_title = Rc::new(RefCell::new(AutoTitleState::default()));
    let title_fetch_timer: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));

    // Header
    let header = gtk4::Box::new(Orientation::Horizontal, 6);
    let title_hdr_lbl = Label::builder()
        .label("Separate Audio Mixes")
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&title_hdr_lbl, kit::UiClass::TextTitle);
    header.append(&title_hdr_lbl);

    let min_ib = kit::icon_btn(
        icons::UiIcon::Minus,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Minimize",
            shortcut: None,
            body: Some("Keeps separation running with a live progress badge in Songs."),
        },
        &ctx,
    );
    min_ib.button.set_focusable(false);
    min_ib.button.set_focus_on_click(false);
    header.append(&min_ib.button);

    let close_ib = kit::icon_btn(
        icons::UiIcon::Close,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Close",
            shortcut: Some("Esc"),
            body: None,
        },
        &ctx,
    );
    close_ib.button.set_focusable(false);
    close_ib.button.set_focus_on_click(false);
    header.append(&close_ib.button);
    root.append(&header);

    let hdr_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&hdr_sep, kit::UiClass::Divider);
    root.append(&hdr_sep);

    // Source selector
    root.append(&kit::section_header("SOURCE"));

    let mode_for_cb = mode.clone();
    let app_mode_cb = app.clone();
    let dw_slot: Rc<RefCell<Option<StemDialogWidgets>>> = Rc::new(RefCell::new(None));
    let dw_mode_cb = dw_slot.clone();
    let mode_seg = kit::segmented_group(
        &[
            (StemSourceMode::Url, "YouTube URL", None),
            (StemSourceMode::LocalFile, "Local File", None),
            (StemSourceMode::Reseparate, "Re-separate", None),
        ],
        StemSourceMode::Url,
        &ctx,
        move |target| {
            mode_for_cb.set(target);
            if let Some(ref dw) = *dw_mode_cb.borrow() {
                let saved_resep = dw.resep_slug.borrow().clone();
                let next_slug = auto_slug_on_mode_change(
                    target,
                    dw.slug_manual.get(),
                    &dw.title_entry.text(),
                    saved_resep.as_deref(),
                );
                if let Some(ref slug) = next_slug {
                    dw.syncing.set(true);
                    dw.slug_entry.set_text(slug);
                    dw.syncing.set(false);
                }
                sync_stem_dialog_mode(dw, next_slug.as_deref());
                sync_stem_resep_lossy_guard(&app_mode_cb, dw);
                let action = dw
                    .auto_title
                    .borrow_mut()
                    .on_mode_changed(target, &dw.src_entry.text());
                apply_url_change_action(&app_mode_cb, dw, action);
            }
        },
    );
    mode_seg.widget.set_halign(Align::Fill);
    mode_seg.widget.set_homogeneous(true);
    root.append(&mode_seg.widget);

    let src_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let src_entry = Entry::new();
    kit::add_class(&src_entry, kit::UiClass::Input);
    src_entry.set_hexpand(true);
    src_row.append(&src_entry);

    let browse_btn = kit::action_btn(
        "Browse…",
        Some(icons::UiIcon::Folder),
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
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
    kit::add_class(&resep_info_lbl, kit::UiClass::TextMono);
    kit::add_class(&resep_info_lbl, kit::UiClass::TextMuted);
    resep_info_lbl.set_visible(false);
    root.append(&resep_info_lbl);

    let lossy_banner = Label::builder()
        .label("Re-separating from a lossy Song Bundle degrades quality because no lossless full.flac is present.")
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    kit::add_class(&lossy_banner, kit::UiClass::Banner);
    kit::set_tone(&lossy_banner, kit::Tone::Warn);
    root.append(&lossy_banner);

    let app_lossy_cb = app.clone();
    let dw_lossy_cb = dw_slot.clone();
    let allow_lossy_switch = kit::switch_row(
        "Allow lossy source",
        false,
        Some(kit::HelpSpec {
            title: "Allow lossy source",
            shortcut: None,
            body: Some("Permit re-separation from a compressed Song Bundle Audio Mix."),
        }),
        &ctx,
        move |allowed| {
            if let Some(ref dw) = *dw_lossy_cb.borrow() {
                let running = app_lossy_cb.borrow().stem_runner.is_running();
                dw.start_btn
                    .set_sensitive(!running && stem_start_allowed(dw.lossy_blocked.get(), allowed));
            }
        },
    );
    allow_lossy_switch.row.set_visible(false);
    root.append(&allow_lossy_switch.row);

    // Title
    root.append(&kit::section_header("TITLE"));
    let title_entry = Entry::new();
    kit::add_class(&title_entry, kit::UiClass::Input);
    title_entry.set_placeholder_text(Some(TITLE_PLACEHOLDER_DEFAULT));
    root.append(&title_entry);

    // Quality selector
    root.append(&kit::section_header("QUALITY"));
    let qual_for_cb = quality.clone();
    let qual_seg = kit::segmented_group(
        &[
            (
                StemQuality::Sota,
                "Best",
                Some(kit::HelpSpec {
                    title: "Best (SOTA)",
                    shortcut: None,
                    body: Some(
                        "3-stage separation cascade (~20 min per Song) for final Audio Mixes.",
                    ),
                }),
            ),
            (
                StemQuality::Fast,
                "Fast",
                Some(kit::HelpSpec {
                    title: "Fast",
                    shortcut: None,
                    body: Some(
                        "Single-pass BS-Roformer-SW separation (~1 min per Song) for a quick preview.",
                    ),
                }),
            ),
        ],
        StemQuality::Sota,
        &ctx,
        move |q| {
            qual_for_cb.set(q);
        },
    );
    qual_seg.widget.set_halign(Align::Fill);
    qual_seg.widget.set_homogeneous(true);
    root.append(&qual_seg.widget);

    let fmt_for_cb = portable_format.clone();
    let export_fmt_seg = kit::segmented_group(
        &bundle_format_items(),
        crate::song_bundle::BundleFormat::M4a,
        &ctx,
        move |fmt| {
            fmt_for_cb.set(fmt);
        },
    );
    export_fmt_seg.widget.set_halign(Align::Fill);
    export_fmt_seg.widget.set_homogeneous(true);
    export_fmt_seg.widget.set_visible(false);

    let fmt_widget_toggle = export_fmt_seg.widget.clone();
    let export_switch = kit::switch_row(
        "Also export Song Bundle",
        false,
        Some(kit::HelpSpec {
            title: "Also export Song Bundle",
            shortcut: None,
            body: Some(
                "Create a compressed Song Bundle archive in your exports folder after separation.",
            ),
        }),
        &ctx,
        move |on| {
            fmt_widget_toggle.set_visible(on);
        },
    );
    root.append(&export_switch.row);
    root.append(&export_fmt_seg.widget);

    let mid_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&mid_sep, kit::UiClass::Divider);
    root.append(&mid_sep);

    // Status + Progress
    let status_lbl = Label::builder()
        .label("Ready to separate 9 lossless 48 kHz Audio Mixes.")
        .xalign(0.0)
        .wrap(true)
        .build();
    kit::add_class(&status_lbl, kit::UiClass::TextMono);
    root.append(&status_lbl);

    let progress_bar = ProgressBar::new();
    progress_bar.set_fraction(0.0);
    root.append(&progress_bar);

    // Collapsible Details disclosure (Slug + stdout log) — starts closed
    let details_toggle_btn = Button::new();
    kit::add_class(&details_toggle_btn, kit::UiClass::BtnGhost);
    details_toggle_btn.set_halign(Align::Start);
    details_toggle_btn.set_focusable(false);
    details_toggle_btn.set_focus_on_click(false);
    let details_toggle_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let details_chev = kit::IconView::new(icons::UiIcon::ChevronRight, 14, &ctx.registry);
    let details_lbl = Label::new(Some("Details"));
    details_toggle_row.append(&details_chev.area);
    details_toggle_row.append(&details_lbl);
    details_toggle_btn.set_child(Some(&details_toggle_row));
    root.append(&details_toggle_btn);

    let details_box = gtk4::Box::new(Orientation::Vertical, 6);
    details_box.set_visible(false);

    details_box.append(&kit::section_header("SLUG"));
    let slug_entry = Entry::new();
    kit::add_class(&slug_entry, kit::UiClass::Input);
    slug_entry.set_placeholder_text(Some("e.g. lateralus"));
    details_box.append(&slug_entry);

    let log_scroll = ScrolledWindow::new();
    kit::add_class(&log_scroll, kit::UiClass::Card);
    log_scroll.set_policy(PolicyType::Automatic, PolicyType::Automatic);
    log_scroll.set_min_content_height(90);
    log_scroll.set_max_content_height(130);
    log_scroll.set_propagate_natural_height(true);
    let log_lbl = Label::builder()
        .label("")
        .xalign(0.0)
        .yalign(0.0)
        .wrap(false)
        .selectable(true)
        .build();
    kit::add_class(&log_lbl, kit::UiClass::TextMono);
    log_lbl.set_margin_top(4);
    log_lbl.set_margin_bottom(4);
    log_lbl.set_margin_start(6);
    log_lbl.set_margin_end(6);
    log_scroll.set_child(Some(&log_lbl));
    details_box.append(&log_scroll);
    root.append(&details_box);

    // Footer
    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    let load_btn = kit::action_btn("Load Song", None, kit::ButtonVariant::Action, None, &ctx);
    load_btn.set_focusable(false);
    load_btn.set_focus_on_click(false);
    load_btn.set_visible(false);
    footer.append(&load_btn);

    let f_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    f_spacer.set_hexpand(true);
    footer.append(&f_spacer);

    let cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Danger, None, &ctx);
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    cancel_btn.set_visible(false);
    footer.append(&cancel_btn);

    let start_btn = kit::action_btn("Start", None, kit::ButtonVariant::Primary, None, &ctx);
    start_btn.set_focusable(false);
    start_btn.set_focus_on_click(false);
    footer.append(&start_btn);

    let close_btn = kit::action_btn("Close", None, kit::ButtonVariant::Ghost, None, &ctx);
    close_btn.set_focusable(false);
    close_btn.set_focus_on_click(false);
    footer.append(&close_btn);
    root.append(&footer);

    let dw = StemDialogWidgets {
        root,
        mode,
        quality,
        resep_slug,
        slug_manual,
        syncing,
        details_open,
        lossy_blocked,
        portable_format,
        auto_title,
        title_fetch_timer,
        mode_seg,
        src_row,
        src_entry,
        browse_btn,
        resep_info_lbl,
        lossy_banner,
        allow_lossy_switch,
        title_entry,
        slug_entry,
        qual_seg,
        export_switch,
        export_fmt_seg,
        details_chev,
        details_box,
        status_lbl,
        progress_bar,
        log_scroll,
        log_lbl,
        load_btn,
        cancel_btn,
        start_btn,
    };
    *dw_slot.borrow_mut() = Some(dw.clone());

    sync_stem_dialog_mode(&dw, None);
    sync_stem_dialog_quality(&dw);
    sync_stem_details_disclosure(&dw);

    // Details disclosure toggle
    {
        let dw_c = dw.clone();
        details_toggle_btn.connect_clicked(move |_| {
            let next = !dw_c.details_open.get();
            dw_c.details_open.set(next);
            sync_stem_details_disclosure(&dw_c);
        });
    }

    // Minimize / Close buttons hide the modal while keeping running jobs alive
    {
        let app_c = app.clone();
        min_ib.button.connect_clicked(move |_| {
            close_stem_dialog(&app_c);
        });
    }
    {
        let app_c = app.clone();
        close_ib.button.connect_clicked(move |_| {
            close_stem_dialog(&app_c);
        });
    }
    {
        let app_c = app.clone();
        close_btn.connect_clicked(move |_| {
            close_stem_dialog(&app_c);
        });
    }

    // Source URL -> auto-fetch YouTube video title unless user manually edited title
    {
        let app_c = app.clone();
        let dw_c = dw.clone();
        dw.src_entry.connect_changed(move |e| {
            if dw_c.syncing.get() {
                return;
            }
            let action = dw_c
                .auto_title
                .borrow_mut()
                .on_url_changed(dw_c.mode.get(), &e.text());
            apply_url_change_action(&app_c, &dw_c, action);
        });
    }
    // Title -> track manual edits (blocking auto-title overwrites) and auto-slugify
    {
        let dw_c = dw.clone();
        dw.title_entry.connect_changed(move |e| {
            if dw_c.syncing.get() {
                return;
            }
            if dw_c.auto_title.borrow_mut().on_title_edited(&e.text()) {
                cancel_title_fetch_timer(&dw_c);
            }
            if let Some(slug) =
                auto_slug_on_title_change(dw_c.mode.get(), dw_c.slug_manual.get(), &e.text())
            {
                dw_c.syncing.set(true);
                dw_c.slug_entry.set_text(&slug);
                dw_c.syncing.set(false);
                if dw_c.mode.get() == StemSourceMode::Reseparate {
                    sync_stem_dialog_mode(&dw_c, Some(&slug));
                }
            }
        });
    }
    // Slug manual edit tracking
    {
        let app_c = app.clone();
        let dw_c = dw.clone();
        dw.slug_entry.connect_changed(move |e| {
            if dw_c.syncing.get() {
                return;
            }
            dw_c.slug_manual.set(!e.text().trim().is_empty());
            if dw_c.mode.get() == StemSourceMode::Reseparate {
                sync_stem_dialog_mode(&dw_c, None);
                sync_stem_resep_lossy_guard(&app_c, &dw_c);
            }
        });
    }
    // Browse audio file
    {
        let app_c = app.clone();
        let dw_c = dw.clone();
        dw.browse_btn.connect_clicked(move |_| {
            let parent_win = app_c.borrow().win.clone();
            let dialog = FileDialog::builder().title("Choose Audio File").build();
            let filter = FileFilter::new();
            filter.set_name(Some(
                "Audio (*.flac, *.wav, *.mp3, *.m4a, *.ogg, *.opus, *.aac, *.webm)",
            ));
            for ext in ["flac", "wav", "mp3", "m4a", "ogg", "opus", "aac", "webm"] {
                filter.add_pattern(&format!("*.{ext}"));
                filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
            }
            let filters = gio::ListStore::new::<FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
            let dw_f = dw_c.clone();
            dialog.open(Some(&parent_win), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    dw_f.syncing.set(true);
                    dw_f.src_entry.set_text(&path.to_string_lossy());
                    if dw_f.title_entry.text().trim().is_empty()
                        && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                    {
                        let clean = stem.replace('_', " ").trim().to_string();
                        dw_f.title_entry.set_text(&clean);
                        if let Some(slug) = auto_slug_on_title_change(
                            dw_f.mode.get(),
                            dw_f.slug_manual.get(),
                            &clean,
                        ) {
                            dw_f.slug_entry.set_text(&slug);
                        }
                    }
                    dw_f.syncing.set(false);
                }
            });
        });
    }
    // Cancel running job
    {
        let app_c = app.clone();
        dw.cancel_btn.connect_clicked(move |_| {
            let runner = app_c.borrow().stem_runner.clone();
            runner.cancel();
            if let Some(ref d) = app_c.borrow().stem_dialog {
                set_stem_status(d, "Cancelling…", kit::Tone::Neutral);
            }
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
                close_stem_dialog(&app_c);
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
                    set_stem_status(&dw_c, &msg, kit::Tone::Danger);
                    return;
                }
            };
            let title = dw_c.title_entry.text().trim().to_string();
            let source = match dw_c.mode.get() {
                StemSourceMode::Url => {
                    let url = dw_c.src_entry.text().trim().to_string();
                    if url.is_empty() {
                        set_stem_status(
                            &dw_c,
                            "Please enter a YouTube URL or video ID.",
                            kit::Tone::Danger,
                        );
                        return;
                    }
                    StemSource::Url(url)
                }
                StemSourceMode::LocalFile => {
                    let raw = dw_c.src_entry.text().trim().to_string();
                    if raw.is_empty() {
                        set_stem_status(
                            &dw_c,
                            "Please choose a local audio file.",
                            kit::Tone::Danger,
                        );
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
                export_portable: dw_c.export_switch.is_active(),
                portable_format: dw_c.portable_format.get(),
                force_lossy: dw_c.allow_lossy_switch.is_active(),
            };
            let (runner, emit_opt) = {
                let a = app_c.borrow();
                (a.stem_runner.clone(), a.stem_emit.clone())
            };
            let Some(emit) = emit_opt else {
                set_stem_status(
                    &dw_c,
                    "Separator worker not initialized.",
                    kit::Tone::Danger,
                );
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
                    dw_c.progress_bar.set_fraction(0.0);
                    set_stem_status(&dw_c, "Starting separator…", kit::Tone::Neutral);
                    dw_c.log_lbl.set_label("");
                    dw_c.start_btn.set_sensitive(false);
                    dw_c.cancel_btn.set_visible(true);
                    dw_c.load_btn.set_visible(false);
                    refresh_songs_add_btn(&a);
                }
                Err(err) => {
                    set_stem_status(&dw_c, &err, kit::Tone::Danger);
                }
            }
        });
    }

    app.borrow_mut().stem_dialog = Some(dw.clone());
    dw
}

pub(super) fn open_stem_dialog(
    app: &Rc<RefCell<App>>,
    reseparate_target: Option<(String, String)>,
) {
    close_other_toolbar_dropdowns(app, None);
    let dw = ensure_stem_dialog(app);
    let (running, host_opt) = {
        let a = app.borrow();
        (
            a.stem_runner.is_running(),
            a.shell.as_ref().map(|_s| _s.header.sheet_host.clone()),
        )
    };
    if !running {
        cancel_title_fetch_timer(&dw);
        dw.auto_title
            .borrow_mut()
            .reset(reseparate_target.is_some());
        dw.syncing.set(true);
        if let Some((slug, title)) = reseparate_target {
            *dw.resep_slug.borrow_mut() = Some(slug.clone());
            dw.mode.set(StemSourceMode::Reseparate);
            dw.title_entry.set_text(&title);
            dw.slug_entry.set_text(&slug);
            dw.slug_manual.set(false);
            sync_stem_dialog_mode(&dw, Some(&slug));
        } else {
            *dw.resep_slug.borrow_mut() = None;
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
        dw.portable_format
            .set(crate::song_bundle::BundleFormat::M4a);
        dw.export_fmt_seg
            .set_active(crate::song_bundle::BundleFormat::M4a);
        dw.export_switch.set_active(false);
        dw.export_fmt_seg.widget.set_visible(false);
        dw.allow_lossy_switch.set_active(false);
        dw.details_open.set(false);
        sync_stem_details_disclosure(&dw);
        dw.progress_bar.set_fraction(0.0);
        set_stem_status(
            &dw,
            "Ready to separate 9 lossless 48 kHz Audio Mixes.",
            kit::Tone::Neutral,
        );
        dw.log_lbl.set_label("");
        dw.cancel_btn.set_visible(false);
        dw.load_btn.set_visible(false);
        sync_stem_resep_lossy_guard(app, &dw);
        let mut a = app.borrow_mut();
        a.stem_log_lines.clear();
        a.stem_last_finished = None;
    }
    if let Some(host) = host_opt {
        let plan = {
            let mut a = app.borrow_mut();
            let ctx = dropdown_context(&a);
            a.dropdowns.open_overlay(OverlayId::SeparateAudioMixes, ctx)
        };
        execute_dropdown_plan(app, plan);
        host.present_widget(&dw.root, 480, 48, true, true);
    }
}

pub(super) fn handle_stem_event(app: &Rc<RefCell<App>>, ev: StemEvent) {
    match ev {
        StemEvent::Progress { fraction, stage } => {
            let mut a = app.borrow_mut();
            a.stem_progress = fraction;
            a.stem_stage = stage.clone();
            if let Some(ref d) = a.stem_dialog {
                d.progress_bar.set_fraction(fraction);
                set_stem_status(
                    d,
                    &format!("{} ({:.0}%)", stage, (fraction * 100.0).clamp(0.0, 100.0)),
                    kit::Tone::Neutral,
                );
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
            export_path,
            export_warning,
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
                    let allowed =
                        stem_start_allowed(d.lossy_blocked.get(), d.allow_lossy_switch.is_active());
                    d.start_btn.set_sensitive(allowed);
                    d.cancel_btn.set_visible(false);
                    d.load_btn.set_visible(ok);
                    d.load_btn.set_sensitive(ok);
                    if ok {
                        d.progress_bar.set_fraction(1.0);
                        let tone = if export_warning.is_some() {
                            kit::Tone::Warn
                        } else {
                            kit::Tone::Ok
                        };
                        let status = format_stem_finished_status(
                            &message,
                            export_path.as_deref(),
                            export_warning.as_deref(),
                        );
                        set_stem_status(d, &status, tone);
                    } else if cancelled {
                        set_stem_status(d, &message, kit::Tone::Neutral);
                    } else {
                        set_stem_status(d, &message, kit::Tone::Danger);
                    }
                }
                refresh_songs_add_btn(&a);
                let reload = ok && !a.rec_running() && !a.pb().playing;
                (a.dropdowns.is_open(OverlayId::Songs) && ok, reload)
            };
            if songs_op {
                rebuild_songs_rows(app);
            }
            if should_reload {
                load_song_by_slug_into_app(app, &slug);
            }
        }
        StemEvent::TitleFetched {
            generation,
            video_id,
            result,
        } => {
            let (dw_opt, running) = {
                let a = app.borrow();
                (a.stem_dialog.clone(), a.stem_runner.is_running())
            };
            let Some(dw) = dw_opt else {
                return;
            };
            let outcome = dw.auto_title.borrow_mut().on_fetch_completed(
                dw.mode.get(),
                dw.slug_manual.get(),
                generation,
                &video_id,
                result,
            );
            match outcome {
                TitleFetchOutcome::Ignore => {}
                TitleFetchOutcome::Apply { title, slug } => {
                    restore_title_placeholder(&dw);
                    dw.syncing.set(true);
                    dw.title_entry.set_text(&title);
                    if let Some(ref s) = slug {
                        dw.slug_entry.set_text(s);
                    }
                    dw.syncing.set(false);
                }
                TitleFetchOutcome::Failed { error } => {
                    eprintln!("YouTube title lookup failed for {video_id}: {error}");
                    restore_title_placeholder(&dw);
                    if !running {
                        set_stem_status(
                            &dw,
                            "Could not fetch YouTube title — enter one manually.",
                            kit::Tone::Neutral,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reseparate_title_change_keeps_target_slug() {
        assert_eq!(
            auto_slug_on_title_change(StemSourceMode::Reseparate, false, "Tool - Pneuma Remix"),
            None
        );
    }

    #[test]
    fn switching_from_reseparate_to_url_or_local_rederives_slug() {
        assert_eq!(
            auto_slug_on_mode_change(StemSourceMode::Url, false, "Tool - Pneuma", Some("pneuma")),
            Some("tool-pneuma".to_string())
        );
        assert_eq!(
            auto_slug_on_mode_change(
                StemSourceMode::LocalFile,
                false,
                "Tool - Pneuma",
                Some("pneuma")
            ),
            Some("tool-pneuma".to_string())
        );
        assert_eq!(
            auto_slug_on_title_change(StemSourceMode::Url, false, "Avril Lavigne - I'm With You"),
            Some("avril-lavigne-i-m-with-you".to_string())
        );
    }

    #[test]
    fn switching_back_to_reseparate_restores_resep_slug() {
        assert_eq!(
            auto_slug_on_mode_change(
                StemSourceMode::Reseparate,
                false,
                "Avril Lavigne - I'm With You",
                Some("pneuma")
            ),
            Some("pneuma".to_string())
        );
    }

    #[test]
    fn manual_slug_preserved_across_title_and_mode_changes() {
        assert_eq!(
            auto_slug_on_title_change(StemSourceMode::Url, true, "New Song"),
            None
        );
        for mode in [
            StemSourceMode::Url,
            StemSourceMode::LocalFile,
            StemSourceMode::Reseparate,
        ] {
            assert_eq!(
                auto_slug_on_mode_change(mode, true, "New Song", Some("pneuma")),
                None
            );
        }
    }

    #[test]
    fn fresh_dialog_switching_to_reseparate_keeps_auto_slug() {
        assert_eq!(
            auto_slug_on_mode_change(StemSourceMode::Reseparate, false, "My Song", None),
            None
        );
    }

    #[test]
    fn auto_title_valid_url_schedules_and_applies_title_and_slug() {
        let mut st = AutoTitleState::default();
        assert_eq!(
            st.on_url_changed(
                StemSourceMode::Url,
                "https://www.youtube.com/watch?v=dGR65RWwzg8"
            ),
            UrlChangeAction::ScheduleFetch {
                generation: 1,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
        assert!(st.is_current_fetch(1));
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                false,
                1,
                "dGR65RWwzg8",
                Ok("Avril Lavigne - I'm With You".to_string())
            ),
            TitleFetchOutcome::Apply {
                title: "Avril Lavigne - I'm With You".to_string(),
                slug: Some("avril-lavigne-i-m-with-you".to_string()),
            }
        );
    }

    #[test]
    fn auto_title_manual_edit_cancels_fetch_and_blocks_overwrites() {
        let mut st = AutoTitleState::default();
        let action = st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8");
        assert!(matches!(
            action,
            UrlChangeAction::ScheduleFetch { generation: 1, .. }
        ));
        assert!(st.on_title_edited("My Custom Title"));
        assert!(!st.is_current_fetch(1));
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                false,
                1,
                "dGR65RWwzg8",
                Ok("Fetched Title".to_string())
            ),
            TitleFetchOutcome::Ignore
        );
        assert_eq!(
            st.on_url_changed(
                StemSourceMode::Url,
                "https://www.youtube.com/watch?v=abcDEF12345"
            ),
            UrlChangeAction::Noop
        );
    }

    #[test]
    fn auto_title_clearing_title_resumes_auto_fetching_on_next_url() {
        let mut st = AutoTitleState::default();
        assert!(st.on_title_edited("Manual"));
        assert!(!st.on_title_edited("   "));
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 2,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
    }

    #[test]
    fn auto_title_replacing_url_drops_stale_fetch() {
        let mut st = AutoTitleState::default();
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 1,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "abcDEF12345"),
            UrlChangeAction::ScheduleFetch {
                generation: 2,
                video_id: "abcDEF12345".to_string(),
            }
        );
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                false,
                1,
                "dGR65RWwzg8",
                Ok("Old".to_string())
            ),
            TitleFetchOutcome::Ignore
        );
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                false,
                2,
                "abcDEF12345",
                Ok("New Song".to_string())
            ),
            TitleFetchOutcome::Apply {
                title: "New Song".to_string(),
                slug: Some("new-song".to_string()),
            }
        );
    }

    #[test]
    fn auto_title_same_video_id_query_param_edit_is_noop() {
        let mut st = AutoTitleState::default();
        assert!(matches!(
            st.on_url_changed(
                StemSourceMode::Url,
                "https://www.youtube.com/watch?v=dGR65RWwzg8"
            ),
            UrlChangeAction::ScheduleFetch { generation: 1, .. }
        ));
        assert_eq!(
            st.on_url_changed(
                StemSourceMode::Url,
                "https://www.youtube.com/watch?v=dGR65RWwzg8&t=30"
            ),
            UrlChangeAction::Noop
        );
    }

    #[test]
    fn auto_title_invalid_or_empty_url_cancels_fetch() {
        let mut st = AutoTitleState::default();
        assert!(matches!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch { generation: 1, .. }
        ));
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "https://www.youtube.com/watch?v=dGR"),
            UrlChangeAction::CancelFetch
        );
        assert!(!st.is_current_fetch(1));
    }

    #[test]
    fn auto_title_mode_switch_cancels_and_reschedules_when_returning_to_url() {
        let mut st = AutoTitleState::default();
        assert!(matches!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch { generation: 1, .. }
        ));
        assert_eq!(
            st.on_mode_changed(StemSourceMode::LocalFile, "dGR65RWwzg8"),
            UrlChangeAction::CancelFetch
        );
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::LocalFile,
                false,
                1,
                "dGR65RWwzg8",
                Ok("Should Ignore".to_string())
            ),
            TitleFetchOutcome::Ignore
        );
        assert_eq!(
            st.on_mode_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 3,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
    }

    #[test]
    fn auto_title_reset_handles_fresh_and_reseparate_opens() {
        let mut st = AutoTitleState::default();
        let _ = st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8");
        st.reset(true);
        assert!(!st.is_current_fetch(1));
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::Noop
        );

        st.reset(false);
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 4,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
    }

    #[test]
    fn auto_title_failure_clears_last_video_id_for_retry_and_preserves_manual_slug() {
        let mut st = AutoTitleState::default();
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 1,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                false,
                1,
                "dGR65RWwzg8",
                Err("timeout".to_string())
            ),
            TitleFetchOutcome::Failed {
                error: "timeout".to_string(),
            }
        );
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 2,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                true,
                2,
                "dGR65RWwzg8",
                Ok("Avril Lavigne - I'm With You".to_string())
            ),
            TitleFetchOutcome::Apply {
                title: "Avril Lavigne - I'm With You".to_string(),
                slug: None,
            }
        );
    }

    #[test]
    fn auto_title_cancel_pending_fetch_only_invalidates_in_flight() {
        let mut st = AutoTitleState::default();
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 1,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
        st.cancel_pending_fetch();
        assert!(!st.is_current_fetch(1));
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                false,
                1,
                "dGR65RWwzg8",
                Ok("Late".to_string())
            ),
            TitleFetchOutcome::Ignore
        );
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::ScheduleFetch {
                generation: 3,
                video_id: "dGR65RWwzg8".to_string(),
            }
        );
        assert_eq!(
            st.on_fetch_completed(
                StemSourceMode::Url,
                false,
                3,
                "dGR65RWwzg8",
                Ok("Resolved".to_string())
            ),
            TitleFetchOutcome::Apply {
                title: "Resolved".to_string(),
                slug: Some("resolved".to_string()),
            }
        );
        // No fetch in flight: cancelling preserves last_video_id.
        st.cancel_pending_fetch();
        assert_eq!(
            st.on_url_changed(StemSourceMode::Url, "dGR65RWwzg8"),
            UrlChangeAction::Noop
        );
    }

    #[test]
    fn lossy_reseparate_guard_blocks_only_lossy_resep_until_allowed() {
        assert!(is_lossy_reseparate_source(
            StemSourceMode::Reseparate,
            "my-song",
            true,
            false
        ));
        assert!(!is_lossy_reseparate_source(
            StemSourceMode::Reseparate,
            "my-song",
            true,
            true
        ));
        assert!(!is_lossy_reseparate_source(
            StemSourceMode::Reseparate,
            "my-song",
            false,
            false
        ));
        assert!(!is_lossy_reseparate_source(
            StemSourceMode::Url,
            "my-song",
            true,
            false
        ));
        assert!(stem_start_allowed(false, false));
        assert!(!stem_start_allowed(true, false));
        assert!(stem_start_allowed(true, true));
    }

    #[test]
    fn finished_status_surfaces_export_path_and_trailing_warning_without_duplicating() {
        let path = PathBuf::from("/tmp/exports/demo-portable.zip");
        let s = format_stem_finished_status(
            "Separation complete.",
            Some(&path),
            Some("ffmpeg exited 1"),
        );
        assert!(s.contains("Separation complete."));
        assert!(s.contains("/tmp/exports/demo-portable.zip"));
        assert!(s.contains("Warning: ffmpeg exited 1"));

        let already = format_stem_finished_status(
            "Done (warning: disk full) /tmp/exports/demo-portable.zip",
            Some(&path),
            Some("warning: disk full"),
        );
        assert_eq!(
            already,
            "Done (warning: disk full) /tmp/exports/demo-portable.zip"
        );
    }
}
