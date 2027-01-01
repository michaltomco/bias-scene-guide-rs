//! Lick Library (`☰ Practice ▾` Variant B popover: `Routines | Licks`) and
//! `MpvPlayer` Lick Mode UI.

use super::*;
use crate::audio_codec::AudioCodec;
use crate::audio_io::AudioPlayback;
use crate::ffmpeg_decoder::SystemAudioCodec;
use crate::lick_library::{
    Lick, LickAbCommand, LickCatalog, LickEphemeralLoopDraft, LickFilter, LickInstrument,
    LickMetadataPatch, LickPreviewEvent, LickSort, ReconcileReport, SUPPORTED_AUDIO_EXTENSIONS,
    collect_catalog_tags, delete_lick, filter_and_sort_licks, import_local_lick,
    import_unindexed_files, load_lick_catalog, parse_tags_csv, reconcile_licks_dir,
    toggle_lick_favorite, update_lick_metadata,
};
use crate::playback_coordinator::PlayModePlayerAdapter;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

pub(super) const SONG_ONLY_TOOLTIP: &str = "Return to Song to use";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LickTitleAction {
    LoadInPlayer,
    DisabledMissing,
}

fn lick_title_action(missing_file: bool) -> LickTitleAction {
    if missing_file {
        LickTitleAction::DisabledMissing
    } else {
        LickTitleAction::LoadInPlayer
    }
}

pub(super) type LickPreviewEmit = Arc<dyn Fn(LickPreviewEvent) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SongOnlyActionGate {
    pub enabled: bool,
    pub tooltip: Option<&'static str>,
}

pub(super) fn song_only_action_gate(in_lick_mode: bool) -> SongOnlyActionGate {
    if in_lick_mode {
        SongOnlyActionGate {
            enabled: false,
            tooltip: Some(SONG_ONLY_TOOLTIP),
        }
    } else {
        SongOnlyActionGate {
            enabled: true,
            tooltip: None,
        }
    }
}

/// GTK widget handles for Lick Library & Lick Mode player chrome,
/// stored on [`UiShell::widgets`] outside `RefCell<App>`.
#[derive(Default)]
pub(super) struct LickWidgets {
    // Header & popover widgets
    pub(super) hub_btn: Option<Button>,
    pub(super) hub_icon: Option<kit::IconView>,
    pub(super) hub_drawer: Option<gtk4::Box>,
    pub(super) hub_sheet: Option<kit::SheetFrame>,
    pub(super) tab_seg: Option<kit::SegmentedGroup<prefs::PracticeHubTab>>,
    pub(super) routines_pane: Option<gtk4::Box>,
    pub(super) licks_pane: Option<gtk4::Box>,
    pub(super) search_entry: Option<Entry>,
    pub(super) fav_chip_btn: Option<Button>,
    pub(super) fav_chip_icon: Option<kit::IconView>,
    pub(super) sort_btn: Option<Button>,
    pub(super) inst_seg: Option<kit::SegmentedGroup<Option<LickInstrument>>>,
    pub(super) tag_chips_box: Option<gtk4::Box>,
    pub(super) unindexed_banner: Option<gtk4::Box>,
    pub(super) unindexed_lbl: Option<Label>,
    pub(super) error_lbl: Option<Label>,
    pub(super) rows_box: Option<gtk4::Box>,
    // Player chrome widgets swapped during Lick Mode (remaining strip/looper fields stay
    // on LickModeState until Batch 1's `build_player.rs` and `looper.rs` migrate in #254).
    pub(super) header_lick_box: Option<gtk4::Box>,
    pub(super) header_lick_title: Option<Label>,
    pub(super) header_return_btn: Option<Button>,
    pub(super) info_strip: Option<gtk4::Box>,
    pub(super) info_meta_box: Option<gtk4::Box>,
    pub(super) strip_set_a_btn: Option<Button>,
    pub(super) strip_set_b_btn: Option<Button>,
    pub(super) strip_clear_ab_btn: Option<Button>,
    pub(super) looper_hint_lbl: Option<Label>,
}

pub(super) struct LickModeState {
    pub(super) licks_dir: PathBuf,
    pub(super) licks_json_path: PathBuf,
    pub(super) reconcile: ReconcileReport,
    pub(super) filter: LickFilter,
    pub(super) sort: LickSort,
    pub(super) tab: prefs::PracticeHubTab,
    pub(super) expanded_edit_id: Option<String>,
    pub(super) error_msg: Option<String>,
    pub(super) decoder: Arc<dyn AudioCodec>,
    pub(super) preview_emit: Option<LickPreviewEmit>,
    pub(super) active_lick: Option<Lick>,
    pub(super) saved_song_mode_before_lick: Option<String>,
    pub(super) ephemeral_loop_draft: LickEphemeralLoopDraft,
}

impl LickModeState {
    pub(super) fn new(_playback: Arc<dyn AudioPlayback>) -> (Self, LickCatalog) {
        let licks_dir = crate::util::licks_dir_path();
        let licks_json_path = crate::util::licks_file_path();
        let decoder: Arc<dyn AudioCodec> = Arc::new(SystemAudioCodec);
        let (catalog, error_msg) = match load_lick_catalog(&licks_json_path) {
            Ok(c) => (c, None),
            Err(e) => {
                eprintln!("lick_library: {e}");
                (LickCatalog::default(), Some(e))
            }
        };
        let reconcile = reconcile_licks_dir(&licks_dir, &catalog);
        (
            Self {
                licks_dir,
                licks_json_path,
                reconcile,
                filter: LickFilter::default(),
                sort: LickSort::default(),
                tab: prefs::PracticeHubTab::default(),
                expanded_edit_id: None,
                error_msg,
                decoder,
                preview_emit: None,
                active_lick: None,
                saved_song_mode_before_lick: None,
                ephemeral_loop_draft: LickEphemeralLoopDraft::default(),
            },
            catalog,
        )
    }

    pub(super) fn in_lick_mode(&self) -> bool {
        self.active_lick.is_some()
    }

    pub(super) fn reload_from_disk(&mut self, catalog: &mut LickCatalog) {
        match load_lick_catalog(&self.licks_json_path) {
            Ok(c) => {
                *catalog = c;
                self.error_msg = None;
            }
            Err(e) => {
                eprintln!("lick_library: {e}");
                self.error_msg = Some(e);
            }
        }
        self.reconcile = reconcile_licks_dir(&self.licks_dir, catalog);
    }

    pub(super) fn set_error(&mut self, msg: Option<String>) {
        if let Some(ref m) = msg {
            eprintln!("lick_library: {m}");
        }
        self.error_msg = msg;
        if let Some(sw) = shell::ui_widgets()
            && let Some(ref lbl) = sw.licks.borrow().error_lbl
        {
            if let Some(ref m) = self.error_msg {
                lbl.set_text(m);
                lbl.set_visible(true);
            } else {
                lbl.set_text("");
                lbl.set_visible(false);
            }
        }
    }
}

pub(super) fn refresh_practice_hub_btn(a: &App) {
    let Some(sw) = shell::ui_widgets() else {
        return;
    };
    let w = sw.licks.borrow();
    let Some(ref btn) = w.hub_btn else {
        return;
    };
    let active = a.core.dropdowns.is_pinned(OverlayId::PracticeHub)
        || RoutinesUiState::active_routine_progress(&a.core.session_mgr).is_some();
    kit::set_state(btn, kit::UiState::Active, active);
    if let Some(ref ic) = w.hub_icon {
        ic.set_active(active);
    }
}

pub(super) fn build_practice_hub_btn(app: &Rc<RefCell<App>>) -> (Button, kit::IconView) {
    let ctx = app.borrow().kit_ctx();
    let ib = kit::icon_btn(
        crate::icons::UiIcon::PracticeHub,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Practice Hub",
            shortcut: None,
            body: Some("Practice Routines & Lick Library"),
        },
        &ctx,
    );
    ib.button.set_valign(Align::Center);
    ib.button.set_focusable(false);
    ib.button.set_focus_on_click(false);
    let app_c = app.clone();
    ib.button.connect_clicked(move |_| {
        click_toggle_toolbar_dropdown(&app_c, OverlayId::PracticeHub);
    });
    (ib.button, ib.icon)
}

pub(super) fn build_practice_hub_drawer(app: &Rc<RefCell<App>>, anchor_btn: &Button) -> gtk4::Box {
    let ctx = app.borrow().kit_ctx();
    let initial_tab = app.borrow().licks.tab;

    let body = gtk4::Box::new(Orientation::Vertical, 6);

    // Routines CRUD pane
    let routines_pane = build_routines_pane(app);
    body.append(&routines_pane);

    // Licks pane
    let licks_pane = gtk4::Box::new(Orientation::Vertical, 6);

    // Top row: Search + favorites + Sort toggle + [+] local file import
    let top_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let search = Entry::new();
    search.set_placeholder_text(Some("Search title, key, tag, preset..."));
    kit::add_class(&search, kit::UiClass::Input);
    search.set_hexpand(true);
    let app_s = app.clone();
    search.connect_changed(move |ent| {
        app_s.borrow_mut().licks.filter.search = ent.text().to_string();
        rebuild_lick_rows(&app_s);
    });

    let fav_ib = kit::icon_btn(
        crate::icons::UiIcon::Star { filled: false },
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Favorites",
            shortcut: None,
            body: Some("Show starred licks only"),
        },
        &ctx,
    );
    fav_ib.button.set_focusable(false);
    fav_ib.button.set_focus_on_click(false);
    let app_f = app.clone();
    fav_ib.button.connect_clicked(move |_| {
        {
            let mut a = app_f.borrow_mut();
            a.licks.filter.favorites_only = !a.licks.filter.favorites_only;
        }
        rebuild_lick_rows(&app_f);
    });

    let sort_btn = kit::action_btn(
        "Newest",
        None,
        kit::ButtonVariant::Pill,
        Some(kit::HelpSpec {
            title: "Sort order",
            shortcut: None,
            body: Some("Cycle Newest, Title, and BPM"),
        }),
        &ctx,
    );
    sort_btn.set_focusable(false);
    sort_btn.set_focus_on_click(false);
    let app_so = app.clone();
    sort_btn.connect_clicked(move |_| {
        {
            let mut a = app_so.borrow_mut();
            a.licks.sort = a.licks.sort.next();
        }
        rebuild_lick_rows(&app_so);
    });

    let add_ib = kit::icon_btn(
        crate::icons::UiIcon::Plus,
        kit::ButtonVariant::Primary,
        kit::HelpSpec {
            title: "Import lick",
            shortcut: None,
            body: Some("Import an audio file as a lick"),
        },
        &ctx,
    );
    add_ib.button.set_focusable(false);
    add_ib.button.set_focus_on_click(false);
    let app_im = app.clone();
    add_ib
        .button
        .connect_clicked(move |_| open_import_lick_dialog(&app_im));

    top_row.append(&search);
    top_row.append(&fav_ib.button);
    top_row.append(&sort_btn);
    top_row.append(&add_ib.button);
    licks_pane.append(&top_row);

    // Filter row: All | Bass | Guitar + scrollable #tag chips
    let filter_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let app_i = app.clone();
    let inst_seg = kit::segmented_group(
        &[
            (None, "All", None),
            (Some(LickInstrument::Bass), "Bass", None),
            (Some(LickInstrument::Guitar), "Guitar", None),
        ],
        None,
        &ctx,
        move |target| {
            app_i.borrow_mut().licks.filter.instrument = target;
            rebuild_lick_rows(&app_i);
        },
    );
    filter_row.append(&inst_seg.widget);

    let tag_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Automatic)
        .vscrollbar_policy(PolicyType::Never)
        .hexpand(true)
        .build();
    let tag_chips_box = gtk4::Box::new(Orientation::Horizontal, 3);
    tag_scroll.set_child(Some(&tag_chips_box));
    filter_row.append(&tag_scroll);
    licks_pane.append(&filter_row);

    // Conditional unindexed files banner
    let unindexed_banner = gtk4::Box::new(Orientation::Horizontal, 6);
    kit::add_class(&unindexed_banner, kit::UiClass::Banner);
    kit::set_tone(&unindexed_banner, kit::Tone::Warn);
    unindexed_banner.set_visible(false);
    let unindexed_lbl = Label::builder().label("").xalign(0.0).hexpand(true).build();
    kit::add_class(&unindexed_lbl, kit::UiClass::TextBody);
    let import_unindexed_btn =
        kit::action_btn("Import", None, kit::ButtonVariant::Primary, None, &ctx);
    import_unindexed_btn.set_focusable(false);
    import_unindexed_btn.set_focus_on_click(false);
    let app_ui = app.clone();
    import_unindexed_btn.connect_clicked(move |_| {
        let res = {
            let mut a = app_ui.borrow_mut();
            let files = a.licks.reconcile.unindexed_files.clone();
            let dir = a.licks.licks_dir.clone();
            let json = a.licks.licks_json_path.clone();
            let dec = a.licks.decoder.clone();
            let r =
                import_unindexed_files(&dir, &json, &mut a.core.lick_catalog, &files, dec.as_ref());
            if r.is_ok() {
                a.licks.reconcile = reconcile_licks_dir(&dir, &a.core.lick_catalog);
                a.licks.set_error(None);
            }
            r
        };
        if let Err(e) = res {
            app_ui.borrow_mut().licks.set_error(Some(e));
        }
        rebuild_lick_rows(&app_ui);
    });
    unindexed_banner.append(&unindexed_lbl);
    unindexed_banner.append(&import_unindexed_btn);
    licks_pane.append(&unindexed_banner);

    // Inline error label
    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&error_lbl, kit::UiClass::Banner);
    kit::set_tone(&error_lbl, kit::Tone::Danger);
    error_lbl.set_visible(false);
    licks_pane.append(&error_lbl);

    // Lick rows container (scrolling owned by parent SheetFrame)
    let rows_box = gtk4::Box::new(Orientation::Vertical, 5);
    licks_pane.append(&rows_box);
    body.append(&licks_pane);

    let sheet = kit::SheetFrame::new("Practice", &body, &ctx);
    sheet.set_max_content_height(460);
    sheet.root.set_visible(false);

    let app_tab = app.clone();
    let seg = kit::segmented_group(
        &[
            (prefs::PracticeHubTab::Routines, "Routines", None),
            (prefs::PracticeHubTab::Licks, "Licks", None),
        ],
        initial_tab,
        &ctx,
        move |next_tab| {
            pop_practice_hub_push_views(&app_tab);
            let deferred = {
                let mut a = app_tab.borrow_mut();
                a.licks.tab = next_tab;
                if next_tab == prefs::PracticeHubTab::Routines {
                    let outcome =
                        dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
                    Some(apply_dirty_ui_borrowed(&mut a, &outcome))
                } else {
                    None
                }
            };
            if let Some(d) = deferred {
                run_deferred_ui_actions(&app_tab, d);
            }
            schedule_prefs_save(&app_tab, false);
            sync_practice_hub_tabs(&app_tab.borrow());
            match next_tab {
                prefs::PracticeHubTab::Routines => rebuild_routines_pane(&app_tab),
                prefs::PracticeHubTab::Licks => rebuild_lick_rows(&app_tab),
            }
        },
    );
    sheet.action_slot.append(&seg.widget);

    let app_cl = app.clone();
    sheet.set_close_handler(move || {
        set_toolbar_dropdown_open(&app_cl, OverlayId::PracticeHub, false);
    });

    let drawer = sheet.root.clone();
    if let Some(sw) = shell::ui_widgets() {
        let mut w = sw.licks.borrow_mut();
        w.hub_sheet = Some(sheet);
        w.tab_seg = Some(seg);
        w.routines_pane = Some(routines_pane);
        w.licks_pane = Some(licks_pane);
        w.search_entry = Some(search);
        w.fav_chip_btn = Some(fav_ib.button);
        w.fav_chip_icon = Some(fav_ib.icon);
        w.sort_btn = Some(sort_btn);
        w.inst_seg = Some(inst_seg);
        w.tag_chips_box = Some(tag_chips_box);
        w.unindexed_banner = Some(unindexed_banner);
        w.unindexed_lbl = Some(unindexed_lbl);
        w.error_lbl = Some(error_lbl);
        w.rows_box = Some(rows_box);
    }

    sync_practice_hub_tabs(&app.borrow());
    wire_toolbar_dropdown_motion(app, OverlayId::PracticeHub, anchor_btn, &drawer);
    drawer
}

fn sync_practice_hub_tabs(a: &App) {
    let tab = a.licks.tab;
    let is_licks = tab == prefs::PracticeHubTab::Licks;
    if let Some(sw) = shell::ui_widgets() {
        let w = sw.licks.borrow();
        if let Some(ref seg) = w.tab_seg
            && seg.active() != tab
        {
            seg.set_active(tab);
        }
        if let Some(ref p) = w.routines_pane {
            p.set_visible(!is_licks);
        }
        if let Some(ref p) = w.licks_pane {
            p.set_visible(is_licks);
        }
    }
}

pub(super) fn on_practice_hub_open(app: &Rc<RefCell<App>>) {
    let tab = {
        let mut a = app.borrow_mut();
        let App { core, licks, .. } = &mut *a;
        licks.reload_from_disk(&mut core.lick_catalog);
        sync_practice_hub_tabs(&a);
        a.licks.tab
    };
    match tab {
        prefs::PracticeHubTab::Routines => rebuild_routines_pane(app),
        prefs::PracticeHubTab::Licks => rebuild_lick_rows(app),
    }
}

pub(super) fn on_practice_hub_close(app: &Rc<RefCell<App>>) {
    pop_practice_hub_push_views(app);
    let _ = dispatch_playback(app, PlaybackIntent::StopLickPreview);
}

pub(super) fn handle_lick_preview_event(app: &Rc<RefCell<App>>, ev: LickPreviewEvent) {
    let deferred = match ev {
        LickPreviewEvent::Finished { seq, .. } => {
            let mut a = app.borrow_mut();
            a.core
                .playback
                .engines_mut()
                .lick_preview
                .clear_if_finished(seq);
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::LickPreviewEnded);
            apply_dirty_ui_borrowed(&mut a, &outcome)
        }
        LickPreviewEvent::Error { seq, message, .. } => {
            let mut a = app.borrow_mut();
            a.core
                .playback
                .engines_mut()
                .lick_preview
                .clear_if_finished(seq);
            a.licks
                .set_error(Some(format!("Preview failed: {message}")));
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::LickPreviewEnded);
            apply_dirty_ui_borrowed(&mut a, &outcome)
        }
    };
    run_deferred_ui_actions(app, deferred);
    rebuild_lick_rows(app);
}

fn open_import_lick_dialog(app: &Rc<RefCell<App>>) {
    let win = shell::try_ui_shell()
        .expect("UiShell installed")
        .win
        .clone();
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some("Audio files (flac, wav, mp3, ogg, m4a, opus)"));
    for ext in SUPPORTED_AUDIO_EXTENSIONS {
        filter.add_pattern(&format!("*.{ext}"));
        filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);
    let dialog = gtk4::FileDialog::builder()
        .title("Import Audio File as Lick")
        .filters(&filters)
        .default_filter(&filter)
        .build();
    let app_d = app.clone();
    dialog.open(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else {
            return;
        };
        let Some(src_path) = file.path() else {
            return;
        };
        let result = {
            let mut a = app_d.borrow_mut();
            let dir = a.licks.licks_dir.clone();
            let json = a.licks.licks_json_path.clone();
            let dec = a.licks.decoder.clone();
            let r = import_local_lick(
                &dir,
                &json,
                &mut a.core.lick_catalog,
                &src_path,
                dec.as_ref(),
            );
            if r.is_ok() {
                a.licks.reconcile = reconcile_licks_dir(&dir, &a.core.lick_catalog);
                a.licks.set_error(None);
            }
            r
        };
        match result {
            Ok(lick) => {
                app_d.borrow_mut().licks.expanded_edit_id = Some(lick.id);
                rebuild_lick_rows(&app_d);
            }
            Err(e) => {
                app_d.borrow_mut().licks.set_error(Some(e));
            }
        }
    });
}

fn toggle_preview_lick(app: &Rc<RefCell<App>>, lick: &Lick) {
    let was_same = app.borrow().lick_preview().active_lick_id() == Some(lick.id.as_str());
    if was_same {
        let _ = dispatch_playback(app, PlaybackIntent::StopLickPreview);
        rebuild_lick_rows(app);
        return;
    }

    // Arbitrate exclusively through PlaybackRuntime (stops Mpv, Count-In,
    // metronome, Practice, Recording, and Recall audition).
    let (deferred, err) = {
        let mut a = app.borrow_mut();
        let path = a.licks.licks_dir.join(&lick.file);
        let emit = a.licks.preview_emit.clone();
        let outcome = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StartLickPreview(crate::playback_coordinator::LickPreviewRequest {
                lick_id: lick.id.clone(),
                path,
                emit: Arc::new(move |ev| {
                    if let Some(ref e) = emit {
                        e(ev);
                    }
                }),
            }),
        );
        if outcome.error.is_none() {
            a.licks.set_error(None);
        }
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        (deferred, outcome.error)
    };
    run_deferred_ui_actions(app, deferred);
    if let Some(e) = err {
        app.borrow_mut()
            .licks
            .set_error(Some(format!("Preview failed: {e}")));
    }
    rebuild_lick_rows(app);
}

fn execute_delete_lick(app: &Rc<RefCell<App>>, lick_id: &str) {
    let (res, deferred) = {
        let mut a = app.borrow_mut();
        let deferred = if a.lick_preview().active_lick_id() == Some(lick_id) {
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
            Some(apply_dirty_ui_borrowed(&mut a, &outcome))
        } else {
            None
        };
        let dir = a.licks.licks_dir.clone();
        let json = a.licks.licks_json_path.clone();
        let r = delete_lick(&dir, &json, &mut a.core.lick_catalog, lick_id);
        if r.is_ok() {
            a.licks.reconcile = reconcile_licks_dir(&dir, &a.core.lick_catalog);
            if a.licks.expanded_edit_id.as_deref() == Some(lick_id) {
                a.licks.expanded_edit_id = None;
            }
            a.licks.set_error(None);
        }
        (r, deferred)
    };
    if let Some(d) = deferred {
        run_deferred_ui_actions(app, d);
    }
    if let Err(e) = res {
        app.borrow_mut().licks.set_error(Some(e));
    }
    rebuild_lick_rows(app);
}

pub(super) fn rebuild_lick_rows(app: &Rc<RefCell<App>>) {
    let (
        ctx,
        views,
        all_tags,
        active_preview_id,
        expanded_id,
        fav_on,
        sort_lbl,
        inst,
        unindexed_count,
        err_msg,
        song_titles,
    ) = {
        let a = app.borrow();
        let mut song_titles = std::collections::HashMap::new();
        for s in a.core.catalog.list_repertoire_songs() {
            song_titles.insert(s.slug, s.title);
        }
        let views = filter_and_sort_licks(
            &a.core.lick_catalog,
            &a.licks.reconcile.missing_ids,
            &a.licks.filter,
            a.licks.sort,
            &song_titles,
        );
        let tags = collect_catalog_tags(&a.core.lick_catalog);
        (
            a.kit_ctx(),
            views,
            tags,
            a.lick_preview().active_lick_id().map(|s| s.to_string()),
            a.licks.expanded_edit_id.clone(),
            a.licks.filter.favorites_only,
            a.licks.sort.label(),
            a.licks.filter.instrument,
            a.licks.reconcile.unindexed_files.len(),
            a.licks.error_msg.clone(),
            song_titles,
        )
    };

    // Refresh filter chips & banners
    let (rows_box, tag_chips_box) = {
        let Some(sw) = shell::ui_widgets() else {
            return;
        };
        let w = sw.licks.borrow();
        if let Some(ref b) = w.fav_chip_btn {
            kit::set_state(b, kit::UiState::Active, fav_on);
        }
        if let Some(ref ic) = w.fav_chip_icon {
            ic.set_icon(crate::icons::UiIcon::Star { filled: fav_on });
            ic.set_active(fav_on);
        }
        if let Some(ref b) = w.sort_btn {
            kit::set_button_label(b, sort_lbl);
        }
        if let Some(ref seg) = w.inst_seg
            && seg.active() != inst
        {
            seg.set_active(inst);
        }
        if let (Some(banner), Some(lbl)) = (&w.unindexed_banner, &w.unindexed_lbl) {
            if unindexed_count > 0 {
                lbl.set_text(&format!(
                    "{unindexed_count} unindexed file(s) in licks/ — Import"
                ));
                banner.set_visible(true);
            } else {
                banner.set_visible(false);
            }
        }
        if let Some(ref lbl) = w.error_lbl {
            if let Some(m) = err_msg.as_deref() {
                lbl.set_text(m);
                lbl.set_visible(true);
            } else {
                lbl.set_visible(false);
            }
        }
        (w.rows_box.clone(), w.tag_chips_box.clone())
    };

    if let Some(tbox) = tag_chips_box {
        clear_box(&tbox);
        let active_tag = app.borrow().licks.filter.tag.clone();
        for tag in all_tags {
            let b = kit::action_btn(
                &format!("#{tag}"),
                None,
                kit::ButtonVariant::Pill,
                None,
                &ctx,
            );
            kit::set_state(
                &b,
                kit::UiState::Active,
                active_tag.as_deref() == Some(tag.as_str()),
            );
            b.set_focusable(false);
            b.set_focus_on_click(false);
            let app_t = app.clone();
            let t_s = tag.clone();
            b.connect_clicked(move |_| {
                {
                    let mut a = app_t.borrow_mut();
                    if a.licks.filter.tag.as_deref() == Some(t_s.as_str()) {
                        a.licks.filter.tag = None;
                    } else {
                        a.licks.filter.tag = Some(t_s.clone());
                    }
                }
                rebuild_lick_rows(&app_t);
            });
            tbox.append(&b);
        }
    }

    let Some(rows_box) = rows_box else {
        return;
    };
    clear_box(&rows_box);

    if views.is_empty() {
        let empty = Label::builder()
            .label("No licks match. Click + to import an audio file.")
            .xalign(0.5)
            .wrap(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        kit::add_class(&empty, kit::UiClass::TextMuted);
        rows_box.append(&empty);
        return;
    }

    for view in views {
        let lick = view.lick;
        let missing = view.missing_file;
        let is_previewing = active_preview_id.as_deref() == Some(lick.id.as_str());
        let is_editing = expanded_id.as_deref() == Some(lick.id.as_str());

        let card = gtk4::Box::new(Orientation::Vertical, 4);
        kit::add_class(&card, kit::UiClass::Card);

        // Header line: Title (loads in Player) + icon actions + inline confirm delete
        let hdr = gtk4::Box::new(Orientation::Horizontal, 4);
        let title_action = lick_title_action(missing);
        let title_btn = kit::action_btn(
            &lick.title,
            None,
            kit::ButtonVariant::Ghost,
            Some(kit::HelpSpec {
                title: if missing {
                    "Audio file missing"
                } else {
                    "Load lick"
                },
                shortcut: None,
                body: if missing {
                    None
                } else {
                    Some("Loads this lick in the Player")
                },
            }),
            &ctx,
        );
        title_btn.set_hexpand(true);
        title_btn.set_sensitive(title_action == LickTitleAction::LoadInPlayer);
        title_btn.set_focusable(false);
        title_btn.set_focus_on_click(false);
        if let Some(ch) = title_btn.child().and_then(|c| c.downcast::<Label>().ok()) {
            ch.set_xalign(0.0);
            ch.set_hexpand(true);
            ch.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        }
        let app_tb = app.clone();
        let lick_tb = lick.clone();
        title_btn.connect_clicked(move |_| {
            if lick_title_action(missing) == LickTitleAction::LoadInPlayer {
                enter_lick_mode(&app_tb, &lick_tb);
            }
        });
        hdr.append(&title_btn);

        let fav_ib = kit::icon_btn(
            crate::icons::UiIcon::Star {
                filled: lick.favorite,
            },
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Favorite",
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        fav_ib.set_active(lick.favorite);
        fav_ib.button.set_focusable(false);
        fav_ib.button.set_focus_on_click(false);
        let app_fv = app.clone();
        let lid_fv = lick.id.clone();
        fav_ib.button.connect_clicked(move |_| {
            let res = {
                let mut a = app_fv.borrow_mut();
                let json = a.licks.licks_json_path.clone();
                toggle_lick_favorite(&json, &mut a.core.lick_catalog, &lid_fv)
            };
            if let Err(e) = res {
                app_fv.borrow_mut().licks.set_error(Some(e));
            }
            rebuild_lick_rows(&app_fv);
        });
        hdr.append(&fav_ib.button);

        let prev_ib = kit::icon_btn(
            crate::icons::UiIcon::Play {
                playing: is_previewing,
            },
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: if missing {
                    "Audio file missing"
                } else if is_previewing {
                    "Stop preview"
                } else {
                    "Preview lick"
                },
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        prev_ib.set_active(is_previewing);
        prev_ib.button.set_sensitive(!missing);
        prev_ib.button.set_focusable(false);
        prev_ib.button.set_focus_on_click(false);
        let app_pv = app.clone();
        let lick_pv = lick.clone();
        prev_ib
            .button
            .connect_clicked(move |_| toggle_preview_lick(&app_pv, &lick_pv));
        hdr.append(&prev_ib.button);

        let edit_ib = kit::icon_btn(
            crate::icons::UiIcon::Edit,
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: "Edit metadata",
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        edit_ib.set_active(is_editing);
        edit_ib.button.set_focusable(false);
        edit_ib.button.set_focus_on_click(false);
        let app_ed = app.clone();
        let lid_ed = lick.id.clone();
        edit_ib.button.connect_clicked(move |_| {
            {
                let mut a = app_ed.borrow_mut();
                if a.licks.expanded_edit_id.as_deref() == Some(lid_ed.as_str()) {
                    a.licks.expanded_edit_id = None;
                } else {
                    a.licks.expanded_edit_id = Some(lid_ed.clone());
                }
            }
            rebuild_lick_rows(&app_ed);
        });
        hdr.append(&edit_ib.button);

        let app_dl = app.clone();
        let lid_dl = lick.id.clone();
        let del_cb = kit::confirm_btn(
            "Delete",
            "Confirm?",
            None,
            Some(kit::HelpSpec {
                title: "Delete lick",
                shortcut: None,
                body: Some("Removes the lick and its audio file"),
            }),
            &ctx,
            move || execute_delete_lick(&app_dl, &lid_dl),
        );
        del_cb.button.set_focusable(false);
        del_cb.button.set_focus_on_click(false);
        hdr.append(&del_cb.button);

        card.append(&hdr);

        // Wrapping metadata pills (FlowBox prevents horizontal stretch past 440px)
        let meta = gtk4::FlowBox::new();
        meta.set_selection_mode(gtk4::SelectionMode::None);
        meta.set_row_spacing(4);
        meta.set_column_spacing(4);
        meta.set_homogeneous(false);
        meta.set_max_children_per_line(12);
        meta.set_can_focus(false);
        let append_meta = |w: &Label| {
            meta.insert(w, -1);
            if let Some(child) = w
                .parent()
                .and_then(|p| p.downcast::<gtk4::FlowBoxChild>().ok())
            {
                child.set_focusable(false);
            }
        };
        if let Some(inst) = lick.instrument {
            let b = kit::pill_label(inst.label(), kit::Tone::Neutral, None, &ctx);
            append_meta(&b);
        }
        if missing {
            let b = kit::pill_label("Missing file", kit::Tone::Danger, None, &ctx);
            append_meta(&b);
        } else {
            let b = Label::builder()
                .label(format!("{:.1}s", lick.duration_s))
                .build();
            kit::add_class(&b, kit::UiClass::TextMono);
            kit::add_class(&b, kit::UiClass::TextMuted);
            append_meta(&b);
        }
        if let Some(ref t) = lick.tuning {
            let l = kit::pill_label(t, kit::Tone::Neutral, None, &ctx);
            append_meta(&l);
        }
        if let Some(ref k) = lick.key {
            let l = kit::pill_label(k, kit::Tone::Neutral, None, &ctx);
            append_meta(&l);
        }
        if let Some(bpm) = lick.bpm {
            let l = kit::pill_label(&format!("{bpm} BPM"), kit::Tone::Neutral, None, &ctx);
            append_meta(&l);
        }
        if let Some(ref pn) = lick.preset_name {
            let l = kit::pill_label(pn, kit::Tone::Accent, None, &ctx);
            append_meta(&l);
        }
        for tag in &lick.tags {
            let l = Label::builder().label(format!("#{tag}")).build();
            kit::add_class(&l, kit::UiClass::TextMicro);
            kit::add_class(&l, kit::UiClass::TextMuted);
            append_meta(&l);
        }
        card.append(&meta);

        // Inline accordion edit panel
        if is_editing {
            card.append(&build_inline_editor(app, &ctx, &lick, &song_titles));
        }

        rows_box.append(&card);
    }
}

fn build_inline_editor(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
    lick: &Lick,
    song_titles: &std::collections::HashMap<String, String>,
) -> gtk4::Box {
    let ed = gtk4::Box::new(Orientation::Vertical, 5);
    kit::add_class(&ed, kit::UiClass::Accordion);

    let title_ent = Entry::builder()
        .text(&lick.title)
        .placeholder_text("Title")
        .build();
    kit::add_class(&title_ent, kit::UiClass::Input);
    ed.append(&title_ent);

    let inst_state = Rc::new(Cell::new(lick.instrument));
    let inst_st_c = inst_state.clone();
    let inst_seg = kit::segmented_group(
        &[
            (None, "Unset", None),
            (Some(LickInstrument::Bass), "Bass", None),
            (Some(LickInstrument::Guitar), "Guitar", None),
        ],
        lick.instrument,
        ctx,
        move |v| {
            inst_st_c.set(v);
        },
    );
    ed.append(&inst_seg.widget);

    let meta_grid = gtk4::Box::new(Orientation::Horizontal, 4);
    let tuning_ent = Entry::builder()
        .text(lick.tuning.as_deref().unwrap_or(""))
        .placeholder_text("Tuning")
        .hexpand(true)
        .build();
    kit::add_class(&tuning_ent, kit::UiClass::Input);
    let key_ent = Entry::builder()
        .text(lick.key.as_deref().unwrap_or(""))
        .placeholder_text("Key")
        .width_chars(6)
        .build();
    kit::add_class(&key_ent, kit::UiClass::Input);
    let bpm_ent = Entry::builder()
        .text(lick.bpm.map(|b| b.to_string()).unwrap_or_default())
        .placeholder_text("BPM")
        .width_chars(5)
        .build();
    kit::add_class(&bpm_ent, kit::UiClass::Input);
    meta_grid.append(&tuning_ent);
    meta_grid.append(&key_ent);
    meta_grid.append(&bpm_ent);
    ed.append(&meta_grid);

    let tags_ent = Entry::builder()
        .text(lick.tags.join(", "))
        .placeholder_text("Tags (comma separated)")
        .build();
    kit::add_class(&tags_ent, kit::UiClass::Input);
    ed.append(&tags_ent);

    let notes_ent = Entry::builder()
        .text(&lick.notes)
        .placeholder_text("Notes")
        .build();
    kit::add_class(&notes_ent, kit::UiClass::Input);
    ed.append(&notes_ent);

    // Preset & Song link chips
    let preset_state = Rc::new(RefCell::new((
        lick.preset_uuid.clone(),
        lick.preset_name.clone(),
    )));
    let song_state = Rc::new(RefCell::new(lick.song_slug.clone()));

    let links_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let preset_lbl = Label::builder()
        .label(
            lick.preset_name
                .as_deref()
                .map(|n| format!("Preset: {n}"))
                .unwrap_or_else(|| "Preset: none".to_string()),
        )
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .hexpand(true)
        .build();
    kit::add_class(&preset_lbl, kit::UiClass::TextMuted);
    kit::add_class(&preset_lbl, kit::UiClass::TextMicro);
    let link_preset_btn =
        kit::action_btn("Link current", None, kit::ButtonVariant::Pill, None, ctx);
    link_preset_btn.set_focusable(false);
    link_preset_btn.set_focus_on_click(false);
    let app_lp = app.clone();
    let ps_lp = preset_state.clone();
    let pl_lp = preset_lbl.clone();
    link_preset_btn.connect_clicked(move |_| {
        let cur = {
            let a = app_lp.borrow();
            match a.core.setup_session.active_setup() {
                ActiveSetup::StandalonePreset { uuid, name, .. } => {
                    Some((uuid.clone(), name.clone()))
                }
                ActiveSetup::PresetSet { set: ps, .. } => ps
                    .member_uuids
                    .first()
                    .map(|u| (u.clone(), ps.label.clone())),
                ActiveSetup::NoPreset => None,
            }
        };
        if let Some((u, n)) = cur {
            pl_lp.set_text(&format!("Preset: {n}"));
            *ps_lp.borrow_mut() = (Some(u), Some(n));
        }
    });
    let clear_preset_ib = kit::icon_btn(
        crate::icons::UiIcon::Close,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Clear preset link",
            shortcut: None,
            body: None,
        },
        ctx,
    );
    clear_preset_ib.button.set_focusable(false);
    clear_preset_ib.button.set_focus_on_click(false);
    let ps_cp = preset_state.clone();
    let pl_cp = preset_lbl.clone();
    clear_preset_ib.button.connect_clicked(move |_| {
        *ps_cp.borrow_mut() = (None, None);
        pl_cp.set_text("Preset: none");
    });
    links_row.append(&preset_lbl);
    links_row.append(&link_preset_btn);
    links_row.append(&clear_preset_ib.button);
    ed.append(&links_row);

    let song_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let song_lbl = Label::builder()
        .label(
            lick.song_slug
                .as_deref()
                .map(|slug| {
                    let title = song_titles.get(slug).map(String::as_str).unwrap_or(slug);
                    format!("Song: {title}")
                })
                .unwrap_or_else(|| "Song: none".to_string()),
        )
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .hexpand(true)
        .build();
    kit::add_class(&song_lbl, kit::UiClass::TextMuted);
    kit::add_class(&song_lbl, kit::UiClass::TextMicro);
    let link_song_btn = kit::action_btn("Link current", None, kit::ButtonVariant::Pill, None, ctx);
    link_song_btn.set_focusable(false);
    link_song_btn.set_focus_on_click(false);
    let app_ls = app.clone();
    let ss_ls = song_state.clone();
    let sl_ls = song_lbl.clone();
    link_song_btn.connect_clicked(move |_| {
        let cur = {
            let a = app_ls.borrow();
            a.core
                .setup_session
                .song()
                .map(|s| (s.slug.clone(), s.title.clone()))
        };
        if let Some((slug, title)) = cur {
            sl_ls.set_text(&format!("Song: {title}"));
            *ss_ls.borrow_mut() = Some(slug);
        }
    });
    let clear_song_ib = kit::icon_btn(
        crate::icons::UiIcon::Close,
        kit::ButtonVariant::FlatIcon,
        kit::HelpSpec {
            title: "Clear song link",
            shortcut: None,
            body: None,
        },
        ctx,
    );
    clear_song_ib.button.set_focusable(false);
    clear_song_ib.button.set_focus_on_click(false);
    let ss_cs = song_state.clone();
    let sl_cs = song_lbl.clone();
    clear_song_ib.button.connect_clicked(move |_| {
        *ss_cs.borrow_mut() = None;
        sl_cs.set_text("Song: none");
    });
    song_row.append(&song_lbl);
    song_row.append(&link_song_btn);
    song_row.append(&clear_song_ib.button);
    ed.append(&song_row);

    // Save / Cancel row
    let actions = gtk4::Box::new(Orientation::Horizontal, 6);
    actions.set_halign(Align::End);
    let cancel_btn = kit::action_btn("Cancel", None, kit::ButtonVariant::Ghost, None, ctx);
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    let app_cn = app.clone();
    cancel_btn.connect_clicked(move |_| {
        app_cn.borrow_mut().licks.expanded_edit_id = None;
        rebuild_lick_rows(&app_cn);
    });

    let save_btn = kit::action_btn("Save", None, kit::ButtonVariant::Primary, None, ctx);
    save_btn.set_focusable(false);
    save_btn.set_focus_on_click(false);
    let app_sv = app.clone();
    let lid_sv = lick.id.clone();
    let fav_sv = lick.favorite;
    save_btn.connect_clicked(move |_| {
        let bpm = bpm_ent.text().trim().parse::<u16>().ok().filter(|&b| b > 0);
        let (pu, pn) = preset_state.borrow().clone();
        let patch = LickMetadataPatch {
            title: title_ent.text().to_string(),
            instrument: inst_state.get(),
            tuning: Some(tuning_ent.text().to_string()),
            key: Some(key_ent.text().to_string()),
            bpm,
            tags: parse_tags_csv(&tags_ent.text()),
            notes: notes_ent.text().to_string(),
            favorite: fav_sv,
            preset_uuid: pu,
            preset_name: pn,
            song_slug: song_state.borrow().clone(),
        };
        let res = {
            let mut a = app_sv.borrow_mut();
            let json = a.licks.licks_json_path.clone();
            let r = update_lick_metadata(&json, &mut a.core.lick_catalog, &lid_sv, patch);
            if let Ok(ref updated) = r {
                a.licks.expanded_edit_id = None;
                a.licks.set_error(None);
                if a.licks
                    .active_lick
                    .as_ref()
                    .is_some_and(|l| l.id == updated.id)
                {
                    a.licks.active_lick = Some(updated.clone());
                    a.core.in_lick_mode = true;
                }
            }
            r
        };
        if let Err(e) = res {
            app_sv.borrow_mut().licks.set_error(Some(e));
        } else {
            apply_lick_mode_chrome(&mut app_sv.borrow_mut());
        }
        rebuild_lick_rows(&app_sv);
    });
    actions.append(&cancel_btn);
    actions.append(&save_btn);
    ed.append(&actions);
    ed
}

fn apply_lick_ab_command(app: &Rc<RefCell<App>>, cmd: LickAbCommand) {
    match cmd {
        LickAbCommand::MarkOnly(_) => {
            let a = app.borrow();
            refresh_lick_ab_controls(&a);
            update_loop_controls(&a);
            refresh_player_widgets(&a);
        }
        LickAbCommand::SetRange {
            start_s,
            end_s,
            seek,
        } => {
            let _ = dispatch_playback(
                app,
                PlaybackIntent::SetLickEphemeralLoop {
                    start_s,
                    end_s,
                    seek,
                },
            );
            refresh_lick_ab_controls(&app.borrow());
        }
        LickAbCommand::Clear => {
            // Preserve `ephemeral_loop_draft.mark_a` when clearing an old range because
            // the user placed A at/after the previous B to begin a new range.
            let _ = dispatch_playback(app, PlaybackIntent::ClearLickEphemeralLoop);
            refresh_lick_ab_controls(&app.borrow());
        }
        LickAbCommand::NoOp => {}
    }
}

pub(super) fn lick_set_loop_a(app: &Rc<RefCell<App>>) {
    let cmd = {
        let mut a = app.borrow_mut();
        if !a.licks.in_lick_mode() {
            return;
        }
        let pos = a.pb().position_s;
        let dur = a.pb().duration_s;
        let active = a.pb().loop_range;
        a.licks.ephemeral_loop_draft.set_a(pos, dur, active)
    };
    apply_lick_ab_command(app, cmd);
}

pub(super) fn lick_set_loop_b(app: &Rc<RefCell<App>>) {
    let cmd = {
        let mut a = app.borrow_mut();
        if !a.licks.in_lick_mode() {
            return;
        }
        let pos = a.pb().position_s;
        let dur = a.pb().duration_s;
        let active = a.pb().loop_range;
        a.licks.ephemeral_loop_draft.set_b(pos, dur, active)
    };
    apply_lick_ab_command(app, cmd);
}

pub(super) fn lick_clear_loop(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        if !a.licks.in_lick_mode() {
            return;
        }
        a.licks.ephemeral_loop_draft.clear();
    }
    let _ = dispatch_playback(app, PlaybackIntent::ClearLickEphemeralLoop);
    refresh_lick_ab_controls(&app.borrow());
}

pub(super) fn lick_nudge_ephemeral_loop(app: &Rc<RefCell<App>>, is_start: bool, delta_s: f64) {
    let cmd = {
        let mut a = app.borrow_mut();
        if !a.licks.in_lick_mode() {
            return;
        }
        let active = a.pb().loop_range;
        let dur = a.pb().duration_s;
        a.licks
            .ephemeral_loop_draft
            .nudge(active, is_start, delta_s, dur)
    };
    apply_lick_ab_command(app, cmd);
}

pub(super) fn refresh_lick_ab_controls(a: &App) {
    let in_lick = a.licks.in_lick_mode();
    let has_loop = a.pb().loop_range.is_some();
    let has_mark_a = a.licks.ephemeral_loop_draft.mark_a.is_some();
    let clear_enabled = has_loop || has_mark_a;

    if let Some(sw) = shell::ui_widgets() {
        let lw = sw.licks.borrow();
        for btn in lw.strip_set_a_btn.iter() {
            btn.set_sensitive(in_lick);
            kit::set_state(btn, kit::UiState::Active, has_mark_a);
        }
        for btn in lw.strip_set_b_btn.iter() {
            btn.set_sensitive(in_lick);
            kit::set_state(btn, kit::UiState::Active, has_loop);
        }
        for btn in lw.strip_clear_ab_btn.iter() {
            btn.set_sensitive(in_lick && clear_enabled);
        }

        if let Some(ref lbl) = lw.looper_hint_lbl {
            let text = if let Some((la, lb)) = a.pb().loop_range {
                format!(
                    "Session-only A–B: {} – {} ({:.2}s)",
                    fmt_time_cs(la),
                    fmt_time_cs(lb),
                    lb - la
                )
            } else if let Some(ma) = a.licks.ephemeral_loop_draft.mark_a {
                format!("A set at {} — move playhead & click Set B", fmt_time_cs(ma))
            } else {
                "Full-Lick repeat (session-only A–B)".to_string()
            };
            lbl.set_text(&text);
        }
    }
}

pub(super) fn enter_lick_mode(app: &Rc<RefCell<App>>, lick: &Lick) {
    let audio_path = {
        let a = app.borrow();
        a.licks.licks_dir.join(&lick.file)
    };
    if !audio_path.is_file() {
        app.borrow_mut()
            .licks
            .set_error(Some(format!("Missing audio file: {}", lick.file)));
        rebuild_lick_rows(app);
        return;
    }

    // Close PracticeHub popover & stop any active preview.
    set_toolbar_dropdown_open(app, OverlayId::PracticeHub, false);

    let (midi_to_send, teardown_follow, looper_open) = {
        let mut a = app.borrow_mut();

        let was_in_lick = a.licks.in_lick_mode();

        if !was_in_lick {
            a.licks.saved_song_mode_before_lick = Some(a.pb().mix_mode.clone());
        }

        // Capture return context & track BIAS FX 2 Preset divergence inside SetupSession.
        let all = BiasLibrary::global().list_presets();
        let playhead_s = a.pb().position_s;
        let target =
            a.core
                .setup_session
                .enter_lick_mode(&all, playhead_s, lick.preset_uuid.as_deref());

        // Route teardown through PlaybackRuntime so any active Count-In,
        // Practice Recording capture/review, or Recording Session engine is stopped
        // before loading the Lick (ADR 0003).
        let dur = lick.duration_s.max(0.1);
        let lick_slug = format!("lick:{}", lick.id);
        let outcome = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::EnterLickMode {
                lick_id: lick.id.clone(),
                duration_s: dur,
            },
        );

        a.licks.active_lick = Some(lick.clone());
        a.core.in_lick_mode = true;
        a.licks.ephemeral_loop_draft.clear();
        sync_timeline_waveform_borrowed(&mut a);

        // Load single audio file into MpvPlayer with full-Lick repeat enabled by default.
        let mut tracks = BTreeMap::new();
        tracks.insert("full".to_string(), audio_path.to_string_lossy().to_string());
        a.core
            .playback
            .engines_mut()
            .player
            .load_song(&lick_slug, tracks, dur);
        let clear_outcome =
            dispatch_playback_borrowed(&mut a, PlaybackIntent::ClearLickEphemeralLoop);
        let mut merged = outcome;
        merged.dirty |= clear_outcome.dirty;
        let deferred = apply_dirty_ui_borrowed(&mut a, &merged);

        (
            target,
            deferred,
            a.core.dropdowns.is_open(OverlayId::Looper),
        )
    };

    run_deferred_ui_actions(app, teardown_follow);

    if let Some(target) = midi_to_send {
        send_target(target);
    }

    {
        let mut a = app.borrow_mut();
        apply_lick_mode_chrome(&mut a);
        update_loop_controls(&a);
        refresh_player_widgets(&a);
    }
    if looper_open {
        rebuild_loop_rows(app);
        reposition_open_toolbar_dropdowns(&app.borrow());
    }
}

pub(super) fn exit_lick_mode_to_return_song(app: &Rc<RefCell<App>>) {
    let (saved_mode, stop_deferred) = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
        let stop_deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        let saved_mode = a.licks.saved_song_mode_before_lick.take();
        a.licks.active_lick = None;
        a.core.in_lick_mode = false;
        a.licks.ephemeral_loop_draft.clear();
        (saved_mode, stop_deferred)
    };
    run_deferred_ui_actions(app, stop_deferred);

    let (ctx, plan) = {
        let mut a = app.borrow_mut();
        let all_presets = BiasLibrary::global().list_presets();
        let mut ret_ctx = None;
        let plan = a.run_setup_transition(|session, catalog| {
            let (c, p) = session.exit_lick_mode(catalog, &all_presets, |uuid| {
                BiasLibrary::global().resolve_bias_scene(uuid)
            });
            ret_ctx = c;
            p
        });
        (ret_ctx, plan)
    };

    let Some(ctx) = ctx else {
        let mut a = app.borrow_mut();
        apply_lick_mode_chrome(&mut a);
        update_loop_controls(&a);
        refresh_player_widgets(&a);
        return;
    };

    let song_opt = plan
        .song_loaded
        .clone()
        .or_else(|| app.borrow().core.setup_session.song().cloned());

    let Some(song) = song_opt else {
        let mut a = app.borrow_mut();
        apply_lick_mode_chrome(&mut a);
        update_loop_controls(&a);
        refresh_player_widgets(&a);
        return;
    };

    let (follow, looper_open) = {
        let mut a = app.borrow_mut();
        let restored_mix = saved_mode
            .filter(|m| song.tracks.contains_key(m))
            .or_else(|| song.tracks.contains_key("full").then(|| "full".to_string()))
            .or_else(|| song.tracks.keys().next().cloned())
            .unwrap_or_else(|| "full".to_string());
        let clamped_pos = if song.duration > 0.0 && ctx.playhead_s.is_finite() {
            ctx.playhead_s.clamp(0.0, (song.duration - 0.1).max(0.0))
        } else {
            0.0
        };
        let tab_grid = if !song.loops.is_empty() {
            current_tab_beat_grid(&a)
        } else {
            None
        };
        let snapshot = SongSnapshot {
            slug: song.slug.clone(),
            duration_s: song.duration,
            available_mixes: ALL_TRACK_MODES
                .iter()
                .filter(|m| song.tracks.contains_key(**m))
                .map(|m| (*m).to_string())
                .collect(),
            scene_marker_times: a
                .core
                .setup_session
                .markers()
                .iter()
                .map(|m| m.time)
                .collect(),
            loops: song
                .loops
                .iter()
                .map(|l| {
                    let (start_s, end_s) =
                        metronome::resolve_saved_loop_bounds(l, tab_grid.as_ref());
                    LoopSpec {
                        id: l.id.clone(),
                        start_s,
                        end_s,
                    }
                })
                .collect(),
        };

        // Reload playable Audio Mix tracks even when SetupSession already held this same Song.
        a.core.playback.engines_mut().player.load_song(
            &song.slug,
            song.tracks.clone(),
            song.duration,
        );
        a.editing_loop_id = None;
        if let Some(sw) = shell::ui_widgets() {
            *sw.editing_loop_entry.borrow_mut() = None;
        }

        let outcome = a.core.playback.handle(PlaybackIntent::ExitLickMode {
            song: snapshot,
            mix_mode: restored_mix,
            position_s: clamped_pos,
        });
        let follow = apply_dirty_ui_borrowed(&mut a, &outcome);
        sync_timeline_waveform_borrowed(&mut a);
        if let Some(s) = shell::try_ui_shell() {
            s.edit.auto_btn.set_sensitive(plan.auto_btn_sensitive);
        }
        refresh_edit_set_bar(&a);
        refresh_play_metronome_beats(&a);
        apply_lick_mode_chrome(&mut a);
        (follow, a.core.dropdowns.is_open(OverlayId::Looper))
    };

    run_deferred_ui_actions(app, follow);
    if plan.rebuild_scene_semaphore {
        rebuild_scene_semaphore(app);
    }
    if let Some(target) = plan.midi_switch {
        send_target(target);
    }
    if looper_open || plan.rebuild_loop_rows {
        rebuild_loop_rows(app);
    }
    {
        let a = app.borrow();
        refresh_scene_btns(&a);
        update_loop_controls(&a);
        refresh_player_widgets(&a);
    }
}

/// Clear Lick Mode when user selects a Song from `[Song Title ▾]`.
pub(super) fn clear_lick_mode_state(a: &mut App) {
    a.dispatch_playback(PlaybackIntent::StopLickPreview);
    a.core.setup_session.clear_lick_mode();
    a.core.in_lick_mode = false;
    a.licks.active_lick = None;
    a.licks.ephemeral_loop_draft.clear();
    a.licks.saved_song_mode_before_lick = None;
    apply_lick_mode_chrome(a);
    update_loop_controls(a);
}

pub(super) fn apply_lick_mode_chrome(a: &mut App) {
    let in_lick = a.licks.in_lick_mode();
    let gate = song_only_action_gate(in_lick);

    let ui_shell = shell::try_ui_shell();
    // Header center: swap [Song Title ▾] with [LICK badge + title + ← <Song>]
    if let Some(ref s) = ui_shell {
        s.header.songs_btn.set_visible(!in_lick);
    }
    if let Some(sw) = shell::ui_widgets() {
        let w = sw.licks.borrow();
        if let Some(ref lbox) = w.header_lick_box {
            lbox.set_visible(in_lick);
        }
        if let Some(ref lick) = a.licks.active_lick {
            if let Some(ref lbl) = w.header_lick_title {
                lbl.set_text(&lick.title);
            }
            if let Some(ref rbtn) = w.header_return_btn {
                if let Some(ctx_ret) = a.core.setup_session.lick_return_context() {
                    kit::set_button_label(rbtn, &ctx_ret.song_title);
                    rbtn.set_visible(true);
                } else {
                    rbtn.set_visible(false);
                }
            }
        }
    }

    // Audio Mix button & Scene Picker <-> single-track Lick info strip (preserving A-B quick controls sibling box)
    if let Some(ref s) = ui_shell {
        s.transport.mix.btn.set_visible(!in_lick);
        s.transport.scene_semaphore_box.set_visible(!in_lick);
    }
    let ctx = a.kit_ctx();
    if let Some(sw) = shell::ui_widgets() {
        let lw = sw.licks.borrow();
        if let Some(ref meta) = lw.info_meta_box {
            clear_box(meta);
            if let Some(ref lick) = a.licks.active_lick {
                if let Some(ref pn) = lick.preset_name {
                    let p = kit::pill_label(pn, kit::Tone::Accent, None, &ctx);
                    meta.append(&p);
                }
                let dur = Label::builder()
                    .label(format!("{:.1}s", lick.duration_s))
                    .build();
                kit::add_class(&dur, kit::UiClass::TextMono);
                kit::add_class(&dur, kit::UiClass::TextMuted);
                meta.append(&dur);
                if let Some(ref k) = lick.key {
                    let l = kit::pill_label(k, kit::Tone::Neutral, None, &ctx);
                    meta.append(&l);
                }
                if let Some(bpm) = lick.bpm {
                    let l = kit::pill_label(&format!("{bpm} BPM"), kit::Tone::Neutral, None, &ctx);
                    meta.append(&l);
                }
            }
        }
        if let Some(ref strip) = lw.info_strip {
            strip.set_visible(in_lick);
        }
    }
    refresh_lick_ab_controls(a);

    // Song-only actions gated while in Lick Mode (help registered via kit::HelpSpec)
    if let Some(ref s) = ui_shell {
        for btn in [
            &s.transport.edit_btn,
            &s.transport.rec_btn,
            &s.practice.rec_btn,
            &s.practice.btn,
        ] {
            btn.set_sensitive(gate.enabled);
            if let Some(tip) = gate.tooltip {
                btn.update_property(&[gtk4::accessible::Property::Description(tip)]);
            } else {
                btn.reset_property(gtk4::AccessibleProperty::Description);
            }
        }
    }
}

pub(super) fn draw_lick_timeline(cr: &Context, width: f64, a: &App) {
    let pal = shell::try_ui_shell()
        .map(|s| s.theme_registry.palette())
        .unwrap_or_else(|| crate::theme::resolve_palette(a.theme_mode).0);
    let dur = a.pb().duration_s.max(0.1);
    let pos = a.display_pos().clamp(0.0, dur);
    let track_w = (width - 2.0 * TIMELINE_PAD).max(1.0);
    let play_x = TIMELINE_PAD + (pos / dur) * track_w;

    let _ = cr.save();
    icons::rounded_rect(cr, TIMELINE_PAD, BAR_Y, track_w, BAR_H, BAR_RADIUS);
    cr.clip();
    // Unplayed base track
    icons::set_color(cr, pal.accent, 0.48);
    cr.rectangle(TIMELINE_PAD, BAR_Y, track_w, BAR_H);
    let _ = cr.fill();
    // Played portion
    icons::set_color(cr, pal.accent, 0.96);
    cr.rectangle(TIMELINE_PAD, BAR_Y, (play_x - TIMELINE_PAD).max(0.0), BAR_H);
    let _ = cr.fill();
    draw_timeline_waveform_overlay(cr, track_w, a, &pal);
    let _ = cr.restore();

    icons::rounded_rect(
        cr,
        TIMELINE_PAD + 0.5,
        BAR_Y + 0.5,
        (track_w - 1.0).max(1.0),
        BAR_H - 1.0,
        BAR_RADIUS,
    );
    icons::set_color(cr, pal.border, 0.85);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Ephemeral session-only A-B loop bracket or pending A marker
    if let Some((la, lb)) = a.pb().loop_range
        && lb > la
    {
        let lx0 = TIMELINE_PAD + (la.clamp(0.0, dur) / dur) * track_w;
        let lx1 = TIMELINE_PAD + (lb.clamp(0.0, dur) / dur) * track_w;
        icons::rounded_rect(
            cr,
            lx0,
            BAR_Y - 1.0,
            (lx1 - lx0).max(3.0),
            BAR_H + 2.0,
            BAR_RADIUS + 1.0,
        );
        icons::set_color(cr, pal.fg, 0.18);
        let _ = cr.fill_preserve();
        icons::set_color(cr, pal.fg, 0.96);
        cr.set_line_width(1.8);
        let _ = cr.stroke();
    } else if let Some(ma) = a.licks.ephemeral_loop_draft.mark_a {
        let ax = TIMELINE_PAD + (ma.clamp(0.0, dur) / dur) * track_w;
        icons::set_color(cr, pal.fg, 0.95);
        cr.set_line_width(1.8);
        cr.move_to(ax, BAR_Y - 2.0);
        cr.line_to(ax, BAR_Y + BAR_H + 2.0);
        let _ = cr.stroke();
        cr.arc(ax, BAR_Y + 2.5, 2.5, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }

    // Hover cursor
    if let Some(hx) = a.hover_x
        && hx >= TIMELINE_PAD
        && hx <= width - TIMELINE_PAD
    {
        icons::set_color(cr, pal.fg, 0.40);
        cr.set_line_width(1.0);
        cr.move_to(hx, BAR_Y - 2.0);
        cr.line_to(hx, BAR_Y + BAR_H + 2.0);
        let _ = cr.stroke();
    }

    draw_timeline_playhead(cr, play_x, &pal);
}

pub(super) fn build_lick_ab_buttons(app: &Rc<RefCell<App>>) -> (Button, Button, Button) {
    let ctx = app.borrow().kit_ctx();
    let make_chip = |label: &str, title: &'static str, body: &'static str| {
        let btn = kit::action_btn(
            label,
            None,
            kit::ButtonVariant::Pill,
            Some(kit::HelpSpec {
                title,
                shortcut: None,
                body: Some(body),
            }),
            &ctx,
        );
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        btn
    };
    let set_a_btn = make_chip(
        "Set A",
        "Set loop start A",
        "Marks ephemeral loop start at the playhead",
    );
    let app_a = app.clone();
    set_a_btn.connect_clicked(move |_| lick_set_loop_a(&app_a));

    let set_b_btn = make_chip(
        "Set B",
        "Set loop end B",
        "Marks ephemeral loop end at the playhead",
    );
    let app_b = app.clone();
    set_b_btn.connect_clicked(move |_| lick_set_loop_b(&app_b));

    let clear_btn = make_chip(
        "Clear",
        "Clear loop",
        "Returns to full-lick repeat playback",
    );
    let app_c = app.clone();
    clear_btn.connect_clicked(move |_| lick_clear_loop(&app_c));

    (set_a_btn, set_b_btn, clear_btn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lick_library::LICK_EPHEMERAL_NUDGE_S;
    use crate::lick_library::{LickReturnContext, enter_lick_mode_context};

    #[test]
    fn clearing_lick_mode_stops_the_library_row_preview_after_borrow_release() {
        recording::tests::with_test_rec_app(|app, tmp| {
            let catalog = tmp.join("licks.json");
            std::fs::write(
                &catalog,
                r#"{"licks":[{"id":"solo","file":"solo.wav","title":"Solo"}]}"#,
            )
            .unwrap();
            let path = tmp.join("solo.wav");
            let codec = Arc::new(crate::audio_codec::FakeAudioCodec::with_default_duration_s(
                1.0,
            ));
            codec.insert_stereo_track(path.clone(), vec![0.1; 48_000 * 2], 48_000);
            {
                let mut a = app.borrow_mut();
                a.core.lick_catalog = load_lick_catalog(&catalog).unwrap();
                a.core.playback.engines_mut().lick_preview =
                    crate::lick_library::LickPreviewController::new(
                        codec,
                        Arc::new(crate::audio_io::FakeAudioIo::ready_bias()),
                    );
            }
            let rows = shell::ui_widgets()
                .unwrap()
                .licks
                .borrow()
                .rows_box
                .clone()
                .unwrap();
            let preview_active = || {
                let card = rows.first_child().expect("Solo row");
                let header = card.first_child().expect("row header");
                let title = header.first_child().expect("title");
                let favorite = title.next_sibling().expect("favorite button");
                let preview = favorite.next_sibling().expect("preview button");
                preview.has_css_class(kit::UiState::Active.as_str())
            };
            dispatch_playback(
                &app,
                PlaybackIntent::StartLickPreview(crate::playback_coordinator::LickPreviewRequest {
                    lick_id: "solo".into(),
                    path,
                    emit: Arc::new(|_| {}),
                }),
            );
            assert!(preview_active());

            clear_lick_mode_state(&mut app.borrow_mut());
            recording::tests::pump_gtk();
            assert!(!preview_active());
        });
    }

    #[test]
    fn lick_title_click_loads_when_present_and_disables_when_missing() {
        assert_eq!(lick_title_action(false), LickTitleAction::LoadInPlayer);
        assert_eq!(lick_title_action(true), LickTitleAction::DisabledMissing);
    }

    #[test]
    fn song_only_action_gating_in_lick_mode() {
        let in_song = song_only_action_gate(false);
        assert!(in_song.enabled);
        assert_eq!(in_song.tooltip, None);

        let in_lick = song_only_action_gate(true);
        assert!(!in_lick.enabled);
        assert_eq!(in_lick.tooltip, Some("Return to Song to use"));
    }

    #[test]
    fn lick_return_context_preserved_song_to_lick_to_lick() {
        let song_ctx = LickReturnContext {
            song_slug: "lateralus".to_string(),
            song_title: "Lateralus".to_string(),
            playhead_s: 123.4,
            preset_uuid: Some("pu-1".to_string()),
            preset_set_id: None,
        };
        let after_first_lick = enter_lick_mode_context(None, Some(song_ctx.clone()));
        let after_second_lick = enter_lick_mode_context(after_first_lick, None);
        assert_eq!(after_second_lick, Some(song_ctx));
    }

    #[test]
    fn ephemeral_loop_normalizes_and_clamps_without_persisting_to_song_catalog() {
        let mut draft = LickEphemeralLoopDraft::default();
        assert_eq!(draft.set_a(2.0, 10.0, None), LickAbCommand::MarkOnly(2.0));
        assert_eq!(
            draft.set_b(5.0, 10.0, None),
            LickAbCommand::SetRange {
                start_s: 2.0,
                end_s: 5.0,
                seek: false
            }
        );
        assert_eq!(
            draft.nudge(Some((2.0, 5.0)), false, LICK_EPHEMERAL_NUDGE_S, 10.0),
            LickAbCommand::SetRange {
                start_s: 2.0,
                end_s: 5.1,
                seek: false
            }
        );

        // Run the ephemeral A-B lifecycle through PlaybackCoordinator and verify
        // the return Song's Loops never include the session-only Lick range.
        let saved_loop = LoopSpec {
            id: "saved-1".to_string(),
            start_s: 10.0,
            end_s: 20.0,
        };
        let return_song = SongSnapshot {
            slug: "pneuma".to_string(),
            duration_s: 120.0,
            available_mixes: vec!["full".to_string()],
            scene_marker_times: Vec::new(),
            loops: vec![saved_loop.clone()],
        };
        let fake_io = Arc::new(crate::audio_io::FakeAudioIo::ready_bias());
        let settings = Arc::new(crate::audio_settings::AudioMixSettings::default());
        let mut rt = new_app_playback_runtime(
            MpvPlayer::new(),
            metronome::PlayMetronome::with_audio_io(
                MpvPlayer::new(),
                settings.clone(),
                fake_io.clone(),
            ),
            None,
            RecordingController::with_audio_io(
                fake_io.clone(),
                fake_io.clone(),
                settings.clone(),
                None,
            ),
            crate::lick_library::LickPreviewController::new(
                Arc::new(crate::ffmpeg_decoder::SystemAudioCodec),
                fake_io.clone(),
            ),
            crate::recall_buffer::RecallAuditionPlayer::new(fake_io),
            settings,
        );
        let _ = rt.handle(PlaybackIntent::SwitchSong {
            song: return_song.clone(),
        });
        let _ = rt.handle(PlaybackIntent::EnterLickMode {
            lick_id: "l1".to_string(),
            duration_s: 10.0,
        });
        assert!(rt.state().loops.is_empty());
        let _ = rt.handle(PlaybackIntent::SetLickEphemeralLoop {
            start_s: 2.0,
            end_s: 5.1,
            seek: false,
        });
        assert_eq!(rt.state().loop_range, Some((2.0, 5.1)));
        assert!(rt.state().loops.is_empty());
        let _ = rt.handle(PlaybackIntent::ClearLickEphemeralLoop);
        assert_eq!(rt.state().loop_range, None);
        let _ = rt.handle(PlaybackIntent::ExitLickMode {
            song: return_song,
            mix_mode: "full".to_string(),
            position_s: 15.0,
        });
        assert!(!rt.state().lick_mode);
        assert_eq!(rt.state().loops, vec![saved_loop]);
        rt.engines_mut().metronome.sync_playback(false, false);
        rt.engines().recording.shutdown();
        draft.clear();
    }
}
