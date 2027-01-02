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

fn write_gp_zip_with_title(path: &PathBuf, title: &str) {
    let gpif = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<GPIF>
  <Score>
    <Title>{title}</Title>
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
"#
    );
    let file = std::fs::File::create(path).expect("create gp zip");
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("Content/score.gpif", opts)
        .expect("start gpif");
    zip.write_all(gpif.as_bytes()).expect("write gpif");
    zip.finish().expect("finish zip");
}

fn write_minimal_gp_zip(path: &PathBuf) {
    write_gp_zip_with_title(path, "ZIP Fixture");
}

#[test]
fn parse_cli_opts_handles_mutually_exclusive_targets_and_usage() {
    assert_eq!(
        TAB_INFO_USAGE,
        "Usage: maple tab-info (<slug> | --tab <path>) [--part <index>] [--json] [--songs-dir <dir>] [--songs-file <path>]"
    );

    assert_eq!(
        parse_cli_opts(&["--help".to_string()]).expect("help"),
        CliParseOutcome::Help
    );
    assert_eq!(
        parse_cli_opts(&["-h".to_string()]).expect("short help"),
        CliParseOutcome::Help
    );

    // Standalone --tab target
    let tab_opts = match parse_cli_opts(&[
        "--tab".to_string(),
        "candidate.gp".to_string(),
        "--part".to_string(),
        "1".to_string(),
        "--json".to_string(),
    ])
    .expect("parse --tab")
    {
        CliParseOutcome::Run(o) => o,
        CliParseOutcome::Help => panic!("expected Run"),
    };
    assert_eq!(
        tab_opts.target,
        TabInfoTarget::TabPath(PathBuf::from("candidate.gp"))
    );
    assert_eq!(tab_opts.part, Some(1));
    assert!(tab_opts.json_out);

    // Missing target
    let err = parse_cli_opts(&["--json".to_string()]).expect_err("missing target");
    assert!(
        err.contains("<slug>") && err.contains("--tab"),
        "unexpected err: {err}"
    );

    // Both <slug> and --tab <path> (both orders)
    let err = parse_cli_opts(&[
        "my-song".to_string(),
        "--tab".to_string(),
        "candidate.gp".to_string(),
    ])
    .expect_err("slug then --tab should fail");
    assert!(
        err.contains("mutually exclusive") || err.contains("both"),
        "unexpected err: {err}"
    );

    let err = parse_cli_opts(&[
        "--tab".to_string(),
        "candidate.gp".to_string(),
        "my-song".to_string(),
    ])
    .expect_err("--tab then slug should fail");
    assert!(
        err.contains("mutually exclusive") || err.contains("both"),
        "unexpected err: {err}"
    );

    // Duplicate --tab
    let err = parse_cli_opts(&[
        "--tab".to_string(),
        "a.gp".to_string(),
        "--tab".to_string(),
        "b.gp".to_string(),
    ])
    .expect_err("duplicate --tab should fail");
    assert!(
        err.to_ascii_lowercase().contains("duplicate") || err.contains("multiple"),
        "unexpected err: {err}"
    );

    // --tab without value
    let err = parse_cli_opts(&["--tab".to_string()]).expect_err("--tab without value");
    assert!(err.contains("--tab"), "unexpected err: {err}");

    // --tab followed by another flag
    let err = parse_cli_opts(&["--tab".to_string(), "--json".to_string()])
        .expect_err("--tab followed by flag should fail");
    assert!(
        err.contains("--tab requires a path"),
        "unexpected err: {err}"
    );

    // --tab followed by blank path
    let err = parse_cli_opts(&["--tab".to_string(), "   ".to_string()])
        .expect_err("--tab with blank value should fail");
    assert!(
        err.contains("--tab requires a path"),
        "unexpected err: {err}"
    );
}

#[test]
fn build_tab_info_empty_parts_uses_path_when_standalone() {
    let empty_score = TabScore {
        source_path: "/tmp/empty.gp".to_string(),
        title: String::new(),
        artist: String::new(),
        bar_count: 0,
        parts: Vec::new(),
    };
    let cfg = TabsCfg::default();

    let err_standalone = build_tab_info("", "Empty", 0.0, &cfg, &empty_score, None)
        .expect_err("standalone empty score should fail");
    assert!(!err_standalone.contains("Song ''"), "{err_standalone}");
    assert_eq!(
        err_standalone,
        "Tabs file '/tmp/empty.gp' contains no Parts."
    );

    let err_no_path = build_tab_info(
        "",
        "Empty",
        0.0,
        &cfg,
        &TabScore {
            source_path: String::new(),
            ..empty_score.clone()
        },
        None,
    )
    .expect_err("standalone empty score without path should fail");
    assert_eq!(err_no_path, "Tabs file '<tab>' contains no Parts.");

    let err_song = build_tab_info("my-song", "My Song", 0.0, &cfg, &empty_score, None)
        .expect_err("song empty score should fail");
    assert_eq!(err_song, "Song 'my-song' Tabs contain no Parts.");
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
                time: 1.004,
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
    assert_eq!(report.sync_anchors[0].time, 1.0);
    assert_eq!(report.bars[0].tempo_bpm, 96.0);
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
fn build_tab_info_exposes_repeat_and_volta_metadata_in_report_and_human_output() {
    let mut score = make_score_with_repeat();
    score.parts[0].measures[1].alt_endings = vec![1];
    score.parts[0].measures[2].alt_endings = vec![2];
    let cfg = TabsCfg {
        file: "fixture.gp".to_string(),
        default_part: Some(0),
        offset: 0.0,
        unroll_repeats: true,
        sync_anchors: Vec::new(),
        ..TabsCfg::default()
    };

    let report =
        build_tab_info("fixture", "Fixture Song", 12.0, &cfg, &score, None).expect("report");
    // Volta unrolling: pass 1 plays bars 1, 2 (1st ending); pass 2 plays bars 1, 3 (2nd ending).
    assert_eq!(report.bar_count, 3);
    assert_eq!(report.slot_count, 4);
    assert!(report.has_repeats);

    assert!(report.bars[0].repeat_start);
    assert_eq!(report.bars[0].repeat_end, 0);
    assert!(report.bars[0].alt_endings.is_empty());

    assert!(!report.bars[1].repeat_start);
    assert_eq!(report.bars[1].repeat_end, 2);
    assert_eq!(report.bars[1].alt_endings, vec![1]);

    let bar3 = report.bars.last().expect("last bar");
    assert_eq!(bar3.alt_endings, vec![2]);

    let json_val: serde_json::Value = serde_json::to_value(&report).expect("serialize report");
    assert_eq!(json_val["bar_count"], 3);
    assert_eq!(json_val["slot_count"], 4);
    assert_eq!(json_val["has_repeats"], true);
    assert_eq!(json_val["bars"][0]["repeat_start"], true);
    assert_eq!(json_val["bars"][1]["repeat_end"], 2);
    assert_eq!(json_val["bars"][1]["alt_endings"], serde_json::json!([1]));
    assert!(
        json_val.get("source_path").is_none(),
        "source_path must be skipped in JSON: {json_val}"
    );

    let human = format_tab_info_human(&report);
    assert!(human.contains("Fixture Song (fixture)"), "{human}");
    assert!(human.contains("bars 3"), "{human}");
    assert!(human.contains("slots 4"), "{human}");
    assert!(human.contains("repeats true"), "{human}");
    assert!(human.contains("|:"), "{human}");
    assert!(human.contains(":|x2"), "{human}");
    assert!(human.contains("v1"), "{human}");
    assert!(human.contains("v2"), "{human}");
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
    assert_eq!(parsed["bar_count"], 2);
    assert_eq!(parsed["slot_count"], 4);
    assert_eq!(parsed["has_repeats"], true);
    assert_eq!(parsed["bars"][0]["repeat_start"], true);
    assert_eq!(parsed["bars"][1]["repeat_end"], 2);
    assert_eq!(parsed["bars"][1]["alt_endings"], serde_json::json!([]));
    assert!(parsed.get("source_path").is_none());
    assert!((parsed["bars"][0]["start_time"].as_f64().unwrap() - 0.75).abs() < 1e-6);
    assert_eq!(parsed["bars"][0]["fret_min"], 7);

    // Human output
    let opts_human = CliOpts {
        json_out: false,
        part: Some(0),
        ..opts_json.clone()
    };
    let (code, human_out) = run_tab_info_with_catalog(&opts_human, &catalog).expect("human run");
    assert_eq!(code, 0);
    assert!(human_out.contains("Test Song (test-song)"), "{human_out}");
    assert!(human_out.contains("Bass"), "{human_out}");
    assert!(human_out.contains("Intro"), "{human_out}");
    assert!(human_out.contains("Drive"), "{human_out}");
    assert!(human_out.contains("PM"), "{human_out}");

    // Unknown slug error
    let err_unknown = run_tab_info_with_catalog(
        &CliOpts {
            target: TabInfoTarget::Slug("missing-song".to_string()),
            ..opts_human.clone()
        },
        &catalog,
    )
    .expect_err("unknown slug should fail");
    assert!(err_unknown.contains("unknown song"), "{err_unknown}");

    // Song without Tabs error
    let err_no_tabs = run_tab_info_with_catalog(
        &CliOpts {
            target: TabInfoTarget::Slug("no-tabs".to_string()),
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

#[test]
fn standalone_tab_mode_bypasses_catalog_reports_repeats_and_falls_back_title() {
    let root = make_temp_dir("maple-tab-info-standalone");
    let gp_path = root.join("candidate-riff.gp");
    write_minimal_gp_zip(&gp_path);

    let missing_dir = root.join("nonexistent-songs-dir");
    let missing_file = root.join("nonexistent-songs.json");

    // JSON mode with no SongCatalog present
    let opts_json = match parse_cli_opts(&[
        "--tab".to_string(),
        gp_path.to_string_lossy().to_string(),
        "--part".to_string(),
        "1".to_string(),
        "--json".to_string(),
        "--songs-dir".to_string(),
        missing_dir.to_string_lossy().to_string(),
        "--songs-file".to_string(),
        missing_file.to_string_lossy().to_string(),
    ])
    .expect("parse standalone json opts")
    {
        CliParseOutcome::Run(o) => o,
        CliParseOutcome::Help => panic!("expected Run"),
    };

    let (code, json_out) = run_tab_info(&opts_json).expect("standalone json");
    assert_eq!(code, 0);
    let parsed: serde_json::Value = serde_json::from_str(&json_out).expect("valid json");
    assert_eq!(parsed["slug"], "");
    assert_eq!(parsed["title"], "ZIP Fixture");
    assert_eq!(parsed["offset"], 0.0);
    assert_eq!(parsed["unroll_repeats"], true);
    assert!(parsed["default_part"].is_null());
    assert_eq!(parsed["selected_part"], 1);
    assert_eq!(parsed["sync_anchors"], serde_json::json!([]));
    assert_eq!(parsed["bar_count"], 2);
    assert_eq!(parsed["slot_count"], 4);
    assert_eq!(parsed["has_repeats"], true);
    assert_eq!(parsed["bars"][0]["repeat_start"], true);
    assert_eq!(parsed["bars"][1]["repeat_end"], 2);
    assert_eq!(parsed["bars"][1]["alt_endings"], serde_json::json!([]));
    assert!(parsed.get("source_path").is_none());
    let last_end = parsed["bars"].as_array().unwrap().last().unwrap()["end_time"]
        .as_f64()
        .unwrap();
    assert!((parsed["duration"].as_f64().unwrap() - last_end).abs() < 1e-6);

    // run_tab_info_with_catalog also bypasses catalog for TabPath
    let empty_catalog = SongCatalog::new(missing_file.clone(), missing_dir.clone());
    let (code_cat, _) =
        run_tab_info_with_catalog(&opts_json, &empty_catalog).expect("catalog bypass");
    assert_eq!(code_cat, 0);

    // Human output shows inspected path in header instead of empty ()
    let opts_human = CliOpts {
        json_out: false,
        part: None,
        ..opts_json.clone()
    };
    let (code_h, human_out) = run_tab_info(&opts_human).expect("standalone human");
    assert_eq!(code_h, 0);
    let expected_header = format!("ZIP Fixture ({})", gp_path.display());
    assert!(human_out.contains(&expected_header), "{human_out}");
    assert!(human_out.contains("bars 2"), "{human_out}");
    assert!(human_out.contains("slots 4"), "{human_out}");
    assert!(human_out.contains("repeats true"), "{human_out}");
    assert!(human_out.contains("|:"), "{human_out}");
    assert!(human_out.contains(":|x2"), "{human_out}");
    assert!(human_out.contains("* [0] Bass"), "{human_out}");

    // Blank title falls back to filename stem
    let blank_path = root.join("my-unnamed-tab.gp");
    write_gp_zip_with_title(&blank_path, "   ");
    let opts_blank = CliOpts {
        target: TabInfoTarget::TabPath(blank_path.clone()),
        json_out: true,
        ..opts_human.clone()
    };
    let (_, blank_json) = run_tab_info(&opts_blank).expect("blank title run");
    let blank_parsed: serde_json::Value =
        serde_json::from_str(&blank_json).expect("valid blank json");
    assert_eq!(blank_parsed["title"], "my-unnamed-tab");

    // Path with no stem falls back to path display
    assert_eq!(resolve_standalone_title("  ", Path::new("..")), "..");

    // Out-of-range --part fails cleanly
    let err_part = run_tab_info(&CliOpts {
        part: Some(9),
        ..opts_human.clone()
    })
    .expect_err("out of range part should fail");
    assert!(err_part.contains("out of range"), "{err_part}");

    // Missing file fails cleanly
    let missing_gp = root.join("does-not-exist.gp");
    let err_missing = run_tab_info(&CliOpts {
        target: TabInfoTarget::TabPath(missing_gp),
        ..opts_human
    })
    .expect_err("missing file should fail");
    assert!(err_missing.contains("failed to parse"), "{err_missing}");

    let _ = std::fs::remove_dir_all(&root);
}
