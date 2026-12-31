use super::*;
use crate::icons::UiIcon;
use crate::retune::{
    CustomTuning, InstrumentTab, MAX_OPEN_MIDI, MIN_OPEN_MIDI, PartRetuneCfg, clamp_open_midi,
    format_note_with_octave, format_tuning_low_to_high, match_tuning_name, presets_for_instrument,
};
use crate::tab_view::TabRetuneVisualState;
use crate::tabs_converter::SystemTabConverter;
use crate::tabs_sourcing::{
    self, ExternalTabConverter, ScanStatus, StagedConvertedTab, TabCandidate, TabDiscoveryRequest,
    TabFormatKind, TabImportError, TabScanBounds, TabSearchTier,
};
use crate::ui::kit::{self, ButtonVariant, HelpSpec, Tone, UiClass, UiState};
use gtk4::pango::EllipsizeMode;
use std::path::Path;
use std::time::SystemTime;

pub(super) struct TabConvertDone {
    generation: u64,
    song_slug: String,
    result: Result<StagedConvertedTab, TabImportError>,
}

#[derive(Clone)]
pub(super) struct TabSourcingPane {
    links_primary: gtk4::Box,
    links_secondary: gtk4::Box,
    downloads_section: gtk4::Box,
    downloads_list: gtk4::Box,
    downloads_notice: Label,
    archive_section: gtk4::Box,
    archive_entry: Entry,
    archive_notice: Label,
    archive_list: gtk4::Box,
    max_downloads: usize,
    max_archive: usize,
    compact: bool,
}

#[derive(Clone, Default)]
pub(super) struct TabSourcingWidgets {
    empty_pane: Option<TabSourcingPane>,
    settings_pane: Option<TabSourcingPane>,
}

fn make_kit_ctx(a: &App) -> kit::UiKitContext {
    let ctx = kit::UiKitContext::new(a.theme_registry.clone());
    ctx.set_help_hook(a.help_ctrl.as_hook());
    ctx
}

const TAB_SETTINGS_CHROME_H: i32 = 210;
const TAB_SETTINGS_MIN_SCROLL_H: i32 = 110;
const TAB_SETTINGS_MAX_SCROLL_H: i32 = 420;
const TAB_SETTINGS_DEFAULT_SCROLL_H: i32 = 360;

fn clamp_tab_settings_scroll(a: &App) {
    let Some(sbox) = a.shell.as_ref().map(|_s| &_s.tabs.settings_box) else {
        return;
    };
    if let Some(sw) = sbox.first_child().and_downcast::<ScrolledWindow>() {
        let win_h = a.win.height();
        let max_h = if win_h > 0 {
            (win_h - TAB_SETTINGS_CHROME_H)
                .clamp(TAB_SETTINGS_MIN_SCROLL_H, TAB_SETTINGS_MAX_SCROLL_H)
        } else {
            TAB_SETTINGS_DEFAULT_SCROLL_H
        };
        sw.set_max_content_height(max_h);
    }
}

pub(super) fn execute_tabs_plan(a: &mut App, plan: TabsUpdatePlan) {
    if plan.refresh_status {
        let msg = a.tabs_session.status_message().unwrap_or("").to_string();
        set_tab_status(a, &msg);
    }
    if plan.refresh_play_canvas_data {
        let unroll = a
            .setup_session
            .song()
            .map(|s| a.catalog.song_tabs_cfg(&s.slug).unroll_repeats)
            .unwrap_or(false);
        if let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas) {
            let part = a.tabs_session.active_part_rc();
            let slots = a.tabs_session.timed_slots().to_vec();
            let retune_state = match a.tabs_session.active_retune_cfg() {
                Some(cfg) => TabRetuneVisualState {
                    active: true,
                    target_tuning_midi: cfg.tuning_midi.clone(),
                    fold_octaves: cfg.fold_octaves,
                    effective_transpose_override: None,
                },
                None => TabRetuneVisualState::default(),
            };
            tc.set_transpose(a.pb().transpose);
            tc.set_retune_state(retune_state);
            tc.set_data_rc(part, slots, unroll);
            tc.set_state(a.pb().position_s);
        }
    } else if plan.refresh_play_canvas_pos
        && let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas)
    {
        tc.set_state(a.pb().position_s);
    }
    if plan.sync_loop_bounds_to_playback && a.pb().selected_loop_id.is_some() {
        let loops = resolved_loop_specs(a);
        let outcome = dispatch_playback_borrowed(
            a,
            PlaybackIntent::SyncLoops {
                loops,
                seek_to_start: false,
            },
        );
        let _ = apply_dirty_ui_borrowed(a, &outcome);
    } else if plan.refresh_tab_loop_widgets {
        refresh_tab_loop_widgets(a);
    }
    if plan.refresh_metronome_beats {
        refresh_play_metronome_beats(a);
    }
    if plan.refresh_record_canvas && a.rec_open() {
        refresh_rec_tabs_borrowed(a);
    }
}

pub(super) fn recompute_tab_slots(a: &mut App) {
    recompute_tab_slots_inner(a, true);
}

pub(super) fn recompute_tab_slots_inner(a: &mut App, sync_loop_player: bool) {
    let Some(song) = a.setup_session.song().cloned() else {
        let plan = a.tabs_session.clear(None, None);
        execute_tabs_plan(a, plan);
        return;
    };
    let tcfg = a.catalog.song_tabs_cfg(&song.slug);
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        song.duration
    };
    let plan = a
        .tabs_session
        .recompute_timings(&tcfg, dur, sync_loop_player);
    execute_tabs_plan(a, plan);
}

pub(super) fn set_tab_status(a: &App, msg: &str) {
    set_tab_status_with_tone(a, msg, Tone::Danger);
}

fn set_tab_status_with_tone(a: &App, msg: &str, tone: Tone) {
    if let Some(lbl) = a.shell.as_ref().map(|s| &s.tabs.status_lbl) {
        kit::set_tone(lbl, tone);
        lbl.set_text(msg);
        lbl.set_visible(!msg.is_empty());
    }
}

pub(super) fn open_external_url(app: &Rc<RefCell<App>>, raw_url: &str) {
    let Some(valid) = tabs_sourcing::validate_http_url(raw_url) else {
        set_tab_status(&app.borrow(), "Invalid link URL.");
        return;
    };
    let win = app.borrow().win.clone();
    let app_c = app.clone();
    let launcher = gtk4::UriLauncher::new(&valid);
    launcher.launch(Some(&win), gio::Cancellable::NONE, move |res| {
        if let Err(e) = res {
            eprintln!("failed to open external URL '{valid}': {e}");
            set_tab_status(&app_c.borrow(), &format!("Could not open browser: {e}"));
        }
    });
}

fn apply_native_tab_import(a: &mut App, slug: &str, path: &Path) -> Result<(), String> {
    match a.catalog.import_song_tab_file(slug, path) {
        Ok(updated) => {
            if let Some(sm) = a.setup_session.song_mut()
                && sm.slug == slug
            {
                sm.tabs = updated;
            }
            set_tab_status(a, "");
            load_song_tabs_state(a, true);
            Ok(())
        }
        Err(e) => {
            eprintln!("failed to import Guitar Pro file for '{slug}': {e}");
            Err(format!("Could not import Tabs: {e}"))
        }
    }
}

pub(super) fn handle_tab_convert_results(app: &Rc<RefCell<App>>, items: Vec<TabConvertDone>) {
    if items.is_empty() {
        return;
    }
    let mut need_refresh = false;
    for done in items {
        let outcome = {
            let mut a = app.borrow_mut();
            if done.generation != a.tab_convert_gen {
                continue;
            }
            let cur_slug = a.setup_session.song().map(|s| s.slug.clone());
            if cur_slug.as_deref() != Some(done.song_slug.as_str()) {
                continue;
            }
            match done.result {
                Ok(staged) => {
                    let res = apply_native_tab_import(&mut a, &done.song_slug, staged.path());
                    drop(staged);
                    match res {
                        Ok(()) => {
                            need_refresh = true;
                            None
                        }
                        Err(msg) => Some((msg, Tone::Danger)),
                    }
                }
                Err(err) => {
                    let tone = if matches!(err, TabImportError::ConverterNotInstalled { .. }) {
                        Tone::Warn
                    } else {
                        Tone::Danger
                    };
                    Some((err.to_string(), tone))
                }
            }
        };
        if let Some((msg, tone)) = outcome {
            set_tab_status_with_tone(&app.borrow(), &msg, tone);
        }
    }
    if need_refresh {
        refresh_tabs_widgets(app);
        refresh_tabs_sourcing_ui(app);
        update_window_geometry(app);
    }
}

pub(super) fn import_tab_path_for_active_song(app: &Rc<RefCell<App>>, path: PathBuf) {
    let kind = tabs_sourcing::classify_tab_extension(&path);
    match kind {
        Some(TabFormatKind::NativeGp) => {
            let err_opt = {
                let mut a = app.borrow_mut();
                a.tab_convert_gen = a.tab_convert_gen.wrapping_add(1);
                if let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) {
                    apply_native_tab_import(&mut a, &slug, &path).err()
                } else {
                    None
                }
            };
            if let Some(msg) = err_opt {
                set_tab_status(&app.borrow(), &msg);
            } else {
                refresh_tabs_widgets(app);
                refresh_tabs_sourcing_ui(app);
                update_window_geometry(app);
            }
        }
        Some(TabFormatKind::Convertible) => {
            let converter = SystemTabConverter::new();
            let ext = tabs_sourcing::normalized_extension(&path);
            if !converter.is_available() {
                let err = TabImportError::ConverterNotInstalled {
                    extension: ext,
                    converter_hint: converter.converter_name().to_string(),
                };
                set_tab_status_with_tone(&app.borrow(), &err.to_string(), Tone::Warn);
                return;
            }
            let (generation, song_slug, emit) = {
                let mut a = app.borrow_mut();
                let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
                    return;
                };
                a.tab_convert_gen = a.tab_convert_gen.wrapping_add(1);
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
                set_tab_status_with_tone(&a, &format!("Converting {fname}…"), Tone::Neutral);
                (a.tab_convert_gen, slug, a.tab_convert_emit.clone())
            };
            std::thread::spawn(move || {
                let result = tabs_sourcing::prepare_converted_tab_file(&path, &converter);
                if let Some(emit) = emit {
                    emit(TabConvertDone {
                        generation,
                        song_slug,
                        result,
                    });
                }
            });
        }
        None => {
            let err =
                TabImportError::UnsupportedExtension(tabs_sourcing::normalized_extension(&path));
            set_tab_status(&app.borrow(), &err.to_string());
        }
    }
}

fn build_tab_sourcing_pane(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
    compact: bool,
) -> (gtk4::Box, TabSourcingPane) {
    let root = gtk4::Box::new(Orientation::Vertical, 6);

    let find_hdr = gtk4::Box::new(Orientation::Horizontal, 4);
    let find_lbl = kit::section_header(if compact {
        "FIND / REPLACE TABS"
    } else {
        "FIND TABS"
    });
    find_lbl.set_hexpand(true);
    find_hdr.append(&find_lbl);
    let refresh_btn = kit::icon_btn(
        UiIcon::Reset,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Refresh Tab Sources",
            shortcut: None,
            body: Some("Rescan Downloads and local archive for Guitar Pro files."),
        },
        ctx,
    )
    .button;
    refresh_btn.set_focusable(false);
    refresh_btn.set_focus_on_click(false);
    let app_rf = app.clone();
    refresh_btn.connect_clicked(move |_| refresh_tabs_sourcing_ui(&app_rf));
    find_hdr.append(&refresh_btn);
    root.append(&find_hdr);

    let links_primary = gtk4::Box::new(Orientation::Horizontal, 4);
    let links_secondary = gtk4::Box::new(Orientation::Horizontal, 4);
    root.append(&links_primary);
    root.append(&links_secondary);

    let downloads_section = gtk4::Box::new(Orientation::Vertical, 4);
    downloads_section.append(&kit::section_header("RECENT DOWNLOADS"));
    let downloads_notice = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&downloads_notice, UiClass::TextMuted);
    downloads_notice.set_visible(false);
    downloads_section.append(&downloads_notice);
    let dl_scroll = ScrolledWindow::new();
    dl_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    dl_scroll.set_overlay_scrolling(true);
    dl_scroll.set_kinetic_scrolling(false);
    dl_scroll.set_propagate_natural_height(true);
    dl_scroll.set_max_content_height(if compact { 104 } else { 112 });
    dl_scroll.set_focusable(false);
    let downloads_list = gtk4::Box::new(Orientation::Vertical, 4);
    dl_scroll.set_child(Some(&downloads_list));
    downloads_section.append(&dl_scroll);
    downloads_section.set_visible(false);
    root.append(&downloads_section);

    let archive_section = gtk4::Box::new(Orientation::Vertical, 4);
    archive_section.append(&kit::section_header("LOCAL ARCHIVE"));
    let archive_entry = Entry::new();
    kit::add_class(&archive_entry, UiClass::Input);
    archive_entry.set_placeholder_text(Some("Filter local archive…"));
    {
        let app_ae = app.clone();
        archive_entry.connect_changed(move |e| {
            let txt = e.text().to_string();
            let skip = {
                let mut a = app_ae.borrow_mut();
                if a.tab_archive_syncing || a.tab_archive_filter == txt {
                    true
                } else {
                    a.tab_archive_filter = txt;
                    false
                }
            };
            if !skip {
                refresh_tabs_sourcing_ui(&app_ae);
            }
        });
    }
    archive_section.append(&archive_entry);
    let archive_notice = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&archive_notice, UiClass::TextMuted);
    archive_notice.set_visible(false);
    archive_section.append(&archive_notice);
    let ar_scroll = ScrolledWindow::new();
    ar_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    ar_scroll.set_overlay_scrolling(true);
    ar_scroll.set_kinetic_scrolling(false);
    ar_scroll.set_propagate_natural_height(true);
    ar_scroll.set_max_content_height(if compact { 108 } else { 116 });
    ar_scroll.set_focusable(false);
    let archive_list = gtk4::Box::new(Orientation::Vertical, 4);
    ar_scroll.set_child(Some(&archive_list));
    archive_section.append(&ar_scroll);
    archive_section.set_visible(false);
    root.append(&archive_section);

    let pane = TabSourcingPane {
        links_primary,
        links_secondary,
        downloads_section,
        downloads_list,
        downloads_notice,
        archive_section,
        archive_entry,
        archive_notice,
        archive_list,
        max_downloads: if compact { 4 } else { 6 },
        max_archive: if compact { 5 } else { 8 },
        compact,
    };
    (root, pane)
}

fn build_candidate_row(
    app: &Rc<RefCell<App>>,
    cand: &TabCandidate,
    now: SystemTime,
    ctx: &kit::UiKitContext,
    show_relative_dir: bool,
) -> Button {
    let btn = Button::new();
    kit::add_class(&btn, UiClass::BtnCardRow);
    btn.set_hexpand(true);
    btn.set_focusable(false);
    btn.set_focus_on_click(false);

    let row = gtk4::Box::new(Orientation::Horizontal, 6);
    let text_col = gtk4::Box::new(Orientation::Vertical, 1);
    text_col.set_hexpand(true);

    let name_lbl = Label::builder()
        .label(&cand.file_name)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(EllipsizeMode::End)
        .build();
    kit::add_class(&name_lbl, UiClass::TextBody);
    text_col.append(&name_lbl);

    if show_relative_dir && !cand.relative_dir.is_empty() {
        let dir_lbl = Label::builder()
            .label(&cand.relative_dir)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(EllipsizeMode::Start)
            .build();
        kit::add_class(&dir_lbl, UiClass::TextMuted);
        text_col.append(&dir_lbl);
    }
    row.append(&text_col);

    let ext_tone = if cand.format_kind == TabFormatKind::NativeGp {
        Tone::Neutral
    } else {
        Tone::Warn
    };
    let ext_pill = kit::pill_label(&format!(".{}", cand.extension), ext_tone, None, ctx);
    row.append(&ext_pill);

    if !show_relative_dir {
        let age = tabs_sourcing::format_relative_age(cand.modified, now);
        if !age.is_empty() {
            let age_lbl = Label::builder().label(&age).build();
            kit::add_class(&age_lbl, UiClass::TextMono);
            kit::add_class(&age_lbl, UiClass::TextMuted);
            row.append(&age_lbl);
        }
    }

    btn.set_child(Some(&row));
    let app_c = app.clone();
    let cand_path = cand.path.clone();
    btn.connect_clicked(move |_| import_tab_path_for_active_song(&app_c, cand_path.clone()));
    btn
}

struct TabSourcingSnapshot<'a> {
    links: &'a [tabs_sourcing::TabSearchLink],
    discovery: &'a tabs_sourcing::TabDiscoveryResult,
    archive_configured: bool,
    filter_query: &'a str,
    now: SystemTime,
}

fn populate_sourcing_pane(
    app: &Rc<RefCell<App>>,
    pane: &TabSourcingPane,
    snap: &TabSourcingSnapshot<'_>,
    ctx: &kit::UiKitContext,
) {
    let links = snap.links;
    let discovery = snap.discovery;
    let archive_configured = snap.archive_configured;
    let filter_query = snap.filter_query;
    let now = snap.now;
    clear_box(&pane.links_primary);
    clear_box(&pane.links_secondary);

    let primary_container = if pane.compact {
        let col = gtk4::Box::new(Orientation::Vertical, 4);
        col.set_hexpand(true);
        pane.links_primary.append(&col);
        Some(col)
    } else {
        None
    };

    for link in links {
        let variant = match link.tier {
            TabSearchTier::Primary => ButtonVariant::Action,
            TabSearchTier::Secondary => ButtonVariant::Ghost,
        };
        let help_body = if link.is_direct_reference {
            Some("Open the saved Songsterr link in your browser.")
        } else {
            Some("Search this site in your browser for the active Song.")
        };
        let btn = kit::action_btn(
            link.label,
            Some(UiIcon::ExtLink),
            variant,
            Some(HelpSpec {
                title: link.label,
                shortcut: None,
                body: help_body,
            }),
            ctx,
        );
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let app_c = app.clone();
        let href = link.url.clone();
        btn.connect_clicked(move |_| open_external_url(&app_c, &href));
        if link.tier == TabSearchTier::Primary {
            if let Some(ref col) = primary_container {
                btn.set_hexpand(true);
                col.append(&btn);
            } else {
                pane.links_primary.append(&btn);
            }
        } else {
            pane.links_secondary.append(&btn);
        }
    }

    clear_box(&pane.downloads_list);
    let dl_items: Vec<_> = discovery
        .downloads
        .candidates
        .iter()
        .take(pane.max_downloads)
        .collect();
    for cand in &dl_items {
        pane.downloads_list
            .append(&build_candidate_row(app, cand, now, ctx, false));
    }
    match &discovery.downloads.status {
        ScanStatus::Unreadable(reason) => {
            pane.downloads_notice
                .set_text(&format!("Downloads unavailable: {reason}"));
            pane.downloads_notice.set_visible(true);
            pane.downloads_section.set_visible(true);
        }
        _ => {
            pane.downloads_notice.set_visible(false);
            pane.downloads_section.set_visible(!dl_items.is_empty());
        }
    }

    if pane.archive_entry.text().as_str() != filter_query {
        pane.archive_entry.set_text(filter_query);
    }

    clear_box(&pane.archive_list);
    if archive_configured {
        pane.archive_section.set_visible(true);
        if let Some(ref arch) = discovery.archive {
            match &arch.status {
                ScanStatus::Missing => {
                    pane.archive_notice
                        .set_text("Local archive folder not found.");
                    pane.archive_notice.set_visible(true);
                }
                ScanStatus::Unreadable(reason) => {
                    pane.archive_notice
                        .set_text(&format!("Local archive unreadable: {reason}"));
                    pane.archive_notice.set_visible(true);
                }
                ScanStatus::Truncated => {
                    pane.archive_notice
                        .set_text("Showing top matches (folder scan cap reached).");
                    pane.archive_notice.set_visible(true);
                }
                ScanStatus::Ok => {
                    if arch.candidates.is_empty() {
                        pane.archive_notice.set_text("No matching archive files.");
                        pane.archive_notice.set_visible(true);
                    } else {
                        pane.archive_notice.set_visible(false);
                    }
                }
            }
            for cand in arch.candidates.iter().take(pane.max_archive) {
                pane.archive_list
                    .append(&build_candidate_row(app, cand, now, ctx, true));
            }
        }
    } else {
        pane.archive_section.set_visible(false);
        pane.archive_notice.set_visible(false);
    }
}

pub(super) fn refresh_tabs_sourcing_ui(app: &Rc<RefCell<App>>) {
    let (
        empty_pane,
        settings_pane,
        song_title,
        song_slug,
        songsterr_url,
        archive_dir,
        filter_query,
        kit_ctx,
    ) = {
        let mut a = app.borrow_mut();
        let ctx = make_kit_ctx(&a);
        let (title, slug, url) = if let Some(song) = a.setup_session.song() {
            let tcfg = a.catalog.song_tabs_cfg(&song.slug);
            (song.title.clone(), song.slug.clone(), tcfg.songsterr_url)
        } else {
            (String::new(), String::new(), String::new())
        };
        a.tab_archive_syncing = true;
        (
            a.tab_sourcing_ui.empty_pane.clone(),
            a.tab_sourcing_ui.settings_pane.clone(),
            title,
            slug,
            url,
            a.tab_archive_dir.clone(),
            a.tab_archive_filter.clone(),
            ctx,
        )
    };

    let links = tabs_sourcing::plan_tab_search_links(
        &song_title,
        if songsterr_url.is_empty() {
            None
        } else {
            Some(songsterr_url.as_str())
        },
    );
    let downloads_dir = crate::util::downloads_dir_path();
    let archive_trimmed = archive_dir.trim();
    let archive_opt = if archive_trimmed.is_empty() {
        None
    } else {
        Some(Path::new(archive_trimmed))
    };
    let discovery = tabs_sourcing::discover_tab_candidates(&TabDiscoveryRequest {
        downloads_dir: Some(&downloads_dir),
        archive_dir: archive_opt,
        song_title: &song_title,
        song_slug: &song_slug,
        filter_query: &filter_query,
        bounds: TabScanBounds::default(),
    });
    let now = SystemTime::now();

    let snap = TabSourcingSnapshot {
        links: &links,
        discovery: &discovery,
        archive_configured: archive_opt.is_some(),
        filter_query: &filter_query,
        now,
    };
    if let Some(ref pane) = empty_pane {
        populate_sourcing_pane(app, pane, &snap, &kit_ctx);
    }
    if let Some(ref pane) = settings_pane {
        populate_sourcing_pane(app, pane, &snap, &kit_ctx);
    }

    app.borrow_mut().tab_archive_syncing = false;
}

pub(super) fn select_active_tabs_part(a: &mut App, part_idx: usize) -> bool {
    let Some(song) = a.setup_session.song().cloned() else {
        return false;
    };
    a.retune_tab = None;
    a.retune_save_open = false;
    a.retune_draft_name.clear();
    let slug = song.slug.clone();
    let tk_opt = a.active_tab_part_key();
    match a
        .catalog
        .select_tabs_part(&slug, tk_opt.as_deref(), part_idx)
    {
        Ok(()) => {
            set_tab_status(a, "");
            if tk_opt.is_none()
                && let Some(sm) = a.setup_session.song_mut()
            {
                sm.tabs.default_part = Some(part_idx);
            }
            let tcfg = a.catalog.song_tabs_cfg(&slug);
            let dur = if a.pb().duration_s > 0.0 {
                a.pb().duration_s
            } else {
                song.duration
            };
            let plan = a.tabs_session.select_part(part_idx, &tcfg, dur);
            execute_tabs_plan(a, plan);
            true
        }
        Err(e) => {
            eprintln!("failed to save Tabs Part for '{}': {e}", slug);
            let msg = format!("Failed to save Part: {e}");
            set_tab_status(a, &msg);
            if a.rec_open() {
                set_rec_status(a, msg);
            }
            false
        }
    }
}

pub(super) fn load_song_tabs_state(a: &mut App, force_reload: bool) {
    load_song_tabs_state_inner(a, force_reload, true);
}

pub(super) fn ensure_song_tabs_loaded(a: &mut App) {
    load_song_tabs_state_inner(a, false, false);
}

pub(super) fn clear_song_tabs_state(a: &mut App, key: Option<TabsScoreKey>) {
    let _ = a.tabs_session.clear(key, None);
}

fn apply_part_retuning(app: &Rc<RefCell<App>>, cfg: Option<PartRetuneCfg>) {
    {
        let mut a = app.borrow_mut();
        let part_idx = a.tabs_session.part_idx();
        let Some(orig) = a.tabs_session.original_active_part() else {
            return;
        };
        if !orig.is_fretted || orig.is_percussion {
            return;
        }
        let cfg = cfg.filter(|c| c.fold_octaves || c.tuning_midi != orig.tuning_midi);
        let slug = a.setup_session.song().map(|s| s.slug.clone());
        let plan = a.tabs_session.set_part_retuning(part_idx, cfg.clone());
        execute_tabs_plan(&mut a, plan);
        if let Some(slug) = slug {
            match a.catalog.update_tabs_retuning(&slug, part_idx, cfg) {
                Ok(updated) => {
                    if let Some(sm) = a.setup_session.song_mut() {
                        sm.tabs = updated;
                    }
                    set_tab_status(&a, "");
                }
                Err(e) => {
                    eprintln!("failed to save Re-Tuning for '{}': {e}", slug);
                    set_tab_status(&a, &format!("Failed to save tuning: {e}"));
                }
            }
        }
    }
    refresh_tabs_widgets(app);
    reposition_open_toolbar_dropdowns(&app.borrow());
}

fn save_custom_tuning_from_draft(app: &Rc<RefCell<App>>, name: &str) {
    let saved_ok = {
        let mut a = app.borrow_mut();
        let Some(tuning_midi) = a.tabs_session.effective_tuning_midi().map(|t| t.to_vec()) else {
            return;
        };
        if !crate::prefs::upsert_custom_tuning_in(
            &mut a.custom_tunings,
            CustomTuning {
                name: name.to_string(),
                tuning_midi,
            },
        ) {
            set_tab_status(&a, "Enter a name for the custom tuning.");
            return;
        }
        a.retune_save_open = false;
        a.retune_draft_name.clear();
        save_current_prefs(&a);
        set_tab_status(&a, "");
        true
    };
    if saved_ok {
        refresh_tabs_widgets(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

fn delete_custom_tuning_by_name(app: &Rc<RefCell<App>>, name: &str) {
    {
        let mut a = app.borrow_mut();
        if crate::prefs::remove_custom_tuning_in(&mut a.custom_tunings, name) {
            save_current_prefs(&a);
        }
    }
    refresh_tabs_widgets(app);
    reposition_open_toolbar_dropdowns(&app.borrow());
}

fn default_tuning_for_tab(tab: InstrumentTab) -> Vec<i32> {
    presets_for_instrument(tab)
        .first()
        .map(|p| p.tuning_midi.to_vec())
        .unwrap_or_else(|| vec![43, 38, 33, 28])
}

fn rebuild_retune_submenu(app: &Rc<RefCell<App>>) {
    let (
        body_opt,
        orig_tuning,
        active_cfg,
        eff_tuning,
        transpose,
        report,
        active_tab,
        custom_tunings,
        save_open,
        draft_name,
        kit_ctx,
    ) = {
        let a = app.borrow();
        let Some(orig) = a.tabs_session.original_active_part() else {
            return;
        };
        if !orig.is_fretted || orig.is_percussion {
            return;
        }
        let active_cfg = a.tabs_session.active_retune_cfg().cloned();
        let eff_tuning = active_cfg
            .as_ref()
            .map(|c| c.tuning_midi.clone())
            .unwrap_or_else(|| orig.tuning_midi.clone());
        let tab = a
            .retune_tab
            .unwrap_or_else(|| InstrumentTab::from_string_count(eff_tuning.len()));
        (
            a.shell.as_ref().map(|s| s.tabs.retune_body.clone()),
            orig.tuning_midi.clone(),
            active_cfg,
            eff_tuning,
            a.player().transpose(),
            a.tabs_session.active_retune_report(),
            tab,
            a.custom_tunings.clone(),
            a.retune_save_open,
            a.retune_draft_name.clone(),
            make_kit_ctx(&a),
        )
    };
    let Some(body) = body_opt else {
        return;
    };
    clear_box(&body);

    let is_retuned = active_cfg.is_some();
    let fold_octaves = active_cfg.as_ref().is_some_and(|c| c.fold_octaves);
    let matched_name = match_tuning_name(&eff_tuning, &custom_tunings);
    let readout = format_tuning_low_to_high(&eff_tuning);

    // Header: low-to-high readout, matched preset/Custom, Reset (.gp)
    let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let hdr_left = gtk4::Box::new(Orientation::Vertical, 1);
    hdr_left.set_hexpand(true);
    let readout_lbl = Label::builder().label(&readout).xalign(0.0).build();
    kit::add_class(&readout_lbl, UiClass::TextMono);
    let name_lbl = Label::builder()
        .label(matched_name.unwrap_or("Custom"))
        .xalign(0.0)
        .build();
    kit::add_class(&name_lbl, UiClass::TextMuted);
    hdr_left.append(&readout_lbl);
    hdr_left.append(&name_lbl);
    hdr.append(&hdr_left);

    let reset_btn = kit::action_btn(
        "Reset (.gp)",
        None,
        ButtonVariant::Ghost,
        Some(HelpSpec {
            title: "Reset to original tuning",
            shortcut: None,
            body: Some("Restore the part's original Guitar Pro string tuning and frets."),
        }),
        &kit_ctx,
    );
    reset_btn.set_focusable(false);
    reset_btn.set_focus_on_click(false);
    reset_btn.set_sensitive(is_retuned);
    let app_rst = app.clone();
    reset_btn.connect_clicked(move |_| {
        {
            let mut a = app_rst.borrow_mut();
            a.retune_tab = None;
            a.retune_save_open = false;
            a.retune_draft_name.clear();
        }
        apply_part_retuning(&app_rst, None);
    });
    hdr.append(&reset_btn);
    body.append(&hdr);

    // Physical-Instrument Target warning banner when both Re-Tuning and Transpose != 0 are active.
    if is_retuned && transpose != 0 {
        let banner = Label::builder()
            .label(format!(
                "Transpose {transpose:+} st active: frets recalculate for this physical tuning."
            ))
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&banner, UiClass::Banner);
        kit::set_tone(&banner, Tone::Warn);
        body.append(&banner);
    }

    // Instrument tabs (4-Bass / 5-Bass / 6-Guitar / 7-Guitar)
    let tab_items: Vec<(InstrumentTab, &str, Option<HelpSpec>)> = InstrumentTab::ALL
        .iter()
        .copied()
        .map(|t| (t, t.label(), None))
        .collect();
    let app_tab = app.clone();
    let fold_cur = fold_octaves;
    let seg = kit::segmented_group(&tab_items, active_tab, &kit_ctx, move |tab_kind| {
        let next_tuning = {
            let mut a = app_tab.borrow_mut();
            a.retune_tab = Some(tab_kind);
            a.retune_save_open = false;
            a.retune_draft_name.clear();
            let cur_eff = a
                .tabs_session
                .effective_tuning_midi()
                .map(|t| t.to_vec())
                .unwrap_or_default();
            if cur_eff.len() == tab_kind.string_count() {
                cur_eff
            } else {
                default_tuning_for_tab(tab_kind)
            }
        };
        apply_part_retuning(
            &app_tab,
            Some(PartRetuneCfg {
                tuning_midi: next_tuning,
                fold_octaves: fold_cur,
            }),
        );
    });
    body.append(&seg.widget);

    // Preset chip grid (built-in + saved custom + unmatched Custom/Save)
    let flow = gtk4::FlowBox::new();
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_row_spacing(4);
    flow.set_column_spacing(4);
    flow.set_homogeneous(false);
    flow.set_max_children_per_line(6);

    for preset in presets_for_instrument(active_tab) {
        let selected = eff_tuning.as_slice() == preset.tuning_midi;
        let btn = kit::action_btn(preset.name, None, ButtonVariant::Pill, None, &kit_ctx);
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        kit::set_state(&btn, UiState::Selected, selected);
        let app_p = app.clone();
        let target_midi = preset.tuning_midi.to_vec();
        let is_same_as_orig = target_midi == orig_tuning && !fold_octaves;
        btn.connect_clicked(move |_| {
            {
                let mut a = app_p.borrow_mut();
                a.retune_save_open = false;
                a.retune_draft_name.clear();
            }
            if is_same_as_orig {
                apply_part_retuning(&app_p, None);
            } else {
                apply_part_retuning(
                    &app_p,
                    Some(PartRetuneCfg {
                        tuning_midi: target_midi.clone(),
                        fold_octaves,
                    }),
                );
            }
        });
        flow.insert(&btn, -1);
    }

    for ct in custom_tunings
        .iter()
        .filter(|c| c.tuning_midi.len() == active_tab.string_count())
    {
        let chip = gtk4::Box::new(Orientation::Horizontal, 2);
        let selected = eff_tuning.as_slice() == ct.tuning_midi.as_slice();
        let sel_btn = kit::action_btn(&ct.name, None, ButtonVariant::Pill, None, &kit_ctx);
        sel_btn.set_focusable(false);
        sel_btn.set_focus_on_click(false);
        kit::set_state(&sel_btn, UiState::Selected, selected);
        let app_cp = app.clone();
        let target_midi = ct.tuning_midi.clone();
        sel_btn.connect_clicked(move |_| {
            {
                let mut a = app_cp.borrow_mut();
                a.retune_save_open = false;
                a.retune_draft_name.clear();
            }
            apply_part_retuning(
                &app_cp,
                Some(PartRetuneCfg {
                    tuning_midi: target_midi.clone(),
                    fold_octaves,
                }),
            );
        });
        let del_ib = kit::icon_btn(
            UiIcon::Close,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Delete custom tuning",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        kit::set_state(&del_ib.button, UiState::Compact, true);
        del_ib.button.set_focusable(false);
        del_ib.button.set_focus_on_click(false);
        let app_del = app.clone();
        let del_name = ct.name.clone();
        del_ib.button.connect_clicked(move |_| {
            delete_custom_tuning_by_name(&app_del, &del_name);
        });
        chip.append(&sel_btn);
        chip.append(&del_ib.button);
        flow.insert(&chip, -1);
    }

    if matched_name.is_none() {
        let custom_pill = kit::action_btn("Custom", None, ButtonVariant::Pill, None, &kit_ctx);
        custom_pill.set_focusable(false);
        custom_pill.set_focus_on_click(false);
        kit::set_state(&custom_pill, UiState::Selected, true);
        flow.insert(&custom_pill, -1);

        if !save_open {
            let save_toggle = kit::action_btn(
                "Save",
                Some(UiIcon::Plus),
                ButtonVariant::Ghost,
                Some(HelpSpec {
                    title: "Save custom tuning",
                    shortcut: None,
                    body: Some("Save this tuning for reuse across songs and parts."),
                }),
                &kit_ctx,
            );
            save_toggle.set_focusable(false);
            save_toggle.set_focus_on_click(false);
            let app_sv = app.clone();
            save_toggle.connect_clicked(move |_| {
                app_sv.borrow_mut().retune_save_open = true;
                rebuild_retune_submenu(&app_sv);
                reposition_open_toolbar_dropdowns(&app_sv.borrow());
            });
            flow.insert(&save_toggle, -1);
        }
    }
    body.append(&flow);

    // Inline custom tuning save form
    if save_open && matched_name.is_none() {
        let save_row = gtk4::Box::new(Orientation::Horizontal, 4);
        let entry = Entry::new();
        entry.set_placeholder_text(Some("Tuning name"));
        entry.set_text(&draft_name);
        entry.set_hexpand(true);
        kit::add_class(&entry, UiClass::Input);
        let app_ch = app.clone();
        entry.connect_changed(move |e| {
            app_ch.borrow_mut().retune_draft_name = e.text().to_string();
        });
        let app_ent = app.clone();
        entry.connect_activate(move |e| {
            let txt = e.text().to_string();
            save_custom_tuning_from_draft(&app_ent, &txt);
        });
        let confirm_btn = kit::action_btn("Save", None, ButtonVariant::Primary, None, &kit_ctx);
        confirm_btn.set_focusable(false);
        confirm_btn.set_focus_on_click(false);
        let app_ok = app.clone();
        let entry_ok = entry.clone();
        confirm_btn.connect_clicked(move |_| {
            let txt = entry_ok.text().to_string();
            save_custom_tuning_from_draft(&app_ok, &txt);
        });
        let cancel_ib = kit::icon_btn(
            UiIcon::Close,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Cancel saving tuning",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        cancel_ib.button.set_focusable(false);
        cancel_ib.button.set_focus_on_click(false);
        let app_cn = app.clone();
        cancel_ib.button.connect_clicked(move |_| {
            {
                let mut a = app_cn.borrow_mut();
                a.retune_save_open = false;
                a.retune_draft_name.clear();
            }
            rebuild_retune_submenu(&app_cn);
        });
        save_row.append(&entry);
        save_row.append(&confirm_btn);
        save_row.append(&cancel_ib.button);
        body.append(&save_row);
    }

    // Per-string tuner cards (low-to-high display order)
    let cards_row = gtk4::Box::new(Orientation::Horizontal, 4);
    cards_row.set_homogeneous(true);
    let n_str = eff_tuning.len();
    for disp_idx in 0..n_str {
        let high_to_low_idx = n_str - 1 - disp_idx;
        let midi = eff_tuning[high_to_low_idx];
        let card = gtk4::Box::new(Orientation::Vertical, 3);
        kit::add_class(&card, UiClass::Card);
        card.set_halign(Align::Fill);
        card.set_hexpand(true);

        let up_ib = kit::icon_btn(
            UiIcon::Plus,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Raise string pitch",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        up_ib.button.set_focusable(false);
        up_ib.button.set_focus_on_click(false);
        up_ib.button.set_sensitive(midi < MAX_OPEN_MIDI);
        let app_up = app.clone();
        let next_up = eff_tuning.clone();
        let orig_up = orig_tuning.clone();
        up_ib.button.connect_clicked(move |_| {
            let mut t = next_up.clone();
            t[high_to_low_idx] = clamp_open_midi(t[high_to_low_idx] + 1);
            let is_orig = t == orig_up && !fold_octaves;
            if is_orig {
                apply_part_retuning(&app_up, None);
            } else {
                apply_part_retuning(
                    &app_up,
                    Some(PartRetuneCfg {
                        tuning_midi: t,
                        fold_octaves,
                    }),
                );
            }
        });

        let note_lbl = Label::builder()
            .label(format_note_with_octave(midi))
            .halign(Align::Center)
            .build();
        kit::add_class(&note_lbl, UiClass::TextMono);

        let dn_ib = kit::icon_btn(
            UiIcon::Minus,
            ButtonVariant::FlatIcon,
            HelpSpec {
                title: "Lower string pitch",
                shortcut: None,
                body: None,
            },
            &kit_ctx,
        );
        dn_ib.button.set_focusable(false);
        dn_ib.button.set_focus_on_click(false);
        dn_ib.button.set_sensitive(midi > MIN_OPEN_MIDI);
        let app_dn = app.clone();
        let next_dn = eff_tuning.clone();
        let orig_dn = orig_tuning.clone();
        dn_ib.button.connect_clicked(move |_| {
            let mut t = next_dn.clone();
            t[high_to_low_idx] = clamp_open_midi(t[high_to_low_idx] - 1);
            let is_orig = t == orig_dn && !fold_octaves;
            if is_orig {
                apply_part_retuning(&app_dn, None);
            } else {
                apply_part_retuning(
                    &app_dn,
                    Some(PartRetuneCfg {
                        tuning_midi: t,
                        fold_octaves,
                    }),
                );
            }
        });

        card.append(&up_ib.button);
        card.append(&note_lbl);
        card.append(&dn_ib.button);
        cards_row.append(&card);
    }
    body.append(&cards_row);

    // Footer behind hairline divider: octave-fold switch + live diagnostic pills
    let footer_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&footer_sep, UiClass::Divider);
    body.append(&footer_sep);

    let fold_row = kit::switch_row(
        "Fold out-of-range by octave",
        fold_octaves,
        Some(HelpSpec {
            title: "Octave fold",
            shortcut: None,
            body: Some("Shift out-of-range notes by 12 semitones into playable range."),
        }),
        &kit_ctx,
        {
            let app_f = app.clone();
            let cur_tuning = eff_tuning.clone();
            move |enabled| {
                let is_orig = cur_tuning == orig_tuning && !enabled;
                if is_orig {
                    apply_part_retuning(&app_f, None);
                } else {
                    apply_part_retuning(
                        &app_f,
                        Some(PartRetuneCfg {
                            tuning_midi: cur_tuning.clone(),
                            fold_octaves: enabled,
                        }),
                    );
                }
            }
        },
    );
    body.append(&fold_row.row);

    let diag_row = gtk4::FlowBox::new();
    diag_row.set_selection_mode(gtk4::SelectionMode::None);
    diag_row.set_row_spacing(4);
    diag_row.set_column_spacing(4);
    if !is_retuned || report.is_clean() {
        diag_row.insert(
            &kit::pill_label("All in range", Tone::Ok, None, &kit_ctx),
            -1,
        );
    } else {
        if report.out_of_range_count > 0 {
            diag_row.insert(
                &kit::pill_label(
                    &format!("{} out of range", report.out_of_range_count),
                    Tone::Danger,
                    None,
                    &kit_ctx,
                ),
                -1,
            );
        }
        if report.octave_folded_count > 0 {
            diag_row.insert(
                &kit::pill_label(
                    &format!("{} folded", report.octave_folded_count),
                    Tone::Accent,
                    None,
                    &kit_ctx,
                ),
                -1,
            );
        }
        if report.degraded_bend_count > 0 {
            diag_row.insert(
                &kit::pill_label(
                    &format!("{} degraded bend", report.degraded_bend_count),
                    Tone::Warn,
                    None,
                    &kit_ctx,
                ),
                -1,
            );
        }
    }
    body.append(&diag_row);
}

pub(super) fn load_song_tabs_state_inner(a: &mut App, force_reload: bool, sync_loop_player: bool) {
    let Some(song) = a.setup_session.song().cloned() else {
        let plan = a.tabs_session.clear(None, None);
        execute_tabs_plan(a, plan);
        return;
    };
    let tcfg = a.catalog.song_tabs_cfg(&song.slug);
    let (tab_path, mtime) = if tcfg.file.is_empty() {
        (None, None)
    } else {
        let p = a.catalog.tab_file_path(&tcfg.file);
        let m = mtime_secs(&p);
        (Some(p), m)
    };
    let preset_part_pref = a
        .active_tab_part_key()
        .and_then(|k| a.catalog.preferred_tabs_part(&song.slug, &k));
    let dur = if a.pb().duration_s > 0.0 {
        a.pb().duration_s
    } else {
        song.duration
    };
    let _ = a.tabs_session.set_transpose(a.pb().transpose);
    a.retune_tab = None;
    a.retune_save_open = false;
    a.retune_draft_name.clear();
    let plan = if let Some(tp) = tab_path {
        a.tabs_session.load_for_song(
            TabsLoadRequest {
                song_slug: &song.slug,
                tab_path: Some(tp),
                mtime_secs: mtime,
                tabs_cfg: &tcfg,
                preset_part_pref,
                force_reload,
                duration_s: dur,
            },
            sync_loop_player,
        )
    } else {
        a.tabs_session.load_empty_for_song(
            &song.slug,
            &song.title,
            dur,
            resolve_fallback_bpm(a),
            &song.default_inst,
            &tcfg,
            sync_loop_player,
            force_reload,
        )
    };
    execute_tabs_plan(a, plan);
}

pub(super) fn refresh_tabs_widgets(app: &Rc<RefCell<App>>) {
    let (
        loaded,
        real_tab,
        score_opt,
        part_idx,
        settings_open,
        parts_open,
        retune_open,
        retune_visible,
        retune_section_opt,
        retune_badge_vis,
        parts_list_opt,
        transpose,
        kit_ctx,
    ) = {
        let a = app.borrow();
        let ctx = make_kit_ctx(&a);
        let tcfg = a
            .setup_session
            .song()
            .as_ref()
            .map(|s| a.catalog.song_tabs_cfg(&s.slug))
            .unwrap_or_default();
        let has_song = a.setup_session.song().is_some();
        let loaded = a.tabs_session.has_score();
        let real_tab = a.tabs_session.has_real_score();
        if let Some(sb) = a.shell.as_ref().map(|s| &s.tabs.setup_box) {
            sb.set_visible(has_song && !real_tab);
        }
        if let Some(lb) = a.shell.as_ref().map(|_s| &_s.tabs.loaded_box) {
            lb.set_visible(loaded);
        }
        if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.tabs.file_lbl) {
            let fname = if real_tab {
                Path::new(&tcfg.file)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Choose .gp")
            } else {
                "Choose .gp"
            };
            lbl.set_text(fname);
        }
        if let Some(b) = a.shell.as_ref().map(|_s| &_s.tabs.delete_btn) {
            b.set_visible(real_tab);
        }
        let settings_open = a.dropdowns.is_open(OverlayId::TabSettings);
        let parts_open = a.dropdowns.is_open(OverlayId::TabParts);
        let retune_open = a.dropdowns.is_open(OverlayId::TabRetune);
        if loaded && settings_open {
            clamp_tab_settings_scroll(&a);
        }
        if let Some(ps) = a.shell.as_ref().map(|_s| &_s.tabs.parts_section) {
            ps.set_visible(real_tab);
        }
        let transpose = a.player().transpose();
        let active_orig = a.tabs_session.original_active_part();
        let active_retune = a.tabs_session.active_retune_cfg();
        let retune_visible =
            real_tab && active_orig.is_some_and(|pt| pt.is_fretted && !pt.is_percussion);
        let retune_section_opt = a.shell.as_ref().map(|s| s.tabs.retune_section.clone());
        let mut retune_badge_vis: Option<(Label, bool)> = None;
        if real_tab && let Some(pt) = active_orig {
            if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.tabs.part_lbl) {
                lbl.set_text(&format!("{}. {}", pt.index + 1, pt.name));
            }
            if let Some(tlbl) = a.shell.as_ref().map(|_s| &_s.tabs.part_tuning_lbl) {
                if pt.is_fretted && !pt.tuning_labels.is_empty() {
                    let txt = if let Some(rcfg) = active_retune {
                        format_tuning_low_to_high(&rcfg.tuning_midi)
                    } else {
                        let labels = crate::gp_parser::transpose_tuning_labels(pt, transpose);
                        let mut s = crate::gp_parser::format_tuning_short(&labels);
                        if transpose != 0 {
                            s.push_str(&format!(" ({transpose:+} st)"));
                        }
                        s
                    };
                    tlbl.set_text(&txt);
                    tlbl.set_visible(true);
                } else {
                    tlbl.set_visible(false);
                }
            }
            if retune_visible {
                let eff = active_retune
                    .map(|c| c.tuning_midi.as_slice())
                    .unwrap_or(pt.tuning_midi.as_slice());
                let tname = if active_retune.is_some() {
                    match_tuning_name(eff, &a.custom_tunings).unwrap_or("Custom")
                } else {
                    "Original (.gp)"
                };
                if let Some(nl) = a.shell.as_ref().map(|s| &s.tabs.retune_trigger_name_lbl) {
                    nl.set_text(tname);
                }
                if let Some(ml) = a.shell.as_ref().map(|s| &s.tabs.retune_trigger_notes_lbl) {
                    ml.set_text(&format_tuning_low_to_high(eff));
                }
                if let Some(bl) = a.shell.as_ref().map(|s| &s.tabs.retune_trigger_badge) {
                    if active_retune.is_some() {
                        let rep = a.tabs_session.active_retune_report();
                        if rep.out_of_range_count > 0 {
                            bl.set_text(&format!("{} OOR", rep.out_of_range_count));
                            kit::set_tone(bl, Tone::Danger);
                        } else if rep.degraded_bend_count > 0 {
                            bl.set_text(&format!("{} bend", rep.degraded_bend_count));
                            kit::set_tone(bl, Tone::Warn);
                        } else if rep.octave_folded_count > 0 {
                            bl.set_text(&format!("{} fold", rep.octave_folded_count));
                            kit::set_tone(bl, Tone::Accent);
                        } else {
                            bl.set_text("Active");
                            kit::set_tone(bl, Tone::Ok);
                        }
                        retune_badge_vis = Some((bl.clone(), true));
                    } else {
                        retune_badge_vis = Some((bl.clone(), false));
                    }
                }
            }
        }
        if let Some(oe) = a.shell.as_ref().map(|_s| &_s.tabs.offset_entry)
            && RootExt::focus(&a.win)
                .as_ref()
                .map(|w| !is_descendant(Some(w), Some(oe.upcast_ref())))
                .unwrap_or(true)
        {
            oe.set_text(&fmt_offset(tcfg.offset));
        }
        refresh_tab_settings_btn(&a);
        refresh_tab_toolbar_btn_visibility(&a);
        (
            loaded,
            real_tab,
            a.tabs_session.score().cloned(),
            a.tabs_session.part_idx(),
            settings_open,
            parts_open,
            retune_open,
            retune_visible,
            retune_section_opt,
            retune_badge_vis,
            a.shell.as_ref().map(|_s| _s.tabs.parts_list.clone()),
            transpose,
            ctx,
        )
    };

    // Toggle newly added widget visibility outside the App RefCell borrow.
    if let Some(rs) = retune_section_opt {
        rs.set_visible(retune_visible);
    }
    if let Some((bl, show)) = retune_badge_vis {
        bl.set_visible(show);
    }

    if retune_open && !retune_visible {
        set_floating_submenu_open(app, OverlayId::TabRetune, false);
    } else if loaded && real_tab && settings_open && retune_open && retune_visible {
        rebuild_retune_submenu(app);
    }

    if loaded
        && real_tab
        && settings_open
        && parts_open
        && let (Some(list), Some(sc)) = (parts_list_opt, score_opt)
    {
        clear_box(&list);
        for pt in &sc.parts {
            let ib = Button::new();
            kit::add_class(&ib, UiClass::BtnCardRow);
            kit::set_state(&ib, UiState::Selected, pt.index == part_idx);
            ib.set_focusable(false);
            ib.set_focus_on_click(false);
            let row = gtk4::Box::new(Orientation::Horizontal, 6);
            let nm = Label::builder()
                .label(format!("{}. {}", pt.index + 1, pt.name))
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(EllipsizeMode::End)
                .build();
            kit::add_class(&nm, UiClass::TextBody);
            row.append(&nm);
            if pt.is_fretted && !pt.tuning_labels.is_empty() {
                let labels = crate::gp_parser::transpose_tuning_labels(pt, transpose);
                let meta = Label::builder()
                    .label(crate::gp_parser::format_tuning_short(&labels))
                    .build();
                kit::add_class(&meta, UiClass::TextMono);
                kit::add_class(&meta, UiClass::TextMuted);
                row.append(&meta);
                if transpose != 0 {
                    let st_badge = kit::pill_label(
                        &format!("{:+} st", transpose),
                        Tone::Neutral,
                        None,
                        &kit_ctx,
                    );
                    kit::add_class(&st_badge, UiClass::TextMono);
                    kit::add_class(&st_badge, UiClass::TextMuted);
                    row.append(&st_badge);
                }
            }
            ib.set_child(Some(&row));
            let app_c = app.clone();
            let pi = pt.index;
            ib.connect_clicked(move |_| {
                {
                    let mut a = app_c.borrow_mut();
                    select_active_tabs_part(&mut a, pi);
                }
                set_floating_submenu_open(&app_c, OverlayId::TabParts, false);
                refresh_tabs_widgets(&app_c);
            });
            list.append(&ib);
        }
    }
}

pub(super) fn open_tab_file_dialog(app: &Rc<RefCell<App>>) {
    let win = app.borrow().win.clone();
    let dialog = FileDialog::builder()
        .title("Choose Guitar Pro Tabs")
        .build();
    let all_filter = FileFilter::new();
    all_filter.set_name(Some(
        "Guitar Pro & Convertible (*.gp*, *.ptb, *.tg, *.xml, *.mxl, *.mid, *.midi)",
    ));
    for ext in tabs_sourcing::all_importable_tab_exts() {
        all_filter.add_pattern(&format!("*.{ext}"));
        all_filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    let gp_filter = FileFilter::new();
    gp_filter.set_name(Some("Guitar Pro (*.gp, *.gpx, *.gp5, *.gp4, *.gp3)"));
    for ext in SUPPORTED_TAB_EXTS {
        gp_filter.add_pattern(&format!("*.{ext}"));
        gp_filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    let filters = gio::ListStore::new::<FileFilter>();
    filters.append(&all_filter);
    filters.append(&gp_filter);
    dialog.set_filters(Some(&filters));
    let app_c = app.clone();
    dialog.open(Some(&win), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            import_tab_path_for_active_song(&app_c, path);
        }
    });
}

pub(super) fn set_tabs_open(app: &Rc<RefCell<App>>, open: bool) {
    if open {
        if app.borrow().rec_running() {
            return;
        }
        if app.borrow().rec_open() {
            set_rec_open(app, false);
        }
        if app.borrow().dropdowns.is_open(OverlayId::Songs) {
            set_songs_open(app, false);
        }
        {
            let mut a = app.borrow_mut();
            a.dropdowns.set_tabs_open(true);
            load_song_tabs_state(&mut a, false);
        }
        refresh_tabs_widgets(app);
        refresh_tabs_sourcing_ui(app);
        {
            let mut a = app.borrow_mut();
            let snap = a.player().snapshot();
            let live_pos = snap.extrapolated_pos();
            snap_tab_clock(&mut a, Some(live_pos));
            refresh_tab_canvas_pos(&a, snap.playing);
        }
        ensure_tab_anim(app);
    } else {
        stop_nudge_repeat(app);
        set_toolbar_dropdown_open(app, OverlayId::TabSettings, false);
        let mut a = app.borrow_mut();
        a.anim_active = false;
        a.dropdowns.set_tabs_open(false);
        cancel_tab_loop_pick(&mut a);
        if let Some(fw) = RootExt::focus(&a.win)
            && is_descendant(
                Some(&fw),
                a.shell
                    .as_ref()
                    .map(|_s| &_s.tabs.drawer)
                    .map(|d| d.upcast_ref::<Widget>()),
            )
        {
            RootExt::set_focus(&a.win, None::<&Widget>);
        }
    }
    {
        let a = app.borrow();
        if let Some(d) = a.shell.as_ref().map(|_s| &_s.tabs.drawer) {
            d.set_visible(open);
        }
    }
    update_window_geometry(app);
}

pub(super) fn commit_tab_offset(app: &Rc<RefCell<App>>, text: &str) {
    let Some(off) = parse_offset(text) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
            return;
        };
        let cur = a.catalog.song_tabs_cfg(&slug);
        if (cur.offset - off).abs() < 1e-4 {
            return;
        }
        match a.catalog.update_tabs_offset(&slug, off) {
            Ok(updated) => {
                if let Some(sm) = a.setup_session.song_mut() {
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

fn snap_tab_offset_for_slot(cur_offset: f64, pos_s: f64, slot_start: f64, slot_end: f64) -> f64 {
    let nearest = if (pos_s - slot_start).abs() <= (pos_s - slot_end).abs() {
        slot_start
    } else {
        slot_end
    };
    let delta = pos_s - nearest;
    ((cur_offset + delta).clamp(-600.0, 600.0) * 100.0).round() / 100.0
}

pub(super) fn anchor_tab_offset_at_playhead(app: &Rc<RefCell<App>>) {
    let shown_off = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
            return;
        };
        let Some(sl) = a
            .shell
            .as_ref()
            .map(|_s| &_s.tabs.canvas)
            .and_then(|tc| tc.get_active_slot())
        else {
            return;
        };
        let cur = a.catalog.song_tabs_cfg(&slug);
        let off = snap_tab_offset_for_slot(cur.offset, a.display_pos(), sl.start_time, sl.end_time);
        match a.catalog.update_tabs_offset(&slug, off) {
            Ok(updated) => {
                if let Some(sm) = a.setup_session.song_mut() {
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
    if let Some(oe) = app.borrow().shell.as_ref().map(|_s| &_s.tabs.offset_entry) {
        oe.set_text(&fmt_offset(shown_off));
    }
}

pub(super) fn nudge_tab_offset(app: &Rc<RefCell<App>>, delta: f64) {
    let shown_off = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
            return;
        };
        let cur = a.catalog.song_tabs_cfg(&slug);
        let off = ((cur.offset + delta).clamp(-600.0, 600.0) * 100.0).round() / 100.0;
        match a.catalog.update_tabs_offset(&slug, off) {
            Ok(updated) => {
                if let Some(sm) = a.setup_session.song_mut() {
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
    if let Some(oe) = app.borrow().shell.as_ref().map(|_s| &_s.tabs.offset_entry) {
        oe.set_text(&fmt_offset(shown_off));
    }
}

pub(super) fn refresh_tab_settings_btn(a: &App) {
    let pinned = a.dropdowns.is_pinned(OverlayId::TabSettings);
    if let Some(sb) = a.shell.as_ref().map(|_s| &_s.tabs.settings_btn) {
        kit::set_state(sb, UiState::Active, pinned);
    }
    if let Some(si) = a.shell.as_ref().map(|_s| &_s.tabs.settings_icon) {
        si.set_active(pinned);
    }
}

pub(super) fn refresh_tab_toolbar_btn_visibility(a: &App) {
    let show = a.tabs_session.has_score() && !a.rec_open();
    let show_secondary = show && !a.shell.as_ref().is_some_and(|_s| _s.header.compact_mode);
    if let Some(b) = a.shell.as_ref().map(|_s| &_s.tabs.settings_btn) {
        b.set_visible(show_secondary);
    }
    if let Some(s) = a.shell.as_ref().map(|_s| &_s.transport.tab_ctrl_sep) {
        s.set_visible(show_secondary);
    }
}

pub(super) struct TabsView {
    pub(super) drawer: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
    pub(super) canvas: TabCanvas,
    pub(super) parts_list: gtk4::Box,
    pub(super) parts_section: gtk4::Box,
    pub(super) parts_menu: gtk4::Box,
    pub(super) parts_scroll: ScrolledWindow,
    pub(super) part_toggle_btn: Button,
    pub(super) part_lbl: Label,
    pub(super) part_tuning_lbl: Label,
    pub(super) retune_section: gtk4::Box,
    pub(super) retune_toggle_btn: Button,
    pub(super) retune_trigger_name_lbl: Label,
    pub(super) retune_trigger_notes_lbl: Label,
    pub(super) retune_trigger_badge: Label,
    pub(super) retune_menu: gtk4::Box,
    pub(super) retune_scroll: ScrolledWindow,
    pub(super) retune_body: gtk4::Box,
    pub(super) file_lbl: Label,
    pub(super) delete_btn: Button,
    pub(super) settings_btn: Button,
    pub(super) settings_icon: kit::IconView,
    pub(super) settings_box: gtk4::Box,
    pub(super) setup_box: gtk4::Box,
    pub(super) loaded_box: gtk4::Box,
    pub(super) offset_entry: Entry,
    pub(super) status_lbl: Label,
}

pub(super) fn build_tabs_drawer(app: &Rc<RefCell<App>>) -> TabsView {
    let (kit_ctx, init_palette) = {
        let a = app.borrow();
        (make_kit_ctx(&a), a.theme_registry.palette())
    };

    // Tabs drawer
    let tabs_drawer = gtk4::Box::new(Orientation::Vertical, 6);
    kit::add_class(&tabs_drawer, UiClass::Win);
    tabs_drawer.set_margin_start(8);
    tabs_drawer.set_margin_end(8);
    tabs_drawer.set_margin_top(4);
    tabs_drawer.set_margin_bottom(6);
    tabs_drawer.set_visible(false);
    let tab_status_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&tab_status_lbl, UiClass::TextBody);
    kit::set_tone(&tab_status_lbl, Tone::Danger);
    tab_status_lbl.set_visible(false);
    tabs_drawer.append(&tab_status_lbl);

    let tab_setup_box = gtk4::Box::new(Orientation::Vertical, 6);
    kit::add_class(&tab_setup_box, UiClass::Card);
    let setup_top = gtk4::Box::new(Orientation::Horizontal, 6);
    let setup_hdr = kit::section_header("ATTACH TABS");
    setup_hdr.set_hexpand(true);
    setup_top.append(&setup_hdr);
    let import_btn = kit::action_btn(
        "Import .gp…",
        Some(UiIcon::Folder),
        ButtonVariant::Primary,
        Some(HelpSpec {
            title: "Import Guitar Pro Tabs",
            shortcut: None,
            body: Some("Attach a .gp, .gpx, .gp5, .gp4, .gp3, or convertible notation file."),
        }),
        &kit_ctx,
    );
    import_btn.set_focusable(false);
    import_btn.set_focus_on_click(false);
    let app_imp = app.clone();
    import_btn.connect_clicked(move |_| open_tab_file_dialog(&app_imp));
    setup_top.append(&import_btn);
    tab_setup_box.append(&setup_top);

    let (empty_sourcing_root, empty_sourcing_pane) = build_tab_sourcing_pane(app, &kit_ctx, false);
    tab_setup_box.append(&empty_sourcing_root);
    tabs_drawer.append(&tab_setup_box);

    let tab_loaded_box = gtk4::Box::new(Orientation::Vertical, 6);

    let tab_loop_btn = kit::action_btn(
        "Pick Loop",
        None,
        ButtonVariant::Action,
        Some(HelpSpec {
            title: "Pick loop range",
            shortcut: None,
            body: Some("Select start and end bars or beats directly on the tab timeline."),
        }),
        &kit_ctx,
    );
    tab_loop_btn.set_halign(Align::Start);
    tab_loop_btn.set_focusable(false);
    tab_loop_btn.set_focus_on_click(false);
    let app_tlb = app.clone();
    tab_loop_btn.connect_clicked(move |_| {
        let mut a = app_tlb.borrow_mut();
        let plan = a.tabs_session.toggle_loop_pick();
        execute_tabs_plan(&mut a, plan);
    });
    tab_loaded_box.append(&tab_loop_btn);

    let settings_ib = kit::icon_btn(
        UiIcon::Tabs,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Tab settings",
            shortcut: None,
            body: Some("Select tab part, import/replace .gp file, and adjust offset."),
        },
        &kit_ctx,
    );
    let tab_settings_btn = settings_ib.button;
    tab_settings_btn.set_focusable(false);
    tab_settings_btn.set_focus_on_click(false);
    let tab_settings_icon = settings_ib.icon;
    let app_sc_b = app.clone();
    tab_settings_btn.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_sc_b, OverlayId::TabSettings);
    });

    // Bounded scrollable floating Tabs popover (Parts + file actions + Offset + Sync Anchors)
    let tab_settings_box = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&tab_settings_box, UiClass::PopoverFrame);
    tab_settings_box.set_visible(false);
    wire_toolbar_dropdown_motion(
        app,
        OverlayId::TabSettings,
        &tab_settings_btn,
        &tab_settings_box,
    );

    let ts_scroll = ScrolledWindow::new();
    ts_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    ts_scroll.set_overlay_scrolling(true);
    ts_scroll.set_kinetic_scrolling(false);
    ts_scroll.set_propagate_natural_width(true);
    ts_scroll.set_propagate_natural_height(true);
    ts_scroll.set_max_content_height(360);
    ts_scroll.set_focusable(false);
    let ts_inner = gtk4::Box::new(Orientation::Vertical, 6);
    ts_scroll.set_child(Some(&ts_inner));
    tab_settings_box.append(&ts_scroll);

    let tab_parts_section = gtk4::Box::new(Orientation::Vertical, 4);
    tab_parts_section.append(&kit::section_header("PART"));
    let tab_part_toggle_btn = Button::new();
    kit::add_class(&tab_part_toggle_btn, UiClass::BtnAction);
    tab_part_toggle_btn.set_hexpand(true);
    tab_part_toggle_btn.set_focusable(false);
    tab_part_toggle_btn.set_focus_on_click(false);
    let tp_btn_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_part_lbl = Label::builder()
        .label("Part")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(EllipsizeMode::End)
        .build();
    kit::add_class(&tab_part_lbl, UiClass::TextBody);
    let tab_part_tuning_lbl = Label::builder().label("").build();
    kit::add_class(&tab_part_tuning_lbl, UiClass::TextMono);
    kit::add_class(&tab_part_tuning_lbl, UiClass::TextMuted);
    tab_part_tuning_lbl.set_visible(false);
    let tp_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &kit_ctx.registry);
    tp_btn_row.append(&tab_part_lbl);
    tp_btn_row.append(&tab_part_tuning_lbl);
    tp_btn_row.append(&tp_chev.area);
    tab_part_toggle_btn.set_child(Some(&tp_btn_row));
    kit_ctx.register_help(
        &tab_part_toggle_btn,
        HelpSpec {
            title: "Tab part",
            shortcut: None,
            body: Some("Choose an instrument Part from the Guitar Pro file."),
        },
    );
    tab_parts_section.append(&tab_part_toggle_btn);

    let tab_parts_menu = gtk4::Box::new(Orientation::Vertical, 0);
    tab_parts_menu.set_visible(false);
    wire_floating_submenu_motion(app, OverlayId::TabSettings, &tab_parts_menu);
    let tp_scroll = ScrolledWindow::new();
    tp_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tp_scroll.set_overlay_scrolling(true);
    tp_scroll.set_kinetic_scrolling(false);
    tp_scroll.set_propagate_natural_width(false);
    tp_scroll.set_propagate_natural_height(true);
    tp_scroll.set_max_content_height(220);
    tp_scroll.set_focusable(false);
    let tab_parts_list = gtk4::Box::new(Orientation::Vertical, 4);
    tp_scroll.set_child(Some(&tab_parts_list));
    tab_parts_menu.append(&tp_scroll);
    {
        let app_tp = app.clone();
        tab_part_toggle_btn.connect_clicked(move |_| {
            toggle_floating_submenu(&app_tp, OverlayId::TabParts);
            refresh_tabs_widgets(&app_tp);
            reposition_open_toolbar_dropdowns(&app_tp.borrow());
        });
    }
    let parts_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&parts_sep, UiClass::Divider);
    tab_parts_section.append(&parts_sep);
    ts_inner.append(&tab_parts_section);

    // TUNING section directly below PART (hidden for non-fretted/percussion parts)
    let retune_section = gtk4::Box::new(Orientation::Vertical, 4);
    retune_section.append(&kit::section_header("TUNING"));
    let retune_toggle_btn = Button::new();
    kit::add_class(&retune_toggle_btn, UiClass::BtnAction);
    retune_toggle_btn.set_hexpand(true);
    retune_toggle_btn.set_focusable(false);
    retune_toggle_btn.set_focus_on_click(false);
    let rt_btn_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let retune_trigger_name_lbl = Label::builder()
        .label("Original (.gp)")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(EllipsizeMode::End)
        .build();
    kit::add_class(&retune_trigger_name_lbl, UiClass::TextBody);
    let retune_trigger_notes_lbl = Label::builder().label("").build();
    kit::add_class(&retune_trigger_notes_lbl, UiClass::TextMono);
    kit::add_class(&retune_trigger_notes_lbl, UiClass::TextMuted);
    let retune_trigger_badge = kit::pill_label("", Tone::Ok, None, &kit_ctx);
    retune_trigger_badge.set_visible(false);
    let rt_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &kit_ctx.registry);
    rt_btn_row.append(&retune_trigger_name_lbl);
    rt_btn_row.append(&retune_trigger_notes_lbl);
    rt_btn_row.append(&retune_trigger_badge);
    rt_btn_row.append(&rt_chev.area);
    retune_toggle_btn.set_child(Some(&rt_btn_row));
    kit_ctx.register_help(
        &retune_toggle_btn,
        HelpSpec {
            title: "Instrument tuning",
            shortcut: None,
            body: Some(
                "Recalculate frets for another physical string tuning without shifting audio.",
            ),
        },
    );
    retune_section.append(&retune_toggle_btn);
    retune_section.set_visible(false);

    let retune_menu = gtk4::Box::new(Orientation::Vertical, 0);
    retune_menu.set_visible(false);
    wire_floating_submenu_motion(app, OverlayId::TabSettings, &retune_menu);
    let retune_scroll = ScrolledWindow::new();
    retune_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    retune_scroll.set_overlay_scrolling(true);
    retune_scroll.set_kinetic_scrolling(false);
    retune_scroll.set_propagate_natural_width(false);
    retune_scroll.set_propagate_natural_height(true);
    retune_scroll.set_max_content_height(440);
    retune_scroll.set_focusable(false);
    let retune_body = gtk4::Box::new(Orientation::Vertical, 8);
    retune_scroll.set_child(Some(&retune_body));
    retune_menu.append(&retune_scroll);
    {
        let app_rt = app.clone();
        retune_toggle_btn.connect_clicked(move |_| {
            toggle_floating_submenu(&app_rt, OverlayId::TabRetune);
            refresh_tabs_widgets(&app_rt);
            reposition_open_toolbar_dropdowns(&app_rt.borrow());
        });
    }
    let retune_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&retune_sep, UiClass::Divider);
    retune_section.append(&retune_sep);
    ts_inner.append(&retune_section);

    let sr_a = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_file_btn = Button::new();
    kit::add_class(&tab_file_btn, UiClass::BtnAction);
    tab_file_btn.set_hexpand(true);
    tab_file_btn.set_focusable(false);
    tab_file_btn.set_focus_on_click(false);
    let tab_file_lbl = Label::builder()
        .label("Choose .gp")
        .ellipsize(EllipsizeMode::End)
        .xalign(0.0)
        .hexpand(true)
        .build();
    kit::add_class(&tab_file_lbl, UiClass::TextBody);
    tab_file_btn.set_child(Some(&tab_file_lbl));
    kit_ctx.register_help(
        &tab_file_btn,
        HelpSpec {
            title: "Guitar Pro file",
            shortcut: None,
            body: Some("Browse for a .gp, .gpx, .gp5, .gp4, or .gp3 file."),
        },
    );
    let app_tf = app.clone();
    tab_file_btn.connect_clicked(move |_| open_tab_file_dialog(&app_tf));
    sr_a.append(&tab_file_btn);
    let rm_ib = kit::icon_btn(
        UiIcon::Trash,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Remove Guitar Pro file",
            shortcut: None,
            body: Some("Detach the Guitar Pro Tabs from this Song (confirm twice)."),
        },
        &kit_ctx,
    );
    let rm_btn = rm_ib.button;
    rm_btn.set_focusable(false);
    rm_btn.set_focus_on_click(false);
    let rm_armed = Rc::new(std::cell::Cell::new(false));
    let rm_timer: Rc<RefCell<Option<SourceId>>> = Rc::new(RefCell::new(None));
    let app_rm = app.clone();
    let rm_btn_c = rm_btn.clone();
    rm_btn.connect_clicked(move |_| {
        if rm_armed.get() {
            if let Some(tid) = rm_timer.borrow_mut().take() {
                tid.remove();
            }
            rm_armed.set(false);
            kit::set_state(&rm_btn_c, UiState::Confirming, false);
            kit::set_state(&rm_btn_c, UiState::Danger, false);
            {
                let mut a = app_rm.borrow_mut();
                if let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) {
                    match a.catalog.remove_song_tab_file(&slug) {
                        Ok(updated) => {
                            if let Some(sm) = a.setup_session.song_mut() {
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
        } else {
            rm_armed.set(true);
            kit::set_state(&rm_btn_c, UiState::Confirming, true);
            kit::set_state(&rm_btn_c, UiState::Danger, true);
            let b_t = rm_btn_c.clone();
            let a_t = rm_armed.clone();
            let slot_t = rm_timer.clone();
            let tid = glib::timeout_add_local_once(
                std::time::Duration::from_millis(kit::CONFIRM_REVERT_MS),
                move || {
                    slot_t.borrow_mut().take();
                    a_t.set(false);
                    kit::set_state(&b_t, UiState::Confirming, false);
                    kit::set_state(&b_t, UiState::Danger, false);
                },
            );
            if let Some(prev) = rm_timer.borrow_mut().replace(tid) {
                prev.remove();
            }
        }
    });
    sr_a.append(&rm_btn);
    ts_inner.append(&sr_a);

    let sr_b = gtk4::Box::new(Orientation::Horizontal, 4);
    let off_lbl = kit::section_header("OFFSET");
    off_lbl.set_xalign(0.0);
    off_lbl.set_hexpand(true);
    sr_b.append(&off_lbl);
    let off_minus = kit::icon_btn(
        UiIcon::Minus,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Decrease tab offset",
            shortcut: None,
            body: None,
        },
        &kit_ctx,
    )
    .button;
    off_minus.set_focusable(false);
    off_minus.set_focus_on_click(false);
    let tab_offset_entry = Entry::new();
    kit::add_class(&tab_offset_entry, UiClass::Input);
    kit::add_class(&tab_offset_entry, UiClass::TextMono);
    tab_offset_entry.set_width_chars(7);
    EditableExt::set_alignment(&tab_offset_entry, 0.5);
    let app_oe = app.clone();
    tab_offset_entry.connect_activate(move |e| {
        commit_tab_offset(&app_oe, &e.text());
        RootExt::set_focus(&app_oe.borrow().win, None::<&Widget>);
    });
    connect_dropdown_entry_focus_leave(
        &tab_offset_entry,
        app,
        OverlayId::TabSettings,
        |app_c, txt| {
            commit_tab_offset(app_c, txt);
        },
    );
    let off_plus = kit::icon_btn(
        UiIcon::Plus,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Increase tab offset",
            shortcut: None,
            body: None,
        },
        &kit_ctx,
    )
    .button;
    off_plus.set_focusable(false);
    off_plus.set_focus_on_click(false);
    let app_om = app.clone();
    attach_hold_repeat(
        &off_minus,
        Rc::new(move || nudge_tab_offset(&app_om, -TAB_NUDGE)),
        app.clone(),
        |a| a.dropdowns.is_tabs_open() && a.dropdowns.is_open(OverlayId::TabSettings),
    );
    let app_op = app.clone();
    attach_hold_repeat(
        &off_plus,
        Rc::new(move || nudge_tab_offset(&app_op, TAB_NUDGE)),
        app.clone(),
        |a| a.dropdowns.is_tabs_open() && a.dropdowns.is_open(OverlayId::TabSettings),
    );
    let off_anchor = kit::icon_btn(
        UiIcon::Follow,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Sync offset to playhead",
            shortcut: None,
            body: Some("Snap nearest bar start to current playback time."),
        },
        &kit_ctx,
    )
    .button;
    off_anchor.set_focusable(false);
    off_anchor.set_focus_on_click(false);
    let app_oa = app.clone();
    off_anchor.connect_clicked(move |_| anchor_tab_offset_at_playhead(&app_oa));
    sr_b.append(&off_minus);
    sr_b.append(&tab_offset_entry);
    sr_b.append(&off_plus);
    sr_b.append(&off_anchor);
    ts_inner.append(&sr_b);

    let sourcing_sep = gtk4::Separator::new(Orientation::Horizontal);
    kit::add_class(&sourcing_sep, UiClass::Divider);
    ts_inner.append(&sourcing_sep);
    let (settings_sourcing_root, settings_sourcing_pane) =
        build_tab_sourcing_pane(app, &kit_ctx, true);
    ts_inner.append(&settings_sourcing_root);

    let tab_frame = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&tab_frame, UiClass::Card);
    tab_frame.set_vexpand(true);
    let tabs_scroll = ScrolledWindow::new();
    tabs_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tabs_scroll.set_overlay_scrolling(true);
    tabs_scroll.set_kinetic_scrolling(false);
    tabs_scroll.set_propagate_natural_height(false);
    tabs_scroll.set_min_content_height(0);
    tabs_scroll.set_max_content_height(-1);
    tabs_scroll.set_vexpand(true);
    tabs_scroll.set_focusable(false);

    let app_ts = app.clone();
    let tab_canvas = TabCanvas::new(
        move |target| {
            {
                let a = app_ts.borrow();
                RootExt::set_focus(&a.win, None::<&Widget>);
            }
            seek_to(&app_ts, target, false);
        },
        |_f| {},
    );
    tab_canvas.set_palette(init_palette);
    let app_dp = app.clone();
    tab_canvas.set_drag_preview_handler(move |preview_opt| {
        if let Ok(mut a) = app_dp.try_borrow_mut()
            && !a.dragging
        {
            a.drag_preview_pos = preview_opt;
            refresh_player_widgets(&a);
        }
    });
    let app_bp = app.clone();
    tab_canvas.set_beat_pick_handler(move |pick| {
        handle_tab_beat_pick(&app_bp, pick);
    });
    tab_canvas.attach_scroll_window(&tabs_scroll);
    tabs_scroll.set_child(Some(&tab_canvas.widget()));
    tab_frame.append(&tabs_scroll);

    tab_frame.set_vexpand(true);
    tab_loaded_box.append(&tab_frame);
    tabs_drawer.append(&tab_loaded_box);

    {
        let mut a = app.borrow_mut();
        a.tab_sourcing_ui = TabSourcingWidgets {
            empty_pane: Some(empty_sourcing_pane),
            settings_pane: Some(settings_sourcing_pane),
        };
    }

    TabsView {
        drawer: tabs_drawer,
        scroll: tabs_scroll,
        canvas: tab_canvas,
        parts_list: tab_parts_list,
        parts_section: tab_parts_section,
        parts_menu: tab_parts_menu,
        parts_scroll: tp_scroll,
        part_toggle_btn: tab_part_toggle_btn,
        part_lbl: tab_part_lbl,
        part_tuning_lbl: tab_part_tuning_lbl,
        retune_section,
        retune_toggle_btn,
        retune_trigger_name_lbl,
        retune_trigger_notes_lbl,
        retune_trigger_badge,
        retune_menu,
        retune_scroll,
        retune_body,
        file_lbl: tab_file_lbl,
        delete_btn: rm_btn,
        settings_btn: tab_settings_btn,
        settings_icon: tab_settings_icon,
        settings_box: tab_settings_box,
        setup_box: tab_setup_box,
        loaded_box: tab_loaded_box,
        offset_entry: tab_offset_entry,
        status_lbl: tab_status_lbl,
    }
}
