use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub const INPUT_SR: f64 = 48_000.0;
pub const DECIM: usize = 2;
pub const WORK_SR: f64 = INPUT_SR / DECIM as f64;
pub const HOP_48K: usize = 768; // 16 ms at 48 kHz
pub const HOP_24K: usize = HOP_48K / DECIM; // 384 samples
pub const WIN_24K: usize = 2048; // 85.33 ms analysis buffer at 24 kHz
pub const YIN_W: usize = 1024;
pub const TAU_MIN: usize = 20; // ~1200 Hz
pub const TAU_MAX: usize = 880; // ~27.27 Hz (YIN_W + TAU_MAX = 1904 <= WIN_24K)

pub const DEFAULT_A4_HZ: f64 = 440.0;
pub const MIN_A4_HZ: f64 = 430.0;
pub const MAX_A4_HZ: f64 = 450.0;

const HOLD_FRAMES: u32 = 94; // ~1.5 s at 16 ms/hop
const GATE_OPEN_RMS_DB: f64 = -54.0;
const GATE_OPEN_PEAK_DB: f64 = -46.0;
const GATE_CLOSE_RMS_DB: f64 = -60.0;
const GATE_CLOSE_PEAK_DB: f64 = -52.0;

const YIN_THRESHOLD: f64 = 0.15;
const YIN_FALLBACK_THRESHOLD: f64 = 0.24;
const MIN_VALID_FREQ: f64 = 27.0;
const MAX_VALID_FREQ: f64 = 1250.0;

const NOTE_NAMES: [&str; 12] = [
    "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
];

static TUNER_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotePitch {
    pub freq_hz: f64,
    pub midi: i32,
    pub note_name: &'static str,
    pub octave: i32,
    pub cents: f64,
}

pub fn freq_to_note(freq_hz: f64, a4_hz: f64) -> NotePitch {
    let ref_hz = a4_hz.clamp(MIN_A4_HZ, MAX_A4_HZ);
    let safe_freq = freq_hz.max(1.0);
    let midi_float = 69.0 + 12.0 * (safe_freq / ref_hz).log2();
    let midi = midi_float.round() as i32;
    let cents = (midi_float - midi as f64) * 100.0;
    let note_name = NOTE_NAMES[midi.rem_euclid(12) as usize];
    let octave = midi.div_euclid(12) - 1;
    NotePitch {
        freq_hz: safe_freq,
        midi,
        note_name,
        octave,
        cents,
    }
}

pub fn midi_to_freq(midi_float: f64, a4_hz: f64) -> f64 {
    let ref_hz = a4_hz.clamp(MIN_A4_HZ, MAX_A4_HZ);
    ref_hz * 2.0f64.powf((midi_float - 69.0) / 12.0)
}

#[derive(Clone, Debug)]
pub enum TunerUpdate {
    Reading {
        pitch: Option<NotePitch>,
        active: bool,
        level: f32,
    },
    Error(String),
}

struct TunerInner {
    stop_flag: Option<Arc<AtomicBool>>,
    child_pid: Option<u32>,
}

#[derive(Clone)]
pub struct TunerEngine {
    inner: Arc<Mutex<TunerInner>>,
    a4_bits: Arc<AtomicU32>,
}

impl TunerEngine {
    pub fn new(a4_hz: f64) -> Self {
        let clamped = a4_hz.clamp(MIN_A4_HZ, MAX_A4_HZ) as f32;
        Self {
            inner: Arc::new(Mutex::new(TunerInner {
                stop_flag: None,
                child_pid: None,
            })),
            a4_bits: Arc::new(AtomicU32::new(clamped.to_bits())),
        }
    }

    pub fn set_a4_hz(&self, hz: f64) {
        let clamped = hz.clamp(MIN_A4_HZ, MAX_A4_HZ) as f32;
        self.a4_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn stop(&self) {
        let (flag, pid) = {
            let mut inner = self.inner.lock().unwrap();
            (inner.stop_flag.take(), inner.child_pid.take())
        };
        if let Some(f) = flag {
            f.store(true, Ordering::Release);
        }
        if let Some(p) = pid {
            unsafe {
                libc::kill(p as i32, libc::SIGTERM);
            }
        }
    }

    pub fn start(&self, override_port: String, emit: impl Fn(TunerUpdate) + Send + 'static) {
        self.stop();
        let stop_flag = Arc::new(AtomicBool::new(false));
        {
            let mut inner = self.inner.lock().unwrap();
            inner.stop_flag = Some(stop_flag.clone());
            inner.child_pid = None;
        }
        let inner_ref = self.inner.clone();
        let a4_bits = self.a4_bits.clone();

        thread::spawn(move || {
            let mut rec_proc: Option<Child> = None;
            let mut linked: Option<(String, String)> = None;

            let res: Result<(), String> = (|| {
                let di_port = crate::rec_engine::find_di_input_port(&override_port)?;
                if stop_flag.load(Ordering::Acquire) {
                    return Ok(());
                }
                let seq = TUNER_SEQ.fetch_add(1, Ordering::Relaxed);
                let node_name = format!("bias_tuner_{}_{}", std::process::id(), seq);

                let mut cmd = Command::new("pw-cat");
                cmd.args([
                    "--record",
                    "--raw",
                    "--format=f32",
                    &format!("--rate={}", INPUT_SR as u32),
                    "--channels=1",
                    "--latency=16ms",
                    "-P",
                    &format!(
                        "node.name={} stream.capture.sink=false node.autoconnect=false",
                        node_name
                    ),
                    "-",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
                unsafe {
                    cmd.pre_exec(|| {
                        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                        Ok(())
                    });
                }

                let mut child = cmd
                    .spawn()
                    .map_err(|e| format!("failed to spawn pw-cat: {}", e))?;
                let child_pid = child.id();
                {
                    let mut inner = inner_ref.lock().unwrap();
                    if stop_flag.load(Ordering::Acquire) {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Ok(());
                    }
                    inner.child_pid = Some(child_pid);
                }

                let mut stdout = child
                    .stdout
                    .take()
                    .ok_or_else(|| "pw-cat stdout unavailable".to_string())?;
                rec_proc = Some(child);

                let prefix = format!("{}:", node_name);
                let mut in_port: Option<String> = None;
                for _ in 0..60 {
                    if stop_flag.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if let Ok(out) = Command::new("pw-link").arg("-i").output() {
                        let text = String::from_utf8_lossy(&out.stdout);
                        if let Some(m) =
                            text.lines().map(str::trim).find(|p| p.starts_with(&prefix))
                        {
                            in_port = Some(m.to_string());
                            break;
                        }
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                if stop_flag.load(Ordering::Acquire) {
                    return Ok(());
                }
                let in_port =
                    in_port.ok_or_else(|| "Timed out waiting for PipeWire tuner port.".to_string())?;

                let status = Command::new("pw-link")
                    .args([&di_port, &in_port])
                    .status()
                    .map_err(|e| format!("failed to run pw-link: {}", e))?;
                if !status.success() {
                    return Err(format!("pw-link {} {} failed", di_port, in_port));
                }
                linked = Some((di_port.clone(), in_port.clone()));

                let mut filter = DiFilter::new(INPUT_SR, 1600.0);
                let mut tracker = PitchTracker::new();
                let mut win = vec![0.0f32; WIN_24K];
                let mut hop_raw = vec![0u8; HOP_48K * 4];
                let mut hop_dc = vec![0.0f32; HOP_48K];
                let mut hop_dec = vec![0.0f32; HOP_24K];
                let mut decim_phase = 0usize;
                let mut filled = 0usize;
                let mut hop_count = 0u64;

                while !stop_flag.load(Ordering::Acquire) {
                    if stdout.read_exact(&mut hop_raw).is_err() {
                        break;
                    }
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    let mut dec_idx = 0usize;
                    for i in 0..HOP_48K {
                        let b = i * 4;
                        let s = f32::from_le_bytes([
                            hop_raw[b],
                            hop_raw[b + 1],
                            hop_raw[b + 2],
                            hop_raw[b + 3],
                        ]);
                        let (dc, lp) = filter.process_sample(s);
                        hop_dc[i] = dc;
                        if decim_phase == 0 && dec_idx < HOP_24K {
                            hop_dec[dec_idx] = lp;
                            dec_idx += 1;
                        }
                        decim_phase = (decim_phase + 1) % DECIM;
                    }

                    // Shift rolling 24 kHz analysis buffer and append new decimated hop
                    win.copy_within(HOP_24K.., 0);
                    win[WIN_24K - HOP_24K..].copy_from_slice(&hop_dec);
                    filled = (filled + HOP_24K).min(WIN_24K);

                    let a4_hz = (f32::from_bits(a4_bits.load(Ordering::Relaxed)) as f64)
                        .clamp(MIN_A4_HZ, MAX_A4_HZ);
                    let yin_est = if filled >= WIN_24K {
                        detect_pitch_yin(&win, WORK_SR)
                    } else {
                        None
                    };
                    let update = tracker.update(&hop_dc, yin_est, a4_hz);
                    hop_count = hop_count.wrapping_add(1);
                    if hop_count % 2 == 0 {
                        emit(update);
                    }
                }
                Ok(())
            })();

            // Guaranteed cleanup
            {
                let mut inner = inner_ref.lock().unwrap();
                inner.child_pid = None;
                if let Some(ref f) = inner.stop_flag {
                    if Arc::ptr_eq(f, &stop_flag) {
                        inner.stop_flag = None;
                    }
                }
            }
            if let Some((src, dst)) = linked {
                let _ = Command::new("pw-link").args(["-d", &src, &dst]).status();
            }
            if let Some(mut child) = rec_proc {
                let _ = child.kill();
                let _ = child.wait();
            }
            if let Err(err) = res {
                if !stop_flag.load(Ordering::Acquire) {
                    emit(TunerUpdate::Error(err));
                }
            }
        });
    }
}

/// 1st-order DC blocker (~11.5 Hz cutoff at 48 kHz) followed by a 2nd-order
/// Butterworth low-pass biquad (anti-aliasing before 2x decimation).
struct DiFilter {
    dc_prev_x: f64,
    dc_prev_y: f64,
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl DiFilter {
    fn new(fs: f64, fc: f64) -> Self {
        let w0 = 2.0 * PI * fc / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        Self {
            dc_prev_x: 0.0,
            dc_prev_y: 0.0,
            b0: ((1.0 - cos_w0) * 0.5) / a0,
            b1: (1.0 - cos_w0) / a0,
            b2: ((1.0 - cos_w0) * 0.5) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn process_sample(&mut self, sample: f32) -> (f32, f32) {
        let x = if sample.is_finite() { sample as f64 } else { 0.0 };
        let dc = x - self.dc_prev_x + 0.9985 * self.dc_prev_y;
        self.dc_prev_x = x;
        self.dc_prev_y = dc;

        let y = self.b0 * dc + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = dc;
        self.y2 = self.y1;
        self.y1 = y;

        (dc as f32, y as f32)
    }
}

/// YIN fundamental pitch estimator with weak-fundamental bass octave guard
/// and parabolic interpolation. Returns `(freq_hz, confidence)`.
pub fn detect_pitch_yin(buf: &[f32], sr: f64) -> Option<(f64, f64)> {
    if buf.len() < YIN_W + TAU_MAX {
        return None;
    }

    let mut diff = [0.0f64; TAU_MAX + 1];
    for tau in 1..=TAU_MAX {
        let mut sum = 0.0f64;
        for j in 0..YIN_W {
            let d = buf[j] as f64 - buf[j + tau] as f64;
            sum += d * d;
        }
        diff[tau] = sum;
    }

    let mut cmndf = [1.0f64; TAU_MAX + 1];
    let mut running_sum = 0.0f64;
    for tau in 1..=TAU_MAX {
        running_sum += diff[tau];
        cmndf[tau] = if running_sum > 1e-12 {
            diff[tau] * tau as f64 / running_sum
        } else {
            1.0
        };
    }

    let mut tau_opt: Option<usize> = None;
    let mut t = TAU_MIN;
    while t <= TAU_MAX {
        if cmndf[t] < YIN_THRESHOLD {
            while t + 1 <= TAU_MAX && cmndf[t + 1] < cmndf[t] {
                t += 1;
            }
            tau_opt = Some(t);
            break;
        }
        t += 1;
    }

    let mut tau = match tau_opt {
        Some(v) => v,
        None => {
            let mut best_t = TAU_MIN;
            let mut best_v = cmndf[TAU_MIN];
            for k in (TAU_MIN + 1)..=TAU_MAX {
                if cmndf[k] < best_v {
                    best_v = cmndf[k];
                    best_t = k;
                }
            }
            if best_v < YIN_FALLBACK_THRESHOLD {
                best_t
            } else {
                return None;
            }
        }
    };

    // Weak-fundamental bass guard: if a subharmonic at ~2*tau is dramatically
    // cleaner than tau, prefer the true fundamental.
    if cmndf[tau] > 0.06 {
        let lo = (2 * tau).saturating_sub(3).max(TAU_MIN);
        let hi = (2 * tau + 3).min(TAU_MAX);
        if lo <= hi {
            let mut best2 = lo;
            let mut best2_v = cmndf[lo];
            for k in (lo + 1)..=hi {
                if cmndf[k] < best2_v {
                    best2_v = cmndf[k];
                    best2 = k;
                }
            }
            if best2_v < 0.045 && best2_v < cmndf[tau] * 0.45 {
                while best2 + 1 <= TAU_MAX && cmndf[best2 + 1] < cmndf[best2] {
                    best2 += 1;
                }
                tau = best2;
            }
        }
    }

    let refined_tau = if tau > 1 && tau < TAU_MAX {
        let y_prev = cmndf[tau - 1];
        let y_cur = cmndf[tau];
        let y_next = cmndf[tau + 1];
        let denom = y_prev - 2.0 * y_cur + y_next;
        if denom.abs() > 1e-12 {
            tau as f64 + (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5)
        } else {
            tau as f64
        }
    } else {
        tau as f64
    };

    if refined_tau <= 0.0 {
        return None;
    }
    let freq = sr / refined_tau;
    if !(MIN_VALID_FREQ..=MAX_VALID_FREQ).contains(&freq) {
        return None;
    }
    let confidence = (1.0 - cmndf[tau]).clamp(0.0, 1.0);
    Some((freq, confidence))
}

fn median3(a: f64, b: f64, c: f64) -> f64 {
    if a > b {
        if b > c {
            b
        } else if a > c {
            c
        } else {
            a
        }
    } else if a > c {
        a
    } else if b > c {
        c
    } else {
        b
    }
}

/// Hysteresis noise gate, median-of-3 pre-filter, transient rejection,
/// exponential smoothing, and 1.5 s hold decay.
pub struct PitchTracker {
    gate_open: bool,
    level: f32,
    median_ring: [f64; 3],
    median_len: usize,
    median_idx: usize,
    smoothed_midi: Option<f64>,
    pending_midi: Option<f64>,
    last_freq_hz: Option<f64>,
    frames_since_lock: u32,
}

impl Default for PitchTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl PitchTracker {
    pub fn new() -> Self {
        Self {
            gate_open: false,
            level: 0.0,
            median_ring: [0.0; 3],
            median_len: 0,
            median_idx: 0,
            smoothed_midi: None,
            pending_midi: None,
            last_freq_hz: None,
            frames_since_lock: HOLD_FRAMES + 1,
        }
    }

    pub fn update(&mut self, hop_dc: &[f32], yin_est: Option<(f64, f64)>, a4_hz: f64) -> TunerUpdate {
        let mut sq_sum = 0.0f64;
        let mut peak = 0.0f64;
        for &s in hop_dc {
            let d = s as f64;
            sq_sum += d * d;
            let a = d.abs();
            if a > peak {
                peak = a;
            }
        }
        let rms = if !hop_dc.is_empty() {
            (sq_sum / hop_dc.len() as f64).sqrt()
        } else {
            0.0
        };
        let rms_dbfs = 20.0 * (rms + 1e-12).log10();
        let peak_dbfs = 20.0 * (peak + 1e-12).log10();

        let raw_level = ((rms_dbfs + 66.0) / 54.0).clamp(0.0, 1.0) as f32;
        if raw_level > self.level {
            self.level = self.level * 0.45 + raw_level * 0.55;
        } else {
            self.level = self.level * 0.78 + raw_level * 0.22;
        }

        if self.gate_open {
            if rms_dbfs < GATE_CLOSE_RMS_DB && peak_dbfs < GATE_CLOSE_PEAK_DB {
                self.gate_open = false;
                self.pending_midi = None;
            }
        } else if rms_dbfs >= GATE_OPEN_RMS_DB || peak_dbfs >= GATE_OPEN_PEAK_DB {
            self.gate_open = true;
        }

        if self.gate_open {
            if let Some((freq, _conf)) = yin_est {
                let raw_midi = 69.0 + 12.0 * (freq / a4_hz.clamp(MIN_A4_HZ, MAX_A4_HZ)).log2();
                let need_snap = match self.smoothed_midi {
                    None => true,
                    Some(cur) => (raw_midi - cur).abs() > 0.45,
                };

                if need_snap {
                    if let Some(cand) = self.pending_midi {
                        if (raw_midi - cand).abs() <= 0.35 {
                            let snapped = 0.5 * (cand + raw_midi);
                            self.smoothed_midi = Some(snapped);
                            self.pending_midi = None;
                            self.median_ring = [cand, raw_midi, raw_midi];
                            self.median_len = 3;
                            self.median_idx = 0;
                            self.last_freq_hz = Some(midi_to_freq(snapped, a4_hz));
                            self.frames_since_lock = 0;
                            return TunerUpdate::Reading {
                                pitch: self.last_freq_hz.map(|f| freq_to_note(f, a4_hz)),
                                active: true,
                                level: self.level,
                            };
                        } else {
                            self.pending_midi = Some(raw_midi);
                        }
                    } else {
                        self.pending_midi = Some(raw_midi);
                    }
                    // While waiting for confirmation of a new note, hold previous reading if any
                    // without clearing the pending candidate we just recorded.
                    self.frames_since_lock = self.frames_since_lock.saturating_add(1);
                    let held = if self.frames_since_lock <= HOLD_FRAMES {
                        self.last_freq_hz.map(|f| freq_to_note(f, a4_hz))
                    } else {
                        self.last_freq_hz = None;
                        self.smoothed_midi = None;
                        self.median_len = 0;
                        self.median_idx = 0;
                        None
                    };
                    return TunerUpdate::Reading {
                        pitch: held,
                        active: false,
                        level: self.level,
                    };
                }

                // Stable tracking within 45 cents of current note
                self.pending_midi = None;
                self.median_ring[self.median_idx] = raw_midi;
                self.median_idx = (self.median_idx + 1) % 3;
                self.median_len = (self.median_len + 1).min(3);
                let med = if self.median_len >= 3 {
                    median3(self.median_ring[0], self.median_ring[1], self.median_ring[2])
                } else {
                    raw_midi
                };
                let cur = self.smoothed_midi.unwrap_or(med);
                let next = cur + 0.28 * (med - cur);
                self.smoothed_midi = Some(next);
                let smoothed_freq = midi_to_freq(next, a4_hz);
                self.last_freq_hz = Some(smoothed_freq);
                self.frames_since_lock = 0;
                return TunerUpdate::Reading {
                    pitch: Some(freq_to_note(smoothed_freq, a4_hz)),
                    active: true,
                    level: self.level,
                };
            }
        }

        self.frames_since_lock = self.frames_since_lock.saturating_add(1);
        self.emit_inactive(a4_hz)
    }

    fn emit_inactive(&mut self, a4_hz: f64) -> TunerUpdate {
        if self.frames_since_lock <= HOLD_FRAMES {
            if let Some(f) = self.last_freq_hz {
                return TunerUpdate::Reading {
                    pitch: Some(freq_to_note(f, a4_hz)),
                    active: false,
                    level: self.level,
                };
            }
        } else {
            self.last_freq_hz = None;
            self.smoothed_midi = None;
            self.pending_midi = None;
            self.median_len = 0;
            self.median_idx = 0;
        }
        TunerUpdate::Reading {
            pitch: None,
            active: false,
            level: self.level,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_sine(freq_hz: f64, sr: f64, len: usize, amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (2.0 * PI * freq_hz * i as f64 / sr).sin() as f32)
            .collect()
    }

    fn synth_hop_amp(freq_hz: f64, sr: f64, len: usize, amp: f32) -> Vec<f32> {
        synth_sine(freq_hz, sr, len, amp)
    }

    #[test]
    fn yin_detects_bass_and_guitar_notes_within_1_5_cents() {
        let cases = [
            (30.8677, "B", 0, 23),
            (36.7081, "D", 1, 26),
            (41.2034, "E", 1, 28),
            (82.4069, "E", 2, 40),
            (110.0000, "A", 2, 45),
            (329.6276, "E", 4, 64),
            (440.0000, "A", 4, 69),
            (659.2551, "E", 5, 76),
        ];
        for (freq, name, oct, midi) in cases {
            let buf = synth_sine(freq, WORK_SR, WIN_24K, 0.5);
            let (est, conf) =
                detect_pitch_yin(&buf, WORK_SR).unwrap_or_else(|| panic!("missed {} Hz", freq));
            let np = freq_to_note(est, DEFAULT_A4_HZ);
            assert_eq!(np.note_name, name, "freq={}", freq);
            assert_eq!(np.octave, oct, "freq={}", freq);
            assert_eq!(np.midi, midi, "freq={}", freq);
            assert!(
                np.cents.abs() < 1.5,
                "freq={} est={} cents={}",
                freq,
                est,
                np.cents
            );
            assert!(conf > 0.9, "freq={} conf={}", freq, conf);
        }
    }

    #[test]
    fn yin_locks_to_fundamental_on_weak_fundamental_bass() {
        let f = 41.2034; // E1
        let buf: Vec<f32> = (0..WIN_24K)
            .map(|i| {
                let t = i as f64 / WORK_SR;
                (0.25 * (2.0 * PI * f * t).sin()
                    + 1.0 * (2.0 * PI * 2.0 * f * t).sin()
                    + 0.5 * (2.0 * PI * 3.0 * f * t).sin()) as f32
                    * 0.35
            })
            .collect();
        let (est, _conf) = detect_pitch_yin(&buf, WORK_SR).expect("detect weak-fundamental E1");
        let np = freq_to_note(est, DEFAULT_A4_HZ);
        assert_eq!(np.midi, 28, "expected E1 (28), got {} ({} Hz)", np.midi, est);
        assert_eq!(np.note_name, "E");
        assert_eq!(np.octave, 1);
        assert!(np.cents.abs() < 1.5, "cents={}", np.cents);
    }

    #[test]
    fn yin_measures_detuned_pitches_accurately() {
        let a4_sharp_hz = 440.0 * 2.0f64.powf(25.0 / 1200.0);
        let (est1, _) =
            detect_pitch_yin(&synth_sine(a4_sharp_hz, WORK_SR, WIN_24K, 0.5), WORK_SR).unwrap();
        let np1 = freq_to_note(est1, DEFAULT_A4_HZ);
        assert_eq!(np1.note_name, "A");
        assert_eq!(np1.octave, 4);
        assert!((np1.cents - 25.0).abs() < 1.5, "cents={}", np1.cents);

        let d1_flat_hz = 36.7081 * 2.0f64.powf(-18.0 / 1200.0);
        let (est2, _) =
            detect_pitch_yin(&synth_sine(d1_flat_hz, WORK_SR, WIN_24K, 0.5), WORK_SR).unwrap();
        let np2 = freq_to_note(est2, DEFAULT_A4_HZ);
        assert_eq!(np2.note_name, "D");
        assert_eq!(np2.octave, 1);
        assert!((np2.cents + 18.0).abs() < 1.5, "cents={}", np2.cents);
    }

    #[test]
    fn tracker_rejects_noise_floor() {
        let mut tracker = PitchTracker::new();
        // ~-70 dBFS amplitude
        let quiet = synth_hop_amp(110.0, INPUT_SR, HOP_48K, 0.0003);
        for _ in 0..10 {
            match tracker.update(&quiet, Some((110.0, 0.99)), DEFAULT_A4_HZ) {
                TunerUpdate::Reading { pitch, active, .. } => {
                    assert!(pitch.is_none());
                    assert!(!active);
                }
                TunerUpdate::Error(e) => panic!("unexpected error: {}", e),
            }
        }
    }

    #[test]
    fn tracker_rejects_single_transient_then_smooths_and_holds_then_clears() {
        let mut tracker = PitchTracker::new();
        let loud = synth_hop_amp(110.0, INPUT_SR, HOP_48K, 0.15);
        let silent = vec![0.0f32; HOP_48K];

        // First frame alone should not lock
        if let TunerUpdate::Reading { pitch, active, .. } =
            tracker.update(&loud, Some((110.0, 0.98)), DEFAULT_A4_HZ)
        {
            assert!(pitch.is_none());
            assert!(!active);
        }

        // Second consecutive consistent estimate locks onto A2
        if let TunerUpdate::Reading { pitch, active, .. } =
            tracker.update(&loud, Some((110.0, 0.98)), DEFAULT_A4_HZ)
        {
            let p = pitch.expect("should lock on 2nd frame");
            assert!(active);
            assert_eq!(p.midi, 45);
        }

        // Single stray transient (E4) is ignored while holding A2
        if let TunerUpdate::Reading { pitch, active, .. } =
            tracker.update(&loud, Some((329.63, 0.95)), DEFAULT_A4_HZ)
        {
            let p = pitch.expect("should hold A2");
            assert!(!active);
            assert_eq!(p.midi, 45);
        }

        // Two sharp A2 frames advance past the median-of-3 pre-filter and smooth toward +12¢
        let a2_sharp = 110.0 * 2.0f64.powf(12.0 / 1200.0);
        let _ = tracker.update(&loud, Some((a2_sharp, 0.98)), DEFAULT_A4_HZ);
        if let TunerUpdate::Reading { pitch, active, .. } =
            tracker.update(&loud, Some((a2_sharp, 0.98)), DEFAULT_A4_HZ)
        {
            let p = pitch.expect("should resume A2");
            assert!(active);
            assert_eq!(p.midi, 45);
            assert!(p.cents > 0.0 && p.cents < 12.0, "expected smoothed cents, got {}", p.cents);
        }

        // Close gate with silence; pitch holds for HOLD_FRAMES then clears
        for frame in 1..=HOLD_FRAMES {
            if let TunerUpdate::Reading { pitch, active, .. } =
                tracker.update(&silent, None, DEFAULT_A4_HZ)
            {
                assert!(!active);
                assert!(pitch.is_some(), "should hold at frame {}", frame);
            }
        }
        if let TunerUpdate::Reading { pitch, active, .. } =
            tracker.update(&silent, None, DEFAULT_A4_HZ)
        {
            assert!(!active);
            assert!(pitch.is_none(), "should clear after HOLD_FRAMES");
        }
    }

    #[test]
    fn freq_to_note_respects_custom_a4_calibration() {
        let np = freq_to_note(432.0, 432.0);
        assert_eq!(np.note_name, "A");
        assert_eq!(np.octave, 4);
        assert_eq!(np.midi, 69);
        assert!(np.cents.abs() < 1e-6);

        let np_440 = freq_to_note(432.0, 440.0);
        assert!(np_440.cents < -30.0 && np_440.cents > -33.0);
    }
}
