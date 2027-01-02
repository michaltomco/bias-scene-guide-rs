use crate::audio_codec::{AudioCodec, AudioDecodeSpec, STREAM_CHUNK_FRAMES};
use crate::audio_io::{AudioPlayback, PlatformAudioIo, PlaybackProfile};
use crate::audio_settings::{AudioMixSettings, pct_to_click_gain};
use crate::click_audio::{
    ACCENT_BEAT_GAIN, ClickMixer, MetronomeSound, REGULAR_BEAT_GAIN, SAMPLE_RATE as SR,
    SOFT_CLAMP_LIMIT, make_click,
};
use crate::count_in::{CountInMode, CountInPlan};
use crate::ffmpeg_decoder::SystemAudioCodec;
use crate::mpv::MpvPlayer;
use crate::song_catalog::SavedLoop;
use crate::util::fmt_time;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const METRO_CHUNK_FRAMES: usize = 240; // 5 ms at 48 kHz
const LOOKAHEAD_S: f64 = 0.015; // matches audio_io LowLatency (--latency=10ms + tiny pipe)
const ENV_HOP: usize = 480; // 10 ms onset envelope hop at 48 kHz

pub use crate::tab_timing::{BeatEvent, BeatGrid, BeatGridStep, build_beat_grid_from_beats};

/// Resolve a persisted `SavedLoop`'s `(start_s, end_s)` against the current `BeatGrid`
/// using its `start_coord` / `end_coord` when present and matched, falling back to stored
/// timestamps otherwise.
pub fn resolve_saved_loop_bounds(l: &SavedLoop, grid: Option<&BeatGrid>) -> (f64, f64) {
    if let (Some(g), Some(sc), Some(ec)) = (grid, l.start_coord.as_ref(), l.end_coord.as_ref())
        && let Some((s, e)) = g.snap_coord_range(sc, ec)
    {
        return (s.start_s, e.end_s);
    }
    (l.start_s, l.end_s)
}

pub fn format_default_loop_label(start: &BeatGridStep, end: &BeatGridStep) -> String {
    match (start.bar, end.bar) {
        (Some(b0), Some(b1)) => {
            if start.index == end.index {
                format!("Bar {}.{}", b0, start.beat)
            } else if start.beat == 1 && end.beat == end.beats_in_bar {
                if b0 == b1 {
                    format!("Bar {}", b0)
                } else {
                    format!("Bars {}–{}", b0, b1)
                }
            } else {
                format!("Bar {}.{} – {}.{}", b0, start.beat, b1, end.beat)
            }
        }
        _ => {
            format!("{} – {}", fmt_time(start.start_s), fmt_time(end.end_s))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountInStatus {
    pub mode: CountInMode,
    pub beat: usize,
    pub total_beats: usize,
}

/// Choose which beat schedule drives clicks right now.
/// During an active Count-In, Count-In clicks always play (even when continuous Play
/// metronome is OFF) and replace the continuous schedule so beats never double-click.
pub fn select_active_click_beats<'a>(
    continuous_enabled: bool,
    continuous_beats: &'a [BeatEvent],
    active_count_in: Option<&'a [BeatEvent]>,
) -> Option<&'a [BeatEvent]> {
    if let Some(ci) = active_count_in {
        Some(ci)
    } else if continuous_enabled {
        Some(continuous_beats)
    } else {
        None
    }
}

fn onset_envelope_from_rms_energy(energy: &[f32], hop_s: f64) -> Result<(Vec<f32>, f64), String> {
    if energy.len() < 4 {
        return Err("Audio too short for beat analysis".to_string());
    }
    let mut env = Vec::with_capacity(energy.len());
    let mut prev_log = (1.0f32 + 50.0 * energy[0]).ln();
    env.push(0.0f32);
    let mut max_v = 0.0f32;
    for &e in &energy[1..] {
        let cur_log = (1.0f32 + 50.0 * e).ln();
        let flux = (cur_log - prev_log).max(0.0);
        prev_log = cur_log;
        if flux > max_v {
            max_v = flux;
        }
        env.push(flux);
    }
    if max_v > 1e-6 {
        let inv = 1.0 / max_v;
        for v in &mut env {
            *v *= inv;
        }
    }
    Ok((env, hop_s))
}

/// Decode an Audio Mix (preferring `drums`) into a normalized 10 ms log-flux onset
/// envelope through the unified [`AudioCodec`] PCM stream seam.
pub fn compute_onset_envelope_with_codec(
    path: &Path,
    codec: &dyn AudioCodec,
) -> Result<(Vec<f32>, f64), String> {
    let mut stream = codec.open_stream(&AudioDecodeSpec::new(path))?;
    let hop = ENV_HOP;
    let hop_s = hop as f64 / SR as f64;
    let mut energy = Vec::new();
    let mut acc_sq = 0.0f64;
    let mut acc_cnt = 0usize;

    while let Some(chunk) = stream.next_chunk(STREAM_CHUNK_FRAMES)? {
        for frame in chunk.as_chunks::<2>().0 {
            let m = 0.5 * (frame[0] + frame[1]) as f64;
            acc_sq += m * m;
            acc_cnt += 1;
            if acc_cnt == hop {
                energy.push((acc_sq / hop as f64).sqrt() as f32);
                acc_sq = 0.0;
                acc_cnt = 0;
            }
        }
    }

    onset_envelope_from_rms_energy(&energy, hop_s)
}

/// Decode an Audio Mix (preferring `drums`) into a normalized 10 ms log-flux onset
/// envelope using [`SystemAudioCodec`].
pub fn compute_onset_envelope(path: &Path) -> Result<(Vec<f32>, f64), String> {
    compute_onset_envelope_with_codec(path, &SystemAudioCodec)
}

#[inline]
fn env_peak_near(env: &[f32], hop_s: f64, t: f64, half_win_s: f64) -> f32 {
    if env.is_empty() || t < 0.0 {
        return 0.0;
    }
    let lo = ((t - half_win_s).max(0.0) / hop_s).floor() as usize;
    let hi = ((t + half_win_s) / hop_s).ceil() as usize;
    let hi = hi.min(env.len().saturating_sub(1));
    if lo > hi || lo >= env.len() {
        return 0.0;
    }
    let mut best = 0.0f32;
    for &v in &env[lo..=hi] {
        if v > best {
            best = v;
        }
    }
    best
}

/// Refine tab-derived beats against the real drum-stem onset envelope:
/// 1. Detect half-time notation (e.g. 75 BPM tab on a 150 BPM rock beat) and insert midpoint beats.
/// 2. Snap global phase offset within ±45 ms (2 ms steps) to lock straight onto real drum transients.
pub fn refine_tab_beats_with_drums(
    mut beats: Vec<BeatEvent>,
    env: &[f32],
    hop_s: f64,
) -> Vec<BeatEvent> {
    if beats.len() < 4 || env.len() < 50 {
        return beats;
    }

    // 1. Auto double-time check for slow/half-time tabs
    let mut dts: Vec<f64> = beats
        .windows(2)
        .map(|w| w[1].time_s - w[0].time_s)
        .filter(|&d| d > 0.15 && d < 2.5)
        .collect();
    if !dts.is_empty() {
        dts.sort_by(|a, b| a.total_cmp(b));
        let med_dt = dts[dts.len() / 2];
        if med_dt > 0.68 {
            let mut on_sum = 0.0f64;
            let mut mid_sum = 0.0f64;
            let mut pairs = 0usize;
            for w in beats.windows(2) {
                let dt = w[1].time_s - w[0].time_s;
                if dt > 0.50 && dt < 1.6 {
                    let mid = 0.5 * (w[0].time_s + w[1].time_s);
                    on_sum += env_peak_near(env, hop_s, w[0].time_s, 0.025) as f64;
                    mid_sum += env_peak_near(env, hop_s, mid, 0.025) as f64;
                    pairs += 1;
                }
            }
            if pairs > 0
                && on_sum > 1e-4
                && (mid_sum / pairs as f64) >= 0.45 * (on_sum / pairs as f64)
            {
                let mut expanded = Vec::with_capacity(beats.len() * 2);
                for (i, &b) in beats.iter().enumerate() {
                    expanded.push(b);
                    if let Some(&next) = beats.get(i + 1) {
                        let dt = next.time_s - b.time_s;
                        if dt > 0.50 && dt < 1.6 {
                            expanded.push(BeatEvent {
                                time_s: 0.5 * (b.time_s + next.time_s),
                                accent: false,
                            });
                        }
                    }
                }
                beats = expanded;
            }
        }
    }

    // 2. Auto fine phase snap within [-45 ms, +45 ms] in 2 ms steps
    let score_offset = |off: f64| -> f64 {
        let mut s = 0.0f64;
        for b in &beats {
            let t = b.time_s + off;
            if t >= 0.0 {
                s += env_peak_near(env, hop_s, t, 0.012) as f64;
            }
        }
        s
    };
    let base_score = score_offset(0.0);
    let mut best_off = 0.0f64;
    let mut best_score = base_score;
    for step in -22i32..=22i32 {
        let off = step as f64 * 0.002;
        let sc = score_offset(off);
        if sc > best_score {
            best_score = sc;
            best_off = off;
        }
    }
    if best_off.abs() >= 0.002 && best_score > base_score * 1.10 {
        for b in &mut beats {
            b.time_s = (b.time_s + best_off).max(0.0);
        }
    }

    beats
}

/// Ellis (2007) dynamic programming beat detector for Songs without Tabs.
pub fn track_beats_from_onset_envelope(env: &[f32], hop_s: f64) -> Vec<BeatEvent> {
    let n = env.len();
    if n < 200 || hop_s <= 0.0 {
        return Vec::new();
    }

    // 1. Tempo estimation via weighted autocorrelation across [0.30s, 0.78s] (~77-200 BPM)
    let lo = (0.30 / hop_s).round() as usize;
    let hi = (0.78 / hop_s).round().min((n / 2) as f64) as usize;
    if hi <= lo {
        return Vec::new();
    }
    let step = if n > 12_000 { 2 } else { 1 };
    let mut best_lag = (0.50 / hop_s).round() as usize;
    let mut best_score = f64::NEG_INFINITY;
    let target_bpm = 120.0f64;
    let sigma_oct = 0.60f64;

    for lag in lo..=hi {
        let mut sum = 0.0f64;
        let limit = n - lag;
        let mut i = 0usize;
        while i < limit {
            sum += (env[i] * env[i + lag]) as f64;
            i += step;
        }
        let bpm = 60.0 / (lag as f64 * hop_s);
        let log_dist = (bpm / target_bpm).log2() / sigma_oct;
        let weight = (-0.5 * log_dist * log_dist).exp();
        let sc = sum * weight;
        if sc > best_score {
            best_score = sc;
            best_lag = lag;
        }
    }

    let t_period = best_lag as f64;
    let d_min = (t_period * 0.5).floor().max(10.0) as usize;
    let d_max = (t_period * 2.0).ceil().min((n - 1) as f64) as usize;
    if d_max <= d_min {
        return Vec::new();
    }

    // Precompute transition penalty -alpha * (ln(d / T))^2
    let alpha = 60.0f64;
    let pen: Vec<f64> = (d_min..=d_max)
        .map(|d| {
            let lr = (d as f64 / t_period).ln();
            -alpha * lr * lr
        })
        .collect();

    // 2. Dynamic programming forward pass
    let mut cum = vec![0.0f64; n];
    let mut back = vec![0usize; n];
    for t in 0..n {
        let mut best_prev = 0.0f64;
        let mut best_idx = 0usize;
        if t >= d_min {
            let upper = d_max.min(t);
            let mut has = false;
            for d in d_min..=upper {
                let cand = cum[t - d] + pen[d - d_min];
                if !has || cand > best_prev {
                    has = true;
                    best_prev = cand;
                    best_idx = t - d;
                }
            }
        }
        cum[t] = env[t] as f64 + best_prev;
        back[t] = best_idx;
    }

    // 3. Backtrack from highest-scoring tail frame
    let tail_start = n.saturating_sub((t_period * 2.0).round() as usize);
    let mut cur = tail_start;
    let mut best_tail = f64::NEG_INFINITY;
    for (t, &c) in cum.iter().enumerate().take(n).skip(tail_start) {
        if c > best_tail {
            best_tail = c;
            cur = t;
        }
    }

    let mut frames = Vec::new();
    let mut guard = 0usize;
    while cur > 0 && guard < n {
        frames.push(cur);
        let prev = back[cur];
        if prev >= cur {
            break;
        }
        cur = prev;
        guard += 1;
    }
    frames.reverse();

    if frames.is_empty() {
        return Vec::new();
    }

    let mut times: Vec<f64> = frames.into_iter().map(|f| f as f64 * hop_s).collect();

    // Extrapolate backward to 0.0 if the first beat enters later
    let med_dt = {
        let mut dts: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
        if dts.is_empty() {
            t_period * hop_s
        } else {
            dts.sort_by(|a, b| a.total_cmp(b));
            dts[dts.len() / 2]
        }
    };
    if times[0] > med_dt * 0.8 {
        let mut intro = Vec::new();
        let mut k = 1usize;
        loop {
            let t = times[0] - k as f64 * med_dt;
            if t < -0.001 {
                break;
            }
            intro.push(t.max(0.0));
            k += 1;
        }
        intro.reverse();
        intro.extend(times);
        times = intro;
    }

    times
        .into_iter()
        .enumerate()
        .map(|(i, time_s)| BeatEvent {
            time_s,
            accent: i % 4 == 0,
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MetronomeClockSnapshot {
    pub playing: bool,
    pub extrapolated_pos_s: f64,
    pub speed: f64,
}

/// Player transport & clock seam for [`PlayMetronome`] (real `MpvPlayer` in
/// production, [`FakeMetronomeClock`] in headless tests).
pub trait MetronomePlayerClock: Send + Sync {
    fn play_from(&self, pos_s: f64);
    fn pause_at(&self, pos_s: f64);
    fn resume(&self);
    fn speed(&self) -> f64;
    fn clock_snapshot(&self) -> MetronomeClockSnapshot;
}

impl MetronomePlayerClock for MpvPlayer {
    fn play_from(&self, pos_s: f64) {
        MpvPlayer::play_from(self, pos_s);
    }
    fn pause_at(&self, pos_s: f64) {
        MpvPlayer::pause_at(self, pos_s);
    }
    fn resume(&self) {
        MpvPlayer::resume(self);
    }
    fn speed(&self) -> f64 {
        MpvPlayer::speed(self)
    }
    fn clock_snapshot(&self) -> MetronomeClockSnapshot {
        let s = MpvPlayer::snapshot(self);
        MetronomeClockSnapshot {
            playing: s.playing,
            extrapolated_pos_s: s.extrapolated_pos(),
            speed: s.speed,
        }
    }
}

/// In-memory test adapter for [`MetronomePlayerClock`].
#[derive(Debug)]
pub struct FakeMetronomeClock {
    inner: Mutex<FakeMetronomeClockState>,
}

#[derive(Debug)]
struct FakeMetronomeClockState {
    playing: bool,
    pos_s: f64,
    speed: f64,
    resume_calls: usize,
    pause_calls: usize,
    play_from_calls: usize,
}

impl Default for FakeMetronomeClock {
    fn default() -> Self {
        Self {
            inner: Mutex::new(FakeMetronomeClockState {
                playing: false,
                pos_s: 0.0,
                speed: 1.0,
                resume_calls: 0,
                pause_calls: 0,
                play_from_calls: 0,
            }),
        }
    }
}

impl FakeMetronomeClock {
    pub fn resume_calls(&self) -> usize {
        self.inner.lock().unwrap().resume_calls
    }

    pub fn pause_calls(&self) -> usize {
        self.inner.lock().unwrap().pause_calls
    }

    pub fn play_from_calls(&self) -> usize {
        self.inner.lock().unwrap().play_from_calls
    }

    pub fn set_snapshot(&self, playing: bool, pos_s: f64, speed: f64) {
        let mut st = self.inner.lock().unwrap();
        st.playing = playing;
        st.pos_s = pos_s;
        st.speed = speed;
    }
}

impl MetronomePlayerClock for FakeMetronomeClock {
    fn play_from(&self, pos_s: f64) {
        let mut st = self.inner.lock().unwrap();
        st.playing = true;
        st.pos_s = pos_s;
        st.play_from_calls += 1;
    }
    fn pause_at(&self, pos_s: f64) {
        let mut st = self.inner.lock().unwrap();
        st.playing = false;
        st.pos_s = pos_s;
        st.pause_calls += 1;
    }
    fn resume(&self) {
        let mut st = self.inner.lock().unwrap();
        st.playing = true;
        st.resume_calls += 1;
    }
    fn speed(&self) -> f64 {
        self.inner.lock().unwrap().speed
    }
    fn clock_snapshot(&self) -> MetronomeClockSnapshot {
        let st = self.inner.lock().unwrap();
        MetronomeClockSnapshot {
            playing: st.playing,
            extrapolated_pos_s: st.pos_s,
            speed: st.speed,
        }
    }
}

/// Event emitted by [`PlayMetronome`] during an active **Count-In**.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CountInEvent {
    BeatTick,
    Finished { pos_s: f64, playing: bool },
}

type CountInEventCallback = Arc<dyn Fn(CountInEvent) + Send + Sync>;

struct ActiveCountIn {
    gen_id: u64,
    plan: Arc<CountInPlan>,
    silent_elapsed_s: f64,
}

struct MetroState {
    enabled: bool,
    beats: Arc<Vec<BeatEvent>>,
    cache: BTreeMap<String, Arc<Vec<BeatEvent>>>,
    schedule_gen: u64,
    count_in_gen: u64,
    count_in: Option<ActiveCountIn>,
    active_running: bool,
    stop_flag: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct PlayMetronome {
    player: Arc<dyn MetronomePlayerClock>,
    audio_settings: Arc<AudioMixSettings>,
    audio_io: Arc<dyn AudioPlayback>,
    codec: Arc<dyn AudioCodec>,
    on_count_in_event: Arc<Mutex<Option<CountInEventCallback>>>,
    state: Arc<Mutex<MetroState>>,
}

impl PlayMetronome {
    pub fn new(player: MpvPlayer, audio_settings: Arc<AudioMixSettings>) -> Self {
        Self::with_adapters(
            Arc::new(player),
            audio_settings,
            Arc::new(PlatformAudioIo::new()),
            Arc::new(SystemAudioCodec),
        )
    }

    pub fn with_audio_io(
        player: MpvPlayer,
        audio_settings: Arc<AudioMixSettings>,
        audio_io: Arc<dyn AudioPlayback>,
    ) -> Self {
        Self::with_adapters(
            Arc::new(player),
            audio_settings,
            audio_io,
            Arc::new(SystemAudioCodec),
        )
    }

    pub fn with_adapters(
        player: Arc<dyn MetronomePlayerClock>,
        audio_settings: Arc<AudioMixSettings>,
        audio_io: Arc<dyn AudioPlayback>,
        codec: Arc<dyn AudioCodec>,
    ) -> Self {
        Self {
            player,
            audio_settings,
            audio_io,
            codec,
            on_count_in_event: Arc::new(Mutex::new(None)),
            state: Arc::new(Mutex::new(MetroState {
                enabled: false,
                beats: Arc::new(Vec::new()),
                cache: BTreeMap::new(),
                schedule_gen: 0,
                count_in_gen: 0,
                count_in: None,
                active_running: false,
                stop_flag: Arc::new(AtomicBool::new(false)),
            })),
        }
    }

    pub fn set_on_count_in_event(&self, cb: impl Fn(CountInEvent) + Send + Sync + 'static) {
        *self.on_count_in_event.lock().unwrap() = Some(Arc::new(cb));
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut st = self.state.lock().unwrap();
        st.enabled = enabled;
        if !enabled && st.count_in.is_none() {
            st.stop_flag.store(true, Ordering::Release);
            st.active_running = false;
        }
    }

    pub fn start_loop_count_in(&self, plan: CountInPlan) {
        let mode = plan.mode;
        let seek_target = if mode == CountInMode::PreRoll {
            plan.pre_roll_start_s
        } else {
            plan.target_s
        };
        {
            let mut st = self.state.lock().unwrap();
            st.count_in_gen = st.count_in_gen.wrapping_add(1);
            let gen_id = st.count_in_gen;
            st.count_in = Some(ActiveCountIn {
                gen_id,
                plan: Arc::new(plan),
                silent_elapsed_s: 0.0,
            });
        }
        if mode == CountInMode::PreRoll {
            self.player.play_from(seek_target);
        } else {
            self.player.pause_at(seek_target);
        }
        self.sync_playback(true, false);
    }

    pub fn cancel_count_in(&self) -> Option<CountInMode> {
        let mut st = self.state.lock().unwrap();
        let prev = st.count_in.take().map(|ci| ci.plan.mode);
        if prev.is_some() {
            st.count_in_gen = st.count_in_gen.wrapping_add(1);
            if !st.enabled {
                st.stop_flag.store(true, Ordering::Release);
                st.active_running = false;
            }
        }
        prev
    }

    pub fn active_count_in_mode(&self) -> Option<CountInMode> {
        self.state
            .lock()
            .unwrap()
            .count_in
            .as_ref()
            .map(|ci| ci.plan.mode)
    }

    pub fn is_count_in_active(&self) -> bool {
        self.state.lock().unwrap().count_in.is_some()
    }

    pub fn count_in_status(&self) -> Option<CountInStatus> {
        let (plan, silent_elapsed_s) = {
            let st = self.state.lock().unwrap();
            let ci = st.count_in.as_ref()?;
            (ci.plan.clone(), ci.silent_elapsed_s)
        };
        let elapsed = match plan.mode {
            CountInMode::Silent => silent_elapsed_s,
            CountInMode::PreRoll => {
                let snap = self.player.clock_snapshot();
                let audio_now = snap.extrapolated_pos_s;
                (audio_now - plan.pre_roll_start_s).max(0.0)
            }
        };
        let beat = plan.beat_number_at(elapsed)?;
        Some(CountInStatus {
            mode: plan.mode,
            beat,
            total_beats: plan.beats.len(),
        })
    }

    pub fn current_beats(&self) -> Arc<Vec<BeatEvent>> {
        self.state.lock().unwrap().beats.clone()
    }

    pub fn update_song_schedule(
        &self,
        cache_key: String,
        base_beats: Vec<BeatEvent>,
        has_tabs: bool,
        audio_path: Option<PathBuf>,
    ) {
        let my_gen = {
            let mut st = self.state.lock().unwrap();
            st.schedule_gen = st.schedule_gen.wrapping_add(1);
            let gen_id = st.schedule_gen;
            if let Some(cached) = st.cache.get(&cache_key).cloned() {
                st.beats = cached;
                return;
            }
            st.beats = Arc::new(base_beats.clone());
            gen_id
        };

        let Some(audio_path) = audio_path.filter(|p| p.is_file()) else {
            return;
        };

        let state_ref = self.state.clone();
        let codec = self.codec.clone();
        thread::spawn(move || {
            let Ok((env, hop_s)) = compute_onset_envelope_with_codec(&audio_path, codec.as_ref())
            else {
                return;
            };
            let refined = if has_tabs {
                refine_tab_beats_with_drums(base_beats, &env, hop_s)
            } else {
                let tracked = track_beats_from_onset_envelope(&env, hop_s);
                if tracked.is_empty() {
                    base_beats
                } else {
                    tracked
                }
            };
            let arc = Arc::new(refined);
            let mut st = state_ref.lock().unwrap();
            st.cache.insert(cache_key, arc.clone());
            if st.schedule_gen == my_gen {
                st.beats = arc;
            }
        });
    }

    #[cfg(test)]
    pub fn is_running(&self) -> bool {
        self.state.lock().unwrap().active_running
    }

    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap();
        if st.count_in.take().is_some() {
            st.count_in_gen = st.count_in_gen.wrapping_add(1);
        }
        st.stop_flag.store(true, Ordering::Release);
        st.active_running = false;
    }

    pub fn sync_playback(&self, mpv_playing: bool, record_busy: bool) {
        let stop_flag = {
            let mut st = self.state.lock().unwrap();
            let has_ci = st.count_in.is_some();
            let ci_silent = st
                .count_in
                .as_ref()
                .map(|c| c.plan.mode == CountInMode::Silent)
                .unwrap_or(false);
            let want = (st.enabled || has_ci) && (mpv_playing || ci_silent) && !record_busy;
            if !want {
                if st.active_running {
                    st.stop_flag.store(true, Ordering::Release);
                    st.active_running = false;
                }
                return;
            }
            if st.active_running {
                return;
            }
            let sf = Arc::new(AtomicBool::new(false));
            st.stop_flag = sf.clone();
            st.active_running = true;
            sf
        };

        let player = self.player.clone();
        let audio_settings = self.audio_settings.clone();
        let audio_io = self.audio_io.clone();
        let on_event_ref = self.on_count_in_event.clone();
        let state_ref = self.state.clone();

        thread::spawn(move || {
            let emit = |ev: CountInEvent| {
                let cb = on_event_ref.lock().unwrap().clone();
                if let Some(f) = cb {
                    f(ev);
                }
            };
            let mut stream =
                match audio_io.open_playback(METRO_CHUNK_FRAMES, PlaybackProfile::LowLatency) {
                    Ok(s) => s,
                    Err(err) => {
                        eprintln!("[metronome] failed to open playback stream: {err}");
                        // Ensure Silent Count-In doesn't strand mpv paused if playback fails to open
                        let resume_fallback = {
                            let mut st = state_ref.lock().unwrap();
                            if st
                                .count_in
                                .as_ref()
                                .map(|c| c.plan.mode == CountInMode::Silent)
                                .unwrap_or(false)
                            {
                                st.count_in = None;
                                st.count_in_gen = st.count_in_gen.wrapping_add(1);
                                true
                            } else {
                                false
                            }
                        };
                        if resume_fallback {
                            player.resume();
                            let snap = player.clock_snapshot();
                            emit(CountInEvent::Finished {
                                pos_s: snap.extrapolated_pos_s,
                                playing: snap.playing,
                            });
                        }
                        clear_metro_running(&state_ref, &stop_flag);
                        return;
                    }
                };

            let mut click_mixer = ClickMixer::new();
            let mut stream_pos: Option<f64> = None;
            let mut clock_rate = 1.0f64;
            let mut next_pre_roll_beat = 0;
            let mut seen_ci_gen: Option<u64> = None;
            let mut last_emitted_beat: Option<usize> = None;
            let mut sample_buf = Vec::with_capacity(METRO_CHUNK_FRAMES * 2);
            let chunk_s = METRO_CHUNK_FRAMES as f64 / SR as f64;

            while !stop_flag.load(Ordering::Acquire) {
                let (cont_enabled, cont_beats, ci_opt) = {
                    let st = state_ref.lock().unwrap();
                    let ci = st
                        .count_in
                        .as_ref()
                        .map(|c| (c.gen_id, c.plan.clone(), c.silent_elapsed_s));
                    (st.enabled, st.beats.clone(), ci)
                };

                if let Some((ci_gen, plan, silent_elapsed)) = ci_opt {
                    if seen_ci_gen != Some(ci_gen) {
                        click_mixer.clear();
                        stream_pos = None;
                        clock_rate = 1.0;
                        next_pre_roll_beat = 0;
                        seen_ci_gen = Some(ci_gen);
                        last_emitted_beat = None;
                    }

                    let cur_sound = audio_settings.metronome_sound();

                    if plan.mode == CountInMode::Silent {
                        let speed = crate::mpv::clamp_speed(player.speed());
                        let win_start = silent_elapsed;
                        let win_end = win_start + chunk_s * speed;
                        let active_beats =
                            select_active_click_beats(cont_enabled, &cont_beats, Some(&plan.beats))
                                .unwrap_or(&[]);
                        schedule_beats_in_window(
                            active_beats,
                            win_start,
                            win_end,
                            cur_sound,
                            &mut click_mixer,
                        );

                        render_metro_chunk(
                            &mut click_mixer,
                            audio_settings.effective_click_gain(),
                            &mut sample_buf,
                        );
                        if stream.write_frames(&sample_buf).is_err() {
                            break;
                        }

                        let lead_s = if ci_gen > 0 && plan.duration_song_s >= 0.25 {
                            LOOKAHEAD_S * speed
                        } else {
                            0.0
                        };
                        let mut finished = false;
                        let mut keep_running = false;
                        {
                            let mut st = state_ref.lock().unwrap();
                            if let Some(ref mut ci) = st.count_in
                                && ci.gen_id == ci_gen
                            {
                                ci.silent_elapsed_s = win_end;
                                if win_end >= (ci.plan.duration_song_s - lead_s).max(0.0) {
                                    st.count_in = None;
                                    st.count_in_gen = st.count_in_gen.wrapping_add(1);
                                    finished = true;
                                    keep_running = st.enabled;
                                }
                            }
                        }
                        if finished {
                            player.resume();
                            let snap = player.clock_snapshot();
                            emit(CountInEvent::Finished {
                                pos_s: snap.extrapolated_pos_s,
                                playing: snap.playing,
                            });
                            click_mixer.clear();
                            stream_pos = None;
                            clock_rate = 1.0;
                            seen_ci_gen = None;
                            if !keep_running {
                                break;
                            }
                        } else {
                            let cur_beat = plan.beat_number_at(win_end);
                            if cur_beat.is_some() && cur_beat != last_emitted_beat {
                                last_emitted_beat = cur_beat;
                                emit(CountInEvent::BeatTick);
                            }
                        }
                        continue;
                    }

                    // PreRoll mode: track mpv audio clock across the pre-roll bar into loop_start_s
                    let snap = player.clock_snapshot();
                    if !snap.playing {
                        let mut st = state_ref.lock().unwrap();
                        if st.count_in.as_ref().map(|c| c.gen_id) == Some(ci_gen) {
                            st.count_in = None;
                            st.count_in_gen = st.count_in_gen.wrapping_add(1);
                        }
                        emit(CountInEvent::Finished {
                            pos_s: snap.extrapolated_pos_s,
                            playing: false,
                        });
                        break;
                    }
                    let audio_now = snap.extrapolated_pos_s;
                    let speed = crate::mpv::clamp_speed(snap.speed);
                    if audio_now >= plan.target_s - 0.005 {
                        let keep_running = {
                            let mut st = state_ref.lock().unwrap();
                            if st.count_in.as_ref().map(|c| c.gen_id) == Some(ci_gen) {
                                st.count_in = None;
                                st.count_in_gen = st.count_in_gen.wrapping_add(1);
                            }
                            st.enabled
                        };
                        emit(CountInEvent::Finished {
                            pos_s: audio_now,
                            playing: snap.playing,
                        });
                        seen_ci_gen = None;
                        if !keep_running {
                            click_mixer.clear();
                            break;
                        }
                        continue;
                    }
                    let elapsed = (audio_now - plan.pre_roll_start_s).max(0.0);
                    let cur_beat = plan.beat_number_at(elapsed);
                    if cur_beat.is_some() && cur_beat != last_emitted_beat {
                        last_emitted_beat = cur_beat;
                        emit(CountInEvent::BeatTick);
                    }

                    let target_pos = audio_now + LOOKAHEAD_S * speed;
                    let active_beats =
                        select_active_click_beats(cont_enabled, &cont_beats, Some(&plan.beats))
                            .unwrap_or(&[]);
                    let (win_start, win_end) = advance_pll_window(
                        target_pos,
                        0.0,
                        chunk_s,
                        speed,
                        &mut stream_pos,
                        &mut clock_rate,
                        &mut click_mixer,
                        &[],
                        cur_sound,
                    );
                    // A seek starts at the first beat. The PLL already looks ahead,
                    // so catch it once here and advance past each scheduled cue,
                    // even if the player clock subsequently resynchronizes.
                    if next_pre_roll_beat == 0
                        && active_beats.first().is_some_and(|b| b.time_s < win_start)
                    {
                        click_mixer.trigger(cur_sound, true, ACCENT_BEAT_GAIN);
                    }
                    schedule_beats_in_window(
                        &active_beats[next_pre_roll_beat..],
                        win_start,
                        win_end,
                        cur_sound,
                        &mut click_mixer,
                    );
                    next_pre_roll_beat = next_pre_roll_beat
                        .max(active_beats.partition_point(|b| b.time_s < win_end));
                    render_metro_chunk(
                        &mut click_mixer,
                        audio_settings.effective_click_gain(),
                        &mut sample_buf,
                    );
                    if stream.write_frames(&sample_buf).is_err() {
                        break;
                    }
                    continue;
                }

                // Continuous Play metronome mode (no active Count-In)
                seen_ci_gen = None;
                let Some(active_beats) = select_active_click_beats(cont_enabled, &cont_beats, None)
                else {
                    break;
                };
                let snap = player.clock_snapshot();
                if !snap.playing {
                    break;
                }
                let audio_now = snap.extrapolated_pos_s;
                let speed = crate::mpv::clamp_speed(snap.speed);
                let offset_s = audio_settings.metronome_offset_s();
                let target_pos = audio_now + LOOKAHEAD_S * speed;
                let cur_sound = audio_settings.metronome_sound();

                let (win_start, win_end) = advance_pll_window(
                    target_pos,
                    offset_s,
                    chunk_s,
                    speed,
                    &mut stream_pos,
                    &mut clock_rate,
                    &mut click_mixer,
                    active_beats,
                    cur_sound,
                );
                schedule_beats_in_window(
                    active_beats,
                    win_start - offset_s,
                    win_end - offset_s,
                    cur_sound,
                    &mut click_mixer,
                );
                render_metro_chunk(
                    &mut click_mixer,
                    audio_settings.effective_click_gain(),
                    &mut sample_buf,
                );

                if stream.write_frames(&sample_buf).is_err() {
                    break;
                }
            }

            stream.stop();
            clear_metro_running(&state_ref, &stop_flag);
        });
    }
}

#[allow(clippy::too_many_arguments)] // mechanical internal PLL step helper
fn advance_pll_window(
    target_pos: f64,
    offset_s: f64,
    chunk_s: f64,
    speed: f64,
    stream_pos: &mut Option<f64>,
    clock_rate: &mut f64,
    click_mixer: &mut ClickMixer,
    beats: &[BeatEvent],
    cur_sound: MetronomeSound,
) -> (f64, f64) {
    let base_speed = crate::mpv::clamp_speed(speed);
    let win = if stream_pos.is_none_or(|sp| (target_pos - sp).abs() > 0.08 * base_speed.max(0.5)) {
        click_mixer.clear();
        *clock_rate = base_speed;
        let beat_target = target_pos - offset_s;
        let lo_idx = beats.partition_point(|b| b.time_s < beat_target - 0.010);
        if let Some(b) = beats.get(lo_idx)
            && b.time_s <= beat_target + 0.008
        {
            let gain = if b.accent {
                ACCENT_BEAT_GAIN
            } else {
                REGULAR_BEAT_GAIN
            };
            click_mixer.trigger(cur_sound, b.accent, gain);
        }
        (target_pos, target_pos + chunk_s * base_speed)
    } else {
        let sp = stream_pos.unwrap();
        let err = target_pos - sp;
        let desired_rate = if err.abs() <= 0.004 * base_speed {
            base_speed
        } else {
            (base_speed + 0.45 * err).clamp(base_speed * 0.985, base_speed * 1.015)
        };
        *clock_rate += 0.15 * (desired_rate - *clock_rate);
        (sp, sp + chunk_s * *clock_rate)
    };
    *stream_pos = Some(win.1);
    win
}

/// Compute a 10ms-quantized metronome offset (clamped to `-2000..=+2000 ms`)
/// that snaps the nearest beat to `pos_s`.
pub fn snap_metronome_offset_ms(
    cur_offset_ms: i32,
    pos_s: f64,
    beats: &[BeatEvent],
) -> Option<i32> {
    if beats.is_empty() || !pos_s.is_finite() {
        return None;
    }
    let cur_s = cur_offset_ms as f64 / 1000.0;
    let raw_target = pos_s - cur_s;
    let idx = beats.partition_point(|b| b.time_s < raw_target);
    let cand_next = beats.get(idx);
    let cand_prev = idx.checked_sub(1).and_then(|i| beats.get(i));
    let nearest = match (cand_prev, cand_next) {
        (Some(p), Some(n)) => {
            if (p.time_s - raw_target).abs() <= (n.time_s - raw_target).abs() {
                p
            } else {
                n
            }
        }
        (Some(p), None) => p,
        (None, Some(n)) => n,
        (None, None) => return None,
    };
    let raw_ms = (((pos_s - nearest.time_s) * 100.0).round() as i32) * 10;
    Some(crate::audio_settings::clamp_metronome_offset_ms(raw_ms))
}

fn schedule_beats_in_window(
    beats: &[BeatEvent],
    win_start: f64,
    win_end: f64,
    cur_sound: MetronomeSound,
    click_mixer: &mut ClickMixer,
) {
    let span = (win_end - win_start).max(1e-6);
    let mut idx = beats.partition_point(|b| b.time_s < win_start);
    while idx < beats.len() && beats[idx].time_s < win_end {
        let b = &beats[idx];
        let frac = ((b.time_s - win_start) / span).clamp(0.0, 1.0);
        let start_off = (frac * METRO_CHUNK_FRAMES as f64)
            .round()
            .clamp(0.0, (METRO_CHUNK_FRAMES - 1) as f64) as usize;
        let gain = if b.accent {
            ACCENT_BEAT_GAIN
        } else {
            REGULAR_BEAT_GAIN
        };
        click_mixer.trigger_delayed(cur_sound, b.accent, gain, start_off);
        idx += 1;
    }
}

fn render_metro_chunk(click_mixer: &mut ClickMixer, click_gain: f32, sample_buf: &mut Vec<f32>) {
    sample_buf.clear();
    for _frame in 0..METRO_CHUNK_FRAMES {
        let sample = click_mixer
            .next_sample(click_gain)
            .clamp(-SOFT_CLAMP_LIMIT, SOFT_CLAMP_LIMIT);
        sample_buf.push(sample);
        sample_buf.push(sample);
    }
}

fn clear_metro_running(state: &Arc<Mutex<MetroState>>, sf: &Arc<AtomicBool>) {
    let mut st = state.lock().unwrap();
    if Arc::ptr_eq(&st.stop_flag, sf) {
        st.active_running = false;
    }
}

/// Play a single non-blocking accented preview click via the default PipeWire low-latency
/// playback adapter at `volume_pct` (0–100%).
/// Uses its own PipeWire stream so ongoing `mpv` playback is never interrupted.
pub fn play_click_preview(sound: MetronomeSound, volume_pct: f32) {
    play_click_preview_with(sound, volume_pct, Arc::new(PlatformAudioIo::new()));
}

/// Play a single non-blocking accented preview click via the injected `AudioPlayback` adapter
/// using `PlaybackProfile::LowLatency`.
pub fn play_click_preview_with(
    sound: MetronomeSound,
    volume_pct: f32,
    audio_io: Arc<dyn AudioPlayback>,
) {
    let click_gain = pct_to_click_gain(volume_pct);
    if click_gain <= 0.0 {
        return;
    }
    thread::spawn(move || {
        let mut stream =
            match audio_io.open_playback(METRO_CHUNK_FRAMES, PlaybackProfile::LowLatency) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("[metronome] failed to open click preview stream: {err}");
                    return;
                }
            };

        let click = make_click(sound, true, 0.68);
        let tail_frames = (0.025 * SR as f32) as usize;
        let mut buf = Vec::with_capacity((click.len() + tail_frames) * 2);
        for &s in &click {
            let v = (s * click_gain).clamp(-0.98, 0.98);
            buf.push(v);
            buf.push(v);
        }
        buf.resize(buf.len() + tail_frames * 2, 0.0);

        if let Err(err) = stream.write_frames(&buf) {
            eprintln!("[metronome] failed to write click preview frames: {err}");
        }
        stream.finish();
    });
}

#[cfg(test)]
#[path = "metronome_tests.rs"]
mod tests;
