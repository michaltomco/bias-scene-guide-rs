//! Pure-Rust domain module for the **Lick Library** (`~/Documents/BIAS-FX2/licks/`).
//!
//! Zero `gtk4`, `cairo`, `libc`, or `std::process::Command` dependencies.

use crate::audio_io::{AudioPlayback, CHUNK_FRAMES, PlaybackProfile};
use crate::recall_buffer::{CHANNELS, RecallExportFormat, SAMPLE_RATE, export_recall_slice};
use crate::util::{atomic_write_json, read_json_optional};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LICK_CATALOG_VERSION: u32 = 1;
pub const SUPPORTED_AUDIO_EXTENSIONS: &[&str] = &["flac", "wav", "mp3", "ogg", "m4a", "opus"];

static NEXT_ID_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LickInstrument {
    Bass,
    Guitar,
}

impl LickInstrument {
    pub fn as_str(self) -> &'static str {
        match self {
            LickInstrument::Bass => "bass",
            LickInstrument::Guitar => "guitar",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LickInstrument::Bass => "Bass",
            LickInstrument::Guitar => "Guitar",
        }
    }

    pub fn from_str_lossy(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bass" => Some(LickInstrument::Bass),
            "guitar" => Some(LickInstrument::Guitar),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lick {
    pub id: String,
    pub title: String,
    pub file: String,
    pub duration_s: f64,
    pub created_at: String,
    pub instrument: Option<LickInstrument>,
    pub tuning: Option<String>,
    pub key: Option<String>,
    pub bpm: Option<u16>,
    pub tags: Vec<String>,
    pub notes: String,
    pub favorite: bool,
    pub preset_uuid: Option<String>,
    pub preset_name: Option<String>,
    pub song_slug: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LickCatalog {
    pub version: u32,
    pub licks: Vec<Lick>,
}

impl Default for LickCatalog {
    fn default() -> Self {
        Self {
            version: LICK_CATALOG_VERSION,
            licks: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LickMetadataPatch {
    pub title: String,
    pub instrument: Option<LickInstrument>,
    pub tuning: Option<String>,
    pub key: Option<String>,
    pub bpm: Option<u16>,
    pub tags: Vec<String>,
    pub notes: String,
    pub favorite: bool,
    pub preset_uuid: Option<String>,
    pub preset_name: Option<String>,
    pub song_slug: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LickView {
    pub lick: Lick,
    pub missing_file: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    pub missing_ids: HashSet<String>,
    pub unindexed_files: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LickSort {
    #[default]
    Newest,
    Title,
    Bpm,
}

impl LickSort {
    pub fn next(self) -> Self {
        match self {
            LickSort::Newest => LickSort::Title,
            LickSort::Title => LickSort::Bpm,
            LickSort::Bpm => LickSort::Newest,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LickSort::Newest => "Newest",
            LickSort::Title => "Title",
            LickSort::Bpm => "BPM",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LickFilter {
    pub search: String,
    pub favorites_only: bool,
    pub instrument: Option<LickInstrument>,
    pub tag: Option<String>,
}

/// Captured Song state when entering Lick Mode from a Song so `← <Song>` can restore it.
#[derive(Clone, Debug, PartialEq)]
pub struct LickReturnContext {
    pub song_slug: String,
    pub song_title: String,
    pub playhead_s: f64,
    pub preset_uuid: Option<String>,
    pub preset_set_id: Option<String>,
}

/// Preserve the original Song return context across `Lick -> Lick` switches.
pub fn enter_lick_mode_context(
    existing: Option<LickReturnContext>,
    current_song: Option<LickReturnContext>,
) -> Option<LickReturnContext> {
    existing.or(current_song)
}

/// Minimum duration (seconds) for an ephemeral session-only A–B loop in Lick Mode.
pub const LICK_EPHEMERAL_MIN_SPAN_S: f64 = 0.05;

/// Fixed time-based nudge step (seconds) for Lick Mode ephemeral A–B loop endpoints.
pub const LICK_EPHEMERAL_NUDGE_S: f64 = 0.10;

/// Tracks the last known BIAS FX 2 Preset UUID across Lick Mode transitions and
/// whether BIAS FX 2 has diverged from the return Song's setup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LickPresetTracker {
    tracked_preset_uuid: Option<String>,
    diverged_from_song: bool,
}

impl LickPresetTracker {
    #[cfg(test)]
    pub fn tracked_preset_uuid(&self) -> Option<&str> {
        self.tracked_preset_uuid.as_deref()
    }

    pub fn diverged_from_song(&self) -> bool {
        self.diverged_from_song
    }

    pub fn reset(&mut self) {
        self.tracked_preset_uuid = None;
        self.diverged_from_song = false;
    }

    /// Initialize tracking from the Song's standalone Preset (if any) and resolve
    /// whether entering the target Lick requires a MIDI Preset switch.
    pub fn enter_from_song(
        &mut self,
        song_preset_uuid: Option<&str>,
        target_lick_preset_uuid: Option<&str>,
        preset_exists: impl Fn(&str) -> bool,
    ) -> Option<String> {
        self.tracked_preset_uuid = song_preset_uuid
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.diverged_from_song = false;
        self.switch_lick(target_lick_preset_uuid, preset_exists)
    }

    /// Resolve whether switching to another Lick requires a MIDI Preset switch.
    /// Unlinked Licks and missing presets preserve `tracked_preset_uuid` and
    /// `diverged_from_song` unchanged.
    pub fn switch_lick(
        &mut self,
        target_lick_preset_uuid: Option<&str>,
        preset_exists: impl Fn(&str) -> bool,
    ) -> Option<String> {
        let target = target_lick_preset_uuid.filter(|s| !s.is_empty())?;
        if self.tracked_preset_uuid.as_deref() == Some(target) {
            return None;
        }
        if preset_exists(target) {
            self.tracked_preset_uuid = Some(target.to_string());
            self.diverged_from_song = true;
            Some(target.to_string())
        } else {
            None
        }
    }
}

/// Normalize an ephemeral A–B loop range for a Lick of duration `dur_s`.
/// Returns `None` if inputs are non-finite or the clamped span is narrower than 50 ms.
pub fn normalize_lick_ephemeral_loop(a_s: f64, b_s: f64, dur_s: f64) -> Option<(f64, f64)> {
    if !a_s.is_finite() || !b_s.is_finite() {
        return None;
    }
    let dur = dur_s.max(0.1);
    let lo = a_s.min(b_s).clamp(0.0, dur);
    let hi = a_s.max(b_s).clamp(0.0, dur);
    if hi - lo + 1e-9 >= LICK_EPHEMERAL_MIN_SPAN_S {
        Some((lo, hi))
    } else {
        None
    }
}

/// Result of applying a Song-independent A–B control action in Lick Mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LickAbCommand {
    MarkOnly(f64),
    SetRange {
        start_s: f64,
        end_s: f64,
        seek: bool,
    },
    Clear,
    NoOp,
}

/// Tracks the pending `A` marker for Song-independent ephemeral A–B loops in Lick Mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LickEphemeralLoopDraft {
    pub mark_a: Option<f64>,
}

impl LickEphemeralLoopDraft {
    pub fn clear(&mut self) {
        self.mark_a = None;
    }

    pub fn set_a(
        &mut self,
        pos_s: f64,
        dur_s: f64,
        active_loop: Option<(f64, f64)>,
    ) -> LickAbCommand {
        if !pos_s.is_finite() {
            return LickAbCommand::NoOp;
        }
        let dur = dur_s.max(0.1);
        let a = pos_s.clamp(0.0, dur);
        self.mark_a = Some(a);
        if let Some((_, lb)) = active_loop {
            if lb - a + 1e-9 >= LICK_EPHEMERAL_MIN_SPAN_S {
                LickAbCommand::SetRange {
                    start_s: a,
                    end_s: lb,
                    seek: false,
                }
            } else {
                // User placed A at/after existing B to start a new range; clear old
                // range while preserving `self.mark_a = Some(a)` for the next Set B.
                LickAbCommand::Clear
            }
        } else {
            LickAbCommand::MarkOnly(a)
        }
    }

    pub fn set_b(
        &mut self,
        pos_s: f64,
        dur_s: f64,
        active_loop: Option<(f64, f64)>,
    ) -> LickAbCommand {
        if !pos_s.is_finite() {
            return LickAbCommand::NoOp;
        }
        let a = self
            .mark_a
            .or_else(|| active_loop.map(|(la, _)| la))
            .unwrap_or(0.0);
        if let Some((lo, hi)) = normalize_lick_ephemeral_loop(a, pos_s, dur_s) {
            self.mark_a = Some(lo);
            LickAbCommand::SetRange {
                start_s: lo,
                end_s: hi,
                seek: false,
            }
        } else {
            LickAbCommand::NoOp
        }
    }

    pub fn nudge(
        &mut self,
        active_loop: Option<(f64, f64)>,
        is_start: bool,
        delta_s: f64,
        dur_s: f64,
    ) -> LickAbCommand {
        let Some((la, lb)) = active_loop else {
            return LickAbCommand::NoOp;
        };
        if !delta_s.is_finite() {
            return LickAbCommand::NoOp;
        }
        let dur = dur_s.max(0.1);
        let (new_a, new_b) = if is_start {
            let na = (la + delta_s).clamp(0.0, (lb - LICK_EPHEMERAL_MIN_SPAN_S).max(0.0));
            (na, lb)
        } else {
            let nb = (lb + delta_s).clamp((la + LICK_EPHEMERAL_MIN_SPAN_S).min(dur), dur);
            (la, nb)
        };
        if (new_a - la).abs() < 1e-6 && (new_b - lb).abs() < 1e-6 {
            return LickAbCommand::NoOp;
        }
        if let Some((lo, hi)) = normalize_lick_ephemeral_loop(new_a, new_b, dur_s) {
            self.mark_a = Some(lo);
            LickAbCommand::SetRange {
                start_s: lo,
                end_s: hi,
                seek: is_start,
            }
        } else {
            LickAbCommand::NoOp
        }
    }
}

pub fn generate_lick_id() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = NEXT_ID_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    format!("lick-{ms}-{seq}")
}

/// Format current UTC time as ISO-8601 `YYYY-MM-DDTHH:MM:SSZ` without external crates.
pub fn now_iso8601_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    unix_secs_to_iso8601(secs)
}

fn unix_secs_to_iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;

    // Howard Hinnant civil_from_days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

pub fn is_supported_audio_ext(ext: &str) -> bool {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    SUPPORTED_AUDIO_EXTENSIONS.contains(&lower.as_str())
}

pub fn is_supported_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_supported_audio_ext)
}

/// Reject path traversal, separators, drive prefixes, and empty names in `Lick.file`.
pub fn validate_lick_file_name(file: &str) -> Result<(), String> {
    if file.is_empty() {
        return Err("Lick file name cannot be empty".to_string());
    }
    if file == "." || file == ".." || file.contains("..") {
        return Err(format!("Invalid lick file name (path traversal): {file:?}"));
    }
    if file.contains('/') || file.contains('\\') || file.contains('\0') {
        return Err(format!(
            "Invalid lick file name (path separator not allowed): {file:?}"
        ));
    }
    // Reject Windows drive prefixes like "C:foo" or "C:".
    let bytes = file.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "Invalid lick file name (drive prefix not allowed): {file:?}"
        ));
    }
    let mut comps = Path::new(file).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(format!("Invalid lick file name: {file:?}")),
    }
}

pub fn slugify_ascii(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '_' {
            out.push('_');
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').trim_matches('_').to_string();
    if trimmed.is_empty() {
        "lick".to_string()
    } else {
        trimmed
    }
}

fn sanitize_id_for_filename(id: &str) -> String {
    let s: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = s.trim_matches('-').trim_matches('_');
    if trimmed.is_empty() {
        "lick".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Generate a collision-free `<id>-<slug>.<ext>` filename inside `licks_dir`.
pub fn sanitize_lick_filename(
    licks_dir: &Path,
    id: &str,
    title: &str,
    ext: &str,
    existing_files: &HashSet<String>,
) -> Result<String, String> {
    let clean_ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if !is_supported_audio_ext(&clean_ext) {
        return Err(format!("Unsupported audio extension: .{clean_ext}"));
    }
    let id_part = sanitize_id_for_filename(id);
    let slug_part = slugify_ascii(title);
    let stem = format!("{id_part}-{slug_part}");
    for suffix in 1u32..10_000 {
        let candidate = if suffix == 1 {
            format!("{stem}.{clean_ext}")
        } else {
            format!("{stem}-{suffix}.{clean_ext}")
        };
        if !existing_files.contains(&candidate) && !licks_dir.join(&candidate).exists() {
            validate_lick_file_name(&candidate)?;
            return Ok(candidate);
        }
    }
    Err("Failed to allocate a unique lick filename".to_string())
}

/// Trim, lowercase, remove empty strings, and deduplicate tags preserving first-seen order.
pub fn normalize_tags<I, S>(tags: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in tags {
        let cleaned = raw.as_ref().trim().trim_start_matches('#').to_lowercase();
        if !cleaned.is_empty() && seen.insert(cleaned.clone()) {
            out.push(cleaned);
        }
    }
    out
}

pub fn parse_tags_csv(input: &str) -> Vec<String> {
    normalize_tags(input.split(','))
}

/// Build the default Lick title pre-filled in the Recall Buffer **Save as Lick** rail.
pub fn default_recall_lick_title(
    song_title: Option<&str>,
    preset_name: Option<&str>,
    local_ts: &str,
) -> String {
    let song = song_title.map(str::trim).filter(|s| !s.is_empty());
    let preset = preset_name.map(str::trim).filter(|s| !s.is_empty());
    let ts = local_ts.trim();
    match (song, preset) {
        (Some(s), Some(p)) if !s.eq_ignore_ascii_case(p) => format!("{s} — {p}"),
        (Some(s), _) | (None, Some(s)) => {
            if !ts.is_empty() {
                format!("{s} — {ts}")
            } else {
                s.to_string()
            }
        }
        (None, None) => {
            if !ts.is_empty() {
                format!("Recall {ts}")
            } else {
                "Untitled Lick".to_string()
            }
        }
    }
}

/// Resolve the default Lick instrument from active Preset, then active Song, else Bass.
pub fn default_recall_lick_instrument(
    preset_inst: Option<&str>,
    song_inst: Option<&str>,
) -> LickInstrument {
    preset_inst
        .and_then(LickInstrument::from_str_lossy)
        .or_else(|| song_inst.and_then(LickInstrument::from_str_lossy))
        .unwrap_or(LickInstrument::Bass)
}

fn opt_non_empty(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn json_opt_str(obj: &Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn lick_from_value(val: &Value) -> Result<Lick, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| "Lick entry must be a JSON object".to_string())?;
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Lick entry missing required 'id'".to_string())?
        .to_string();
    let file = obj
        .get("file")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Lick {id:?} missing required 'file'"))?
        .to_string();
    validate_lick_file_name(&file)?;
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_string();
    let duration_s = obj.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0);
    if !duration_s.is_finite() || duration_s < 0.0 {
        return Err(format!("Lick {id:?} has invalid duration_s: {duration_s}"));
    }
    let created_at = obj
        .get("created_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let instrument = obj
        .get("instrument")
        .and_then(Value::as_str)
        .and_then(LickInstrument::from_str_lossy);
    let tuning = json_opt_str(obj, "tuning");
    let key = json_opt_str(obj, "key");
    let bpm = obj
        .get("bpm")
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| v > 0);
    let tags = obj
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| normalize_tags(arr.iter().filter_map(Value::as_str)))
        .unwrap_or_default();
    let notes = obj
        .get("notes")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let favorite = obj
        .get("favorite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let preset_uuid = json_opt_str(obj, "preset_uuid");
    let preset_name = json_opt_str(obj, "preset_name");
    let song_slug = json_opt_str(obj, "song_slug");
    Ok(Lick {
        id,
        title,
        file,
        duration_s,
        created_at,
        instrument,
        tuning,
        key,
        bpm,
        tags,
        notes,
        favorite,
        preset_uuid,
        preset_name,
        song_slug,
    })
}

fn lick_to_value(lick: &Lick) -> Value {
    let mut obj = Map::new();
    obj.insert("id".to_string(), json!(lick.id));
    obj.insert("title".to_string(), json!(lick.title));
    obj.insert("file".to_string(), json!(lick.file));
    obj.insert("duration_s".to_string(), json!(lick.duration_s));
    obj.insert("created_at".to_string(), json!(lick.created_at));
    if let Some(inst) = lick.instrument {
        obj.insert("instrument".to_string(), json!(inst.as_str()));
    }
    if let Some(ref tuning) = lick.tuning {
        obj.insert("tuning".to_string(), json!(tuning));
    }
    if let Some(ref key) = lick.key {
        obj.insert("key".to_string(), json!(key));
    }
    if let Some(bpm) = lick.bpm {
        obj.insert("bpm".to_string(), json!(bpm));
    }
    obj.insert("tags".to_string(), json!(lick.tags));
    obj.insert("notes".to_string(), json!(lick.notes));
    obj.insert("favorite".to_string(), json!(lick.favorite));
    if let Some(ref pu) = lick.preset_uuid {
        obj.insert("preset_uuid".to_string(), json!(pu));
    }
    if let Some(ref pn) = lick.preset_name {
        obj.insert("preset_name".to_string(), json!(pn));
    }
    if let Some(ref ss) = lick.song_slug {
        obj.insert("song_slug".to_string(), json!(ss));
    }
    Value::Object(obj)
}

pub fn load_lick_catalog(path: &Path) -> Result<LickCatalog, String> {
    let Some(val) = read_json_optional(path, "licks.json")? else {
        return Ok(LickCatalog::default());
    };
    let obj = val
        .as_object()
        .ok_or_else(|| format!("Invalid licks.json {}: expected object", path.display()))?;
    let version = obj
        .get("version")
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .unwrap_or(LICK_CATALOG_VERSION);
    let licks_val = obj.get("licks").and_then(Value::as_array);
    let mut licks = Vec::new();
    if let Some(arr) = licks_val {
        for item in arr {
            licks.push(lick_from_value(item)?);
        }
    }
    Ok(LickCatalog { version, licks })
}

pub fn save_lick_catalog(path: &Path, catalog: &LickCatalog) -> Result<(), String> {
    for lick in &catalog.licks {
        validate_lick_file_name(&lick.file)?;
        if !lick.duration_s.is_finite() || lick.duration_s < 0.0 {
            return Err(format!(
                "Lick {:?} has invalid duration_s: {}",
                lick.id, lick.duration_s
            ));
        }
    }
    let val = json!({
        "version": catalog.version,
        "licks": catalog.licks.iter().map(lick_to_value).collect::<Vec<_>>(),
    });
    atomic_write_json(path, &val)
        .map_err(|e| format!("Failed to write licks.json {}: {e}", path.display()))
}

/// Pure-Rust streaming PCM chunk reader yielding 48 kHz interleaved stereo `f32` chunks.
pub trait PcmChunkReader: Send {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String>;
}

/// Platform-independent audio decoder seam for duration probing and 48 kHz stereo PCM decoding.
pub trait LickAudioDecoder: Send + Sync {
    fn probe_duration_s(&self, path: &Path) -> Result<f64, String>;
    fn open_pcm_48k_stereo(&self, path: &Path) -> Result<Box<dyn PcmChunkReader>, String>;
}

#[cfg(test)]
type FakeChunksMap = Arc<std::sync::Mutex<HashMap<PathBuf, Result<Vec<Vec<f32>>, String>>>>;

/// Deterministic test double for `LickAudioDecoder`.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct FakeLickAudioDecoder {
    durations: Arc<std::sync::Mutex<HashMap<PathBuf, Result<f64, String>>>>,
    chunks: FakeChunksMap,
    default_duration_s: f64,
}

#[cfg(test)]
impl FakeLickAudioDecoder {
    pub fn with_default_duration(duration_s: f64) -> Self {
        Self {
            default_duration_s: duration_s,
            ..Default::default()
        }
    }

    pub fn set_chunks(&self, path: impl AsRef<Path>, chunks: Result<Vec<Vec<f32>>, String>) {
        self.chunks
            .lock()
            .unwrap()
            .insert(path.as_ref().to_path_buf(), chunks);
    }
}

#[cfg(test)]
struct FakePcmReader {
    chunks: std::vec::IntoIter<Vec<f32>>,
}

#[cfg(test)]
impl PcmChunkReader for FakePcmReader {
    fn next_chunk(&mut self) -> Result<Option<Vec<f32>>, String> {
        Ok(self.chunks.next())
    }
}

#[cfg(test)]
impl LickAudioDecoder for FakeLickAudioDecoder {
    fn probe_duration_s(&self, path: &Path) -> Result<f64, String> {
        self.durations
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or(Ok(self.default_duration_s))
    }

    fn open_pcm_48k_stereo(&self, path: &Path) -> Result<Box<dyn PcmChunkReader>, String> {
        match self.chunks.lock().unwrap().get(path).cloned() {
            Some(Ok(c)) => Ok(Box::new(FakePcmReader {
                chunks: c.into_iter(),
            })),
            Some(Err(e)) => Err(e),
            None => Ok(Box::new(FakePcmReader {
                chunks: vec![vec![0.0_f32; CHUNK_FRAMES * 2]].into_iter(),
            })),
        }
    }
}

/// Copy a local audio file verbatim into `licks_dir` via temp+rename, probe duration,
/// append a new `Lick`, and atomically persist `licks.json`. Rolls back the copied file
/// if probing or saving `licks.json` fails.
pub fn import_local_lick(
    licks_dir: &Path,
    licks_json_path: &Path,
    catalog: &mut LickCatalog,
    source_path: &Path,
    decoder: &dyn LickAudioDecoder,
) -> Result<Lick, String> {
    if !source_path.is_file() {
        return Err(format!("Source file not found: {}", source_path.display()));
    }
    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| format!("Source file has no extension: {}", source_path.display()))?;
    if !is_supported_audio_ext(&ext) {
        return Err(format!("Unsupported audio format: .{ext}"));
    }
    let title = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled Lick")
        .to_string();

    fs::create_dir_all(licks_dir)
        .map_err(|e| format!("Failed to create licks dir {}: {e}", licks_dir.display()))?;

    let id = generate_lick_id();
    let existing: HashSet<String> = catalog.licks.iter().map(|l| l.file.clone()).collect();
    let file_name = sanitize_lick_filename(licks_dir, &id, &title, &ext, &existing)?;
    let dest = licks_dir.join(&file_name);
    let tmp = licks_dir.join(format!(".{file_name}.tmp"));

    if let Err(e) = fs::copy(source_path, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to copy {}: {e}", source_path.display()));
    }
    if let Err(e) = crate::util::atomic_replace_file(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to finalize copy {}: {e}", dest.display()));
    }

    let duration_s = match decoder.probe_duration_s(&dest) {
        Ok(d) if d.is_finite() && d >= 0.0 => d,
        Ok(d) => {
            let _ = fs::remove_file(&dest);
            return Err(format!("Invalid probed duration {d}s for {file_name}"));
        }
        Err(e) => {
            let _ = fs::remove_file(&dest);
            return Err(format!("Failed to probe duration for {file_name}: {e}"));
        }
    };

    let lick = Lick {
        id,
        title,
        file: file_name,
        duration_s,
        created_at: now_iso8601_utc(),
        instrument: None,
        tuning: None,
        key: None,
        bpm: None,
        tags: Vec::new(),
        notes: String::new(),
        favorite: false,
        preset_uuid: None,
        preset_name: None,
        song_slug: None,
    };

    let mut next_catalog = catalog.clone();
    next_catalog.licks.push(lick.clone());
    if let Err(e) = save_lick_catalog(licks_json_path, &next_catalog) {
        if let Err(rm_err) = fs::remove_file(&dest)
            && rm_err.kind() != ErrorKind::NotFound
        {
            eprintln!(
                "lick_library: failed to rollback copied file {}: {rm_err}",
                dest.display()
            );
        }
        return Err(e);
    }
    *catalog = next_catalog;
    Ok(lick)
}

/// Input payload for saving a trimmed **Recall Buffer** slice as a lossless FLAC **Lick**.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveRecallLickRequest {
    pub title: String,
    pub instrument: LickInstrument,
    pub tags: Vec<String>,
    pub preset_uuid: Option<String>,
    pub preset_name: Option<String>,
    pub song_slug: Option<String>,
    pub song_title: Option<String>,
    pub local_ts: String,
}

/// Encode a trimmed **Recall Buffer** slice as 48 kHz 16-bit stereo FLAC (with `5 ms`
/// raised-cosine de-click fades) into `licks_dir`, then load the latest `licks.json` from
/// disk immediately before appending and atomically persisting so concurrent edits during
/// FLAC encoding are not overwritten. Always writes FLAC regardless of
/// `UserPrefs.recall_export_format`. Rolls back the `.flac` file if loading or saving
/// `licks.json` fails.
pub fn save_recall_slice_as_lick(
    licks_dir: &Path,
    licks_json_path: &Path,
    samples_i16: &[i16],
    req: &SaveRecallLickRequest,
) -> Result<Lick, String> {
    save_recall_slice_as_lick_with_id(
        licks_dir,
        licks_json_path,
        samples_i16,
        req,
        generate_lick_id(),
    )
}

fn save_recall_slice_as_lick_with_id(
    licks_dir: &Path,
    licks_json_path: &Path,
    samples_i16: &[i16],
    req: &SaveRecallLickRequest,
    id: String,
) -> Result<Lick, String> {
    let frame_count = samples_i16.len() / CHANNELS;
    if frame_count == 0 {
        return Err("Cannot save an empty Recall Buffer slice as a Lick.".to_string());
    }
    let aligned = &samples_i16[..frame_count * CHANNELS];
    let (title, preset_uuid, preset_name, song_slug) = normalize_recall_lick_request(req);

    fs::create_dir_all(licks_dir)
        .map_err(|e| format!("Failed to create licks dir {}: {e}", licks_dir.display()))?;

    let pre_existing: HashSet<String> = fs::read_dir(licks_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    let file_name = sanitize_lick_filename(licks_dir, &id, &title, "flac", &pre_existing)?;
    let dest = licks_dir.join(&file_name);

    // Encode outside the catalog read-modify-write window.
    export_recall_slice(aligned, &dest, RecallExportFormat::Flac)?;

    let lick = Lick {
        id,
        title,
        file: file_name,
        duration_s: frame_count as f64 / SAMPLE_RATE as f64,
        created_at: now_iso8601_utc(),
        instrument: Some(req.instrument),
        tuning: None,
        key: None,
        bpm: None,
        tags: normalize_tags(&req.tags),
        notes: String::new(),
        favorite: false,
        preset_uuid,
        preset_name,
        song_slug,
    };

    let persist_res = load_lick_catalog(licks_json_path).and_then(|mut catalog| {
        catalog.licks.push(lick.clone());
        save_lick_catalog(licks_json_path, &catalog)
    });
    if let Err(e) = persist_res {
        if let Err(rm_err) = fs::remove_file(&dest)
            && rm_err.kind() != ErrorKind::NotFound
        {
            eprintln!(
                "lick_library: failed to rollback saved recall FLAC {}: {rm_err}",
                dest.display()
            );
        }
        return Err(e);
    }
    Ok(lick)
}

fn normalize_recall_lick_request(
    req: &SaveRecallLickRequest,
) -> (String, Option<String>, Option<String>, Option<String>) {
    let preset_uuid = opt_non_empty(req.preset_uuid.clone());
    let preset_name = if preset_uuid.is_some() {
        opt_non_empty(req.preset_name.clone())
    } else {
        None
    };
    let song_slug = opt_non_empty(req.song_slug.clone());
    let song_title_for_default = if song_slug.is_some() {
        opt_non_empty(req.song_title.clone())
    } else {
        None
    };

    let trimmed_title = req.title.trim();
    let title = if !trimmed_title.is_empty() {
        trimmed_title.to_string()
    } else {
        default_recall_lick_title(
            song_title_for_default.as_deref(),
            preset_name.as_deref(),
            &req.local_ts,
        )
    };
    (title, preset_uuid, preset_name, song_slug)
}

/// Deterministically undo a freshly saved **Recall Buffer** **Lick**: removes the entry
/// from `licks.json` atomically first, then removes its `.flac` audio file.
pub fn undo_saved_lick(
    licks_dir: &Path,
    licks_json_path: &Path,
    catalog: &mut LickCatalog,
    id: &str,
) -> Result<Lick, String> {
    delete_lick(licks_dir, licks_json_path, catalog, id)
}

/// Update metadata fields atomically in `licks.json` without rewriting the audio file.
pub fn update_lick_metadata(
    licks_json_path: &Path,
    catalog: &mut LickCatalog,
    id: &str,
    patch: LickMetadataPatch,
) -> Result<Lick, String> {
    let mut next = catalog.clone();
    let Some(entry) = next.licks.iter_mut().find(|l| l.id == id) else {
        return Err(format!("Lick not found: {id}"));
    };
    let clean_title = patch.title.trim();
    if !clean_title.is_empty() {
        entry.title = clean_title.to_string();
    }
    entry.instrument = patch.instrument;
    entry.tuning = opt_non_empty(patch.tuning);
    entry.key = opt_non_empty(patch.key);
    entry.bpm = patch.bpm.filter(|&b| b > 0);
    entry.tags = normalize_tags(patch.tags);
    entry.notes = patch.notes;
    entry.favorite = patch.favorite;
    entry.preset_uuid = opt_non_empty(patch.preset_uuid);
    entry.preset_name = opt_non_empty(patch.preset_name);
    entry.song_slug = opt_non_empty(patch.song_slug);
    let updated = entry.clone();

    save_lick_catalog(licks_json_path, &next)?;
    *catalog = next;
    Ok(updated)
}

pub fn toggle_lick_favorite(
    licks_json_path: &Path,
    catalog: &mut LickCatalog,
    id: &str,
) -> Result<bool, String> {
    let mut next = catalog.clone();
    let Some(entry) = next.licks.iter_mut().find(|l| l.id == id) else {
        return Err(format!("Lick not found: {id}"));
    };
    entry.favorite = !entry.favorite;
    let new_val = entry.favorite;
    save_lick_catalog(licks_json_path, &next)?;
    *catalog = next;
    Ok(new_val)
}

/// Remove a Lick atomically from `licks.json` FIRST; abort before deleting the audio file
/// if persistence fails. Ignores `NotFound` when removing the audio file and logs other errors.
pub fn delete_lick(
    licks_dir: &Path,
    licks_json_path: &Path,
    catalog: &mut LickCatalog,
    id: &str,
) -> Result<Lick, String> {
    let Some(idx) = catalog.licks.iter().position(|l| l.id == id) else {
        return Err(format!("Lick not found: {id}"));
    };
    let mut next = catalog.clone();
    let removed = next.licks.remove(idx);
    validate_lick_file_name(&removed.file)?;
    save_lick_catalog(licks_json_path, &next)?;
    *catalog = next;

    let audio_path = licks_dir.join(&removed.file);
    match fs::remove_file(&audio_path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            eprintln!(
                "lick_library: failed to remove audio file {}: {e}",
                audio_path.display()
            );
        }
    }
    Ok(removed)
}

/// Scan `licks_dir` (top-level only, ignoring `*.tmp*` and `licks.json`) to flag missing
/// audio files without deleting metadata and discover unindexed supported audio files.
pub fn reconcile_licks_dir(licks_dir: &Path, catalog: &LickCatalog) -> ReconcileReport {
    let mut missing_ids = HashSet::new();
    let mut indexed_files = HashSet::new();
    for lick in &catalog.licks {
        indexed_files.insert(lick.file.clone());
        if validate_lick_file_name(&lick.file).is_err() || !licks_dir.join(&lick.file).is_file() {
            missing_ids.insert(lick.id.clone());
        }
    }

    let mut unindexed_files = Vec::new();
    if let Ok(entries) = fs::read_dir(licks_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
                continue;
            };
            if name == "licks.json" || name.contains(".tmp") {
                continue;
            }
            if !is_supported_audio_path(&path) {
                continue;
            }
            if !indexed_files.contains(&name) {
                unindexed_files.push(name);
            }
        }
    }
    unindexed_files.sort();
    ReconcileReport {
        missing_ids,
        unindexed_files,
    }
}

/// Register unindexed files already residing in `licks_dir` in place (no re-copy).
pub fn import_unindexed_files(
    licks_dir: &Path,
    licks_json_path: &Path,
    catalog: &mut LickCatalog,
    files: &[String],
    decoder: &dyn LickAudioDecoder,
) -> Result<Vec<Lick>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let existing: HashSet<String> = catalog.licks.iter().map(|l| l.file.clone()).collect();
    let mut next = catalog.clone();
    let mut added = Vec::new();

    for file_name in files {
        validate_lick_file_name(file_name)?;
        if existing.contains(file_name) || added.iter().any(|l: &Lick| &l.file == file_name) {
            continue;
        }
        let path = licks_dir.join(file_name);
        if !path.is_file() || !is_supported_audio_path(&path) {
            continue;
        }
        let duration_s = decoder
            .probe_duration_s(&path)
            .map_err(|e| format!("Failed to probe duration for {file_name}: {e}"))?;
        if !duration_s.is_finite() || duration_s < 0.0 {
            return Err(format!(
                "Invalid probed duration {duration_s}s for {file_name}"
            ));
        }
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled Lick")
            .to_string();
        let lick = Lick {
            id: generate_lick_id(),
            title,
            file: file_name.clone(),
            duration_s,
            created_at: now_iso8601_utc(),
            instrument: None,
            tuning: None,
            key: None,
            bpm: None,
            tags: Vec::new(),
            notes: String::new(),
            favorite: false,
            preset_uuid: None,
            preset_name: None,
            song_slug: None,
        };
        next.licks.push(lick.clone());
        added.push(lick);
    }

    if !added.is_empty() {
        save_lick_catalog(licks_json_path, &next)?;
        *catalog = next;
    }
    Ok(added)
}

pub fn collect_catalog_tags(catalog: &LickCatalog) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut tags = Vec::new();
    for lick in &catalog.licks {
        for tag in &lick.tags {
            if seen.insert(tag.clone()) {
                tags.push(tag.clone());
            }
        }
    }
    tags.sort();
    tags
}

pub fn filter_and_sort_licks(
    catalog: &LickCatalog,
    missing_ids: &HashSet<String>,
    filter: &LickFilter,
    sort: LickSort,
    song_titles: &HashMap<String, String>,
) -> Vec<LickView> {
    let needle = filter.search.trim().to_ascii_lowercase();
    let tag_filter = filter
        .tag
        .as_deref()
        .map(|t| t.trim().trim_start_matches('#').to_lowercase())
        .filter(|t| !t.is_empty());

    let mut out: Vec<LickView> = catalog
        .licks
        .iter()
        .filter(|lick| {
            if filter.favorites_only && !lick.favorite {
                return false;
            }
            if let Some(inst) = filter.instrument
                && lick.instrument != Some(inst)
            {
                return false;
            }
            if let Some(ref tf) = tag_filter
                && !lick.tags.iter().any(|t| t == tf)
            {
                return false;
            }
            if !needle.is_empty() {
                let song_title = lick
                    .song_slug
                    .as_deref()
                    .and_then(|s| song_titles.get(s))
                    .map(String::as_str)
                    .unwrap_or("");
                let matched = lick.title.to_ascii_lowercase().contains(&needle)
                    || lick
                        .tags
                        .iter()
                        .any(|t| t.to_ascii_lowercase().contains(&needle))
                    || lick
                        .key
                        .as_deref()
                        .is_some_and(|k| k.to_ascii_lowercase().contains(&needle))
                    || lick
                        .tuning
                        .as_deref()
                        .is_some_and(|t| t.to_ascii_lowercase().contains(&needle))
                    || lick.notes.to_ascii_lowercase().contains(&needle)
                    || lick
                        .preset_name
                        .as_deref()
                        .is_some_and(|p| p.to_ascii_lowercase().contains(&needle))
                    || song_title.to_ascii_lowercase().contains(&needle);
                if !matched {
                    return false;
                }
            }
            true
        })
        .map(|lick| LickView {
            missing_file: missing_ids.contains(&lick.id),
            lick: lick.clone(),
        })
        .collect();

    out.sort_by(|a, b| match sort {
        LickSort::Newest => b
            .lick
            .created_at
            .cmp(&a.lick.created_at)
            .then_with(|| b.lick.id.cmp(&a.lick.id)),
        LickSort::Title => a
            .lick
            .title
            .to_ascii_lowercase()
            .cmp(&b.lick.title.to_ascii_lowercase())
            .then_with(|| a.lick.id.cmp(&b.lick.id)),
        LickSort::Bpm => match (a.lick.bpm, b.lick.bpm) {
            (Some(x), Some(y)) => x.cmp(&y).then_with(|| {
                a.lick
                    .title
                    .to_ascii_lowercase()
                    .cmp(&b.lick.title.to_ascii_lowercase())
            }),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a
                .lick
                .title
                .to_ascii_lowercase()
                .cmp(&b.lick.title.to_ascii_lowercase()),
        },
    });
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LickPreviewEvent {
    Finished {
        lick_id: String,
        seq: u64,
    },
    Error {
        lick_id: String,
        seq: u64,
        message: String,
    },
}

struct ActivePreview {
    lick_id: String,
    seq: u64,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

/// Non-destructive `1×` quick preview controller streaming decoded 48 kHz stereo PCM
/// through `AudioPlayback` on a worker thread.
pub struct LickPreviewController {
    decoder: Arc<dyn LickAudioDecoder>,
    playback: Arc<dyn AudioPlayback>,
    active: Option<ActivePreview>,
    next_seq: u64,
}

impl LickPreviewController {
    pub fn new(decoder: Arc<dyn LickAudioDecoder>, playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            decoder,
            playback,
            active: None,
            next_seq: 1,
        }
    }

    pub fn active_lick_id(&self) -> Option<&str> {
        self.active.as_ref().map(|a| a.lick_id.as_str())
    }

    pub fn stop(&mut self) {
        if let Some(mut act) = self.active.take() {
            act.stop.store(true, AtomicOrdering::Release);
            if let Some(jh) = act.join.take() {
                let _ = jh.join();
            }
        }
    }

    pub fn clear_if_finished(&mut self, seq: u64) {
        if self.active.as_ref().is_some_and(|a| a.seq == seq) {
            self.stop();
        }
    }

    pub fn start(
        &mut self,
        lick_id: String,
        path: PathBuf,
        on_event: impl Fn(LickPreviewEvent) + Send + 'static,
    ) -> Result<u64, String> {
        self.stop();
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        let mut reader = self.decoder.open_pcm_48k_stereo(&path)?;
        let mut stream = self
            .playback
            .open_playback(CHUNK_FRAMES, PlaybackProfile::Standard)?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let lid_t = lick_id.clone();

        let join = thread::Builder::new()
            .name("lick-preview".to_string())
            .spawn(move || {
                let mut err_msg: Option<String> = None;
                while !stop_t.load(AtomicOrdering::Acquire) {
                    match reader.next_chunk() {
                        Ok(Some(chunk)) => {
                            if chunk.is_empty() {
                                continue;
                            }
                            if let Err(e) = stream.write_frames(&chunk) {
                                if !stop_t.load(AtomicOrdering::Acquire) {
                                    err_msg = Some(e);
                                }
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            if !stop_t.load(AtomicOrdering::Acquire) {
                                err_msg = Some(e);
                            }
                            break;
                        }
                    }
                }
                if stop_t.load(AtomicOrdering::Acquire) {
                    stream.stop();
                } else if let Some(message) = err_msg {
                    stream.stop();
                    on_event(LickPreviewEvent::Error {
                        lick_id: lid_t,
                        seq,
                        message,
                    });
                } else {
                    stream.finish();
                    on_event(LickPreviewEvent::Finished {
                        lick_id: lid_t,
                        seq,
                    });
                }
            })
            .map_err(|e| format!("Failed to spawn lick preview thread: {e}"))?;

        self.active = Some(ActivePreview {
            lick_id,
            seq,
            stop,
            join: Some(join),
        });
        Ok(seq)
    }
}

impl Drop for LickPreviewController {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::FakeAudioIo;
    use std::sync::mpsc;
    use std::time::Duration;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "maple-lick-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn json_round_trip_and_backward_compat_defaults() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("licks.json");
        let catalog = LickCatalog {
            version: 1,
            licks: vec![Lick {
                id: "lick-1".to_string(),
                title: "Dorian Run".to_string(),
                file: "lick-1-dorian-run.flac".to_string(),
                duration_s: 7.4,
                created_at: "2026-01-02T03:04:05Z".to_string(),
                instrument: Some(LickInstrument::Bass),
                tuning: Some("EADG".to_string()),
                key: Some("Dm".to_string()),
                bpm: Some(112),
                tags: vec!["funk".to_string(), "slap".to_string()],
                notes: "Keep thumb relaxed".to_string(),
                favorite: true,
                preset_uuid: Some("pu-1".to_string()),
                preset_name: Some("AI Bass Funk".to_string()),
                song_slug: Some("my-song".to_string()),
            }],
        };
        save_lick_catalog(&path, &catalog).unwrap();
        let loaded = load_lick_catalog(&path).unwrap();
        assert_eq!(loaded, catalog);

        // Minimal entry missing optional fields loads cleanly with defaults.
        fs::write(
            &path,
            r#"{"licks":[{"id":"l2","file":"l2.wav","title":"Minimal"}]}"#,
        )
        .unwrap();
        let minimal = load_lick_catalog(&path).unwrap();
        assert_eq!(minimal.version, 1);
        assert_eq!(minimal.licks.len(), 1);
        let l = &minimal.licks[0];
        assert_eq!(l.duration_s, 0.0);
        assert_eq!(l.instrument, None);
        assert!(l.tags.is_empty());
        assert!(!l.favorite);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_traversal_rejected_in_lick_file() {
        for bad in [
            "",
            ".",
            "..",
            "../evil.wav",
            "sub/lick.wav",
            "sub\\lick.wav",
            "/abs/lick.wav",
            "C:lick.wav",
            "foo..bar.wav",
        ] {
            assert!(
                validate_lick_file_name(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
        assert!(validate_lick_file_name("lick-1-funk.flac").is_ok());
    }

    #[test]
    fn sanitize_filename_and_collision_suffixes() {
        let dir = temp_dir("sanitize");
        let mut existing = HashSet::new();
        let f1 =
            sanitize_lick_filename(&dir, "lick-42", "Slap Groove #1!", "FLAC", &existing).unwrap();
        assert_eq!(f1, "lick-42-slap-groove-1.flac");
        existing.insert(f1.clone());

        let f2 =
            sanitize_lick_filename(&dir, "lick-42", "Slap Groove #1!", "flac", &existing).unwrap();
        assert_eq!(f2, "lick-42-slap-groove-1-2.flac");
        fs::write(dir.join(&f2), b"x").unwrap();

        let f3 =
            sanitize_lick_filename(&dir, "lick-42", "Slap Groove #1!", "flac", &existing).unwrap();
        assert_eq!(f3, "lick-42-slap-groove-1-3.flac");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tag_normalization_dedups_trims_and_lowercases() {
        let tags = normalize_tags(["  Slap ", "#FUNK", "", "slap", "  funk  ", "Groove"]);
        assert_eq!(tags, vec!["slap", "funk", "groove"]);
    }

    #[test]
    fn import_local_lick_copies_and_rolls_back_on_json_failure() {
        let dir = temp_dir("import");
        let licks_dir = dir.join("licks");
        fs::create_dir_all(&licks_dir).unwrap();
        let src = dir.join("My Riff.wav");
        fs::write(&src, b"fake-audio-bytes").unwrap();
        let decoder = FakeLickAudioDecoder::with_default_duration(4.25);

        // Success path copies verbatim and writes licks.json.
        let json_path = licks_dir.join("licks.json");
        let mut cat = LickCatalog::default();
        let lick = import_local_lick(&licks_dir, &json_path, &mut cat, &src, &decoder).unwrap();
        assert_eq!(lick.duration_s, 4.25);
        assert_eq!(
            fs::read(licks_dir.join(&lick.file)).unwrap(),
            b"fake-audio-bytes"
        );
        assert_eq!(load_lick_catalog(&json_path).unwrap().licks.len(), 1);

        // Failure writing licks.json (target is a directory) rolls back copied file.
        let bad_json = dir.join("json_is_dir");
        fs::create_dir_all(&bad_json).unwrap();
        let before_count = fs::read_dir(&licks_dir).unwrap().count();
        let err = import_local_lick(&licks_dir, &bad_json, &mut cat, &src, &decoder);
        assert!(err.is_err());
        let after_count = fs::read_dir(&licks_dir).unwrap().count();
        assert_eq!(before_count, after_count, "copied file must be rolled back");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_lick_aborts_audio_removal_if_json_write_fails() {
        let dir = temp_dir("delete");
        let licks_dir = dir.join("licks");
        fs::create_dir_all(&licks_dir).unwrap();
        let audio = licks_dir.join("l1.wav");
        fs::write(&audio, b"data").unwrap();
        let mut cat = LickCatalog {
            version: 1,
            licks: vec![Lick {
                id: "l1".to_string(),
                title: "One".to_string(),
                file: "l1.wav".to_string(),
                duration_s: 1.0,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                instrument: None,
                tuning: None,
                key: None,
                bpm: None,
                tags: vec![],
                notes: String::new(),
                favorite: false,
                preset_uuid: None,
                preset_name: None,
                song_slug: None,
            }],
        };

        let bad_json = dir.join("dir_not_file");
        fs::create_dir_all(&bad_json).unwrap();
        assert!(delete_lick(&licks_dir, &bad_json, &mut cat, "l1").is_err());
        assert!(audio.is_file(), "audio file must remain when save fails");
        assert_eq!(cat.licks.len(), 1);

        let good_json = licks_dir.join("licks.json");
        delete_lick(&licks_dir, &good_json, &mut cat, "l1").unwrap();
        assert!(!audio.exists());
        assert!(cat.licks.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_flags_missing_and_imports_unindexed_ignoring_tmp() {
        let dir = temp_dir("reconcile");
        let json_path = dir.join("licks.json");
        fs::write(dir.join("orphan.flac"), b"a").unwrap();
        fs::write(dir.join("ignore.flac.tmp"), b"b").unwrap();
        fs::write(dir.join("notes.txt"), b"c").unwrap();
        fs::write(&json_path, b"{}").unwrap();

        let mut cat = LickCatalog {
            version: 1,
            licks: vec![Lick {
                id: "missing-1".to_string(),
                title: "Ghost".to_string(),
                file: "gone.wav".to_string(),
                duration_s: 3.0,
                created_at: "2026-01-01T00:00:00Z".to_string(),
                instrument: None,
                tuning: None,
                key: None,
                bpm: None,
                tags: vec![],
                notes: String::new(),
                favorite: false,
                preset_uuid: None,
                preset_name: None,
                song_slug: None,
            }],
        };

        let rep = reconcile_licks_dir(&dir, &cat);
        assert!(rep.missing_ids.contains("missing-1"));
        assert_eq!(rep.unindexed_files, vec!["orphan.flac"]);
        assert_eq!(cat.licks.len(), 1, "metadata must not be auto-deleted");

        let decoder = FakeLickAudioDecoder::with_default_duration(5.5);
        let imported =
            import_unindexed_files(&dir, &json_path, &mut cat, &rep.unindexed_files, &decoder)
                .unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].file, "orphan.flac");
        assert_eq!(imported[0].title, "orphan");
        assert_eq!(imported[0].duration_s, 5.5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_search_and_sort_cover_all_fields() {
        let cat = LickCatalog {
            version: 1,
            licks: vec![
                Lick {
                    id: "a".to_string(),
                    title: "Zebra Funk".to_string(),
                    file: "a.wav".to_string(),
                    duration_s: 3.0,
                    created_at: "2026-01-01T00:00:00Z".to_string(),
                    instrument: Some(LickInstrument::Bass),
                    tuning: Some("BEADG".to_string()),
                    key: Some("Em".to_string()),
                    bpm: Some(120),
                    tags: vec!["slap".to_string()],
                    notes: "ghost notes".to_string(),
                    favorite: true,
                    preset_uuid: None,
                    preset_name: Some("Modern Bass".to_string()),
                    song_slug: Some("s1".to_string()),
                },
                Lick {
                    id: "b".to_string(),
                    title: "Alpha Blues".to_string(),
                    file: "b.wav".to_string(),
                    duration_s: 4.0,
                    created_at: "2026-02-01T00:00:00Z".to_string(),
                    instrument: Some(LickInstrument::Guitar),
                    tuning: Some("EADGBE".to_string()),
                    key: Some("Am".to_string()),
                    bpm: None,
                    tags: vec!["blues".to_string()],
                    notes: "bend".to_string(),
                    favorite: false,
                    preset_uuid: None,
                    preset_name: Some("Crunch".to_string()),
                    song_slug: None,
                },
            ],
        };
        let mut songs = HashMap::new();
        songs.insert("s1".to_string(), "Schism".to_string());
        let missing = HashSet::new();

        for q in [
            "zebra",
            "slap",
            "em",
            "beadg",
            "ghost",
            "modern bass",
            "schism",
        ] {
            let f = LickFilter {
                search: q.to_string(),
                ..Default::default()
            };
            let res = filter_and_sort_licks(&cat, &missing, &f, LickSort::Newest, &songs);
            assert_eq!(res.len(), 1, "query {q:?} should match lick a");
            assert_eq!(res[0].lick.id, "a");
        }

        let fav = LickFilter {
            favorites_only: true,
            ..Default::default()
        };
        assert_eq!(
            filter_and_sort_licks(&cat, &missing, &fav, LickSort::Newest, &songs).len(),
            1
        );

        let newest = filter_and_sort_licks(
            &cat,
            &missing,
            &LickFilter::default(),
            LickSort::Newest,
            &songs,
        );
        assert_eq!(newest[0].lick.id, "b");
        let title = filter_and_sort_licks(
            &cat,
            &missing,
            &LickFilter::default(),
            LickSort::Title,
            &songs,
        );
        assert_eq!(title[0].lick.id, "b");
        let bpm = filter_and_sort_licks(
            &cat,
            &missing,
            &LickFilter::default(),
            LickSort::Bpm,
            &songs,
        );
        assert_eq!(bpm[0].lick.id, "a");
        assert_eq!(bpm[1].lick.id, "b");
    }

    #[test]
    fn preview_controller_start_replace_stop_and_decode_error() {
        let dec = Arc::new(FakeLickAudioDecoder::with_default_duration(1.0));
        let p1 = PathBuf::from("/fake/lick1.wav");
        let p2 = PathBuf::from("/fake/lick2.wav");
        let p_err = PathBuf::from("/fake/bad.wav");
        dec.set_chunks(&p1, Ok(vec![vec![0.25_f32; 16], vec![0.5_f32; 16]]));
        dec.set_chunks(&p2, Ok(vec![vec![0.1_f32; 16]]));
        dec.set_chunks(&p_err, Err("decode boom".to_string()));

        let audio = Arc::new(FakeAudioIo::ready_bias());
        let mut ctrl = LickPreviewController::new(dec, audio.clone());

        let (tx, rx) = mpsc::channel();
        ctrl.start("l1".to_string(), p1, move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();
        assert_eq!(ctrl.active_lick_id(), Some("l1"));
        let ev = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(ev, LickPreviewEvent::Finished { ref lick_id, .. } if lick_id == "l1"));

        let (tx2, rx2) = mpsc::channel();
        ctrl.start("l2".to_string(), p2, move |ev| {
            let _ = tx2.send(ev);
        })
        .unwrap();
        let ev2 = rx2.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(ev2, LickPreviewEvent::Finished { ref lick_id, .. } if lick_id == "l2"));
        ctrl.stop();
        assert_eq!(ctrl.active_lick_id(), None);
        assert!(audio.open_playback_count() >= 2);

        let err = ctrl.start("bad".to_string(), p_err, |_| {});
        assert!(err.unwrap_err().contains("decode boom"));
    }

    #[test]
    fn return_context_preserved_across_lick_to_lick_switches() {
        let song_ctx = LickReturnContext {
            song_slug: "pneuma".to_string(),
            song_title: "Pneuma".to_string(),
            playhead_s: 42.5,
            preset_uuid: Some("p1".to_string()),
            preset_set_id: Some("set1".to_string()),
        };
        let first = enter_lick_mode_context(None, Some(song_ctx.clone()));
        assert_eq!(first.as_ref(), Some(&song_ctx));

        // Second Lick->Lick switch keeps original return context.
        let second = enter_lick_mode_context(first, None);
        assert_eq!(second.as_ref(), Some(&song_ctx));
    }

    #[test]
    fn lick_preset_tracker_preserves_active_preset_across_unlinked_licks() {
        let known = ["p1", "p2", "p3"];
        let exists = |u: &str| known.contains(&u);

        let mut tracker = LickPresetTracker::default();
        // Song(P1) -> Lick A(P1): skips MIDI, not diverged.
        assert_eq!(
            tracker.enter_from_song(Some("p1"), Some("p1"), exists),
            None
        );
        assert_eq!(tracker.tracked_preset_uuid(), Some("p1"));
        assert!(!tracker.diverged_from_song());

        // Song(P1) -> Lick A(P2): sends P2, diverged.
        assert_eq!(
            tracker.enter_from_song(Some("p1"), Some("p2"), exists),
            Some("p2".to_string())
        );
        assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
        assert!(tracker.diverged_from_song());

        // Lick A(P2) -> unlinked Lick B(None) -> Lick C(P2):
        // preserves tracked P2 and diverged flag, skips redundant MIDI on C.
        assert_eq!(tracker.switch_lick(None, exists), None);
        assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
        assert!(tracker.diverged_from_song());
        assert_eq!(tracker.switch_lick(Some("p2"), exists), None);
        assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
        assert!(tracker.diverged_from_song());

        // Song(P1) -> unlinked Lick B(None) -> Lick C(P1): skips both, stays not diverged.
        assert_eq!(tracker.enter_from_song(Some("p1"), None, exists), None);
        assert_eq!(tracker.tracked_preset_uuid(), Some("p1"));
        assert!(!tracker.diverged_from_song());
        assert_eq!(tracker.switch_lick(Some("p1"), exists), None);
        assert!(!tracker.diverged_from_song());

        // Missing preset UUID leaves tracked preset and diverged flag intact.
        assert_eq!(tracker.switch_lick(Some("missing"), exists), None);
        assert_eq!(tracker.tracked_preset_uuid(), Some("p1"));
        assert!(!tracker.diverged_from_song());

        // Song(None / PresetSet) -> Lick A(P2) -> unlinked Lick B(None): sends P2, stays diverged.
        assert_eq!(
            tracker.enter_from_song(None, Some("p2"), exists),
            Some("p2".to_string())
        );
        assert_eq!(tracker.switch_lick(None, exists), None);
        assert_eq!(tracker.tracked_preset_uuid(), Some("p2"));
        assert!(tracker.diverged_from_song());

        tracker.reset();
        assert_eq!(tracker.tracked_preset_uuid(), None);
        assert!(!tracker.diverged_from_song());
    }

    #[test]
    fn ephemeral_loop_draft_set_a_set_b_and_nudge_lifecycle() {
        let mut draft = LickEphemeralLoopDraft::default();

        // Set B without prior Set A ranges from 0.0 to pos.
        assert_eq!(
            draft.set_b(3.0, 10.0, None),
            LickAbCommand::SetRange {
                start_s: 0.0,
                end_s: 3.0,
                seek: false
            }
        );

        // Set A marks pending A; Set B before A auto-normalizes.
        draft.clear();
        assert_eq!(draft.set_a(5.0, 10.0, None), LickAbCommand::MarkOnly(5.0));
        assert_eq!(draft.mark_a, Some(5.0));
        assert_eq!(
            draft.set_b(2.0, 10.0, None),
            LickAbCommand::SetRange {
                start_s: 2.0,
                end_s: 5.0,
                seek: false
            }
        );

        // Set A with active loop before B updates range.
        assert_eq!(
            draft.set_a(3.0, 10.0, Some((2.0, 5.0))),
            LickAbCommand::SetRange {
                start_s: 3.0,
                end_s: 5.0,
                seek: false
            }
        );

        // Set A at/after existing B clears old range while preserving new pending A.
        assert_eq!(
            draft.set_a(6.0, 10.0, Some((3.0, 5.0))),
            LickAbCommand::Clear
        );
        assert_eq!(draft.mark_a, Some(6.0));
        assert_eq!(
            draft.set_b(8.0, 10.0, None),
            LickAbCommand::SetRange {
                start_s: 6.0,
                end_s: 8.0,
                seek: false
            }
        );

        // Nudge adjusts start/end by fixed time delta and clamps to [0.0, dur] and min span.
        assert_eq!(
            draft.nudge(Some((6.0, 8.0)), true, -LICK_EPHEMERAL_NUDGE_S, 10.0),
            LickAbCommand::SetRange {
                start_s: 5.9,
                end_s: 8.0,
                seek: true
            }
        );
        assert_eq!(
            draft.nudge(Some((6.0, 6.1)), false, -LICK_EPHEMERAL_NUDGE_S, 10.0),
            LickAbCommand::SetRange {
                start_s: 6.0,
                end_s: 6.05,
                seek: false
            }
        );
        assert_eq!(
            draft.nudge(Some((6.0, 6.05)), false, -LICK_EPHEMERAL_NUDGE_S, 10.0),
            LickAbCommand::NoOp
        );
        assert_eq!(draft.nudge(None, true, 0.1, 10.0), LickAbCommand::NoOp);

        // Collapsed and non-finite inputs are rejected.
        assert_eq!(normalize_lick_ephemeral_loop(2.0, 2.02, 10.0), None);
        assert_eq!(normalize_lick_ephemeral_loop(f64::NAN, 4.0, 10.0), None);
        assert_eq!(draft.set_b(6.02, 10.0, None), LickAbCommand::NoOp);
    }

    #[test]
    fn default_recall_lick_title_and_instrument_prefill_matrix() {
        // (Song + Preset) distinct names
        assert_eq!(
            default_recall_lick_title(Some("Schism"), Some("Wal Bridge"), "2026-12-28_1300"),
            "Schism — Wal Bridge"
        );
        // (Song == Preset, case-insensitive)
        assert_eq!(
            default_recall_lick_title(Some("Schism"), Some("schism"), "2026-12-28_1300"),
            "Schism — 2026-12-28_1300"
        );
        assert_eq!(
            default_recall_lick_title(Some("Schism"), Some("SCHISM"), "   "),
            "Schism"
        );
        // (Song only)
        assert_eq!(
            default_recall_lick_title(Some("Pneuma"), None, "2026-12-28_1300"),
            "Pneuma — 2026-12-28_1300"
        );
        assert_eq!(
            default_recall_lick_title(Some("Pneuma"), Some("  "), ""),
            "Pneuma"
        );
        // (Preset only)
        assert_eq!(
            default_recall_lick_title(None, Some("Modern Bass"), "2026-12-28_1300"),
            "Modern Bass — 2026-12-28_1300"
        );
        assert_eq!(
            default_recall_lick_title(Some("  "), Some("Modern Bass"), ""),
            "Modern Bass"
        );
        // (Neither)
        assert_eq!(
            default_recall_lick_title(None, None, "2026-12-28_1300"),
            "Recall 2026-12-28_1300"
        );
        assert_eq!(
            default_recall_lick_title(Some(""), Some("  "), "   "),
            "Untitled Lick"
        );

        // Instrument priority: preset > song > default Bass
        assert_eq!(
            default_recall_lick_instrument(Some("guitar"), Some("bass")),
            LickInstrument::Guitar
        );
        assert_eq!(
            default_recall_lick_instrument(Some("Bass"), Some("guitar")),
            LickInstrument::Bass
        );
        assert_eq!(
            default_recall_lick_instrument(None, Some("Guitar")),
            LickInstrument::Guitar
        );
        assert_eq!(
            default_recall_lick_instrument(Some("vocals"), Some("drums")),
            LickInstrument::Bass
        );
        assert_eq!(
            default_recall_lick_instrument(None, None),
            LickInstrument::Bass
        );
    }

    fn stereo_sine_i16(frames: usize, freq_l: f32, freq_r: f32, amp: f32) -> Vec<i16> {
        let mut out = Vec::with_capacity(frames * crate::recall_buffer::CHANNELS);
        for i in 0..frames {
            let t = i as f32 / crate::recall_buffer::SAMPLE_RATE as f32;
            // Offset phase slightly so endpoints are non-zero before fading.
            let l = ((2.0 * std::f32::consts::PI * freq_l * t) + 0.5).sin() * amp;
            let r = ((2.0 * std::f32::consts::PI * freq_r * t) + 0.8).sin() * amp;
            out.push(crate::recall_buffer::f32_to_i16(l));
            out.push(crate::recall_buffer::f32_to_i16(r));
        }
        out
    }

    #[test]
    fn save_recall_slice_as_lick_writes_faded_flac_metadata_and_links() {
        let dir = temp_dir("recall-save");
        let licks_dir = dir.join("licks");
        let json_path = licks_dir.join("licks.json");

        let frames = crate::recall_buffer::SAMPLE_RATE as usize; // 1.0 s stereo
        let raw = stereo_sine_i16(frames, 110.0, 220.0, 0.5);
        assert_ne!(raw[0], 0);
        assert_ne!(raw[1], 0);

        // Empty slice fails cleanly without creating files.
        let empty_req = SaveRecallLickRequest {
            title: "Empty".to_string(),
            instrument: LickInstrument::Bass,
            tags: vec![],
            preset_uuid: None,
            preset_name: None,
            song_slug: None,
            song_title: None,
            local_ts: "2026-12-28_1300".to_string(),
        };
        assert!(save_recall_slice_as_lick(&licks_dir, &json_path, &[], &empty_req).is_err());
        assert!(!json_path.exists());

        // Attached Preset + Song, special title chars, unnormalized tags.
        let req = SaveRecallLickRequest {
            title: "Schism — Wal #1!".to_string(),
            instrument: LickInstrument::Bass,
            tags: vec![
                "  Odd-Meter ".to_string(),
                "#Recall".to_string(),
                "odd-meter".to_string(),
            ],
            preset_uuid: Some("pu-wal".to_string()),
            preset_name: Some("Wal Bridge".to_string()),
            song_slug: Some("schism".to_string()),
            song_title: Some("Schism".to_string()),
            local_ts: "2026-12-28_1300".to_string(),
        };
        let lick = save_recall_slice_as_lick(&licks_dir, &json_path, &raw, &req).unwrap();
        assert!(lick.file.ends_with("-schism-wal-1.flac"));
        assert!((lick.duration_s - 1.0).abs() < 1e-6);
        assert_eq!(lick.created_at.len(), 20);
        assert!(lick.created_at.ends_with('Z'));
        assert_eq!(lick.instrument, Some(LickInstrument::Bass));
        assert_eq!(lick.tags, vec!["odd-meter", "recall"]);
        assert_eq!(lick.preset_uuid.as_deref(), Some("pu-wal"));
        assert_eq!(lick.preset_name.as_deref(), Some("Wal Bridge"));
        assert_eq!(lick.song_slug.as_deref(), Some("schism"));

        // Verify bit-exact 48 kHz 16-bit stereo FLAC round-trip with 5 ms raised-cosine fade.
        let mut expected = raw.clone();
        crate::recall_buffer::apply_raised_cosine_fade(
            &mut expected,
            crate::recall_buffer::FADE_FRAMES,
        );
        let dest = licks_dir.join(&lick.file);
        let mut reader = claxon::FlacReader::open(&dest).expect("claxon decode");
        let info = reader.streaminfo();
        assert_eq!(info.sample_rate, crate::recall_buffer::SAMPLE_RATE);
        assert_eq!(info.channels, 2);
        assert_eq!(info.bits_per_sample, 16);
        assert_eq!(info.samples, Some(frames as u64));

        let mut decoded = Vec::with_capacity(frames * crate::recall_buffer::CHANNELS);
        let mut block_reader = reader.blocks();
        let mut scratch = Vec::new();
        while let Some(block) = block_reader.read_next_or_eof(scratch).expect("flac block") {
            for f in 0..block.duration() {
                decoded.push(block.sample(0, f) as i16);
                decoded.push(block.sample(1, f) as i16);
            }
            scratch = block.into_buffer();
        }
        assert_eq!(decoded, expected);

        // Catalog persisted on disk contains the saved lick.
        let reloaded = load_lick_catalog(&json_path).unwrap();
        assert_eq!(reloaded.licks, vec![lick]);

        // Blank title with detached preset/song uses timestamp default and clears links.
        let req_blank = SaveRecallLickRequest {
            title: "   ".to_string(),
            instrument: LickInstrument::Guitar,
            tags: vec![],
            preset_uuid: None,
            preset_name: Some("Ignored Without UUID".to_string()),
            song_slug: None,
            song_title: Some("Ignored Without Slug".to_string()),
            local_ts: "2026-12-28_1305".to_string(),
        };
        let lick2 = save_recall_slice_as_lick(&licks_dir, &json_path, &raw, &req_blank).unwrap();
        assert_eq!(lick2.title, "Recall 2026-12-28_1305");
        assert_eq!(lick2.instrument, Some(LickInstrument::Guitar));
        assert_eq!(lick2.preset_uuid, None);
        assert_eq!(lick2.preset_name, None);
        assert_eq!(lick2.song_slug, None);

        // Collision suffixing with deterministic colliding ID.
        let c1 = save_recall_slice_as_lick_with_id(
            &licks_dir,
            &json_path,
            &raw,
            &req,
            "same-id".to_string(),
        )
        .unwrap();
        let c2 = save_recall_slice_as_lick_with_id(
            &licks_dir,
            &json_path,
            &raw,
            &req,
            "same-id".to_string(),
        )
        .unwrap();
        let c3 = save_recall_slice_as_lick_with_id(
            &licks_dir,
            &json_path,
            &raw,
            &req,
            "same-id".to_string(),
        )
        .unwrap();
        assert_eq!(c1.file, "same-id-schism-wal-1.flac");
        assert_eq!(c2.file, "same-id-schism-wal-1-2.flac");
        assert_eq!(c3.file, "same-id-schism-wal-1-3.flac");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_recall_slice_as_lick_rolls_back_flac_on_json_write_failure() {
        let dir = temp_dir("recall-rollback");
        let licks_dir = dir.join("licks");
        fs::create_dir_all(&licks_dir).unwrap();
        let bad_json = dir.join("dir_not_file");
        fs::create_dir_all(&bad_json).unwrap();
        let raw = stereo_sine_i16(2048, 220.0, 440.0, 0.4);
        let req = SaveRecallLickRequest {
            title: "Rollback Me".to_string(),
            instrument: LickInstrument::Bass,
            tags: vec!["test".to_string()],
            preset_uuid: None,
            preset_name: None,
            song_slug: None,
            song_title: None,
            local_ts: "2026-12-28_1310".to_string(),
        };

        assert!(save_recall_slice_as_lick(&licks_dir, &bad_json, &raw, &req).is_err());
        let flac_count = fs::read_dir(&licks_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("flac"))
            .count();
        assert_eq!(
            flac_count, 0,
            "written FLAC must be rolled back on JSON failure"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_saved_lick_removes_entry_and_flac_and_aborts_on_json_error() {
        let dir = temp_dir("recall-undo");
        let licks_dir = dir.join("licks");
        let json_path = licks_dir.join("licks.json");
        let bad_json = dir.join("dir_not_file");
        fs::create_dir_all(&bad_json).unwrap();
        let raw = stereo_sine_i16(2048, 220.0, 440.0, 0.4);
        let req = SaveRecallLickRequest {
            title: "Undo Me".to_string(),
            instrument: LickInstrument::Bass,
            tags: vec![],
            preset_uuid: None,
            preset_name: None,
            song_slug: None,
            song_title: None,
            local_ts: "2026-12-28_1315".to_string(),
        };

        let saved = save_recall_slice_as_lick(&licks_dir, &json_path, &raw, &req).unwrap();
        let mut cat = load_lick_catalog(&json_path).unwrap();
        let audio_path = licks_dir.join(&saved.file);
        assert!(audio_path.is_file());

        // Abort before removing FLAC if licks.json write fails.
        assert!(undo_saved_lick(&licks_dir, &bad_json, &mut cat, &saved.id).is_err());
        assert!(audio_path.is_file());
        assert_eq!(cat.licks.len(), 1);

        // Clean undo removes entry from licks.json and deletes the .flac file.
        let removed = undo_saved_lick(&licks_dir, &json_path, &mut cat, &saved.id).unwrap();
        assert_eq!(removed.id, saved.id);
        assert!(cat.licks.is_empty());
        assert!(!audio_path.exists());
        assert!(load_lick_catalog(&json_path).unwrap().licks.is_empty());

        // Repeating undo with the same ID returns an error.
        assert!(undo_saved_lick(&licks_dir, &json_path, &mut cat, &saved.id).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
