# Silent Studio Strip UI design system and compiler-enforced agent guardrails

Fretline's pure-GTK4 UI accumulated 367 ad-hoc CSS classes, 856 raw hex literals, 272 Unicode UI glyphs, 57 noisy instant tooltips, 5 legacy blue `CheckButton`s, and inconsistent drawer chrome across 20 `src/ui/` modules — giving future coding agents inconsistent patterns to imitate. We therefore lock the **Silent Studio Strip** design system (Dark, Light, and live Omarchy-synced themes) on a **GTK >= 4.16** runtime floor using `:root` CSS custom properties + `color-mix()`, a single Rust `ThemePalette` + opaque `ThemeColor` driving CSS and all 9 Cairo canvases, a typed `src/ui/kit/` enforced via `clippy.toml` `disallowed-methods` and `scripts/check-guardrails` (rolled out from Ticket 1 via a shrinking `LEGACY_UI_EXEMPTIONS` + `src/ui/legacy_css.rs` ratchet), and two-tier local PNG verification (`WidgetPaintable` + headless `sway`/`grim`).

## Considered Options

- **Keep strict GTK 4.10 `@define-color` + prose-only style guidelines**: Rejected because `@define-color`/`mix()`/`alpha()` are deprecated toward GTK 5 and prose rules alone fail to stop coding agents from inventing classes, raw hex colors, or verbose labels.
- **Adopt `libadwaita` or migrate off pure GTK4**: Rejected as out of scope; Fretline's custom Cairo silhouettes, PangoCairo **Tab Timeline**, and compact pro-audio chrome are cleanly served by pure `gtk4`.
- **Big-bang rewrite without a ratchet**: Rejected as too risky across 25k LOC of `src/ui/`; quarantining legacy CSS in `src/ui/legacy_css.rs` and shrinking `LEGACY_UI_EXEMPTIONS` per migrated surface activates full enforcement on Day 1 without blocking incremental PRs.

## Consequences

- Runtime requires GTK >= 4.16 (`Cargo.toml` stays at `v4_10` until newer Rust bindings are needed); `src/theme.rs` is the sole color source and syncs live with Omarchy via parent-dir watch on `$XDG_STATE_HOME/omarchy/current/` (`theme.generation`, `80 ms` debounce).
- `src/ui/css.rs` has zero raw colors and 1:1 `cargo test` parity with `UiClass`/`UiState`/`scene-1..16`; `clippy.toml` + `scripts/check-guardrails` block raw buttons, `CheckButton`/`Switch`, native tooltips, raw CSS/markup, stock icons, Unicode UI glyphs, and raw Cairo colors outside `src/ui/kit/` and `src/theme.rs`.
- Agents must stop and ask before amending any Design System enum, CSS selector, or guardrail, and verify UI edits locally via `./scripts/capture-ui` without committing golden PNGs.
