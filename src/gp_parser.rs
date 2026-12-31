use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use zip::ZipArchive;

#[derive(Clone, Debug, PartialEq)]
pub struct SyncAnchor {
    pub bar: i32,
    pub pass: i32,
    pub time: f64,
}

const PITCH_CLASS: &[&str] = &[
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const PITCH_CLASS_FLAT: &[&str] = &[
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RetuneNoteStatus {
    #[default]
    Normal,
    OutOfRange,
    OctaveFolded(i32),
    DegradedBend,
}

#[derive(Clone, Debug)]
pub struct TabNote {
    pub string: usize,
    pub fret: Option<i32>,
    pub midi: Option<i32>,
    pub label: String,
    pub tied: bool,
    pub dead: bool,
    pub ghost: bool,
    pub hopo: String,
    pub slide: bool,
    pub vibrato: bool,
    pub bend: bool,
    pub palm_mute: bool,
    pub retune_status: RetuneNoteStatus,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct TabBeat {
    pub start_frac: f64,
    pub dur_quarters: f64,
    pub rest: bool,
    pub notes: Vec<TabNote>,
    pub palm_mute: bool,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct TabMeasure {
    pub index: usize,
    pub bar_number: i32,
    pub time_num: i32,
    pub time_den: i32,
    pub tempo_bpm: f64,
    pub tempo_changes: Vec<(f64, f64)>,
    pub repeat_start: bool,
    pub repeat_end: i32,
    pub alt_endings: Vec<i32>,
    pub section: String,
    pub beats: Vec<TabBeat>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct TabPart {
    pub index: usize,
    pub name: String,
    pub is_percussion: bool,
    pub is_fretted: bool,
    pub string_count: usize,
    pub tuning_midi: Vec<i32>,
    pub tuning_labels: Vec<String>,
    pub measures: Vec<TabMeasure>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct TabScore {
    pub title: String,
    pub artist: String,
    pub parts: Vec<TabPart>,
    pub bar_count: usize,
    pub source_path: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct PlaybackSlot {
    pub slot_idx: usize,
    pub measure_idx: usize,
    pub bar_number: i32,
    pub pass_num: i32,
    pub beat_quarters: f64,
    pub nominal_duration: f64,
    pub start_time: f64,
    pub end_time: f64,
}

pub fn midi_to_note_name(midi: i32, include_octave: bool) -> String {
    let pc = PITCH_CLASS[midi.rem_euclid(12) as usize];
    if include_octave {
        format!("{}{}", pc, midi.div_euclid(12) - 1)
    } else {
        pc.to_string()
    }
}

pub fn transpose_tuning_labels(part: &TabPart, semitones: i32) -> Vec<String> {
    if semitones == 0 || !part.is_fretted || part.is_percussion {
        return part.tuning_labels.clone();
    }
    let table = if semitones < 0 {
        PITCH_CLASS_FLAT
    } else {
        PITCH_CLASS
    };
    part.tuning_midi
        .iter()
        .map(|&m| table[(m + semitones).rem_euclid(12) as usize].to_string())
        .collect()
}

pub fn format_tuning_short(labels: &[String]) -> String {
    labels
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn drum_label(midi: Option<i32>) -> String {
    let Some(m) = midi else {
        return "DR".to_string();
    };
    match m {
        35 | 36 => "BD",
        37 => "RM",
        38 | 40 => "SD",
        41 | 43 => "FT",
        42 => "HH",
        44 => "HP",
        45 | 47 => "T2",
        46 => "OH",
        48 | 50 => "T1",
        49 | 57 => "CR",
        51 | 59 => "RD",
        52 | 63 => "CH",
        53 => "RB",
        54 => "TB",
        55 => "SP",
        56 => "CB",
        60 => "BH",
        61 => "BL",
        62 => "CM",
        64 => "CL",
        _ => return format!("D{}", m),
    }
    .to_string()
}

fn parse_int_list(s: &str) -> Vec<i32> {
    s.replace(',', " ")
        .split_whitespace()
        .filter_map(|t| t.parse::<i32>().ok())
        .collect()
}

fn note_value_quarters(name: &str) -> f64 {
    match name {
        "Whole" => 4.0,
        "Half" => 2.0,
        "Quarter" => 1.0,
        "Eighth" => 0.5,
        "16th" => 0.25,
        "32nd" => 0.125,
        "64th" => 0.0625,
        "128th" => 0.03125,
        _ => 1.0,
    }
}

// ---------------------------------------------------------------------------
// Minimal XML DOM node (namespace-stripped) for GPIF parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct XmlNode {
    tag: String,
    attrs: HashMap<String, String>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.tag == name)
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children.iter().filter(move |c| c.tag == name)
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(|s| s.as_str())
    }

    fn find_path<'a>(&'a self, path: &[&str]) -> Option<&'a XmlNode> {
        let mut cur = self;
        for seg in path {
            cur = cur.child(seg)?;
        }
        Some(cur)
    }

    fn text_at(&self, path: &[&str]) -> String {
        self.find_path(path)
            .map(|n| n.text.trim().to_string())
            .unwrap_or_default()
    }
}

fn strip_ns(name: &[u8]) -> String {
    let s = String::from_utf8_lossy(name);
    if let Some((_, local)) = s.rsplit_once(':') {
        local.to_string()
    } else if let Some((_, local)) = s.rsplit_once('}') {
        local.to_string()
    } else {
        s.to_string()
    }
}

fn make_xml_node(e: &BytesStart<'_>) -> XmlNode {
    let mut attrs = HashMap::new();
    for a in e.attributes().flatten() {
        let k = strip_ns(a.key.as_ref());
        let v = a.unescape_value().unwrap_or_default().to_string();
        attrs.insert(k, v);
    }
    XmlNode {
        tag: strip_ns(e.name().as_ref()),
        attrs,
        text: String::new(),
        children: Vec::new(),
    }
}

fn parse_xml_dom(xml_bytes: &[u8]) -> Result<XmlNode, String> {
    let mut reader = Reader::from_reader(xml_bytes);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => stack.push(make_xml_node(e)),
            Ok(Event::Empty(ref e)) => {
                let node = make_xml_node(e);
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(top) = stack.last_mut()
                    && let Ok(t) = e.unescape()
                {
                    top.text.push_str(&t);
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&String::from_utf8_lossy(e.as_ref()));
                }
            }
            Ok(Event::End(_)) => {
                if let Some(node) = stack.pop() {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else {
                        root = Some(node);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("Invalid GPIF XML: {}", e)),
            _ => {}
        }
        buf.clear();
    }
    root.ok_or_else(|| "Empty GPIF XML document".to_string())
}

// ---------------------------------------------------------------------------
// GPIF parser (GP6 / GP7 / GP8)
// ---------------------------------------------------------------------------

fn parse_gpif_xml(xml_bytes: &[u8], source_path: &str) -> Result<TabScore, String> {
    let root = parse_xml_dom(xml_bytes)?;
    let title = root.text_at(&["Score", "Title"]);
    let artist = root.text_at(&["Score", "Artist"]);

    let mut tempo_events: HashMap<i32, Vec<(f64, f64)>> = HashMap::new();
    let mut initial_tempo = 120.0f64;
    if let Some(autos) = root.find_path(&["MasterTrack", "Automations"]) {
        for auto in autos.children_named("Automation") {
            if auto.text_at(&["Type"]) != "Tempo" {
                continue;
            }
            let bar_idx: i32 = auto.text_at(&["Bar"]).parse().unwrap_or(0);
            let pos_frac: f64 = auto
                .text_at(&["Position"])
                .parse::<f64>()
                .unwrap_or(0.0)
                .clamp(0.0, 0.999);
            let val_tok = auto.text_at(&["Value"]);
            let Some(bpm_tok) = val_tok.split_whitespace().next() else {
                continue;
            };
            let Ok(bpm) = bpm_tok.parse::<f64>() else {
                continue;
            };
            if bpm <= 1.0 {
                continue;
            }
            if bar_idx == 0 && pos_frac <= 1e-4 && initial_tempo == 120.0 {
                initial_tempo = bpm;
            }
            tempo_events
                .entry(bar_idx)
                .or_default()
                .push((pos_frac, bpm));
        }
    }

    let ordered_ids: Vec<String> = root
        .text_at(&["MasterTrack", "Tracks"])
        .replace(',', " ")
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();

    let mut master_bars = Vec::new();
    if let Some(mbs) = root.child("MasterBars") {
        master_bars.extend(mbs.children_named("MasterBar"));
    }
    if master_bars.is_empty() {
        return Err("No MasterBar elements found in GPIF score".to_string());
    }

    let mut track_elems: HashMap<String, &XmlNode> = HashMap::new();
    if let Some(tracks) = root.child("Tracks") {
        for t in tracks.children_named("Track") {
            if let Some(id) = t.attr("id") {
                track_elems.insert(id.to_string(), t);
            }
        }
    }
    let ordered_ids: Vec<String> = if ordered_ids.is_empty() {
        track_elems.keys().cloned().collect()
    } else {
        ordered_ids
            .into_iter()
            .filter(|id| track_elems.contains_key(id))
            .collect()
    };

    let mut bars_by_id: HashMap<String, &XmlNode> = HashMap::new();
    if let Some(n) = root.child("Bars") {
        for c in n.children_named("Bar") {
            if let Some(id) = c.attr("id") {
                bars_by_id.insert(id.to_string(), c);
            }
        }
    }
    let mut voices_by_id: HashMap<String, &XmlNode> = HashMap::new();
    if let Some(n) = root.child("Voices") {
        for c in n.children_named("Voice") {
            if let Some(id) = c.attr("id") {
                voices_by_id.insert(id.to_string(), c);
            }
        }
    }
    let mut beats_by_id: HashMap<String, &XmlNode> = HashMap::new();
    if let Some(n) = root.child("Beats") {
        for c in n.children_named("Beat") {
            if let Some(id) = c.attr("id") {
                beats_by_id.insert(id.to_string(), c);
            }
        }
    }
    let mut notes_by_id: HashMap<String, &XmlNode> = HashMap::new();
    if let Some(n) = root.child("Notes") {
        for c in n.children_named("Note") {
            if let Some(id) = c.attr("id") {
                notes_by_id.insert(id.to_string(), c);
            }
        }
    }
    let mut rhythms_by_id: HashMap<String, &XmlNode> = HashMap::new();
    if let Some(n) = root.child("Rhythms") {
        for c in n.children_named("Rhythm") {
            if let Some(id) = c.attr("id") {
                rhythms_by_id.insert(id.to_string(), c);
            }
        }
    }

    struct BarMeta {
        index: usize,
        time_num: i32,
        time_den: i32,
        tempo_bpm: f64,
        tempo_changes: Vec<(f64, f64)>,
        repeat_start: bool,
        repeat_end: i32,
        alt_endings: Vec<i32>,
        section: String,
        bar_ids: Vec<i32>,
    }

    let mut bar_meta = Vec::with_capacity(master_bars.len());
    let mut cur_num = 4i32;
    let mut cur_den = 4i32;
    let mut cur_tempo = initial_tempo;
    for (idx, mb) in master_bars.iter().enumerate() {
        let t_txt = mb.text_at(&["Time"]);
        if let Some((ns, ds)) = t_txt.split_once('/')
            && let (Ok(n), Ok(d)) = (ns.trim().parse::<i32>(), ds.trim().parse::<i32>())
            && n > 0
            && d > 0
        {
            cur_num = n;
            cur_den = d;
        }
        let mut bar_tempo = cur_tempo;
        let mut changes = Vec::new();
        if let Some(evs) = tempo_events.get(&(idx as i32)) {
            let mut sorted = evs.clone();
            sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (pf, bpm) in sorted {
                if pf <= 1e-4 {
                    bar_tempo = bpm;
                    cur_tempo = bpm;
                } else {
                    changes.push((pf, bpm));
                    cur_tempo = bpm;
                }
            }
        }
        let (rep_start, rep_end) = if let Some(rep) = mb.child("Repeat") {
            let st = rep
                .attr("start")
                .map(|s| s.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            let en = rep
                .attr("end")
                .map(|s| s.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
            let cnt = rep
                .attr("count")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(2)
                .max(2);
            (st, if en { cnt } else { 0 })
        } else {
            (false, 0)
        };
        let alt_endings: Vec<i32> = parse_int_list(&mb.text_at(&["AlternateEndings"]));
        let section = mb.text_at(&["Section", "Text"]);
        let bar_ids = parse_int_list(&mb.text_at(&["Bars"]));
        bar_meta.push(BarMeta {
            index: idx,
            time_num: cur_num,
            time_den: cur_den,
            tempo_bpm: bar_tempo,
            tempo_changes: changes,
            repeat_start: rep_start,
            repeat_end: rep_end,
            alt_endings,
            section,
            bar_ids,
        });
    }

    let rhythm_quarters = |r_opt: Option<&&XmlNode>| -> f64 {
        let Some(r_el) = r_opt else { return 1.0 };
        let nv = r_el.text_at(&["NoteValue"]);
        let mut q = note_value_quarters(&nv);
        if let Some(aug) = r_el.child("AugmentationDot") {
            let cnt: i32 = aug.attr("count").and_then(|s| s.parse().ok()).unwrap_or(1);
            if cnt == 1 {
                q *= 1.5;
            } else if cnt == 2 {
                q *= 1.75;
            }
        }
        if let Some(tup) = r_el.child("PrimaryTuplet") {
            let num: f64 = tup.attr("num").and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let den: f64 = tup.attr("den").and_then(|s| s.parse().ok()).unwrap_or(1.0);
            if num > 0.0 && den > 0.0 {
                q *= den / num;
            }
        }
        q.max(0.015625)
    };

    let parse_note = |n_el: &XmlNode,
                      is_perc: bool,
                      is_fretted: bool,
                      str_count: usize|
     -> (Option<TabNote>, bool, bool) {
        let mut str_idx: Option<i32> = None;
        let mut fret: Option<i32> = None;
        let mut midi: Option<i32> = None;
        let mut tied = false;
        let mut dead = false;
        let mut ghost = false;
        let mut hopo_origin = false;
        let mut hopo_dest = false;
        let mut slide = false;
        let mut vibrato = false;
        let mut bend = false;
        let mut palm_mute = false;

        if let Some(tie_el) = n_el.child("Tie")
            && tie_el
                .attr("destination")
                .map(|s| s.eq_ignore_ascii_case("true"))
                .unwrap_or(false)
        {
            tied = true;
        }
        if let Some(v) = n_el.text_at(&["AntiAccent"]).chars().next()
            && (v == '(' || n_el.text_at(&["AntiAccent"]).eq_ignore_ascii_case("normal"))
        {
            ghost = true;
        }
        if !n_el.text_at(&["Vibrato"]).is_empty() {
            vibrato = true;
        }
        if let Some(props) = n_el.child("Properties") {
            for p in props.children_named("Property") {
                match p.attr("name").unwrap_or("") {
                    "String" => str_idx = p.text_at(&["String"]).parse().ok(),
                    "Fret" => fret = p.text_at(&["Fret"]).parse().ok(),
                    "Midi" => {
                        midi = p
                            .text_at(&["Number"])
                            .parse::<i32>()
                            .ok()
                            .or_else(|| p.text_at(&["Midi"]).parse::<i32>().ok());
                    }
                    "Muted" => dead = true,
                    "HopoOrigin" => hopo_origin = true,
                    "HopoDestination" => hopo_dest = true,
                    "Slide" => slide = true,
                    "Bended" => bend = true,
                    "PalmMuted" => palm_mute = true,
                    _ => {}
                }
            }
        }
        if is_perc && midi.is_none() {
            midi = fret;
        }
        let display_str = if is_fretted && str_count > 0 {
            let raw_s = str_idx.unwrap_or(0).clamp(0, str_count as i32 - 1) as usize;
            (str_count - 1).saturating_sub(raw_s)
        } else {
            0
        };
        let label = if is_perc {
            drum_label(midi)
        } else if !is_fretted {
            midi.map(|m| midi_to_note_name(m, true)).unwrap_or_default()
        } else {
            String::new()
        };
        if !is_perc && !is_fretted && fret.is_none() && midi.is_none() {
            return (None, hopo_origin, hopo_dest);
        }
        let note = TabNote {
            string: display_str,
            fret,
            midi,
            label,
            tied,
            dead,
            ghost,
            hopo: String::new(),
            slide,
            vibrato,
            bend,
            palm_mute,
            retune_status: RetuneNoteStatus::Normal,
        };
        (Some(note), hopo_origin, hopo_dest)
    };

    let mut parts = Vec::with_capacity(ordered_ids.len());
    for (p_idx, tid) in ordered_ids.iter().enumerate() {
        let t_el = track_elems[tid];
        let name = {
            let n = t_el.text_at(&["Name"]);
            if n.is_empty() {
                format!("Part {}", p_idx + 1)
            } else {
                n
            }
        };
        let inst_type = t_el
            .text_at(&["InstrumentSet", "Type"])
            .to_ascii_lowercase();
        let midi_ch: i32 = t_el
            .text_at(&["MidiConnection", "PrimaryChannel"])
            .parse()
            .unwrap_or(-1);
        let is_perc =
            inst_type.contains("drum") || inst_type.contains("percussion") || midi_ch == 9;

        let mut tuning_pitches = Vec::new();
        if let Some(staves) = t_el.child("Staves") {
            for st in staves.children_named("Staff") {
                if let Some(props) = st.child("Properties") {
                    for p in props.children_named("Property") {
                        if p.attr("name") == Some("Tuning") {
                            tuning_pitches = parse_int_list(&p.text_at(&["Pitches"]));
                            if !tuning_pitches.is_empty() {
                                break;
                            }
                        }
                    }
                }
                if !tuning_pitches.is_empty() {
                    break;
                }
            }
        }
        if tuning_pitches.is_empty()
            && let Some(props) = t_el.child("Properties")
        {
            for p in props.children_named("Property") {
                if p.attr("name") == Some("Tuning") {
                    tuning_pitches = parse_int_list(&p.text_at(&["Pitches"]));
                    if !tuning_pitches.is_empty() {
                        break;
                    }
                }
            }
        }

        let is_fretted = !is_perc && !tuning_pitches.is_empty();
        let tuning_htl: Vec<i32> = if is_fretted {
            tuning_pitches.into_iter().rev().collect()
        } else {
            Vec::new()
        };
        let tuning_labels: Vec<String> = tuning_htl
            .iter()
            .map(|&m| midi_to_note_name(m, false))
            .collect();
        let str_count = tuning_htl.len();

        let mut measures = Vec::with_capacity(bar_meta.len());
        let mut prev_hopo_origin: HashMap<usize, i32> = HashMap::new();
        for meta in &bar_meta {
            let bar_el = meta
                .bar_ids
                .get(p_idx)
                .and_then(|id| bars_by_id.get(&id.to_string()).copied());
            let mut beats_out = Vec::new();
            if let Some(bel) = bar_el {
                let voice_ids = parse_int_list(&bel.text_at(&["Voices"]));
                if let Some(vid) = voice_ids.into_iter().find(|&v| v >= 0)
                    && let Some(vel) = voices_by_id.get(&vid.to_string()).copied()
                {
                    let beat_ids = parse_int_list(&vel.text_at(&["Beats"]));
                    let bar_quarters =
                        (meta.time_num as f64 * (4.0 / meta.time_den as f64)).max(0.25);
                    let mut raw_beats = Vec::new();
                    let mut total_q = 0.0;
                    for bid in beat_ids {
                        if let Some(bt_el) = beats_by_id.get(&bid.to_string()).copied() {
                            let rid = bt_el
                                .child("Rhythm")
                                .and_then(|r| r.attr("ref"))
                                .unwrap_or("");
                            let dq = rhythm_quarters(rhythms_by_id.get(rid));
                            raw_beats.push((bt_el, dq));
                            total_q += dq;
                        }
                    }
                    let norm_q = if raw_beats.is_empty() {
                        bar_quarters
                    } else {
                        bar_quarters.max(total_q)
                    };
                    let mut cur_q = 0.0;
                    for (bt_el, dq) in raw_beats {
                        let start_frac = (cur_q / norm_q).min(0.999);
                        cur_q += dq;
                        let b_text = bt_el.text_at(&["FreeText"]);
                        let n_ids = parse_int_list(&bt_el.text_at(&["Notes"]));
                        let mut notes_list = Vec::new();
                        let mut beat_pm = false;
                        let mut next_hopo = HashMap::new();
                        for nid in n_ids {
                            if let Some(nel) = notes_by_id.get(&nid.to_string()).copied() {
                                let (pn_opt, is_orig, is_dest) =
                                    parse_note(nel, is_perc, is_fretted, str_count);
                                if let Some(mut pn) = pn_opt {
                                    if is_fretted
                                        && is_dest
                                        && let (Some(&pf), Some(cf)) =
                                            (prev_hopo_origin.get(&pn.string), pn.fret)
                                    {
                                        if cf > pf {
                                            pn.hopo = "h".to_string();
                                        } else if cf < pf {
                                            pn.hopo = "p".to_string();
                                        }
                                    }
                                    if pn.palm_mute {
                                        beat_pm = true;
                                    }
                                    if is_orig && let Some(cf) = pn.fret {
                                        next_hopo.insert(pn.string, cf);
                                    }
                                    notes_list.push(pn);
                                }
                            }
                        }
                        prev_hopo_origin = next_hopo;
                        let rest = notes_list.is_empty();
                        beats_out.push(TabBeat {
                            start_frac,
                            dur_quarters: dq,
                            rest,
                            notes: notes_list,
                            palm_mute: beat_pm,
                            text: b_text,
                        });
                    }
                }
            }
            measures.push(TabMeasure {
                index: meta.index,
                bar_number: meta.index as i32 + 1,
                time_num: meta.time_num,
                time_den: meta.time_den,
                tempo_bpm: meta.tempo_bpm,
                tempo_changes: meta.tempo_changes.clone(),
                repeat_start: meta.repeat_start,
                repeat_end: meta.repeat_end,
                alt_endings: meta.alt_endings.clone(),
                section: meta.section.clone(),
                beats: beats_out,
            });
        }
        parts.push(TabPart {
            index: p_idx,
            name,
            is_percussion: is_perc,
            is_fretted,
            string_count: str_count,
            tuning_midi: tuning_htl,
            tuning_labels,
            measures,
        });
    }

    Ok(TabScore {
        title,
        artist,
        bar_count: bar_meta.len(),
        parts,
        source_path: source_path.to_string(),
    })
}

// ---------------------------------------------------------------------------
// GPX (GP6) BCFS / BCFZ extraction
// ---------------------------------------------------------------------------

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit: 0,
        }
    }
    fn eof(&self) -> bool {
        self.pos >= self.data.len()
    }
    fn read_bit(&mut self) -> u32 {
        if self.pos >= self.data.len() {
            return 0;
        }
        let b = ((self.data[self.pos] >> (7 - self.bit)) & 1) as u32;
        self.bit += 1;
        if self.bit >= 8 {
            self.bit = 0;
            self.pos += 1;
        }
        b
    }
    fn read_bits(&mut self, count: usize) -> u32 {
        let mut val = 0u32;
        for _ in 0..count {
            val = (val << 1) | self.read_bit();
        }
        val
    }
    fn read_bits_reversed(&mut self, count: usize) -> u32 {
        let mut val = 0u32;
        for i in 0..count {
            val |= self.read_bit() << i;
        }
        val
    }
}

fn decompress_bcfz(raw: &[u8], reversed_order: bool) -> Result<Vec<u8>, String> {
    if raw.len() < 8 {
        return Err("Truncated BCFZ header".to_string());
    }
    let expected = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
    if expected > 256 * 1024 * 1024 {
        return Err("BCFZ uncompressed size exceeds safety limit".to_string());
    }
    let mut reader = BitReader::new(&raw[8..]);
    let mut out = Vec::with_capacity(expected.min(1024 * 1024));
    while !reader.eof() && (expected == 0 || out.len() < expected) {
        if reader.read_bit() == 0 {
            if reversed_order {
                let lit_count = reader.read_bits_reversed(2) as usize;
                for _ in 0..lit_count {
                    if reader.eof() {
                        break;
                    }
                    out.push(reader.read_bits(8) as u8);
                }
            } else {
                out.push(reader.read_bits(8) as u8);
            }
        } else {
            let ws = reader.read_bits(4) as usize;
            if ws == 0 {
                break;
            }
            let (off, len) = if reversed_order {
                (
                    reader.read_bits_reversed(ws) as usize,
                    reader.read_bits_reversed(ws) as usize,
                )
            } else {
                (reader.read_bits(ws) as usize, reader.read_bits(ws) as usize)
            };
            if off == 0 || off > out.len() {
                break;
            }
            let src = out.len() - off;
            for i in 0..len {
                let b = out[src + i];
                out.push(b);
                if expected > 0 && out.len() >= expected {
                    break;
                }
            }
        }
    }
    if expected > 0 && out.len() > expected {
        out.truncate(expected);
    }
    Ok(out)
}

fn extract_bcfs_file(bcfs: &[u8], target: &str) -> Result<Vec<u8>, String> {
    let sec_sz = 0x1000usize;
    if bcfs.len() < 4 + sec_sz || &bcfs[..4] != b"BCFS" {
        return Err("Invalid BCFS container header".to_string());
    }
    let body = &bcfs[4..];
    let target_l = target.to_ascii_lowercase();
    for sec in 0..(body.len() / sec_sz) {
        let base = sec * sec_sz;
        let etype = u32::from_le_bytes(body[base..base + 4].try_into().unwrap());
        if etype != 2 {
            continue;
        }
        let raw_name = &body[base + 4..base + 132];
        let name_end = raw_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(raw_name.len());
        let name = String::from_utf8_lossy(&raw_name[..name_end])
            .trim()
            .to_ascii_lowercase();
        if !name.ends_with(&target_l) {
            continue;
        }
        let file_size =
            u32::from_le_bytes(body[base + 140..base + 144].try_into().unwrap()) as usize;
        let mut data = Vec::with_capacity(file_size);
        let mut off = base + 148;
        while off + 4 <= base + sec_sz {
            let s_idx = u32::from_le_bytes(body[off..off + 4].try_into().unwrap()) as usize;
            if s_idx == 0 {
                break;
            }
            let s_off = s_idx * sec_sz;
            if s_off >= body.len() {
                break;
            }
            let end = (s_off + sec_sz).min(body.len());
            data.extend_from_slice(&body[s_off..end]);
            if data.len() >= file_size {
                break;
            }
            off += 4;
        }
        if file_size > 0 && data.len() > file_size {
            data.truncate(file_size);
        }
        return Ok(data);
    }
    Err(format!("{} not found inside GPX container", target))
}

fn extract_gpx_gpif(raw: &[u8]) -> Result<Vec<u8>, String> {
    if raw.len() < 4 {
        return Err("Truncated .gpx file".to_string());
    }
    if &raw[..4] == b"BCFS" {
        return extract_bcfs_file(raw, "score.gpif");
    }
    if &raw[..4] == b"BCFZ" {
        for rev in [true, false] {
            if let Ok(bcfs) = decompress_bcfz(raw, rev)
                && bcfs.starts_with(b"BCFS")
                && let Ok(xml) = extract_bcfs_file(&bcfs, "score.gpif")
            {
                return Ok(xml);
            }
        }
        return Err("Failed to decompress BCFZ stream in .gpx file".to_string());
    }
    Err("Unsupported .gpx header magic".to_string())
}

// ---------------------------------------------------------------------------
// Legacy GP3 / GP4 / GP5.00 / GP5.10 binary parser
// ---------------------------------------------------------------------------

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    fn skip(&mut self, n: usize) {
        self.pos = self.pos.saturating_add(n).min(self.data.len());
    }
    fn read(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.data.len() {
            return Err("Unexpected end of Guitar Pro binary file".to_string());
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.read(1)?[0])
    }
    fn i8(&mut self) -> Result<i8, String> {
        Ok(self.u8()? as i8)
    }
    fn i16(&mut self) -> Result<i16, String> {
        let b = self.read(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        let b = self.read(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn decode_str(raw: &[u8]) -> String {
        match std::str::from_utf8(raw) {
            Ok(s) => s.trim().to_string(),
            Err(_) => raw
                .iter()
                .map(|&b| b as char)
                .collect::<String>()
                .trim()
                .to_string(),
        }
    }
    fn byte_size_str(&mut self, max_len: usize) -> Result<String, String> {
        let len = self.u8()? as usize;
        let raw = self.read(max_len)?;
        Ok(Self::decode_str(&raw[..len.min(max_len)]))
    }
    fn int_byte_size_str(&mut self) -> Result<String, String> {
        let total = self.i32()?;
        if total <= 0 {
            return Ok(String::new());
        }
        let raw = self.read(total as usize)?;
        if raw.is_empty() {
            return Ok(String::new());
        }
        let len = raw[0] as usize;
        Ok(Self::decode_str(&raw[1..1 + len.min(raw.len() - 1)]))
    }
    fn int_size_str(&mut self) -> Result<String, String> {
        let len = self.i32()?;
        if len <= 0 {
            return Ok(String::new());
        }
        Ok(Self::decode_str(self.read(len as usize)?))
    }
}

fn parse_gp345(raw: &[u8], source_path: &str) -> Result<TabScore, String> {
    let mut r = BinReader::new(raw);
    let ver_str = r.byte_size_str(30)?;
    let ver = if ver_str.contains("v5.10") {
        (5, 10)
    } else if ver_str.contains("v5.00") || ver_str.contains("v5.") {
        (5, 0)
    } else if ver_str.contains("v4.") {
        (4, 6)
    } else if ver_str.contains("v3.") {
        (3, 0)
    } else {
        return Err(format!(
            "Unsupported Guitar Pro binary version: {:?}",
            ver_str
        ));
    };

    let title = r.int_byte_size_str()?;
    let _subtitle = r.int_byte_size_str()?;
    let artist = r.int_byte_size_str()?;
    let _album = r.int_byte_size_str()?;
    if ver >= (5, 0) {
        let _ = r.int_byte_size_str()?;
        let _ = r.int_byte_size_str()?;
    } else {
        let _ = r.int_byte_size_str()?;
    }
    let _ = r.int_byte_size_str()?;
    let _ = r.int_byte_size_str()?;
    let _ = r.int_byte_size_str()?;
    let notice_count = r.i32()?;
    for _ in 0..notice_count.max(0) {
        let _ = r.int_byte_size_str()?;
    }
    if ver < (5, 0) {
        let _ = r.u8()?;
    }
    if ver >= (4, 0) {
        let _ = r.i32()?;
        for _ in 0..5 {
            let _ = r.i32()?;
            let _ = r.int_size_str()?;
        }
    }
    if ver >= (5, 10) {
        r.skip(19);
    }
    if ver >= (5, 0) {
        for _ in 0..7 {
            let _ = r.i32()?;
        }
        let _ = r.i16()?;
        for _ in 0..10 {
            let _ = r.int_byte_size_str()?;
        }
        let _ = r.int_byte_size_str()?; // tempoName
    }
    let tempo = r.i32()?.max(20) as f64;
    if ver >= (5, 10) {
        r.skip(1);
    }
    let _ = r.i32()?; // key
    if ver >= (4, 0) {
        let _ = r.i8()?; // octave
    }
    for _ in 0..64 {
        let _ = r.i32()?;
        r.skip(8);
    }
    if ver >= (5, 0) {
        r.skip(19 * 2 + 4);
    }

    let measure_count = r.i32()?;
    let track_count = r.i32()?;
    if measure_count <= 0 || track_count <= 0 || measure_count > 5000 || track_count > 64 {
        return Err(format!(
            "Invalid GP measure/track counts ({}, {})",
            measure_count, track_count
        ));
    }
    let mc = measure_count as usize;
    let tc = track_count as usize;

    struct Header {
        time_num: i32,
        time_den: i32,
        rep_start: bool,
        rep_end: i32,
        alt_endings: Vec<i32>,
        section: String,
    }
    let mut headers = Vec::with_capacity(mc);
    let mut cur_num = 4i32;
    let mut cur_den = 4i32;
    for m_idx in 0..mc {
        if ver >= (5, 0) && m_idx > 0 {
            r.skip(1);
        }
        let flags = r.u8()?;
        if flags & 0x01 != 0 {
            cur_num = (r.i8()? as i32).max(1);
        }
        if flags & 0x02 != 0 {
            cur_den = (r.i8()? as i32).max(1);
        }
        let rep_start = flags & 0x04 != 0;
        let rep_end = if flags & 0x08 != 0 {
            let v = r.i8()? as i32;
            (v + if ver >= (5, 0) { 0 } else { 1 }).max(2)
        } else {
            0
        };
        let mut alt_endings = Vec::new();
        let mut section = String::new();
        if ver >= (5, 0) {
            if flags & 0x20 != 0 {
                section = r.int_byte_size_str()?;
                r.skip(4);
            }
            if flags & 0x40 != 0 {
                r.skip(2);
            }
            if flags & 0x10 != 0 {
                let mask = r.u8()?;
                alt_endings = (0..8)
                    .filter(|i| mask & (1 << i) != 0)
                    .map(|i| i + 1)
                    .collect();
            }
            if flags & 0x03 != 0 {
                r.skip(4);
            }
            if flags & 0x10 == 0 {
                r.skip(1);
            }
            r.skip(1);
        } else {
            if flags & 0x10 != 0 {
                let mask = r.u8()?;
                alt_endings = (0..8)
                    .filter(|i| mask & (1 << i) != 0)
                    .map(|i| i + 1)
                    .collect();
            }
            if flags & 0x20 != 0 {
                section = r.int_byte_size_str()?;
                r.skip(4);
            }
            if flags & 0x40 != 0 {
                r.skip(2);
            }
        }
        headers.push(Header {
            time_num: cur_num,
            time_den: cur_den,
            rep_start,
            rep_end,
            alt_endings,
            section,
        });
    }

    struct TrackMeta {
        name: String,
        is_perc: bool,
        is_fretted: bool,
        str_count: usize,
        tuning: Vec<i32>,
    }
    let mut tracks_meta = Vec::with_capacity(tc);
    for t_idx in 0..tc {
        if ver >= (5, 10) {
            if t_idx == 0 {
                r.skip(1);
            }
        } else if ver >= (5, 0) {
            r.skip(1);
        }
        let t_flags = r.u8()?;
        let t_name = r.byte_size_str(40)?;
        let str_count = (r.i32()?.clamp(0, 12)) as usize;
        let mut raw_tunings = Vec::with_capacity(7);
        for _ in 0..7 {
            raw_tunings.push(r.i32()?);
        }
        let _port = r.i32()?;
        let channel = r.i32()?;
        let _fx = r.i32()?;
        let _frets = r.i32()?;
        let _capo = r.i32()?;
        r.skip(4);
        if ver >= (5, 0) {
            r.skip(if ver >= (5, 10) { 45 } else { 44 });
            if ver >= (5, 10) {
                r.skip(4);
                let _ = r.int_byte_size_str()?;
                let _ = r.int_byte_size_str()?;
            }
        }
        let is_perc = (t_flags & 0x01 != 0) || channel == 10;
        let is_fretted = !is_perc && str_count > 0;
        let tuning = if is_fretted {
            raw_tunings[..str_count.min(raw_tunings.len())].to_vec()
        } else {
            Vec::new()
        };
        tracks_meta.push(TrackMeta {
            name: if t_name.is_empty() {
                format!("Part {}", t_idx + 1)
            } else {
                t_name
            },
            is_perc,
            is_fretted,
            str_count,
            tuning,
        });
    }
    if ver >= (5, 0) {
        r.skip(if ver >= (5, 10) { 1 } else { 2 });
    }

    let read_note_fx = |r: &mut BinReader<'_>| -> Result<(bool, bool, bool, bool, bool), String> {
        let f1 = r.u8()?;
        let f2 = if ver >= (4, 0) { r.u8()? } else { 0 };
        let mut bend = false;
        let mut slide = false;
        let hopo = f1 & 0x02 != 0;
        let palm_mute = f2 & 0x02 != 0;
        let vibrato = f2 & 0x40 != 0;
        if f1 & 0x01 != 0 {
            bend = true;
            r.skip(1);
            let _ = r.i32()?;
            let n_pts = r.i32()?.max(0) as usize;
            r.skip(n_pts * 9);
        }
        if f1 & 0x10 != 0 {
            r.skip(if ver >= (5, 0) { 5 } else { 4 });
        }
        if f2 & 0x04 != 0 {
            r.skip(1);
        }
        if f2 & 0x08 != 0 {
            slide = true;
            r.skip(1);
        }
        if f2 & 0x10 != 0 {
            let ht = r.u8()?;
            if ver >= (5, 0) && ht == 2 {
                r.skip(3);
            } else if ver >= (5, 0) && ht == 3 {
                r.skip(1);
            }
        }
        if f2 & 0x20 != 0 {
            r.skip(2);
        }
        Ok((hopo, slide, vibrato, bend, palm_mute))
    };

    let read_beat_fx = |r: &mut BinReader<'_>| -> Result<(), String> {
        let f1 = r.u8()?;
        let f2 = if ver >= (4, 0) { r.u8()? } else { 0 };
        if f1 & 0x20 != 0 {
            r.skip(if ver >= (4, 0) { 1 } else { 4 });
        }
        if f2 & 0x04 != 0 {
            r.skip(1);
            let _ = r.i32()?;
            let n_pts = r.i32()?.max(0) as usize;
            r.skip(n_pts * 9);
        }
        if f1 & 0x40 != 0 {
            r.skip(2);
        }
        if f2 & 0x02 != 0 {
            r.skip(1);
        }
        Ok(())
    };

    let read_mix_table = |r: &mut BinReader<'_>| -> Result<Option<f64>, String> {
        let _ = r.i8()?;
        if ver >= (5, 0) {
            r.skip(16);
        }
        let vals = [r.i8()?, r.i8()?, r.i8()?, r.i8()?, r.i8()?, r.i8()?];
        if ver >= (5, 0) {
            let _ = r.int_byte_size_str()?;
        }
        let new_tempo = r.i32()?;
        for v in vals {
            if v >= 0 {
                let _ = r.i8()?;
            }
        }
        if new_tempo >= 0 {
            let _ = r.i8()?;
            if ver >= (5, 10) {
                r.skip(1);
            }
        }
        if ver >= (4, 0) {
            r.skip(1);
        }
        if ver >= (5, 0) {
            r.skip(1);
            if ver >= (5, 10) {
                let _ = r.int_byte_size_str()?;
                let _ = r.int_byte_size_str()?;
            }
        }
        Ok(if new_tempo > 0 {
            Some(new_tempo as f64)
        } else {
            None
        })
    };

    let mut part_measures: Vec<Vec<TabMeasure>> = vec![Vec::with_capacity(mc); tc];
    let mut cur_tempo = tempo;
    let voices = if ver >= (5, 0) { 2 } else { 1 };

    for (m_idx, hm) in headers.iter().enumerate().take(mc) {
        let mut bar_tempo = cur_tempo;
        let mut tempo_changes = Vec::new();
        let bar_quarters = (hm.time_num as f64 * (4.0 / hm.time_den as f64)).max(0.25);

        for t_idx in 0..tc {
            let tm = &tracks_meta[t_idx];
            let mut beats_v0 = Vec::new();
            for v_idx in 0..voices {
                let beat_count = r.i32()?.max(0) as usize;
                let mut raw_beats = Vec::new();
                let mut total_q = 0.0;
                for _ in 0..beat_count {
                    let b_flags = r.u8()?;
                    let status = if b_flags & 0x40 != 0 { r.u8()? } else { 1 };
                    let dur_exp = r.i8()? as i32;
                    let mut dur_q = 4.0 / 2.0f64.powi(dur_exp + 2);
                    if b_flags & 0x01 != 0 {
                        dur_q *= 1.5;
                    }
                    if b_flags & 0x20 != 0 {
                        let tup_n = r.i32()?;
                        dur_q *= match tup_n {
                            3 => 2.0 / 3.0,
                            5 => 4.0 / 5.0,
                            6 => 4.0 / 6.0,
                            7 => 4.0 / 7.0,
                            9..=13 => 8.0 / tup_n as f64,
                            _ => 1.0,
                        };
                    }
                    if b_flags & 0x02 != 0 {
                        if ver >= (5, 0) {
                            r.skip(17);
                            let _ = r.byte_size_str(21)?;
                            r.skip(2 + 4 + 7 * 4 + 1 + 5 * 3 + 7 + 1 + 7 + 1);
                        } else {
                            return Err(
                                "GP3/4 chord diagrams not supported in legacy parser".to_string()
                            );
                        }
                    }
                    let b_text = if b_flags & 0x04 != 0 {
                        r.int_byte_size_str()?
                    } else {
                        String::new()
                    };
                    if b_flags & 0x08 != 0 {
                        read_beat_fx(&mut r)?;
                    }
                    if b_flags & 0x10 != 0
                        && let Some(nt) = read_mix_table(&mut r)?
                    {
                        if total_q <= 1e-4 {
                            bar_tempo = nt;
                            cur_tempo = nt;
                        } else {
                            tempo_changes.push((total_q, nt));
                            cur_tempo = nt;
                        }
                    }
                    let str_mask = r.u8()?;
                    let mut notes_list = Vec::new();
                    let mut beat_pm = false;
                    for s_bit in 0..7usize {
                        if str_mask & (1 << (6 - s_bit)) == 0 {
                            continue;
                        }
                        let n_flags = r.u8()?;
                        let n_type = if n_flags & 0x20 != 0 { r.u8()? } else { 1 };
                        if ver < (5, 0) && n_flags & 0x01 != 0 {
                            r.skip(2);
                        }
                        if n_flags & 0x10 != 0 {
                            r.skip(1);
                        }
                        let fret = if n_flags & 0x20 != 0 {
                            r.i8()? as i32
                        } else {
                            0
                        };
                        if n_flags & 0x80 != 0 {
                            r.skip(2);
                        }
                        if ver >= (5, 0) && n_flags & 0x01 != 0 {
                            r.skip(8);
                        }
                        if ver >= (5, 0) {
                            r.skip(1);
                        }
                        let (hopo, slide, vibrato, bend, pm) = if n_flags & 0x08 != 0 {
                            read_note_fx(&mut r)?
                        } else {
                            (false, false, false, false, false)
                        };
                        if pm {
                            beat_pm = true;
                        }
                        if status == 0 || status == 2 {
                            continue;
                        }
                        if tm.is_fretted && s_bit >= tm.str_count {
                            continue;
                        }
                        let midi = if tm.is_fretted && s_bit < tm.tuning.len() {
                            tm.tuning[s_bit] + fret
                        } else {
                            fret
                        };
                        let label = if tm.is_perc {
                            drum_label(Some(midi))
                        } else if !tm.is_fretted {
                            midi_to_note_name(midi, true)
                        } else {
                            String::new()
                        };
                        notes_list.push(TabNote {
                            string: if tm.is_fretted { s_bit } else { 0 },
                            fret: Some(fret.max(0)),
                            midi: Some(midi),
                            label,
                            tied: n_type == 2,
                            dead: n_type == 3,
                            ghost: n_flags & 0x04 != 0,
                            hopo: if hopo { "h".to_string() } else { String::new() },
                            slide,
                            vibrato,
                            bend,
                            palm_mute: pm,
                            retune_status: RetuneNoteStatus::Normal,
                        });
                    }
                    if ver >= (5, 0) {
                        let flags2 = r.i16()?;
                        if flags2 & 0x0800 != 0 {
                            r.skip(1);
                        }
                    }
                    if v_idx == 0 {
                        let is_rest = status == 2 || notes_list.is_empty();
                        raw_beats.push((dur_q, is_rest, notes_list, beat_pm, b_text));
                        total_q += dur_q;
                    }
                }
                if v_idx == 0 {
                    let norm_q = if raw_beats.is_empty() {
                        bar_quarters
                    } else {
                        bar_quarters.max(total_q)
                    };
                    let mut cq = 0.0;
                    for (dq, is_rest, nl, bpm_flag, bt) in raw_beats {
                        beats_v0.push(TabBeat {
                            start_frac: (cq / norm_q).min(0.999),
                            dur_quarters: dq,
                            rest: is_rest,
                            notes: nl,
                            palm_mute: bpm_flag,
                            text: bt,
                        });
                        cq += dq;
                    }
                }
            }
            if ver >= (5, 0) && r.remaining() > 0 {
                r.skip(1);
            }
            part_measures[t_idx].push(TabMeasure {
                index: m_idx,
                bar_number: m_idx as i32 + 1,
                time_num: hm.time_num,
                time_den: hm.time_den,
                tempo_bpm: bar_tempo,
                tempo_changes: tempo_changes
                    .iter()
                    .map(|&(q, t)| ((q / bar_quarters).min(0.999), t))
                    .collect(),
                repeat_start: hm.rep_start,
                repeat_end: hm.rep_end,
                alt_endings: hm.alt_endings.clone(),
                section: hm.section.clone(),
                beats: beats_v0,
            });
        }
    }

    let parts = tracks_meta
        .into_iter()
        .enumerate()
        .zip(part_measures)
        .map(|((idx, tm), measures)| TabPart {
            index: idx,
            name: tm.name,
            is_percussion: tm.is_perc,
            is_fretted: tm.is_fretted,
            string_count: tm.str_count,
            tuning_labels: tm
                .tuning
                .iter()
                .map(|&m| midi_to_note_name(m, false))
                .collect(),
            tuning_midi: tm.tuning,
            measures,
        })
        .collect();

    Ok(TabScore {
        title,
        artist,
        parts,
        bar_count: mc,
        source_path: source_path.to_string(),
    })
}

pub fn parse_tab_file(path: &Path) -> Result<TabScore, String> {
    if !path.is_file() {
        return Err(format!("Tab file not found: {}", path.display()));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    let src_s = path.to_string_lossy().to_string();
    match ext.as_str() {
        "gp" => {
            let mut zf = ZipArchive::new(Cursor::new(raw))
                .map_err(|e| format!("Invalid .gp ZIP archive: {}", e))?;
            let name = (0..zf.len())
                .filter_map(|i| zf.by_index(i).ok().map(|f| f.name().to_string()))
                .find(|n| n.to_ascii_lowercase().ends_with("score.gpif"))
                .ok_or_else(|| "score.gpif not found inside .gp archive".to_string())?;
            let mut xml_bytes = Vec::new();
            zf.by_name(&name)
                .map_err(|e| e.to_string())?
                .read_to_end(&mut xml_bytes)
                .map_err(|e| e.to_string())?;
            parse_gpif_xml(&xml_bytes, &src_s)
        }
        "gpx" => {
            let xml_bytes = extract_gpx_gpif(&raw)?;
            parse_gpif_xml(&xml_bytes, &src_s)
        }
        "gp3" | "gp4" | "gp5" => parse_gp345(&raw, &src_s),
        _ => Err(format!("Unsupported tab extension: .{}", ext)),
    }
}

// ---------------------------------------------------------------------------
// Playback traversal & Sync Anchor timing engine
// ---------------------------------------------------------------------------

fn measure_duration_sec(m: &TabMeasure) -> (f64, f64) {
    let beat_q = (m.time_num as f64 * (4.0 / m.time_den.max(1) as f64)).max(0.25);
    let bpm = m.tempo_bpm.max(1.0);
    if m.tempo_changes.is_empty() {
        return (beat_q, beat_q * (60.0 / bpm));
    }
    let mut pts = vec![(0.0, bpm)];
    let mut rest: Vec<(f64, f64)> = m
        .tempo_changes
        .iter()
        .map(|&(f, b)| (f.clamp(0.0, 1.0), b.max(1.0)))
        .collect();
    rest.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.extend(rest);
    let mut dur = 0.0;
    for i in 0..pts.len() {
        let (f0, b0) = pts[i];
        let f1 = if i + 1 < pts.len() { pts[i + 1].0 } else { 1.0 };
        if f1 > f0 {
            dur += beat_q * (f1 - f0) * (60.0 / b0);
        }
    }
    (beat_q, dur.max(0.05))
}

pub fn build_playback_slots(score: &TabScore) -> Vec<PlaybackSlot> {
    let Some(first_part) = score.parts.first() else {
        return Vec::new();
    };
    let measures = &first_part.measures;
    let n = measures.len();
    if n == 0 {
        return Vec::new();
    }
    let cap = (n * 8).max(64);
    let mut slots = Vec::new();
    let mut idx = 0usize;
    let mut rep_start = 0usize;
    let mut pass_num = 1i32;
    let mut in_repeat = false;
    let mut last_rep_end: Option<usize> = None;
    let mut end_rem: HashMap<usize, i32> = HashMap::new();

    while idx < n && slots.len() < cap {
        let m = &measures[idx];
        if in_repeat && last_rep_end.map(|lr| idx > lr).unwrap_or(false) && m.alt_endings.is_empty()
        {
            pass_num = 1;
            in_repeat = false;
            last_rep_end = None;
            rep_start = idx;
        }
        if m.repeat_start && !in_repeat {
            rep_start = idx;
            pass_num = 1;
            in_repeat = true;
        }
        if !m.alt_endings.is_empty() && !m.alt_endings.contains(&pass_num) {
            idx += 1;
            continue;
        }
        let (beat_q, dur_s) = measure_duration_sec(m);
        slots.push(PlaybackSlot {
            slot_idx: slots.len(),
            measure_idx: idx,
            bar_number: m.bar_number,
            pass_num,
            beat_quarters: beat_q,
            nominal_duration: dur_s,
            start_time: 0.0,
            end_time: 0.0,
        });
        if m.repeat_end >= 2 {
            let rem = *end_rem.get(&idx).unwrap_or(&(m.repeat_end - 1));
            if rem > 0 {
                end_rem.insert(idx, rem - 1);
                last_rep_end = Some(idx);
                pass_num += 1;
                idx = rep_start;
                in_repeat = true;
                continue;
            } else {
                end_rem.remove(&idx);
                pass_num = 1;
                in_repeat = false;
                last_rep_end = None;
                rep_start = idx + 1;
            }
        }
        idx += 1;
    }
    compute_slot_timings(&slots, &[], 0.0)
}

pub fn compute_slot_timings(
    slots: &[PlaybackSlot],
    sync_anchors: &[SyncAnchor],
    offset: f64,
) -> Vec<PlaybackSlot> {
    if slots.is_empty() {
        return Vec::new();
    }
    let mut raw_t = Vec::with_capacity(slots.len() + 1);
    raw_t.push(0.0);
    let mut acc = 0.0;
    for s in slots {
        acc += s.nominal_duration.max(0.01);
        raw_t.push(acc);
    }

    let mut anchor_map: HashMap<usize, f64> = HashMap::new();
    for a in sync_anchors {
        if !a.time.is_finite() {
            continue;
        }
        let matched = slots
            .iter()
            .find(|s| s.bar_number == a.bar && s.pass_num == a.pass)
            .or_else(|| slots.iter().find(|s| s.bar_number == a.bar))
            .map(|s| s.slot_idx);
        if let Some(si) = matched {
            anchor_map.insert(si, a.time);
        }
    }
    let mut anchors: Vec<(usize, f64)> = anchor_map.into_iter().collect();
    anchors.sort_by_key(|p| p.0);

    let n = slots.len();
    let mut base_t = vec![0.0; n + 1];
    if anchors.is_empty() {
        base_t = raw_t;
    } else {
        let (s0, t0) = anchors[0];
        for i in 0..=s0 {
            base_t[i] = t0 - (raw_t[s0] - raw_t[i]);
        }
        for k in 0..anchors.len() - 1 {
            let (sa, ta) = anchors[k];
            let (sb, tb) = anchors[k + 1];
            let raw_span = (raw_t[sb] - raw_t[sa]).max(1e-6);
            let scale = (tb - ta) / raw_span;
            for i in sa..=sb {
                base_t[i] = ta + (raw_t[i] - raw_t[sa]) * scale;
            }
        }
        let (sl, tl) = *anchors.last().unwrap();
        for i in sl..=n {
            base_t[i] = tl + (raw_t[i] - raw_t[sl]);
        }
    }

    slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let st = base_t[i] + offset;
            let et = (st + 0.01).max(base_t[i + 1] + offset);
            let mut c = s.clone();
            c.start_time = st;
            c.end_time = et;
            c
        })
        .collect()
}

pub fn locate_time(slots: &[PlaybackSlot], t: f64) -> (usize, f64) {
    if slots.is_empty() {
        return (0, 0.0);
    }
    if t <= slots[0].start_time {
        return (0, 0.0);
    }
    if t >= slots.last().unwrap().end_time {
        return (slots.len() - 1, 1.0);
    }
    let idx = slots
        .partition_point(|s| s.start_time <= t)
        .saturating_sub(1)
        .min(slots.len() - 1);
    let s = &slots[idx];
    let span = (s.end_time - s.start_time).max(1e-6);
    let frac = ((t - s.start_time) / span).clamp(0.0, 1.0);
    (idx, frac)
}

pub fn pick_slot_for_measure(
    slots: &[PlaybackSlot],
    measure_idx: usize,
    current_time: f64,
) -> Option<&PlaybackSlot> {
    let mut best: Option<&PlaybackSlot> = None;
    let mut best_dist = f64::INFINITY;
    for s in slots {
        if s.measure_idx != measure_idx {
            continue;
        }
        let d = (s.start_time - current_time).abs();
        if d < best_dist {
            best_dist = d;
            best = Some(s);
        }
    }
    best
}

/// Synthesizes an empty 4/4 [`TabScore`] covering `duration_s` at `bpm` so songs without
/// a local Guitar Pro file still support tab playhead dragging and loop picking.
pub fn build_empty_tab_score(
    title: &str,
    duration_s: f64,
    bpm: f64,
    default_inst: &str,
) -> TabScore {
    let eff_bpm = if bpm.is_finite() && bpm > 0.0 {
        bpm.clamp(40.0, 240.0)
    } else {
        120.0
    };
    let bar_dur = 4.0 * 60.0 / eff_bpm;
    let bar_count = (duration_s.max(bar_dur) / bar_dur)
        .ceil()
        .clamp(1.0, 2000.0) as usize;
    let measures: Vec<TabMeasure> = (0..bar_count)
        .map(|i| TabMeasure {
            index: i,
            bar_number: (i + 1) as i32,
            time_num: 4,
            time_den: 4,
            tempo_bpm: eff_bpm,
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats: Vec::new(),
        })
        .collect();
    let (name, string_count, tuning_midi, tuning_labels) =
        if default_inst.eq_ignore_ascii_case("bass") {
            (
                "Bass".to_string(),
                4,
                vec![43, 38, 33, 28],
                vec![
                    "G".to_string(),
                    "D".to_string(),
                    "A".to_string(),
                    "E".to_string(),
                ],
            )
        } else {
            (
                "Guitar".to_string(),
                6,
                vec![64, 59, 55, 50, 45, 40],
                vec![
                    "E".to_string(),
                    "B".to_string(),
                    "G".to_string(),
                    "D".to_string(),
                    "A".to_string(),
                    "E".to_string(),
                ],
            )
        };
    let part = TabPart {
        index: 0,
        name,
        is_percussion: false,
        is_fretted: true,
        string_count,
        tuning_midi,
        tuning_labels,
        measures,
    };
    TabScore {
        title: title.to_string(),
        artist: String::new(),
        parts: vec![part],
        bar_count,
        source_path: String::new(),
    }
}

#[cfg(test)]
mod tests {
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
}
