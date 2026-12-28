//! Headless coordinator, declarative descriptor table, and placement geometry
//! for the eight floating toolbar dropdowns.

pub const HOVER_CLOSE_DELAY_MS: u64 = 160;
pub const DROPDOWN_GAP_Y: f64 = 4.0;
pub const DROPDOWN_EDGE_PAD: i32 = 12;
pub const DROPDOWN_BOTTOM_PAD: i32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropdownAlign {
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropdownPos {
    pub margin_start: i32,
    pub margin_end: i32,
    pub margin_top: i32,
    pub max_height: i32,
}

#[allow(clippy::too_many_arguments)] // pure geometry calculator with explicit anchor and overlay bounds
pub fn compute_floating_dropdown_pos(
    anchor_x: f64,
    anchor_y: f64,
    anchor_w: f64,
    anchor_h: f64,
    dropdown_w: i32,
    overlay_w: i32,
    overlay_h: i32,
    extra_h: i32,
    min_h: i32,
    max_h: i32,
    align: DropdownAlign,
) -> DropdownPos {
    let min_pad = if overlay_w >= dropdown_w + 2 * DROPDOWN_EDGE_PAD {
        DROPDOWN_EDGE_PAD
    } else {
        0
    };
    let max_margin = (overlay_w - dropdown_w - min_pad).max(min_pad);
    let (margin_start, margin_end) = match align {
        DropdownAlign::Start => ((anchor_x.round() as i32).clamp(min_pad, max_margin), 0),
        DropdownAlign::End => {
            let raw_end = overlay_w as f64 - (anchor_x + anchor_w);
            (0, (raw_end.round() as i32).clamp(min_pad, max_margin))
        }
    };
    let margin_top = ((anchor_y + anchor_h + DROPDOWN_GAP_Y).round() as i32).max(4);
    let eff_min = min_h.min(max_h);
    let max_height = (overlay_h - margin_top - DROPDOWN_BOTTOM_PAD - extra_h).clamp(eff_min, max_h);
    DropdownPos {
        margin_start,
        margin_end,
        margin_top,
        max_height,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolbarDropdownSpec {
    pub align: DropdownAlign,
    pub width: i32,
    pub scroll_bounds: Option<(i32, i32)>,
    pub focus_protected: bool,
    pub closes_rec_on_click: bool,
    pub blocks_hover_when_rec_open: bool,
    pub blocked_while_recording: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolbarDropdown {
    Sound,
    Transpose,
    BiasSound,
    Metronome,
    Tuner,
    Edit,
    Looper,
    Practice,
    PracticeHub,
    Recall,
}

impl ToolbarDropdown {
    pub const COUNT: usize = 10;

    pub const ALL: &'static [ToolbarDropdown] = &[
        ToolbarDropdown::Sound,
        ToolbarDropdown::Transpose,
        ToolbarDropdown::BiasSound,
        ToolbarDropdown::Metronome,
        ToolbarDropdown::Tuner,
        ToolbarDropdown::Edit,
        ToolbarDropdown::Looper,
        ToolbarDropdown::Practice,
        ToolbarDropdown::PracticeHub,
        ToolbarDropdown::Recall,
    ];

    pub const fn index(self) -> usize {
        match self {
            ToolbarDropdown::Sound => 0,
            ToolbarDropdown::Transpose => 1,
            ToolbarDropdown::BiasSound => 2,
            ToolbarDropdown::Metronome => 3,
            ToolbarDropdown::Tuner => 4,
            ToolbarDropdown::Edit => 5,
            ToolbarDropdown::Looper => 6,
            ToolbarDropdown::Practice => 7,
            ToolbarDropdown::PracticeHub => 8,
            ToolbarDropdown::Recall => 9,
        }
    }

    pub const fn spec(self) -> &'static ToolbarDropdownSpec {
        const SPECS: [ToolbarDropdownSpec; ToolbarDropdown::COUNT] = [
            // Sound
            ToolbarDropdownSpec {
                align: DropdownAlign::Start,
                width: 220,
                scroll_bounds: None,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // Transpose
            ToolbarDropdownSpec {
                align: DropdownAlign::Start,
                width: 128,
                scroll_bounds: None,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // BiasSound
            ToolbarDropdownSpec {
                align: DropdownAlign::Start,
                width: 220,
                scroll_bounds: None,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // Metronome
            ToolbarDropdownSpec {
                align: DropdownAlign::Start,
                width: 232,
                scroll_bounds: None,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // Tuner
            ToolbarDropdownSpec {
                align: DropdownAlign::Start,
                width: 248,
                scroll_bounds: None,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: true,
            },
            // Edit
            ToolbarDropdownSpec {
                align: DropdownAlign::End,
                width: 310,
                scroll_bounds: Some((84, 460)),
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // Looper
            ToolbarDropdownSpec {
                align: DropdownAlign::End,
                width: 328,
                scroll_bounds: Some((84, 340)),
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // Practice
            ToolbarDropdownSpec {
                align: DropdownAlign::End,
                width: 430,
                scroll_bounds: None,
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // PracticeHub (header `☰ Practice ▾` popover: Routines | Licks)
            ToolbarDropdownSpec {
                align: DropdownAlign::End,
                width: 440,
                scroll_bounds: None,
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // Recall (header start-slot Recall Buffer status pill -> wide trim/export popover)
            ToolbarDropdownSpec {
                align: DropdownAlign::Start,
                width: 480,
                scroll_bounds: None,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
        ];
        &SPECS[self.index()]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DropdownContext {
    pub external_modal_open: bool,
    pub rec_open: bool,
    pub rec_running: bool,
    pub focused_or_editing_dropdown: Option<ToolbarDropdown>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DropdownPlan {
    pub to_close: Vec<ToolbarDropdown>,
    pub to_open: Option<ToolbarDropdown>,
    pub refresh_buttons: Vec<ToolbarDropdown>,
    pub close_songs: bool,
    pub close_app_settings: bool,
    pub close_tab_popups: bool,
    pub close_recording: bool,
    pub timers_to_cancel: Vec<ToolbarDropdown>,
    pub timers_to_start: Vec<ToolbarDropdown>,
    pub clear_focus_if_inside: Vec<ToolbarDropdown>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EntryState {
    open: bool,
    pinned: bool,
    btn_hovered: bool,
    drawer_hovered: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolbarDropdownManager {
    states: [EntryState; ToolbarDropdown::COUNT],
}

fn push_unique(list: &mut Vec<ToolbarDropdown>, dd: ToolbarDropdown) {
    if !list.contains(&dd) {
        list.push(dd);
    }
}

impl ToolbarDropdownManager {
    pub fn is_open(&self, which: ToolbarDropdown) -> bool {
        self.states[which.index()].open
    }

    pub fn is_pinned(&self, which: ToolbarDropdown) -> bool {
        self.states[which.index()].pinned
    }

    pub fn first_open(&self) -> Option<ToolbarDropdown> {
        ToolbarDropdown::ALL
            .iter()
            .copied()
            .find(|&dd| self.is_open(dd))
    }

    pub fn dropdown_to_close_on_outside_click(
        &self,
        is_inside_anchor_or_drawer: impl Fn(ToolbarDropdown) -> bool,
    ) -> Option<ToolbarDropdown> {
        ToolbarDropdown::ALL
            .iter()
            .copied()
            .find(|&dd| self.is_open(dd) && !is_inside_anchor_or_drawer(dd))
    }

    fn close_entry(&mut self, dd: ToolbarDropdown, plan: &mut DropdownPlan) {
        let st = &mut self.states[dd.index()];
        st.open = false;
        st.pinned = false;
        st.btn_hovered = false;
        st.drawer_hovered = false;
        push_unique(&mut plan.to_close, dd);
        push_unique(&mut plan.timers_to_cancel, dd);
        push_unique(&mut plan.clear_focus_if_inside, dd);
        push_unique(&mut plan.refresh_buttons, dd);
    }

    fn is_focus_protected(which: ToolbarDropdown, ctx: DropdownContext) -> bool {
        which.spec().focus_protected && ctx.focused_or_editing_dropdown == Some(which)
    }

    fn should_schedule_hover_close(&self, which: ToolbarDropdown, ctx: DropdownContext) -> bool {
        let st = self.states[which.index()];
        st.open
            && !st.pinned
            && !st.btn_hovered
            && !st.drawer_hovered
            && !Self::is_focus_protected(which, ctx)
    }

    pub fn on_click_toggle_pin(
        &mut self,
        which: ToolbarDropdown,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let want_open = !self.states[which.index()].pinned;
        self.set_open(which, want_open, ctx)
    }

    pub fn set_open(
        &mut self,
        which: ToolbarDropdown,
        open: bool,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if !open {
            if self.states[which.index()].open {
                self.close_entry(which, &mut plan);
            }
            return plan;
        }
        if ctx.rec_running && which.spec().blocked_while_recording {
            return plan;
        }
        plan.close_songs = true;
        plan.close_app_settings = true;
        plan.close_tab_popups = true;
        plan.close_recording = which.spec().closes_rec_on_click && ctx.rec_open;
        push_unique(&mut plan.timers_to_cancel, which);
        for &other in ToolbarDropdown::ALL {
            if other != which && self.states[other.index()].open {
                self.close_entry(other, &mut plan);
            }
        }
        let was_open = self.states[which.index()].open;
        self.states[which.index()].open = true;
        self.states[which.index()].pinned = true;
        if !was_open {
            plan.to_open = Some(which);
        }
        push_unique(&mut plan.refresh_buttons, which);
        plan
    }

    pub fn on_hover_enter_btn(
        &mut self,
        which: ToolbarDropdown,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].btn_hovered = true;
        push_unique(&mut plan.timers_to_cancel, which);
        let blocked_by_policy = ctx.external_modal_open
            || (ctx.rec_running && which.spec().blocked_while_recording)
            || (ctx.rec_open && which.spec().blocks_hover_when_rec_open);
        let blocked_by_other = ToolbarDropdown::ALL.iter().copied().any(|other| {
            other != which
                && self.states[other.index()].open
                && (self.states[other.index()].pinned || Self::is_focus_protected(other, ctx))
        });
        if blocked_by_policy || blocked_by_other {
            return plan;
        }
        if !self.states[which.index()].open {
            for &other in ToolbarDropdown::ALL {
                if other != which && self.states[other.index()].open {
                    self.close_entry(other, &mut plan);
                }
            }
            self.states[which.index()].open = true;
            self.states[which.index()].pinned = false;
            plan.to_open = Some(which);
            push_unique(&mut plan.refresh_buttons, which);
        }
        plan
    }

    pub fn on_hover_leave_btn(
        &mut self,
        which: ToolbarDropdown,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].btn_hovered = false;
        if self.should_schedule_hover_close(which, ctx) {
            push_unique(&mut plan.timers_to_start, which);
        }
        plan
    }

    pub fn on_hover_enter_drawer(&mut self, which: ToolbarDropdown) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].drawer_hovered = true;
        push_unique(&mut plan.timers_to_cancel, which);
        plan
    }

    pub fn on_hover_leave_drawer(
        &mut self,
        which: ToolbarDropdown,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].drawer_hovered = false;
        if self.should_schedule_hover_close(which, ctx) {
            push_unique(&mut plan.timers_to_start, which);
        }
        plan
    }

    pub fn on_focus_leave(&mut self, which: ToolbarDropdown, ctx: DropdownContext) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if self.should_schedule_hover_close(which, ctx) {
            push_unique(&mut plan.timers_to_start, which);
        }
        plan
    }

    pub fn on_hover_timer_fire(
        &mut self,
        which: ToolbarDropdown,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if self.should_schedule_hover_close(which, ctx) {
            self.close_entry(which, &mut plan);
        }
        plan
    }

    pub fn on_recording_started(&mut self) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        for &dd in ToolbarDropdown::ALL {
            if dd.spec().blocked_while_recording && self.states[dd.index()].open {
                self.close_entry(dd, &mut plan);
            }
        }
        plan
    }

    pub fn close_all_except(&mut self, keep: Option<ToolbarDropdown>) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        for &dd in ToolbarDropdown::ALL {
            if Some(dd) == keep {
                continue;
            }
            if self.states[dd.index()].open {
                self.close_entry(dd, &mut plan);
            } else {
                self.states[dd.index()] = EntryState::default();
                push_unique(&mut plan.timers_to_cancel, dd);
            }
        }
        plan
    }

    pub fn force_close_all(&mut self) -> DropdownPlan {
        self.close_all_except(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_table_matches_alignment_and_policy_spec() {
        assert_eq!(ToolbarDropdown::COUNT, 10);
        assert_eq!(ToolbarDropdown::ALL.len(), ToolbarDropdown::COUNT);
        for (i, &dd) in ToolbarDropdown::ALL.iter().enumerate() {
            assert_eq!(dd.index(), i);
        }

        let cases = [
            (
                ToolbarDropdown::Sound,
                ToolbarDropdownSpec {
                    align: DropdownAlign::Start,
                    width: 220,
                    scroll_bounds: None,
                    focus_protected: false,
                    closes_rec_on_click: false,
                    blocks_hover_when_rec_open: false,
                    blocked_while_recording: false,
                },
            ),
            (
                ToolbarDropdown::Transpose,
                ToolbarDropdownSpec {
                    align: DropdownAlign::Start,
                    width: 128,
                    scroll_bounds: None,
                    focus_protected: true,
                    closes_rec_on_click: false,
                    blocks_hover_when_rec_open: false,
                    blocked_while_recording: false,
                },
            ),
            (
                ToolbarDropdown::BiasSound,
                ToolbarDropdownSpec {
                    align: DropdownAlign::Start,
                    width: 220,
                    scroll_bounds: None,
                    focus_protected: false,
                    closes_rec_on_click: false,
                    blocks_hover_when_rec_open: false,
                    blocked_while_recording: false,
                },
            ),
            (
                ToolbarDropdown::Metronome,
                ToolbarDropdownSpec {
                    align: DropdownAlign::Start,
                    width: 232,
                    scroll_bounds: None,
                    focus_protected: false,
                    closes_rec_on_click: false,
                    blocks_hover_when_rec_open: false,
                    blocked_while_recording: false,
                },
            ),
            (
                ToolbarDropdown::Tuner,
                ToolbarDropdownSpec {
                    align: DropdownAlign::Start,
                    width: 248,
                    scroll_bounds: None,
                    focus_protected: false,
                    closes_rec_on_click: false,
                    blocks_hover_when_rec_open: false,
                    blocked_while_recording: true,
                },
            ),
            (
                ToolbarDropdown::Edit,
                ToolbarDropdownSpec {
                    align: DropdownAlign::End,
                    width: 310,
                    scroll_bounds: Some((84, 460)),
                    focus_protected: true,
                    closes_rec_on_click: true,
                    blocks_hover_when_rec_open: true,
                    blocked_while_recording: true,
                },
            ),
            (
                ToolbarDropdown::Looper,
                ToolbarDropdownSpec {
                    align: DropdownAlign::End,
                    width: 328,
                    scroll_bounds: Some((84, 340)),
                    focus_protected: true,
                    closes_rec_on_click: true,
                    blocks_hover_when_rec_open: true,
                    blocked_while_recording: true,
                },
            ),
            (
                ToolbarDropdown::Practice,
                ToolbarDropdownSpec {
                    align: DropdownAlign::End,
                    width: 430,
                    scroll_bounds: None,
                    focus_protected: true,
                    closes_rec_on_click: true,
                    blocks_hover_when_rec_open: true,
                    blocked_while_recording: true,
                },
            ),
            (
                ToolbarDropdown::PracticeHub,
                ToolbarDropdownSpec {
                    align: DropdownAlign::End,
                    width: 440,
                    scroll_bounds: None,
                    focus_protected: true,
                    closes_rec_on_click: true,
                    blocks_hover_when_rec_open: true,
                    blocked_while_recording: true,
                },
            ),
            (
                ToolbarDropdown::Recall,
                ToolbarDropdownSpec {
                    align: DropdownAlign::Start,
                    width: 480,
                    scroll_bounds: None,
                    focus_protected: true,
                    closes_rec_on_click: false,
                    blocks_hover_when_rec_open: true,
                    blocked_while_recording: true,
                },
            ),
        ];

        for (dd, expected) in cases {
            assert_eq!(dd.spec(), &expected, "spec mismatch for {dd:?}");
        }

        // Recall Start-aligned popover clamps cleanly inside the minimum 520px card width.
        let pos_520 = compute_floating_dropdown_pos(
            16.0,
            16.0,
            80.0,
            28.0,
            ToolbarDropdown::Recall.spec().width,
            520,
            420,
            0,
            0,
            420,
            ToolbarDropdown::Recall.spec().align,
        );
        assert_eq!(pos_520.margin_start, 16);
        assert_eq!(pos_520.margin_end, 0);
        assert!(
            pos_520.margin_start + ToolbarDropdown::Recall.spec().width <= 520 - DROPDOWN_EDGE_PAD
        );
    }

    #[test]
    fn placement_geometry_and_constants_clamp_across_window_sizes() {
        assert_eq!(HOVER_CLOSE_DELAY_MS, 160);
        assert_eq!(DROPDOWN_GAP_Y, 4.0);
        assert_eq!(DROPDOWN_EDGE_PAD, 12);
        assert_eq!(DROPDOWN_BOTTOM_PAD, 16);

        // Right-aligned button near right side of an 860x600 window.
        let pos = compute_floating_dropdown_pos(
            750.0,
            96.0,
            26.0,
            30.0,
            310,
            860,
            600,
            62,
            84,
            460,
            ToolbarDropdown::Edit.spec().align,
        );
        assert_eq!(
            pos,
            DropdownPos {
                margin_start: 0,
                margin_end: 84,  // 860 - (750 + 26)
                margin_top: 130, // 96 + 30 + 4
                max_height: 392, // 600 - 130 - 16 - 62
            }
        );

        // Button flush with right edge: margin_end clamped to DROPDOWN_EDGE_PAD.
        let clamped_r = compute_floating_dropdown_pos(
            830.0,
            96.0,
            26.0,
            30.0,
            310,
            860,
            600,
            62,
            84,
            460,
            DropdownAlign::End,
        );
        assert_eq!(clamped_r.margin_start, 0);
        assert_eq!(clamped_r.margin_end, 12);
        assert_eq!(clamped_r.margin_top, 130);
        assert_eq!(clamped_r.max_height, 392);

        // Left-aligned button near left edge: margin_start clamped to DROPDOWN_EDGE_PAD.
        let clamped_l = compute_floating_dropdown_pos(
            4.0,
            96.0,
            26.0,
            30.0,
            220,
            860,
            600,
            0,
            84,
            320,
            ToolbarDropdown::Sound.spec().align,
        );
        assert_eq!(clamped_l.margin_start, 12);
        assert_eq!(clamped_l.margin_end, 0);
        assert_eq!(clamped_l.margin_top, 130);
        assert_eq!(clamped_l.max_height, 320);

        // End-aligned button near left edge: margin_end clamped so left edge stays >= edge pad.
        let end_near_left = compute_floating_dropdown_pos(
            20.0,
            96.0,
            26.0,
            30.0,
            310,
            860,
            600,
            62,
            84,
            460,
            DropdownAlign::End,
        );
        assert_eq!(end_near_left.margin_start, 0);
        assert_eq!(end_near_left.margin_end, 538); // 860 - 310 - 12

        // min_h clamping on a short overlay.
        let short_h = compute_floating_dropdown_pos(
            400.0,
            50.0,
            30.0,
            28.0,
            200,
            860,
            200,
            40,
            84,
            320,
            DropdownAlign::Start,
        );
        assert_eq!(
            short_h,
            DropdownPos {
                margin_start: 400,
                margin_end: 0,
                margin_top: 82, // 50 + 28 + 4
                max_height: 84, // clamped up to min_h
            }
        );

        // Narrow window barely wider than dropdown: falls back to [0, overlay_w - dropdown_w].
        let narrow = compute_floating_dropdown_pos(
            200.0,
            80.0,
            26.0,
            30.0,
            310,
            320,
            400,
            62,
            84,
            460,
            DropdownAlign::End,
        );
        assert_eq!(narrow.margin_start, 0);
        assert_eq!(narrow.margin_end, 10);

        // Tiny window narrower than dropdown: margins stay at 0 instead of negative.
        let tiny = compute_floating_dropdown_pos(
            100.0,
            0.0,
            26.0,
            30.0,
            310,
            250,
            400,
            62,
            84,
            460,
            DropdownAlign::End,
        );
        assert_eq!(tiny.margin_start, 0);
        assert_eq!(tiny.margin_end, 0);
        assert_eq!(tiny.margin_top, 34);
    }

    #[test]
    fn hover_lifecycle_handles_button_to_drawer_transition_and_timer_close() {
        let mut mgr = ToolbarDropdownManager::default();
        let ctx = DropdownContext::default();
        assert_eq!(mgr.first_open(), None);

        // Hover enter opens unpinned, cancels any stale timer, refreshes button.
        let p = mgr.on_hover_enter_btn(ToolbarDropdown::Sound, ctx);
        assert_eq!(p.to_open, Some(ToolbarDropdown::Sound));
        assert!(p.to_close.is_empty());
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Sound]);
        assert!(p.timers_to_start.is_empty());
        assert_eq!(p.refresh_buttons, vec![ToolbarDropdown::Sound]);
        assert!(mgr.is_open(ToolbarDropdown::Sound));
        assert!(!mgr.is_pinned(ToolbarDropdown::Sound));
        assert_eq!(mgr.first_open(), Some(ToolbarDropdown::Sound));

        // Leave button schedules timer.
        let p = mgr.on_hover_leave_btn(ToolbarDropdown::Sound, ctx);
        assert_eq!(p.timers_to_start, vec![ToolbarDropdown::Sound]);

        // Enter drawer cancels timer; timer firing now does not close.
        let p = mgr.on_hover_enter_drawer(ToolbarDropdown::Sound);
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Sound]);
        let p = mgr.on_hover_timer_fire(ToolbarDropdown::Sound, ctx);
        assert!(p.to_close.is_empty());
        assert!(mgr.is_open(ToolbarDropdown::Sound));

        // Leave drawer schedules timer; timer firing closes and emits cleanup.
        let p = mgr.on_hover_leave_drawer(ToolbarDropdown::Sound, ctx);
        assert_eq!(p.timers_to_start, vec![ToolbarDropdown::Sound]);
        let p = mgr.on_hover_timer_fire(ToolbarDropdown::Sound, ctx);
        assert_eq!(p.to_close, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.clear_focus_if_inside, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.refresh_buttons, vec![ToolbarDropdown::Sound]);
        assert!(!mgr.is_open(ToolbarDropdown::Sound));
        assert_eq!(mgr.first_open(), None);

        // Re-hovering already open dropdown cancels timer without re-opening.
        let _ = mgr.on_hover_enter_btn(ToolbarDropdown::Metronome, ctx);
        let p = mgr.on_hover_enter_btn(ToolbarDropdown::Metronome, ctx);
        assert_eq!(p.to_open, None);
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Metronome]);
        assert!(p.refresh_buttons.is_empty());
    }

    #[test]
    fn click_pins_hover_open_without_reopen_and_unpins_on_second_click() {
        let mut mgr = ToolbarDropdownManager::default();
        let ctx = DropdownContext::default();

        // Hover-open Sound first, then click to pin.
        let _ = mgr.on_hover_enter_btn(ToolbarDropdown::Sound, ctx);
        let p = mgr.on_click_toggle_pin(ToolbarDropdown::Sound, ctx);
        assert_eq!(p.to_open, None);
        assert!(p.to_close.is_empty());
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.refresh_buttons, vec![ToolbarDropdown::Sound]);
        assert!(p.close_songs);
        assert!(p.close_app_settings);
        assert!(p.close_tab_popups);
        assert!(!p.close_recording);
        assert!(mgr.is_open(ToolbarDropdown::Sound));
        assert!(mgr.is_pinned(ToolbarDropdown::Sound));

        // Leaving button and firing timer does not close a pinned dropdown.
        let p = mgr.on_hover_leave_btn(ToolbarDropdown::Sound, ctx);
        assert!(p.timers_to_start.is_empty());
        let p = mgr.on_hover_timer_fire(ToolbarDropdown::Sound, ctx);
        assert!(p.to_close.is_empty());
        assert!(mgr.is_open(ToolbarDropdown::Sound));

        // Second click unpins and closes.
        let p = mgr.on_click_toggle_pin(ToolbarDropdown::Sound, ctx);
        assert_eq!(p.to_close, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.clear_focus_if_inside, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.refresh_buttons, vec![ToolbarDropdown::Sound]);
        assert!(!mgr.is_open(ToolbarDropdown::Sound));
        assert!(!mgr.is_pinned(ToolbarDropdown::Sound));

        // Explicit set_open(false) on already-closed dropdown is a no-op.
        assert_eq!(
            mgr.set_open(ToolbarDropdown::Sound, false, ctx),
            DropdownPlan::default()
        );

        // Explicit set_open(true) from closed opens and pins.
        let p = mgr.set_open(ToolbarDropdown::BiasSound, true, ctx);
        assert_eq!(p.to_open, Some(ToolbarDropdown::BiasSound));
        assert!(mgr.is_open(ToolbarDropdown::BiasSound));
        assert!(mgr.is_pinned(ToolbarDropdown::BiasSound));
        assert!(p.close_songs && p.close_app_settings && p.close_tab_popups);
    }

    #[test]
    fn single_open_enforces_hover_switch_pinned_block_and_click_override() {
        let mut mgr = ToolbarDropdownManager::default();
        let ctx = DropdownContext::default();

        // Unpinned hover-switch: hovering Transpose closes Sound and opens Transpose.
        let _ = mgr.on_hover_enter_btn(ToolbarDropdown::Sound, ctx);
        let p = mgr.on_hover_enter_btn(ToolbarDropdown::Transpose, ctx);
        assert_eq!(p.to_close, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.to_open, Some(ToolbarDropdown::Transpose));
        assert!(p.timers_to_cancel.contains(&ToolbarDropdown::Sound));
        assert!(p.timers_to_cancel.contains(&ToolbarDropdown::Transpose));
        assert_eq!(p.clear_focus_if_inside, vec![ToolbarDropdown::Sound]);
        assert!(p.refresh_buttons.contains(&ToolbarDropdown::Sound));
        assert!(p.refresh_buttons.contains(&ToolbarDropdown::Transpose));
        assert!(!mgr.is_open(ToolbarDropdown::Sound));
        assert!(mgr.is_open(ToolbarDropdown::Transpose));

        // Pin Transpose: hovering Metronome is blocked, Transpose stays open,
        // and Metronome's stale timer is still canceled while btn_hovered is recorded.
        let _ = mgr.on_click_toggle_pin(ToolbarDropdown::Transpose, ctx);
        let p = mgr.on_hover_enter_btn(ToolbarDropdown::Metronome, ctx);
        assert_eq!(p.to_open, None);
        assert!(p.to_close.is_empty());
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Metronome]);
        assert!(mgr.is_open(ToolbarDropdown::Transpose));
        assert!(!mgr.is_open(ToolbarDropdown::Metronome));

        // Clicking Metronome overrides pinned Transpose cleanly.
        let p = mgr.on_click_toggle_pin(ToolbarDropdown::Metronome, ctx);
        assert_eq!(p.to_close, vec![ToolbarDropdown::Transpose]);
        assert_eq!(p.to_open, Some(ToolbarDropdown::Metronome));
        assert!(p.timers_to_cancel.contains(&ToolbarDropdown::Transpose));
        assert!(p.timers_to_cancel.contains(&ToolbarDropdown::Metronome));
        assert_eq!(p.clear_focus_if_inside, vec![ToolbarDropdown::Transpose]);
        assert!(p.refresh_buttons.contains(&ToolbarDropdown::Transpose));
        assert!(p.refresh_buttons.contains(&ToolbarDropdown::Metronome));
        assert!(!mgr.is_open(ToolbarDropdown::Transpose));
        assert!(mgr.is_open(ToolbarDropdown::Metronome));
        assert!(mgr.is_pinned(ToolbarDropdown::Metronome));
        assert_eq!(
            ToolbarDropdown::ALL
                .iter()
                .filter(|&&d| mgr.is_open(d))
                .count(),
            1
        );
    }

    #[test]
    fn focus_protection_and_focus_leave_apply_uniformly_to_input_dropdowns() {
        for dd in [
            ToolbarDropdown::Transpose,
            ToolbarDropdown::Edit,
            ToolbarDropdown::Looper,
        ] {
            let mut mgr = ToolbarDropdownManager::default();
            let idle = DropdownContext::default();
            let focused = DropdownContext {
                focused_or_editing_dropdown: Some(dd),
                ..Default::default()
            };

            let _ = mgr.on_hover_enter_btn(dd, idle);
            // Leaving button while focused suppresses close timer.
            let p = mgr.on_hover_leave_btn(dd, focused);
            assert!(p.timers_to_start.is_empty(), "{dd:?} should suppress timer");
            let p = mgr.on_hover_timer_fire(dd, focused);
            assert!(p.to_close.is_empty(), "{dd:?} should resist timer fire");

            // Hovering another dropdown while focused is blocked (single-open invariant).
            let other = if dd == ToolbarDropdown::Sound {
                ToolbarDropdown::Metronome
            } else {
                ToolbarDropdown::Sound
            };
            let p = mgr.on_hover_enter_btn(other, focused);
            assert_eq!(p.to_open, None, "{dd:?} focus should block {other:?}");
            assert!(p.to_close.is_empty());
            assert!(mgr.is_open(dd));
            assert!(!mgr.is_open(other));

            // Focus leave while still focused does not schedule timer.
            assert!(mgr.on_focus_leave(dd, focused).timers_to_start.is_empty());

            // Focus leave once unfocused & unhovered schedules close timer.
            let p = mgr.on_focus_leave(dd, idle);
            assert_eq!(p.timers_to_start, vec![dd]);
            let p = mgr.on_hover_timer_fire(dd, idle);
            assert_eq!(p.to_close, vec![dd]);
            assert_eq!(p.clear_focus_if_inside, vec![dd]);
            assert!(!mgr.is_open(dd));

            // Clicking another dropdown overrides focused unpinned dropdown and clears focus.
            let _ = mgr.on_hover_enter_btn(dd, idle);
            let p = mgr.on_click_toggle_pin(other, focused);
            assert_eq!(p.to_close, vec![dd]);
            assert_eq!(p.clear_focus_if_inside, vec![dd]);
            assert_eq!(p.to_open, Some(other));

            // Pinned dropdown does not schedule timer on focus leave.
            let _ = mgr.on_click_toggle_pin(dd, idle);
            assert!(mgr.on_focus_leave(dd, idle).timers_to_start.is_empty());
        }

        // Non-focus-protected dropdown (Sound) is not protected even if named in ctx.
        let mut mgr = ToolbarDropdownManager::default();
        let sound_ctx = DropdownContext {
            focused_or_editing_dropdown: Some(ToolbarDropdown::Sound),
            ..Default::default()
        };
        let _ = mgr.on_hover_enter_btn(ToolbarDropdown::Sound, sound_ctx);
        let p = mgr.on_hover_leave_btn(ToolbarDropdown::Sound, sound_ctx);
        assert_eq!(p.timers_to_start, vec![ToolbarDropdown::Sound]);
        let p = mgr.on_hover_enter_btn(ToolbarDropdown::Metronome, sound_ctx);
        assert_eq!(p.to_close, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.to_open, Some(ToolbarDropdown::Metronome));
    }

    #[test]
    fn recording_mode_rules_govern_idle_drawer_active_capture_and_start_hook() {
        let rec_idle = DropdownContext {
            rec_open: true,
            ..Default::default()
        };
        let rec_running = DropdownContext {
            rec_open: true,
            rec_running: true,
            ..Default::default()
        };

        // Idle Recording drawer: Edit/Looper block hover, allow click with close_recording = true.
        for dd in [ToolbarDropdown::Edit, ToolbarDropdown::Looper] {
            let mut mgr = ToolbarDropdownManager::default();
            let p = mgr.on_hover_enter_btn(dd, rec_idle);
            assert_eq!(p.to_open, None, "{dd:?} hover should block when rec_open");
            assert_eq!(p.timers_to_cancel, vec![dd]);
            assert!(!mgr.is_open(dd));

            let p = mgr.on_click_toggle_pin(dd, rec_idle);
            assert_eq!(p.to_open, Some(dd));
            assert!(
                p.close_recording,
                "{dd:?} click should close Recording drawer"
            );
            assert!(mgr.is_open(dd) && mgr.is_pinned(dd));
        }

        // Idle Recording drawer: the other five allow hover and click without closing Recording.
        for dd in [
            ToolbarDropdown::Sound,
            ToolbarDropdown::Transpose,
            ToolbarDropdown::BiasSound,
            ToolbarDropdown::Metronome,
            ToolbarDropdown::Tuner,
        ] {
            let mut mgr = ToolbarDropdownManager::default();
            let p = mgr.on_hover_enter_btn(dd, rec_idle);
            assert_eq!(p.to_open, Some(dd));
            let p = mgr.on_click_toggle_pin(dd, rec_idle);
            assert!(
                !p.close_recording,
                "{dd:?} click must not close Recording drawer"
            );
            assert!(mgr.is_open(dd) && mgr.is_pinned(dd));
        }

        // Active recording: Edit/Looper/Tuner block hover, click, and set_open(true).
        for dd in [
            ToolbarDropdown::Edit,
            ToolbarDropdown::Looper,
            ToolbarDropdown::Tuner,
        ] {
            let mut mgr = ToolbarDropdownManager::default();
            let p = mgr.on_hover_enter_btn(dd, rec_running);
            assert_eq!(p.to_open, None);
            assert_eq!(p.timers_to_cancel, vec![dd]);
            assert!(!mgr.is_open(dd));

            let p = mgr.on_click_toggle_pin(dd, rec_running);
            assert_eq!(p, DropdownPlan::default());
            assert!(!mgr.is_open(dd));

            let p = mgr.set_open(dd, true, rec_running);
            assert_eq!(p, DropdownPlan::default());
            assert!(!mgr.is_open(dd));

            // Starting recording while open closes the blocked dropdown cleanly.
            let _ = mgr.on_click_toggle_pin(dd, DropdownContext::default());
            assert!(mgr.is_open(dd));
            let p = mgr.on_recording_started();
            assert_eq!(p.to_close, vec![dd]);
            assert_eq!(p.timers_to_cancel, vec![dd]);
            assert_eq!(p.clear_focus_if_inside, vec![dd]);
            assert_eq!(p.refresh_buttons, vec![dd]);
            assert!(!mgr.is_open(dd));
        }

        // Active recording: other four remain usable and untouched by on_recording_started.
        for dd in [
            ToolbarDropdown::Sound,
            ToolbarDropdown::Transpose,
            ToolbarDropdown::BiasSound,
            ToolbarDropdown::Metronome,
        ] {
            let mut mgr = ToolbarDropdownManager::default();
            let p = mgr.on_hover_enter_btn(dd, rec_running);
            assert_eq!(p.to_open, Some(dd));
            let p = mgr.on_click_toggle_pin(dd, rec_running);
            assert!(!p.close_recording);
            assert!(mgr.is_open(dd) && mgr.is_pinned(dd));
            assert_eq!(mgr.on_recording_started(), DropdownPlan::default());
            assert!(mgr.is_open(dd) && mgr.is_pinned(dd));
        }
    }

    #[test]
    fn external_modal_outside_click_close_all_except_and_force_close_all() {
        let mut mgr = ToolbarDropdownManager::default();
        let modal = DropdownContext {
            external_modal_open: true,
            ..Default::default()
        };
        let idle = DropdownContext::default();

        // External modal blocks hover-open (still cancels timer) while click opens & closes modals.
        let p = mgr.on_hover_enter_btn(ToolbarDropdown::Sound, modal);
        assert_eq!(p.to_open, None);
        assert_eq!(p.timers_to_cancel, vec![ToolbarDropdown::Sound]);
        assert!(!mgr.is_open(ToolbarDropdown::Sound));

        let p = mgr.on_click_toggle_pin(ToolbarDropdown::Sound, modal);
        assert_eq!(p.to_open, Some(ToolbarDropdown::Sound));
        assert!(p.close_songs && p.close_app_settings && p.close_tab_popups);
        assert!(mgr.is_open(ToolbarDropdown::Sound));

        // Outside-click target resolution ignores clicks inside anchor or drawer.
        assert_eq!(
            mgr.dropdown_to_close_on_outside_click(|dd| dd == ToolbarDropdown::Sound),
            None
        );
        assert_eq!(
            mgr.dropdown_to_close_on_outside_click(|_| false),
            Some(ToolbarDropdown::Sound)
        );

        // close_all_except(Some(Sound)) preserves Sound and cancels timers for other dropdowns.
        let p = mgr.close_all_except(Some(ToolbarDropdown::Sound));
        assert!(p.to_close.is_empty());
        assert!(p.clear_focus_if_inside.is_empty());
        assert!(p.refresh_buttons.is_empty());
        assert!(!p.timers_to_cancel.contains(&ToolbarDropdown::Sound));
        assert!(p.timers_to_cancel.contains(&ToolbarDropdown::Edit));
        assert!(mgr.is_open(ToolbarDropdown::Sound));
        assert!(mgr.is_pinned(ToolbarDropdown::Sound));

        // close_all_except(Some(Edit)) closes Sound and emits cleanup for Sound.
        let p = mgr.close_all_except(Some(ToolbarDropdown::Edit));
        assert_eq!(p.to_close, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.clear_focus_if_inside, vec![ToolbarDropdown::Sound]);
        assert_eq!(p.refresh_buttons, vec![ToolbarDropdown::Sound]);
        assert!(p.timers_to_cancel.contains(&ToolbarDropdown::Sound));
        assert!(!p.timers_to_cancel.contains(&ToolbarDropdown::Edit));
        assert!(!mgr.is_open(ToolbarDropdown::Sound));

        // force_close_all resets open state, clears hover/pin flags, cancels all timers.
        let _ = mgr.on_hover_enter_btn(ToolbarDropdown::Looper, idle);
        let p = mgr.force_close_all();
        assert_eq!(p.to_close, vec![ToolbarDropdown::Looper]);
        assert_eq!(p.clear_focus_if_inside, vec![ToolbarDropdown::Looper]);
        assert_eq!(p.refresh_buttons, vec![ToolbarDropdown::Looper]);
        assert_eq!(p.timers_to_cancel.len(), ToolbarDropdown::COUNT);
        assert_eq!(mgr.first_open(), None);
        assert_eq!(mgr.dropdown_to_close_on_outside_click(|_| false), None);

        // Hover-blocked btn_hovered flag is also reset by force_close_all.
        let _ = mgr.on_click_toggle_pin(ToolbarDropdown::Sound, idle);
        let _ = mgr.on_hover_enter_btn(ToolbarDropdown::Transpose, idle);
        let _ = mgr.force_close_all();
        let _ = mgr.on_hover_enter_btn(ToolbarDropdown::Sound, idle);
        assert_eq!(
            mgr.on_hover_timer_fire(ToolbarDropdown::Transpose, idle)
                .to_close,
            Vec::<ToolbarDropdown>::new()
        );
    }
}
