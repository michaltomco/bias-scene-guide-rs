use super::*;
use crate::icons::UiIcon;
use crate::ui::kit::{self, ButtonVariant, HelpSpec, Tone, UiClass, UiState};
use gtk4::pango::EllipsizeMode;
use std::path::Path;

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
            let part = a.tabs_session.active_part().cloned();
            let slots = a.tabs_session.timed_slots().to_vec();
            tc.set_data(part, slots, unroll);
            tc.set_state(a.pb().position_s);
        }
    } else if plan.refresh_play_canvas_pos
        && let Some(tc) = a.shell.as_ref().map(|_s| &_s.tabs.canvas)
    {
        tc.set_state(a.pb().position_s);
    }
    if plan.sync_loop_bounds_to_playback && a.pb().selected_loop_id.is_some() {
        let loops = resolved_loop_specs(a);
        let (_, follow) = dispatch_playback_borrowed(
            a,
            PlaybackIntent::SyncLoops {
                loops,
                seek_to_start: false,
            },
        );
        if let Some(force) = follow.maybe_auto_switch_force {
            let _ = force;
        }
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
    if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.tabs.status_lbl) {
        lbl.set_text(msg);
        lbl.set_visible(!msg.is_empty());
    }
}

pub(super) fn select_active_tabs_part(a: &mut App, part_idx: usize) -> bool {
    let Some(song) = a.setup_session.song().cloned() else {
        return false;
    };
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
        let loaded = a.tabs_session.has_score();
        let real_tab = a.tabs_session.has_real_score();
        if let Some(sb) = a.shell.as_ref().map(|_s| &_s.tabs.setup_box) {
            sb.set_visible(!loaded);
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
        let parts_open = a
            .shell
            .as_ref()
            .is_some_and(|_s| _s.tabs.parts_menu.is_visible());
        if loaded && settings_open {
            clamp_tab_settings_scroll(&a);
        }
        if let Some(ps) = a.shell.as_ref().map(|_s| &_s.tabs.parts_section) {
            ps.set_visible(real_tab);
        }
        let transpose = a.player.transpose();
        if real_tab
            && let Some(sc) = a.tabs_session.score()
            && let Some(pt) = sc
                .parts
                .iter()
                .find(|p| p.index == a.tabs_session.part_idx())
        {
            if let Some(lbl) = a.shell.as_ref().map(|_s| &_s.tabs.part_lbl) {
                lbl.set_text(&format!("{}. {}", pt.index + 1, pt.name));
            }
            if let Some(tlbl) = a.shell.as_ref().map(|_s| &_s.tabs.part_tuning_lbl) {
                if pt.is_fretted && !pt.tuning_labels.is_empty() {
                    let labels = crate::gp_parser::transpose_tuning_labels(pt, transpose);
                    let mut txt = crate::gp_parser::format_tuning_short(&labels);
                    if transpose != 0 {
                        txt.push_str(&format!(" ({transpose:+} st)"));
                    }
                    tlbl.set_text(&txt);
                    tlbl.set_visible(true);
                } else {
                    tlbl.set_visible(false);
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
            a.shell.as_ref().map(|_s| _s.tabs.parts_list.clone()),
            transpose,
            ctx,
        )
    };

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
    let filter = FileFilter::new();
    filter.set_name(Some("Guitar Pro (*.gp, *.gpx, *.gp5, *.gp4, *.gp3)"));
    for ext in SUPPORTED_TAB_EXTS {
        filter.add_pattern(&format!("*.{}", ext));
        filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    let filters = gio::ListStore::new::<FileFilter>();
    filters.append(&filter);
    dialog.set_filters(Some(&filters));
    let app_c = app.clone();
    dialog.open(Some(&win), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            let err_opt = {
                let mut a = app_c.borrow_mut();
                if let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) {
                    match a.catalog.import_song_tab_file(&slug, &path) {
                        Ok(updated) => {
                            if let Some(sm) = a.setup_session.song_mut() {
                                sm.tabs = updated;
                            }
                            set_tab_status(&a, "");
                            load_song_tabs_state(&mut a, true);
                            None
                        }
                        Err(e) => {
                            eprintln!("failed to import tab file for '{}': {e}", slug);
                            Some(format!("Could not import Tabs: {e}"))
                        }
                    }
                } else {
                    None
                }
            };
            if let Some(msg) = err_opt {
                set_tab_status(&app_c.borrow(), &msg);
            }
            refresh_tabs_widgets(&app_c);
            update_window_geometry(&app_c);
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
        {
            let mut a = app.borrow_mut();
            let snap = a.player.snapshot();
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
    let import_btn = kit::action_btn(
        "Import .gp",
        Some(UiIcon::Folder),
        ButtonVariant::Action,
        Some(HelpSpec {
            title: "Import Guitar Pro tab",
            shortcut: None,
            body: Some("Attach a .gp, .gpx, .gp5, .gp4, or .gp3 file to this song."),
        }),
        &kit_ctx,
    );
    import_btn.set_focusable(false);
    import_btn.set_focus_on_click(false);
    let app_imp = app.clone();
    import_btn.connect_clicked(move |_| open_tab_file_dialog(&app_imp));
    tab_setup_box.append(&import_btn);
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
