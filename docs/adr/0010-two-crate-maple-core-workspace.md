# Two-Crate `maple-core` Workspace

Maple splits its codebase into a 2-crate Cargo workspace with the root `maple` GTK4 binary package and a single `maple-core` library member (`crates/maple-core`). All 46 non-GTK engine, audio, tab, persistence, and pure-domain modules move into `maple-core` with zero `gtk4` or `pangocairo` dependencies, while `src/main.rs`, `src/icons.rs`, `src/tab_view.rs`, `src/waveform.rs`, and `src/ui/` remain in the root `maple` crate. The theme CSS builder in `maple-core` accepts component CSS as an argument so the root crate composes `:root` tokens with `COMPONENT_CSS` without any backward dependency.

## Considered Options

- **Virtual workspace (`crates/maple` + `crates/maple-core`)**: Rejected because moving `src/ui/` and the root binary would churn UI design-system guardrail paths, capture harnesses, pre-commit hooks, docs, and packaging scripts for no compile-speed benefit.
- **3+ crate split (`maple-domain`, `maple-audio`, `maple-tabs`, `maple`)**: Rejected for now because splitting further multiplies Cargo manifests, cross-crate visibility boilerplate, and guardrail path rules before measuring whether the 2-crate split already meets inner-loop targets.
- **Staying a single crate**: Rejected because every edit to pure domain or engine code forced relinking GTK4/PangoCairo and required a display server or `xvfb-run` to run unit tests.

## Consequences

- `maple-core`'s manifest enforces at compile time that none of its 46 modules can depend on `gtk4` or `pangocairo`.
- Targeted `-p maple-core` checks and tests via `./scripts/check` run completely headless with display environment variables unset and no `xvfb-run`, while default invocations (no `-p`) and CI jobs pass `--workspace` so both crates are always verified.
- Phase 1 `[profile.dev]`, `[profile.test]`, and `[profile.release]` settings stay at the workspace root, and `scripts/windows/build.ps1` continues packaging `target\release\maple.exe` unchanged.
- Static guardrails discover workspace member crates and map path-keyed entries (`PURE_DOMAIN_MODULES`, `DETACHED_SPAWN_FILES` for `hypr.rs`, and `PERMANENT_DISALLOWED_FILES` for `theme.rs`) to `crates/maple-core/src/...` with zero rule weakening.
- `maple_core::theme::build_app_css(palette, component_css)` eliminates the single theme-to-UI back-edge while preserving byte-identical rendered CSS composed in `src/ui/css.rs`.
