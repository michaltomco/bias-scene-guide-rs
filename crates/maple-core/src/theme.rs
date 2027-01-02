use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Opaque RGB color token owned by `src/theme.rs`.
///
/// External modules (Cairo canvases, icons, UI kit) cannot construct raw colors
/// and must read colors from [`ThemePalette`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeColor {
    r: f64,
    g: f64,
    b: f64,
}

impl ThemeColor {
    const fn from_rgb_f64(r: f64, g: f64, b: f64) -> Self {
        Self { r, g, b }
    }

    const fn from_rgb8(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: r as f64 / 255.0,
            g: g as f64 / 255.0,
            b: b as f64 / 255.0,
        }
    }

    fn from_hex(s: &str) -> Option<Self> {
        let h = s.trim().trim_start_matches('#');
        if h.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&h[0..2], 16).ok()?;
        let g = u8::from_str_radix(&h[2..4], 16).ok()?;
        let b = u8::from_str_radix(&h[4..6], 16).ok()?;
        Some(Self::from_rgb8(r, g, b))
    }

    #[allow(dead_code)] // Consumed by Phase 2 Cairo migrations.
    pub const fn r(self) -> f64 {
        self.r
    }

    #[allow(dead_code)] // Consumed by Phase 2 Cairo migrations.
    pub const fn g(self) -> f64 {
        self.g
    }

    #[allow(dead_code)] // Consumed by Phase 2 Cairo migrations.
    pub const fn b(self) -> f64 {
        self.b
    }

    #[allow(dead_code)] // Retained for RGB-only Cairo callers.
    pub const fn rgb(self) -> (f64, f64, f64) {
        (self.r, self.g, self.b)
    }

    pub const fn rgba(self, a: f64) -> (f64, f64, f64, f64) {
        (self.r, self.g, self.b, a)
    }

    pub fn to_hex(self) -> String {
        let clamp = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!(
            "#{:02x}{:02x}{:02x}",
            clamp(self.r),
            clamp(self.g),
            clamp(self.b)
        )
    }

    pub fn mix(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    pub fn relative_luminance(self) -> f64 {
        let lin = |c: f64| {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    pub fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}

const DARK_INK: ThemeColor = ThemeColor::from_rgb8(0x14, 0x14, 0x14);
const LIGHT_INK: ThemeColor = ThemeColor::from_rgb8(0xfa, 0xfa, 0xfa);
const BLACK: ThemeColor = ThemeColor::from_rgb_f64(0.0, 0.0, 0.0);
const WHITE: ThemeColor = ThemeColor::from_rgb_f64(1.0, 1.0, 1.0);

/// Picks the higher-contrast ink (`#141414` or `#fafafa`) against `bg`.
pub fn pick_on_color(bg: ThemeColor) -> ThemeColor {
    if bg.contrast_ratio(DARK_INK) >= bg.contrast_ratio(LIGHT_INK) {
        DARK_INK
    } else {
        LIGHT_INK
    }
}

/// Nudges `color` toward white (on dark backgrounds) or black (on light backgrounds)
/// until it achieves at least `min_ratio` WCAG 2.1 contrast against `against`.
pub fn ensure_contrast(color: ThemeColor, against: ThemeColor, min_ratio: f64) -> ThemeColor {
    if color.contrast_ratio(against) >= min_ratio {
        return color;
    }
    let target = if against.relative_luminance() < 0.5 {
        WHITE
    } else {
        BLACK
    };
    let mut best = color;
    for step in 1..=24 {
        let t = step as f64 / 24.0;
        let cand = color.mix(target, t);
        best = cand;
        if cand.contrast_ratio(against) >= min_ratio {
            return cand;
        }
    }
    best
}

pub const SCENE_COUNT: usize = 16;

const DARK_SCENES: [ThemeColor; SCENE_COUNT] = [
    ThemeColor::from_rgb8(0xeb, 0x9e, 0x24), // 1 Amber
    ThemeColor::from_rgb8(0xe0, 0x75, 0x57), // 2 Coral
    ThemeColor::from_rgb8(0x5c, 0xbd, 0xb8), // 3 Teal
    ThemeColor::from_rgb8(0xeb, 0x57, 0x52), // 4 Red
    ThemeColor::from_rgb8(0x94, 0xc7, 0x52), // 5 Lime
    ThemeColor::from_rgb8(0x5c, 0x94, 0xf0), // 6 Sky
    ThemeColor::from_rgb8(0xb8, 0x7a, 0xeb), // 7 Lavender
    ThemeColor::from_rgb8(0xf0, 0xcc, 0x42), // 8 Yellow
    ThemeColor::from_rgb8(0xeb, 0x70, 0xb3), // 9 Pink
    ThemeColor::from_rgb8(0x47, 0xd1, 0x94), // 10 Mint
    ThemeColor::from_rgb8(0xf5, 0x8a, 0x3d), // 11 Tangerine
    ThemeColor::from_rgb8(0x80, 0xa8, 0xdb), // 12 Steel
    ThemeColor::from_rgb8(0xd6, 0xa8, 0x70), // 13 Sand
    ThemeColor::from_rgb8(0x8a, 0xdb, 0xdf), // 14 Aqua
    ThemeColor::from_rgb8(0xcc, 0x66, 0x85), // 15 Rose
    ThemeColor::from_rgb8(0xa8, 0xd6, 0x94), // 16 Sage
];

const DARK_ON_SCENES: [ThemeColor; SCENE_COUNT] = [DARK_INK; SCENE_COUNT];

const LIGHT_SCENES: [ThemeColor; SCENE_COUNT] = [
    ThemeColor::from_rgb8(0xa2, 0x66, 0x07), // 1 Amber
    ThemeColor::from_rgb8(0xcb, 0x41, 0x1a), // 2 Coral
    ThemeColor::from_rgb8(0x1e, 0x80, 0x7b), // 3 Teal
    ThemeColor::from_rgb8(0xe2, 0x14, 0x0d), // 4 Red
    ThemeColor::from_rgb8(0x53, 0x7c, 0x1d), // 5 Lime
    ThemeColor::from_rgb8(0x14, 0x69, 0xf5), // 6 Sky
    ThemeColor::from_rgb8(0x9f, 0x40, 0xed), // 7 Lavender
    ThemeColor::from_rgb8(0x89, 0x6e, 0x06), // 8 Yellow
    ThemeColor::from_rgb8(0xd8, 0x12, 0x7e), // 9 Pink
    ThemeColor::from_rgb8(0x19, 0x80, 0x52), // 10 Mint
    ThemeColor::from_rgb8(0xba, 0x52, 0x08), // 11 Tangerine
    ThemeColor::from_rgb8(0x2f, 0x74, 0xcb), // 12 Steel
    ThemeColor::from_rgb8(0x9d, 0x67, 0x25), // 13 Sand
    ThemeColor::from_rgb8(0x1d, 0x7d, 0x82), // 14 Aqua
    ThemeColor::from_rgb8(0xd0, 0x39, 0x67), // 15 Rose
    ThemeColor::from_rgb8(0x3c, 0x80, 0x1e), // 16 Sage
];

const LIGHT_ON_SCENES: [ThemeColor; SCENE_COUNT] = [LIGHT_INK; SCENE_COUNT];

/// Persisted theme preference in `UserPrefs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    #[allow(dead_code)] // Used by Settings UI in Phase 2 (#151/#152).
    pub fn label(self, live_slug: &str) -> String {
        match self {
            Self::System => {
                if live_slug.is_empty() {
                    "System".to_string()
                } else {
                    format!("System ({live_slug})")
                }
            }
            Self::Dark => "Dark".to_string(),
            Self::Light => "Light".to_string(),
        }
    }
}

/// Complete resolved theme palette driving both `:root` CSS and all Cairo canvases.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemePalette {
    pub name: String,
    pub is_light: bool,
    pub generation: u64,
    // Core CSS + UI tokens
    pub canvas: ThemeColor,
    pub bg_win: ThemeColor,
    pub surface: ThemeColor,
    pub surface_raised: ThemeColor,
    pub surface_hover: ThemeColor,
    pub surface_well: ThemeColor,
    pub border: ThemeColor,
    pub border_strong: ThemeColor,
    pub fg: ThemeColor,
    pub fg_secondary: ThemeColor,
    pub fg_muted: ThemeColor,
    pub accent: ThemeColor,
    pub accent_hi: ThemeColor,
    pub on_accent: ThemeColor,
    // ANSI-immune musical semantics
    pub sem_red: ThemeColor,
    pub sem_green: ThemeColor,
    pub sem_amber: ThemeColor,
    // Polarity-adaptive scrim & shadows
    pub scrim_alpha: f64,
    pub shadow_popover_alpha: f64,
    pub shadow_sheet_alpha: f64,
    // ANSI-immune Scenes 1..=16
    pub scenes: [ThemeColor; SCENE_COUNT],
    pub on_scenes: [ThemeColor; SCENE_COUNT],
    // Cairo-only Tab Timeline tokens
    pub tab_bg: ThemeColor,
    pub tab_band: ThemeColor,
    pub tab_string: ThemeColor,
    pub tab_barline: ThemeColor,
    pub tab_fret_fg: ThemeColor,
    pub tab_note_dim: ThemeColor,
    pub tab_tech: ThemeColor,
    pub tab_gutter: ThemeColor,
    pub tab_bar_num: ThemeColor,
    pub tab_repeat_dot: ThemeColor,
    pub tab_bracket: ThemeColor,
    pub tab_beat_div: ThemeColor,
    pub tab_loop_inactive: ThemeColor,
    // Cairo-only Waveforms / Tuner / Playhead tokens
    pub wave_bg: ThemeColor,
    pub wave_peak: ThemeColor,
    pub wave_rms: ThemeColor,
    pub wave_cyan: ThemeColor,
    pub playhead: ThemeColor,
    pub playhead_rim: ThemeColor,
}

impl ThemePalette {
    pub fn dark() -> Self {
        let tab_bg = ThemeColor::from_rgb8(0x12, 0x12, 0x12);
        let tab_fret_fg = ThemeColor::from_rgb8(0xf2, 0xf2, 0xf2);
        let tab_gutter = ThemeColor::from_rgb8(0x9a, 0x9a, 0x9a);
        let accent = ThemeColor::from_rgb8(0xea, 0x9e, 0x24);
        Self {
            name: "Dark (Studio Amber)".to_string(),
            is_light: false,
            generation: 0,
            canvas: ThemeColor::from_rgb8(0x16, 0x16, 0x16),
            bg_win: ThemeColor::from_rgb8(0x19, 0x19, 0x19),
            surface: ThemeColor::from_rgb8(0x22, 0x22, 0x22),
            surface_raised: ThemeColor::from_rgb8(0x29, 0x29, 0x29),
            surface_hover: ThemeColor::from_rgb8(0x33, 0x33, 0x33),
            surface_well: ThemeColor::from_rgb8(0x14, 0x14, 0x14),
            border: ThemeColor::from_rgb8(0x32, 0x32, 0x32),
            border_strong: ThemeColor::from_rgb8(0x47, 0x47, 0x47),
            fg: ThemeColor::from_rgb8(0xf0, 0xf0, 0xf0),
            fg_secondary: ThemeColor::from_rgb8(0xb8, 0xb8, 0xb8),
            fg_muted: ThemeColor::from_rgb8(0x8e, 0x8e, 0x8e),
            accent,
            accent_hi: ThemeColor::from_rgb8(0xf6, 0xb8, 0x4a),
            on_accent: DARK_INK,
            sem_red: ThemeColor::from_rgb8(0xeb, 0x57, 0x52),
            sem_green: ThemeColor::from_rgb8(0x3d, 0xc7, 0x75),
            sem_amber: ThemeColor::from_rgb8(0xea, 0x9e, 0x24),
            scrim_alpha: 0.40,
            shadow_popover_alpha: 0.42,
            shadow_sheet_alpha: 0.48,
            scenes: DARK_SCENES,
            on_scenes: DARK_ON_SCENES,
            tab_bg,
            tab_band: ThemeColor::from_rgb8(0x17, 0x17, 0x17),
            tab_string: ThemeColor::from_rgb8(0x38, 0x38, 0x38),
            tab_barline: ThemeColor::from_rgb8(0x52, 0x52, 0x52),
            tab_fret_fg,
            tab_note_dim: ThemeColor::from_rgb8(0x78, 0x78, 0x78),
            tab_tech: ThemeColor::from_rgb8(0x9a, 0x9a, 0x9a),
            tab_gutter,
            tab_bar_num: ThemeColor::from_rgb8(0x80, 0x80, 0x80),
            tab_repeat_dot: ThemeColor::from_rgb8(0xea, 0x9e, 0x24),
            tab_bracket: ThemeColor::from_rgb8(0xc0, 0xc0, 0xc0),
            tab_beat_div: ThemeColor::from_rgb8(0x28, 0x28, 0x28),
            tab_loop_inactive: ThemeColor::from_rgb8(0x5a, 0x5a, 0x5a),
            wave_bg: tab_bg,
            wave_peak: ThemeColor::from_rgb8(0x5a, 0x5a, 0x5a),
            wave_rms: ThemeColor::from_rgb8(0x8a, 0x8a, 0x8a),
            wave_cyan: ThemeColor::from_rgb8(0x5c, 0xbd, 0xb8),
            playhead: accent,
            playhead_rim: ThemeColor::from_rgb8(0x0a, 0x0a, 0x0a),
        }
    }

    pub fn light() -> Self {
        let tab_bg = ThemeColor::from_rgb8(0xfa, 0xf9, 0xf5);
        let tab_fret_fg = ThemeColor::from_rgb8(0x18, 0x17, 0x14);
        let tab_gutter = ThemeColor::from_rgb8(0x52, 0x4e, 0x45);
        let accent = ThemeColor::from_rgb8(0x9e, 0x5d, 0x00);
        let mut scenes = LIGHT_SCENES;
        for s in &mut scenes {
            *s = ensure_contrast(*s, LIGHT_INK, 4.5);
        }
        Self {
            name: "Light (Warm Paper)".to_string(),
            is_light: true,
            generation: 0,
            canvas: ThemeColor::from_rgb8(0xf7, 0xf6, 0xf2),
            bg_win: ThemeColor::from_rgb8(0xee, 0xec, 0xe6),
            surface: ThemeColor::from_rgb8(0xff, 0xff, 0xff),
            surface_raised: ThemeColor::from_rgb8(0xeb, 0xe8, 0xe0),
            surface_hover: ThemeColor::from_rgb8(0xdf, 0xdb, 0xd0),
            surface_well: ThemeColor::from_rgb8(0xe0, 0xdd, 0xd3),
            border: ThemeColor::from_rgb8(0xc5, 0xc0, 0xb2),
            border_strong: ThemeColor::from_rgb8(0xa6, 0xa0, 0x90),
            fg: ThemeColor::from_rgb8(0x1b, 0x1a, 0x17),
            fg_secondary: ThemeColor::from_rgb8(0x3b, 0x38, 0x31),
            fg_muted: ThemeColor::from_rgb8(0x64, 0x60, 0x55),
            accent,
            accent_hi: ThemeColor::from_rgb8(0x85, 0x4e, 0x00),
            on_accent: LIGHT_INK,
            sem_red: ThemeColor::from_rgb8(0xc9, 0x38, 0x34),
            sem_green: ThemeColor::from_rgb8(0x1d, 0x8a, 0x4b),
            sem_amber: ThemeColor::from_rgb8(0xa8, 0x64, 0x00),
            scrim_alpha: 0.22,
            shadow_popover_alpha: 0.14,
            shadow_sheet_alpha: 0.18,
            scenes,
            on_scenes: LIGHT_ON_SCENES,
            tab_bg,
            tab_band: ThemeColor::from_rgb8(0xf0, 0xee, 0xe7),
            tab_string: ThemeColor::from_rgb8(0xbd, 0xb8, 0xaa),
            tab_barline: ThemeColor::from_rgb8(0x8d, 0x87, 0x78),
            tab_fret_fg,
            tab_note_dim: ThemeColor::from_rgb8(0x86, 0x81, 0x75),
            tab_tech: ThemeColor::from_rgb8(0x5d, 0x59, 0x50),
            tab_gutter,
            tab_bar_num: ThemeColor::from_rgb8(0x6e, 0x6a, 0x5f),
            tab_repeat_dot: ThemeColor::from_rgb8(0x9e, 0x5d, 0x00),
            tab_bracket: ThemeColor::from_rgb8(0x4a, 0x47, 0x3f),
            tab_beat_div: ThemeColor::from_rgb8(0xe0, 0xdd, 0xd4),
            tab_loop_inactive: ThemeColor::from_rgb8(0x9e, 0x99, 0x8c),
            wave_bg: tab_bg,
            wave_peak: ThemeColor::from_rgb8(0x9c, 0x97, 0x8a),
            wave_rms: ThemeColor::from_rgb8(0x64, 0x60, 0x55),
            wave_cyan: ThemeColor::from_rgb8(0x1e, 0x80, 0x7b),
            playhead: accent,
            playhead_rim: ThemeColor::from_rgb8(0xff, 0xff, 0xff),
        }
    }

    /// Deterministically derives a full WCAG-guarded palette from an Omarchy `colors.toml`.
    ///
    /// Never binds semantic Red/Green/Amber or Scenes 1..=16 to Omarchy ANSI colors.
    pub fn from_colors_toml(name: &str, text: &str) -> Option<Self> {
        let kv = parse_colors_toml(text);
        let bg = kv.get("background").and_then(|s| ThemeColor::from_hex(s))?;
        let raw_fg = kv.get("foreground").and_then(|s| ThemeColor::from_hex(s))?;
        let raw_accent = kv
            .get("accent")
            .and_then(|s| ThemeColor::from_hex(s))
            .unwrap_or(raw_fg);
        let is_light = match kv.get("mode").map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("light") => true,
            Some("dark") => false,
            _ => bg.relative_luminance() >= 0.5,
        };

        let (
            canvas,
            bg_win,
            surface,
            surface_raised,
            surface_hover,
            surface_well,
            border,
            border_strong,
        ) = if is_light {
            (
                bg.mix(BLACK, 0.02),
                bg.mix(BLACK, 0.05),
                bg.mix(WHITE, 0.45),
                bg.mix(BLACK, 0.08),
                bg.mix(BLACK, 0.14),
                bg.mix(BLACK, 0.11),
                bg.mix(raw_fg, 0.22),
                bg.mix(raw_fg, 0.34),
            )
        } else {
            (
                bg.mix(BLACK, 0.18),
                bg,
                bg.mix(WHITE, 0.06),
                bg.mix(WHITE, 0.10),
                bg.mix(WHITE, 0.15),
                bg.mix(BLACK, 0.30),
                bg.mix(raw_fg, 0.14),
                bg.mix(raw_fg, 0.25),
            )
        };

        let fg = ensure_contrast(raw_fg, surface, 7.0);
        let fg_secondary = if is_light {
            ensure_contrast(raw_fg.mix(surface, 0.16), surface, 5.5)
        } else {
            ensure_contrast(raw_fg.mix(surface, 0.26), surface, 4.5)
        };
        let fg_muted = ensure_contrast(raw_fg.mix(surface, 0.46), surface, 3.0);
        let accent = ensure_contrast(raw_accent, surface, 3.0);
        let accent_hi = if is_light {
            accent.mix(BLACK, 0.16)
        } else {
            accent.mix(WHITE, 0.18)
        };
        let on_accent = pick_on_color(accent);

        // Ensure `on_accent` meets 4.5:1 even on extreme mid-tone accents.
        let (accent, on_accent) = if on_accent.contrast_ratio(accent) >= 4.5 {
            (accent, on_accent)
        } else {
            let fixed = ensure_contrast(
                accent,
                if on_accent == DARK_INK {
                    DARK_INK
                } else {
                    LIGHT_INK
                },
                4.5,
            );
            let on_fixed = pick_on_color(fixed);
            (fixed, on_fixed)
        };

        // ANSI-immune semantic colors & Scenes 1..=16 keyed only by polarity.
        let (sem_red, sem_green, sem_amber, scrim_alpha, shadow_popover_alpha, shadow_sheet_alpha) =
            if is_light {
                (
                    ensure_contrast(ThemeColor::from_rgb8(0xc9, 0x38, 0x34), surface, 3.0),
                    ensure_contrast(ThemeColor::from_rgb8(0x1d, 0x8a, 0x4b), surface, 3.0),
                    ensure_contrast(ThemeColor::from_rgb8(0xa8, 0x64, 0x00), surface, 3.0),
                    0.22,
                    0.14,
                    0.18,
                )
            } else {
                (
                    ensure_contrast(ThemeColor::from_rgb8(0xeb, 0x57, 0x52), surface, 3.0),
                    ensure_contrast(ThemeColor::from_rgb8(0x3d, 0xc7, 0x75), surface, 3.0),
                    ensure_contrast(ThemeColor::from_rgb8(0xea, 0x9e, 0x24), surface, 3.0),
                    0.40,
                    0.42,
                    0.48,
                )
            };

        let base_scenes = if is_light { LIGHT_SCENES } else { DARK_SCENES };
        let mut scenes = base_scenes;
        let mut on_scenes = if is_light {
            LIGHT_ON_SCENES
        } else {
            DARK_ON_SCENES
        };
        for i in 0..SCENE_COUNT {
            let s = ensure_contrast(base_scenes[i], surface, 3.0);
            let on = pick_on_color(s);
            let (s, on) = if on.contrast_ratio(s) >= 4.5 {
                (s, on)
            } else {
                let s2 = ensure_contrast(s, on, 4.5);
                (s2, pick_on_color(s2))
            };
            scenes[i] = s;
            on_scenes[i] = on;
        }

        let tab_bg = if is_light {
            bg.mix(WHITE, 0.30)
        } else {
            bg.mix(BLACK, 0.25)
        };
        let tab_band = if is_light {
            tab_bg.mix(BLACK, 0.04)
        } else {
            tab_bg.mix(WHITE, 0.04)
        };
        let tab_string = tab_bg.mix(fg, if is_light { 0.26 } else { 0.20 });
        let tab_barline = tab_bg.mix(fg, if is_light { 0.44 } else { 0.32 });
        let tab_fret_fg = ensure_contrast(fg, tab_bg, 7.0);
        let tab_note_dim = tab_bg.mix(fg, 0.46);
        let tab_tech = ensure_contrast(tab_bg.mix(fg, 0.62), tab_bg, 4.5);
        let tab_gutter = ensure_contrast(tab_bg.mix(fg, 0.62), tab_bg, 4.5);
        let tab_bar_num = tab_bg.mix(fg, 0.50);
        let tab_repeat_dot = accent;
        let tab_bracket = tab_bg.mix(fg, 0.72);
        let tab_beat_div = tab_bg.mix(fg, if is_light { 0.12 } else { 0.10 });
        let tab_loop_inactive = tab_bg.mix(fg, 0.36);

        let wave_peak = tab_bg.mix(fg, 0.36);
        let wave_rms = tab_bg.mix(fg, 0.54);
        let wave_cyan = ensure_contrast(
            if is_light {
                ThemeColor::from_rgb8(0x1e, 0x80, 0x7b)
            } else {
                ThemeColor::from_rgb8(0x5c, 0xbd, 0xb8)
            },
            tab_bg,
            3.0,
        );
        let playhead_rim = if is_light { WHITE } else { DARK_INK };

        Some(Self {
            name: name.to_string(),
            is_light,
            generation: 0,
            canvas,
            bg_win,
            surface,
            surface_raised,
            surface_hover,
            surface_well,
            border,
            border_strong,
            fg,
            fg_secondary,
            fg_muted,
            accent,
            accent_hi,
            on_accent,
            sem_red,
            sem_green,
            sem_amber,
            scrim_alpha,
            shadow_popover_alpha,
            shadow_sheet_alpha,
            scenes,
            on_scenes,
            tab_bg,
            tab_band,
            tab_string,
            tab_barline,
            tab_fret_fg,
            tab_note_dim,
            tab_tech,
            tab_gutter,
            tab_bar_num,
            tab_repeat_dot,
            tab_bracket,
            tab_beat_div,
            tab_loop_inactive,
            wave_bg: tab_bg,
            wave_peak,
            wave_rms,
            wave_cyan,
            playhead: accent,
            playhead_rim,
        })
    }

    /// Returns the color pair `(fill, on_fill)` for a 1-based Scene number (`1..=16`).
    #[allow(dead_code)] // Used by Phase 2 migrated Scene controls.
    pub fn scene_colors(&self, scene: u8) -> (ThemeColor, ThemeColor) {
        let idx = (scene.clamp(1, SCENE_COUNT as u8) - 1) as usize;
        (self.scenes[idx], self.on_scenes[idx])
    }

    /// Returns a clone with the provided monotonic generation number.
    #[allow(dead_code)] // Consumed by Ticket #151 live Omarchy theme watcher.
    pub fn with_generation(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    /// Emits the GTK >= 4.16 `:root { --token: ...; }` custom property block.
    pub fn to_root_css(&self) -> String {
        let mut s = String::from(":root {\n");
        let vars = [
            ("--canvas", self.canvas),
            ("--bg-win", self.bg_win),
            ("--surface", self.surface),
            ("--surface-raised", self.surface_raised),
            ("--surface-hover", self.surface_hover),
            ("--surface-well", self.surface_well),
            ("--border", self.border),
            ("--border-strong", self.border_strong),
            ("--fg", self.fg),
            ("--fg-secondary", self.fg_secondary),
            ("--fg-muted", self.fg_muted),
            ("--accent", self.accent),
            ("--accent-hi", self.accent_hi),
            ("--on-accent", self.on_accent),
            ("--sem-red", self.sem_red),
            ("--sem-green", self.sem_green),
            ("--sem-amber", self.sem_amber),
        ];
        for (k, v) in vars {
            s.push_str(&format!("  {k}: {};\n", v.to_hex()));
        }
        s.push_str(&format!(
            "  --scrim: rgba(0, 0, 0, {:.2});\n",
            self.scrim_alpha
        ));
        s.push_str(&format!(
            "  --shadow-popover: rgba(0, 0, 0, {:.2});\n",
            self.shadow_popover_alpha
        ));
        s.push_str(&format!(
            "  --shadow-sheet: rgba(0, 0, 0, {:.2});\n",
            self.shadow_sheet_alpha
        ));
        for i in 0..SCENE_COUNT {
            let n = i + 1;
            s.push_str(&format!("  --scene-{n}: {};\n", self.scenes[i].to_hex()));
            s.push_str(&format!(
                "  --on-scene-{n}: {};\n",
                self.on_scenes[i].to_hex()
            ));
        }
        s.push_str("}\n");
        s
    }
}

/// Builds the full token CSS payload (`:root` + caller-supplied `component_css`).
pub fn build_app_css(palette: &ThemePalette, component_css: &str) -> String {
    let mut css = palette.to_root_css();
    css.push('\n');
    css.push_str(component_css);
    css
}

/// Minimal pure-Rust TOML key-value parser for Omarchy `colors.toml`.
pub fn parse_colors_toml(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_string();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            out.insert(key, val);
        }
    }
    out
}

/// Returns `$XDG_STATE_HOME/omarchy/current` (or `~/.local/state/omarchy/current`).
pub fn omarchy_current_dir() -> PathBuf {
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").unwrap_or_default();
            PathBuf::from(home).join(".local/state")
        });
    state_home.join("omarchy/current")
}

/// Reads the live Omarchy theme from `$XDG_STATE_HOME/omarchy/current/`.
pub fn read_omarchy_live_theme() -> (String, String, Option<ThemePalette>) {
    let dir = omarchy_current_dir();
    let slug = fs::read_to_string(dir.join("theme.name"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let omarchy_gen = fs::read_to_string(dir.join("theme.generation"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let colors = fs::read_to_string(dir.join("theme/colors.toml")).ok();
    let label = if slug.is_empty() {
        "Omarchy Live".to_string()
    } else {
        format!("Omarchy: {slug}")
    };
    let palette = colors.and_then(|c| ThemePalette::from_colors_toml(&label, &c));
    (slug, omarchy_gen, palette)
}

/// Loads a named Omarchy theme from `/usr/share/omarchy/themes/<slug>/colors.toml`,
/// falling back to `fallback_toml` when absent.
#[cfg(any(test, feature = "test-support"))]
pub fn load_named_omarchy_theme(slug: &str, fallback_toml: &str) -> ThemePalette {
    #[cfg(unix)]
    let raw = {
        let path = Path::new("/usr/share/omarchy/themes")
            .join(slug)
            .join("colors.toml");
        fs::read_to_string(path).unwrap_or_else(|_| fallback_toml.to_string())
    };
    #[cfg(not(unix))]
    let raw = fallback_toml.to_string();
    ThemePalette::from_colors_toml(&format!("Omarchy: {slug}"), &raw)
        .unwrap_or_else(ThemePalette::dark)
}

/// Resolves the active palette for `mode`, returning `(palette, live_slug, omarchy_gen)`.
pub fn resolve_palette(mode: ThemeMode) -> (ThemePalette, String, String) {
    match mode {
        ThemeMode::System => {
            let (slug, omarchy_gen, pal) = read_omarchy_live_theme();
            (pal.unwrap_or_else(ThemePalette::dark), slug, omarchy_gen)
        }
        ThemeMode::Dark => (ThemePalette::dark(), String::new(), String::new()),
        ThemeMode::Light => (ThemePalette::light(), String::new(), String::new()),
    }
}

/// Unused helper guard so `Path` stays clean in non-test builds.
#[allow(dead_code)]
fn _omarchy_themes_dir() -> &'static Path {
    Path::new("/usr/share/omarchy/themes")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_wcag_floors(p: &ThemePalette) {
        let fg_surface = p.fg.contrast_ratio(p.surface);
        assert!(
            fg_surface >= 7.0,
            "{}: fg/surface {:.2} < 7.0",
            p.name,
            fg_surface
        );
        let fret_tab = p.tab_fret_fg.contrast_ratio(p.tab_bg);
        assert!(
            fret_tab >= 7.0,
            "{}: tab_fret_fg/tab_bg {:.2} < 7.0",
            p.name,
            fret_tab
        );
        let fg_sec = p.fg_secondary.contrast_ratio(p.surface);
        assert!(
            fg_sec >= 4.5,
            "{}: fg_secondary/surface {:.2} < 4.5",
            p.name,
            fg_sec
        );
        let on_acc = p.on_accent.contrast_ratio(p.accent);
        assert!(
            on_acc >= 4.5,
            "{}: on_accent/accent {:.2} < 4.5",
            p.name,
            on_acc
        );
        let fg_mut = p.fg_muted.contrast_ratio(p.surface);
        assert!(
            fg_mut >= 3.0,
            "{}: fg_muted/surface {:.2} < 3.0",
            p.name,
            fg_mut
        );
        let acc_surf = p.accent.contrast_ratio(p.surface);
        assert!(
            acc_surf >= 3.0,
            "{}: accent/surface {:.2} < 3.0",
            p.name,
            acc_surf
        );
        let sem_red = p.sem_red.contrast_ratio(p.surface);
        assert!(
            sem_red >= 3.0,
            "{}: sem_red/surface {:.2} < 3.0",
            p.name,
            sem_red
        );
        let sem_green = p.sem_green.contrast_ratio(p.surface);
        assert!(
            sem_green >= 3.0,
            "{}: sem_green/surface {:.2} < 3.0",
            p.name,
            sem_green
        );
        let sem_amber = p.sem_amber.contrast_ratio(p.surface);
        assert!(
            sem_amber >= 3.0,
            "{}: sem_amber/surface {:.2} < 3.0",
            p.name,
            sem_amber
        );
        let tab_gutter = p.tab_gutter.contrast_ratio(p.tab_bg);
        assert!(
            tab_gutter >= 4.5,
            "{}: tab_gutter/tab_bg {:.2} < 4.5",
            p.name,
            tab_gutter
        );
        for i in 0..SCENE_COUNT {
            let n = i + 1;
            let on_sc = p.on_scenes[i].contrast_ratio(p.scenes[i]);
            assert!(
                on_sc >= 4.5,
                "{}: on_scene_{n}/scene_{n} {:.2} < 4.5 ({} on {})",
                p.name,
                on_sc,
                p.on_scenes[i].to_hex(),
                p.scenes[i].to_hex()
            );
            let sc_surf = p.scenes[i].contrast_ratio(p.surface);
            assert!(
                sc_surf >= 3.0,
                "{}: scene_{n}/surface {:.2} < 3.0 ({} on {})",
                p.name,
                sc_surf,
                p.scenes[i].to_hex(),
                p.surface.to_hex()
            );
        }
    }

    pub(crate) fn fixture_palettes() -> Vec<ThemePalette> {
        let omarchy_fixtures = [
            (
                "lupine",
                "mode = \"dark\"\nbackground = \"#1d1924\"\nforeground = \"#e4deee\"\naccent = \"#b794f4\"\n",
            ),
            (
                "tokyo-night",
                "mode = \"dark\"\nbackground = \"#1a1b26\"\nforeground = \"#a9b1d6\"\naccent = \"#7aa2f7\"\n",
            ),
            (
                "vantablack",
                "mode = \"dark\"\nbackground = \"#000000\"\nforeground = \"#ffffff\"\naccent = \"#8d8d8d\"\n",
            ),
            (
                "white",
                "mode = \"light\"\nbackground = \"#ffffff\"\nforeground = \"#000000\"\naccent = \"#6e6e6e\"\n",
            ),
            (
                "hackerman",
                "mode = \"dark\"\nbackground = \"#0b0f0c\"\nforeground = \"#a7f3c8\"\naccent = \"#22c55e\"\n",
            ),
            (
                "kanagawa",
                "mode = \"dark\"\nbackground = \"#1f1f28\"\nforeground = \"#dcd7ba\"\n",
            ),
            (
                "rose-pine",
                "mode = \"dark\"\nbackground = \"#191724\"\nforeground = \"#e0def4\"\naccent = \"#ebbcba\"\n",
            ),
            (
                "catppuccin-latte",
                "mode = \"light\"\nbackground = \"#eff1f5\"\nforeground = \"#4c4f69\"\naccent = \"#1e66f5\"\n",
            ),
            (
                "flexoki-light",
                "mode = \"light\"\nbackground = \"#fffcf0\"\nforeground = \"#100f0f\"\naccent = \"#af3029\"\n",
            ),
        ];
        let mut out = vec![ThemePalette::dark(), ThemePalette::light()];
        for (slug, fallback) in omarchy_fixtures {
            out.push(load_named_omarchy_theme(slug, fallback));
        }
        out
    }

    #[test]
    fn wcag_floors_hold_for_all_palettes() {
        for p in fixture_palettes() {
            assert_wcag_floors(&p);
        }
    }

    #[test]
    fn root_css_emits_core_and_all_scene_tokens() {
        let p = ThemePalette::dark();
        let css = p.to_root_css();
        assert!(css.starts_with(":root {"));
        assert!(css.contains("--accent: #ea9e24;"));
        assert!(css.contains("--scrim: rgba(0, 0, 0, 0.40);"));
        for i in 1..=SCENE_COUNT {
            assert!(css.contains(&format!("--scene-{i}:")));
            assert!(css.contains(&format!("--on-scene-{i}:")));
        }

        let light = ThemePalette::light();
        let lcss = light.to_root_css();
        assert!(lcss.contains("--accent: #9e5d00;"));
        assert!(lcss.contains("--scrim: rgba(0, 0, 0, 0.22);"));
    }

    #[test]
    fn omarchy_derivation_ignores_ansi_semantic_overrides() {
        let toml = r##"
mode = "dark"
background = "#181818"
foreground = "#eeeeee"
accent = "#66aaff"
red = "#00ff00"
green = "#ff0000"
yellow = "#0000ff"
"##;
        let p = ThemePalette::from_colors_toml("Test", toml).unwrap();
        assert_eq!(p.sem_red.to_hex(), "#eb5752");
        assert_eq!(p.sem_green.to_hex(), "#3dc775");
        assert_eq!(p.sem_amber.to_hex(), "#ea9e24");
    }

    #[test]
    fn theme_mode_roundtrip_and_defaults() {
        assert_eq!(ThemeMode::default(), ThemeMode::System);
        assert_eq!(ThemeMode::from_str_lossy("dark"), ThemeMode::Dark);
        assert_eq!(ThemeMode::from_str_lossy("light"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_str_lossy("system"), ThemeMode::System);
        assert_eq!(ThemeMode::from_str_lossy("unknown"), ThemeMode::System);
    }
}
