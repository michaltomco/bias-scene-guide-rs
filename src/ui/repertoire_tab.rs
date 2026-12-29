use super::*;
use crate::repertoire::{
    RepertoireFilter, RepertoireLoopRow, RepertoireQueueSeed, RepertoireSongRow, RepertoireSort,
    RepertoireStatus, build_quick_queue_seeds, project_repertoire, seed_for_loop, seed_for_song,
};
use crate::song_catalog::MasteryState;

/// Active tab inside the `[Song Title ▾]` floating overlay.
///
/// Defaults to [`SongsDialogTab::Catalog`] on fresh launch and stays in session
/// memory when reopening the overlay during the same session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SongsDialogTab {
    #[default]
    Catalog,
    Parts,
    Playlists,
}

#[derive(Clone, Default)]
pub(super) struct RepertoireUiWidgets {
    pub(super) tab_catalog_btn: Option<Button>,
    pub(super) tab_parts_btn: Option<Button>,
    pub(super) tab_playlists_btn: Option<Button>,
    pub(super) catalog_pane: Option<gtk4::Box>,
    pub(super) parts_pane: Option<gtk4::Box>,
    pub(super) parts_scroll: Option<ScrolledWindow>,
    pub(super) parts_rows_box: Option<gtk4::Box>,
    pub(super) filter_btns: Vec<(RepertoireFilter, Button)>,
    pub(super) sort_btn: Option<Button>,
    pub(super) quick_queue_btn: Option<Button>,
    pub(super) error_lbl: Option<Label>,
}

pub(super) const SONGS_DRAWER_MAX_W: i32 = 460;
pub(super) const SONGS_DRAWER_SIDE_PAD: i32 = 16;

/// Compute a drawer width that fits cleanly inside the card width at both `520px` and `1040px`
/// without horizontal overflow.
pub(super) fn songs_drawer_width_for_card(card_w: i32) -> i32 {
    (card_w - SONGS_DRAWER_SIDE_PAD * 2).clamp(280, SONGS_DRAWER_MAX_W)
}

pub(super) fn next_repertoire_sort(sort: RepertoireSort) -> RepertoireSort {
    match sort {
        RepertoireSort::Suggested => RepertoireSort::Weakest,
        RepertoireSort::Weakest => RepertoireSort::Title,
        RepertoireSort::Title => RepertoireSort::Suggested,
    }
}

pub(super) fn repertoire_sort_label(sort: RepertoireSort) -> &'static str {
    match sort {
        RepertoireSort::Suggested => "Sort: Suggested",
        RepertoireSort::Weakest => "Sort: Weakest",
        RepertoireSort::Title => "Sort: Title",
    }
}

pub(super) fn format_speed_pct(pct: Option<u16>) -> Option<String> {
    pct.map(|v| format!("{v}%"))
}

/// Song rows never show a `Learned` pill — learned songs show only `N/N` and chevron.
pub(super) fn show_song_status_pill(status: RepertoireStatus) -> bool {
    status != RepertoireStatus::Learned
}

/// Returns the number of queued seeds, excluding rows pinned out of the active filter.
pub(super) fn quick_queue_count(rows: &[RepertoireSongRow]) -> usize {
    build_quick_queue_seeds(rows).len()
}

/// Builds the quick-queue seeds for the visible rows, excluding pinned-out-of-filter rows.
pub(super) fn quick_queue_seeds(rows: &[RepertoireSongRow]) -> Vec<RepertoireQueueSeed> {
    build_quick_queue_seeds(rows)
}

pub(super) fn repertoire_status_pill_class(status: RepertoireStatus) -> &'static str {
    match status {
        RepertoireStatus::InProgress => "rep-pill-progress",
        RepertoireStatus::NotStarted => "rep-pill-not-started",
        RepertoireStatus::NoLoops => "rep-pill-no-loops",
        RepertoireStatus::Learned => "rep-pill-learned",
    }
}

pub(super) fn mastery_pill_class(mastery: MasteryState) -> &'static str {
    match mastery {
        MasteryState::NotStarted => "rep-pill-not-started",
        MasteryState::InProgress => "rep-pill-progress",
        MasteryState::Learned => "rep-pill-learned",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct JumpToLoopPlan {
    pub(super) reload_song: bool,
    pub(super) enable_looper: bool,
    pub(super) select_loop: bool,
    pub(super) seek_to_start: bool,
    pub(super) start_playback: bool,
}

#[allow(clippy::too_many_arguments)] // Pure decision helper taking explicit scalar state flags.
pub(super) fn plan_jump_to_loop(
    active_slug: Option<&str>,
    in_lick_mode: bool,
    target_slug: &str,
    target_loop_id: &str,
    selected_loop_id: Option<&str>,
    looper_enabled: bool,
    cur_playing: bool,
    count_in_active: bool,
) -> JumpToLoopPlan {
    let reload_song = in_lick_mode || active_slug != Some(target_slug);
    let already_selected = !reload_song && selected_loop_id == Some(target_loop_id);
    JumpToLoopPlan {
        reload_song,
        enable_looper: reload_song || !looper_enabled,
        select_loop: reload_song || !already_selected,
        seek_to_start: true,
        start_playback: reload_song || (!cur_playing && !count_in_active),
    }
}

/// Draw an upward-triangle-over-line (`⏏`) icon for loading a 0-loop Song paused.
fn draw_load_song_icon(cr: &gtk4::cairo::Context, w: f64, h: f64) {
    let cx = w * 0.5;
    let cy = h * 0.5;
    cr.set_source_rgba(0.08, 0.06, 0.02, 1.0);
    // Upward triangle
    cr.move_to(cx, cy - 4.5);
    cr.line_to(cx - 4.5, cy + 1.0);
    cr.line_to(cx + 4.5, cy + 1.0);
    cr.close_path();
    let _ = cr.fill();
    // Horizontal bar beneath
    cr.rectangle(cx - 4.5, cy + 2.8, 9.0, 1.8);
    let _ = cr.fill();
}

/// Draw a compact right-pointing play triangle (`▶`) for jumping to a Loop.
fn draw_jump_loop_icon(cr: &gtk4::cairo::Context, w: f64, h: f64) {
    let cx = w * 0.5;
    let cy = h * 0.5;
    cr.set_source_rgba(0.08, 0.06, 0.02, 1.0);
    cr.move_to(cx - 3.5, cy - 4.5);
    cr.line_to(cx + 4.5, cy);
    cr.line_to(cx - 3.5, cy + 4.5);
    cr.close_path();
    let _ = cr.fill();
}

/// Build the segmented `Catalog | Parts | Playlists (N)` tab strip at the top of `songs_drawer`.
pub(super) fn build_songs_tab_strip(app: &Rc<RefCell<App>>) -> (gtk4::Box, Button, Button, Button) {
    let strip = gtk4::Box::new(Orientation::Horizontal, 4);
    strip.add_css_class("rep-tab-strip");
    strip.set_hexpand(true);

    let seg = gtk4::Box::new(Orientation::Horizontal, 2);
    seg.add_css_class("practice-seg-group");
    seg.set_hexpand(true);
    seg.set_homogeneous(true);

    let catalog_btn = Button::with_label("Catalog");
    catalog_btn.add_css_class("practice-seg-btn");
    catalog_btn.add_css_class("rep-tab-btn");
    catalog_btn.add_css_class("seg-on");
    catalog_btn.set_focusable(false);
    catalog_btn.set_focus_on_click(false);
    let app_cat = app.clone();
    catalog_btn.connect_clicked(move |_| {
        set_songs_dialog_tab(&app_cat, SongsDialogTab::Catalog);
    });

    let parts_btn = Button::with_label("Parts");
    parts_btn.add_css_class("practice-seg-btn");
    parts_btn.add_css_class("rep-tab-btn");
    parts_btn.set_focusable(false);
    parts_btn.set_focus_on_click(false);
    let app_parts = app.clone();
    parts_btn.connect_clicked(move |_| {
        set_songs_dialog_tab(&app_parts, SongsDialogTab::Parts);
    });

    let playlists_btn = Button::with_label("Playlists (0)");
    playlists_btn.add_css_class("practice-seg-btn");
    playlists_btn.add_css_class("rep-tab-btn");
    playlists_btn.set_focusable(false);
    playlists_btn.set_focus_on_click(false);
    let app_pl = app.clone();
    playlists_btn.connect_clicked(move |_| {
        set_songs_dialog_tab(&app_pl, SongsDialogTab::Playlists);
    });

    seg.append(&catalog_btn);
    seg.append(&parts_btn);
    seg.append(&playlists_btn);
    strip.append(&seg);

    let close_btn = Button::with_label("×");
    close_btn.add_css_class("edit-del");
    close_btn.set_focusable(false);
    close_btn.set_focus_on_click(false);
    close_btn.set_tooltip_text(Some("Close"));
    let app_cl = app.clone();
    close_btn.connect_clicked(move |_| set_songs_open(&app_cl, false));
    strip.append(&close_btn);

    (strip, catalog_btn, parts_btn, playlists_btn)
}

pub(super) struct PartsPaneWidgets {
    pub(super) pane: gtk4::Box,
    pub(super) scroll: ScrolledWindow,
    pub(super) rows_box: gtk4::Box,
    pub(super) filter_btns: Vec<(RepertoireFilter, Button)>,
    pub(super) sort_btn: Button,
    pub(super) quick_queue_btn: Button,
    pub(super) error_lbl: Label,
}

/// Build the `Parts` (Repertoire overview) pane placed inside `songs_drawer`.
pub(super) fn build_parts_pane(
    app: &Rc<RefCell<App>>,
    initial_sort: RepertoireSort,
) -> PartsPaneWidgets {
    let pane = gtk4::Box::new(Orientation::Vertical, 6);
    pane.add_css_class("rep-pane");
    pane.set_visible(false);

    let controls = gtk4::Box::new(Orientation::Horizontal, 4);
    controls.add_css_class("rep-controls-row");
    controls.set_hexpand(true);

    let chips_box = gtk4::Box::new(Orientation::Horizontal, 3);
    chips_box.set_hexpand(true);
    let filters = [
        (RepertoireFilter::All, "All"),
        (RepertoireFilter::InProgress, "In Progress"),
        (RepertoireFilter::Learned, "Learned"),
        (RepertoireFilter::NotStarted, "Not Started"),
    ];
    let mut filter_btns = Vec::with_capacity(filters.len());
    for (filter, label) in filters {
        let chip = Button::with_label(label);
        chip.add_css_class("rep-chip");
        if filter == RepertoireFilter::All {
            chip.add_css_class("rep-chip-on");
        }
        chip.set_focusable(false);
        chip.set_focus_on_click(false);
        let app_f = app.clone();
        chip.connect_clicked(move |_| {
            {
                let mut a = app_f.borrow_mut();
                a.repertoire.set_filter(filter);
            }
            rebuild_parts_rows(&app_f);
        });
        chips_box.append(&chip);
        filter_btns.push((filter, chip));
    }
    controls.append(&chips_box);

    let sort_btn = Button::with_label(repertoire_sort_label(initial_sort));
    sort_btn.add_css_class("rep-sort-btn");
    sort_btn.set_tooltip_text(Some("Cycle sort order (Suggested / Weakest / Title)"));
    sort_btn.set_focusable(false);
    sort_btn.set_focus_on_click(false);
    let app_s = app.clone();
    sort_btn.connect_clicked(move |_| {
        let next = {
            let mut a = app_s.borrow_mut();
            let next = next_repertoire_sort(a.repertoire.sort);
            a.repertoire.set_sort(next);
            next
        };
        if let Some(ref btn) = app_s.borrow().repertoire_ui.sort_btn {
            btn.set_label(repertoire_sort_label(next));
        }
        schedule_prefs_save(&app_s, true);
        rebuild_parts_rows(&app_s);
    });
    controls.append(&sort_btn);

    let quick_queue_btn = Button::with_label("⚡ 0");
    quick_queue_btn.add_css_class("rep-quick-btn");
    quick_queue_btn.set_tooltip_text(Some("Queue filtered items into Practice Routine"));
    quick_queue_btn.set_focusable(false);
    quick_queue_btn.set_focus_on_click(false);
    let app_qq = app.clone();
    quick_queue_btn.connect_clicked(move |_| {
        let seeds = {
            let a = app_qq.borrow();
            let sources = a.catalog.list_repertoire_songs();
            let rows = project_repertoire(&sources, &a.repertoire);
            quick_queue_seeds(&rows)
        };
        if !seeds.is_empty() {
            set_songs_open(&app_qq, false);
            start_quick_queue_from_repertoire(&app_qq, seeds);
        }
    });
    controls.append(&quick_queue_btn);

    pane.append(&controls);

    let error_lbl = Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    error_lbl.add_css_class("rep-error-lbl");
    pane.append(&error_lbl);

    let scroll = ScrolledWindow::new();
    scroll.add_css_class("edit-scroll");
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_overlay_scrolling(true);
    scroll.set_kinetic_scrolling(false);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(260);
    scroll.set_focusable(false);

    let rows_box = gtk4::Box::new(Orientation::Vertical, 4);
    scroll.set_child(Some(&rows_box));
    pane.append(&scroll);

    PartsPaneWidgets {
        pane,
        scroll,
        rows_box,
        filter_btns,
        sort_btn,
        quick_queue_btn,
        error_lbl,
    }
}

pub(super) fn set_songs_dialog_tab(app: &Rc<RefCell<App>>, tab: SongsDialogTab) {
    {
        let mut a = app.borrow_mut();
        a.songs_tab = tab;
        sync_songs_dialog_tab_visibility(&a);
    }
    match tab {
        SongsDialogTab::Catalog => rebuild_songs_rows(app),
        SongsDialogTab::Parts => rebuild_parts_rows(app),
        SongsDialogTab::Playlists => rebuild_playlists_tab(app),
    }
    reposition_songs_drawer(&app.borrow());
}

pub(super) fn sync_songs_dialog_tab_visibility(a: &App) {
    let is_cat = a.songs_tab == SongsDialogTab::Catalog;
    let is_parts = a.songs_tab == SongsDialogTab::Parts;
    let is_pl = a.songs_tab == SongsDialogTab::Playlists;
    let pl_count = a.routines.playlist_store.all().len();
    if let Some(ref btn) = a.repertoire_ui.tab_catalog_btn {
        if is_cat {
            btn.add_css_class("seg-on");
        } else {
            btn.remove_css_class("seg-on");
        }
    }
    if let Some(ref btn) = a.repertoire_ui.tab_parts_btn {
        if is_parts {
            btn.add_css_class("seg-on");
        } else {
            btn.remove_css_class("seg-on");
        }
    }
    if let Some(ref btn) = a.repertoire_ui.tab_playlists_btn {
        btn.set_label(&format!("Playlists ({pl_count})"));
        if is_pl {
            btn.add_css_class("seg-on");
        } else {
            btn.remove_css_class("seg-on");
        }
    }
    if let Some(ref pane) = a.repertoire_ui.catalog_pane {
        pane.set_visible(is_cat);
    }
    if let Some(ref pane) = a.repertoire_ui.parts_pane {
        pane.set_visible(is_parts);
    }
    if let Some(ref pane) = a.playlists_tab.root {
        pane.set_visible(is_pl);
    }
}

pub(super) fn reposition_songs_drawer(a: &App) {
    let (Some(drawer), Some(btn)) = (a.songs_drawer.as_ref(), a.songs_btn.as_ref()) else {
        return;
    };
    let target_w = songs_drawer_width_for_card(a.size.0.max(520));
    drawer.set_size_request(target_w, -1);
    match a.songs_tab {
        SongsDialogTab::Catalog => {
            if let Some(ref scroll) = a.songs_scroll {
                let extra_h = (if a
                    .songs_link_box
                    .as_ref()
                    .map(|b| b.is_visible())
                    .unwrap_or(false)
                {
                    38
                } else {
                    0
                }) + 68;
                position_card_popup(a, drawer, scroll, btn, extra_h);
            }
        }
        SongsDialogTab::Playlists => {
            if let Some(ref scroll) = a.playlists_tab.playlists_scroll {
                position_card_popup(a, drawer, scroll, btn, 76);
            }
        }
        SongsDialogTab::Parts => {
            if let Some(ref scroll) = a.repertoire_ui.parts_scroll {
                let err_h = if a
                    .repertoire_ui
                    .error_lbl
                    .as_ref()
                    .map(|l| l.is_visible())
                    .unwrap_or(false)
                {
                    22
                } else {
                    0
                };
                position_card_popup(a, drawer, scroll, btn, 72 + err_h);
            }
        }
    }
}

fn set_parts_error(a: &App, msg: Option<&str>) {
    if let Some(ref lbl) = a.repertoire_ui.error_lbl {
        match msg {
            Some(text) if !text.is_empty() => {
                lbl.set_label(text);
                lbl.set_visible(true);
            }
            _ => {
                lbl.set_label("");
                lbl.set_visible(false);
            }
        }
    }
}

pub(super) fn rebuild_parts_rows(app: &Rc<RefCell<App>>) {
    let (rows_box, rows, filter, sort, expanded_slug, filter_btns, sort_btn, quick_queue_btn) = {
        let a = app.borrow();
        let Some(rb) = a.repertoire_ui.parts_rows_box.clone() else {
            return;
        };
        let sources = a.catalog.list_repertoire_songs();
        let rows = project_repertoire(&sources, &a.repertoire);
        (
            rb,
            rows,
            a.repertoire.filter,
            a.repertoire.sort,
            a.repertoire.expanded_slug.clone(),
            a.repertoire_ui.filter_btns.clone(),
            a.repertoire_ui.sort_btn.clone(),
            a.repertoire_ui.quick_queue_btn.clone(),
        )
    };

    for (f, btn) in filter_btns {
        if f == filter {
            btn.add_css_class("rep-chip-on");
        } else {
            btn.remove_css_class("rep-chip-on");
        }
    }
    if let Some(btn) = sort_btn {
        btn.set_label(repertoire_sort_label(sort));
    }
    let qq_count = quick_queue_count(&rows);
    if let Some(btn) = quick_queue_btn {
        btn.set_label(&format!("⚡ {qq_count}"));
        btn.set_sensitive(qq_count > 0);
    }

    clear_box(&rows_box);

    if rows.is_empty() {
        let empty = Label::builder()
            .label("No songs match this filter")
            .xalign(0.5)
            .hexpand(true)
            .build();
        empty.add_css_class("edit-empty");
        rows_box.append(&empty);
        return;
    }

    for row in rows {
        let is_expanded = expanded_slug.as_deref() == Some(row.slug.as_str());
        let card = gtk4::Box::new(Orientation::Vertical, 4);
        card.add_css_class("rep-song-card");
        if is_expanded {
            card.add_css_class("rep-song-card-expanded");
        }

        // Full-row clickable accordion header
        let hdr_btn = Button::new();
        hdr_btn.add_css_class("rep-song-hdr");
        hdr_btn.set_focusable(false);
        hdr_btn.set_focus_on_click(false);
        hdr_btn.set_hexpand(true);

        let hdr_box = gtk4::Box::new(Orientation::Horizontal, 6);
        hdr_box.set_hexpand(true);

        let title_lbl = Label::builder()
            .label(&row.title)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        title_lbl.add_css_class("rep-song-title");
        hdr_box.append(&title_lbl);

        if show_song_status_pill(row.status) {
            let pill = Label::new(Some(row.status.label()));
            pill.add_css_class("rep-pill");
            pill.add_css_class(repertoire_status_pill_class(row.status));
            hdr_box.append(&pill);
        }

        if row.total_loops > 0 {
            let frac = Label::new(Some(&format!("{}/{}", row.learned_count, row.total_loops)));
            frac.add_css_class("rep-frac");
            hdr_box.append(&frac);
        }

        let chev = Label::new(Some(if is_expanded { "▴" } else { "▾" }));
        chev.add_css_class("rep-chev");
        hdr_box.append(&chev);

        hdr_btn.set_child(Some(&hdr_box));
        let slug_toggle = row.slug.clone();
        let app_toggle = app.clone();
        hdr_btn.connect_clicked(move |_| {
            {
                let mut a = app_toggle.borrow_mut();
                set_parts_error(&a, None);
                a.repertoire.toggle_expand(&slug_toggle);
            }
            rebuild_parts_rows(&app_toggle);
        });

        let hdr_row = gtk4::Box::new(Orientation::Horizontal, 4);
        hdr_row.set_hexpand(true);
        hdr_row.append(&hdr_btn);

        let song_add_btn = Button::with_label("+");
        song_add_btn.add_css_class("rep-add-btn");
        song_add_btn.set_tooltip_text(Some("Add Song to Practice Routine"));
        song_add_btn.set_focusable(false);
        song_add_btn.set_focus_on_click(false);
        let slug_add = row.slug.clone();
        let app_add = app.clone();
        song_add_btn.connect_clicked(move |_| {
            quick_queue_repertoire_seed(&app_add, seed_for_song(&slug_add));
        });
        hdr_row.append(&song_add_btn);

        card.append(&hdr_row);

        if is_expanded {
            let sub_box = gtk4::Box::new(Orientation::Vertical, 3);
            sub_box.add_css_class("rep-sub-list");

            if row.status == RepertoireStatus::NoLoops || row.loops.is_empty() {
                let empty_row = gtk4::Box::new(Orientation::Horizontal, 6);
                empty_row.add_css_class("rep-loop-row");

                let msg = Label::builder()
                    .label("No saved Loops yet")
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                msg.add_css_class("rep-muted-lbl");
                empty_row.append(&msg);

                let load_btn = Button::new();
                load_btn.add_css_class("rep-primary-icon-btn");
                load_btn.set_tooltip_text(Some("Load Song"));
                load_btn.set_focusable(false);
                load_btn.set_focus_on_click(false);
                let icon = DrawingArea::new();
                icon.set_content_width(14);
                icon.set_content_height(14);
                icon.set_draw_func(|_da, cr, w, h| {
                    draw_load_song_icon(cr, w as f64, h as f64);
                });
                load_btn.set_child(Some(&icon));
                let slug_load = row.slug.clone();
                let app_load = app.clone();
                load_btn.connect_clicked(move |_| {
                    load_zero_loop_song(&app_load, &slug_load);
                });
                empty_row.append(&load_btn);

                sub_box.append(&empty_row);
            } else {
                for lp in &row.loops {
                    sub_box.append(&build_loop_sub_row(app, &row.slug, lp));
                }
            }

            card.append(&sub_box);
        }

        rows_box.append(&card);
    }
}

fn build_loop_sub_row(
    app: &Rc<RefCell<App>>,
    song_slug: &str,
    lp: &RepertoireLoopRow,
) -> gtk4::Box {
    let lrow = gtk4::Box::new(Orientation::Horizontal, 5);
    lrow.add_css_class("rep-loop-row");
    lrow.set_hexpand(true);

    let lbl = Label::builder()
        .label(&lp.label)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    lbl.add_css_class("rep-loop-lbl");
    lrow.append(&lbl);

    let pill_btn = Button::with_label(lp.mastery.label());
    pill_btn.add_css_class("rep-mastery-btn");
    pill_btn.add_css_class(mastery_pill_class(lp.mastery));
    pill_btn.set_tooltip_text(Some("Cycle Mastery State"));
    pill_btn.set_focusable(false);
    pill_btn.set_focus_on_click(false);
    let slug_c = song_slug.to_string();
    let id_c = lp.id.clone();
    let app_c = app.clone();
    pill_btn.connect_clicked(move |_| {
        on_cycle_loop_mastery_clicked(&app_c, &slug_c, &id_c);
    });
    lrow.append(&pill_btn);

    if let Some(speed_txt) = format_speed_pct(lp.best_clean_speed_pct) {
        let sp = Label::new(Some(&speed_txt));
        sp.add_css_class("rep-speed-lbl");
        lrow.append(&sp);
    }

    let play_btn = Button::new();
    play_btn.add_css_class("rep-primary-icon-btn");
    play_btn.set_tooltip_text(Some("Jump to Loop"));
    play_btn.set_focusable(false);
    play_btn.set_focus_on_click(false);
    let p_icon = DrawingArea::new();
    p_icon.set_content_width(14);
    p_icon.set_content_height(14);
    p_icon.set_draw_func(|_da, cr, w, h| {
        draw_jump_loop_icon(cr, w as f64, h as f64);
    });
    play_btn.set_child(Some(&p_icon));
    let slug_j = song_slug.to_string();
    let id_j = lp.id.clone();
    let start_s = lp.start_s;
    let app_j = app.clone();
    play_btn.connect_clicked(move |_| {
        jump_to_loop(&app_j, &slug_j, &id_j, start_s);
    });
    lrow.append(&play_btn);

    let loop_add_btn = Button::with_label("+");
    loop_add_btn.add_css_class("rep-add-btn");
    loop_add_btn.set_tooltip_text(Some("Add Loop to Practice Routine"));
    loop_add_btn.set_focusable(false);
    loop_add_btn.set_focus_on_click(false);
    let slug_add = song_slug.to_string();
    let id_add = lp.id.clone();
    let app_add = app.clone();
    loop_add_btn.connect_clicked(move |_| {
        quick_queue_repertoire_seed(&app_add, seed_for_loop(&slug_add, &id_add));
    });
    lrow.append(&loop_add_btn);

    lrow
}

fn on_cycle_loop_mastery_clicked(app: &Rc<RefCell<App>>, slug: &str, loop_id: &str) {
    let refresh_active = {
        let mut a = app.borrow_mut();
        match a.catalog.cycle_loop_mastery(slug, loop_id) {
            Ok(new_mastery) => {
                set_parts_error(&a, None);
                a.repertoire.on_inline_mastery_cycled(slug);
                let is_active = a.setup_session.song().is_some_and(|s| s.slug == slug);
                if is_active {
                    if let Some(lp) = a.saved_loops.iter_mut().find(|l| l.id == loop_id) {
                        lp.mastery = new_mastery;
                    }
                    if let Some(song) = a.setup_session.song_mut()
                        && let Some(lp) = song.loops.iter_mut().find(|l| l.id == loop_id)
                    {
                        lp.mastery = new_mastery;
                    }
                    if let Some(ref tl) = a.timeline {
                        tl.queue_draw();
                    }
                }
                is_active
            }
            Err(err) => {
                eprintln!("failed to cycle loop mastery for {slug}/{loop_id}: {err}");
                set_parts_error(&a, Some(&format!("Could not save mastery: {err}")));
                reposition_songs_drawer(&a);
                return;
            }
        }
    };

    if refresh_active {
        rebuild_loop_rows(app);
    }
    rebuild_parts_rows(app);
}

fn load_zero_loop_song(app: &Rc<RefCell<App>>, slug: &str) {
    set_songs_open(app, false);
    // Loads Song paused/ready via the normal Catalog song-load path.
    load_song_by_slug_into_app(app, slug);
}

fn jump_to_loop(app: &Rc<RefCell<App>>, slug: &str, loop_id: &str, start_s: f64) {
    notify_out_of_band_navigation(app, slug, Some(loop_id));
    set_songs_open(app, false);

    let plan = {
        let a = app.borrow();
        let active_slug = a.setup_session.song().map(|s| s.slug.as_str());
        plan_jump_to_loop(
            active_slug,
            a.licks.in_lick_mode(),
            slug,
            loop_id,
            a.pb().selected_loop_id.as_deref(),
            a.pb().loop_enabled,
            a.pb().playing,
            a.play_metro.is_count_in_active(),
        )
    };

    if plan.reload_song {
        // Restores the Song's default/last-used Preset or Preset Set and derives
        // `will_auto_switch` post-switch per CODING_STANDARDS.md rule 3.
        // Skip a second out-of-band notification because `jump_to_loop` already
        // notified with the specific `(slug, Some(loop_id))` target above.
        load_song_by_slug_inner(app, slug, false);
    }
    if plan.enable_looper {
        set_looper_enabled(app, true);
    }
    if plan.select_loop {
        select_saved_loop(app, loop_id);
    }
    if plan.seek_to_start && !app.borrow().play_metro.is_count_in_active() {
        seek_to(app, start_s, true);
    }
    if plan.start_playback
        && !app.borrow().pb().playing
        && !app.borrow().play_metro.is_count_in_active()
    {
        toggle_play(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repertoire::RepertoireViewState;
    use crate::song_catalog::{RepertoireSongSource, SavedLoop, SongCatalog};
    use std::path::PathBuf;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "fretline_rep_tab_test_{tag}_{}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_loop(id: &str, label: &str, mastery: MasteryState, speed: Option<u16>) -> SavedLoop {
        SavedLoop {
            id: id.to_string(),
            label: label.to_string(),
            start_s: 10.0,
            end_s: 20.0,
            start_coord: None,
            end_coord: None,
            mastery,
            best_clean_speed_pct: speed,
            practice_time_s: 0,
            last_practiced_at: None,
        }
    }

    #[test]
    fn songs_dialog_tab_defaults_to_catalog() {
        assert_eq!(SongsDialogTab::default(), SongsDialogTab::Catalog);
    }

    #[test]
    fn song_rows_never_show_learned_status_pill() {
        assert!(!show_song_status_pill(RepertoireStatus::Learned));
        assert!(show_song_status_pill(RepertoireStatus::InProgress));
        assert!(show_song_status_pill(RepertoireStatus::NotStarted));
        assert!(show_song_status_pill(RepertoireStatus::NoLoops));
    }

    #[test]
    fn sort_cycle_and_labels_round_trip() {
        let s0 = RepertoireSort::Suggested;
        assert_eq!(repertoire_sort_label(s0), "Sort: Suggested");
        let s1 = next_repertoire_sort(s0);
        assert_eq!(s1, RepertoireSort::Weakest);
        assert_eq!(repertoire_sort_label(s1), "Sort: Weakest");
        let s2 = next_repertoire_sort(s1);
        assert_eq!(s2, RepertoireSort::Title);
        assert_eq!(repertoire_sort_label(s2), "Sort: Title");
        assert_eq!(next_repertoire_sort(s2), RepertoireSort::Suggested);
    }

    #[test]
    fn drawer_width_fits_520_and_1040_without_overflow() {
        let w520 = songs_drawer_width_for_card(520);
        assert!(w520 <= 520 - 2 * SONGS_DRAWER_SIDE_PAD);
        assert_eq!(w520, SONGS_DRAWER_MAX_W);

        let w1040 = songs_drawer_width_for_card(1040);
        assert!(w1040 <= 1040 - 2 * SONGS_DRAWER_SIDE_PAD);
        assert_eq!(w1040, SONGS_DRAWER_MAX_W);
    }

    #[test]
    fn quick_queue_count_excludes_pinned_out_of_filter_rows() {
        let sources = vec![
            RepertoireSongSource {
                slug: "song-a".to_string(),
                title: "Song A".to_string(),
                duration: 120.0,
                loops: vec![make_loop(
                    "l1",
                    "Chorus",
                    MasteryState::InProgress,
                    Some(80),
                )],
            },
            RepertoireSongSource {
                slug: "song-b".to_string(),
                title: "Song B".to_string(),
                duration: 150.0,
                loops: vec![make_loop("l2", "Verse", MasteryState::Learned, Some(100))],
            },
        ];

        let mut view = RepertoireViewState::default();
        view.set_filter(RepertoireFilter::InProgress);
        view.toggle_expand("song-a");
        view.on_inline_mastery_cycled("song-a");

        // Simulate song-a graduating to Learned while pinned in InProgress filter.
        let mut updated = sources.clone();
        updated[0].loops[0].mastery = MasteryState::Learned;
        let projected = project_repertoire(&updated, &view);
        assert_eq!(projected.len(), 1);
        assert!(projected[0].pinned_by_expansion);
        assert_eq!(quick_queue_count(&projected), 0);

        // Closing overlay clears pin so song-a disappears from InProgress filter.
        view.on_overlay_closed();
        assert!(project_repertoire(&updated, &view).is_empty());
    }

    #[test]
    fn plan_jump_to_loop_handles_same_song_different_song_and_lick_mode() {
        // Different song: reloads, enables looper, selects loop, seeks, starts playback.
        assert_eq!(
            plan_jump_to_loop(Some("a"), false, "b", "l1", Some("l1"), true, true, false),
            JumpToLoopPlan {
                reload_song: true,
                enable_looper: true,
                select_loop: true,
                seek_to_start: true,
                start_playback: true,
            }
        );

        // Same song, already selected loop, paused: skips reload & select (avoids toggle-off bug!), starts playback.
        assert_eq!(
            plan_jump_to_loop(Some("a"), false, "a", "l1", Some("l1"), true, false, false),
            JumpToLoopPlan {
                reload_song: false,
                enable_looper: false,
                select_loop: false,
                seek_to_start: true,
                start_playback: true,
            }
        );

        // Same song, different loop, already playing: skips reload & toggle_play, selects loop and seeks.
        assert_eq!(
            plan_jump_to_loop(Some("a"), false, "a", "l2", Some("l1"), true, true, false),
            JumpToLoopPlan {
                reload_song: false,
                enable_looper: false,
                select_loop: true,
                seek_to_start: true,
                start_playback: false,
            }
        );

        // Lick mode active: must reload target song even if underlying slug matches.
        assert!(
            plan_jump_to_loop(Some("a"), true, "a", "l1", Some("l1"), true, false, false)
                .reload_song
        );
    }

    #[test]
    fn user_prefs_repertoire_sort_round_trips_on_disk() {
        let dir = make_temp_dir("prefs_sort");
        let path = dir.join("state.json");
        let mut p = crate::prefs::load_prefs(&path);
        assert_eq!(p.repertoire_sort, RepertoireSort::Suggested);

        p.repertoire_sort = RepertoireSort::Weakest;
        crate::prefs::save_prefs(&path, &p).unwrap();

        let loaded = crate::prefs::load_prefs(&path);
        assert_eq!(loaded.repertoire_sort, RepertoireSort::Weakest);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cycle_loop_mastery_persists_and_pins_expanded_song() {
        let dir = make_temp_dir("cycle_pin");
        let songs_dir = dir.join("songs");
        let demo_dir = songs_dir.join("demo");
        std::fs::create_dir_all(&demo_dir).unwrap();
        std::fs::write(demo_dir.join("full.flac"), b"dummy").unwrap();
        let songs_json = dir.join("songs.json");
        std::fs::write(
            &songs_json,
            r#"{
  "songs": [
    {
      "slug": "demo",
      "title": "Demo Song",
      "duration": 100.0,
      "loops": [
        { "id": "lp1", "label": "Verse", "start_s": 10.0, "end_s": 20.0, "mastery": "not_started" }
      ]
    }
  ]
}"#,
        )
        .unwrap();

        let catalog = SongCatalog::new(songs_json, songs_dir);
        let mut view = RepertoireViewState::default();
        view.set_filter(RepertoireFilter::NotStarted);
        view.toggle_expand("demo");

        let m1 = catalog.cycle_loop_mastery("demo", "lp1").unwrap();
        assert_eq!(m1, MasteryState::InProgress);
        view.on_inline_mastery_cycled("demo");

        let projected = project_repertoire(&catalog.list_repertoire_songs(), &view);
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].slug, "demo");
        assert_eq!(projected[0].status, RepertoireStatus::InProgress);
        assert!(projected[0].pinned_by_expansion);
        assert_eq!(quick_queue_count(&projected), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_queue_seeds_and_single_add_queue_into_routine_store_and_active_session() {
        use crate::practice_routine::{
            ActiveSession, AutoPauseReason, PracticeSessionManager, QuickQueueOutcome,
            ResolvedTarget, RoutineItem, RoutineItemTarget, RoutineStore, RoutineTargetResolver,
            build_adhoc_routine,
        };

        struct StubResolver;
        impl RoutineTargetResolver for StubResolver {
            fn resolve(
                &self,
                target: &RoutineItemTarget,
                fallback: Option<&str>,
            ) -> ResolvedTarget {
                match target {
                    RoutineItemTarget::Song { song_slug } => ResolvedTarget::Found {
                        title: fallback.unwrap_or(song_slug).to_string(),
                        subtitle: String::new(),
                        duration_s: None,
                        default_preset_hint: None,
                    },
                    RoutineItemTarget::Loop {
                        song_slug, loop_id, ..
                    } => ResolvedTarget::Found {
                        title: fallback
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("{song_slug}/{loop_id}")),
                        subtitle: String::new(),
                        duration_s: None,
                        default_preset_hint: None,
                    },
                    RoutineItemTarget::Lick { lick_id } => ResolvedTarget::Found {
                        title: fallback.unwrap_or(lick_id).to_string(),
                        subtitle: String::new(),
                        duration_s: None,
                        default_preset_hint: None,
                    },
                }
            }
        }

        let sources = vec![
            RepertoireSongSource {
                slug: "song-a".to_string(),
                title: "Song A".to_string(),
                duration: 120.0,
                loops: vec![make_loop(
                    "weak",
                    "Solo",
                    MasteryState::InProgress,
                    Some(75),
                )],
            },
            RepertoireSongSource {
                slug: "song-b".to_string(),
                title: "Song B".to_string(),
                duration: 90.0,
                loops: vec![],
            },
            RepertoireSongSource {
                slug: "song-c".to_string(),
                title: "Song C".to_string(),
                duration: 150.0,
                loops: vec![make_loop("v1", "Verse", MasteryState::Learned, Some(100))],
            },
        ];

        // Filter to InProgress and pin song-c out of filter via expand + cycle.
        let mut view = RepertoireViewState::default();
        view.set_filter(RepertoireFilter::InProgress);
        view.toggle_expand("song-c");
        view.on_inline_mastery_cycled("song-c");
        let projected = project_repertoire(&sources, &view);
        let seeds = quick_queue_seeds(&projected);
        assert_eq!(seeds, vec![seed_for_loop("song-a", "weak")]);

        // Start ad-hoc routine from ⚡ N quick-queue seeds.
        let items: Vec<RoutineItem> = seeds
            .into_iter()
            .map(|s| match s {
                RepertoireQueueSeed::Song { song_slug } => {
                    RoutineItem::new(RoutineItemTarget::song(song_slug))
                }
                RepertoireQueueSeed::Loop { song_slug, loop_id } => {
                    RoutineItem::new(RoutineItemTarget::loop_target(song_slug, loop_id, false))
                }
            })
            .collect();
        let adhoc = build_adhoc_routine("Repertoire Queue", items);

        let mut store = RoutineStore::default();
        let mut mgr = PracticeSessionManager::default();

        // When no session is active, `+` appends to the stored routine.
        let first_outcome = mgr.quick_queue_item(
            &mut store,
            "",
            match seed_for_song("song-b") {
                RepertoireQueueSeed::Song { song_slug } => {
                    RoutineItem::new(RoutineItemTarget::song(song_slug))
                }
                _ => unreachable!(),
            },
        );
        let stored_id = match first_outcome {
            QuickQueueOutcome::AppendedToStoredRoutine { routine_id } => routine_id,
            other => panic!("expected AppendedToStoredRoutine, got {other:?}"),
        };
        assert_eq!(store.get(&stored_id).unwrap().items.len(), 1);

        // Start the ad-hoc routine, then `+` appends directly to the active session.
        let _ = mgr.start_routine(&adhoc, true, false, &StubResolver);
        let active_outcome = mgr.quick_queue_item(
            &mut store,
            &stored_id,
            match seed_for_loop("song-c", "v1") {
                RepertoireQueueSeed::Loop { song_slug, loop_id } => {
                    RoutineItem::new(RoutineItemTarget::loop_target(song_slug, loop_id, false))
                }
                _ => unreachable!(),
            },
        );
        assert!(matches!(
            active_outcome,
            QuickQueueOutcome::AppendedToActiveSession { .. }
        ));
        match mgr.active() {
            ActiveSession::Routine(r) => {
                assert_eq!(r.items().len(), 2);
                assert_eq!(
                    r.items()[0].target,
                    RoutineItemTarget::loop_target("song-a", "weak", false)
                );
                assert_eq!(
                    r.items()[1].target,
                    RoutineItemTarget::loop_target("song-c", "v1", false)
                );
                assert!(
                    !r.auto_pause_reasons()
                        .contains(&AutoPauseReason::OutOfBandSong)
                );
            }
            other => panic!("expected active Routine, got {other:?}"),
        }
    }

    #[test]
    fn jump_to_loop_oob_stops_playlist_and_auto_pauses_routine_only_outside_active_item() {
        use crate::practice_routine::{
            ActiveSession, AutoPauseReason, Playlist, PracticeSessionManager, ResolvedTarget,
            RoutineItem, RoutineItemTarget, RoutineTargetResolver, build_adhoc_routine,
        };

        struct StubResolver;
        impl RoutineTargetResolver for StubResolver {
            fn resolve(
                &self,
                _target: &RoutineItemTarget,
                fallback: Option<&str>,
            ) -> ResolvedTarget {
                ResolvedTarget::Found {
                    title: fallback.unwrap_or("ok").to_string(),
                    subtitle: String::new(),
                    duration_s: None,
                    default_preset_hint: None,
                }
            }
        }

        // 1. Active Playlist stops unconditionally on out-of-band jump-to-Loop.
        let mut mgr = PracticeSessionManager::default();
        let pl = Playlist {
            id: "pl-1".to_string(),
            name: "Evening Routine".to_string(),
            song_slugs: vec!["song-a".to_string(), "song-b".to_string()],
        };
        let _ = mgr.start_playlist(&pl, 0, &StubResolver);
        let (changed, close_queue) = apply_out_of_band_navigation(&mut mgr, "song-a", Some("l1"));
        assert!(changed);
        assert!(close_queue);
        match mgr.active() {
            ActiveSession::Playlist(p) => assert!(p.is_stopped()),
            ActiveSession::None => {}
            other => panic!("expected stopped Playlist or None, got {other:?}"),
        }

        // 2. Active Routine on song-a/l1 does NOT auto-pause when jumping to song-a/l1.
        let routine = build_adhoc_routine(
            "Focus",
            vec![RoutineItem::new(RoutineItemTarget::loop_target(
                "song-a", "l1", false,
            ))],
        );
        let _ = mgr.start_routine(&routine, true, false, &StubResolver);
        let (changed, close_queue) = apply_out_of_band_navigation(&mut mgr, "song-a", Some("l1"));
        assert!(!changed);
        assert!(!close_queue);
        match mgr.active() {
            ActiveSession::Routine(r) => {
                assert!(
                    !r.auto_pause_reasons()
                        .contains(&AutoPauseReason::OutOfBandSong)
                );
            }
            other => panic!("expected active Routine, got {other:?}"),
        }

        // 3. Jumping to a different loop on the same song DOES auto-pause.
        let (changed, close_queue) = apply_out_of_band_navigation(&mut mgr, "song-a", Some("l2"));
        assert!(changed);
        assert!(!close_queue);
        match mgr.active() {
            ActiveSession::Routine(r) => {
                assert!(
                    r.auto_pause_reasons()
                        .contains(&AutoPauseReason::OutOfBandSong)
                );
            }
            other => panic!("expected active Routine, got {other:?}"),
        }

        // 4. Jumping to a different song also auto-pauses.
        let _ = mgr.start_routine(&routine, true, false, &StubResolver);
        let (changed, _) = apply_out_of_band_navigation(&mut mgr, "song-b", Some("l1"));
        assert!(changed);
        match mgr.active() {
            ActiveSession::Routine(r) => {
                assert!(
                    r.auto_pause_reasons()
                        .contains(&AutoPauseReason::OutOfBandSong)
                );
            }
            other => panic!("expected active Routine, got {other:?}"),
        }

        // 5. A bare song-level notification (`None` loop_id) on the same song WOULD
        // spuriously auto-pause a Loop item — which is why `jump_to_loop` reloads via
        // `load_song_by_slug_inner(app, slug, false)` instead of `load_song_by_slug_into_app`.
        let _ = mgr.start_routine(&routine, true, false, &StubResolver);
        let (changed, _) = apply_out_of_band_navigation(&mut mgr, "song-a", None);
        assert!(changed);
        match mgr.active() {
            ActiveSession::Routine(r) => {
                assert!(
                    r.auto_pause_reasons()
                        .contains(&AutoPauseReason::OutOfBandSong)
                );
            }
            other => panic!("expected active Routine, got {other:?}"),
        }
    }
}
