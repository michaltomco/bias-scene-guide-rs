use super::preset_sets::{
    parse_song_preset_sets, partition_song_setups, resolve_song_preset_sets, song_linked_presets,
};
use super::types::{
    CatalogFile, PresetPartSync, PresetTabPartEntry, SUPPORTED_TAB_EXTS, SongEntry, TabsCfg,
    TabsEntry,
};
use super::{SongCatalog, find_song_entry, find_song_entry_mut, title_case_slug};
use crate::gp_parser;
use crate::tab_timing::{SyncAnchor, normalize_anchor_pass, normalize_anchors};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(super) fn matching_preset_tab_part_keys(
    catalog: &CatalogFile,
    entry: &SongEntry,
    sync: &PresetPartSync<'_>,
) -> Vec<String> {
    let inst = sync.instrument.trim().to_ascii_lowercase();
    if inst != "bass" && inst != "guitar" {
        return Vec::new();
    }
    let mut keys = Vec::new();
    if !sync.all_presets.is_empty() {
        let linked = song_linked_presets(catalog, entry, sync.all_presets);
        let sets = resolve_song_preset_sets(entry, &linked);
        let setups = partition_song_setups(&linked, &sets);
        for set in &setups.sets {
            if set.instrument == inst {
                let key = set.tab_part_key();
                if !key.is_empty() {
                    keys.push(key.to_string());
                }
            }
        }
        let standalones = if inst == "guitar" {
            &setups.standalone_guitar
        } else {
            &setups.standalone_bass
        };
        for p in standalones {
            if !p.uuid.is_empty() {
                keys.push(p.uuid.clone());
            }
        }
    } else {
        for rec in parse_song_preset_sets(entry) {
            if !rec.id.is_empty() && rec.instrument == inst {
                keys.push(rec.id);
            }
        }
    }
    keys
}

pub(super) fn song_tab_parts_mut<'a>(
    preset_tab_parts: &'a mut BTreeMap<String, PresetTabPartEntry>,
    slug: &str,
) -> &'a mut BTreeMap<String, Value> {
    let song_entry = preset_tab_parts
        .entry(slug.to_string())
        .or_insert_with(|| PresetTabPartEntry::BySong(BTreeMap::new()));
    if !matches!(song_entry, PresetTabPartEntry::BySong(_)) {
        *song_entry = PresetTabPartEntry::BySong(BTreeMap::new());
    }
    let PresetTabPartEntry::BySong(song_parts) = song_entry else {
        unreachable!("normalized to BySong above");
    };
    song_parts
}

impl SongCatalog {
    pub fn song_tabs_cfg(&self, slug: &str) -> TabsCfg {
        self.with_catalog(|catalog| parse_song_tabs_cfg(catalog, slug))
    }

    /// Returns `(title, duration, tabs_cfg)` for a song present in `songs.json`
    /// without requiring audio tracks on disk.
    pub fn song_tab_metadata(&self, slug: &str) -> Option<(String, f64, TabsCfg)> {
        let trimmed = slug.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.with_catalog(|catalog| {
            let entry = find_song_entry(catalog, trimmed).ok()?;
            let title = entry
                .title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| title_case_slug(trimmed));
            Some((
                title,
                entry.duration_or_zero(),
                parse_tabs_from_entry(entry),
            ))
        })
    }

    pub fn preferred_tabs_part(&self, song_slug: &str, preset_or_set_key: &str) -> Option<usize> {
        if preset_or_set_key.is_empty() {
            return None;
        }
        self.with_catalog(|catalog| {
            if !song_slug.is_empty()
                && let Some(PresetTabPartEntry::BySong(map)) =
                    catalog.preset_tab_parts.get(song_slug)
                && let Some(idx) = map.get(preset_or_set_key).and_then(|v| v.as_u64())
            {
                return Some(idx as usize);
            }
            match catalog.preset_tab_parts.get(preset_or_set_key) {
                Some(PresetTabPartEntry::LegacyPart(n)) => Some(*n as usize),
                _ => None,
            }
        })
    }

    pub fn select_tabs_part(
        &mut self,
        slug: &str,
        preset_or_set_key: Option<&str>,
        part_idx: usize,
    ) -> io::Result<()> {
        if let Some(key) = preset_or_set_key {
            let trimmed = key.trim();
            if trimmed.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Preset or Preset Set key cannot be empty.",
                ));
            }
            self.mutate(false, |catalog| {
                let _ = find_song_entry(catalog, slug)?;
                let song_parts = song_tab_parts_mut(&mut catalog.preset_tab_parts, slug);
                let dirty =
                    song_parts.get(trimmed).and_then(|v| v.as_u64()) != Some(part_idx as u64);
                if dirty {
                    song_parts.insert(trimmed.to_string(), json!(part_idx));
                }
                Ok(((), dirty))
            })
        } else {
            self.mutate(false, |catalog| {
                let entry = find_song_entry_mut(catalog, slug)?;
                let mut tc = parse_tabs_from_entry(entry);
                let dirty = tc.default_part != Some(part_idx);
                if dirty {
                    tc.default_part = Some(part_idx);
                    write_tabs_into_song_entry(entry, &tc);
                }
                Ok(((), dirty))
            })
        }
    }

    fn mutate_tabs(
        &mut self,
        slug: &str,
        f: impl FnOnce(&mut TabsCfg) -> bool,
    ) -> io::Result<TabsCfg> {
        self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut tc = parse_tabs_from_entry(entry);
            let dirty = f(&mut tc);
            if dirty {
                write_tabs_into_song_entry(entry, &tc);
            }
            Ok((tc, dirty))
        })
    }

    #[allow(dead_code)] // Retained for sync-anchor/unroll persistence and calibration tests.
    pub fn upsert_sync_anchor(&mut self, slug: &str, anchor: SyncAnchor) -> io::Result<TabsCfg> {
        self.mutate_tabs(slug, |tc| {
            tc.sync_anchors.push(anchor);
            tc.sync_anchors = normalize_anchors(&tc.sync_anchors);
            true
        })
    }

    #[allow(dead_code)] // Retained for sync-anchor/unroll persistence and calibration tests.
    pub fn remove_sync_anchor(&mut self, slug: &str, bar: i32, pass: i32) -> io::Result<TabsCfg> {
        let target_pass = normalize_anchor_pass(pass);
        self.mutate_tabs(slug, |tc| {
            let before = tc.sync_anchors.len();
            tc.sync_anchors
                .retain(|a| !(a.bar == bar && a.pass == target_pass));
            tc.sync_anchors.len() != before
        })
    }

    pub fn apply_tabs_calibration(
        &mut self,
        slug: &str,
        offset: f64,
        sync_anchors: Vec<SyncAnchor>,
        default_part: Option<usize>,
        preset_parts: Option<PresetPartSync<'_>>,
    ) -> io::Result<TabsCfg> {
        let off = (offset * 100.0).round() / 100.0;
        let normalized = normalize_anchors(&sync_anchors);
        self.mutate(false, |catalog| {
            let target_keys = match (default_part, preset_parts.as_ref()) {
                (Some(_), Some(sync)) => {
                    let entry = find_song_entry(catalog, slug)?;
                    matching_preset_tab_part_keys(catalog, entry, sync)
                }
                _ => Vec::new(),
            };

            let entry = find_song_entry_mut(catalog, slug)?;
            let mut tc = parse_tabs_from_entry(entry);
            let mut dirty = false;
            if (tc.offset - off).abs() >= 1e-4 {
                tc.offset = off;
                dirty = true;
            }
            if tc.sync_anchors != normalized {
                tc.sync_anchors = normalized;
                dirty = true;
            }
            if let Some(dp) = default_part
                && tc.default_part != Some(dp)
            {
                tc.default_part = Some(dp);
                dirty = true;
            }
            if dirty {
                write_tabs_into_song_entry(entry, &tc);
            }

            if let Some(part_idx) = default_part
                && !target_keys.is_empty()
            {
                let song_parts = song_tab_parts_mut(&mut catalog.preset_tab_parts, slug);
                for key in target_keys {
                    if song_parts.get(&key).and_then(|v| v.as_u64()) != Some(part_idx as u64) {
                        song_parts.insert(key, json!(part_idx));
                        dirty = true;
                    }
                }
            }

            Ok((tc, dirty))
        })
    }

    pub fn update_tabs_offset(&mut self, slug: &str, offset: f64) -> io::Result<TabsCfg> {
        let off = (offset * 100.0).round() / 100.0;
        self.mutate_tabs(slug, |tc| {
            if (tc.offset - off).abs() < 1e-4 {
                false
            } else {
                tc.offset = off;
                true
            }
        })
    }

    #[allow(dead_code)] // Retained for sync-anchor/unroll persistence and calibration tests.
    pub fn update_tabs_unroll_repeats(&mut self, slug: &str, unroll: bool) -> io::Result<TabsCfg> {
        self.mutate_tabs(slug, |tc| {
            if tc.unroll_repeats == unroll {
                false
            } else {
                tc.unroll_repeats = unroll;
                true
            }
        })
    }

    pub fn tab_file_path(&self, rel_file: &str) -> PathBuf {
        self.songs_dir.join(rel_file)
    }

    pub fn import_song_tab_file(&mut self, slug: &str, src_path: &Path) -> Result<TabsCfg, String> {
        if slug.is_empty()
            || slug.contains('/')
            || slug.contains('\\')
            || slug == "."
            || slug == ".."
        {
            return Err(format!("Invalid song slug: '{}'", slug));
        }
        let ext = src_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !SUPPORTED_TAB_EXTS.contains(&ext.as_str()) {
            return Err(format!("Unsupported file type: .{}", ext));
        }
        let song_exists = self.with_catalog(|catalog| find_song_entry(catalog, slug).is_ok());
        if !song_exists {
            return Err(format!("Song '{}' not found in songs.json.", slug));
        }
        // Validate file before touching the destination directory
        gp_parser::parse_tab_file(src_path)?;

        let dest_dir = self.songs_dir.join(slug);
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        let dest = dest_dir.join(format!("tab.{}", ext));
        let prev_bytes = if dest.is_file() {
            Some(fs::read(&dest).map_err(|e| e.to_string())?)
        } else {
            None
        };
        fs::copy(src_path, &dest).map_err(|e| e.to_string())?;

        let rel = format!("{}/tab.{}", slug, ext);
        let save_res = self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut tc = parse_tabs_from_entry(entry);
            let dirty = tc.file != rel;
            if dirty {
                tc.file = rel.clone();
                write_tabs_into_song_entry(entry, &tc);
            }
            Ok((tc, dirty))
        });
        let updated = match save_res {
            Ok(tc) => tc,
            Err(e) => {
                // Roll back the destination file so disk matches the unchanged catalog
                let rollback_err = match prev_bytes {
                    Some(bytes) => fs::write(&dest, bytes).err(),
                    None => fs::remove_file(&dest).err(),
                };
                if let Some(rb_err) = rollback_err {
                    eprintln!(
                        "failed to roll back tab file '{}' after catalog save error: {rb_err}",
                        dest.display()
                    );
                    return Err(format!(
                        "{e} (rollback failed for '{}': {rb_err})",
                        dest.display()
                    ));
                }
                return Err(e.to_string());
            }
        };

        // Remove any superseded tab.<other_ext> files only after catalog commit succeeds
        match fs::read_dir(&dest_dir) {
            Ok(rd) => {
                for ent in rd.flatten() {
                    let p = ent.path();
                    if p == dest {
                        continue;
                    }
                    if p.file_stem().and_then(|s| s.to_str()) == Some("tab")
                        && let Some(ex) = p.extension().and_then(|s| s.to_str())
                        && SUPPORTED_TAB_EXTS.contains(&ex.to_ascii_lowercase().as_str())
                        && let Err(re) = fs::remove_file(&p)
                    {
                        eprintln!(
                            "failed to remove superseded tab file '{}': {re}",
                            p.display()
                        );
                    }
                }
            }
            Err(re) => {
                eprintln!(
                    "failed to read '{}' for superseded tab cleanup: {re}",
                    dest_dir.display()
                );
            }
        }
        Ok(updated)
    }

    pub fn remove_song_tab_file(&mut self, slug: &str) -> io::Result<TabsCfg> {
        let (updated, old_rel) = self.mutate(false, |catalog| {
            let entry = find_song_entry_mut(catalog, slug)?;
            let mut tc = parse_tabs_from_entry(entry);
            let old_rel = std::mem::take(&mut tc.file);
            let dirty = !old_rel.is_empty();
            if dirty {
                write_tabs_into_song_entry(entry, &tc);
            }
            Ok(((tc, old_rel), dirty))
        })?;
        if !old_rel.is_empty()
            && let (Ok(root), Ok(target)) = (
                fs::canonicalize(&self.songs_dir),
                fs::canonicalize(self.songs_dir.join(&old_rel)),
            )
            && target.starts_with(&root)
            && target.is_file()
            && let Err(re) = fs::remove_file(&target)
        {
            eprintln!("failed to remove tab file '{}': {re}", target.display());
        }
        Ok(updated)
    }
}

pub(super) fn parse_tabs_from_entry(entry: &SongEntry) -> TabsCfg {
    let Some(raw) = entry.tabs.as_ref() else {
        return TabsCfg::default();
    };
    let mut anchors = Vec::new();
    if let Some(arr) = raw.sync_anchors.as_deref() {
        for item in arr {
            let (Some(bar), Some(t_val)) = (
                item.get("bar").and_then(|v| v.as_i64()),
                item.get("time").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            anchors.push(SyncAnchor {
                bar: bar as i32,
                pass: item.get("pass").and_then(Value::as_i64).unwrap_or(1) as i32,
                time: t_val,
            });
        }
    }
    TabsCfg {
        file: raw.file.clone().unwrap_or_default(),
        default_part: raw.default_part,
        offset: (raw.offset.unwrap_or(0.0) * 100.0).round() / 100.0,
        unroll_repeats: raw.unroll_repeats.unwrap_or(false),
        sync_anchors: normalize_anchors(&anchors),
        songsterr_url: raw
            .songsterr_url
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_string(),
    }
}

pub(super) fn parse_song_tabs_cfg(catalog: &CatalogFile, slug: &str) -> TabsCfg {
    if slug.is_empty() {
        return TabsCfg::default();
    }
    find_song_entry(catalog, slug)
        .ok()
        .map(parse_tabs_from_entry)
        .unwrap_or_default()
}

pub(super) fn write_tabs_into_song_entry(entry: &mut SongEntry, tcfg: &TabsCfg) {
    let extra = entry.tabs.take().map(|t| t.extra).unwrap_or_default();
    let off = (tcfg.offset * 100.0).round() / 100.0;
    let anchors = normalize_anchors(&tcfg.sync_anchors);
    let next = TabsEntry {
        file: (!tcfg.file.is_empty()).then(|| tcfg.file.clone()),
        default_part: tcfg.default_part,
        offset: (off.abs() >= 1e-4).then_some(off),
        unroll_repeats: tcfg.unroll_repeats.then_some(true),
        sync_anchors: (!anchors.is_empty()).then(|| anchors.iter().map(|a| json!(a)).collect()),
        songsterr_url: {
            let trimmed = tcfg.songsterr_url.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        },
        extra,
    };
    entry.tabs = (!next.is_empty()).then_some(next);
}
