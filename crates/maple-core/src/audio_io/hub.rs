use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::{AudioCapture, BiasPortStatus, CaptureEvent, CaptureSource, CaptureStream};

// ---------------------------------------------------------------------------
// CaptureHubCore: shared ref-counted lazy stream hub with serialized open
// ---------------------------------------------------------------------------

struct CaptureHubInner<E, S> {
    next_id: u64,
    subscribers: Vec<(u64, mpsc::Sender<E>)>,
    worker_running: bool,
    worker_stop: Option<Arc<AtomicBool>>,
    active_stream_stop: Option<Arc<dyn Fn() + Send + Sync>>,
    extra: S,
}

impl<E: Clone, S> CaptureHubInner<E, S> {
    fn push_subscriber(&mut self, tx: mpsc::Sender<E>) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.subscribers.push((id, tx));
        id
    }

    fn remove_subscriber(&mut self, id: u64) {
        self.subscribers.retain(|(sid, _)| *sid != id);
    }

    fn start_worker(&mut self) -> Arc<AtomicBool> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        self.worker_running = true;
        self.worker_stop = Some(stop_flag.clone());
        stop_flag
    }

    fn broadcast(&mut self, event: E) {
        self.subscribers
            .retain(|(_, tx)| tx.send(event.clone()).is_ok());
    }

    fn install_stream_stop(
        &mut self,
        stop_flag: &Arc<AtomicBool>,
        cancel: Arc<dyn Fn() + Send + Sync>,
    ) -> bool {
        if stop_flag.load(Ordering::Acquire) {
            return false;
        }
        self.active_stream_stop = Some(cancel);
        true
    }

    fn rollback_open(&mut self, id: u64, stop_flag: &Arc<AtomicBool>) {
        self.remove_subscriber(id);
        self.finish_worker(stop_flag);
    }

    fn finish_worker(&mut self, stop_flag: &Arc<AtomicBool>) {
        if self
            .worker_stop
            .as_ref()
            .is_some_and(|f| Arc::ptr_eq(f, stop_flag))
        {
            self.worker_running = false;
            self.worker_stop = None;
            self.active_stream_stop = None;
        }
    }
}

struct CaptureHubCore<E, S> {
    open_lock: Mutex<()>,
    inner: Mutex<CaptureHubInner<E, S>>,
}

impl<E, S> CaptureHubCore<E, S> {
    fn new(extra: S) -> Self {
        Self {
            open_lock: Mutex::new(()),
            inner: Mutex::new(CaptureHubInner {
                next_id: 1,
                subscribers: Vec::new(),
                worker_running: false,
                worker_stop: None,
                active_stream_stop: None,
                extra,
            }),
        }
    }

    fn lock_open(&self) -> std::sync::MutexGuard<'_, ()> {
        self.open_lock.lock().unwrap()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CaptureHubInner<E, S>> {
        self.inner.lock().unwrap()
    }

    fn subscriber_count(&self) -> usize {
        self.lock().subscribers.len()
    }

    fn make_subscription(
        self: &Arc<Self>,
        id: u64,
        rx: mpsc::Receiver<E>,
        on_empty: Option<fn(&mut S)>,
    ) -> HubSubscription<E, S> {
        HubSubscription {
            id,
            rx,
            core: self.clone(),
            on_empty,
        }
    }
}

struct HubSubscription<E, S> {
    id: u64,
    rx: mpsc::Receiver<E>,
    core: Arc<CaptureHubCore<E, S>>,
    on_empty: Option<fn(&mut S)>,
}

impl<E, S> Drop for HubSubscription<E, S> {
    fn drop(&mut self) {
        let stop_to_call = {
            let mut inner = self.core.lock();
            inner.subscribers.retain(|(sid, _)| *sid != self.id);
            if inner.subscribers.is_empty() {
                if let Some(flag) = inner.worker_stop.take() {
                    flag.store(true, Ordering::Release);
                }
                inner.worker_running = false;
                if let Some(on_empty) = self.on_empty {
                    on_empty(&mut inner.extra);
                }
                inner.active_stream_stop.take()
            } else {
                None
            }
        };
        if let Some(cancel) = stop_to_call {
            cancel();
        }
    }
}

// ---------------------------------------------------------------------------
// WetAudioHub: ref-counted lazy single WetBiasStereo stream with fan-out
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum WetEvent {
    Frames(Arc<[f32]>),
    PortLost(String),
    StatusChanged(BiasPortStatus),
}

struct WetHubState {
    status: BiasPortStatus,
    status_epoch: u64,
    probe_in_flight: bool,
    probe_requested_again: bool,
}

#[derive(Clone)]
pub struct WetAudioHub {
    capture: Arc<dyn AudioCapture>,
    chunk_frames: usize,
    poll_interval: Duration,
    frame_seq: Arc<AtomicU64>,
    core: Arc<CaptureHubCore<WetEvent, WetHubState>>,
}

impl WetAudioHub {
    pub fn new(capture: Arc<dyn AudioCapture>, chunk_frames: usize) -> Self {
        Self::with_poll_interval(capture, chunk_frames, Duration::from_millis(250))
    }

    pub fn with_poll_interval(
        capture: Arc<dyn AudioCapture>,
        chunk_frames: usize,
        poll_interval: Duration,
    ) -> Self {
        let hub = Self {
            capture,
            chunk_frames: chunk_frames.max(1),
            poll_interval,
            frame_seq: Arc::new(AtomicU64::new(0)),
            core: Arc::new(CaptureHubCore::new(WetHubState {
                status: BiasPortStatus::Unavailable,
                status_epoch: 0,
                probe_in_flight: false,
                probe_requested_again: false,
            })),
        };
        hub.spawn_probe_async();
        hub
    }

    pub fn frame_seq(&self) -> u64 {
        self.frame_seq.load(Ordering::Acquire)
    }

    fn spawn_probe_async(&self) {
        let start_epoch = {
            let mut inner = self.core.lock();
            if inner.extra.probe_in_flight {
                inner.extra.probe_requested_again = true;
                return;
            }
            inner.extra.probe_in_flight = true;
            inner.extra.probe_requested_again = false;
            inner.extra.status_epoch
        };
        let capture = self.capture.clone();
        let core_ref = self.core.clone();
        thread::spawn(move || {
            let mut epoch = start_epoch;
            loop {
                let latest = capture.probe_bias_ports();
                let (stream_to_stop, reprobe) = {
                    let mut inner = core_ref.lock();
                    let stop = if inner.extra.status_epoch == epoch && inner.extra.status != latest
                    {
                        let became_non_ready = !matches!(latest, BiasPortStatus::Ready { .. });
                        inner.extra.status = latest.clone();
                        inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                        inner.broadcast(WetEvent::StatusChanged(latest));
                        if became_non_ready && inner.worker_running {
                            inner.active_stream_stop.take()
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if inner.extra.probe_requested_again {
                        inner.extra.probe_requested_again = false;
                        epoch = inner.extra.status_epoch;
                        (stop, true)
                    } else {
                        inner.extra.probe_in_flight = false;
                        (stop, false)
                    }
                };
                if let Some(cancel) = stream_to_stop {
                    cancel();
                }
                if !reprobe {
                    break;
                }
            }
        });
    }

    pub fn subscriber_count(&self) -> usize {
        self.core.subscriber_count()
    }

    pub fn bias_port_status(&self) -> BiasPortStatus {
        self.core.lock().extra.status.clone()
    }

    pub fn refresh_bias_status(&self) -> BiasPortStatus {
        self.spawn_probe_async();
        self.core.lock().extra.status.clone()
    }

    pub fn subscribe(&self) -> Result<WetSubscription, String> {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;

        let id = {
            let mut inner = self.core.lock();
            let id = inner.push_subscriber(tx);

            if !inner.worker_running {
                let status = self.capture.probe_bias_ports();
                inner.extra.status = status.clone();
                inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                if !matches!(status, BiasPortStatus::Ready { .. }) {
                    inner.remove_subscriber(id);
                    return Err(status.unavailable_reason().to_string());
                }
                stop_flag_opt = Some(inner.start_worker());
                should_spawn = true;
            } else if !matches!(inner.extra.status, BiasPortStatus::Ready { .. }) {
                let status = inner.extra.status.clone();
                inner.remove_subscriber(id);
                return Err(status.unavailable_reason().to_string());
            }
            id
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            match self
                .capture
                .open_capture(CaptureSource::WetBiasStereo, self.chunk_frames)
            {
                Ok(stream) => {
                    let cancel = stream.stop_handle();
                    let installed = {
                        let mut inner = self.core.lock();
                        inner.install_stream_stop(&stop_flag, cancel.clone())
                    };
                    if !installed {
                        cancel();
                        let mut inner = self.core.lock();
                        inner.rollback_open(id, &stop_flag);
                        return Err("Capture cancelled".to_string());
                    }
                    self.spawn_worker(Some(stream), stop_flag);
                }
                Err(err) => {
                    let mut inner = self.core.lock();
                    inner.rollback_open(id, &stop_flag);
                    return Err(err);
                }
            }
        }

        Ok(WetSubscription {
            sub: self.core.make_subscription(id, rx, None),
        })
    }

    /// Subscribe permanently until dropped, even when BIAS FX 2 ports are currently
    /// unavailable or suppressed for offline re-amp. Automatically connects when ports
    /// become ready and pauses/resumes across restarts and re-amp cycles.
    pub fn subscribe_persistent(&self) -> WetSubscription {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;
        let mut initial_status_opt: Option<BiasPortStatus> = None;

        let id = {
            let mut inner = self.core.lock();
            if !inner.worker_running {
                let status = self.capture.probe_bias_ports();
                inner.extra.status = status.clone();
                inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                let stop_flag = inner.start_worker();
                let _ = tx.send(WetEvent::StatusChanged(status.clone()));
                let id = inner.push_subscriber(tx);
                stop_flag_opt = Some(stop_flag);
                initial_status_opt = Some(status);
                should_spawn = true;
                id
            } else {
                let _ = tx.send(WetEvent::StatusChanged(inner.extra.status.clone()));
                inner.push_subscriber(tx)
            }
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            let initial_status = initial_status_opt.unwrap_or(BiasPortStatus::Unavailable);
            let initial_stream = if matches!(initial_status, BiasPortStatus::Ready { .. }) {
                match self
                    .capture
                    .open_capture(CaptureSource::WetBiasStereo, self.chunk_frames)
                {
                    Ok(stream) => {
                        let cancel = stream.stop_handle();
                        let installed = {
                            let mut inner = self.core.lock();
                            inner.install_stream_stop(&stop_flag, cancel.clone())
                        };
                        if !installed {
                            cancel();
                            None
                        } else {
                            Some(stream)
                        }
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            self.spawn_worker(initial_stream, stop_flag);
        }

        WetSubscription {
            sub: self.core.make_subscription(id, rx, None),
        }
    }

    fn spawn_worker(
        &self,
        initial_stream: Option<Box<dyn CaptureStream>>,
        stop_flag: Arc<AtomicBool>,
    ) {
        let capture = self.capture.clone();
        let chunk_frames = self.chunk_frames;
        let poll_interval = self.poll_interval;
        let core_ref = self.core.clone();
        let frame_seq = self.frame_seq.clone();
        let hub_for_probe = self.clone();

        thread::spawn(move || {
            let mut active_stream: Option<Box<dyn CaptureStream>> = initial_stream;
            let mut last_probe = Instant::now();

            while !stop_flag.load(Ordering::Acquire) {
                if let Some(mut stream) = active_stream.take() {
                    match stream.next_event() {
                        CaptureEvent::Frames(frames) => {
                            if stop_flag.load(Ordering::Acquire) {
                                stream.stop();
                                break;
                            }
                            let added_frames = (frames.len() / 2) as u64;
                            frame_seq.fetch_add(added_frames, Ordering::Release);
                            let mut inner = core_ref.lock();
                            inner.broadcast(WetEvent::Frames(frames));
                            if inner.subscribers.is_empty() {
                                drop(inner);
                                stream.stop();
                                break;
                            }
                            drop(inner);
                            if last_probe.elapsed() >= poll_interval {
                                last_probe = Instant::now();
                                hub_for_probe.spawn_probe_async();
                            }
                            active_stream = Some(stream);
                        }
                        CaptureEvent::PortLost(reason) => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            inner.extra.status = BiasPortStatus::Unavailable;
                            inner.extra.status_epoch = inner.extra.status_epoch.saturating_add(1);
                            inner.broadcast(WetEvent::PortLost(reason));
                            inner.broadcast(WetEvent::StatusChanged(BiasPortStatus::Unavailable));
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                        CaptureEvent::Eof => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let status = capture.probe_bias_ports();
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            match status {
                                BiasPortStatus::SuppressedReamp => {
                                    if inner.extra.status != BiasPortStatus::SuppressedReamp {
                                        inner.extra.status = BiasPortStatus::SuppressedReamp;
                                        inner.extra.status_epoch =
                                            inner.extra.status_epoch.saturating_add(1);
                                        inner.broadcast(WetEvent::StatusChanged(
                                            BiasPortStatus::SuppressedReamp,
                                        ));
                                    }
                                }
                                BiasPortStatus::Unavailable => {
                                    inner.extra.status = BiasPortStatus::Unavailable;
                                    inner.extra.status_epoch =
                                        inner.extra.status_epoch.saturating_add(1);
                                    inner.broadcast(WetEvent::PortLost(
                                        "BIAS FX 2 stream ended".to_string(),
                                    ));
                                    inner.broadcast(WetEvent::StatusChanged(
                                        BiasPortStatus::Unavailable,
                                    ));
                                }
                                BiasPortStatus::Ready { .. } => {}
                            }
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                    }
                } else {
                    // Waiting for BIAS FX 2 ports to reappear without falling back to dry DI.
                    let slice = poll_interval.min(Duration::from_millis(50));
                    let deadline = Instant::now() + poll_interval;
                    while Instant::now() < deadline {
                        if stop_flag.load(Ordering::Acquire) {
                            break;
                        }
                        let rem = deadline.saturating_duration_since(Instant::now());
                        thread::sleep(rem.min(slice));
                    }
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    let has_subs = !core_ref.lock().subscribers.is_empty();
                    if !has_subs {
                        break;
                    }
                    let status = capture.probe_bias_ports();
                    last_probe = Instant::now();
                    match status {
                        BiasPortStatus::Ready { .. } => {
                            match capture.open_capture(CaptureSource::WetBiasStereo, chunk_frames) {
                                Ok(new_stream) => {
                                    let cancel = new_stream.stop_handle();
                                    let mut inner = core_ref.lock();
                                    if inner.subscribers.is_empty()
                                        || !inner.install_stream_stop(&stop_flag, cancel.clone())
                                    {
                                        drop(inner);
                                        cancel();
                                        let mut s = new_stream;
                                        s.stop();
                                        break;
                                    }
                                    inner.extra.status = status.clone();
                                    inner.extra.status_epoch =
                                        inner.extra.status_epoch.saturating_add(1);
                                    inner.broadcast(WetEvent::StatusChanged(status));
                                    active_stream = Some(new_stream);
                                }
                                Err(_) => {
                                    // Retry on next poll interval.
                                }
                            }
                        }
                        other => {
                            let mut inner = core_ref.lock();
                            if inner.extra.status != other {
                                inner.extra.status = other.clone();
                                inner.extra.status_epoch =
                                    inner.extra.status_epoch.saturating_add(1);
                                inner.broadcast(WetEvent::StatusChanged(other));
                            }
                        }
                    }
                }
            }

            if let Some(mut s) = active_stream {
                s.stop();
            }
            core_ref.lock().finish_worker(&stop_flag);
        });
    }
}

pub struct WetSubscription {
    sub: HubSubscription<WetEvent, WetHubState>,
}

impl WetSubscription {
    pub fn recv(&self) -> Result<WetEvent, mpsc::RecvError> {
        self.sub.rx.recv()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<WetEvent, mpsc::RecvTimeoutError> {
        self.sub.rx.recv_timeout(timeout)
    }

    pub fn try_recv(&self) -> Result<WetEvent, mpsc::TryRecvError> {
        self.sub.rx.try_recv()
    }

    pub fn receiver(&self) -> &mpsc::Receiver<WetEvent> {
        &self.sub.rx
    }
}

// ---------------------------------------------------------------------------
// DryDiHub: ref-counted lazy single DryDiMono stream with fan-out
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum DryDiEvent {
    Frames(Arc<[f32]>),
    PortLost(String),
    Unavailable(String),
    Eof,
    Reconnected,
}

struct DryDiHubState {
    active_override_port: String,
    port_change_requested: bool,
    last_error: Option<String>,
}

fn dry_di_on_empty(state: &mut DryDiHubState) {
    state.last_error = None;
    state.port_change_requested = false;
}

#[derive(Clone)]
pub struct DryDiHub {
    capture: Arc<dyn AudioCapture>,
    chunk_frames: usize,
    override_port: Arc<Mutex<String>>,
    poll_interval: Duration,
    core: Arc<CaptureHubCore<DryDiEvent, DryDiHubState>>,
}

impl DryDiHub {
    pub fn new(
        capture: Arc<dyn AudioCapture>,
        chunk_frames: usize,
        override_port: Arc<Mutex<String>>,
    ) -> Self {
        Self::with_poll_interval(
            capture,
            chunk_frames,
            override_port,
            Duration::from_millis(500),
        )
    }

    pub fn with_poll_interval(
        capture: Arc<dyn AudioCapture>,
        chunk_frames: usize,
        override_port: Arc<Mutex<String>>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            capture,
            chunk_frames: chunk_frames.max(1),
            override_port,
            poll_interval,
            core: Arc::new(CaptureHubCore::new(DryDiHubState {
                active_override_port: String::new(),
                port_change_requested: false,
                last_error: None,
            })),
        }
    }

    pub fn subscriber_count(&self) -> usize {
        self.core.subscriber_count()
    }

    fn current_override_port(&self) -> String {
        self.override_port
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Update the configured DI input port. If a stream is currently open on a different
    /// port, cancel it so the background worker reopens on the new port immediately.
    pub fn set_override_port(&self, port: String) {
        if let Ok(mut g) = self.override_port.lock() {
            *g = port.clone();
        }
        let stop_to_call = {
            let mut inner = self.core.lock();
            if inner.worker_running && inner.extra.active_override_port != port {
                inner.extra.port_change_requested = true;
                inner.active_stream_stop.take()
            } else {
                None
            }
        };
        if let Some(cancel) = stop_to_call {
            cancel();
        }
    }

    /// Immediate-open subscription for `TunerEngine` and `LoopRecorderEngine`.
    /// Opens a single shared `DryDiMono` stream when the first subscriber attaches,
    /// returning an `Err` immediately if the capture device cannot be opened.
    pub fn subscribe(&self) -> Result<DryDiSubscription, String> {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;

        let id = {
            let mut inner = self.core.lock();
            if !inner.worker_running {
                stop_flag_opt = Some(inner.start_worker());
                should_spawn = true;
                inner.push_subscriber(tx)
            } else if let Some(ref err) = inner.extra.last_error {
                return Err(err.clone());
            } else {
                inner.push_subscriber(tx)
            }
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            let ov = self.current_override_port();
            match self.capture.open_capture(
                CaptureSource::DryDiMono {
                    override_port: ov.clone(),
                },
                self.chunk_frames,
            ) {
                Ok(stream) => {
                    let cancel = stream.stop_handle();
                    let installed = {
                        let mut inner = self.core.lock();
                        if inner.install_stream_stop(&stop_flag, cancel.clone()) {
                            inner.extra.active_override_port = ov;
                            inner.extra.last_error = None;
                            inner.extra.port_change_requested = false;
                            true
                        } else {
                            false
                        }
                    };
                    if !installed {
                        cancel();
                        let mut inner = self.core.lock();
                        inner.rollback_open(id, &stop_flag);
                        return Err("Capture cancelled".to_string());
                    }
                    self.spawn_worker(Some(stream), stop_flag, false);
                }
                Err(err) => {
                    let mut inner = self.core.lock();
                    inner.rollback_open(id, &stop_flag);
                    inner.extra.last_error = Some(err.clone());
                    return Err(err);
                }
            }
        }

        Ok(DryDiSubscription {
            sub: self.core.make_subscription(id, rx, Some(dry_di_on_empty)),
        })
    }

    /// Persistent subscription for `InstrumentDetector`. Emits `Unavailable(reason)` when
    /// the device cannot be opened (e.g., Windows exclusive ASIO or interface unplugged),
    /// retries every `poll_interval`, and emits `Reconnected` + `Frames` on recovery.
    pub fn subscribe_persistent(&self) -> DryDiSubscription {
        let _open_guard = self.core.lock_open();
        let (tx, rx) = mpsc::channel();
        let mut should_spawn = false;
        let mut stop_flag_opt: Option<Arc<AtomicBool>> = None;

        let id = {
            let mut inner = self.core.lock();
            if !inner.worker_running {
                stop_flag_opt = Some(inner.start_worker());
                should_spawn = true;
                inner.push_subscriber(tx)
            } else {
                if let Some(ref err) = inner.extra.last_error {
                    let _ = tx.send(DryDiEvent::Unavailable(err.clone()));
                }
                inner.push_subscriber(tx)
            }
        };

        if should_spawn {
            let stop_flag = stop_flag_opt.unwrap();
            let ov = self.current_override_port();
            let (initial_stream, started_unavailable) = match self.capture.open_capture(
                CaptureSource::DryDiMono {
                    override_port: ov.clone(),
                },
                self.chunk_frames,
            ) {
                Ok(stream) => {
                    let cancel = stream.stop_handle();
                    let installed = {
                        let mut inner = self.core.lock();
                        if inner.install_stream_stop(&stop_flag, cancel.clone()) {
                            inner.extra.active_override_port = ov;
                            inner.extra.last_error = None;
                            inner.extra.port_change_requested = false;
                            true
                        } else {
                            false
                        }
                    };
                    if !installed {
                        cancel();
                        (None, false)
                    } else {
                        (Some(stream), false)
                    }
                }
                Err(err) => {
                    let mut inner = self.core.lock();
                    inner.extra.last_error = Some(err.clone());
                    inner.broadcast(DryDiEvent::Unavailable(err));
                    (None, true)
                }
            };
            self.spawn_worker(initial_stream, stop_flag, started_unavailable);
        }

        DryDiSubscription {
            sub: self.core.make_subscription(id, rx, Some(dry_di_on_empty)),
        }
    }

    fn spawn_worker(
        &self,
        initial_stream: Option<Box<dyn CaptureStream>>,
        stop_flag: Arc<AtomicBool>,
        mut was_unavailable: bool,
    ) {
        let capture = self.capture.clone();
        let chunk_frames = self.chunk_frames;
        let poll_interval = self.poll_interval;
        let core_ref = self.core.clone();
        let hub_ref = self.clone();

        thread::spawn(move || {
            let mut active_stream: Option<Box<dyn CaptureStream>> = initial_stream;

            while !stop_flag.load(Ordering::Acquire) {
                if let Some(mut stream) = active_stream.take() {
                    match stream.next_event() {
                        CaptureEvent::Frames(frames) => {
                            if stop_flag.load(Ordering::Acquire) {
                                stream.stop();
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.broadcast(DryDiEvent::Frames(frames));
                            if inner.subscribers.is_empty() {
                                drop(inner);
                                stream.stop();
                                break;
                            }
                            active_stream = Some(stream);
                        }
                        CaptureEvent::PortLost(reason) => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            if inner.extra.port_change_requested {
                                inner.extra.port_change_requested = false;
                            } else {
                                inner.extra.last_error = Some(reason.clone());
                                was_unavailable = true;
                                inner.broadcast(DryDiEvent::PortLost(reason));
                            }
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                        CaptureEvent::Eof => {
                            stream.stop();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            let mut inner = core_ref.lock();
                            inner.active_stream_stop = None;
                            if inner.extra.port_change_requested {
                                inner.extra.port_change_requested = false;
                                if inner.subscribers.is_empty() {
                                    break;
                                }
                                continue;
                            }
                            let reason = "DI capture stream ended".to_string();
                            inner.extra.last_error = Some(reason);
                            was_unavailable = true;
                            inner.broadcast(DryDiEvent::Eof);
                            if inner.subscribers.is_empty() {
                                break;
                            }
                        }
                    }
                } else {
                    let port_changed = core_ref.lock().extra.port_change_requested;
                    if !port_changed {
                        let slice = poll_interval.min(Duration::from_millis(50));
                        let deadline = Instant::now() + poll_interval;
                        while Instant::now() < deadline {
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            if core_ref.lock().extra.port_change_requested {
                                break;
                            }
                            let rem = deadline.saturating_duration_since(Instant::now());
                            thread::sleep(rem.min(slice));
                        }
                    }
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    if core_ref.lock().subscribers.is_empty() {
                        break;
                    }
                    let ov = hub_ref.current_override_port();
                    match capture.open_capture(
                        CaptureSource::DryDiMono {
                            override_port: ov.clone(),
                        },
                        chunk_frames,
                    ) {
                        Ok(new_stream) => {
                            let cancel = new_stream.stop_handle();
                            let mut inner = core_ref.lock();
                            if inner.subscribers.is_empty()
                                || !inner.install_stream_stop(&stop_flag, cancel.clone())
                            {
                                drop(inner);
                                cancel();
                                let mut s = new_stream;
                                s.stop();
                                break;
                            }
                            inner.extra.active_override_port = ov;
                            inner.extra.last_error = None;
                            inner.extra.port_change_requested = false;
                            if was_unavailable {
                                was_unavailable = false;
                                inner.broadcast(DryDiEvent::Reconnected);
                            }
                            active_stream = Some(new_stream);
                        }
                        Err(err) => {
                            let mut inner = core_ref.lock();
                            inner.extra.port_change_requested = false;
                            let changed = inner.extra.last_error.as_deref() != Some(err.as_str());
                            inner.extra.last_error = Some(err.clone());
                            was_unavailable = true;
                            if changed {
                                inner.broadcast(DryDiEvent::Unavailable(err));
                            }
                        }
                    }
                }
            }

            if let Some(mut s) = active_stream {
                s.stop();
            }
            core_ref.lock().finish_worker(&stop_flag);
        });
    }
}

pub struct DryDiSubscription {
    sub: HubSubscription<DryDiEvent, DryDiHubState>,
}

impl DryDiSubscription {
    pub fn recv_timeout(&self, timeout: Duration) -> Result<DryDiEvent, mpsc::RecvTimeoutError> {
        self.sub.rx.recv_timeout(timeout)
    }
}
