mod preset_sets;
mod tabs;
mod timelines_loops;
mod types;

pub use self::preset_sets::{
    auto_preset_set_id, generate_preset_set_id, infer_instrument_from_bank,
    parse_preset_series_suffix, partition_song_setups, preset_set_has_divergence,
    preset_short_label, validate_manual_preset_set,
};
pub(crate) use self::preset_sets::{
    check_members_against_claimed, extract_preset_model_suffix, preset_effective_instrument,
    validate_preset_set_member_instruments,
};
pub use self::timelines_loops::{
    generate_loop_id, instrument_has_mix, markers_equal, pick_default_mix_instrument,
};
#[cfg(test)]
pub use self::types::PresetSetEditorContext;
pub use self::types::{
    ALL_TRACK_MODES, AUDIO_MIX_EXT_PRIORITY, CatalogSetupSnapshot, CatalogSongSetup, LinkedPresets,
    LoopCoord, MAX_PRESET_SET_MEMBERS, MAX_SCENES, MIN_PRESET_SET_MEMBERS, MIX_INST_KEYS, Marker,
    MasteryState, PlayableSong, PortableSongImport, PortableSongSnapshot, PresetPartSync,
    PresetSet, PresetSetOrigin, PresetSetRecord, RepertoireSongSource, SUPPORTED_TAB_EXTS,
    SavedLoop, SongInfo, SongSetups, TIMELINE_INST_KEYS, TabsCfg, Timelines, clamp_clean_speed_pct,
    track_title,
};

use self::preset_sets::{parse_song_preset_sets, resolve_song_preset_sets, song_linked_presets};
use self::tabs::{parse_song_tabs_cfg, parse_tabs_from_entry, write_tabs_into_song_entry};
use self::timelines_loops::{
    discover_song_tracks, parse_song_loops, parse_song_timelines, serialize_loops, sort_markers,
    write_timeline_into_song_entry,
};
use self::types::{CatalogCache, CatalogFile, PlayableSongEntry, SongEntry, TimelinesEntry};
use crate::bias_library::PresetInfo;
use crate::util::{FileFingerprint, atomic_write_json};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct SongCatalog {
    songs_file: PathBuf,
    songs_dir: PathBuf,
    cache: Mutex<CatalogCache>,
    #[cfg(test)]
    read_count: std::sync::atomic::AtomicUsize,
}

impl SongCatalog {
    pub fn new(songs_file: PathBuf, songs_dir: PathBuf) -> Self {
        Self {
            songs_file,
            songs_dir,
            cache: Mutex::new(CatalogCache {
                fingerprint: None,
                loaded: false,
                catalog: CatalogFile::default(),
            }),
            #[cfg(test)]
            read_count: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    pub(crate) fn reset_read_count(&self) {
        self.read_count
            .store(0, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn read_count(&self) -> usize {
        self.read_count.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn resolved_target(&self) -> PathBuf {
        fs::canonicalize(&self.songs_file).unwrap_or_else(|_| self.songs_file.clone())
    }

    fn reload_cache_if_needed(&self, cache: &mut CatalogCache) -> Result<(), String> {
        let target = self.resolved_target();
        let fp = FileFingerprint::of_path(&target);
        let needs_reload = !cache.loaded || cache.fingerprint != fp;
        if !needs_reload {
            return Ok(());
        }
        match fp {
            Some(ref cur_fp) => match fs::read_to_string(&target) {
                Ok(text) => match serde_json::from_str::<CatalogFile>(&text) {
                    Ok(catalog) => {
                        cache.catalog = catalog;
                        cache.fingerprint = Some(cur_fp.clone());
                        cache.loaded = true;
                        Ok(())
                    }
                    Err(e) => {
                        let msg =
                            format!("failed to parse Song Catalog '{}': {e}", target.display());
                        eprintln!("{msg}");
                        if !cache.loaded {
                            cache.catalog = CatalogFile::default();
                            cache.loaded = true;
                        }
                        cache.fingerprint = None;
                        Err(msg)
                    }
                },
                Err(e) => {
                    let msg = format!("failed to read Song Catalog '{}': {e}", target.display());
                    eprintln!("{msg}");
                    if !cache.loaded {
                        cache.catalog = CatalogFile::default();
                        cache.loaded = true;
                    }
                    cache.fingerprint = None;
                    Err(msg)
                }
            },
            None => {
                cache.catalog = CatalogFile::default();
                cache.fingerprint = None;
                cache.loaded = true;
                Ok(())
            }
        }
    }

    /// Refresh the cached `songs.json` if its fingerprint changed.
    ///
    /// On read or JSON parse failure, preserves the last valid cached catalog,
    /// clears the cached fingerprint so subsequent calls retry, logs to stderr,
    /// and returns `Err`.
    pub fn try_refresh(&self) -> Result<(), String> {
        #[cfg(test)]
        self.read_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        self.reload_cache_if_needed(&mut cache)
    }

    fn with_catalog<R>(&self, f: impl FnOnce(&CatalogFile) -> R) -> R {
        #[cfg(test)]
        self.read_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.reload_cache_if_needed(&mut cache);
        f(&cache.catalog)
    }

    /// Unified single-pass traversal of catalog Songs and playable disk-only Song folders.
    ///
    /// Calls `f` once per deduplicated catalog Song entry (passing its discovered Audio Mixes,
    /// which may be empty if the folder is missing or lacks a `full` Audio Mix), and then once
    /// per remaining sorted subdirectory in `songs_dir` that contains playable Audio Mixes.
    fn for_each_song_and_playable_disk<'a>(
        &self,
        catalog: &'a CatalogFile,
        mut f: impl FnMut(PlayableSongEntry<'a>, BTreeMap<String, String>),
    ) {
        let mut seen_catalog = HashSet::new();
        let mut seen_playable = HashSet::new();
        for entry in &catalog.songs {
            let slug = entry.slug.trim();
            if slug.is_empty() || !seen_catalog.insert(slug.to_string()) {
                continue;
            }
            let tracks = discover_song_tracks(&self.songs_dir, entry);
            if !tracks.is_empty() {
                seen_playable.insert(slug.to_string());
            }
            f(PlayableSongEntry::Catalog(entry), tracks);
        }
        if let Ok(rd) = fs::read_dir(&self.songs_dir) {
            let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            children.sort_by_key(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default()
            });
            for child in children {
                if !child.is_dir() {
                    continue;
                }
                let Some(name) = child.file_name().map(|n| n.to_string_lossy().to_string()) else {
                    continue;
                };
                if seen_playable.contains(&name) {
                    continue;
                }
                let synth = SongEntry::synthetic(&name);
                let tracks = discover_song_tracks(&self.songs_dir, &synth);
                if tracks.is_empty() {
                    continue;
                }
                seen_playable.insert(name.clone());
                let title = title_case_slug(&name);
                f(PlayableSongEntry::DiskOnly { slug: name, title }, tracks);
            }
        }
    }

    pub fn list_playable_songs(&self, all_presets: &[PresetInfo]) -> Vec<PlayableSong> {
        self.with_catalog(|catalog| {
            let mut out = Vec::new();
            self.for_each_song_and_playable_disk(catalog, |item, tracks| {
                if tracks.is_empty() {
                    return;
                }
                match item {
                    PlayableSongEntry::Catalog(entry) => {
                        let slug = entry.slug.trim();
                        let linked = song_linked_presets(catalog, entry, all_presets);
                        let preset_sets = resolve_song_preset_sets(entry, &linked);
                        out.push(PlayableSong {
                            slug: slug.to_string(),
                            title: entry.display_title(),
                            duration: entry.duration_or_zero(),
                            linked,
                            preset_sets,
                        });
                    }
                    PlayableSongEntry::DiskOnly { slug, title } => {
                        out.push(PlayableSong {
                            slug,
                            title,
                            duration: 0.0,
                            linked: LinkedPresets::default(),
                            preset_sets: Vec::new(),
                        });
                    }
                }
            });
            out
        })
    }

    #[allow(dead_code)]
    pub fn list_repertoire_songs(&self) -> Vec<RepertoireSongSource> {
        self.with_catalog(|catalog| {
            let mut out = Vec::new();
            self.for_each_song_and_playable_disk(catalog, |item, tracks| {
                if tracks.is_empty() {
                    return;
                }
                match item {
                    PlayableSongEntry::Catalog(entry) => {
                        let slug = entry.slug.trim();
                        out.push(RepertoireSongSource {
                            slug: slug.to_string(),
                            title: entry.display_title(),
                            duration: entry.duration_or_zero(),
                            loops: parse_song_loops(entry),
                        });
                    }
                    PlayableSongEntry::DiskOnly { slug, title } => {
                        out.push(RepertoireSongSource {
                            slug,
                            title,
                            duration: 0.0,
                            loops: Vec::new(),
                        });
                    }
                }
            });
            out
        })
    }

    /// Returns a single consistent read-only snapshot of Song setups and explicit Preset links
    /// without exposing persistence internals or raw JSON values.
    pub fn setup_snapshot(&self, all_presets: &[PresetInfo]) -> CatalogSetupSnapshot {
        self.with_catalog(|catalog| {
            let preset_links = catalog
                .preset_links
                .iter()
                .map(|(uuid, entry)| (uuid.clone(), entry.slugs()))
                .collect();
            let mut songs = Vec::new();
            self.for_each_song_and_playable_disk(catalog, |item, tracks| match item {
                PlayableSongEntry::Catalog(entry) => {
                    let slug = entry.slug.trim().to_string();
                    let linked = song_linked_presets(catalog, entry, all_presets);
                    let preset_sets = resolve_song_preset_sets(entry, &linked);
                    let preset_set_records = parse_song_preset_sets(entry);
                    songs.push(CatalogSongSetup {
                        slug,
                        title: entry.display_title(),
                        duration: entry.duration_or_zero(),
                        has_playable_tracks: !tracks.is_empty(),
                        match_prefixes: entry.match_prefixes().to_vec(),
                        linked,
                        preset_sets,
                        preset_set_records,
                    });
                }
                PlayableSongEntry::DiskOnly { slug, title } => {
                    songs.push(CatalogSongSetup {
                        slug,
                        title,
                        duration: 0.0,
                        has_playable_tracks: true,
                        match_prefixes: Vec::new(),
                        linked: LinkedPresets::default(),
                        preset_sets: Vec::new(),
                        preset_set_records: Vec::new(),
                    });
                }
            });
            CatalogSetupSnapshot {
                songs,
                preset_links,
            }
        })
    }

    pub fn load_song_by_slug(
        &self,
        slug: &str,
        all_presets: &[PresetInfo],
        default_inst: &str,
    ) -> Option<SongInfo> {
        if slug.is_empty() {
            return None;
        }
        self.with_catalog(|catalog| {
            let synth = SongEntry::synthetic(slug);
            let entry = find_song_entry(catalog, slug).unwrap_or(&synth);
            let tracks = discover_song_tracks(&self.songs_dir, entry);
            if tracks.is_empty() {
                return None;
            }
            let duration = entry.duration_or_zero();
            let timelines = parse_song_timelines(entry);
            let loops = parse_song_loops(entry);
            let linked = song_linked_presets(catalog, entry, all_presets);
            let preset_sets = resolve_song_preset_sets(entry, &linked);
            let tabs = parse_song_tabs_cfg(catalog, slug);
            let title = entry.title.clone().unwrap_or_else(|| title_case_slug(slug));
            let inst = if TIMELINE_INST_KEYS.contains(&default_inst) {
                default_inst
            } else {
                "bass"
            };
            Some(SongInfo {
                slug: slug.to_string(),
                title,
                duration,
                tracks,
                timelines,
                default_inst: inst.to_string(),
                linked,
                preset_sets,
                loops,
                tabs,
            })
        })
    }

    fn mutate_locked<R>(
        &self,
        create_if_missing: bool,
        f: impl FnOnce(&mut CatalogFile) -> io::Result<(R, bool)>,
    ) -> io::Result<R> {
        let target = self.resolved_target();
        let fp = FileFingerprint::of_path(&target);
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let needs_reload = !cache.loaded || cache.fingerprint != fp;
        let base = if needs_reload {
            if create_if_missing && !target.exists() {
                CatalogFile::default()
            } else {
                let text = fs::read_to_string(&target)?;
                serde_json::from_str::<CatalogFile>(&text)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
            }
        } else {
            cache.catalog.clone()
        };
        let mut staged = base.clone();
        let (result, dirty) = f(&mut staged)?;
        if !dirty {
            if needs_reload {
                cache.catalog = base;
                cache.fingerprint = fp;
                cache.loaded = true;
            }
            return Ok(result);
        }
        let val = serde_json::to_value(&staged)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        atomic_write_json(&target, &val)?;
        let new_fp = FileFingerprint::of_path(&target);
        cache.catalog = staged;
        cache.fingerprint = new_fp;
        cache.loaded = true;
        Ok(result)
    }

    fn mutate<R>(
        &mut self,
        create_if_missing: bool,
        f: impl FnOnce(&mut CatalogFile) -> io::Result<(R, bool)>,
    ) -> io::Result<R> {
        self.mutate_locked(create_if_missing, f)
    }

    pub fn song_exists_in_catalog_or_disk(&self, slug: &str) -> bool {
        let trimmed = slug.trim();
        if trimmed.is_empty() {
            return false;
        }
        let in_catalog = self.with_catalog(|catalog| find_song_entry(catalog, trimmed).is_ok());
        in_catalog || self.songs_dir.join(trimmed).is_dir()
    }

    pub fn portable_song_snapshot(&self, slug: &str) -> Option<PortableSongSnapshot> {
        let trimmed = slug.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.with_catalog(|catalog| {
            let synth = SongEntry::synthetic(trimmed);
            let entry = find_song_entry(catalog, trimmed).unwrap_or(&synth);
            let tracks: BTreeMap<String, PathBuf> = discover_song_tracks(&self.songs_dir, entry)
                .into_iter()
                .map(|(k, v)| (k, PathBuf::from(v)))
                .collect();
            if tracks.is_empty() {
                return None;
            }
            let title = entry
                .title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| title_case_slug(trimmed));
            Some(PortableSongSnapshot {
                slug: trimmed.to_string(),
                title,
                duration: entry.duration_or_zero(),
                tracks,
                tabs: parse_tabs_from_entry(entry),
                loops: parse_song_loops(entry),
                timelines: parse_song_timelines(entry),
            })
        })
    }

    /// Atomically upserts an imported Song Bundle's metadata into `songs.json`,
    /// preserving local `preset_links`, `preset_tab_parts`, `preset_sets`,
    /// `match` prefixes, unreplaced `tracks`, and per-loop practice stats by `id`.
    pub fn upsert_imported_song(&mut self, import: &PortableSongImport) -> io::Result<()> {
        let slug = import.slug.trim();
        if slug.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Imported song slug cannot be empty.",
            ));
        }
        self.mutate(true, |catalog| {
            let entry = if let Some(pos) = catalog.songs.iter().position(|s| s.slug == slug) {
                &mut catalog.songs[pos]
            } else {
                let title = if import.title.trim().is_empty() {
                    title_case_slug(slug)
                } else {
                    import.title.trim().to_string()
                };
                catalog.songs.push(SongEntry {
                    slug: slug.to_string(),
                    title: Some(title.clone()),
                    match_prefixes: Some(vec![title.to_ascii_lowercase()]),
                    duration: Some(0.0),
                    ..SongEntry::default()
                });
                catalog.songs.last_mut().expect("just pushed song entry")
            };

            if !import.title.trim().is_empty() {
                entry.title = Some(import.title.trim().to_string());
            }
            if let Some(d) = import.duration {
                if d.is_finite() && d > 0.0 {
                    entry.duration = Some(d);
                } else if entry.duration.is_none() {
                    entry.duration = Some(0.0);
                }
            } else if entry.duration.is_none() {
                entry.duration = Some(0.0);
            }

            let mut tracks = entry.tracks.take().unwrap_or_default();
            for (mode, rel_path) in &import.imported_tracks {
                tracks.insert(mode.clone(), json!(rel_path));
            }
            if !tracks.is_empty() {
                entry.tracks = Some(tracks);
            }

            if let Some(ref tls) = import.timelines {
                write_timeline_into_song_entry(entry, "bass", &sort_markers(&tls.bass));
                write_timeline_into_song_entry(entry, "guitar", &sort_markers(&tls.guitar));
            }

            if let Some(ref tcfg) = import.tabs {
                write_tabs_into_song_entry(entry, tcfg);
            }

            if let Some(ref incoming_loops) = import.loops {
                let existing_by_id: HashMap<String, SavedLoop> = parse_song_loops(entry)
                    .into_iter()
                    .map(|l| (l.id.clone(), l))
                    .collect();
                let merged: Vec<SavedLoop> = incoming_loops
                    .iter()
                    .map(|l| {
                        let mut next = l.clone();
                        if let Some(prev) = existing_by_id.get(&l.id) {
                            next.mastery = prev.mastery;
                            next.best_clean_speed_pct = prev.best_clean_speed_pct;
                            next.practice_time_s = prev.practice_time_s;
                            next.last_practiced_at = prev.last_practiced_at.clone();
                        }
                        next
                    })
                    .collect();
                entry.loops = Some(serialize_loops(&merged));
            }

            Ok(((), true))
        })
    }
}

fn find_song_entry<'a>(catalog: &'a CatalogFile, slug: &str) -> io::Result<&'a SongEntry> {
    catalog
        .songs
        .iter()
        .find(|s| s.slug == slug)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Song '{slug}' not found in songs.json."),
            )
        })
}

fn find_song_entry_mut<'a>(
    catalog: &'a mut CatalogFile,
    slug: &str,
) -> io::Result<&'a mut SongEntry> {
    catalog
        .songs
        .iter_mut()
        .find(|s| s.slug == slug)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Song '{slug}' not found in songs.json."),
            )
        })
}

fn ensure_song_entry_in_catalog(catalog: &mut CatalogFile, slug: &str) -> bool {
    if catalog.songs.iter().any(|s| s.slug == slug) {
        return false;
    }
    let display_title = title_case_slug(slug);
    let mut tracks = BTreeMap::new();
    tracks.insert("full".to_string(), json!(format!("{slug}/full.flac")));
    catalog.songs.push(SongEntry {
        slug: slug.to_string(),
        title: Some(display_title.clone()),
        match_prefixes: Some(vec![display_title.to_ascii_lowercase()]),
        duration: Some(0.0),
        tracks: Some(tracks),
        timelines: Some(TimelinesEntry {
            bass: Some(json!([])),
            guitar: Some(json!([])),
            extra: BTreeMap::new(),
        }),
        ..SongEntry::default()
    });
    true
}

pub(crate) fn title_case_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
use crate::tab_timing::SyncAnchor;
#[cfg(test)]
use std::path::Path;

#[cfg(test)]
mod tests;
