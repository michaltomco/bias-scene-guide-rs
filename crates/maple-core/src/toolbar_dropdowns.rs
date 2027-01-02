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
mod tests {
    use super::*;

    #[test]
    fn single_overlay_spec_table_is_indexed_and_reconciled() {
        assert_eq!(OverlayId::COUNT, 25);
        assert_eq!(OverlayId::ALL.len(), OverlayId::COUNT);
        for (i, &id) in OverlayId::ALL.iter().enumerate() {
            assert_eq!(id.index(), i);
        }

        // Reconciled widths (AudioMix, TabSettings, CompactOverflow, Tuner)
        assert_eq!(OverlayId::AudioMix.spec().width, 358);
        assert_eq!(OverlayId::TabSettings.spec().width, 280);
        assert_eq!(OverlayId::CompactOverflow.spec().width, 240);
        assert_eq!(OverlayId::Tuner.spec().width, 340);
        assert!(OverlayId::Tuner.spec().focus_protected);
        assert_eq!(OverlayId::Tuner.spec().scroll_bounds, Some((120, 420)));

        // Submenus declare their exact parent popovers and alignment.
        assert_eq!(OverlayId::BiasPresets.parent(), Some(OverlayId::BiasSound));
        assert_eq!(OverlayId::BiasPresets.spec().align, DropdownAlign::End);
        assert_eq!(OverlayId::BiasSinks.parent(), Some(OverlayId::BiasSound));
        assert_eq!(OverlayId::BiasSinks.spec().align, DropdownAlign::End);
        assert_eq!(OverlayId::TabParts.parent(), Some(OverlayId::TabSettings));
        assert_eq!(OverlayId::TabParts.spec().align, DropdownAlign::Start);
        assert_eq!(OverlayId::TunerPresets.parent(), Some(OverlayId::Tuner));
        assert_eq!(OverlayId::TunerPresets.spec().align, DropdownAlign::End);

        // Recall End-aligned popover clamps cleanly inside the minimum 520px card width.
        let pos_520 = compute_floating_dropdown_pos(
            460.0,
            16.0,
            28.0,
            28.0,
            OverlayId::Recall.spec().width,
            520,
            420,
            0,
            0,
            420,
            OverlayId::Recall.spec().align,
        );
        assert_eq!(pos_520.margin_start, 0);
        assert!(pos_520.margin_end >= DROPDOWN_EDGE_PAD);
        assert!(pos_520.margin_end + OverlayId::Recall.spec().width <= 520 - DROPDOWN_EDGE_PAD);
    }

    #[test]
    fn hover_dropdowns_disabled_blocks_hover_but_allows_click() {
        let mut mgr = ToolbarDropdownManager::default();
        let disabled_ctx = DropdownContext {
            hover_dropdowns_disabled: true,
            ..Default::default()
        };

        let hover_plan = mgr.on_hover_enter_btn(OverlayId::Tuner, disabled_ctx);
        assert_eq!(hover_plan.to_open, None);
        assert!(!mgr.is_open(OverlayId::Tuner));

        let click_plan = mgr.on_click_toggle_pin(OverlayId::Tuner, disabled_ctx);
        assert_eq!(click_plan.to_open, Some(OverlayId::Tuner));
        assert!(mgr.is_open(OverlayId::Tuner));

        let close_plan = mgr.on_click_toggle_pin(OverlayId::Tuner, disabled_ctx);
        assert!(close_plan.to_close.contains(&OverlayId::Tuner));
        assert!(!mgr.is_open(OverlayId::Tuner));

        let enabled_plan = mgr.on_hover_enter_btn(OverlayId::Tuner, DropdownContext::default());
        assert_eq!(enabled_plan.to_open, Some(OverlayId::Tuner));
        assert!(mgr.is_open(OverlayId::Tuner));
    }

    #[test]
    fn placement_geometry_and_constants_clamp_across_window_sizes() {
        assert_eq!(HOVER_CLOSE_DELAY_MS, 160);
        assert_eq!(DROPDOWN_GAP_Y, 4.0);
        assert_eq!(DROPDOWN_EDGE_PAD, 12);
        assert_eq!(DROPDOWN_BOTTOM_PAD, 16);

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
            OverlayId::Edit.spec().align,
        );
        assert_eq!(
            pos,
            DropdownPos {
                margin_start: 0,
                margin_end: 84,
                margin_top: 130,
                max_height: 392,
            }
        );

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
        assert_eq!(clamped_r.margin_end, 12);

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
            OverlayId::Sound.spec().align,
        );
        assert_eq!(clamped_l.margin_start, 12);
    }

    #[test]
    fn hover_lifecycle_and_parent_child_submenu_protection() {
        let mut mgr = ToolbarDropdownManager::default();
        let ctx = DropdownContext::default();

        // Hover enter opens unpinned, cancels stale timer, refreshes button.
        let p = mgr.on_hover_enter_btn(OverlayId::BiasSound, ctx);
        assert_eq!(p.to_open, Some(OverlayId::BiasSound));
        assert!(mgr.is_open(OverlayId::BiasSound));
        assert!(!mgr.is_pinned(OverlayId::BiasSound));

        // Open child submenu BiasPresets: leaving BiasSound button must NOT schedule close timer.
        let p = mgr.set_submenu_open(OverlayId::BiasPresets, true, ctx);
        assert_eq!(p.to_open_submenu, Some(OverlayId::BiasPresets));
        assert!(mgr.is_open(OverlayId::BiasPresets));
        assert!(mgr.has_open_submenu_for(OverlayId::BiasSound));

        let p = mgr.on_hover_leave_btn(OverlayId::BiasSound, ctx);
        assert!(p.timers_to_start.is_empty());

        // Switching submenu to BiasSinks closes BiasPresets cleanly without closing parent.
        let p = mgr.set_submenu_open(OverlayId::BiasSinks, true, ctx);
        assert_eq!(p.to_close_submenus, vec![OverlayId::BiasPresets]);
        assert_eq!(p.to_open_submenu, Some(OverlayId::BiasSinks));
        assert!(!mgr.is_open(OverlayId::BiasPresets));
        assert!(mgr.is_open(OverlayId::BiasSinks));
        assert!(mgr.is_open(OverlayId::BiasSound));

        // Closing parent automatically closes child submenu.
        let p = mgr.close_overlay(OverlayId::BiasSound);
        assert_eq!(p.to_close, vec![OverlayId::BiasSound]);
        assert_eq!(p.to_close_submenus, vec![OverlayId::BiasSinks]);
        assert!(!mgr.is_open(OverlayId::BiasSinks));
        assert!(!mgr.is_open(OverlayId::BiasSound));
    }

    #[test]
    fn tuner_presets_submenu_lifecycle() {
        let mut mgr = ToolbarDropdownManager::default();
        let ctx = DropdownContext::default();

        // Hover-open Tuner and open TunerPresets submenu: leaving Tuner button must not schedule close timer.
        let p = mgr.on_hover_enter_btn(OverlayId::Tuner, ctx);
        assert_eq!(p.to_open, Some(OverlayId::Tuner));
        assert!(mgr.is_open(OverlayId::Tuner));

        let p = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
        assert_eq!(p.to_open_submenu, Some(OverlayId::TunerPresets));
        assert!(mgr.is_open(OverlayId::TunerPresets));
        assert!(mgr.has_open_submenu_for(OverlayId::Tuner));

        let p = mgr.on_hover_leave_btn(OverlayId::Tuner, ctx);
        assert!(p.timers_to_start.is_empty());

        // Escape closes TunerPresets before Tuner.
        match mgr.on_escape(EscapeContext::default()) {
            EscapeAction::ApplyPlan(plan) => {
                assert_eq!(plan.to_close_submenus, vec![OverlayId::TunerPresets]);
                assert!(plan.to_close.is_empty());
            }
            other => panic!("expected ApplyPlan closing TunerPresets, got {other:?}"),
        }
        assert!(!mgr.is_open(OverlayId::TunerPresets));
        assert!(mgr.is_open(OverlayId::Tuner));

        // Clicking inside Tuner (outside submenu) closes only TunerPresets.
        let _ = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
        let res = mgr.on_outside_click(|id| id == OverlayId::Tuner, ctx);
        assert_eq!(res.to_close_submenus, vec![OverlayId::TunerPresets]);
        assert!(res.to_close.is_empty());
        assert!(!mgr.is_open(OverlayId::TunerPresets));
        assert!(mgr.is_open(OverlayId::Tuner));

        // Clicking outside both closes Tuner and TunerPresets together.
        let _ = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
        let res = mgr.on_outside_click(|_| false, ctx);
        assert_eq!(res.to_close_submenus, vec![OverlayId::TunerPresets]);
        assert_eq!(res.to_close, vec![OverlayId::Tuner]);
        assert!(!mgr.is_open(OverlayId::TunerPresets));
        assert!(!mgr.is_open(OverlayId::Tuner));

        // Closing Tuner directly cascades to TunerPresets.
        let _ = mgr.open_overlay(OverlayId::Tuner, ctx);
        let _ = mgr.set_submenu_open(OverlayId::TunerPresets, true, ctx);
        let p = mgr.close_overlay(OverlayId::Tuner);
        assert_eq!(p.to_close, vec![OverlayId::Tuner]);
        assert_eq!(p.to_close_submenus, vec![OverlayId::TunerPresets]);
        assert!(!mgr.is_open(OverlayId::TunerPresets));
        assert!(!mgr.is_open(OverlayId::Tuner));
    }

    #[test]
    fn escape_precedence_covers_every_tier_and_mode() {
        let idle = EscapeContext::default();

        // 1. SeparateAudioMixes modal beats SessionSummary / popovers / sheets.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::SeparateAudioMixes, DropdownContext::default());
        assert_eq!(
            mgr.on_escape(EscapeContext {
                lick_preview_active: true,
                rec_open: true,
                ..idle
            }),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::SeparateAudioMixes],
                refresh_buttons: vec![OverlayId::SeparateAudioMixes],
                ..Default::default()
            })
        );
        assert!(!mgr.is_open(OverlayId::SeparateAudioMixes));

        // 2. SessionSummary modal beats lower layers.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::SessionSummary, DropdownContext::default());
        assert_eq!(
            mgr.on_escape(EscapeContext {
                tab_loop_pick_active: true,
                ..idle
            }),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::SessionSummary],
                refresh_buttons: vec![OverlayId::SessionSummary],
                ..Default::default()
            })
        );
        assert!(!mgr.is_open(OverlayId::SessionSummary));

        // 3. CompactOverflow beats lower modes.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::CompactOverflow, DropdownContext::default());
        assert_eq!(
            mgr.on_escape(idle),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::CompactOverflow],
                refresh_buttons: vec![OverlayId::CompactOverflow],
                ..Default::default()
            })
        );
        assert!(!mgr.is_open(OverlayId::CompactOverflow));

        // 4. PlaylistQueue beats lower modes.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::PlaylistQueue, DropdownContext::default());
        assert_eq!(
            mgr.on_escape(idle),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::PlaylistQueue],
                refresh_buttons: vec![OverlayId::PlaylistQueue],
                ..Default::default()
            })
        );
        assert!(!mgr.is_open(OverlayId::PlaylistQueue));

        // 5. Mode cancellations follow exact order: lick preview > tab loop pick > loop rename > transpose entry.
        let mut mgr = ToolbarDropdownManager::default();
        assert_eq!(
            mgr.on_escape(EscapeContext {
                lick_preview_active: true,
                tab_loop_pick_active: true,
                editing_loop_active: true,
                transpose_entry_focused: true,
                ..idle
            }),
            EscapeAction::StopLickPreview
        );
        assert_eq!(
            mgr.on_escape(EscapeContext {
                tab_loop_pick_active: true,
                editing_loop_active: true,
                transpose_entry_focused: true,
                ..idle
            }),
            EscapeAction::CancelTabLoopPick
        );
        assert_eq!(
            mgr.on_escape(EscapeContext {
                editing_loop_active: true,
                transpose_entry_focused: true,
                ..idle
            }),
            EscapeAction::CancelLoopRename
        );
        assert_eq!(
            mgr.on_escape(EscapeContext {
                transpose_entry_focused: true,
                ..idle
            }),
            EscapeAction::UnfocusTransposeEntry
        );

        // 6. RecTabParts and RecScenePicker close before recording drawer.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::RecTabParts, DropdownContext::default());
        assert_eq!(
            mgr.on_escape(EscapeContext {
                rec_open: true,
                ..idle
            }),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::RecTabParts],
                refresh_buttons: vec![OverlayId::RecTabParts],
                ..Default::default()
            })
        );
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::RecScenePicker, DropdownContext::default());
        assert_eq!(
            mgr.on_escape(EscapeContext {
                rec_open: true,
                ..idle
            }),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::RecScenePicker],
                refresh_buttons: vec![OverlayId::RecScenePicker],
                ..Default::default()
            })
        );

        // 7. Submenu closes before its parent popover.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::BiasSound, DropdownContext::default());
        let _ = mgr.set_submenu_open(OverlayId::BiasPresets, true, DropdownContext::default());
        match mgr.on_escape(idle) {
            EscapeAction::ApplyPlan(plan) => {
                assert_eq!(plan.to_close_submenus, vec![OverlayId::BiasPresets]);
                assert!(plan.to_close.is_empty());
            }
            other => panic!("expected ApplyPlan closing submenu, got {other:?}"),
        }
        assert!(!mgr.is_open(OverlayId::BiasPresets));
        assert!(mgr.is_open(OverlayId::BiasSound));

        // 8. Second Escape closes parent popover.
        match mgr.on_escape(idle) {
            EscapeAction::ApplyPlan(plan) => {
                assert_eq!(plan.to_close, vec![OverlayId::BiasSound]);
            }
            other => panic!("expected ApplyPlan closing BiasSound, got {other:?}"),
        }
        assert!(!mgr.is_open(OverlayId::BiasSound));

        // 9. Songs pops nested view before closing the sheet itself.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::Songs, DropdownContext::default());
        assert_eq!(
            mgr.on_escape(EscapeContext {
                songs_has_nested_view: true,
                ..idle
            }),
            EscapeAction::PopSongsSheetView
        );
        assert_eq!(
            mgr.on_escape(EscapeContext {
                songs_has_nested_view: false,
                ..idle
            }),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::Songs],
                refresh_buttons: vec![OverlayId::Songs],
                ..Default::default()
            })
        );

        // 10. Recording drawer closes only when idle (not actively recording).
        let mut mgr = ToolbarDropdownManager::default();
        assert_eq!(
            mgr.on_escape(EscapeContext {
                rec_open: true,
                rec_running: true,
                ..idle
            }),
            EscapeAction::None
        );
        assert_eq!(
            mgr.on_escape(EscapeContext {
                rec_open: true,
                rec_running: false,
                ..idle
            }),
            EscapeAction::CloseRecording
        );
    }

    #[test]
    fn outside_click_dismissal_across_all_tiers_and_submenus() {
        let ctx = DropdownContext::default();

        // Clicking inside child submenu keeps BOTH submenu and parent open.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::BiasSound, ctx);
        let _ = mgr.set_submenu_open(OverlayId::BiasPresets, true, ctx);
        let res = mgr.on_outside_click(|id| id == OverlayId::BiasPresets, ctx);
        assert!(res.to_close.is_empty());
        assert!(res.to_close_submenus.is_empty());
        assert!(mgr.is_open(OverlayId::BiasPresets));
        assert!(mgr.is_open(OverlayId::BiasSound));

        // Clicking inside parent popover (outside submenu) closes ONLY submenu.
        let res = mgr.on_outside_click(|id| id == OverlayId::BiasSound, ctx);
        assert!(res.to_close.is_empty());
        assert_eq!(res.to_close_submenus, vec![OverlayId::BiasPresets]);
        assert!(!mgr.is_open(OverlayId::BiasPresets));
        assert!(mgr.is_open(OverlayId::BiasSound));

        // Clicking outside both closes parent and submenu together.
        let _ = mgr.set_submenu_open(OverlayId::BiasSinks, true, ctx);
        let res = mgr.on_outside_click(|_| false, ctx);
        assert_eq!(res.to_close_submenus, vec![OverlayId::BiasSinks]);
        assert_eq!(res.to_close, vec![OverlayId::BiasSound]);
        assert!(!mgr.is_open(OverlayId::BiasSinks));
        assert!(!mgr.is_open(OverlayId::BiasSound));

        // Tier 2 Sheet (Songs) dismisses on outside click.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::Songs, ctx);
        let res = mgr.on_outside_click(|id| id == OverlayId::Songs, ctx);
        assert!(res.to_close.is_empty());
        let res = mgr.on_outside_click(|_| false, ctx);
        assert_eq!(res.to_close, vec![OverlayId::Songs]);

        // Modal SeparateAudioMixes dismisses on outside click; SessionSummary does NOT.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::SeparateAudioMixes, ctx);
        let res = mgr.on_outside_click(|_| false, ctx);
        assert_eq!(res.to_close, vec![OverlayId::SeparateAudioMixes]);

        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::SessionSummary, ctx);
        let res = mgr.on_outside_click(|_| false, ctx);
        assert!(res.to_close.is_empty());

        // Tier 1 non-hover popovers (CompactOverflow, PlaylistQueue, RecScenePicker, RecTabParts) dismiss on outside click.
        for id in [
            OverlayId::CompactOverflow,
            OverlayId::PlaylistQueue,
            OverlayId::RecScenePicker,
            OverlayId::RecTabParts,
        ] {
            let mut mgr = ToolbarDropdownManager::default();
            let _ = mgr.open_overlay(id, ctx);
            assert!(mgr.on_outside_click(|c| c == id, ctx).to_close.is_empty());
            assert_eq!(mgr.on_outside_click(|_| false, ctx).to_close, vec![id]);
        }
    }

    #[test]
    fn scrim_policy_help_mode_and_recording_guards() {
        let mut mgr = ToolbarDropdownManager::default();
        let idle = DropdownContext::default();

        // Help mode blocks hover-open but allows explicit click.
        let help_ctx = DropdownContext {
            help_mode_active: true,
            ..Default::default()
        };
        for &dd in OverlayId::TOOLBAR_POPOVERS {
            assert_eq!(mgr.on_hover_enter_btn(dd, help_ctx).to_open, None);
        }
        assert_eq!(
            mgr.on_click_toggle_pin(OverlayId::Sound, help_ctx).to_open,
            Some(OverlayId::Sound)
        );

        // Tier 2 Songs closes Tier 1 Sound and shows dismissible scrim.
        let p = mgr.open_overlay(OverlayId::Songs, idle);
        assert_eq!(p.to_close, vec![OverlayId::Sound]);
        assert!(p.scrim_visible && p.scrim_dismisses);
        let p = mgr.on_scrim_click();
        assert!(!p.scrim_visible && !p.scrim_dismisses);
        assert_eq!(mgr.active_overlay(), None);

        // Practice supports hover preview + auto-pin on click inside.
        let p = mgr.hover_enter_overlay(OverlayId::Practice, idle);
        assert_eq!(p.to_open, Some(OverlayId::Practice));
        assert!(p.scrim_visible && p.scrim_dismisses);
        assert!(!mgr.is_pinned(OverlayId::Practice));
        mgr.click_inside_overlay(OverlayId::Practice);
        assert!(mgr.is_pinned(OverlayId::Practice));

        // Recording started closes blocked popovers and Songs sheet.
        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::Looper, idle);
        let p = mgr.on_recording_started();
        assert_eq!(p.to_close, vec![OverlayId::Looper]);
        assert!(!mgr.is_open(OverlayId::Looper));

        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::Songs, idle);
        let p = mgr.on_recording_started();
        assert_eq!(p.to_close, vec![OverlayId::Songs]);
        assert!(!p.scrim_visible && !p.scrim_dismisses);
        assert!(!mgr.is_open(OverlayId::Songs));

        // Non-dismissible SessionSummary ignores scrim click.
        let mut mgr = ToolbarDropdownManager::default();
        let p = mgr.open_overlay(OverlayId::SessionSummary, idle);
        assert!(p.scrim_visible && !p.scrim_dismisses);
        let p = mgr.on_scrim_click();
        assert_eq!(mgr.active_overlay(), Some(OverlayId::SessionSummary));
        assert!(p.scrim_visible && !p.scrim_dismisses);
    }

    #[test]
    fn tabs_open_is_independent_of_primary_overlay_mutual_exclusion() {
        let mut mgr = ToolbarDropdownManager::default();
        assert!(!mgr.is_tabs_open());
        mgr.set_tabs_open(true);
        assert!(mgr.is_tabs_open());

        let _ = mgr.open_overlay(OverlayId::TabSettings, DropdownContext::default());
        assert!(mgr.is_tabs_open());
        assert!(mgr.is_open(OverlayId::TabSettings));

        let _ = mgr.force_close_all();
        assert!(mgr.is_tabs_open());
        assert!(!mgr.is_open(OverlayId::TabSettings));
    }

    #[test]
    fn instrument_detection_and_calibration_overlay_policies() {
        let idle = DropdownContext::default();
        assert_eq!(
            OverlayId::InstrumentDetection.spec().align,
            DropdownAlign::End
        );
        assert_eq!(
            OverlayId::InstrumentDetection.spec().tier,
            OverlayTier::Tier1Popover
        );

        let mut mgr = ToolbarDropdownManager::default();
        let _ = mgr.open_overlay(OverlayId::InstrumentDetection, idle);
        assert!(mgr.is_open(OverlayId::InstrumentDetection));
        assert!(matches!(
            mgr.on_escape(EscapeContext::default()),
            EscapeAction::ApplyPlan(_)
        ));
        assert!(!mgr.is_open(OverlayId::InstrumentDetection));

        // InstrumentCalibration is blocked while recording, opens with dismissible scrim,
        // and closes on both scrim click and Escape.
        let rec_ctx = DropdownContext {
            rec_running: true,
            ..idle
        };
        let _ = mgr.open_overlay(OverlayId::InstrumentCalibration, rec_ctx);
        assert!(!mgr.is_open(OverlayId::InstrumentCalibration));

        let open_plan = mgr.open_overlay(OverlayId::InstrumentCalibration, idle);
        assert_eq!(open_plan.to_open, Some(OverlayId::InstrumentCalibration));
        assert!(open_plan.scrim_visible && open_plan.scrim_dismisses);
        assert!(mgr.is_open(OverlayId::InstrumentCalibration));
        assert_eq!(
            mgr.on_escape(EscapeContext::default()),
            EscapeAction::ApplyPlan(DropdownPlan {
                to_close: vec![OverlayId::InstrumentCalibration],
                refresh_buttons: vec![OverlayId::InstrumentCalibration],
                ..Default::default()
            })
        );
        assert!(!mgr.is_open(OverlayId::InstrumentCalibration));

        let _ = mgr.open_overlay(OverlayId::InstrumentCalibration, idle);
        let scrim_plan = mgr.on_scrim_click();
        assert_eq!(scrim_plan.to_close, vec![OverlayId::InstrumentCalibration]);
        assert!(!scrim_plan.scrim_visible && !scrim_plan.scrim_dismisses);
        assert!(!mgr.is_open(OverlayId::InstrumentCalibration));
    }

    #[test]
    fn all_25_overlays_uniform_mutual_exclusion_force_close_and_recording_start() {
        let idle = DropdownContext::default();

        // Cross-tier mutual exclusion: opening any non-submenu overlay closes any previously open one.
        for &first in OverlayId::ALL {
            if first.is_submenu() {
                continue;
            }
            for &second in OverlayId::ALL {
                if second.is_submenu() || first == second {
                    continue;
                }
                let mut mgr = ToolbarDropdownManager::default();
                let open_first = mgr.open_overlay(first, idle);
                assert_eq!(open_first.to_open, Some(first));
                assert!(mgr.is_open(first));
                assert_eq!(mgr.active_overlay(), Some(first));

                let open_second = mgr.open_overlay(second, idle);
                assert_eq!(open_second.to_open, Some(second));
                assert!(
                    open_second.to_close.contains(&first),
                    "{first:?} -> {second:?}"
                );
                assert!(
                    !mgr.is_open(first),
                    "{first:?} still open after opening {second:?}"
                );
                assert!(mgr.is_open(second), "{second:?} not open");
                assert_eq!(mgr.active_overlay(), Some(second));
                assert_eq!(
                    (open_second.scrim_visible, open_second.scrim_dismisses),
                    (
                        second.spec().scrim_visible,
                        second.spec().dismiss_on_scrim_click
                    ),
                    "scrim mismatch for {second:?}"
                );
            }
        }

        // force_close_all emits every open non-submenu overlay in to_close and clears scrim.
        for &id in OverlayId::ALL {
            let mut mgr = ToolbarDropdownManager::default();
            let _ = mgr.open_overlay(id, idle);
            assert!(mgr.is_open(id));
            let close = mgr.force_close_all();
            if id.is_submenu() {
                assert_eq!(close.to_close_submenus, vec![id]);
            } else {
                assert_eq!(close.to_close, vec![id], "force_close_all missed {id:?}");
            }
            assert!(!close.scrim_visible && !close.scrim_dismisses);
            assert!(!mgr.is_open(id));
            assert_eq!(mgr.active_overlay(), None);
            assert_eq!(mgr.open_submenu(), None);
        }

        // on_recording_started dismisses all blocked overlays AND all modals with scrim cleared.
        for &id in OverlayId::ALL {
            if id.is_submenu() {
                continue;
            }
            let mut mgr = ToolbarDropdownManager::default();
            let _ = mgr.open_overlay(id, idle);
            let rec_plan = mgr.on_recording_started();
            let must_close = id.spec().blocked_while_recording || id.tier() == OverlayTier::Modal;
            if must_close {
                assert_eq!(
                    rec_plan.to_close,
                    vec![id],
                    "on_recording_started must close {id:?}"
                );
                assert!(!mgr.is_open(id));
                assert!(!rec_plan.scrim_visible && !rec_plan.scrim_dismisses);
            } else {
                assert!(
                    rec_plan.to_close.is_empty(),
                    "on_recording_started unexpectedly closed {id:?}"
                );
                assert!(mgr.is_open(id));
            }
        }

        // Escape and outside-click across all 25 overlays.
        for &id in OverlayId::ALL {
            let mut mgr = ToolbarDropdownManager::default();
            let _ = mgr.open_overlay(id, idle);
            match mgr.on_escape(EscapeContext::default()) {
                EscapeAction::ApplyPlan(plan) => {
                    if id.is_submenu() {
                        assert_eq!(plan.to_close_submenus, vec![id]);
                    } else {
                        assert_eq!(plan.to_close, vec![id], "escape missed {id:?}");
                    }
                    assert!(!mgr.is_open(id));
                }
                other => panic!("expected ApplyPlan on Escape for {id:?}, got {other:?}"),
            }

            let mut mgr = ToolbarDropdownManager::default();
            let _ = mgr.open_overlay(id, idle);
            let inside = mgr.on_outside_click(|cand| cand == id, idle);
            assert!(inside.to_close.is_empty() && inside.to_close_submenus.is_empty());
            assert!(mgr.is_open(id));

            let outside = mgr.on_outside_click(|_| false, idle);
            if id.is_submenu() {
                assert!(mgr.is_open(id));
            } else if id.tier() == OverlayTier::Modal && !id.spec().dismiss_on_scrim_click {
                assert!(outside.to_close.is_empty());
                assert!(mgr.is_open(id));
            } else {
                assert_eq!(outside.to_close, vec![id], "outside-click missed {id:?}");
                assert!(!mgr.is_open(id));
            }
        }
    }

    #[test]
    fn tab_settings_usable_in_idle_recording_session_but_blocked_while_running() {
        let mut mgr = ToolbarDropdownManager::default();
        let rec_idle = DropdownContext {
            rec_open: true,
            rec_running: false,
            ..Default::default()
        };
        let rec_busy = DropdownContext {
            rec_open: true,
            rec_running: true,
            ..Default::default()
        };

        let hover_plan = mgr.on_hover_enter_btn(OverlayId::TabSettings, rec_idle);
        assert_eq!(hover_plan.to_open, Some(OverlayId::TabSettings));
        assert!(!hover_plan.close_recording);
        assert!(mgr.is_open(OverlayId::TabSettings));

        let pin_plan = mgr.on_click_toggle_pin(OverlayId::TabSettings, rec_idle);
        assert!(!pin_plan.close_recording);
        assert!(mgr.is_pinned(OverlayId::TabSettings));

        let rec_plan = mgr.on_recording_started();
        assert_eq!(rec_plan.to_close, vec![OverlayId::TabSettings]);
        assert!(!mgr.is_open(OverlayId::TabSettings));

        assert_eq!(
            mgr.on_hover_enter_btn(OverlayId::TabSettings, rec_busy)
                .to_open,
            None
        );
        assert_eq!(
            mgr.on_click_toggle_pin(OverlayId::TabSettings, rec_busy)
                .to_open,
            None
        );
    }
}
