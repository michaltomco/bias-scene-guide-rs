//! Headless coordinator, single declarative descriptor table, placement geometry,
//! parent-child submenu tracking, and Escape/click-away precedence for every
//! popover, sheet, modal, and floating submenu in Maple.

pub const HOVER_CLOSE_DELAY_MS: u64 = 160;
pub const DROPDOWN_GAP_Y: f64 = 4.0;
pub const DROPDOWN_EDGE_PAD: i32 = 12;
pub const DROPDOWN_BOTTOM_PAD: i32 = 16;

/// Visual & interaction tier for every overlay surface in Maple.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayTier {
    /// Small floating tool popover anchored directly to its trigger button (no scrim).
    Tier1Popover,
    /// Workspace drawer/sheet mounted in `SheetHost` with a click-to-dismiss scrim.
    Tier2Sheet,
    /// Blocking dialog mounted over a scrim (optionally dismissible on scrim click).
    Modal,
    /// Floating submenu mounted over its parent popover (no scrim).
    Submenu,
}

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

/// Closed identifier enum covering every popover, sheet, modal, and floating submenu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayId {
    // Tier 1 Popovers
    Sound,
    AudioMix,
    BiasSound,
    Metronome,
    Tuner,
    Edit,
    Looper,
    PracticeHub,
    Recall,
    AppSettings,
    InstrumentDetection,
    TabSettings,
    CompactOverflow,
    PlaylistQueue,
    RecScenePicker,
    RecTabParts,
    // Tier 2 Sheets
    Songs,
    Practice,
    // Modals
    SeparateAudioMixes,
    SessionSummary,
    InstrumentCalibration,
    // Floating Submenus
    BiasPresets,
    BiasSinks,
    TabParts,
    TunerPresets,
}

/// Single declarative policy descriptor for an [`OverlayId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlaySpec {
    pub tier: OverlayTier,
    pub parent: Option<OverlayId>,
    pub align: DropdownAlign,
    pub width: i32,
    pub scroll_bounds: Option<(i32, i32)>,
    pub open_on_hover: bool,
    pub scrim_visible: bool,
    pub dismiss_on_scrim_click: bool,
    pub compact_only: bool,
    pub focus_protected: bool,
    pub closes_rec_on_click: bool,
    pub blocks_hover_when_rec_open: bool,
    pub blocked_while_recording: bool,
}

impl OverlayId {
    pub const COUNT: usize = 25;

    pub const ALL: &'static [OverlayId] = &[
        Self::Sound,
        Self::AudioMix,
        Self::BiasSound,
        Self::Metronome,
        Self::Tuner,
        Self::Edit,
        Self::Looper,
        Self::PracticeHub,
        Self::Recall,
        Self::AppSettings,
        Self::TabSettings,
        Self::CompactOverflow,
        Self::PlaylistQueue,
        Self::RecScenePicker,
        Self::RecTabParts,
        Self::Songs,
        Self::Practice,
        Self::SeparateAudioMixes,
        Self::SessionSummary,
        Self::BiasPresets,
        Self::BiasSinks,
        Self::TabParts,
        Self::TunerPresets,
        Self::InstrumentDetection,
        Self::InstrumentCalibration,
    ];

    /// Primary popovers and hover-enabled sheets coordinated by the hover/pin state machine.
    pub const TOOLBAR_POPOVERS: &'static [OverlayId] = &[
        Self::Sound,
        Self::AudioMix,
        Self::BiasSound,
        Self::Metronome,
        Self::Tuner,
        Self::Edit,
        Self::Looper,
        Self::Practice,
        Self::PracticeHub,
        Self::Recall,
        Self::AppSettings,
        Self::InstrumentDetection,
        Self::TabSettings,
    ];

    /// Floating child submenus mounted over their parent popover.
    pub const SUBMENUS: &'static [OverlayId] = &[
        Self::BiasPresets,
        Self::BiasSinks,
        Self::TabParts,
        Self::TunerPresets,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Sound => 0,
            Self::AudioMix => 1,
            Self::BiasSound => 2,
            Self::Metronome => 3,
            Self::Tuner => 4,
            Self::Edit => 5,
            Self::Looper => 6,
            Self::PracticeHub => 7,
            Self::Recall => 8,
            Self::AppSettings => 9,
            Self::TabSettings => 10,
            Self::CompactOverflow => 11,
            Self::PlaylistQueue => 12,
            Self::RecScenePicker => 13,
            Self::RecTabParts => 14,
            Self::Songs => 15,
            Self::Practice => 16,
            Self::SeparateAudioMixes => 17,
            Self::SessionSummary => 18,
            Self::BiasPresets => 19,
            Self::BiasSinks => 20,
            Self::TabParts => 21,
            Self::TunerPresets => 22,
            Self::InstrumentDetection => 23,
            Self::InstrumentCalibration => 24,
        }
    }

    pub const fn tier(self) -> OverlayTier {
        self.spec().tier
    }

    pub const fn parent(self) -> Option<OverlayId> {
        self.spec().parent
    }

    pub const fn is_submenu(self) -> bool {
        matches!(self.tier(), OverlayTier::Submenu)
    }

    pub const fn is_toolbar_popover(self) -> bool {
        matches!(
            self,
            Self::Sound
                | Self::AudioMix
                | Self::BiasSound
                | Self::Metronome
                | Self::Tuner
                | Self::Edit
                | Self::Looper
                | Self::Practice
                | Self::PracticeHub
                | Self::Recall
                | Self::AppSettings
                | Self::InstrumentDetection
                | Self::TabSettings
        )
    }

    pub const fn spec(self) -> &'static OverlaySpec {
        const SPECS: [OverlaySpec; OverlayId::COUNT] = [
            // Sound
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 220,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // AudioMix
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 358,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // BiasSound
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::End,
                width: 260,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // Metronome
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 232,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // Tuner
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::End,
                width: 340,
                scroll_bounds: Some((120, 420)),
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: true,
            },
            // Edit
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::End,
                width: 310,
                scroll_bounds: Some((84, 460)),
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // Looper
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 328,
                scroll_bounds: Some((84, 340)),
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // PracticeHub (header `Practice` popover: Routines | Licks)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::End,
                width: 440,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // Recall (Recall Buffer popover)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::End,
                width: 480,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // AppSettings (header top-right gear popover)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::End,
                width: 292,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // TabSettings (left-toolbar Tabs popover: Parts, .gp, Unroll, Offset, Sync Anchors)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 280,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: true,
            },
            // CompactOverflow (< 680px swap-in-place)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 240,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: true,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // PlaylistQueue (routine/playlist dock queue popover)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 0,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // RecScenePicker (recording scene assignment popover)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 0,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: true,
            },
            // RecTabParts (recording tab part selector popover)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::Start,
                width: 0,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // Songs (Tier 2 sheet)
            OverlaySpec {
                tier: OverlayTier::Tier2Sheet,
                parent: None,
                align: DropdownAlign::Start,
                width: 560,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: true,
                dismiss_on_scrim_click: true,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: true,
            },
            // Practice (Tier 2 sheet, hover preview + auto-pin on click inside)
            OverlaySpec {
                tier: OverlayTier::Tier2Sheet,
                parent: None,
                align: DropdownAlign::End,
                width: 430,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: true,
                dismiss_on_scrim_click: true,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: true,
                blocks_hover_when_rec_open: true,
                blocked_while_recording: true,
            },
            // SeparateAudioMixes (modal, click outside dismisses)
            OverlaySpec {
                tier: OverlayTier::Modal,
                parent: None,
                align: DropdownAlign::Start,
                width: 420,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: true,
                dismiss_on_scrim_click: true,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // SessionSummary (modal, explicit button required)
            OverlaySpec {
                tier: OverlayTier::Modal,
                parent: None,
                align: DropdownAlign::Start,
                width: 460,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: true,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // BiasPresets (floating submenu under BiasSound)
            OverlaySpec {
                tier: OverlayTier::Submenu,
                parent: Some(OverlayId::BiasSound),
                align: DropdownAlign::End,
                width: 268,
                scroll_bounds: Some((80, 210)),
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // BiasSinks (floating submenu under BiasSound)
            OverlaySpec {
                tier: OverlayTier::Submenu,
                parent: Some(OverlayId::BiasSound),
                align: DropdownAlign::End,
                width: 268,
                scroll_bounds: Some((80, 160)),
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // TabParts (floating submenu under TabSettings)
            OverlaySpec {
                tier: OverlayTier::Submenu,
                parent: Some(OverlayId::TabSettings),
                align: DropdownAlign::Start,
                width: 280,
                scroll_bounds: Some((80, 220)),
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // TunerPresets (floating submenu under Tuner)
            OverlaySpec {
                tier: OverlayTier::Submenu,
                parent: Some(OverlayId::Tuner),
                align: DropdownAlign::End,
                width: 340,
                scroll_bounds: Some((100, 260)),
                open_on_hover: false,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // InstrumentDetection (header pill popover)
            OverlaySpec {
                tier: OverlayTier::Tier1Popover,
                parent: None,
                align: DropdownAlign::End,
                width: 260,
                scroll_bounds: None,
                open_on_hover: true,
                scrim_visible: false,
                dismiss_on_scrim_click: false,
                compact_only: false,
                focus_protected: true,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
                blocked_while_recording: false,
            },
            // InstrumentCalibration (modal wizard)
            OverlaySpec {
                tier: OverlayTier::Modal,
                parent: None,
                align: DropdownAlign::Start,
                width: 440,
                scroll_bounds: None,
                open_on_hover: false,
                scrim_visible: true,
                dismiss_on_scrim_click: true,
                compact_only: false,
                focus_protected: false,
                closes_rec_on_click: false,
                blocks_hover_when_rec_open: false,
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
    pub help_mode_active: bool,
    pub hover_dropdowns_disabled: bool,
    pub focused_or_editing_dropdown: Option<OverlayId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EscapeContext {
    pub lick_preview_active: bool,
    pub tab_loop_pick_active: bool,
    pub editing_loop_active: bool,
    pub transpose_entry_focused: bool,
    pub songs_has_nested_view: bool,
    pub rec_open: bool,
    pub rec_running: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DropdownPlan {
    pub to_close: Vec<OverlayId>,
    pub to_close_submenus: Vec<OverlayId>,
    pub to_open: Option<OverlayId>,
    pub to_open_submenu: Option<OverlayId>,
    pub refresh_buttons: Vec<OverlayId>,
    pub close_tab_popups: bool,
    pub close_recording: bool,
    pub scrim_visible: bool,
    pub scrim_dismisses: bool,
    pub timers_to_cancel: Vec<OverlayId>,
    pub timers_to_start: Vec<OverlayId>,
    pub clear_focus_if_inside: Vec<OverlayId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EscapeAction {
    None,
    PopSongsSheetView,
    StopLickPreview,
    CancelTabLoopPick,
    CancelLoopRename,
    UnfocusTransposeEntry,
    CloseRecording,
    ApplyPlan(DropdownPlan),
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
    states: [EntryState; OverlayId::COUNT],
    tabs_open: bool,
}

fn push_unique(list: &mut Vec<OverlayId>, id: OverlayId) {
    if !list.contains(&id) {
        list.push(id);
    }
}

impl ToolbarDropdownManager {
    /// Returns whether the given overlay (popover, sheet, modal, or submenu) is open.
    pub fn is_open(&self, id: OverlayId) -> bool {
        self.states[id.index()].open
    }

    pub fn is_pinned(&self, id: OverlayId) -> bool {
        self.states[id.index()].pinned
    }

    pub fn is_tabs_open(&self) -> bool {
        self.tabs_open
    }

    pub fn set_tabs_open(&mut self, open: bool) {
        self.tabs_open = open;
    }

    pub fn first_open(&self) -> Option<OverlayId> {
        OverlayId::TOOLBAR_POPOVERS
            .iter()
            .copied()
            .find(|&id| self.is_open(id))
    }

    pub fn active_overlay(&self) -> Option<OverlayId> {
        OverlayId::ALL
            .iter()
            .copied()
            .find(|&id| !id.is_submenu() && self.is_open(id))
    }

    pub fn open_submenu(&self) -> Option<OverlayId> {
        OverlayId::SUBMENUS
            .iter()
            .copied()
            .find(|&id| self.is_open(id))
    }

    pub fn has_open_submenu_for(&self, parent: OverlayId) -> bool {
        self.open_submenu()
            .is_some_and(|sm| sm.parent() == Some(parent))
    }

    /// Returns `(scrim_visible, scrim_dismisses)` for the currently active overlay.
    pub fn scrim_state(&self) -> (bool, bool) {
        match self.active_overlay() {
            Some(id) => {
                let spec = id.spec();
                (spec.scrim_visible, spec.dismiss_on_scrim_click)
            }
            None => (false, false),
        }
    }

    fn sync_plan_scrim(&self, plan: &mut DropdownPlan) {
        let (vis, dismiss) = self.scrim_state();
        plan.scrim_visible = vis;
        plan.scrim_dismisses = dismiss;
    }

    fn close_submenu_for_parent(&mut self, parent: OverlayId, plan: &mut DropdownPlan) {
        if let Some(sm) = self.open_submenu()
            && sm.parent() == Some(parent)
        {
            self.states[sm.index()] = EntryState::default();
            push_unique(&mut plan.to_close_submenus, sm);
        }
    }

    /// Opens an [`OverlayId`] with strict mutual exclusion across all primary tiers.
    /// For [`OverlayTier::Submenu`], delegates to [`Self::set_submenu_open`].
    pub fn open_overlay(&mut self, id: OverlayId, ctx: DropdownContext) -> DropdownPlan {
        if id.is_submenu() {
            return self.set_submenu_open(id, true, ctx);
        }
        if id.is_toolbar_popover() {
            return self.set_open(id, true, ctx);
        }
        if ctx.rec_running && id.spec().blocked_while_recording {
            let mut plan = DropdownPlan::default();
            self.sync_plan_scrim(&mut plan);
            return plan;
        }
        let was_open = self.states[id.index()].open;
        let mut plan = self.close_all_except(Some(id));
        plan.close_tab_popups = true;
        self.states[id.index()].open = true;
        self.states[id.index()].pinned = true;
        if !was_open {
            plan.to_open = Some(id);
        }
        push_unique(&mut plan.refresh_buttons, id);
        self.sync_plan_scrim(&mut plan);
        plan
    }

    /// Closes the specified [`OverlayId`] if it is currently active.
    pub fn close_overlay(&mut self, id: OverlayId) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if id.is_submenu() {
            if self.states[id.index()].open {
                self.states[id.index()] = EntryState::default();
                push_unique(&mut plan.to_close_submenus, id);
            }
            self.sync_plan_scrim(&mut plan);
            return plan;
        }
        if self.states[id.index()].open {
            self.close_entry(id, &mut plan);
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    /// Opens or closes a floating submenu, enforcing single-open submenu invariant
    /// and emitting hover-close timer updates on any previously open parent.
    pub fn set_submenu_open(
        &mut self,
        id: OverlayId,
        open: bool,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if !id.is_submenu() {
            self.sync_plan_scrim(&mut plan);
            return plan;
        }
        if open {
            if let Some(prev) = self.open_submenu()
                && prev != id
            {
                self.states[prev.index()] = EntryState::default();
                push_unique(&mut plan.to_close_submenus, prev);
                if let Some(prev_parent) = prev.parent()
                    && prev_parent != id.parent().unwrap_or(prev_parent)
                    && self.should_schedule_hover_close(prev_parent, ctx)
                {
                    push_unique(&mut plan.timers_to_start, prev_parent);
                }
            }
            self.states[id.index()].open = true;
            self.states[id.index()].pinned = true;
            plan.to_open_submenu = Some(id);
        } else if self.states[id.index()].open {
            self.states[id.index()] = EntryState::default();
            push_unique(&mut plan.to_close_submenus, id);
            if let Some(parent) = id.parent()
                && self.should_schedule_hover_close(parent, ctx)
            {
                push_unique(&mut plan.timers_to_start, parent);
            }
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    /// Closes any currently open floating submenu.
    pub fn close_all_submenus(&mut self, ctx: DropdownContext) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if let Some(sm) = self.open_submenu() {
            self.states[sm.index()] = EntryState::default();
            push_unique(&mut plan.to_close_submenus, sm);
            if let Some(parent) = sm.parent()
                && self.should_schedule_hover_close(parent, ctx)
            {
                push_unique(&mut plan.timers_to_start, parent);
            }
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    /// Handles pointer hover-enter for an [`OverlayId`] (honors `open_on_hover` and `help_mode_active`).
    #[cfg(test)]
    pub fn hover_enter_overlay(&mut self, id: OverlayId, ctx: DropdownContext) -> DropdownPlan {
        if id.is_toolbar_popover() {
            return self.on_hover_enter_btn(id, ctx);
        }
        let mut plan = DropdownPlan::default();
        self.sync_plan_scrim(&mut plan);
        plan
    }

    /// Auto-pins a hover-preview overlay (such as `Practice`) when the user clicks inside it.
    pub fn click_inside_overlay(&mut self, id: OverlayId) {
        if self.states[id.index()].open {
            self.states[id.index()].pinned = true;
        }
    }

    /// Dismisses the active overlay only if its policy allows scrim-click dismissal.
    pub fn on_scrim_click(&mut self) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if let Some(id) = self.active_overlay()
            && id.spec().dismiss_on_scrim_click
        {
            return self.close_overlay(id);
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    /// Single authoritative Escape precedence resolver across all overlay tiers and modes.
    pub fn on_escape(&mut self, ctx: EscapeContext) -> EscapeAction {
        let active = self.active_overlay();
        for priority in [
            OverlayId::SeparateAudioMixes,
            OverlayId::SessionSummary,
            OverlayId::InstrumentCalibration,
            OverlayId::CompactOverflow,
            OverlayId::PlaylistQueue,
        ] {
            if active == Some(priority) {
                return EscapeAction::ApplyPlan(self.close_overlay(priority));
            }
        }
        if ctx.lick_preview_active {
            return EscapeAction::StopLickPreview;
        }
        if ctx.tab_loop_pick_active {
            return EscapeAction::CancelTabLoopPick;
        }
        if ctx.editing_loop_active {
            return EscapeAction::CancelLoopRename;
        }
        if ctx.transpose_entry_focused {
            return EscapeAction::UnfocusTransposeEntry;
        }
        for rec_ov in [OverlayId::RecTabParts, OverlayId::RecScenePicker] {
            if active == Some(rec_ov) {
                return EscapeAction::ApplyPlan(self.close_overlay(rec_ov));
            }
        }
        if self.open_submenu().is_some() {
            let plan = self.close_all_submenus(DropdownContext {
                rec_open: ctx.rec_open,
                rec_running: ctx.rec_running,
                ..Default::default()
            });
            return EscapeAction::ApplyPlan(plan);
        }
        if let Some(id) = self.first_open() {
            return EscapeAction::ApplyPlan(self.close_overlay(id));
        }
        if active == Some(OverlayId::Songs) {
            if ctx.songs_has_nested_view {
                return EscapeAction::PopSongsSheetView;
            }
            return EscapeAction::ApplyPlan(self.close_overlay(OverlayId::Songs));
        }
        if ctx.rec_open && !ctx.rec_running {
            return EscapeAction::CloseRecording;
        }
        EscapeAction::None
    }

    /// Single authoritative outside-click dismissal resolver across all overlay tiers.
    /// `is_inside(id)` returns true if the click landed inside `id`'s anchor button or surface.
    pub fn on_outside_click(
        &mut self,
        is_inside: impl Fn(OverlayId) -> bool,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        // 1. Check floating submenu first. Clicking inside the submenu keeps both it and its parent open.
        if let Some(sm) = self.open_submenu() {
            if is_inside(sm) {
                let mut plan = DropdownPlan::default();
                self.sync_plan_scrim(&mut plan);
                return plan;
            }
            if sm.parent().is_some_and(&is_inside) {
                return self.set_submenu_open(sm, false, ctx);
            }
        }

        // 2. Check the active primary overlay (popover, sheet, or modal).
        if let Some(active) = self.active_overlay() {
            let inside_child = self
                .open_submenu()
                .is_some_and(|sm| sm.parent() == Some(active) && is_inside(sm));
            if !is_inside(active) && !inside_child {
                let should_close = match active.tier() {
                    OverlayTier::Modal => active.spec().dismiss_on_scrim_click,
                    OverlayTier::Tier2Sheet | OverlayTier::Tier1Popover => true,
                    OverlayTier::Submenu => false,
                };
                if should_close {
                    return self.close_overlay(active);
                }
            }
        }

        let mut plan = DropdownPlan::default();
        self.sync_plan_scrim(&mut plan);
        plan
    }

    fn close_entry(&mut self, id: OverlayId, plan: &mut DropdownPlan) {
        self.states[id.index()] = EntryState::default();
        self.close_submenu_for_parent(id, plan);
        push_unique(&mut plan.to_close, id);
        if id.is_toolbar_popover() {
            push_unique(&mut plan.timers_to_cancel, id);
            push_unique(&mut plan.clear_focus_if_inside, id);
            push_unique(&mut plan.refresh_buttons, id);
        } else {
            push_unique(&mut plan.refresh_buttons, id);
        }
    }

    fn is_focus_protected(which: OverlayId, ctx: DropdownContext) -> bool {
        which.spec().focus_protected && ctx.focused_or_editing_dropdown == Some(which)
    }

    fn should_schedule_hover_close(&self, which: OverlayId, ctx: DropdownContext) -> bool {
        let st = self.states[which.index()];
        which.is_toolbar_popover()
            && st.open
            && !st.pinned
            && !st.btn_hovered
            && !st.drawer_hovered
            && !self.has_open_submenu_for(which)
            && !Self::is_focus_protected(which, ctx)
    }

    pub fn on_click_toggle_pin(&mut self, which: OverlayId, ctx: DropdownContext) -> DropdownPlan {
        let want_open = !self.states[which.index()].pinned;
        self.set_open(which, want_open, ctx)
    }

    pub fn set_open(&mut self, which: OverlayId, open: bool, ctx: DropdownContext) -> DropdownPlan {
        if !which.is_toolbar_popover() {
            return if open {
                self.open_overlay(which, ctx)
            } else {
                self.close_overlay(which)
            };
        }
        let mut plan = DropdownPlan::default();
        if !open {
            if self.states[which.index()].open {
                self.close_entry(which, &mut plan);
            }
            self.sync_plan_scrim(&mut plan);
            return plan;
        }
        if ctx.rec_running && which.spec().blocked_while_recording {
            self.sync_plan_scrim(&mut plan);
            return plan;
        }
        plan.close_tab_popups = true;
        plan.close_recording = which.spec().closes_rec_on_click && ctx.rec_open;
        push_unique(&mut plan.timers_to_cancel, which);
        for &other in OverlayId::ALL {
            if other != which && !other.is_submenu() && self.states[other.index()].open {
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
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn on_hover_enter_btn(&mut self, which: OverlayId, ctx: DropdownContext) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].btn_hovered = true;
        push_unique(&mut plan.timers_to_cancel, which);
        let blocked_by_policy = ctx.external_modal_open
            || ctx.help_mode_active
            || ctx.hover_dropdowns_disabled
            || !which.spec().open_on_hover
            || (ctx.rec_running && which.spec().blocked_while_recording)
            || (ctx.rec_open && which.spec().blocks_hover_when_rec_open);
        let blocked_by_other = OverlayId::ALL.iter().copied().any(|other| {
            other != which
                && !other.is_submenu()
                && self.states[other.index()].open
                && (self.states[other.index()].pinned || Self::is_focus_protected(other, ctx))
        });
        if blocked_by_policy || blocked_by_other {
            self.sync_plan_scrim(&mut plan);
            return plan;
        }
        if !self.states[which.index()].open {
            for &other in OverlayId::ALL {
                if other != which && !other.is_submenu() && self.states[other.index()].open {
                    self.close_entry(other, &mut plan);
                }
            }
            self.states[which.index()].open = true;
            self.states[which.index()].pinned = false;
            plan.to_open = Some(which);
            push_unique(&mut plan.refresh_buttons, which);
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn on_hover_leave_btn(&mut self, which: OverlayId, ctx: DropdownContext) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].btn_hovered = false;
        if self.should_schedule_hover_close(which, ctx) {
            push_unique(&mut plan.timers_to_start, which);
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn on_hover_enter_drawer(&mut self, which: OverlayId) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].drawer_hovered = true;
        push_unique(&mut plan.timers_to_cancel, which);
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn on_hover_leave_drawer(
        &mut self,
        which: OverlayId,
        ctx: DropdownContext,
    ) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        self.states[which.index()].drawer_hovered = false;
        if self.should_schedule_hover_close(which, ctx) {
            push_unique(&mut plan.timers_to_start, which);
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn on_focus_leave(&mut self, which: OverlayId, ctx: DropdownContext) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if self.should_schedule_hover_close(which, ctx) {
            push_unique(&mut plan.timers_to_start, which);
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn on_hover_timer_fire(&mut self, which: OverlayId, ctx: DropdownContext) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        if self.should_schedule_hover_close(which, ctx) {
            self.close_entry(which, &mut plan);
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn on_recording_started(&mut self) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        for &id in OverlayId::ALL {
            if id.is_submenu() {
                continue;
            }
            let should_close = id.spec().blocked_while_recording || id.tier() == OverlayTier::Modal;
            if should_close && self.states[id.index()].open {
                self.close_entry(id, &mut plan);
            }
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn close_all_except(&mut self, keep: Option<OverlayId>) -> DropdownPlan {
        let mut plan = DropdownPlan::default();
        for &id in OverlayId::ALL {
            if Some(id) == keep || id.is_submenu() {
                continue;
            }
            if self.states[id.index()].open {
                self.close_entry(id, &mut plan);
            } else {
                self.states[id.index()] = EntryState::default();
                if id.is_toolbar_popover() {
                    push_unique(&mut plan.timers_to_cancel, id);
                }
            }
        }
        for &sm in OverlayId::SUBMENUS {
            if Some(sm) == keep || (keep.is_some() && sm.parent() == keep) {
                continue;
            }
            if self.states[sm.index()].open {
                self.states[sm.index()] = EntryState::default();
                push_unique(&mut plan.to_close_submenus, sm);
            }
        }
        self.sync_plan_scrim(&mut plan);
        plan
    }

    pub fn force_close_all(&mut self) -> DropdownPlan {
        self.close_all_except(None)
    }
}

#[cfg(test)]
#[path = "toolbar_dropdowns_tests.rs"]
mod tests;
