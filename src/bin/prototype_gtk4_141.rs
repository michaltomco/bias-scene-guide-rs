//! PROTOTYPE (throwaway, ticket #141, parent map #131):
//! "Verify Silent Studio Strip and Themes in Native GTK4 (Stage 2 Visual Prototype)"
//!
//! Run interactively:
//!   cargo run --bin prototype_gtk4_141
//! Run CSS + WCAG 2.1 contrast self-check:
//!   cargo run --bin prototype_gtk4_141 -- --self-check
//!
//! All state lives in memory only (no persistence). Uses the real, unmodified
//! `src/icons.rs` Cairo silhouettes, real PangoCairo fonts, GTK >= 4.16 `:root`
//! CSS custom properties + `color-mix()`, and a live Omarchy parent-directory
//! watcher on `$XDG_STATE_HOME/omarchy/current/`.

use gtk4::cairo::{Context, LineCap, LineJoin};
use gtk4::gdk;
use gtk4::gio::{self, prelude::*};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, CenterBox, CssProvider,
    DrawingArea, EventControllerKey, EventControllerMotion, EventControllerScroll,
    EventControllerScrollFlags, GestureClick, Grid, Label, Orientation, Overlay, Scale,
    ScrolledWindow, Separator,
};
use pangocairo::pango::{EllipsizeMode, FontDescription};
use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

// Stub only the single enum referenced by `src/icons.rs` so we reuse the real
// production silhouettes without pulling in audio/mpv modules.
mod rec_audio {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[allow(dead_code)]
    pub enum MetronomeSound {
        Woodblock,
        Rimshot,
        Digital,
        Cowbell,
        HiHat,
    }
}

#[path = "../icons.rs"]
#[allow(dead_code)]
mod icons;

// ── Color & WCAG 2.1 Math ────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

impl Rgb {
    const fn new(r: f64, g: f64, b: f64) -> Self {
        Self { r, g, b }
    }

    fn from_hex(s: &str) -> Option<Self> {
        let h = s.trim().trim_start_matches('#');
        if h.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&h[0..2], 16).ok()? as f64 / 255.0;
        let g = u8::from_str_radix(&h[2..4], 16).ok()? as f64 / 255.0;
        let b = u8::from_str_radix(&h[4..6], 16).ok()? as f64 / 255.0;
        Some(Self { r, g, b })
    }

    fn to_hex(self) -> String {
        let clamp = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!(
            "#{:02x}{:02x}{:02x}",
            clamp(self.r),
            clamp(self.g),
            clamp(self.b)
        )
    }

    fn rgba(self, a: f64) -> (f64, f64, f64, f64) {
        (self.r, self.g, self.b, a)
    }

    fn mix(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    fn relative_luminance(self) -> f64 {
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

    fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}

const DARK_INK: Rgb = Rgb::new(
    0x14 as f64 / 255.0,
    0x14 as f64 / 255.0,
    0x14 as f64 / 255.0,
);
const LIGHT_INK: Rgb = Rgb::new(
    0xfa as f64 / 255.0,
    0xfa as f64 / 255.0,
    0xfa as f64 / 255.0,
);

fn pick_on_color(bg: Rgb) -> Rgb {
    if bg.contrast_ratio(DARK_INK) >= bg.contrast_ratio(LIGHT_INK) {
        DARK_INK
    } else {
        LIGHT_INK
    }
}

/// Nudge `color` toward white (on dark backgrounds) or black (on light backgrounds)
/// until it achieves at least `min_ratio` WCAG 2.1 contrast against `against`.
fn ensure_contrast(color: Rgb, against: Rgb, min_ratio: f64) -> Rgb {
    if color.contrast_ratio(against) >= min_ratio {
        return color;
    }
    let target = if against.relative_luminance() < 0.5 {
        Rgb::new(1.0, 1.0, 1.0)
    } else {
        Rgb::new(0.0, 0.0, 0.0)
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

// ── Theme Architecture (#137) ────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeMode {
    System,
    Dark,
    Light,
    TokyoNight,
    Vantablack,
    White,
}

impl ThemeMode {
    fn label(self, live_slug: &str) -> String {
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
            Self::TokyoNight => "Tokyo Night".to_string(),
            Self::Vantablack => "Vantablack".to_string(),
            Self::White => "White".to_string(),
        }
    }
}

#[derive(Clone, Debug)]
struct ThemePalette {
    name: String,
    is_light: bool,
    canvas: Rgb,
    bg_win: Rgb,
    surface: Rgb,
    surface_raised: Rgb,
    surface_hover: Rgb,
    surface_well: Rgb,
    border: Rgb,
    border_strong: Rgb,
    fg: Rgb,
    fg_secondary: Rgb,
    fg_muted: Rgb,
    accent: Rgb,
    accent_hi: Rgb,
    on_accent: Rgb,
    // Locked ANSI-immune musical semantics
    sem_red: Rgb,
    sem_green: Rgb,
    sem_amber: Rgb,
    scenes: [Rgb; 5],
    // Adaptive Tab Timeline canvas
    tab_bg: Rgb,
    tab_band: Rgb,
    tab_string: Rgb,
    tab_barline: Rgb,
    #[allow(dead_code)]
    tab_fret_bg: Rgb,
    tab_fret_fg: Rgb,
    tab_gutter: Rgb,
}

impl ThemePalette {
    fn dark() -> Self {
        Self {
            name: "Dark (Studio Amber)".to_string(),
            is_light: false,
            canvas: Rgb::from_hex("#161616").unwrap(),
            bg_win: Rgb::from_hex("#191919").unwrap(),
            surface: Rgb::from_hex("#222222").unwrap(),
            surface_raised: Rgb::from_hex("#292929").unwrap(),
            surface_hover: Rgb::from_hex("#333333").unwrap(),
            surface_well: Rgb::from_hex("#141414").unwrap(),
            border: Rgb::from_hex("#323232").unwrap(),
            border_strong: Rgb::from_hex("#474747").unwrap(),
            fg: Rgb::from_hex("#f0f0f0").unwrap(),
            fg_secondary: Rgb::from_hex("#b8b8b8").unwrap(),
            fg_muted: Rgb::from_hex("#8e8e8e").unwrap(),
            accent: Rgb::from_hex("#ea9e24").unwrap(),
            accent_hi: Rgb::from_hex("#f6b84a").unwrap(),
            on_accent: DARK_INK,
            sem_red: Rgb::from_hex("#eb5752").unwrap(),
            sem_green: Rgb::from_hex("#3dc775").unwrap(),
            sem_amber: Rgb::from_hex("#ea9e24").unwrap(),
            scenes: [
                Rgb::from_hex("#5cbdb8").unwrap(),
                Rgb::from_hex("#ea9e24").unwrap(),
                Rgb::from_hex("#b87aeb").unwrap(),
                Rgb::from_hex("#3dc775").unwrap(),
                Rgb::from_hex("#f58a3d").unwrap(),
            ],
            tab_bg: Rgb::from_hex("#121212").unwrap(),
            tab_band: Rgb::from_hex("#171717").unwrap(),
            tab_string: Rgb::from_hex("#383838").unwrap(),
            tab_barline: Rgb::from_hex("#525252").unwrap(),
            tab_fret_bg: Rgb::from_hex("#121212").unwrap(),
            tab_fret_fg: Rgb::from_hex("#f2f2f2").unwrap(),
            tab_gutter: Rgb::from_hex("#9a9a9a").unwrap(),
        }
    }

    fn light() -> Self {
        Self {
            name: "Light (Warm Paper)".to_string(),
            is_light: true,
            canvas: Rgb::from_hex("#f7f6f2").unwrap(),
            bg_win: Rgb::from_hex("#eeece6").unwrap(),
            surface: Rgb::from_hex("#ffffff").unwrap(),
            surface_raised: Rgb::from_hex("#f4f2ec").unwrap(),
            surface_hover: Rgb::from_hex("#e7e4dc").unwrap(),
            surface_well: Rgb::from_hex("#e5e2d9").unwrap(),
            border: Rgb::from_hex("#d1cdc0").unwrap(),
            border_strong: Rgb::from_hex("#b4afa0").unwrap(),
            fg: Rgb::from_hex("#1b1a17").unwrap(),
            fg_secondary: Rgb::from_hex("#4b483f").unwrap(),
            fg_muted: Rgb::from_hex("#646055").unwrap(),
            accent: Rgb::from_hex("#9e5d00").unwrap(),
            accent_hi: Rgb::from_hex("#854e00").unwrap(),
            on_accent: LIGHT_INK,
            sem_red: Rgb::from_hex("#c93834").unwrap(),
            sem_green: Rgb::from_hex("#1d8a4b").unwrap(),
            sem_amber: Rgb::from_hex("#a86400").unwrap(),
            scenes: [
                Rgb::from_hex("#0f7f7a").unwrap(),
                Rgb::from_hex("#b86e00").unwrap(),
                Rgb::from_hex("#7f3fb8").unwrap(),
                Rgb::from_hex("#1d8a4b").unwrap(),
                Rgb::from_hex("#c45311").unwrap(),
            ],
            tab_bg: Rgb::from_hex("#faf9f5").unwrap(),
            tab_band: Rgb::from_hex("#f0eee7").unwrap(),
            tab_string: Rgb::from_hex("#bdb8aa").unwrap(),
            tab_barline: Rgb::from_hex("#8d8778").unwrap(),
            tab_fret_bg: Rgb::from_hex("#faf9f5").unwrap(),
            tab_fret_fg: Rgb::from_hex("#181714").unwrap(),
            tab_gutter: Rgb::from_hex("#524e45").unwrap(),
        }
    }

    fn from_colors_toml(name: &str, content: &str) -> Option<Self> {
        let map = parse_colors_toml(content);
        let bg = map.get("background").and_then(|s| Rgb::from_hex(s))?;
        let fg = map.get("foreground").and_then(|s| Rgb::from_hex(s))?;
        let raw_accent = map
            .get("accent")
            .and_then(|s| Rgb::from_hex(s))
            .unwrap_or(fg);

        let is_light = match map.get("mode").map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("light") => true,
            Some("dark") => false,
            _ => bg.relative_luminance() >= 0.5,
        };

        let (canvas, surface, surface_raised, surface_hover, surface_well, border, border_strong) =
            if is_light {
                (
                    bg.mix(Rgb::new(1.0, 1.0, 1.0), 0.35),
                    bg.mix(Rgb::new(1.0, 1.0, 1.0), 0.55),
                    bg.mix(fg, 0.04),
                    bg.mix(fg, 0.09),
                    bg.mix(fg, 0.06),
                    bg.mix(fg, 0.16),
                    bg.mix(fg, 0.28),
                )
            } else {
                let dark_floor = Rgb::new(0.03, 0.03, 0.03);
                (
                    bg.mix(dark_floor, 0.35),
                    bg.mix(fg, 0.06),
                    bg.mix(fg, 0.10),
                    bg.mix(fg, 0.16),
                    bg.mix(dark_floor, 0.45),
                    bg.mix(fg, 0.16),
                    bg.mix(fg, 0.28),
                )
            };

        let fg_checked = ensure_contrast(fg, surface, 4.5);
        let fg_secondary = ensure_contrast(bg.mix(fg, 0.76), surface, 4.5);
        let fg_muted = ensure_contrast(bg.mix(fg, 0.56), surface, 3.0);

        let accent = ensure_contrast(raw_accent, surface, 3.0);
        let accent_hi = if is_light {
            accent.mix(Rgb::new(0.0, 0.0, 0.0), 0.14)
        } else {
            accent.mix(Rgb::new(1.0, 1.0, 1.0), 0.16)
        };
        let on_accent = pick_on_color(accent);

        let (sem_red, sem_green, sem_amber, scenes) = if is_light {
            (
                Rgb::from_hex("#c93834").unwrap(),
                Rgb::from_hex("#1d8a4b").unwrap(),
                Rgb::from_hex("#a86400").unwrap(),
                [
                    Rgb::from_hex("#0f7f7a").unwrap(),
                    Rgb::from_hex("#b86e00").unwrap(),
                    Rgb::from_hex("#7f3fb8").unwrap(),
                    Rgb::from_hex("#1d8a4b").unwrap(),
                    Rgb::from_hex("#c45311").unwrap(),
                ],
            )
        } else {
            (
                Rgb::from_hex("#eb5752").unwrap(),
                Rgb::from_hex("#3dc775").unwrap(),
                Rgb::from_hex("#ea9e24").unwrap(),
                [
                    Rgb::from_hex("#5cbdb8").unwrap(),
                    Rgb::from_hex("#ea9e24").unwrap(),
                    Rgb::from_hex("#b87aeb").unwrap(),
                    Rgb::from_hex("#3dc775").unwrap(),
                    Rgb::from_hex("#f58a3d").unwrap(),
                ],
            )
        };

        let (tab_bg, tab_band, tab_string, tab_barline, tab_fret_fg, tab_gutter) = if is_light {
            let tbg = bg.mix(Rgb::new(1.0, 1.0, 1.0), 0.5);
            (
                tbg,
                tbg.mix(fg, 0.045),
                tbg.mix(fg, 0.25),
                tbg.mix(fg, 0.44),
                ensure_contrast(fg, tbg, 7.0),
                ensure_contrast(tbg.mix(fg, 0.62), tbg, 4.5),
            )
        } else {
            let tbg = bg.mix(Rgb::new(0.02, 0.02, 0.02), 0.35);
            (
                tbg,
                tbg.mix(fg, 0.04),
                tbg.mix(fg, 0.20),
                tbg.mix(fg, 0.32),
                ensure_contrast(fg, tbg, 7.0),
                ensure_contrast(tbg.mix(fg, 0.60), tbg, 4.5),
            )
        };

        Some(Self {
            name: name.to_string(),
            is_light,
            canvas,
            bg_win: bg,
            surface,
            surface_raised,
            surface_hover,
            surface_well,
            border,
            border_strong,
            fg: fg_checked,
            fg_secondary,
            fg_muted,
            accent,
            accent_hi,
            on_accent,
            sem_red,
            sem_green,
            sem_amber,
            scenes,
            tab_bg,
            tab_band,
            tab_string,
            tab_barline,
            tab_fret_bg: tab_bg,
            tab_fret_fg,
            tab_gutter,
        })
    }

    fn to_root_css(&self) -> String {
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
        s.push_str("}\n\n");
        s.push_str(STATIC_CSS);
        s
    }
}

fn parse_colors_toml(text: &str) -> HashMap<String, String> {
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

fn omarchy_current_dir() -> PathBuf {
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").unwrap_or_default();
            PathBuf::from(home).join(".local/state")
        });
    state_home.join("omarchy/current")
}

fn read_omarchy_live_theme() -> (String, String, Option<ThemePalette>) {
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

fn load_named_omarchy_theme(slug: &str, fallback_toml: &str) -> ThemePalette {
    let path = Path::new("/usr/share/omarchy/themes")
        .join(slug)
        .join("colors.toml");
    let raw = fs::read_to_string(path).unwrap_or_else(|_| fallback_toml.to_string());
    ThemePalette::from_colors_toml(&format!("Omarchy: {slug}"), &raw)
        .unwrap_or_else(ThemePalette::dark)
}

fn resolve_palette(mode: ThemeMode) -> (ThemePalette, String, String) {
    match mode {
        ThemeMode::System => {
            let (slug, omarchy_gen, pal) = read_omarchy_live_theme();
            (pal.unwrap_or_else(ThemePalette::dark), slug, omarchy_gen)
        }
        ThemeMode::Dark => (ThemePalette::dark(), String::new(), String::new()),
        ThemeMode::Light => (ThemePalette::light(), String::new(), String::new()),
        ThemeMode::TokyoNight => (
            load_named_omarchy_theme(
                "tokyo-night",
                "mode = \"dark\"\nbackground = \"#1a1b26\"\nforeground = \"#a9b1d6\"\naccent = \"#7aa2f7\"\n",
            ),
            "tokyo-night".to_string(),
            String::new(),
        ),
        ThemeMode::Vantablack => (
            load_named_omarchy_theme(
                "vantablack",
                "mode = \"dark\"\nbackground = \"#000000\"\nforeground = \"#ffffff\"\naccent = \"#8d8d8d\"\n",
            ),
            "vantablack".to_string(),
            String::new(),
        ),
        ThemeMode::White => (
            load_named_omarchy_theme(
                "white",
                "mode = \"light\"\nbackground = \"#ffffff\"\nforeground = \"#000000\"\naccent = \"#6e6e6e\"\n",
            ),
            "white".to_string(),
            String::new(),
        ),
    }
}

// ── Static Tokenized GTK4 CSS (Zero Raw Hex Colors, Zero @define-color) ─────

const STATIC_CSS: &str = r#"
window.proto-root {
  background-color: var(--canvas);
  color: var(--fg);
  font-family: sans-serif;
  font-size: 13px;
}

/* Prototype Harness Bar (visually distinct from simulated Fretline window) */
.harness-bar {
  background-color: var(--surface-well);
  border-bottom: 1px solid var(--border-strong);
  padding: 6px 12px;
}
.harness-badge {
  background-color: var(--accent);
  color: var(--on-accent);
  font-family: monospace;
  font-size: 10px;
  font-weight: 700;
  border-radius: 4px;
  padding: 2px 7px;
  letter-spacing: 0.4px;
}
.harness-lbl {
  color: var(--fg-muted);
  font-family: monospace;
  font-size: 10px;
  font-weight: 700;
  letter-spacing: 0.35px;
}
.harness-btn {
  background-color: var(--surface);
  color: var(--fg-secondary);
  border: 1px solid var(--border);
  border-radius: 5px;
  padding: 2px 8px;
  min-height: 24px;
  font-size: 11px;
  font-weight: 600;
  background-image: none;
  box-shadow: none;
}
.harness-btn:hover {
  background-color: var(--surface-hover);
  color: var(--fg);
  border-color: var(--border-strong);
}
.harness-btn.is-active {
  background-color: var(--accent);
  color: var(--on-accent);
  border-color: var(--accent);
}
.harness-btn.is-rec {
  background-color: color-mix(in srgb, var(--sem-red) 16%, transparent);
  color: var(--sem-red);
  border-color: var(--sem-red);
}
.harness-state {
  color: var(--fg-secondary);
  font-family: monospace;
  font-size: 10px;
  background-color: var(--surface);
  border: 1px solid var(--border);
  border-radius: 4px;
  padding: 3px 8px;
}

/* Simulated Fretline Window Frame (Variant A: Silent Studio Strip) */
.app-stage {
  background-color: var(--canvas);
  padding: 12px;
}
.app-frame {
  background-color: var(--bg-win);
  color: var(--fg);
  border: 1px solid var(--border-strong);
  border-radius: 10px;
  box-shadow: 0 12px 32px color-mix(in srgb, black 35%, transparent);
}

/* Slim 36px Header */
.fl-header {
  background-color: var(--bg-win);
  border-bottom: 1px solid var(--border);
  min-height: 36px;
  padding: 0 10px;
  border-top-left-radius: 9px;
  border-top-right-radius: 9px;
}
.song-trigger {
  background-color: transparent;
  background-image: none;
  border: 1px solid transparent;
  border-radius: 6px;
  padding: 2px 10px;
  min-height: 26px;
  color: var(--fg);
  box-shadow: none;
}
.song-trigger:hover {
  background-color: var(--surface-hover);
  border-color: var(--border);
}
.song-trigger.is-open {
  background-color: color-mix(in srgb, var(--accent) 14%, transparent);
  border-color: var(--accent);
}
.song-title {
  font-size: 13px;
  font-weight: 700;
  color: var(--fg);
}
.song-artist {
  font-size: 12px;
  font-weight: 500;
  color: var(--fg-muted);
}
.recall-time {
  font-family: monospace;
  font-size: 10px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  color: var(--fg-secondary);
}
.recall-dot {
  background-color: var(--sem-amber);
  border-radius: 99px;
  min-width: 6px;
  min-height: 6px;
}
.help-active-pill {
  background-color: color-mix(in srgb, var(--accent) 18%, transparent);
  border: 1px solid var(--accent);
  color: var(--fg);
  border-radius: 5px;
  padding: 1px 7px;
  font-family: monospace;
  font-size: 10px;
  font-weight: 700;
}

/* Player Strip & Centered Collapsed-Tabs Card */
.player-strip {
  background-color: var(--bg-win);
  border-bottom: 1px solid var(--border);
  padding: 6px 12px;
}
.player-strip-collapsed {
  background-color: var(--bg-win);
  border-bottom: none;
  padding: 24px;
}
.player-card-centered {
  background-color: var(--surface);
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 16px 18px;
  box-shadow: 0 6px 20px color-mix(in srgb, black 22%, transparent);
}

/* Silent Studio Strip Icon Buttons */
.fl-btn {
  background-color: transparent;
  background-image: none;
  border: 1px solid transparent;
  border-radius: 6px;
  min-width: 28px;
  min-height: 28px;
  padding: 0 4px;
  color: var(--fg-secondary);
  box-shadow: none;
}
.fl-btn:hover {
  background-color: var(--surface-hover);
  color: var(--fg);
}
.fl-btn.is-active {
  background-color: var(--accent);
  color: var(--on-accent);
  border-color: transparent;
}
.fl-btn.is-active:hover {
  background-color: var(--accent-hi);
  color: var(--on-accent);
}
.fl-btn.is-alert {
  background-color: color-mix(in srgb, var(--sem-red) 14%, transparent);
  border-color: var(--sem-red);
  color: var(--sem-red);
}
.fl-btn.is-rec-live {
  background-color: color-mix(in srgb, var(--sem-red) 18%, transparent);
  border-color: var(--sem-red);
  color: var(--sem-red);
}
.fl-btn-play {
  background-color: var(--surface-raised);
  border: 1px solid var(--border);
  min-width: 34px;
  min-height: 28px;
}
.fl-btn-play:hover {
  background-color: var(--surface-hover);
  border-color: var(--border-strong);
}
.fl-btn-play.is-active {
  background-color: var(--accent);
  border-color: transparent;
  color: var(--on-accent);
}
.fl-val-pill {
  font-family: monospace;
  font-size: 10px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  padding: 0 4px;
}

/* 9-Icon Audio Mix Bar */
.mix-bar {
  background-color: transparent;
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 1px;
}
.mix-sep {
  background-color: var(--border);
  min-width: 1px;
  min-height: 16px;
  margin: 0 2px;
}
.mix-btn {
  background-color: transparent;
  background-image: none;
  border: none;
  border-radius: 4px;
  min-height: 22px;
  min-width: 34px;
  padding: 0;
  box-shadow: none;
}
.mix-btn.compact {
  min-width: 24px;
}
.mix-btn:hover {
  background-color: var(--surface-hover);
}
.mix-btn.is-active {
  background-color: var(--accent);
}

/* Timeline Meta Row */
.tl-meta {
  font-family: monospace;
  font-size: 10px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  color: var(--fg-muted);
}

/* Tab Timeline Sub-Bar */
.tabs-subbar {
  background-color: var(--surface);
  border-bottom: 1px solid var(--border);
  min-height: 26px;
  padding: 0 12px;
}
.tabs-meta {
  font-family: monospace;
  font-size: 10px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  color: var(--fg-muted);
}
.tabs-part-name {
  font-size: 10px;
  font-weight: 700;
  color: var(--fg);
}

/* Ableton-Style Slim Bottom Info Strip */
.info-strip {
  background-color: var(--surface);
  border-top: 1px solid var(--border);
  min-height: 26px;
  padding: 0 12px;
  border-bottom-left-radius: 9px;
  border-bottom-right-radius: 9px;
}
.info-title {
  font-size: 11px;
  font-weight: 700;
  color: var(--fg);
}
.info-key {
  font-family: monospace;
  font-size: 9px;
  font-weight: 700;
  color: var(--fg-muted);
  background-color: var(--surface-well);
  border: 1px solid var(--border-strong);
  border-radius: 4px;
  padding: 1px 5px;
}
.info-desc {
  font-size: 11px;
  color: var(--fg-secondary);
}

/* Floating Tier 1 Popovers */
.tier1-popover {
  background-color: var(--surface-raised);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  padding: 10px;
  box-shadow: 0 12px 28px color-mix(in srgb, black 42%, transparent);
}
.pop-title {
  font-size: 12px;
  font-weight: 700;
  color: var(--fg);
}
.pop-sec-lbl {
  font-family: monospace;
  font-size: 9px;
  font-weight: 700;
  letter-spacing: 0.45px;
  color: var(--fg-muted);
}
.pin-tag {
  font-family: monospace;
  font-size: 9px;
  font-weight: 700;
  padding: 1px 5px;
  border-radius: 4px;
  background-color: var(--surface-well);
  color: var(--fg-muted);
  border: 1px solid var(--border);
}
.pin-tag.is-pinned {
  background-color: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
  border-color: var(--accent);
}
.pop-divider {
  background-color: var(--border);
  min-height: 1px;
  margin: 2px 0;
}
.ds-btn {
  background-color: var(--surface);
  background-image: none;
  color: var(--fg);
  border: 1px solid var(--border);
  border-radius: 6px;
  min-height: 28px;
  padding: 0 10px;
  font-size: 11px;
  font-weight: 600;
  box-shadow: none;
}
.ds-btn:hover {
  background-color: var(--surface-hover);
  border-color: var(--border-strong);
}
.ds-btn.is-active {
  background-color: var(--accent);
  color: var(--on-accent);
  border-color: transparent;
}
.ds-btn.is-ok {
  background-color: color-mix(in srgb, var(--sem-green) 14%, transparent);
  color: var(--sem-green);
  border-color: var(--sem-green);
}
.ds-btn.is-danger {
  background-color: color-mix(in srgb, var(--sem-red) 14%, transparent);
  color: var(--sem-red);
  border-color: var(--sem-red);
}
.status-banner-ok {
  background-color: color-mix(in srgb, var(--sem-green) 13%, transparent);
  border: 1px solid var(--sem-green);
  border-radius: 6px;
  padding: 6px 8px;
  color: var(--sem-green);
  font-size: 11px;
  font-weight: 600;
}
.status-banner-warn {
  background-color: color-mix(in srgb, var(--sem-red) 13%, transparent);
  border: 1px solid var(--sem-red);
  border-radius: 6px;
  padding: 6px 8px;
  color: var(--sem-red);
  font-size: 11px;
  font-weight: 600;
}
.loop-row {
  background-color: var(--surface);
  background-image: none;
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 5px 8px;
  box-shadow: none;
}
.loop-row:hover {
  background-color: var(--surface-hover);
}
.loop-row.is-active {
  background-color: color-mix(in srgb, var(--accent) 12%, transparent);
  border-color: var(--accent);
}
.loop-name {
  font-size: 11px;
  font-weight: 700;
  color: var(--fg);
}
.loop-meta {
  font-family: monospace;
  font-size: 10px;
  color: var(--fg-muted);
}
.mastery-pill {
  font-family: monospace;
  font-size: 9px;
  font-weight: 700;
  padding: 1px 5px;
  border-radius: 4px;
  border: 1px solid var(--border);
  background-color: var(--surface-well);
  color: var(--fg-secondary);
}
.mastery-pill.learned {
  color: var(--sem-green);
  border-color: var(--sem-green);
  background-color: color-mix(in srgb, var(--sem-green) 12%, transparent);
}
.mastery-pill.progress {
  color: var(--sem-amber);
  border-color: var(--sem-amber);
  background-color: color-mix(in srgb, var(--sem-amber) 12%, transparent);
}
.scene-add-btn {
  background-color: var(--surface);
  background-image: none;
  border: 1px solid var(--border);
  border-radius: 6px;
  min-height: 28px;
  padding: 0 4px;
  color: var(--fg);
  font-family: monospace;
  font-size: 11px;
  font-weight: 700;
  box-shadow: none;
}
.scene-add-btn:hover {
  background-color: var(--surface-hover);
  border-color: var(--border-strong);
}

/* Custom Scale styling */
scale.ds-scale trough {
  background-color: var(--surface-well);
  border: 1px solid var(--border);
  border-radius: 99px;
  min-height: 6px;
}
scale.ds-scale highlight {
  background-color: var(--accent);
  border-radius: 99px;
  min-height: 6px;
}
scale.ds-scale slider {
  background-color: var(--accent);
  border: 2px solid var(--surface);
  border-radius: 99px;
  min-width: 14px;
  min-height: 14px;
  margin: -5px;
  box-shadow: 0 1px 3px color-mix(in srgb, black 35%, transparent);
}

/* Tier 2 Sheets */
.sheet-scrim {
  background-color: color-mix(in srgb, black 38%, transparent);
}
.tier2-sheet {
  background-color: var(--surface-raised);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: 0 16px 36px color-mix(in srgb, black 48%, transparent);
}
.tier2-head {
  background-color: var(--surface);
  border-bottom: 1px solid var(--border);
  padding: 9px 12px;
  border-top-left-radius: 7px;
  border-top-right-radius: 7px;
}
.tier2-body {
  padding: 12px;
}
.tier2-foot {
  background-color: var(--surface);
  border-top: 1px solid var(--border);
  padding: 8px 12px;
  border-bottom-left-radius: 7px;
  border-bottom-right-radius: 7px;
}
.seg-wrap {
  background-color: var(--surface-well);
  border: 1px solid var(--border);
  border-radius: 7px;
  padding: 2px;
}
.seg-btn {
  background-color: transparent;
  background-image: none;
  border: none;
  border-radius: 5px;
  color: var(--fg-secondary);
  min-height: 26px;
  padding: 0 10px;
  font-size: 11px;
  font-weight: 700;
  box-shadow: none;
}
.seg-btn:hover {
  color: var(--fg);
}
.seg-btn.is-active {
  background-color: var(--accent);
  color: var(--on-accent);
}
.switch-row {
  background-color: var(--surface);
  background-image: none;
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 6px 10px;
  box-shadow: none;
}
.switch-row:hover {
  border-color: var(--border-strong);
}
.switch-label {
  font-size: 12px;
  font-weight: 500;
  color: var(--fg);
}
.ds-switch-track {
  background-color: var(--surface-well);
  border: 1px solid var(--border-strong);
  border-radius: 99px;
  min-width: 34px;
  min-height: 18px;
  padding: 2px;
}
.ds-switch-track.is-on {
  background-color: var(--accent);
  border-color: var(--accent);
}
.ds-switch-knob {
  background-color: var(--fg-muted);
  border-radius: 99px;
  min-width: 12px;
  min-height: 12px;
}
.ds-switch-track.is-on .ds-switch-knob {
  background-color: var(--on-accent);
}

/* Delayed Help Overlay Card */
.help-card {
  background-color: var(--surface-raised);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  padding: 8px 10px;
  box-shadow: 0 12px 28px color-mix(in srgb, black 45%, transparent);
}
.help-card-title {
  font-size: 11px;
  font-weight: 700;
  color: var(--fg);
}
.help-card-body {
  font-size: 11px;
  color: var(--fg-secondary);
}
"#;

// ── Domain Sample Data ───────────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct SceneDef {
    n: u8,
    name: &'static str,
    t: f64,
}

const SCENES: [SceneDef; 5] = [
    SceneDef {
        n: 1,
        name: "Clean Intro",
        t: 0.0,
    },
    SceneDef {
        n: 2,
        name: "Main Fuzz",
        t: 18.0,
    },
    SceneDef {
        n: 3,
        name: "Chorus Synth",
        t: 62.0,
    },
    SceneDef {
        n: 4,
        name: "Bridge Oct",
        t: 130.0,
    },
    SceneDef {
        n: 5,
        name: "Outro Sub",
        t: 185.0,
    },
];

#[derive(Clone, Copy)]
struct LoopDef {
    name: &'static str,
    bars: &'static str,
    a: f64,
    b: f64,
    mastery: &'static str,
    best: &'static str,
}

const LOOPS: [LoopDef; 4] = [
    LoopDef {
        name: "Intro Riff",
        bars: "1–4",
        a: 4.0,
        b: 18.0,
        mastery: "Learned",
        best: "100%",
    },
    LoopDef {
        name: "Main Verse",
        bars: "5–8",
        a: 18.0,
        b: 36.0,
        mastery: "In Progress",
        best: "92%",
    },
    LoopDef {
        name: "Chorus Run",
        bars: "17–22",
        a: 62.0,
        b: 84.0,
        mastery: "Not Started",
        best: "—",
    },
    LoopDef {
        name: "Bridge Fill",
        bars: "35–39",
        a: 130.0,
        b: 148.0,
        mastery: "In Progress",
        best: "85%",
    },
];

#[derive(Clone, Copy)]
struct SongDef {
    title: &'static str,
    artist: &'static str,
    bpm: u16,
    preset: &'static str,
    mastery: &'static str,
    best: &'static str,
    parts: &'static str,
}

const SONGS: [SongDef; 4] = [
    SongDef {
        title: "Hysteria",
        artist: "Muse",
        bpm: 93,
        preset: "Muse Bass Rig (5 Scenes)",
        mastery: "In Progress",
        best: "92%",
        parts: "Bass · Guitar · Drums",
    },
    SongDef {
        title: "Dean Town",
        artist: "Vulfpeck",
        bpm: 112,
        preset: "Jazz P-Bass Dry",
        mastery: "In Progress",
        best: "88%",
        parts: "Bass",
    },
    SongDef {
        title: "Schism",
        artist: "Tool",
        bpm: 108,
        preset: "Wal Pick Bass (4 Scenes)",
        mastery: "Learned",
        best: "100%",
        parts: "Bass · Guitar",
    },
    SongDef {
        title: "Sir Duke",
        artist: "Stevie Wonder",
        bpm: 107,
        preset: "Motown Flatwound",
        mastery: "Not Started",
        best: "—",
        parts: "Bass · Brass",
    },
];

const MIX_KEYS: [(&str, &str); 9] = [
    ("full", "Full Mix"),
    ("no_bass", "No Bass"),
    ("bass", "Isolated Bass"),
    ("no_guitar", "No Guitar"),
    ("guitar", "Isolated Guitar"),
    ("no_vocals", "No Vocals"),
    ("vocals", "Isolated Vocals"),
    ("no_drums", "No Drums"),
    ("drums", "Isolated Drums"),
];

const SONG_DUR_S: f64 = 227.0;

#[derive(Clone, Copy, Debug)]
struct HelpDoc {
    title: &'static str,
    key: &'static str,
    desc: &'static str,
}

fn help_doc(id: &str) -> HelpDoc {
    match id {
        "practice-hub" => HelpDoc {
            title: "Practice Hub",
            key: "P",
            desc: "Open Practice Routines, Lick Library, and quick practice timers.",
        },
        "recall" => HelpDoc {
            title: "Recall Buffer",
            key: "Ctrl+R",
            desc: "Rolling in-memory wet audio buffer with auto-pause for retrospective trim & Lick save.",
        },
        "songs" => HelpDoc {
            title: "Songs Drawer",
            key: "Ctrl+O",
            desc: "Browse Song Catalog, Repertoire readiness, and continuous Playlists.",
        },
        "settings" => HelpDoc {
            title: "App Settings",
            key: ",",
            desc: "Theme mode (System/Dark/Light), Hover Help dwell, and app behavior toggles.",
        },
        "mix" => HelpDoc {
            title: "Audio Mix Bar",
            key: "1–9",
            desc: "Switch between Full, No <Instrument>, and Isolated <Instrument> pre-rendered stems.",
        },
        "sound" => HelpDoc {
            title: "Sound Volume",
            key: "Scroll",
            desc: "Scroll wheel adjusts playback volume ±5%. Click to mute or unmute.",
        },
        "transpose" => HelpDoc {
            title: "Transpose",
            key: "Scroll · [ / ]",
            desc: "Session-only semitone shift (-12 to +12) across Song playback.",
        },
        "bias" => HelpDoc {
            title: "BIAS FX 2",
            key: "B",
            desc: "Power, show/hide, and PipeWire route controls sit right below this trigger.",
        },
        "metronome" => HelpDoc {
            title: "Metronome",
            key: "M",
            desc: "Toggle click track. Scroll wheel nudges BPM ±5.",
        },
        "tuner" => HelpDoc {
            title: "Tuner",
            key: "T",
            desc: "Chromatic pitch gauge calibrated to A4.",
        },
        "step-back" => HelpDoc {
            title: "Previous",
            key: "Left",
            desc: "",
        },
        "play" => HelpDoc {
            title: "Play / Pause",
            key: "Space",
            desc: "",
        },
        "practice-rec" => HelpDoc {
            title: "Practice Recording",
            key: "R",
            desc: "Capture wet (post-BIAS FX 2) stereo audio over the Song for instant self-review.",
        },
        "step-fwd" => HelpDoc {
            title: "Next",
            key: "Right",
            desc: "",
        },
        "overflow" => HelpDoc {
            title: "More Tools",
            key: "< 680px",
            desc: "Secondary tools (Transpose, Metronome, Tuner, Edit) fold here on narrow windows.",
        },
        "edit" => HelpDoc {
            title: "Edit Scenes",
            key: "E",
            desc: "Manage Scene Change Timestamps; Preset Set defaults live at the bottom behind a divider.",
        },
        "looper" => HelpDoc {
            title: "Looper & Speed Ramp",
            key: "L",
            desc: "Toggle Loop, Count-In, speed, and add Loops straight from Scenes 1–5.",
        },
        "tabs" => HelpDoc {
            title: "Toggle Tabs",
            key: "Tab",
            desc: "Show or hide the Tab Timeline. Collapsing centers the compact Player card.",
        },
        "rec-session" => HelpDoc {
            title: "Recording Session",
            key: "Shift+R",
            desc: "Open dry DI Take capture per Scene and Recording Loop (distinct from Practice Recording).",
        },
        "follow" => HelpDoc {
            title: "Follow Playhead",
            key: "F",
            desc: "Keep Tab Timeline auto-scrolled to the moving Playhead.",
        },
        _ => HelpDoc {
            title: "Silent Studio Strip",
            key: "F1 / Ctrl+?",
            desc: "Hover any control for live Info Strip help. F1 toggles Help Mode (pauses hover-dropdowns).",
        },
    }
}

// ── Cairo Tinting + New Signature Silhouettes (#138) ─────────────────────────

fn draw_tinted_icon(cr: &Context, rgba: (f64, f64, f64, f64), f: impl FnOnce(&Context)) {
    cr.push_group();
    f(cr);
    if let Ok(pat) = cr.pop_group() {
        cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
        let _ = cr.mask(&pat);
    }
}

/// 1. Practice Recording (`●`): plain solid red circle (slightly larger when live).
fn draw_practice_rec_icon(
    cr: &Context,
    w: f64,
    h: f64,
    recording: bool,
    sem_red: Rgb,
    on_tint: Option<Rgb>,
) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    let col = on_tint.unwrap_or(sem_red);
    cr.set_source_rgba(col.r, col.g, col.b, if recording { 1.0 } else { 0.92 });
    cr.arc(cx, cy, if recording { 5.2 } else { 4.4 }, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

/// 2. Recording Session: waveform bars inside a rounded clip frame.
fn draw_rec_session_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.5);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    icons::rounded_rect(cr, cx - 6.8, cy - 5.2, 13.6, 10.4, 2.2);
    let _ = cr.stroke();
    let heights = [2.2, 4.4, 6.4, 3.6, 2.0];
    for (i, bh) in heights.iter().enumerate() {
        let bx = cx - 4.0 + i as f64 * 2.0;
        cr.move_to(bx, cy - bh / 2.0);
        cr.line_to(bx, cy + bh / 2.0);
        let _ = cr.stroke();
    }
}

/// 3. Practice Hub: stacked queue lines with a small play triangle accent.
fn draw_practice_hub_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.55);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    // Top 2 full queue lines + bottom shorter line leaving space for play triangle
    cr.move_to(cx - 6.2, cy - 4.6);
    cr.line_to(cx + 6.2, cy - 4.6);
    cr.move_to(cx - 6.2, cy - 0.6);
    cr.line_to(cx + 6.2, cy - 0.6);
    cr.move_to(cx - 6.2, cy + 3.6);
    cr.line_to(cx + 0.6, cy + 3.6);
    let _ = cr.stroke();
    // Small filled play accent at bottom-right
    cr.move_to(cx + 2.6, cy + 1.4);
    cr.line_to(cx + 6.4, cy + 3.6);
    cr.line_to(cx + 2.6, cy + 5.8);
    cr.close_path();
    let _ = cr.fill();
}

/// 4. Recall Buffer: single counter-clockwise rewind arc around a center dot.
fn draw_recall_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.55);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    // Open arc spanning ~275° leaving top-left arrow opening
    cr.arc(cx, cy, 5.4, -0.75 * PI + 0.42, 1.25 * PI - 0.12);
    let _ = cr.stroke();
    // Arrowhead at top-left pointing counter-clockwise
    let ax = cx + 5.4 * (-0.75 * PI + 0.42).cos();
    let ay = cy + 5.4 * (-0.75 * PI + 0.42).sin();
    cr.move_to(ax - 2.9, ay + 0.2);
    cr.line_to(ax, ay);
    cr.line_to(ax + 0.8, ay - 2.9);
    let _ = cr.stroke();
    // Center dot
    cr.arc(cx, cy, 1.6, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

fn draw_close_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx - 4.2, cy - 4.2);
    cr.line_to(cx + 4.2, cy + 4.2);
    cr.move_to(cx + 4.2, cy - 4.2);
    cr.line_to(cx - 4.2, cy + 4.2);
    let _ = cr.stroke();
}

fn draw_overflow_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    for dx in [-4.5, 0.0, 4.5] {
        cr.arc(cx + dx, cy, 1.4, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}

fn draw_minus_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx - 4.2, cy);
    cr.line_to(cx + 4.2, cy);
    let _ = cr.stroke();
}

fn draw_plus_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx - 4.2, cy);
    cr.line_to(cx + 4.2, cy);
    cr.move_to(cx, cy - 4.2);
    cr.line_to(cx, cy + 4.2);
    let _ = cr.stroke();
}

#[allow(dead_code)]
fn draw_reset_icon(cr: &Context, w: f64, h: f64, rgba: (f64, f64, f64, f64)) {
    let (cx, cy) = (w / 2.0, h / 2.0);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.5);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.arc(cx, cy, 4.6, -PI * 0.4, PI * 1.25);
    let _ = cr.stroke();
    cr.move_to(cx - 4.2, cy - 4.8);
    cr.line_to(cx - 3.6, cy - 1.5);
    cr.line_to(cx - 0.5, cy - 2.6);
    let _ = cr.stroke();
}

// ── Playback Timeline & Tab Timeline Cairo Renderers ─────────────────────────

fn format_mmss(sec: f64) -> String {
    let s = sec.max(0.0).round() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

fn draw_playback_timeline(
    cr: &Context,
    w: f64,
    h: f64,
    p: &ThemePalette,
    pos_s: f64,
    active_loop: usize,
) {
    let pad = 2.0;
    let bar_h = 10.0;
    let bar_y = (h - bar_h) / 2.0;
    let track_w = (w - 2.0 * pad).max(1.0);
    let play_x = pad + (pos_s.clamp(0.0, SONG_DUR_S) / SONG_DUR_S) * track_w;

    // Rounded clip for Scene 1–5 spans
    let _ = cr.save();
    icons::rounded_rect(cr, pad, bar_y, track_w, bar_h, bar_h / 2.0);
    cr.clip();

    // Unplayed (dim)
    for i in 0..SCENES.len() {
        let s0 = SCENES[i].t;
        let s1 = SCENES.get(i + 1).map(|s| s.t).unwrap_or(SONG_DUR_S);
        let x0 = pad + (s0 / SONG_DUR_S) * track_w;
        let x1 = pad + (s1 / SONG_DUR_S) * track_w;
        let sc = p.scenes[i];
        cr.set_source_rgba(sc.r, sc.g, sc.b, if p.is_light { 0.30 } else { 0.34 });
        cr.rectangle(x0, bar_y, (x1 - x0).max(1.0), bar_h);
        let _ = cr.fill();
    }

    // Played (vivid)
    let _ = cr.save();
    cr.rectangle(pad, bar_y, (play_x - pad).max(0.0), bar_h);
    cr.clip();
    for i in 0..SCENES.len() {
        let s0 = SCENES[i].t;
        let s1 = SCENES.get(i + 1).map(|s| s.t).unwrap_or(SONG_DUR_S);
        let x0 = pad + (s0 / SONG_DUR_S) * track_w;
        let x1 = pad + (s1 / SONG_DUR_S) * track_w;
        let sc = p.scenes[i];
        cr.set_source_rgba(sc.r, sc.g, sc.b, 0.96);
        cr.rectangle(x0, bar_y, (x1 - x0).max(1.0), bar_h);
        let _ = cr.fill();
    }
    let _ = cr.restore();

    // Scene boundary ticks
    cr.set_source_rgba(p.canvas.r, p.canvas.g, p.canvas.b, 0.55);
    cr.set_line_width(1.0);
    for sc in SCENES.iter().skip(1) {
        let sx = pad + (sc.t / SONG_DUR_S) * track_w;
        cr.move_to(sx, bar_y);
        cr.line_to(sx, bar_y + bar_h);
        let _ = cr.stroke();
    }
    let _ = cr.restore();

    // Subtle hairline outline around track
    icons::rounded_rect(cr, pad, bar_y, track_w, bar_h, bar_h / 2.0);
    cr.set_source_rgba(p.border.r, p.border.g, p.border.b, 0.85);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Active Loop bracket overlay
    let lp = LOOPS[active_loop.min(LOOPS.len() - 1)];
    let lx0 = pad + (lp.a / SONG_DUR_S) * track_w;
    let lx1 = pad + (lp.b / SONG_DUR_S) * track_w;
    cr.set_source_rgba(p.accent.r, p.accent.g, p.accent.b, 0.16);
    cr.rectangle(lx0, bar_y - 2.0, (lx1 - lx0).max(2.0), bar_h + 4.0);
    let _ = cr.fill();
    cr.set_source_rgba(p.accent.r, p.accent.g, p.accent.b, 0.95);
    cr.set_line_width(2.0);
    cr.move_to(lx0, bar_y - 2.0);
    cr.line_to(lx1, bar_y - 2.0);
    cr.move_to(lx0, bar_y + bar_h + 2.0);
    cr.line_to(lx1, bar_y + bar_h + 2.0);
    let _ = cr.stroke();

    // Playhead with canvas outline
    cr.set_source_rgba(p.canvas.r, p.canvas.g, p.canvas.b, 0.92);
    cr.rectangle(play_x - 2.0, bar_y - 4.0, 4.0, bar_h + 8.0);
    let _ = cr.fill();
    cr.set_source_rgba(p.fg.r, p.fg.g, p.fg.b, 1.0);
    cr.rectangle(play_x - 1.0, bar_y - 3.0, 2.0, bar_h + 6.0);
    let _ = cr.fill();
}

// Throwaway prototype helper keeping Pango layout args inline for readability.
#[allow(clippy::too_many_arguments)]
fn draw_pango_text(
    cr: &Context,
    text: &str,
    font: &FontDescription,
    x: f64,
    y: f64,
    col: Rgb,
    alpha: f64,
    bg_knockout: Option<Rgb>,
) {
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(font));
    layout.set_text(text);
    let (tw, th) = layout.pixel_size();
    if let Some(bg) = bg_knockout {
        cr.set_source_rgba(bg.r, bg.g, bg.b, 1.0);
        cr.rectangle(x - 2.5, y - 0.5, tw as f64 + 5.0, th as f64 + 1.0);
        let _ = cr.fill();
    }
    cr.set_source_rgba(col.r, col.g, col.b, alpha);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
}

fn draw_tab_timeline(
    cr: &Context,
    w: f64,
    h: f64,
    p: &ThemePalette,
    pos_s: f64,
    active_loop: usize,
) {
    // Same FontDescription families/sizes as `src/tab_view.rs`
    let f_fret = FontDescription::from_string("monospace bold 10");
    let f_tuning = FontDescription::from_string("monospace bold 9");
    let f_meta = FontDescription::from_string("monospace 8.5");
    let f_section = FontDescription::from_string("sans bold 8.5");

    cr.set_source_rgba(p.tab_bg.r, p.tab_bg.g, p.tab_bg.b, 1.0);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    let pad_x = 18.0;
    let gutter_w = 24.0;
    let start_x = pad_x + gutter_w;
    let grid_w = (w - start_x - pad_x).max(160.0);
    let meas_w = grid_w / 4.0;
    let row_gap = 18.0;
    let str_gap = 17.0;
    let row_h = 3.0 * str_gap + 56.0;
    let total_h = 2.0 * row_h + row_gap;
    let top_y0 = ((h - total_h) / 2.0).max(14.0);

    let tuning = ["G", "D", "A", "E"];
    // Bass tab rows modeled after Muse — Hysteria style 16th groove
    let row_frets: [&[(usize, usize, f64, &str)]; 2] = [
        &[
            (0, 3, 0.08, "0"),
            (0, 3, 0.20, "0"),
            (0, 2, 0.34, "10"),
            (0, 3, 0.46, "0"),
            (0, 2, 0.60, "12"),
            (0, 3, 0.72, "0"),
            (0, 2, 0.86, "10"),
            (1, 3, 0.08, "0"),
            (1, 2, 0.22, "8"),
            (1, 3, 0.36, "0"),
            (1, 2, 0.50, "7"),
            (1, 2, 0.64, "5"),
            (1, 2, 0.78, "3"),
            (1, 3, 0.90, "0"),
            (2, 2, 0.08, "10"),
            (2, 2, 0.22, "10"),
            (2, 2, 0.38, "12"),
            (2, 2, 0.52, "10"),
            (2, 2, 0.68, "8"),
            (2, 2, 0.82, "7"),
            (3, 3, 0.08, "0"),
            (3, 3, 0.24, "0"),
            (3, 3, 0.40, "3"),
            (3, 3, 0.56, "5"),
            (3, 3, 0.72, "7"),
            (3, 3, 0.88, "0"),
        ],
        &[
            (0, 1, 0.10, "5"),
            (0, 1, 0.26, "5"),
            (0, 1, 0.42, "7"),
            (0, 1, 0.58, "5"),
            (0, 2, 0.74, "8"),
            (0, 2, 0.88, "7"),
            (1, 2, 0.10, "3"),
            (1, 2, 0.26, "5"),
            (1, 2, 0.42, "7"),
            (1, 2, 0.58, "5"),
            (1, 2, 0.74, "3"),
            (1, 3, 0.88, "5"),
            (2, 0, 0.10, "7"),
            (2, 0, 0.26, "7"),
            (2, 0, 0.42, "9"),
            (2, 0, 0.58, "7"),
            (2, 1, 0.74, "10"),
            (2, 1, 0.88, "7"),
            (3, 3, 0.10, "0"),
            (3, 2, 0.30, "7"),
            (3, 2, 0.50, "5"),
            (3, 3, 0.70, "0"),
            (3, 3, 0.88, "0"),
        ],
    ];

    let active_lp = LOOPS[active_loop.min(LOOPS.len() - 1)];

    for (row, frets) in row_frets.iter().enumerate() {
        let ry = top_y0 + row as f64 * (row_h + row_gap);
        let sy0 = ry + 30.0;

        // Subtle alternating row band
        icons::rounded_rect(cr, pad_x - 6.0, ry, w - 2.0 * pad_x + 12.0, row_h, 6.0);
        cr.set_source_rgba(p.tab_band.r, p.tab_band.g, p.tab_band.b, 0.65);
        let _ = cr.fill();

        // Loop span highlight on row 0 bars 2–3 (for visual clarity of active Loop)
        if row == 0 {
            let lx = start_x + meas_w;
            let lw = meas_w * 2.0;
            cr.set_source_rgba(
                p.accent.r,
                p.accent.g,
                p.accent.b,
                if p.is_light { 0.09 } else { 0.10 },
            );
            cr.rectangle(lx, sy0 - 8.0, lw, 3.0 * str_gap + 16.0);
            let _ = cr.fill();
            // Loop header pill label
            let loop_lbl = format!("LOOP · {} ({})", active_lp.name, active_lp.bars);
            draw_pango_text(
                cr,
                &loop_lbl,
                &f_meta,
                lx + 4.0,
                ry + 7.0,
                p.accent,
                0.95,
                None,
            );
        }

        // Section label
        let sec_label = if row == 0 {
            "INTRO · SCENE 1"
        } else {
            "MAIN RIFF · SCENE 2"
        };
        let sec_col = if row == 0 { p.scenes[0] } else { p.scenes[1] };
        draw_pango_text(
            cr,
            sec_label,
            &f_section,
            start_x,
            ry + 7.0,
            sec_col,
            1.0,
            None,
        );

        // Tuning gutter labels
        for (si, note) in tuning.iter().enumerate() {
            let y = sy0 + si as f64 * str_gap;
            draw_pango_text(
                cr,
                note,
                &f_tuning,
                pad_x + 2.0,
                y - 7.5,
                p.tab_gutter,
                1.0,
                None,
            );
        }

        // 4 bass strings
        cr.set_line_width(1.1);
        for si in 0..4 {
            let y = sy0 + si as f64 * str_gap;
            cr.set_source_rgba(p.tab_string.r, p.tab_string.g, p.tab_string.b, 1.0);
            cr.move_to(start_x, y);
            cr.line_to(start_x + grid_w, y);
            let _ = cr.stroke();
        }

        // Vertical barlines & bar numbers
        for m in 0..=4 {
            let bx = start_x + m as f64 * meas_w;
            cr.set_source_rgba(p.tab_barline.r, p.tab_barline.g, p.tab_barline.b, 1.0);
            cr.set_line_width(if m == 0 || m == 4 { 1.6 } else { 1.1 });
            cr.move_to(bx, sy0);
            cr.line_to(bx, sy0 + 3.0 * str_gap);
            let _ = cr.stroke();
            if m < 4 {
                let bnum = format!("{}", row * 4 + m + 1);
                draw_pango_text(
                    cr,
                    &bnum,
                    &f_meta,
                    bx + 4.0,
                    sy0 + 3.0 * str_gap + 6.0,
                    p.tab_gutter,
                    0.85,
                    None,
                );
            }
        }

        // Repeat sign dots on active Loop (row 0, bars 2–3)
        if row == 0 {
            let rx_start = start_x + meas_w;
            let rx_end = start_x + 3.0 * meas_w;
            cr.set_source_rgba(p.accent.r, p.accent.g, p.accent.b, 1.0);
            cr.set_line_width(2.2);
            cr.move_to(rx_start, sy0);
            cr.line_to(rx_start, sy0 + 3.0 * str_gap);
            cr.move_to(rx_end, sy0);
            cr.line_to(rx_end, sy0 + 3.0 * str_gap);
            let _ = cr.stroke();
            for dy in [1.0 * str_gap, 2.0 * str_gap] {
                cr.arc(rx_start + 7.0, sy0 + dy, 2.1, 0.0, 2.0 * PI);
                let _ = cr.fill();
                cr.arc(rx_end - 7.0, sy0 + dy, 2.1, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
        }

        // Fret numbers with opaque `tab_fret_bg` knockout (strings never cut through digits)
        for &(m, s, frac, txt) in *frets {
            let fx = start_x + (m as f64 + frac) * meas_w;
            let fy = sy0 + s as f64 * str_gap - 7.8;
            draw_pango_text(
                cr,
                txt,
                &f_fret,
                fx,
                fy,
                p.tab_fret_fg,
                1.0,
                Some(p.tab_band),
            );
        }

        // Live Playhead sweeping across row 0/1 based on pos_s
        let phase = (pos_s % 32.0) / 32.0;
        let ph_row = if phase < 0.5 { 0 } else { 1 };
        if ph_row == row {
            let local = if row == 0 {
                phase * 2.0
            } else {
                (phase - 0.5) * 2.0
            };
            let px = start_x + local.clamp(0.0, 1.0) * grid_w;
            cr.set_source_rgba(p.accent.r, p.accent.g, p.accent.b, 0.16);
            cr.rectangle(px - 6.0, sy0 - 8.0, 12.0, 3.0 * str_gap + 16.0);
            let _ = cr.fill();
            cr.set_source_rgba(p.tab_bg.r, p.tab_bg.g, p.tab_bg.b, 0.9);
            cr.rectangle(px - 1.8, sy0 - 8.0, 3.6, 3.0 * str_gap + 16.0);
            let _ = cr.fill();
            cr.set_source_rgba(p.accent.r, p.accent.g, p.accent.b, 1.0);
            cr.rectangle(px - 0.9, sy0 - 8.0, 1.8, 3.0 * str_gap + 16.0);
            let _ = cr.fill();
        }
    }
}

// ── Shared Prototype State ───────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveOverlay {
    None,
    BiasPopover,
    LooperPopover,
    OverflowPopover,
    AppSettings,
    SongsDrawer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SongsTab {
    Catalog,
    Repertoire,
    Playlists,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WidthPreset {
    Auto,
    Wide1040,
    Tiled720,
    Narrow540,
}

struct ProtoState {
    theme_mode: ThemeMode,
    palette: ThemePalette,
    live_slug: String,
    last_omarchy_gen: String,
    theme_gen: u64,
    width_preset: WidthPreset,
    measured_w: i32,
    is_compact: bool,
    tabs_open: bool,
    active_mix: usize,
    playing: bool,
    rec_live: bool,
    pos_s: f64,
    volume: f64,
    muted: bool,
    transpose: i32,
    metro_on: bool,
    metro_bpm: u16,
    tuner_on: bool,
    bias_on: bool,
    bias_visible: bool,
    bias_route_ok: bool,
    bias_vol: f64,
    bias_sink: usize,
    loop_on: bool,
    count_in: bool,
    silent_count_in: bool,
    speed_pct: f64,
    active_loop: usize,
    follow_on: bool,
    active_overlay: ActiveOverlay,
    overlay_pinned: bool,
    songs_tab: SongsTab,
    help_dwell_ms: u64, // 5000, 2000, or 0 (Off)
    help_mode: bool,
    setting_toggles: [bool; 4],
    selected_song: usize,
    // Keep live watchers/timers alive inside state
    omarchy_monitor: Option<gio::FileMonitor>,
    omarchy_debounce: Option<glib::SourceId>,
    hover_close_timer: Option<glib::SourceId>,
    help_dwell_timer: Option<glib::SourceId>,
}

impl ProtoState {
    fn new() -> Self {
        let (palette, live_slug, last_omarchy_gen) = resolve_palette(ThemeMode::System);
        Self {
            theme_mode: ThemeMode::System,
            palette,
            live_slug,
            last_omarchy_gen,
            theme_gen: 1,
            width_preset: WidthPreset::Wide1040,
            measured_w: 1040,
            is_compact: false,
            tabs_open: true,
            active_mix: 0,
            playing: false,
            rec_live: false,
            pos_s: 42.0,
            volume: 82.0,
            muted: false,
            transpose: 0,
            metro_on: false,
            metro_bpm: 93,
            tuner_on: false,
            bias_on: true,
            bias_visible: true,
            bias_route_ok: true,
            bias_vol: 76.0,
            bias_sink: 0,
            loop_on: true,
            count_in: true,
            silent_count_in: false,
            speed_pct: 100.0,
            active_loop: 1,
            follow_on: true,
            active_overlay: ActiveOverlay::None,
            overlay_pinned: false,
            songs_tab: SongsTab::Catalog,
            help_dwell_ms: 5000,
            help_mode: false,
            setting_toggles: [true, true, false, false],
            selected_song: 0,
            omarchy_monitor: None,
            omarchy_debounce: None,
            hover_close_timer: None,
            help_dwell_timer: None,
        }
    }
}

fn make_icon_area(w: i32, h: i32, draw_fn: impl Fn(&Context, f64, f64) + 'static) -> DrawingArea {
    let da = DrawingArea::new();
    da.set_content_width(w);
    da.set_content_height(h);
    da.set_halign(Align::Center);
    da.set_valign(Align::Center);
    da.set_draw_func(move |_da, cr, width, height| {
        draw_fn(cr, width as f64, height as f64);
    });
    da
}

fn make_icon_btn(
    w: i32,
    h: i32,
    css_classes: &[&str],
    draw_fn: impl Fn(&Context, f64, f64) + 'static,
) -> (Button, DrawingArea) {
    let btn = Button::new();
    for cls in css_classes {
        btn.add_css_class(cls);
    }
    let da = make_icon_area(w, h, draw_fn);
    btn.set_child(Some(&da));
    (btn, da)
}

#[allow(dead_code)]
fn make_dot(color: Rgb, size: i32) -> DrawingArea {
    let da = DrawingArea::new();
    da.set_content_width(size);
    da.set_content_height(size);
    da.set_valign(Align::Center);
    da.set_draw_func(move |_da, cr, w, h| {
        let r = (w.min(h) as f64) / 2.0 - 0.5;
        cr.set_source_rgba(color.r, color.g, color.b, 1.0);
        cr.arc(w as f64 / 2.0, h as f64 / 2.0, r.max(1.5), 0.0, 2.0 * PI);
        let _ = cr.fill();
    });
    da
}

// ── UI Self-Check Mode (--self-check) ────────────────────────────────────────

fn run_self_check() -> i32 {
    if let Err(e) = gtk4::init() {
        eprintln!("FAIL: gtk4::init failed: {e}");
        return 1;
    }
    let errors = Rc::new(RefCell::new(Vec::<String>::new()));
    let provider = CssProvider::new();
    let errs_c = errors.clone();
    provider.connect_parsing_error(move |_prov, section, err| {
        let loc = section.start_location();
        errs_c.borrow_mut().push(format!(
            "CSS parse error at {}:{}: {}",
            loc.lines() + 1,
            loc.line_chars() + 1,
            err.message()
        ));
    });

    let modes = [
        ThemeMode::Dark,
        ThemeMode::Light,
        ThemeMode::System,
        ThemeMode::TokyoNight,
        ThemeMode::Vantablack,
        ThemeMode::White,
    ];

    println!(
        "GTK4 runtime: {}.{}.{}",
        gtk4::major_version(),
        gtk4::minor_version(),
        gtk4::micro_version()
    );
    let mut exit_code = 0;

    for mode in modes {
        let (p, slug, _) = resolve_palette(mode);
        let css = p.to_root_css();
        #[allow(deprecated)]
        provider.load_from_data(&css);

        let fg_bg = p.fg.contrast_ratio(p.surface);
        let ac_sf = p.accent.contrast_ratio(p.surface);
        let on_ac = p.on_accent.contrast_ratio(p.accent);
        let fret_tab = p.tab_fret_fg.contrast_ratio(p.tab_bg);
        let ok = fg_bg >= 4.5 && ac_sf >= 3.0 && on_ac >= 4.5 && fret_tab >= 7.0;
        if !ok {
            exit_code = 1;
        }
        println!(
            "  [{:<4}] {:<24} slug={:<12} light={:<5} fg/surf={:.2} ac/surf={:.2} on_ac/ac={:.2} fret/tab={:.2}",
            if ok { "PASS" } else { "FAIL" },
            p.name,
            if slug.is_empty() { "-" } else { &slug },
            p.is_light,
            fg_bg,
            ac_sf,
            on_ac,
            fret_tab,
        );
    }

    let parse_errors = errors.borrow();
    if !parse_errors.is_empty() {
        eprintln!("CSS parsing errors ({}):", parse_errors.len());
        for e in parse_errors.iter() {
            eprintln!("  {e}");
        }
        return 1;
    }
    println!("CSS parsing errors: 0");
    exit_code
}

// ── Main GTK4 Application UI ─────────────────────────────────────────────────

fn main() {
    if std::env::args().any(|a| a == "--self-check") {
        std::process::exit(run_self_check());
    }

    let app = Application::builder()
        .application_id("org.fretline.prototype141")
        .build();

    app.connect_activate(build_ui);
    app.run();
}

fn build_ui(app: &Application) {
    let state = Rc::new(RefCell::new(ProtoState::new()));
    let provider = CssProvider::new();
    provider.connect_parsing_error(|_prov, section, err| {
        let loc = section.start_location();
        eprintln!(
            "CSS parse error at {}:{}: {}",
            loc.lines() + 1,
            loc.line_chars() + 1,
            err.message()
        );
    });
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 100,
        );
    }

    let win = ApplicationWindow::builder()
        .application(app)
        .title("Fretline — Stage 2 Native GTK4 Prototype (#141)")
        .default_width(1140)
        .default_height(740)
        .build();
    win.add_css_class("proto-root");

    let root = GtkBox::new(Orientation::Vertical, 0);
    win.set_child(Some(&root));

    // Track Cairo widgets to redraw on theme change / state change
    let cairo_widgets = Rc::new(RefCell::new(Vec::<gtk4::Widget>::new()));
    let refresh_fns = Rc::new(RefCell::new(Vec::<Rc<dyn Fn()>>::new()));

    let apply_css = {
        let state = state.clone();
        let provider = provider.clone();
        let cairo_widgets = cairo_widgets.clone();
        move || {
            let css = state.borrow().palette.to_root_css();
            #[allow(deprecated)]
            provider.load_from_data(&css);
            for w in cairo_widgets.borrow().iter() {
                w.queue_draw();
            }
        }
    };

    let trigger_refresh: Rc<dyn Fn()> = {
        let refresh_fns = refresh_fns.clone();
        let cairo_widgets = cairo_widgets.clone();
        Rc::new(move || {
            for f in refresh_fns.borrow().iter() {
                f();
            }
            for w in cairo_widgets.borrow().iter() {
                w.queue_draw();
            }
        })
    };

    // ── Harness Top Bar ──────────────────────────────────────────────────────
    let harness = GtkBox::new(Orientation::Vertical, 5);
    harness.add_css_class("harness-bar");
    root.append(&harness);

    let h_row1 = GtkBox::new(Orientation::Horizontal, 8);
    let h_badge = Label::new(Some("STAGE 2 GTK4 PROTOTYPE · #141"));
    h_badge.add_css_class("harness-badge");
    h_row1.append(&h_badge);

    let width_lbl = Label::new(Some("WIDTH"));
    width_lbl.add_css_class("harness-lbl");
    h_row1.append(&width_lbl);

    let mut width_btns = Vec::new();
    for (preset, title) in [
        (WidthPreset::Auto, "Auto"),
        (WidthPreset::Wide1040, "Wide 1040"),
        (WidthPreset::Tiled720, "Tiled 720"),
        (WidthPreset::Narrow540, "Narrow 540"),
    ] {
        let b = Button::with_label(title);
        b.add_css_class("harness-btn");
        h_row1.append(&b);
        width_btns.push((preset, b));
    }

    let bp_pill = Label::new(Some("Expanded · 1040px"));
    bp_pill.add_css_class("harness-state");
    h_row1.append(&bp_pill);

    let theme_lbl = Label::new(Some("THEME"));
    theme_lbl.add_css_class("harness-lbl");
    theme_lbl.set_margin_start(8);
    h_row1.append(&theme_lbl);

    let mut theme_btns = Vec::new();
    for mode in [
        ThemeMode::System,
        ThemeMode::Dark,
        ThemeMode::Light,
        ThemeMode::TokyoNight,
        ThemeMode::Vantablack,
        ThemeMode::White,
    ] {
        let b = Button::with_label(&mode.label(&state.borrow().live_slug));
        b.add_css_class("harness-btn");
        h_row1.append(&b);
        theme_btns.push((mode, b));
    }
    harness.append(&h_row1);

    let h_row2 = GtkBox::new(Orientation::Horizontal, 6);
    let view_lbl = Label::new(Some("VIEW"));
    view_lbl.add_css_class("harness-lbl");
    h_row2.append(&view_lbl);

    let h_btn_tabs = Button::with_label("Tabs On/Off");
    let h_btn_bias = Button::with_label("BIAS Popover");
    let h_btn_looper = Button::with_label("Looper Popover");
    let h_btn_settings = Button::with_label("App Settings");
    let h_btn_songs = Button::with_label("Songs Drawer");
    let h_btn_route = Button::with_label("Route OK/Warn");
    let h_btn_rec = Button::with_label("Rec Live");
    for b in [
        &h_btn_tabs,
        &h_btn_bias,
        &h_btn_looper,
        &h_btn_settings,
        &h_btn_songs,
        &h_btn_route,
        &h_btn_rec,
    ] {
        b.add_css_class("harness-btn");
        h_row2.append(b);
    }

    let state_readout = Label::new(None);
    state_readout.add_css_class("harness-state");
    state_readout.set_hexpand(true);
    state_readout.set_halign(Align::Fill);
    state_readout.set_xalign(0.0);
    state_readout.set_ellipsize(EllipsizeMode::End);
    harness.append(&h_row2);
    harness.append(&state_readout);

    // ── Simulated Fretline Window Frame inside Stage ─────────────────────────
    let stage = GtkBox::new(Orientation::Vertical, 0);
    stage.add_css_class("app-stage");
    stage.set_vexpand(true);
    stage.set_hexpand(true);
    root.append(&stage);

    let frame = GtkBox::new(Orientation::Vertical, 0);
    frame.add_css_class("app-frame");
    frame.set_vexpand(true);
    frame.set_halign(Align::Center);
    frame.set_size_request(1040, -1);
    stage.append(&frame);

    let overlay = Overlay::new();
    overlay.set_vexpand(true);
    overlay.set_hexpand(true);
    frame.append(&overlay);

    let main_col = GtkBox::new(Orientation::Vertical, 0);
    main_col.set_vexpand(true);
    main_col.set_hexpand(true);
    overlay.set_child(Some(&main_col));

    // Info Strip refs declared early so motion helper can update them
    let info_title = Label::new(Some("Silent Studio Strip"));
    info_title.add_css_class("info-title");
    let info_key = Label::new(Some("F1 / Ctrl+?"));
    info_key.add_css_class("info-key");
    let info_desc = Label::new(Some(
        "Hover any control for live Info Strip help. F1 toggles Help Mode (pauses hover-dropdowns).",
    ));
    info_desc.add_css_class("info-desc");
    info_desc.set_ellipsize(EllipsizeMode::End);
    info_desc.set_hexpand(true);
    info_desc.set_xalign(0.0);

    // Delayed-help floating card (shown after dwell or immediately in Help Mode)
    let help_card = GtkBox::new(Orientation::Vertical, 3);
    help_card.add_css_class("help-card");
    help_card.set_halign(Align::End);
    help_card.set_valign(Align::End);
    help_card.set_margin_end(14);
    help_card.set_margin_bottom(36);
    help_card.set_visible(false);
    help_card.set_can_target(false);
    let hc_head = GtkBox::new(Orientation::Horizontal, 6);
    let hc_title = Label::new(None);
    hc_title.add_css_class("help-card-title");
    let hc_key = Label::new(None);
    hc_key.add_css_class("info-key");
    hc_head.append(&hc_title);
    hc_head.append(&hc_key);
    let hc_body = Label::new(None);
    hc_body.add_css_class("help-card-body");
    hc_body.set_wrap(true);
    hc_body.set_max_width_chars(38);
    hc_body.set_xalign(0.0);
    help_card.append(&hc_head);
    help_card.append(&hc_body);

    let set_info_doc = {
        let info_title = info_title.clone();
        let info_key = info_key.clone();
        let info_desc = info_desc.clone();
        let hc_title = hc_title.clone();
        let hc_key = hc_key.clone();
        let hc_body = hc_body.clone();
        Rc::new(move |id: &str| {
            let d = help_doc(id);
            info_title.set_text(d.title);
            info_key.set_text(d.key);
            info_key.set_visible(!d.key.is_empty());
            info_desc.set_text(if d.desc.is_empty() { d.title } else { d.desc });
            hc_title.set_text(d.title);
            hc_key.set_text(d.key);
            hc_key.set_visible(!d.key.is_empty());
            hc_body.set_text(d.desc);
            hc_body.set_visible(!d.desc.is_empty());
        })
    };

    let attach_help = {
        let state = state.clone();
        let set_info_doc = set_info_doc.clone();
        let help_card = help_card.clone();
        Rc::new(move |widget: &gtk4::Widget, doc_id: &'static str| {
            let d = help_doc(doc_id);
            widget.update_property(&[gtk4::accessible::Property::Label(d.title)]);
            let motion = EventControllerMotion::new();
            let st_e = state.clone();
            let set_e = set_info_doc.clone();
            let hc_e = help_card.clone();
            motion.connect_enter(move |_m, _x, _y| {
                set_e(doc_id);
                if let Some(src) = st_e.borrow_mut().help_dwell_timer.take() {
                    src.remove();
                }
                let (help_mode, dwell) = {
                    let s = st_e.borrow();
                    (s.help_mode, s.help_dwell_ms)
                };
                if help_mode {
                    let hc_t = hc_e.clone();
                    let st_t = st_e.clone();
                    let sid = glib::timeout_add_local_once(Duration::from_millis(140), move || {
                        st_t.borrow_mut().help_dwell_timer = None;
                        hc_t.set_visible(true);
                    });
                    st_e.borrow_mut().help_dwell_timer = Some(sid);
                } else if dwell > 0 {
                    let hc_t = hc_e.clone();
                    let st_t = st_e.clone();
                    let sid =
                        glib::timeout_add_local_once(Duration::from_millis(dwell), move || {
                            st_t.borrow_mut().help_dwell_timer = None;
                            hc_t.set_visible(true);
                        });
                    st_e.borrow_mut().help_dwell_timer = Some(sid);
                }
            });
            let st_l = state.clone();
            let hc_l = help_card.clone();
            motion.connect_leave(move |_m| {
                if let Some(src) = st_l.borrow_mut().help_dwell_timer.take() {
                    src.remove();
                }
                hc_l.set_visible(false);
            });
            widget.add_controller(motion);
        })
    };

    // ── 1. Slim 36px Header ──────────────────────────────────────────────────
    let header = CenterBox::new();
    header.add_css_class("fl-header");
    main_col.append(&header);

    let h_left = GtkBox::new(Orientation::Horizontal, 4);
    h_left.set_valign(Align::Center);
    let (btn_hub, da_hub) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let p = &state.borrow().palette;
            draw_practice_hub_icon(cr, w, h, p.fg_secondary.rgba(1.0));
        }
    });
    attach_help(btn_hub.upcast_ref(), "practice-hub");
    cairo_widgets.borrow_mut().push(da_hub.clone().upcast());
    h_left.append(&btn_hub);

    let btn_recall = Button::new();
    btn_recall.add_css_class("fl-btn");
    let da_recall = make_icon_area(18, 18, {
        let state = state.clone();
        move |cr, w, h| {
            let p = &state.borrow().palette;
            draw_recall_icon(cr, w, h, p.fg_secondary.rgba(1.0));
        }
    });
    let recall_wrap = GtkBox::new(Orientation::Horizontal, 4);
    recall_wrap.set_valign(Align::Center);
    let recall_dot = DrawingArea::new();
    recall_dot.add_css_class("recall-dot");
    recall_dot.set_content_width(6);
    recall_dot.set_content_height(6);
    recall_dot.set_valign(Align::Center);
    let recall_time = Label::new(Some("2:14"));
    recall_time.add_css_class("recall-time");
    recall_wrap.append(&da_recall);
    recall_wrap.append(&recall_dot);
    recall_wrap.append(&recall_time);
    btn_recall.set_child(Some(&recall_wrap));
    attach_help(btn_recall.upcast_ref(), "recall");
    cairo_widgets.borrow_mut().push(da_recall.clone().upcast());
    h_left.append(&btn_recall);
    header.set_start_widget(Some(&h_left));

    let btn_song = Button::new();
    btn_song.add_css_class("song-trigger");
    let song_inner = GtkBox::new(Orientation::Horizontal, 6);
    let lbl_song_title = Label::new(Some("Hysteria"));
    lbl_song_title.add_css_class("song-title");
    lbl_song_title.set_ellipsize(EllipsizeMode::End);
    let lbl_song_artist = Label::new(Some("Muse"));
    lbl_song_artist.add_css_class("song-artist");
    song_inner.append(&lbl_song_title);
    song_inner.append(&lbl_song_artist);
    btn_song.set_child(Some(&song_inner));
    attach_help(btn_song.upcast_ref(), "songs");
    header.set_center_widget(Some(&btn_song));

    let h_right = GtkBox::new(Orientation::Horizontal, 4);
    h_right.set_valign(Align::Center);
    let help_pill = Label::new(Some("Help · Esc"));
    help_pill.add_css_class("help-active-pill");
    help_pill.set_visible(false);
    h_right.append(&help_pill);

    let (btn_gear, da_gear) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let active = s.active_overlay == ActiveOverlay::AppSettings;
            let col = if active {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_gear_icon(c, w, h, active)
            });
        }
    });
    attach_help(btn_gear.upcast_ref(), "settings");
    cairo_widgets.borrow_mut().push(da_gear.clone().upcast());
    h_right.append(&btn_gear);
    header.set_end_widget(Some(&h_right));

    // ── 2. Player Strip (centers vertically as floating card when Tabs off) ──
    let player_outer = GtkBox::new(Orientation::Vertical, 0);
    player_outer.add_css_class("player-strip");
    main_col.append(&player_outer);

    let player_card = GtkBox::new(Orientation::Vertical, 6);
    player_card.set_hexpand(true);
    player_outer.append(&player_card);

    // 9-icon Audio Mix bar
    let mix_bar_wrap = GtkBox::new(Orientation::Horizontal, 0);
    mix_bar_wrap.set_halign(Align::Center);
    let mix_bar = GtkBox::new(Orientation::Horizontal, 2);
    mix_bar.add_css_class("mix-bar");
    mix_bar_wrap.append(&mix_bar);
    attach_help(mix_bar.upcast_ref(), "mix");
    player_card.append(&mix_bar_wrap);

    let mut mix_btns = Vec::new();
    for (idx, (key, label)) in MIX_KEYS.iter().enumerate() {
        if idx == 1 || idx == 3 || idx == 5 || idx == 7 {
            let sep = GtkBox::new(Orientation::Vertical, 0);
            sep.add_css_class("mix-sep");
            mix_bar.append(&sep);
        }
        let key_s = *key;
        let (btn, da) = make_icon_btn(20, 18, &["mix-btn"], {
            let state = state.clone();
            move |cr, w, h| {
                let s = state.borrow();
                let active = s.active_mix == idx;
                let col = if active {
                    s.palette.on_accent
                } else {
                    s.palette.fg_secondary
                };
                draw_tinted_icon(cr, col.rgba(1.0), |c| {
                    icons::draw_mix_icon(c, w, h, key_s, active, true);
                });
            }
        });
        btn.update_property(&[gtk4::accessible::Property::Label(label)]);
        cairo_widgets.borrow_mut().push(da.clone().upcast());
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        btn.connect_clicked(move |_| {
            st_c.borrow_mut().active_mix = idx;
            tr_c();
        });
        mix_bar.append(&btn);
        mix_btns.push(btn);
    }

    // Hairline Playback Timeline + metadata row
    let tl_box = GtkBox::new(Orientation::Vertical, 2);
    let tl_da = DrawingArea::new();
    tl_da.set_content_height(18);
    tl_da.set_hexpand(true);
    tl_da.set_draw_func({
        let state = state.clone();
        move |_da, cr, w, h| {
            let s = state.borrow();
            draw_playback_timeline(cr, w as f64, h as f64, &s.palette, s.pos_s, s.active_loop);
        }
    });
    // Click-to-seek on Playback Timeline
    let tl_click = GestureClick::new();
    {
        let state = state.clone();
        let tl_da_c = tl_da.clone();
        let tr_c = trigger_refresh.clone();
        tl_click.connect_pressed(move |_g, _n, x, _y| {
            let w = tl_da_c.width().max(1) as f64;
            let frac = (x / w).clamp(0.0, 1.0);
            state.borrow_mut().pos_s = frac * SONG_DUR_S;
            tr_c();
        });
    }
    tl_da.add_controller(tl_click);
    cairo_widgets.borrow_mut().push(tl_da.clone().upcast());
    tl_box.append(&tl_da);

    let tl_meta = CenterBox::new();
    let lbl_tl_time = Label::new(Some("0:42 / 3:47"));
    lbl_tl_time.add_css_class("tl-meta");
    let lbl_tl_scene = Label::new(Some("Scene 2 · Main Fuzz"));
    lbl_tl_scene.add_css_class("tl-meta");
    let lbl_tl_loop = Label::new(Some("Loop · Main Verse · 100%"));
    lbl_tl_loop.add_css_class("tl-meta");
    tl_meta.set_start_widget(Some(&lbl_tl_time));
    tl_meta.set_center_widget(Some(&lbl_tl_scene));
    tl_meta.set_end_widget(Some(&lbl_tl_loop));
    tl_box.append(&tl_meta);
    player_card.append(&tl_box);

    // Controls Bar (icon-only, Silent Studio Strip)
    let ctrl_row = CenterBox::new();
    player_card.append(&ctrl_row);

    let ctrl_left = GtkBox::new(Orientation::Horizontal, 3);
    ctrl_left.set_valign(Align::Center);
    let ctrl_center = GtkBox::new(Orientation::Horizontal, 4);
    ctrl_center.set_valign(Align::Center);
    let ctrl_right = GtkBox::new(Orientation::Horizontal, 3);
    ctrl_right.set_valign(Align::Center);

    // Sound (scroll ±5%)
    let (btn_sound, da_sound) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.muted {
                s.palette.fg_muted
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_vol_icon(c, w, h, s.volume, s.muted, false);
            });
        }
    });
    {
        let sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        let st_s = state.clone();
        let tr_s = trigger_refresh.clone();
        sc.connect_scroll(move |_, _, dy| {
            let mut s = st_s.borrow_mut();
            s.volume = (s.volume - dy * 5.0).clamp(0.0, 100.0);
            s.muted = s.volume <= 0.5;
            drop(s);
            tr_s();
            glib::Propagation::Stop
        });
        btn_sound.add_controller(sc);
    }
    attach_help(btn_sound.upcast_ref(), "sound");
    cairo_widgets.borrow_mut().push(da_sound.clone().upcast());
    ctrl_left.append(&btn_sound);

    // Transpose (folds into `•••` below 680px)
    let (btn_transpose, da_transpose) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let active = s.transpose != 0;
            let col = if active {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_transpose_icon(c, w, h, active)
            });
        }
    });
    {
        let sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        let st_s = state.clone();
        let tr_s = trigger_refresh.clone();
        sc.connect_scroll(move |_, _, dy| {
            let mut s = st_s.borrow_mut();
            let delta = if dy < 0.0 { 1 } else { -1 };
            s.transpose = (s.transpose + delta).clamp(-12, 12);
            drop(s);
            tr_s();
            glib::Propagation::Stop
        });
        btn_transpose.add_controller(sc);
    }
    attach_help(btn_transpose.upcast_ref(), "transpose");
    cairo_widgets
        .borrow_mut()
        .push(da_transpose.clone().upcast());
    ctrl_left.append(&btn_transpose);

    // BIAS FX 2 (always visible, hover + click-lock Tier 1 popover)
    let (btn_bias, da_bias) = make_icon_btn(20, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let pinned = s.active_overlay == ActiveOverlay::BiasPopover && s.overlay_pinned;
            let col = if pinned {
                s.palette.on_accent
            } else if !s.bias_route_ok {
                s.palette.sem_red
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_bias_icon(
                    c,
                    w,
                    h,
                    icons::BiasIconState {
                        visible: s.bias_on && s.bias_visible,
                        hidden: s.bias_on && !s.bias_visible,
                        launching: false,
                        pinned,
                        alert: false,
                    },
                );
            });
            if !s.bias_route_ok && s.bias_on {
                cr.set_source_rgba(
                    s.palette.sem_red.r,
                    s.palette.sem_red.g,
                    s.palette.sem_red.b,
                    1.0,
                );
                cr.arc(w / 2.0 + 5.8, h / 2.0 - 5.2, 2.5, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
        }
    });
    attach_help(btn_bias.upcast_ref(), "bias");
    cairo_widgets.borrow_mut().push(da_bias.clone().upcast());
    ctrl_left.append(&btn_bias);

    // Metronome (folds into `•••` below 680px)
    let (btn_metro, da_metro) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.metro_on {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_metronome_icon(c, w, h, s.metro_on)
            });
        }
    });
    {
        let sc = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        let st_s = state.clone();
        let tr_s = trigger_refresh.clone();
        sc.connect_scroll(move |_, _, dy| {
            let mut s = st_s.borrow_mut();
            let delta: i32 = if dy < 0.0 { 5 } else { -5 };
            s.metro_bpm = (s.metro_bpm as i32 + delta).clamp(40, 240) as u16;
            drop(s);
            tr_s();
            glib::Propagation::Stop
        });
        btn_metro.add_controller(sc);
    }
    attach_help(btn_metro.upcast_ref(), "metronome");
    cairo_widgets.borrow_mut().push(da_metro.clone().upcast());
    ctrl_left.append(&btn_metro);

    // Tuner (folds into `•••` below 680px)
    let (btn_tuner, da_tuner) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.tuner_on {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_tuner_icon(c, w, h, s.tuner_on)
            });
        }
    });
    attach_help(btn_tuner.upcast_ref(), "tuner");
    cairo_widgets.borrow_mut().push(da_tuner.clone().upcast());
    ctrl_left.append(&btn_tuner);

    // Center Transport: Step Back, Play/Pause, wet Practice Recording (`●`), Step Fwd
    let (btn_prev, da_prev) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let p = &state.borrow().palette;
            draw_tinted_icon(cr, p.fg_secondary.rgba(1.0), |c| {
                icons::draw_step_icon(c, w, h, -1)
            });
        }
    });
    attach_help(btn_prev.upcast_ref(), "step-back");
    cairo_widgets.borrow_mut().push(da_prev.clone().upcast());
    ctrl_center.append(&btn_prev);

    let (btn_play, da_play) = make_icon_btn(18, 18, &["fl-btn", "fl-btn-play"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.playing {
                s.palette.on_accent
            } else {
                s.palette.fg
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_play_icon(c, w, h, s.playing)
            });
        }
    });
    attach_help(btn_play.upcast_ref(), "play");
    cairo_widgets.borrow_mut().push(da_play.clone().upcast());
    ctrl_center.append(&btn_play);

    let (btn_rec, da_rec) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            draw_practice_rec_icon(cr, w, h, s.rec_live, s.palette.sem_red, None);
        }
    });
    attach_help(btn_rec.upcast_ref(), "practice-rec");
    cairo_widgets.borrow_mut().push(da_rec.clone().upcast());
    ctrl_center.append(&btn_rec);

    let (btn_next, da_next) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let p = &state.borrow().palette;
            draw_tinted_icon(cr, p.fg_secondary.rgba(1.0), |c| {
                icons::draw_step_icon(c, w, h, 1)
            });
        }
    });
    attach_help(btn_next.upcast_ref(), "step-fwd");
    cairo_widgets.borrow_mut().push(da_next.clone().upcast());
    ctrl_center.append(&btn_next);

    // Right: Overflow (`•••`, compact only), Edit (folds below 680px), Looper, Tabs, Recording Session
    let (btn_overflow, da_overflow) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let active = s.active_overlay == ActiveOverlay::OverflowPopover;
            let col = if active {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_overflow_icon(cr, w, h, col.rgba(1.0));
        }
    });
    attach_help(btn_overflow.upcast_ref(), "overflow");
    cairo_widgets
        .borrow_mut()
        .push(da_overflow.clone().upcast());
    btn_overflow.set_visible(false);
    ctrl_right.append(&btn_overflow);

    let (btn_edit, da_edit) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let p = &state.borrow().palette;
            draw_tinted_icon(cr, p.fg_secondary.rgba(1.0), |c| {
                icons::draw_edit_icon(c, w, h, None, true);
            });
        }
    });
    attach_help(btn_edit.upcast_ref(), "edit");
    cairo_widgets.borrow_mut().push(da_edit.clone().upcast());
    ctrl_right.append(&btn_edit);

    let (btn_looper, da_looper) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let active =
                s.loop_on || (s.active_overlay == ActiveOverlay::LooperPopover && s.overlay_pinned);
            let col = if active {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_loop_icon(c, w, h, active)
            });
        }
    });
    attach_help(btn_looper.upcast_ref(), "looper");
    cairo_widgets.borrow_mut().push(da_looper.clone().upcast());
    ctrl_right.append(&btn_looper);

    let (btn_tabs, da_tabs) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.tabs_open {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_tabs_icon(c, w, h, s.tabs_open)
            });
        }
    });
    attach_help(btn_tabs.upcast_ref(), "tabs");
    cairo_widgets.borrow_mut().push(da_tabs.clone().upcast());
    ctrl_right.append(&btn_tabs);

    let (btn_rec_sess, da_rec_sess) = make_icon_btn(18, 18, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let p = &state.borrow().palette;
            draw_rec_session_icon(cr, w, h, p.fg_secondary.rgba(1.0));
        }
    });
    attach_help(btn_rec_sess.upcast_ref(), "rec-session");
    cairo_widgets
        .borrow_mut()
        .push(da_rec_sess.clone().upcast());
    ctrl_right.append(&btn_rec_sess);

    ctrl_row.set_start_widget(Some(&ctrl_left));
    ctrl_row.set_center_widget(Some(&ctrl_center));
    ctrl_row.set_end_widget(Some(&ctrl_right));

    // ── 3. Tab Timeline Area (Player above, Tabs below) ──────────────────────
    let tabs_area = GtkBox::new(Orientation::Vertical, 0);
    tabs_area.set_vexpand(true);
    tabs_area.set_hexpand(true);
    main_col.append(&tabs_area);

    let tabs_sub = CenterBox::new();
    tabs_sub.add_css_class("tabs-subbar");
    let ts_left = GtkBox::new(Orientation::Horizontal, 10);
    ts_left.set_valign(Align::Center);
    let lbl_part = Label::new(Some("Bass · E A D G"));
    lbl_part.add_css_class("tabs-part-name");
    let lbl_bpm = Label::new(Some("93 BPM"));
    lbl_bpm.add_css_class("tabs-meta");
    let lbl_ts_scene = Label::new(Some("Scene 2 · Main Fuzz"));
    lbl_ts_scene.add_css_class("tabs-meta");
    ts_left.append(&lbl_part);
    ts_left.append(&lbl_bpm);
    ts_left.append(&lbl_ts_scene);
    tabs_sub.set_start_widget(Some(&ts_left));

    let (btn_follow, da_follow) = make_icon_btn(16, 16, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.follow_on {
                s.palette.on_accent
            } else {
                s.palette.fg_secondary
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_follow_icon(c, w, h, !s.follow_on)
            });
        }
    });
    btn_follow.set_size_request(22, 22);
    attach_help(btn_follow.upcast_ref(), "follow");
    cairo_widgets.borrow_mut().push(da_follow.clone().upcast());
    tabs_sub.set_end_widget(Some(&btn_follow));
    tabs_area.append(&tabs_sub);

    let tab_da = DrawingArea::new();
    tab_da.set_vexpand(true);
    tab_da.set_hexpand(true);
    tab_da.set_draw_func({
        let state = state.clone();
        move |_da, cr, w, h| {
            let s = state.borrow();
            draw_tab_timeline(cr, w as f64, h as f64, &s.palette, s.pos_s, s.active_loop);
        }
    });
    cairo_widgets.borrow_mut().push(tab_da.clone().upcast());
    tabs_area.append(&tab_da);

    // ── 4. Ableton-Style Slim Bottom Info Strip ──────────────────────────────
    let info_strip = GtkBox::new(Orientation::Horizontal, 8);
    info_strip.add_css_class("info-strip");
    info_strip.set_valign(Align::Center);
    info_strip.append(&info_title);
    info_strip.append(&info_key);
    info_strip.append(&info_desc);
    main_col.append(&info_strip);

    // ── 5. Tier 1 Floating Popovers (Edge-Aligned, 3-Zone Proximity) ─────────

    // 5a. BIAS FX 2 Popover (Align::Start — left edge aligned)
    let bias_pop = GtkBox::new(Orientation::Vertical, 8);
    bias_pop.add_css_class("tier1-popover");
    bias_pop.set_halign(Align::Start);
    bias_pop.set_valign(Align::Start);
    bias_pop.set_margin_start(44);
    bias_pop.set_margin_top(134);
    bias_pop.set_size_request(280, -1);
    bias_pop.set_visible(false);

    let bp_head = CenterBox::new();
    let bp_title = Label::new(Some("BIAS FX 2"));
    bp_title.add_css_class("pop-title");
    let bp_pin = Label::new(Some("HOVER"));
    bp_pin.add_css_class("pin-tag");
    bp_head.set_start_widget(Some(&bp_title));
    bp_head.set_end_widget(Some(&bp_pin));
    bias_pop.append(&bp_head);

    // Zone 1: Trigger-adjacent Power + Eye (left-biased under trigger)
    let bp_z1 = GtkBox::new(Orientation::Horizontal, 6);
    let (bp_power, bp_power_da) = make_icon_btn(18, 18, &["ds-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.bias_on {
                s.palette.on_accent
            } else {
                s.palette.fg
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_power_icon(c, w, h, s.bias_on)
            });
        }
    });
    let (bp_eye, bp_eye_da) = make_icon_btn(18, 18, &["ds-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if !s.bias_on {
                s.palette.fg_muted
            } else if s.bias_visible {
                s.palette.on_accent
            } else {
                s.palette.fg
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_eye_icon(c, w, h, s.bias_visible, s.bias_on);
            });
        }
    });
    cairo_widgets
        .borrow_mut()
        .push(bp_power_da.clone().upcast());
    cairo_widgets.borrow_mut().push(bp_eye_da.clone().upcast());
    bp_power.set_size_request(38, 30);
    bp_eye.set_size_request(38, 30);
    let bp_z1_lbl = Label::new(Some("Power & Window"));
    bp_z1_lbl.add_css_class("pop-sec-lbl");
    bp_z1.append(&bp_power);
    bp_z1.append(&bp_eye);
    bp_z1.append(&bp_z1_lbl);
    bias_pop.append(&bp_z1);

    // Zone 2: Instrument Volume
    let bp_z2_lbl = Label::new(Some("INSTRUMENT LEVEL"));
    bp_z2_lbl.add_css_class("pop-sec-lbl");
    bp_z2_lbl.set_xalign(0.0);
    bias_pop.append(&bp_z2_lbl);
    let bp_vol_row = GtkBox::new(Orientation::Horizontal, 8);
    let bp_vol_scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
    bp_vol_scale.add_css_class("ds-scale");
    bp_vol_scale.set_draw_value(false);
    bp_vol_scale.set_hexpand(true);
    bp_vol_scale.set_value(76.0);
    let bp_vol_val = Label::new(Some("76%"));
    bp_vol_val.add_css_class("fl-val-pill");
    bp_vol_row.append(&bp_vol_scale);
    bp_vol_row.append(&bp_vol_val);
    bias_pop.append(&bp_vol_row);

    // Zone 3: Output Routing (behind divider)
    let bp_div = Separator::new(Orientation::Horizontal);
    bp_div.add_css_class("pop-divider");
    bias_pop.append(&bp_div);
    let bp_route_lbl = Label::new(Some("AUDIO ROUTING"));
    bp_route_lbl.add_css_class("pop-sec-lbl");
    bp_route_lbl.set_xalign(0.0);
    bias_pop.append(&bp_route_lbl);
    let bp_status = Label::new(Some("Route OK · Focusrite Scarlett 2i2"));
    bp_status.add_css_class("status-banner-ok");
    bp_status.set_xalign(0.0);
    bias_pop.append(&bp_status);
    let bp_route_btn = Button::with_label("Route to Focusrite");
    bp_route_btn.add_css_class("ds-btn");
    bias_pop.append(&bp_route_btn);
    let bp_sinks = GtkBox::new(Orientation::Horizontal, 4);
    let mut bp_sink_btns = Vec::new();
    for (idx, name) in ["Focusrite", "Headphones", "HDMI"].iter().enumerate() {
        let b = Button::with_label(name);
        b.add_css_class("ds-btn");
        b.set_hexpand(true);
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            st_c.borrow_mut().bias_sink = idx;
            st_c.borrow_mut().bias_route_ok = idx == 0;
            tr_c();
        });
        bp_sinks.append(&b);
        bp_sink_btns.push(b);
    }
    bias_pop.append(&bp_sinks);
    overlay.add_overlay(&bias_pop);

    // 5b. Looper Popover (Align::End — right edge aligned, non-clipping 5-scene strip)
    let looper_pop = GtkBox::new(Orientation::Vertical, 8);
    looper_pop.add_css_class("tier1-popover");
    looper_pop.set_halign(Align::End);
    looper_pop.set_valign(Align::Start);
    looper_pop.set_margin_end(44);
    looper_pop.set_margin_top(134);
    looper_pop.set_size_request(308, -1);
    looper_pop.set_visible(false);

    let lp_head = CenterBox::new();
    let lp_title = Label::new(Some("Looper"));
    lp_title.add_css_class("pop-title");
    let lp_pin = Label::new(Some("HOVER"));
    lp_pin.add_css_class("pin-tag");
    lp_head.set_start_widget(Some(&lp_title));
    lp_head.set_end_widget(Some(&lp_pin));
    looper_pop.append(&lp_head);

    // Zone 1: Count-In + Silent Count-In + rightmost Power under Looper trigger
    let lp_z1 = GtkBox::new(Orientation::Horizontal, 6);
    let lp_ci_btn = Button::with_label("Count-In");
    lp_ci_btn.add_css_class("ds-btn");
    lp_ci_btn.set_hexpand(true);
    let lp_sci_btn = Button::with_label("Silent Count-In");
    lp_sci_btn.add_css_class("ds-btn");
    lp_sci_btn.set_hexpand(true);
    let (lp_power, lp_power_da) = make_icon_btn(18, 18, &["ds-btn"], {
        let state = state.clone();
        move |cr, w, h| {
            let s = state.borrow();
            let col = if s.loop_on {
                s.palette.on_accent
            } else {
                s.palette.fg
            };
            draw_tinted_icon(cr, col.rgba(1.0), |c| {
                icons::draw_power_icon(c, w, h, s.loop_on)
            });
        }
    });
    lp_power.set_size_request(38, 30);
    cairo_widgets
        .borrow_mut()
        .push(lp_power_da.clone().upcast());
    lp_z1.append(&lp_ci_btn);
    lp_z1.append(&lp_sci_btn);
    lp_z1.append(&lp_power);
    looper_pop.append(&lp_z1);

    // Zone 2: Speed steppers (`Minus`/`Plus` Cairo icons) + Scale + Saved Loops
    let lp_speed_row = GtkBox::new(Orientation::Horizontal, 6);
    let (lp_spd_minus, lp_spd_minus_da) = make_icon_btn(16, 16, &["ds-btn"], {
        let state = state.clone();
        move |cr, w, h| draw_minus_icon(cr, w, h, state.borrow().palette.fg.rgba(1.0))
    });
    let lp_spd_scale = Scale::with_range(Orientation::Horizontal, 40.0, 120.0, 5.0);
    lp_spd_scale.add_css_class("ds-scale");
    lp_spd_scale.set_draw_value(false);
    lp_spd_scale.set_hexpand(true);
    lp_spd_scale.set_value(100.0);
    let (lp_spd_plus, lp_spd_plus_da) = make_icon_btn(16, 16, &["ds-btn"], {
        let state = state.clone();
        move |cr, w, h| draw_plus_icon(cr, w, h, state.borrow().palette.fg.rgba(1.0))
    });
    let lp_spd_val = Label::new(Some("100%"));
    lp_spd_val.add_css_class("fl-val-pill");
    lp_spd_minus.set_size_request(28, 28);
    lp_spd_plus.set_size_request(28, 28);
    cairo_widgets
        .borrow_mut()
        .push(lp_spd_minus_da.clone().upcast());
    cairo_widgets
        .borrow_mut()
        .push(lp_spd_plus_da.clone().upcast());
    lp_speed_row.append(&lp_spd_minus);
    lp_speed_row.append(&lp_spd_scale);
    lp_speed_row.append(&lp_spd_plus);
    lp_speed_row.append(&lp_spd_val);
    looper_pop.append(&lp_speed_row);

    let lp_list = GtkBox::new(Orientation::Vertical, 4);
    let mut lp_row_btns = Vec::new();
    for (idx, lp) in LOOPS.iter().enumerate() {
        let b = Button::new();
        b.add_css_class("loop-row");
        let row = CenterBox::new();
        let left = GtkBox::new(Orientation::Vertical, 1);
        let name = Label::new(Some(lp.name));
        name.add_css_class("loop-name");
        name.set_xalign(0.0);
        let meta = Label::new(Some(&format!("Bars {} · Best {}", lp.bars, lp.best)));
        meta.add_css_class("loop-meta");
        meta.set_xalign(0.0);
        left.append(&name);
        left.append(&meta);
        let mp = Label::new(Some(lp.mastery));
        mp.add_css_class("mastery-pill");
        if lp.mastery == "Learned" {
            mp.add_css_class("learned");
        } else if lp.mastery == "In Progress" {
            mp.add_css_class("progress");
        }
        row.set_start_widget(Some(&left));
        row.set_end_widget(Some(&mp));
        b.set_child(Some(&row));
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            let mut s = st_c.borrow_mut();
            s.active_loop = idx;
            s.pos_s = lp.a + 1.0;
            drop(s);
            tr_c();
        });
        lp_list.append(&b);
        lp_row_btns.push(b);
    }
    looper_pop.append(&lp_list);

    // Zone 3: Add from Scene 1–5 homogeneous grid (zero clipping!)
    let lp_div = Separator::new(Orientation::Horizontal);
    lp_div.add_css_class("pop-divider");
    looper_pop.append(&lp_div);
    let lp_sc_lbl = Label::new(Some("ADD FROM SCENE (1–5)"));
    lp_sc_lbl.add_css_class("pop-sec-lbl");
    lp_sc_lbl.set_xalign(0.0);
    looper_pop.append(&lp_sc_lbl);
    let sc_grid = Grid::new();
    sc_grid.set_column_spacing(4);
    sc_grid.set_column_homogeneous(true);
    for (i, &sc) in SCENES.iter().enumerate() {
        let b = Button::new();
        b.add_css_class("scene-add-btn");
        let inner = GtkBox::new(Orientation::Horizontal, 4);
        inner.set_halign(Align::Center);
        let dot = DrawingArea::new();
        dot.set_content_width(9);
        dot.set_content_height(9);
        dot.set_valign(Align::Center);
        dot.set_draw_func({
            let state = state.clone();
            move |_da, cr, w, h| {
                let col = state.borrow().palette.scenes[i];
                cr.set_source_rgba(col.r, col.g, col.b, 1.0);
                cr.arc(w as f64 / 2.0, h as f64 / 2.0, 4.0, 0.0, 2.0 * PI);
                let _ = cr.fill();
            }
        });
        cairo_widgets.borrow_mut().push(dot.clone().upcast());
        let lbl = Label::new(Some(&format!("{}", sc.n)));
        inner.append(&dot);
        inner.append(&lbl);
        b.set_child(Some(&inner));
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            st_c.borrow_mut().pos_s = sc.t + 0.5;
            tr_c();
        });
        sc_grid.attach(&b, i as i32, 0, 1, 1);
    }
    looper_pop.append(&sc_grid);
    overlay.add_overlay(&looper_pop);

    // 5c. Compact Overflow Popover (`•••` < 680px)
    let overflow_pop = GtkBox::new(Orientation::Vertical, 6);
    overflow_pop.add_css_class("tier1-popover");
    overflow_pop.set_halign(Align::End);
    overflow_pop.set_valign(Align::Start);
    overflow_pop.set_margin_end(84);
    overflow_pop.set_margin_top(134);
    overflow_pop.set_size_request(210, -1);
    overflow_pop.set_visible(false);
    let ov_title = Label::new(Some("Secondary Tools"));
    ov_title.add_css_class("pop-title");
    ov_title.set_xalign(0.0);
    overflow_pop.append(&ov_title);
    for (lbl, id) in [
        ("Transpose", "transpose"),
        ("Metronome", "metronome"),
        ("Tuner", "tuner"),
        ("Edit Scenes", "edit"),
    ] {
        let b = Button::with_label(lbl);
        b.add_css_class("ds-btn");
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            let mut s = st_c.borrow_mut();
            match id {
                "transpose" => s.transpose = (s.transpose + 1).min(12),
                "metronome" => s.metro_on = !s.metro_on,
                "tuner" => s.tuner_on = !s.tuner_on,
                _ => {}
            }
            drop(s);
            tr_c();
        });
        overflow_pop.append(&b);
    }
    overlay.add_overlay(&overflow_pop);

    // ── 6. Tier 2 Click-Only Drawers (Unified Header / Body / Footer) ────────
    let scrim = GtkBox::new(Orientation::Vertical, 0);
    scrim.add_css_class("sheet-scrim");
    scrim.set_vexpand(true);
    scrim.set_hexpand(true);
    scrim.set_visible(false);
    {
        let click = GestureClick::new();
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        click.connect_pressed(move |_, _, _, _| {
            let mut s = st_c.borrow_mut();
            s.active_overlay = ActiveOverlay::None;
            s.overlay_pinned = false;
            drop(s);
            tr_c();
        });
        scrim.add_controller(click);
    }
    overlay.add_overlay(&scrim);

    // 6a. App Settings Sheet (System | Dark | Light + custom toggles, zero CheckButtons!)
    let settings_sheet = GtkBox::new(Orientation::Vertical, 0);
    settings_sheet.add_css_class("tier2-sheet");
    settings_sheet.set_halign(Align::Center);
    settings_sheet.set_valign(Align::Start);
    settings_sheet.set_margin_top(48);
    settings_sheet.set_size_request(440, -1);
    settings_sheet.set_visible(false);

    let set_head = CenterBox::new();
    set_head.add_css_class("tier2-head");
    let set_title = Label::new(Some("App Settings"));
    set_title.add_css_class("pop-title");
    let (set_close, set_close_da) = make_icon_btn(16, 16, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| draw_close_icon(cr, w, h, state.borrow().palette.fg_secondary.rgba(1.0))
    });
    cairo_widgets
        .borrow_mut()
        .push(set_close_da.clone().upcast());
    set_head.set_start_widget(Some(&set_title));
    set_head.set_end_widget(Some(&set_close));
    settings_sheet.append(&set_head);

    let set_body = GtkBox::new(Orientation::Vertical, 10);
    set_body.add_css_class("tier2-body");
    let lbl_tm = Label::new(Some("THEME MODE"));
    lbl_tm.add_css_class("pop-sec-lbl");
    lbl_tm.set_xalign(0.0);
    set_body.append(&lbl_tm);

    let tm_seg = GtkBox::new(Orientation::Horizontal, 3);
    tm_seg.add_css_class("seg-wrap");
    tm_seg.set_homogeneous(true);
    let mut set_theme_btns = Vec::new();
    for (m, lbl) in [
        (ThemeMode::System, "System"),
        (ThemeMode::Dark, "Dark"),
        (ThemeMode::Light, "Light"),
    ] {
        let b = Button::with_label(lbl);
        b.add_css_class("seg-btn");
        tm_seg.append(&b);
        set_theme_btns.push((m, b));
    }
    set_body.append(&tm_seg);

    let lbl_hh = Label::new(Some("HOVER HELP DWELL"));
    lbl_hh.add_css_class("pop-sec-lbl");
    lbl_hh.set_xalign(0.0);
    set_body.append(&lbl_hh);

    let hh_seg = GtkBox::new(Orientation::Horizontal, 3);
    hh_seg.add_css_class("seg-wrap");
    hh_seg.set_homogeneous(true);
    let mut hh_btns = Vec::new();
    for (ms, lbl) in [(5000u64, "5s"), (2000u64, "2s"), (0u64, "Off")] {
        let b = Button::with_label(lbl);
        b.add_css_class("seg-btn");
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            st_c.borrow_mut().help_dwell_ms = ms;
            tr_c();
        });
        hh_seg.append(&b);
        hh_btns.push((ms, b));
    }
    set_body.append(&hh_seg);

    let lbl_beh = Label::new(Some("BEHAVIOR (CUSTOM DESIGN-SYSTEM TOGGLES)"));
    lbl_beh.add_css_class("pop-sec-lbl");
    lbl_beh.set_xalign(0.0);
    set_body.append(&lbl_beh);

    let mut switch_tracks = Vec::new();
    for (idx, text) in [
        "Launch BIAS FX 2 on start",
        "Enable Recall Buffer",
        "Mix backing in preview",
        "Show all presets",
    ]
    .iter()
    .enumerate()
    {
        let row_btn = Button::new();
        row_btn.add_css_class("switch-row");
        let inner = CenterBox::new();
        let lbl = Label::new(Some(text));
        lbl.add_css_class("switch-label");
        let track = GtkBox::new(Orientation::Horizontal, 0);
        track.add_css_class("ds-switch-track");
        track.set_valign(Align::Center);
        let knob = GtkBox::new(Orientation::Horizontal, 0);
        knob.add_css_class("ds-switch-knob");
        knob.set_valign(Align::Center);
        track.append(&knob);
        inner.set_start_widget(Some(&lbl));
        inner.set_end_widget(Some(&track));
        row_btn.set_child(Some(&inner));
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        row_btn.connect_clicked(move |_| {
            let mut s = st_c.borrow_mut();
            s.setting_toggles[idx] = !s.setting_toggles[idx];
            drop(s);
            tr_c();
        });
        set_body.append(&row_btn);
        switch_tracks.push((track, knob));
    }
    settings_sheet.append(&set_body);

    let set_foot = CenterBox::new();
    set_foot.add_css_class("tier2-foot");
    let set_foot_lbl = Label::new(None);
    set_foot_lbl.add_css_class("tabs-meta");
    set_foot.set_start_widget(Some(&set_foot_lbl));
    settings_sheet.append(&set_foot);
    overlay.add_overlay(&settings_sheet);

    // 6b. Songs Drawer (anchored directly below 36px header)
    let songs_sheet = GtkBox::new(Orientation::Vertical, 0);
    songs_sheet.add_css_class("tier2-sheet");
    songs_sheet.set_halign(Align::Center);
    songs_sheet.set_valign(Align::Start);
    songs_sheet.set_margin_top(42);
    songs_sheet.set_size_request(500, 320);
    songs_sheet.set_visible(false);

    let sg_head = CenterBox::new();
    sg_head.add_css_class("tier2-head");
    let sg_tabs = GtkBox::new(Orientation::Horizontal, 2);
    sg_tabs.add_css_class("seg-wrap");
    let mut sg_tab_btns = Vec::new();
    for (t, lbl) in [
        (SongsTab::Catalog, "Catalog"),
        (SongsTab::Repertoire, "Repertoire"),
        (SongsTab::Playlists, "Playlists"),
    ] {
        let b = Button::with_label(lbl);
        b.add_css_class("seg-btn");
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            st_c.borrow_mut().songs_tab = t;
            tr_c();
        });
        sg_tabs.append(&b);
        sg_tab_btns.push((t, b));
    }
    sg_head.set_start_widget(Some(&sg_tabs));

    let sg_hr = GtkBox::new(Orientation::Horizontal, 6);
    let btn_add_song = Button::new();
    btn_add_song.add_css_class("ds-btn");
    let add_in = GtkBox::new(Orientation::Horizontal, 4);
    let da_plus = make_icon_area(14, 14, {
        let state = state.clone();
        move |cr, w, h| draw_plus_icon(cr, w, h, state.borrow().palette.fg.rgba(1.0))
    });
    cairo_widgets.borrow_mut().push(da_plus.clone().upcast());
    add_in.append(&da_plus);
    add_in.append(&Label::new(Some("Add Song")));
    btn_add_song.set_child(Some(&add_in));
    let (sg_close, sg_close_da) = make_icon_btn(16, 16, &["fl-btn"], {
        let state = state.clone();
        move |cr, w, h| draw_close_icon(cr, w, h, state.borrow().palette.fg_secondary.rgba(1.0))
    });
    cairo_widgets
        .borrow_mut()
        .push(sg_close_da.clone().upcast());
    sg_hr.append(&btn_add_song);
    sg_hr.append(&sg_close);
    sg_head.set_end_widget(Some(&sg_hr));
    songs_sheet.append(&sg_head);

    let sg_scroll = ScrolledWindow::new();
    sg_scroll.set_vexpand(true);
    let sg_list = GtkBox::new(Orientation::Vertical, 6);
    sg_list.add_css_class("tier2-body");
    let mut sg_row_btns = Vec::new();
    let mut sg_row_metas = Vec::new();
    for (idx, song) in SONGS.iter().enumerate() {
        let b = Button::new();
        b.add_css_class("loop-row");
        let row = CenterBox::new();
        let left = GtkBox::new(Orientation::Vertical, 1);
        let t = Label::new(Some(&format!("{} — {}", song.title, song.artist)));
        t.add_css_class("loop-name");
        t.set_xalign(0.0);
        let m = Label::new(Some(song.preset));
        m.add_css_class("loop-meta");
        m.set_xalign(0.0);
        left.append(&t);
        left.append(&m);
        let mp = Label::new(Some(song.mastery));
        mp.add_css_class("mastery-pill");
        if song.mastery == "Learned" {
            mp.add_css_class("learned");
        } else if song.mastery == "In Progress" {
            mp.add_css_class("progress");
        }
        row.set_start_widget(Some(&left));
        row.set_end_widget(Some(&mp));
        b.set_child(Some(&row));
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            let mut s = st_c.borrow_mut();
            s.selected_song = idx;
            s.active_overlay = ActiveOverlay::None;
            drop(s);
            tr_c();
        });
        sg_list.append(&b);
        sg_row_btns.push(b);
        sg_row_metas.push(m);
    }
    sg_scroll.set_child(Some(&sg_list));
    songs_sheet.append(&sg_scroll);

    let sg_foot = CenterBox::new();
    sg_foot.add_css_class("tier2-foot");
    let sg_foot_lbl = Label::new(Some("4 Songs · Tab anchor directly below header"));
    sg_foot_lbl.add_css_class("tabs-meta");
    sg_foot.set_start_widget(Some(&sg_foot_lbl));
    songs_sheet.append(&sg_foot);
    overlay.add_overlay(&songs_sheet);

    // Help card sits on top of overlays
    overlay.add_overlay(&help_card);

    // ── Responsive Width Watcher (< 680px compact breakpoint) ────────────────
    {
        let state = state.clone();
        let tr = trigger_refresh.clone();
        tl_da.connect_resize(move |_da, w, _h| {
            let approx_win_w = w + 24;
            let compact = approx_win_w < 680;
            let mut s = state.borrow_mut();
            if s.measured_w != approx_win_w || s.is_compact != compact {
                s.measured_w = approx_win_w;
                s.is_compact = compact;
                drop(s);
                glib::idle_add_local_once({
                    let tr = tr.clone();
                    move || tr()
                });
            }
        });
    }

    // ── Refresh Callback ─────────────────────────────────────────────────────
    {
        let state = state.clone();
        let bp_pill = bp_pill.clone();
        let state_readout = state_readout.clone();
        let help_pill = help_pill.clone();
        let lbl_song_title = lbl_song_title.clone();
        let lbl_song_artist = lbl_song_artist.clone();
        let lbl_tl_time = lbl_tl_time.clone();
        let lbl_tl_scene = lbl_tl_scene.clone();
        let lbl_tl_loop = lbl_tl_loop.clone();
        let lbl_bpm = lbl_bpm.clone();
        let lbl_ts_scene = lbl_ts_scene.clone();
        let player_outer = player_outer.clone();
        let player_card = player_card.clone();
        let tabs_area = tabs_area.clone();
        let btn_transpose = btn_transpose.clone();
        let btn_metro = btn_metro.clone();
        let btn_tuner = btn_tuner.clone();
        let btn_edit = btn_edit.clone();
        let btn_overflow = btn_overflow.clone();
        let btn_play = btn_play.clone();
        let btn_rec = btn_rec.clone();
        let btn_bias = btn_bias.clone();
        let btn_looper = btn_looper.clone();
        let btn_tabs = btn_tabs.clone();
        let btn_follow = btn_follow.clone();
        let btn_song = btn_song.clone();
        let btn_gear = btn_gear.clone();
        let bias_pop = bias_pop.clone();
        let bp_pin = bp_pin.clone();
        let bp_power = bp_power.clone();
        let bp_eye = bp_eye.clone();
        let bp_vol_val = bp_vol_val.clone();
        let bp_status = bp_status.clone();
        let looper_pop = looper_pop.clone();
        let lp_pin = lp_pin.clone();
        let lp_power = lp_power.clone();
        let lp_ci_btn = lp_ci_btn.clone();
        let lp_sci_btn = lp_sci_btn.clone();
        let lp_spd_val = lp_spd_val.clone();
        let overflow_pop = overflow_pop.clone();
        let scrim = scrim.clone();
        let settings_sheet = settings_sheet.clone();
        let set_foot_lbl = set_foot_lbl.clone();
        let songs_sheet = songs_sheet.clone();
        let h_btn_rec = h_btn_rec.clone();
        let h_btn_route = h_btn_route.clone();
        let h_btn_tabs = h_btn_tabs.clone();
        let h_btn_bias = h_btn_bias.clone();
        let h_btn_looper = h_btn_looper.clone();
        let h_btn_settings = h_btn_settings.clone();
        let h_btn_songs = h_btn_songs.clone();
        let width_btns = width_btns.clone();
        let theme_btns = theme_btns.clone();
        let set_theme_btns = set_theme_btns.clone();

        refresh_fns.borrow_mut().push(Rc::new(move || {
            let s = state.borrow();
            let p = &s.palette;

            let set_cls = |w: &gtk4::Widget, cls: &str, on: bool| {
                if on {
                    w.add_css_class(cls);
                } else {
                    w.remove_css_class(cls);
                }
            };

            // Harness active states
            for (preset, b) in &width_btns {
                set_cls(b.upcast_ref(), "is-active", s.width_preset == *preset);
            }
            for (mode, b) in &theme_btns {
                b.set_label(&mode.label(&s.live_slug));
                set_cls(b.upcast_ref(), "is-active", s.theme_mode == *mode);
            }
            set_cls(h_btn_rec.upcast_ref(), "is-rec", s.rec_live);
            set_cls(h_btn_route.upcast_ref(), "is-rec", !s.bias_route_ok);
            set_cls(h_btn_tabs.upcast_ref(), "is-active", s.tabs_open);
            set_cls(h_btn_bias.upcast_ref(), "is-active", s.active_overlay == ActiveOverlay::BiasPopover);
            set_cls(h_btn_looper.upcast_ref(), "is-active", s.active_overlay == ActiveOverlay::LooperPopover);
            set_cls(h_btn_settings.upcast_ref(), "is-active", s.active_overlay == ActiveOverlay::AppSettings);
            set_cls(h_btn_songs.upcast_ref(), "is-active", s.active_overlay == ActiveOverlay::SongsDrawer);

            let bp_name = if s.is_compact {
                format!("Compact (<680px) · {}px", s.measured_w)
            } else if s.measured_w >= 960 {
                format!("Expanded · {}px", s.measured_w)
            } else {
                format!("Medium · {}px", s.measured_w)
            };
            bp_pill.set_text(&bp_name);

            let fg_bg = p.fg.contrast_ratio(p.surface);
            let ac_sf = p.accent.contrast_ratio(p.surface);
            let fret_tab = p.tab_fret_fg.contrast_ratio(p.tab_bg);
            let active_sc = SCENES
                .iter()
                .rev()
                .find(|sc| s.pos_s >= sc.t)
                .unwrap_or(&SCENES[0]);
            state_readout.set_text(&format!(
                "theme={}  mode={}  gen={}  |  fg/surf={:.1}:1  ac/surf={:.1}:1  fret/tab={:.1}:1  |  mix={}  sc={}  tr={}st  bpm={}  vol={:.0}%  overlay={:?}",
                p.name,
                if p.is_light { "light" } else { "dark" },
                s.theme_gen,
                fg_bg,
                ac_sf,
                fret_tab,
                MIX_KEYS[s.active_mix].1,
                active_sc.n,
                s.transpose,
                s.metro_bpm,
                s.volume,
                s.active_overlay,
            ));

            // Song header & Help Mode pill
            let song = SONGS[s.selected_song];
            lbl_song_title.set_text(song.title);
            lbl_song_artist.set_text(song.artist);
            help_pill.set_visible(s.help_mode);
            set_cls(btn_song.upcast_ref(), "is-open", s.active_overlay == ActiveOverlay::SongsDrawer);
            set_cls(btn_gear.upcast_ref(), "is-active", s.active_overlay == ActiveOverlay::AppSettings);

            // Collapsed Tabs → Vertically Centered Floating Player Card
            tabs_area.set_visible(s.tabs_open);
            if s.tabs_open {
                player_outer.remove_css_class("player-strip-collapsed");
                player_outer.add_css_class("player-strip");
                player_outer.set_vexpand(false);
                player_outer.set_valign(Align::Start);
                player_card.remove_css_class("player-card-centered");
                player_card.set_halign(Align::Fill);
                player_card.set_size_request(-1, -1);
            } else {
                player_outer.remove_css_class("player-strip");
                player_outer.add_css_class("player-strip-collapsed");
                player_outer.set_vexpand(true);
                player_outer.set_valign(Align::Center);
                player_card.add_css_class("player-card-centered");
                player_card.set_halign(Align::Center);
                let card_w = (s.measured_w - 64).clamp(440, 740);
                player_card.set_size_request(card_w, -1);
            }

            // Mix buttons
            for (idx, b) in mix_btns.iter().enumerate() {
                set_cls(b.upcast_ref(), "is-active", s.active_mix == idx);
                set_cls(b.upcast_ref(), "compact", s.is_compact);
            }

            // Timeline metadata
            lbl_tl_time.set_text(&format!("{} / {}", format_mmss(s.pos_s), format_mmss(SONG_DUR_S)));
            lbl_tl_scene.set_text(&format!("Scene {} · {}", active_sc.n, active_sc.name));
            let lp = LOOPS[s.active_loop];
            lbl_tl_loop.set_text(&format!("Loop · {} · {:.0}%", lp.name, s.speed_pct));
            lbl_bpm.set_text(&format!("{} BPM", s.metro_bpm));
            lbl_ts_scene.set_text(&format!("Scene {} · {}", active_sc.n, active_sc.name));

            // Progressive `< 680px` collapse into `•••`
            btn_transpose.set_visible(!s.is_compact);
            btn_metro.set_visible(!s.is_compact);
            btn_tuner.set_visible(!s.is_compact);
            btn_edit.set_visible(!s.is_compact);
            btn_overflow.set_visible(s.is_compact);

            // Button active states
            set_cls(btn_transpose.upcast_ref(), "is-active", s.transpose != 0);
            set_cls(btn_metro.upcast_ref(), "is-active", s.metro_on);
            set_cls(btn_tuner.upcast_ref(), "is-active", s.tuner_on);
            set_cls(btn_play.upcast_ref(), "is-active", s.playing);
            set_cls(btn_rec.upcast_ref(), "is-rec-live", s.rec_live);
            set_cls(btn_bias.upcast_ref(), "is-alert", !s.bias_route_ok && s.bias_on);
            set_cls(btn_bias.upcast_ref(), "is-active", s.active_overlay == ActiveOverlay::BiasPopover && s.overlay_pinned);
            set_cls(btn_looper.upcast_ref(), "is-active", s.loop_on || (s.active_overlay == ActiveOverlay::LooperPopover && s.overlay_pinned));
            set_cls(btn_tabs.upcast_ref(), "is-active", s.tabs_open);
            set_cls(btn_follow.upcast_ref(), "is-active", s.follow_on);
            set_cls(btn_overflow.upcast_ref(), "is-active", s.active_overlay == ActiveOverlay::OverflowPopover);

            // Tier 1 Popovers
            let show_bias = s.active_overlay == ActiveOverlay::BiasPopover;
            bias_pop.set_visible(show_bias);
            bp_pin.set_text(if s.overlay_pinned && show_bias { "PINNED" } else { "HOVER" });
            set_cls(bp_pin.upcast_ref(), "is-pinned", s.overlay_pinned && show_bias);
            set_cls(bp_power.upcast_ref(), "is-active", s.bias_on);
            set_cls(bp_eye.upcast_ref(), "is-active", s.bias_on && s.bias_visible);
            bp_vol_val.set_text(&format!("{:.0}%", s.bias_vol));
            if s.bias_route_ok {
                bp_status.set_text("Route OK · Focusrite Scarlett 2i2");
                bp_status.remove_css_class("status-banner-warn");
                bp_status.add_css_class("status-banner-ok");
            } else {
                bp_status.set_text("Route Warn · Output detached (click Route)");
                bp_status.remove_css_class("status-banner-ok");
                bp_status.add_css_class("status-banner-warn");
            }
            for (idx, b) in bp_sink_btns.iter().enumerate() {
                set_cls(b.upcast_ref(), "is-active", s.bias_sink == idx);
            }

            let show_looper = s.active_overlay == ActiveOverlay::LooperPopover;
            looper_pop.set_visible(show_looper);
            lp_pin.set_text(if s.overlay_pinned && show_looper { "PINNED" } else { "HOVER" });
            set_cls(lp_pin.upcast_ref(), "is-pinned", s.overlay_pinned && show_looper);
            set_cls(lp_power.upcast_ref(), "is-active", s.loop_on);
            set_cls(lp_ci_btn.upcast_ref(), "is-active", s.count_in);
            set_cls(lp_sci_btn.upcast_ref(), "is-active", s.silent_count_in);
            lp_spd_val.set_text(&format!("{:.0}%", s.speed_pct));
            for (idx, b) in lp_row_btns.iter().enumerate() {
                set_cls(b.upcast_ref(), "is-active", s.active_loop == idx);
            }

            overflow_pop.set_visible(s.active_overlay == ActiveOverlay::OverflowPopover && s.is_compact);

            // Tier 2 Drawers
            let show_settings = s.active_overlay == ActiveOverlay::AppSettings;
            let show_songs = s.active_overlay == ActiveOverlay::SongsDrawer;
            scrim.set_visible(show_settings || show_songs);
            settings_sheet.set_visible(show_settings);
            songs_sheet.set_visible(show_songs);

            for (m, b) in &set_theme_btns {
                set_cls(b.upcast_ref(), "is-active", s.theme_mode == *m);
            }
            for (ms, b) in &hh_btns {
                set_cls(b.upcast_ref(), "is-active", s.help_dwell_ms == *ms);
            }
            for (idx, (track, _knob)) in switch_tracks.iter().enumerate() {
                let on = s.setting_toggles[idx];
                set_cls(track.upcast_ref(), "is-on", on);
                track.set_halign(if on { Align::End } else { Align::Start });
            }
            let watch_status = if s.omarchy_monitor.is_some() {
                format!("Watching ~/.local/state/omarchy/current/ · live={}", if s.live_slug.is_empty() { "none" } else { &s.live_slug })
            } else {
                "Omarchy dir absent · using fallback".to_string()
            };
            set_foot_lbl.set_text(&watch_status);

            for (t, b) in &sg_tab_btns {
                set_cls(b.upcast_ref(), "is-active", s.songs_tab == *t);
            }
            for (idx, b) in sg_row_btns.iter().enumerate() {
                set_cls(b.upcast_ref(), "is-active", s.selected_song == idx);
                let song = SONGS[idx];
                let meta = match s.songs_tab {
                    SongsTab::Catalog => format!("{} BPM · {}", song.bpm, song.preset),
                    SongsTab::Repertoire => format!("Best {} · {}", song.best, song.parts),
                    SongsTab::Playlists => format!("Auto-advance · {} BPM", song.bpm),
                };
                sg_row_metas[idx].set_text(&meta);
            }
        }));
    }

    // ── Wire Interactions ────────────────────────────────────────────────────

    // Width preset buttons
    for (preset, b) in &width_btns {
        let preset = *preset;
        let frame = frame.clone();
        let state = state.clone();
        let tr = trigger_refresh.clone();
        b.connect_clicked(move |_| {
            state.borrow_mut().width_preset = preset;
            match preset {
                WidthPreset::Auto => {
                    frame.set_halign(Align::Fill);
                    frame.set_size_request(-1, -1);
                }
                WidthPreset::Wide1040 => {
                    frame.set_halign(Align::Center);
                    frame.set_size_request(1040, -1);
                }
                WidthPreset::Tiled720 => {
                    frame.set_halign(Align::Center);
                    frame.set_size_request(720, -1);
                }
                WidthPreset::Narrow540 => {
                    frame.set_halign(Align::Center);
                    frame.set_size_request(540, -1);
                }
            }
            tr();
        });
    }

    // Theme switch helper
    let switch_theme = {
        let state = state.clone();
        let apply_css = apply_css.clone();
        let tr = trigger_refresh.clone();
        Rc::new(move |mode: ThemeMode| {
            let (pal, slug, omarchy_gen) = resolve_palette(mode);
            let mut s = state.borrow_mut();
            s.theme_mode = mode;
            s.palette = pal;
            if !slug.is_empty() {
                s.live_slug = slug;
            }
            if !omarchy_gen.is_empty() {
                s.last_omarchy_gen = omarchy_gen;
            }
            s.theme_gen += 1;
            drop(s);
            apply_css();
            tr();
        })
    };

    for (mode, b) in &theme_btns {
        let m = *mode;
        let sw = switch_theme.clone();
        b.connect_clicked(move |_| sw(m));
    }
    for (mode, b) in &set_theme_btns {
        let m = *mode;
        let sw = switch_theme.clone();
        b.connect_clicked(move |_| sw(m));
    }

    // Harness quick toggles
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        h_btn_tabs.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.tabs_open = !s.tabs_open;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        h_btn_bias.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            if s.active_overlay == ActiveOverlay::BiasPopover {
                s.active_overlay = ActiveOverlay::None;
                s.overlay_pinned = false;
            } else {
                s.active_overlay = ActiveOverlay::BiasPopover;
                s.overlay_pinned = true;
            }
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        h_btn_looper.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            if s.active_overlay == ActiveOverlay::LooperPopover {
                s.active_overlay = ActiveOverlay::None;
                s.overlay_pinned = false;
            } else {
                s.active_overlay = ActiveOverlay::LooperPopover;
                s.overlay_pinned = true;
            }
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        h_btn_settings.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.active_overlay = if s.active_overlay == ActiveOverlay::AppSettings {
                ActiveOverlay::None
            } else {
                ActiveOverlay::AppSettings
            };
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        h_btn_songs.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.active_overlay = if s.active_overlay == ActiveOverlay::SongsDrawer {
                ActiveOverlay::None
            } else {
                ActiveOverlay::SongsDrawer
            };
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        h_btn_route.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.bias_route_ok = !s.bias_route_ok;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        h_btn_rec.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.rec_live = !s.rec_live;
            drop(s);
            tr();
        });
    }

    // Core button clicks
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_sound.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.muted = !s.muted;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_metro.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.metro_on = !s.metro_on;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_tuner.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.tuner_on = !s.tuner_on;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_play.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.playing = !s.playing;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_rec.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.rec_live = !s.rec_live;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_prev.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.pos_s = (s.pos_s - 10.0).max(0.0);
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_next.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.pos_s = (s.pos_s + 10.0).min(SONG_DUR_S);
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_tabs.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.tabs_open = !s.tabs_open;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_follow.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.follow_on = !s.follow_on;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_overflow.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.active_overlay = if s.active_overlay == ActiveOverlay::OverflowPopover {
                ActiveOverlay::None
            } else {
                ActiveOverlay::OverflowPopover
            };
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_gear.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.active_overlay = if s.active_overlay == ActiveOverlay::AppSettings {
                ActiveOverlay::None
            } else {
                ActiveOverlay::AppSettings
            };
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        set_close.connect_clicked(move |_| {
            st.borrow_mut().active_overlay = ActiveOverlay::None;
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        btn_song.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.active_overlay = if s.active_overlay == ActiveOverlay::SongsDrawer {
                ActiveOverlay::None
            } else {
                ActiveOverlay::SongsDrawer
            };
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        sg_close.connect_clicked(move |_| {
            st.borrow_mut().active_overlay = ActiveOverlay::None;
            tr();
        });
    }

    // BIAS FX 2 hover + click-lock
    let wire_hover_popover = |trigger: &Button, pop: &GtkBox, kind: ActiveOverlay| {
        let st_c = state.clone();
        let tr_c = trigger_refresh.clone();
        trigger.connect_clicked(move |_| {
            let mut s = st_c.borrow_mut();
            if s.active_overlay == kind && s.overlay_pinned {
                s.active_overlay = ActiveOverlay::None;
                s.overlay_pinned = false;
            } else {
                s.active_overlay = kind;
                s.overlay_pinned = true;
            }
            drop(s);
            tr_c();
        });

        let m_trig = EventControllerMotion::new();
        {
            let st = state.clone();
            let tr = trigger_refresh.clone();
            m_trig.connect_enter(move |_, _, _| {
                let mut s = st.borrow_mut();
                if let Some(src) = s.hover_close_timer.take() {
                    src.remove();
                }
                if s.help_mode {
                    return; // Help Mode pauses Tier 1 hover-open dropdowns
                }
                if !s.overlay_pinned {
                    s.active_overlay = kind;
                    drop(s);
                    tr();
                }
            });
        }
        {
            let st = state.clone();
            let tr = trigger_refresh.clone();
            m_trig.connect_leave(move |_| {
                let mut s = st.borrow_mut();
                if s.overlay_pinned || s.active_overlay != kind {
                    return;
                }
                let st_t = st.clone();
                let tr_t = tr.clone();
                s.hover_close_timer = Some(glib::timeout_add_local_once(
                    Duration::from_millis(240),
                    move || {
                        let mut s = st_t.borrow_mut();
                        s.hover_close_timer = None;
                        if !s.overlay_pinned && s.active_overlay == kind {
                            s.active_overlay = ActiveOverlay::None;
                            drop(s);
                            tr_t();
                        }
                    },
                ));
            });
        }
        trigger.add_controller(m_trig);

        let m_pop = EventControllerMotion::new();
        {
            let st = state.clone();
            m_pop.connect_enter(move |_, _, _| {
                if let Some(src) = st.borrow_mut().hover_close_timer.take() {
                    src.remove();
                }
            });
        }
        {
            let st = state.clone();
            let tr = trigger_refresh.clone();
            m_pop.connect_leave(move |_| {
                let mut s = st.borrow_mut();
                if s.overlay_pinned || s.active_overlay != kind {
                    return;
                }
                let st_t = st.clone();
                let tr_t = tr.clone();
                s.hover_close_timer = Some(glib::timeout_add_local_once(
                    Duration::from_millis(180),
                    move || {
                        let mut s = st_t.borrow_mut();
                        s.hover_close_timer = None;
                        if !s.overlay_pinned && s.active_overlay == kind {
                            s.active_overlay = ActiveOverlay::None;
                            drop(s);
                            tr_t();
                        }
                    },
                ));
            });
        }
        pop.add_controller(m_pop);
    };
    wire_hover_popover(&btn_bias, &bias_pop, ActiveOverlay::BiasPopover);
    wire_hover_popover(&btn_looper, &looper_pop, ActiveOverlay::LooperPopover);

    // Popover inner controls
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        bp_power.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.bias_on = !s.bias_on;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        bp_eye.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            if s.bias_on {
                s.bias_visible = !s.bias_visible;
            }
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        bp_vol_scale.connect_value_changed(move |sc| {
            st.borrow_mut().bias_vol = sc.value();
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        bp_route_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.bias_route_ok = true;
            s.bias_sink = 0;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        lp_power.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.loop_on = !s.loop_on;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        lp_ci_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.count_in = !s.count_in;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        lp_sci_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.silent_count_in = !s.silent_count_in;
            drop(s);
            tr();
        });
    }
    {
        let st = state.clone();
        let sc = lp_spd_scale.clone();
        let tr = trigger_refresh.clone();
        lp_spd_minus.connect_clicked(move |_| {
            let v = (sc.value() - 5.0).max(40.0);
            sc.set_value(v);
            st.borrow_mut().speed_pct = v;
            tr();
        });
    }
    {
        let st = state.clone();
        let sc = lp_spd_scale.clone();
        let tr = trigger_refresh.clone();
        lp_spd_plus.connect_clicked(move |_| {
            let v = (sc.value() + 5.0).min(120.0);
            sc.set_value(v);
            st.borrow_mut().speed_pct = v;
            tr();
        });
    }
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        lp_spd_scale.connect_value_changed(move |sc| {
            st.borrow_mut().speed_pct = sc.value();
            tr();
        });
    }

    // Keyboard shortcuts: F1 / Ctrl+? toggles Help Mode; Escape exits Help Mode / closes overlay; Space plays
    {
        let key_ctrl = EventControllerKey::new();
        let st = state.clone();
        let tr = trigger_refresh.clone();
        let hc = help_card.clone();
        key_ctrl.connect_key_pressed(move |_c, key, _code, mods| {
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            if key == gdk::Key::F1
                || (ctrl && (key == gdk::Key::question || key == gdk::Key::slash))
            {
                let mut s = st.borrow_mut();
                s.help_mode = !s.help_mode;
                if s.help_mode {
                    if (s.active_overlay == ActiveOverlay::BiasPopover
                        || s.active_overlay == ActiveOverlay::LooperPopover)
                        && !s.overlay_pinned
                    {
                        s.active_overlay = ActiveOverlay::None;
                    }
                } else {
                    hc.set_visible(false);
                }
                drop(s);
                tr();
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::Escape {
                let mut s = st.borrow_mut();
                if s.help_mode {
                    s.help_mode = false;
                    hc.set_visible(false);
                } else if s.active_overlay != ActiveOverlay::None {
                    s.active_overlay = ActiveOverlay::None;
                    s.overlay_pinned = false;
                }
                drop(s);
                tr();
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::space {
                let mut s = st.borrow_mut();
                s.playing = !s.playing;
                drop(s);
                tr();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(key_ctrl);
    }

    // Live playback tick (advances playhead when playing)
    {
        let st = state.clone();
        let tr = trigger_refresh.clone();
        glib::timeout_add_local(Duration::from_millis(120), move || {
            let mut s = st.borrow_mut();
            if s.playing {
                let delta = 0.12 * (s.speed_pct / 100.0);
                s.pos_s = (s.pos_s + delta) % SONG_DUR_S;
                drop(s);
                tr();
            }
            glib::ControlFlow::Continue
        });
    }

    // Live Omarchy parent-directory watcher (`$XDG_STATE_HOME/omarchy/current/`)
    let cur_dir = omarchy_current_dir();
    if cur_dir.is_dir() {
        let gfile = gio::File::for_path(&cur_dir);
        if let Ok(monitor) =
            gfile.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        {
            let st_m = state.clone();
            let apply_m = apply_css.clone();
            let tr_m = trigger_refresh.clone();
            monitor.connect_changed(move |_mon, file, _other, _ev| {
                let fname = file
                    .basename()
                    .and_then(|n| n.to_str().map(|s| s.to_string()))
                    .unwrap_or_default();
                if fname != "theme.generation" && fname != "theme.name" && fname != "theme" {
                    return;
                }
                if let Some(old) = st_m.borrow_mut().omarchy_debounce.take() {
                    old.remove();
                }
                let st_d = st_m.clone();
                let apply_d = apply_m.clone();
                let tr_d = tr_m.clone();
                let src = glib::timeout_add_local_once(Duration::from_millis(80), move || {
                    st_d.borrow_mut().omarchy_debounce = None;
                    let is_sys = st_d.borrow().theme_mode == ThemeMode::System;
                    let (slug, omarchy_gen, maybe_pal) = read_omarchy_live_theme();
                    let mut s = st_d.borrow_mut();
                    let changed = !omarchy_gen.is_empty() && omarchy_gen != s.last_omarchy_gen;
                    if !slug.is_empty() {
                        s.live_slug = slug;
                    }
                    if changed {
                        s.last_omarchy_gen = omarchy_gen;
                    }
                    if is_sys
                        && changed
                        && let Some(pal) = maybe_pal
                    {
                        s.palette = pal;
                        s.theme_gen += 1;
                        drop(s);
                        apply_d();
                        tr_d();
                    } else {
                        drop(s);
                        tr_d();
                    }
                });
                st_m.borrow_mut().omarchy_debounce = Some(src);
            });
            state.borrow_mut().omarchy_monitor = Some(monitor);
        }
    }

    // Initial render
    apply_css();
    trigger_refresh();
    win.present();
}
