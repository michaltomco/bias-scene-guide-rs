use super::*;

pub(in crate::ui) fn rebuild_rec_takes(app: &Rc<RefCell<App>>) {
    run_guarded(&REBUILD_TAKES_ACTIVE, || {
        rebuild_rec_takes_inner(app);
    });
}

fn rebuild_rec_takes_inner(app: &Rc<RefCell<App>>) {
    let (box_opt, snap, ctx) = {
        let a = app.borrow();
        (
            shell::try_ui_shell().map(|v| v.recording.takes_box.clone()),
            a.rec_controller().snapshot(),
            a.kit_ctx(),
        )
    };
    let is_live = snap.is_capturing;
    let prev_id = snap.playing_preview_id;
    let Some(bx) = box_opt else {
        return;
    };
    clear_box(&bx);
    let Some(entry) = snap.takes_summary else {
        return;
    };
    if entry.takes.is_empty() {
        let empty = Label::builder()
            .label("No completed takes yet — hit Record Loop to capture dry DI takes.")
            .xalign(0.0)
            .wrap(true)
            .build();
        kit::add_class(&empty, kit::UiClass::EmptyState);
        bx.append(&empty);
        return;
    }

    for take in entry.takes.iter().rev() {
        let is_main = entry.main_take.as_deref() == Some(take.id.as_str());
        let is_playing = prev_id.as_deref() == Some(take.id.as_str());

        let row = gtk4::Box::new(Orientation::Horizontal, 8);
        kit::add_class(&row, kit::UiClass::ListRow);
        if is_main {
            kit::set_state(&row, kit::UiState::Selected, true);
        }

        let info = gtk4::Box::new(Orientation::Vertical, 1);
        info.set_hexpand(true);
        let top = gtk4::Box::new(Orientation::Horizontal, 6);
        let title = Label::builder()
            .label(take.id.replace('_', " ").to_uppercase())
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&title, kit::UiClass::TextTitle);
        top.append(&title);
        if is_main {
            let mb = kit::pill_label("MAIN", kit::Tone::Ok, None, &ctx);
            top.append(&mb);
        }
        if take.clips > 0 {
            let cb = kit::pill_label(
                &format!("{} CLIP", take.clips),
                kit::Tone::Danger,
                None,
                &ctx,
            );
            top.append(&cb);
        }
        info.append(&top);

        let meta = Label::builder()
            .label(format!(
                "{:.1}s · peak {:.1} dBFS · rms {:.1} dBFS · {}",
                take.duration, take.peak_dbfs, take.act_rms_dbfs, take.created_at
            ))
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .build();
        kit::add_class(&meta, kit::UiClass::TextMono);
        kit::add_class(&meta, kit::UiClass::TextMuted);
        info.append(&meta);
        row.append(&info);

        let play_b = kit::icon_btn(
            icons::UiIcon::Play {
                playing: is_playing,
            },
            kit::ButtonVariant::FlatIcon,
            kit::HelpSpec {
                title: if is_playing {
                    "Stop Preview"
                } else {
                    "Preview Take"
                },
                shortcut: None,
                body: None,
            },
            &ctx,
        );
        play_b.set_active(is_playing);
        play_b.button.set_focusable(false);
        play_b.button.set_focus_on_click(false);
        play_b.button.set_sensitive(!is_live);
        let app_pl = app.clone();
        let take_pl = take.clone();
        play_b.button.connect_clicked(move |_| {
            toggle_play_take(&app_pl, &take_pl);
        });
        row.append(&play_b.button);

        if !is_main {
            let use_b = kit::action_btn("Use", None, kit::ButtonVariant::Action, None, &ctx);
            use_b.set_valign(Align::Center);
            use_b.set_focusable(false);
            use_b.set_focus_on_click(false);
            use_b.set_sensitive(!is_live);
            let app_u = app.clone();
            let tid_u = take.id.clone();
            use_b.connect_clicked(move |_| {
                if app_u
                    .borrow()
                    .rec_controller()
                    .set_main_take(tid_u.clone())
                    .is_err()
                {
                    refresh_rec_controls_app(&app_u);
                }
                rebuild_rec_slot_pills(&app_u);
                rebuild_rec_takes(&app_u);
            });
            row.append(&use_b);
        }

        let app_d = app.clone();
        let tid_d = take.id.clone();
        let del_b = kit::confirm_btn(
            "Delete",
            "Confirm?",
            Some(icons::UiIcon::Trash),
            Some(kit::HelpSpec {
                title: "Delete Take",
                shortcut: None,
                body: None,
            }),
            &ctx,
            move || {
                if app_d
                    .borrow()
                    .rec_controller()
                    .delete_take(tid_d.clone())
                    .is_err()
                {
                    refresh_rec_controls_app(&app_d);
                }
                rebuild_rec_slot_pills(&app_d);
                rebuild_rec_takes(&app_d);
            },
        );
        del_b.button.set_valign(Align::Center);
        del_b.button.set_focusable(false);
        del_b.button.set_focus_on_click(false);
        del_b.button.set_sensitive(!is_live);
        row.append(&del_b.button);

        bx.append(&row);
    }
}

pub(in crate::ui) fn toggle_play_take(app: &Rc<RefCell<App>>, take: &rec_store::TakeRecord) {
    let (already, deferred) = {
        let mut a = app.borrow_mut();
        let snap = a.rec_controller().snapshot();
        if snap.is_capturing {
            return;
        }
        let already = snap.playing_preview_id.as_deref() == Some(take.id.as_str());
        if already {
            let outcome = a.core.stop_take_preview();
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            (true, deferred)
        } else {
            let outcome = dispatch_playback_borrowed(
                &mut a,
                PlaybackIntent::StartRecordingPreview {
                    target: crate::playback_coordinator::RecordingPreviewTarget::Take(
                        take.id.clone(),
                    ),
                    has_layout: true,
                },
            );
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            if outcome.rejected_reason.is_some() || outcome.error.is_some() {
                drop(a);
                run_deferred_ui_actions(app, deferred);
                return;
            }
            a.rec_play_pos_s = Some(0.0);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = snap
                .layout
                .as_ref()
                .map(|l| l.total_s)
                .unwrap_or(take.duration);
            a.rec_play_mode = WaveformPlayMode::Preview;
            (false, deferred)
        }
    };
    run_deferred_ui_actions(app, deferred);
    if already {
        let wf_opt = {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            a.rec_anim_active = false;
            shell::try_ui_shell().map(|v| v.recording.waveform.clone())
        };
        if let Some(wf) = wf_opt {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        rebuild_rec_takes(app);
        return;
    }
    rebuild_rec_takes(app);
    ensure_rec_anim(app);
}

pub(in crate::ui) fn start_rec_backing_live(app: &Rc<RefCell<App>>) {
    let (ok, deferred) = {
        let mut a = app.borrow_mut();
        let outcome = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StartRecordingPreview {
                target: crate::playback_coordinator::RecordingPreviewTarget::Backing,
                has_layout: true,
            },
        );
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        if outcome.rejected_reason.is_some() || outcome.error.is_some() {
            (false, deferred)
        } else {
            let total_s = a
                .rec_controller()
                .snapshot()
                .layout
                .as_ref()
                .map(|l| l.total_s)
                .unwrap_or(1.0);
            a.rec_play_pos_s = Some(0.0);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Preview;
            (true, deferred)
        }
    };
    run_deferred_ui_actions(app, deferred);
    if ok {
        refresh_rec_controls_app(app);
        ensure_rec_anim(app);
    }
}

pub(in crate::ui) fn toggle_rec_backing(app: &Rc<RefCell<App>>) {
    let (already, has_layout, deferred) = {
        let mut a = app.borrow_mut();
        let snap = a.rec_controller().snapshot();
        if snap.is_capturing {
            return;
        }
        let already = snap.playing_preview_id.as_deref() == Some("__backing__");
        let has_layout = snap.layout.is_some();
        if already {
            let outcome = a.core.stop_take_preview();
            (
                true,
                has_layout,
                Some(apply_dirty_ui_borrowed(&mut a, &outcome)),
            )
        } else {
            (false, has_layout, None)
        }
    };
    if let Some(d) = deferred {
        run_deferred_ui_actions(app, d);
    }
    if already {
        let wf_opt = {
            let mut a = app.borrow_mut();
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            a.rec_anim_active = false;
            shell::try_ui_shell().map(|v| v.recording.waveform.clone())
        };
        if let Some(wf) = wf_opt {
            wf.set_playhead(None, WaveformPlayMode::Idle);
        }
        refresh_rec_controls_app(app);
        return;
    }
    if !has_layout {
        return;
    }
    start_rec_backing_live(app);
}

pub(in crate::ui) fn start_rec_capture_live(app: &Rc<RefCell<App>>) {
    let (started, deferred) = {
        let mut a = app.borrow_mut();
        let snap = a.rec_controller().snapshot();
        let has_layout = snap.layout.is_some();
        let has_loop = snap.selected_loop.is_some();
        let port = a.rec_input_port.clone();
        let outcome = dispatch_playback_borrowed(
            &mut a,
            PlaybackIntent::StartRecordingCapture {
                input_port: port,
                has_layout,
                has_loop,
            },
        );
        let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
        if outcome.rejected_reason.is_some() || outcome.error.is_some() {
            (false, deferred)
        } else {
            let total_s = a
                .rec_controller()
                .snapshot()
                .layout
                .as_ref()
                .map(|l| l.total_s)
                .unwrap_or(1.0);
            a.rec_play_pos_s = Some(0.0);
            a.rec_play_pos_mono = Some(Instant::now());
            a.rec_play_total_s = total_s;
            a.rec_play_mode = WaveformPlayMode::Recording;
            (true, deferred)
        }
    };
    run_deferred_ui_actions(app, deferred);
    if started {
        refresh_rec_controls_app(app);
        let close_plan = app.borrow_mut().core.dropdowns.on_recording_started();
        execute_dropdown_plan(app, close_plan);
        ensure_rec_anim(app);
    }
}

pub(in crate::ui) fn toggle_rec_record(app: &Rc<RefCell<App>>) {
    let running = app.borrow().rec_running();
    if running {
        let _ = dispatch_playback(app, PlaybackIntent::StopRecordingCapture);
        set_rec_status_app("Stopping… (discarding partial loop)");
        return;
    }
    start_rec_capture_live(app);
}

pub(in crate::ui) fn ensure_rec_anim(app: &Rc<RefCell<App>>) {
    let widget_opt = {
        let mut a = app.borrow_mut();
        if a.rec_anim_active {
            return;
        }
        a.rec_anim_active = true;
        shell::try_ui_shell().map(|v| v.recording.waveform.widget())
    };
    if let Some(widget) = widget_opt {
        let app_c = app.clone();
        widget.add_tick_callback(move |_w, _fc| {
            let (active, wf_update, tab_update) = {
                let mut a = app_c.borrow_mut();
                let snap = a.rec_controller().snapshot();
                let active = a.rec_open()
                    && (snap.is_capturing || snap.playing_preview_id.is_some())
                    && shell::try_ui_shell().is_some_and(|s| s.win.is_visible());
                if !active {
                    a.rec_anim_active = false;
                    (false, None, None)
                } else if let (Some(base), Some(mono)) = (a.rec_play_pos_s, a.rec_play_pos_mono) {
                    let mut pos = base + mono.elapsed().as_secs_f64().clamp(0.0, 0.25);
                    if a.rec_play_total_s > 0.0 {
                        pos = pos.clamp(0.0, a.rec_play_total_s);
                    }
                    let mode = a.rec_play_mode;
                    let wf_update =
                        shell::try_ui_shell().map(|v| (v.recording.waveform.clone(), pos, mode));
                    // Drive compact Recording Tabs playhead if loop has a song_start_s
                    let tab_update = if let (Some(lp), Some(layout), Some(views)) = (
                        snap.selected_loop.as_ref(),
                        snap.layout.as_ref(),
                        shell::try_ui_shell(),
                    ) && let Some(ss) = lp.song_start_s
                    {
                        let song_pos = map_record_playhead(ss, pos, layout.prefix_s);
                        Some((views.recording.tab_canvas.clone(), song_pos))
                    } else {
                        None
                    };
                    (true, wf_update, tab_update)
                } else {
                    (true, None, None)
                }
            };
            if !active {
                return ControlFlow::Break;
            }
            if let Some((wf, pos, mode)) = wf_update {
                wf.set_playhead(Some(pos), mode);
            }
            if let Some((rtc, song_pos)) = tab_update {
                rtc.set_state(song_pos);
            }
            ControlFlow::Continue
        });
    }
}
