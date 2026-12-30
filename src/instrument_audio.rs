use std::sync::{Arc, Condvar, Mutex};
use std::thread;

#[cfg(test)]
use crate::audio_io::{
    BIAS_STREAM_NAME, InstrumentVolume, find_stream_id, format_wpctl_volume,
    parse_instrument_state, parse_volume,
};
use crate::audio_io::{InstrumentAudio, PlatformAudioIo};
pub use crate::audio_io::{InstrumentAudioState, MAX_INSTRUMENT_PCT, clamp_instrument_pct};

pub fn query_bias_audio() -> InstrumentAudioState {
    PlatformAudioIo::new().query_bias_audio()
}

pub fn set_stream_mute(id: u32, muted: bool) -> Result<(), String> {
    PlatformAudioIo::new().set_stream_mute(id, muted)
}

struct PendingOps {
    refresh: bool,
    set_volume: Option<f64>,
    set_mute: Option<bool>,
    known_id: Option<u32>,
}

#[derive(Clone)]
pub struct InstrumentAudioWorker {
    inner: Arc<(Mutex<PendingOps>, Condvar)>,
}

impl InstrumentAudioWorker {
    pub fn new<F>(on_state: F) -> Self
    where
        F: Fn(InstrumentAudioState) + Send + 'static,
    {
        Self::with_adapter(Arc::new(PlatformAudioIo::new()), on_state)
    }

    pub fn with_adapter<F>(adapter: Arc<dyn InstrumentAudio>, on_state: F) -> Self
    where
        F: Fn(InstrumentAudioState) + Send + 'static,
    {
        let inner = Arc::new((
            Mutex::new(PendingOps {
                refresh: false,
                set_volume: None,
                set_mute: None,
                known_id: None,
            }),
            Condvar::new(),
        ));
        let worker_inner = inner.clone();
        thread::spawn(move || {
            let (lock, cvar) = &*worker_inner;
            loop {
                let (mut refresh, set_vol, set_mute, mut known_id) = {
                    let mut p = lock.lock().unwrap();
                    while !p.refresh && p.set_volume.is_none() && p.set_mute.is_none() {
                        p = cvar.wait(p).unwrap();
                    }
                    let taken = (
                        p.refresh,
                        p.set_volume.take(),
                        p.set_mute.take(),
                        p.known_id,
                    );
                    p.refresh = false;
                    taken
                };

                if set_vol.is_some() || set_mute.is_some() {
                    if known_id.is_none() {
                        if let InstrumentAudioState::Available { id, .. } =
                            adapter.query_bias_audio()
                        {
                            known_id = Some(id);
                            lock.lock().unwrap().known_id = Some(id);
                        } else {
                            refresh = true;
                        }
                    }
                    if let Some(id) = known_id {
                        if let Some(muted) = set_mute
                            && adapter.set_stream_mute(id, muted).is_err()
                        {
                            refresh = true;
                        }
                        if let Some(pct) = set_vol
                            && adapter.set_stream_volume(id, pct).is_err()
                        {
                            refresh = true;
                        }
                    }
                }

                if refresh {
                    let st = adapter.query_bias_audio();
                    let next_id = match st {
                        InstrumentAudioState::Available { id, .. } => Some(id),
                        InstrumentAudioState::Unavailable => None,
                    };
                    lock.lock().unwrap().known_id = next_id;
                    on_state(st);
                }
            }
        });
        Self { inner }
    }

    pub fn request_refresh(&self) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().refresh = true;
        cvar.notify_one();
    }

    pub fn request_set_volume(&self, pct: f64) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().set_volume = Some(clamp_instrument_pct(pct));
        cvar.notify_one();
    }

    pub fn request_set_mute(&self, muted: bool) {
        let (lock, cvar) = &*self.inner;
        lock.lock().unwrap().set_mute = Some(muted);
        cvar.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    struct GatedInstrumentAudio {
        inner: crate::audio_io::FakeAudioIo,
        gate_next_query: std::sync::atomic::AtomicBool,
        entered_tx: std::sync::mpsc::Sender<()>,
        release_rx: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl InstrumentAudio for GatedInstrumentAudio {
        fn query_bias_audio(&self) -> InstrumentAudioState {
            if self
                .gate_next_query
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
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
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if cond() {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("timed out waiting for condition");
    }

    #[test]
    fn worker_discovers_stream_id_and_applies_mute_and_volume() {
        let fake = crate::audio_io::FakeAudioIo::ready_bias();
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 77,
            volume: InstrumentVolume {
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
        let fake = crate::audio_io::FakeAudioIo::ready_bias();
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 42,
            volume: InstrumentVolume {
                percent: 80.0,
                muted: false,
            },
        });
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gated = Arc::new(GatedInstrumentAudio {
            inner: fake.clone(),
            gate_next_query: std::sync::atomic::AtomicBool::new(true),
            entered_tx,
            release_rx: Mutex::new(release_rx),
        });
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let worker = InstrumentAudioWorker::with_adapter(gated, move |st| {
            let _ = state_tx.send(st);
        });

        // Hold worker inside an initial refresh so subsequent requests coalesce in PendingOps.
        worker.request_refresh();
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("worker entered gated refresh");

        worker.request_set_volume(25.0);
        worker.request_set_volume(60.0);
        worker.request_set_volume(175.0); // clamped to MAX_INSTRUMENT_PCT (150.0)
        worker.request_set_mute(true);
        worker.request_set_mute(false);

        release_tx.send(()).unwrap();
        let _ = state_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("initial refresh state");

        wait_until(|| fake.volume_calls().len() == 1 && fake.mute_calls().len() == 1);
        assert_eq!(fake.volume_calls(), vec![(42, 150.0)]);
        assert_eq!(fake.mute_calls(), vec![(42, false)]);
    }

    #[test]
    fn worker_refreshes_on_error_and_retries_against_new_stream_id() {
        let fake = crate::audio_io::FakeAudioIo::ready_bias();
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 10,
            volume: InstrumentVolume {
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
            state_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            InstrumentAudioState::Available {
                id: 10,
                volume: InstrumentVolume {
                    percent: 90.0,
                    muted: false
                }
            }
        );

        // Simulate BIAS FX 2 restarting with stream id 99 while worker still caches 10.
        fake.set_bias_audio_state(InstrumentAudioState::Available {
            id: 99,
            volume: InstrumentVolume {
                percent: 100.0,
                muted: false,
            },
        });
        fake.fail_next_set_volume("stream 10 stale");
        worker.request_set_volume(75.0);

        assert_eq!(
            state_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            InstrumentAudioState::Available {
                id: 99,
                volume: InstrumentVolume {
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
        let fake = crate::audio_io::FakeAudioIo::new(crate::audio_io::BiasPortStatus::Unavailable);
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let worker = InstrumentAudioWorker::with_adapter(Arc::new(fake.clone()), move |st| {
            let _ = state_tx.send(st);
        });

        worker.request_set_mute(true);
        assert_eq!(
            state_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            InstrumentAudioState::Unavailable
        );
        assert!(fake.mute_calls().is_empty());
    }
}
