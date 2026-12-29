use gtk4::prelude::*;

/// Closed set of reusable state modifier classes (`is-*`).
#[allow(dead_code)] // Full state set populated for Phase 2 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiState {
    Active,
    RecLive,
    Ok,
    Warn,
    Danger,
    Selected,
    Muted,
    Compact,
    TabsCollapsed,
    HelpMode,
    Open,
    Confirming,
}

impl UiState {
    #[allow(dead_code)] // Used by bidirectional CSS parity test.
    pub const ALL: &'static [Self] = &[
        Self::Active,
        Self::RecLive,
        Self::Ok,
        Self::Warn,
        Self::Danger,
        Self::Selected,
        Self::Muted,
        Self::Compact,
        Self::TabsCollapsed,
        Self::HelpMode,
        Self::Open,
        Self::Confirming,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "is-active",
            Self::RecLive => "is-rec-live",
            Self::Ok => "is-ok",
            Self::Warn => "is-warn",
            Self::Danger => "is-danger",
            Self::Selected => "is-selected",
            Self::Muted => "is-muted",
            Self::Compact => "is-compact",
            Self::TabsCollapsed => "is-tabs-collapsed",
            Self::HelpMode => "is-help-mode",
            Self::Open => "is-open",
            Self::Confirming => "is-confirming",
        }
    }
}

/// Visual button variant mapped onto a closed [`UiClass`].
#[allow(dead_code)] // Full variant set populated for Phase 2 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButtonVariant {
    FlatIcon,
    TransportPlay,
    Action,
    Primary,
    Ghost,
    Danger,
    Pill,
    Segmented,
    CardRow,
}

impl ButtonVariant {
    pub const fn ui_class(self) -> UiClass {
        match self {
            Self::FlatIcon => UiClass::BtnFlatIcon,
            Self::TransportPlay => UiClass::BtnPlay,
            Self::Action => UiClass::BtnAction,
            Self::Primary => UiClass::BtnPrimary,
            Self::Ghost => UiClass::BtnGhost,
            Self::Danger => UiClass::BtnDanger,
            Self::Pill => UiClass::BtnPill,
            Self::Segmented => UiClass::BtnSegmented,
            Self::CardRow => UiClass::BtnCardRow,
        }
    }
}

/// Semantic tone modifier mapped onto [`UiState`].
#[allow(dead_code)] // Full tone set populated for Phase 2 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Neutral,
    Accent,
    Ok,
    Warn,
    Danger,
}

/// Closed set of reusable semantic CSS classes in `src/ui/css.rs`.
#[allow(dead_code)] // Full class set populated for Phase 2 migrations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiClass {
    // Shell & Chrome
    Win,
    Header,
    HeaderTitle,
    HeaderSubtitle,
    PlayerStrip,
    PlayerCard,
    MixBar,
    MixBtn,
    TransportBar,
    ToolbarGroup,
    MetaRow,
    // Overlays
    PopoverFrame,
    PopoverZone,
    SheetFrame,
    SheetHeader,
    SheetBody,
    SheetFooter,
    PushHeader,
    ModalFrame,
    Scrim,
    Banner,
    // Controls
    BtnFlatIcon,
    BtnPlay,
    BtnAction,
    BtnPrimary,
    BtnGhost,
    BtnDanger,
    BtnPill,
    BtnSegmented,
    BtnCardRow,
    SegmentedWell,
    SwitchTrack,
    SwitchKnob,
    SwitchRow,
    Slider,
    Input,
    Chip,
    Badge,
    SceneDot,
    Divider,
    // Typography
    TextMicro,
    TextMono,
    TextBody,
    TextTitle,
    TextSong,
    TextMuted,
    TextSecondary,
    // Content & Surfaces
    Card,
    ListRow,
    Accordion,
    EmptyState,
    TabSubbar,
    RecBand,
    // Help
    HelpCard,
    InfoStrip,
    Keycap,
    HelpPill,
}

impl UiClass {
    #[allow(dead_code)] // Used by bidirectional CSS parity test.
    pub const ALL: &'static [Self] = &[
        // Shell & Chrome
        Self::Win,
        Self::Header,
        Self::HeaderTitle,
        Self::HeaderSubtitle,
        Self::PlayerStrip,
        Self::PlayerCard,
        Self::MixBar,
        Self::MixBtn,
        Self::TransportBar,
        Self::ToolbarGroup,
        Self::MetaRow,
        // Overlays
        Self::PopoverFrame,
        Self::PopoverZone,
        Self::SheetFrame,
        Self::SheetHeader,
        Self::SheetBody,
        Self::SheetFooter,
        Self::PushHeader,
        Self::ModalFrame,
        Self::Scrim,
        Self::Banner,
        // Controls
        Self::BtnFlatIcon,
        Self::BtnPlay,
        Self::BtnAction,
        Self::BtnPrimary,
        Self::BtnGhost,
        Self::BtnDanger,
        Self::BtnPill,
        Self::BtnSegmented,
        Self::BtnCardRow,
        Self::SegmentedWell,
        Self::SwitchTrack,
        Self::SwitchKnob,
        Self::SwitchRow,
        Self::Slider,
        Self::Input,
        Self::Chip,
        Self::Badge,
        Self::SceneDot,
        Self::Divider,
        // Typography
        Self::TextMicro,
        Self::TextMono,
        Self::TextBody,
        Self::TextTitle,
        Self::TextSong,
        Self::TextMuted,
        Self::TextSecondary,
        // Content & Surfaces
        Self::Card,
        Self::ListRow,
        Self::Accordion,
        Self::EmptyState,
        Self::TabSubbar,
        Self::RecBand,
        // Help
        Self::HelpCard,
        Self::InfoStrip,
        Self::Keycap,
        Self::HelpPill,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            // Shell & Chrome
            Self::Win => "win",
            Self::Header => "header",
            Self::HeaderTitle => "header-title",
            Self::HeaderSubtitle => "header-subtitle",
            Self::PlayerStrip => "player-strip",
            Self::PlayerCard => "player-card",
            Self::MixBar => "mix-bar",
            Self::MixBtn => "mix-btn",
            Self::TransportBar => "transport-bar",
            Self::ToolbarGroup => "toolbar-group",
            Self::MetaRow => "meta-row",
            // Overlays
            Self::PopoverFrame => "popover-frame",
            Self::PopoverZone => "popover-zone",
            Self::SheetFrame => "sheet-frame",
            Self::SheetHeader => "sheet-header",
            Self::SheetBody => "sheet-body",
            Self::SheetFooter => "sheet-footer",
            Self::PushHeader => "push-header",
            Self::ModalFrame => "modal-frame",
            Self::Scrim => "scrim",
            Self::Banner => "banner",
            // Controls
            Self::BtnFlatIcon => "btn-flat-icon",
            Self::BtnPlay => "btn-play",
            Self::BtnAction => "btn-action",
            Self::BtnPrimary => "btn-primary",
            Self::BtnGhost => "btn-ghost",
            Self::BtnDanger => "btn-danger",
            Self::BtnPill => "btn-pill",
            Self::BtnSegmented => "btn-segmented",
            Self::BtnCardRow => "btn-card-row",
            Self::SegmentedWell => "segmented-well",
            Self::SwitchTrack => "switch-track",
            Self::SwitchKnob => "switch-knob",
            Self::SwitchRow => "switch-row",
            Self::Slider => "slider",
            Self::Input => "input",
            Self::Chip => "chip",
            Self::Badge => "badge",
            Self::SceneDot => "scene-dot",
            Self::Divider => "divider",
            // Typography
            Self::TextMicro => "text-micro",
            Self::TextMono => "text-mono",
            Self::TextBody => "text-body",
            Self::TextTitle => "text-title",
            Self::TextSong => "text-song",
            Self::TextMuted => "text-muted",
            Self::TextSecondary => "text-secondary",
            // Content & Surfaces
            Self::Card => "card",
            Self::ListRow => "list-row",
            Self::Accordion => "accordion",
            Self::EmptyState => "empty-state",
            Self::TabSubbar => "tab-subbar",
            Self::RecBand => "rec-band",
            // Help
            Self::HelpCard => "help-card",
            Self::InfoStrip => "info-strip",
            Self::Keycap => "keycap",
            Self::HelpPill => "help-pill",
        }
    }
}

pub fn add_class(widget: &impl IsA<gtk4::Widget>, class: UiClass) {
    widget.add_css_class(class.as_str());
}

#[allow(dead_code)] // Used by Phase 2 migrations.
pub fn set_class(widget: &impl IsA<gtk4::Widget>, class: UiClass, enabled: bool) {
    if enabled {
        widget.add_css_class(class.as_str());
    } else {
        widget.remove_css_class(class.as_str());
    }
}

pub fn set_state(widget: &impl IsA<gtk4::Widget>, state: UiState, enabled: bool) {
    if enabled {
        widget.add_css_class(state.as_str());
    } else {
        widget.remove_css_class(state.as_str());
    }
}

pub fn set_tone(widget: &impl IsA<gtk4::Widget>, tone: Tone) {
    set_state(widget, UiState::Active, tone == Tone::Accent);
    set_state(widget, UiState::Ok, tone == Tone::Ok);
    set_state(widget, UiState::Warn, tone == Tone::Warn);
    set_state(widget, UiState::Danger, tone == Tone::Danger);
}

const SCENE_CLASSES: [&str; 16] = [
    "scene-1", "scene-2", "scene-3", "scene-4", "scene-5", "scene-6", "scene-7", "scene-8",
    "scene-9", "scene-10", "scene-11", "scene-12", "scene-13", "scene-14", "scene-15", "scene-16",
];

/// Applies the single active `scene-1..=16` class (clearing any previous scene class).
#[allow(dead_code)] // Used by Phase 2 migrated Scene controls.
pub fn set_scene_class(widget: &impl IsA<gtk4::Widget>, scene: Option<u8>) {
    for cls in SCENE_CLASSES {
        widget.remove_css_class(cls);
    }
    if let Some(n) = scene.filter(|&n| (1..=16).contains(&n)) {
        widget.add_css_class(SCENE_CLASSES[(n - 1) as usize]);
    }
}
