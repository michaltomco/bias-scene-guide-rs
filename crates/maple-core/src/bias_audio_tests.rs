use super::*;
use crate::audio_io::{BiasPortStatus, FakeAudioIo};

const MIC1: &str =
    "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic1__source:capture_MONO";
const MIC2: &str =
    "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic2__source:capture_MONO";
const SPK_FL: &str =
    "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FL";
const SPK_FR: &str =
    "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink:playback_FR";
const SPK_SINK: &str =
    "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink";
const HDMI_FL: &str = "alsa_output.pci-0000_06_00.1.hdmi-stereo:playback_FL";
const HDMI_FR: &str = "alsa_output.pci-0000_06_00.1.hdmi-stereo:playback_FR";
const HDMI_SINK: &str = "alsa_output.pci-0000_06_00.1.hdmi-stereo";
const RECALL_FL: &str = "maple_cap_12345_1:input_FL";
const RECALL_FR: &str = "maple_cap_12345_1:input_FR";
const BIAS_IN: &str = "BIAS FX 2_x64:in_1";
const BIAS_OUT1: &str = "BIAS FX 2_x64:out_1";
const BIAS_OUT2: &str = "BIAS FX 2_x64:out_2";

fn fake_with_default_ports() -> FakeAudioIo {
    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    fake.set_output_ports(vec![
        MIC2.to_string(),
        MIC1.to_string(),
        BIAS_OUT1.to_string(),
        BIAS_OUT2.to_string(),
    ]);
    fake.set_input_ports(vec![
        BIAS_IN.to_string(),
        SPK_FL.to_string(),
        SPK_FR.to_string(),
        HDMI_FL.to_string(),
        HDMI_FR.to_string(),
        RECALL_FL.to_string(),
        RECALL_FR.to_string(),
    ]);
    fake
}

fn focusrite_links() -> HashSet<(String, String)> {
    [
        (MIC1.to_string(), BIAS_IN.to_string()),
        (BIAS_OUT1.to_string(), SPK_FL.to_string()),
        (BIAS_OUT2.to_string(), SPK_FR.to_string()),
    ]
    .into_iter()
    .collect()
}

#[test]
fn parses_sinks_json_filters_unavailable_and_sorts_focusrite_first() {
    let sample = r#"[
          {
            "index": 10,
            "name": "alsa_output.pci-0000_06_00.1.hdmi-stereo",
            "description": "GA102 High Definition Audio Controller Digital Stereo (HDMI) [AW3423DWF]",
            "ports": [{"name": "hdmi-output-0", "availability": "available"}]
          },
          {
            "index": 11,
            "name": "alsa_output.unplugged",
            "description": "Unplugged Headphones",
            "ports": [{"name": "analog-output-headphones", "availability": "not available"}]
          },
          {
            "index": 12,
            "name": "alsa_output.pci-0000_08_00.4.iec958-stereo",
            "description": "Starship/Matisse HD Audio Controller Digital Stereo (IEC958)",
            "ports": [{"name": "iec958-stereo-output", "availability": "availability unknown"}]
          },
          {
            "index": 13,
            "name": "alsa_output.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Line__sink",
            "description": "Scarlett 2i2 3rd Gen Headphones / Line 1-2",
            "ports": [{"name": "[Out] Line", "availability": "availability unknown"}]
          }
        ]"#;

    let sinks = parse_pactl_sinks_json(sample, HDMI_SINK);
    assert_eq!(sinks.len(), 3);
    assert!(sinks[0].is_focusrite);
    assert_eq!(short_sink_label(&sinks[0]), "Focusrite Scarlett");
    assert!(sinks[1].is_default);
    assert_eq!(short_sink_label(&sinks[1]), "HDMI (AW3423DWF)");
    assert_eq!(short_sink_label(&sinks[2]), "Digital (IEC958)");
}

#[test]
fn inspect_ignores_recall_capture_taps_and_heals_missing_playback() {
    let out_ports = [MIC1, BIAS_OUT1, BIAS_OUT2];
    let in_ports = [BIAS_IN, SPK_FL, SPK_FR, RECALL_FL, RECALL_FR];
    let recall_only: HashSet<_> = [
        (MIC1.to_string(), BIAS_IN.to_string()),
        (BIAS_OUT1.to_string(), RECALL_FL.to_string()),
        (BIAS_OUT2.to_string(), RECALL_FR.to_string()),
    ]
    .into_iter()
    .collect();

    let status = inspect_bias_route(&out_ports, &in_ports, &recall_only);
    assert!(status.bias_running);
    assert!(status.input_linked);
    assert!(!status.output_linked);
    assert_eq!(status.output_sink, None);
    assert!(!status.routed_to_focusrite);
    assert!(!bias_links_present(&recall_only));

    let missing = plan_missing_bias_links(&out_ports, &in_ports, &recall_only, "");
    assert_eq!(
        missing,
        vec![
            (BIAS_OUT1.to_string(), SPK_FL.to_string()),
            (BIAS_OUT2.to_string(), SPK_FR.to_string()),
        ]
    );
}

#[test]
fn switch_output_replaces_playback_only_and_preserves_recall_taps() {
    let out_ports = [MIC1, BIAS_OUT1, BIAS_OUT2];
    let in_ports = [
        BIAS_IN, SPK_FL, SPK_FR, HDMI_FL, HDMI_FR, RECALL_FL, RECALL_FR,
    ];
    let initial: HashSet<_> = [
        (MIC1.to_string(), BIAS_IN.to_string()),
        (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
        (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
        (BIAS_OUT1.to_string(), RECALL_FL.to_string()),
        (BIAS_OUT2.to_string(), RECALL_FR.to_string()),
    ]
    .into_iter()
    .collect();

    let plan =
        plan_switch_bias_output(&out_ports, &in_ports, &initial, "", Some(HDMI_SINK), "").unwrap();
    assert_eq!(plan.resolved_output_sink.as_deref(), Some(SPK_SINK));
    assert_eq!(
        plan.disconnect,
        vec![
            (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
            (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
        ]
    );
    assert_eq!(
        plan.connect,
        vec![
            (BIAS_OUT1.to_string(), SPK_FL.to_string()),
            (BIAS_OUT2.to_string(), SPK_FR.to_string()),
        ]
    );
}

#[test]
fn heals_missing_links_after_two_consecutive_misses() {
    let fake = fake_with_default_ports();
    let mut healer = BiasRouteHealer::new();

    // First miss: debounced, no links connected yet.
    assert!(
        healer
            .poll_once(&fake, "", "", Some(HDMI_SINK))
            .connected
            .is_empty()
    );
    assert!(fake.links().is_empty());

    // Second consecutive miss: reconnects Scarlett -> BIAS and BIAS -> Scarlett.
    let outcome = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
    assert_eq!(outcome.connected.len(), 3);
    assert!(!outcome.should_unmute_bias);
    assert_eq!(fake.links(), focusrite_links());
}

#[test]
fn post_reamp_transition_heals_immediately_and_requests_unmute() {
    let fake = fake_with_default_ports();
    fake.set_output_ports(vec![
        MIC1.to_string(),
        BIAS_OUT1.to_string(),
        BIAS_OUT2.to_string(),
        "reamp_play_99:output_MONO".to_string(),
    ]);
    let mut healer = BiasRouteHealer::new();

    let during = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
    assert!(during.status.reamp_active);
    assert!(during.connected.is_empty());
    assert!(fake.links().is_empty());

    // Reamp ends: ports vanish and links are still absent -> immediate heal + unmute flag.
    fake.set_output_ports(vec![
        MIC1.to_string(),
        BIAS_OUT1.to_string(),
        BIAS_OUT2.to_string(),
    ]);
    let after = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
    assert!(!after.status.reamp_active);
    assert_eq!(after.connected.len(), 3);
    assert!(after.should_unmute_bias);
    assert!(after.status.routed_to_focusrite);
    assert_eq!(fake.links(), focusrite_links());
}

#[test]
fn focusrite_hotplug_auto_switches_only_when_preferred_sink_is_auto() {
    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    fake.set_output_ports(vec![
        MIC1.to_string(),
        BIAS_OUT1.to_string(),
        BIAS_OUT2.to_string(),
    ]);
    fake.set_input_ports(vec![
        BIAS_IN.to_string(),
        HDMI_FL.to_string(),
        HDMI_FR.to_string(),
    ]);
    fake.set_links(
        [
            (MIC1.to_string(), BIAS_IN.to_string()),
            (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
            (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
            (BIAS_OUT1.to_string(), RECALL_FL.to_string()),
        ]
        .into_iter()
        .collect(),
    );
    let mut healer = BiasRouteHealer::new();
    let initial = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
    assert!(!initial.status.focusrite_available);

    // Plug Focusrite in while preferred_sink is "" (Auto) -> switches to Focusrite & keeps Recall tap.
    fake.set_input_ports(vec![
        BIAS_IN.to_string(),
        SPK_FL.to_string(),
        SPK_FR.to_string(),
        HDMI_FL.to_string(),
        HDMI_FR.to_string(),
    ]);
    let hot = healer.poll_once(&fake, "", "", Some(HDMI_SINK));
    assert!(hot.status.routed_to_focusrite);
    assert!(
        fake.links()
            .contains(&(BIAS_OUT1.to_string(), RECALL_FL.to_string()))
    );
    assert!(
        fake.links()
            .contains(&(BIAS_OUT1.to_string(), SPK_FL.to_string()))
    );
    assert!(
        !fake
            .links()
            .contains(&(BIAS_OUT1.to_string(), HDMI_FL.to_string()))
    );

    // Explicit non-Focusrite preference is respected on hotplug.
    let fake2 = FakeAudioIo::new(BiasPortStatus::Unavailable);
    fake2.set_output_ports(vec![
        MIC1.to_string(),
        BIAS_OUT1.to_string(),
        BIAS_OUT2.to_string(),
    ]);
    fake2.set_input_ports(vec![
        BIAS_IN.to_string(),
        HDMI_FL.to_string(),
        HDMI_FR.to_string(),
    ]);
    fake2.set_links(
        [
            (MIC1.to_string(), BIAS_IN.to_string()),
            (BIAS_OUT1.to_string(), HDMI_FL.to_string()),
            (BIAS_OUT2.to_string(), HDMI_FR.to_string()),
        ]
        .into_iter()
        .collect(),
    );
    let mut healer2 = BiasRouteHealer::new();
    let _ = healer2.poll_once(&fake2, "", HDMI_SINK, Some(HDMI_SINK));
    fake2.set_input_ports(vec![
        BIAS_IN.to_string(),
        SPK_FL.to_string(),
        SPK_FR.to_string(),
        HDMI_FL.to_string(),
        HDMI_FR.to_string(),
    ]);
    let stayed = healer2.poll_once(&fake2, "", HDMI_SINK, Some(HDMI_SINK));
    assert!(!stayed.status.routed_to_focusrite);
    assert_eq!(stayed.status.output_sink.as_deref(), Some(HDMI_SINK));
}

#[test]
fn suppresses_healing_while_reamp_port_is_active() {
    let fake = fake_with_default_ports();
    fake.set_output_ports(vec![
        MIC1.to_string(),
        BIAS_OUT1.to_string(),
        BIAS_OUT2.to_string(),
        "reamp_play_12345:output_MONO".to_string(),
    ]);
    let mut healer = BiasRouteHealer::new();

    assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
    assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
    assert!(fake.links().is_empty());
}

#[test]
fn bias_not_running_leaves_graph_untouched() {
    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    fake.set_output_ports(vec![MIC1.to_string(), MIC2.to_string()]);
    fake.set_input_ports(vec![SPK_FL.to_string(), SPK_FR.to_string()]);
    let mut healer = BiasRouteHealer::new();

    assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
    assert!(healer.poll_once(&fake, "", "", None).connected.is_empty());
    assert!(fake.links().is_empty());
}

#[test]
fn bias_route_worker_reports_unsupported_switch_when_link_routing_disabled() {
    struct NonGraphFake {
        inner: FakeAudioIo,
    }

    impl PipeWireGraph for NonGraphFake {
        fn supports_link_routing(&self) -> bool {
            false
        }

        fn list_output_ports(&self) -> Result<Vec<String>, String> {
            Err("unsupported".to_string())
        }

        fn list_input_ports(&self) -> Result<Vec<String>, String> {
            Err("unsupported".to_string())
        }

        fn list_links(&self) -> Result<HashSet<(String, String)>, String> {
            Err("unsupported".to_string())
        }

        fn connect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
            Err("unsupported".to_string())
        }

        fn disconnect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
            Err("unsupported".to_string())
        }
    }

    impl AudioSinkControl for NonGraphFake {
        fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String> {
            self.inner.list_sinks()
        }

        fn query_default_sink(&self) -> Option<String> {
            self.inner.query_default_sink()
        }

        fn set_default_sink(&self, sink_name: &str) -> Result<(), String> {
            self.inner.set_default_sink(sink_name)
        }
    }

    impl InstrumentAudio for NonGraphFake {
        fn query_bias_audio(&self) -> InstrumentAudioState {
            self.inner.query_bias_audio()
        }

        fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String> {
            self.inner.set_stream_volume(id, pct)
        }

        fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String> {
            self.inner.set_stream_mute(id, muted)
        }

        fn is_bias_process_running(&self) -> bool {
            self.inner.is_bias_process_running()
        }
    }

    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    fake.set_bias_process_running(Some(true));
    fake.set_sinks(vec![AudioSinkInfo {
        index: 1,
        name: "Focusrite Scarlett 2i2 USB".to_string(),
        description: "Focusrite Scarlett 2i2 USB".to_string(),
        is_focusrite: true,
        is_default: true,
    }]);
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = BiasAudioCoordinator::with_adapter(
        Arc::new(NonGraphFake { inner: fake }),
        Arc::new(Mutex::new(String::new())),
        Arc::new(Mutex::new(String::new())),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
        move |snap| {
            let _ = tx.send(snap.route);
        },
        || {},
    );

    worker.request_switch_output("Speakers".to_string(), true, true);
    let snap = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(snap.status.bias_running);
    assert!(snap.status.focusrite_available);
    assert!(snap.status.routed_to_focusrite);
    assert!(
        snap.last_error
            .as_deref()
            .is_some_and(|e| e.contains("Windows Sound settings"))
    );
}

#[test]
fn healer_reports_focusrite_hotplug_even_when_bias_not_running() {
    let graph = FakeAudioIo::new(BiasPortStatus::Unavailable);
    let mut healer = BiasRouteHealer::new();

    // First poll: no Focusrite, no BIAS FX 2.
    let o1 = healer.poll_once(&graph, "", "", None);
    assert!(!o1.focusrite_hotplugged);

    // Plug Focusrite in while BIAS FX 2 is stopped.
    graph.set_input_ports(vec![SPK_FL.to_string(), SPK_FR.to_string()]);
    let o2 = healer.poll_once(&graph, "", "", None);
    assert!(!o2.status.bias_running);
    assert!(o2.status.focusrite_available);
    assert!(o2.focusrite_hotplugged);

    // Subsequent poll stays false (edge-triggered).
    let o3 = healer.poll_once(&graph, "", "", None);
    assert!(!o3.focusrite_hotplugged);
}

struct GatedInstrumentAudio {
    inner: FakeAudioIo,
    gate_next_query: AtomicBool,
    entered_tx: std::sync::mpsc::Sender<()>,
    release_rx: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl InstrumentAudio for GatedInstrumentAudio {
    fn query_bias_audio(&self) -> InstrumentAudioState {
        if self.gate_next_query.swap(false, Ordering::AcqRel) {
            let _ = self.entered_tx.send(());
            let _ = self.release_rx.lock().unwrap().recv();
        }
        self.inner.query_bias_audio()
    }

    fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String> {
        self.inner.set_stream_volume(id, pct)
    }

    fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String> {
        self.inner.set_stream_mute(id, muted)
    }
}

fn wait_until(mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        if cond() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for condition");
}

#[test]
fn worker_discovers_stream_id_and_applies_mute_and_volume() {
    let fake = FakeAudioIo::ready_bias();
    fake.set_bias_audio_state(InstrumentAudioState::Available {
        id: 77,
        volume: crate::audio_io::InstrumentVolume {
            percent: 100.0,
            muted: false,
        },
    });
    let worker = InstrumentAudioWorker::with_adapter(Arc::new(fake.clone()), |_| {});

    worker.request_set_mute(true);
    worker.request_set_volume(120.0);

    wait_until(|| {
        fake.mute_calls() == vec![(77, true)] && fake.volume_calls() == vec![(77, 120.0)]
    });
    assert_eq!(fake.query_bias_audio_calls(), 1);
}

#[test]
fn worker_coalesces_rapid_volume_and_mute_requests_to_latest_value() {
    let fake = FakeAudioIo::ready_bias();
    fake.set_bias_audio_state(InstrumentAudioState::Available {
        id: 42,
        volume: crate::audio_io::InstrumentVolume {
            percent: 80.0,
            muted: false,
        },
    });
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let gated = Arc::new(GatedInstrumentAudio {
        inner: fake.clone(),
        gate_next_query: AtomicBool::new(true),
        entered_tx,
        release_rx: Mutex::new(release_rx),
    });
    let (state_tx, state_rx) = std::sync::mpsc::channel();
    let worker = InstrumentAudioWorker::with_adapter(gated, move |st| {
        let _ = state_tx.send(st);
    });

    // Hold worker inside an initial refresh so subsequent requests coalesce in PendingInstrumentOps.
    worker.request_refresh();
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker entered gated refresh");

    worker.request_set_volume(25.0);
    worker.request_set_volume(60.0);
    worker.request_set_volume(175.0); // clamped to MAX_INSTRUMENT_PCT (150.0)
    worker.request_set_mute(true);
    worker.request_set_mute(false);

    release_tx.send(()).unwrap();
    let _ = state_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("initial refresh state");

    wait_until(|| fake.volume_calls().len() == 1 && fake.mute_calls().len() == 1);
    assert_eq!(fake.volume_calls(), vec![(42, 150.0)]);
    assert_eq!(fake.mute_calls(), vec![(42, false)]);
}

#[test]
fn worker_refreshes_on_error_and_retries_against_new_stream_id() {
    let fake = FakeAudioIo::ready_bias();
    fake.set_bias_audio_state(InstrumentAudioState::Available {
        id: 10,
        volume: crate::audio_io::InstrumentVolume {
            percent: 90.0,
            muted: false,
        },
    });
    let (state_tx, state_rx) = std::sync::mpsc::channel();
    let worker = InstrumentAudioWorker::with_adapter(Arc::new(fake.clone()), move |st| {
        let _ = state_tx.send(st);
    });

    worker.request_refresh();
    assert_eq!(
        state_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        InstrumentAudioState::Available {
            id: 10,
            volume: crate::audio_io::InstrumentVolume {
                percent: 90.0,
                muted: false
            }
        }
    );

    // Simulate BIAS FX 2 restarting with stream id 99 while worker still caches 10.
    fake.set_bias_audio_state(InstrumentAudioState::Available {
        id: 99,
        volume: crate::audio_io::InstrumentVolume {
            percent: 100.0,
            muted: false,
        },
    });
    fake.fail_next_set_volume("stream 10 stale");
    worker.request_set_volume(75.0);

    assert_eq!(
        state_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        InstrumentAudioState::Available {
            id: 99,
            volume: crate::audio_io::InstrumentVolume {
                percent: 100.0,
                muted: false
            }
        }
    );

    // Next volume change uses refreshed id 99 and succeeds.
    worker.request_set_volume(75.0);
    wait_until(|| fake.volume_calls() == vec![(10, 75.0), (99, 75.0)]);
}

#[test]
fn worker_reports_unavailable_when_bias_missing_on_mute() {
    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    let (state_tx, state_rx) = std::sync::mpsc::channel();
    let worker = InstrumentAudioWorker::with_adapter(Arc::new(fake.clone()), move |st| {
        let _ = state_tx.send(st);
    });

    worker.request_set_mute(true);
    assert_eq!(
        state_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        InstrumentAudioState::Unavailable
    );
    assert!(fake.mute_calls().is_empty());
}

#[test]
fn bias_audio_coordinator_emits_unified_snapshot_and_joins_on_drop() {
    struct ExitFlag(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for ExitFlag {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sentinel = ExitFlag(exited.clone());
    let fake = Arc::new(FakeAudioIo::ready_bias());
    let (tx, rx) = std::sync::mpsc::channel();
    let coord = BiasAudioCoordinator::with_adapter(
        fake.clone(),
        Arc::new(Mutex::new(String::new())),
        Arc::new(Mutex::new(String::new())),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
        move |snap| {
            let _keep = &sentinel;
            let _ = tx.send(snap);
        },
        || {},
    );
    coord.request_refresh();
    let snap = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("unified snapshot");
    assert!(!snap.route.status.reamp_active);
    assert!(!exited.load(std::sync::atomic::Ordering::Acquire));
    drop(coord);
    assert!(
        exited.load(std::sync::atomic::Ordering::Acquire),
        "BiasAudioCoordinator::drop must join worker thread and drop closure"
    );

    // Also verify InstrumentAudioWorker joins cleanly on Drop.
    let inst_exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let inst_sentinel = ExitFlag(inst_exited.clone());
    let inst_worker = InstrumentAudioWorker::with_adapter(fake, move |_st| {
        let _keep = &inst_sentinel;
    });
    assert!(!inst_exited.load(std::sync::atomic::Ordering::Acquire));
    drop(inst_worker);
    assert!(
        inst_exited.load(std::sync::atomic::Ordering::Acquire),
        "InstrumentAudioWorker::drop must join worker thread and drop closure"
    );
}

#[test]
fn derive_bias_audio_display_covers_alert_status_and_fix_button() {
    let offline =
        derive_bias_audio_display(false, &BiasRouteStatus::default(), false, false, false, &[]);
    assert!(!offline.alert);
    assert_eq!(offline.status_text, "Offline");
    assert!(!offline.show_fix_btn);

    let muted_fr = derive_bias_audio_display(
        true,
        &BiasRouteStatus {
            bias_running: true,
            input_linked: true,
            output_linked: true,
            routed_to_focusrite: true,
            focusrite_available: true,
            ..BiasRouteStatus::default()
        },
        true,
        true,
        false,
        &[],
    );
    assert!(muted_fr.alert);
    assert_eq!(muted_fr.status_text, "Muted");
    assert!(muted_fr.show_fix_btn);
    assert_eq!(muted_fr.fix_label, "Unmute BIAS FX 2");

    // Tuner mute suppresses the alert flag.
    let muted_by_tuner = derive_bias_audio_display(
        true,
        &BiasRouteStatus {
            bias_running: true,
            input_linked: true,
            output_linked: true,
            routed_to_focusrite: true,
            focusrite_available: true,
            ..BiasRouteStatus::default()
        },
        true,
        true,
        true,
        &[],
    );
    assert!(!muted_by_tuner.alert);

    let not_routed = derive_bias_audio_display(
        true,
        &BiasRouteStatus {
            bias_running: true,
            input_linked: false,
            output_linked: false,
            routed_to_focusrite: false,
            focusrite_available: true,
            ..BiasRouteStatus::default()
        },
        false,
        false,
        false,
        &[],
    );
    assert!(not_routed.alert);
    assert_eq!(not_routed.status_text, "Not routed");
    assert!(not_routed.show_fix_btn);
    assert_eq!(not_routed.fix_label, "Route to Focusrite");

    let reamp = derive_bias_audio_display(
        true,
        &BiasRouteStatus {
            bias_running: true,
            reamp_active: true,
            ..BiasRouteStatus::default()
        },
        true,
        true,
        false,
        &[],
    );
    assert!(!reamp.alert);
    assert_eq!(reamp.status_text, "Re-amping…");
    assert!(!reamp.show_fix_btn);
}
