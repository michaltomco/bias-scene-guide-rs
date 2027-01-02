use super::*;

pub(super) fn available_bundle_instruments(
    track_paths: &std::collections::BTreeMap<String, PathBuf>,
) -> Vec<&'static str> {
    song_catalog::MIX_INST_KEYS
        .iter()
        .copied()
        .filter(|inst| {
            track_paths.contains_key(*inst) || track_paths.contains_key(&format!("no_{inst}"))
        })
        .collect()
}

fn format_instrument_label(inst: &str) -> &'static str {
    match inst {
        "bass" => "Bass",
        "guitar" => "Guitar",
        "vocals" => "Vocals",
        "drums" => "Drums",
        _ => "Instrument",
    }
}

pub(super) fn format_import_preview_summary(preview: &crate::song_bundle::ImportPreview) -> String {
    let mut parts = Vec::new();
    let mix_count = preview.audio_mixes.len();
    parts.push(format!(
        "{mix_count} Audio Mix{}",
        if mix_count == 1 { "" } else { "es" }
    ));
    if let Some(ref fmt) = preview.format {
        let label = match preview.bitrate.as_deref() {
            Some(br) => format!("{} {br}", fmt.to_ascii_uppercase()),
            None => fmt.to_ascii_uppercase(),
        };
        parts.push(label);
    }
    if preview.has_tabs {
        parts.push("Tabs included".to_string());
    }
    if preview.loop_count > 0 {
        parts.push(format!(
            "{} Loop{}",
            preview.loop_count,
            if preview.loop_count == 1 { "" } else { "s" }
        ));
    }
    parts.join(" · ")
}

pub(super) fn import_conflict_banner(
    preview: &crate::song_bundle::ImportPreview,
) -> (kit::Tone, String) {
    if preview.existing_has_lossless {
        (
            kit::Tone::Danger,
            format!(
                "Warning: '{}' already exists locally with lossless .flac Audio Mixes. Overwriting will replace them with this Song Bundle. Local Presets, Preset Sets, and Mastery State will be preserved.",
                preview.slug
            ),
        )
    } else {
        (
            kit::Tone::Warn,
            format!(
                "'{}' already exists locally. Overwriting will replace its Audio Mixes and Tabs. Local Presets, Preset Sets, and Mastery State will be preserved.",
                preview.slug
            ),
        )
    }
}

fn zip_file_filter_store() -> gio::ListStore {
    let filter = FileFilter::new();
    filter.set_name(Some("Song Bundle (*.zip)"));
    filter.add_pattern("*.zip");
    let filters = gio::ListStore::new::<FileFilter>();
    filters.append(&filter);
    filters
}

fn next_action_token(counter: &Cell<u64>) -> u64 {
    let next = counter.get().wrapping_add(1);
    counter.set(next);
    next
}

pub(in crate::ui) fn open_export_bundle_view(app: &Rc<RefCell<App>>, slug: &str, song_title: &str) {
    use crate::song_bundle::{BundleFormat, ExportOptions};

    let (sheet_opt, avail_insts, has_tabs, default_dest, parent_win, ctx) = {
        let a = app.borrow();
        let tracks = a.core.catalog.song_track_paths(slug);
        let avail = available_bundle_instruments(&tracks);
        let tabs_cfg = a.core.catalog.song_tabs_cfg(slug);
        let has_tabs = !tabs_cfg.file.trim().is_empty();
        let opts = ExportOptions {
            slug: slug.to_string(),
            format: BundleFormat::M4a,
            bitrate: BundleFormat::M4a.default_bitrate(),
            instruments: None,
            include_tabs: has_tabs,
            zip: true,
            out: None,
        };
        let dest =
            crate::song_bundle::resolve_export_output_path(&opts, &crate::util::exports_dir_path());
        (
            shell::try_ui_shell().map(|s| s.songs.sheet.clone()),
            avail,
            has_tabs,
            dest,
            shell::try_ui_shell()
                .expect("UiShell installed")
                .win
                .clone(),
            a.kit_ctx(),
        )
    };
    let Some(sheet) = sheet_opt else {
        return;
    };

    let root = gtk4::Box::new(Orientation::Vertical, 8);
    root.set_margin_top(2);
    root.set_margin_bottom(2);

    // Header
    let hdr_row = gtk4::Box::new(Orientation::Vertical, 2);
    let title_lbl = Label::builder()
        .label("Export Song Bundle")
        .xalign(0.0)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextTitle);
    hdr_row.append(&title_lbl);

    let sub_lbl = Label::builder()
        .label(format!("{song_title} · {slug}"))
        .xalign(0.0)
        .build();
    kit::add_class(&sub_lbl, kit::UiClass::TextMuted);
    kit::add_class(&sub_lbl, kit::UiClass::TextMicro);
    sub_lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::End);
    hdr_row.append(&sub_lbl);
    root.append(&hdr_row);

    // Format segmented group
    let format_state = Rc::new(Cell::new(BundleFormat::M4a));
    root.append(&kit::section_header("FORMAT"));
    let fmt_for_cb = format_state.clone();
    let fmt_seg = kit::segmented_group(
        &stem_dialog::bundle_format_items(),
        BundleFormat::M4a,
        &ctx,
        move |fmt| {
            fmt_for_cb.set(fmt);
        },
    );
    fmt_seg.widget.set_halign(Align::Fill);
    fmt_seg.widget.set_homogeneous(true);
    root.append(&fmt_seg.widget);

    // Instruments
    root.append(&kit::section_header("INSTRUMENTS"));
    let full_note = Label::builder()
        .label("Full Audio Mix is always included.")
        .xalign(0.0)
        .wrap(true)
        .build();
    kit::add_class(&full_note, kit::UiClass::TextMicro);
    kit::add_class(&full_note, kit::UiClass::TextMuted);
    root.append(&full_note);

    let inst_switches: Rc<Vec<(&'static str, kit::SwitchRow)>> = Rc::new(
        avail_insts
            .iter()
            .map(|&inst| {
                let sw = kit::switch_row(format_instrument_label(inst), true, None, &ctx, |_| {});
                root.append(&sw.row);
                (inst, sw)
            })
            .collect(),
    );
    if inst_switches.is_empty() {
        let none_lbl = Label::builder()
            .label("No separate instrument Audio Mixes found on disk.")
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&none_lbl, kit::UiClass::TextMuted);
        root.append(&none_lbl);
    }

    // Include Tabs
    let tabs_switch = if has_tabs {
        let sw = kit::switch_row(
            "Include Tabs",
            true,
            Some(kit::HelpSpec {
                title: "Include Tabs",
                shortcut: None,
                body: None,
            }),
            &ctx,
            |_| {},
        );
        root.append(&sw.row);
        Some(sw)
    } else {
        None
    };

    // Destination
    root.append(&kit::section_header("DESTINATION"));
    let dest_path = Rc::new(RefCell::new(default_dest.clone()));
    let dest_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let dest_lbl = Label::builder()
        .label(default_dest.display().to_string())
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&dest_lbl, kit::UiClass::TextMono);
    kit::add_class(&dest_lbl, kit::UiClass::TextMuted);
    dest_lbl.set_ellipsize(pangocairo::pango::EllipsizeMode::Middle);
    dest_row.append(&dest_lbl);

    let choose_btn = kit::action_btn(
        "Choose…",
        Some(icons::UiIcon::Folder),
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    choose_btn.set_focusable(false);
    choose_btn.set_focus_on_click(false);
    dest_row.append(&choose_btn);
    root.append(&dest_row);

    // Inline progress & status banner
    let progress_bar = ProgressBar::new();
    progress_bar.set_fraction(0.0);
    progress_bar.set_visible(false);
    root.append(&progress_bar);

    let status_lbl = Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    kit::add_class(&status_lbl, kit::UiClass::Banner);
    root.append(&status_lbl);

    // Footer actions
    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&spacer);

    let cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Ghost, None, &ctx);
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    footer.append(&cancel_btn);

    let export_btn = kit::action_btn(
        "Export Bundle",
        Some(icons::UiIcon::ExtLink),
        kit::ButtonVariant::Primary,
        None,
        &ctx,
    );
    export_btn.set_focusable(false);
    export_btn.set_focus_on_click(false);
    footer.append(&export_btn);
    root.append(&footer);

    // Choose destination via native GTK Save FileDialog
    {
        let dest_c = dest_path.clone();
        let lbl_c = dest_lbl.clone();
        let win_c = parent_win.clone();
        choose_btn.connect_clicked(move |_| {
            let cur = dest_c.borrow().clone();
            let dialog = FileDialog::builder().title("Save Song Bundle").build();
            if let Some(parent) = cur.parent() {
                dialog.set_initial_folder(Some(&gio::File::for_path(parent)));
            }
            if let Some(name) = cur.file_name().and_then(|n| n.to_str()) {
                dialog.set_initial_name(Some(name));
            }
            let filters = zip_file_filter_store();
            dialog.set_filters(Some(&filters));

            let dest_cb = dest_c.clone();
            let lbl_cb = lbl_c.clone();
            dialog.save(Some(&win_c), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    lbl_cb.set_label(&path.display().to_string());
                    *dest_cb.borrow_mut() = path;
                }
            });
        });
    }

    let action_gen = Rc::new(Cell::new(0u64));
    {
        let gen_d = action_gen.clone();
        root.connect_destroy(move |_| {
            next_action_token(&gen_d);
        });
    }
    let set_controls_sensitive: Rc<dyn Fn(bool)> = {
        let export_c = export_btn.clone();
        let choose_c = choose_btn.clone();
        let fmt_c = fmt_seg.widget.clone();
        let sw_c = inst_switches.clone();
        let tabs_c = tabs_switch.clone();
        Rc::new(move |sensitive: bool| {
            export_c.set_sensitive(sensitive);
            choose_c.set_sensitive(sensitive);
            fmt_c.set_sensitive(sensitive);
            for (_, sw) in sw_c.iter() {
                sw.row.set_sensitive(sensitive);
            }
            if let Some(ref ts) = tabs_c {
                ts.row.set_sensitive(sensitive);
            }
        })
    };

    // Cancel
    {
        let app_c = app.clone();
        let gen_c = action_gen.clone();
        cancel_btn.connect_clicked(move |_| {
            next_action_token(&gen_c);
            pop_songs_sheet_view(&app_c);
        });
    }

    // Export on background thread
    {
        let slug_s = slug.to_string();
        let fmt_c = format_state.clone();
        let sw_c = inst_switches.clone();
        let tabs_c = tabs_switch.clone();
        let dest_c = dest_path.clone();
        let set_sensitive_c = set_controls_sensitive.clone();
        let gen_c = action_gen.clone();
        let prog_c = progress_bar.clone();
        let status_c = status_lbl.clone();
        let cancel_c = cancel_btn.clone();
        export_btn.connect_clicked(move |_| {
            let token = next_action_token(&gen_c);
            let fmt = fmt_c.get();
            let selected_insts: Vec<String> = sw_c
                .iter()
                .filter_map(|(inst, sw)| {
                    if sw.is_active() {
                        Some((*inst).to_string())
                    } else {
                        None
                    }
                })
                .collect();
            let include_tabs = tabs_c.as_ref().is_some_and(|sw| sw.is_active());
            let out_path = dest_c.borrow().clone();

            let opts = ExportOptions {
                slug: slug_s.clone(),
                format: fmt,
                bitrate: fmt.default_bitrate(),
                instruments: Some(selected_insts),
                include_tabs,
                zip: true,
                out: Some(out_path),
            };

            set_sensitive_c(false);
            prog_c.set_fraction(0.0);
            prog_c.set_visible(true);
            status_c.set_label("Exporting Song Bundle…");
            kit::set_tone(&status_c, kit::Tone::Neutral);
            status_c.set_visible(true);

            let set_sensitive_done = set_sensitive_c.clone();
            let gen_tick = gen_c.clone();
            let prog_done = prog_c.clone();
            let status_done = status_c.clone();
            let cancel_done = cancel_c.clone();
            let prog_tick = prog_c.clone();
            let status_tick = status_c.clone();

            let songs_dir = crate::util::songs_dir_path();
            let songs_file = crate::util::songs_file_path();
            let exports_dir = crate::util::exports_dir_path();

            enum ExportMsg {
                Progress(f64, String),
                Done(Result<crate::song_bundle::ExportResult, String>),
            }
            let (tx, rx) = std::sync::mpsc::channel::<ExportMsg>();

            std::thread::spawn(move || {
                let catalog = song_catalog::SongCatalog::new(songs_file, songs_dir.clone());
                let transcoder = crate::ffmpeg_decoder::FfmpegBundleTranscoder;
                let progress_cb = |done: usize, total: usize, stage: &str| {
                    let frac = if total > 0 {
                        done as f64 / total as f64
                    } else {
                        0.0
                    };
                    let _ = tx.send(ExportMsg::Progress(frac.clamp(0.0, 1.0), stage.to_string()));
                };
                let res = crate::song_bundle::export_bundle(
                    &opts,
                    &songs_dir,
                    &catalog,
                    &exports_dir,
                    &transcoder,
                    Some(&progress_cb),
                );
                let _ = tx.send(ExportMsg::Done(res));
            });

            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                if token != gen_tick.get() {
                    return glib::ControlFlow::Break;
                }
                loop {
                    match rx.try_recv() {
                        Ok(ExportMsg::Progress(frac, stage)) => {
                            prog_tick.set_fraction(frac);
                            status_tick.set_label(&stage);
                        }
                        Ok(ExportMsg::Done(res)) => {
                            set_sensitive_done(true);
                            match res {
                                Ok(result) => {
                                    prog_done.set_fraction(1.0);
                                    status_done.set_label(&format!(
                                        "Exported Song Bundle to {}",
                                        result.output_path.display()
                                    ));
                                    kit::set_tone(&status_done, kit::Tone::Ok);
                                    kit::set_button_label(&cancel_done, "Done");
                                }
                                Err(err) => {
                                    prog_done.set_visible(false);
                                    status_done.set_label(&format!("Export failed: {err}"));
                                    kit::set_tone(&status_done, kit::Tone::Danger);
                                }
                            }
                            return glib::ControlFlow::Break;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            return glib::ControlFlow::Continue;
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            set_sensitive_done(true);
                            prog_done.set_visible(false);
                            status_done.set_label("Export worker terminated unexpectedly.");
                            kit::set_tone(&status_done, kit::Tone::Danger);
                            return glib::ControlFlow::Break;
                        }
                    }
                }
            });
        });
    }

    sheet.set_footer_visible(false);
    sheet.push_view("Catalog", &root);
    sync_songs_sheet_bounds(&app.borrow());
}

pub(in crate::ui) fn open_import_bundle_view(app: &Rc<RefCell<App>>) {
    let (sheet_opt, parent_win, ctx) = {
        let a = app.borrow();
        (
            shell::try_ui_shell().map(|s| s.songs.sheet.clone()),
            shell::try_ui_shell()
                .expect("UiShell installed")
                .win
                .clone(),
            a.kit_ctx(),
        )
    };
    let Some(sheet) = sheet_opt else {
        return;
    };

    let root = gtk4::Box::new(Orientation::Vertical, 8);
    root.set_margin_top(2);
    root.set_margin_bottom(2);

    let title_lbl = Label::builder()
        .label("Import Song Bundle")
        .xalign(0.0)
        .build();
    kit::add_class(&title_lbl, kit::UiClass::TextTitle);
    root.append(&title_lbl);

    let desc_lbl = Label::builder()
        .label("Select a .zip archive or Song Bundle folder to inspect and import into your local Song Catalog.")
        .xalign(0.0)
        .wrap(true)
        .build();
    kit::add_class(&desc_lbl, kit::UiClass::TextMuted);
    root.append(&desc_lbl);

    // Source chooser row
    let pick_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let pick_zip_btn = kit::action_btn(
        "Choose .zip…",
        Some(icons::UiIcon::Folder),
        kit::ButtonVariant::Primary,
        None,
        &ctx,
    );
    pick_zip_btn.set_hexpand(true);
    pick_zip_btn.set_focusable(false);
    pick_zip_btn.set_focus_on_click(false);
    pick_row.append(&pick_zip_btn);

    let pick_dir_btn = kit::action_btn(
        "Choose Folder…",
        Some(icons::UiIcon::Folder),
        kit::ButtonVariant::Action,
        None,
        &ctx,
    );
    pick_dir_btn.set_hexpand(true);
    pick_dir_btn.set_focusable(false);
    pick_dir_btn.set_focus_on_click(false);
    pick_row.append(&pick_dir_btn);
    root.append(&pick_row);

    // Preview card (hidden until a bundle is inspected)
    let preview_card = gtk4::Box::new(Orientation::Vertical, 4);
    kit::add_class(&preview_card, kit::UiClass::Card);
    preview_card.set_visible(false);
    let preview_title = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&preview_title, kit::UiClass::TextBody);
    let preview_meta = Label::builder().xalign(0.0).wrap(true).build();
    kit::add_class(&preview_meta, kit::UiClass::TextMono);
    kit::add_class(&preview_meta, kit::UiClass::TextMuted);
    preview_card.append(&preview_title);
    preview_card.append(&preview_meta);
    root.append(&preview_card);

    // Progress & status banner
    let progress_bar = ProgressBar::new();
    progress_bar.set_fraction(0.0);
    progress_bar.set_visible(false);
    root.append(&progress_bar);

    let status_lbl = Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    kit::add_class(&status_lbl, kit::UiClass::Banner);
    root.append(&status_lbl);

    // Footer actions
    let footer = gtk4::Box::new(Orientation::Horizontal, 6);
    let load_btn = kit::action_btn("Load Song", None, kit::ButtonVariant::Primary, None, &ctx);
    load_btn.set_focusable(false);
    load_btn.set_focus_on_click(false);
    load_btn.set_visible(false);
    footer.append(&load_btn);

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    footer.append(&spacer);

    let cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Ghost, None, &ctx);
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    footer.append(&cancel_btn);

    let overwrite_btn = kit::action_btn("Overwrite", None, kit::ButtonVariant::Danger, None, &ctx);
    overwrite_btn.set_focusable(false);
    overwrite_btn.set_focus_on_click(false);
    overwrite_btn.set_visible(false);
    footer.append(&overwrite_btn);
    root.append(&footer);

    let selected_source: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));
    let imported_slug: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let action_gen = Rc::new(Cell::new(0u64));
    {
        let gen_d = action_gen.clone();
        root.connect_destroy(move |_| {
            next_action_token(&gen_d);
        });
    }

    let run_import: Rc<dyn Fn(PathBuf, bool)> = {
        let app_i = app.clone();
        let gen_i = action_gen.clone();
        let pick_zip_i = pick_zip_btn.clone();
        let pick_dir_i = pick_dir_btn.clone();
        let overwrite_i = overwrite_btn.clone();
        let load_i = load_btn.clone();
        let cancel_i = cancel_btn.clone();
        let status_i = status_lbl.clone();
        let prog_i = progress_bar.clone();
        let slug_i = imported_slug.clone();
        Rc::new(move |source_path: PathBuf, force: bool| {
            let token = next_action_token(&gen_i);
            pick_zip_i.set_sensitive(false);
            pick_dir_i.set_sensitive(false);
            overwrite_i.set_sensitive(false);
            load_i.set_visible(false);
            prog_i.set_fraction(0.2);
            prog_i.set_visible(true);
            status_i.set_label("Importing Song Bundle…");
            kit::set_tone(&status_i, kit::Tone::Neutral);
            status_i.set_visible(true);

            let app_d = app_i.clone();
            let gen_tick = gen_i.clone();
            let pick_zip_d = pick_zip_i.clone();
            let pick_dir_d = pick_dir_i.clone();
            let overwrite_d = overwrite_i.clone();
            let load_d = load_i.clone();
            let cancel_d = cancel_i.clone();
            let status_d = status_i.clone();
            let prog_d = prog_i.clone();
            let slug_d = slug_i.clone();

            let songs_dir = crate::util::songs_dir_path();
            let songs_file = crate::util::songs_file_path();

            let (tx, rx) =
                std::sync::mpsc::channel::<Result<crate::song_bundle::ImportResult, String>>();
            std::thread::spawn(move || {
                let mut catalog = song_catalog::SongCatalog::new(songs_file, songs_dir.clone());
                let res = crate::song_bundle::import_bundle(
                    &source_path,
                    &songs_dir,
                    &mut catalog,
                    force,
                );
                let _ = tx.send(res);
            });

            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                if token != gen_tick.get() {
                    return glib::ControlFlow::Break;
                }
                let res = match rx.try_recv() {
                    Ok(res) => res,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        return glib::ControlFlow::Continue;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Err("Import worker terminated unexpectedly.".to_string())
                    }
                };
                pick_zip_d.set_sensitive(true);
                pick_dir_d.set_sensitive(true);
                overwrite_d.set_sensitive(true);
                match res {
                    Ok(result) => {
                        prog_d.set_fraction(1.0);
                        overwrite_d.set_visible(false);
                        *slug_d.borrow_mut() = Some(result.slug.clone());
                        status_d.set_label(&format!(
                            "Imported '{}' ({}) — {} Audio Mix{}.",
                            result.title,
                            result.slug,
                            result.imported_mixes.len(),
                            if result.imported_mixes.len() == 1 {
                                ""
                            } else {
                                "es"
                            }
                        ));
                        kit::set_tone(&status_d, kit::Tone::Ok);
                        load_d.set_visible(true);
                        kit::set_button_label(&cancel_d, "Done");
                        rebuild_songs_rows(&app_d);
                    }
                    Err(err) => {
                        prog_d.set_visible(false);
                        status_d.set_label(&format!("Import failed: {err}"));
                        kit::set_tone(&status_d, kit::Tone::Danger);
                    }
                }
                glib::ControlFlow::Break
            });
        })
    };

    let inspect_selected: Rc<dyn Fn(PathBuf)> = {
        let sel_c = selected_source.clone();
        let gen_c = action_gen.clone();
        let preview_card_c = preview_card.clone();
        let preview_title_c = preview_title.clone();
        let preview_meta_c = preview_meta.clone();
        let status_c = status_lbl.clone();
        let prog_c = progress_bar.clone();
        let overwrite_c = overwrite_btn.clone();
        let load_c = load_btn.clone();
        let cancel_c = cancel_btn.clone();
        let pick_zip_c = pick_zip_btn.clone();
        let pick_dir_c = pick_dir_btn.clone();
        let run_import_c = run_import.clone();

        Rc::new(move |source_path: PathBuf| {
            let token = next_action_token(&gen_c);
            *sel_c.borrow_mut() = Some(source_path.clone());
            kit::set_button_label(&cancel_c, "Cancel");
            pick_zip_c.set_sensitive(false);
            pick_dir_c.set_sensitive(false);
            overwrite_c.set_visible(false);
            load_c.set_visible(false);
            preview_card_c.set_visible(false);
            prog_c.set_visible(false);
            status_c.set_label("Inspecting Song Bundle…");
            kit::set_tone(&status_c, kit::Tone::Neutral);
            status_c.set_visible(true);

            let gen_tick = gen_c.clone();
            let preview_card_d = preview_card_c.clone();
            let preview_title_d = preview_title_c.clone();
            let preview_meta_d = preview_meta_c.clone();
            let status_d = status_c.clone();
            let overwrite_d = overwrite_c.clone();
            let pick_zip_d = pick_zip_c.clone();
            let pick_dir_d = pick_dir_c.clone();
            let run_import_d = run_import_c.clone();
            let src_for_import = source_path.clone();

            let songs_dir = crate::util::songs_dir_path();
            let songs_file = crate::util::songs_file_path();

            let (tx, rx) =
                std::sync::mpsc::channel::<Result<crate::song_bundle::ImportPreview, String>>();
            std::thread::spawn(move || {
                let catalog = song_catalog::SongCatalog::new(songs_file, songs_dir.clone());
                let res = crate::song_bundle::inspect_bundle_with_catalog(
                    &source_path,
                    &songs_dir,
                    &catalog,
                );
                let _ = tx.send(res);
            });

            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                if token != gen_tick.get() {
                    return glib::ControlFlow::Break;
                }
                let res = match rx.try_recv() {
                    Ok(res) => res,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        return glib::ControlFlow::Continue;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Err("Inspection worker terminated unexpectedly.".to_string())
                    }
                };
                pick_zip_d.set_sensitive(true);
                pick_dir_d.set_sensitive(true);
                match res {
                    Ok(preview) => {
                        preview_title_d.set_label(&format!("{} ({})", preview.title, preview.slug));
                        preview_meta_d.set_label(&format_import_preview_summary(&preview));
                        preview_card_d.set_visible(true);
                        if preview.existing_song {
                            let (tone, msg) = import_conflict_banner(&preview);
                            status_d.set_label(&msg);
                            kit::set_tone(&status_d, tone);
                            status_d.set_visible(true);
                            overwrite_d.set_visible(true);
                        } else {
                            overwrite_d.set_visible(false);
                            run_import_d(src_for_import.clone(), false);
                        }
                    }
                    Err(err) => {
                        status_d.set_label(&format!("Invalid Song Bundle: {err}"));
                        kit::set_tone(&status_d, kit::Tone::Danger);
                        status_d.set_visible(true);
                    }
                }
                glib::ControlFlow::Break
            });
        })
    };

    // Choose .zip
    {
        let win_c = parent_win.clone();
        let insp_c = inspect_selected.clone();
        pick_zip_btn.connect_clicked(move |_| {
            let dialog = FileDialog::builder()
                .title("Choose Song Bundle (.zip)")
                .build();
            let filters = zip_file_filter_store();
            dialog.set_filters(Some(&filters));
            let insp_cb = insp_c.clone();
            dialog.open(Some(&win_c), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    insp_cb(path);
                }
            });
        });
    }

    // Choose Folder
    {
        let win_c = parent_win.clone();
        let insp_c = inspect_selected.clone();
        pick_dir_btn.connect_clicked(move |_| {
            let dialog = FileDialog::builder()
                .title("Choose Song Bundle Folder")
                .build();
            let insp_cb = insp_c.clone();
            dialog.select_folder(Some(&win_c), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(path) = file.path()
                {
                    insp_cb(path);
                }
            });
        });
    }

    // Overwrite confirmation button
    {
        let sel_c = selected_source.clone();
        let run_c = run_import.clone();
        overwrite_btn.connect_clicked(move |_| {
            if let Some(src) = sel_c.borrow().clone() {
                run_c(src, true);
            }
        });
    }

    // Load newly imported song
    {
        let app_c = app.clone();
        let slug_c = imported_slug.clone();
        let gen_c = action_gen.clone();
        load_btn.connect_clicked(move |_| {
            next_action_token(&gen_c);
            if let Some(slug) = slug_c.borrow().clone() {
                set_songs_open(&app_c, false);
                load_song_by_slug_into_app(&app_c, &slug);
            }
        });
    }

    // Cancel / Done
    {
        let app_c = app.clone();
        let gen_c = action_gen.clone();
        cancel_btn.connect_clicked(move |_| {
            next_action_token(&gen_c);
            pop_songs_sheet_view(&app_c);
        });
    }

    sheet.set_footer_visible(false);
    sheet.push_view("Catalog", &root);
    sync_songs_sheet_bounds(&app.borrow());
}
