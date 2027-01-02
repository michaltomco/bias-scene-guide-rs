use super::layout::{
    BeatSpan, FNV_OFFSET, PAD_X, TUNING_GUTTER, bar_x_span, cell_beat_span_x, cell_metric_beats,
    clamped_playhead_x, group_overlapping_beats, hopo_arc_endpoints, playhead_x,
};
use super::*;
use crate::gp_parser::{self, RetuneNoteStatus};
use std::time::Instant;

pub(crate) fn with_gtk_thread<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    use std::sync::{OnceLock, mpsc};
    type Job = Box<dyn FnOnce() + Send>;
    static TX: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("gtk-test".to_string())
            .spawn(move || {
                gtk4::init().unwrap();
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .expect("spawn gtk test thread");
        tx
    });
    let (done_tx, done_rx) = mpsc::channel();
    tx.send(Box::new(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let _ = done_tx.send(res);
    }))
    .expect("send gtk test job");
    match done_rx.recv().expect("recv gtk test result") {
        Ok(v) => v,
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

fn make_dense_mixed_meter_score() -> (TabPart, TabTimingMap) {
    use crate::gp_parser::{TabBeat, TabMeasure, TabNote, TabScore};

    let meters = [(4i32, 4i32), (7, 4), (5, 8), (6, 8)];
    let measures: Vec<TabMeasure> = (0usize..60)
        .map(|idx| {
            let bar_number = (idx + 1) as i32;
            let (time_num, time_den) = match bar_number {
                50 => (4, 4),
                52 => (7, 4),
                53 => (5, 8),
                _ => meters[idx % meters.len()],
            };
            let beat_count = (time_num as usize).max(1);
            let beat_quarters = (4.0 / time_den as f64).max(0.25);
            let beats = (0..beat_count)
                .map(|b| TabBeat {
                    start_frac: b as f64 / beat_count as f64,
                    dur_quarters: beat_quarters,
                    rest: false,
                    notes: vec![TabNote {
                        string: b % 4,
                        fret: Some(((idx * 3 + b * 2) % 12) as i32),
                        midi: Some(28 + ((idx + b) % 24) as i32),
                        label: String::new(),
                        tied: false,
                        dead: false,
                        ghost: false,
                        hopo: String::new(),
                        slide: false,
                        vibrato: false,
                        bend: false,
                        palm_mute: false,
                        retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
                    }],
                    palm_mute: false,
                    text: String::new(),
                })
                .collect();
            TabMeasure {
                index: idx,
                bar_number,
                time_num,
                time_den,
                tempo_bpm: 100.0,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: String::new(),
                beats,
            }
        })
        .collect();

    let bass = TabPart {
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
        measures,
    };
    let score = TabScore {
        title: "Synthetic Mixed Meter".to_string(),
        artist: "Maple Test Fixture".to_string(),
        parts: vec![bass.clone()],
        bar_count: 60,
        source_path: String::new(),
    };
    let timing = TabTimingMap::raw(&score).synced(&[], 0.78);
    (bass, timing)
}

#[test]
fn test_mixed_meter_layout_hidpi_cache_and_loop_picking() {
    with_gtk_thread(run_mixed_meter_layout_hidpi_cache_and_loop_picking);
}

fn run_mixed_meter_layout_hidpi_cache_and_loop_picking() {
    let (bass, timing) = make_dense_mixed_meter_score();
    let tc = TabCanvas::new(|_| {}, |_| {});
    tc.set_data(Some(bass), timing, false);
    tc.inner.borrow_mut().ensure_layout(782);

    {
        let st = tc.inner.borrow();
        // Verify constant Playhead velocity (px/sec) across 4/4 (bar 50), 7/4 (bar 52), and 5/8 (bar 53)
        let speed = |bar_num: i32| -> f64 {
            let c = st.cells.iter().find(|c| c.bar_number == bar_num).unwrap();
            c.w / (c.slot_end - c.slot_start)
        };
        let v50 = speed(50);
        let v52 = speed(52);
        let v53 = speed(53);
        assert!((v50 - v52).abs() / v50 < 0.005);
        assert!((v50 - v53).abs() / v50 < 0.005);
        assert!(
            st.rows.len() >= 5,
            "expected at least 5 wrapped rows, got {}",
            st.rows.len()
        );
        for r in &st.rows {
            let rw: f64 = r.iter().map(|c| c.w).sum();
            assert!(rw <= 782.0 - PAD_X * 2.0 - TUNING_GUTTER + 1.5);
        }
    }

    // Verify 2.0x HiDPI row-cache rasterization on the same GTK test thread
    let hsurf = ImageSurface::create(Format::ARgb32, 1600, 680).unwrap();
    hsurf.set_device_scale(2.0, 2.0);
    let hcr = Context::new(&hsurf).unwrap();
    hcr.rectangle(0.0, 0.0, 800.0, 340.0);
    hcr.clip();
    tc.inner.borrow_mut().draw(&hcr, 800, 340);
    let st = tc.inner.borrow();
    let any_row = st.row_cache.values().next().expect("hidpi row cached");
    assert_eq!(any_row.bg.width(), 1600);
    assert_eq!(any_row.bg.device_scale(), (2.0, 2.0));
    assert_eq!(any_row.sig.scale_centi, 200);
    drop(st);

    // Verify bar-pick mode state toggle & cursor
    tc.set_bar_pick_mode(true, Some((10.0, 12.0)));
    assert!(tc.inner.borrow().bar_pick_mode);
    assert_eq!(tc.inner.borrow().pending_pick_range, Some((10.0, 12.0)));
    tc.set_bar_pick_mode(false, None);
    assert!(!tc.inner.borrow().bar_pick_mode);

    // Run all additional GTK4/Cairo TabCanvas Seam #3 tests on this same GTK main thread
    run_sub_bar_beat_hit_testing_mixed_meter();
    run_two_click_loop_picking_and_hover_preview();
    run_multi_loop_repeat_signs_visibility_and_row_sig();
    run_seamless_barline_playhead_and_zero_bar_cache_miss();
}

#[test]
#[ignore]
fn bench_tab_canvas_row_cache_frame_time() {
    with_gtk_thread(run_tab_canvas_row_cache_frame_time_bench);
}

fn run_tab_canvas_row_cache_frame_time_bench() {
    let (bass, timing) = make_dense_mixed_meter_score();
    let tc = TabCanvas::new(|_| {}, |_| {});
    tc.set_data(Some(bass), timing, false);
    tc.inner.borrow_mut().ensure_layout(782);

    let surf = ImageSurface::create(Format::ARgb32, 782, 340).unwrap();
    let cr = Context::new(&surf).unwrap();
    tc.set_state(60.0);
    let scroll_y = {
        let st = tc.inner.borrow();
        let ac = st
            .cells
            .iter()
            .find(|c| Some(c.visual_idx) == st.active_visual_idx)
            .unwrap();
        (ac.y - 36.0).max(0.0)
    };
    let draw_at = |t: f64| {
        tc.set_state(t);
        let _ = cr.save();
        cr.translate(0.0, -scroll_y);
        cr.rectangle(0.0, scroll_y, 782.0, 340.0);
        cr.clip();
        tc.inner
            .borrow_mut()
            .draw(&cr, 782, (scroll_y + 420.0) as i32);
        let _ = cr.restore();
        surf.flush();
    };
    for i in 0..10 {
        draw_at(60.0 + i as f64 / 160.0);
    }
    let mut times = Vec::with_capacity(320);
    for i in 0..320 {
        let t0 = Instant::now();
        draw_at(60.0 + i as f64 / 160.0);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.total_cmp(b));
    let avg = times.iter().sum::<f64>() / times.len() as f64;
    let p95 = times[(times.len() as f64 * 0.95) as usize];
    let p99 = times[(times.len() as f64 * 0.99) as usize];
    let mx = *times.last().unwrap();
    println!(
        "Rust TabCanvas ZERO-ALLOC (per-row cache, dense synthetic rows @ 160 Hz): avg={:.4} ms p95={:.4} ms p99={:.4} ms max={:.4} ms ({:.2}% of 1 core, ~{:.0} FPS)",
        avg,
        p95,
        p99,
        mx,
        avg / 6.25 * 100.0,
        1000.0 / avg
    );
    assert!(avg < 0.25);
}

fn make_mixed_meter_fixture() -> (TabPart, TabTimingMap) {
    use crate::gp_parser::TabMeasure;
    let specs = [
        (0usize, 13i32, 4i32, 4i32, 0.0f64, 2.0f64),
        (1, 14, 7, 4, 2.0, 4.0),
        (2, 15, 5, 8, 4.0, 6.0),
        (3, 16, 6, 8, 6.0, 8.0),
    ];
    let measures = specs
        .iter()
        .map(|&(idx, bar, tn, td, start, end)| TabMeasure {
            index: idx,
            bar_number: bar,
            time_num: tn,
            time_den: td,
            tempo_bpm: (tn as f64 * 4.0 / td as f64) * 60.0 / (end - start),
            tempo_changes: Vec::new(),
            repeat_start: false,
            repeat_end: 0,
            alt_endings: Vec::new(),
            section: String::new(),
            beats: Vec::new(),
        })
        .collect();
    let part = TabPart {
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
        measures,
    };
    let score = gp_parser::TabScore {
        title: String::new(),
        artist: String::new(),
        parts: vec![part.clone()],
        bar_count: specs.len(),
        source_path: String::new(),
    };
    let timing = TabTimingMap::raw(&score);
    (part, timing)
}

fn read_px(surf: &mut ImageSurface, x: i32, y: i32) -> (f64, f64, f64) {
    surf.flush();
    let stride = surf.stride() as usize;
    let data = surf.data().unwrap();
    let off = y as usize * stride + x as usize * 4;
    // ARgb32 little-endian: B, G, R, A
    let b = data[off] as f64 / 255.0;
    let g = data[off + 1] as f64 / 255.0;
    let r = data[off + 2] as f64 / 255.0;
    (r, g, b)
}

fn is_golden(rgb: (f64, f64, f64)) -> bool {
    rgb.0 > 0.75 && rgb.1 > 0.45 && rgb.2 < 0.30
}

fn is_muted_grey(rgb: (f64, f64, f64)) -> bool {
    let diff = (rgb.0 - rgb.1).abs().max((rgb.1 - rgb.2).abs());
    diff < 0.06 && rgb.0 > 0.25 && rgb.0 < 0.75
}

fn render_tc(tc: &TabCanvas, w: i32, h: i32) -> ImageSurface {
    let surf = ImageSurface::create(Format::ARgb32, w * 2, h * 2).unwrap();
    surf.set_device_scale(2.0, 2.0);
    let cr = Context::new(&surf).unwrap();
    cr.rectangle(0.0, 0.0, w as f64, h as f64);
    cr.clip();
    tc.inner.borrow_mut().draw(&cr, w, h);
    surf.flush();
    surf
}

fn run_sub_bar_beat_hit_testing_mixed_meter() {
    let (part, timing) = make_mixed_meter_fixture();
    let tc = TabCanvas::new(|_| {}, |_| {});
    tc.set_data(Some(part), timing, false);
    tc.inner.borrow_mut().ensure_layout(1200);

    let expected = [
        (13, 4usize, 0.0f64, 2.0f64),
        (14, 7, 2.0, 4.0),
        (15, 5, 4.0, 6.0),
        (16, 6, 6.0, 8.0),
    ];
    for (bar, bpb, st_t, en_t) in expected {
        let (cell, nxt) = {
            let st = tc.inner.borrow();
            let pos = st.cells.iter().position(|c| c.bar_number == bar).unwrap();
            (
                st.cells[pos],
                st.cells
                    .get(pos + 1)
                    .copied()
                    .filter(|n| n.row_idx == st.cells[pos].row_idx),
            )
        };
        let (x0, x1) = bar_x_span(false, &cell, nxt.as_ref());
        let cy = cell.staff_y + cell.staff_h * 0.5;
        let beat_dur = (en_t - st_t) / bpb as f64;
        for b in 0..bpb {
            let frac_mid = (b as f64 + 0.5) / bpb as f64;
            let px = (x0 + frac_mid * (x1 - x0)).clamp(cell.x + 1.0, cell.x + cell.w - 1.0);
            let pick = tc.hit_test_beat(px, cy).expect("expected beat pick");
            assert_eq!(pick.bar_number, bar);
            assert_eq!(pick.beat, b + 1);
            assert_eq!(pick.beats_in_bar, bpb);
            assert!((pick.start_t - (st_t + b as f64 * beat_dur)).abs() < 1e-6);
            assert!((pick.end_t - (st_t + (b + 1) as f64 * beat_dur)).abs() < 1e-6);
        }
    }
}

fn run_two_click_loop_picking_and_hover_preview() {
    use crate::metronome::format_default_loop_label;
    let (part, timing) = make_mixed_meter_fixture();
    let grid = timing.beat_grid(8.0);
    let tc = TabCanvas::new(|_| {}, |_| {});
    tc.set_data(Some(part), timing, false);
    tc.inner.borrow_mut().ensure_layout(1200);

    let pick_bar_beat = |bar: i32, beat_1idx: usize| -> BeatPick {
        let (cell, nxt, bpb) = {
            let st = tc.inner.borrow();
            let pos = st.cells.iter().position(|c| c.bar_number == bar).unwrap();
            let c = st.cells[pos];
            let n = st
                .cells
                .get(pos + 1)
                .copied()
                .filter(|x| x.row_idx == c.row_idx);
            let b = cell_metric_beats(st.part.as_deref().unwrap(), &c);
            (c, n, b)
        };
        let (bx0, bx1) = cell_beat_span_x(false, &cell, beat_1idx - 1, bpb, nxt.as_ref());
        let cy = cell.staff_y + cell.staff_h * 0.5;
        tc.hit_test_beat((bx0 + bx1) * 0.5, cy).unwrap()
    };

    let snap_pair = |a: BeatPick, b: BeatPick| -> (f64, f64, String) {
        let lo = a.start_t.min(b.start_t);
        let hi = a.end_t.max(b.end_t);
        let (s, e) = grid.snap_range(lo, hi).unwrap();
        (s.start_s, e.end_s, format_default_loop_label(s, e))
    };

    // 1-beat loop (same beat twice)
    let (s, e, lbl) = snap_pair(pick_bar_beat(13, 2), pick_bar_beat(13, 2));
    assert_eq!(lbl, "Bar 13.2");
    assert!((s - 0.5).abs() < 1e-6 && (e - 1.0).abs() < 1e-6);

    // Sub-bar loop (reversed order)
    let (s, e, lbl) = snap_pair(pick_bar_beat(13, 3), pick_bar_beat(13, 2));
    assert_eq!(lbl, "Bar 13.2 – 13.3");
    assert!((s - 0.5).abs() < 1e-6 && (e - 1.5).abs() < 1e-6);

    // Full single bar
    let (s, e, lbl) = snap_pair(pick_bar_beat(13, 1), pick_bar_beat(13, 4));
    assert_eq!(lbl, "Bar 13");
    assert!((s - 0.0).abs() < 1e-6 && (e - 2.0).abs() < 1e-6);

    // Multi-bar full (4/4 + 7/4)
    let (s, e, lbl) = snap_pair(pick_bar_beat(13, 1), pick_bar_beat(14, 7));
    assert_eq!(lbl, "Bars 13–14");
    assert!((s - 0.0).abs() < 1e-6 && (e - 4.0).abs() < 1e-6);

    // Multi-bar sub-bar (Bar 13.3 – 15.2 in 5/8)
    let (s, e, lbl) = snap_pair(pick_bar_beat(13, 3), pick_bar_beat(15, 2));
    assert_eq!(lbl, "Bar 13.3 – 15.2");
    assert!((s - 1.0).abs() < 1e-6 && (e - 4.8).abs() < 1e-6);

    // Hover preview in pick mode draws golden preview even when Looper power is OFF
    tc.set_loops(vec![(2.0, 4.0)], Some(0), false);
    let p13_2 = pick_bar_beat(13, 2);
    tc.set_bar_pick_mode(true, Some((p13_2.start_t, p13_2.end_t)));
    {
        let mut st = tc.inner.borrow_mut();
        st.hover_visual_idx = Some(0);
        st.hover_beat = Some(2); // Beat 13.3 (0-indexed 2)
    }
    let mut s_prev = render_tc(&tc, 1200, 160);
    let sig_prev_b3 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
    assert!(sig_prev_b3.pick_mode);
    assert_eq!(sig_prev_b3.hover_beat, 2);
    let (b13_2_sx, b13_3_ex, mid_y) = {
        let st = tc.inner.borrow();
        let c13 = st.cells[0];
        let c14 = st.cells[1];
        (
            (playhead_x(false, &c13, 0.25, Some(&c14)) * 2.0).round() as i32,
            (playhead_x(false, &c13, 0.75, Some(&c14)) * 2.0).round() as i32,
            ((c13.staff_y + c13.staff_h * 0.5) * 2.0).round() as i32,
        )
    };
    assert!(is_golden(read_px(&mut s_prev, b13_2_sx, mid_y)));
    assert!(is_golden(read_px(&mut s_prev, b13_3_ex, mid_y)));

    // Moving hover to Beat 13.4 updates RowSig cache signature
    tc.inner.borrow_mut().hover_beat = Some(3);
    let _ = render_tc(&tc, 1200, 160);
    let sig_prev_b4 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
    assert_ne!(sig_prev_b4, sig_prev_b3);
    assert_eq!(sig_prev_b4.hover_beat, 3);

    // Exiting pick mode clears hover_beat
    tc.set_bar_pick_mode(false, None);
    assert!(tc.inner.borrow().hover_beat.is_none());
}

fn run_multi_loop_repeat_signs_visibility_and_row_sig() {
    let (part, timing) = make_mixed_meter_fixture();
    let tc = TabCanvas::new(|_| {}, |_| {});
    tc.set_data(Some(part), timing, false);

    let w = 1200;
    let h = 160;

    // Baseline: no loops at all, Looper OFF
    tc.set_loops(Vec::new(), None, false);
    let mut baseline = render_tc(&tc, w, h);

    // Loop 0: sub-bar Bar 13.2 - 13.3 ([0.5, 1.5]); Loop 1: full Bar 14 ([2.0, 4.0])
    let loops = vec![(0.5, 1.5), (2.0, 4.0)];
    let (b13_start_x, b13_end_x, b14_start_x, b14_end_x, staff_mid_y) = {
        let st = tc.inner.borrow();
        let c13 = st.cells[0];
        let c14 = st.cells[1];
        let s_x = playhead_x(false, &c13, 0.25, Some(&c14));
        let e_x = playhead_x(false, &c13, 0.75, Some(&c14));
        let m_y = ((c13.staff_y + c13.staff_h * 0.5) * 2.0).round() as i32;
        (
            (s_x * 2.0).round() as i32,
            (e_x * 2.0).round() as i32,
            ((c14.x + 0.5) * 2.0).round() as i32,
            ((c14.x + c14.w - 0.5) * 2.0).round() as i32,
            m_y,
        )
    };

    // Case A: Looper OFF hides ALL repeat signs (pixel-identical to empty baseline)
    tc.set_loops(loops.clone(), Some(0), false);
    let mut s_off = render_tc(&tc, w, h);
    let sig_off = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
    assert!(!sig_off.looper_enabled);
    for &px in &[b13_start_x, b13_end_x, b14_start_x, b14_end_x] {
        assert_eq!(
            read_px(&mut s_off, px, staff_mid_y),
            read_px(&mut baseline, px, staff_mid_y)
        );
    }

    // Case B: Looper ON, Loop 0 active (golden sub-bar) + Loop 1 inactive (muted grey)
    tc.set_loops(loops.clone(), Some(0), true);
    let mut s_b = render_tc(&tc, w, h);
    let sig_b = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
    assert!(sig_b.looper_enabled);
    assert_ne!(sig_b, sig_off);
    assert!(
        is_golden(read_px(&mut s_b, b13_start_x, staff_mid_y)),
        "Bar 13.2 start must be golden"
    );
    assert!(
        is_golden(read_px(&mut s_b, b13_end_x, staff_mid_y)),
        "Bar 13.3 end must be golden"
    );
    assert!(
        is_muted_grey(read_px(&mut s_b, b14_start_x, staff_mid_y)),
        "Bar 14 start must be muted grey"
    );
    assert!(
        is_muted_grey(read_px(&mut s_b, b14_end_x, staff_mid_y)),
        "Bar 14 end must be muted grey"
    );

    // Case C: Looper ON, Loop 1 active (swaps golden and grey)
    tc.set_loops(loops.clone(), Some(1), true);
    let mut s_c = render_tc(&tc, w, h);
    let sig_c = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
    assert_ne!(sig_c, sig_b);
    assert!(
        is_muted_grey(read_px(&mut s_c, b13_start_x, staff_mid_y)),
        "Bar 13.2 start must be muted grey"
    );
    assert!(
        is_muted_grey(read_px(&mut s_c, b13_end_x, staff_mid_y)),
        "Bar 13.3 end must be muted grey"
    );
    assert!(
        is_golden(read_px(&mut s_c, b14_start_x, staff_mid_y)),
        "Bar 14 start must be golden"
    );
    assert!(
        is_golden(read_px(&mut s_c, b14_end_x, staff_mid_y)),
        "Bar 14 end must be golden"
    );

    // Case D: Looper ON, no active loop (all muted grey)
    tc.set_loops(loops, None, true);
    let mut s_d = render_tc(&tc, w, h);
    let sig_d = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
    assert_ne!(sig_d, sig_b);
    assert_ne!(sig_d, sig_c);
    for &px in &[b13_start_x, b13_end_x, b14_start_x, b14_end_x] {
        assert!(is_muted_grey(read_px(&mut s_d, px, staff_mid_y)));
    }

    // Case E: Non-pick layout preserves loop state and unrelated rows keep empty hashes
    let _ = render_tc(&tc, 480, 400);
    let sig_r1 = tc.inner.borrow().row_cache.get(&1).map(|c| c.sig);
    if let Some(sr1) = sig_r1 {
        assert_eq!(sr1.active_loops_hash, FNV_OFFSET);
        assert_eq!(sr1.inactive_loops_hash, FNV_OFFSET);
    }
}

fn run_seamless_barline_playhead_and_zero_bar_cache_miss() {
    let (part, timing) = make_mixed_meter_fixture();
    let tc = TabCanvas::new(|_| {}, |_| {});
    tc.set_data(Some(part), timing, false);

    let w = 1200;
    let h = 160;
    tc.set_state(0.5);
    let _ = render_tc(&tc, w, h);

    let (c0, c1, c2, c_last, bg_ptr_b0, notes_ptr_b0, sig_b0) = {
        let st = tc.inner.borrow();
        assert!(st.rows[0].len() >= 3, "expected at least 3 cells on row 0");
        let c0 = st.rows[0][0];
        let c1 = st.rows[0][1];
        let c2 = st.rows[0][2];
        let c_last = *st.rows[0].last().unwrap();
        let cached = st.row_cache.get(&0).unwrap();
        (
            c0,
            c1,
            c2,
            c_last,
            cached.bg.to_raw_none() as usize,
            cached.notes.to_raw_none() as usize,
            cached.sig,
        )
    };

    // Playhead moves strictly monotonically past c0's barline right up to c1's beat 1
    let xs: Vec<f64> = [0.85, 0.92, 0.97, 1.0]
        .iter()
        .map(|&f| clamped_playhead_x(false, &c0, f, Some(&c1)))
        .collect();
    for pair in xs.windows(2) {
        assert!(pair[1] > pair[0], "playhead stalled at barline: {:?}", xs);
    }
    assert!(
        xs[3] > c0.x + c0.w,
        "expected playhead to reach next bar's beat 1"
    );
    let x_c1_start = clamped_playhead_x(false, &c1, 0.0, Some(&c2));
    assert!(
        (xs[3] - x_c1_start).abs() < 1e-6,
        "bar seam mismatch: {} vs {}",
        xs[3],
        x_c1_start
    );

    // Last cell on a row ends cleanly at c_last.x + c_last.w - 1.0
    let x_last = clamped_playhead_x(false, &c_last, 1.0, None);
    assert!((x_last - (c_last.x + c_last.w - 1.0)).abs() < 1e-6);

    // Crossing from bar 0 (t=0.5) to bar 1 (t=2.5) reuses the exact cached surfaces
    tc.set_state(2.5);
    let _ = render_tc(&tc, w, h);
    {
        let st = tc.inner.borrow();
        let cached = st.row_cache.get(&0).unwrap();
        assert_eq!(cached.sig, sig_b0);
        assert_eq!(cached.bg.to_raw_none() as usize, bg_ptr_b0);
        assert_eq!(cached.notes.to_raw_none() as usize, notes_ptr_b0);
    }
}

fn snapshot_rect_bytes(surf: &mut ImageSurface, x0: i32, y0: i32, x1: i32, y1: i32) -> Vec<u8> {
    surf.flush();
    let stride = surf.stride() as usize;
    let data = surf.data().unwrap();
    let mut out = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
    for y in y0..y1 {
        let row = &data[y as usize * stride..];
        out.extend_from_slice(&row[(x0 as usize * 4)..(x1 as usize * 4)]);
    }
    out
}

fn copy_surface_bytes(src: &ImageSurface, w: i32, h: i32) -> Vec<u8> {
    let mut copy = ImageSurface::create(Format::ARgb32, w, h).unwrap();
    let (sx, sy) = src.device_scale();
    copy.set_device_scale(sx, sy);
    {
        let cr = Context::new(&copy).unwrap();
        let _ = cr.set_source_surface(src, 0.0, 0.0);
        let _ = cr.paint();
    }
    snapshot_rect_bytes(&mut copy, 0, 0, w, h)
}

fn count_matching_px(
    surf: &mut ImageSurface,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pred: impl Fn((f64, f64, f64)) -> bool,
) -> usize {
    let mut n = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            if pred(read_px(surf, x, y)) {
                n += 1;
            }
        }
    }
    n
}

fn make_fretted_part_with_notes() -> (TabPart, TabTimingMap) {
    use crate::gp_parser::{TabBeat, TabMeasure, TabNote};
    let mut part_slots = make_mixed_meter_fixture();
    part_slots.0.measures[0].beats.push(TabBeat {
        start_frac: 0.25,
        dur_quarters: 1.0,
        rest: false,
        notes: vec![
            TabNote {
                string: 3,
                fret: Some(5),
                midi: Some(33),
                label: String::new(),
                tied: false,
                dead: false,
                ghost: false,
                hopo: String::new(),
                slide: false,
                vibrato: false,
                bend: false,
                palm_mute: false,
                retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
            },
            TabNote {
                string: 2,
                fret: Some(12),
                midi: Some(45),
                label: String::new(),
                tied: false,
                dead: false,
                ghost: false,
                hopo: String::new(),
                slide: false,
                vibrato: false,
                bend: false,
                palm_mute: false,
                retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
            },
        ],
        palm_mute: false,
        text: String::new(),
    });
    part_slots.0.measures[1] = TabMeasure {
        index: 1,
        bar_number: 14,
        time_num: 4,
        time_den: 4,
        tempo_bpm: 120.0,
        tempo_changes: Vec::new(),
        repeat_start: false,
        repeat_end: 0,
        alt_endings: Vec::new(),
        section: String::new(),
        beats: Vec::new(),
    };
    part_slots
}

fn make_percussion_part_with_notes() -> (TabPart, TabTimingMap) {
    use crate::gp_parser::{TabBeat, TabNote};
    let (mut part, timing) = make_mixed_meter_fixture();
    part.name = "Drums".to_string();
    part.is_percussion = true;
    part.is_fretted = false;
    part.string_count = 0;
    part.tuning_midi.clear();
    part.tuning_labels.clear();
    part.measures[0].beats.push(TabBeat {
        start_frac: 0.25,
        dur_quarters: 1.0,
        rest: false,
        notes: vec![TabNote {
            string: 0,
            fret: None,
            midi: Some(36),
            label: "BD".to_string(),
            tied: false,
            dead: false,
            ghost: false,
            hopo: String::new(),
            slide: false,
            vibrato: false,
            bend: false,
            palm_mute: false,
            retune_status: crate::gp_parser::RetuneNoteStatus::Normal,
        }],
        palm_mute: false,
        text: String::new(),
    });
    (part, timing)
}

#[test]
fn test_transpose_gutter_and_cache_invalidation() {
    with_gtk_thread(|| {
        let w = 1200;
        let h = 180;

        // --- Fretted part: tuning gutter tint, label change, cache invalidation, preserved frets ---
        let (part, timing) = make_fretted_part_with_notes();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), timing, false);

        let mut s0 = render_tc(&tc, w, h);
        let (sig0, bg_ptr0, notes_bytes0, gx0, gy0, gx1, gy1) = {
            let st = tc.inner.borrow();
            let c0 = st.rows[0][0];
            let cached = st.row_cache.get(&0).unwrap();
            let nb = copy_surface_bytes(&cached.notes, cached.notes.width(), cached.notes.height());
            (
                cached.sig,
                cached.bg.to_raw_none() as usize,
                nb,
                4i32,
                ((c0.staff_y - 10.0) * 2.0).round() as i32,
                ((PAD_X + TUNING_GUTTER - 3.0) * 2.0).round() as i32,
                ((c0.staff_y + c0.staff_h + 10.0) * 2.0).round() as i32,
            )
        };

        let gutter0 = snapshot_rect_bytes(&mut s0, gx0, gy0, gx1, gy1);
        assert!(
            notes_bytes0.iter().any(|&b| b != 0),
            "expected non-empty rendered fret notes in cached.notes"
        );
        assert!(
            count_matching_px(&mut s0, gx0, gy0, gx1, gy1, is_muted_grey) > 20,
            "transpose=0 gutter must render muted grey tuning labels"
        );
        assert_eq!(
            count_matching_px(&mut s0, gx0, gy0, gx1, gy1, is_golden),
            0,
            "transpose=0 gutter must not have amber pixels"
        );

        // Setting same value (0) reuses cached row surface
        tc.set_transpose(0);
        let _ = render_tc(&tc, w, h);
        assert_eq!(
            tc.inner
                .borrow()
                .row_cache
                .get(&0)
                .unwrap()
                .bg
                .to_raw_none() as usize,
            bg_ptr0
        );

        // Transpose down (-1): RowSig invalidates, gutter turns amber & pixels change, frets identical
        tc.set_transpose(-1);
        let mut sm1 = render_tc(&tc, w, h);
        let (sig_m1, notes_bytes_m1) = {
            let st = tc.inner.borrow();
            let cached = st.row_cache.get(&0).unwrap();
            let nb = copy_surface_bytes(&cached.notes, cached.notes.width(), cached.notes.height());
            (cached.sig, nb)
        };
        assert_ne!(sig_m1, sig0, "RowSig must change when transpose changes");
        let gutter_m1 = snapshot_rect_bytes(&mut sm1, gx0, gy0, gx1, gy1);
        assert_ne!(gutter_m1, gutter0, "gutter pixels must change at -1");
        assert!(
            count_matching_px(&mut sm1, gx0, gy0, gx1, gy1, is_golden) > 20,
            "transpose=-1 gutter must render amber tuning labels"
        );
        assert_eq!(
            notes_bytes_m1, notes_bytes0,
            "written fret numbers must remain pixel-identical under transpose=-1"
        );

        // Transpose up (+1): distinct from both 0 and -1, amber, frets identical
        tc.set_transpose(1);
        let mut sp1 = render_tc(&tc, w, h);
        let gutter_p1 = snapshot_rect_bytes(&mut sp1, gx0, gy0, gx1, gy1);
        assert_ne!(gutter_p1, gutter0);
        assert_ne!(gutter_p1, gutter_m1);
        assert!(
            count_matching_px(&mut sp1, gx0, gy0, gx1, gy1, is_golden) > 20,
            "transpose=+1 gutter must render amber tuning labels"
        );

        // Octave wrap (+12) differs from 0 only by amber tint; reset to 0 matches baseline exactly
        tc.set_transpose(12);
        let mut sp12 = render_tc(&tc, w, h);
        assert!(count_matching_px(&mut sp12, gx0, gy0, gx1, gy1, is_golden) > 20);
        tc.set_transpose(20); // clamps to +12
        let mut sp20 = render_tc(&tc, w, h);
        assert_eq!(
            snapshot_rect_bytes(&mut sp20, gx0, gy0, gx1, gy1),
            snapshot_rect_bytes(&mut sp12, gx0, gy0, gx1, gy1),
            "out-of-range transpose must clamp to +12"
        );

        tc.set_transpose(0);
        let mut s_reset = render_tc(&tc, w, h);
        assert_eq!(
            snapshot_rect_bytes(&mut s_reset, gx0, gy0, gx1, gy1),
            gutter0,
            "resetting transpose to 0 must restore exact muted grey original labels"
        );

        // --- Percussion part: HI/MD/LO stay untouched and muted grey ---
        let (perc, perc_timing) = make_percussion_part_with_notes();
        let ptc = TabCanvas::new(|_| {}, |_| {});
        ptc.set_data(Some(perc), perc_timing, false);
        let mut p0 = render_tc(&ptc, w, h);
        let p_gutter0 = snapshot_rect_bytes(&mut p0, gx0, gy0, gx1, gy1);
        assert!(
            count_matching_px(&mut p0, gx0, gy0, gx1, gy1, is_muted_grey) > 20,
            "percussion HI/MD/LO gutter must render muted grey"
        );

        ptc.set_transpose(-2);
        let mut pm2 = render_tc(&ptc, w, h);
        let p_gutter_m2 = snapshot_rect_bytes(&mut pm2, gx0, gy0, gx1, gy1);
        assert_eq!(
            p_gutter_m2, p_gutter0,
            "percussion HI/MD/LO gutter must be completely unaffected by transpose"
        );
        assert_eq!(
            count_matching_px(&mut pm2, gx0, gy0, gx1, gy1, is_golden),
            0,
            "percussion gutter must not turn amber"
        );
    });
}

#[test]
fn tab_canvas_theme_switch_invalidates_cache_and_flips_polarity() {
    with_gtk_thread(|| {
        let (part, timing) = make_fretted_part_with_notes();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), timing, false);
        let mut dark_pal = ThemePalette::dark();
        dark_pal.generation = 1;
        tc.set_palette(dark_pal);
        let w = 420;
        let h = 140;
        let mut dark_surf = render_tc(&tc, w, h);
        let dark_sig = tc.inner.borrow().row_cache.get(&0).map(|c| c.sig.theme_gen);
        assert_eq!(dark_sig, Some(1));
        let dark_px = snapshot_rect_bytes(&mut dark_surf, 0, 0, 4, 4);

        let mut light_pal = ThemePalette::light();
        light_pal.generation = 2;
        tc.set_palette(light_pal);
        assert!(
            tc.inner.borrow().row_cache.is_empty(),
            "set_palette must clear row_cache"
        );
        let mut light_surf = render_tc(&tc, w, h);
        let light_sig = tc.inner.borrow().row_cache.get(&0).map(|c| c.sig.theme_gen);
        assert_eq!(light_sig, Some(2));
        let light_px = snapshot_rect_bytes(&mut light_surf, 0, 0, 4, 4);
        assert_ne!(
            dark_px, light_px,
            "dark studio and light paper polarities must render distinct canvas backgrounds"
        );
    });
}

#[test]
fn tab_playhead_drag_maps_across_bars_and_rows_and_blocks_set_state() {
    with_gtk_thread(|| {
        let (part, timing) = make_fretted_part_with_notes();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), timing, false);
        tc.inner.borrow_mut().ensure_layout(340);

        let (rows_len, first_cell, second_cell, row1_cell, ph_px, ph_y0, ph_h) = {
            let mut st = tc.inner.borrow_mut();
            st.pos = 1.0;
            st.recompute_active();
            let (px, y0, bh) = st
                .active_playhead_geom()
                .expect("active playhead geometry should exist");
            assert!(
                st.is_near_playhead(px, y0 - 3.0),
                "triangle cap above playhead should be grabbable"
            );
            assert!(
                st.is_near_playhead(px + 4.0, y0 + bh * 0.5),
                "vertical playhead line should be grabbable"
            );
            assert!(
                !st.is_near_playhead(px + 20.0, y0 + bh * 0.5),
                "far away coordinates should not count as near playhead"
            );
            let r0_0 = st.rows[0][0];
            let r0_1 = *st.rows[0].get(1).unwrap_or(&r0_0);
            let r1_0 = *st.rows.get(1).and_then(|r| r.first()).unwrap_or(&r0_0);
            (st.rows.len(), r0_0, r0_1, r1_0, px, y0, bh)
        };

        let _ = (ph_px, ph_y0, ph_h);
        {
            let st = tc.inner.borrow();
            let t0 = st
                .time_at_point(first_cell.x + first_cell.w * 0.5, first_cell.y + 8.0, true)
                .expect("first bar mid should resolve to time");
            let t1 = st
                .time_at_point(
                    second_cell.x + second_cell.w * 0.5,
                    second_cell.y + 8.0,
                    true,
                )
                .expect("second bar mid should resolve to time");
            assert!(
                t1 >= t0,
                "dragging rightward across bars should advance time"
            );
            if rows_len > 1 {
                let gap_y = (first_cell.y + first_cell.h + row1_cell.y) * 0.5;
                let t_gap = st
                    .time_at_point(row1_cell.x + row1_cell.w * 0.5, gap_y, true)
                    .expect("gap between rows should snap to nearest row");
                assert!(
                    t_gap >= t0,
                    "snapping across row gap should return valid non-negative time"
                );
                let t_row1 = st
                    .time_at_point(row1_cell.x + row1_cell.w * 0.5, row1_cell.y + 8.0, true)
                    .expect("row 1 should resolve to time");
                assert!(
                    t_row1 > t1,
                    "dragging downward to row 1 should advance past row 0"
                );
            }
        }

        {
            let mut st = tc.inner.borrow_mut();
            st.dragging_playhead = true;
            st.pos = 1.25;
            st.recompute_active();
        }
        tc.set_state(3.5);
        assert!(
            (tc.inner.borrow().pos - 1.25).abs() < 1e-6,
            "set_state must not overwrite playhead position while dragging"
        );

        tc.inner.borrow_mut().dragging_playhead = false;
        tc.set_state(3.5);
        assert!(
            (tc.inner.borrow().pos - 3.5).abs() < 1e-6,
            "set_state must resume updating once drag ends"
        );
    });
}

#[test]
fn test_retune_rowsig_invalidation_and_record_override() {
    with_gtk_thread(|| {
        let w = 1200;
        let h = 180;
        let (part, timing) = make_fretted_part_with_notes();
        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), timing, false);

        let _ = render_tc(&tc, w, h);
        let sig_orig = tc.inner.borrow().row_cache.get(&0).unwrap().sig;

        // Toggling re-tuning on invalidates RowSig.
        tc.set_retune_state(TabRetuneVisualState {
            active: true,
            target_tuning_midi: vec![43, 38, 33, 26],
            fold_octaves: false,
            effective_transpose_override: None,
        });
        let _ = render_tc(&tc, w, h);
        let sig_drop_d = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_ne!(sig_drop_d, sig_orig);
        assert!(sig_drop_d.retune_active);

        // Changing target tuning invalidates RowSig.
        tc.set_retune_state(TabRetuneVisualState {
            active: true,
            target_tuning_midi: vec![41, 36, 31, 24],
            fold_octaves: false,
            effective_transpose_override: None,
        });
        let _ = render_tc(&tc, w, h);
        let sig_drop_c = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_ne!(sig_drop_c, sig_drop_d);

        // Changing fold_octaves invalidates RowSig.
        tc.set_retune_state(TabRetuneVisualState {
            active: true,
            target_tuning_midi: vec![41, 36, 31, 24],
            fold_octaves: true,
            effective_transpose_override: None,
        });
        let _ = render_tc(&tc, w, h);
        let sig_fold = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_ne!(sig_fold, sig_drop_c);

        // Changing transpose while re-tuning is active invalidates RowSig.
        tc.set_transpose(-2);
        let _ = render_tc(&tc, w, h);
        let sig_tr = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_ne!(sig_tr, sig_fold);

        // Record Mode override (effective_transpose_override = Some(0)) ignores transpose changes.
        tc.set_retune_state(TabRetuneVisualState {
            active: true,
            target_tuning_midi: vec![41, 36, 31, 24],
            fold_octaves: true,
            effective_transpose_override: Some(0),
        });
        let _ = render_tc(&tc, w, h);
        let sig_rec0 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_eq!(sig_rec0.transpose, 0);
        tc.set_transpose(3);
        let _ = render_tc(&tc, w, h);
        let sig_rec1 = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_eq!(sig_rec1, sig_rec0);
    });
}

#[test]
fn test_group_overlapping_beats_and_hopo_endpoints() {
    // Separated beats remain singletons; tight same-string cluster groups together.
    let spans = vec![
        BeatSpan {
            nx: 40.0,
            half_box: 6.0,
            string_mask: 1 << 1,
        },
        BeatSpan {
            nx: 110.0,
            half_box: 11.0,
            string_mask: 1 << 1,
        },
        BeatSpan {
            nx: 190.0,
            half_box: 6.0,
            string_mask: 1 << 1,
        },
        BeatSpan {
            nx: 196.0,
            half_box: 9.0,
            string_mask: 1 << 1,
        },
        BeatSpan {
            nx: 199.0,
            half_box: 9.0,
            string_mask: 1 << 1,
        },
    ];
    assert_eq!(group_overlapping_beats(&spans), vec![0..1, 1..2, 2..5]);

    // Close beats on different strings stay separate.
    let diff_str = vec![
        BeatSpan {
            nx: 100.0,
            half_box: 8.0,
            string_mask: 1 << 0,
        },
        BeatSpan {
            nx: 104.0,
            half_box: 8.0,
            string_mask: 1 << 2,
        },
    ];
    assert_eq!(group_overlapping_beats(&diff_str), vec![0..1, 1..2]);

    // Beats clamped to the exact same right-edge pixel group cleanly.
    let clamped = vec![
        BeatSpan {
            nx: 220.0,
            half_box: 8.0,
            string_mask: 1 << 1,
        },
        BeatSpan {
            nx: 220.0,
            half_box: 8.0,
            string_mask: 1 << 1,
        },
    ];
    assert_eq!(group_overlapping_beats(&clamped), vec![0..2]);

    // HOPO endpoints never cross left-to-right.
    let (sx, ex) = hopo_arc_endpoints(100.0, 4.0, 140.0, 7.0).unwrap();
    assert!(sx < ex);
    assert!(sx > 100.0 && ex < 140.0);
    let (sx_tight, ex_tight) = hopo_arc_endpoints(100.0, 8.0, 105.0, 8.0).unwrap();
    assert!(sx_tight < ex_tight);
    assert_eq!(hopo_arc_endpoints(100.0, 8.0, 100.5, 8.0), None);
}

#[test]
fn test_callout_pill_cached_without_invalidating_rowsig_on_playhead_ticks() {
    with_gtk_thread(|| {
        let note = |s: usize, fret: i32, hopo: &str, tied: bool| crate::gp_parser::TabNote {
            string: s,
            fret: Some(fret),
            midi: Some(50 + fret),
            label: String::new(),
            tied,
            dead: false,
            ghost: false,
            hopo: hopo.to_string(),
            slide: false,
            vibrato: false,
            bend: false,
            palm_mute: false,
            retune_status: RetuneNoteStatus::Normal,
        };
        let part = TabPart {
            index: 0,
            name: "Bass".to_string(),
            is_percussion: false,
            is_fretted: true,
            string_count: 4,
            tuning_midi: vec![43, 38, 33, 26],
            tuning_labels: vec![
                "G".to_string(),
                "D".to_string(),
                "A".to_string(),
                "D".to_string(),
            ],
            measures: vec![crate::gp_parser::TabMeasure {
                index: 0,
                bar_number: 3,
                time_num: 6,
                time_den: 4,
                tempo_bpm: 67.0,
                tempo_changes: Vec::new(),
                repeat_start: false,
                repeat_end: 0,
                alt_endings: Vec::new(),
                section: String::new(),
                beats: vec![
                    crate::gp_parser::TabBeat {
                        start_frac: 0.0,
                        dur_quarters: 2.5,
                        rest: false,
                        notes: vec![note(1, 0, "", false)],
                        palm_mute: false,
                        text: String::new(),
                    },
                    crate::gp_parser::TabBeat {
                        start_frac: 0.42,
                        dur_quarters: 2.0,
                        rest: false,
                        notes: vec![note(1, 0, "", true)],
                        palm_mute: false,
                        text: String::new(),
                    },
                    crate::gp_parser::TabBeat {
                        start_frac: 0.88,
                        dur_quarters: 0.25,
                        rest: false,
                        notes: vec![note(1, 0, "", false)],
                        palm_mute: false,
                        text: String::new(),
                    },
                    crate::gp_parser::TabBeat {
                        start_frac: 0.92,
                        dur_quarters: 0.25,
                        rest: false,
                        notes: vec![note(1, 10, "h", false)],
                        palm_mute: false,
                        text: String::new(),
                    },
                    crate::gp_parser::TabBeat {
                        start_frac: 0.96,
                        dur_quarters: 0.25,
                        rest: false,
                        notes: vec![note(1, 12, "h", false)],
                        palm_mute: false,
                        text: String::new(),
                    },
                ],
            }],
        };
        let timing = TabTimingMap::raw(&gp_parser::TabScore {
            title: String::new(),
            artist: String::new(),
            parts: vec![part.clone()],
            bar_count: 1,
            source_path: String::new(),
        });

        let tc = TabCanvas::new(|_| {}, |_| {});
        tc.set_data(Some(part), timing, true);
        tc.set_state(4.95);
        let _ = render_tc(&tc, 520, 140);
        let (sig_a, callout_len, token_labels) = {
            let st = tc.inner.borrow();
            let cached = st.row_cache.get(&0).expect("row 0 cached");
            let labels: Vec<String> = cached.callouts[0]
                .tokens
                .iter()
                .map(|t| t.label.clone())
                .collect();
            (cached.sig, cached.callouts.len(), labels)
        };
        assert_eq!(callout_len, 1);
        assert_eq!(token_labels, vec!["0", "10", "12"]);

        // Advancing the playhead through the cluster must highlight dynamically without invalidating RowSig.
        tc.set_state(5.20);
        let _ = render_tc(&tc, 520, 140);
        let sig_b = tc.inner.borrow().row_cache.get(&0).unwrap().sig;
        assert_eq!(sig_b, sig_a);

        // Light palette also renders cleanly and invalidates cache via theme_gen.
        let mut light_pal = ThemePalette::light();
        light_pal.generation = sig_a.theme_gen + 1;
        tc.set_palette(light_pal);
        let _ = render_tc(&tc, 520, 140);
        let st = tc.inner.borrow();
        let cached_light = st.row_cache.get(&0).expect("light row cached");
        assert_ne!(cached_light.sig.theme_gen, sig_a.theme_gen);
        assert_eq!(cached_light.callouts.len(), 1);
    });
}
