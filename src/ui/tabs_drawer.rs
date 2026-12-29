use super::*;
use crate::icons::UiIcon;
use crate::ui::kit::{self, ButtonVariant, HelpSpec, Tone, UiClass, UiState};
use gtk4::pango::EllipsizeMode;

fn make_kit_ctx(a: &App) -> kit::UiKitContext {
    let ctx = kit::UiKitContext::new(a.theme_registry.clone());
    ctx.set_help_hook(a.help_ctrl.as_hook());
    ctx
}

const TAB_SETTINGS_CHROME_H: i32 = 210;
const TAB_SETTINGS_MIN_SCROLL_H: i32 = 110;
const TAB_SETTINGS_MAX_SCROLL_H: i32 = 260;
const TAB_SETTINGS_DEFAULT_SCROLL_H: i32 = 240;

fn update_part_btn_contents(btn: &Button, text: &str, transpose: i32) {
    let Some(row) = btn.child().and_downcast::<gtk4::Box>() else {
        return;
    };
    if let Some(lbl) = row.first_child().and_downcast::<Label>() {
        lbl.set_text(text);
        if let Some(badge) = lbl.next_sibling().and_downcast::<Label>() {
            if transpose != 0 {
                badge.set_text(&format!("{:+} st", transpose));
                badge.set_visible(true);
            } else {
                badge.set_visible(false);
            }
        }
    }
}

fn clamp_tab_settings_scroll(a: &App) {
    let Some(sbox) = a.tab_settings_box.as_ref() else {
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
        if let Some(ref tc) = a.tab_canvas {
            let part = a.tabs_session.active_part().cloned();
            let slots = a.tabs_session.timed_slots().to_vec();
            tc.set_data(part, slots, unroll);
            tc.set_state(a.pb().position_s);
        }
    } else if plan.refresh_play_canvas_pos
        && let Some(ref tc) = a.tab_canvas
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
    if let Some(ref lbl) = a.tab_status_lbl {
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
    let plan = a.tabs_session.load_for_song(
        TabsLoadRequest {
            song_slug: &song.slug,
            tab_path,
            mtime_secs: mtime,
            tabs_cfg: &tcfg,
            preset_part_pref,
            force_reload,
            duration_s: dur,
        },
        sync_loop_player,
    );
    execute_tabs_plan(a, plan);
}

pub(super) fn refresh_tab_follow_btn(a: &App) {
    let detached = a
        .tab_canvas
        .as_ref()
        .map(|tc| !tc.get_auto_follow())
        .unwrap_or(false);
    if let Some(ref b) = a.tab_follow_btn {
        kit::set_state(b, UiState::Active, detached);
    }
    if let Some(ref i) = a.tab_follow_icon {
        i.set_active(detached);
    }
}

pub(super) fn refresh_tabs_widgets(app: &Rc<RefCell<App>>) {
    let (
        loaded,
        score_opt,
        part_idx,
        parts_open,
        settings_open,
        tcfg,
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
        if let Some(ref sb) = a.tab_setup_box {
            sb.set_visible(!loaded);
        }
        if let Some(ref lb) = a.tab_loaded_box {
            lb.set_visible(loaded);
        }
        if let Some(ref sbox) = a.tab_settings_box {
            sbox.set_visible(loaded && a.tabs_settings_open);
            if loaded && a.tabs_settings_open {
                clamp_tab_settings_scroll(&a);
            }
        }
        if let Some(ref pbox) = a.tab_parts_box {
            pbox.set_visible(loaded && a.tab_parts_open);
        }
        let transpose = a.player.transpose();
        if let Some(ref pb) = a.tab_part_btn {
            kit::set_state(pb, UiState::Active, a.tab_parts_open);
            if let Some(pt) = a.tabs_session.active_part() {
                let text = format!("{}. {}", pt.index + 1, pt.name);
                update_part_btn_contents(pb, &text, transpose);
            } else {
                update_part_btn_contents(pb, "Part", transpose);
            }
        }
        if let Some(ref ub) = a.tab_unroll_btn {
            kit::set_state(ub, UiState::Active, tcfg.unroll_repeats);
        }
        if let Some(ref oe) = a.tab_offset_entry
            && RootExt::focus(&a.win)
                .as_ref()
                .map(|w| !is_descendant(Some(w), Some(oe.upcast_ref())))
                .unwrap_or(true)
        {
            oe.set_text(&fmt_offset(tcfg.offset));
        }
        if let Some(ref ue) = a.tab_url_entry
            && RootExt::focus(&a.win)
                .as_ref()
                .map(|w| !is_descendant(Some(w), Some(ue.upcast_ref())))
                .unwrap_or(true)
        {
            ue.set_text(&tcfg.songsterr_url);
        }
        if let Some(ref use_e) = a.tab_url_setup_entry
            && RootExt::focus(&a.win)
                .as_ref()
                .map(|w| !is_descendant(Some(w), Some(use_e.upcast_ref())))
                .unwrap_or(true)
        {
            use_e.set_text(&tcfg.songsterr_url);
        }
        let has_url = !tcfg.songsterr_url.trim().is_empty();
        if let Some(ref b) = a.tab_open_url_btn {
            b.set_sensitive(has_url);
        }
        if let Some(ref b) = a.tab_setup_open_btn {
            b.set_sensitive(has_url);
        }
        if let Some(ref sb) = a.tab_settings_btn {
            kit::set_state(sb, UiState::Active, a.tabs_settings_open);
        }
        if let Some(ref si) = a.tab_settings_icon {
            si.set_active(a.tabs_settings_open);
        }
        refresh_tab_follow_btn(&a);
        (
            loaded,
            a.tabs_session.score().cloned(),
            a.tabs_session.part_idx(),
            a.tab_parts_open,
            a.tabs_settings_open,
            tcfg,
            a.tab_parts_list.clone(),
            transpose,
            ctx,
        )
    };

    if loaded
        && parts_open
        && let (Some(list), Some(sc)) = (parts_list_opt, score_opt)
    {
        clear_box(&list);
        for pt in &sc.parts {
            let ib = Button::new();
            kit::add_class(&ib, UiClass::ListRow);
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
                    a.tab_parts_open = false;
                    select_active_tabs_part(&mut a, pi);
                }
                refresh_tabs_widgets(&app_c);
            });
            list.append(&ib);
        }
    }

    if loaded && settings_open {
        let abox_opt = app.borrow().tab_anchors_box.clone();
        if let Some(abox) = abox_opt {
            clear_box(&abox);
            if tcfg.sync_anchors.is_empty() {
                let empty = Label::builder()
                    .label("No sync anchors yet")
                    .xalign(0.5)
                    .hexpand(true)
                    .build();
                kit::add_class(&empty, UiClass::EmptyState);
                abox.append(&empty);
            } else {
                for anc in &tcfg.sync_anchors {
                    let row = gtk4::Box::new(Orientation::Horizontal, 6);
                    let lbl = Label::builder()
                        .label(format!(
                            "Bar {}{}",
                            anc.bar,
                            if anc.pass > 1 {
                                format!(" (pass {})", anc.pass)
                            } else {
                                String::new()
                            }
                        ))
                        .xalign(0.0)
                        .hexpand(true)
                        .build();
                    kit::add_class(&lbl, UiClass::TextMono);
                    row.append(&lbl);
                    let tl = Label::builder().label(fmt_time_cs(anc.time)).build();
                    kit::add_class(&tl, UiClass::TextMono);
                    kit::add_class(&tl, UiClass::TextMuted);
                    row.append(&tl);
                    let del = kit::icon_btn(
                        UiIcon::Close,
                        ButtonVariant::FlatIcon,
                        HelpSpec {
                            title: "Remove sync anchor",
                            shortcut: None,
                            body: None,
                        },
                        &kit_ctx,
                    )
                    .button;
                    del.set_focusable(false);
                    del.set_focus_on_click(false);
                    let app_d = app.clone();
                    let anc_bar = anc.bar;
                    let anc_pass = anc.pass;
                    del.connect_clicked(move |_| {
                        {
                            let mut a = app_d.borrow_mut();
                            if let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) {
                                match a.catalog.remove_sync_anchor(&slug, anc_bar, anc_pass) {
                                    Ok(updated) => {
                                        if let Some(sm) = a.setup_session.song_mut() {
                                            sm.tabs = updated;
                                        }
                                        set_tab_status(&a, "");
                                        recompute_tab_slots(&mut a);
                                    }
                                    Err(e) => {
                                        eprintln!(
                                            "failed to remove Sync Anchor for '{}': {e}",
                                            slug
                                        );
                                        set_tab_status(
                                            &a,
                                            &format!("Failed to remove Sync Anchor: {e}"),
                                        );
                                    }
                                }
                            }
                        }
                        refresh_tabs_widgets(&app_d);
                    });
                    row.append(&del);
                    abox.append(&row);
                }
            }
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
        if app.borrow().songs_open {
            set_songs_open(app, false);
        }
        {
            let mut a = app.borrow_mut();
            a.tabs_open = true;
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
        let mut a = app.borrow_mut();
        a.anim_active = false;
        a.tabs_open = false;
        a.tabs_settings_open = false;
        a.tab_parts_open = false;
        cancel_tab_loop_pick(&mut a);
        if let Some(ref b) = a.tab_settings_box {
            b.set_visible(false);
        }
        if let Some(ref b) = a.tab_parts_box {
            b.set_visible(false);
        }
        if let Some(fw) = RootExt::focus(&a.win)
            && is_descendant(
                Some(&fw),
                a.tabs_drawer.as_ref().map(|d| d.upcast_ref::<Widget>()),
            )
        {
            RootExt::set_focus(&a.win, None::<&Widget>);
        }
    }
    {
        let a = app.borrow();
        if let Some(ref d) = a.tabs_drawer {
            d.set_visible(open);
        }
    }
    update_window_geometry(app);
}

pub(super) fn commit_tab_url(app: &Rc<RefCell<App>>, text: &str) {
    let url = text.trim().to_string();
    let refresh = {
        let mut a = app.borrow_mut();
        let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
            return;
        };
        let cur = a.catalog.song_tabs_cfg(&slug);
        if cur.songsterr_url == url {
            false
        } else {
            match a.catalog.update_tabs_songsterr_url(&slug, &url) {
                Ok(updated) => {
                    if let Some(sm) = a.setup_session.song_mut() {
                        sm.tabs = updated;
                    }
                    set_tab_status(&a, "");
                }
                Err(e) => {
                    eprintln!("failed to save Songsterr URL for '{}': {e}", slug);
                    set_tab_status(&a, &format!("Failed to save Songsterr URL: {e}"));
                }
            }
            true
        }
    };
    if refresh {
        refresh_tabs_widgets(app);
    }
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
    if let Some(ref oe) = app.borrow().tab_offset_entry {
        oe.set_text(&fmt_offset(shown_off));
    }
}

pub(super) fn build_tabs_drawer(app: &Rc<RefCell<App>>) -> gtk4::Box {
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
    let su_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_url_setup_entry = Entry::new();
    kit::add_class(&tab_url_setup_entry, UiClass::Input);
    tab_url_setup_entry.set_placeholder_text(Some("Songsterr URL (optional)"));
    tab_url_setup_entry.set_hexpand(true);
    let app_su = app.clone();
    tab_url_setup_entry.connect_activate(move |e| {
        commit_tab_url(&app_su, &e.text());
        RootExt::set_focus(&app_su.borrow().win, None::<&Widget>);
    });
    su_row.append(&tab_url_setup_entry);
    let setup_open_btn = kit::icon_btn(
        UiIcon::ExtLink,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Open Songsterr tab",
            shortcut: None,
            body: Some("Open the linked Songsterr page in your browser."),
        },
        &kit_ctx,
    )
    .button;
    setup_open_btn.set_focusable(false);
    setup_open_btn.set_focus_on_click(false);
    let app_so = app.clone();
    setup_open_btn.connect_clicked(move |_| {
        let url = {
            let a = app_so.borrow();
            let s = a
                .setup_session
                .song()
                .map(|x| x.slug.as_str())
                .unwrap_or("");
            a.catalog.song_tabs_cfg(s).songsterr_url
        };
        if !url.is_empty() {
            let _ = std::process::Command::new("xdg-open").arg(url).spawn();
        }
    });
    su_row.append(&setup_open_btn);
    tab_setup_box.append(&su_row);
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
    let tab_toolbar = gtk4::Box::new(Orientation::Horizontal, 6);
    kit::add_class(&tab_toolbar, UiClass::TabSubbar);

    let tab_part_btn = Button::new();
    kit::add_class(&tab_part_btn, UiClass::BtnPill);
    tab_part_btn.set_focusable(false);
    tab_part_btn.set_focus_on_click(false);
    let part_row = gtk4::Box::new(Orientation::Horizontal, 4);
    part_row.set_valign(Align::Center);
    let part_name_lbl = Label::builder()
        .label("Part")
        .ellipsize(EllipsizeMode::End)
        .max_width_chars(24)
        .xalign(0.0)
        .build();
    kit::add_class(&part_name_lbl, UiClass::TextBody);
    let part_st_badge = kit::pill_label("0 st", Tone::Neutral, None, &kit_ctx);
    kit::add_class(&part_st_badge, UiClass::TextMono);
    kit::add_class(&part_st_badge, UiClass::TextMuted);
    part_st_badge.set_visible(false);
    let part_chev = kit::IconView::new(UiIcon::ChevronDown, 12, &kit_ctx.registry);
    part_row.append(&part_name_lbl);
    part_row.append(&part_st_badge);
    part_row.append(&part_chev.area);
    tab_part_btn.set_child(Some(&part_row));
    let app_ptb = app.clone();
    tab_part_btn.connect_clicked(move |_| {
        let open_now = {
            let mut a = app_ptb.borrow_mut();
            a.tab_parts_open = !a.tab_parts_open;
            if a.tab_parts_open {
                a.tabs_settings_open = false;
            }
            a.tab_parts_open
        };
        if open_now {
            close_other_toolbar_dropdowns(&app_ptb, None);
            if app_ptb.borrow().app_settings_open {
                set_app_settings_open(&app_ptb, false);
            }
        }
        refresh_tabs_widgets(&app_ptb);
    });
    tab_toolbar.append(&tab_part_btn);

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
    tab_loop_btn.set_focusable(false);
    tab_loop_btn.set_focus_on_click(false);
    let app_tlb = app.clone();
    tab_loop_btn.connect_clicked(move |_| {
        let mut a = app_tlb.borrow_mut();
        let plan = a.tabs_session.toggle_loop_pick();
        execute_tabs_plan(&mut a, plan);
    });
    tab_toolbar.append(&tab_loop_btn);

    let tab_loop_clear_btn = kit::icon_btn(
        UiIcon::Close,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Clear active loop",
            shortcut: None,
            body: None,
        },
        &kit_ctx,
    )
    .button;
    tab_loop_clear_btn.set_visible(false);
    tab_loop_clear_btn.set_focusable(false);
    tab_loop_clear_btn.set_focus_on_click(false);
    let app_tlc = app.clone();
    tab_loop_clear_btn.connect_clicked(move |_| {
        deselect_active_loop(&app_tlc);
    });
    tab_toolbar.append(&tab_loop_clear_btn);

    let spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    tab_toolbar.append(&spacer);

    let follow_ib = kit::icon_btn(
        UiIcon::Follow,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Auto-follow playhead",
            shortcut: None,
            body: Some("Re-attach automatic scrolling to the active playback bar."),
        },
        &kit_ctx,
    );
    let tab_follow_btn = follow_ib.button;
    tab_follow_btn.set_focusable(false);
    tab_follow_btn.set_focus_on_click(false);
    let tab_follow_icon = follow_ib.icon;
    let app_fc = app.clone();
    tab_follow_btn.connect_clicked(move |_| {
        let a = app_fc.borrow();
        if let Some(ref tc) = a.tab_canvas {
            tc.set_auto_follow(true);
            refresh_tab_follow_btn(&a);
        }
    });
    tab_toolbar.append(&tab_follow_btn);

    let tab_open_url_btn = kit::icon_btn(
        UiIcon::ExtLink,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Open Songsterr tab",
            shortcut: None,
            body: Some("Open the linked Songsterr page in your browser."),
        },
        &kit_ctx,
    )
    .button;
    tab_open_url_btn.set_focusable(false);
    tab_open_url_btn.set_focus_on_click(false);
    let app_ou = app.clone();
    tab_open_url_btn.connect_clicked(move |_| {
        let url = {
            let a = app_ou.borrow();
            let s = a
                .setup_session
                .song()
                .map(|x| x.slug.as_str())
                .unwrap_or("");
            a.catalog.song_tabs_cfg(s).songsterr_url
        };
        if !url.is_empty() {
            let _ = std::process::Command::new("xdg-open").arg(url).spawn();
        }
    });
    tab_toolbar.append(&tab_open_url_btn);

    let settings_ib = kit::icon_btn(
        UiIcon::Gear,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Tab settings",
            shortcut: None,
            body: Some("Offset, repeat unroll, sync anchors, and Guitar Pro file actions."),
        },
        &kit_ctx,
    );
    let tab_settings_btn = settings_ib.button;
    tab_settings_btn.set_focusable(false);
    tab_settings_btn.set_focus_on_click(false);
    let tab_settings_icon = settings_ib.icon;
    let app_sc_b = app.clone();
    tab_settings_btn.connect_clicked(move |_| {
        let open_now = {
            let mut a = app_sc_b.borrow_mut();
            a.tabs_settings_open = !a.tabs_settings_open;
            if a.tabs_settings_open {
                a.tab_parts_open = false;
            }
            a.tabs_settings_open
        };
        if open_now {
            close_other_toolbar_dropdowns(&app_sc_b, None);
            if app_sc_b.borrow().app_settings_open {
                set_app_settings_open(&app_sc_b, false);
            }
        }
        refresh_tabs_widgets(&app_sc_b);
    });
    tab_toolbar.append(&tab_settings_btn);
    tab_loaded_box.append(&tab_toolbar);

    // Floating Part picker overlay
    let tab_parts_box = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&tab_parts_box, UiClass::PopoverFrame);
    tab_parts_box.set_halign(Align::Start);
    tab_parts_box.set_valign(Align::Start);
    tab_parts_box.set_margin_top(2);
    tab_parts_box.set_size_request(260, -1);
    tab_parts_box.set_visible(false);
    let tp_scroll = ScrolledWindow::new();
    tp_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    tp_scroll.set_overlay_scrolling(true);
    tp_scroll.set_kinetic_scrolling(false);
    tp_scroll.set_propagate_natural_height(true);
    tp_scroll.set_max_content_height(210);
    tp_scroll.set_focusable(false);
    let tab_parts_list = gtk4::Box::new(Orientation::Vertical, 3);
    tab_parts_list.set_margin_end(6);
    tp_scroll.set_child(Some(&tab_parts_list));
    tab_parts_box.append(&tp_scroll);

    // Bounded scrollable floating Settings overlay (prevents Sync Anchors clipping at 420px height)
    let tab_settings_box = gtk4::Box::new(Orientation::Vertical, 0);
    kit::add_class(&tab_settings_box, UiClass::PopoverFrame);
    tab_settings_box.set_halign(Align::Fill);
    tab_settings_box.set_valign(Align::Start);
    tab_settings_box.set_margin_top(2);
    tab_settings_box.set_margin_start(4);
    tab_settings_box.set_margin_end(4);
    tab_settings_box.set_visible(false);

    let ts_scroll = ScrolledWindow::new();
    ts_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    ts_scroll.set_overlay_scrolling(true);
    ts_scroll.set_kinetic_scrolling(false);
    ts_scroll.set_propagate_natural_height(true);
    ts_scroll.set_max_content_height(240);
    ts_scroll.set_focusable(false);
    let ts_inner = gtk4::Box::new(Orientation::Vertical, 6);
    ts_scroll.set_child(Some(&ts_inner));
    tab_settings_box.append(&ts_scroll);

    let sr_a = gtk4::Box::new(Orientation::Horizontal, 4);
    let tab_url_entry = Entry::new();
    kit::add_class(&tab_url_entry, UiClass::Input);
    tab_url_entry.set_placeholder_text(Some("Songsterr URL (optional)"));
    tab_url_entry.set_hexpand(true);
    let app_tu = app.clone();
    tab_url_entry.connect_activate(move |e| {
        commit_tab_url(&app_tu, &e.text());
        RootExt::set_focus(&app_tu.borrow().win, None::<&Widget>);
    });
    sr_a.append(&tab_url_entry);
    let rep_btn = kit::action_btn(
        "Replace .gp",
        Some(UiIcon::Folder),
        ButtonVariant::Action,
        Some(HelpSpec {
            title: "Replace Guitar Pro file",
            shortcut: None,
            body: None,
        }),
        &kit_ctx,
    );
    rep_btn.set_focusable(false);
    rep_btn.set_focus_on_click(false);
    let app_rep = app.clone();
    rep_btn.connect_clicked(move |_| open_tab_file_dialog(&app_rep));
    sr_a.append(&rep_btn);
    let app_rm = app.clone();
    let rm_confirm = kit::confirm_btn(
        "Delete",
        "Confirm?",
        Some(UiIcon::Trash),
        Some(HelpSpec {
            title: "Remove Guitar Pro file",
            shortcut: None,
            body: Some("Detaches the .gp tab from this song."),
        }),
        &kit_ctx,
        move || {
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
        },
    );
    rm_confirm.button.set_focusable(false);
    rm_confirm.button.set_focus_on_click(false);
    sr_a.append(&rm_confirm.button);
    ts_inner.append(&sr_a);

    let sr_b = gtk4::Box::new(Orientation::Horizontal, 6);
    let tab_unroll_btn = kit::action_btn(
        "Unroll",
        None,
        ButtonVariant::Action,
        Some(HelpSpec {
            title: "Unroll repeats",
            shortcut: None,
            body: Some("Expand repeat signs linearly across the timeline."),
        }),
        &kit_ctx,
    );
    tab_unroll_btn.set_focusable(false);
    tab_unroll_btn.set_focus_on_click(false);
    let app_un = app.clone();
    tab_unroll_btn.connect_clicked(move |_| {
        {
            let mut a = app_un.borrow_mut();
            if let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) {
                let next_unroll = !a.catalog.song_tabs_cfg(&slug).unroll_repeats;
                match a.catalog.update_tabs_unroll_repeats(&slug, next_unroll) {
                    Ok(updated) => {
                        if let Some(sm) = a.setup_session.song_mut() {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        recompute_tab_slots(&mut a);
                    }
                    Err(e) => {
                        eprintln!("failed to update repeat unroll for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to save unroll setting: {e}"));
                    }
                }
            }
        }
        refresh_tabs_widgets(&app_un);
    });
    sr_b.append(&tab_unroll_btn);
    let off_lbl = kit::section_header("OFFSET");
    off_lbl.set_xalign(1.0);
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
        |a| a.tabs_open && a.tabs_settings_open,
    );
    let app_op = app.clone();
    attach_hold_repeat(
        &off_plus,
        Rc::new(move || nudge_tab_offset(&app_op, TAB_NUDGE)),
        app.clone(),
        |a| a.tabs_open && a.tabs_settings_open,
    );
    sr_b.append(&off_minus);
    sr_b.append(&tab_offset_entry);
    sr_b.append(&off_plus);
    ts_inner.append(&sr_b);

    let anc_hdr = gtk4::Box::new(Orientation::Horizontal, 6);
    let anc_l = kit::section_header("SYNC ANCHORS");
    anc_l.set_hexpand(true);
    anc_hdr.append(&anc_l);
    let anc_add = kit::icon_btn(
        UiIcon::Plus,
        ButtonVariant::FlatIcon,
        HelpSpec {
            title: "Add sync anchor",
            shortcut: None,
            body: Some("Pin the active bar to the current playback time."),
        },
        &kit_ctx,
    )
    .button;
    anc_add.set_focusable(false);
    anc_add.set_focus_on_click(false);
    let app_aa = app.clone();
    anc_add.connect_clicked(move |_| {
        {
            let mut a = app_aa.borrow_mut();
            let slot_opt = a.tab_canvas.as_ref().and_then(|tc| tc.get_active_slot());
            if let (Some(slug), Some(sl)) =
                (a.setup_session.song().map(|s| s.slug.clone()), slot_opt)
            {
                let cur_t = (a.pb().position_s * 100.0).round() / 100.0;
                match a.catalog.upsert_sync_anchor(
                    &slug,
                    SyncAnchor {
                        bar: sl.bar_number,
                        pass: sl.pass_num,
                        time: cur_t,
                    },
                ) {
                    Ok(updated) => {
                        if let Some(sm) = a.setup_session.song_mut() {
                            sm.tabs = updated;
                        }
                        set_tab_status(&a, "");
                        recompute_tab_slots(&mut a);
                    }
                    Err(e) => {
                        eprintln!("failed to save Sync Anchor for '{}': {e}", slug);
                        set_tab_status(&a, &format!("Failed to save Sync Anchor: {e}"));
                    }
                }
            }
        }
        refresh_tabs_widgets(&app_aa);
    });
    anc_hdr.append(&anc_add);
    ts_inner.append(&anc_hdr);
    let tab_anchors_box = gtk4::Box::new(Orientation::Vertical, 4);
    ts_inner.append(&tab_anchors_box);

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
    let app_tf = app.clone();
    let tab_canvas = TabCanvas::new(
        move |target| {
            {
                let a = app_ts.borrow();
                RootExt::set_focus(&a.win, None::<&Widget>);
            }
            seek_to(&app_ts, target, false);
        },
        move |_f| {
            if let Ok(a) = app_tf.try_borrow() {
                refresh_tab_follow_btn(&a);
            } else {
                let app_c = app_tf.clone();
                glib::idle_add_local_once(move || {
                    if let Ok(a) = app_c.try_borrow() {
                        refresh_tab_follow_btn(&a);
                    }
                });
            }
        },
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

    let tab_overlay = Overlay::new();
    tab_overlay.set_vexpand(true);
    tab_overlay.set_child(Some(&tab_frame));
    tab_overlay.add_overlay(&tab_parts_box);
    tab_overlay.set_measure_overlay(&tab_parts_box, false);
    tab_overlay.add_overlay(&tab_settings_box);
    tab_overlay.set_measure_overlay(&tab_settings_box, false);
    tab_loaded_box.append(&tab_overlay);
    tabs_drawer.append(&tab_loaded_box);

    {
        let mut a = app.borrow_mut();
        a.tabs_drawer = Some(tabs_drawer.clone());
        a.tabs_scroll = Some(tabs_scroll);
        a.tab_canvas = Some(tab_canvas);
        a.tab_part_btn = Some(tab_part_btn);
        a.tab_parts_box = Some(tab_parts_box);
        a.tab_parts_list = Some(tab_parts_list);
        a.tab_follow_btn = Some(tab_follow_btn);
        a.tab_follow_icon = Some(tab_follow_icon);
        a.tab_open_url_btn = Some(tab_open_url_btn);
        a.tab_setup_open_btn = Some(setup_open_btn);
        a.tab_url_entry = Some(tab_url_entry);
        a.tab_url_setup_entry = Some(tab_url_setup_entry);
        a.tab_settings_btn = Some(tab_settings_btn);
        a.tab_settings_icon = Some(tab_settings_icon);
        a.tab_settings_box = Some(tab_settings_box);
        a.tab_setup_box = Some(tab_setup_box);
        a.tab_loaded_box = Some(tab_loaded_box);
        a.tab_unroll_btn = Some(tab_unroll_btn);
        a.tab_offset_entry = Some(tab_offset_entry);
        a.tab_anchors_box = Some(tab_anchors_box);
        a.tab_status_lbl = Some(tab_status_lbl);
        a.tab_loop_btn = Some(tab_loop_btn);
        a.tab_loop_clear_btn = Some(tab_loop_clear_btn);
        refresh_tab_loop_widgets(&a);
    }
    tabs_drawer
}
