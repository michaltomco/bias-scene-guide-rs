use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use super::*;
use crate::bias_library::{find_bias_process_id, is_bias_process_running};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use windows::Win32::Media::Audio::{
    IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::Interface;

const WINDOWS_ROUTING_UNSUPPORTED: &str =
    "Switch audio output devices in Windows Sound settings or BIAS FX 2 Audio Settings.";

fn ensure_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn with_bias_session_volume<T>(
    f: impl FnOnce(u32, &ISimpleAudioVolume) -> Result<T, String>,
) -> Result<T, String> {
    let target_pid =
        find_bias_process_id().ok_or_else(|| "BIAS FX 2 is not running".to_string())?;
    ensure_com();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| e.to_string())?;
        let manager: IAudioSessionManager2 = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        let sessions = manager.GetSessionEnumerator().map_err(|e| e.to_string())?;
        let count = sessions.GetCount().map_err(|e| e.to_string())?;
        for i in 0..count {
            let Ok(ctrl) = sessions.GetSession(i) else {
                continue;
            };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = ctrl2.GetProcessId() else {
                continue;
            };
            if pid == target_pid
                && let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>()
            {
                return f(pid, &vol);
            }
        }
    }
    Err("Unavailable (ASIO mode or no active WASAPI session)".to_string())
}

#[derive(Clone, Default)]
pub struct WindowsAudioIo;

impl WindowsAudioIo {
    pub fn new() -> Self {
        Self
    }
}

pub fn list_windows_output_devices() -> Vec<AudioSinkInfo> {
    let host = cpal::default_host();
    let default_name = host
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let Ok(devs) = host.output_devices() else {
        return Vec::new();
    };
    devs.enumerate()
        .filter_map(|(idx, d)| {
            let name = d.name().ok()?;
            let is_focusrite = is_focusrite_name(&name);
            let is_default = !default_name.is_empty() && name == default_name;
            Some(AudioSinkInfo {
                index: idx as u32,
                description: name.clone(),
                name,
                is_focusrite,
                is_default,
            })
        })
        .collect()
}

fn pick_input_device(override_port: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    let pref = override_port.trim().to_ascii_lowercase();
    if let Ok(devs) = host.input_devices() {
        let list: Vec<cpal::Device> = devs.collect();
        if !pref.is_empty()
            && let Some(d) = list.iter().find(|d| {
                d.name()
                    .map(|n| n.to_ascii_lowercase().contains(&pref))
                    .unwrap_or(false)
            })
        {
            return Ok(d.clone());
        }
        if let Some(d) = list
            .iter()
            .find(|d| d.name().map(|n| is_focusrite_name(&n)).unwrap_or(false))
        {
            return Ok(d.clone());
        }
    }
    host.default_input_device()
        .ok_or_else(|| "No Windows audio input device found".to_string())
}

enum PlaybackCmd {
    Stop,
}

struct CpalPlaybackStream {
    ring: Arc<Mutex<VecDeque<f32>>>,
    cmd_tx: mpsc::Sender<PlaybackCmd>,
    stopped: bool,
}

impl PlaybackStream for CpalPlaybackStream {
    fn write_frames(&mut self, interleaved_stereo: &[f32]) -> Result<(), String> {
        if self.stopped {
            return Ok(());
        }
        let max_samples = SAMPLE_RATE as usize * 2; // 0.5s cap
        let mut g = self
            .ring
            .lock()
            .map_err(|_| "playback ring poisoned".to_string())?;
        while g.len() > max_samples && !self.stopped {
            drop(g);
            thread::sleep(Duration::from_millis(2));
            g = self
                .ring
                .lock()
                .map_err(|_| "playback ring poisoned".to_string())?;
        }
        g.extend(interleaved_stereo.iter().copied());
        Ok(())
    }

    fn finish(&mut self) {
        if self.stopped {
            return;
        }
        for _ in 0..100 {
            let empty = self.ring.lock().map(|g| g.is_empty()).unwrap_or(true);
            if empty {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.stop();
    }

    fn stop(&mut self) {
        self.stopped = true;
        let _ = self.cmd_tx.send(PlaybackCmd::Stop);
        if let Ok(mut g) = self.ring.lock() {
            g.clear();
        }
    }
}

impl Drop for CpalPlaybackStream {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AudioPlayback for WindowsAudioIo {
    fn open_playback(
        &self,
        _chunk_frames: usize,
        _profile: PlaybackProfile,
    ) -> Result<Box<dyn PlaybackStream>, String> {
        let ring = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(
            SAMPLE_RATE as usize,
        )));
        let ring_thread = ring.clone();
        let (cmd_tx, cmd_rx) = mpsc::channel::<PlaybackCmd>();
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();

        thread::spawn(move || {
            let host = cpal::default_host();
            let Some(device) = host.default_output_device() else {
                let _ = init_tx.send(Err("No Windows audio output device found".to_string()));
                return;
            };
            let supported = match device.default_output_config() {
                Ok(c) => c,
                Err(e) => {
                    let _ = init_tx.send(Err(format!("WASAPI output config error: {e}")));
                    return;
                }
            };
            let out_ch = supported.channels() as usize;
            let out_sr = supported.sample_rate().0 as f64;
            let ratio = SAMPLE_RATE as f64 / out_sr.max(1.0);
            let ring_cb = ring_thread;
            let mut src_pos: f64 = 0.0;
            let mut cur_l = 0.0f32;
            let mut cur_r = 0.0f32;
            let mut next_l = 0.0f32;
            let mut next_r = 0.0f32;
            let mut have_pair = false;

            let config: cpal::StreamConfig = supported.into();
            let stream = match device.build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    let Ok(mut g) = ring_cb.lock() else {
                        data.fill(0.0);
                        return;
                    };
                    for frame in data.chunks_mut(out_ch.max(1)) {
                        if !have_pair {
                            if g.len() >= 4 {
                                cur_l = g.pop_front().unwrap_or(0.0);
                                cur_r = g.pop_front().unwrap_or(0.0);
                                next_l = g.pop_front().unwrap_or(cur_l);
                                next_r = g.pop_front().unwrap_or(cur_r);
                                have_pair = true;
                            } else {
                                frame.fill(0.0);
                                continue;
                            }
                        }
                        let frac = src_pos as f32;
                        let l = cur_l + (next_l - cur_l) * frac;
                        let r = cur_r + (next_r - cur_r) * frac;
                        if out_ch == 1 {
                            frame[0] = 0.5 * (l + r);
                        } else {
                            frame[0] = l;
                            frame[1] = r;
                            for extra in &mut frame[2..] {
                                *extra = 0.0;
                            }
                        }
                        src_pos += ratio;
                        while src_pos >= 1.0 {
                            src_pos -= 1.0;
                            cur_l = next_l;
                            cur_r = next_r;
                            if g.len() >= 2 {
                                next_l = g.pop_front().unwrap_or(0.0);
                                next_r = g.pop_front().unwrap_or(0.0);
                            } else {
                                have_pair = false;
                                src_pos = 0.0;
                                break;
                            }
                        }
                    }
                },
                |err| eprintln!("[wasapi-out] stream error: {err}"),
                None,
            ) {
                Ok(s) => s,
                Err(e) => {
                    let _ = init_tx.send(Err(format!("failed to build WASAPI output stream: {e}")));
                    return;
                }
            };
            if let Err(e) = stream.play() {
                let _ = init_tx.send(Err(format!("failed to start WASAPI output stream: {e}")));
                return;
            }
            let _ = init_tx.send(Ok(()));
            let _ = cmd_rx.recv();
            let _ = stream.pause();
        });

        init_rx
            .recv()
            .map_err(|_| "WASAPI output thread exited during init".to_string())??;

        Ok(Box::new(CpalPlaybackStream {
            ring,
            cmd_tx,
            stopped: false,
        }))
    }
}

struct ChannelCaptureStream {
    rx: mpsc::Receiver<CaptureEvent>,
    stopped: Arc<AtomicBool>,
    stop_fn: Arc<dyn Fn() + Send + Sync>,
}

impl CaptureStream for ChannelCaptureStream {
    fn next_event(&mut self) -> CaptureEvent {
        self.rx.recv().unwrap_or(CaptureEvent::Eof)
    }

    fn stop_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.stop_fn.clone()
    }

    fn stop(&mut self) {
        (self.stop_fn)();
    }
}

impl Drop for ChannelCaptureStream {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

fn spawn_cpal_mono_capture(
    override_port: String,
    chunk_frames: usize,
) -> Result<Box<dyn CaptureStream>, String> {
    let device = pick_input_device(&override_port)?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("WASAPI input config error: {e}"))?;
    let in_ch = supported.channels() as usize;
    let in_sr = supported.sample_rate().0 as f64;
    let config: cpal::StreamConfig = supported.into();

    let (tx, rx) = mpsc::channel::<CaptureEvent>();
    let stopped = Arc::new(AtomicBool::new(false));
    let stopped_fn = stopped.clone();
    let stop_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        stopped_fn.store(true, Ordering::Release);
    });

    let stopped_thread = stopped.clone();
    thread::spawn(move || {
        let chunk = chunk_frames.max(64);
        let mut acc = Vec::with_capacity(chunk);
        let mut src_pos = 0.0f64;
        let step = in_sr / SAMPLE_RATE as f64;
        let mut last_sample = 0.0f32;
        let tx_cb = tx.clone();
        let stopped_cb = stopped_thread.clone();

        let stream_res = device.build_input_stream(
            &config,
            move |data: &[f32], _| {
                if stopped_cb.load(Ordering::Acquire) {
                    return;
                }
                for frame in data.chunks(in_ch.max(1)) {
                    let s = frame[0];
                    while src_pos <= 1.0 {
                        let frac = src_pos.clamp(0.0, 1.0) as f32;
                        acc.push(last_sample + (s - last_sample) * frac);
                        if acc.len() >= chunk {
                            let out: Arc<[f32]> = Arc::from(acc.as_slice());
                            acc.clear();
                            if tx_cb.send(CaptureEvent::Frames(out)).is_err() {
                                stopped_cb.store(true, Ordering::Release);
                                return;
                            }
                        }
                        src_pos += step;
                    }
                    src_pos -= 1.0;
                    last_sample = s;
                }
            },
            {
                let tx_e = tx.clone();
                let stopped_e = stopped_thread.clone();
                move |err| {
                    stopped_e.store(true, Ordering::Release);
                    let _ = tx_e.send(CaptureEvent::PortLost(err.to_string()));
                }
            },
            None,
        );

        match stream_res {
            Ok(stream) => {
                if let Err(e) = stream.play() {
                    let _ = tx.send(CaptureEvent::PortLost(e.to_string()));
                    return;
                }
                while !stopped_thread.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(20));
                }
                let _ = stream.pause();
                let _ = tx.send(CaptureEvent::Eof);
            }
            Err(e) => {
                let _ = tx.send(CaptureEvent::PortLost(e.to_string()));
            }
        }
    });

    Ok(Box::new(ChannelCaptureStream {
        rx,
        stopped,
        stop_fn,
    }))
}

struct SendAudioClient(windows::Win32::Media::Audio::IAudioClient);
// SAFETY: Both the capture thread and Windows MTA completion threadpool
// initialize COM with COINIT_MULTITHREADED, so MTA interface pointers can
// safely move across threads.
unsafe impl Send for SendAudioClient {}

type LoopbackActivationResult = Result<SendAudioClient, String>;
type LoopbackActivationSlot = Arc<(Mutex<Option<LoopbackActivationResult>>, std::sync::Condvar)>;

#[windows::core::implement(windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler)]
struct LoopbackHandler {
    done: LoopbackActivationSlot,
}

impl windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler_Impl
    for LoopbackHandler_Impl
{
    fn ActivateCompleted(
        &self,
        activateoperation: Option<
            &windows::Win32::Media::Audio::IActivateAudioInterfaceAsyncOperation,
        >,
    ) -> windows::core::Result<()> {
        use windows::Win32::Media::Audio::IAudioClient;
        use windows::core::Interface;
        let res = (|| {
            let op = activateoperation.ok_or_else(|| "missing activation operation".to_string())?;
            let mut hr = windows::core::HRESULT(0);
            let mut unk = None;
            unsafe { op.GetActivateResult(&mut hr, &mut unk) }.map_err(|e| e.to_string())?;
            if hr.is_err() {
                return Err(format!("WASAPI loopback activate failed: {hr:?}"));
            }
            let obj = unk.ok_or_else(|| "missing IUnknown audio client".to_string())?;
            obj.cast::<IAudioClient>()
                .map(SendAudioClient)
                .map_err(|e| e.to_string())
        })();
        let (lk, cv) = &*self.done;
        if let Ok(mut g) = lk.lock() {
            *g = Some(res);
            cv.notify_all();
        }
        Ok(())
    }
}

fn spawn_wasapi_process_loopback(chunk_frames: usize) -> Result<Box<dyn CaptureStream>, String> {
    let target_pid =
        find_bias_process_id().ok_or_else(|| "BIAS FX 2 is not running".to_string())?;
    let (tx, rx) = mpsc::channel::<CaptureEvent>();
    let stopped = Arc::new(AtomicBool::new(false));
    let stopped_fn = stopped.clone();
    let stop_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        stopped_fn.store(true, Ordering::Release);
    });
    let stopped_thread = stopped.clone();

    thread::spawn(move || {
        use windows::Win32::Media::Audio::{
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
            AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
            ActivateAudioInterfaceAsync, IActivateAudioInterfaceCompletionHandler,
            IAudioCaptureClient, IAudioClient, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
        };
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        use windows::Win32::System::Variant::VT_BLOB;
        use windows::core::Interface;

        const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }

        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: target_pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };

        #[repr(C)]
        struct RawBlobPropVariant {
            vt: u16,
            reserved1: u16,
            reserved2: u16,
            reserved3: u16,
            cb_size: u32,
            pad: u32,
            p_blob_data: *mut u8,
        }
        let raw_pv = RawBlobPropVariant {
            vt: VT_BLOB.0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pad: 0,
            p_blob_data: &mut params as *mut _ as *mut u8,
        };

        let done: LoopbackActivationSlot = Arc::new((Mutex::new(None), std::sync::Condvar::new()));
        let handler: IActivateAudioInterfaceCompletionHandler =
            LoopbackHandler { done: done.clone() }.into();

        // Passing a stack-backed `VT_BLOB` avoids `PropVariantClear` on stack memory;
        // `params` and `raw_pv` remain live through the async activation wait below.
        let activate_res = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some((&raw_pv as *const RawBlobPropVariant).cast()),
                &handler,
            )
        };
        if let Err(e) = activate_res {
            let _ = tx.send(CaptureEvent::PortLost(format!(
                "WASAPI loopback unavailable: {e}"
            )));
            return;
        }

        let client = {
            let (lk, cv) = &*done;
            let g = lk.lock().unwrap();
            let (mut g, _) = cv
                .wait_timeout_while(g, Duration::from_secs(3), |opt| opt.is_none())
                .unwrap();
            match g.take() {
                Some(Ok(SendAudioClient(c))) => c,
                Some(Err(e)) => {
                    let _ = tx.send(CaptureEvent::PortLost(e));
                    return;
                }
                None => {
                    let _ = tx.send(CaptureEvent::PortLost(
                        "WASAPI loopback activation timed out".to_string(),
                    ));
                    return;
                }
            }
        };

        let wfx = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: 2,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 2 * 4,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if let Err(e) = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                200_000, // 20 ms
                0,
                &wfx,
                None,
            )
        } {
            let _ = tx.send(CaptureEvent::PortLost(format!(
                "WASAPI loopback init failed: {e}"
            )));
            return;
        }
        let capture: IAudioCaptureClient = match unsafe { client.GetService() } {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(CaptureEvent::PortLost(format!(
                    "WASAPI capture client failed: {e}"
                )));
                return;
            }
        };
        if let Err(e) = unsafe { client.Start() } {
            let _ = tx.send(CaptureEvent::PortLost(format!(
                "WASAPI loopback start failed: {e}"
            )));
            return;
        }

        let chunk_samples = chunk_frames.max(64) * 2;
        let mut acc: Vec<f32> = Vec::with_capacity(chunk_samples);
        while !stopped_thread.load(Ordering::Acquire) {
            if find_bias_process_id() != Some(target_pid) {
                let _ = tx.send(CaptureEvent::PortLost(
                    "BIAS FX 2 process exited".to_string(),
                ));
                break;
            }
            let mut had_data = false;
            loop {
                let Ok(packet_frames) = (unsafe { capture.GetNextPacketSize() }) else {
                    break;
                };
                if packet_frames == 0 {
                    break;
                }
                let mut buf_ptr: *mut u8 = std::ptr::null_mut();
                let mut frames_avail: u32 = 0;
                let mut pkt_flags: u32 = 0;
                if unsafe {
                    capture.GetBuffer(&mut buf_ptr, &mut frames_avail, &mut pkt_flags, None, None)
                }
                .is_err()
                {
                    break;
                }
                had_data = true;
                let total = frames_avail as usize * 2;
                if (pkt_flags & 0x2) != 0 || buf_ptr.is_null() {
                    // AUDCLNT_BUFFERFLAGS_SILENT
                    acc.resize(acc.len() + total, 0.0);
                } else {
                    let samples =
                        unsafe { std::slice::from_raw_parts(buf_ptr as *const f32, total) };
                    acc.extend_from_slice(samples);
                }
                let _ = unsafe { capture.ReleaseBuffer(frames_avail) };
                while acc.len() >= chunk_samples {
                    let out: Arc<[f32]> = Arc::from(&acc[..chunk_samples]);
                    acc.drain(..chunk_samples);
                    if tx.send(CaptureEvent::Frames(out)).is_err() {
                        stopped_thread.store(true, Ordering::Release);
                        break;
                    }
                }
            }
            if !had_data {
                thread::sleep(Duration::from_millis(5));
            }
        }
        unsafe {
            let _ = client.Stop();
        }
        let _ = tx.send(CaptureEvent::Eof);
    });

    Ok(Box::new(ChannelCaptureStream {
        rx,
        stopped,
        stop_fn,
    }))
}

impl AudioCapture for WindowsAudioIo {
    fn open_capture(
        &self,
        source: CaptureSource,
        chunk_frames: usize,
    ) -> Result<Box<dyn CaptureStream>, String> {
        match source {
            CaptureSource::DryDiMono { override_port } => {
                spawn_cpal_mono_capture(override_port, chunk_frames)
            }
            CaptureSource::WetBiasStereo => spawn_wasapi_process_loopback(chunk_frames),
        }
    }

    fn probe_bias_ports(&self) -> BiasPortStatus {
        match self.query_bias_audio() {
            InstrumentAudioState::Available { .. } => BiasPortStatus::Ready {
                out_1: "WASAPI Loopback L".to_string(),
                out_2: "WASAPI Loopback R".to_string(),
            },
            InstrumentAudioState::Unavailable => BiasPortStatus::Unavailable,
        }
    }
}

impl PipeWireGraph for WindowsAudioIo {
    fn supports_link_routing(&self) -> bool {
        false
    }

    fn list_output_ports(&self) -> Result<Vec<String>, String> {
        Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
    }

    fn list_input_ports(&self) -> Result<Vec<String>, String> {
        Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
    }

    fn list_links(&self) -> Result<HashSet<(String, String)>, String> {
        Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
    }

    fn connect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
        Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
    }

    fn disconnect_link(&self, _src: &str, _dst: &str) -> Result<(), String> {
        Err(WINDOWS_ROUTING_UNSUPPORTED.to_string())
    }
}

impl AudioSinkControl for WindowsAudioIo {
    fn list_sinks(&self) -> Result<Vec<AudioSinkInfo>, String> {
        Ok(list_windows_output_devices())
    }

    fn query_default_sink(&self) -> Option<String> {
        list_windows_output_devices()
            .into_iter()
            .find(|s| s.is_default)
            .map(|s| s.name)
    }

    fn set_default_sink(&self, _sink_name: &str) -> Result<(), String> {
        Err("Switching default Windows audio output from Maple is not supported yet; use Windows Sound settings.".to_string())
    }
}

impl InstrumentAudio for WindowsAudioIo {
    fn query_bias_audio(&self) -> InstrumentAudioState {
        with_bias_session_volume(|pid, vol| unsafe {
            let level = vol.GetMasterVolume().map_err(|e| e.to_string())?;
            let muted = vol.GetMute().map_err(|e| e.to_string())?.as_bool();
            let percent = clamp_instrument_pct((level.clamp(0.0, 1.0) as f64 * 100.0).round());
            Ok(InstrumentAudioState::Available {
                id: pid,
                volume: InstrumentVolume { percent, muted },
            })
        })
        .unwrap_or(InstrumentAudioState::Unavailable)
    }

    fn set_stream_volume(&self, _id: u32, pct: f64) -> Result<(), String> {
        let level = (clamp_instrument_pct(pct) / 100.0).clamp(0.0, 1.0) as f32;
        with_bias_session_volume(|_, vol| unsafe {
            vol.SetMasterVolume(level, std::ptr::null())
                .map_err(|e| e.to_string())
        })
    }

    fn set_stream_mute(&self, _id: u32, muted: bool) -> Result<(), String> {
        with_bias_session_volume(|_, vol| unsafe {
            vol.SetMute(muted, std::ptr::null())
                .map_err(|e| e.to_string())
        })
    }

    fn is_bias_process_running(&self) -> bool {
        is_bias_process_running()
    }
}
