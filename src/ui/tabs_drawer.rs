use super::*;

pub(super) fn recompute_tab_slots(a: &mut App) {
    recompute_tab_slots_inner(a, true);
}

pub(super) fn recompute_tab_slots_inner(a: &mut App, sync_loop_player: bool) {
    let Some(song) = a.setup_session.song().cloned() else {
        a.tab_slots.clear();
        a.tab_view_sig = None;
        return;
    };
    let Some(ref score) = a.tab_score.clone() else {
        a.tab_slots.clear();
        a.tab_view_sig = None;
        return;
    };
    let tcfg = a.catalog.song_tabs_cfg(&song.slug);
    let p_idx = a.tab_part_idx.min(score.parts.len().saturating_sub(1));
    a.tab_part_idx = p_idx;
    let sig = format!(
        "{:?}|{}|{:.2}|{}|{:?}",
        a.tab_score_key, p_idx, tcfg.offset, tcfg.unroll_repeats, tcfg.sync_anchors
    );
    if a.tab_view_sig.as_deref() == Some(sig.as_str()) && !a.tab_slots.is_empty() {
        sync_tab_loops(a);
        if let Some(ref tc) = a.tab_canvas {
            tc.set_state(a.cur_pos);
        }
        return;
    }
    let slots = gp_parser::compute_slot_timings(&a.tab_base_slots, &tcfg.sync_anchors, tcfg.offset);
    a.tab_slots = slots.clone();
    a.tab_view_sig = Some(sig);
    if let (Some(tc), Some(part)) = (&a.tab_canvas, score.parts.get(p_idx)) {
        tc.set_data(Some(part.clone()), slots, tcfg.unroll_repeats);
        tc.set_state(a.cur_pos);
    }
    if sync_loop_player && a.selected_loop_id.is_some() {
        sync_active_loop_to_player(a, false);
    } else {
        sync_tab_loops(a);
    }
    refresh_play_metronome_beats(a);
}

pub(super) fn set_tab_status(a: &App, msg: &str) {
    if let Some(ref lbl) = a.tab_status_lbl {
        lbl.set_text(msg);
        lbl.set_visible(!msg.is_empty());
    }
}

pub(super) fn select_active_tabs_part(a: &mut App, part_idx: usize) -> bool {
    let Some(slug) = a.setup_session.song().map(|s| s.slug.clone()) else {
        return false;
    };
    let tk_opt = a.active_tab_part_key();
    match a
        .catalog
        .select_tabs_part(&slug, tk_opt.as_deref(), part_idx)
    {
        Ok(()) => {
            a.tab_part_idx = part_idx;
            set_tab_status(a, "");
            if tk_opt.is_none()
                && let Some(sm) = a.setup_session.song_mut()
            {
                sm.tabs.default_part = Some(part_idx);
            }
            recompute_tab_slots(a);
            true
        }
        Err(e) => {
            eprintln!("failed to save Tabs Part for '{}': {e}", slug);
            let msg = format!("Failed to save Part: {e}");
            set_tab_status(a, &msg);
            if a.rec_open {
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

pub(super) fn clear_song_tabs_state(a: &mut App, key: Option<(String, PathBuf, Option<u64>)>) {
    a.tab_score = None;
    a.tab_score_key = key;
    a.tab_base_slots.clear();
    a.tab_slots.clear();
    a.tab_view_sig = None;
}

pub(super) fn load_song_tabs_state_inner(a: &mut App, force_reload: bool, sync_loop_player: bool) {
    let Some(song) = a.setup_session.song().cloned() else {
        clear_song_tabs_state(a, None);
        return;
    };
    let tcfg = a.catalog.song_tabs_cfg(&song.slug);
    if tcfg.file.is_empty() {
        clear_song_tabs_state(a, None);
        set_tab_status(a, "");
        return;
    }
    let tab_path = a.catalog.tab_file_path(&tcfg.file);
    let key = (song.slug.clone(), tab_path.clone(), mtime_secs(&tab_path));
    match plan_song_tabs_load(
        force_reload,
        a.tab_score.is_some(),
        a.tab_score_key.as_ref(),
        &key,
    ) {
        TabsLoadAction::Skip => return,
        TabsLoadAction::RecomputeSlots => {
            recompute_tab_slots_inner(a, sync_loop_player);
            return;
        }
        TabsLoadAction::ParseFile => {}
    }
    if !tab_path.is_file() {
        clear_song_tabs_state(a, Some(key));
        set_tab_status(a, &format!("Missing local Tabs: {}", tcfg.file));
        return;
    }
    match gp_parser::parse_tab_file(&tab_path) {
        Ok(score) => {
            let slots = gp_parser::build_playback_slots(&score);
            let pref = a
                .active_tab_part_key()
                .and_then(|k| a.catalog.preferred_tabs_part(&song.slug, &k))
                .or(tcfg.default_part)
                .or_else(|| {
                    score
                        .parts
                        .iter()
                        .find(|p| p.name.to_ascii_lowercase().contains("bass"))
                        .map(|p| p.index)
                })
                .unwrap_or(0);
            a.tab_part_idx = pref.min(score.parts.len().saturating_sub(1));
            a.tab_score = Some(score);
            a.tab_score_key = Some(key);
            a.tab_base_slots = slots;
            a.tab_view_sig = None;
            set_tab_status(a, "");
            recompute_tab_slots_inner(a, sync_loop_player);
        }
        Err(e) => {
            clear_song_tabs_state(a, Some(key));
            set_tab_status(a, &format!("Failed to read Tabs: {}", e));
        }
    }
}

pub(super) fn refresh_tab_follow_btn(a: &App) {
    let detached = a
        .tab_canvas
        .as_ref()
        .map(|tc| !tc.get_auto_follow())
        .unwrap_or(false);
    if let Some(ref b) = a.tab_follow_btn {
        if detached {
            b.add_css_class("tab-icon-on");
        } else {
            b.remove_css_class("tab-icon-on");
        }
    }
    if let Some(ref i) = a.tab_follow_icon {
        i.queue_draw();
    }
}

pub(super) fn refresh_tabs_widgets(app: &Rc<RefCell<App>>) {
    let (loaded, score_opt, part_idx, parts_open, settings_open, tcfg, parts_list_opt, transpose) = {
        let a = app.borrow();
        let tcfg = a
            .setup_session
            .song()
            .as_ref()
            .map(|s| a.catalog.song_tabs_cfg(&s.slug))
            .unwrap_or_default();
        let loaded = a.tab_score.is_some();
        if let Some(ref sb) = a.tab_setup_box {
            sb.set_visible(!loaded);
        }
        if let Some(ref lb) = a.tab_loaded_box {
            lb.set_visible(loaded);
        }
        if let Some(ref sbox) = a.tab_settings_box {
            sbox.set_visible(loaded && a.tabs_settings_open);
        }
        if let Some(ref pbox) = a.tab_parts_box {
            pbox.set_visible(loaded && a.tab_parts_open);
        }
        if let Some(ref pb) = a.tab_part_btn {
            if a.tab_parts_open {
                pb.add_css_class("tab-on");
            } else {
                pb.remove_css_class("tab-on");
            }
            if let Some(ref sc) = a.tab_score
                && let Some(pt) = sc.parts.get(a.tab_part_idx)
            {
                pb.set_label(&format!(
                    "{}. {} {}",
                    pt.index + 1,
                    pt.name,
                    if a.tab_parts_open { "▴" } else { "▾" }
                ));
            }
        }
        if let Some(ref ub) = a.tab_unroll_btn {
            if tcfg.unroll_repeats {
                ub.add_css_class("tab-on");
            } else {
                ub.remove_css_class("tab-on");
            }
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
            if a.tabs_settings_open {
                sb.add_css_class("tab-icon-on");
            } else {
                sb.remove_css_class("tab-icon-on");
            }
        }
        if let Some(ref si) = a.tab_settings_icon {
            si.queue_draw();
        }
        refresh_tab_follow_btn(&a);
        (
            loaded,
            a.tab_score.clone(),
            a.tab_part_idx,
            a.tab_parts_open,
            a.tabs_settings_open,
            tcfg,
            a.tab_parts_list.clone(),
            a.player.transpose(),
        )
    };

    if loaded
        && parts_open
        && let (Some(list), Some(sc)) = (parts_list_opt, score_opt)
    {
        clear_box(&list);
        for pt in &sc.parts {
            let ib = Button::new();
            ib.add_css_class("tab-part-item");
            if pt.index == part_idx {
                ib.add_css_class("tab-part-active");
            }
            ib.set_focusable(false);
            ib.set_focus_on_click(false);
            let row = gtk4::Box::new(Orientation::Horizontal, 6);
            let nm = Label::builder()
                .label(format!("{}. {}", pt.index + 1, pt.name))
                .xalign(0.0)
                .hexpand(true)
                .build();
            row.append(&nm);
            if pt.is_fretted && !pt.tuning_labels.is_empty() {
                let labels = gp_parser::transpose_tuning_labels(pt, transpose);
                let meta = Label::builder()
                    .label(gp_parser::format_tuning_short(&labels))
                    .build();
                meta.add_css_class("tab-part-meta");
                row.append(&meta);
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
                empty.add_css_class("edit-empty");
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
                    lbl.add_css_class("tab-anchor-bar");
                    row.append(&lbl);
                    let tl = Label::builder().label(fmt_time_cs(anc.time)).build();
                    tl.add_css_class("tcode");
                    row.append(&tl);
                    let del = Button::with_label("×");
                    del.add_css_class("edit-del");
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
        if app.borrow().rec_engine.is_running() {
            return;
        }
        if app.borrow().rec_open {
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
        if let Some(ref b) = a.tabs_btn {
            if open {
                b.add_css_class("tabs-on");
            } else {
                b.remove_css_class("tabs-on");
            }
        }
        if let Some(ref i) = a.tabs_icon {
            i.queue_draw();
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
