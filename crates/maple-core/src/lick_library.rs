//! Pure-Rust domain module for the **Lick Library** (`~/Documents/BIAS-FX2/licks/`).
//!
//! Zero `gtk4`, `cairo`, `libc`, or `std::process::Command` dependencies.

use crate::audio_codec::{AudioCodec, AudioDecodeSpec};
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

/// Resolve the default Lick instrument preferring the currently detected physical
/// **Instrument** when available.
pub fn default_recall_lick_instrument_with_detected(
    detected_inst: Option<&str>,
    preset_inst: Option<&str>,
    song_inst: Option<&str>,
) -> LickInstrument {
    detected_inst
        .and_then(LickInstrument::from_str_lossy)
        .unwrap_or_else(|| default_recall_lick_instrument(preset_inst, song_inst))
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

/// Copy a local audio file verbatim into `licks_dir` via temp+rename, probe duration,
/// append a new `Lick`, and atomically persist `licks.json`. Rolls back the copied file
/// if probing or saving `licks.json` fails.
pub fn import_local_lick(
    licks_dir: &Path,
    licks_json_path: &Path,
    catalog: &mut LickCatalog,
    source_path: &Path,
    codec: &dyn AudioCodec,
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

    let duration_s = match codec.probe_duration_s(&dest) {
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
    codec: &dyn AudioCodec,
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
        let duration_s = codec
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
    codec: Arc<dyn AudioCodec>,
    playback: Arc<dyn AudioPlayback>,
    active: Option<ActivePreview>,
    next_seq: u64,
}

impl LickPreviewController {
    pub fn new(codec: Arc<dyn AudioCodec>, playback: Arc<dyn AudioPlayback>) -> Self {
        Self {
            codec,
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
        let mut reader = self.codec.open_stream(&AudioDecodeSpec::new(&path))?;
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
                    match reader.next_chunk(CHUNK_FRAMES) {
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

/// Core session owning the **Lick Library** catalog, disk paths, directory
/// reconciliation report, active **Lick** mode state, return-**Song** audio
/// mix, and ephemeral A–B **Loop** draft.
pub struct LickSession {
    catalog: LickCatalog,
    licks_dir: PathBuf,
    licks_json_path: PathBuf,
    reconcile: ReconcileReport,
    active_lick: Option<Lick>,
    saved_song_mode_before_lick: Option<String>,
    ephemeral_loop_draft: LickEphemeralLoopDraft,
    codec: Arc<dyn AudioCodec>,
}

impl LickSession {
    /// Load `licks.json` (returning any load error separately while keeping an
    /// empty catalog) and compute the initial directory reconciliation report.
    pub fn load(
        licks_dir: PathBuf,
        licks_json_path: PathBuf,
        codec: Arc<dyn AudioCodec>,
    ) -> (Self, Option<String>) {
        let (catalog, err) = match load_lick_catalog(&licks_json_path) {
            Ok(c) => (c, None),
            Err(e) => {
                eprintln!("lick_library: {e}");
                (LickCatalog::default(), Some(e))
            }
        };
        let reconcile = reconcile_licks_dir(&licks_dir, &catalog);
        (
            Self {
                catalog,
                licks_dir,
                licks_json_path,
                reconcile,
                active_lick: None,
                saved_song_mode_before_lick: None,
                ephemeral_loop_draft: LickEphemeralLoopDraft::default(),
                codec,
            },
            err,
        )
    }

    /// Construct an empty in-memory session rooted at `licks_dir` (used by
    /// headless tests).
    pub fn in_memory(
        licks_dir: PathBuf,
        licks_json_path: PathBuf,
        codec: Arc<dyn AudioCodec>,
    ) -> Self {
        Self {
            catalog: LickCatalog::default(),
            licks_dir,
            licks_json_path,
            reconcile: ReconcileReport::default(),
            active_lick: None,
            saved_song_mode_before_lick: None,
            ephemeral_loop_draft: LickEphemeralLoopDraft::default(),
            codec,
        }
    }

    pub fn catalog(&self) -> &LickCatalog {
        &self.catalog
    }

    pub fn catalog_mut(&mut self) -> &mut LickCatalog {
        &mut self.catalog
    }

    pub fn licks_dir(&self) -> &Path {
        &self.licks_dir
    }

    pub fn licks_json_path(&self) -> &Path {
        &self.licks_json_path
    }

    pub fn reconcile(&self) -> &ReconcileReport {
        &self.reconcile
    }

    pub fn active_lick(&self) -> Option<&Lick> {
        self.active_lick.as_ref()
    }

    pub fn in_lick_mode(&self) -> bool {
        self.active_lick.is_some()
    }

    pub fn ephemeral_loop_draft(&self) -> &LickEphemeralLoopDraft {
        &self.ephemeral_loop_draft
    }

    pub fn ephemeral_loop_draft_mut(&mut self) -> &mut LickEphemeralLoopDraft {
        &mut self.ephemeral_loop_draft
    }

    pub fn lick_audio_path(&self, lick: &Lick) -> PathBuf {
        self.licks_dir.join(&lick.file)
    }

    pub fn set_active_lick(&mut self, lick: Lick) {
        self.active_lick = Some(lick);
    }

    pub fn clear_mode_state(&mut self) {
        self.active_lick = None;
        self.saved_song_mode_before_lick = None;
        self.ephemeral_loop_draft.clear();
    }

    pub fn take_saved_song_mode(&mut self) -> Option<String> {
        self.saved_song_mode_before_lick.take()
    }

    pub fn record_saved_song_mode_if_unset(&mut self, mix_mode: &str) {
        if self.saved_song_mode_before_lick.is_none() {
            self.saved_song_mode_before_lick = Some(mix_mode.to_string());
        }
    }

    pub fn reconcile_now(&mut self) {
        self.reconcile = reconcile_licks_dir(&self.licks_dir, &self.catalog);
    }

    pub fn reload_from_disk(&mut self) -> Result<(), String> {
        let res = load_lick_catalog(&self.licks_json_path);
        match res {
            Ok(c) => {
                self.catalog = c;
                self.reconcile_now();
                Ok(())
            }
            Err(e) => {
                eprintln!("lick_library: {e}");
                self.reconcile_now();
                Err(e)
            }
        }
    }

    pub fn import_unindexed(&mut self, files: &[String]) -> Result<Vec<Lick>, String> {
        let added = import_unindexed_files(
            &self.licks_dir,
            &self.licks_json_path,
            &mut self.catalog,
            files,
            self.codec.as_ref(),
        )?;
        self.reconcile_now();
        Ok(added)
    }

    pub fn import_external_file(&mut self, source_path: &Path) -> Result<Lick, String> {
        let lick = import_local_lick(
            &self.licks_dir,
            &self.licks_json_path,
            &mut self.catalog,
            source_path,
            self.codec.as_ref(),
        )?;
        self.reconcile_now();
        Ok(lick)
    }

    pub fn toggle_favorite(&mut self, id: &str) -> Result<bool, String> {
        let new_val = toggle_lick_favorite(&self.licks_json_path, &mut self.catalog, id)?;
        if let Some(active) = self.active_lick.as_mut()
            && active.id == id
        {
            active.favorite = new_val;
        }
        Ok(new_val)
    }

    pub fn update_metadata(&mut self, id: &str, patch: LickMetadataPatch) -> Result<Lick, String> {
        let updated = update_lick_metadata(&self.licks_json_path, &mut self.catalog, id, patch)?;
        if self
            .active_lick
            .as_ref()
            .is_some_and(|l| l.id == updated.id)
        {
            self.active_lick = Some(updated.clone());
        }
        self.reconcile_now();
        Ok(updated)
    }

    pub fn delete(&mut self, id: &str) -> Result<Lick, String> {
        let removed = delete_lick(
            &self.licks_dir,
            &self.licks_json_path,
            &mut self.catalog,
            id,
        )?;
        if self.active_lick.as_ref().is_some_and(|l| l.id == id) {
            self.clear_mode_state();
        }
        self.reconcile_now();
        Ok(removed)
    }

    pub fn undo_saved(&mut self, id: &str) -> Result<Lick, String> {
        let removed = undo_saved_lick(
            &self.licks_dir,
            &self.licks_json_path,
            &mut self.catalog,
            id,
        )?;
        if self.active_lick.as_ref().is_some_and(|l| l.id == id) {
            self.clear_mode_state();
        }
        self.reconcile_now();
        Ok(removed)
    }
}

#[cfg(test)]
#[path = "lick_library_tests.rs"]
mod tests;
