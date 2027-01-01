use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const MAPLE_BIN: &str = env!("CARGO_BIN_EXE_maple");

fn make_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_minimal_gp_zip(path: &Path) {
    let gpif = r#"<?xml version="1.0" encoding="UTF-8"?>
<GPIF>
  <Score>
    <Title>CLI Smoke Tab</Title>
    <Artist>Tester</Artist>
  </Score>
  <MasterTrack>
    <Tracks>0</Tracks>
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
  </Tracks>
  <MasterBars>
    <MasterBar>
      <Time>4/4</Time>
      <Repeat start="true" end="false" count="0"/>
      <Section><Text>Intro</Text></Section>
      <Bars>0</Bars>
    </MasterBar>
    <MasterBar>
      <Time>4/4</Time>
      <Repeat start="false" end="true" count="2"/>
      <Bars>1</Bars>
    </MasterBar>
  </MasterBars>
  <Bars>
    <Bar id="0"><Voices>0</Voices></Bar>
    <Bar id="1"><Voices>1</Voices></Bar>
  </Bars>
  <Voices>
    <Voice id="0"><Beats>0</Beats></Voice>
    <Voice id="1"><Beats>1</Beats></Voice>
  </Voices>
  <Beats>
    <Beat id="0"><Rhythm ref="0"/><Notes>0</Notes></Beat>
    <Beat id="1"><Rhythm ref="0"/><Notes>1</Notes></Beat>
  </Beats>
  <Notes>
    <Note id="0"><Properties><Property name="Fret"><Fret>3</Fret></Property><Property name="String"><String>0</String></Property></Properties></Note>
    <Note id="1"><Properties><Property name="Fret"><Fret>5</Fret></Property><Property name="String"><String>0</String></Property></Properties></Note>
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
fn tab_info_cli_standalone_json_and_errors() {
    let root = make_temp_dir("maple-tab-info-cli");
    let gp_path = root.join("smoke.gp");
    write_minimal_gp_zip(&gp_path);

    let missing_songs_dir = root.join("no-songs-dir");
    let missing_songs_file = root.join("no-songs.json");

    // --help prints updated usage and exits 0
    let help = Command::new(MAPLE_BIN)
        .args(["tab-info", "--help"])
        .output()
        .expect("run tab-info --help");
    assert_eq!(help.status.code(), Some(0));
    let help_stdout = String::from_utf8_lossy(&help.stdout);
    assert!(
        help_stdout.contains("(<slug> | --tab <path>)"),
        "unexpected help: {help_stdout}"
    );

    // --tab <path> --json works with no SongCatalog present
    let ok = Command::new(MAPLE_BIN)
        .args([
            "tab-info",
            "--tab",
            gp_path.to_str().expect("utf8 path"),
            "--json",
            "--songs-dir",
            missing_songs_dir.to_str().expect("utf8 dir"),
            "--songs-file",
            missing_songs_file.to_str().expect("utf8 file"),
        ])
        .output()
        .expect("run tab-info --tab --json");
    assert_eq!(
        ok.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&ok.stdout).expect("valid JSON from CLI");
    assert_eq!(parsed["slug"], "");
    assert_eq!(parsed["title"], "CLI Smoke Tab");
    assert_eq!(parsed["bar_count"], 2);
    assert_eq!(parsed["slot_count"], 4);
    assert_eq!(parsed["has_repeats"], true);
    assert_eq!(parsed["bars"][0]["repeat_start"], true);
    assert_eq!(parsed["bars"][1]["repeat_end"], 2);
    assert_eq!(parsed["bars"][1]["alt_endings"], serde_json::json!([]));
    assert!(parsed.get("source_path").is_none());

    // Mutually exclusive args exit 2
    let both = Command::new(MAPLE_BIN)
        .args([
            "tab-info",
            "some-slug",
            "--tab",
            gp_path.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("run tab-info both");
    assert_eq!(both.status.code(), Some(2));
    assert!(!both.stderr.is_empty());

    // Missing target exits 2
    let none = Command::new(MAPLE_BIN)
        .args(["tab-info"])
        .output()
        .expect("run tab-info no args");
    assert_eq!(none.status.code(), Some(2));
    assert!(!none.stderr.is_empty());

    // Missing file exits 2
    let missing_file = root.join("missing.gp");
    let bad_file = Command::new(MAPLE_BIN)
        .args([
            "tab-info",
            "--tab",
            missing_file.to_str().expect("utf8 path"),
        ])
        .output()
        .expect("run tab-info missing file");
    assert_eq!(bad_file.status.code(), Some(2));
    assert!(!bad_file.stderr.is_empty());

    let _ = std::fs::remove_dir_all(&root);
}
