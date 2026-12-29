//! Lick Library (`☰ Practice ▾` Variant B popover: `Routines | Licks`) and
//! `MpvPlayer` Lick Mode UI.

use super::*;
use crate::audio_io::AudioPlayback;
use crate::ffmpeg_decoder::CodecLickAudioDecoder;
use crate::lick_library::{
    Lick, LickAbCommand, LickAudioDecoder, LickCatalog, LickEphemeralLoopDraft, LickFilter,
    LickInstrument, LickMetadataPatch, LickPresetTracker, LickPreviewController, LickPreviewEvent,
    LickReturnContext, LickSort, ReconcileReport, SUPPORTED_AUDIO_EXTENSIONS, collect_catalog_tags,
    delete_lick, enter_lick_mode_context, filter_and_sort_licks, import_local_lick,
    import_unindexed_files, load_lick_catalog, parse_tags_csv, reconcile_licks_dir,
    toggle_lick_favorite, update_lick_metadata,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

pub(super) const SONG_ONLY_TOOLTIP: &str = "Return to Song to use";
const DELETE_CONFIRM_TIMEOUT_MS: u64 = 3_000;

thread_local! {
    pub(super) static LICK_PREVIEW_DRAIN: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
}

pub(super) type LickPreviewEmit = Arc<dyn Fn(LickPreviewEvent) + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LickHubTab {
    Routines,
    #[default]
    Licks,
}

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

pub(super) struct LickModeState {
    pub(super) licks_dir: PathBuf,
    pub(super) licks_json_path: PathBuf,
    pub(super) catalog: LickCatalog,
    pub(super) reconcile: ReconcileReport,
    pub(super) filter: LickFilter,
    pub(super) sort: LickSort,
    pub(super) tab: LickHubTab,
    pub(super) expanded_edit_id: Option<String>,
    pub(super) confirm_delete_id: Option<String>,
    pub(super) confirm_delete_timer: Option<SourceId>,
    pub(super) error_msg: Option<String>,
    pub(super) decoder: Arc<dyn LickAudioDecoder>,
    pub(super) preview: LickPreviewController,
    pub(super) preview_emit: Option<LickPreviewEmit>,
    pub(super) active_lick: Option<Lick>,
    pub(super) preset_tracker: LickPresetTracker,
    pub(super) return_context: Option<LickReturnContext>,
    pub(super) saved_song_mode_before_lick: Option<String>,
    pub(super) saved_song_only_tooltips: Option<[Option<String>; 4]>,
    pub(super) ephemeral_loop_draft: LickEphemeralLoopDraft,
    // Header & popover widgets
    pub(super) hub_btn: Option<Button>,
    pub(super) hub_icon: Option<kit::IconView>,
    pub(super) hub_drawer: Option<gtk4::Box>,
    pub(super) tab_routines_btn: Option<Button>,
    pub(super) tab_licks_btn: Option<Button>,
    pub(super) routines_pane: Option<gtk4::Box>,
    pub(super) licks_pane: Option<gtk4::Box>,
    pub(super) search_entry: Option<Entry>,
    pub(super) fav_chip_btn: Option<Button>,
    pub(super) sort_btn: Option<Button>,
    pub(super) inst_all_btn: Option<Button>,
    pub(super) inst_bass_btn: Option<Button>,
    pub(super) inst_guitar_btn: Option<Button>,
    pub(super) tag_chips_box: Option<gtk4::Box>,
    pub(super) unindexed_banner: Option<gtk4::Box>,
    pub(super) unindexed_lbl: Option<Label>,
    pub(super) error_lbl: Option<Label>,
    pub(super) rows_box: Option<gtk4::Box>,
    // Player chrome widgets swapped during Lick Mode
    pub(super) header_lick_box: Option<gtk4::Box>,
    pub(super) header_lick_title: Option<Label>,
    pub(super) header_return_btn: Option<Button>,
    pub(super) info_strip: Option<gtk4::Box>,
    pub(super) info_meta_box: Option<gtk4::Box>,
    pub(super) strip_set_a_btn: Option<Button>,
    pub(super) strip_set_b_btn: Option<Button>,
    pub(super) strip_clear_ab_btn: Option<Button>,
    pub(super) looper_ab_row: Option<gtk4::Box>,
    pub(super) looper_set_a_btn: Option<Button>,
    pub(super) looper_set_b_btn: Option<Button>,
    pub(super) looper_clear_ab_btn: Option<Button>,
    pub(super) looper_hint_lbl: Option<Label>,
}

impl LickModeState {
    pub(super) fn new(playback: Arc<dyn AudioPlayback>) -> Self {
        let licks_dir = crate::util::licks_dir_path();
        let licks_json_path = crate::util::licks_file_path();
        let decoder: Arc<dyn LickAudioDecoder> = Arc::new(CodecLickAudioDecoder);
        let (catalog, error_msg) = match load_lick_catalog(&licks_json_path) {
            Ok(c) => (c, None),
            Err(e) => {
                eprintln!("lick_library: {e}");
                (LickCatalog::default(), Some(e))
            }
        };
        let reconcile = reconcile_licks_dir(&licks_dir, &catalog);
        Self {
            licks_dir,
            licks_json_path,
            catalog,
            reconcile,
            filter: LickFilter::default(),
            sort: LickSort::default(),
            tab: LickHubTab::Licks,
            expanded_edit_id: None,
            confirm_delete_id: None,
            confirm_delete_timer: None,
            error_msg,
            preview: LickPreviewController::new(decoder.clone(), playback),
            decoder,
            preview_emit: None,
            active_lick: None,
            preset_tracker: LickPresetTracker::default(),
            return_context: None,
            saved_song_mode_before_lick: None,
            saved_song_only_tooltips: None,
            ephemeral_loop_draft: LickEphemeralLoopDraft::default(),
            hub_btn: None,
            hub_icon: None,
            hub_drawer: None,
            tab_routines_btn: None,
            tab_licks_btn: None,
            routines_pane: None,
            licks_pane: None,
            search_entry: None,
            fav_chip_btn: None,
            sort_btn: None,
            inst_all_btn: None,
            inst_bass_btn: None,
            inst_guitar_btn: None,
            tag_chips_box: None,
            unindexed_banner: None,
            unindexed_lbl: None,
            error_lbl: None,
            rows_box: None,
            header_lick_box: None,
            header_lick_title: None,
            header_return_btn: None,
            info_strip: None,
            info_meta_box: None,
            strip_set_a_btn: None,
            strip_set_b_btn: None,
            strip_clear_ab_btn: None,
            looper_ab_row: None,
            looper_set_a_btn: None,
            looper_set_b_btn: None,
            looper_clear_ab_btn: None,
            looper_hint_lbl: None,
        }
    }

    pub(super) fn in_lick_mode(&self) -> bool {
        self.active_lick.is_some()
    }

    pub(super) fn stop_preview(&mut self) {
        self.preview.stop();
    }

    pub(super) fn cancel_delete_timer(&mut self) {
        if let Some(tid) = self.confirm_delete_timer.take() {
            tid.remove();
        }
        self.confirm_delete_id = None;
    }

    pub(super) fn reload_from_disk(&mut self) {
        match load_lick_catalog(&self.licks_json_path) {
            Ok(c) => {
                self.catalog = c;
                self.error_msg = None;
            }
            Err(e) => {
                eprintln!("lick_library: {e}");
                self.error_msg = Some(e);
            }
        }
        self.reconcile = reconcile_licks_dir(&self.licks_dir, &self.catalog);
    }

    pub(super) fn set_error(&mut self, msg: Option<String>) {
        if let Some(ref m) = msg {
            eprintln!("lick_library: {m}");
        }
        self.error_msg = msg;
        if let Some(ref lbl) = self.error_lbl {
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
    let Some(ref btn) = a.licks.hub_btn else {
        return;
    };
    let active = a.dropdowns.is_pinned(ToolbarDropdown::PracticeHub)
        || a.routines.active_routine_progress().is_some();
    kit::set_state(btn, kit::UiState::Active, active);
    if let Some(ref ic) = a.licks.hub_icon {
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
        click_toggle_toolbar_dropdown(&app_c, ToolbarDropdown::PracticeHub);
    });
    (ib.button, ib.icon)
}

pub(super) fn build_practice_hub_drawer(app: &Rc<RefCell<App>>, anchor_btn: &Button) -> gtk4::Box {
    let drawer = gtk4::Box::new(Orientation::Vertical, 8);
    drawer.add_css_class("practice-hub-drawer");
    drawer.set_visible(false);

    // Top header: segmented strip [Routines | Licks] + × close button
    let hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    seg.add_css_class("seg-group");
    seg.set_hexpand(true);

    let tab_routines = Button::with_label("Routines");
    tab_routines.add_css_class("seg-btn");
    tab_routines.add_css_class("lick-tab-btn");
    tab_routines.set_hexpand(true);
    tab_routines.set_focusable(false);
    tab_routines.set_focus_on_click(false);

    let tab_licks = Button::with_label("Licks");
    tab_licks.add_css_class("seg-btn");
    tab_licks.add_css_class("lick-tab-btn");
    tab_licks.add_css_class("seg-on");
    tab_licks.set_hexpand(true);
    tab_licks.set_focusable(false);
    tab_licks.set_focus_on_click(false);

    seg.append(&tab_routines);
    seg.append(&tab_licks);

    let close_btn = Button::with_label("×");
    close_btn.add_css_class("edit-del");
    close_btn.set_focusable(false);
    close_btn.set_focus_on_click(false);
    close_btn.set_tooltip_text(Some("Close"));
    let app_cl = app.clone();
    close_btn.connect_clicked(move |_| {
        set_toolbar_dropdown_open(&app_cl, ToolbarDropdown::PracticeHub, false);
    });
    hdr.append(&seg);
    hdr.append(&close_btn);
    drawer.append(&hdr);

    // Routines CRUD pane
    let routines_pane = build_routines_pane(app);
    drawer.append(&routines_pane);

    // Licks pane
    let licks_pane = gtk4::Box::new(Orientation::Vertical, 6);

    // Top row: Search + ★ favorites + Sort toggle + [+] local file import
    let top_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let search = Entry::new();
    search.set_placeholder_text(Some("Search title, key, tag, preset..."));
    search.add_css_class("lick-search");
    search.set_hexpand(true);
    let app_s = app.clone();
    search.connect_changed(move |ent| {
        app_s.borrow_mut().licks.filter.search = ent.text().to_string();
        rebuild_lick_rows(&app_s);
    });

    let fav_btn = Button::with_label("★");
    fav_btn.add_css_class("lick-chip");
    fav_btn.set_focusable(false);
    fav_btn.set_focus_on_click(false);
    fav_btn.set_tooltip_text(Some("Show favorites only"));
    let app_f = app.clone();
    fav_btn.connect_clicked(move |_| {
        {
            let mut a = app_f.borrow_mut();
            a.licks.filter.favorites_only = !a.licks.filter.favorites_only;
        }
        rebuild_lick_rows(&app_f);
    });

    let sort_btn = Button::with_label("Newest");
    sort_btn.add_css_class("lick-chip");
    sort_btn.set_focusable(false);
    sort_btn.set_focus_on_click(false);
    sort_btn.set_tooltip_text(Some("Cycle sort order (Newest / Title / BPM)"));
    let app_so = app.clone();
    sort_btn.connect_clicked(move |_| {
        {
            let mut a = app_so.borrow_mut();
            a.licks.sort = a.licks.sort.next();
        }
        rebuild_lick_rows(&app_so);
    });

    let add_btn = Button::with_label("+");
    add_btn.add_css_class("lick-add-btn");
    add_btn.set_focusable(false);
    add_btn.set_focus_on_click(false);
    add_btn.set_tooltip_text(Some("Import audio file as Lick"));
    let app_im = app.clone();
    add_btn.connect_clicked(move |_| open_import_lick_dialog(&app_im));

    top_row.append(&search);
    top_row.append(&fav_btn);
    top_row.append(&sort_btn);
    top_row.append(&add_btn);
    licks_pane.append(&top_row);

    // Filter row: All | Bass | Guitar + scrollable #tag chips
    let filter_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let inst_all = Button::with_label("All");
    let inst_bass = Button::with_label("Bass");
    let inst_guitar = Button::with_label("Guitar");
    for (btn, target) in [
        (&inst_all, None),
        (&inst_bass, Some(LickInstrument::Bass)),
        (&inst_guitar, Some(LickInstrument::Guitar)),
    ] {
        btn.add_css_class("lick-chip");
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let app_i = app.clone();
        btn.connect_clicked(move |_| {
            app_i.borrow_mut().licks.filter.instrument = target;
            rebuild_lick_rows(&app_i);
        });
        filter_row.append(btn);
    }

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
    unindexed_banner.add_css_class("lick-banner");
    unindexed_banner.set_visible(false);
    let unindexed_lbl = Label::builder().label("").xalign(0.0).hexpand(true).build();
    unindexed_lbl.add_css_class("lick-banner-lbl");
    let import_unindexed_btn = Button::with_label("Import");
    import_unindexed_btn.add_css_class("lick-banner-btn");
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
            let r = import_unindexed_files(&dir, &json, &mut a.licks.catalog, &files, dec.as_ref());
            if r.is_ok() {
                a.licks.reconcile = reconcile_licks_dir(&dir, &a.licks.catalog);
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
    error_lbl.add_css_class("pset-err-lbl");
    error_lbl.set_visible(false);
    licks_pane.append(&error_lbl);

    // Scrollable Lick rows container
    let rows_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .max_content_height(380)
        .propagate_natural_height(true)
        .build();
    let rows_box = gtk4::Box::new(Orientation::Vertical, 5);
    rows_scroll.set_child(Some(&rows_box));
    licks_pane.append(&rows_scroll);
    drawer.append(&licks_pane);

    // Tab switching
    let app_tr = app.clone();
    tab_routines.connect_clicked(move |_| {
        let follow = {
            let mut a = app_tr.borrow_mut();
            let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
            a.licks.tab = LickHubTab::Routines;
            follow
        };
        run_playback_followups(&app_tr, follow);
        sync_practice_hub_tabs(&app_tr.borrow());
        rebuild_routines_pane(&app_tr);
    });
    let app_tl = app.clone();
    tab_licks.connect_clicked(move |_| {
        app_tl.borrow_mut().licks.tab = LickHubTab::Licks;
        sync_practice_hub_tabs(&app_tl.borrow());
        rebuild_lick_rows(&app_tl);
    });

    {
        let mut a = app.borrow_mut();
        a.licks.tab_routines_btn = Some(tab_routines);
        a.licks.tab_licks_btn = Some(tab_licks);
        a.licks.routines_pane = Some(routines_pane);
        a.licks.licks_pane = Some(licks_pane);
        a.licks.search_entry = Some(search);
        a.licks.fav_chip_btn = Some(fav_btn);
        a.licks.sort_btn = Some(sort_btn);
        a.licks.inst_all_btn = Some(inst_all);
        a.licks.inst_bass_btn = Some(inst_bass);
        a.licks.inst_guitar_btn = Some(inst_guitar);
        a.licks.tag_chips_box = Some(tag_chips_box);
        a.licks.unindexed_banner = Some(unindexed_banner);
        a.licks.unindexed_lbl = Some(unindexed_lbl);
        a.licks.error_lbl = Some(error_lbl);
        a.licks.rows_box = Some(rows_box);
    }

    wire_toolbar_dropdown_motion(app, ToolbarDropdown::PracticeHub, anchor_btn, &drawer);
    drawer
}

fn sync_practice_hub_tabs(a: &App) {
    let is_licks = a.licks.tab == LickHubTab::Licks;
    if let Some(ref b) = a.licks.tab_routines_btn {
        if !is_licks {
            b.add_css_class("seg-on");
        } else {
            b.remove_css_class("seg-on");
        }
    }
    if let Some(ref b) = a.licks.tab_licks_btn {
        if is_licks {
            b.add_css_class("seg-on");
        } else {
            b.remove_css_class("seg-on");
        }
    }
    if let Some(ref p) = a.licks.routines_pane {
        p.set_visible(!is_licks);
    }
    if let Some(ref p) = a.licks.licks_pane {
        p.set_visible(is_licks);
    }
}

pub(super) fn on_practice_hub_open(app: &Rc<RefCell<App>>) {
    {
        let mut a = app.borrow_mut();
        a.licks.reload_from_disk();
        sync_practice_hub_tabs(&a);
    }
    rebuild_lick_rows(app);
}

pub(super) fn on_practice_hub_close(app: &Rc<RefCell<App>>) {
    let follow = {
        let mut a = app.borrow_mut();
        a.licks.cancel_delete_timer();
        dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview).1
    };
    run_playback_followups(app, follow);
}

pub(super) fn handle_lick_preview_event(app: &Rc<RefCell<App>>, ev: LickPreviewEvent) {
    let follow = match ev {
        LickPreviewEvent::Finished { seq, .. } => {
            let mut a = app.borrow_mut();
            a.licks.preview.clear_if_finished(seq);
            dispatch_playback_borrowed(&mut a, PlaybackIntent::LickPreviewEnded).1
        }
        LickPreviewEvent::Error { seq, message, .. } => {
            let mut a = app.borrow_mut();
            a.licks.preview.clear_if_finished(seq);
            a.licks
                .set_error(Some(format!("Preview failed: {message}")));
            dispatch_playback_borrowed(&mut a, PlaybackIntent::LickPreviewEnded).1
        }
    };
    run_playback_followups(app, follow);
    rebuild_lick_rows(app);
}

fn open_import_lick_dialog(app: &Rc<RefCell<App>>) {
    let win = app.borrow().win.clone();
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
            let r = import_local_lick(&dir, &json, &mut a.licks.catalog, &src_path, dec.as_ref());
            if r.is_ok() {
                a.licks.reconcile = reconcile_licks_dir(&dir, &a.licks.catalog);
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
    let was_same = {
        let mut a = app.borrow_mut();
        if a.licks.preview.active_lick_id() == Some(lick.id.as_str()) {
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
            true
        } else {
            false
        }
    };
    if was_same {
        rebuild_lick_rows(app);
        return;
    }

    // Arbitrate exclusively through PlaybackCoordinator (stops Mpv, Count-In,
    // metronome, Practice, Recording, and Recall audition).
    let (follow, err) = {
        let mut a = app.borrow_mut();
        let (_, follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::StartLickPreview);
        let path = a.licks.licks_dir.join(&lick.file);
        let emit = a.licks.preview_emit.clone();
        let res = a.licks.preview.start(lick.id.clone(), path, move |ev| {
            if let Some(ref e) = emit {
                e(ev);
            }
        });
        if res.is_ok() {
            a.licks.set_error(None);
        } else {
            let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::LickPreviewEnded);
        }
        (follow, res.err())
    };
    run_playback_followups(app, follow);
    if let Some(e) = err {
        app.borrow_mut()
            .licks
            .set_error(Some(format!("Preview failed: {e}")));
    }
    rebuild_lick_rows(app);
}

fn start_delete_confirm(app: &Rc<RefCell<App>>, lick_id: String) {
    let already_armed = {
        let a = app.borrow();
        a.licks.confirm_delete_id.as_deref() == Some(lick_id.as_str())
    };
    if already_armed {
        let res = {
            let mut a = app.borrow_mut();
            a.licks.cancel_delete_timer();
            if a.licks.preview.active_lick_id() == Some(lick_id.as_str()) {
                let _ = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
            }
            let dir = a.licks.licks_dir.clone();
            let json = a.licks.licks_json_path.clone();
            let r = delete_lick(&dir, &json, &mut a.licks.catalog, &lick_id);
            if r.is_ok() {
                a.licks.reconcile = reconcile_licks_dir(&dir, &a.licks.catalog);
                if a.licks.expanded_edit_id.as_deref() == Some(lick_id.as_str()) {
                    a.licks.expanded_edit_id = None;
                }
                a.licks.set_error(None);
            }
            r
        };
        if let Err(e) = res {
            app.borrow_mut().licks.set_error(Some(e));
        }
        rebuild_lick_rows(app);
        return;
    }

    {
        let mut a = app.borrow_mut();
        a.licks.cancel_delete_timer();
        a.licks.confirm_delete_id = Some(lick_id.clone());
        let app_t = app.clone();
        let lid_t = lick_id;
        let tid = glib::timeout_add_local_once(
            std::time::Duration::from_millis(DELETE_CONFIRM_TIMEOUT_MS),
            move || {
                {
                    let mut a = app_t.borrow_mut();
                    a.licks.confirm_delete_timer = None;
                    if a.licks.confirm_delete_id.as_deref() == Some(lid_t.as_str()) {
                        a.licks.confirm_delete_id = None;
                    }
                }
                rebuild_lick_rows(&app_t);
            },
        );
        a.licks.confirm_delete_timer = Some(tid);
    }
    rebuild_lick_rows(app);
}

pub(super) fn rebuild_lick_rows(app: &Rc<RefCell<App>>) {
    let (
        views,
        all_tags,
        active_preview_id,
        expanded_id,
        confirm_del_id,
        fav_on,
        sort_lbl,
        inst,
        unindexed_count,
        err_msg,
        song_titles,
    ) = {
        let a = app.borrow();
        let mut song_titles = std::collections::HashMap::new();
        for s in a.catalog.list_repertoire_songs() {
            song_titles.insert(s.slug, s.title);
        }
        let views = filter_and_sort_licks(
            &a.licks.catalog,
            &a.licks.reconcile.missing_ids,
            &a.licks.filter,
            a.licks.sort,
            &song_titles,
        );
        let tags = collect_catalog_tags(&a.licks.catalog);
        (
            views,
            tags,
            a.licks.preview.active_lick_id().map(|s| s.to_string()),
            a.licks.expanded_edit_id.clone(),
            a.licks.confirm_delete_id.clone(),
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
        let a = app.borrow();
        if let Some(ref b) = a.licks.fav_chip_btn {
            if fav_on {
                b.add_css_class("lick-chip-on");
            } else {
                b.remove_css_class("lick-chip-on");
            }
        }
        if let Some(ref b) = a.licks.sort_btn {
            b.set_label(sort_lbl);
        }
        for (btn, target) in [
            (&a.licks.inst_all_btn, None),
            (&a.licks.inst_bass_btn, Some(LickInstrument::Bass)),
            (&a.licks.inst_guitar_btn, Some(LickInstrument::Guitar)),
        ] {
            if let Some(b) = btn {
                if inst == target {
                    b.add_css_class("lick-chip-on");
                } else {
                    b.remove_css_class("lick-chip-on");
                }
            }
        }
        if let (Some(banner), Some(lbl)) = (&a.licks.unindexed_banner, &a.licks.unindexed_lbl) {
            if unindexed_count > 0 {
                lbl.set_text(&format!(
                    "{unindexed_count} unindexed file(s) in licks/ — Import"
                ));
                banner.set_visible(true);
            } else {
                banner.set_visible(false);
            }
        }
        if let Some(ref lbl) = a.licks.error_lbl {
            if let Some(m) = err_msg.as_deref() {
                lbl.set_text(m);
                lbl.set_visible(true);
            } else {
                lbl.set_visible(false);
            }
        }
        (a.licks.rows_box.clone(), a.licks.tag_chips_box.clone())
    };

    if let Some(tbox) = tag_chips_box {
        clear_box(&tbox);
        let active_tag = app.borrow().licks.filter.tag.clone();
        for tag in all_tags {
            let b = Button::with_label(&format!("#{tag}"));
            b.add_css_class("lick-chip");
            if active_tag.as_deref() == Some(tag.as_str()) {
                b.add_css_class("lick-chip-on");
            }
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
        empty.add_css_class("lick-empty-lbl");
        rows_box.append(&empty);
        return;
    }

    for view in views {
        let lick = view.lick;
        let missing = view.missing_file;
        let is_previewing = active_preview_id.as_deref() == Some(lick.id.as_str());
        let is_editing = expanded_id.as_deref() == Some(lick.id.as_str());
        let is_confirm_del = confirm_del_id.as_deref() == Some(lick.id.as_str());

        let card = gtk4::Box::new(Orientation::Vertical, 4);
        card.add_css_class("lick-row");

        // Header line: Title + icon actions
        let hdr = gtk4::Box::new(Orientation::Horizontal, 4);
        let title_btn = Button::with_label(&lick.title);
        title_btn.add_css_class("lick-title-btn");
        title_btn.set_hexpand(true);
        title_btn.set_focusable(false);
        title_btn.set_focus_on_click(false);
        if let Some(ch) = title_btn.child().and_then(|c| c.downcast::<Label>().ok()) {
            ch.set_xalign(0.0);
            ch.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        }
        let app_tb = app.clone();
        let lid_tb = lick.id.clone();
        title_btn.connect_clicked(move |_| {
            {
                let mut a = app_tb.borrow_mut();
                if a.licks.expanded_edit_id.as_deref() == Some(lid_tb.as_str()) {
                    a.licks.expanded_edit_id = None;
                } else {
                    a.licks.expanded_edit_id = Some(lid_tb.clone());
                }
            }
            rebuild_lick_rows(&app_tb);
        });
        hdr.append(&title_btn);

        let fav_btn = Button::with_label(if lick.favorite { "★" } else { "☆" });
        fav_btn.add_css_class("lick-icon-btn");
        if lick.favorite {
            fav_btn.add_css_class("lick-fav-on");
        }
        fav_btn.set_focusable(false);
        fav_btn.set_focus_on_click(false);
        fav_btn.set_tooltip_text(Some("Toggle favorite"));
        let app_fv = app.clone();
        let lid_fv = lick.id.clone();
        fav_btn.connect_clicked(move |_| {
            let res = {
                let mut a = app_fv.borrow_mut();
                let json = a.licks.licks_json_path.clone();
                toggle_lick_favorite(&json, &mut a.licks.catalog, &lid_fv)
            };
            if let Err(e) = res {
                app_fv.borrow_mut().licks.set_error(Some(e));
            }
            rebuild_lick_rows(&app_fv);
        });
        hdr.append(&fav_btn);

        let prev_btn = Button::with_label(if is_previewing { "■" } else { "▶" });
        prev_btn.add_css_class("lick-icon-btn");
        if is_previewing {
            prev_btn.add_css_class("lick-prev-on");
        }
        prev_btn.set_sensitive(!missing);
        prev_btn.set_focusable(false);
        prev_btn.set_focus_on_click(false);
        prev_btn.set_tooltip_text(Some(if missing {
            "Audio file missing"
        } else if is_previewing {
            "Stop preview"
        } else {
            "Quick preview (1×)"
        }));
        let app_pv = app.clone();
        let lick_pv = lick.clone();
        prev_btn.connect_clicked(move |_| toggle_preview_lick(&app_pv, &lick_pv));
        hdr.append(&prev_btn);

        let load_btn = Button::with_label("⏶");
        load_btn.add_css_class("lick-icon-btn");
        load_btn.set_sensitive(!missing);
        load_btn.set_focusable(false);
        load_btn.set_focus_on_click(false);
        load_btn.set_tooltip_text(Some(if missing {
            "Audio file missing"
        } else {
            "Load in Player (Lick Mode)"
        }));
        let app_ld = app.clone();
        let lick_ld = lick.clone();
        load_btn.connect_clicked(move |_| enter_lick_mode(&app_ld, &lick_ld));
        hdr.append(&load_btn);

        let ctx = app.borrow().kit_ctx();
        let edit_btn = Button::new();
        let edit_ic = kit::IconView::new(crate::icons::UiIcon::Edit, 13, &ctx.registry);
        edit_ic.set_active(is_editing);
        edit_btn.set_child(Some(&edit_ic.area));
        edit_btn.add_css_class("lick-icon-btn");
        if is_editing {
            edit_btn.add_css_class("lick-chip-on");
        }
        edit_btn.set_focusable(false);
        edit_btn.set_focus_on_click(false);
        edit_btn.set_tooltip_text(Some("Edit metadata"));
        let app_ed = app.clone();
        let lid_ed = lick.id.clone();
        edit_btn.connect_clicked(move |_| {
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
        hdr.append(&edit_btn);

        let del_btn = Button::with_label(if is_confirm_del { "Delete?" } else { "×" });
        del_btn.add_css_class(if is_confirm_del {
            "lick-del-confirm"
        } else {
            "edit-del"
        });
        del_btn.set_focusable(false);
        del_btn.set_focus_on_click(false);
        del_btn.set_tooltip_text(Some(if is_confirm_del {
            "Click again to permanently delete"
        } else {
            "Delete Lick"
        }));
        let app_dl = app.clone();
        let lid_dl = lick.id.clone();
        del_btn.connect_clicked(move |_| start_delete_confirm(&app_dl, lid_dl.clone()));
        hdr.append(&del_btn);

        card.append(&hdr);

        // Meta line
        let meta = gtk4::Box::new(Orientation::Horizontal, 4);
        meta.add_css_class("lick-meta");
        if let Some(inst) = lick.instrument {
            let b = Label::builder().label(inst.label()).build();
            b.add_css_class("song-pill");
            meta.append(&b);
        }
        if missing {
            let b = Label::builder().label("Missing file").build();
            b.add_css_class("lick-badge-missing");
            meta.append(&b);
        } else {
            let b = Label::builder()
                .label(format!("{:.1}s", lick.duration_s))
                .build();
            b.add_css_class("song-row-dur");
            meta.append(&b);
        }
        if let Some(ref t) = lick.tuning {
            let l = Label::builder().label(t).build();
            l.add_css_class("song-pill");
            meta.append(&l);
        }
        if let Some(ref k) = lick.key {
            let l = Label::builder().label(k).build();
            l.add_css_class("song-pill");
            meta.append(&l);
        }
        if let Some(bpm) = lick.bpm {
            let l = Label::builder().label(format!("{bpm} BPM")).build();
            l.add_css_class("song-pill");
            meta.append(&l);
        }
        if let Some(ref pn) = lick.preset_name {
            let l = Label::builder().label(pn).build();
            l.add_css_class("lick-badge-preset");
            meta.append(&l);
        }
        for tag in &lick.tags {
            let l = Label::builder().label(format!("#{tag}")).build();
            l.add_css_class("lick-tag-lbl");
            meta.append(&l);
        }
        card.append(&meta);

        // Inline accordion edit panel
        if is_editing {
            card.append(&build_inline_editor(app, &lick, &song_titles));
        }

        rows_box.append(&card);
    }
}

fn build_inline_editor(
    app: &Rc<RefCell<App>>,
    lick: &Lick,
    song_titles: &std::collections::HashMap<String, String>,
) -> gtk4::Box {
    let ed = gtk4::Box::new(Orientation::Vertical, 5);
    ed.add_css_class("lick-editor");

    let title_ent = Entry::builder()
        .text(&lick.title)
        .placeholder_text("Title")
        .build();
    title_ent.add_css_class("lick-edit-entry");
    ed.append(&title_ent);

    let inst_state = Rc::new(Cell::new(lick.instrument));
    let inst_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let i_none = Button::with_label("Unset");
    let i_bass = Button::with_label("Bass");
    let i_guitar = Button::with_label("Guitar");
    let i_buttons = vec![
        (None, i_none.clone()),
        (Some(LickInstrument::Bass), i_bass.clone()),
        (Some(LickInstrument::Guitar), i_guitar.clone()),
    ];
    for (val, b) in &i_buttons {
        b.add_css_class("lick-chip");
        if *val == lick.instrument {
            b.add_css_class("lick-chip-on");
        }
        b.set_focusable(false);
        b.set_focus_on_click(false);
        let st_c = inst_state.clone();
        let all_b = i_buttons.clone();
        let v = *val;
        b.connect_clicked(move |_| {
            st_c.set(v);
            for (bv, bb) in &all_b {
                if *bv == v {
                    bb.add_css_class("lick-chip-on");
                } else {
                    bb.remove_css_class("lick-chip-on");
                }
            }
        });
        inst_row.append(b);
    }
    ed.append(&inst_row);

    let meta_grid = gtk4::Box::new(Orientation::Horizontal, 4);
    let tuning_ent = Entry::builder()
        .text(lick.tuning.as_deref().unwrap_or(""))
        .placeholder_text("Tuning")
        .hexpand(true)
        .build();
    tuning_ent.add_css_class("lick-edit-entry");
    let key_ent = Entry::builder()
        .text(lick.key.as_deref().unwrap_or(""))
        .placeholder_text("Key")
        .width_chars(6)
        .build();
    key_ent.add_css_class("lick-edit-entry");
    let bpm_ent = Entry::builder()
        .text(lick.bpm.map(|b| b.to_string()).unwrap_or_default())
        .placeholder_text("BPM")
        .width_chars(5)
        .build();
    bpm_ent.add_css_class("lick-edit-entry");
    meta_grid.append(&tuning_ent);
    meta_grid.append(&key_ent);
    meta_grid.append(&bpm_ent);
    ed.append(&meta_grid);

    let tags_ent = Entry::builder()
        .text(lick.tags.join(", "))
        .placeholder_text("Tags (comma separated)")
        .build();
    tags_ent.add_css_class("lick-edit-entry");
    ed.append(&tags_ent);

    let notes_ent = Entry::builder()
        .text(&lick.notes)
        .placeholder_text("Notes")
        .build();
    notes_ent.add_css_class("lick-edit-entry");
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
    preset_lbl.add_css_class("preset-hint");
    let link_preset_btn = Button::with_label("Link current");
    link_preset_btn.add_css_class("lick-chip");
    link_preset_btn.set_focusable(false);
    link_preset_btn.set_focus_on_click(false);
    let app_lp = app.clone();
    let ps_lp = preset_state.clone();
    let pl_lp = preset_lbl.clone();
    link_preset_btn.connect_clicked(move |_| {
        let cur = {
            let a = app_lp.borrow();
            match a.setup_session.active_setup() {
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
    let clear_preset_btn = Button::with_label("×");
    clear_preset_btn.add_css_class("edit-del");
    clear_preset_btn.set_focusable(false);
    clear_preset_btn.set_focus_on_click(false);
    let ps_cp = preset_state.clone();
    let pl_cp = preset_lbl.clone();
    clear_preset_btn.connect_clicked(move |_| {
        *ps_cp.borrow_mut() = (None, None);
        pl_cp.set_text("Preset: none");
    });
    links_row.append(&preset_lbl);
    links_row.append(&link_preset_btn);
    links_row.append(&clear_preset_btn);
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
    song_lbl.add_css_class("preset-hint");
    let link_song_btn = Button::with_label("Link current");
    link_song_btn.add_css_class("lick-chip");
    link_song_btn.set_focusable(false);
    link_song_btn.set_focus_on_click(false);
    let app_ls = app.clone();
    let ss_ls = song_state.clone();
    let sl_ls = song_lbl.clone();
    link_song_btn.connect_clicked(move |_| {
        let cur = {
            let a = app_ls.borrow();
            a.setup_session
                .song()
                .map(|s| (s.slug.clone(), s.title.clone()))
        };
        if let Some((slug, title)) = cur {
            sl_ls.set_text(&format!("Song: {title}"));
            *ss_ls.borrow_mut() = Some(slug);
        }
    });
    let clear_song_btn = Button::with_label("×");
    clear_song_btn.add_css_class("edit-del");
    clear_song_btn.set_focusable(false);
    clear_song_btn.set_focus_on_click(false);
    let ss_cs = song_state.clone();
    let sl_cs = song_lbl.clone();
    clear_song_btn.connect_clicked(move |_| {
        *ss_cs.borrow_mut() = None;
        sl_cs.set_text("Song: none");
    });
    song_row.append(&song_lbl);
    song_row.append(&link_song_btn);
    song_row.append(&clear_song_btn);
    ed.append(&song_row);

    // Save / Cancel row
    let actions = gtk4::Box::new(Orientation::Horizontal, 6);
    actions.set_halign(Align::End);
    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.add_css_class("lick-chip");
    cancel_btn.set_focusable(false);
    cancel_btn.set_focus_on_click(false);
    let app_cn = app.clone();
    cancel_btn.connect_clicked(move |_| {
        app_cn.borrow_mut().licks.expanded_edit_id = None;
        rebuild_lick_rows(&app_cn);
    });

    let save_btn = Button::with_label("Save");
    save_btn.add_css_class("lick-save-btn");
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
            let r = update_lick_metadata(&json, &mut a.licks.catalog, &lid_sv, patch);
            if let Ok(ref updated) = r {
                a.licks.expanded_edit_id = None;
                a.licks.set_error(None);
                if a.licks
                    .active_lick
                    .as_ref()
                    .is_some_and(|l| l.id == updated.id)
                {
                    a.licks.active_lick = Some(updated.clone());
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

    let set_a_tip = a
        .licks
        .ephemeral_loop_draft
        .mark_a
        .map(|t| format!("Set loop start A at playhead (A = {})", fmt_time_cs(t)))
        .unwrap_or_else(|| "Set ephemeral loop start A at playhead".to_string());
    let set_b_tip = "Set ephemeral loop end B at playhead".to_string();
    let clear_tip = "Clear ephemeral A–B loop (full-Lick repeat)".to_string();

    for btn in [&a.licks.strip_set_a_btn, &a.licks.looper_set_a_btn]
        .into_iter()
        .flatten()
    {
        btn.set_sensitive(in_lick);
        btn.set_tooltip_text(Some(&set_a_tip));
        if has_mark_a {
            btn.add_css_class("lick-chip-on");
        } else {
            btn.remove_css_class("lick-chip-on");
        }
    }
    for btn in [&a.licks.strip_set_b_btn, &a.licks.looper_set_b_btn]
        .into_iter()
        .flatten()
    {
        btn.set_sensitive(in_lick);
        btn.set_tooltip_text(Some(&set_b_tip));
        if has_loop {
            btn.add_css_class("lick-chip-on");
        } else {
            btn.remove_css_class("lick-chip-on");
        }
    }
    for btn in [&a.licks.strip_clear_ab_btn, &a.licks.looper_clear_ab_btn]
        .into_iter()
        .flatten()
    {
        btn.set_sensitive(in_lick && clear_enabled);
        btn.set_tooltip_text(Some(&clear_tip));
    }

    if let Some(ref lbl) = a.licks.looper_hint_lbl {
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
    set_toolbar_dropdown_open(app, ToolbarDropdown::PracticeHub, false);

    let (midi_to_send, teardown_follow, looper_open) = {
        let mut a = app.borrow_mut();

        let was_in_lick = a.licks.in_lick_mode();

        // Capture return context ONLY when transitioning Song -> Lick.
        let current_song_ctx = a.setup_session.song().map(|s| {
            let (preset_uuid, preset_set_id) = match a.setup_session.active_setup() {
                ActiveSetup::StandalonePreset { uuid, .. } => (Some(uuid.clone()), None),
                ActiveSetup::PresetSet { set: ps, .. } => (None, Some(ps.id.clone())),
                ActiveSetup::NoPreset => (None, None),
            };
            LickReturnContext {
                song_slug: s.slug.clone(),
                song_title: s.title.clone(),
                playhead_s: a.pb().position_s,
                preset_uuid,
                preset_set_id,
            }
        });
        let existing = a.licks.return_context.take();
        a.licks.return_context = enter_lick_mode_context(existing, current_song_ctx);

        if !was_in_lick {
            a.licks.saved_song_mode_before_lick = Some(a.pb().mix_mode.clone());
        }

        // Route teardown through PlaybackCoordinator so any active Count-In,
        // Practice Recording capture/review, or Recording Session engine is stopped
        // before loading the Lick (ADR 0003).
        let dur = lick.duration_s.max(0.1);
        let lick_slug = format!("lick:{}", lick.id);
        let (_, teardown_follow) = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::EnterLickMode {
                lick_id: lick.id.clone(),
                duration_s: dur,
            },
        );

        a.licks.active_lick = Some(lick.clone());
        a.licks.ephemeral_loop_draft.clear();
        sync_timeline_waveform_borrowed(&mut a);

        // Clear persisted song loops view state & use ephemeral session-only A-B loop with full-Lick repeat default.
        a.saved_loops.clear();

        // Load single audio file into MpvPlayer with full-Lick repeat enabled by default.
        let mut tracks = BTreeMap::new();
        tracks.insert("full".to_string(), audio_path.to_string_lossy().to_string());
        a.player.load_song(&lick_slug, tracks, dur);
        a.player.clear_ab_loop(true);

        // Track active BIAS FX 2 Preset across unlinked Licks and skip redundant MIDI sends.
        let all = BiasLibrary::global().list_presets();
        let preset_exists = |uuid: &str| all.iter().any(|p| p.uuid == uuid);
        let send_uuid = if !was_in_lick {
            let song_preset_uuid = match a.setup_session.active_setup() {
                ActiveSetup::StandalonePreset { uuid, .. } if !uuid.is_empty() => {
                    Some(uuid.clone())
                }
                _ => None,
            };
            a.licks.preset_tracker.enter_from_song(
                song_preset_uuid.as_deref(),
                lick.preset_uuid.as_deref(),
                preset_exists,
            )
        } else {
            a.licks
                .preset_tracker
                .switch_lick(lick.preset_uuid.as_deref(), preset_exists)
        };
        let target = send_uuid.map(|uuid| SwitchTarget {
            preset_uuid: uuid,
            local_scene: Some(1),
        });
        (
            target,
            teardown_follow,
            a.dropdowns.is_open(ToolbarDropdown::Looper),
        )
    };

    run_playback_followups(app, teardown_follow);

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
    let (ctx, diverged, saved_mode, stop_follow) = {
        let mut a = app.borrow_mut();
        let (_, stop_follow) = dispatch_playback_borrowed(&mut a, PlaybackIntent::StopLickPreview);
        let diverged = a.licks.preset_tracker.diverged_from_song();
        let saved_mode = a.licks.saved_song_mode_before_lick.take();
        let ctx = a.licks.return_context.take();
        a.licks.active_lick = None;
        a.licks.ephemeral_loop_draft.clear();
        a.licks.preset_tracker.reset();
        (ctx, diverged, saved_mode, stop_follow)
    };
    run_playback_followups(app, stop_follow);
    let Some(ctx) = ctx else {
        let mut a = app.borrow_mut();
        apply_lick_mode_chrome(&mut a);
        update_loop_controls(&a);
        refresh_player_widgets(&a);
        return;
    };

    let plan = {
        let mut a = app.borrow_mut();
        let all_presets = BiasLibrary::global().list_presets();
        a.run_setup_transition(|session, catalog| {
            session.return_from_lick_mode(
                catalog,
                &all_presets,
                crate::setup_session::LickExitRequest {
                    song_slug: &ctx.song_slug,
                    preset_uuid: ctx.preset_uuid.as_deref(),
                    preset_set_id: ctx.preset_set_id.as_deref(),
                    playhead_s: ctx.playhead_s,
                    bias_preset_diverged: diverged,
                },
                |uuid| BiasLibrary::global().resolve_bias_scene(uuid),
            )
        })
    };

    let song_opt = plan
        .song_loaded
        .clone()
        .or_else(|| app.borrow().setup_session.song().cloned());

    let Some(song) = song_opt else {
        let mut a = app.borrow_mut();
        apply_lick_mode_chrome(&mut a);
        update_loop_controls(&a);
        refresh_player_widgets(&a);
        return;
    };

    // Defensive layout rebuild only if the underlying GTK shell does not match the return Song.
    let layout_matches = app
        .borrow()
        .layout
        .as_ref()
        .is_some_and(|l| l.slug == song.slug);
    if !layout_matches {
        render_song_info(app, song.clone(), true, true, true);
    }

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
            scene_marker_times: a.setup_session.markers().iter().map(|m| m.time).collect(),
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
        a.player
            .load_song(&song.slug, song.tracks.clone(), song.duration);
        a.saved_loops = song.loops.clone();
        a.editing_loop_id = None;
        a.editing_loop_entry = None;

        let coord_plan = a.playback_coord.handle(PlaybackIntent::ExitLickMode {
            song: snapshot,
            mix_mode: restored_mix,
            position_s: clamped_pos,
        });
        let follow = execute_playback_plan_borrowed(&mut a, &coord_plan);
        sync_timeline_waveform_borrowed(&mut a);
        if let Some(ref ab) = a.auto_btn {
            ab.set_sensitive(plan.auto_btn_sensitive);
        }
        refresh_edit_set_bar(&a);
        refresh_play_metronome_beats(&a);
        apply_lick_mode_chrome(&mut a);
        (follow, a.dropdowns.is_open(ToolbarDropdown::Looper))
    };

    run_playback_followups(app, follow);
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
    let _ = dispatch_playback_borrowed(a, PlaybackIntent::StopLickPreview);
    a.licks.active_lick = None;
    a.licks.preset_tracker.reset();
    a.licks.ephemeral_loop_draft.clear();
    a.licks.return_context = None;
    a.licks.saved_song_mode_before_lick = None;
    apply_lick_mode_chrome(a);
    update_loop_controls(a);
}

pub(super) fn apply_lick_mode_chrome(a: &mut App) {
    let in_lick = a.licks.in_lick_mode();
    let gate = song_only_action_gate(in_lick);

    // Header center: swap [Song Title ▾] with [LICK badge + title + ← <Song>]
    if let Some(ref sb) = a.songs_btn {
        sb.set_visible(!in_lick);
    }
    if let Some(ref lbox) = a.licks.header_lick_box {
        lbox.set_visible(in_lick);
    }
    if let Some(ref lick) = a.licks.active_lick {
        if let Some(ref lbl) = a.licks.header_lick_title {
            lbl.set_text(&lick.title);
        }
        if let Some(ref rbtn) = a.licks.header_return_btn {
            if let Some(ref ctx) = a.licks.return_context {
                rbtn.set_label(&format!("← {}", ctx.song_title));
                rbtn.set_visible(true);
            } else {
                rbtn.set_visible(false);
            }
        }
    }

    // Audio Mix button & Scene Picker <-> single-track Lick info strip (preserving A-B quick controls sibling box)
    if let Some(ref btn) = a.mix_btn {
        btn.set_visible(!in_lick);
    }
    if let Some(ref sb) = a.scene_semaphore_box {
        sb.set_visible(!in_lick);
    }
    if let Some(ref meta) = a.licks.info_meta_box {
        clear_box(meta);
        if let Some(ref lick) = a.licks.active_lick {
            if let Some(ref pn) = lick.preset_name {
                let p = Label::builder().label(pn).build();
                p.add_css_class("lick-badge-preset");
                meta.append(&p);
            }
            let dur = Label::builder()
                .label(format!("{:.1}s", lick.duration_s))
                .build();
            dur.add_css_class("song-row-dur");
            meta.append(&dur);
            if let Some(ref k) = lick.key {
                let l = Label::builder().label(k).build();
                l.add_css_class("song-pill");
                meta.append(&l);
            }
            if let Some(bpm) = lick.bpm {
                let l = Label::builder().label(format!("{bpm} BPM")).build();
                l.add_css_class("song-pill");
                meta.append(&l);
            }
        }
    }
    if let Some(ref strip) = a.licks.info_strip {
        strip.set_visible(in_lick);
    }
    refresh_lick_ab_controls(a);

    // Song-only actions gated with tooltip "Return to Song to use"
    if in_lick {
        if a.licks.saved_song_only_tooltips.is_none() {
            a.licks.saved_song_only_tooltips = Some([
                a.edit_btn
                    .as_ref()
                    .and_then(|b| b.tooltip_text().map(|s| s.to_string())),
                a.rec_btn
                    .as_ref()
                    .and_then(|b| b.tooltip_text().map(|s| s.to_string())),
                a.practice_rec_btn
                    .as_ref()
                    .and_then(|b| b.tooltip_text().map(|s| s.to_string())),
                a.practice_btn
                    .as_ref()
                    .and_then(|b| b.tooltip_text().map(|s| s.to_string())),
            ]);
        }
        for btn in [
            &a.edit_btn,
            &a.rec_btn,
            &a.practice_rec_btn,
            &a.practice_btn,
        ]
        .into_iter()
        .flatten()
        {
            btn.set_sensitive(gate.enabled);
            btn.set_tooltip_text(gate.tooltip);
        }
    } else {
        let saved = a.licks.saved_song_only_tooltips.take();
        let btns = [
            &a.edit_btn,
            &a.rec_btn,
            &a.practice_rec_btn,
            &a.practice_btn,
        ];
        for (idx, btn_opt) in btns.into_iter().enumerate() {
            if let Some(btn) = btn_opt {
                btn.set_sensitive(gate.enabled);
                if let Some(ref saved_tips) = saved {
                    btn.set_tooltip_text(saved_tips[idx].as_deref());
                }
            }
        }
    }
}

pub(super) fn draw_lick_timeline(cr: &Context, width: f64, a: &App) {
    let pal = a.theme_registry.palette();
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
    let make_chip = |label: &str| {
        let btn = Button::with_label(label);
        btn.add_css_class("lick-chip");
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        btn
    };
    let set_a_btn = make_chip("Set A");
    let app_a = app.clone();
    set_a_btn.connect_clicked(move |_| lick_set_loop_a(&app_a));

    let set_b_btn = make_chip("Set B");
    let app_b = app.clone();
    set_b_btn.connect_clicked(move |_| lick_set_loop_b(&app_b));

    let clear_btn = make_chip("Clear");
    let app_c = app.clone();
    clear_btn.connect_clicked(move |_| lick_clear_loop(&app_c));

    (set_a_btn, set_b_btn, clear_btn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lick_library::LICK_EPHEMERAL_NUDGE_S;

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
        let mut coord = PlaybackCoordinator::new();
        let _ = coord.handle(PlaybackIntent::SwitchSong {
            song: return_song.clone(),
        });
        let _ = coord.handle(PlaybackIntent::EnterLickMode {
            lick_id: "l1".to_string(),
            duration_s: 10.0,
        });
        assert!(coord.state().loops.is_empty());
        let _ = coord.handle(PlaybackIntent::SetLickEphemeralLoop {
            start_s: 2.0,
            end_s: 5.1,
            seek: false,
        });
        assert_eq!(coord.state().loop_range, Some((2.0, 5.1)));
        assert!(coord.state().loops.is_empty());
        let _ = coord.handle(PlaybackIntent::ClearLickEphemeralLoop);
        assert_eq!(coord.state().loop_range, None);
        let _ = coord.handle(PlaybackIntent::ExitLickMode {
            song: return_song,
            mix_mode: "full".to_string(),
            position_s: 15.0,
        });
        assert!(!coord.state().lick_mode);
        assert_eq!(coord.state().loops, vec![saved_loop]);
        draft.clear();
    }
}
