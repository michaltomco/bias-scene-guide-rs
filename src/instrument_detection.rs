//! Pure-domain silent **Instrument Detection** DSP, multi-take **Instrument Profile**
//! storage, standardized classifier, debounce/override state machine, and session
//! alignment helpers.
//!
//! Zero `gtk4`, `libc`, or subprocess dependencies (enforced by `scripts/check-guardrails`).

use crate::lick_library::LickInstrument;
use crate::util::atomic_write_json;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::fs;
use std::io;
use std::path::Path;

pub const DETECTION_SAMPLE_RATE: f64 = 48_000.0;
pub const FFT_SIZE: usize = 16_384; // 2.93 Hz/bin at 48 kHz
pub const FFT_HOP: usize = FFT_SIZE / 2; // 50% overlap
pub const QUIET_FRAME_SAMPLES: usize = 9_600; // 200 ms at 48 kHz
pub const EVAL_WINDOW_SAMPLES: usize = 48_000; // 1.0 s at 48 kHz
pub const CALIBRATION_SAMPLES: usize = 144_000; // 3.0 s at 48 kHz

pub const QUIET_PEAK_DBFS_MAX: f64 = -50.0;
pub const QUIET_RMS_STD_DB_MAX: f64 = 3.0;
pub const REQUIRED_DEBOUNCE_WINDOWS: u32 = 2; // ~2 s of agreeing quiet windows

const FEATURE_DIM: usize = 16;
const MIN_CLASS_MARGIN: f64 = 0.6;
const MAX_ACCEPT_DISTANCE: f64 = 8.0;
const EPS: f64 = 1e-18;
const DB_FLOOR: f64 = -140.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedInstrument {
    Bass,
    Guitar,
}

impl DetectedInstrument {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bass => "bass",
            Self::Guitar => "guitar",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Bass => "Bass",
            Self::Guitar => "Guitar",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bass" => Some(Self::Bass),
            "guitar" | "gtr" => Some(Self::Guitar),
            _ => None,
        }
    }

    pub const fn to_lick_instrument(self) -> LickInstrument {
        match self {
            Self::Bass => LickInstrument::Bass,
            Self::Guitar => LickInstrument::Guitar,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileClass {
    Unplugged,
    Guitar,
    Bass,
}

impl ProfileClass {
    pub const ALL: &'static [Self] = &[Self::Unplugged, Self::Guitar, Self::Bass];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Unplugged => "Unplugged",
            Self::Guitar => "Guitar",
            Self::Bass => "Bass",
        }
    }

    pub const fn to_physical_state(self) -> PhysicalState {
        match self {
            Self::Unplugged => PhysicalState::Unplugged,
            Self::Guitar => PhysicalState::Guitar,
            Self::Bass => PhysicalState::Bass,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Unplugged | Self::Guitar => Self::Unplugged,
            Self::Bass => Self::Guitar,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Unplugged => Self::Guitar,
            Self::Guitar | Self::Bass => Self::Bass,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalState {
    Bass,
    Guitar,
    Unplugged,
    Ambiguous,
    Playing,
}

impl PhysicalState {
    pub const fn as_detected(self) -> Option<DetectedInstrument> {
        match self {
            Self::Bass => Some(DetectedInstrument::Bass),
            Self::Guitar => Some(DetectedInstrument::Guitar),
            Self::Unplugged | Self::Ambiguous | Self::Playing => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusriteAlsaState {
    pub channel: u8,
    pub inst: bool,
    pub air: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetectionState {
    Off,
    Uncalibrated,
    Unavailable(String),
    Active {
        effective_instrument: Option<DetectedInstrument>,
        physical_state: PhysicalState,
        manual_override: bool,
        pending_switch: Option<DetectedInstrument>,
        alsa_mismatch: Option<String>,
    },
}

impl DetectionState {
    pub const fn effective_instrument(&self) -> Option<DetectedInstrument> {
        match self {
            Self::Active {
                effective_instrument,
                ..
            } => *effective_instrument,
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuietGateResult {
    pub is_quiet: bool,
    pub peak_dbfs: f64,
    pub frame_rms_std_db: f64,
    pub clipping: bool,
}

/// Evaluate whether a mono 48 kHz buffer is quiet and steady enough for noise-floor analysis.
/// Rejects playing, cable-plug pops, and abrupt transients.
pub fn evaluate_quiet_gate(samples: &[f32]) -> QuietGateResult {
    if samples.is_empty() {
        return QuietGateResult {
            is_quiet: false,
            peak_dbfs: DB_FLOOR,
            frame_rms_std_db: 0.0,
            clipping: false,
        };
    }

    let mut peak = 0.0f64;
    for &s in samples {
        let a = (s as f64).abs();
        if a > peak {
            peak = a;
        }
    }
    let peak_dbfs = amp_to_db(peak);
    let clipping = peak >= 0.99;

    let mut frame_dbs = Vec::new();
    let frame_len = QUIET_FRAME_SAMPLES.min(samples.len());
    let mut offset = 0usize;
    while offset + frame_len <= samples.len() {
        let slice = &samples[offset..offset + frame_len];
        let mut sum_sq = 0.0f64;
        for &s in slice {
            let v = s as f64;
            sum_sq += v * v;
        }
        let rms = (sum_sq / slice.len() as f64).sqrt();
        frame_dbs.push(amp_to_db(rms));
        offset += frame_len;
    }

    let frame_rms_std_db = if frame_dbs.len() >= 2 {
        let mean = frame_dbs.iter().sum::<f64>() / frame_dbs.len() as f64;
        let var = frame_dbs
            .iter()
            .map(|x| {
                let d = *x - mean;
                d * d
            })
            .sum::<f64>()
            / frame_dbs.len() as f64;
        var.sqrt()
    } else {
        0.0
    };

    let is_quiet = peak_dbfs < QUIET_PEAK_DBFS_MAX && frame_rms_std_db < QUIET_RMS_STD_DB_MAX;
    QuietGateResult {
        is_quiet,
        peak_dbfs,
        frame_rms_std_db,
        clipping,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoiseFeatures {
    pub rms_dbfs: f64,
    pub broadband_dbfs: f64,
    pub hum_50_dbfs: f64,
    pub hum_50_snr_db: f64,
    pub hum_odd_dbfs: f64,
    pub hum_even_dbfs: f64,
    pub res_peak_hz: f64,
    pub res_peak_prominence_db: f64,
    pub spectral_tilt_db_oct: f64,
    pub band_levels_rel_db: [f64; 7],
}

impl NoiseFeatures {
    pub fn as_vector(&self) -> [f64; FEATURE_DIM] {
        [
            self.rms_dbfs,
            self.broadband_dbfs,
            self.hum_50_dbfs,
            self.hum_50_snr_db,
            self.hum_odd_dbfs,
            self.hum_even_dbfs,
            self.res_peak_hz.max(500.0).log2(),
            self.res_peak_prominence_db,
            self.spectral_tilt_db_oct,
            self.band_levels_rel_db[0],
            self.band_levels_rel_db[1],
            self.band_levels_rel_db[2],
            self.band_levels_rel_db[3],
            self.band_levels_rel_db[4],
            self.band_levels_rel_db[5],
            self.band_levels_rel_db[6],
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileTake {
    pub features: NoiseFeatures,
    #[serde(default)]
    pub alsa_state: Option<FocusriteAlsaState>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstrumentProfiles {
    #[serde(default = "default_profiles_version")]
    pub version: u32,
    #[serde(default)]
    pub unplugged: Vec<ProfileTake>,
    #[serde(default)]
    pub guitar: Vec<ProfileTake>,
    #[serde(default)]
    pub bass: Vec<ProfileTake>,
}

const fn default_profiles_version() -> u32 {
    1
}

impl Default for InstrumentProfiles {
    fn default() -> Self {
        Self {
            version: default_profiles_version(),
            unplugged: Vec::new(),
            guitar: Vec::new(),
            bass: Vec::new(),
        }
    }
}

impl InstrumentProfiles {
    pub fn is_calibrated(&self) -> bool {
        !self.unplugged.is_empty() && !self.guitar.is_empty() && !self.bass.is_empty()
    }

    pub fn takes(&self, class: ProfileClass) -> &[ProfileTake] {
        match class {
            ProfileClass::Unplugged => &self.unplugged,
            ProfileClass::Guitar => &self.guitar,
            ProfileClass::Bass => &self.bass,
        }
    }

    pub fn take_count(&self, class: ProfileClass) -> usize {
        self.takes(class).len()
    }

    pub fn add_take(&mut self, class: ProfileClass, take: ProfileTake) {
        match class {
            ProfileClass::Unplugged => self.unplugged.push(take),
            ProfileClass::Guitar => self.guitar.push(take),
            ProfileClass::Bass => self.bass.push(take),
        }
    }

    pub fn clear_class(&mut self, class: ProfileClass) {
        match class {
            ProfileClass::Unplugged => self.unplugged.clear(),
            ProfileClass::Guitar => self.guitar.clear(),
            ProfileClass::Bass => self.bass.clear(),
        }
    }

    /// Return the most recently recorded ALSA `INST`/`AIR` snapshot across takes, if any.
    pub fn expected_alsa_state(&self) -> Option<FocusriteAlsaState> {
        self.bass
            .iter()
            .rev()
            .chain(self.guitar.iter().rev())
            .chain(self.unplugged.iter().rev())
            .find_map(|t| t.alsa_state.clone())
    }
}

pub fn load_profiles(path: &Path) -> InstrumentProfiles {
    let Ok(text) = fs::read_to_string(path) else {
        return InstrumentProfiles::default();
    };
    serde_json::from_str::<InstrumentProfiles>(&text).unwrap_or_default()
}

pub fn save_profiles(path: &Path, profiles: &InstrumentProfiles) -> io::Result<()> {
    let val = serde_json::to_value(profiles)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    atomic_write_json(path, &val)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClassificationResult {
    pub class: Option<ProfileClass>,
    pub best_distance: f64,
    pub margin: f64,
}

/// Domain scale floors prevent division by tiny variance when a class has a single take.
const FEATURE_SCALE_FLOORS: [f64; FEATURE_DIM] = [
    4.0,  // rms_dbfs
    4.0,  // broadband_dbfs
    5.0,  // hum_50_dbfs
    5.0,  // hum_50_snr_db
    5.0,  // hum_odd_dbfs
    5.0,  // hum_even_dbfs
    0.25, // log2(res_peak_hz)
    3.0,  // res_peak_prominence_db
    2.0,  // spectral_tilt_db_oct
    3.0,  // band 20-120
    3.0,  // band 120-500
    3.0,  // band 500-1500
    3.0,  // band 1500-3500
    3.0,  // band 3500-7000
    3.0,  // band 7000-16000
    3.0,  // band 16000-22000
];

/// Classify a quiet window's features against calibrated multi-take profiles using
/// standardized minimum-distance-to-take with an explicit confidence margin.
pub fn classify_features(
    features: &NoiseFeatures,
    profiles: &InstrumentProfiles,
) -> ClassificationResult {
    if !profiles.is_calibrated() {
        return ClassificationResult {
            class: None,
            best_distance: f64::INFINITY,
            margin: 0.0,
        };
    }

    let all_vecs: Vec<[f64; FEATURE_DIM]> = ProfileClass::ALL
        .iter()
        .flat_map(|c| profiles.takes(*c).iter().map(|t| t.features.as_vector()))
        .collect();
    let n = all_vecs.len() as f64;
    let mut means = [0.0f64; FEATURE_DIM];
    for v in &all_vecs {
        for i in 0..FEATURE_DIM {
            means[i] += v[i];
        }
    }
    for m in &mut means {
        *m /= n;
    }

    let mut scales = FEATURE_SCALE_FLOORS;
    for i in 0..FEATURE_DIM {
        let var = all_vecs
            .iter()
            .map(|v| {
                let d = v[i] - means[i];
                d * d
            })
            .sum::<f64>()
            / n;
        let std_dev = var.sqrt();
        if std_dev > scales[i] {
            scales[i] = std_dev;
        }
    }

    let query = features.as_vector();
    let mut class_dists: Vec<(ProfileClass, f64)> = ProfileClass::ALL
        .iter()
        .map(|&class| {
            let min_d = profiles
                .takes(class)
                .iter()
                .map(|take| {
                    let tv = take.features.as_vector();
                    let mut sum_sq = 0.0f64;
                    for i in 0..FEATURE_DIM {
                        let z = (query[i] - tv[i]) / scales[i];
                        sum_sq += z * z;
                    }
                    sum_sq.sqrt()
                })
                .fold(f64::INFINITY, f64::min);
            (class, min_d)
        })
        .collect();

    class_dists.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (best_class, d1) = class_dists[0];
    let d2 = class_dists[1].1;
    let margin = (d2 - d1).max(0.0);

    let accepted = d1 <= MAX_ACCEPT_DISTANCE && margin >= MIN_CLASS_MARGIN;
    ClassificationResult {
        class: if accepted { Some(best_class) } else { None },
        best_distance: d1,
        margin,
    }
}

/// Extract the 16 silent noise-floor features from a mono 48 kHz PCM buffer using a
/// radix-2 Welch Hann PSD (`FFT_SIZE = 16_384`, 50% overlap, 2.93 Hz bin spacing).
pub fn extract_noise_features(samples: &[f32], sample_rate: f64) -> Option<NoiseFeatures> {
    if samples.len() < 256 || sample_rate <= 0.0 {
        return None;
    }

    let mut sum_sq = 0.0f64;
    for &s in samples {
        let v = s as f64;
        sum_sq += v * v;
    }
    let rms_dbfs = amp_to_db((sum_sq / samples.len() as f64).sqrt());

    let n_fft = FFT_SIZE;
    let bin_hz = sample_rate / n_fft as f64;
    let num_bins = n_fft / 2 + 1;
    let hann = hann_window(n_fft);
    let win_power_sum: f64 = hann.iter().map(|w| w * w).sum();
    let norm = 1.0 / win_power_sum.max(EPS);

    let mut psd = vec![0.0f64; num_bins];
    let mut real = vec![0.0f64; n_fft];
    let mut imag = vec![0.0f64; n_fft];
    let mut segments = 0usize;

    let mut start = 0usize;
    loop {
        real.fill(0.0);
        imag.fill(0.0);
        let avail = samples.len().saturating_sub(start).min(n_fft);
        for i in 0..avail {
            real[i] = samples[start + i] as f64 * hann[i];
        }
        fft_in_place(&mut real, &mut imag);
        for k in 0..num_bins {
            let mag2 = real[k] * real[k] + imag[k] * imag[k];
            let scale = if k == 0 || k == n_fft / 2 { 1.0 } else { 2.0 };
            psd[k] += scale * mag2 * norm;
        }
        segments += 1;
        if start + n_fft >= samples.len() {
            break;
        }
        start += FFT_HOP;
    }

    let inv_seg = 1.0 / segments as f64;
    for p in &mut psd {
        *p *= inv_seg;
    }

    let is_hum_notch = |freq: f64| -> bool {
        if !(45.0..=755.0).contains(&freq) {
            return false;
        }
        for k in 1..=15 {
            let h = 50.0 * k as f64;
            if (freq - h).abs() <= 5.0 {
                return true;
            }
        }
        false
    };

    let sum_band_power = |lo_hz: f64, hi_hz: f64, notch: bool| -> f64 {
        let lo = (lo_hz / bin_hz).ceil().max(1.0) as usize;
        let hi = ((hi_hz / bin_hz).floor() as usize).min(num_bins - 1);
        let mut sum = 0.0f64;
        for (k, &p) in psd.iter().enumerate().take(hi + 1).skip(lo) {
            let f = k as f64 * bin_hz;
            if notch && is_hum_notch(f) {
                continue;
            }
            sum += p;
        }
        sum
    };

    let broadband_power = sum_band_power(20.0, 22_000.0, true);
    let broadband_dbfs = power_to_db(broadband_power);

    let hum_50_power = sum_band_power(45.0, 55.0, false);
    let hum_50_dbfs = power_to_db(hum_50_power);

    // 50 Hz SNR vs median bin power across 35-44 Hz and 56-65 Hz
    let mut ref_bins = Vec::new();
    for (k, &p) in psd.iter().enumerate().take(num_bins).skip(1) {
        let f = k as f64 * bin_hz;
        if (35.0..=44.0).contains(&f) || (56.0..=65.0).contains(&f) {
            ref_bins.push(p);
        }
    }
    let ref_median = median(&mut ref_bins).max(EPS);
    let hum_50_peak = {
        let lo = (45.0 / bin_hz).ceil().max(1.0) as usize;
        let hi = ((55.0 / bin_hz).floor() as usize).min(num_bins - 1);
        psd[lo..=hi].iter().copied().fold(0.0f64, f64::max)
    };
    let hum_50_snr_db = power_to_db(hum_50_peak) - power_to_db(ref_median);

    let hum_odd_power = [150.0, 250.0, 350.0, 450.0]
        .iter()
        .map(|&f| sum_band_power(f - 5.0, f + 5.0, false))
        .sum::<f64>();
    let hum_even_power = [100.0, 200.0, 300.0, 400.0]
        .iter()
        .map(|&f| sum_band_power(f - 5.0, f + 5.0, false))
        .sum::<f64>();
    let hum_odd_dbfs = power_to_db(hum_odd_power);
    let hum_even_dbfs = power_to_db(hum_even_power);

    // Resonant peak: 150 Hz moving-average smoothed PSD over 1-10 kHz
    let smooth_half = ((75.0 / bin_hz).round() as usize).max(1);
    let res_lo = (1_000.0 / bin_hz).ceil().max(1.0) as usize;
    let res_hi = ((10_000.0 / bin_hz).floor() as usize).min(num_bins - 1);
    let mut smoothed_db = Vec::with_capacity(res_hi.saturating_sub(res_lo) + 1);
    let mut peak_hz = 1_000.0;
    let mut peak_db = DB_FLOOR;
    for k in res_lo..=res_hi {
        let w_lo = k.saturating_sub(smooth_half);
        let w_hi = (k + smooth_half).min(num_bins - 1);
        let mut s = 0.0f64;
        for &val in &psd[w_lo..=w_hi] {
            s += val;
        }
        let avg_db = power_to_db(s / (w_hi - w_lo + 1) as f64);
        smoothed_db.push(avg_db);
        if avg_db > peak_db {
            peak_db = avg_db;
            peak_hz = k as f64 * bin_hz;
        }
    }
    let res_median_db = median(&mut smoothed_db);
    let res_peak_prominence_db = (peak_db - res_median_db).max(0.0);

    // Spectral tilt (dB/octave) over 0.5-16 kHz (notched)
    let tilt_lo = (500.0 / bin_hz).ceil().max(1.0) as usize;
    let tilt_hi = ((16_000.0 / bin_hz).floor() as usize).min(num_bins - 1);
    let (mut sx, mut sy, mut sxx, mut sxy, mut count) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (k, &p) in psd.iter().enumerate().take(tilt_hi + 1).skip(tilt_lo) {
        let f = k as f64 * bin_hz;
        if is_hum_notch(f) {
            continue;
        }
        let x = f.log2();
        let y = power_to_db(p);
        sx += x;
        sy += y;
        sxx += x * x;
        sxy += x * y;
        count += 1.0;
    }
    let denom = count * sxx - sx * sx;
    let spectral_tilt_db_oct = if denom.abs() > EPS {
        (count * sxy - sx * sy) / denom
    } else {
        0.0
    };

    // 7 relative notched bands minus broadband_dbfs
    const BANDS: [(f64, f64); 7] = [
        (20.0, 120.0),
        (120.0, 500.0),
        (500.0, 1_500.0),
        (1_500.0, 3_500.0),
        (3_500.0, 7_000.0),
        (7_000.0, 16_000.0),
        (16_000.0, 22_000.0),
    ];
    let mut band_levels_rel_db = [0.0f64; 7];
    for (i, &(lo, hi)) in BANDS.iter().enumerate() {
        band_levels_rel_db[i] = power_to_db(sum_band_power(lo, hi, true)) - broadband_dbfs;
    }

    Some(NoiseFeatures {
        rms_dbfs,
        broadband_dbfs,
        hum_50_dbfs,
        hum_50_snr_db,
        hum_odd_dbfs,
        hum_even_dbfs,
        res_peak_hz: peak_hz,
        res_peak_prominence_db,
        spectral_tilt_db_oct,
        band_levels_rel_db,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateTransition {
    pub state_changed: bool,
    pub commit_switch: Option<DetectedInstrument>,
}

/// Pure-domain debounce, manual-override, Unplugged-hold, and busy-session state machine.
pub struct DetectorStateMachine {
    enabled: bool,
    calibrated: bool,
    unavailable_reason: Option<String>,
    effective_instrument: Option<DetectedInstrument>,
    physical_state: PhysicalState,
    candidate_class: Option<ProfileClass>,
    candidate_streak: u32,
    manual_override: bool,
    override_anchor: Option<DetectedInstrument>,
    session_busy: bool,
    pending_switch: Option<DetectedInstrument>,
    alsa_mismatch: Option<String>,
}

impl Default for DetectorStateMachine {
    fn default() -> Self {
        Self::new(false, false)
    }
}

impl DetectorStateMachine {
    pub fn new(enabled: bool, calibrated: bool) -> Self {
        Self {
            enabled,
            calibrated,
            unavailable_reason: None,
            effective_instrument: None,
            physical_state: PhysicalState::Unplugged,
            candidate_class: None,
            candidate_streak: 0,
            manual_override: false,
            override_anchor: None,
            session_busy: false,
            pending_switch: None,
            alsa_mismatch: None,
        }
    }

    pub fn state(&self) -> DetectionState {
        if !self.enabled {
            return DetectionState::Off;
        }
        if !self.calibrated {
            return DetectionState::Uncalibrated;
        }
        if let Some(ref reason) = self.unavailable_reason {
            return DetectionState::Unavailable(reason.clone());
        }
        DetectionState::Active {
            effective_instrument: self.effective_instrument,
            physical_state: self.physical_state,
            manual_override: self.manual_override,
            pending_switch: self.pending_switch,
            alsa_mismatch: self.alsa_mismatch.clone(),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) -> bool {
        if self.enabled == enabled {
            return false;
        }
        self.enabled = enabled;
        self.candidate_class = None;
        self.candidate_streak = 0;
        if !enabled {
            self.pending_switch = None;
        }
        true
    }

    pub fn set_calibrated(&mut self, calibrated: bool) -> bool {
        if self.calibrated == calibrated {
            return false;
        }
        self.calibrated = calibrated;
        self.candidate_class = None;
        self.candidate_streak = 0;
        true
    }

    pub fn set_unavailable(&mut self, reason: Option<String>) -> bool {
        if self.unavailable_reason == reason {
            return false;
        }
        self.unavailable_reason = reason;
        self.candidate_class = None;
        self.candidate_streak = 0;
        true
    }

    pub fn set_alsa_mismatch(&mut self, mismatch: Option<String>) -> bool {
        if self.alsa_mismatch == mismatch {
            return false;
        }
        self.alsa_mismatch = mismatch;
        true
    }

    /// Seed the initial active instrument on startup restore without triggering a switch.
    pub fn seed_effective_instrument(&mut self, inst: Option<DetectedInstrument>) -> bool {
        if self.effective_instrument == inst {
            return false;
        }
        self.effective_instrument = inst;
        true
    }

    pub fn on_manual_override(&mut self) -> bool {
        if self.manual_override {
            return false;
        }
        self.manual_override = true;
        self.override_anchor = self.physical_state.as_detected();
        self.pending_switch = None;
        true
    }

    pub fn resume_auto(&mut self) -> StateTransition {
        let prev = self.state();
        self.manual_override = false;
        self.override_anchor = None;
        let mut commit_switch = None;
        if let Some(phys) = self.physical_state.as_detected()
            && self.effective_instrument != Some(phys)
        {
            if self.session_busy {
                self.pending_switch = Some(phys);
            } else {
                self.effective_instrument = Some(phys);
                self.pending_switch = None;
                commit_switch = Some(phys);
            }
        }
        StateTransition {
            state_changed: self.state() != prev,
            commit_switch,
        }
    }

    pub fn set_session_busy(&mut self, busy: bool) -> StateTransition {
        let prev = self.state();
        self.session_busy = busy;
        let mut commit_switch = None;
        if !busy
            && let Some(pending) = self.pending_switch.take()
            && !self.manual_override
            && self.effective_instrument != Some(pending)
        {
            self.effective_instrument = Some(pending);
            commit_switch = Some(pending);
        }
        StateTransition {
            state_changed: self.state() != prev,
            commit_switch,
        }
    }

    pub fn confirm_pending_switch(&mut self) -> StateTransition {
        let prev = self.state();
        let mut commit_switch = None;
        if let Some(pending) = self.pending_switch.take() {
            self.manual_override = false;
            self.override_anchor = None;
            self.effective_instrument = Some(pending);
            commit_switch = Some(pending);
        }
        StateTransition {
            state_changed: self.state() != prev,
            commit_switch,
        }
    }

    pub fn on_playing_window(&mut self) -> StateTransition {
        if !self.enabled || !self.calibrated || self.unavailable_reason.is_some() {
            return StateTransition::default();
        }
        let prev = self.state();
        self.candidate_class = None;
        self.candidate_streak = 0;
        self.physical_state = PhysicalState::Playing;
        StateTransition {
            state_changed: self.state() != prev,
            commit_switch: None,
        }
    }

    pub fn on_quiet_classification(&mut self, result: Option<ProfileClass>) -> StateTransition {
        if !self.enabled || !self.calibrated || self.unavailable_reason.is_some() {
            return StateTransition::default();
        }
        let prev = self.state();
        let Some(class) = result else {
            self.candidate_class = None;
            self.candidate_streak = 0;
            self.physical_state = PhysicalState::Ambiguous;
            return StateTransition {
                state_changed: self.state() != prev,
                commit_switch: None,
            };
        };

        if self.candidate_class == Some(class) {
            self.candidate_streak = self.candidate_streak.saturating_add(1);
        } else {
            self.candidate_class = Some(class);
            self.candidate_streak = 1;
        }

        if self.candidate_streak < REQUIRED_DEBOUNCE_WINDOWS {
            return StateTransition::default();
        }

        // Debounced commit of the new physical class.
        let next_phys = class.to_physical_state();
        self.physical_state = next_phys;

        let mut commit_switch = None;
        if let Some(inst) = next_phys.as_detected() {
            if self.manual_override {
                // Only clear override when a *different* physical Bass/Guitar commits.
                if self.override_anchor != Some(inst) {
                    self.manual_override = false;
                    self.override_anchor = None;
                }
            }
            if !self.manual_override && self.effective_instrument != Some(inst) {
                if self.session_busy {
                    self.pending_switch = Some(inst);
                } else {
                    self.effective_instrument = Some(inst);
                    self.pending_switch = None;
                    commit_switch = Some(inst);
                }
            }
        }
        // Unplugged holds `effective_instrument` and never switches session state.

        StateTransition {
            state_changed: self.state() != prev,
            commit_switch,
        }
    }
}

/// Flip `no_bass` <-> `no_guitar` when the target mix is available on the current Song.
/// Leaves `full`, `isolated_*`, `no_vocals`, `no_drums`, and missing mixes untouched.
pub fn resolve_detected_mix_mode(
    current_mode: &str,
    detected: DetectedInstrument,
    has_track: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    let target = match (current_mode, detected) {
        ("no_bass", DetectedInstrument::Guitar) => "no_guitar",
        ("no_guitar", DetectedInstrument::Bass) => "no_bass",
        _ => return None,
    };
    has_track(target).then_some(target)
}

/// Pure-domain summary of every session parameter to align when a physical instrument commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstrumentSwitchPlan {
    pub instrument: DetectedInstrument,
    pub next_mix_mode: Option<&'static str>,
    pub next_tuning_midi: Vec<i32>,
    pub default_lick_instrument: LickInstrument,
}

pub fn plan_instrument_switch(
    instrument: DetectedInstrument,
    current_mix_mode: &str,
    has_track: impl Fn(&str) -> bool,
    bass_tuning_midi: &[i32],
    guitar_tuning_midi: &[i32],
) -> InstrumentSwitchPlan {
    let next_mix_mode = resolve_detected_mix_mode(current_mix_mode, instrument, has_track);
    let next_tuning_midi = match instrument {
        DetectedInstrument::Bass => bass_tuning_midi.to_vec(),
        DetectedInstrument::Guitar => guitar_tuning_midi.to_vec(),
    };
    InstrumentSwitchPlan {
        instrument,
        next_mix_mode,
        next_tuning_midi,
        default_lick_instrument: instrument.to_lick_instrument(),
    }
}

fn amp_to_db(amp: f64) -> f64 {
    20.0 * amp.max(EPS).log10()
}

fn power_to_db(power: f64) -> f64 {
    10.0 * power.max(EPS).log10()
}

fn hann_window(n: usize) -> Vec<f64> {
    if n <= 1 {
        return vec![1.0; n];
    }
    let denom = (n - 1) as f64;
    (0..n)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / denom).cos()))
        .collect()
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return DB_FLOOR;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 0 {
        0.5 * (values[mid - 1] + values[mid])
    } else {
        values[mid]
    }
}

/// Iterative Cooley-Tukey radix-2 FFT (requires `real.len()` to be a power of two).
fn fft_in_place(real: &mut [f64], imag: &mut [f64]) {
    let n = real.len();
    debug_assert!(n.is_power_of_two());
    debug_assert_eq!(n, imag.len());

    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            real.swap(i, j);
            imag.swap(i, j);
        }
    }

    // Butterfly stages
    let mut len = 2usize;
    while len <= n {
        let half = len / 2;
        let angle = -2.0 * PI / len as f64;
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();
        let mut i = 0usize;
        while i < n {
            let mut w_re = 1.0f64;
            let mut w_im = 0.0f64;
            for k in 0..half {
                let u_re = real[i + k];
                let u_im = imag[i + k];
                let v_re = real[i + k + half] * w_re - imag[i + k + half] * w_im;
                let v_im = real[i + k + half] * w_im + imag[i + k + half] * w_re;
                real[i + k] = u_re + v_re;
                imag[i + k] = u_im + v_im;
                real[i + k + half] = u_re - v_re;
                imag[i + k + half] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
            i += len;
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "maple-inst-detect-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn db_to_amp(db: f64) -> f64 {
        10.0f64.powf(db / 20.0)
    }

    fn synth_lcg_noise(len: usize, seed: u64, amp: f64) -> Vec<f32> {
        let mut s = seed;
        (0..len)
            .map(|_| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let u = ((s >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0;
                (u * amp) as f32
            })
            .collect()
    }

    fn add_sine(buf: &mut [f32], freq_hz: f64, amp: f64, sr: f64) {
        for (i, sample) in buf.iter_mut().enumerate() {
            let t = i as f64 / sr;
            *sample += (amp * (2.0 * PI * freq_hz * t).sin()) as f32;
        }
    }

    #[test]
    fn quiet_gate_rejects_playing_and_cable_pop_transients() {
        let sr = DETECTION_SAMPLE_RATE;
        let quiet = synth_lcg_noise(EVAL_WINDOW_SAMPLES, 1, db_to_amp(-85.0));
        assert!(evaluate_quiet_gate(&quiet).is_quiet);

        let mut playing = quiet.clone();
        add_sine(&mut playing, 110.0, db_to_amp(-18.0), sr);
        let play_res = evaluate_quiet_gate(&playing);
        assert!(!play_res.is_quiet);
        assert!(play_res.peak_dbfs > -50.0);

        // Short cable-plug transient pushes peak > -50 dBFS and frame RMS std >= 3 dB.
        let mut pop = synth_lcg_noise(EVAL_WINDOW_SAMPLES, 2, db_to_amp(-95.0));
        for sample in pop.iter_mut().take(1_200) {
            *sample = 0.05;
        }
        let pop_res = evaluate_quiet_gate(&pop);
        assert!(!pop_res.is_quiet);
    }

    #[test]
    fn feature_extraction_separates_unplugged_guitar_and_bass_waveforms() {
        let sr = DETECTION_SAMPLE_RATE;
        let n = EVAL_WINDOW_SAMPLES;

        // Unplugged: ~-105 dBFS flat noise
        let unplugged = synth_lcg_noise(n, 10, db_to_amp(-105.0));
        // Passive guitar: -90 dBFS noise + strong 50 Hz hum + 4.5 kHz resonant peak
        let mut guitar = synth_lcg_noise(n, 20, db_to_amp(-90.0));
        add_sine(&mut guitar, 50.0, db_to_amp(-72.0), sr);
        add_sine(&mut guitar, 150.0, db_to_amp(-82.0), sr);
        add_sine(&mut guitar, 4_500.0, db_to_amp(-83.0), sr);
        // Active bass: -80 dBFS hiss + low hum + 9 kHz resonant peak
        let mut bass = synth_lcg_noise(n, 30, db_to_amp(-80.0));
        add_sine(&mut bass, 9_000.0, db_to_amp(-76.0), sr);

        let f_unp = extract_noise_features(&unplugged, sr).expect("unplugged features");
        let f_gtr = extract_noise_features(&guitar, sr).expect("guitar features");
        let f_bass = extract_noise_features(&bass, sr).expect("bass features");

        assert!(f_gtr.hum_50_snr_db > f_unp.hum_50_snr_db + 10.0);
        assert!(f_gtr.hum_50_snr_db > f_bass.hum_50_snr_db + 10.0);
        assert!(f_gtr.res_peak_hz > 3_500.0 && f_gtr.res_peak_hz < 6_500.0);
        assert!(f_bass.res_peak_hz > 8_000.0 && f_bass.res_peak_hz < 10_000.0);
        assert!(f_bass.broadband_dbfs > f_unp.broadband_dbfs + 15.0);

        let mut profiles = InstrumentProfiles::default();
        profiles.add_take(
            ProfileClass::Unplugged,
            ProfileTake {
                features: f_unp,
                alsa_state: Some(FocusriteAlsaState {
                    channel: 1,
                    inst: true,
                    air: true,
                }),
                label: None,
            },
        );
        profiles.add_take(
            ProfileClass::Guitar,
            ProfileTake {
                features: f_gtr,
                alsa_state: None,
                label: Some("pos 1".into()),
            },
        );
        profiles.add_take(
            ProfileClass::Bass,
            ProfileTake {
                features: f_bass,
                alsa_state: None,
                label: Some("live".into()),
            },
        );

        // Blind test with fresh noise seeds
        let unp_test =
            extract_noise_features(&synth_lcg_noise(n, 101, db_to_amp(-105.0)), sr).unwrap();
        let mut gtr_test_pcm = synth_lcg_noise(n, 202, db_to_amp(-89.0));
        add_sine(&mut gtr_test_pcm, 50.0, db_to_amp(-71.0), sr);
        add_sine(&mut gtr_test_pcm, 150.0, db_to_amp(-81.0), sr);
        add_sine(&mut gtr_test_pcm, 4_500.0, db_to_amp(-82.0), sr);
        let gtr_test = extract_noise_features(&gtr_test_pcm, sr).unwrap();

        let mut bass_test_pcm = synth_lcg_noise(n, 303, db_to_amp(-79.0));
        add_sine(&mut bass_test_pcm, 9_000.0, db_to_amp(-75.0), sr);
        let bass_test = extract_noise_features(&bass_test_pcm, sr).unwrap();

        assert_eq!(
            classify_features(&unp_test, &profiles).class,
            Some(ProfileClass::Unplugged)
        );
        assert_eq!(
            classify_features(&gtr_test, &profiles).class,
            Some(ProfileClass::Guitar)
        );
        assert_eq!(
            classify_features(&bass_test, &profiles).class,
            Some(ProfileClass::Bass)
        );

        // Ambiguous midpoint reading between Guitar and Bass is rejected (never flips erroneously).
        let gtr_v = &profiles.guitar[0].features;
        let bass_v = &profiles.bass[0].features;
        let mid = NoiseFeatures {
            rms_dbfs: 0.5 * (gtr_v.rms_dbfs + bass_v.rms_dbfs),
            broadband_dbfs: 0.5 * (gtr_v.broadband_dbfs + bass_v.broadband_dbfs),
            hum_50_dbfs: 0.5 * (gtr_v.hum_50_dbfs + bass_v.hum_50_dbfs),
            hum_50_snr_db: 0.5 * (gtr_v.hum_50_snr_db + bass_v.hum_50_snr_db),
            hum_odd_dbfs: 0.5 * (gtr_v.hum_odd_dbfs + bass_v.hum_odd_dbfs),
            hum_even_dbfs: 0.5 * (gtr_v.hum_even_dbfs + bass_v.hum_even_dbfs),
            res_peak_hz: 0.5 * (gtr_v.res_peak_hz + bass_v.res_peak_hz),
            res_peak_prominence_db: 0.5
                * (gtr_v.res_peak_prominence_db + bass_v.res_peak_prominence_db),
            spectral_tilt_db_oct: 0.5 * (gtr_v.spectral_tilt_db_oct + bass_v.spectral_tilt_db_oct),
            band_levels_rel_db: std::array::from_fn(|i| {
                0.5 * (gtr_v.band_levels_rel_db[i] + bass_v.band_levels_rel_db[i])
            }),
        };
        assert_eq!(classify_features(&mid, &profiles).class, None);
    }

    #[test]
    fn state_machine_debounces_holds_unplugged_defers_busy_and_respects_override() {
        let mut sm = DetectorStateMachine::new(true, true);
        sm.seed_effective_instrument(Some(DetectedInstrument::Bass));

        // First Guitar window alone does not commit (~2 s debounce).
        let t1 = sm.on_quiet_classification(Some(ProfileClass::Guitar));
        assert_eq!(t1.commit_switch, None);

        // Playing resets candidate streak.
        let _ = sm.on_playing_window();
        let t2 = sm.on_quiet_classification(Some(ProfileClass::Guitar));
        assert_eq!(t2.commit_switch, None);

        // Second agreeing Guitar window commits the switch.
        let t3 = sm.on_quiet_classification(Some(ProfileClass::Guitar));
        assert_eq!(t3.commit_switch, Some(DetectedInstrument::Guitar));
        assert_eq!(
            sm.state().effective_instrument(),
            Some(DetectedInstrument::Guitar)
        );

        // Unplugged updates physical state but holds Guitar.
        let _ = sm.on_quiet_classification(Some(ProfileClass::Unplugged));
        let t_unp = sm.on_quiet_classification(Some(ProfileClass::Unplugged));
        assert_eq!(t_unp.commit_switch, None);
        assert_eq!(
            sm.state().effective_instrument(),
            Some(DetectedInstrument::Guitar)
        );

        // Manual override blocks switching back to Guitar while still physically Guitar,
        // then clears when physically swapped to Bass.
        let _ = sm.on_quiet_classification(Some(ProfileClass::Guitar));
        let _ = sm.on_quiet_classification(Some(ProfileClass::Guitar));
        assert!(sm.on_manual_override());
        let t_same = sm.on_quiet_classification(Some(ProfileClass::Guitar));
        assert_eq!(t_same.commit_switch, None);

        // Swap to Bass while session busy -> queued in pending_switch.
        let _ = sm.set_session_busy(true);
        let _ = sm.on_quiet_classification(Some(ProfileClass::Bass));
        let t_busy = sm.on_quiet_classification(Some(ProfileClass::Bass));
        assert_eq!(t_busy.commit_switch, None);
        assert!(matches!(
            sm.state(),
            DetectionState::Active {
                pending_switch: Some(DetectedInstrument::Bass),
                manual_override: false,
                ..
            }
        ));

        // Stopping playback/recording applies pending switch cleanly.
        let t_done = sm.set_session_busy(false);
        assert_eq!(t_done.commit_switch, Some(DetectedInstrument::Bass));
    }

    #[test]
    fn profiles_round_trip_and_mix_orchestration() {
        let dir = temp_dir("persist");
        let path = dir.join("instrument_profiles.json");
        let f = extract_noise_features(
            &synth_lcg_noise(EVAL_WINDOW_SAMPLES, 7, db_to_amp(-95.0)),
            DETECTION_SAMPLE_RATE,
        )
        .unwrap();
        let mut profiles = InstrumentProfiles::default();
        assert!(!profiles.is_calibrated());
        for class in ProfileClass::ALL {
            profiles.add_take(
                *class,
                ProfileTake {
                    features: f.clone(),
                    alsa_state: Some(FocusriteAlsaState {
                        channel: 1,
                        inst: true,
                        air: true,
                    }),
                    label: Some(class.label().to_string()),
                },
            );
        }
        assert!(profiles.is_calibrated());
        save_profiles(&path, &profiles).unwrap();
        let reloaded = load_profiles(&path);
        assert_eq!(reloaded.version, profiles.version);
        assert!(reloaded.is_calibrated());
        for class in ProfileClass::ALL {
            let orig = profiles.takes(*class);
            let got = reloaded.takes(*class);
            assert_eq!(got.len(), orig.len());
            assert_eq!(got[0].alsa_state, orig[0].alsa_state);
            assert_eq!(got[0].label, orig[0].label);
            let ov = orig[0].features.as_vector();
            let gv = got[0].features.as_vector();
            for i in 0..FEATURE_DIM {
                assert!(
                    (ov[i] - gv[i]).abs() < 1e-12,
                    "feature {i} drift: {} vs {}",
                    ov[i],
                    gv[i]
                );
            }
        }
        assert_eq!(
            reloaded.expected_alsa_state(),
            Some(FocusriteAlsaState {
                channel: 1,
                inst: true,
                air: true,
            })
        );

        let tracks = ["full", "no_bass", "no_guitar", "isolated_bass"];
        let plan = plan_instrument_switch(
            DetectedInstrument::Guitar,
            "no_bass",
            |k| tracks.contains(&k),
            &[43, 38, 33, 28],
            &[64, 59, 55, 50, 45, 38],
        );
        assert_eq!(plan.next_mix_mode, Some("no_guitar"));
        assert_eq!(plan.next_tuning_midi, vec![64, 59, 55, 50, 45, 38]);
        assert_eq!(plan.default_lick_instrument, LickInstrument::Guitar);

        // Full and missing mixes stay untouched.
        assert_eq!(
            resolve_detected_mix_mode("full", DetectedInstrument::Guitar, |k| tracks.contains(&k)),
            None
        );
        assert_eq!(
            resolve_detected_mix_mode("no_bass", DetectedInstrument::Guitar, |k| k == "full"),
            None
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
