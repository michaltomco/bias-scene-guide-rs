//! `[Song Title]` Overlay → `Playlists` tab UI.
//!
//! Provides inline Playlist creation, full-card clickable Playlist headers,
//! ordered Song rows with reorder/jump/remove controls, missing-Song badges,
//! inline two-step `Delete` -> `Confirm?` confirmation, and an in-drawer
//! `SheetFrame` push-view Song picker (no nested scrollbars).

use super::*;
use crate::practice_routine::Playlist;
use crate::song_catalog::RepertoireSongSource;

const CREATE_PLAYLIST_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Create Playlist",
    shortcut: None,
    body: None,
};

const PLAY_PLAYLIST_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Play Playlist from start",
    shortcut: None,
    body: None,
};

const DELETE_PLAYLIST_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Delete Playlist",
    shortcut: None,
    body: None,
};

const PLAY_FROM_SONG_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Play from this Song",
    shortcut: None,
    body: None,
};

const MOVE_UP_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Move up",
    shortcut: None,
    body: None,
};

const MOVE_DOWN_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Move down",
    shortcut: None,
    body: None,
};

const REMOVE_SONG_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Remove Song from Playlist",
    shortcut: None,
    body: None,
};

const ADD_SONG_PLAYLIST_HELP: kit::HelpSpec = kit::HelpSpec {
    title: "Add Song",
    shortcut: None,
    body: Some("Open the searchable Song picker inside this drawer."),
};

#[derive(Default)]
pub(super) struct PlaylistsTabWidgets {
    pub(super) root: Option<gtk4::Box>,
    pub(super) rows_box: Option<gtk4::Box>,
    pub(super) error_lbl: Option<Label>,
    pub(super) new_name_entry: Option<Entry>,
    pub(super) playlists_scroll: Option<ScrolledWindow>,
}

pub(super) struct PlaylistsTabState {
    pub(super) expanded_playlist_id: Option<String>,
    pub(super) picker_query: String,
    pub(super) new_playlist_draft: String,
}

impl PlaylistsTabState {
    pub(super) fn new() -> Self {
        Self {
            expanded_playlist_id: None,
            picker_query: String::new(),
            new_playlist_draft: String::new(),
        }
    }
}

pub(super) fn format_duration_mmss(total_s: f64) -> String {
    let secs = total_s.max(0.0).round() as u64;
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(super) fn format_playlist_summary(song_count: usize, total_duration_s: f64) -> String {
    let word = if song_count == 1 { "song" } else { "songs" };
    format!(
        "{song_count} {word} · {}",
        format_duration_mmss(total_duration_s)
    )
}

pub(super) fn playlist_picker_duplicate_badge(count: usize) -> String {
    match count {
        0 => "Add".to_string(),
        1 => "Added".to_string(),
        n => format!("Added ({n})"),
    }
}

pub(super) fn filter_catalog_songs_for_picker<'a>(
    songs: &'a [RepertoireSongSource],
    query: &str,
) -> Vec<&'a RepertoireSongSource> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return songs.iter().collect();
    }
    songs
        .iter()
        .filter(|s| {
            s.title.to_ascii_lowercase().contains(&q) || s.slug.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

pub(super) fn count_slug_in_playlist(playlist: &Playlist, slug: &str) -> usize {
    playlist
        .song_slugs
        .iter()
        .filter(|s| s.as_str() == slug)
        .count()
}

pub(super) fn build_playlists_tab(app: &Rc<RefCell<App>>) -> (gtk4::Box, PlaylistsTabWidgets) {
    let ctx = app.borrow().kit_ctx();
    let root = gtk4::Box::new(Orientation::Vertical, 6);
    root.set_visible(false);

    // Inline creation bar: name input + primary [+] button
    let create_row = gtk4::Box::new(Orientation::Horizontal, 6);
    let name_entry = Entry::new();
    name_entry.set_placeholder_text(Some("New playlist…"));
    kit::add_class(&name_entry, kit::UiClass::Input);
    name_entry.set_hexpand(true);
    let app_chg = app.clone();
    name_entry.connect_changed(move |ent| {
        app_chg.borrow_mut().playlists_tab.new_playlist_draft = ent.text().to_string();
    });
    let app_act = app.clone();
    name_entry.connect_activate(move |_| {
        create_playlist_from_draft(&app_act);
    });

    let add_ib = kit::icon_btn(
        icons::UiIcon::Plus,
        kit::ButtonVariant::Primary,
        CREATE_PLAYLIST_HELP,
        &ctx,
    );
    add_ib.button.set_focusable(false);
    add_ib.button.set_focus_on_click(false);
    let app_add = app.clone();
    add_ib.button.connect_clicked(move |_| {
        create_playlist_from_draft(&app_add);
    });

    create_row.append(&name_entry);
    create_row.append(&add_ib.button);
    root.append(&create_row);

    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    kit::add_class(&error_lbl, kit::UiClass::Banner);
    kit::set_tone(&error_lbl, kit::Tone::Danger);
    error_lbl.set_visible(false);
    root.append(&error_lbl);

    let scroll = ScrolledWindow::new();
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_overlay_scrolling(true);
    scroll.set_kinetic_scrolling(false);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(300);
    scroll.set_focusable(false);
    let rows_box = gtk4::Box::new(Orientation::Vertical, 5);
    scroll.set_child(Some(&rows_box));
    root.append(&scroll);

    let widgets = PlaylistsTabWidgets {
        root: Some(root.clone()),
        rows_box: Some(rows_box),
        error_lbl: Some(error_lbl),
        new_name_entry: Some(name_entry),
        playlists_scroll: Some(scroll),
    };
    (root, widgets)
}

fn create_playlist_from_draft(app: &Rc<RefCell<App>>) {
    let name = {
        let a = app.borrow();
        a.playlists_tab.new_playlist_draft.trim().to_string()
    };
    if name.is_empty() {
        return;
    }
    {
        let mut a = app.borrow_mut();
        let created_id = a.core.routines.playlist_store.create(&name).id.clone();
        a.playlists_tab.expanded_playlist_id = Some(created_id);
        a.playlists_tab.new_playlist_draft.clear();
        persist_playlists_app(&mut a);
    }
    if let Some(s) = shell::try_ui_shell()
        && let Some(ref ent) = s.playlists_tab.borrow().new_name_entry
    {
        ent.set_text("");
    }
    refresh_songs_dialog_tabs(&app.borrow());
    rebuild_playlists_tab(app);
}

fn set_playlist_tab_error(_a: &App, msg: Option<&str>) {
    if let Some(s) = shell::try_ui_shell()
        && let Some(ref lbl) = s.playlists_tab.borrow().error_lbl
    {
        if let Some(m) = msg {
            lbl.set_text(m);
            lbl.set_visible(true);
        } else {
            lbl.set_text("");
            lbl.set_visible(false);
        }
    }
}

pub(super) fn rebuild_playlists_tab(app: &Rc<RefCell<App>>) {
    let (
        rows_box,
        playlists,
        catalog_songs,
        expanded_id,
        active_pl_id,
        active_pl_idx,
        err_msg,
        ctx,
    ) = {
        let a = app.borrow();
        let Some(rb) =
            shell::try_ui_shell().and_then(|s| s.playlists_tab.borrow().rows_box.clone())
        else {
            return;
        };
        let (apl_id, apl_idx) = match a.core.session_mgr.active() {
            crate::practice_routine::ActiveSession::Playlist(p) if !p.is_stopped() => {
                (Some(p.playlist_id().to_string()), Some(p.current_idx()))
            }
            _ => (None, None),
        };
        (
            rb,
            a.core.routines.playlist_store.all().to_vec(),
            a.core.catalog.list_repertoire_songs(),
            a.playlists_tab.expanded_playlist_id.clone(),
            apl_id,
            apl_idx,
            a.routines.error_msg.clone(),
            a.kit_ctx(),
        )
    };
    set_playlist_tab_error(&app.borrow(), err_msg.as_deref());
    if let Some(sw) = shell::ui_widgets()
        && let Some(ref btn) = sw.repertoire_ui.borrow().tab_playlists_btn
    {
        kit::set_button_label(btn, &format!("Playlists ({})", playlists.len()));
    }
    clear_box(&rows_box);

    if playlists.is_empty() {
        let empty = Label::builder()
            .label("No playlists yet — create one above for continuous back-to-back playback.")
            .xalign(0.5)
            .wrap(true)
            .hexpand(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        rows_box.append(&empty);
        return;
    }

    let song_map: BTreeMap<&str, &RepertoireSongSource> =
        catalog_songs.iter().map(|s| (s.slug.as_str(), s)).collect();

    for pl in &playlists {
        let is_expanded = expanded_id.as_deref() == Some(pl.id.as_str());
        let is_active_pl = active_pl_id.as_deref() == Some(pl.id.as_str());
        let total_dur: f64 = pl
            .song_slugs
            .iter()
            .filter_map(|slug| song_map.get(slug.as_str()).map(|s| s.duration))
            .sum();

        let card = gtk4::Box::new(Orientation::Vertical, 4);
        kit::add_class(&card, kit::UiClass::Accordion);
        kit::set_state(&card, kit::UiState::Open, is_expanded);
        kit::set_state(&card, kit::UiState::Selected, is_active_pl);

        // Full-card clickable header row
        let hdr = gtk4::Box::new(Orientation::Horizontal, 4);
        hdr.set_margin_start(4);
        hdr.set_margin_end(4);
        hdr.set_margin_top(3);
        hdr.set_margin_bottom(3);

        let toggle_btn = Button::new();
        kit::add_class(&toggle_btn, kit::UiClass::BtnGhost);
        toggle_btn.set_hexpand(true);
        toggle_btn.set_focusable(false);
        toggle_btn.set_focus_on_click(false);
        let hdr_inner = gtk4::Box::new(Orientation::Horizontal, 6);
        hdr_inner.set_hexpand(true);
        let chev = kit::IconView::new(
            if is_expanded {
                icons::UiIcon::ChevronDown
            } else {
                icons::UiIcon::ChevronRight
            },
            14,
            &ctx.registry,
        );
        let name_lbl = Label::builder()
            .label(&pl.name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&name_lbl, kit::UiClass::TextBody);
        hdr_inner.append(&chev.area);
        hdr_inner.append(&name_lbl);
        if is_active_pl {
            let playing_badge = kit::pill_label("Playing", kit::Tone::Accent, None, &ctx);
            hdr_inner.append(&playing_badge);
        }
        let meta_lbl = Label::new(Some(&format_playlist_summary(
            pl.song_slugs.len(),
            total_dur,
        )));
        kit::add_class(&meta_lbl, kit::UiClass::TextMono);
        kit::add_class(&meta_lbl, kit::UiClass::TextMuted);
        hdr_inner.append(&meta_lbl);
        toggle_btn.set_child(Some(&hdr_inner));
        let app_tg = app.clone();
        let pid_tg = pl.id.clone();
        toggle_btn.connect_clicked(move |_| {
            {
                let mut a = app_tg.borrow_mut();
                if a.playlists_tab.expanded_playlist_id.as_deref() == Some(pid_tg.as_str()) {
                    a.playlists_tab.expanded_playlist_id = None;
                } else {
                    a.playlists_tab.expanded_playlist_id = Some(pid_tg.clone());
                }
            }
            rebuild_playlists_tab(&app_tg);
        });

        let play_ib = kit::icon_btn(
            icons::UiIcon::Play { playing: false },
            kit::ButtonVariant::Primary,
            PLAY_PLAYLIST_HELP,
            &ctx,
        );
        play_ib.button.set_sensitive(!pl.song_slugs.is_empty());
        play_ib.button.set_focusable(false);
        play_ib.button.set_focus_on_click(false);
        let app_pl = app.clone();
        let pid_pl = pl.id.clone();
        play_ib.button.connect_clicked(move |_| {
            start_playlist_by_id(&app_pl, &pid_pl, 0);
        });

        let app_dl = app.clone();
        let pid_dl = pl.id.clone();
        let del_cb = kit::confirm_btn(
            "Delete",
            "Confirm?",
            Some(icons::UiIcon::Trash),
            Some(DELETE_PLAYLIST_HELP),
            &ctx,
            move || {
                let was_active = {
                    let mut a = app_dl.borrow_mut();
                    let active = matches!(
                        a.core.session_mgr.active(),
                        crate::practice_routine::ActiveSession::Playlist(p)
                            if p.playlist_id() == pid_dl
                    );
                    a.core.routines.playlist_store.delete(&pid_dl);
                    if a.playlists_tab.expanded_playlist_id.as_deref() == Some(pid_dl.as_str()) {
                        a.playlists_tab.expanded_playlist_id = None;
                    }
                    persist_playlists_app(&mut a);
                    active
                };
                if was_active {
                    dock_stop(&app_dl);
                }
                refresh_songs_dialog_tabs(&app_dl.borrow());
                rebuild_playlists_tab(&app_dl);
            },
        );
        del_cb.button.set_focusable(false);
        del_cb.button.set_focus_on_click(false);

        hdr.append(&toggle_btn);
        hdr.append(&play_ib.button);
        hdr.append(&del_cb.button);
        card.append(&hdr);

        if is_expanded {
            let sep = gtk4::Separator::new(Orientation::Horizontal);
            kit::add_class(&sep, kit::UiClass::Divider);
            card.append(&sep);

            let body = gtk4::Box::new(Orientation::Vertical, 4);
            body.set_margin_start(6);
            body.set_margin_end(6);
            body.set_margin_top(2);
            body.set_margin_bottom(6);

            if pl.song_slugs.is_empty() {
                let empty_lbl = Label::builder()
                    .label("Empty playlist — add Songs below.")
                    .xalign(0.0)
                    .build();
                kit::add_class(&empty_lbl, kit::UiClass::TextBody);
                kit::add_class(&empty_lbl, kit::UiClass::TextMuted);
                body.append(&empty_lbl);
            }

            let count = pl.song_slugs.len();
            for (idx, slug) in pl.song_slugs.iter().enumerate() {
                let found = song_map.get(slug.as_str()).copied();
                let is_missing = found.is_none();
                let is_cur_track = is_active_pl && active_pl_idx == Some(idx);

                let srow = gtk4::Box::new(Orientation::Horizontal, 4);
                kit::add_class(&srow, kit::UiClass::ListRow);
                kit::set_state(&srow, kit::UiState::Selected, is_cur_track);
                kit::set_state(&srow, kit::UiState::Muted, is_missing);

                let title_str = found.map(|s| s.title.as_str()).unwrap_or(slug.as_str());
                let title_lbl = Label::builder()
                    .label(format!("{}. {title_str}", idx + 1))
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                kit::add_class(&title_lbl, kit::UiClass::TextBody);
                srow.append(&title_lbl);

                if let Some(s) = found {
                    let dur_lbl = Label::new(Some(&format_duration_mmss(s.duration)));
                    kit::add_class(&dur_lbl, kit::UiClass::TextMono);
                    kit::add_class(&dur_lbl, kit::UiClass::TextMuted);
                    srow.append(&dur_lbl);
                } else {
                    let miss_badge = kit::pill_label("Missing", kit::Tone::Danger, None, &ctx);
                    srow.append(&miss_badge);
                }

                let row_play = kit::icon_btn(
                    icons::UiIcon::Play { playing: false },
                    kit::ButtonVariant::FlatIcon,
                    PLAY_FROM_SONG_HELP,
                    &ctx,
                );
                row_play.button.set_sensitive(!is_missing);
                row_play.button.set_focusable(false);
                row_play.button.set_focus_on_click(false);
                let app_rp = app.clone();
                let pid_rp = pl.id.clone();
                row_play.button.connect_clicked(move |_| {
                    start_playlist_by_id(&app_rp, &pid_rp, idx);
                });

                let up_ib = kit::icon_btn(
                    icons::UiIcon::Up,
                    kit::ButtonVariant::FlatIcon,
                    MOVE_UP_HELP,
                    &ctx,
                );
                up_ib.button.set_sensitive(idx > 0);
                up_ib.button.set_focusable(false);
                up_ib.button.set_focus_on_click(false);
                let app_up = app.clone();
                let pid_up = pl.id.clone();
                up_ib.button.connect_clicked(move |_| {
                    mutate_playlist_and_sync(&app_up, &pid_up, |store| {
                        store.move_item(&pid_up, idx, -1);
                    });
                });

                let dn_ib = kit::icon_btn(
                    icons::UiIcon::Down,
                    kit::ButtonVariant::FlatIcon,
                    MOVE_DOWN_HELP,
                    &ctx,
                );
                dn_ib.button.set_sensitive(idx + 1 < count);
                dn_ib.button.set_focusable(false);
                dn_ib.button.set_focus_on_click(false);
                let app_dn = app.clone();
                let pid_dn = pl.id.clone();
                dn_ib.button.connect_clicked(move |_| {
                    mutate_playlist_and_sync(&app_dn, &pid_dn, |store| {
                        store.move_item(&pid_dn, idx, 1);
                    });
                });

                let rm_ib = kit::icon_btn(
                    icons::UiIcon::Close,
                    kit::ButtonVariant::FlatIcon,
                    REMOVE_SONG_HELP,
                    &ctx,
                );
                rm_ib.button.set_focusable(false);
                rm_ib.button.set_focus_on_click(false);
                let app_rm = app.clone();
                let pid_rm = pl.id.clone();
                rm_ib.button.connect_clicked(move |_| {
                    mutate_playlist_and_sync(&app_rm, &pid_rm, |store| {
                        store.remove_item(&pid_rm, idx);
                    });
                });

                srow.append(&row_play.button);
                srow.append(&up_ib.button);
                srow.append(&dn_ib.button);
                srow.append(&rm_ib.button);
                body.append(&srow);
            }

            let add_song_btn = kit::action_btn(
                "Add Song",
                Some(icons::UiIcon::Plus),
                kit::ButtonVariant::Action,
                Some(ADD_SONG_PLAYLIST_HELP),
                &ctx,
            );
            add_song_btn.set_halign(Align::Start);
            add_song_btn.set_focusable(false);
            add_song_btn.set_focus_on_click(false);
            let app_as = app.clone();
            let pid_as = pl.id.clone();
            add_song_btn.connect_clicked(move |_| {
                open_playlist_add_song_view(&app_as, &pid_as);
            });
            body.append(&add_song_btn);

            card.append(&body);
        }

        rows_box.append(&card);
    }
}

/// Push an in-drawer `SheetFrame` view for adding Songs to a Playlist (no nested scrollbars).
fn open_playlist_add_song_view(app: &Rc<RefCell<App>>, playlist_id: &str) {
    let (sheet, pl, catalog_songs, initial_query, ctx) = {
        let mut a = app.borrow_mut();
        let Some(sheet) = shell::try_ui_shell().map(|s| s.songs.sheet.clone()) else {
            return;
        };
        let Some(pl) = a.core.routines.playlist_store.get(playlist_id).cloned() else {
            return;
        };
        a.playlists_tab.picker_query.clear();
        (
            sheet,
            pl,
            a.core.catalog.list_repertoire_songs(),
            String::new(),
            a.kit_ctx(),
        )
    };

    let view = gtk4::Box::new(Orientation::Vertical, 6);

    let search = Entry::new();
    search.set_placeholder_text(Some("Filter songs to add…"));
    kit::add_class(&search, kit::UiClass::Input);
    search.set_text(&initial_query);
    view.append(&search);

    let list_box = gtk4::Box::new(Orientation::Vertical, 4);
    populate_picker_rows(app, &ctx, &list_box, &pl, &catalog_songs, &initial_query);
    view.append(&list_box);

    let done_row = gtk4::Box::new(Orientation::Horizontal, 6);
    done_row.set_halign(Align::End);
    let done_btn = kit::action_btn("Done", None, kit::ButtonVariant::Primary, None, &ctx);
    done_btn.set_focusable(false);
    done_btn.set_focus_on_click(false);
    let app_done = app.clone();
    done_btn.connect_clicked(move |_| {
        pop_songs_sheet_view(&app_done);
    });
    done_row.append(&done_btn);
    view.append(&done_row);

    let app_ps = app.clone();
    let pid_ps = pl.id.clone();
    let list_c = list_box.clone();
    let ctx_c = ctx.clone();
    search.connect_changed(move |ent| {
        let q = ent.text().to_string();
        app_ps.borrow_mut().playlists_tab.picker_query = q.clone();
        let (cur_pl, songs) = {
            let a = app_ps.borrow();
            (
                a.core.routines.playlist_store.get(&pid_ps).cloned(),
                a.core.catalog.list_repertoire_songs(),
            )
        };
        if let Some(p) = cur_pl {
            populate_picker_rows(&app_ps, &ctx_c, &list_c, &p, &songs, &q);
        }
    });

    // If the user pops via SheetFrame's built-in Back button, restore the footer & refresh.
    let app_unmap = app.clone();
    let sheet_unmap = sheet.clone();
    view.connect_unmap(move |_| {
        let app_i = app_unmap.clone();
        let sheet_i = sheet_unmap.clone();
        glib::idle_add_local_once(move || {
            if sheet_i.push_depth() == 0 {
                sheet_i.set_footer_visible(true);
                rebuild_playlists_tab(&app_i);
            }
        });
    });

    sheet.set_footer_visible(false);
    sheet.push_view(&pl.name, &view);
}

fn populate_picker_rows(
    app: &Rc<RefCell<App>>,
    ctx: &kit::UiKitContext,
    container: &gtk4::Box,
    pl: &Playlist,
    catalog_songs: &[RepertoireSongSource],
    query: &str,
) {
    clear_box(container);
    let filtered = filter_catalog_songs_for_picker(catalog_songs, query);
    if filtered.is_empty() {
        let lbl = Label::new(Some("No matching songs"));
        kit::add_class(&lbl, kit::UiClass::EmptyState);
        container.append(&lbl);
        return;
    }
    for s in filtered {
        let dup = count_slug_in_playlist(pl, &s.slug);
        let btn = Button::new();
        kit::add_class(&btn, kit::UiClass::BtnCardRow);
        kit::set_state(&btn, kit::UiState::Selected, dup > 0);
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        let tl = Label::builder()
            .label(&s.title)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&tl, kit::UiClass::TextBody);
        let dur = Label::new(Some(&format_duration_mmss(s.duration)));
        kit::add_class(&dur, kit::UiClass::TextMono);
        kit::add_class(&dur, kit::UiClass::TextMuted);
        let badge = kit::pill_label(
            &playlist_picker_duplicate_badge(dup),
            if dup > 0 {
                kit::Tone::Accent
            } else {
                kit::Tone::Neutral
            },
            None,
            ctx,
        );
        row.append(&tl);
        row.append(&dur);
        row.append(&badge);
        btn.set_child(Some(&row));

        let app_ap = app.clone();
        let pid_ap = pl.id.clone();
        let slug_ap = s.slug.clone();
        let cont_c = container.clone();
        let ctx_c = ctx.clone();
        btn.connect_clicked(move |_| {
            mutate_playlist_and_sync(&app_ap, &pid_ap, |store| {
                store.append_song(&pid_ap, &slug_ap);
            });
            let (cur_pl, songs, q) = {
                let a = app_ap.borrow();
                (
                    a.core.routines.playlist_store.get(&pid_ap).cloned(),
                    a.core.catalog.list_repertoire_songs(),
                    a.playlists_tab.picker_query.clone(),
                )
            };
            if let Some(p) = cur_pl {
                populate_picker_rows(&app_ap, &ctx_c, &cont_c, &p, &songs, &q);
            }
        });
        container.append(&btn);
    }
}

fn mutate_playlist_and_sync(
    app: &Rc<RefCell<App>>,
    playlist_id: &str,
    mutate: impl FnOnce(&mut crate::practice_routine::PlaylistStore),
) {
    let effects = {
        let mut a = app.borrow_mut();
        mutate(&mut a.core.routines.playlist_store);
        persist_playlists_app(&mut a);
        let (updated, all_presets) = (
            a.core.routines.playlist_store.get(playlist_id).cloned(),
            BiasLibrary::global().list_presets(),
        );
        if let Some(pl) = updated {
            let App { core, .. } = &mut *a;
            let resolver =
                crate::practice_routine::SongCatalogResolver::new(&core.catalog, &all_presets);
            if let crate::practice_routine::ActiveSession::Playlist(session) =
                core.session_mgr.active_mut()
                && session.playlist_id() == playlist_id
            {
                session.sync_from_playlist(&pl, &resolver)
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        }
    };
    if !effects.is_empty() {
        apply_playlist_effects(app, effects);
    }
    {
        let a = app.borrow();
        refresh_top_dock(&a);
        refresh_songs_dialog_tabs(&a);
    }
    rebuild_playlist_queue_popover(app);
    rebuild_playlists_tab(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_song(slug: &str, title: &str, duration: f64) -> RepertoireSongSource {
        RepertoireSongSource {
            slug: slug.to_string(),
            title: title.to_string(),
            duration,
            loops: Vec::new(),
        }
    }

    #[test]
    fn formats_playlist_summary_singular_and_plural() {
        assert_eq!(format_playlist_summary(0, 0.0), "0 songs · 0:00");
        assert_eq!(format_playlist_summary(1, 185.0), "1 song · 3:05");
        assert_eq!(format_playlist_summary(3, 754.4), "3 songs · 12:34");
    }

    #[test]
    fn duplicate_badge_reflects_occurrence_count() {
        assert_eq!(playlist_picker_duplicate_badge(0), "Add");
        assert_eq!(playlist_picker_duplicate_badge(1), "Added");
        assert_eq!(playlist_picker_duplicate_badge(2), "Added (2)");
        assert_eq!(playlist_picker_duplicate_badge(5), "Added (5)");
    }

    #[test]
    fn picker_filter_matches_title_or_slug_case_insensitively() {
        let songs = vec![
            mk_song("sweet-child", "Sweet Child O' Mine", 356.0),
            mk_song("hysteria", "Hysteria", 227.0),
            mk_song("iron-man", "Iron Man", 355.0),
        ];
        assert_eq!(filter_catalog_songs_for_picker(&songs, "").len(), 3);
        let m1 = filter_catalog_songs_for_picker(&songs, "HYST");
        assert_eq!(m1.len(), 1);
        assert_eq!(m1[0].slug, "hysteria");
        let m2 = filter_catalog_songs_for_picker(&songs, "sweet-child");
        assert_eq!(m2.len(), 1);
        assert_eq!(m2[0].title, "Sweet Child O' Mine");
    }
}
