use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use super::{
    AudioCapture, AudioPlayback, AudioSinkControl, AudioSinkInfo, BiasPortStatus, CaptureEvent,
    CaptureSource, CaptureStream, InstrumentAudio, InstrumentAudioState, PipeWireGraph,
    PlaybackProfile, PlaybackStream, clamp_instrument_pct, is_bias_out1, is_bias_out2,
    is_reamp_port,
};

// ---------------------------------------------------------------------------
// FakeAudioIo: deterministic in-memory test adapter
// ---------------------------------------------------------------------------

struct FakeState {
    bias_status: BiasPortStatus,
    open_capture_count: usize,
    opened_sources: Vec<CaptureSource>,
    active_capture_txs: Vec<mpsc::Sender<CaptureEvent>>,
    pending_events: Vec<CaptureEvent>,
    playback_frames: Vec<f32>,
    active_stream_stops: u64,
    open_playback_count: usize,
    playback_finish_count: u64,
    playback_stop_count: u64,
    opened_playback_profiles: Vec<PlaybackProfile>,
    output_ports: Vec<String>,
    input_ports: Vec<String>,
    links: HashSet<(String, String)>,
    sinks: Vec<AudioSinkInfo>,
    default_sink: Option<String>,
    bias_audio_state: InstrumentAudioState,
    bias_process_running: Option<bool>,
    query_bias_audio_calls: usize,
    volume_calls: Vec<(u32, f64)>,
    mute_calls: Vec<(u32, bool)>,
    fail_next_set_volume: Option<String>,
    fail_next_set_mute: Option<String>,
}

#[derive(Clone)]
pub struct FakeAudioIo {
    state: Arc<Mutex<FakeState>>,
    seq: Arc<AtomicU64>,
}

impl FakeAudioIo {
    pub fn new(initial_bias_status: BiasPortStatus) -> Self {
        let output_ports = match &initial_bias_status {
            BiasPortStatus::Ready { out_1, out_2 } => vec![out_1.clone(), out_2.clone()],
            BiasPortStatus::SuppressedReamp => vec!["reamp_play_test:output_MONO".to_string()],
            BiasPortStatus::Unavailable => Vec::new(),
        };
        Self {
            state: Arc::new(Mutex::new(FakeState {
                bias_status: initial_bias_status,
                open_capture_count: 0,
                opened_sources: Vec::new(),
                active_capture_txs: Vec::new(),
                pending_events: Vec::new(),
                playback_frames: Vec::new(),
                active_stream_stops: 0,
                open_playback_count: 0,
                playback_finish_count: 0,
                playback_stop_count: 0,
                opened_playback_profiles: Vec::new(),
                output_ports,
                input_ports: Vec::new(),
                links: HashSet::new(),
                sinks: Vec::new(),
                default_sink: None,
                bias_audio_state: InstrumentAudioState::Unavailable,
                bias_process_running: None,
                query_bias_audio_calls: 0,
                volume_calls: Vec::new(),
                mute_calls: Vec::new(),
                fail_next_set_volume: None,
                fail_next_set_mute: None,
            })),
            seq: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn ready_bias() -> Self {
        Self::new(BiasPortStatus::Ready {
            out_1: "BIAS FX 2_x64:out_1".to_string(),
            out_2: "BIAS FX 2_x64:out_2".to_string(),
        })
    }

    pub fn push_frames(&self, frames: Vec<f32>) {
        let ev = CaptureEvent::Frames(Arc::from(frames));
        self.push_event(ev);
    }

    pub fn push_eof(&self) {
        self.push_event(CaptureEvent::Eof);
    }

    pub fn simulate_port_loss(&self, reason: impl Into<String>) {
        let reason = reason.into();
        let mut st = self.state.lock().unwrap();
        st.bias_status = BiasPortStatus::Unavailable;
        st.output_ports
            .retain(|p| !is_bias_out1(p) && !is_bias_out2(p));
        let ev = CaptureEvent::PortLost(reason);
        st.active_capture_txs
            .retain(|tx| tx.send(ev.clone()).is_ok());
    }

    pub fn simulate_reconnect(&self, out_1: impl Into<String>, out_2: impl Into<String>) {
        let out_1 = out_1.into();
        let out_2 = out_2.into();
        let mut st = self.state.lock().unwrap();
        st.output_ports
            .retain(|p| !is_bias_out1(p) && !is_bias_out2(p) && !is_reamp_port(p));
        st.output_ports.push(out_1.clone());
        st.output_ports.push(out_2.clone());
        st.bias_status = BiasPortStatus::Ready { out_1, out_2 };
    }

    pub fn simulate_reamp_start(&self) {
        let mut st = self.state.lock().unwrap();
        st.bias_status = BiasPortStatus::SuppressedReamp;
        if !st.output_ports.iter().any(|p| is_reamp_port(p)) {
            st.output_ports
                .push("reamp_play_test:output_MONO".to_string());
        }
        st.active_capture_txs
            .retain(|tx| tx.send(CaptureEvent::Eof).is_ok());
    }

    pub fn simulate_reamp_end(&self, out_1: impl Into<String>, out_2: impl Into<String>) {
        let out_1 = out_1.into();
        let out_2 = out_2.into();
        let mut st = self.state.lock().unwrap();
        st.output_ports
            .retain(|p| !is_bias_out1(p) && !is_bias_out2(p) && !is_reamp_port(p));
        st.input_ports.retain(|p| !is_reamp_port(p));
        st.output_ports.push(out_1.clone());
        st.output_ports.push(out_2.clone());
        st.bias_status = BiasPortStatus::Ready { out_1, out_2 };
    }

    pub fn set_output_ports(&self, ports: Vec<String>) {
        self.state.lock().unwrap().output_ports = ports;
    }

    pub fn set_input_ports(&self, ports: Vec<String>) {
        self.state.lock().unwrap().input_ports = ports;
    }

    pub fn set_links(&self, links: HashSet<(String, String)>) {
        self.state.lock().unwrap().links = links;
    }

    pub fn links(&self) -> HashSet<(String, String)> {
        self.state.lock().unwrap().links.clone()
    }

    pub fn set_sinks(&self, sinks: Vec<AudioSinkInfo>) {
        self.state.lock().unwrap().sinks = sinks;
    }

    pub fn set_default_sink_state(&self, sink: Option<String>) {
        self.state.lock().unwrap().default_sink = sink;
    }

    pub fn default_sink(&self) -> Option<String> {
        self.state.lock().unwrap().default_sink.clone()
    }

    pub fn set_bias_audio_state(&self, state: InstrumentAudioState) {
        self.state.lock().unwrap().bias_audio_state = state;
    }

    pub fn set_bias_process_running(&self, running: Option<bool>) {
        self.state.lock().unwrap().bias_process_running = running;
    }

    pub fn query_bias_audio_calls(&self) -> usize {
        self.state.lock().unwrap().query_bias_audio_calls
    }

    pub fn volume_calls(&self) -> Vec<(u32, f64)> {
        self.state.lock().unwrap().volume_calls.clone()
    }

    pub fn mute_calls(&self) -> Vec<(u32, bool)> {
        self.state.lock().unwrap().mute_calls.clone()
    }

    pub fn fail_next_set_volume(&self, err: impl Into<String>) {
        self.state.lock().unwrap().fail_next_set_volume = Some(err.into());
    }

    pub fn fail_next_set_mute(&self, err: impl Into<String>) {
        self.state.lock().unwrap().fail_next_set_mute = Some(err.into());
    }

    pub fn open_capture_count(&self) -> usize {
        self.state.lock().unwrap().open_capture_count
    }

    pub fn open_playback_count(&self) -> usize {
        self.state.lock().unwrap().open_playback_count
    }

    pub fn opened_playback_profiles(&self) -> Vec<PlaybackProfile> {
        self.state.lock().unwrap().opened_playback_profiles.clone()
    }

    pub fn playback_finish_count(&self) -> u64 {
        self.state.lock().unwrap().playback_finish_count
    }

    pub fn playback_stop_count(&self) -> u64 {
        self.state.lock().unwrap().playback_stop_count
    }

    pub fn stop_count(&self) -> u64 {
        self.state.lock().unwrap().active_stream_stops
    }

    pub fn opened_sources(&self) -> Vec<CaptureSource> {
        self.state.lock().unwrap().opened_sources.clone()
    }

    pub fn playback_frames(&self) -> Vec<f32> {
        self.state.lock().unwrap().playback_frames.clone()
    }

    fn push_event(&self, ev: CaptureEvent) {
        let mut st = self.state.lock().unwrap();
        if st.active_capture_txs.is_empty() {
            st.pending_events.push(ev);
        } else {
            st.active_capture_txs
                .retain(|tx| tx.send(ev.clone()).is_ok());
        }
    }
}

struct FakeCaptureStream {
    rx: mpsc::Receiver<CaptureEvent>,
    tx_wake: mpsc::Sender<CaptureEvent>,
    stopped: Arc<AtomicBool>,
    cleaned: bool,
    state: Arc<Mutex<FakeState>>,
    _id: u64,
}

impl CaptureStream for FakeCaptureStream {
    fn next_event(&mut self) -> CaptureEvent {
        if self.stopped.load(Ordering::Acquire) {
            return CaptureEvent::Eof;
        }
        match self.rx.recv() {
            Ok(ev) => ev,
            Err(_) => CaptureEvent::Eof,
        }
    }

    fn stop_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        let stopped = self.stopped.clone();
        let tx_wake = self.tx_wake.clone();
        Arc::new(move || {
            stopped.store(true, Ordering::Release);
            let _ = tx_wake.send(CaptureEvent::Eof);
        })
    }

    fn stop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if !self.cleaned {
            self.cleaned = true;
            let mut st = self.state.lock().unwrap();
            st.active_stream_stops += 1;
        }
    }
}

impl Drop for FakeCaptureStream {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AudioCapture for FakeAudioIo {
    fn open_capture(
        &self,
        source: CaptureSource,
        _chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String> {
        let (tx, rx) = mpsc::channel();
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.state.lock().unwrap();
            if matches!(source, CaptureSource::WetBiasStereo)
                && !matches!(st.bias_status, BiasPortStatus::Ready { .. })
            {
                return Err(st.bias_status.unavailable_reason().to_string());
            }
            st.open_capture_count += 1;
            st.opened_sources.push(source);
            let pending: Vec<CaptureEvent> = std::mem::take(&mut st.pending_events);
            for ev in pending {
                let _ = tx.send(ev);
            }
            st.active_capture_txs.push(tx.clone());
        }
        Ok(Box::new(FakeCaptureStream {
            rx,
            tx_wake: tx,
            stopped: Arc::new(AtomicBool::new(false)),
            cleaned: false,
            state: self.state.clone(),
            _id: id,
        }))
    }

    fn probe_bias_ports(&self) -> BiasPortStatus {
        self.state.lock().unwrap().bias_status.clone()
    }
}

struct FakePlaybackStream {
    state: Arc<Mutex<FakeState>>,
    stopped: bool,
}

impl PlaybackStream for FakePlaybackStream {
    fn write_frames(&mut self, interleaved_stereo: &[f32]) -> Result<(), String> {
        if self.stopped {
            return Err("playback stream stopped".to_string());
        }
        self.state
            .lock()
            .unwrap()
            .playback_frames
            .extend_from_slice(interleaved_stereo);
        Ok(())
    }

    fn finish(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.state.lock().unwrap().playback_finish_count += 1;
        }
    }

    fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.state.lock().unwrap().playback_stop_count += 1;
        }
    }
}

impl AudioPlayback for FakeAudioIo {
    fn open_playback(
        &self,
        _chunk_frames: usize,
        profile: PlaybackProfile,
    ) -> Result<Box<dyn PlaybackStream>, String> {
        let mut st = self.state.lock().unwrap();
        st.open_playback_count += 1;
        st.opened_playback_profiles.push(profile);
        Ok(Box::new(FakePlaybackStream {
            state: self.state.clone(),
            stopped: false,
        }))
    }
}

impl PipeWireGraph for FakeAudioIo {
    fn list_output_ports(&self) -> Result<Vec<String>, String> {
        Ok(self.state.lock().unwrap().output_ports.clone())
    }

    fn list_input_ports(&self) -> Result<Vec<String>, String> {
        Ok(self.state.lock().unwrap().input_ports.clone())
    }

    fn list_links(&self) -> Result<HashSet<(String, String)>, String> {
        Ok(self.state.lock().unwrap().links.clone())
    }

    fn connect_link(&self, src: &str, dst: &str) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .links
            .insert((src.to_string(), dst.to_string()));
        Ok(())
    }

    fn disconnect_link(&self, src: &str, dst: &str) -> Result<(), String> {
        self.state
            .lock()
            .unwrap()
            .links
            .remove(&(src.to_string(), dst.to_string()));
        Ok(())
    }
}

impl AudioSinkControl for FakeAudioIo {
    fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String> {
        Ok(self.state.lock().unwrap().sinks.clone())
    }

    fn query_default_sink(&self) -> Option<String> {
        self.state.lock().unwrap().default_sink.clone()
    }

    fn set_default_sink(&self, sink_name: &str) -> Result<(), String> {
        let target = sink_name.trim();
        if target.is_empty() {
            return Err("empty sink name".to_string());
        }
        let mut st = self.state.lock().unwrap();
        st.default_sink = Some(target.to_string());
        for s in &mut st.sinks {
            s.is_default = s.name == target;
        }
        Ok(())
    }
}

impl InstrumentAudio for FakeAudioIo {
    fn query_bias_audio(&self) -> InstrumentAudioState {
        let mut st = self.state.lock().unwrap();
        st.query_bias_audio_calls += 1;
        st.bias_audio_state
    }

    fn set_stream_volume(&self, id: u32, pct: f64) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        let clamped = clamp_instrument_pct(pct);
        st.volume_calls.push((id, clamped));
        if let Some(err) = st.fail_next_set_volume.take() {
            return Err(err);
        }
        if let InstrumentAudioState::Available {
            id: cur_id,
            ref mut volume,
        } = st.bias_audio_state
            && cur_id == id
        {
            volume.percent = clamped;
            return Ok(());
        }
        Err(format!("stream {id} not found"))
    }

    fn set_stream_mute(&self, id: u32, muted: bool) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.mute_calls.push((id, muted));
        if let Some(err) = st.fail_next_set_mute.take() {
            return Err(err);
        }
        if let InstrumentAudioState::Available {
            id: cur_id,
            ref mut volume,
        } = st.bias_audio_state
            && cur_id == id
        {
            volume.muted = muted;
            return Ok(());
        }
        Err(format!("stream {id} not found"))
    }

    fn is_bias_process_running(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.bias_process_running.unwrap_or_else(|| {
            matches!(st.bias_audio_state, InstrumentAudioState::Available { .. })
        })
    }
}
