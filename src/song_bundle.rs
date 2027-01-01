//! Pure-domain Song Bundle exporter, importer, and `song.json` (`schema_version: 1`)
//! serialization/merge logic.
//!
//! Contains no `gtk4`, `libc`, or `std::process::Command` dependencies; audio
//! transcoding is injected through [`BundleAudioTranscoder`].

use crate::song_catalog::{
    ALL_TRACK_MODES, AUDIO_MIX_EXT_PRIORITY, LoopCoord, MIX_INST_KEYS, Marker, MasteryState,
    PortableSongImport, SUPPORTED_TAB_EXTS, SavedLoop, SongCatalog, TabsCfg, Timelines,
    track_title,
};
use crate::stems;
use crate::tab_timing::{SyncAnchor, normalize_anchors};
use crate::util;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const BUNDLE_SCHEMA_VERSION: u32 = 1;

const MIN_BITRATE_KBPS: u16 = 64;
const MAX_BITRATE_KBPS: u16 = 320;

/// Supported compressed audio container formats for a Song Bundle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BundleFormat {
    #[default]
    M4a,
    Opus,
    Mp3,
}

impl BundleFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            BundleFormat::M4a => "m4a",
            BundleFormat::Opus => "opus",
            BundleFormat::Mp3 => "mp3",
        }
    }

    pub fn extension(self) -> &'static str {
        self.as_str()
    }

    pub fn default_bitrate(self) -> BundleBitrate {
        match self {
            BundleFormat::M4a => BundleBitrate::Kbps(192),
            BundleFormat::Opus => BundleBitrate::Kbps(128),
            BundleFormat::Mp3 => BundleBitrate::Mp3Vbr(2),
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "m4a" | "aac" => Ok(BundleFormat::M4a),
            "opus" => Ok(BundleFormat::Opus),
            "mp3" => Ok(BundleFormat::Mp3),
            other => Err(format!(
                "Unsupported format '{other}'. Expected one of: m4a, opus, mp3."
            )),
        }
    }
}

impl fmt::Display for BundleFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validated bitrate setting for a Song Bundle export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundleBitrate {
    Kbps(u16),
    Mp3Vbr(u8),
}

impl BundleBitrate {
    pub fn parse(raw: &str, format: BundleFormat) -> Result<Self, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("Bitrate cannot be empty.".to_string());
        }
        if let Some(rest) = s.strip_prefix('v').or_else(|| s.strip_prefix('V')) {
            if format != BundleFormat::Mp3 {
                return Err(format!(
                    "VBR bitrate '{s}' is only supported for mp3 format (got {format})."
                ));
            }
            if rest.len() != 1 || !rest.as_bytes()[0].is_ascii_digit() {
                return Err(format!(
                    "Invalid MP3 VBR quality '{s}'. Expected v0 through v9."
                ));
            }
            let q = rest.as_bytes()[0] - b'0';
            return Ok(BundleBitrate::Mp3Vbr(q));
        }

        let num_str = s
            .strip_suffix('k')
            .or_else(|| s.strip_suffix('K'))
            .unwrap_or(s);
        let kbps: u16 = num_str.parse().map_err(|_| {
            format!("Invalid bitrate '{s}'. Expected {MIN_BITRATE_KBPS}..={MAX_BITRATE_KBPS}k.")
        })?;
        if !(MIN_BITRATE_KBPS..=MAX_BITRATE_KBPS).contains(&kbps) {
            return Err(format!(
                "Bitrate {kbps}k is out of range ({MIN_BITRATE_KBPS}..={MAX_BITRATE_KBPS}k)."
            ));
        }
        Ok(BundleBitrate::Kbps(kbps))
    }

    pub fn validate_for(&self, format: BundleFormat) -> Result<(), String> {
        match self {
            BundleBitrate::Kbps(kbps) if (MIN_BITRATE_KBPS..=MAX_BITRATE_KBPS).contains(kbps) => {
                Ok(())
            }
            BundleBitrate::Kbps(kbps) => Err(format!(
                "Bitrate {kbps}k is out of range ({MIN_BITRATE_KBPS}..={MAX_BITRATE_KBPS}k)."
            )),
            BundleBitrate::Mp3Vbr(q) => {
                if format != BundleFormat::Mp3 {
                    return Err(format!(
                        "VBR bitrate 'v{q}' is only supported for mp3 format (got {format})."
                    ));
                }
                if *q > 9 {
                    return Err(format!(
                        "Invalid MP3 VBR quality 'v{q}'. Expected v0 through v9."
                    ));
                }
                Ok(())
            }
        }
    }
}

impl fmt::Display for BundleBitrate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BundleBitrate::Kbps(n) => write!(f, "{n}k"),
            BundleBitrate::Mp3Vbr(q) => write!(f, "v{q}"),
        }
    }
}

/// Embedded audio container metadata tags written during transcoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioMetadataTags {
    pub title: String,
    pub album: String,
    pub track: String,
}

/// Progress callback receiving `(current_step, total_steps, status_label)`.
pub type ProgressCallback<'a> = &'a dyn Fn(usize, usize, &str);

/// Injectable transcoding seam so Song Bundle export logic is testable without spawning `ffmpeg`.
pub trait BundleAudioTranscoder: Send + Sync {
    fn transcode(
        &self,
        input_path: &Path,
        output_path: &Path,
        format: BundleFormat,
        bitrate: &BundleBitrate,
        tags: &AudioMetadataTags,
    ) -> Result<(), String>;
}

/// Options controlling a Song Bundle export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub slug: String,
    pub format: BundleFormat,
    pub bitrate: BundleBitrate,
    pub instruments: Option<Vec<String>>,
    pub include_tabs: bool,
    pub zip: bool,
    pub out: Option<PathBuf>,
}

/// Parsed CLI options for `maple import`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportCliOptions {
    pub source: PathBuf,
    pub force: bool,
}

/// Generic CLI parse outcome distinguishing `--help` from runnable options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliParse<T> {
    Help,
    Run(T),
}

/// Summary returned after successfully exporting a Song Bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportResult {
    pub output_path: PathBuf,
    pub slug: String,
    pub title: String,
    pub exported_mixes: Vec<String>,
    pub included_tab: Option<String>,
    pub zipped: bool,
}

/// Read-only inspection summary for a candidate Song Bundle before import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPreview {
    pub slug: String,
    pub title: String,
    pub format: Option<String>,
    pub bitrate: Option<String>,
    pub audio_mixes: Vec<(String, String)>,
    pub has_tabs: bool,
    pub tab_file: Option<String>,
    pub loop_count: usize,
    pub has_song_json: bool,
    pub existing_song: bool,
    pub existing_has_lossless: bool,
}

/// Summary returned after importing a Song Bundle into a Song Catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportResult {
    pub slug: String,
    pub title: String,
    pub imported_mixes: Vec<String>,
    pub imported_tab: Option<String>,
    pub overwritten_existing: bool,
    pub replaced_lossless: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct BundleSongJson {
    schema_version: u32,
    slug: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    duration: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tabs: Option<BundleTabsJson>,
    #[serde(default)]
    loops: Vec<BundleLoopJson>,
    #[serde(default)]
    timelines: BundleTimelinesJson,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    export: Option<BundleExportProvenance>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct BundleTabsJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_part: Option<usize>,
    #[serde(default)]
    offset: f64,
    #[serde(default)]
    unroll_repeats: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    songsterr_url: Option<String>,
    #[serde(default)]
    sync_anchors: Vec<SyncAnchor>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct BundleLoopCoordJson {
    bar: i32,
    pass: i32,
    beat: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct BundleLoopJson {
    id: String,
    label: String,
    start_s: f64,
    end_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start_coord: Option<BundleLoopCoordJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end_coord: Option<BundleLoopCoordJson>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct BundleTimelinesJson {
    #[serde(default)]
    bass: Vec<BundleMarkerJson>,
    #[serde(default)]
    guitar: Vec<BundleMarkerJson>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct BundleMarkerJson {
    time: f64,
    scene: i32,
    #[serde(default)]
    label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct BundleExportProvenance {
    format: String,
    bitrate: String,
    exported_at: String,
    instruments: Vec<String>,
}

struct TempDirGuard {
    path: PathBuf,
    keep: bool,
}

impl TempDirGuard {
    fn create(parent: &Path, prefix: &str) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = parent.join(format!("{prefix}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path)
            .map_err(|e| format!("Failed to create temp directory {}: {e}", path.display()))?;
        Ok(Self { path, keep: false })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.keep = true;
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if !self.keep && self.path.exists() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn validate_instrument_list(instruments: &[String]) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    for raw in instruments {
        let key = raw.trim().to_ascii_lowercase();
        if !MIX_INST_KEYS.contains(&key.as_str()) {
            return Err(format!(
                "Invalid instrument '{}'. Expected one of: {}.",
                raw.trim(),
                MIX_INST_KEYS.join(", ")
            ));
        }
        seen.insert(key);
    }
    let ordered = MIX_INST_KEYS
        .iter()
        .filter(|k| seen.contains(**k))
        .map(|k| (*k).to_string())
        .collect();
    Ok(ordered)
}

/// Parses and validates a comma-separated list of instrument keys against `MIX_INST_KEYS`.
pub fn validate_instruments(csv: &str) -> Result<Vec<String>, String> {
    let items: Vec<String> = csv
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        return Err(format!(
            "Instrument filter cannot be empty. Expected one or more of: {}.",
            MIX_INST_KEYS.join(", ")
        ));
    }
    validate_instrument_list(&items)
}

/// Computes the default or overridden destination path for a Song Bundle export.
pub fn resolve_export_output_path(opts: &ExportOptions, exports_dir: &Path) -> PathBuf {
    if let Some(ref custom) = opts.out {
        return custom.clone();
    }
    if opts.zip {
        exports_dir.join(format!("{}-portable.zip", opts.slug))
    } else {
        exports_dir.join(&opts.slug)
    }
}

fn take_flag_value<'a>(args: &'a [String], idx: &mut usize, flag: &str) -> Result<&'a str, String> {
    let next = args
        .get(*idx + 1)
        .ok_or_else(|| format!("Missing value for {flag}."))?;
    *idx += 1;
    Ok(next.as_str())
}

pub fn export_usage() -> &'static str {
    "Usage: maple export <slug> [options]\n\
     \n\
     Export a Song into a portable Song Bundle (.zip or folder).\n\
     \n\
     Options:\n\
       --format <m4a|opus|mp3>     Audio format (default: m4a)\n\
       --bitrate <kbps|vbr>        Bitrate (64k..320k, or v0..v9 for mp3)\n\
       --instruments <csv>         Filter instruments (bass,guitar,vocals,drums; always keeps full)\n\
       --no-tabs                   Exclude Tabs file from the Song Bundle\n\
       --no-zip                    Write a plain folder instead of an uncompressed .zip\n\
       --out <path>                Override output file or folder path\n\
       -h, --help                  Show this help"
}

pub fn import_usage() -> &'static str {
    "Usage: maple import <zip-or-dir> [--force]\n\
     \n\
     Import a Song Bundle (.zip or folder) into the local Song Catalog.\n\
     \n\
     Options:\n\
       --force                     Overwrite an existing Song (preserving Preset links and Loop mastery)\n\
       -h, --help                  Show this help"
}

/// Parses CLI arguments for `maple export`.
pub fn parse_export_cli_args(args: &[String]) -> Result<CliParse<ExportOptions>, String> {
    let mut slug: Option<String> = None;
    let mut format = BundleFormat::default();
    let mut raw_bitrate: Option<String> = None;
    let mut instruments: Option<Vec<String>> = None;
    let mut include_tabs = true;
    let mut zip = true;
    let mut out: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if matches!(arg, "-h" | "--help") {
            return Ok(CliParse::Help);
        } else if arg == "--format" {
            let val = take_flag_value(args, &mut i, "--format")?;
            format = BundleFormat::parse(val)?;
        } else if let Some(val) = arg.strip_prefix("--format=") {
            format = BundleFormat::parse(val)?;
        } else if arg == "--bitrate" {
            raw_bitrate = Some(take_flag_value(args, &mut i, "--bitrate")?.to_string());
        } else if let Some(val) = arg.strip_prefix("--bitrate=") {
            raw_bitrate = Some(val.to_string());
        } else if arg == "--instruments" {
            let val = take_flag_value(args, &mut i, "--instruments")?;
            instruments = Some(validate_instruments(val)?);
        } else if let Some(val) = arg.strip_prefix("--instruments=") {
            instruments = Some(validate_instruments(val)?);
        } else if arg == "--no-tabs" {
            include_tabs = false;
        } else if arg == "--no-zip" {
            zip = false;
        } else if arg == "--out" {
            let val = take_flag_value(args, &mut i, "--out")?;
            if val.trim().is_empty() {
                return Err("Output path for --out cannot be empty.".to_string());
            }
            out = Some(PathBuf::from(val));
        } else if let Some(val) = arg.strip_prefix("--out=") {
            if val.trim().is_empty() {
                return Err("Output path for --out cannot be empty.".to_string());
            }
            out = Some(PathBuf::from(val));
        } else if arg.starts_with('-') {
            return Err(format!("Unknown export option: {arg}"));
        } else if slug.is_none() {
            slug = Some(arg.to_string());
        } else {
            return Err(format!("Unexpected extra argument: {arg}"));
        }
        i += 1;
    }

    let raw_slug = slug.ok_or_else(|| "Missing required <slug> argument.".to_string())?;
    let valid_slug = stems::validate_slug(&raw_slug)?;
    let bitrate = match raw_bitrate {
        Some(ref b) => BundleBitrate::parse(b, format)?,
        None => format.default_bitrate(),
    };

    Ok(CliParse::Run(ExportOptions {
        slug: valid_slug,
        format,
        bitrate,
        instruments,
        include_tabs,
        zip,
        out,
    }))
}

/// Parses CLI arguments for `maple import`.
pub fn parse_import_cli_args(args: &[String]) -> Result<CliParse<ImportCliOptions>, String> {
    let mut source: Option<PathBuf> = None;
    let mut force = false;

    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliParse::Help),
            "--force" => force = true,
            other if other.starts_with('-') => {
                return Err(format!("Unknown import option: {other}"));
            }
            other => {
                if source.is_none() {
                    source = Some(PathBuf::from(other));
                } else {
                    return Err(format!("Unexpected extra argument: {other}"));
                }
            }
        }
    }

    let src = source.ok_or_else(|| "Missing required <zip-or-dir> argument.".to_string())?;
    Ok(CliParse::Run(ImportCliOptions { source: src, force }))
}

fn mode_instrument(mode: &str) -> Option<&str> {
    if mode == "full" {
        None
    } else {
        Some(mode.strip_prefix("no_").unwrap_or(mode))
    }
}

fn resolve_source_tab(songs_dir: &Path, slug: &str, tabs: &TabsCfg) -> Option<(PathBuf, String)> {
    if !tabs.file.trim().is_empty() {
        let p = songs_dir.join(&tabs.file);
        if p.is_file()
            && let Some(ext) = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
            && SUPPORTED_TAB_EXTS.contains(&ext.as_str())
        {
            return Some((p, format!("tab.{ext}")));
        }
    }
    for &ext in SUPPORTED_TAB_EXTS {
        let p = songs_dir.join(slug).join(format!("tab.{ext}"));
        if p.is_file() {
            return Some((p, format!("tab.{ext}")));
        }
    }
    None
}

fn round_ms(t: f64) -> f64 {
    (t.max(0.0) * 1000.0).round() / 1000.0
}

fn round_cs(t: f64) -> f64 {
    (t * 100.0).round() / 100.0
}

fn loop_coord_to_json(coord: Option<&LoopCoord>) -> Option<BundleLoopCoordJson> {
    coord.map(|c| BundleLoopCoordJson {
        bar: c.bar,
        pass: c.pass,
        beat: c.beat,
    })
}

fn markers_to_json(markers: &[Marker]) -> Vec<BundleMarkerJson> {
    markers
        .iter()
        .map(|m| BundleMarkerJson {
            time: round_cs(m.time),
            scene: m.scene,
            label: if m.label.trim().is_empty() {
                format!("Scene {}", m.scene)
            } else {
                m.label.clone()
            },
        })
        .collect()
}

fn build_bundle_song_json(
    slug: &str,
    title: &str,
    duration: f64,
    tabs: Option<(&TabsCfg, &str)>,
    loops: &[SavedLoop],
    timelines: &Timelines,
    export_meta: BundleExportProvenance,
) -> BundleSongJson {
    let tabs_json = tabs.map(|(tcfg, bundle_file)| BundleTabsJson {
        file: Some(bundle_file.to_string()),
        default_part: tcfg.default_part,
        offset: round_cs(tcfg.offset),
        unroll_repeats: tcfg.unroll_repeats,
        songsterr_url: {
            let trimmed = tcfg.songsterr_url.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        },
        sync_anchors: normalize_anchors(&tcfg.sync_anchors),
    });

    // Explicitly strip personal Loop stats (mastery, best_clean_speed_pct,
    // practice_time_s, last_practiced_at) for portability and privacy.
    let loops_json = loops
        .iter()
        .map(|l| BundleLoopJson {
            id: l.id.clone(),
            label: l.label.clone(),
            start_s: round_ms(l.start_s),
            end_s: round_ms(l.end_s),
            start_coord: loop_coord_to_json(l.start_coord.as_ref()),
            end_coord: loop_coord_to_json(l.end_coord.as_ref()),
        })
        .collect();

    BundleSongJson {
        schema_version: BUNDLE_SCHEMA_VERSION,
        slug: slug.to_string(),
        title: title.to_string(),
        duration: round_ms(duration),
        tabs: tabs_json,
        loops: loops_json,
        timelines: BundleTimelinesJson {
            bass: markers_to_json(&timelines.bass),
            guitar: markers_to_json(&timelines.guitar),
        },
        export: Some(export_meta),
    }
}

fn copy_file_into_zip(
    zw: &mut ZipWriter<File>,
    zip_path: &str,
    src_path: &Path,
    opts: SimpleFileOptions,
) -> Result<(), String> {
    let mut src =
        File::open(src_path).map_err(|e| format!("Failed to read {}: {e}", src_path.display()))?;
    zw.start_file(zip_path, opts)
        .map_err(|e| format!("Failed to add '{zip_path}' to zip: {e}"))?;
    io::copy(&mut src, zw).map_err(|e| format!("Failed to write '{zip_path}' to zip: {e}"))?;
    Ok(())
}

fn replace_dir_atomically(staged_dir: &Path, dest_dir: &Path) -> Result<(), String> {
    if !dest_dir.exists() {
        return fs::rename(staged_dir, dest_dir).map_err(|e| {
            format!(
                "Failed to move Song Bundle folder to {}: {e}",
                dest_dir.display()
            )
        });
    }
    let parent = dest_dir
        .parent()
        .ok_or_else(|| format!("Invalid destination path: {}", dest_dir.display()))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = dest_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bundle");
    let backup = parent.join(format!(".{name}.bak-{}-{nanos}", std::process::id()));
    fs::rename(dest_dir, &backup).map_err(|e| {
        format!(
            "Failed to replace existing directory {}: {e}",
            dest_dir.display()
        )
    })?;
    if let Err(e) = fs::rename(staged_dir, dest_dir) {
        if let Err(rb_err) = fs::rename(&backup, dest_dir) {
            eprintln!(
                "failed to restore backup '{}' to '{}' after rename error: {rb_err}",
                backup.display(),
                dest_dir.display()
            );
        }
        return Err(format!(
            "Failed to place Song Bundle folder at {}: {e}",
            dest_dir.display()
        ));
    }
    let _ = fs::remove_dir_all(&backup);
    Ok(())
}

/// Exports a Song from `catalog` / `songs_dir` into a portable Song Bundle
/// (uncompressed `.zip` or plain folder).
pub fn export_bundle(
    opts: &ExportOptions,
    songs_dir: &Path,
    catalog: &SongCatalog,
    exports_dir: &Path,
    transcoder: &dyn BundleAudioTranscoder,
    progress: Option<ProgressCallback<'_>>,
) -> Result<ExportResult, String> {
    let slug = stems::validate_slug(&opts.slug)?;
    opts.bitrate.validate_for(opts.format)?;
    let allowed_instruments: Option<Vec<String>> = match opts.instruments {
        Some(ref list) => Some(validate_instrument_list(list)?),
        None => None,
    };

    let snapshot = catalog.portable_song_snapshot(&slug).ok_or_else(|| {
        format!("Song '{slug}' not found or missing a playable 'full' Audio Mix.")
    })?;

    let mut selected: Vec<(&'static str, PathBuf)> = Vec::new();
    for &mode in ALL_TRACK_MODES {
        let Some(src_path) = snapshot.tracks.get(mode) else {
            continue;
        };
        if let Some(inst) = mode_instrument(mode)
            && let Some(ref allowed) = allowed_instruments
            && !allowed.iter().any(|a| a == inst)
        {
            continue;
        }
        selected.push((mode, src_path.clone()));
    }
    if !selected.iter().any(|(m, _)| *m == "full") {
        return Err(format!("Song '{slug}' is missing a 'full' Audio Mix."));
    }

    let tab_source = if opts.include_tabs {
        resolve_source_tab(songs_dir, &slug, &snapshot.tabs)
    } else {
        None
    };

    let dest_path = resolve_export_output_path(opts, exports_dir);
    let dest_parent = dest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dest_parent).map_err(|e| {
        format!(
            "Failed to create output directory {}: {e}",
            dest_parent.display()
        )
    })?;

    let stage = TempDirGuard::create(dest_parent, &format!(".maple-export-{slug}"))?;
    let total_steps = selected.len() + 1;
    let total_mixes = selected.len();
    let ext = opts.format.extension();
    let mut exported_mix_files: Vec<(String, String)> = Vec::with_capacity(selected.len());

    for (idx, (mode, src_path)) in selected.iter().enumerate() {
        let label = track_title(mode);
        if let Some(cb) = progress {
            cb(idx + 1, total_steps, &format!("Encoding {label}..."));
        }
        let file_name = format!("{mode}.{ext}");
        let out_file = stage.path().join(&file_name);
        let tags = AudioMetadataTags {
            title: format!("{} ({label})", snapshot.title),
            album: snapshot.title.clone(),
            track: format!("{}/{}", idx + 1, total_mixes),
        };
        transcoder.transcode(src_path, &out_file, opts.format, &opts.bitrate, &tags)?;
        exported_mix_files.push(((*mode).to_string(), file_name));
    }

    let included_instruments: Vec<String> = MIX_INST_KEYS
        .iter()
        .filter(|inst| {
            selected
                .iter()
                .any(|(m, _)| mode_instrument(m) == Some(**inst))
        })
        .map(|s| (*s).to_string())
        .collect();

    let song_json = build_bundle_song_json(
        &slug,
        &snapshot.title,
        snapshot.duration,
        tab_source
            .as_ref()
            .map(|(_, name)| (&snapshot.tabs, name.as_str())),
        &snapshot.loops,
        &snapshot.timelines,
        BundleExportProvenance {
            format: opts.format.as_str().to_string(),
            bitrate: opts.bitrate.to_string(),
            exported_at: util::utc_timestamp_iso(),
            instruments: included_instruments,
        },
    );
    let mut song_json_bytes = serde_json::to_string_pretty(&song_json)
        .map_err(|e| format!("Failed to serialize song.json: {e}"))?;
    song_json_bytes.push('\n');
    let song_json_path = stage.path().join("song.json");
    fs::write(&song_json_path, song_json_bytes)
        .map_err(|e| format!("Failed to write {}: {e}", song_json_path.display()))?;

    if let Some(cb) = progress {
        cb(total_steps, total_steps, "Packaging Song Bundle...");
    }

    if opts.zip {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_zip = dest_parent.join(format!(
            ".{}.tmp-{}-{nanos}",
            dest_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("bundle.zip"),
            std::process::id()
        ));
        let write_res = (|| -> Result<(), String> {
            let file = File::create(&tmp_zip)
                .map_err(|e| format!("Failed to create zip {}: {e}", tmp_zip.display()))?;
            let mut zw = ZipWriter::new(file);
            let zip_opts =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            for (_, file_name) in &exported_mix_files {
                copy_file_into_zip(
                    &mut zw,
                    &format!("{slug}/{file_name}"),
                    &stage.path().join(file_name),
                    zip_opts,
                )?;
            }
            if let Some((ref src_tab, ref tab_name)) = tab_source {
                copy_file_into_zip(&mut zw, &format!("{slug}/{tab_name}"), src_tab, zip_opts)?;
            }
            copy_file_into_zip(
                &mut zw,
                &format!("{slug}/song.json"),
                &song_json_path,
                zip_opts,
            )?;
            let mut finished = zw
                .finish()
                .map_err(|e| format!("Failed to finalize zip {}: {e}", tmp_zip.display()))?;
            finished
                .flush()
                .map_err(|e| format!("Failed to flush zip {}: {e}", tmp_zip.display()))?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp_zip);
            return Err(e);
        }
        if let Err(e) = util::atomic_replace_file(&tmp_zip, &dest_path) {
            let _ = fs::remove_file(&tmp_zip);
            return Err(format!(
                "Failed to move zip to {}: {e}",
                dest_path.display()
            ));
        }
    } else {
        if let Some((ref src_tab, ref tab_name)) = tab_source {
            let dst_tab = stage.path().join(tab_name);
            fs::copy(src_tab, &dst_tab).map_err(|e| {
                format!(
                    "Failed to copy Tabs file {} to {}: {e}",
                    src_tab.display(),
                    dst_tab.display()
                )
            })?;
        }
        let mut stage = stage;
        replace_dir_atomically(stage.path(), &dest_path)?;
        stage.disarm();
    }

    Ok(ExportResult {
        output_path: dest_path,
        slug,
        title: snapshot.title,
        exported_mixes: exported_mix_files.into_iter().map(|(m, _)| m).collect(),
        included_tab: tab_source.map(|(_, name)| name),
        zipped: opts.zip,
    })
}

#[derive(Clone, Debug)]
enum BundleSourceKind {
    Zip,
    Dir { root: PathBuf },
}

#[derive(Clone, Debug)]
struct ParsedBundle {
    kind: BundleSourceKind,
    slug: String,
    song_json: Option<BundleSongJson>,
    /// `(mode, ext, raw_entry_name_or_filename)` in canonical `ALL_TRACK_MODES` order.
    audio_mixes: Vec<(String, String, String)>,
    /// `(tab_file_name, raw_entry_name_or_filename)`.
    tab_entry: Option<(String, String)>,
}

fn validate_entry_path_components(raw: &str) -> Result<Vec<String>, String> {
    if raw.is_empty() {
        return Err("Song Bundle contains an empty entry path.".to_string());
    }
    if raw.contains('\0') {
        return Err(format!("Song Bundle entry contains a null byte: {raw:?}."));
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(format!("Song Bundle entry uses an absolute path: '{raw}'."));
    }
    if raw.contains('\\') {
        return Err(format!(
            "Song Bundle entry contains a disallowed backslash: '{raw}'."
        ));
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "Song Bundle entry uses an absolute drive path: '{raw}'."
        ));
    }
    let trimmed = raw.trim_end_matches('/');
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(format!(
                "Song Bundle entry contains unsafe path traversal: '{raw}'."
            ));
        }
        parts.push(seg.to_string());
    }
    Ok(parts)
}

fn classify_audio_mix_file(file_name: &str) -> Option<(String, String)> {
    let (stem, ext) = file_name.rsplit_once('.')?;
    let ext_lower = ext.to_ascii_lowercase();
    if ALL_TRACK_MODES.contains(&stem) && AUDIO_MIX_EXT_PRIORITY.contains(&ext_lower.as_str()) {
        Some((stem.to_string(), ext_lower))
    } else {
        None
    }
}

fn classify_tab_file(file_name: &str) -> Option<String> {
    let (stem, ext) = file_name.rsplit_once('.')?;
    let ext_lower = ext.to_ascii_lowercase();
    if stem == "tab" && SUPPORTED_TAB_EXTS.contains(&ext_lower.as_str()) {
        Some(format!("tab.{ext_lower}"))
    } else {
        None
    }
}

fn parse_and_validate_song_json(bytes: &[u8]) -> Result<BundleSongJson, String> {
    let parsed: BundleSongJson = serde_json::from_slice(bytes)
        .map_err(|e| format!("Invalid song.json in Song Bundle: {e}"))?;
    if parsed.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported Song Bundle schema_version {} (expected {BUNDLE_SCHEMA_VERSION}).",
            parsed.schema_version
        ));
    }
    Ok(parsed)
}

fn ordered_audio_mixes(
    by_mode: BTreeMap<String, (String, String)>,
) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for &mode in ALL_TRACK_MODES {
        if let Some((ext, raw)) = by_mode.get(mode) {
            out.push((mode.to_string(), ext.clone(), raw.clone()));
        }
    }
    out
}

fn record_bundle_mix_or_tab(
    file_name: &str,
    raw_ref: String,
    mix_by_mode: &mut BTreeMap<String, (String, String)>,
    tab_entry: &mut Option<(String, String)>,
) -> Result<(), String> {
    if let Some((mode, ext)) = classify_audio_mix_file(file_name) {
        if let Some((prev_ext, _)) = mix_by_mode.insert(mode.clone(), (ext.clone(), raw_ref)) {
            return Err(format!(
                "Song Bundle contains duplicate Audio Mix entries for '{mode}' (.{prev_ext} and .{ext})."
            ));
        }
    } else if let Some(tab_name) = classify_tab_file(file_name)
        && let Some((prev_tab, _)) = tab_entry.replace((tab_name.clone(), raw_ref))
    {
        return Err(format!(
            "Song Bundle contains duplicate Tabs files ('{prev_tab}' and '{tab_name}')."
        ));
    }
    Ok(())
}

fn dir_has_any_lossless_mix(song_dir: &Path) -> bool {
    ALL_TRACK_MODES
        .iter()
        .any(|mode| song_dir.join(format!("{mode}.flac")).is_file())
}

fn inspect_zip_bundle(source_path: &Path) -> Result<ParsedBundle, String> {
    let file = File::open(source_path)
        .map_err(|e| format!("Failed to open Song Bundle {}: {e}", source_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("Invalid Song Bundle zip {}: {e}", source_path.display()))?;

    let mut top_dir: Option<String> = None;
    let mut has_flat_files = false;
    let mut mix_by_mode: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut tab_entry: Option<(String, String)> = None;
    let mut song_json: Option<BundleSongJson> = None;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Failed to read zip entry #{i}: {e}"))?;
        let raw_name = entry.name().to_string();

        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| (mode & 0o170000) == 0o120000)
        {
            return Err(format!(
                "Song Bundle zip contains a disallowed symlink entry: '{raw_name}'."
            ));
        }

        let parts = validate_entry_path_components(&raw_name)?;
        if entry.enclosed_name().is_none() {
            return Err(format!(
                "Song Bundle entry failed path safety check: '{raw_name}'."
            ));
        }

        if entry.is_dir() {
            if parts.len() > 1 {
                return Err(format!(
                    "Song Bundle zip contains unexpected nested directory: '{raw_name}'."
                ));
            }
            if let Some(ref existing_top) = top_dir {
                if existing_top != &parts[0] {
                    return Err(format!(
                        "Song Bundle zip contains multiple top-level folders: '{existing_top}' and '{}'.",
                        parts[0]
                    ));
                }
            } else {
                top_dir = Some(parts[0].clone());
            }
            continue;
        }

        let file_name = match parts.as_slice() {
            [single] => {
                has_flat_files = true;
                single.as_str()
            }
            [dir, file] => {
                if let Some(ref existing_top) = top_dir {
                    if existing_top != dir {
                        return Err(format!(
                            "Song Bundle zip contains multiple top-level folders: '{existing_top}' and '{dir}'."
                        ));
                    }
                } else {
                    top_dir = Some(dir.clone());
                }
                file.as_str()
            }
            _ => {
                return Err(format!(
                    "Song Bundle zip contains unexpected nested file: '{raw_name}'."
                ));
            }
        };

        if file_name == "song.json" {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("Failed to read song.json from zip: {e}"))?;
            song_json = Some(parse_and_validate_song_json(&buf)?);
        } else {
            record_bundle_mix_or_tab(file_name, raw_name, &mut mix_by_mode, &mut tab_entry)?;
        }
    }

    if has_flat_files && top_dir.is_some() {
        return Err(
            "Song Bundle zip mixes top-level files and subdirectories inconsistently.".to_string(),
        );
    }

    let raw_slug = song_json
        .as_ref()
        .map(|s| s.slug.trim().to_string())
        .filter(|s| !s.is_empty())
        .or(top_dir)
        .ok_or_else(|| "Song Bundle does not specify a song slug.".to_string())?;
    let slug = stems::validate_slug(&raw_slug)?;

    if !mix_by_mode.contains_key("full") {
        return Err(format!(
            "Song Bundle '{slug}' is missing a required 'full' Audio Mix."
        ));
    }

    Ok(ParsedBundle {
        kind: BundleSourceKind::Zip,
        slug,
        song_json,
        audio_mixes: ordered_audio_mixes(mix_by_mode),
        tab_entry,
    })
}

fn dir_has_bundle_root_files(dir: &Path) -> Result<bool, String> {
    let rd = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read directory {}: {e}", dir.display()))?;
    for ent in rd {
        let ent = ent.map_err(|e| format!("Failed to read directory entry: {e}"))?;
        let name = ent.file_name().to_string_lossy().to_string();
        if name == "song.json" || classify_audio_mix_file(&name).is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn inspect_dir_bundle(source_path: &Path) -> Result<ParsedBundle, String> {
    let meta = fs::symlink_metadata(source_path)
        .map_err(|e| format!("Failed to stat {}: {e}", source_path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Song Bundle directory cannot be a symlink: {}.",
            source_path.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!(
            "Song Bundle path is neither a .zip file nor a directory: {}.",
            source_path.display()
        ));
    }

    let root_has_files = dir_has_bundle_root_files(source_path)?;
    let bundle_root = if root_has_files {
        source_path.to_path_buf()
    } else {
        let mut subdirs = Vec::new();
        let rd = fs::read_dir(source_path)
            .map_err(|e| format!("Failed to read directory {}: {e}", source_path.display()))?;
        for ent in rd {
            let ent = ent.map_err(|e| format!("Failed to read directory entry: {e}"))?;
            let p = ent.path();
            let entry_meta = fs::symlink_metadata(&p)
                .map_err(|e| format!("Failed to stat {}: {e}", p.display()))?;
            if entry_meta.file_type().is_symlink() {
                return Err(format!(
                    "Song Bundle directory contains a disallowed symlink: {}.",
                    p.display()
                ));
            }
            if entry_meta.is_dir() {
                subdirs.push(p);
            }
        }
        if subdirs.len() == 1 {
            subdirs.remove(0)
        } else {
            return Err(format!(
                "No Song Bundle files (full.<ext> or song.json) found in {}.",
                source_path.display()
            ));
        }
    };

    let mut mix_by_mode: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut tab_entry: Option<(String, String)> = None;
    let mut song_json: Option<BundleSongJson> = None;

    let rd = fs::read_dir(&bundle_root)
        .map_err(|e| format!("Failed to read directory {}: {e}", bundle_root.display()))?;
    for ent in rd {
        let ent = ent.map_err(|e| format!("Failed to read directory entry: {e}"))?;
        let p = ent.path();
        let entry_meta =
            fs::symlink_metadata(&p).map_err(|e| format!("Failed to stat {}: {e}", p.display()))?;
        if entry_meta.file_type().is_symlink() {
            return Err(format!(
                "Song Bundle directory contains a disallowed symlink: {}.",
                p.display()
            ));
        }
        if !entry_meta.is_file() {
            continue;
        }
        let file_name = ent.file_name().to_string_lossy().to_string();
        if file_name == "song.json" {
            let buf = fs::read(&p).map_err(|e| format!("Failed to read {}: {e}", p.display()))?;
            song_json = Some(parse_and_validate_song_json(&buf)?);
        } else {
            record_bundle_mix_or_tab(
                &file_name,
                file_name.clone(),
                &mut mix_by_mode,
                &mut tab_entry,
            )?;
        }
    }

    let folder_slug = bundle_root
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string);
    let raw_slug = song_json
        .as_ref()
        .map(|s| s.slug.trim().to_string())
        .filter(|s| !s.is_empty())
        .or(folder_slug)
        .ok_or_else(|| "Song Bundle does not specify a song slug.".to_string())?;
    let slug = stems::validate_slug(&raw_slug)?;

    if !mix_by_mode.contains_key("full") {
        return Err(format!(
            "Song Bundle '{slug}' is missing a required 'full' Audio Mix."
        ));
    }

    Ok(ParsedBundle {
        kind: BundleSourceKind::Dir { root: bundle_root },
        slug,
        song_json,
        audio_mixes: ordered_audio_mixes(mix_by_mode),
        tab_entry,
    })
}

fn parse_bundle(source_path: &Path) -> Result<ParsedBundle, String> {
    let meta = fs::symlink_metadata(source_path)
        .map_err(|e| format!("Song Bundle not found at {}: {e}", source_path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Song Bundle path cannot be a symlink: {}.",
            source_path.display()
        ));
    }
    if meta.is_dir() {
        inspect_dir_bundle(source_path)
    } else if meta.is_file() {
        inspect_zip_bundle(source_path)
    } else {
        Err(format!(
            "Unsupported Song Bundle path: {}.",
            source_path.display()
        ))
    }
}

fn build_import_preview(
    parsed: &ParsedBundle,
    catalog: &SongCatalog,
    songs_dir: &Path,
) -> ImportPreview {
    let title = parsed
        .song_json
        .as_ref()
        .map(|s| s.title.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| crate::song_catalog::title_case_slug(&parsed.slug));
    let format = parsed
        .song_json
        .as_ref()
        .and_then(|s| s.export.as_ref())
        .map(|e| e.format.clone())
        .or_else(|| {
            parsed
                .audio_mixes
                .iter()
                .find(|(m, _, _)| m == "full")
                .map(|(_, ext, _)| ext.clone())
        });
    let bitrate = parsed
        .song_json
        .as_ref()
        .and_then(|s| s.export.as_ref())
        .map(|e| e.bitrate.clone());
    let existing_song = catalog.song_exists_in_catalog_or_disk(&parsed.slug);
    let existing_has_lossless = catalog.song_has_lossless_full(&parsed.slug)
        || dir_has_any_lossless_mix(&songs_dir.join(&parsed.slug));

    ImportPreview {
        slug: parsed.slug.clone(),
        title,
        format,
        bitrate,
        audio_mixes: parsed
            .audio_mixes
            .iter()
            .map(|(m, ext, _)| (m.clone(), ext.clone()))
            .collect(),
        has_tabs: parsed.tab_entry.is_some(),
        tab_file: parsed.tab_entry.as_ref().map(|(name, _)| name.clone()),
        loop_count: parsed
            .song_json
            .as_ref()
            .map(|s| s.loops.len())
            .unwrap_or(0),
        has_song_json: parsed.song_json.is_some(),
        existing_song,
        existing_has_lossless,
    }
}

/// Inspects and validates a Song Bundle (`.zip` or plain directory) without modifying disk.
#[allow(dead_code)] // Convenience wrapper; UI import uses `inspect_bundle_with_catalog`.
pub fn inspect_bundle(source_path: &Path, songs_dir: &Path) -> Result<ImportPreview, String> {
    let catalog = SongCatalog::new(songs_dir.join("songs.json"), songs_dir.to_path_buf());
    inspect_bundle_with_catalog(source_path, songs_dir, &catalog)
}

/// Inspects and validates a Song Bundle using an existing [`SongCatalog`] handle.
pub fn inspect_bundle_with_catalog(
    source_path: &Path,
    songs_dir: &Path,
    catalog: &SongCatalog,
) -> Result<ImportPreview, String> {
    let parsed = parse_bundle(source_path)?;
    Ok(build_import_preview(&parsed, catalog, songs_dir))
}

fn build_portable_import(parsed: &ParsedBundle) -> PortableSongImport {
    let slug = parsed.slug.clone();
    let title = parsed
        .song_json
        .as_ref()
        .map(|s| s.title.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| crate::song_catalog::title_case_slug(&slug));
    let mut imported_tracks = BTreeMap::new();
    for (mode, ext, _) in &parsed.audio_mixes {
        imported_tracks.insert(mode.clone(), format!("{slug}/{mode}.{ext}"));
    }

    let tabs = match (parsed.song_json.as_ref(), parsed.tab_entry.as_ref()) {
        (Some(sj), Some((tab_name, _))) => {
            let meta = sj.tabs.clone().unwrap_or_default();
            Some(TabsCfg {
                file: format!("{slug}/{tab_name}"),
                default_part: meta.default_part,
                offset: round_cs(meta.offset),
                unroll_repeats: meta.unroll_repeats,
                sync_anchors: normalize_anchors(&meta.sync_anchors),
                songsterr_url: meta.songsterr_url.unwrap_or_default(),
            })
        }
        (None, Some((tab_name, _))) => Some(TabsCfg {
            file: format!("{slug}/{tab_name}"),
            ..TabsCfg::default()
        }),
        _ => None,
    };

    let loops = parsed.song_json.as_ref().map(|sj| {
        sj.loops
            .iter()
            .map(|l| SavedLoop {
                id: l.id.clone(),
                label: l.label.clone(),
                start_s: round_ms(l.start_s),
                end_s: round_ms(l.end_s),
                start_coord: l.start_coord.as_ref().map(|c| LoopCoord {
                    bar: c.bar,
                    pass: c.pass,
                    beat: c.beat,
                }),
                end_coord: l.end_coord.as_ref().map(|c| LoopCoord {
                    bar: c.bar,
                    pass: c.pass,
                    beat: c.beat,
                }),
                mastery: MasteryState::NotStarted,
                best_clean_speed_pct: None,
                practice_time_s: 0,
                last_practiced_at: None,
            })
            .collect()
    });

    let timelines = parsed.song_json.as_ref().map(|sj| {
        let conv = |list: &[BundleMarkerJson]| {
            list.iter()
                .map(|m| Marker {
                    time: round_cs(m.time),
                    scene: m.scene,
                    label: if m.label.trim().is_empty() {
                        format!("Scene {}", m.scene)
                    } else {
                        m.label.clone()
                    },
                })
                .collect()
        };
        Timelines {
            bass: conv(&sj.timelines.bass),
            guitar: conv(&sj.timelines.guitar),
        }
    });

    PortableSongImport {
        slug,
        title,
        duration: parsed.song_json.as_ref().map(|s| s.duration),
        imported_tracks,
        tabs,
        loops,
        timelines,
    }
}

fn extract_parsed_bundle_to_dir(
    source_path: &Path,
    parsed: &ParsedBundle,
    stage_dir: &Path,
) -> Result<(), String> {
    match parsed.kind {
        BundleSourceKind::Zip => {
            let file = File::open(source_path).map_err(|e| {
                format!("Failed to open Song Bundle {}: {e}", source_path.display())
            })?;
            let mut archive = ZipArchive::new(file)
                .map_err(|e| format!("Invalid Song Bundle zip {}: {e}", source_path.display()))?;
            for (mode, ext, raw_name) in &parsed.audio_mixes {
                let mut entry = archive
                    .by_name(raw_name)
                    .map_err(|e| format!("Missing zip entry '{raw_name}': {e}"))?;
                let dst = stage_dir.join(format!("{mode}.{ext}"));
                let mut out = File::create(&dst)
                    .map_err(|e| format!("Failed to create {}: {e}", dst.display()))?;
                io::copy(&mut entry, &mut out)
                    .map_err(|e| format!("Failed to extract '{raw_name}': {e}"))?;
            }
            if let Some((ref tab_name, ref raw_name)) = parsed.tab_entry {
                let mut entry = archive
                    .by_name(raw_name)
                    .map_err(|e| format!("Missing zip entry '{raw_name}': {e}"))?;
                let dst = stage_dir.join(tab_name);
                let mut out = File::create(&dst)
                    .map_err(|e| format!("Failed to create {}: {e}", dst.display()))?;
                io::copy(&mut entry, &mut out)
                    .map_err(|e| format!("Failed to extract '{raw_name}': {e}"))?;
            }
        }
        BundleSourceKind::Dir { ref root } => {
            for (mode, ext, file_name) in &parsed.audio_mixes {
                let src = root.join(file_name);
                let dst = stage_dir.join(format!("{mode}.{ext}"));
                fs::copy(&src, &dst).map_err(|e| {
                    format!("Failed to copy {} to {}: {e}", src.display(), dst.display())
                })?;
            }
            if let Some((ref tab_name, ref file_name)) = parsed.tab_entry {
                let src = root.join(file_name);
                let dst = stage_dir.join(tab_name);
                fs::copy(&src, &dst).map_err(|e| {
                    format!("Failed to copy {} to {}: {e}", src.display(), dst.display())
                })?;
            }
        }
    }
    Ok(())
}

/// Safely imports a Song Bundle (`.zip` or plain directory) into `songs_dir` and `catalog`.
///
/// Refuses to overwrite an existing Song unless `force` is `true`. Uses sibling
/// staging and rollback backups so failed imports never corrupt an existing Song.
pub fn import_bundle(
    source_path: &Path,
    songs_dir: &Path,
    catalog: &mut SongCatalog,
    force: bool,
) -> Result<ImportResult, String> {
    let parsed = parse_bundle(source_path)?;
    let preview = build_import_preview(&parsed, catalog, songs_dir);

    if preview.existing_song && !force {
        return if preview.existing_has_lossless {
            Err(format!(
                "Song '{}' already exists with lossless .flac Audio Mixes. Re-run with --force to replace them with this Song Bundle.",
                preview.slug
            ))
        } else {
            Err(format!(
                "Song '{}' already exists. Re-run with --force to overwrite it.",
                preview.slug
            ))
        };
    }

    fs::create_dir_all(songs_dir)
        .map_err(|e| format!("Failed to create songs dir {}: {e}", songs_dir.display()))?;

    let mut stage = TempDirGuard::create(songs_dir, &format!(".maple-import-{}", parsed.slug))?;
    extract_parsed_bundle_to_dir(source_path, &parsed, stage.path())?;

    let dest_dir = songs_dir.join(&parsed.slug);
    let portable_import = build_portable_import(&parsed);

    if !dest_dir.exists() {
        fs::rename(stage.path(), &dest_dir).map_err(|e| {
            format!(
                "Failed to install Song Bundle into {}: {e}",
                dest_dir.display()
            )
        })?;
        stage.disarm();
        if let Err(e) = catalog.upsert_imported_song(&portable_import) {
            if let Err(rm_err) = fs::remove_dir_all(&dest_dir) {
                eprintln!(
                    "failed to roll back installed Song Bundle directory '{}': {rm_err}",
                    dest_dir.display()
                );
            }
            return Err(format!("Failed to update Song Catalog: {e}"));
        }
    } else {
        let backup =
            TempDirGuard::create(songs_dir, &format!(".maple-import-backup-{}", parsed.slug))?;
        let mut backed_up: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut moved_in: Vec<PathBuf> = Vec::new();

        let rollback = |backed_up: &[(PathBuf, PathBuf)], moved_in: &[PathBuf]| {
            for p in moved_in {
                if let Err(rm_err) = fs::remove_file(p) {
                    eprintln!(
                        "failed to remove staged file '{}' during import rollback: {rm_err}",
                        p.display()
                    );
                }
            }
            for (orig, bak) in backed_up {
                if let Err(mv_err) = fs::rename(bak, orig) {
                    eprintln!(
                        "failed to restore backup '{}' to '{}' during import rollback: {mv_err}",
                        bak.display(),
                        orig.display()
                    );
                }
            }
        };

        let commit_files = (|| -> Result<(), String> {
            for (mode, new_ext, _) in &parsed.audio_mixes {
                // Move aside any existing sibling files for this mode across all extensions
                // so `.flac > .opus > .m4a > .mp3` priority does not shadow imported mixes.
                for &ext in AUDIO_MIX_EXT_PRIORITY {
                    let existing = dest_dir.join(format!("{mode}.{ext}"));
                    if existing.is_file() {
                        let bak = backup.path().join(format!("{mode}.{ext}"));
                        fs::rename(&existing, &bak).map_err(|e| {
                            format!("Failed to back up {}: {e}", existing.display())
                        })?;
                        backed_up.push((existing, bak));
                    }
                }
                let src = stage.path().join(format!("{mode}.{new_ext}"));
                let dst = dest_dir.join(format!("{mode}.{new_ext}"));
                fs::rename(&src, &dst).map_err(|e| {
                    format!("Failed to move {} to {}: {e}", src.display(), dst.display())
                })?;
                moved_in.push(dst);
            }

            if let Some((ref new_tab_name, _)) = parsed.tab_entry {
                for &ext in SUPPORTED_TAB_EXTS {
                    let existing = dest_dir.join(format!("tab.{ext}"));
                    if existing.is_file() {
                        let bak = backup.path().join(format!("tab.{ext}"));
                        fs::rename(&existing, &bak).map_err(|e| {
                            format!("Failed to back up {}: {e}", existing.display())
                        })?;
                        backed_up.push((existing, bak));
                    }
                }
                let src = stage.path().join(new_tab_name);
                let dst = dest_dir.join(new_tab_name);
                fs::rename(&src, &dst).map_err(|e| {
                    format!("Failed to move {} to {}: {e}", src.display(), dst.display())
                })?;
                moved_in.push(dst);
            }
            Ok(())
        })();

        if let Err(e) = commit_files {
            rollback(&backed_up, &moved_in);
            return Err(e);
        }

        if let Err(e) = catalog.upsert_imported_song(&portable_import) {
            rollback(&backed_up, &moved_in);
            return Err(format!("Failed to update Song Catalog: {e}"));
        }
    }

    Ok(ImportResult {
        slug: preview.slug,
        title: preview.title,
        imported_mixes: parsed.audio_mixes.into_iter().map(|(m, _, _)| m).collect(),
        imported_tab: parsed.tab_entry.map(|(name, _)| name),
        overwritten_existing: preview.existing_song,
        replaced_lossless: preview.existing_has_lossless,
    })
}

/// CLI entrypoint for `maple export`.
pub fn run_export_cli(
    args: &[String],
    songs_dir: &Path,
    catalog: &SongCatalog,
    exports_dir: &Path,
    transcoder: &dyn BundleAudioTranscoder,
) -> i32 {
    let opts = match parse_export_cli_args(args) {
        Ok(CliParse::Help) => {
            println!("{}", export_usage());
            return 0;
        }
        Ok(CliParse::Run(o)) => o,
        Err(e) => {
            eprintln!("error: {e}\n\n{}", export_usage());
            return 2;
        }
    };

    let progress = |step: usize, total: usize, msg: &str| {
        eprintln!("[{step}/{total}] {msg}");
    };
    match export_bundle(
        &opts,
        songs_dir,
        catalog,
        exports_dir,
        transcoder,
        Some(&progress),
    ) {
        Ok(res) => {
            println!(
                "Exported Song Bundle '{}' ({} Audio Mix{}) to {}",
                res.slug,
                res.exported_mixes.len(),
                if res.exported_mixes.len() == 1 {
                    ""
                } else {
                    "es"
                },
                res.output_path.display()
            );
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

/// CLI entrypoint for `maple import`.
pub fn run_import_cli(args: &[String], songs_dir: &Path, catalog: &mut SongCatalog) -> i32 {
    let opts = match parse_import_cli_args(args) {
        Ok(CliParse::Help) => {
            println!("{}", import_usage());
            return 0;
        }
        Ok(CliParse::Run(o)) => o,
        Err(e) => {
            eprintln!("error: {e}\n\n{}", import_usage());
            return 2;
        }
    };

    match import_bundle(&opts.source, songs_dir, catalog, opts.force) {
        Ok(res) => {
            if res.replaced_lossless {
                eprintln!(
                    "warning: replaced existing lossless .flac Audio Mixes for '{}'.",
                    res.slug
                );
            }
            println!(
                "Imported Song Bundle '{}' ({} Audio Mix{}) into {}",
                res.slug,
                res.imported_mixes.len(),
                if res.imported_mixes.len() == 1 {
                    ""
                } else {
                    "es"
                },
                songs_dir.join(&res.slug).display()
            );
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::atomic_write_json;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    #[derive(Clone, Debug)]
    struct RecordedTranscode {
        input: PathBuf,
        output: PathBuf,
        format: BundleFormat,
        bitrate: BundleBitrate,
        tags: AudioMetadataTags,
    }

    #[derive(Default)]
    struct FakeTranscoder {
        calls: Mutex<Vec<RecordedTranscode>>,
    }

    impl FakeTranscoder {
        fn calls(&self) -> Vec<RecordedTranscode> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl BundleAudioTranscoder for FakeTranscoder {
        fn transcode(
            &self,
            input_path: &Path,
            output_path: &Path,
            format: BundleFormat,
            bitrate: &BundleBitrate,
            tags: &AudioMetadataTags,
        ) -> Result<(), String> {
            self.calls.lock().unwrap().push(RecordedTranscode {
                input: input_path.to_path_buf(),
                output: output_path.to_path_buf(),
                format,
                bitrate: bitrate.clone(),
                tags: tags.clone(),
            });
            fs::write(
                output_path,
                format!("fake-{}-{}", format.as_str(), tags.title),
            )
            .map_err(|e| e.to_string())
        }
    }

    fn mk_tmp(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!(
            "maple-bundle-test-{}-{nanos}-{label}",
            std::process::id()
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    fn seed_song(dir: &Path, slug: &str, tab_ext: Option<&str>) -> (PathBuf, PathBuf, SongCatalog) {
        let songs_dir = dir.join("songs");
        let song_dir = songs_dir.join(slug);
        fs::create_dir_all(&song_dir).unwrap();
        for mode in ["full", "no_bass", "bass", "drums"] {
            fs::write(song_dir.join(format!("{mode}.flac")), b"fLaC-audio").unwrap();
        }
        let mut tabs_json = Value::Null;
        if let Some(ext) = tab_ext {
            fs::write(song_dir.join(format!("tab.{ext}")), b"GP-TAB-DATA").unwrap();
            tabs_json = json!({
                "file": format!("{slug}/tab.{ext}"),
                "default_part": 3,
                "offset": -0.45,
                "unroll_repeats": true,
                "songsterr_url": "https://www.songsterr.com/a/wsa/tool-pneuma",
                "sync_anchors": [{ "bar": 4, "pass": 2, "time": 12.34 }]
            });
        }
        let songs_file = songs_dir.join("songs.json");
        let mut song_obj = json!({
            "slug": slug,
            "title": "Pneuma",
            "match": ["tool pneuma"],
            "duration": 713.5,
            "preset_sets": [{ "id": "set-1", "label": "Rig", "instrument": "bass", "members": ["u1", "u2"] }],
            "timelines": {
                "bass": [{ "time": 10.5, "scene": 2, "label": "Verse" }],
                "guitar": [{ "time": 20.0, "scene": 3, "label": "Chorus" }]
            },
            "loops": [{
                "id": "loop-1",
                "label": "Intro",
                "start_s": 0.0,
                "end_s": 16.0,
                "start_coord": { "bar": 1, "pass": 1, "beat": 1 },
                "end_coord": { "bar": 5, "pass": 1, "beat": 1 },
                "mastery": "learned",
                "best_clean_speed_pct": 105,
                "practice_time_s": 420,
                "last_practiced_at": "2026-12-01T12:00:00Z"
            }]
        });
        if !tabs_json.is_null() {
            song_obj["tabs"] = tabs_json;
        }
        let catalog_json = json!({
            "preset_links": { "uuid-1": [slug] },
            "preset_tab_parts": { "uuid-1": { slug: 3 } },
            "songs": [song_obj]
        });
        atomic_write_json(&songs_file, &catalog_json).unwrap();
        let catalog = SongCatalog::new(songs_file, songs_dir.clone());
        let exports_dir = dir.join("exports");
        (songs_dir, exports_dir, catalog)
    }

    #[test]
    fn bitrate_format_and_cli_flag_parsing() {
        assert_eq!(BundleFormat::parse("m4a").unwrap(), BundleFormat::M4a);
        assert_eq!(BundleFormat::parse("OPUS").unwrap(), BundleFormat::Opus);
        assert_eq!(BundleFormat::parse("mp3").unwrap(), BundleFormat::Mp3);
        assert!(BundleFormat::parse("wav").is_err());

        assert_eq!(
            BundleBitrate::parse("192k", BundleFormat::M4a).unwrap(),
            BundleBitrate::Kbps(192)
        );
        assert_eq!(
            BundleBitrate::parse("128", BundleFormat::Opus).unwrap(),
            BundleBitrate::Kbps(128)
        );
        assert_eq!(
            BundleBitrate::parse("v2", BundleFormat::Mp3).unwrap(),
            BundleBitrate::Mp3Vbr(2)
        );
        assert!(BundleBitrate::parse("v2", BundleFormat::M4a).is_err());
        assert!(BundleBitrate::parse("v10", BundleFormat::Mp3).is_err());
        assert!(BundleBitrate::parse("32k", BundleFormat::Opus).is_err());
        assert!(BundleBitrate::parse("512k", BundleFormat::M4a).is_err());

        assert_eq!(
            validate_instruments("Drums, bass, bass").unwrap(),
            vec!["bass", "drums"]
        );
        assert!(validate_instruments("").is_err());
        assert!(validate_instruments("sax").is_err());

        let CliParse::Help = parse_export_cli_args(&s(&["--help"])).unwrap() else {
            panic!("expected help");
        };
        let custom_out = std::env::temp_dir().join("maple-custom-out");
        let custom_out_str = custom_out.to_string_lossy().into_owned();
        let CliParse::Run(opts) = parse_export_cli_args(&s(&[
            "pneuma",
            "--bitrate",
            "v4",
            "--format",
            "mp3",
            "--instruments",
            "bass,drums",
            "--no-tabs",
            "--no-zip",
            "--out",
            &custom_out_str,
        ]))
        .unwrap() else {
            panic!("expected parsed options");
        };
        assert_eq!(opts.slug, "pneuma");
        assert_eq!(opts.format, BundleFormat::Mp3);
        assert_eq!(opts.bitrate, BundleBitrate::Mp3Vbr(4));
        assert_eq!(opts.instruments, Some(s(&["bass", "drums"])));
        assert!(!opts.include_tabs);
        assert!(!opts.zip);
        assert_eq!(opts.out, Some(custom_out));

        assert!(parse_export_cli_args(&s(&[])).is_err());
        assert!(parse_export_cli_args(&s(&["Bad_Slug"])).is_err());
        assert!(parse_export_cli_args(&s(&["pneuma", "--bogus"])).is_err());
        assert!(parse_export_cli_args(&s(&["pneuma", "--instruments", ""])).is_err());
        assert!(parse_export_cli_args(&s(&["pneuma", "--instruments="])).is_err());

        let zip_path = std::env::temp_dir().join("maple-pneuma.zip");
        let zip_path_str = zip_path.to_string_lossy().into_owned();
        let CliParse::Run(imp) = parse_import_cli_args(&s(&[&zip_path_str, "--force"])).unwrap()
        else {
            panic!("expected import opts");
        };
        assert_eq!(imp.source, zip_path);
        assert!(imp.force);
        assert!(parse_import_cli_args(&s(&[])).is_err());
    }

    #[test]
    fn export_bundle_zip_stored_strips_personal_state_and_preserves_tabs() {
        let dir = mk_tmp("export_zip");
        for ext in ["gp", "gp5"] {
            let sub = dir.join(ext);
            fs::create_dir_all(&sub).unwrap();
            let (songs_dir, exports_dir, catalog) = seed_song(&sub, "pneuma", Some(ext));
            let transcoder = FakeTranscoder::default();
            let progress_log = Mutex::new(Vec::new());
            let opts = ExportOptions {
                slug: "pneuma".to_string(),
                format: BundleFormat::M4a,
                bitrate: BundleBitrate::Kbps(192),
                instruments: Some(s(&["bass"])),
                include_tabs: true,
                zip: true,
                out: None,
            };
            let cb = |step: usize, total: usize, msg: &str| {
                progress_log
                    .lock()
                    .unwrap()
                    .push((step, total, msg.to_string()));
            };
            let res = export_bundle(
                &opts,
                &songs_dir,
                &catalog,
                &exports_dir,
                &transcoder,
                Some(&cb),
            )
            .expect("export bundle");

            assert_eq!(res.output_path, exports_dir.join("pneuma-portable.zip"));
            assert_eq!(res.exported_mixes, vec!["full", "no_bass", "bass"]);
            assert_eq!(
                res.included_tab.as_deref(),
                Some(format!("tab.{ext}").as_str())
            );

            let calls = transcoder.calls();
            assert_eq!(calls.len(), 3);
            assert!(calls[0].input.ends_with("pneuma/full.flac"));
            assert!(calls[0].output.ends_with("full.m4a"));
            assert_eq!(calls[0].format, BundleFormat::M4a);
            assert_eq!(calls[0].bitrate, BundleBitrate::Kbps(192));
            assert_eq!(calls[0].tags.title, "Pneuma (Full)");
            assert_eq!(calls[0].tags.album, "Pneuma");
            assert_eq!(calls[0].tags.track, "1/3");
            assert_eq!(calls[1].tags.title, "Pneuma (No Bass)");
            assert_eq!(calls[2].tags.track, "3/3");
            assert!(!progress_log.lock().unwrap().is_empty());

            let mut archive = ZipArchive::new(File::open(&res.output_path).unwrap()).unwrap();
            let mut names = Vec::new();
            let mut song_json_raw = String::new();
            for i in 0..archive.len() {
                let mut e = archive.by_index(i).unwrap();
                assert_eq!(
                    e.compression(),
                    CompressionMethod::Stored,
                    "entry {} must be ZIP_STORED",
                    e.name()
                );
                assert!(e.name().starts_with("pneuma/"), "entry {}", e.name());
                names.push(e.name().to_string());
                if e.name() == "pneuma/song.json" {
                    e.read_to_string(&mut song_json_raw).unwrap();
                }
            }
            assert!(names.contains(&format!("pneuma/tab.{ext}")));
            assert!(names.contains(&"pneuma/full.m4a".to_string()));
            assert!(names.contains(&"pneuma/no_bass.m4a".to_string()));
            assert!(names.contains(&"pneuma/bass.m4a".to_string()));
            assert!(!names.contains(&"pneuma/drums.m4a".to_string()));

            let parsed: Value = serde_json::from_str(&song_json_raw).unwrap();
            assert_eq!(parsed["schema_version"], 1);
            assert_eq!(parsed["slug"], "pneuma");
            assert_eq!(parsed["tabs"]["file"], format!("tab.{ext}"));
            assert_eq!(
                parsed["tabs"]["sync_anchors"],
                json!([{"bar": 4, "pass": 2, "time": 12.34}])
            );
            assert_eq!(
                parsed["tabs"]["songsterr_url"],
                "https://www.songsterr.com/a/wsa/tool-pneuma"
            );
            assert_eq!(parsed["export"]["format"], "m4a");
            assert_eq!(parsed["export"]["bitrate"], "192k");
            assert_eq!(parsed["export"]["instruments"], json!(["bass"]));
            assert!(parsed.get("preset_links").is_none());
            assert!(parsed.get("preset_sets").is_none());
            assert!(parsed.get("preset_tab_parts").is_none());
            let l0 = &parsed["loops"][0];
            assert_eq!(l0["id"], "loop-1");
            assert!(l0.get("mastery").is_none());
            assert!(l0.get("best_clean_speed_pct").is_none());
            assert!(l0.get("practice_time_s").is_none());
            assert!(l0.get("last_practiced_at").is_none());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_bundle_empty_instrument_list_exports_full_only() {
        let dir = mk_tmp("export_full_only");
        let (songs_dir, exports_dir, catalog) = seed_song(&dir, "pneuma", Some("gp5"));
        let transcoder = FakeTranscoder::default();
        let opts = ExportOptions {
            slug: "pneuma".to_string(),
            format: BundleFormat::M4a,
            bitrate: BundleBitrate::Kbps(192),
            instruments: Some(Vec::new()),
            include_tabs: false,
            zip: false,
            out: None,
        };
        let res = export_bundle(&opts, &songs_dir, &catalog, &exports_dir, &transcoder, None)
            .expect("full-only export");

        assert_eq!(res.exported_mixes, vec!["full"]);
        assert!(res.included_tab.is_none());
        let calls = transcoder.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].output.ends_with("full.m4a"));

        let raw = fs::read_to_string(res.output_path.join("song.json")).unwrap();
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["export"]["instruments"], json!([]));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_and_import_plain_folder_roundtrip() {
        let dir = mk_tmp("folder_roundtrip");
        let (songs_dir, exports_dir, catalog) = seed_song(&dir, "pneuma", Some("gp5"));
        let transcoder = FakeTranscoder::default();
        let opts = ExportOptions {
            slug: "pneuma".to_string(),
            format: BundleFormat::Opus,
            bitrate: BundleBitrate::Kbps(128),
            instruments: None,
            include_tabs: true,
            zip: false,
            out: None,
        };
        let exp = export_bundle(&opts, &songs_dir, &catalog, &exports_dir, &transcoder, None)
            .expect("plain folder export");
        assert_eq!(exp.output_path, exports_dir.join("pneuma"));
        assert!(exp.output_path.join("song.json").is_file());
        assert!(exp.output_path.join("full.opus").is_file());

        let dst_songs = dir.join("dest/songs");
        fs::create_dir_all(&dst_songs).unwrap();
        let mut dst_catalog = SongCatalog::new(dst_songs.join("songs.json"), dst_songs.clone());
        let preview = inspect_bundle(&exp.output_path, &dst_songs).expect("inspect folder");
        assert_eq!(preview.slug, "pneuma");
        assert_eq!(preview.format.as_deref(), Some("opus"));
        assert_eq!(preview.bitrate.as_deref(), Some("128k"));
        assert!(!preview.existing_song);
        assert!(preview.has_tabs);

        let imp = import_bundle(&exp.output_path, &dst_songs, &mut dst_catalog, false)
            .expect("import folder");
        assert_eq!(imp.slug, "pneuma");
        assert!(dst_songs.join("pneuma/full.opus").is_file());
        assert!(dst_songs.join("pneuma/tab.gp5").is_file());
        assert_eq!(dst_catalog.song_loops("pneuma").len(), 1);
        assert_eq!(
            dst_catalog.song_tabs_cfg("pneuma").sync_anchors,
            [SyncAnchor {
                bar: 4,
                pass: 2,
                time: 12.34
            }]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_bundle_saves_one_sync_anchor_per_bar_and_pass() {
        let dir = mk_tmp("import_anchors");
        let source = dir.join("pneuma");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("full.opus"), b"audio").unwrap();
        fs::write(source.join("tab.gp5"), b"GP-TAB-DATA").unwrap();
        let metadata = json!({
            "schema_version": 1,
            "slug": "pneuma",
            "tabs": {"file": "tab.gp5", "sync_anchors": [
                {"bar": 4, "pass": 2, "time": 12.344},
                {"bar": 4, "time": 6.0},
                {"bar": 4, "pass": -1, "time": 6.127}
            ]}
        });
        atomic_write_json(&source.join("song.json"), &metadata).unwrap();

        let songs = dir.join("songs");
        fs::create_dir_all(&songs).unwrap();
        let file = songs.join("songs.json");
        let mut catalog = SongCatalog::new(file.clone(), songs.clone());
        import_bundle(&source, &songs, &mut catalog, false).unwrap();
        let saved: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(
            saved["songs"][0]["tabs"]["sync_anchors"],
            json!([
                {"bar": 4, "pass": 1, "time": 6.13},
                {"bar": 4, "pass": 2, "time": 12.34}
            ])
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_rejects_traversal_absolute_symlink_missing_full_and_bad_slug() {
        let dir = mk_tmp("security");
        let songs_dir = dir.join("songs");
        fs::create_dir_all(&songs_dir).unwrap();

        let write_zip = |name: &str, entries: &[(&str, &[u8])]| -> PathBuf {
            let p = dir.join(name);
            let mut zw = ZipWriter::new(File::create(&p).unwrap());
            for (path, data) in entries {
                let opts =
                    SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
                zw.start_file(*path, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
            p
        };

        let traversal = write_zip(
            "traversal.zip",
            &[("pneuma/full.m4a", b"ok"), ("../evil.txt", b"boom")],
        );
        assert!(
            inspect_bundle(&traversal, &songs_dir)
                .unwrap_err()
                .contains("traversal")
        );

        let absolute = write_zip(
            "abs.zip",
            &[("pneuma/full.m4a", b"ok"), ("/etc/passwd", b"root")],
        );
        assert!(
            inspect_bundle(&absolute, &songs_dir)
                .unwrap_err()
                .contains("absolute")
        );

        let backslash = write_zip(
            "backslash.zip",
            &[
                ("pneuma/full.m4a", b"ok"),
                ("pneuma\\..\\evil.txt", b"boom"),
            ],
        );
        assert!(
            inspect_bundle(&backslash, &songs_dir)
                .unwrap_err()
                .contains("backslash")
        );

        let symlink = dir.join("symlink.zip");
        {
            let mut zw = ZipWriter::new(File::create(&symlink).unwrap());
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zw.start_file("pneuma/full.m4a", opts).unwrap();
            zw.write_all(b"ok").unwrap();
            zw.add_symlink("pneuma/link.m4a", "/etc/passwd", opts)
                .unwrap();
            zw.finish().unwrap();
        }
        assert!(
            inspect_bundle(&symlink, &songs_dir)
                .unwrap_err()
                .contains("symlink")
        );

        let missing_full = write_zip("no-full.zip", &[("pneuma/bass.m4a", b"ok")]);
        assert!(
            inspect_bundle(&missing_full, &songs_dir)
                .unwrap_err()
                .contains("full")
        );

        let bad_slug = write_zip("bad-slug.zip", &[("Bad_Slug/full.m4a", b"ok")]);
        assert!(inspect_bundle(&bad_slug, &songs_dir).is_err());

        let bad_schema = write_zip(
            "bad-schema.zip",
            &[
                ("pneuma/full.m4a", b"ok"),
                (
                    "pneuma/song.json",
                    br#"{"schema_version":99,"slug":"pneuma"}"#,
                ),
            ],
        );
        assert!(
            inspect_bundle(&bad_schema, &songs_dir)
                .unwrap_err()
                .contains("schema_version")
        );

        let dup_mix = write_zip(
            "dup-mix.zip",
            &[("pneuma/full.m4a", b"ok"), ("pneuma/full.opus", b"dup")],
        );
        assert!(
            inspect_bundle(&dup_mix, &songs_dir)
                .unwrap_err()
                .contains("duplicate Audio Mix")
        );

        let dup_tab = write_zip(
            "dup-tab.zip",
            &[
                ("pneuma/full.m4a", b"ok"),
                ("pneuma/tab.gp", b"a"),
                ("pneuma/tab.gp5", b"b"),
            ],
        );
        assert!(
            inspect_bundle(&dup_tab, &songs_dir)
                .unwrap_err()
                .contains("duplicate Tabs")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_conflict_refuses_lossless_and_force_merges_and_cleans_stale_files() {
        let dir = mk_tmp("conflict_force");
        let (src_songs, exports_dir, src_catalog) = seed_song(&dir, "pneuma", Some("gp"));
        let transcoder = FakeTranscoder::default();
        let exp = export_bundle(
            &ExportOptions {
                slug: "pneuma".to_string(),
                format: BundleFormat::M4a,
                bitrate: BundleBitrate::Kbps(192),
                instruments: Some(s(&["bass"])),
                include_tabs: true,
                zip: true,
                out: None,
            },
            &src_songs,
            &src_catalog,
            &exports_dir,
            &transcoder,
            None,
        )
        .unwrap();

        // Prepare destination with lossless .flac mixes, a stale tab.gp5, local presets, and mastery.
        let dst_dir = dir.join("dst");
        let (dst_songs, _, mut dst_catalog) = seed_song(&dst_dir, "pneuma", Some("gp5"));
        assert!(dst_catalog.song_has_lossless_full("pneuma"));

        // Default import must refuse and call out lossless .flac.
        let err = import_bundle(&exp.output_path, &dst_songs, &mut dst_catalog, false)
            .expect_err("expected refusal without --force");
        assert!(
            err.contains("lossless") && err.contains(".flac"),
            "got: {err}"
        );
        assert!(dst_songs.join("pneuma/full.flac").is_file());

        // Force import replaces covered modes, removes stale .flac and tab.gp5, preserves unreplaced drums.flac.
        let res = import_bundle(&exp.output_path, &dst_songs, &mut dst_catalog, true)
            .expect("force import");
        assert!(res.overwritten_existing);
        assert!(res.replaced_lossless);

        let target_song = dst_songs.join("pneuma");
        assert!(target_song.join("full.m4a").is_file());
        assert!(!target_song.join("full.flac").exists());
        assert!(target_song.join("no_bass.m4a").is_file());
        assert!(!target_song.join("no_bass.flac").exists());
        assert!(target_song.join("bass.m4a").is_file());
        assert!(!target_song.join("bass.flac").exists());
        // drums was not in the bundle so it remains untouched.
        assert!(target_song.join("drums.flac").is_file());
        // stale tab.gp5 removed in favor of tab.gp.
        assert!(target_song.join("tab.gp").is_file());
        assert!(!target_song.join("tab.gp5").exists());

        // Local preset links, preset sets, preset_tab_parts, match prefixes, and loop mastery survive.
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(dst_songs.join("songs.json")).unwrap())
                .unwrap();
        assert_eq!(saved["preset_links"]["uuid-1"], json!(["pneuma"]));
        assert_eq!(saved["preset_tab_parts"]["uuid-1"]["pneuma"], 3);
        assert_eq!(saved["songs"][0]["match"], json!(["tool pneuma"]));
        assert_eq!(saved["songs"][0]["preset_sets"][0]["id"], "set-1");
        let loops = dst_catalog.song_loops("pneuma");
        assert_eq!(loops[0].mastery, MasteryState::Learned);
        assert_eq!(loops[0].best_clean_speed_pct, Some(105));
        assert_eq!(loops[0].practice_time_s, 420);
        // Active full mix discovery now resolves to imported .m4a (not shadowed by old .flac).
        assert!(!dst_catalog.song_has_lossless_full("pneuma"));
        assert_eq!(
            dst_catalog
                .song_track_paths("pneuma")
                .get("full")
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("full.m4a")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_runners_export_and_import_return_expected_exit_codes() {
        let dir = mk_tmp("cli_runners");
        let (songs_dir, exports_dir, catalog) = seed_song(&dir, "pneuma", Some("gp5"));
        let transcoder = FakeTranscoder::default();

        assert_eq!(
            run_export_cli(
                &s(&["--help"]),
                &songs_dir,
                &catalog,
                &exports_dir,
                &transcoder
            ),
            0
        );
        assert_eq!(
            run_export_cli(
                &s(&["pneuma", "--format", "opus"]),
                &songs_dir,
                &catalog,
                &exports_dir,
                &transcoder
            ),
            0
        );
        assert!(exports_dir.join("pneuma-portable.zip").is_file());

        let dst_songs = dir.join("cli_dst/songs");
        fs::create_dir_all(&dst_songs).unwrap();
        let mut dst_catalog = SongCatalog::new(dst_songs.join("songs.json"), dst_songs.clone());
        let zip_arg = exports_dir
            .join("pneuma-portable.zip")
            .to_string_lossy()
            .to_string();
        assert_eq!(
            run_import_cli(&s(&["--help"]), &dst_songs, &mut dst_catalog),
            0
        );
        assert_eq!(
            run_import_cli(&s(&[&zip_arg]), &dst_songs, &mut dst_catalog),
            0
        );
        // Second import without --force fails with exit code 1.
        assert_eq!(
            run_import_cli(&s(&[&zip_arg]), &dst_songs, &mut dst_catalog),
            1
        );
        // With --force succeeds.
        assert_eq!(
            run_import_cli(&s(&[&zip_arg, "--force"]), &dst_songs, &mut dst_catalog),
            0
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
