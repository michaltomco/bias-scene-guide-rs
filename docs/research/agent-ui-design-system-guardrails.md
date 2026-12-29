# Constraining Coding Agents to a Visual Design System in GTK4/Rust

**Written:** 2026-12-29  
**Ticket:** Wayfinder research `#133` (`https://github.com/michaltomco/fretline/issues/133`)  
**Repository:** `michaltomco/fretline`  
**Branch:** `research/agent-ui-design-system-guardrails`

---

## Executive Summary

Fretline's UI currently spans 20 Rust files under `src/ui/` plus a 717-line `src/ui/css.rs` stylesheet containing **507** raw hex color literals, **0** `@define-color` definitions, **0** CSS custom properties (`--*`), **717** `add_css_class(` call sites, **191** `Button::with_label(` call sites, and **75** `set_tooltip_text(` call sites. Because there is no typed component kit, token layer, or visual-verification check, coding agents fall back to copying ad-hoc widgets, inventing one-off CSS classes, and hardcoding hex values and mixed Unicode glyphs (`×`, `✕`, `−`, `✎`, `🔔`, `|◀`, `▶|`, `■`).

The highest-leverage stack for keeping LLM coding agents faithful to a visual design system in GTK4/Rust is **four layered mechanisms**:

1. **Standard CSS custom properties (`:root { --token: ...; }`) or `@define-color` depending on the minimum supported GTK4 runtime** — resolving the critical version split between `Cargo.toml` (`gtk4 = { version = "0.11", features = ["v4_10"] }`, locked at `0.11.5`) and the local runtime (`gtk4 4.24.2`).
2. **A small typed Rust UI kit (`src/ui/kit.rs`)** that makes compliant controls (typed button variants, icon enum, badge/pill, section header, status text, tooltip helper) the *shortest* call site — paired with `clippy.toml` `disallowed-methods` nudging agents away from raw constructors where appropriate.
3. **Mechanical static guardrails + GTK unit tests** inside `scripts/check-guardrails` and `cargo test` (CSS `parsing-error` validation, raw hex/color bans outside the token block, CSS class allowlist/cross-reference check, banned Unicode UI glyphs), keeping `AGENTS.md` / `CODING_STANDARDS.md` strictly for judgement-only rules.
4. **A deterministic local visual-verification loop** using `gtk4::WidgetPaintable` + `gsk4::Renderer::render_texture` + `gdk4::Texture::save_to_png` for fast widget-level snapshots, complemented by `hyprctl` + `grim` (already installed) or headless `cage`/`labwc` + `WLR_BACKENDS=headless` + `grim` for full-window captures.

---

## Verified Baseline Measurements

| Metric | Value | Source |
| --- | --- | --- |
| `gtk4` / `gdk4` / `gsk4` crates | `0.11.5` (`features = ["v4_10"]`) | `Cargo.toml`, `Cargo.lock` |
| Installed system GTK4 runtime | `4.24.2` | `pkg-config --modversion gtk4` |
| `pangocairo` crate | `0.22.9` | `Cargo.lock` |
| `src/ui/css.rs` size | `717` lines | `wc -l src/ui/css.rs` |
| Hex color literals in `src/ui/css.rs` | `507` | `rg -c '#[0-9a-fA-F]{3,8}\b' src/ui/css.rs` |
| `@define-color` or `--*` tokens in `src/ui/css.rs` | `0` | `rg -n '@define-color\|--[a-z]' src/ui/css.rs` |
| `add_css_class(` calls in `src/ui/` | `717` | `rg -o 'add_css_class\(' src/ui/ \| wc -l` |
| `Button::with_label(` calls in `src/ui/` | `191` | `rg -o 'Button::with_label\(' src/ui/ \| wc -l` |
| `set_tooltip_text(` calls in `src/ui/` | `75` | `rg -o 'set_tooltip_text\(' src/ui/ \| wc -l` |
| `clippy.toml` / `.clippy.toml` | none | repo root check |
| Local capture tools installed | `grim`, `broadwayd`, `gtk4-broadwayd`, `hyprctl` | `which` check |
| Headless compositors installed | none (`cage`, `labwc`, `weston` absent) | `which` check |
| Existing guardrail harness | `scripts/check-guardrails` (Python AST/regex checks, doc pointers, Clippy allow justifications, `PR_SET_PDEATHSIG`) + `scripts/test-guardrails` | `scripts/check`, `scripts/check-guardrails` |

Sample Unicode drift observed directly in `src/ui/`:
- Close/delete actions mix `"×"` (`tabs_drawer.rs:357`, `songs_dialog.rs:315`, `routines.rs:1667`) and `"✕"` (`tabs_drawer.rs:703`).
- Transport/routine actions use raw Unicode glyphs: `"|◀"`, `"⏸"`, `"⇥"`, `"⟳"`, `"▶|"`, `"■"`, `"🔔"` (`routines.rs:1242–1897`), `"✎"` (`songs_dialog.rs:229`), `"↑"`/`"↓"` (`songs_dialog.rs:934,954`), `"−"` (`tabs_drawer.rs:921`).

---

## 1. GTK4 CSS Architecture & Token Layering

### Critical Version Split: `v4_10` Compile Gate vs. `4.16+` CSS Parser

In `gtk4-rs`, Cargo feature flags (`v4_10`) only gate **Rust API bindings** at compile time. CSS parsing happens at **runtime** inside the installed `libgtk-4` library:

- **GTK 4.10–4.14** does **not** support CSS custom properties (`--prop` / `var()`). It only supports GTK's legacy `@define-color` and `@name` references plus GTK color expressions (`mix()`, `alpha()`, `shade()`).
- **GTK 4.16+** introduces standard CSS Custom Properties for Cascading Variables (`:root { --prop: value; }`, `var(--prop, fallback)`) and standard CSS `color-mix()` / relative colors (`rgb(from ...)` / `hsl(from ...)`). Official GTK4 documentation explicitly marks `@define-color`, `mix()`, `alpha()`, and `shade()` as **deprecated** in favor of standard CSS variables and color functions in preparation for GTK 5.
  - Sources:
    - GTK4 CSS Overview / Properties: <https://docs.gtk.org/gtk4/css-overview.html>, <https://docs.gtk.org/gtk4/css-properties.html>
    - GTK4 migration/deprecation guidance for `@define-color` and legacy color functions: <https://docs.gtk.org/gtk4/migrating-4to5.html> (see CSS notes on `:root`, `var()`, `color-mix()`)

**Implication for Fretline:**
- On this machine (`libgtk-4 4.24.2`), `:root { --token: ...; }` + `var(--token)` + `color-mix()` work natively today.
- Because `Cargo.toml` currently declares `features = ["v4_10"]`, choose one explicit contract before refactoring `src/ui/css.rs`:
  - **Option A (Recommended if targeting Omarchy / Arch / modern distros ≥ GTK 4.16):** Document `GTK >= 4.16` as the minimum runtime (and bump the feature gate only when a Rust API from 4.16 is needed). Use standard `:root` custom properties and `color-mix()`. This avoids building on deprecated GTK syntax and lets agents transfer standard web CSS intuition cleanly.
  - **Option B (Strict GTK 4.10 runtime compatibility):** Use `@define-color` and `alpha()`/`mix()` in a single `tokens.css` header block. Accept the deprecation warning when targeting GTK 5 later.

### Semantic Two-Tier Token Layering

Align token names with the **W3C Design Tokens Community Group (DTCG) Format Module 2025.10** mental model (`primitive -> semantic -> component`), even if kept directly in CSS rather than JSON-generated:

- Source: W3C DTCG 2025.10 stable release (published October 28, 2025): <https://www.designtokens.org/TR/2025.10/>

```css
/* Tier 1: Primitives (raw palette, spacing, radii — ONLY place hex/px scales live) */
:root {
  --neutral-950: #141414;
  --neutral-900: #191919;
  --neutral-850: #1e1e1e;
  --neutral-800: #222222;
  --neutral-700: #2c2c2c;
  --neutral-600: #383838;
  --neutral-400: #888888;
  --neutral-300: #b0b0b0;
  --neutral-100: #efefef;

  --amber-500: #ea9e24;
  --amber-400: #f0ab3a;
  --red-500: #eb5752;
  --green-500: #3dc775;

  --radius-sm: 4px;
  --radius-md: 6px;
  --radius-lg: 8px;
  --radius-pill: 99px;

  --space-1: 4px;
  --space-2: 8px;
  --space-3: 12px;
}

/* Tier 2: Semantic tokens (what components actually reference) */
:root {
  --bg-window: var(--neutral-900);
  --bg-surface: var(--neutral-800);
  --bg-elevated: var(--neutral-850);
  --bg-control: var(--neutral-700);
  --bg-control-hover: var(--neutral-600);

  --fg-primary: var(--neutral-100);
  --fg-secondary: var(--neutral-300);
  --fg-muted: var(--neutral-400);
  --fg-on-accent: var(--neutral-950);

  --accent: var(--amber-500);
  --accent-hover: var(--amber-400);
  --danger: var(--red-500);
  --success: var(--green-500);
}
```

### Consolidating One-Off Classes

Looking at `src/ui/css.rs` lines 1–250, many rules duplicate the exact same dark button pill (`background: #2c2c2c; color: #b0b0b0; border-radius: 8px; min-height: 30px;`) under feature-specific names (`.bias-btn`, `.play-btn`, `.step-btn`, `.edit-btn`, `.loop-btn`, `.tabs-btn`, `.rec-btn`, `.app-settings-btn`).

For an LLM coding agent, **fewer composable classes beat 100 feature-prefixed clones**:
- Shared primitive classes: `.ui-btn`, `.ui-btn.icon`, `.ui-btn.primary`, `.ui-btn.danger`, `.ui-btn.active`, `.ui-btn.compact`, `.ui-pill`, `.ui-card`, `.ui-drawer`, `.ui-sep`, `.ui-muted`, `.ui-mono`.
- Reserve feature-prefixed classes (e.g., `.scene-dot-btn`, `.sc-on-1..16`) strictly for genuinely unique visuals (like the 16-color Scene palette).
- Use CSS `color-mix(in srgb, var(--danger) 16%, transparent)` (GTK 4.16+) instead of hand-typed `rgba(235, 87, 82, 0.16)` duplicates that drift out of sync with `--danger`.

---

## 2. Typed Rust UI Kit & Builder Primitives

Prompting agents with "please use our CSS classes and consistent icons" fails reliably across long sessions because raw GTK constructors (`Button::with_label("×")`) are always shorter and present in training data. The most reliable fix is making the **compliant path the shortest path** in Rust.

### Concrete `src/ui/kit.rs` Primitives

Keep the module small and shallow (avoid an over-abstracted widget framework):

```rust
/// Closed set of UI icon glyphs / symbolic icon names — eliminates mixed ×/✕/✎ drift.
#[derive(Clone, Copy, Debug)]
pub enum UiIcon {
    Close,
    Delete,
    Edit,
    MoveUp,
    MoveDown,
    Plus,
    Minus,
    Play,
    Pause,
    Stop,
    Prev,
    Next,
    Loop,
    Settings,
}

/// Visual role mapped exclusively to canonical CSS classes in css.rs.
#[derive(Clone, Copy, Debug)]
pub enum ButtonVariant {
    Secondary,
    Primary,
    Ghost,
    Danger,
    ToggleActive,
}

pub fn icon_btn(icon: UiIcon, tooltip: &str, variant: ButtonVariant) -> gtk4::Button { ... }
pub fn action_btn(label: &str, tooltip: Option<&str>, variant: ButtonVariant) -> gtk4::Button { ... }
pub fn pill_label(text: &str, tone: Tone) -> gtk4::Label { ... }
pub fn section_header(text: &str) -> gtk4::Label { ... }
pub fn drawer_frame(orientation: gtk4::Orientation, spacing: i32) -> gtk4::Box { ... }
```

Why this works specifically for LLM coding agents:
1. **No raw class strings at call sites**: `ButtonVariant::Danger` maps to `.ui-btn.danger` inside `kit.rs`. An agent cannot accidentally invent `.delete-btn-alt`.
2. **Closed icon vocabulary**: `UiIcon::Close` vs `UiIcon::Delete` stops the `×` vs `✕` split and makes switching from Unicode text to bundled SVG symbolic icons (`gtk4::Image::from_icon_name(...)`) a single-file change later.
3. **Required tooltip parameter on icon buttons**: Making `tooltip: &str` non-optional in `icon_btn(...)` eliminates unlabeled icon-only buttons mechanically via the Rust compiler.
4. **Canonical copy hints in doc comments**: Short `///` doc comments on `kit.rs` functions are directly in context when an agent reads the API signature.

### Enforcing Adoption with `clippy.toml`

Clippy natively supports `disallowed-methods` and `disallowed-types` in `clippy.toml` with custom `reason` and `replacement` strings printed straight into `cargo clippy -- -D warnings` (already part of `scripts/check`!).

- Source: Rust Clippy configuration & lint docs: <https://doc.rust-lang.org/clippy/lint_configuration.html#disallowed-methods>, <https://rust-lang.github.io/rust-clippy/master/index.html#disallowed_methods>

Example `clippy.toml` (roll out incrementally after introducing `src/ui/kit.rs`):

```toml
disallowed-methods = [
  { path = "gtk4::Button::with_label", reason = "Use crate::ui::kit::action_btn or icon_btn to enforce design-system styling and tooltip wiring", replacement = "crate::ui::kit::action_btn" },
  { path = "gtk4::Widget::add_css_class", reason = "Prefer crate::ui::kit helpers or registered UiClass constants", replacement = "crate::ui::kit::add_class" },
]
```

*Caveat:* In `gtk4-rs`, `WidgetExt::add_css_class` lives on the trait path `gtk4::prelude::WidgetExt::add_css_class` (verify the exact resolved path with a quick `cargo clippy` test when enabling). Use module-level `#[allow(clippy::disallowed_methods)]` with a justification comment **only** inside `src/ui/kit.rs` (which matches Fretline's existing `check_outer_clippy_allows` rule in `scripts/check-guardrails`!).

---

## 3. Mechanical Static Guardrails vs. Agent-Facing Rules

Because Fretline already runs `./scripts/check-guardrails`, `cargo clippy --all-targets -- -D warnings`, `./scripts/test-guardrails`, and `cargo test` inside `./scripts/check`, every mechanical design-system rule should be pushed down into automated checks so `AGENTS.md` and `CODING_STANDARDS.md` stay tiny and high-signal.

| Rule / Failure Mode | Enforcement Layer | How | Notes |
| --- | --- | --- | --- |
| CSS syntax errors / unknown properties | **GTK unit test** (`cargo test`) | Instantiate `gtk4::CssProvider`, connect `parsing-error` signal, call `load_from_data(APP_CSS)`, assert zero errors. | `parsing-error` is non-fatal at runtime and can be deferred; test must assert the error collector is empty after loading. Source: <https://docs.gtk.org/gtk4/signal.CssProvider.parsing-error.html> |
| Raw hex / `rgba(` literals outside token block | **Static check** (`scripts/check-guardrails`) | Strip the `:root { ... }` (or `@define-color`) token section of `src/ui/css.rs` and fail on `#[0-9a-fA-F]{3,8}\b` or `\brgba?\(`. | Eliminates the 507 raw hex occurrences from creeping back once migrated. |
| Rogue / orphaned CSS classes | **Static check** (`scripts/check-guardrails`) | Parse `.class-name` selectors from `src/ui/css.rs` and compare against string literals passed to `add_css_class("...")` / `remove_css_class("...")` in `src/ui/`. Fail on unknown classes (not defined in `css.rs`) and flag dead selectors (with an allowlist for dynamic formats like `sc-on-{}`). | High signal: catches typos and one-off invented classes immediately. |
| Mixed Unicode glyphs in UI button labels | **Static check** (`scripts/check-guardrails`) | Flag non-ASCII symbol codepoints inside `Button::with_label("...")` / `action_btn("...")` outside `src/ui/kit.rs`. | Prevents new `×`/`✕`/`✎`/`🔔` drift. |
| Raw widget constructors bypassing kit | **Clippy** (`clippy.toml` `disallowed-methods`) | Ban `gtk4::Button::with_label` (and optionally `ToggleButton::with_label`) outside `src/ui/kit.rs`. | Compiler-verified path resolution; prints the `replacement` directly to the agent. |
| Toolbar dropdown edge alignment | **Unit test** (`src/toolbar_dropdowns.rs`) + **short rule** (`AGENTS.md`) | Already enforced by `src/toolbar_dropdowns.rs` inventory tests and documented in `AGENTS.md`. | Good model to copy for other structural UI invariants. |
| Visual hierarchy, spacing rhythm, glossary copy quality, empty states | **Review-only** (`CODING_STANDARDS.md`) | Concise bullets (already rule #4 for glossary-aligned strings). | Cannot be reliably checked by regex; verify via visual capture + code review. |

### Keeping Agent-Facing Rules Concise

Follow the separation already established in Fretline (`AGENTS.md` + `CODING_STANDARDS.md`):
- Put **only** non-obvious, un-lintable rules and pointers to the authoritative files in `AGENTS.md` (e.g., *"Construct UI controls via `src/ui/kit.rs`; semantic CSS tokens live in `src/ui/css.rs`."*).
- Never duplicate a 50-line list of hex codes or CSS class names inside `AGENTS.md` — agents drift from prose lists, and stale prose actively misleads them. Point them at the single source of truth (`src/ui/css.rs` and `src/ui/kit.rs`) and let `./scripts/check` reject violations.

---

## 4. Local Wayland/GTK4 Screenshot-Capture & Visual-Verification Loops

Agents cannot judge alignment, clipping, contrast, or overflow from Rust source alone. Fretline has two complementary capture tiers:

### Tier 1: Fast In-Process Widget Snapshots (`WidgetPaintable` + `GskRenderer` + `save_to_png`)

Best for **deterministic unit/visual checks of individual drawers, rows, and `kit.rs` components** with zero compositor window-management noise:

1. Construct the widget inside a `gtk4::Window` (or realize it on a display — `xvfb-run -a` or active Wayland session).
2. Obtain the root `GskRenderNode` via `gtk4::WidgetPaintable::new(Some(&widget))` + `gtk4::Snapshot::new()` -> `paintable.snapshot(&snapshot, w, h)` -> `snapshot.to_node()`, **or** snapshot through the widget's native renderer.
3. Render the node to a `gdk4::Texture` via `gsk4::Renderer::render_texture(root_node, viewport)`.
4. Save to PNG with `texture.save_to_png(path)`.

Primary sources:
- `Gtk.WidgetPaintable`: <https://docs.gtk.org/gtk4/class.WidgetPaintable.html>
- `Gtk.Snapshot`: <https://docs.gtk.org/gtk4/class.Snapshot.html>
- `Gsk.Renderer::render_texture`: <https://docs.gtk.org/gsk4/method.Renderer.render_texture.html>
- `Gdk.Texture::save_to_png` (synchronous, explicitly intended for testing/debugging): <https://docs.gtk.org/gdk4/method.Texture.save_to_png.html>

*Practical caveats:*
- Requires a realized display (`DISPLAY` via `xvfb-run -a` or `WAYLAND_DISPLAY`).
- If using `GskCairoRenderer` / software rendering inside `xvfb-run`, fonts and subpixel AA may differ slightly from GPU-accelerated Wayland, so use it for layout/clipping/token checks rather than brittle byte-exact pixel diffs.
- Run as an opt-in snapshot binary or `#[ignore]`d test (e.g. `cargo test -- --ignored ui_snapshot`) so normal `./scripts/check` stays fast.

### Tier 2: Full-Window Compositor Capture (What Works Right Now vs. Headless Option)

| Approach | Installed Locally? | Pros | Cons |
| --- | --- | --- | --- |
| **Hyprland (`hyprctl` + `grim`)** | **Yes** (`/usr/bin/hyprctl`, `/usr/bin/grim`) | Zero new packages; exact real-world rendering, fonts, scaling, and focus styling. | Requires active Wayland desktop session; captures a live workspace window region (query geometry via `hyprctl clients -j`, pass `-g "X,Y WxH"` to `grim`). |
| **Headless wlroots (`cage` or `labwc` + `grim`)** | No (install `cage` or `labwc` on Arch) | Truly isolated off-screen capture (`WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman`); doesn't disturb user's active Hyprland session; works in CI. | Needs `cage` (single-window kiosk compositor) or `labwc` (stacking compositor) plus `wlr-randr` if setting custom virtual output size. |
| **Broadway (`gtk4-broadwayd` + `GDK_BACKEND=broadway`)** | **Yes** (`/usr/bin/gtk4-broadwayd`) | Built into GTK4; renders to HTML5/WebSockets on `http://127.0.0.1:8085` (for `:5`). | Adds browser automation overhead (Playwright/Chromium) and Broadway rendering differs slightly from native Wayland/GSK GL; poor first choice when `grim` is already installed. |

Primary sources:
- GTK4 Broadway backend & `gtk4-broadwayd`: <https://docs.gtk.org/gtk4/broadway.html>, <https://docs.gtk.org/gtk4/running.html>
- `grim` (`wlr-screencopy-unstable-v1`): <https://sr.ht/~emersion/grim/>
- `cage` Wayland kiosk compositor: <https://github.com/cage-kiosk/cage>
- `labwc` stacking Wayland compositor: <https://github.com/labwc/labwc>

### Recommended Agent Visual-Verification Loop

1. Run fast static checks first (`./scripts/check-guardrails` + `cargo clippy --all-targets -- -D warnings`).
2. For UI changes, capture a PNG via Tier 1 (component snapshot) or Tier 2 (`grim -g <geometry> out.png` on Hyprland, or headless `cage` if installed).
3. Inspect the PNG directly with the agent's image-reading tool to check clipping, contrast, alignment, and leftover hardcoded colors/icons before finishing.

---

## Recommended Adoption Order for Fretline

1. **Decide runtime GTK floor** (`4.16+` for standard `:root` + `var()` + `color-mix()` vs. strict `4.10` for `@define-color`).
2. **Add CSS `parsing-error` unit test** (15 lines, zero refactoring required) so broken CSS can never slip past `cargo test`.
3. **Introduce token block + shared primitive classes in `src/ui/css.rs`** and add the raw-hex guardrail in `scripts/check-guardrails` scoped to newly migrated sections (or full file once migrated).
4. **Create minimal `src/ui/kit.rs`** (`UiIcon`, `ButtonVariant`, `icon_btn`, `action_btn`, `pill_label`, `section_header`), then add `clippy.toml` `disallowed-methods` for `Button::with_label` once migration is done (or incrementally per module).
5. **Add CSS class cross-reference check** to `scripts/check-guardrails` to catch orphaned or hallucinated class names.
6. **Add a tiny `ui_snapshot` helper/command** using `WidgetPaintable` + `save_to_png` (and optionally a `scripts/capture-ui` wrapper using `hyprctl` + `grim` or headless `cage`).
