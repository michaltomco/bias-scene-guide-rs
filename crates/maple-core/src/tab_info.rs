use crate::gp_parser::{self, TabMeasure, TabScore};
use crate::song_catalog::{SongCatalog, TabsCfg};
use crate::tab_timing::{SyncAnchor, TabTimingMap, normalize_anchors};
use crate::util;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const TAB_INFO_USAGE: &str = "Usage: maple tab-info (<slug> | --tab <path>) [--part <index>] [--json] [--songs-dir <dir>] [--songs-file <path>]";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SyncAnchorInfo {
    pub bar: i32,
    pub pass: i32,
    pub time: f64,
}

impl From<&SyncAnchor> for SyncAnchorInfo {
    fn from(a: &SyncAnchor) -> Self {
        Self {
            bar: a.bar,
            pass: a.pass,
            time: a.time,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TabPartInfo {
    pub index: usize,
    pub name: String,
    pub is_percussion: bool,
    pub is_fretted: bool,
    pub string_count: usize,
    pub tuning_midi: Vec<i32>,
    pub tuning_labels: Vec<String>,
    pub measure_count: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TabSectionInfo {
    pub name: String,
    pub slot_idx: usize,
    pub measure_idx: usize,
    pub bar_number: i32,
    pub pass_num: i32,
    pub start_time: f64,
    pub end_time: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TabBarInfo {
    pub slot_idx: usize,
    pub measure_idx: usize,
    pub bar_number: i32,
    pub pass_num: i32,
    pub start_time: f64,
    pub end_time: f64,
    pub time_num: i32,
    pub time_den: i32,
    pub tempo_bpm: f64,
    pub section: String,
    pub active_note_count: usize,
    pub palm_mute: bool,
    pub fret_min: Option<i32>,
    pub fret_max: Option<i32>,
    pub beat_texts: Vec<String>,
    pub repeat_start: bool,
    pub repeat_end: i32,
    pub alt_endings: Vec<i32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TabInfoReport {
    pub slug: String,
    pub title: String,
    #[serde(skip_serializing)]
    pub source_path: String,
    pub duration: f64,
    pub offset: f64,
    pub unroll_repeats: bool,
    pub default_part: Option<usize>,
    pub selected_part: usize,
    pub bar_count: usize,
    pub slot_count: usize,
    pub has_repeats: bool,
    pub sync_anchors: Vec<SyncAnchorInfo>,
    pub parts: Vec<TabPartInfo>,
    pub sections: Vec<TabSectionInfo>,
    pub bars: Vec<TabBarInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliParseOutcome {
    Run(CliOpts),
    Help,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabInfoTarget {
    Slug(String),
    TabPath(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliOpts {
    pub target: TabInfoTarget,
    pub part: Option<usize>,
    pub json_out: bool,
    pub songs_dir: PathBuf,
    pub songs_file: PathBuf,
}

pub fn parse_cli_opts(args: &[String]) -> Result<CliParseOutcome, String> {
    let mut slug: Option<String> = None;
    let mut tab_path: Option<PathBuf> = None;
    let mut part: Option<usize> = None;
    let mut json_out = false;
    let mut songs_dir: Option<PathBuf> = None;
    let mut songs_file: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--tab" => {
                if tab_path.is_some() {
                    return Err("Duplicate --tab flag".to_string());
                }
                i += 1;
                let v = args.get(i).ok_or("--tab requires a path")?;
                if v.trim().is_empty() || v.starts_with('-') {
                    return Err("--tab requires a path".to_string());
                }
                tab_path = Some(PathBuf::from(v));
            }
            "--part" => {
                i += 1;
                let v = args.get(i).ok_or("--part requires an index")?;
                let parsed: usize = v
                    .parse()
                    .map_err(|_| format!("Invalid --part index '{v}'"))?;
                part = Some(parsed);
            }
            "--json" => json_out = true,
            "--songs-dir" => {
                i += 1;
                let v = args.get(i).ok_or("--songs-dir requires a path")?;
                songs_dir = Some(PathBuf::from(v));
            }
            "--songs-file" => {
                i += 1;
                let v = args.get(i).ok_or("--songs-file requires a path")?;
                songs_file = Some(PathBuf::from(v));
            }
            "-h" | "--help" => return Ok(CliParseOutcome::Help),
            other if other.starts_with('-') => {
                return Err(format!("Unknown flag: {other}"));
            }
            pos => {
                if slug.is_none() {
                    slug = Some(pos.to_string());
                } else {
                    return Err(format!("Unexpected positional argument: {pos}"));
                }
            }
        }
        i += 1;
    }

    let target = match (slug, tab_path) {
        (Some(_), Some(_)) => {
            return Err(
                "Cannot specify both <slug> and --tab <path> (targets are mutually exclusive)"
                    .to_string(),
            );
        }
        (Some(s), None) => TabInfoTarget::Slug(s),
        (None, Some(p)) => TabInfoTarget::TabPath(p),
        (None, None) => {
            return Err("Missing target: provide either <slug> or --tab <path>".to_string());
        }
    };
    let songs_dir = songs_dir.unwrap_or_else(util::songs_dir_path);
    let songs_file = songs_file.unwrap_or_else(util::songs_file_path);

    Ok(CliParseOutcome::Run(CliOpts {
        target,
        part,
        json_out,
        songs_dir,
        songs_file,
    }))
}

fn summarize_measure_activity(
    measure: &TabMeasure,
    is_percussion: bool,
) -> (usize, bool, Option<i32>, Option<i32>, Vec<String>) {
    let mut active_note_count = 0usize;
    let mut palm_mute = false;
    let mut fret_min: Option<i32> = None;
    let mut fret_max: Option<i32> = None;
    let mut beat_texts: Vec<String> = Vec::new();

    for beat in &measure.beats {
        if beat.palm_mute {
            palm_mute = true;
        }
        let text = beat.text.trim();
        if !text.is_empty() && !beat_texts.iter().any(|t| t == text) {
            beat_texts.push(text.to_string());
        }
        if beat.rest {
            continue;
        }
        for note in &beat.notes {
            active_note_count += 1;
            if note.palm_mute {
                palm_mute = true;
            }
            if !is_percussion && let Some(fret) = note.fret {
                fret_min = Some(fret_min.map_or(fret, |m| m.min(fret)));
                fret_max = Some(fret_max.map_or(fret, |m| m.max(fret)));
            }
        }
    }

    (active_note_count, palm_mute, fret_min, fret_max, beat_texts)
}

pub fn build_tab_info(
    slug: &str,
    title: &str,
    duration: f64,
    tabs_cfg: &TabsCfg,
    score: &TabScore,
    part_override: Option<usize>,
) -> Result<TabInfoReport, String> {
    if score.parts.is_empty() {
        if slug.is_empty() {
            let label = if score.source_path.is_empty() {
                "<tab>"
            } else {
                &score.source_path
            };
            return Err(format!("Tabs file '{label}' contains no Parts."));
        }
        return Err(format!("Song '{slug}' Tabs contain no Parts."));
    }

    let selected_part = match part_override {
        Some(idx) if idx < score.parts.len() => idx,
        Some(idx) => {
            return Err(format!(
                "Part index {idx} is out of range (0..{}).",
                score.parts.len()
            ));
        }
        None => tabs_cfg
            .default_part
            .filter(|&idx| idx < score.parts.len())
            .unwrap_or(0),
    };

    let timing = TabTimingMap::raw(score).synced(&tabs_cfg.sync_anchors, tabs_cfg.offset);

    let parts: Vec<TabPartInfo> = score
        .parts
        .iter()
        .map(|p| TabPartInfo {
            index: p.index,
            name: p.name.clone(),
            is_percussion: p.is_percussion,
            is_fretted: p.is_fretted,
            string_count: p.string_count,
            tuning_midi: p.tuning_midi.clone(),
            tuning_labels: p.tuning_labels.clone(),
            measure_count: p.measures.len(),
        })
        .collect();

    let target_part = &score.parts[selected_part];
    let mut sections = Vec::new();
    let mut bars = Vec::with_capacity(timing.slots().len());

    for slot in timing.slots() {
        let Some(measure) = target_part.measures.get(slot.measure_idx) else {
            continue;
        };
        let section = measure.section.trim().to_string();
        if !section.is_empty() {
            sections.push(TabSectionInfo {
                name: section.clone(),
                slot_idx: slot.slot_idx,
                measure_idx: slot.measure_idx,
                bar_number: slot.bar_number,
                pass_num: slot.pass_num,
                start_time: slot.start_time,
                end_time: slot.end_time,
            });
        }
        let (active_note_count, palm_mute, fret_min, fret_max, beat_texts) =
            summarize_measure_activity(measure, target_part.is_percussion);

        bars.push(TabBarInfo {
            slot_idx: slot.slot_idx,
            measure_idx: slot.measure_idx,
            bar_number: slot.bar_number,
            pass_num: slot.pass_num,
            start_time: slot.start_time,
            end_time: slot.end_time,
            time_num: measure.time_num,
            time_den: measure.time_den,
            tempo_bpm: timing.tempo_at(slot.start_time),
            section,
            active_note_count,
            palm_mute,
            fret_min,
            fret_max,
            beat_texts,
            repeat_start: measure.repeat_start,
            repeat_end: measure.repeat_end,
            alt_endings: measure.alt_endings.clone(),
        });
    }

    let bar_count = score.bar_count;
    let slot_count = bars.len();
    let has_repeats = target_part
        .measures
        .iter()
        .any(|m| m.repeat_start || m.repeat_end >= 2 || !m.alt_endings.is_empty())
        || slot_count > bar_count;

    Ok(TabInfoReport {
        slug: slug.to_string(),
        title: title.to_string(),
        source_path: score.source_path.clone(),
        duration,
        offset: tabs_cfg.offset,
        unroll_repeats: tabs_cfg.unroll_repeats,
        default_part: tabs_cfg.default_part,
        selected_part,
        bar_count,
        slot_count,
        has_repeats,
        sync_anchors: normalize_anchors(&tabs_cfg.sync_anchors)
            .iter()
            .map(Into::into)
            .collect(),
        parts,
        sections,
        bars,
    })
}

fn format_bar_label(bar_number: i32, pass_num: i32) -> String {
    if pass_num > 1 {
        format!("{bar_number} (p{pass_num})")
    } else {
        format!("{bar_number}")
    }
}

pub fn format_tab_info_human(report: &TabInfoReport) -> String {
    let mut out = String::new();
    let header_id = if report.slug.is_empty() {
        report.source_path.as_str()
    } else {
        report.slug.as_str()
    };
    out.push_str(&format!(
        "{} ({}) | duration {} | offset {} | unroll_repeats {} | sync_anchors {} | bars {} | slots {} | repeats {}\n",
        report.title,
        header_id,
        util::fmt_time_cs(report.duration),
        util::fmt_offset(report.offset),
        report.unroll_repeats,
        report.sync_anchors.len(),
        report.bar_count,
        report.slot_count,
        report.has_repeats,
    ));

    out.push_str("\nParts:\n");
    for p in &report.parts {
        let marker = if p.index == report.selected_part {
            "*"
        } else {
            " "
        };
        let default_tag = if report.default_part == Some(p.index) {
            " [default]"
        } else {
            ""
        };
        let meta = if p.is_percussion {
            "percussion".to_string()
        } else if p.is_fretted && !p.tuning_labels.is_empty() {
            format!(
                "{}-string {}",
                p.string_count,
                gp_parser::format_tuning_short(&p.tuning_labels)
            )
        } else {
            "melodic".to_string()
        };
        out.push_str(&format!(
            "  {marker} [{}] {} ({meta}, {} measures){default_tag}\n",
            p.index, p.name, p.measure_count
        ));
    }

    if !report.sections.is_empty() {
        out.push_str("\nSections:\n");
        for sec in &report.sections {
            out.push_str(&format!(
                "  {}  bar {:<8} {}\n",
                util::fmt_time_cs(sec.start_time.max(0.0)),
                format_bar_label(sec.bar_number, sec.pass_num),
                sec.name
            ));
        }
    }

    out.push_str(&format!("\nBars (Part {}):\n", report.selected_part));
    for bar in &report.bars {
        let frets = match (bar.fret_min, bar.fret_max) {
            (Some(lo), Some(hi)) if lo == hi => format!("f{lo}"),
            (Some(lo), Some(hi)) => format!("f{lo}-{hi}"),
            _ => "-".to_string(),
        };
        let pm = if bar.palm_mute { " PM" } else { "" };
        let mut extras = Vec::new();
        if bar.repeat_start {
            extras.push("|:".to_string());
        }
        if bar.repeat_end >= 2 {
            extras.push(format!(":|x{}", bar.repeat_end));
        }
        if !bar.alt_endings.is_empty() {
            let endings = bar
                .alt_endings
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            extras.push(format!("v{endings}"));
        }
        if !bar.section.is_empty() {
            extras.push(format!("[{}]", bar.section));
        }
        if !bar.beat_texts.is_empty() {
            extras.push(bar.beat_texts.join(", "));
        }
        let extra_str = if extras.is_empty() {
            String::new()
        } else {
            format!("  {}", extras.join(" "))
        };
        out.push_str(&format!(
            "  bar {:<8} {:>8} - {:>8}  {}/{}  {:>5.1} bpm  {:>2} notes  {:<6}{}{}\n",
            format_bar_label(bar.bar_number, bar.pass_num),
            util::fmt_time_cs(bar.start_time.max(0.0)),
            util::fmt_time_cs(bar.end_time.max(0.0)),
            bar.time_num,
            bar.time_den,
            bar.tempo_bpm,
            bar.active_note_count,
            frets,
            pm,
            extra_str,
        ));
    }

    out
}

fn format_tab_info_output(report: &TabInfoReport, json_out: bool) -> Result<String, String> {
    if json_out {
        serde_json::to_string_pretty(report).map_err(|e| format!("failed to serialize JSON: {e}"))
    } else {
        Ok(format_tab_info_human(report))
    }
}

fn resolve_standalone_title(score_title: &str, path: &Path) -> String {
    let trimmed = score_title.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

fn run_standalone_tab_info(opts: &CliOpts, path: &Path) -> Result<(i32, String), String> {
    let score = gp_parser::parse_tab_file(path)
        .map_err(|e| format!("failed to parse '{}': {e}", path.display()))?;
    let title = resolve_standalone_title(&score.title, path);
    let tabs_cfg = TabsCfg {
        file: path.display().to_string(),
        default_part: None,
        offset: 0.0,
        unroll_repeats: true,
        sync_anchors: Vec::new(),
        ..TabsCfg::default()
    };
    let mut report = build_tab_info("", &title, 0.0, &tabs_cfg, &score, opts.part)?;
    report.duration = report.bars.last().map_or(0.0, |b| b.end_time);
    if report.source_path.is_empty() {
        report.source_path = path.display().to_string();
    }
    let output = format_tab_info_output(&report, opts.json_out)?;
    Ok((0, output))
}

pub fn run_tab_info(opts: &CliOpts) -> Result<(i32, String), String> {
    match &opts.target {
        TabInfoTarget::TabPath(path) => run_standalone_tab_info(opts, path),
        TabInfoTarget::Slug(_) => {
            let catalog = SongCatalog::new(opts.songs_file.clone(), opts.songs_dir.clone());
            run_tab_info_with_catalog(opts, &catalog)
        }
    }
}

pub fn run_tab_info_with_catalog(
    opts: &CliOpts,
    catalog: &SongCatalog,
) -> Result<(i32, String), String> {
    let slug = match &opts.target {
        TabInfoTarget::TabPath(path) => return run_standalone_tab_info(opts, path),
        TabInfoTarget::Slug(s) => s,
    };

    let Some((title, duration, tabs_cfg)) = catalog.song_tab_metadata(slug) else {
        if catalog.song_exists_in_catalog_or_disk(slug) {
            return Err(format!("song '{slug}' has no attached Tabs file"));
        }
        return Err(format!("unknown song '{slug}'"));
    };

    if tabs_cfg.file.trim().is_empty() {
        return Err(format!("song '{slug}' has no attached Tabs file"));
    }

    let tab_path = catalog.tab_file_path(&tabs_cfg.file);
    let score = gp_parser::parse_tab_file(&tab_path)
        .map_err(|e| format!("failed to parse '{}': {e}", tab_path.display()))?;

    let report = build_tab_info(slug, &title, duration, &tabs_cfg, &score, opts.part)?;
    let output = format_tab_info_output(&report, opts.json_out)?;
    Ok((0, output))
}

/// CLI entrypoint for `maple tab-info`. Returns exit code (`0` ok, `2` error).
pub fn cmd_tab_info(args: &[String]) -> i32 {
    let opts = match parse_cli_opts(args) {
        Ok(CliParseOutcome::Help) => {
            println!("{TAB_INFO_USAGE}");
            return 0;
        }
        Ok(CliParseOutcome::Run(o)) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };

    match run_tab_info(&opts) {
        Ok((code, output)) => {
            if opts.json_out {
                println!("{output}");
            } else {
                print!("{output}");
            }
            code
        }
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}

#[cfg(test)]
#[path = "tab_info_tests.rs"]
mod tests;
