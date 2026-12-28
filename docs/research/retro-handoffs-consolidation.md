# Consolidation and Verification of Six Cross-Ticket Retrospective Handoffs

**Written:** 2026-12-27  
**Ticket:** Wayfinder research `#49` (`https://github.com/michaltomco/bias-scene-guide-rs/issues/49`)  
**Repository snapshot:** `michaltomco/bias-scene-guide-rs` at `main` SHA `d6ded71` (`origin/main` at `9330ad1`, `main` ahead 10 / behind 0)  
**Source handoffs analyzed (6):**

| Spec | Handoff file | Written | Spec status (live `gh`) |
| --- | --- | --- | --- |
| `#1` | `/tmp/handoff-bias-scene-guide-rs-spec-1-retro-2026-12-27.md` | 2026-12-27 17:37 +01:00 | `OPEN` (sub-issues `#2`–`#7` `CLOSED`) |
| `#17` | `/tmp/handoff-bias-scene-guide-rs-spec-17-retro-2026-12-27.md` | 2026-12-27 17:33 +01:00 | `CLOSED` (sub-issues `#18`–`#22` `CLOSED`) |
| `#30` | `/tmp/handoff-bias-scene-guide-spec30-retro-2026-12-27.md` | 2026-12-27 17:11 | `CLOSED` (sub-issues `#31`–`#34` `CLOSED`) |
| `#35` | `/tmp/handoff-bias-scene-guide-rs-spec-35.md` | 2026-12-27 17:15 +01:00 | `CLOSED` (sub-issues `#37`–`#38` `CLOSED`) |
| `#36` | `/tmp/handoff-bias-scene-guide-rs-spec36-retro-20261227.md` | 2026-12-27 17:12:41 +01:00 | `CLOSED` (sub-issues `#39`–`#41` `CLOSED`) |
| `#42` | `/tmp/handoff-spec-42-retro-2026-12-27.md` | 2026-12-27 17:32 CET | `CLOSED` (sub-issues `#43`–`#44` `CLOSED`) |

All claims below were re-verified against primary sources inside an isolated sibling worktree off `main` (`d6ded71`), live `git`/`gh` state, and the local environment.

---

## Verified Baseline Measurements (`d6ded71`)

- **Check pipeline**:
  - `scripts/check` (lines 1–5): runs `RUSTFLAGS="-D warnings" cargo check --all-targets` and `cargo test`. Does **not** run `clippy`, `rustfmt`, Python checks, or grep bans.
  - `.githooks/pre-push` (lines 1–3): `exec "$(git rev-parse --show-toplevel)/scripts/check"`. `core.hooksPath` is set to `.githooks`.
  - `.github/workflows/ci.yml` (lines 1–24): installs `libgtk-4-dev`, `libpango1.0-dev`, `libcairo2-dev`, `pkg-config`, `xvfb`; uses `Swatinem/rust-cache@v2`; runs `xvfb-run -a ./scripts/check`.
- **Lint & formatting**:
  - `cargo clippy --all-targets`: **180** warnings on bin target (`156` auto-fixable), **183** on bin test target (`180` duplicates, `3` test-only auto-fixable); `185` total lines starting with `warning:` (includes the 2 summary lines).
  - `clippy::let_underscore_must_use`: **0** warnings on `d6ded71`.
  - `cargo fmt -- --check`: **577** `Diff in` entries.
- **Test suite timing** (unoptimized debug binary):
  - Full suite (`157 passed; 0 failed; 0 ignored`): **11.02s** test execution (`46.163s` wall including cold build in a fresh worktree).
  - Skipping `test_real_*` (`154 passed; 0 failed; 0 ignored; 3 filtered out`): **3.01s** (`3.100s` wall warm). *(Note: Specs `#17` and `#42` estimated `<1s` / `~1s` without local fixtures; actual measured remainder on `d6ded71` is `3.01s`.)*
  - Individual local-fixture tests (none have `#[ignore]`; all silently no-op when files are absent):
    - `src/metronome.rs:1681` `test_real_drums_sync`: **10.60s** (`~/Documents/BIAS-FX2/songs/{my-medicine,schism}/drums.flac` + `my-medicine/tab.gp5`)
    - `src/rec_audio.rs:1072` `test_real_flac_window_decode`: **0.92s** (`~/Documents/BIAS-FX2/songs/my-medicine/full.flac`)
    - `src/main.rs:180` `test_real_pneuma_gp5_and_gp`: **0.01s** (`~/Downloads/Tool - Pneuma.gp5`, `~/Documents/BIAS-FX2/songs/pneuma/tab.gp`, `my-medicine/tab.gp5`)
- **Codebase & steering files**:
  - `src/*.rs` total: **39,462** LOC. Largest modules: `src/ui.rs` (**14,986** LOC), `src/song_catalog.rs` (4,612), `src/rec_store.rs` (2,473), `src/tab_view.rs` (2,411), `src/metronome.rs` (2,095), `src/gp_parser.rs` (1,957), `src/bias_library.rs` (1,387), `src/mpv.rs` (1,343 on `main`; **2,620** on `feat/spec-42-mpv-ipc-worker`), `src/sync_data.rs` (1,248), `src/rec_engine.rs` (1,136).
  - `src/ui.rs` `set_tooltip_text` calls: **12** (lines 1856, 2946, 3070, 3081, 3145, 3549, 5209, 5367, 8687, 11024, 11034, 11802 — all secondary drawers/badges/pills/Preset Set controls, not main toolbar icon buttons).
  - `Popover` / `DropDown` occurrences in `src/`: **0** / **0**.
  - `docs/ui-map.md` (22 lines): header still says `~14.3k LOC` (stale vs. actual `14,986` LOC) and keeps an `Approx. lines` column.
  - `AGENTS.md` (25 lines): `## UI rules` (lines 20–25) holds the floating toolbar dropdown alignment bullets (6 lines / ~24% of the file).
  - `CODING_STANDARDS.md` (10 lines): 6 review-only rules.
  - `Cargo.toml`: `edition = "2024"`, no `[dev-dependencies]`, no `tempfile` crate.
  - Duplicate `struct TestDir(PathBuf);`: confirmed at `src/bias_library.rs:690` and `src/sync_data.rs:683`.
  - `src/toolbar_dropdowns.rs`: **not present on `main`** (only on unmerged branch `feat/spec-35-toolbar-dropdowns`).
  - `docs/adr/0003-merged-loop-recorder-and-dual-audio-engine.md`: mentions `reamp.py` at lines 9 and 15 without documenting its JSON contract or location.
  - `data/songs.json`: tracked in git; last committed at `56b961d chore: sync song catalog snapshot`. Main checkout is currently clean (`## main...origin/main [ahead 10]`).
- **Local environment**:
  - `~/.cargo/config.toml`: **missing**.
  - `sccache`: **not installed** (`which sccache` returned not found).
  - `~/.agents/`: contains symlink `settings.json -> ../Projects/.dotfiles/config/.agents/settings.json` and `skills/`.
  - `~/.agents/GEMINI.md` and `~/.gemini/GEMINI.md`: **both missing**.

---

## Deduplicated Comparison Matrix

### A. Repo-Local Improvements

| # | Proposed improvement | Specs proposing | Live status & verified evidence |
| --- | --- | --- | --- |
| R1 | **Cargo build caching / cross-worktree `target/` strategy** (see Trade-Off #1) | **6 / 6** (`#1`, `#17`, `#30`, `#35`, `#36`, `#42`) | **Actionable (env + script)**. `~/.cargo/config.toml` missing; `sccache` not installed. Cold fresh-worktree build + test took `46.16s`. |
| R2 | **Wire `cargo clippy` into `scripts/check`** (see Trade-Off #3) | **5 / 6** (`#1`, `#30`, `#35`, `#36`, `#42`) | **Actionable (needs triage first)**. `180` bin warnings (`156` auto-fixable) / `183` test warnings (`180` duplicates, `3` auto-fixable); `0` `let_underscore_must_use` hits. |
| R3 | **Enforce `cargo fmt -- --check` in `scripts/check`** | **3 / 6** (`#1`, `#30`, `#42`) | **Actionable (one-time fmt commit needed)**. `577` `Diff in` entries on `d6ded71`. |
| R4 | **Slim `AGENTS.md`: move `## UI rules` out** into `CODING_STANDARDS.md`, `docs/ui-map.md`, or a pointer to `src/toolbar_dropdowns.rs` | **6 / 6** (`#1`, `#17`, `#30`, `#35`, `#36`, `#42`) | **Verified**. `AGENTS.md:20-25` holds 6 lines (~24% of file). Note: `src/toolbar_dropdowns.rs` does not exist on `main` yet (waits on `#35`). |
| R5 | **Drop volatile `Approx. lines` from `docs/ui-map.md`** (and optionally verify anchor symbols in `scripts/check`) | **3 / 6** (`#1`, `#30`, `#35`; `#17` asked for a `docs/code-map.md`, now superseded by `docs/ui-map.md`) | **Verified**. `docs/ui-map.md:3` says `~14.3k LOC`; actual `src/ui.rs` is `14,986` LOC. |
| R6 | **Split `src/ui.rs` monolith into feature submodules** (see Trade-Off #4) | **3 / 6** (`#1`, `#17`, `#35` context) | **Verified**. `14,986` LOC (38.0% of all 39,462 LOC in `src/`). |
| R7 | **Gate or replace slow local-fixture tests** (see Trade-Off #2) | **2 / 6** (`#17`, `#42`) | **Verified**. `src/metronome.rs:1681` takes `10.60s` of the `11.02s` full suite. Remainder without `test_real_*` is `3.01s`. |
| R8 | **Headless `xvfb-run` GTK4 widget/dropdown layout & focus tests** | **2 / 6** (`#1`, `#35`) | **Verified feasible**. `.github/workflows/ci.yml:19,23` already installs `xvfb` and runs `xvfb-run -a ./scripts/check`. |
| R9 | **Deterministic grep/lint bans in `scripts/check`**: ban `Popover`/`DropDown`, ban `set_tooltip_text` (or scope it), ban hardcoded home/legacy repo paths, check `_Avoid_:` glossary terms, keep `src/bias_library.rs` read-only outside `#[cfg(test)]` | **3 / 6** (`#1`, `#17`, `#36`) | **Partially verified**. `Popover`: 0, `DropDown`: 0. `set_tooltip_text`: **12** hits in `src/ui.rs` (would fail a blanket ban without policy clarification or drawer exemptions). |
| R10 | **Tighten `CODING_STANDARDS.md` rules** (atomic derived-file staging + partial-commit UI reconciliation `#30`; pre-write JSON validation `#36`; `RefCell` borrow-boundary & stale `idle_add_local_once` guard `#35`; shared-mechanism parity & no dormant `#[allow(dead_code)]` `#1`; drop mechanical `let _ =` clause `#30`; tooltip boundary `#1`) | **5 / 6** (`#1`, `#17`, `#30`, `#35`, `#36`) | **Actionable**. `CODING_STANDARDS.md` is currently 10 lines / 6 rules; keep it lean and review-only. |
| R11 | **Trim `body,comments` from default `List issues` in `docs/agents/issue-tracker.md`** (and trim unused `When set to yes` PR-triage block) | **2 / 6** (`#35`, `#36`) | **Verified**. `docs/agents/issue-tracker.md:9` requests `body,comments`; line 24 says `PRs as a request surface: no.` followed by unused `yes` instructions at lines 26–32. |
| R12 | **Binary-only crate hint in `AGENTS.md`** (`cargo test <filter>`, not `--lib`) | **1 / 6** (`#36`) | **Verified**. `Cargo.toml` defines no `[lib]` target. |
| R13 | **Shared `#[cfg(test)] TestDir` helper** (or `tempfile` dev-dependency) | **1 / 6** (`#36`) | **Verified**. Duplicate `struct TestDir(PathBuf);` at `src/bias_library.rs:690` and `src/sync_data.rs:683`. No `[dev-dependencies]` in `Cargo.toml`. |
| R14 | **Document `reamp.py` JSON contract/location** in `docs/adr/0003-merged-loop-recorder-and-dual-audio-engine.md` | **1 / 6** (`#30`) | **Verified**. `ADR-0003:9,15` references `reamp.py` without specifying its JSON schema or path. |
| R15 | **Decide on `data/songs.json` tracking** (or add a 1-line `AGENTS.md` note to leave local edits unstaged) | **1 / 6** (`#30`) | **Verified tracked**. Last synced in `56b961d`; clean on `main` right now, though Specs `#17`, `#30`, and `#35` all observed dirty local edits. |
| R16 | **Add fast `.githooks/pre-commit`** or make `./scripts/check` the explicit pre-commit command; add Python `py_compile` + `unittest discover` to `scripts/check` | **2 / 6** (`#1`, `#17`) | **Verified gap**. `scripts/check` currently runs Rust checks only; no `pre-commit` hook exists (only `.githooks/pre-push`). |
| R17 | **Split `src/mpv.rs`** when next touched | **1 / 6** (`#42`) | **Verified**. `1,343` LOC on `main`, growing to **`2,620` LOC** on unmerged `feat/spec-42-mpv-ipc-worker`. |
| R18 | **Clarify tooltip policy boundary** (main toolbar icons vs. secondary drawers) | **1 / 6** (`#1`) | **Verified open question**. All 12 `set_tooltip_text` calls in `src/ui.rs` are on secondary drawer/badge/pill/Preset Set controls, not main toolbar icon buttons. |

### B. Global / Skill Workflow Improvements

| # | Proposed improvement | Specs proposing | Live status & verified evidence |
| --- | --- | --- | --- |
| G1 | **Save fetched spec/ticket bundle once to a scratch file during `/implement-spec` exploration** (offline `research` reviewers have no network access for `gh issue view`; prevents duplicate `gh` calls and truncated dumps) | **4 / 6** (`#1`, `#17`, `#30`, `#42`) | **Actionable (skill/workflow)**. Spec `#30` additionally notes using a conversation-ID-independent path or verifying the explorer's actual saved path. |
| G2 | **Write large code-review diffs (`>500` lines) once to a scratch file** before launching parallel `code-review` subagents | **1 / 6** (`#42`) | **Actionable (skill/workflow)**. Prevents duplicate `git diff \| sed` truncation and double-reading. |
| G3 | **Always isolate `/implement-spec` integration branch in a sibling worktree** (even when main checkout starts clean) | **1 / 6** (`#1`) | **Partially stale pointer**. Spec `#1` suggested editing `~/.agents/GEMINI.md`, which does **not exist** (nor does `~/.gemini/GEMINI.md`). The rule currently lives in `/home/mito/Projects/home/AGENTS.md`. |
| G4 | **Use shell `for` loops for batch `gh issue comment` / `close`** | **1 / 6** (`#1`) | **Actionable (practice)**. Spec `#1` accidentally omitted `gh issue close` for `#3`–`#7` in a hand-unrolled command. |
| G5 | **Run `git branch -d` from the integration worktree** (or verify `git merge-base --is-ancestor` before `-D` for branches merged into an integration branch rather than `main`) | **2 / 6** (`#17`, `#42`) | **Actionable (skill/workflow)**. Both `#17` and `#42` hit exit-1 errors on `branch -d`. |
| G6 | **Start sessions inside the repo directory** | **1 / 6** (`#17`) | **Minor workflow habit**. Saved ~3 discovery calls. |

---

## Trade-Off Analysis Where Handoffs Disagree

### 1. Cargo Caching: `sccache` + isolated `target/` vs. shared `CARGO_TARGET_DIR`
- **Specs `#1` and `#17`** advocate **`sccache` + isolated per-worktree `target/`** (global `~/.cargo/config.toml`).
  - *Pros*: eliminates Cargo `Fresh` false-greens from stale `.d` dep-info across sibling worktrees, eliminates `target/` lock contention during parallel builds, and requires zero script hacks.
  - *Cons*: requires installing `sccache` (currently missing) and configuring `~/.cargo/config.toml` (currently missing); incremental linking artifacts are still duplicated per worktree (~844 MB each per `#17`).
- **Specs `#35` and `#42`** advocate **auto-defaulting `CARGO_TARGET_DIR` to the common git repo's `target/`** inside `scripts/check` via `git rev-parse --git-common-dir`.
  - *Pros*: saves disk space and avoids cold builds immediately without installing new tools.
  - *Cons*: reproduces the exact cross-worktree lock contention and `Fresh` false-green risk documented in `#1` (22 `touch src/main.rs` workarounds across 52 cargo invocations).
- **Spec `#36`** proposes a **compromise**: detect external `CARGO_TARGET_DIR` in `scripts/check` and run `cargo clean -p bias-scene-guide-rs` before `cargo check`.
  - *Pros*: fixes false-greens when sharing `target/` while reusing compiled dependency crates.
  - *Cons*: does **not** eliminate Cargo build-lock serialization between parallel worktrees.
- **Recommendation**: `sccache` + per-worktree `target/` is the cleanest long-term fix for parallel agent worktrees; if `sccache` is deferred, Spec `#36`'s `cargo clean -p bias-scene-guide-rs` guard is strictly safer than raw shared `CARGO_TARGET_DIR`.

### 2. Local-Fixture Tests: `#[ignore]` vs. synthetic fixtures
- **Spec `#42`** advocates annotating `test_real_drums_sync` with `#[ignore = "requires local FLAC fixtures"]`.
  - *Pros*: 1-line change, immediately drops full `cargo test` from **11.02s** to **~3.0s** (and `~4s` if `test_real_flac_window_decode` at `0.92s` is also ignored), makes CI behavior honest instead of silently passing with no-ops.
  - *Cons*: real-world regression coverage only runs when explicitly invoked (`cargo test -- --ignored`).
- **Spec `#17`** frames the choice as **`#[ignore]` vs. replacing with small committed synthetic fixtures**.
  - *Pros of synthetic fixtures*: keeps regression coverage running unconditionally in CI without local files.
  - *Cons*: authoring representative FLAC/GP fixtures takes real effort, and beat-tracking heuristics (`my-medicine`, `schism`) are tuned to real stem recordings.
- **Recommendation**: Mark all three local-fixture tests (`src/metronome.rs:1681`, `src/rec_audio.rs:1072`, `src/main.rs:180`) with `#[ignore = "requires local audio/tab fixtures"]` immediately, and optionally add a separate small synthetic test only if beat-sync regressions recur.

### 3. `cargo clippy` Enforcement: full `-D warnings` vs. targeted `-D clippy::let_underscore_must_use`
- **Specs `#30` and `#42`** want **`cargo clippy --all-targets -- -D warnings`** (plus `cargo fmt -- --check` after a one-time cleanup commit).
  - *Pros*: removes the 180/183 warning backlog once and keeps CI strictly clean going forward.
  - *Cons*: requires absorbing a large one-time cleanup diff (`156` + `3` auto-fixable clippy suggestions, `24` manual warnings, and `577` `rustfmt` diffs) that will cause merge conflicts with unmerged branches (`feat/spec-35-toolbar-dropdowns`, `feat/spec-42-mpv-ipc-worker`).
- **Spec `#36`** advocates **targeted `cargo clippy --all-targets -- -A clippy::all -D clippy::let_underscore_must_use`** right away.
  - *Pros*: zero churn, lands immediately without conflicting with open branches.
  - *Cons*: verified count of `clippy::let_underscore_must_use` on `d6ded71` is **0**, so it prevents future regressions only and leaves the other 180 warnings untouched.
- **Recommendation**: **Sequencing resolves the conflict** — land unmerged architecture branches (`#35`, `#42`) first, optionally add Spec `#36`'s zero-churn targeted check immediately if desired, and schedule the one-time `cargo fmt` + `cargo clippy --fix` cleanup only when `main` has no in-flight feature branches.

### 4. `src/ui.rs` Split Timing: proactive standalone refactor vs. incremental extraction
- **Specs `#1` and `#17`** highlight `src/ui.rs` (`14,986` LOC, 43.6% of `read_file` calls in `#17` and 227 reads in `#1`) as the #1 source of merge conflicts and token spend, suggesting a dedicated modularization pass.
- **Spec `#35`** already proved the incremental pattern works (extracted `src/toolbar_dropdowns.rs` cleanly behind a headless coordinator), and Spec `#42` suggests splitting large modules (`src/mpv.rs`) lazily when next touched.
- **Recommendation**: Keep extracting cohesive headless modules incrementally (matching `#35` and `#42`), and defer a sweeping `src/ui.rs` file split until after `#35` and `#42` land so there are no giant rebase conflicts.

---

## Unresolved Branch, Worktree & Issue Cleanup Facts

Verified live against `git` and `gh` at snapshot `d6ded71`:

| Item | State in handoffs | Verified live state |
| --- | --- | --- |
| Issue `#1` | `OPEN` (noted in `#1` handoff) | Still **`OPEN`** (sub-issues `#2`–`#7` all `CLOSED`). |
| Branch `feat/spec-1-toolbar-dropdowns-looper` (`b1a7b28`) | Still present locally | **Ancestor of `main` (merged)** — safe to delete. |
| Branch `fix/spec-17-code-review-remediation` (`7c5a225`) | Unresolved merge status in `#17` handoff | **Ancestor of `main` (merged)** — worktree `/home/mito/Projects/bias-scene-guide-rs-spec-17` still exists; safe to remove worktree and branch. |
| Branch `feat/mpv-ipc-worker` (`5e2528d`) | Pre-existing older worktree left untouched | **NOT merged (`+1 / -10` vs `main`)** — worktree `/home/mito/Projects/bias-scene-guide-rs-mpv-worker` still exists; superseded candidate vs. Spec `#42`. |
| Issue `#35` & branch `feat/spec-35-toolbar-dropdowns` (`733f2b4`) | Issue `CLOSED`, branch ready to integrate | Issue **`CLOSED`**, branch **NOT merged (`+6 / -24` vs `main`)** — worktree `/home/mito/Projects/bias-scene-guide-rs-spec-35` still exists. |
| Issue `#42` & branch `feat/spec-42-mpv-ipc-worker` (`9754c26`) | Issue `CLOSED`, branch ready to integrate | Issue **`CLOSED`**, branch **NOT merged (`+6 / -0` vs `main`)** — clean fast-forward onto `main` (`d6ded71`). |
| `main` vs `origin/main` | `[ahead 10]` | Confirmed **`0` behind / `10` ahead** of `origin/main` (`9330ad1`). |
| Worktrees `-t37`, `-t38` | Listed in `#36` handoff | Already gone from `git worktree list`. |
| Main checkout working tree | Dirty `GLOSSARY.md` / `data/songs.json` in `#17`, `#30`, `#35` | Currently **clean** (`## main...origin/main [ahead 10]`). |
