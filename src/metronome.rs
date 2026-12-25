use crate::gp_parser::{PlaybackSlot, TabScore};
use crate::mpv::MpvPlayer;
use crate::rec_audio::{make_stick_click, SR};
use crate::rec_engine::LiveMixParams;
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

const METRO_CHUNK_FRAMES: usize = 480; // 10 ms at 48 kHz
const LOOKAHEAD_S: f64 = 0.020; // matches pw-cat --latency=20ms

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatEvent {
    pub time_s: f64,
    pub accent: bool,
}

fn beats_per_bar(time_num: i32, time_den: i32, beat_quarters: f64) -> usize {
    if time_den == 8 {
        if time_num >= 6 && time_num % 3 == 0 {
            (time_num / 3).max(1) as usize
        } else {
            time_num.max(1) as usize
        }
    } else if time_den == 4 || time_den == 2 {
        time_num.max(1) as usize
    } else {
        beat_quarters.round().max(1.0) as usize
    }
}

pub fn build_beat_schedule(
    tab_score: Option<&TabScore>,
    tab_slots: &[PlaybackSlot],
    part_idx: usize,
    fallback_bpm: f64,
    duration_s: f64,
) -> Vec<BeatEvent> {
    if let Some(score) = tab_score {
        if !tab_slots.is_empty() {
            let part = score.parts.get(part_idx).or_else(|| score.parts.first());
            let mut beats = Vec::with_capacity(tab_slots.len() * 4);

            // Extrapolate intro beats backward before bar 1 if bar 1 starts after 0.05s
            let first = &tab_slots[0];
            if first.start_time > 0.05 {
                let first_dur = (first.end_time - first.start_time).max(0.1);
                let (tn, td) = part
                    .and_then(|p| p.measures.get(first.measure_idx))
                    .map(|m| (m.time_num, m.time_den))
                    .unwrap_or((4, 4));
                let bpb = beats_per_bar(tn, td, first.beat_quarters);
                let beat_s = first_dur / bpb as f64;
                if beat_s >= 0.15 {
                    let mut intro = Vec::new();
                    let mut k: usize = 1;
                    loop {
                        let t = first.start_time - k as f64 * beat_s;
                        if t < -0.001 {
                            break;
                        }
                        let accent = k % bpb == 0;
                        intro.push(BeatEvent {
                            time_s: t.max(0.0),
                            accent,
                        });
                        k += 1;
                    }
                    intro.reverse();
                    beats.extend(intro);
                }
            }

            for slot in tab_slots {
                let dur = slot.end_time - slot.start_time;
                if dur <= 0.05 {
                    continue;
                }
                let (tn, td) = part
                    .and_then(|p| p.measures.get(slot.measure_idx))
                    .map(|m| (m.time_num, m.time_den))
                    .unwrap_or((4, 4));
                let bpb = beats_per_bar(tn, td, slot.beat_quarters);
                let step = dur / bpb as f64;
                for b in 0..bpb {
                    beats.push(BeatEvent {
                        time_s: slot.start_time + b as f64 * step,
                        accent: b == 0,
                    });
                }
            }
            beats.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
            return beats;
        }
    }

    let bpm = fallback_bpm.clamp(40.0, 240.0);
    let beat_s = 60.0 / bpm;
    let total = duration_s.max(60.0);
    let mut beats = Vec::new();
    let mut k = 0usize;
    loop {
        let t = k as f64 * beat_s;
        if t > total {
            break;
        }
        beats.push(BeatEvent {
            time_s: t,
            accent: k % 4 == 0,
        });
        k += 1;
    }
    beats
}

struct MetroState {
    enabled: bool,
    beats: Arc<Vec<BeatEvent>>,
    active_running: bool,
    stop_flag: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct PlayMetronome {
    player: MpvPlayer,
    live: LiveMixParams,
    state: Arc<Mutex<MetroState>>,
}

fn terminate_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl PlayMetronome {
    pub fn new(player: MpvPlayer, live: LiveMixParams) -> Self {
        Self {
            player,
            live,
            state: Arc::new(Mutex::new(MetroState {
                enabled: false,
                beats: Arc::new(Vec::new()),
                active_running: false,
                stop_flag: Arc::new(AtomicBool::new(false)),
            })),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut st = self.state.lock().unwrap();
        st.enabled = enabled;
        if !enabled {
            st.stop_flag.store(true, Ordering::Release);
            st.active_running = false;
        }
    }

    pub fn set_beats(&self, beats: Vec<BeatEvent>) {
        if let Ok(mut st) = self.state.lock() {
            st.beats = Arc::new(beats);
        }
    }

    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap();
        st.stop_flag.store(true, Ordering::Release);
        st.active_running = false;
    }

    pub fn sync_playback(&self, mpv_playing: bool, record_busy: bool) {
        let stop_flag = {
            let mut st = self.state.lock().unwrap();
            let want = st.enabled && mpv_playing && !record_busy;
            if !want {
                if st.active_running {
                    st.stop_flag.store(true, Ordering::Release);
                    st.active_running = false;
                }
                return;
            }
            if st.active_running {
                return;
            }
            let sf = Arc::new(AtomicBool::new(false));
            st.stop_flag = sf.clone();
            st.active_running = true;
            sf
        };

        let player = self.player.clone();
        let live = self.live.clone();
        let state_ref = self.state.clone();

        thread::spawn(move || {
            let node = format!("bias_guide_metro_{}", std::process::id());
            let mut proc = match Command::new("pw-cat")
                .args([
                    "--playback",
                    "--raw",
                    "--format=f32",
                    &format!("--rate={}", SR),
                    "--channels=2",
                    "--latency=20ms",
                    "-P",
                    &format!("node.name={}", node),
                    "-",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(c) => c,
                Err(_) => {
                    clear_metro_running(&state_ref, &stop_flag);
                    return;
                }
            };

            let mut stdin = proc.stdin.take();
            let hi_click = make_stick_click(true, 0.68);
            let lo_click = make_stick_click(false, 0.58);
            let mut voices: Vec<(bool, isize)> = Vec::new(); // (is_hi, sample_offset_neg_if_pending)
            let mut prev_pos: Option<f64> = None;
            let mut byte_buf = Vec::with_capacity(METRO_CHUNK_FRAMES * 8);
            let chunk_s = METRO_CHUNK_FRAMES as f64 / SR as f64;

            while !stop_flag.load(Ordering::Acquire) {
                let snap = player.snapshot();
                if !snap.playing {
                    break;
                }
                let audio_now = match snap.pos_mono {
                    Some(m) => snap.pos + m.elapsed().as_secs_f64().clamp(0.0, 0.25),
                    None => snap.pos,
                };
                let cur_pos = audio_now + LOOKAHEAD_S;

                let beats = {
                    let st = state_ref.lock().unwrap();
                    if !st.enabled {
                        break;
                    }
                    st.beats.clone()
                };

                let jumped = match prev_pos {
                    None => true,
                    Some(p) => cur_pos < p - 0.005 || cur_pos - p > 0.35,
                };
                if jumped {
                    voices.clear();
                    let lo_idx = beats.partition_point(|b| b.time_s < cur_pos - 0.012);
                    if let Some(b) = beats.get(lo_idx) {
                        if b.time_s <= cur_pos + 0.008 {
                            voices.push((b.accent, 0));
                        }
                    }
                } else if let Some(prev) = prev_pos {
                    let mut idx = beats.partition_point(|b| b.time_s < prev);
                    while idx < beats.len() && beats[idx].time_s < cur_pos {
                        let b = &beats[idx];
                        let span = (cur_pos - prev).max(chunk_s);
                        let frac = ((b.time_s - prev) / span).clamp(0.0, 1.0);
                        let start_off = (frac * METRO_CHUNK_FRAMES as f64)
                            .round()
                            .clamp(0.0, (METRO_CHUNK_FRAMES - 1) as f64)
                            as isize;
                        voices.push((b.accent, -start_off));
                        idx += 1;
                    }
                }
                prev_pos = Some(cur_pos);

                let click_gain = live.effective_click_gain();
                byte_buf.clear();
                for _frame in 0..METRO_CHUNK_FRAMES {
                    let mut sum = 0.0f32;
                    for (is_hi, pos) in &mut voices {
                        if *pos >= 0 {
                            let clk = if *is_hi { &hi_click } else { &lo_click };
                            if (*pos as usize) < clk.len() {
                                sum += clk[*pos as usize] * click_gain;
                            }
                        }
                        *pos += 1;
                    }
                    let v = sum.clamp(-0.98, 0.98);
                    let bytes = v.to_le_bytes();
                    byte_buf.extend_from_slice(&bytes);
                    byte_buf.extend_from_slice(&bytes);
                }
                voices.retain(|(is_hi, pos)| {
                    let len = if *is_hi { hi_click.len() } else { lo_click.len() } as isize;
                    *pos < len
                });

                if let Some(ref mut s) = stdin {
                    if s.write_all(&byte_buf).is_err() {
                        break;
                    }
                } else {
                    break;
                }
            }

            drop(stdin);
            terminate_child(&mut proc);
            clear_metro_running(&state_ref, &stop_flag);
        });
    }
}

fn clear_metro_running(state: &Arc<Mutex<MetroState>>, sf: &Arc<AtomicBool>) {
    let mut st = state.lock().unwrap();
    if Arc::ptr_eq(&st.stop_flag, sf) {
        st.active_running = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gp_parser::{TabMeasure, TabPart};

    #[test]
    fn test_fallback_bpm_schedule() {
        let beats = build_beat_schedule(None, &[], 0, 120.0, 5.0);
        assert!(beats.len() >= 10);
        assert!((beats[0].time_s - 0.0).abs() < 1e-6);
        assert!(beats[0].accent);
        assert!((beats[1].time_s - 0.5).abs() < 1e-6);
        assert!(!beats[1].accent);
        assert!((beats[4].time_s - 2.0).abs() < 1e-6);
        assert!(beats[4].accent);
    }

    #[test]
    fn test_tab_beat_schedule_with_mixed_meter_and_intro() {
        let mk_measure = |idx, num, den| TabMeasure {
            index: idx,
            bar_number: (idx + 1) as i32,
            time_num: num,
            time_den: den,
            tempo_bpm: 120.0,
            tempo_changes: vec![],
            repeat_start: false,
            repeat_end: 0,
            alt_endings: vec![],
            section: String::new(),
            beats: vec![],
        };
        let score = TabScore {
            title: "Test".to_string(),
            artist: "Test".to_string(),
            bar_count: 2,
            source_path: String::new(),
            parts: vec![TabPart {
                index: 0,
                name: "Bass".to_string(),
                is_percussion: false,
                is_fretted: true,
                string_count: 4,
                tuning_midi: vec![43, 38, 33, 28],
                tuning_labels: vec!["G".into(), "D".into(), "A".into(), "E".into()],
                measures: vec![mk_measure(0, 4, 4), mk_measure(1, 7, 8)],
            }],
        };
        let slots = vec![
            PlaybackSlot {
                slot_idx: 0,
                measure_idx: 0,
                bar_number: 1,
                pass_num: 1,
                beat_quarters: 4.0,
                nominal_duration: 2.0,
                start_time: 2.0,
                end_time: 4.0,
            },
            PlaybackSlot {
                slot_idx: 1,
                measure_idx: 1,
                bar_number: 2,
                pass_num: 1,
                beat_quarters: 3.5,
                nominal_duration: 1.75,
                start_time: 4.0,
                end_time: 5.75,
            },
        ];
        let beats = build_beat_schedule(Some(&score), &slots, 0, 120.0, 10.0);
        // Intro (4 beats from 0.0..2.0) + Bar 1 (4 beats) + Bar 2 (7 beats) = 15 beats
        assert_eq!(beats.len(), 15);
        assert!(beats[0].accent && (beats[0].time_s - 0.0).abs() < 1e-6);
        assert!(beats[4].accent && (beats[4].time_s - 2.0).abs() < 1e-6);
        assert!(beats[8].accent && (beats[8].time_s - 4.0).abs() < 1e-6);
        assert!(!beats[9].accent && (beats[9].time_s - 4.25).abs() < 1e-6);
    }
}
