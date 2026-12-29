# Research: Adaptive Dark/Light Palettes and Omarchy Theme Syncing in GTK4

> **Ticket**: [#134](https://github.com/michaltomco/fretline/issues/134) (`wayfinder:research`)
> **Host baseline**: Omarchy `4.6.3-1`, GTK4 `4.24.2`, GLib/GIO `2.90.2`, PangoCairo `1.58.2`
> **Repo baseline**: `gtk4 = { version = "0.11", features = ["v4_10"] }`, `pangocairo = "0.22"` (`Cargo.toml`)

## Executive Summary

Fretline can cleanly support **Dark**, **Light**, and **Omarchy System Sync** modes without adding any new crate dependencies by introducing a single Rust `ThemePalette` token struct that **generates both the GTK CSS string and the Cairo color constants**, paired with a `theme_gen: u64` generation counter to invalidate cached `ImageSurface`s in `TabView` and `WaveformWidget`.

Critically, inspecting the live Omarchy `4.6.3-1` host revealed three facts that invalidate naive implementations:

1. **Omarchy's active theme lives under `$XDG_STATE_HOME/omarchy/current/`**, **not** `~/.config/omarchy/current/` (which does not exist on Omarchy `4.6.3-1`).
2. **`omarchy-theme-set` replaces `current/theme` via `rm -rf` + `mv`**, so a `gio::FileMonitor` attached directly to `current/theme/colors.toml` will track an unlinked inode after the first switch. Watch the **parent directory** `~/.local/state/omarchy/current/` instead, keyed on `theme.generation` / `theme.name` with a short debounce.
3. **Omarchy ANSI keys (`red`, `yellow`, `orange`, `green`) are stylized, not semantic** — e.g. the currently active `lupine` theme maps `red = "#c900c4"` (magenta), `yellow = "#026fde"` (blue), and `green = "#4a2fd0"` (purple). **Recording Red**, **Route-OK Green**, and **Scene 1–16 colors** must remain semantically anchored and only have their lightness/contrast adapted for dark vs. light surfaces.

---

## 1. Current Fretline Color & Rendering Architecture

- **GTK CSS (`src/ui/css.rs`, 717 lines)**: Single `pub(super) const APP_CSS: &str` with hardcoded dark hex colors (`#191919` window background, `#efefef` foreground, `#222222`/`#2c2c2c` surfaces, `#ea9e24` amber accent, `#eb5752` recording/warn red, `#3dc775` route-ok green) and 16 `.loop-scene-dot.sc-on-1..16` rules.
- **Provider registration (`src/ui/run.rs:10-14`)**:
  ```rust
  let css = CssProvider::new();
  css.load_from_data(APP_CSS);
  if let Some(display) = gdk::Display::default() {
      gtk4::style_context_add_provider_for_display(&display, &css, 800);
  }
  ```
- **Scene palette (`src/ui/mod.rs:159-165`)**: `SCENE_COLORS` array of `(f64, f64, f64)` RGB tuples indexed by `scene` (`1..=16`), duplicated as hex literals in `src/ui/css.rs`.
- **Cairo-drawn widgets with hardcoded colors**:
  - **`src/ui/timeline.rs`** (184 lines): Hardcoded divider/playhead/loop RGBA values plus `scene_color(sc)` and recording red `(0.92, 0.34, 0.32)`.
  - **`src/icons.rs`** (860 lines): Many helpers accept `col: (f64, f64, f64, f64)`, while several still hardcode `(0.08, 0.08, 0.08, 1.0)` (active-on-amber ink), `(0.69, 0.69, 0.69, 1.0)` (muted icon), and `(0.922, 0.341, 0.322, 1.0)` (recording dot).
  - **`src/tab_view.rs`** (2,763 lines): Hardcoded constants (`BG_CANVAS`, `BG_ROW_BAND`, `BG_HOVER`, `COL_ORANGE`, `COL_STRING`, `COL_BARLINE`, `COL_NOTE`, etc.) and **per-row `ImageSurface` caching** keyed on `RowSig`.
  - **`src/waveform.rs`** (451 lines): Hardcoded constants (`BG_COLOR`, `WAVE_PEAK`, `WAVE_RMS`, `AMBER`, `GREEN`, `RED`, `CYAN`) and **`ImageSurface` caching** keyed on `CacheSig`.
- **Existing test coupling (`src/ui/mod.rs:2594-2599`)**: Unit tests assert directly against `APP_CSS` substrings (e.g. `.loop-scene-dot.sc-on-{i} ` and `.song-pill-warn { background: rgba(234, 158, 36,`). These assertions should migrate to test the CSS generator across dark, light, and synthetic Omarchy palettes.

---

## 2. How Omarchy `4.6.3-1` Exposes & Switches Themes

Primary sources inspected directly on this machine: `/usr/bin/omarchy-theme-current`, `/usr/bin/omarchy-theme-set`, `/usr/bin/omarchy-theme-color`, `/usr/bin/omarchy-theme-set-gnome`, and `~/.local/state/omarchy/current/`.

### 2.1 Active Theme File Layout

```text
~/.local/state/omarchy/current/          # $XDG_STATE_HOME/omarchy/current/
├── background -> .../backgrounds/...    # symlink to current wallpaper
├── icons/                               # themed icon cache
├── icons.revision
├── theme/                               # replaced atomically on switch (rm -rf + mv)
│   ├── colors.toml                      # canonical palette & mode source
│   └── ...                              # rendered app configs (alacritty, shell.toml, etc.)
├── theme.generation                     # unique token: "<pid>-<EPOCHREALTIME digits>"
└── theme.name                           # slug, e.g. "lupine"
```

- On this machine (`Omarchy 4.6.3-1`), `~/.config/omarchy/current/` **does not exist**.
- User theme overlays/forks live in `~/.config/omarchy/themes/<slug>/`; stock themes live in `/usr/share/omarchy/themes/<slug>/` (24 stock themes: 19 dark, 5 light).

### 2.2 Canonical `colors.toml` Schema

`omarchy-theme-color` documents the authoritative resolution order for mode:
1. `mode` key (`"light"` or `"dark"`)
2. Legacy `theme_type` key
3. A `light.mode` marker file beside `colors.toml`
4. Background relative luminance auto-detection
5. Default `"dark"`

Key structural tokens present in `colors.toml` (all `#RRGGBB`):
- Surface ramp: `background`, `lighter_background`, `dark_background`, `darker_background`
- Text ramp: `bright_foreground`, `foreground`, `light_foreground`, `dark_foreground`, `muted`
- Interaction: `accent`, `selection`
- ANSI/accent slots: `red`, `yellow`, `orange`, `green`, `cyan`, `blue`, `magenta`, `brown`, plus `bright_*`

Minimal parsing requires only a ~30-line `key = "value"` TOML line parser in pure Rust (zero extra crates).

### 2.3 Atomic Swap Sequence (Watcher Pitfall!)

From `/usr/bin/omarchy-theme-set` lines 511–524:

```bash
rm -rf "$CURRENT_THEME_PATH"
mv "$NEXT_THEME_PATH" "$CURRENT_THEME_PATH"
APPLIED_THEME_GENERATION="$$-${EPOCHREALTIME//[!0-9]/}"
printf '%s\n' "$APPLIED_THEME_GENERATION" > "$THEME_GENERATION_PATH"
echo "$THEME_NAME" > "$CURRENT_THEME_NAME_PATH"
```

- **Do NOT** watch `~/.local/state/omarchy/current/theme/colors.toml` directly: `rm -rf` + `mv` swaps the directory inode, leaving a direct file monitor detached or silent.
- **DO** watch the parent directory `~/.local/state/omarchy/current/` using `gio::File::monitor_directory(...)` and react when `theme.generation`, `theme.name`, or `theme` receives `Created`/`Changed`/`MovedIn`/`AttributeChanged` events, debounced ~60–100 ms and deduplicated against the last seen `theme.generation` string.
- Note that `omarchy-hook theme-set <slug>` runs **later** (after parallel app retints complete). Watching `theme.generation` in `~/.local/state/omarchy/current/` updates Fretline **immediately** alongside the shell and terminals without requiring the user to install any hook script.

### 2.4 GNOME / Wayland Portal Integration

From `/usr/bin/omarchy-theme-set-gnome`:
- When `mode == "light"`, Omarchy sets:
  - `org.gnome.desktop.interface color-scheme` = `'prefer-light'`
  - `org.gnome.desktop.interface gtk-theme` = `'Adwaita'`
- Otherwise:
  - `org.gnome.desktop.interface color-scheme` = `'prefer-dark'`
  - `org.gnome.desktop.interface gtk-theme` = `'Adwaita-dark'`
- Live D-Bus check on this host:
  ```text
  gsettings get org.gnome.desktop.interface color-scheme -> 'prefer-light'
  org.freedesktop.portal.Settings.Read('org.freedesktop.appearance', 'color-scheme') -> uint32 2
  ```
- Per the [XDG Desktop Portal `org.freedesktop.appearance` specification](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html):
  - `0` = No preference
  - `1` = Prefer dark appearance
  - `2` = Prefer light appearance

This means non-Omarchy Linux desktops (GNOME, KDE, Sway) still get dark/light mode tracking automatically if Fretline falls back to `color-scheme` when `~/.local/state/omarchy/current/theme/colors.toml` is absent.

### 2.5 Stock Omarchy Theme Survey (24 Themes)

Empirical survey of `/usr/share/omarchy/themes/*/colors.toml` highlights why naive direct mapping fails:

| Theme | Mode | `background` | `foreground` | `accent` | `red` | Edge case |
|---|---|---|---|---|---|---|
| `lupine` (active on host) | `light` | `#fafafa` | `#212121` | `#3264eb` | `#c900c4` | `red` is magenta; `yellow`/`orange` are blue; `green` is purple |
| `hackerman` | `dark` | `#0B0C16` | `#ddf7ff` | `#82FB9C` | `#50f872` | `red` is neon green |
| `lumon` | `dark` | `#16242d` | `#d6e2ee` | `#8bc9eb` | `#4d86b0` | `red` is blue |
| `miasma` | `dark` | `#222222` | `#c2c2b0` | `#78824b` | `#685742` | `red` is brown |
| `vantablack` | `dark` | `#000000` | `#ffffff` | `#8d8d8d` | `#a4a4a4` | Pure black bg, greyscale accent & `red` |
| `white` | `light` | `#ffffff` | `#000000` | `#6e6e6e` | `#2a2a2a` | Pure white bg, greyscale accent & `red` |
| `kanagawa` | `dark` | `#1f1f28` | `#dcd7ba` | `#dcd7ba` | `#c34043` | `accent` equals `foreground` |
| `catppuccin-latte` | `light` | `#eff1f5` | `#4c4f69` | `#1e66f5` | `#d20f39` | Well-behaved light theme |
| `flexoki-light` | `light` | `#FFFCF0` | `#100F0F` | `#205EA6` | `#D14D41` | Warm paper light theme |
| `rose-pine` | `light` | `#faf4ed` | `#575279` | `#56949f` | `#b4637a` | Low-contrast muted light palette |
| `tokyo-night` | `dark` | `#1a1b26` | `#a9b1d6` | `#7aa2f7` | `#f7768e` | Well-behaved dark theme |
| `starship` | `dark` | `#1c1c1e` | `#f5f5f7` | `#ff9f0a` | `#ff5f4a` | Very close to current Fretline amber |

---

## 3. GTK4 APIs & Live Theme Reload

Verified against official GTK4 docs (`docs.gtk.org`):

- **`CssProvider` live reload**: Keep a single `CssProvider` registered on the default `gdk::Display` (priority `800` / `STYLE_PROVIDER_PRIORITY_APPLICATION` + user override as needed). Re-calling `load_from_data(&css)` on the same provider atomically replaces its rules and triggers style invalidation across all widgets without adding/removing providers.
  - *Version note*: `gtk_css_provider_load_from_string()` was added in **GTK 4.12** and deprecated `load_from_data()` in 4.12. Because `Cargo.toml` currently pins `gtk4 = { version = "0.11", features = ["v4_10"] }`, either keep `load_from_data()` (compatible with GTK 4.10+) or bump the feature flag to `v4_12` to switch to `load_from_string()`.
- **`GtkSettings:gtk-application-prefer-dark-theme`**: Note that `gtk-application-prefer-dark-theme` was deprecated in GTK 4.20 in favor of portal / `gtk-interface-color-scheme` standards. Since Fretline renders a custom undecorated window styled completely by its own `CssProvider`, it does **not** need to mutate `GtkSettings` at all — setting `ThemePalette` handles both GTK chrome and Cairo canvases directly. (For GTK native popovers/dialogs if used, following the system `color-scheme` portal is sufficient.)
- **Sharing tokens between CSS and Cairo (recommended pattern)**:
  - **Prefer a single Rust `ThemePalette` struct** (`Rc<RefCell<ThemePalette>>` or `thread_local!` / passed reference) as the single source of truth that:
    1. Renders the GTK CSS stylesheet via `palette.to_css()`.
    2. Supplies `(f64, f64, f64)` / `(f64, f64, f64, f64)` directly to `timeline.rs`, `tab_view.rs`, `waveform.rs`, and `icons.rs`.
  - Why not `Widget::color()` for everything? `Widget::color()` only returns a single foreground color per widget; canvases like `TabView` and `WaveformWidget` need 12+ distinct semantic colors (row band, barline, string, repeat dot, tuning label, hover wash, RMS, peak, playhead, beat divider) and render cached `ImageSurface`s offscreen where CSS lookups are awkward. Keeping `ThemePalette` in Rust guarantees 1:1 visual consistency between widgets and canvases.
- **Cache invalidation on theme switch**:
  - Add `theme_gen: u64` to `tab_view::RowSig` and `waveform::CacheSig`.
  - On theme reload: bump `theme_gen`, call `css.load_from_data(&palette.to_css())`, and `queue_draw()` on timeline, tab view, waveform, and icon drawing areas.

---

## 4. Color Science, Contrast, and Musical Semantics

### 4.1 WCAG 2.1 Contrast Targets

Per W3C WCAG 2.1 (`1.4.3 Contrast (Minimum)`, `1.4.11 Non-text Contrast`, and `Relative Luminance`):

- Relative luminance (sRGB):
  - Linearize each 8-bit channel normalized to `[0, 1]`: if `c <= 0.04045`, `c / 12.92`, else `((c + 0.055) / 1.055)^2.4`.
  - `L = 0.2126 * R + 0.7152 * G + 0.0722 * B`
- Contrast ratio: `(L_light + 0.05) / (L_dark + 0.05)` (range `1.0` to `21.0`).
- **Targets for Fretline (arm's-length instrument practice)**:
  - **Primary text / fret numbers / song title**: `>= 4.5:1` (WCAG AA; aim for `>= 7:1` on primary canvas notes since users read tabs while holding a guitar/bass).
  - **Secondary / muted text (bar numbers, tuning labels, timecodes)**: `>= 4.5:1` where legible; never drop below `3.0:1`.
  - **Non-text UI & graphical objects (active borders, Scene dots, Loop brackets, playhead, waveform RMS, icons)**: `>= 3.0:1` against their adjacent surface.
  - **Text/icon ink placed ON an accent or Scene dot**: pick `#141414` (dark ink) vs `#fafafa` (light ink) dynamically by whichever yields the higher contrast ratio against that exact fill color!

### 4.2 Surface Ramp Derivation (Preventing Flat or Inverted Ramps)

Because Omarchy themes vary wildly (`vantablack` `#000000` vs `miasma` `#222222` vs `white` `#ffffff` vs `rose-pine` `#faf4ed`), derive the 4–5 UI elevation levels deterministically in sRGB mix or HSL/luminance rather than trusting `dark_background`/`lighter_background` blindly:

- **Dark mode** (`bg` luminance `< 0.5`):
  - `canvas` = slightly darker than `bg` (or clamped `#0a0a0a` floor so `vantablack` remains readable against subtle row bands)
  - `bg_base` = `bg`
  - `surface` = mix(`bg`, `fg`, `0.06–0.08`)
  - `surface_raised` = mix(`bg`, `fg`, `0.11–0.14`)
  - `surface_hover` = mix(`bg`, `fg`, `0.17–0.20`)
  - `border` = mix(`bg`, `fg`, `0.14–0.22`)
- **Light mode** (`bg` luminance `>= 0.5`):
  - Invert visual elevation using subtle cool/warm tint steps: `canvas` = pure/near `bg`, `surface` = mix(`bg`, `fg`, `0.05–0.07`), `surface_raised` = mix(`bg`, `fg`, `0.09–0.12`), `surface_hover` = mix(`bg`, `fg`, `0.14–0.17`), `border` = mix(`bg`, `fg`, `0.16–0.24`).
  - For `white` (`#ffffff` bg / `#000000` fg), mixing with `fg` naturally produces clean `#f2f2f2` / `#e8e8e8` / `#dcdcdc` grays without collapsing!

### 4.3 Preserving Semantic Musical Colors

| Semantic Role | Follow Omarchy Theme? | Strategy |
|---|---|---|
| **Chrome / Window / Cards / Borders / Text** | **Yes** | Derived from `background`, `foreground`, `muted`, and `selection` |
| **Primary UI Accent** (active toggles, play highlight, active loop fill, progress highlight) | **Yes** (with contrast guard) | Use `accent` from `colors.toml` if its chroma and contrast against `bg` are acceptable; nudge lightness until `>= 3.0:1` against `surface`, and pick dark/light `on_accent` ink automatically |
| **Recording Red** (active rec dot, rec waveform, `route-warn`, delete hover) | **No — semantically locked** | Fixed red hue (~`#eb5752` in dark mode; deepened to ~`#c93834` in light mode for `>= 4.5:1` contrast) |
| **Route-OK / Ready Green** | **No — semantically locked** | Fixed green hue (~`#3dc775` in dark mode; deepened to ~`#1d8a4b` in light mode for `>= 4.5:1` contrast) |
| **Scene 1–16 Colors** (semaphore dots, timeline spans, loop chips) | **No — semantically locked** | Preserve the 16 distinct musical hues so muscle memory and visual recognition stay identical across themes; apply a **light-mode lightness/saturation pass** (darker, slightly richer tones) so Scene spans, borders, and chips stay `>= 3.0:1` legible against light backgrounds |
| **Tab Canvas & Playhead** | **Yes (adaptive)** | Light paper mode uses dark note ink (`#1a1a1a`–`#212121`), darker string/barline rules, and a dark-rimmed playhead/accent wash; dark mode retains the current dark studio palette |

---

## 5. Recommended Architecture & Phased Implementation

1. **Pure Rust `src/theme.rs` module** (zero new dependencies):
   - `ThemeMode` enum: `Dark` (built-in studio amber default), `Light` (built-in high-contrast light studio default), `System` (Omarchy `colors.toml` if present, else XDG portal `color-scheme` falling back to `Dark`/`Light`).
   - `ThemePalette` struct holding semantic RGB/RGBA tokens for UI chrome, text ramp, accent + `on_accent`, recording red, ok green, tab canvas, waveform, and 16 scene colors.
   - Pure helper functions: `parse_colors_toml`, `relative_luminance`, `contrast_ratio`, `pick_on_color`, `ensure_contrast`, `derive_palette`.
   - Unit tests verifying WCAG contrast floors across **built-in Dark**, **built-in Light**, and synthetic fixtures matching the hardest real Omarchy themes (`lupine`, `vantablack`, `white`, `hackerman`, `kanagawa`, `rose-pine`, `tokyo-night`).
2. **CSS generator in `src/ui/css.rs`**:
   - Replace static `APP_CSS` with `pub(super) fn build_app_css(p: &ThemePalette) -> String`.
   - Keep existing `APP_CSS` tests by asserting against `build_app_css(&ThemePalette::dark())` plus new light/accent assertions.
3. **Cairo integration**:
   - Pass `&ThemePalette` (or read from shared `Rc<RefCell<ThemePalette>>` / `theme_gen: u64`) in `timeline.rs`, `tab_view.rs`, `waveform.rs`, and `icons.rs`.
   - Add `theme_gen: u64` to `tab_view::RowSig` and `waveform::CacheSig` so cached `ImageSurface`s repaint cleanly on live switch.
4. **Live Omarchy watcher**:
   - `gio::File::monitor_directory` on `$XDG_STATE_HOME/omarchy/current/` (with `theme.generation` deduplication + ~80 ms `glib::timeout_add_local_once` debounce).
   - Optional preference persisted in `prefs.rs`: `theme_mode: "system" | "dark" | "light"` (default `"system"` or `"dark"` depending on UX choice).

---

## Primary Sources

- Local Omarchy `4.6.3-1` scripts:
  - `/usr/bin/omarchy-theme-current`
  - `/usr/bin/omarchy-theme-set` (especially atomic swap at lines 511–524)
  - `/usr/bin/omarchy-theme-color`
  - `/usr/bin/omarchy-theme-set-gnome`
  - `/usr/share/omarchy/themes/*/colors.toml` (24 stock themes surveyed)
  - `~/.local/state/omarchy/current/` (live host state; `lupine` active)
- GTK4 Documentation (`docs.gtk.org`):
  - `GtkCssProvider::load_from_data` (deprecated 4.12) vs `load_from_string` (added 4.12)
  - `GtkSettings:gtk-application-prefer-dark-theme` (deprecated 4.20)
  - `gtk_style_context_add_provider_for_display`
- XDG Desktop Portal Specification:
  - `org.freedesktop.portal.Settings` / `org.freedesktop.appearance.color-scheme` (`0` = no preference, `1` = prefer dark, `2` = prefer light): <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html>
- W3C WCAG 2.1 Specifications:
  - Relative Luminance: <https://www.w3.org/TR/WCAG21/#dfn-relative-luminance>
  - Success Criterion 1.4.3 Contrast (Minimum): <https://www.w3.org/TR/WCAG21/#contrast-minimum>
  - Success Criterion 1.4.11 Non-text Contrast: <https://www.w3.org/TR/WCAG21/#non-text-contrast>
- Fretline source files inspected:
  - `Cargo.toml`
  - `src/ui/run.rs` (lines 1–45)
  - `src/ui/css.rs` (lines 1–180, 717 lines total)
  - `src/ui/mod.rs` (lines 155–210, 2594–2599)
  - `src/ui/timeline.rs` (all 184 lines)
  - `src/icons.rs` (lines 1–50, color scan across 860 lines)
  - `src/tab_view.rs` (lines 1–100, `RowSig` cache)
  - `src/waveform.rs` (lines 1–80, `CacheSig` cache)
