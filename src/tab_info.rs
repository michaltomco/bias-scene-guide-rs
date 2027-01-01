use crate::gp_parser::{self, SyncAnchor, TabMeasure, TabScore};
use crate::song_catalog::{SongCatalog, TabsCfg};
use crate::util;
use serde::Serialize;
use std::path::PathBuf;

pub const TAB_INFO_USAGE: &str = "Usage: maple tab-info <slug> [--part <index>] [--json] [--songs-dir <dir>] [--songs-file <path>]";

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
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TabInfoReport {
    pub slug: String,
    pub title: String,
    pub duration: f64,
    pub offset: f64,
    pub unroll_repeats: bool,
    pub default_part: Option<usize>,
    pub selected_part: usize,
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
pub struct CliOpts {
    pub slug: String,
    pub part: Option<usize>,
    pub json_out: bool,
    pub songs_dir: PathBuf,
    pub songs_file: PathBuf,
}

pub fn parse_cli_opts(args: &[String]) -> Result<CliParseOutcome, String> {
    let mut slug: Option<String> = None;
    let mut part: Option<usize> = None;
    let mut json_out = false;
    let mut songs_dir: Option<PathBuf> = None;
    let mut songs_file: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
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

    let slug = slug.ok_or("Missing <slug> argument")?;
    let songs_dir = songs_dir.unwrap_or_else(util::songs_dir_path);
    let songs_file = songs_file.unwrap_or_else(util::songs_file_path);

    Ok(CliParseOutcome::Run(CliOpts {
        slug,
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

    let base_slots = gp_parser::build_playback_slots(score);
    let timed_slots =
        gp_parser::compute_slot_timings(&base_slots, &tabs_cfg.sync_anchors, tabs_cfg.offset);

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
    let mut bars = Vec::with_capacity(timed_slots.len());

    for slot in &timed_slots {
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
            tempo_bpm: measure.tempo_bpm,
            section,
            active_note_count,
            palm_mute,
            fret_min,
            fret_max,
            beat_texts,
        });
    }

    Ok(TabInfoReport {
        slug: slug.to_string(),
        title: title.to_string(),
        duration,
        offset: tabs_cfg.offset,
        unroll_repeats: tabs_cfg.unroll_repeats,
        default_part: tabs_cfg.default_part,
        selected_part,
        sync_anchors: tabs_cfg.sync_anchors.iter().map(Into::into).collect(),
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
    out.push_str(&format!(
        "{} ({}) | duration {} | offset {} | unroll_repeats {} | sync_anchors {}\n",
        report.title,
        report.slug,
        util::fmt_time_cs(report.duration),
        util::fmt_offset(report.offset),
        report.unroll_repeats,
        report.sync_anchors.len(),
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

pub fn run_tab_info_with_catalog(
    opts: &CliOpts,
    catalog: &SongCatalog,
) -> Result<(i32, String), String> {
    let Some((title, duration, tabs_cfg)) = catalog.song_tab_metadata(&opts.slug) else {
        if catalog.song_exists_in_catalog_or_disk(&opts.slug) {
            return Err(format!("song '{}' has no attached Tabs file", opts.slug));
        }
        return Err(format!("unknown song '{}'", opts.slug));
    };

    if tabs_cfg.file.trim().is_empty() {
        return Err(format!("song '{}' has no attached Tabs file", opts.slug));
    }

    let tab_path = catalog.tab_file_path(&tabs_cfg.file);
    let score = gp_parser::parse_tab_file(&tab_path)
        .map_err(|e| format!("failed to parse '{}': {e}", tab_path.display()))?;

    let report = build_tab_info(&opts.slug, &title, duration, &tabs_cfg, &score, opts.part)?;
    let output = if opts.json_out {
        serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to serialize JSON: {e}"))?
    } else {
        format_tab_info_human(&report)
    };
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

    let catalog = SongCatalog::new(opts.songs_file.clone(), opts.songs_dir.clone());
    match run_tab_info_with_catalog(&opts, &catalog) {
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
mod tests {
    use super::*;
    use crate::gp_parser::{RetuneNoteStatus, TabBeat, TabNote, TabPart};
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn make_note(string: usize, fret: Option<i32>, midi: Option<i32>, palm_mute: bool) -> TabNote {
        TabNote {
            string,
            fret,
            midi,
            label: String::new(),
            tied: false,
            dead: false,
            ghost: false,
            hopo: String::new(),
            slide: false,
            vibrato: false,
            bend: false,
            palm_mute,
            retune_status: RetuneNoteStatus::Normal,
        }
    }

    fn make_score_with_repeat() -> TabScore {
        let bass_measures = vec![
            TabMeasure {
                index: 0,
                bar_number: 1,
                time_num: 4,
                time_den: 4,
                tempo_bpm: 120.0,
                tempo_changes: Vec::new(),
                repeat_start: true,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: "Intro".to_string(),
                beats: vec![
                    TabBeat {
                        start_frac: 0.0,
                        dur_quarters: 2.0,
                        rest: false,
                        notes: vec![make_note(3, Some(0), Some(28), true)],
                        palm_mute: false,
                        text: "Pick hard".to_string(),
                    },
                    TabBeat {
                        start_frac: 0.5,
                        dur_quarters: 2.0,
                        rest: false,
                        notes: vec![make_note(3, Some(5), Some(33), false)],
                        palm_mute: false,
                        text: "Pick hard".to_string(),
                    },
                ],
            },
            TabMeasure {
                index: 1,
                bar_number: 2,
                time_num: 4,
                time_den: 4,
                tempo_bpm: 120.0,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 2,
                alt_endings: Vec::new(),
                section: String::new(),
                beats: vec![TabBeat {
                    start_frac: 0.0,
                    dur_quarters: 4.0,
                    rest: true,
                    notes: Vec::new(),
                    palm_mute: false,
                    text: "Ring".to_string(),
                }],
            },
            TabMeasure {
                index: 2,
                bar_number: 3,
                time_num: 3,
                time_den: 4,
                tempo_bpm: 90.0,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: "Verse".to_string(),
                beats: vec![TabBeat {
                    start_frac: 0.0,
                    dur_quarters: 3.0,
                    rest: false,
                    notes: vec![make_note(2, Some(7), Some(40), false)],
                    palm_mute: true,
                    text: String::new(),
                }],
            },
        ];

        let guitar_measures = bass_measures
            .iter()
            .map(|m| {
                let mut gm = m.clone();
                gm.beats = vec![TabBeat {
                    start_frac: 0.0,
                    dur_quarters: 2.0,
                    rest: false,
                    notes: vec![make_note(0, Some(12), Some(76), false)],
                    palm_mute: false,
                    text: String::new(),
                }];
                gm
            })
            .collect();

        TabScore {
            title: "Fixture Song".to_string(),
            artist: "Test Artist".to_string(),
            parts: vec![
                TabPart {
                    index: 0,
                    name: "Bass".to_string(),
                    is_percussion: false,
                    is_fretted: true,
                    string_count: 4,
                    tuning_midi: vec![43, 38, 33, 28],
                    tuning_labels: vec!["G", "D", "A", "E"]
                        .into_iter()
                        .map(String::from)
                        .collect(),
                    measures: bass_measures,
                },
                TabPart {
                    index: 1,
                    name: "Lead Guitar".to_string(),
                    is_percussion: false,
                    is_fretted: true,
                    string_count: 6,
                    tuning_midi: vec![64, 59, 55, 50, 45, 40],
                    tuning_labels: vec!["E", "B", "G", "D", "A", "E"]
                        .into_iter()
                        .map(String::from)
                        .collect(),
                    measures: guitar_measures,
                },
            ],
            bar_count: 3,
            source_path: "fixture.gp".to_string(),
        }
    }

    fn write_minimal_gp_zip(path: &PathBuf) {
        let gpif = r#"<?xml version="1.0" encoding="UTF-8"?>
<GPIF>
  <Score>
    <Title>ZIP Fixture</Title>
    <Artist>Tester</Artist>
  </Score>
  <MasterTrack>
    <Tracks>0 1</Tracks>
    <Automations>
      <Automation>
        <Type>Tempo</Type>
        <Linear>false</Linear>
        <Bar>0</Bar>
        <Position>0</Position>
        <Value>120 2</Value>
      </Automation>
    </Automations>
  </MasterTrack>
  <Tracks>
    <Track id="0">
      <Name>Bass</Name>
      <Staves>
        <Staff>
          <Properties>
            <Property name="Tuning">
              <Pitches>28 33 38 43</Pitches>
            </Property>
          </Properties>
        </Staff>
      </Staves>
    </Track>
    <Track id="1">
      <Name>Guitar</Name>
      <Staves>
        <Staff>
          <Properties>
            <Property name="Tuning">
              <Pitches>40 45 50 55 59 64</Pitches>
            </Property>
          </Properties>
        </Staff>
      </Staves>
    </Track>
  </Tracks>
  <MasterBars>
    <MasterBar>
      <Time>4/4</Time>
      <Repeat start="true" end="false" count="0"/>
      <Section><Text>Intro</Text></Section>
      <Bars>0 10</Bars>
    </MasterBar>
    <MasterBar>
      <Time>4/4</Time>
      <Repeat start="false" end="true" count="2"/>
      <Bars>1 11</Bars>
    </MasterBar>
  </MasterBars>
  <Bars>
    <Bar id="0"><Voices>0</Voices></Bar>
    <Bar id="1"><Voices>1</Voices></Bar>
    <Bar id="10"><Voices>10</Voices></Bar>
    <Bar id="11"><Voices>11</Voices></Bar>
  </Bars>
  <Voices>
    <Voice id="0"><Beats>0</Beats></Voice>
    <Voice id="1"><Beats>1</Beats></Voice>
    <Voice id="10"><Beats>10</Beats></Voice>
    <Voice id="11"><Beats>11</Beats></Voice>
  </Voices>
  <Beats>
    <Beat id="0"><Rhythm ref="0"/><Notes>0</Notes><FreeText>Drive</FreeText></Beat>
    <Beat id="1"><Rhythm ref="0"/><Notes>1</Notes></Beat>
    <Beat id="10"><Rhythm ref="0"/><Notes>10</Notes></Beat>
    <Beat id="11"><Rhythm ref="0"/><Notes>11</Notes></Beat>
  </Beats>
  <Notes>
    <Note id="0"><Properties><Property name="Fret"><Fret>3</Fret></Property><Property name="String"><String>0</String></Property></Properties></Note>
    <Note id="1"><Properties><Property name="Fret"><Fret>5</Fret></Property><Property name="String"><String>0</String></Property><Property name="PalmMuted"><Enable/></Property></Properties></Note>
    <Note id="10"><Properties><Property name="Fret"><Fret>7</Fret></Property><Property name="String"><String>0</String></Property></Properties></Note>
    <Note id="11"><Properties><Property name="Fret"><Fret>9</Fret></Property><Property name="String"><String>0</String></Property></Properties></Note>
  </Notes>
  <Rhythms>
    <Rhythm id="0"><NoteValue>Whole</NoteValue></Rhythm>
  </Rhythms>
</GPIF>
"#;
        let file = std::fs::File::create(path).expect("create gp zip");
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("Content/score.gpif", opts)
            .expect("start gpif");
        zip.write_all(gpif.as_bytes()).expect("write gpif");
        zip.finish().expect("finish zip");
    }

    #[test]
    fn build_tab_info_applies_offset_sync_anchors_and_repeat_unrolling() {
        let score = make_score_with_repeat();
        let cfg = TabsCfg {
            file: "fixture.gp".to_string(),
            default_part: Some(0),
            offset: 0.5,
            unroll_repeats: true,
            sync_anchors: vec![
                SyncAnchor {
                    bar: 1,
                    pass: 1,
                    time: 1.0,
                },
                SyncAnchor {
                    bar: 1,
                    pass: 2,
                    time: 6.0,
                },
            ],
            ..TabsCfg::default()
        };

        let report =
            build_tab_info("fixture", "Fixture Song", 42.5, &cfg, &score, None).expect("report");

        // Bars 1 & 2 repeat twice, then bar 3 = 5 playback slots
        assert_eq!(report.bars.len(), 5);
        assert_eq!(report.bars[0].bar_number, 1);
        assert_eq!(report.bars[0].pass_num, 1);
        assert!((report.bars[0].start_time - 1.5).abs() < 1e-6);
        assert!((report.bars[0].end_time - 4.0).abs() < 1e-6);
        assert_eq!(report.bars[0].active_note_count, 2);
        assert!(report.bars[0].palm_mute);
        assert_eq!(report.bars[0].fret_min, Some(0));
        assert_eq!(report.bars[0].fret_max, Some(5));
        assert_eq!(report.bars[0].beat_texts, vec!["Pick hard".to_string()]);

        // Rest bar has 0 active notes and still preserves beat text cue
        assert_eq!(report.bars[1].bar_number, 2);
        assert_eq!(report.bars[1].active_note_count, 0);
        assert_eq!(report.bars[1].fret_min, None);
        assert_eq!(report.bars[1].fret_max, None);
        assert_eq!(report.bars[1].beat_texts, vec!["Ring".to_string()]);

        // Second pass of bar 1 starts at anchor(6.0) + offset(0.5) = 6.5
        assert_eq!(report.bars[2].bar_number, 1);
        assert_eq!(report.bars[2].pass_num, 2);
        assert!((report.bars[2].start_time - 6.5).abs() < 1e-6);

        // Bar 3 is 3/4 at 90 bpm = 2.0s after bar 2 pass 2 (which is 2.0s nominal)
        assert_eq!(report.bars[4].bar_number, 3);
        assert_eq!(report.bars[4].time_num, 3);
        assert_eq!(report.bars[4].time_den, 4);
        assert!((report.bars[4].tempo_bpm - 90.0).abs() < 1e-6);
        assert!((report.bars[4].start_time - 10.5).abs() < 1e-6);
        assert!((report.bars[4].end_time - 12.5).abs() < 1e-6);
        assert!(report.bars[4].palm_mute);

        // Section markers emitted for both passes of Intro and Verse
        assert_eq!(report.sections.len(), 3);
        assert_eq!(report.sections[0].name, "Intro");
        assert_eq!(report.sections[0].pass_num, 1);
        assert_eq!(report.sections[1].name, "Intro");
        assert_eq!(report.sections[1].pass_num, 2);
        assert_eq!(report.sections[2].name, "Verse");

        // Selecting --part 1 switches per-bar note activity while keeping all parts metadata
        let p1 = build_tab_info("fixture", "Fixture Song", 42.5, &cfg, &score, Some(1))
            .expect("part 1 report");
        assert_eq!(p1.selected_part, 1);
        assert_eq!(p1.parts.len(), 2);
        assert_eq!(p1.bars[0].fret_min, Some(12));
        assert_eq!(p1.bars[0].fret_max, Some(12));

        // Out-of-range --part fails cleanly
        let err = build_tab_info("fixture", "Fixture Song", 42.5, &cfg, &score, Some(5))
            .expect_err("out of range part should fail");
        assert!(err.contains("out of range"), "unexpected err: {err}");
    }

    #[test]
    fn cli_end_to_end_json_human_and_error_paths() {
        let root = make_temp_dir("maple-tab-info");
        let songs_dir = root.join("songs");
        let song_dir = songs_dir.join("test-song");
        std::fs::create_dir_all(&song_dir).expect("mkdir song");
        std::fs::create_dir_all(songs_dir.join("no-tabs")).expect("mkdir no-tabs");
        let gp_path = song_dir.join("tab.gp");
        write_minimal_gp_zip(&gp_path);

        let songs_file = root.join("songs.json");
        let songs_json = serde_json::json!({
            "songs": [
                {
                    "slug": "test-song",
                    "title": "Test Song",
                    "duration": 18.5,
                    "tabs": {
                        "file": "test-song/tab.gp",
                        "default_part": 0,
                        "offset": 0.25,
                        "unroll_repeats": true,
                        "sync_anchors": [
                            {"bar": 1, "pass": 1, "time": 0.5}
                        ]
                    }
                },
                {
                    "slug": "no-tabs",
                    "title": "No Tabs Song",
                    "duration": 10.0
                }
            ]
        });
        std::fs::write(
            &songs_file,
            serde_json::to_string_pretty(&songs_json).unwrap(),
        )
        .expect("write songs.json");

        let catalog = SongCatalog::new(songs_file.clone(), songs_dir.clone());

        // Help flag
        assert_eq!(
            parse_cli_opts(&["--help".to_string()]).expect("help"),
            CliParseOutcome::Help
        );

        // JSON output
        let opts_json = match parse_cli_opts(&[
            "test-song".to_string(),
            "--part".to_string(),
            "1".to_string(),
            "--json".to_string(),
            "--songs-dir".to_string(),
            songs_dir.to_string_lossy().to_string(),
            "--songs-file".to_string(),
            songs_file.to_string_lossy().to_string(),
        ])
        .expect("parse json opts")
        {
            CliParseOutcome::Run(o) => o,
            CliParseOutcome::Help => panic!("expected Run"),
        };
        let (code, json_out) = run_tab_info_with_catalog(&opts_json, &catalog).expect("json run");
        assert_eq!(code, 0);
        let parsed: serde_json::Value = serde_json::from_str(&json_out).expect("valid json");
        assert_eq!(parsed["slug"], "test-song");
        assert_eq!(parsed["title"], "Test Song");
        assert_eq!(parsed["duration"], 18.5);
        assert_eq!(parsed["offset"], 0.25);
        assert_eq!(parsed["unroll_repeats"], true);
        assert_eq!(parsed["default_part"], 0);
        assert_eq!(parsed["selected_part"], 1);
        assert_eq!(parsed["sync_anchors"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["parts"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["sections"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["bars"].as_array().unwrap().len(), 4);
        assert!((parsed["bars"][0]["start_time"].as_f64().unwrap() - 0.75).abs() < 1e-6);
        assert_eq!(parsed["bars"][0]["fret_min"], 7);

        // Human output
        let opts_human = CliOpts {
            json_out: false,
            part: Some(0),
            ..opts_json.clone()
        };
        let (code, human_out) =
            run_tab_info_with_catalog(&opts_human, &catalog).expect("human run");
        assert_eq!(code, 0);
        assert!(human_out.contains("Test Song (test-song)"), "{human_out}");
        assert!(human_out.contains("Bass"), "{human_out}");
        assert!(human_out.contains("Intro"), "{human_out}");
        assert!(human_out.contains("Drive"), "{human_out}");
        assert!(human_out.contains("PM"), "{human_out}");

        // Unknown slug error
        let err_unknown = run_tab_info_with_catalog(
            &CliOpts {
                slug: "missing-song".to_string(),
                ..opts_human.clone()
            },
            &catalog,
        )
        .expect_err("unknown slug should fail");
        assert!(err_unknown.contains("unknown song"), "{err_unknown}");

        // Song without Tabs error
        let err_no_tabs = run_tab_info_with_catalog(
            &CliOpts {
                slug: "no-tabs".to_string(),
                ..opts_human.clone()
            },
            &catalog,
        )
        .expect_err("no tabs should fail");
        assert!(err_no_tabs.contains("no attached Tabs"), "{err_no_tabs}");

        // Out-of-range --part error
        let err_part = run_tab_info_with_catalog(
            &CliOpts {
                part: Some(9),
                ..opts_human
            },
            &catalog,
        )
        .expect_err("bad part should fail");
        assert!(err_part.contains("out of range"), "{err_part}");

        let _ = std::fs::remove_dir_all(&root);
    }
}
