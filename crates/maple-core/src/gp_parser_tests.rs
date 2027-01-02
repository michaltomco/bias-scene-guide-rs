use super::*;

fn fretted_part(midi: Vec<i32>, labels: Vec<&str>) -> TabPart {
    TabPart {
        index: 0,
        name: "Guitar".to_string(),
        is_percussion: false,
        is_fretted: true,
        string_count: midi.len(),
        tuning_midi: midi,
        tuning_labels: labels.into_iter().map(String::from).collect(),
        measures: Vec::new(),
    }
}

#[test]
fn transpose_tuning_labels_zero_returns_original() {
    let part = fretted_part(
        vec![64, 59, 55, 50, 45, 40],
        vec!["E", "B", "G", "D", "A", "E"],
    );
    assert_eq!(
        transpose_tuning_labels(&part, 0),
        vec!["E", "B", "G", "D", "A", "E"]
    );

    let custom = fretted_part(vec![63, 58, 54], vec!["Eb", "Bb", "Gb"]);
    assert_eq!(transpose_tuning_labels(&custom, 0), vec!["Eb", "Bb", "Gb"]);
}

#[test]
fn transpose_tuning_labels_down_uses_flats() {
    let guitar = fretted_part(
        vec![64, 59, 55, 50, 45, 40],
        vec!["E", "B", "G", "D", "A", "E"],
    );
    assert_eq!(
        transpose_tuning_labels(&guitar, -1),
        vec!["Eb", "Bb", "Gb", "Db", "Ab", "Eb"]
    );

    let bass = fretted_part(vec![43, 38, 33, 28], vec!["G", "D", "A", "E"]);
    assert_eq!(transpose_tuning_labels(&bass, -2), vec!["F", "C", "G", "D"]);

    // Full chromatic descending spell table from C (midi 60)
    let c_part = fretted_part(vec![60], vec!["C"]);
    let expected_down = [
        (-1, "B"),
        (-2, "Bb"),
        (-3, "A"),
        (-4, "Ab"),
        (-5, "G"),
        (-6, "Gb"),
        (-7, "F"),
        (-8, "E"),
        (-9, "Eb"),
        (-10, "D"),
        (-11, "Db"),
        (-12, "C"),
    ];
    for (semi, name) in expected_down {
        assert_eq!(
            transpose_tuning_labels(&c_part, semi),
            vec![name],
            "transpose {semi}"
        );
    }
}

#[test]
fn transpose_tuning_labels_up_uses_sharps() {
    let guitar = fretted_part(
        vec![64, 59, 55, 50, 45, 40],
        vec!["E", "B", "G", "D", "A", "E"],
    );
    assert_eq!(
        transpose_tuning_labels(&guitar, 1),
        vec!["F", "C", "G#", "D#", "A#", "F"]
    );

    let bass = fretted_part(vec![43, 38, 33, 28], vec!["G", "D", "A", "E"]);
    assert_eq!(transpose_tuning_labels(&bass, 2), vec!["A", "E", "B", "F#"]);

    // Full chromatic ascending spell table from C (midi 60)
    let c_part = fretted_part(vec![60], vec!["C"]);
    let expected_up = [
        (1, "C#"),
        (2, "D"),
        (3, "D#"),
        (4, "E"),
        (5, "F"),
        (6, "F#"),
        (7, "G"),
        (8, "G#"),
        (9, "A"),
        (10, "A#"),
        (11, "B"),
        (12, "C"),
    ];
    for (semi, name) in expected_up {
        assert_eq!(
            transpose_tuning_labels(&c_part, semi),
            vec![name],
            "transpose +{semi}"
        );
    }
}

#[test]
fn transpose_tuning_labels_wraps_octaves() {
    let guitar = fretted_part(
        vec![64, 59, 55, 50, 45, 40],
        vec!["E", "B", "G", "D", "A", "E"],
    );
    assert_eq!(
        transpose_tuning_labels(&guitar, -12),
        vec!["E", "B", "G", "D", "A", "E"]
    );
    assert_eq!(
        transpose_tuning_labels(&guitar, 12),
        vec!["E", "B", "G", "D", "A", "E"]
    );
}

#[test]
fn transpose_tuning_labels_noop_for_percussion_and_non_fretted() {
    let drums = TabPart {
        index: 1,
        name: "Drums".to_string(),
        is_percussion: true,
        is_fretted: false,
        string_count: 0,
        tuning_midi: Vec::new(),
        tuning_labels: Vec::new(),
        measures: Vec::new(),
    };
    assert_eq!(transpose_tuning_labels(&drums, -3), Vec::<String>::new());

    let flagged_perc = TabPart {
        index: 2,
        name: "Perc".to_string(),
        is_percussion: true,
        is_fretted: true,
        string_count: 3,
        tuning_midi: vec![64, 59, 55],
        tuning_labels: vec!["HI", "MD", "LO"]
            .into_iter()
            .map(String::from)
            .collect(),
        measures: Vec::new(),
    };
    assert_eq!(
        transpose_tuning_labels(&flagged_perc, 4),
        vec!["HI", "MD", "LO"]
    );

    let keys = TabPart {
        index: 3,
        name: "Keys".to_string(),
        is_percussion: false,
        is_fretted: false,
        string_count: 0,
        tuning_midi: vec![60, 64, 67],
        tuning_labels: vec!["C", "E", "G"].into_iter().map(String::from).collect(),
        measures: Vec::new(),
    };
    assert_eq!(transpose_tuning_labels(&keys, -2), vec!["C", "E", "G"]);
}

fn push_byte_size_str(out: &mut Vec<u8>, max_len: usize, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(max_len);
    out.push(len as u8);
    out.extend_from_slice(&bytes[..len]);
    out.resize(out.len() + (max_len - len), 0);
}

fn push_int_byte_size_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(1 + bytes.len() as i32).to_le_bytes());
    out.push(bytes.len() as u8);
    out.extend_from_slice(bytes);
}

fn build_minimal_gp34(version_str: &str, is_v4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    push_byte_size_str(&mut out, 30, version_str);
    for s in ["Test Title", "", "Test Artist", "", "", "", "", ""] {
        push_int_byte_size_str(&mut out, s);
    }
    out.extend_from_slice(&0i32.to_le_bytes()); // notice_count
    out.push(0); // triplet feel
    if is_v4 {
        out.extend_from_slice(&0i32.to_le_bytes()); // lyric track
        for _ in 0..5 {
            out.extend_from_slice(&1i32.to_le_bytes()); // lyric bar
            out.extend_from_slice(&0i32.to_le_bytes()); // empty int_size_str
        }
    }
    out.extend_from_slice(&72i32.to_le_bytes()); // tempo
    out.extend_from_slice(&3i32.to_le_bytes()); // key
    if is_v4 {
        out.push(0); // octave
    }
    out.resize(out.len() + 64 * 12, 0); // 64 MIDI channels
    out.extend_from_slice(&1i32.to_le_bytes()); // measure_count
    out.extend_from_slice(&1i32.to_le_bytes()); // track_count

    // Measure 1 header (no flags)
    out.push(0);

    // Track 1 metadata
    out.push(0); // flags
    push_byte_size_str(&mut out, 40, "Guitar");
    out.extend_from_slice(&6i32.to_le_bytes()); // string count
    for midi in [64i32, 59, 55, 50, 45, 40, 0] {
        out.extend_from_slice(&midi.to_le_bytes());
    }
    out.extend_from_slice(&1i32.to_le_bytes()); // port
    out.extend_from_slice(&1i32.to_le_bytes()); // channel
    out.extend_from_slice(&2i32.to_le_bytes()); // fx channel
    out.extend_from_slice(&24i32.to_le_bytes()); // frets
    out.extend_from_slice(&0i32.to_le_bytes()); // capo
    out.extend_from_slice(&0i32.to_le_bytes()); // color

    // Measure 1, Track 1: 1 beat with 1 note on string 0 (high E, bit 6) fret 5
    out.extend_from_slice(&1i32.to_le_bytes()); // beat_count
    out.push(0); // beat flags
    out.push(0); // duration exp (quarter note)
    out.push(1 << 6); // string mask: string 0
    out.push(0x20); // note flags: has note type + fret
    out.push(1); // normal note
    out.push(5); // fret 5 -> MIDI 69 (A4)
    out
}

#[test]
fn parse_gp4_and_gp3_header_octave_alignment() {
    let gp4 = build_minimal_gp34("FICHIER GUITAR PRO v4.06", true);
    let sc4 = parse_gp345(&gp4, "test.gp4").expect("parse minimal GP4");
    assert_eq!(sc4.bar_count, 1);
    assert_eq!(sc4.parts.len(), 1);
    assert_eq!(sc4.parts[0].measures[0].tempo_bpm, 72.0);
    let n4 = &sc4.parts[0].measures[0].beats[0].notes[0];
    assert_eq!(n4.fret, Some(5));
    assert_eq!(n4.midi, Some(69));

    let gp3 = build_minimal_gp34("FICHIER GUITAR PRO v3.00", false);
    let sc3 = parse_gp345(&gp3, "test.gp3").expect("parse minimal GP3");
    assert_eq!(sc3.bar_count, 1);
    assert_eq!(sc3.parts.len(), 1);
    assert_eq!(sc3.parts[0].measures[0].tempo_bpm, 72.0);
    let n3 = &sc3.parts[0].measures[0].beats[0].notes[0];
    assert_eq!(n3.fret, Some(5));
    assert_eq!(n3.midi, Some(69));
}

struct BitWriter {
    out: Vec<u8>,
    cur: u8,
    bit: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            cur: 0,
            bit: 0,
        }
    }
    fn write_bit(&mut self, b: u32) {
        self.cur |= ((b & 1) as u8) << (7 - self.bit);
        self.bit += 1;
        if self.bit == 8 {
            self.out.push(self.cur);
            self.cur = 0;
            self.bit = 0;
        }
    }
    fn write_bits(&mut self, val: u32, count: usize) {
        for i in (0..count).rev() {
            self.write_bit((val >> i) & 1);
        }
    }
    fn write_bits_reversed(&mut self, val: u32, count: usize) {
        for i in 0..count {
            self.write_bit((val >> i) & 1);
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.bit > 0 {
            self.out.push(self.cur);
        }
        self.out
    }
}

fn encode_bcfz_gp6(bcfs: &[u8]) -> Vec<u8> {
    let mut bw = BitWriter::new();
    let mut i = 0usize;
    // Emit the first 4 bytes ("BCFS") as literals in chunks of <= 3 bytes,
    // use one back-reference for a zero run to cover both literal and backref paths.
    while i < bcfs.len() {
        if i >= 16 && bcfs[i - 1] == 0 && bcfs[i..].starts_with(&[0u8; 8]) {
            let mut run = 0usize;
            while i + run < bcfs.len() && bcfs[i + run] == 0 && run < 255 {
                run += 1;
            }
            if run >= 4 {
                // Use offset 1 (previous byte is guaranteed 0 at i>=16 in sector 0)
                let ws = 8usize;
                bw.write_bit(1);
                bw.write_bits(ws as u32, 4);
                bw.write_bits_reversed(1, ws);
                bw.write_bits_reversed(run as u32, ws);
                i += run;
                continue;
            }
        }
        let chunk = (bcfs.len() - i).min(3);
        bw.write_bit(0);
        bw.write_bits_reversed(chunk as u32, 2);
        for &b in &bcfs[i..i + chunk] {
            bw.write_bits(b as u32, 8);
        }
        i += chunk;
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"BCFZ");
    out.extend_from_slice(&(bcfs.len() as u32).to_le_bytes());
    out.extend_from_slice(&bw.finish());
    out
}

#[test]
fn extract_gpx_gpif_decodes_bcfs_and_bcfz_with_header_offset() {
    let sec_sz = 0x1000usize;
    let xml = b"<?xml version=\"1.0\"?><GPIF><Score><Title>Test</Title></Score></GPIF>";
    let mut bcfs = Vec::with_capacity(4 + 3 * sec_sz);
    bcfs.extend_from_slice(b"BCFS");
    bcfs.resize(4 + 3 * sec_sz, 0);

    // Sector 1 (at body offset sec_sz): file entry for "score.gpif" -> sector 2
    let entry_base = 4 + sec_sz;
    bcfs[entry_base..entry_base + 4].copy_from_slice(&2u32.to_le_bytes());
    bcfs[entry_base + 4..entry_base + 4 + b"score.gpif".len()].copy_from_slice(b"score.gpif");
    bcfs[entry_base + 140..entry_base + 144].copy_from_slice(&(xml.len() as u32).to_le_bytes());
    bcfs[entry_base + 148..entry_base + 152].copy_from_slice(&2u32.to_le_bytes());

    // Sector 2 (at body offset 2 * sec_sz): XML payload
    let data_base = 4 + 2 * sec_sz;
    bcfs[data_base..data_base + xml.len()].copy_from_slice(xml);

    let extracted_bcfs = extract_gpx_gpif(&bcfs).expect("extract raw BCFS");
    assert_eq!(extracted_bcfs.as_slice(), xml);

    let bcfz = encode_bcfz_gp6(&bcfs);
    let extracted_bcfz = extract_gpx_gpif(&bcfz).expect("extract compressed BCFZ");
    assert_eq!(extracted_bcfz.as_slice(), xml);
}

#[test]
fn parse_gpif_derives_midi_for_fretted_notes_without_midi_property() {
    let xml = r#"<?xml version="1.0"?>
<GPIF>
  <Score><Title>MIDI Fallback Test</Title></Score>
  <Tracks>
    <Track id="0">
      <Name>Electric Bass</Name>
      <InstrumentSet><Type>electricBass</Type></InstrumentSet>
      <MidiConnection><PrimaryChannel>0</PrimaryChannel></MidiConnection>
      <Staves>
        <Staff>
          <Properties>
            <Property name="Tuning"><Pitches>28 33 38 43</Pitches></Property>
          </Properties>
        </Staff>
      </Staves>
    </Track>
  </Tracks>
  <MasterBars>
    <MasterBar>
      <Time>4/4</Time>
      <Bars>0</Bars>
    </MasterBar>
  </MasterBars>
  <Bars><Bar id="0"><Voices>0</Voices></Bar></Bars>
  <Voices><Voice id="0"><Beats>0 1</Beats></Voice></Voices>
  <Beats>
    <Beat id="0"><Rhythm ref="0"/><Notes>0</Notes></Beat>
    <Beat id="1"><Rhythm ref="0"/><Notes>1</Notes></Beat>
  </Beats>
  <Notes>
    <Note id="0">
      <Properties>
        <Property name="String"><String>0</String></Property>
        <Property name="Fret"><Fret>3</Fret></Property>
      </Properties>
    </Note>
    <Note id="1">
      <Properties>
        <Property name="String"><String>3</String></Property>
        <Property name="Fret"><Fret>5</Fret></Property>
      </Properties>
    </Note>
  </Notes>
  <Rhythms>
    <Rhythm id="0"><NoteValue>Quarter</NoteValue></Rhythm>
  </Rhythms>
</GPIF>"#;

    let score = parse_gpif_xml(xml.as_bytes(), "test.gpx").expect("parse gpif");
    let beats = &score.parts[0].measures[0].beats;
    assert_eq!(beats.len(), 2);
    // String 0 in GPIF is lowest string (E1=28), fret 3 -> 31 (G1), display_str 3
    let n0 = &beats[0].notes[0];
    assert_eq!(n0.string, 3);
    assert_eq!(n0.fret, Some(3));
    assert_eq!(n0.midi, Some(31));
    // String 3 in GPIF is highest string (G2=43), fret 5 -> 48 (C3), display_str 0
    let n1 = &beats[1].notes[0];
    assert_eq!(n1.string, 0);
    assert_eq!(n1.fret, Some(5));
    assert_eq!(n1.midi, Some(48));
}

#[test]
fn parse_gp510_chord_diagram_skips_107_bytes_and_reads_next_beat() {
    fn push_bss(out: &mut Vec<u8>, s: &str, fixed: usize) {
        out.push(s.len().min(fixed) as u8);
        let mut buf = vec![0u8; fixed];
        let n = s.len().min(fixed);
        buf[..n].copy_from_slice(&s.as_bytes()[..n]);
        out.extend_from_slice(&buf);
    }
    fn push_ibs(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&((s.len() + 1) as i32).to_le_bytes());
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    }

    let mut buf = Vec::new();
    // Version header (GP5.10)
    push_bss(&mut buf, "FICHIER GUITAR PRO v5.10", 30);
    // 9 score metadata strings
    for _ in 0..9 {
        push_ibs(&mut buf, "");
    }
    // notice count = 0
    buf.extend_from_slice(&0i32.to_le_bytes());
    // lyrics track + 5 lyric lines
    buf.extend_from_slice(&1i32.to_le_bytes());
    for _ in 0..5 {
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&0i32.to_le_bytes());
    }
    // 5.10 master EQ/info bytes
    buf.resize(buf.len() + 19, 0);
    // page setup: 7 i32 + 1 i16 + 10 ibs
    buf.resize(buf.len() + 7 * 4 + 2, 0);
    for _ in 0..10 {
        push_ibs(&mut buf, "");
    }
    // tempo name + tempo + 5.10 hideTempo + key + octave
    push_ibs(&mut buf, "Moderate");
    buf.extend_from_slice(&120i32.to_le_bytes());
    buf.push(0);
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.push(0);
    // 64 MIDI channels (i32 + 8 bytes each)
    buf.resize(buf.len() + 64 * 12, 0);
    // directions (19 * 2) + master reverb (4)
    buf.resize(buf.len() + 19 * 2 + 4, 0);
    // measure_count = 1, track_count = 1
    buf.extend_from_slice(&1i32.to_le_bytes());
    buf.extend_from_slice(&1i32.to_le_bytes());
    // Measure header 0: flags=0 (default 4/4), no alt ending byte, trailing byte
    buf.push(0);
    buf.push(0);
    buf.push(0);
    // Track 0 (5.10 leading byte before track 0)
    buf.push(0);
    buf.push(0); // flags
    push_bss(&mut buf, "Bass", 40);
    buf.extend_from_slice(&4i32.to_le_bytes()); // 4 strings
    for p in [43i32, 38, 33, 26, 0, 0, 0] {
        buf.extend_from_slice(&p.to_le_bytes());
    }
    for _ in 0..5 {
        buf.extend_from_slice(&1i32.to_le_bytes()); // port, channel, fx, frets, capo
    }
    buf.resize(buf.len() + 4 + 45 + 4, 0); // color + 5.10 track tail
    push_ibs(&mut buf, "");
    push_ibs(&mut buf, "");
    buf.push(0); // 5.10 post-tracks byte

    // Measure 0, Track 0, Voice 0: 2 beats
    buf.extend_from_slice(&2i32.to_le_bytes());
    // Beat 0: has chord diagram (0x02), quarter note (dur_exp = 0), chord = 107 bytes
    buf.push(0x02);
    buf.push(0); // dur_exp = 0 (quarter)
    let chord_start = buf.len();
    buf.resize(buf.len() + 17, 0);
    push_bss(&mut buf, "Dm", 20);
    buf.resize(buf.len() + 2 + 3 + 4 + 7 * 4 + 1 + 5 * 3 + 7 + 1 + 7 + 1, 0);
    assert_eq!(buf.len() - chord_start, 107);
    buf.push(0); // str_mask (rest)
    buf.extend_from_slice(&0i16.to_le_bytes()); // flags2
    // Beat 1: normal note on highest string (bit 6 = 0x40), fret 5
    buf.push(0x00);
    buf.push(0); // dur_exp = 0
    buf.push(0x40); // str_mask: string bit 0
    buf.push(0x20); // n_flags: has note type + fret
    buf.push(1); // n_type = normal
    buf.push(5); // fret = 5
    buf.push(0); // GP5 trailing note byte
    buf.extend_from_slice(&0i16.to_le_bytes()); // flags2
    // Voice 1: 0 beats
    buf.extend_from_slice(&0i32.to_le_bytes());
    // Measure trailing byte
    buf.push(0);

    let score = parse_gp345(&buf, "test.gp5").expect("parse gp5.10 with chord diagram");
    let beats = &score.parts[0].measures[0].beats;
    assert_eq!(beats.len(), 2);
    assert!(beats[0].rest);
    assert_eq!(beats[1].notes.len(), 1);
    assert_eq!(beats[1].notes[0].fret, Some(5));
    assert_eq!(beats[1].notes[0].midi, Some(48));
}

struct TempTabFile(std::path::PathBuf);

impl TempTabFile {
    fn write(name: &str, ext: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "maple_gp_test_{}_{}.{}",
            std::process::id(),
            name,
            ext
        ));
        std::fs::write(&path, bytes).expect("write temp tab fixture");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTabFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn build_gp34_with_chord_beat(version_str: &str, is_v4: bool, chord_bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    push_byte_size_str(&mut out, 30, version_str);
    for s in ["Test Title", "", "Test Artist", "", "", "", "", ""] {
        push_int_byte_size_str(&mut out, s);
    }
    out.extend_from_slice(&0i32.to_le_bytes()); // notice_count
    out.push(0); // triplet feel
    if is_v4 {
        out.extend_from_slice(&0i32.to_le_bytes()); // lyric track
        for _ in 0..5 {
            out.extend_from_slice(&1i32.to_le_bytes());
            out.extend_from_slice(&0i32.to_le_bytes());
        }
    }
    out.extend_from_slice(&72i32.to_le_bytes()); // tempo
    out.extend_from_slice(&3i32.to_le_bytes()); // key
    if is_v4 {
        out.push(0); // octave
    }
    out.resize(out.len() + 64 * 12, 0); // 64 MIDI channels
    out.extend_from_slice(&1i32.to_le_bytes()); // measure_count
    out.extend_from_slice(&1i32.to_le_bytes()); // track_count

    // Measure 1 header (no flags)
    out.push(0);

    // Track 1 metadata
    out.push(0); // flags
    push_byte_size_str(&mut out, 40, "Guitar");
    out.extend_from_slice(&6i32.to_le_bytes()); // string count
    for midi in [64i32, 59, 55, 50, 45, 40, 0] {
        out.extend_from_slice(&midi.to_le_bytes());
    }
    out.extend_from_slice(&1i32.to_le_bytes()); // port
    out.extend_from_slice(&1i32.to_le_bytes()); // channel
    out.extend_from_slice(&2i32.to_le_bytes()); // fx channel
    out.extend_from_slice(&24i32.to_le_bytes()); // frets
    out.extend_from_slice(&0i32.to_le_bytes()); // capo
    out.extend_from_slice(&0i32.to_le_bytes()); // color

    // Measure 1, Track 1: 2 beats
    out.extend_from_slice(&2i32.to_le_bytes());
    // Beat 0: chord diagram flag (0x02), quarter note, rest
    out.push(0x02);
    out.push(0);
    out.extend_from_slice(chord_bytes);
    out.push(0); // str_mask (rest)
    // Beat 1: normal note on string 0 (high E, bit 6) fret 5 -> MIDI 69
    out.push(0x00);
    out.push(0);
    out.push(1 << 6);
    out.push(0x20);
    out.push(1);
    out.push(5);
    out
}

#[test]
fn parse_tab_file_gp4_new_format_chord_diagram_reads_following_beat() {
    let mut chord = Vec::new();
    chord.push(0x01); // new format
    chord.resize(chord.len() + 16, 0);
    push_byte_size_str(&mut chord, 20, "Em");
    chord.resize(chord.len() + 69, 0);
    assert_eq!(chord.len(), 107);

    let fixture = TempTabFile::write(
        "gp4_new_chord",
        "gp4",
        &build_gp34_with_chord_beat("FICHIER GUITAR PRO v4.06", true, &chord),
    );
    let score = parse_tab_file(fixture.path()).expect("parse GP4 with new-format chord diagram");
    let beats = &score.parts[0].measures[0].beats;
    assert_eq!(beats.len(), 2);
    assert!(beats[0].rest);
    assert_eq!(beats[1].notes.len(), 1);
    assert_eq!(beats[1].notes[0].fret, Some(5));
    assert_eq!(beats[1].notes[0].midi, Some(69));
}

#[test]
fn parse_tab_file_gp3_new_format_chord_diagram_reads_following_beat() {
    let mut chord = Vec::new();
    chord.push(0x01); // new format
    chord.resize(chord.len() + (1 + 3 + 5 * 4 + 1), 0); // 25 bytes
    push_byte_size_str(&mut chord, 20, "G");
    chord.resize(
        chord.len() + (2 + 3 * 4 + 4 + 6 * 4 + 4 + 2 * 4 + 2 * 4 + 2 * 4 + 7 + 1),
        0,
    ); // 78 bytes
    assert_eq!(chord.len(), 125);

    let fixture = TempTabFile::write(
        "gp3_new_chord",
        "gp3",
        &build_gp34_with_chord_beat("FICHIER GUITAR PRO v3.00", false, &chord),
    );
    let score = parse_tab_file(fixture.path()).expect("parse GP3 with new-format chord diagram");
    let beats = &score.parts[0].measures[0].beats;
    assert_eq!(beats.len(), 2);
    assert!(beats[0].rest);
    assert_eq!(beats[1].notes.len(), 1);
    assert_eq!(beats[1].notes[0].fret, Some(5));
    assert_eq!(beats[1].notes[0].midi, Some(69));
}

#[test]
fn parse_tab_file_gp3_old_format_chord_diagram_first_fret_zero_and_nonzero() {
    let mut chord_zero = Vec::new();
    chord_zero.push(0x00); // old format
    push_int_byte_size_str(&mut chord_zero, "C");
    chord_zero.extend_from_slice(&0i32.to_le_bytes()); // first_fret == 0 (no fret array)

    let fix_zero = TempTabFile::write(
        "gp3_old_chord_zero",
        "gp3",
        &build_gp34_with_chord_beat("FICHIER GUITAR PRO v3.00", false, &chord_zero),
    );
    let sc_zero =
        parse_tab_file(fix_zero.path()).expect("parse GP3 old-format chord (first_fret=0)");
    let beats_zero = &sc_zero.parts[0].measures[0].beats;
    assert_eq!(beats_zero.len(), 2);
    assert!(beats_zero[0].rest);
    assert_eq!(beats_zero[1].notes[0].fret, Some(5));
    assert_eq!(beats_zero[1].notes[0].midi, Some(69));

    let mut chord_nz = Vec::new();
    chord_nz.push(0x00); // old format
    push_int_byte_size_str(&mut chord_nz, "G");
    chord_nz.extend_from_slice(&1i32.to_le_bytes()); // first_fret != 0
    chord_nz.resize(chord_nz.len() + 6 * 4, 0); // 6 i32 fret entries

    let fix_nz = TempTabFile::write(
        "gp3_old_chord_nz",
        "gp3",
        &build_gp34_with_chord_beat("FICHIER GUITAR PRO v3.00", false, &chord_nz),
    );
    let sc_nz = parse_tab_file(fix_nz.path()).expect("parse GP3 old-format chord (first_fret=1)");
    let beats_nz = &sc_nz.parts[0].measures[0].beats;
    assert_eq!(beats_nz.len(), 2);
    assert!(beats_nz[0].rest);
    assert_eq!(beats_nz[1].notes[0].fret, Some(5));
    assert_eq!(beats_nz[1].notes[0].midi, Some(69));
}

#[test]
fn parse_tab_file_gp4_old_format_chord_diagram_reads_following_beat() {
    let mut chord = Vec::new();
    chord.push(0x00); // old format
    push_int_byte_size_str(&mut chord, "Am");
    chord.extend_from_slice(&1i32.to_le_bytes()); // first_fret != 0
    chord.resize(chord.len() + 6 * 4, 0); // 6 i32 fret entries

    let fixture = TempTabFile::write(
        "gp4_old_chord",
        "gp4",
        &build_gp34_with_chord_beat("FICHIER GUITAR PRO v4.06", true, &chord),
    );
    let score = parse_tab_file(fixture.path()).expect("parse GP4 old-format chord diagram");
    let beats = &score.parts[0].measures[0].beats;
    assert_eq!(beats.len(), 2);
    assert!(beats[0].rest);
    assert_eq!(beats[1].notes.len(), 1);
    assert_eq!(beats[1].notes[0].fret, Some(5));
    assert_eq!(beats[1].notes[0].midi, Some(69));
}

#[test]
fn parse_tab_file_truncated_gp4_chord_diagram_returns_eof_error() {
    let mut bytes = build_gp34_with_chord_beat("FICHIER GUITAR PRO v4.06", true, &[0x01; 10]);
    // Truncate right inside the 16-byte GP4 new-format chord header.
    bytes.truncate(bytes.len() - 8);
    let fixture = TempTabFile::write("gp4_trunc_chord", "gp4", &bytes);
    let err = parse_tab_file(fixture.path()).expect_err("truncated GP4 chord must fail");
    assert!(
        err.contains("Unexpected end of Guitar Pro binary file"),
        "unexpected error: {err}"
    );
}
