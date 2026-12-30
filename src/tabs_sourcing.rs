//! Pure-domain Guitar Pro **Tabs** sourcing, browser deep-link planning,
//! bounded Downloads/archive discovery & ranking, and unified import /
//! convert-then-import orchestration.
//!
//! Zero `gtk4`, `libc`, `std::process::Command`, or network dependencies.

use crate::gp_parser;
use crate::song_catalog::SUPPORTED_TAB_EXTS;
#[cfg(test)]
use crate::song_catalog::{SongCatalog, TabsCfg};
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Notation extensions that can be converted into Guitar Pro via an optional
/// local external converter (such as TuxGuitar).
pub const CONVERTIBLE_TAB_EXTS: &[&str] = &["ptb", "tg", "xml", "mxl", "mid", "midi"];

/// Returns all natively supported and convertible tab extensions (lowercase).
pub fn all_importable_tab_exts() -> Vec<&'static str> {
    let mut out = Vec::with_capacity(SUPPORTED_TAB_EXTS.len() + CONVERTIBLE_TAB_EXTS.len());
    out.extend_from_slice(SUPPORTED_TAB_EXTS);
    out.extend_from_slice(CONVERTIBLE_TAB_EXTS);
    out
}

/// Classification of a tab candidate's file extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabFormatKind {
    NativeGp,
    Convertible,
}

/// Classifies a path's extension case-insensitively as native Guitar Pro or convertible.
pub fn classify_tab_extension(path: &Path) -> Option<TabFormatKind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    if SUPPORTED_TAB_EXTS.contains(&ext.as_str()) {
        Some(TabFormatKind::NativeGp)
    } else if CONVERTIBLE_TAB_EXTS.contains(&ext.as_str()) {
        Some(TabFormatKind::Convertible)
    } else {
        None
    }
}

/// Display tier for browser deep-link search buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabSearchTier {
    Primary,
    Secondary,
}

/// Known legitimate, ToS-compliant Guitar Pro tab sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabSearchSource {
    UltimateGuitar,
    Songsterr,
    SheetHappens,
    GproTab,
    GuitarProTabs,
}

/// A single pre-filled browser search or saved reference link descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabSearchLink {
    pub source: TabSearchSource,
    pub tier: TabSearchTier,
    pub label: &'static str,
    pub url: String,
    pub is_direct_reference: bool,
}

/// RFC 3986 percent-encoding for URL query parameter values (UTF-8 byte-wise).
pub fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.trim().bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(hex_upper(byte >> 4));
            out.push(hex_upper(byte & 0x0f));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}

/// Validates that a URL uses an explicit `http://` or `https://` scheme with a non-empty host
/// and contains no control characters or internal whitespace.
pub fn validate_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if let Some(r) = lower.strip_prefix("https://") {
            let offset = trimmed.len() - r.len();
            &trimmed[offset..]
        } else {
            let r = lower.strip_prefix("http://")?;
            let offset = trimmed.len() - r.len();
            &trimmed[offset..]
        }
    };
    let host = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if host.is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

/// Builds ordered browser deep-links for finding legitimate Guitar Pro **Tabs**
/// for a **Song** without making any automated network requests.
pub fn plan_tab_search_links(song_title: &str, songsterr_url: Option<&str>) -> Vec<TabSearchLink> {
    let query = song_title.trim();
    let encoded = percent_encode_query(query);

    let (songsterr_href, is_direct) = match songsterr_url.and_then(validate_http_url) {
        Some(url) => (url, true),
        None => (
            format!("https://www.songsterr.com/a/wa/search?pattern={encoded}"),
            false,
        ),
    };

    vec![
        TabSearchLink {
            source: TabSearchSource::UltimateGuitar,
            tier: TabSearchTier::Primary,
            label: "Ultimate Guitar",
            url: format!(
                "https://www.ultimate-guitar.com/search.php?search_type=title&type=500&value={encoded}"
            ),
            is_direct_reference: false,
        },
        TabSearchLink {
            source: TabSearchSource::Songsterr,
            tier: TabSearchTier::Primary,
            label: "Songsterr",
            url: songsterr_href,
            is_direct_reference: is_direct,
        },
        TabSearchLink {
            source: TabSearchSource::SheetHappens,
            tier: TabSearchTier::Primary,
            label: "Sheet Happens",
            url: format!("https://www.sheethappenspublishing.com/search?q={encoded}"),
            is_direct_reference: false,
        },
        TabSearchLink {
            source: TabSearchSource::GproTab,
            tier: TabSearchTier::Secondary,
            label: "gprotab.net",
            url: format!("https://gprotab.net/en/search?q={encoded}"),
            is_direct_reference: false,
        },
        TabSearchLink {
            source: TabSearchSource::GuitarProTabs,
            tier: TabSearchTier::Secondary,
            label: "guitarprotabs",
            url: format!("https://guitarprotabs.org/search.php?search={encoded}"),
            is_direct_reference: false,
        },
    ]
}

/// Origin folder of a discovered candidate file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateSource {
    Downloads,
    LocalArchive,
}

/// Metadata for a discovered candidate notation file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabCandidate {
    pub path: PathBuf,
    pub file_name: String,
    pub relative_dir: String,
    pub extension: String,
    pub format_kind: TabFormatKind,
    pub source: CandidateSource,
    pub modified: Option<SystemTime>,
    pub relevance: i32,
}

/// Health status of scanning a single directory source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanStatus {
    Ok,
    Missing,
    Unreadable(String),
    Truncated,
}

/// Result of scanning a single directory source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceScanResult {
    pub status: ScanStatus,
    pub candidates: Vec<TabCandidate>,
}

/// Traversal and result caps to keep directory discovery bounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabScanBounds {
    pub max_depth: usize,
    pub max_scanned_entries: usize,
    pub max_results_per_source: usize,
}

impl Default for TabScanBounds {
    fn default() -> Self {
        Self {
            max_depth: 5,
            max_scanned_entries: 4_000,
            max_results_per_source: 24,
        }
    }
}

/// Inputs for discovering Downloads and local archive candidates for a **Song**.
#[derive(Clone, Debug)]
pub struct TabDiscoveryRequest<'a> {
    pub downloads_dir: Option<&'a Path>,
    pub archive_dir: Option<&'a Path>,
    pub song_title: &'a str,
    pub song_slug: &'a str,
    pub filter_query: &'a str,
    pub bounds: TabScanBounds,
}

/// Combined discovery output for Downloads and optional local archive sources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabDiscoveryResult {
    pub downloads: SourceScanResult,
    pub archive: Option<SourceScanResult>,
}

fn tokenize(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn compact_alnum(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut nchars = needle.chars();
    let mut cur = nchars.next();
    for h in haystack.chars() {
        if Some(h) == cur {
            cur = nchars.next();
            if cur.is_none() {
                return true;
            }
        }
    }
    false
}

fn score_against_tokens(
    haystack_lower: &str,
    haystack_compact: &str,
    tokens: &[String],
    full_compact: &str,
) -> i32 {
    if tokens.is_empty() && full_compact.is_empty() {
        return 0;
    }
    let mut score = 0;
    let mut matched = 0usize;
    for tok in tokens {
        if haystack_lower.contains(tok.as_str()) {
            matched += 1;
            score += 20 + (tok.len().min(12) as i32) * 2;
        } else if tok.len() >= 3 && haystack_compact.contains(tok.as_str()) {
            matched += 1;
            score += 14;
        }
    }
    if !tokens.is_empty() && matched == tokens.len() {
        score += 35;
    }
    if full_compact.len() >= 3 && haystack_compact.contains(full_compact) {
        score += 45;
    } else if full_compact.len() >= 4
        && score == 0
        && is_subsequence(full_compact, haystack_compact)
    {
        score += 10;
    }
    score
}

fn compute_song_relevance(
    file_stem: &str,
    relative_dir: &str,
    song_title: &str,
    song_slug: &str,
) -> i32 {
    let target = if relative_dir.is_empty() {
        file_stem.to_string()
    } else {
        format!("{relative_dir} {file_stem}")
    };
    let lower = target.to_lowercase();
    let compact = compact_alnum(&target);

    let title_tokens = tokenize(song_title);
    let title_compact = compact_alnum(song_title);
    let slug_tokens = tokenize(song_slug);
    let slug_compact = compact_alnum(song_slug);

    let s_title = score_against_tokens(&lower, &compact, &title_tokens, &title_compact);
    let s_slug = score_against_tokens(&lower, &compact, &slug_tokens, &slug_compact);
    s_title.max(s_slug)
}

fn compute_filter_score(file_name: &str, relative_dir: &str, filter_query: &str) -> i32 {
    let target = if relative_dir.is_empty() {
        file_name.to_string()
    } else {
        format!("{relative_dir}/{file_name}")
    };
    let lower = target.to_lowercase();
    let compact = compact_alnum(&target);
    let tokens = tokenize(filter_query);
    let full_compact = compact_alnum(filter_query);
    score_against_tokens(&lower, &compact, &tokens, &full_compact)
}

fn scan_directory(
    root: &Path,
    source: CandidateSource,
    recursive: bool,
    song_title: &str,
    song_slug: &str,
    filter_query: &str,
    bounds: TabScanBounds,
) -> SourceScanResult {
    if !root.exists() {
        return SourceScanResult {
            status: ScanStatus::Missing,
            candidates: Vec::new(),
        };
    }
    let canon_root = match fs::canonicalize(root) {
        Ok(p) => p,
        Err(e) => {
            return SourceScanResult {
                status: ScanStatus::Unreadable(e.to_string()),
                candidates: Vec::new(),
            };
        }
    };
    if let Err(e) = fs::read_dir(&canon_root) {
        return SourceScanResult {
            status: ScanStatus::Unreadable(e.to_string()),
            candidates: Vec::new(),
        };
    }

    let filter_trimmed = filter_query.trim();
    let has_filter = !filter_trimmed.is_empty();
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(canon_root.clone());

    let mut stack: Vec<(PathBuf, usize)> = vec![(canon_root.clone(), 0)];
    let mut scanned_entries = 0usize;
    let mut truncated = false;
    let mut candidates = Vec::new();

    while let Some((dir, depth)) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry_res in rd {
            if scanned_entries >= bounds.max_scanned_entries {
                truncated = true;
                break;
            }
            scanned_entries += 1;
            let Ok(entry) = entry_res else {
                continue;
            };
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };

            if ft.is_symlink() {
                let Ok(resolved) = fs::canonicalize(&path) else {
                    continue;
                };
                if !resolved.starts_with(&canon_root) {
                    continue;
                }
                if resolved.is_dir() {
                    if recursive
                        && depth < bounds.max_depth
                        && visited_dirs.insert(resolved.clone())
                    {
                        stack.push((resolved, depth + 1));
                    }
                    continue;
                }
                if !resolved.is_file() {
                    continue;
                }
                if let Some(cand) = maybe_build_candidate(
                    &canon_root,
                    &path,
                    &resolved,
                    source,
                    song_title,
                    song_slug,
                    if has_filter {
                        Some(filter_trimmed)
                    } else {
                        None
                    },
                ) {
                    candidates.push(cand);
                }
                continue;
            }

            if ft.is_dir() {
                if recursive && depth < bounds.max_depth {
                    let Ok(resolved) = fs::canonicalize(&path) else {
                        continue;
                    };
                    if resolved.starts_with(&canon_root) && visited_dirs.insert(resolved.clone()) {
                        stack.push((resolved, depth + 1));
                    }
                }
                continue;
            }

            if ft.is_file()
                && let Some(cand) = maybe_build_candidate(
                    &canon_root,
                    &path,
                    &path,
                    source,
                    song_title,
                    song_slug,
                    if has_filter {
                        Some(filter_trimmed)
                    } else {
                        None
                    },
                )
            {
                candidates.push(cand);
            }
        }
        if truncated {
            break;
        }
    }

    candidates.sort_by(|a, b| {
        b.relevance
            .cmp(&a.relevance)
            .then_with(|| format_rank(b.format_kind).cmp(&format_rank(a.format_kind)))
            .then_with(|| b.modified.cmp(&a.modified))
            .then_with(|| a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
    });
    candidates.truncate(bounds.max_results_per_source);

    SourceScanResult {
        status: if truncated {
            ScanStatus::Truncated
        } else {
            ScanStatus::Ok
        },
        candidates,
    }
}

fn format_rank(kind: TabFormatKind) -> u8 {
    match kind {
        TabFormatKind::NativeGp => 1,
        TabFormatKind::Convertible => 0,
    }
}

fn maybe_build_candidate(
    canon_root: &Path,
    display_path: &Path,
    stat_path: &Path,
    source: CandidateSource,
    song_title: &str,
    song_slug: &str,
    filter_query: Option<&str>,
) -> Option<TabCandidate> {
    let format_kind = classify_tab_extension(display_path)?;
    let file_name = display_path.file_name()?.to_str()?.to_string();
    let file_stem = display_path.file_stem()?.to_str()?;
    let extension = display_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let relative_dir = display_path
        .parent()
        .and_then(|p| p.strip_prefix(canon_root).ok())
        .map(|rel| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default();

    let relevance = if let Some(filter) = filter_query {
        let f_score = compute_filter_score(&file_name, &relative_dir, filter);
        if f_score <= 0 {
            return None;
        }
        f_score
    } else {
        compute_song_relevance(file_stem, &relative_dir, song_title, song_slug)
    };

    let modified = fs::metadata(stat_path).ok().and_then(|m| m.modified().ok());

    Some(TabCandidate {
        path: display_path.to_path_buf(),
        file_name,
        relative_dir,
        extension,
        format_kind,
        source,
        modified,
        relevance,
    })
}

/// Discovers and ranks candidate Guitar Pro and convertible notation files from
/// the Downloads directory (top-level) and optional local archive (recursive).
/// Never spawns external processes or performs network I/O.
pub fn discover_tab_candidates(req: &TabDiscoveryRequest<'_>) -> TabDiscoveryResult {
    let downloads = match req.downloads_dir {
        Some(dir) => scan_directory(
            dir,
            CandidateSource::Downloads,
            false,
            req.song_title,
            req.song_slug,
            "",
            req.bounds,
        ),
        None => SourceScanResult {
            status: ScanStatus::Missing,
            candidates: Vec::new(),
        },
    };
    let archive = req.archive_dir.map(|dir| {
        scan_directory(
            dir,
            CandidateSource::LocalArchive,
            true,
            req.song_title,
            req.song_slug,
            req.filter_query,
            req.bounds,
        )
    });
    TabDiscoveryResult { downloads, archive }
}

/// Formats a file modification timestamp as a concise relative age label.
pub fn format_relative_age(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(mtime) = modified else {
        return String::new();
    };
    let secs = now.duration_since(mtime).map(|d| d.as_secs()).unwrap_or(0);
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3_600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3_600)
    } else if secs < 86_400 * 30 {
        format!("{}d ago", secs / 86_400)
    } else if secs < 86_400 * 365 {
        format!("{}mo ago", secs / (86_400 * 30))
    } else {
        format!("{}y ago", secs / (86_400 * 365))
    }
}

/// Errors produced by an [`ExternalTabConverter`] implementation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabConvertError {
    NotInstalled,
    Timeout { timeout_secs: u64 },
    Failed(String),
}

/// Boundary for optional local conversion of `.ptb`/`.tg`/MusicXML/MIDI into `.gp5`/`.gp`.
pub trait ExternalTabConverter {
    fn converter_name(&self) -> &str;
    fn is_available(&self) -> bool;
    fn convert_to_gp(&self, src_path: &Path, out_dir: &Path) -> Result<PathBuf, TabConvertError>;
}

/// Structured user-facing errors returned by unified tab import orchestration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabImportError {
    UnsupportedExtension(String),
    ConverterNotInstalled {
        extension: String,
        converter_hint: String,
    },
    ConversionTimedOut {
        converter_name: String,
        timeout_secs: u64,
    },
    ConversionFailed {
        converter_name: String,
        detail: String,
    },
    ConvertedOutputInvalid {
        detail: String,
    },
    CatalogImportFailed(String),
}

impl fmt::Display for TabImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedExtension(ext) if ext.is_empty() => {
                write!(f, "Unsupported file type (no extension).")
            }
            Self::UnsupportedExtension(ext) => {
                write!(f, "Unsupported file type: .{ext}.")
            }
            Self::ConverterNotInstalled {
                extension,
                converter_hint,
            } => write!(
                f,
                "Direct parsing requires a Guitar Pro file (.gp/.gpx/.gp5/.gp4/.gp3). Install {converter_hint} or convert .{extension} to .gp5 locally, then import."
            ),
            Self::ConversionTimedOut {
                converter_name,
                timeout_secs,
            } => write!(
                f,
                "{converter_name} timed out after {timeout_secs}s while converting Tabs."
            ),
            Self::ConversionFailed {
                converter_name,
                detail,
            } => write!(f, "{converter_name} failed to convert Tabs: {detail}"),
            Self::ConvertedOutputInvalid { detail } => {
                write!(f, "Converted Guitar Pro file is invalid: {detail}")
            }
            Self::CatalogImportFailed(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for TabImportError {}

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

/// RAII guard that removes a per-attempt temporary conversion directory on drop.
#[derive(Debug)]
struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(prefix: &str) -> Result<Self, String> {
        let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("{prefix}_{}_{}_{}", std::process::id(), seq, nanos));
        fs::create_dir_all(&path).map_err(|e| format!("Failed to create temp directory: {e}"))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "failed to clean up temp conversion directory '{}': {e}",
                self.path.display()
            );
        }
    }
}

/// A validated converted Guitar Pro file held inside an auto-cleaning temp directory.
#[derive(Debug)]
pub struct StagedConvertedTab {
    converted_path: PathBuf,
    _guard: TempDirGuard,
}

impl StagedConvertedTab {
    pub fn path(&self) -> &Path {
        &self.converted_path
    }
}

/// Converts a non-Guitar Pro notation file into a fresh temporary directory and
/// validates the resulting `.gp5`/`.gp` output with `gp_parser`.
/// If conversion or validation fails, the temporary directory is removed before returning.
pub fn prepare_converted_tab_file(
    src_path: &Path,
    converter: &dyn ExternalTabConverter,
) -> Result<StagedConvertedTab, TabImportError> {
    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !CONVERTIBLE_TAB_EXTS.contains(&ext.as_str()) {
        return Err(TabImportError::UnsupportedExtension(ext));
    }
    if !converter.is_available() {
        return Err(TabImportError::ConverterNotInstalled {
            extension: ext,
            converter_hint: converter.converter_name().to_string(),
        });
    }

    let guard =
        TempDirGuard::create("maple_tab_convert").map_err(TabImportError::CatalogImportFailed)?;
    let out_path = converter
        .convert_to_gp(src_path, guard.path())
        .map_err(|err| match err {
            TabConvertError::NotInstalled => TabImportError::ConverterNotInstalled {
                extension: ext.clone(),
                converter_hint: converter.converter_name().to_string(),
            },
            TabConvertError::Timeout { timeout_secs } => TabImportError::ConversionTimedOut {
                converter_name: converter.converter_name().to_string(),
                timeout_secs,
            },
            TabConvertError::Failed(detail) => TabImportError::ConversionFailed {
                converter_name: converter.converter_name().to_string(),
                detail,
            },
        })?;

    if classify_tab_extension(&out_path) != Some(TabFormatKind::NativeGp) {
        return Err(TabImportError::ConvertedOutputInvalid {
            detail: format!("unexpected output extension: {}", out_path.display()),
        });
    }
    let meta = fs::metadata(&out_path).map_err(|e| TabImportError::ConvertedOutputInvalid {
        detail: format!("missing output file: {e}"),
    })?;
    if meta.len() == 0 {
        return Err(TabImportError::ConvertedOutputInvalid {
            detail: "converter produced an empty file".to_string(),
        });
    }
    gp_parser::parse_tab_file(&out_path)
        .map_err(|detail| TabImportError::ConvertedOutputInvalid { detail })?;

    Ok(StagedConvertedTab {
        converted_path: out_path,
        _guard: guard,
    })
}

/// Unified import entry point for both native `.gp*` files and convertible
/// notation formats (`.ptb`, `.tg`, `.xml`, `.mxl`, `.mid`, `.midi`).
#[cfg(test)]
pub fn import_tab_candidate(
    catalog: &mut SongCatalog,
    slug: &str,
    src_path: &Path,
    converter: &dyn ExternalTabConverter,
) -> Result<TabsCfg, TabImportError> {
    match classify_tab_extension(src_path) {
        Some(TabFormatKind::NativeGp) => catalog
            .import_song_tab_file(slug, src_path)
            .map_err(TabImportError::CatalogImportFailed),
        Some(TabFormatKind::Convertible) => {
            let staged = prepare_converted_tab_file(src_path, converter)?;
            let res = catalog
                .import_song_tab_file(slug, staged.path())
                .map_err(TabImportError::CatalogImportFailed);
            drop(staged);
            res
        }
        None => {
            let ext = src_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            Err(TabImportError::UnsupportedExtension(ext))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write;
    use std::rc::Rc;
    use std::time::Duration;

    fn mk_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "maple_tabs_sourcing_{}_{}_{}",
            name,
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_minimal_gp_file(path: &Path, title: &str) {
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<GPIF>
  <Score><Title>{title}</Title><Artist>Test Artist</Artist></Score>
  <MasterTrack><Tracks>0</Tracks></MasterTrack>
  <MasterBars>
    <MasterBar><Time>4/4</Time><Bars>0</Bars></MasterBar>
  </MasterBars>
  <Tracks>
    <Track id="0"><Name>Bass</Name></Track>
  </Tracks>
  <Bars><Bar id="0"><Voices>0</Voices></Bar></Bars>
  <Voices><Voice id="0"><Beats></Beats></Voice></Voices>
  <Beats></Beats>
  <Rhythms></Rhythms>
</GPIF>"#
        );
        let file = fs::File::create(path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("Content/score.gpif", opts).unwrap();
        zw.write_all(xml.as_bytes()).unwrap();
        zw.finish().unwrap();
    }

    fn seed_catalog(dir: &Path) -> (PathBuf, PathBuf) {
        let songs_dir = dir.join("songs");
        fs::create_dir_all(&songs_dir).unwrap();
        let songs_file = songs_dir.join("songs.json");
        let raw = serde_json::json!({
            "songs": [
                {
                    "slug": "schism",
                    "title": "Schism",
                    "duration": 400.0,
                    "default_inst": "bass",
                    "tracks": {},
                    "timelines": { "bass": [], "guitar": [] },
                    "tabs": {}
                }
            ]
        });
        fs::write(&songs_file, serde_json::to_string_pretty(&raw).unwrap()).unwrap();
        (songs_file, songs_dir)
    }

    struct FakeConverter {
        name: String,
        available: bool,
        mode: FakeConvertMode,
        seen_out_dirs: Rc<RefCell<Vec<PathBuf>>>,
    }

    enum FakeConvertMode {
        WriteValidGp,
        WriteCorruptGp,
        Fail(String),
        Timeout(u64),
    }

    impl ExternalTabConverter for FakeConverter {
        fn converter_name(&self) -> &str {
            &self.name
        }

        fn is_available(&self) -> bool {
            self.available
        }

        fn convert_to_gp(
            &self,
            _src_path: &Path,
            out_dir: &Path,
        ) -> Result<PathBuf, TabConvertError> {
            self.seen_out_dirs.borrow_mut().push(out_dir.to_path_buf());
            match &self.mode {
                FakeConvertMode::WriteValidGp => {
                    let out = out_dir.join("converted.gp");
                    write_minimal_gp_file(&out, "Converted Score");
                    Ok(out)
                }
                FakeConvertMode::WriteCorruptGp => {
                    let out = out_dir.join("bad.gp");
                    fs::write(&out, b"not a valid zip or gp file").unwrap();
                    Ok(out)
                }
                FakeConvertMode::Fail(msg) => Err(TabConvertError::Failed(msg.clone())),
                FakeConvertMode::Timeout(secs) => Err(TabConvertError::Timeout {
                    timeout_secs: *secs,
                }),
            }
        }
    }

    #[test]
    fn deep_links_encode_special_and_unicode_titles_and_include_all_tiers() {
        let title = "Artist - Song (Live) & Part 2 + Café";
        let enc = percent_encode_query(title);
        assert!(!enc.contains(' '));
        assert!(!enc.contains('&'));
        assert!(!enc.contains('+'));
        assert!(enc.contains("%26"));
        assert!(enc.contains("%2B"));
        assert!(enc.contains("Caf%C3%A9"));

        let links = plan_tab_search_links(title, None);
        assert_eq!(links.len(), 5);

        let ug = links
            .iter()
            .find(|l| l.source == TabSearchSource::UltimateGuitar)
            .unwrap();
        assert_eq!(ug.tier, TabSearchTier::Primary);
        assert!(ug.url.contains("search_type=title&type=500&value="));
        assert!(ug.url.ends_with(&enc));

        let st = links
            .iter()
            .find(|l| l.source == TabSearchSource::Songsterr)
            .unwrap();
        assert_eq!(st.tier, TabSearchTier::Primary);
        assert!(!st.is_direct_reference);
        assert!(st.url.contains("songsterr.com/a/wa/search?pattern="));

        let sh = links
            .iter()
            .find(|l| l.source == TabSearchSource::SheetHappens)
            .unwrap();
        assert_eq!(sh.tier, TabSearchTier::Primary);
        assert!(sh.url.contains("sheethappenspublishing.com/search?q="));

        let secondary: Vec<_> = links
            .iter()
            .filter(|l| l.tier == TabSearchTier::Secondary)
            .map(|l| l.source)
            .collect();
        assert_eq!(
            secondary,
            vec![TabSearchSource::GproTab, TabSearchSource::GuitarProTabs]
        );
    }

    #[test]
    fn deep_links_prefer_valid_songsterr_url_and_reject_invalid_schemes() {
        let saved = "https://www.songsterr.com/a/wsa/tool-pneuma-bass-tab-s455388";
        let links = plan_tab_search_links("Tool - Pneuma", Some(saved));
        let st = links
            .iter()
            .find(|l| l.source == TabSearchSource::Songsterr)
            .unwrap();
        assert_eq!(st.url, saved);
        assert!(st.is_direct_reference);

        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://example.com/tab",
            "https://bad host/path",
            "   ",
        ] {
            let fallback = plan_tab_search_links("Tool - Pneuma", Some(bad));
            let st_fb = fallback
                .iter()
                .find(|l| l.source == TabSearchSource::Songsterr)
                .unwrap();
            assert!(!st_fb.is_direct_reference, "must reject '{bad}'");
            assert!(
                st_fb
                    .url
                    .starts_with("https://www.songsterr.com/a/wa/search?pattern="),
                "must fall back for '{bad}'"
            );
        }
    }

    #[test]
    fn discovery_filters_ranks_and_prefers_native_gp_over_convertible() {
        let dir = mk_temp_dir("discovery_ranking");
        let dl = dir.join("Downloads");
        fs::create_dir_all(&dl).unwrap();

        fs::write(dl.join("notes.txt"), b"ignore").unwrap();
        fs::write(dl.join("manual.pdf"), b"ignore").unwrap();
        fs::write(dl.join("track.mp3"), b"ignore").unwrap();
        fs::write(dl.join("archive.zip"), b"ignore").unwrap();

        // Matching convertible and native files vs newer unrelated file.
        let older_native = dl.join("Tool - Schism.GP5");
        let older_conv = dl.join("Tool - Schism.ptb");
        let newer_unrelated = dl.join("Unrelated Song.gp");
        fs::write(&older_conv, b"ptb").unwrap();
        std::thread::sleep(Duration::from_millis(15));
        fs::write(&older_native, b"gp5").unwrap();
        std::thread::sleep(Duration::from_millis(15));
        fs::write(&newer_unrelated, b"gp").unwrap();

        let res = discover_tab_candidates(&TabDiscoveryRequest {
            downloads_dir: Some(&dl),
            archive_dir: None,
            song_title: "Tool - Schism",
            song_slug: "schism",
            filter_query: "",
            bounds: TabScanBounds::default(),
        });
        assert_eq!(res.downloads.status, ScanStatus::Ok);
        let names: Vec<_> = res
            .downloads
            .candidates
            .iter()
            .map(|c| c.file_name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "Tool - Schism.GP5",
                "Tool - Schism.ptb",
                "Unrelated Song.gp"
            ]
        );
        assert_eq!(
            res.downloads.candidates[0].format_kind,
            TabFormatKind::NativeGp
        );
        assert_eq!(
            res.downloads.candidates[1].format_kind,
            TabFormatKind::Convertible
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_discovery_supports_nested_paths_filter_depth_and_caps() {
        let dir = mk_temp_dir("archive_discovery");
        let arch = dir.join("Tabs");
        let nested = arch.join("Tool").join("Lateralus");
        let deep = nested.join("a").join("b").join("c");
        fs::create_dir_all(&deep).unwrap();
        fs::write(nested.join("Schism.gp"), b"gp").unwrap();
        fs::write(arch.join("RootSong.gp5"), b"gp5").unwrap();
        fs::write(deep.join("TooDeep.gp"), b"gp").unwrap();

        let res = discover_tab_candidates(&TabDiscoveryRequest {
            downloads_dir: None,
            archive_dir: Some(&arch),
            song_title: "Schism",
            song_slug: "schism",
            filter_query: "lateralus sch",
            bounds: TabScanBounds {
                max_depth: 2,
                max_scanned_entries: 50,
                max_results_per_source: 10,
            },
        });
        let arch_res = res.archive.expect("archive scan result");
        assert_eq!(arch_res.status, ScanStatus::Ok);
        assert_eq!(arch_res.candidates.len(), 1);
        assert_eq!(arch_res.candidates[0].file_name, "Schism.gp");
        assert_eq!(arch_res.candidates[0].relative_dir, "Tool/Lateralus");

        // Entry cap triggers Truncated status.
        let capped = discover_tab_candidates(&TabDiscoveryRequest {
            downloads_dir: None,
            archive_dir: Some(&arch),
            song_title: "Schism",
            song_slug: "schism",
            filter_query: "",
            bounds: TabScanBounds {
                max_depth: 5,
                max_scanned_entries: 1,
                max_results_per_source: 10,
            },
        });
        assert_eq!(capped.archive.unwrap().status, ScanStatus::Truncated);

        // Missing archive directory fails gracefully while Downloads stays Ok.
        let dl = dir.join("dl");
        fs::create_dir_all(&dl).unwrap();
        fs::write(dl.join("song.gp"), b"gp").unwrap();
        let missing = discover_tab_candidates(&TabDiscoveryRequest {
            downloads_dir: Some(&dl),
            archive_dir: Some(&dir.join("does-not-exist")),
            song_title: "song",
            song_slug: "song",
            filter_query: "",
            bounds: TabScanBounds::default(),
        });
        assert_eq!(missing.downloads.status, ScanStatus::Ok);
        assert_eq!(missing.downloads.candidates.len(), 1);
        assert_eq!(missing.archive.unwrap().status, ScanStatus::Missing);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn archive_discovery_skips_escaping_and_cyclic_symlinks() {
        let dir = mk_temp_dir("symlink_safety");
        let arch = dir.join("Tabs");
        let sub = arch.join("Band");
        let outside = dir.join("Outside");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.gp"), b"secret").unwrap();
        fs::write(sub.join("good.gp5"), b"good").unwrap();

        std::os::unix::fs::symlink(outside.join("secret.gp"), arch.join("escape.gp")).unwrap();
        std::os::unix::fs::symlink(&arch, sub.join("loop")).unwrap();

        let res = discover_tab_candidates(&TabDiscoveryRequest {
            downloads_dir: None,
            archive_dir: Some(&arch),
            song_title: "good",
            song_slug: "good",
            filter_query: "",
            bounds: TabScanBounds::default(),
        });
        let arch_res = res.archive.unwrap();
        assert_eq!(arch_res.status, ScanStatus::Ok);
        let names: Vec<_> = arch_res
            .candidates
            .iter()
            .map(|c| c.file_name.as_str())
            .collect();
        assert_eq!(names, vec!["good.gp5"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_age_formats_common_buckets() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000_000);
        assert_eq!(
            format_relative_age(Some(now - Duration::from_secs(12)), now),
            "just now"
        );
        assert_eq!(
            format_relative_age(Some(now - Duration::from_secs(300)), now),
            "5m ago"
        );
        assert_eq!(
            format_relative_age(Some(now - Duration::from_secs(7_200)), now),
            "2h ago"
        );
        assert_eq!(
            format_relative_age(Some(now - Duration::from_secs(86_400 * 3)), now),
            "3d ago"
        );
        assert_eq!(format_relative_age(None, now), "");
    }

    #[test]
    fn unified_import_handles_native_copy_and_converter_paths_with_cleanup() {
        let dir = mk_temp_dir("unified_import");
        let (songs_file, songs_dir) = seed_catalog(&dir);
        let mut catalog = SongCatalog::new(songs_file, songs_dir.clone());

        let seen = Rc::new(RefCell::new(Vec::new()));
        let ok_conv = FakeConverter {
            name: "TuxGuitar".to_string(),
            available: true,
            mode: FakeConvertMode::WriteValidGp,
            seen_out_dirs: seen.clone(),
        };

        // Native import copies (never moves) source file.
        let src_gp = dir.join("source.gp");
        write_minimal_gp_file(&src_gp, "Native");
        let imported = import_tab_candidate(&mut catalog, "schism", &src_gp, &ok_conv)
            .expect("native import succeeds");
        assert_eq!(imported.file, "schism/tab.gp");
        assert!(src_gp.is_file(), "source file must remain intact");
        assert!(
            seen.borrow().is_empty(),
            "native import must not invoke converter"
        );

        // Convertible file invokes converter, validates, imports, and removes temp dir.
        let src_ptb = dir.join("rare.ptb");
        fs::write(&src_ptb, b"ptb-data").unwrap();
        let converted = import_tab_candidate(&mut catalog, "schism", &src_ptb, &ok_conv)
            .expect("converted import succeeds");
        assert_eq!(converted.file, "schism/tab.gp");
        assert_eq!(seen.borrow().len(), 1);
        assert!(
            !seen.borrow()[0].exists(),
            "temp conversion directory must be deleted after import"
        );

        let before_bytes = fs::read(songs_dir.join("schism/tab.gp")).unwrap();

        // Missing converter returns actionable error and leaves existing Tabs intact.
        let missing_conv = FakeConverter {
            name: "TuxGuitar".to_string(),
            available: false,
            mode: FakeConvertMode::WriteValidGp,
            seen_out_dirs: Rc::new(RefCell::new(Vec::new())),
        };
        let err = import_tab_candidate(&mut catalog, "schism", &src_ptb, &missing_conv)
            .expect_err("missing converter must error");
        assert!(matches!(err, TabImportError::ConverterNotInstalled { .. }));
        assert!(err.to_string().contains("TuxGuitar"));
        assert_eq!(
            fs::read(songs_dir.join("schism/tab.gp")).unwrap(),
            before_bytes
        );

        // Converter failure preserves Tabs and cleans up temp dir.
        let fail_seen = Rc::new(RefCell::new(Vec::new()));
        let fail_conv = FakeConverter {
            name: "TuxGuitar".to_string(),
            available: true,
            mode: FakeConvertMode::Fail("exit 2".to_string()),
            seen_out_dirs: fail_seen.clone(),
        };
        let err = import_tab_candidate(&mut catalog, "schism", &src_ptb, &fail_conv)
            .expect_err("converter failure must error");
        assert!(matches!(err, TabImportError::ConversionFailed { .. }));
        assert!(!fail_seen.borrow()[0].exists());
        assert_eq!(
            fs::read(songs_dir.join("schism/tab.gp")).unwrap(),
            before_bytes
        );

        // Converter timeout preserves Tabs and cleans up temp dir.
        let to_seen = Rc::new(RefCell::new(Vec::new()));
        let to_conv = FakeConverter {
            name: "TuxGuitar".to_string(),
            available: true,
            mode: FakeConvertMode::Timeout(25),
            seen_out_dirs: to_seen.clone(),
        };
        let err = import_tab_candidate(&mut catalog, "schism", &src_ptb, &to_conv)
            .expect_err("converter timeout must error");
        assert!(matches!(err, TabImportError::ConversionTimedOut { .. }));
        assert!(!to_seen.borrow()[0].exists());
        assert_eq!(
            fs::read(songs_dir.join("schism/tab.gp")).unwrap(),
            before_bytes
        );

        // Corrupt converter output preserves Tabs and cleans up temp dir.
        let bad_seen = Rc::new(RefCell::new(Vec::new()));
        let bad_conv = FakeConverter {
            name: "TuxGuitar".to_string(),
            available: true,
            mode: FakeConvertMode::WriteCorruptGp,
            seen_out_dirs: bad_seen.clone(),
        };
        let err = import_tab_candidate(&mut catalog, "schism", &src_ptb, &bad_conv)
            .expect_err("corrupt converted output must error");
        assert!(matches!(err, TabImportError::ConvertedOutputInvalid { .. }));
        assert!(!bad_seen.borrow()[0].exists());
        assert_eq!(
            fs::read(songs_dir.join("schism/tab.gp")).unwrap(),
            before_bytes
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
