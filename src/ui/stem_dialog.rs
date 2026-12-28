use super::*;

pub(super) fn sync_stem_dialog_mode(d: &StemDialogWidgets, slug_override: Option<&str>) {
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
    let q = d.quality.get();
    if q == StemQuality::Sota {
        d.qual_sota_btn.add_css_class("seg-on");
        d.qual_fast_btn.remove_css_class("seg-on");
    } else {
        d.qual_sota_btn.remove_css_class("seg-on");
        d.qual_fast_btn.add_css_class("seg-on");
    }
}

pub(super) fn ensure_stem_dialog(app: &Rc<RefCell<App>>) -> StemDialogWidgets {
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

    let slug_hdr = Label::builder()
        .label("SLUG (FOLDER NAME)")
        .xalign(0.0)
        .build();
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
            filter.set_name(Some(
                "Audio (*.flac, *.wav, *.mp3, *.m4a, *.ogg, *.opus, *.aac)",
            ));
            for ext in ["flac", "wav", "mp3", "m4a", "ogg", "opus", "aac"] {
                filter.add_pattern(&format!("*.{ext}"));
                filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
            }
            let filters = gio::ListStore::new::<FileFilter>();
            filters.append(&filter);
            dialog.set_filters(Some(&filters));
            let dw_f = dw_c.clone();
            dialog.open(Some(&dw_c.win), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    dw_f.src_entry.set_text(&path.to_string_lossy());
                    if dw_f.title_entry.text().trim().is_empty()
                        && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                    {
                        let clean = stem.replace('_', " ").trim().to_string();
                        dw_f.title_entry.set_text(&clean);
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
                        dw_c.status_lbl
                            .set_label("Please enter a YouTube URL or video ID.");
                        dw_c.progress_bar.remove_css_class("stem-ok");
                        dw_c.progress_bar.add_css_class("stem-err");
                        return;
                    }
                    StemSource::Url(url)
                }
                StemSourceMode::LocalFile => {
                    let raw = dw_c.src_entry.text().trim().to_string();
                    if raw.is_empty() {
                        dw_c.status_lbl
                            .set_label("Please choose a local audio file.");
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
                dw_c.status_lbl
                    .set_label("Separator channel not initialized.");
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

pub(super) fn open_stem_dialog(
    app: &Rc<RefCell<App>>,
    reseparate_target: Option<(String, String)>,
) {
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

pub(super) fn handle_stem_event(app: &Rc<RefCell<App>>, ev: StemEvent) {
    match ev {
        StemEvent::Progress { fraction, stage } => {
            let mut a = app.borrow_mut();
            a.stem_progress = fraction;
            a.stem_stage = stage.clone();
            if let Some(ref d) = a.stem_dialog {
                d.progress_bar.remove_css_class("stem-ok");
                d.progress_bar.remove_css_class("stem-err");
                d.progress_bar.set_fraction(fraction);
                d.status_lbl.set_label(&format!(
                    "{} ({:.0}%)",
                    stage,
                    (fraction * 100.0).clamp(0.0, 100.0)
                ));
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
                let reload = ok && !a.rec_engine.is_running() && !a.pb().playing;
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
