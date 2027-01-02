use super::controls::apply_snapshot_waveform_app;
use super::slots::apply_rec_loop_scene;
use super::*;

pub(in crate::ui) fn handle_rec_event(app: &Rc<RefCell<App>>, ev: RecordingControllerEvent) {
    match ev {
        RecordingControllerEvent::SnapshotChanged | RecordingControllerEvent::LayoutReady => {
            let snap = app.borrow().rec_controller().snapshot();
            apply_snapshot_waveform_app(app, &snap);
            refresh_rec_controls_app(app);
        }
        RecordingControllerEvent::CaptureStarted { total_s } => {
            {
                let mut a = app.borrow_mut();
                a.rec_play_pos_s = Some(0.0);
                a.rec_play_pos_mono = Some(Instant::now());
                a.rec_play_total_s = total_s;
                a.rec_play_mode = WaveformPlayMode::Recording;
            }
            refresh_rec_controls_app(app);
            set_rec_scene_picker_open(app, false);
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
            ensure_rec_anim(app);
        }
        RecordingControllerEvent::PlayheadProgress {
            pos_s,
            total_s,
            entry_s,
            is_capture,
            loop_num,
            peak_dbfs,
        } => {
            {
                let mut a = app.borrow_mut();
                a.rec_play_pos_s = Some(pos_s);
                a.rec_play_pos_mono = Some(Instant::now());
                a.rec_play_total_s = total_s;
                a.rec_play_mode = if is_capture {
                    WaveformPlayMode::Recording
                } else {
                    WaveformPlayMode::Preview
                };
            }
            if let Some(pk) = peak_dbfs {
                update_rec_meter_app(pk);
                if let Some(ln) = loop_num {
                    let msg = if pos_s < entry_s {
                        format!(
                            "Loop {ln} · Count-In {:.1}s · DI {pk:.1} dBFS",
                            (entry_s - pos_s).max(0.0),
                        )
                    } else {
                        format!(
                            "Loop {ln} · REC {:.1}/{:.1}s · DI {pk:.1} dBFS",
                            pos_s - entry_s,
                            (total_s - entry_s).max(0.0),
                        )
                    };
                    set_rec_status_app(msg);
                }
            }
        }
        RecordingControllerEvent::TakeSaved => {
            refresh_rec_controls_app(app);
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecordingControllerEvent::TakeSaveFailed | RecordingControllerEvent::Error => {
            refresh_rec_controls_app(app);
        }
        RecordingControllerEvent::CaptureStopped => {
            let (wf_opt, deferred) = {
                let mut a = app.borrow_mut();
                a.rec_play_pos_s = None;
                a.rec_play_mode = WaveformPlayMode::Idle;
                a.rec_anim_active = false;
                let wf_opt = shell::try_ui_shell().map(|v| v.recording.waveform.clone());
                let outcome =
                    dispatch_playback_borrowed(&mut a, PlaybackIntent::RecordingCaptureEnded);
                let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
                (wf_opt, deferred)
            };
            update_rec_meter_app(-99.0);
            if let Some(wf) = wf_opt {
                wf.set_playhead(None, WaveformPlayMode::Idle);
            }
            run_deferred_ui_actions(app, deferred);
            rebuild_rec_slot_pills(app);
            rebuild_rec_takes(app);
        }
        RecordingControllerEvent::PreviewStopped => {
            let (wf_opt, deferred) = {
                let mut a = app.borrow_mut();
                let snap = a.rec_controller().snapshot();
                let wf_opt = if snap.playing_preview_id.is_none() {
                    a.rec_play_pos_s = None;
                    a.rec_play_mode = WaveformPlayMode::Idle;
                    a.rec_anim_active = false;
                    shell::try_ui_shell().map(|v| v.recording.waveform.clone())
                } else {
                    None
                };
                let outcome =
                    dispatch_playback_borrowed(&mut a, PlaybackIntent::RecordingPreviewEnded);
                let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
                (wf_opt, deferred)
            };
            if let Some(wf) = wf_opt {
                wf.set_playhead(None, WaveformPlayMode::Idle);
            }
            run_deferred_ui_actions(app, deferred);
            rebuild_rec_takes(app);
        }
    }
}

pub(in crate::ui) const PLAIN_DRY_MISSING_STATUS: &str =
    "Plain Dry DI Preset not found or unmapped in BIAS FX 2";

fn load_live_bias_presets_and_pc_map() -> crate::setup_session::RecordingMidiLibrary {
    let lib = BiasLibrary::global();
    (lib.list_presets(), lib.load_preset_pc_map())
}

pub(in crate::ui) fn apply_rec_dry_monitor_toggle_with(
    app: &Rc<RefCell<App>>,
    active: bool,
    load_library: impl FnOnce() -> crate::setup_session::RecordingMidiLibrary,
    dispatch_midi: impl FnOnce(SwitchTarget),
) {
    let plan = {
        let mut a = app.borrow_mut();
        if a.syncing_rec_controls || a.rec_running() {
            return;
        }
        a.rec_dry_monitor = active;
        save_current_prefs(&a);
        let scene = a.active_rec_loop().map(|lp| lp.target_scene);
        a.core
            .setup_session
            .set_rec_dry_monitor(active, scene, load_library)
    };
    if plan.plain_dry_unavailable {
        set_rec_status_app(PLAIN_DRY_MISSING_STATUS);
    }
    execute_scene_plan_with(app, plan, dispatch_midi);
}

pub(in crate::ui) fn set_rec_dry_monitor_enabled(app: &Rc<RefCell<App>>, active: bool) {
    apply_rec_dry_monitor_toggle_with(app, active, load_live_bias_presets_and_pc_map, send_target);
}

pub(in crate::ui) fn set_rec_open(app: &Rc<RefCell<App>>, open: bool) {
    set_rec_open_with(app, open, load_live_bias_presets_and_pc_map, send_target);
}

pub(in crate::ui) fn set_rec_open_with(
    app: &Rc<RefCell<App>>,
    open: bool,
    load_library: impl FnOnce() -> crate::setup_session::RecordingMidiLibrary,
    mut send: impl FnMut(SwitchTarget),
) {
    if !open && app.borrow().rec_running() {
        return;
    }
    // Commit suppression before any GTK callbacks can re-enter Scene selection.
    let monitor_plan = {
        let mut a = app.borrow_mut();
        let dry = a.rec_dry_monitor;
        if open {
            a.core.setup_session.open_rec_drawer(dry, load_library)
        } else {
            a.core.setup_session.close_rec_drawer()
        }
    };
    let plain_dry_unavailable = monitor_plan.plain_dry_unavailable;
    execute_scene_plan_with(app, monitor_plan, &mut send);
    set_routine_auto_pause(
        app,
        crate::practice_routine::AutoPauseReason::RecordMode,
        open,
    );
    if open {
        if app.borrow().core.dropdowns.is_open(OverlayId::Songs) {
            set_songs_open(app, false);
        }
        close_other_toolbar_dropdowns(app, None);
        if app.borrow().core.dropdowns.is_tabs_open() {
            set_tabs_open(app, false);
        }
        let (drawer_opt, deferred) = {
            let mut a = app.borrow_mut();
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::OpenRecordingDrawer);
            let drawer_opt = shell::try_ui_shell().map(|v| v.recording.drawer.clone());
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            (drawer_opt, deferred)
        };
        if let Some(d) = drawer_opt {
            d.set_visible(true);
        }
        refresh_rec_btn_app(app);
        refresh_tab_toolbar_btn_visibility(&app.borrow());
        refresh_rec_layout_app();
        run_deferred_ui_actions(app, deferred);
        load_rec_slots_for_song(app, None);
        let snap = app.borrow().rec_controller().snapshot();
        apply_rec_loop_scene(app, &snap, snap.selected_loop_idx, send);
        if plain_dry_unavailable {
            set_rec_status_app(PLAIN_DRY_MISSING_STATUS);
        }
        update_window_geometry(app);
    } else {
        stop_nudge_repeat();
        set_rec_scene_picker_open(app, false);
        let (drawer_opt, tl_opt, deferred, close_plan) = {
            let mut a = app.borrow_mut();
            let outcome = dispatch_playback_borrowed(&mut a, PlaybackIntent::CloseRecordingDrawer);
            a.rec_anim_active = false;
            let close_plan = a.core.dropdowns.close_overlay(OverlayId::RecTabParts);
            a.rec_explicit_dir = None;
            a.rec_play_pos_s = None;
            a.rec_play_mode = WaveformPlayMode::Idle;
            let drawer_opt = shell::try_ui_shell().map(|v| v.recording.drawer.clone());
            let tl_opt = shell::try_ui_shell().map(|v| v.transport.timeline.clone());
            let deferred = apply_dirty_ui_borrowed(&mut a, &outcome);
            (drawer_opt, tl_opt, deferred, close_plan)
        };
        execute_dropdown_plan(app, close_plan);
        if let Some(d) = drawer_opt {
            d.set_visible(false);
        }
        if let Some(tl) = tl_opt {
            tl.queue_draw();
        }
        refresh_rec_btn_app(app);
        refresh_tab_toolbar_btn_visibility(&app.borrow());
        run_deferred_ui_actions(app, deferred);
        if !app.borrow().core.dropdowns.is_tabs_open() {
            set_tabs_open(app, true);
        } else {
            update_window_geometry(app);
        }
    }
}

pub(in crate::ui) fn apply_record_launch_request(app: &Rc<RefCell<App>>, req: RecordLaunchRequest) {
    if app.borrow().rec_running() {
        return;
    }
    if let Some(ref slug) = req.slug {
        activate_song_setup(
            app,
            slug,
            crate::setup_session::ActivationTarget::ResolveSongDefault {
                prefer_current_if_linked: true,
            },
            NavigationOrigin::UserNavigation,
            true,
        );
    }
    // Default Audio Mix to no_<instrument> when launched via --record
    let deferred = {
        let mut a = app.borrow_mut();
        if let Some(s) = a.core.setup_session.song() {
            let no_inst = format!("no_{}", a.core.setup_session.timeline_inst());
            if s.tracks.contains_key(&no_inst) {
                let outcome = dispatch_playback_borrowed(
                    &mut a,
                    PlaybackIntent::SetAudioMix { mix_mode: no_inst },
                );
                Some(apply_dirty_ui_borrowed(&mut a, &outcome))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(d) = deferred {
        run_deferred_ui_actions(app, d);
    }
    app.borrow_mut().rec_explicit_dir = req.explicit_dir.clone();
    set_rec_open(app, true);
    if let Some(sh) = shell::try_ui_shell() {
        sh.win.present();
    }
}

pub(in crate::ui) enum CtlIpcCommand {
    Record(RecordLaunchRequest),
    BiasOutput { sink: String },
}

fn dispatch_ctl_ipc_line(line: &str, on_cmd: &(impl Fn(CtlIpcCommand) + Send + 'static)) {
    if !line.trim().is_empty()
        && let Ok(v) = serde_json::from_str::<Value>(line)
    {
        match v.get("cmd").and_then(|c| c.as_str()) {
            Some("record") => {
                let slug = v
                    .get("slug")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string());
                let explicit_dir = v
                    .get("dir")
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from);
                on_cmd(CtlIpcCommand::Record(RecordLaunchRequest {
                    slug,
                    explicit_dir,
                }));
            }
            Some("bias_output") => {
                let sink = v
                    .get("sink")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                on_cmd(CtlIpcCommand::BiasOutput { sink });
            }
            _ => {}
        }
    }
}

#[cfg(unix)]
pub(in crate::ui) fn start_ctl_ipc_listener(on_cmd: impl Fn(CtlIpcCommand) + Send + 'static) {
    let sock_path = ctl_sock_path();
    let _ = fs::remove_file(&sock_path);
    let Ok(listener) = UnixListener::bind(&sock_path) else {
        return;
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                dispatch_ctl_ipc_line(&line, &on_cmd);
            }
        }
    });
}

#[cfg(windows)]
pub(in crate::ui) fn start_ctl_ipc_listener(on_cmd: impl Fn(CtlIpcCommand) + Send + 'static) {
    use std::time::Duration;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{PIPE_ACCESS_INBOUND, ReadFile};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::core::w;

    std::thread::spawn(move || {
        loop {
            let pipe = unsafe {
                CreateNamedPipeW(
                    w!(r"\\.\pipe\maple-ctl"),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    1,
                    0,
                    4096,
                    0,
                    None,
                )
            };
            if pipe == INVALID_HANDLE_VALUE || pipe.is_invalid() {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok();
            if connected {
                let mut data = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    let mut read: u32 = 0;
                    if unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), None) }.is_err()
                        || read == 0
                    {
                        break;
                    }
                    data.extend_from_slice(&buf[..read as usize]);
                    if data.len() > 64 * 1024 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&data);
                for line in text.lines() {
                    dispatch_ctl_ipc_line(line, &on_cmd);
                }
                unsafe {
                    let _ = DisconnectNamedPipe(pipe);
                }
            }
            unsafe {
                let _ = CloseHandle(pipe);
            }
        }
    });
}
