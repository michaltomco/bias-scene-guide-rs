//! `[Song Title ▾]` Overlay → `Playlists` tab UI.
//!
//! Provides inline Playlist creation, full-card clickable Playlist headers,
//! ordered Song rows with reorder/jump/remove controls, missing-Song badges,
//! and a recessed inline filterable Song picker adder with duplicate count badges.

use super::*;
use crate::practice_routine::Playlist;
use crate::song_catalog::RepertoireSongSource;

pub(super) struct PlaylistsTabState {
    pub(super) expanded_playlist_id: Option<String>,
    pub(super) picker_open_for_id: Option<String>,
    pub(super) picker_query: String,
    pub(super) new_playlist_draft: String,
    pub(super) root: Option<gtk4::Box>,
    pub(super) rows_box: Option<gtk4::Box>,
    pub(super) error_lbl: Option<Label>,
    pub(super) new_name_entry: Option<Entry>,
    pub(super) playlists_scroll: Option<ScrolledWindow>,
}

impl PlaylistsTabState {
    pub(super) fn new() -> Self {
        Self {
            expanded_playlist_id: None,
            picker_open_for_id: None,
            picker_query: String::new(),
            new_playlist_draft: String::new(),
            root: None,
            rows_box: None,
            error_lbl: None,
            new_name_entry: None,
            playlists_scroll: None,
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
        0 => "+".to_string(),
        1 => "✓".to_string(),
        n => format!("✓ {n}"),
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

pub(super) fn build_playlists_tab(app: &Rc<RefCell<App>>) -> gtk4::Box {
    let root = gtk4::Box::new(Orientation::Vertical, 6);
    root.set_visible(false);

    // Inline creation bar: name input + primary [+] button
    let create_row = gtk4::Box::new(Orientation::Horizontal, 4);
    let name_entry = Entry::new();
    name_entry.set_placeholder_text(Some("New playlist…"));
    name_entry.add_css_class("lick-search");
    name_entry.set_hexpand(true);
    let app_chg = app.clone();
    name_entry.connect_changed(move |ent| {
        app_chg.borrow_mut().playlists_tab.new_playlist_draft = ent.text().to_string();
    });
    let app_act = app.clone();
    name_entry.connect_activate(move |_| {
        create_playlist_from_draft(&app_act);
    });

    let add_btn = Button::with_label("+");
    add_btn.add_css_class("lick-add-btn");
    add_btn.set_focusable(false);
    add_btn.set_focus_on_click(false);
    add_btn.set_tooltip_text(Some("Create Playlist"));
    let app_add = app.clone();
    add_btn.connect_clicked(move |_| {
        create_playlist_from_draft(&app_add);
    });

    create_row.append(&name_entry);
    create_row.append(&add_btn);
    root.append(&create_row);

    let error_lbl = Label::builder().label("").xalign(0.0).wrap(true).build();
    error_lbl.add_css_class("pset-err-lbl");
    error_lbl.set_visible(false);
    root.append(&error_lbl);

    let scroll = ScrolledWindow::new();
    scroll.add_css_class("edit-scroll");
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_overlay_scrolling(true);
    scroll.set_kinetic_scrolling(false);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(300);
    scroll.set_focusable(false);
    let rows_box = gtk4::Box::new(Orientation::Vertical, 5);
    scroll.set_child(Some(&rows_box));
    root.append(&scroll);

    {
        let mut a = app.borrow_mut();
        a.playlists_tab.root = Some(root.clone());
        a.playlists_tab.rows_box = Some(rows_box);
        a.playlists_tab.error_lbl = Some(error_lbl);
        a.playlists_tab.new_name_entry = Some(name_entry);
        a.playlists_tab.playlists_scroll = Some(scroll);
    }
    root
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
        let created_id = a.routines.playlist_store.create(&name).id.clone();
        a.playlists_tab.expanded_playlist_id = Some(created_id);
        a.playlists_tab.new_playlist_draft.clear();
        if let Some(ref ent) = a.playlists_tab.new_name_entry {
            ent.set_text("");
        }
        persist_playlists(&mut a.routines);
    }
    refresh_songs_dialog_tabs(&app.borrow());
    rebuild_playlists_tab(app);
}

fn set_playlist_tab_error(a: &App, msg: Option<&str>) {
    if let Some(ref lbl) = a.playlists_tab.error_lbl {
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
        picker_id,
        picker_query,
        active_pl_id,
        active_pl_idx,
        err_msg,
    ) = {
        let a = app.borrow();
        let Some(rb) = a.playlists_tab.rows_box.clone() else {
            return;
        };
        let (apl_id, apl_idx) = match a.routines.session_mgr.active() {
            crate::practice_routine::ActiveSession::Playlist(p) if !p.is_stopped() => {
                (Some(p.playlist_id().to_string()), Some(p.current_idx()))
            }
            _ => (None, None),
        };
        (
            rb,
            a.routines.playlist_store.all().to_vec(),
            a.catalog.list_repertoire_songs(),
            a.playlists_tab.expanded_playlist_id.clone(),
            a.playlists_tab.picker_open_for_id.clone(),
            a.playlists_tab.picker_query.clone(),
            apl_id,
            apl_idx,
            a.routines.error_msg.clone(),
        )
    };
    set_playlist_tab_error(&app.borrow(), err_msg.as_deref());
    if let Some(ref btn) = app.borrow().repertoire_ui.tab_playlists_btn {
        btn.set_label(&format!("Playlists ({})", playlists.len()));
    }
    clear_box(&rows_box);

    if playlists.is_empty() {
        let empty = Label::builder()
            .label("No playlists yet — create one above for continuous back-to-back playback.")
            .xalign(0.5)
            .wrap(true)
            .hexpand(true)
            .build();
        empty.add_css_class("edit-empty");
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
        card.add_css_class("pl-card");
        if is_active_pl {
            card.add_css_class("pl-card-active");
        }

        // Full-card clickable header row
        let hdr = gtk4::Box::new(Orientation::Horizontal, 4);
        let toggle_btn = Button::new();
        toggle_btn.add_css_class("card-click-hdr");
        toggle_btn.set_hexpand(true);
        toggle_btn.set_focusable(false);
        toggle_btn.set_focus_on_click(false);
        let hdr_inner = gtk4::Box::new(Orientation::Horizontal, 6);
        hdr_inner.set_hexpand(true);
        let chev = Label::new(Some(if is_expanded { "▾" } else { "▸" }));
        chev.add_css_class("pl-chev");
        let name_lbl = Label::builder()
            .label(&pl.name)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        name_lbl.add_css_class("song-row-title");
        hdr_inner.append(&chev);
        hdr_inner.append(&name_lbl);
        if is_active_pl {
            let playing_badge = Label::new(Some("Playing"));
            playing_badge.add_css_class("pl-playing-badge");
            hdr_inner.append(&playing_badge);
        }
        let meta_lbl = Label::new(Some(&format_playlist_summary(
            pl.song_slugs.len(),
            total_dur,
        )));
        meta_lbl.add_css_class("pl-meta-lbl");
        hdr_inner.append(&meta_lbl);
        toggle_btn.set_child(Some(&hdr_inner));
        let app_tg = app.clone();
        let pid_tg = pl.id.clone();
        toggle_btn.connect_clicked(move |_| {
            {
                let mut a = app_tg.borrow_mut();
                if a.playlists_tab.expanded_playlist_id.as_deref() == Some(pid_tg.as_str()) {
                    a.playlists_tab.expanded_playlist_id = None;
                    if a.playlists_tab.picker_open_for_id.as_deref() == Some(pid_tg.as_str()) {
                        a.playlists_tab.picker_open_for_id = None;
                    }
                } else {
                    a.playlists_tab.expanded_playlist_id = Some(pid_tg.clone());
                }
            }
            rebuild_playlists_tab(&app_tg);
        });

        let play_btn = Button::with_label("▶");
        play_btn.add_css_class("sm-btn-primary");
        play_btn.set_sensitive(!pl.song_slugs.is_empty());
        play_btn.set_focusable(false);
        play_btn.set_focus_on_click(false);
        play_btn.set_tooltip_text(Some("Play Playlist from start"));
        let app_pl = app.clone();
        let pid_pl = pl.id.clone();
        play_btn.connect_clicked(move |_| {
            start_playlist_by_id(&app_pl, &pid_pl, 0);
        });

        let del_btn = Button::with_label("×");
        del_btn.add_css_class("edit-del");
        del_btn.set_focusable(false);
        del_btn.set_focus_on_click(false);
        del_btn.set_tooltip_text(Some("Delete Playlist"));
        let app_dl = app.clone();
        let pid_dl = pl.id.clone();
        del_btn.connect_clicked(move |_| {
            let was_active = {
                let mut a = app_dl.borrow_mut();
                let active = matches!(
                    a.routines.session_mgr.active(),
                    crate::practice_routine::ActiveSession::Playlist(p)
                        if p.playlist_id() == pid_dl
                );
                a.routines.playlist_store.delete(&pid_dl);
                if a.playlists_tab.expanded_playlist_id.as_deref() == Some(pid_dl.as_str()) {
                    a.playlists_tab.expanded_playlist_id = None;
                }
                if a.playlists_tab.picker_open_for_id.as_deref() == Some(pid_dl.as_str()) {
                    a.playlists_tab.picker_open_for_id = None;
                }
                persist_playlists(&mut a.routines);
                active
            };
            if was_active {
                dock_stop(&app_dl);
            }
            refresh_songs_dialog_tabs(&app_dl.borrow());
            rebuild_playlists_tab(&app_dl);
        });

        hdr.append(&toggle_btn);
        hdr.append(&play_btn);
        hdr.append(&del_btn);
        card.append(&hdr);

        if is_expanded {
            let body = gtk4::Box::new(Orientation::Vertical, 3);
            body.add_css_class("pl-body");

            if pl.song_slugs.is_empty() {
                let empty_lbl = Label::builder()
                    .label("Empty playlist — add Songs below.")
                    .xalign(0.0)
                    .build();
                empty_lbl.add_css_class("preset-hint");
                body.append(&empty_lbl);
            }

            let count = pl.song_slugs.len();
            for (idx, slug) in pl.song_slugs.iter().enumerate() {
                let found = song_map.get(slug.as_str()).copied();
                let is_missing = found.is_none();
                let is_cur_track = is_active_pl && active_pl_idx == Some(idx);

                let srow = gtk4::Box::new(Orientation::Horizontal, 4);
                srow.add_css_class("pl-song-row");
                if is_cur_track {
                    srow.add_css_class("pl-song-row-active");
                }
                if is_missing {
                    srow.add_css_class("pl-song-missing");
                }

                let title_str = found.map(|s| s.title.as_str()).unwrap_or(slug.as_str());
                let title_lbl = Label::builder()
                    .label(format!("{}. {title_str}", idx + 1))
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk4::pango::EllipsizeMode::End)
                    .build();
                title_lbl.add_css_class("pl-song-title");
                srow.append(&title_lbl);

                if let Some(s) = found {
                    let dur_lbl = Label::new(Some(&format_duration_mmss(s.duration)));
                    dur_lbl.add_css_class("pl-meta-lbl");
                    srow.append(&dur_lbl);
                } else {
                    let miss_badge = Label::new(Some("Missing"));
                    miss_badge.add_css_class("lick-badge-missing");
                    srow.append(&miss_badge);
                }

                let row_play = Button::with_label("▶");
                row_play.add_css_class("lick-icon-btn");
                row_play.set_sensitive(!is_missing);
                row_play.set_focusable(false);
                row_play.set_focus_on_click(false);
                row_play.set_tooltip_text(Some("Play from this Song"));
                let app_rp = app.clone();
                let pid_rp = pl.id.clone();
                row_play.connect_clicked(move |_| {
                    start_playlist_by_id(&app_rp, &pid_rp, idx);
                });

                let up_btn = Button::with_label("↑");
                up_btn.add_css_class("lick-icon-btn");
                up_btn.set_sensitive(idx > 0);
                up_btn.set_focusable(false);
                up_btn.set_focus_on_click(false);
                up_btn.set_tooltip_text(Some("Move up"));
                let app_up = app.clone();
                let pid_up = pl.id.clone();
                up_btn.connect_clicked(move |_| {
                    mutate_playlist_and_sync(&app_up, &pid_up, |store| {
                        store.move_item(&pid_up, idx, -1);
                    });
                });

                let dn_btn = Button::with_label("↓");
                dn_btn.add_css_class("lick-icon-btn");
                dn_btn.set_sensitive(idx + 1 < count);
                dn_btn.set_focusable(false);
                dn_btn.set_focus_on_click(false);
                dn_btn.set_tooltip_text(Some("Move down"));
                let app_dn = app.clone();
                let pid_dn = pl.id.clone();
                dn_btn.connect_clicked(move |_| {
                    mutate_playlist_and_sync(&app_dn, &pid_dn, |store| {
                        store.move_item(&pid_dn, idx, 1);
                    });
                });

                let rm_btn = Button::with_label("×");
                rm_btn.add_css_class("edit-del");
                rm_btn.set_focusable(false);
                rm_btn.set_focus_on_click(false);
                rm_btn.set_tooltip_text(Some("Remove Song from Playlist"));
                let app_rm = app.clone();
                let pid_rm = pl.id.clone();
                rm_btn.connect_clicked(move |_| {
                    mutate_playlist_and_sync(&app_rm, &pid_rm, |store| {
                        store.remove_item(&pid_rm, idx);
                    });
                });

                srow.append(&row_play);
                srow.append(&up_btn);
                srow.append(&dn_btn);
                srow.append(&rm_btn);
                body.append(&srow);
            }

            // Recessed dark filterable inline Song picker adder
            let is_picker_open = picker_id.as_deref() == Some(pl.id.as_str());
            let picker_toggle = Button::with_label(if is_picker_open {
                "Add Song ▴"
            } else {
                "+ ▾"
            });
            picker_toggle.add_css_class("pl-picker-toggle");
            picker_toggle.set_halign(Align::Start);
            picker_toggle.set_focusable(false);
            picker_toggle.set_focus_on_click(false);
            picker_toggle.set_tooltip_text(Some("Toggle inline Song picker"));
            let app_pt = app.clone();
            let pid_pt = pl.id.clone();
            picker_toggle.connect_clicked(move |_| {
                {
                    let mut a = app_pt.borrow_mut();
                    if a.playlists_tab.picker_open_for_id.as_deref() == Some(pid_pt.as_str()) {
                        a.playlists_tab.picker_open_for_id = None;
                        a.playlists_tab.picker_query.clear();
                    } else {
                        a.playlists_tab.picker_open_for_id = Some(pid_pt.clone());
                    }
                }
                rebuild_playlists_tab(&app_pt);
            });
            body.append(&picker_toggle);

            if is_picker_open {
                let picker_box = gtk4::Box::new(Orientation::Vertical, 4);
                picker_box.add_css_class("pl-inline-picker");

                let search = Entry::new();
                search.set_placeholder_text(Some("Filter songs to add…"));
                search.add_css_class("lick-search");
                search.set_text(&picker_query);
                let picker_list = gtk4::Box::new(Orientation::Vertical, 2);
                populate_picker_rows(app, &picker_list, pl, &catalog_songs, &picker_query);

                let app_ps = app.clone();
                let pid_ps = pl.id.clone();
                let pl_list_c = picker_list.clone();
                search.connect_changed(move |ent| {
                    let q = ent.text().to_string();
                    app_ps.borrow_mut().playlists_tab.picker_query = q.clone();
                    let (cur_pl, songs) = {
                        let a = app_ps.borrow();
                        (
                            a.routines.playlist_store.get(&pid_ps).cloned(),
                            a.catalog.list_repertoire_songs(),
                        )
                    };
                    if let Some(p) = cur_pl {
                        populate_picker_rows(&app_ps, &pl_list_c, &p, &songs, &q);
                    }
                });

                let pscroll = ScrolledWindow::new();
                pscroll.set_policy(PolicyType::Never, PolicyType::Automatic);
                pscroll.set_propagate_natural_height(true);
                pscroll.set_max_content_height(140);
                pscroll.set_child(Some(&picker_list));

                picker_box.append(&search);
                picker_box.append(&pscroll);
                body.append(&picker_box);
            }

            card.append(&body);
        }

        rows_box.append(&card);
    }
}

fn populate_picker_rows(
    app: &Rc<RefCell<App>>,
    container: &gtk4::Box,
    pl: &Playlist,
    catalog_songs: &[RepertoireSongSource],
    query: &str,
) {
    clear_box(container);
    let filtered = filter_catalog_songs_for_picker(catalog_songs, query);
    if filtered.is_empty() {
        let lbl = Label::new(Some("No matching songs"));
        lbl.add_css_class("preset-hint");
        container.append(&lbl);
        return;
    }
    for s in filtered {
        let dup = count_slug_in_playlist(pl, &s.slug);
        let btn = Button::new();
        btn.add_css_class("pl-picker-row");
        btn.set_focusable(false);
        btn.set_focus_on_click(false);
        let row = gtk4::Box::new(Orientation::Horizontal, 6);
        let tl = Label::builder()
            .label(&s.title)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        tl.add_css_class("pl-song-title");
        let dur = Label::new(Some(&format_duration_mmss(s.duration)));
        dur.add_css_class("pl-meta-lbl");
        let badge = Label::new(Some(&playlist_picker_duplicate_badge(dup)));
        badge.add_css_class(if dup > 0 {
            "pl-dup-badge-on"
        } else {
            "pl-dup-badge"
        });
        row.append(&tl);
        row.append(&dur);
        row.append(&badge);
        btn.set_child(Some(&row));

        let app_ap = app.clone();
        let pid_ap = pl.id.clone();
        let slug_ap = s.slug.clone();
        btn.connect_clicked(move |_| {
            mutate_playlist_and_sync(&app_ap, &pid_ap, |store| {
                store.append_song(&pid_ap, &slug_ap);
            });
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
        mutate(&mut a.routines.playlist_store);
        persist_playlists(&mut a.routines);
        let (updated, all_presets) = (
            a.routines.playlist_store.get(playlist_id).cloned(),
            BiasLibrary::global().list_presets(),
        );
        if let Some(pl) = updated {
            let App {
                catalog, routines, ..
            } = &mut *a;
            let resolver = crate::practice_routine::SongCatalogResolver::new(catalog, &all_presets);
            if let crate::practice_routine::ActiveSession::Playlist(session) =
                routines.session_mgr.active_mut()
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
        assert_eq!(playlist_picker_duplicate_badge(0), "+");
        assert_eq!(playlist_picker_duplicate_badge(1), "✓");
        assert_eq!(playlist_picker_duplicate_badge(2), "✓ 2");
        assert_eq!(playlist_picker_duplicate_badge(5), "✓ 5");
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
