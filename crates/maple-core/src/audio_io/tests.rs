use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::*;

#[test]
fn discover_bias_ports_detects_ready_partial_missing_and_reamp_exclusion() {
    let ready = discover_bias_ports(&[
        "Scarlett:capture_MONO",
        "BIAS FX 2_x64:out_1",
        "BIAS FX 2_x64:out_2",
    ]);
    assert_eq!(
        ready,
        BiasPortStatus::Ready {
            out_1: "BIAS FX 2_x64:out_1".to_string(),
            out_2: "BIAS FX 2_x64:out_2".to_string(),
        }
    );

    let partial = discover_bias_ports(&["BIAS FX 2_x64:out_1"]);
    assert_eq!(partial, BiasPortStatus::Unavailable);

    let missing = discover_bias_ports(&["Scarlett:capture_MONO"]);
    assert_eq!(missing, BiasPortStatus::Unavailable);

    let reamp_play = discover_bias_ports(&[
        "reamp_play_123:output_FL",
        "BIAS FX 2_x64:out_1",
        "BIAS FX 2_x64:out_2",
    ]);
    assert_eq!(reamp_play, BiasPortStatus::SuppressedReamp);

    let reamp_rec = discover_bias_ports(&[
        "reamp_rec_456:input_FL",
        "BIAS FX 2_x64:out_1",
        "BIAS FX 2_x64:out_2",
    ]);
    assert_eq!(reamp_rec, BiasPortStatus::SuppressedReamp);
}

#[test]
fn wet_hub_lazy_refcounted_lifecycle_and_zero_jitter_fanout() {
    let fake = Arc::new(FakeAudioIo::ready_bias());
    let hub = WetAudioHub::new(fake.clone(), CHUNK_FRAMES);

    // No stream opened before first subscriber.
    assert_eq!(fake.open_capture_count(), 0);
    assert_eq!(hub.subscriber_count(), 0);

    let sub1 = hub.subscribe().expect("first subscribe");
    assert_eq!(fake.open_capture_count(), 1);
    assert_eq!(hub.subscriber_count(), 1);
    assert_eq!(fake.opened_sources(), vec![CaptureSource::WetBiasStereo]);

    // Second subscriber attaches immediately with zero extra open_capture calls.
    let sub2 = hub.subscribe().expect("second subscribe");
    assert_eq!(fake.open_capture_count(), 1);
    assert_eq!(hub.subscriber_count(), 2);

    let chunk = vec![0.25f32, -0.25, 0.5, -0.5];
    fake.push_frames(chunk.clone());

    let ev1 = sub1
        .recv_timeout(Duration::from_secs(1))
        .expect("sub1 receives chunk");
    let ev2 = sub2
        .recv_timeout(Duration::from_secs(1))
        .expect("sub2 receives chunk");
    assert_eq!(ev1, WetEvent::Frames(Arc::from(chunk.clone())));
    assert_eq!(ev2, WetEvent::Frames(Arc::from(chunk)));
    assert_eq!(hub.frame_seq(), 2);

    // Dropping one subscriber keeps stream alive.
    drop(sub1);
    assert_eq!(hub.subscriber_count(), 1);
    let chunk2 = vec![0.1f32, 0.2];
    fake.push_frames(chunk2.clone());
    let ev2b = sub2
        .recv_timeout(Duration::from_secs(1))
        .expect("sub2 still receives after sub1 drops");
    assert_eq!(ev2b, WetEvent::Frames(Arc::from(chunk2)));
    assert_eq!(hub.frame_seq(), 3);

    // Dropping the last subscriber stops the stream cleanly.
    drop(sub2);
    assert_eq!(hub.subscriber_count(), 0);
    thread::sleep(Duration::from_millis(50));
    assert!(fake.stop_count() >= 1);
}

#[test]
fn wet_hub_reports_port_loss_without_dry_di_fallback_and_reconnects() {
    let fake = Arc::new(FakeAudioIo::ready_bias());
    let hub =
        WetAudioHub::with_poll_interval(fake.clone(), CHUNK_FRAMES, Duration::from_millis(20));

    let sub = hub.subscribe().expect("subscribe");
    fake.simulate_port_loss("BIAS FX 2 exited");

    let ev_loss = sub
        .recv_timeout(Duration::from_secs(1))
        .expect("port loss event");
    assert_eq!(ev_loss, WetEvent::PortLost("BIAS FX 2 exited".to_string()));
    let ev_unavail = sub
        .recv_timeout(Duration::from_secs(1))
        .expect("status unavailable event");
    assert_eq!(
        ev_unavail,
        WetEvent::StatusChanged(BiasPortStatus::Unavailable)
    );
    assert_eq!(hub.bias_port_status(), BiasPortStatus::Unavailable);

    // Must never have opened a DryDiMono fallback stream.
    assert!(
        fake.opened_sources()
            .iter()
            .all(|s| matches!(s, CaptureSource::WetBiasStereo))
    );

    // Simulate BIAS FX 2 coming back online.
    fake.simulate_reconnect("BIAS FX 2_x64:out_1", "BIAS FX 2_x64:out_2");
    let ev_ready = sub
        .recv_timeout(Duration::from_secs(1))
        .expect("reconnect ready event");
    assert_eq!(
        ev_ready,
        WetEvent::StatusChanged(BiasPortStatus::Ready {
            out_1: "BIAS FX 2_x64:out_1".to_string(),
            out_2: "BIAS FX 2_x64:out_2".to_string(),
        })
    );
    assert_eq!(fake.open_capture_count(), 2);

    // Frames resume on the reopened wet stream.
    let resumed = vec![0.4f32, -0.4];
    fake.push_frames(resumed.clone());
    let ev_frames = sub
        .recv_timeout(Duration::from_secs(1))
        .expect("resumed frames");
    assert_eq!(ev_frames, WetEvent::Frames(Arc::from(resumed)));
}

#[test]
fn wet_hub_rejects_subscribe_when_bias_unavailable() {
    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let hub = WetAudioHub::new(fake.clone(), CHUNK_FRAMES);
    assert!(hub.subscribe().is_err());
    assert_eq!(fake.open_capture_count(), 0);
    assert_eq!(hub.subscriber_count(), 0);
}

#[test]
fn fake_audio_io_captures_playback_frames() {
    let fake = FakeAudioIo::ready_bias();
    let mut pb = fake
        .open_playback(CHUNK_FRAMES, PlaybackProfile::Standard)
        .expect("open playback");
    pb.write_frames(&[0.1, -0.1, 0.2, -0.2])
        .expect("write frames");
    pb.stop();
    assert_eq!(fake.open_playback_count(), 1);
    assert_eq!(
        fake.opened_playback_profiles(),
        vec![PlaybackProfile::Standard]
    );
    assert_eq!(fake.playback_frames(), vec![0.1, -0.1, 0.2, -0.2]);
    assert!(pb.write_frames(&[0.3, 0.3]).is_err());
}

#[test]
fn playback_profile_latency_and_pipe_sizing() {
    assert_eq!(PlaybackProfile::Standard.latency_arg(), "--latency=16ms");
    assert_eq!(PlaybackProfile::Standard.pipe_size_bytes(), None);
    assert_eq!(PlaybackProfile::LowLatency.latency_arg(), "--latency=10ms");
    assert_eq!(PlaybackProfile::LowLatency.pipe_size_bytes(), Some(4096));

    let fake = FakeAudioIo::ready_bias();
    let _s1 = fake
        .open_playback(CHUNK_FRAMES, PlaybackProfile::Standard)
        .expect("open standard");
    let _s2 = fake
        .open_playback(240, PlaybackProfile::LowLatency)
        .expect("open low latency");
    assert_eq!(
        fake.opened_playback_profiles(),
        vec![PlaybackProfile::Standard, PlaybackProfile::LowLatency]
    );
}

const TEST_MIC1: &str =
    "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic1__source:capture_MONO";
const TEST_MIC2: &str =
    "alsa_input.usb-Focusrite_Scarlett_2i2_USB_Y85270C03320FE-00.HiFi__Mic2__source:capture_MONO";
const TEST_BIAS_IN: &str = "BIAS FX 2_x64:in_1";
const TEST_BIAS_OUT1: &str = "BIAS FX 2_x64:out_1";
const TEST_BIAS_OUT2: &str = "BIAS FX 2_x64:out_2";

#[test]
fn graph_honors_valid_di_override_and_falls_back_to_scarlett() {
    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    let custom = "custom_interface:capture_MONO";
    fake.set_output_ports(vec![
        TEST_MIC2.to_string(),
        TEST_MIC1.to_string(),
        custom.to_string(),
    ]);

    // Valid override is honored.
    assert_eq!(
        fake.find_di_input_port(custom).expect("valid override"),
        custom
    );

    // Missing override falls back to Scarlett Mic1 capture_MONO.
    assert_eq!(
        fake.find_di_input_port("missing_port:capture_MONO")
            .expect("missing override fallback"),
        TEST_MIC1
    );

    // Empty override picks Scarlett Mic1 capture_MONO.
    assert_eq!(
        fake.find_di_input_port("").expect("empty override"),
        TEST_MIC1
    );

    // When Mic1 is absent, falls back to any Scarlett capture_MONO.
    fake.set_output_ports(vec![TEST_MIC2.to_string()]);
    assert_eq!(
        fake.find_di_input_port("").expect("scarlett fallback"),
        TEST_MIC2
    );

    // When no Scarlett or matching override exists, returns an error.
    fake.set_output_ports(vec!["other:out_1".to_string()]);
    assert!(fake.find_di_input_port("missing:cap").is_err());
}

#[test]
fn graph_detects_bias_wet_stereo_ports_and_reamp_ports() {
    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    fake.set_output_ports(vec![
        TEST_MIC1.to_string(),
        TEST_BIAS_OUT1.to_string(),
        TEST_BIAS_OUT2.to_string(),
    ]);
    fake.set_input_ports(vec![TEST_BIAS_IN.to_string()]);

    assert!(!fake.has_reamp_ports());
    assert_eq!(
        fake.detect_bias_wet_ports(),
        BiasPortStatus::Ready {
            out_1: TEST_BIAS_OUT1.to_string(),
            out_2: TEST_BIAS_OUT2.to_string(),
        }
    );

    // Reamp output port suppresses BIAS wet port detection.
    fake.set_output_ports(vec![
        TEST_BIAS_OUT1.to_string(),
        TEST_BIAS_OUT2.to_string(),
        "reamp_play_99:output_MONO".to_string(),
    ]);
    assert!(fake.has_reamp_ports());
    assert_eq!(
        fake.detect_bias_wet_ports(),
        BiasPortStatus::SuppressedReamp
    );

    // Reamp input port is also detected and suppresses BIAS wet port detection.
    fake.set_output_ports(vec![TEST_BIAS_OUT1.to_string(), TEST_BIAS_OUT2.to_string()]);
    fake.set_input_ports(vec![
        TEST_BIAS_IN.to_string(),
        "reamp_rec_99:input_FL".to_string(),
    ]);
    assert!(fake.has_reamp_ports());
    assert_eq!(
        fake.detect_bias_wet_ports(),
        BiasPortStatus::SuppressedReamp
    );
}

#[test]
fn graph_input_only_reamp_port_suppresses_bias_ready() {
    let fake = FakeAudioIo::new(BiasPortStatus::Unavailable);
    fake.set_output_ports(vec![TEST_BIAS_OUT1.to_string(), TEST_BIAS_OUT2.to_string()]);
    fake.set_input_ports(vec!["reamp_rec_42:input_FL".to_string()]);

    assert!(fake.has_reamp_ports());
    assert_eq!(
        fake.detect_bias_wet_ports(),
        BiasPortStatus::SuppressedReamp
    );
}

#[test]
fn wet_hub_persistent_subscribe_handles_nobias_frame_seq_and_reamp_cycle() {
    let fake = Arc::new(FakeAudioIo::new(BiasPortStatus::Unavailable));
    let hub =
        WetAudioHub::with_poll_interval(fake.clone(), CHUNK_FRAMES, Duration::from_millis(20));

    // Persistent subscriber attaches cleanly even while BIAS FX 2 is not running.
    let sub = hub.subscribe_persistent();
    assert_eq!(hub.subscriber_count(), 1);
    assert_eq!(fake.open_capture_count(), 0);
    assert_eq!(hub.frame_seq(), 0);
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        WetEvent::StatusChanged(BiasPortStatus::Unavailable)
    );

    // BIAS FX 2 launches -> hub connects automatically.
    fake.simulate_reconnect(TEST_BIAS_OUT1, TEST_BIAS_OUT2);
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        WetEvent::StatusChanged(BiasPortStatus::Ready {
            out_1: TEST_BIAS_OUT1.to_string(),
            out_2: TEST_BIAS_OUT2.to_string(),
        })
    );
    assert_eq!(fake.open_capture_count(), 1);

    // Frames advance monotonic frame_seq by stereo frame count (len / 2).
    let chunk = vec![0.1f32, -0.1, 0.2, -0.2, 0.3, -0.3];
    fake.push_frames(chunk.clone());
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        WetEvent::Frames(Arc::from(chunk))
    );
    assert_eq!(hub.frame_seq(), 3);

    // Mid-stream re-amp pauses cleanly without emitting PortLost.
    fake.simulate_reamp_start();
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        WetEvent::StatusChanged(BiasPortStatus::SuppressedReamp)
    );
    assert_eq!(hub.bias_port_status(), BiasPortStatus::SuppressedReamp);

    // Non-persistent subscribe() is rejected during offline re-amp.
    assert!(hub.subscribe().is_err());

    // Ending re-amp resumes capture and keeps frame_seq monotonic.
    fake.simulate_reamp_end(TEST_BIAS_OUT1, TEST_BIAS_OUT2);
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        WetEvent::StatusChanged(BiasPortStatus::Ready {
            out_1: TEST_BIAS_OUT1.to_string(),
            out_2: TEST_BIAS_OUT2.to_string(),
        })
    );
    assert_eq!(fake.open_capture_count(), 2);

    let chunk2 = vec![0.4f32, -0.4, 0.5, -0.5];
    fake.push_frames(chunk2.clone());
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        WetEvent::Frames(Arc::from(chunk2))
    );
    assert_eq!(hub.frame_seq(), 5);

    // Dropping the last persistent subscriber stops the stream cleanly.
    drop(sub);
    assert_eq!(hub.subscriber_count(), 0);
    thread::sleep(Duration::from_millis(60));
    assert!(fake.stop_count() >= 2);
}

#[test]
fn wet_hub_probes_bias_status_asynchronously_without_blocking() {
    struct GatedProbeAudioIo {
        status: Arc<Mutex<BiasPortStatus>>,
        probe_started: mpsc::Sender<()>,
        release_rx: Arc<Mutex<mpsc::Receiver<()>>>,
    }

    impl AudioCapture for GatedProbeAudioIo {
        fn open_capture(
            &self,
            _source: CaptureSource,
            _chunk_frames: usize,
        ) -> Result<Box<dyn CaptureStream>, String> {
            Err("unused".to_string())
        }

        fn probe_bias_ports(&self) -> BiasPortStatus {
            let _ = self.probe_started.send(());
            let _ = self.release_rx.lock().unwrap().recv();
            self.status.lock().unwrap().clone()
        }
    }

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let status = Arc::new(Mutex::new(BiasPortStatus::Ready {
        out_1: TEST_BIAS_OUT1.to_string(),
        out_2: TEST_BIAS_OUT2.to_string(),
    }));
    let gated = Arc::new(GatedProbeAudioIo {
        status: status.clone(),
        probe_started: started_tx,
        release_rx: Arc::new(Mutex::new(release_rx)),
    });

    // Construction must not block on probe_bias_ports().
    let hub = WetAudioHub::new(gated, CHUNK_FRAMES);
    assert_eq!(hub.bias_port_status(), BiasPortStatus::Unavailable);
    started_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("background probe started on construction");

    // refresh_bias_status() must return cached state immediately without blocking.
    assert_eq!(hub.refresh_bias_status(), BiasPortStatus::Unavailable);

    // Release the initial probe and wait for async status update.
    release_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    let expected_ready = BiasPortStatus::Ready {
        out_1: TEST_BIAS_OUT1.to_string(),
        out_2: TEST_BIAS_OUT2.to_string(),
    };
    while std::time::Instant::now() < deadline {
        if hub.bias_port_status() == expected_ready {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(hub.bias_port_status(), expected_ready);

    // Flip underlying status to Unavailable; refresh returns cached Ready immediately,
    // then updates asynchronously once the probe finishes.
    *status.lock().unwrap() = BiasPortStatus::Unavailable;
    assert_eq!(hub.refresh_bias_status(), expected_ready);
    release_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while std::time::Instant::now() < deadline {
        if hub.bias_port_status() == BiasPortStatus::Unavailable {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(hub.bias_port_status(), BiasPortStatus::Unavailable);
}

#[test]
fn parse_pw_links_handles_both_directions() {
    let sample = format!(
        "{TEST_MIC1}\n  |-> {TEST_BIAS_IN}\nalsa_output.spk:playback_FL\n  |<- {TEST_BIAS_OUT1}\n  |<- Maple:output_FL\n"
    );
    let links = parse_pw_links(&sample);
    assert!(links.contains(&(TEST_MIC1.to_string(), TEST_BIAS_IN.to_string())));
    assert!(links.contains(&(
        TEST_BIAS_OUT1.to_string(),
        "alsa_output.spk:playback_FL".to_string()
    )));
    assert!(links.contains(&(
        "Maple:output_FL".to_string(),
        "alsa_output.spk:playback_FL".to_string()
    )));
    assert_eq!(links.len(), 3);
}

#[test]
fn fake_audio_io_graph_connect_disconnect_and_list() {
    let fake = FakeAudioIo::ready_bias();
    fake.set_output_ports(vec![
        TEST_MIC1.to_string(),
        TEST_BIAS_OUT1.to_string(),
        TEST_BIAS_OUT2.to_string(),
    ]);
    fake.set_input_ports(vec![TEST_BIAS_IN.to_string()]);

    assert_eq!(fake.list_output_ports().unwrap().len(), 3);
    assert_eq!(
        fake.list_input_ports().unwrap(),
        vec![TEST_BIAS_IN.to_string()]
    );
    assert!(fake.list_links().unwrap().is_empty());

    fake.connect_link(TEST_MIC1, TEST_BIAS_IN).unwrap();
    let links = fake.list_links().unwrap();
    assert_eq!(links.len(), 1);
    assert!(links.contains(&(TEST_MIC1.to_string(), TEST_BIAS_IN.to_string())));

    fake.disconnect_link(TEST_MIC1, TEST_BIAS_IN).unwrap();
    assert!(fake.list_links().unwrap().is_empty());
}

#[test]
fn dry_di_hub_shares_single_stream_and_tears_down_on_last_drop() {
    let fake = Arc::new(FakeAudioIo::ready_bias());
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub =
        DryDiHub::with_poll_interval(fake.clone(), CHUNK_FRAMES, port, Duration::from_millis(20));

    assert_eq!(fake.open_capture_count(), 0);
    assert_eq!(hub.subscriber_count(), 0);

    let sub1 = hub.subscribe().expect("first dry subscriber");
    let sub2 = hub.subscribe().expect("second dry subscriber");
    assert_eq!(fake.open_capture_count(), 1);
    assert_eq!(hub.subscriber_count(), 2);
    assert_eq!(
        fake.opened_sources(),
        vec![CaptureSource::DryDiMono {
            override_port: "Scarlett:capture_MONO".to_string(),
        }]
    );

    let chunk = vec![0.1f32, -0.2, 0.3, -0.4];
    fake.push_frames(chunk.clone());
    assert_eq!(
        sub1.recv_timeout(Duration::from_secs(1)).unwrap(),
        DryDiEvent::Frames(Arc::from(chunk.clone()))
    );
    assert_eq!(
        sub2.recv_timeout(Duration::from_secs(1)).unwrap(),
        DryDiEvent::Frames(Arc::from(chunk))
    );

    // Dropping one subscriber keeps the shared stream open.
    drop(sub1);
    assert_eq!(hub.subscriber_count(), 1);
    let chunk2 = vec![0.5f32, -0.5];
    fake.push_frames(chunk2.clone());
    assert_eq!(
        sub2.recv_timeout(Duration::from_secs(1)).unwrap(),
        DryDiEvent::Frames(Arc::from(chunk2))
    );

    // Dropping the last subscriber stops the underlying stream.
    drop(sub2);
    assert_eq!(hub.subscriber_count(), 0);
    thread::sleep(Duration::from_millis(50));
    assert!(fake.stop_count() >= 1);
}

#[test]
fn dry_di_hub_persistent_handles_unavailable_and_reconnects() {
    struct FailThenOkCapture {
        fail: Arc<AtomicBool>,
        inner: Arc<FakeAudioIo>,
    }

    impl AudioCapture for FailThenOkCapture {
        fn open_capture(
            &self,
            source: CaptureSource,
            chunk_frames: usize,
        ) -> Result<Box<dyn CaptureStream>, String> {
            if self.fail.load(Ordering::Acquire) {
                return Err("exclusive ASIO active".to_string());
            }
            self.inner.open_capture(source, chunk_frames)
        }

        fn probe_bias_ports(&self) -> BiasPortStatus {
            self.inner.probe_bias_ports()
        }
    }

    let inner = Arc::new(FakeAudioIo::ready_bias());
    let fail = Arc::new(AtomicBool::new(true));
    let cap = Arc::new(FailThenOkCapture {
        fail: fail.clone(),
        inner: inner.clone(),
    });
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(cap, CHUNK_FRAMES, port, Duration::from_millis(20));

    let sub = hub.subscribe_persistent();
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        DryDiEvent::Unavailable("exclusive ASIO active".to_string())
    );

    // Immediate subscribe() fails while unavailable.
    assert!(hub.subscribe().is_err());

    // Device recovers -> Reconnected + Frames.
    fail.store(false, Ordering::Release);
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        DryDiEvent::Reconnected
    );
    let chunk = vec![0.01f32, -0.01];
    inner.push_frames(chunk.clone());
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(1)).unwrap(),
        DryDiEvent::Frames(Arc::from(chunk))
    );
    assert_eq!(inner.open_capture_count(), 1);
}

#[test]
fn dry_di_hub_set_override_port_reopens_stream_on_new_port() {
    let fake = Arc::new(FakeAudioIo::ready_bias());
    let port = Arc::new(Mutex::new("port-a".to_string()));
    let hub =
        DryDiHub::with_poll_interval(fake.clone(), CHUNK_FRAMES, port, Duration::from_millis(20));

    let _sub = hub.subscribe().expect("subscribe port-a");
    assert_eq!(fake.open_capture_count(), 1);

    hub.set_override_port("port-b".to_string());
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if fake.open_capture_count() >= 2 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fake.opened_sources(),
        vec![
            CaptureSource::DryDiMono {
                override_port: "port-a".to_string(),
            },
            CaptureSource::DryDiMono {
                override_port: "port-b".to_string(),
            },
        ]
    );
}

struct GatedFailOnceCapture {
    inner: Arc<FakeAudioIo>,
    open_calls: std::sync::atomic::AtomicUsize,
    entered_tx: mpsc::Sender<()>,
    release_rx: Mutex<mpsc::Receiver<()>>,
    fail_first_only: bool,
}

impl AudioCapture for GatedFailOnceCapture {
    fn open_capture(
        &self,
        source: CaptureSource,
        chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String> {
        let call = self.open_calls.fetch_add(1, Ordering::AcqRel);
        if call == 0 {
            let _ = self.entered_tx.send(());
            let _ = self.release_rx.lock().unwrap().recv();
            return Err("transient open failure".to_string());
        }
        if !self.fail_first_only {
            return Err("persistent open failure".to_string());
        }
        self.inner.open_capture(source, chunk_frames)
    }

    fn probe_bias_ports(&self) -> BiasPortStatus {
        self.inner.probe_bias_ports()
    }
}

#[test]
fn wet_hub_concurrent_subscribe_open_failure_never_orphans_second_subscriber() {
    let inner = Arc::new(FakeAudioIo::ready_bias());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let cap = Arc::new(GatedFailOnceCapture {
        inner: inner.clone(),
        open_calls: std::sync::atomic::AtomicUsize::new(0),
        entered_tx,
        release_rx: Mutex::new(release_rx),
        fail_first_only: true,
    });
    let hub = WetAudioHub::with_poll_interval(cap, CHUNK_FRAMES, Duration::from_millis(20));

    let hub1 = hub.clone();
    let t1 = thread::spawn(move || hub1.subscribe());
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("first subscribe entered open_capture");

    let hub2 = hub.clone();
    let (t2_done_tx, t2_done_rx) = mpsc::channel();
    let t2 = thread::spawn(move || {
        let res = hub2.subscribe();
        let _ = t2_done_tx.send(());
        res
    });

    // Release the first failing open_capture once the second thread has had a chance to run.
    // With serialized open_capture, t2 cannot complete before t1 releases open_lock.
    let t2_finished_early = t2_done_rx.recv_timeout(Duration::from_millis(40)).is_ok();
    release_tx.send(()).unwrap();

    let r1 = t1.join().expect("t1 joined");
    let r2 = t2.join().expect("t2 joined");

    assert!(r1.is_err(), "first subscribe should fail");
    assert!(
        !t2_finished_early,
        "second subscribe must wait for first open_capture to settle"
    );
    let sub2 = r2.expect("second subscribe should retry and succeed");
    assert_eq!(hub.subscriber_count(), 1);
    assert_eq!(inner.open_capture_count(), 1);

    let chunk = vec![0.25f32, -0.25];
    inner.push_frames(chunk.clone());
    assert_eq!(
        sub2.recv_timeout(Duration::from_secs(1))
            .expect("sub2 must receive frames from live worker"),
        WetEvent::Frames(Arc::from(chunk))
    );
}

const SAMPLE_WPCTL_STATUS: &str = r#"PipeWire 'pipewire-0' [1.6.12, mito@omarchy, cookie:1243357446]
 └─ Clients:
        32. WirePlumber                         [1.6.12, mito@omarchy, pid:1416]
       130. wine64-preloader                    [1.4.2, mito@omarchy, pid:1745463]

Audio
 ├─ Devices:
 │      61. Scarlett 2i2 3rd Gen                [alsa]
 │  
 ├─ Sinks:
 │  *   45. Scarlett 2i2 3rd Gen Headphones / Line 1-2 [vol: 0.95]
 │  
 ├─ Sources:
 │      44. Scarlett 2i2 3rd Gen 0              [vol: 1.00]
 │  
 ├─ Filters:
 │    - filter-chain-1424-8
 │      49. atr4750_lowcut.capture              [Stream/Input/Audio]
 │  
 └─ Streams:
       126. BIAS FX 2_x64                                               
            108. out_1           > Scarlett 2i2 USB:playback_FL	[active]
            131. in_1            < Scarlett 2i2 USB:capture_MONO	[active]
            142. out_2           > Scarlett 2i2 USB:playback_FR	[active]
       167. Maple                                            
             84. output_FR       > Scarlett 2i2 USB:playback_FR	[init]
            179. output_FL       > Scarlett 2i2 USB:playback_FL	[init]

Video
 ├─ Devices:
 └─ Streams:
       999. BIAS FX 2_x64

Settings
 └─ Default Configured Devices:
"#;

#[test]
fn finds_bias_stream_id_in_audio_streams_section() {
    assert_eq!(
        find_stream_id(SAMPLE_WPCTL_STATUS, BIAS_STREAM_NAME),
        Some(126)
    );
}

#[test]
fn stream_id_returns_none_when_absent_or_only_in_video() {
    let video_only = r#"Audio
 ├─ Sinks:
 │  *   45. Scarlett 2i2 3rd Gen [vol: 0.95]
 └─ Streams:
       167. Maple
Video
 └─ Streams:
       999. BIAS FX 2_x64
"#;
    assert_eq!(find_stream_id(video_only, BIAS_STREAM_NAME), None);
    assert_eq!(find_stream_id(SAMPLE_WPCTL_STATUS, "BIAS FX 2"), None);
}

#[test]
fn parses_stream_id_with_default_marker_and_vol_suffix() {
    let status = r#"Audio
 └─ Streams:
    *   42. BIAS FX 2_x64  [vol: 1.25]
"#;
    assert_eq!(find_stream_id(status, BIAS_STREAM_NAME), Some(42));
}

#[test]
fn parses_and_clamps_wpctl_volume_and_mute_state() {
    assert_eq!(
        parse_volume("Volume: 1.00\n"),
        Some(InstrumentVolume {
            percent: 100.0,
            muted: false
        })
    );
    assert_eq!(
        parse_volume("Volume: 1.25"),
        Some(InstrumentVolume {
            percent: 125.0,
            muted: false
        })
    );
    assert_eq!(
        parse_volume("Volume: 1.50"),
        Some(InstrumentVolume {
            percent: 150.0,
            muted: false
        })
    );
    assert_eq!(
        parse_volume("Volume: 2.10"),
        Some(InstrumentVolume {
            percent: 150.0,
            muted: false
        })
    );
    assert_eq!(
        parse_volume("Volume: -0.25"),
        Some(InstrumentVolume {
            percent: 0.0,
            muted: false
        })
    );
    assert_eq!(
        parse_volume("Volume: 0.55 [MUTED]\n"),
        Some(InstrumentVolume {
            percent: 55.0,
            muted: true
        })
    );
    assert_eq!(parse_volume(""), None);
    assert_eq!(parse_volume("Node not found"), None);
    assert_eq!(parse_volume("Volume: NaN"), None);
}

#[test]
fn parses_instrument_state_available_and_unavailable() {
    assert_eq!(
        parse_instrument_state(SAMPLE_WPCTL_STATUS, Some("Volume: 1.25 [MUTED]\n")),
        InstrumentAudioState::Available {
            id: 126,
            volume: InstrumentVolume {
                percent: 125.0,
                muted: true
            },
        }
    );
    assert_eq!(
        parse_instrument_state(SAMPLE_WPCTL_STATUS, None),
        InstrumentAudioState::Unavailable
    );
    assert_eq!(
        parse_instrument_state(SAMPLE_WPCTL_STATUS, Some("bad output")),
        InstrumentAudioState::Unavailable
    );
    assert_eq!(
        parse_instrument_state("Audio\n └─ Streams:\n", Some("Volume: 1.00")),
        InstrumentAudioState::Unavailable
    );
}

#[test]
fn formats_wpctl_volume_clamped_to_150_percent() {
    assert_eq!(format_wpctl_volume(-10.0), "0.00");
    assert_eq!(format_wpctl_volume(0.0), "0.00");
    assert_eq!(format_wpctl_volume(100.0), "1.00");
    assert_eq!(format_wpctl_volume(125.0), "1.25");
    assert_eq!(format_wpctl_volume(150.0), "1.50");
    assert_eq!(format_wpctl_volume(200.0), "1.50");
    assert_eq!(format_wpctl_volume(f64::NAN), "0.00");
}

#[test]
fn dry_di_hub_concurrent_subscribe_open_failure_never_orphans_second_subscriber() {
    let inner = Arc::new(FakeAudioIo::ready_bias());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let cap = Arc::new(GatedFailOnceCapture {
        inner: inner.clone(),
        open_calls: std::sync::atomic::AtomicUsize::new(0),
        entered_tx,
        release_rx: Mutex::new(release_rx),
        fail_first_only: true,
    });
    let port = Arc::new(Mutex::new("Scarlett:capture_MONO".to_string()));
    let hub = DryDiHub::with_poll_interval(cap, CHUNK_FRAMES, port, Duration::from_millis(20));

    let hub1 = hub.clone();
    let t1 = thread::spawn(move || hub1.subscribe());
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("first subscribe entered open_capture");

    let hub2 = hub.clone();
    let (t2_done_tx, t2_done_rx) = mpsc::channel();
    let t2 = thread::spawn(move || {
        let res = hub2.subscribe();
        let _ = t2_done_tx.send(());
        res
    });

    let t2_finished_early = t2_done_rx.recv_timeout(Duration::from_millis(40)).is_ok();
    release_tx.send(()).unwrap();

    let r1 = t1.join().expect("t1 joined");
    let r2 = t2.join().expect("t2 joined");

    assert!(r1.is_err(), "first subscribe should fail");
    assert!(
        !t2_finished_early,
        "second subscribe must wait for first open_capture to settle"
    );
    let sub2 = r2.expect("second subscribe should retry and succeed");
    assert_eq!(hub.subscriber_count(), 1);
    assert_eq!(inner.open_capture_count(), 1);

    let chunk = vec![0.15f32, -0.15];
    inner.push_frames(chunk.clone());
    assert_eq!(
        sub2.recv_timeout(Duration::from_secs(1))
            .expect("sub2 must receive frames from live worker"),
        DryDiEvent::Frames(Arc::from(chunk))
    );
}
