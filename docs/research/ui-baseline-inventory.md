# Current Fretline UI Inventory and Live Screenshot Baseline

> Baseline asset for [UI/UX Design System, App UX Audit & Agent Guardrails](https://github.com/michaltomco/fretline/issues/131) — resolves [Capture Current Fretline UI Inventory and Live Screenshot Baseline](https://github.com/michaltomco/fretline/issues/135).
> Captured from commit `2b4543b` (`baseline/ui-inventory-135`, throwaway asset branch — not merged into `main`).
> Live screenshots rendered with real local `~/Documents/BIAS-FX2/` data (read-only) inside an isolated headless `sway` (`pixman`) + `GSK_RENDERER=cairo` + `grim` session with zero side effects on PipeWire, `mpv`, prefs, or the running Fretline instance.

## Executive Summary Metrics

| Metric | Verified Count | Notes |
| --- | ---: | --- |
| `src/ui/` modules | 20 files | 25,427 LOC (`30,667` LOC including `toolbar_dropdowns.rs`, `icons.rs`, `tab_view.rs`, `waveform.rs`) |
| Floating toolbar dropdowns (`ToolbarDropdown`) | 10 | 6 `Start`-aligned, 4 `End`-aligned (`src/toolbar_dropdowns.rs`) |
| Defined CSS classes (`src/ui/css.rs`) | 367 | 312 static literal refs; 41 dynamic/indirect; 14 unmatched (5 likely dead: `lick-empty-box`, `recall-meta`, `rt-chime-chk`, `sound-lbl`, `vol-box`) |
| Undefined CSS class refs | 0 | Every `add_css_class("...")` literal exists in `APP_CSS` |
| `@define-color` CSS tokens | 0 | No CSS custom properties or token block |
| Raw hex color literals (`APP_CSS`) | 856 | 121 distinct values |
| Raw `rgb()`/`rgba()` literals (`APP_CSS`) | 121 | 66 distinct values |
| `font:` shorthand declarations (`APP_CSS`) | 139 | 21 distinct combinations (`9px`–`14px`, `sans-serif`/`monospace`); 0 `font-family:` overrides |
| `Button::new()` / `ToggleButton::new()` | 44 | Primarily Cairo-icon or custom-child buttons |
| Static `Button`/`ToggleButton` labels | 157 | `glyph_only`: 72, `compact_one_word`: 56, `multi_word`: 29 |
| Multi-word `CheckButton` labels | 5 | Out of 5 total `CheckButton::with_label` calls |
| Dynamic `with_label` / `set_label` calls | 6 / 24 | Plus 27 static `set_label` calls (11 multi-word) |
| Tooltip calls (`set_tooltip_text` / `.tooltip_text`) | 57 | Concentrated in newer drawers (`routines.rs`: 20, `playlists_tab.rs`: 8, `recall.rs`: 8, `repertoire_tab.rs`: 8, `licks.rs`: 7) |
| Cairo `pub fn draw_*` icons (`src/icons.rs`) | 23 | 22 called directly by `src/ui/` + 1 internal helper (`draw_mix_glyph`) |
| Non-ASCII Unicode glyphs in `src/ui/` strings | 272 | Across 36 distinct codepoints (`×` vs `✕`, `↻` vs `⟳` vs `↺`, `▾`/`▴`/`▸`, `▶`/`■`/`●`) |
| Live baseline screenshots captured | 22 | `01-play-with-tabs-wide.png` … `22-tabs-settings-popup.png` |

## Part 1 — Structured Codebase UI Inventory

### 1.1 `src/ui/` Surfaces & Supporting UI Modules

| Module | LOC | Category | Trigger / Anchor | Primary Widgets & Responsibility |
| --- | ---: | --- | --- | --- |
| `src/ui/build_player.rs` | 1,147 | Main Chrome & Toolbar | Root window (`build_player`) | 9-icon **Audio Mix** bar, **Playback Timeline**, timecode row, transport + left/right toolbar clusters, floating dropdown shells (Sound, Transpose, BIAS, Metronome, Tuner) |
| `src/ui/css.rs` | 717 | Infrastructure / Styles | `APP_CSS` | Single stylesheet (`CssProvider::load_from_data`), 0 `@define-color` tokens, 367 selectors |
| `src/ui/dropdowns.rs` | 715 | Infrastructure / Overlays | `ToolbarDropdownManager` bindings | Positioning, hover/click pinning, focus protection, open/close lifecycle for all 10 floating dropdowns |
| `src/ui/edit_drawer.rs` | 544 | Floating Toolbar Dropdown | Edit toolbar button (`ToolbarDropdown::Edit`) | **Scene** semaphore bar, **Scene Change Timestamps** list editor, `Reset/Save as Song default` |
| `src/ui/licks.rs` | 2,008 | Floating Toolbar Dropdown & Player Mode | Header `☰ Practice ▾` (`ToolbarDropdown::PracticeHub`) | **Lick Library** tab + **Lick** Mode player strip swap (search, tags, favorites, sort, import, preview) |
| `src/ui/looper.rs` | 1,371 | Floating Toolbar Dropdown | Loop toolbar button (`ToolbarDropdown::Looper`) | **Loop** enable/power, **Count-In** / **Silent Count-In**, speed slider, start/end nudgers, saved **Loops**, `Add from Scene` strip |
| `src/ui/mod.rs` | 2,778 | Infrastructure / App State | `App`, header bar, App Settings drawer | Shared state struct, top header bar (**Recall Buffer** pill, **Song** button, `☰ Practice ▾`, gear), `app_settings_drawer`, prefs persistence |
| `src/ui/playlists_tab.rs` | 669 | Overlay Sub-Tab | **Songs** drawer → `Playlists` tab | **Playlist** CRUD, song ordering, duplicate badge |
| `src/ui/practice_rec.rs` | 1,635 | Floating Toolbar Dropdown | `Practice` toolbar button (`ToolbarDropdown::Practice`) | **Practice Recording** passes, Mix/Both/Rec preview toggle, blend slider, latency offset nudgers, `Mute Rec` |
| `src/ui/recall.rs` | 2,015 | Floating Toolbar Dropdown | Header `No BIAS` / **Recall Buffer** pill (`ToolbarDropdown::Recall`) | Rolling wet capture status, freeze/pause/clear, waveform trim box, `Export File` / `Save as Lick`, format selector |
| `src/ui/recording.rs` | 1,926 | Main View Mode (replaces Tabs) | Transport `Rec` button (`set_rec_open`) | **Recording Session** panel: **Recording Loop** pills (`S1`–`S16`), waveform, **Count-In**, BPM, **Takes** list, **Main Take** star |
| `src/ui/repertoire_tab.rs` | 1,259 | Overlay Sub-Tab | **Songs** drawer → `Parts` tab | **Repertoire** readiness view across **Song Catalog**, **Mastery State** filter pills, sort, queue-to-routine |
| `src/ui/routines.rs` | 2,839 | Floating Toolbar Dropdown & Dock | `PracticeHub` → `Routines` tab + bottom dock | **Practice Routine** builder, timers, cue chime, session summary overlay, **Playlist** queue popover |
| `src/ui/run.rs` | 1,223 | Infrastructure / Lifecycle | `ui::run` | GTK4 init, CSS load, outside-click dismissal, keyboard shortcuts, background watcher drains, startup |
| `src/ui/songs_dialog.rs` | 1,312 | Header Overlay / Drawer | Header **Song** button (`set_songs_open`) | **Song Catalog** tab (`Catalog`/`Parts`/`Playlists` strip), expandable **Preset** / **Preset Set** rows, `open_preset_set_dialog` |
| `src/ui/stem_dialog.rs` | 590 | Transient Window Dialog | `+ Add / Separate Song` (`open_stem_dialog`) | Separate 520px `Window` (`Separate Audio Mixes`): YouTube/Local/Re-separate, `SOTA`/`Fast` quality, progress & log |
| `src/ui/tabs_drawer.rs` | 1,090 | Main Area / Drawer | Tabs toolbar button (`set_tabs_open`) | **Tab Timeline** host, **Part** selector, `Pick Loop`, Follow/External/Settings icons, `tab_settings_box` popup |
| `src/ui/timeline.rs` | 184 | Cairo Canvas | Player Row 2 | Interactive **Playback Timeline** (**Scene** spans, **Loops**, **Playhead**, drag/hover seek) |
| `src/ui/transport.rs` | 1,037 | Infrastructure / Transport | Transport & metronome controls | Seek/step/play/pause, volume/transpose helpers, metronome dropdown widget refresh |
| `src/ui/tuner_view.rs` | 368 | Floating Toolbar Dropdown | Tuner toolbar button (`ToolbarDropdown::Tuner`) | Chromatic tuner readout, cent bar, `A4 440` calibration controls, auto-mute coordination |
| `src/toolbar_dropdowns.rs` | 1,166 | Infrastructure / Coordinator | Shared headless state machine | Authoritative table of all 10 `ToolbarDropdown` specs, alignment (`Start`/`End`), widths, geometry math |
| `src/icons.rs` | 860 | Cairo Vector Icons | DrawingArea callbacks | 23 `pub fn draw_*` functions (22 called directly from `src/ui/`, 1 helper `draw_mix_glyph` called by `draw_mix_icon`) |
| `src/tab_view.rs` | 2,763 | Cairo Canvas | **Tab Timeline** | Custom vector notation/tab renderer with measure layout, repeat signs, **Playhead**, **Re-Tuning** labels |
| `src/waveform.rs` | 451 | Cairo Canvas | **Recording Session** | Waveform + **Recording Loop** start/**Recording Start**/end marker canvas |

### 1.2 Floating Toolbar Dropdowns (`src/toolbar_dropdowns.rs`)

| Variant | Align | Width (px) | Scroll Bounds | `focus_protected` | `closes_rec_on_click` | `blocked_while_recording` | Anchor / Trigger |
| --- | --- | ---: | --- | :---: | :---: | :---: | --- |
| `Sound` | `Start` | 220 | — | no | no | no | Left toolbar speaker button |
| `Transpose` | `Start` | 128 | — | yes | no | no | Left toolbar `♯` transpose button |
| `BiasSound` | `Start` | 260 | — | no | no | no | Left toolbar BIAS button |
| `Metronome` | `Start` | 232 | — | no | no | no | Left toolbar metronome button |
| `Tuner` | `Start` | 248 | — | no | no | yes | Left toolbar tuning-fork button |
| `Edit` | `End` | 310 | `84..=460` | yes | yes | yes | Right toolbar scene-edit button |
| `Looper` | `End` | 328 | `84..=340` | yes | yes | yes | Right toolbar loop button |
| `Practice` | `End` | 430 | — | yes | yes | yes | Right toolbar `Practice` button |
| `PracticeHub` | `End` | 440 | — | yes | yes | yes | Header `☰ Practice ▾` button |
| `Recall` | `Start` | 480 | — | yes | no | yes | Header **Recall Buffer** status pill (`No BIAS` / `FROZEN`) |

#### Non-`ToolbarDropdown` Overlays & Windows

| Surface | Kind | Trigger | Notes |
| --- | --- | --- | --- |
| `songs_drawer` | Center header overlay | Header **Song** button (`set_songs_open`) | Hosts 3 sub-tabs: `Catalog`, `Parts` (**Repertoire**), `Playlists` |
| `app_settings_drawer` | End-aligned header overlay | Header gear icon (`set_app_settings_open`) | Window width/height sliders + presets, DI input port, launch BIAS checkbox, **Recall Buffer** prefs |
| `tab_settings_box` | Inline overlay above **Tab Timeline** | Tabs bar gear icon (`tabs_settings_open`) | URL, `Replace .gp`, `Unroll`, offset nudgers, **Sync Anchors** |
| `tab_parts_box` | Dropdown inside **Tab Timeline** | **Part** pill (`tab_parts_open`) | Switch active **Tabs** **Part** + **Re-Tuning** controls |
| `rec_tab_parts_box` | Dropdown inside **Recording Session** | Recording **Part** pill (`rec_tab_parts_open`) | Switch **Tabs** **Part** while recording |
| `queue_popover` | Dock overlay | Dock center button (`set_playlist_queue_open`) | Live **Playlist** / **Practice Routine** queue |
| `summary_overlay` | Modal overlay | Routine end | Practice session summary |
| `stem_dialog` | Separate transient `Window` (520px) | `+ Add / Separate Song` / re-separate | `YouTube URL` / `Local File` / `Re-separate`, `SOTA` / `Fast`, progress bar, log |
| `open_preset_set_dialog` | Transient `Window` | **Songs** drawer expanded row | Create/edit **Preset Sets** (2–4 **Presets**) |

### 1.3 `src/ui/css.rs` Audit (Classes, Colors, Typography, Radii)

- **`APP_CSS` size**: 716 lines, **367** distinct class selectors, **0** `@define-color` declarations, **0** `font-family:` overrides.
- **Class cross-reference**: 312 literal `add_css_class`/`remove_css_class` matches, **0** undefined referenced classes. Of 55 unmatched literals, 41 are confirmed dynamically/indirectly assigned (`sc-on-1..16`, `rec-slot-grp-1..16`, `rep-pill-*`, `route-ok`/`route-warn`/`route-reamp`, `lick-del-confirm`, `pl-dup-badge-on`); 6 appear as string args outside `add_css_class("...")` (`edit-btn`, `loop-btn`, `play-btn`, `rec-btn`, `step-btn`, `tabs-btn`); 3 are GTK/node classes (`dragging`, `hovering`, `overlay-indicator`); **5 appear genuinely unused** (`lick-empty-box`, `recall-meta`, `rt-chime-chk`, `sound-lbl`, `vol-box`).
- **Class prefix distribution** (top 15): `rec-*` (44), `rep-*` (28), `lick-*` (26), `recall-*` (24), `loop-*` (23), `practice-*` (23), `edit-*` (19), `sc-*` (16), `pl-*` (15), `tab-*` (15), `song-*` (12), `bias-*` (10), `stem-*` (9), `dock-*` (7), `pset-*` (6).
- **Raw hex literals**: **856** total occurrences (**121** distinct). Top 12: `#141414` (96), `#ea9e24` (83), `#efefef` (74), `#f6b84a` (40), `#2c2c2c` (37), `#b0b0b0` (36), `#383838` (31), `#363636` (27), `#222222` (24), `#888888` (21), `#eb5752` (19), `#cfcfcf` (18).
- **Raw `rgb()`/`rgba()` literals**: **121** total occurrences (**66** distinct).
- **Hardcoded Cairo colors outside `css.rs`**: `src/icons.rs` (38 `set_source_rgb/a`, 0 hex), `src/tab_view.rs` (25 `set_source_rgb/a`, 2 hex), `src/ui/timeline.rs` (13 `set_source_rgb/a`, 0 hex), `src/waveform.rs` (15 `set_source_rgb/a`, 0 hex).
- **Typography (`font:` shorthand)**: 139 declarations across 21 distinct combos (`9px`–`14px`, `sans-serif` and `monospace`), top 6: `600 10px sans-serif` (19), `700 10px sans-serif` (19), `600 11px sans-serif` (14), `600 10px monospace` (13), `700 11px sans-serif` (11), `600 11px monospace` (9).
- **Border-radius distribution**: `6px` (58), `5px` (32), `8px` (30), `4px` (26), `99px` (10), `7px` (5), `10px` (3), `3px` (3), `2px` (2), `50%` (2).

### 1.4 Static & Dynamic Button Labels

#### All 29 Multi-Word Static `Button`/`ToggleButton` Labels

| Location | Constructor | Label |
| --- | --- | --- |
| `src/ui/build_player.rs:644` | `Button` | `Route to Focusrite` |
| `src/ui/edit_drawer.rs:442` | `Button` | `Reset to Song default` |
| `src/ui/edit_drawer.rs:453` | `Button` | `Save as Song default` |
| `src/ui/licks.rs:1131` | `Button` | `Link current` |
| `src/ui/licks.rs:1188` | `Button` | `Link current` |
| `src/ui/looper.rs:1007` | `Button` | `Silent Count-In` |
| `src/ui/mod.rs:2341` | `Button` | `+ Add / Separate Song` |
| `src/ui/practice_rec.rs:979` | `Button` | `Launch BIAS` |
| `src/ui/practice_rec.rs:994` | `Button` | `↻ New Pass` |
| `src/ui/practice_rec.rs:1098` | `Button` | `Mute Rec` |
| `src/ui/recall.rs:389` | `Button` | `FROZEN 0:00` |
| `src/ui/recall.rs:440` | `Button` | `Launch BIAS FX 2` |
| `src/ui/recall.rs:478` | `Button` | `Export File` |
| `src/ui/recall.rs:491` | `Button` | `Save as Lick` |
| `src/ui/recording.rs:1704` | `Button` | `● Record Loop` |
| `src/ui/recording.rs:1759` | `Button` | `Start 0.00s ↺` |
| `src/ui/repertoire_tab.rs:187` | `Button` | `Playlists (0)` |
| `src/ui/routines.rs:1660` | `Button` | `End Playlist` |
| `src/ui/routines.rs:1802` | `Button` | `Save Routine` |
| `src/ui/songs_dialog.rs:642` | `Button` | `Copy from…` |
| `src/ui/stem_dialog.rs:92` | `Button` | `YouTube URL` |
| `src/ui/stem_dialog.rs:93` | `Button` | `Local File` |
| `src/ui/stem_dialog.rs:151` | `Button` | `SOTA (3-Stage, Best)` |
| `src/ui/stem_dialog.rs:152` | `Button` | `Fast (Quick Preview)` |
| `src/ui/stem_dialog.rs:197` | `Button` | `Load Song` |
| `src/ui/stem_dialog.rs:215` | `Button` | `Start Separation` |
| `src/ui/tabs_drawer.rs:656` | `Button` | `Choose .gp file` |
| `src/ui/tabs_drawer.rs:691` | `Button` | `Pick Loop` |
| `src/ui/tabs_drawer.rs:849` | `Button` | `Replace .gp` |

#### All 5 Multi-Word `CheckButton` Labels

| Location | Label |
| --- | --- |
| `src/ui/mod.rs:2295` | `Launch BIAS FX 2 on start` |
| `src/ui/recall.rs:820` | `Enable Recall Buffer` |
| `src/ui/recording.rs:1720` | `Count-In (4)` |
| `src/ui/recording.rs:1805` | `Mix backing in preview` |
| `src/ui/songs_dialog.rs:759` | `Show all presets` |

#### All 11 Multi-Word Static `set_label` Strings

| Location | Label |
| --- | --- |
| `src/ui/practice_rec.rs:1364` | `Rec Muted` |
| `src/ui/practice_rec.rs:1367` | `Mute Rec` |
| `src/ui/recall.rs:976` | `Confirm Clear?` |
| `src/ui/recording.rs:43` | `● Record Loop` |
| `src/ui/recording.rs:507` | `Start 0.00s ↺` |
| `src/ui/songs_dialog.rs:533` | `+ Add / Separate Song` |
| `src/ui/stem_dialog.rs:397` | `Please enter a YouTube URL or video ID.` |
| `src/ui/stem_dialog.rs:408` | `Please choose a local audio file.` |
| `src/ui/stem_dialog.rs:430` | `Separator channel not initialized.` |
| `src/ui/stem_dialog.rs:444` | `Starting separator…` |
| `src/ui/stem_dialog.rs:493` | `Ready to separate 9 lossless 48 kHz Audio Mixes.` |

Plus **6** dynamic `with_label(format!(...))` and **24** dynamic `set_label(format!(...))` sites (e.g., song title + caret, timer countdowns, scene numbers, `Start X.XXs ↺`, `Playlists (N)`).

### 1.5 Tooltips Inventory

Total `.set_tooltip_text(...)` / `.tooltip_text(...)` calls across `src/ui/`: **57** (5 dynamic).

| File | Tooltip Count |
| --- | ---: |
| `src/ui/routines.rs` | 20 |
| `src/ui/playlists_tab.rs` | 8 |
| `src/ui/recall.rs` | 8 |
| `src/ui/repertoire_tab.rs` | 8 |
| `src/ui/licks.rs` | 7 |
| `src/ui/edit_drawer.rs` | 2 |
| `src/ui/practice_rec.rs` | 2 |
| `src/ui/recording.rs` | 1 |
| `src/ui/songs_dialog.rs` | 1 |

Notably, **older core toolbar controls in `src/ui/build_player.rs` have 0 tooltips**, while newer Practice/Licks/Routines/Recall/Playlists/Repertoire modules carry 51 of the 57 total tooltips.

Longest samples:
- `src/ui/recall.rs:125`: `btn.set_tooltip_text(Some(&format!("Click to attach {kind}: {value}")));`
- `src/ui/edit_drawer.rs:372`: `gb.set_tooltip_text(Some(&format!("Scene {}", sc_num)));`
- `src/ui/recall.rs:393`: `Click to refresh snapshot from live Recall Buffer`
- `src/ui/routines.rs:2207`: `Cycle item timer (Off / 1m / 2m / 3m / 5m / 10m)`
- `src/ui/routines.rs:2240`: `Custom timer MM:SS (Enter to apply, blank = Off)`
- `src/ui/repertoire_tab.rs:269`: `Cycle sort order (Suggested / Weakest / Title)`
- `src/ui/repertoire_tab.rs:290`: `Queue filtered items into Practice Routine`
- `src/ui/licks.rs:344`: `Cycle sort order (Newest / Title / BPM)`
- `src/ui/practice_rec.rs:936`: `Practice Recording & Groove Self-Review`
- `src/ui/routines.rs:1364`: `Save ad-hoc queue as a Practice Routine`

### 1.6 Icon Sources (`src/icons.rs` Cairo Vectors vs. Unicode Glyphs)

#### Cairo Vector Icons (`src/icons.rs` — 23 `pub fn draw_*`)

| Function | Line | Call Sites in `src/ui/` |
| --- | ---: | --- |
| `draw_mix_glyph` | L14 | _internal helper (`draw_mix_icon`)_ |
| `draw_mix_icon` | L126 | `src/ui/build_player.rs (1)` |
| `draw_play_icon` | L160 | `src/ui/build_player.rs (1)` |
| `draw_step_icon` | L186 | `src/ui/build_player.rs (2)` |
| `draw_seek_icon` | L215 | `src/ui/build_player.rs (2)` |
| `draw_vol_icon` | L239 | `src/ui/build_player.rs (4)` |
| `draw_auto_icon` | L276 | `src/ui/edit_drawer.rs (1)` |
| `draw_edit_icon` | L294 | `src/ui/build_player.rs (1)` |
| `draw_scene_semaphore_dot` | L319 | `src/ui/edit_drawer.rs (1)` |
| `draw_numbered_scene_dot` | L341 | `src/ui/edit_drawer.rs (2)`, `src/ui/mod.rs (1)` |
| `draw_loop_icon` | L382 | `src/ui/build_player.rs (1)` |
| `draw_tabs_icon` | L411 | `src/ui/build_player.rs (1)` |
| `draw_follow_icon` | L433 | `src/ui/tabs_drawer.rs (1)` |
| `draw_extlink_icon` | L454 | `src/ui/tabs_drawer.rs (2)` |
| `draw_gear_icon` | L480 | `src/ui/mod.rs (1)`, `src/ui/tabs_drawer.rs (1)` |
| `draw_bias_icon` | L510 | `src/ui/build_player.rs (1)` |
| `draw_record_icon` | L580 | `src/ui/build_player.rs (1)` |
| `draw_metronome_icon` | L595 | `src/ui/build_player.rs (1)` |
| `draw_tuner_icon` | L626 | `src/ui/build_player.rs (1)` |
| `draw_transpose_icon` | L652 | `src/ui/build_player.rs (1)` |
| `draw_power_icon` | L685 | `src/ui/build_player.rs (1)`, `src/ui/looper.rs (1)` |
| `draw_eye_icon` | L706 | `src/ui/build_player.rs (1)` |
| `draw_metronome_sound_icon` | L749 | `src/ui/build_player.rs (1)` |

#### Non-ASCII Unicode Glyphs in `src/ui/` Strings (Top 25 of 36)

| Glyph | Codepoint | Count | Files |
| :---: | --- | ---: | --- |
| `·` | `U+00B7` | 41 | `playlists_tab.rs`, `practice_rec.rs`, `recall.rs`, `recording.rs` (+2) |
| `—` | `U+2014` | 27 | `build_player.rs`, `edit_drawer.rs`, `licks.rs`, `playlists_tab.rs` (+6) |
| `–` | `U+2013` | 23 | `edit_drawer.rs`, `licks.rs`, `looper.rs`, `mod.rs` (+3) |
| `…` | `U+2026` | 21 | `build_player.rs`, `mod.rs`, `playlists_tab.rs`, `recall.rs` (+5) |
| `▾` | `U+25BE` | 21 | `edit_drawer.rs`, `licks.rs`, `mod.rs`, `playlists_tab.rs` (+5) |
| `×` | `U+00D7` | 20 | `edit_drawer.rs`, `licks.rs`, `looper.rs`, `playlists_tab.rs` (+5) |
| `−` | `U+2212` | 16 | `build_player.rs`, `edit_drawer.rs`, `looper.rs`, `mod.rs` (+3) |
| `▶` | `U+25B6` | 13 | `licks.rs`, `playlists_tab.rs`, `practice_rec.rs`, `recall.rs` (+2) |
| `✓` | `U+2713` | 11 | `playlists_tab.rs`, `recall.rs`, `recording.rs`, `routines.rs` |
| `⏸` | `U+23F8` | 8 | `recall.rs`, `routines.rs` |
| `▴` | `U+25B4` | 7 | `edit_drawer.rs`, `playlists_tab.rs`, `repertoire_tab.rs`, `routines.rs` (+2) |
| `■` | `U+25A0` | 7 | `licks.rs`, `practice_rec.rs`, `recall.rs`, `recording.rs` (+1) |
| `☰` | `U+2630` | 6 | `licks.rs`, `routines.rs` |
| `↺` | `U+21BA` | 5 | `recording.rs` |
| `●` | `U+25CF` | 4 | `recall.rs`, `recording.rs` |
| `★` | `U+2605` | 3 | `licks.rs`, `recording.rs` |
| `✎` | `U+270E` | 3 | `licks.rs`, `looper.rs`, `songs_dialog.rs` |
| `▸` | `U+25B8` | 3 | `playlists_tab.rs`, `recording.rs`, `routines.rs` |
| `↑` | `U+2191` | 3 | `playlists_tab.rs`, `routines.rs`, `songs_dialog.rs` |
| `↓` | `U+2193` | 3 | `playlists_tab.rs`, `routines.rs`, `songs_dialog.rs` |
| `↻` | `U+21BB` | 3 | `practice_rec.rs` |
| `○` | `U+25CB` | 3 | `recall.rs` |
| `←` | `U+2190` | 2 | `licks.rs`, `mod.rs` |
| `❚` | `U+275A` | 2 | `practice_rec.rs` |
| `⊘` | `U+2298` | 2 | `recall.rs` |

**Key glyph inconsistencies observed:**
- Close/delete X: `×` (`U+00D7`, 20× across 9 files) vs. `✕` (`U+2715`, 2× in `recording.rs`, `tabs_drawer.rs`).
- Refresh/reset arrows: `↺` (`U+21BA`, 5× in `recording.rs`) vs. `↻` (`U+21BB`, 3× in `practice_rec.rs`) vs. `⟳` (`U+27F3`, 2× in `recall.rs`, `routines.rs`).
- Mixed icon paradigm: Player/transport/toolbar controls use custom Cairo silhouettes (`src/icons.rs`), while **Recording Session**, **Practice Recording**, **Recall Buffer**, and Practice Hub buttons use inline Unicode symbols (`●`, `▶`, `■`, `⏸`, `☰`, `★`, `☆`, `✎`, `⚡`, `✓`, `⊘`, `○`).

## Part 2 — Live Screenshot Baseline (22 Views)

All screenshots were captured at `1920×900` (except narrow/tiled shots `03` at `1060×900` and `04` at `780×900`) against the live local `Tool - Pneuma` **Song** in headless `sway` (`pixman`) + `GSK_RENDERER=cairo` + `grim`.

### Play + Tabs (Wide, 1920×900)

![Play + Tabs (Wide, 1920×900)](ui-baseline-screenshots/01-play-with-tabs-wide.png)

Full **Player above, Tabs below** hierarchy; 9-icon **Audio Mix** bar centered, **Playback Timeline** with **Scene** spans, single-row controls, **Tab Timeline** showing `5. Electric Bass` and amber **Playhead**.

### Play without Tabs (1920×900)

![Play without Tabs (1920×900)](ui-baseline-screenshots/02-play-compact-no-tabs.png)

Same header and player chrome with **Tab Timeline** collapsed; leaves a tall empty dark canvas below Row 4.

### Play + Tabs Narrow / Tiled (1060×900)

![Play + Tabs Narrow / Tiled (1060×900)](ui-baseline-screenshots/03-play-narrow-tiled.png)

Half-screen width alongside BIAS FX 2: all single-row toolbar icons stay visible without clipping; **Tab Timeline** reflows cleanly to 3 measures per row.

### Play + Tabs Very Narrow (780×900)

![Play + Tabs Very Narrow (780×900)](ui-baseline-screenshots/04-play-very-narrow.png)

Tight width: toolbar groups still fit without overlap, though the central transport cluster sits close to both the left and right clusters.

### BIAS FX 2 Dropdown (`Start`-aligned, 260px)

![BIAS FX 2 Dropdown (`Start`-aligned, 260px)](ui-baseline-screenshots/05-dropdown-bias.png)

Power and show/hide window icons sit immediately below the trigger button (proximity placement); `OUTPUT` footer shows `BIAS stopped` (no PipeWire in isolated capture).

### Sound Dropdown (`Start`-aligned, 220px)

![Sound Dropdown (`Start`-aligned, 220px)](ui-baseline-screenshots/06-dropdown-sound.png)

Compact single-row mute icon, amber slider, and `50%` numeric readout aligned cleanly to the speaker button's left edge.

### Transpose Dropdown (`Start`-aligned, 128px)

![Transpose Dropdown (`Start`-aligned, 128px)](ui-baseline-screenshots/07-dropdown-transpose.png)

Ultra-compact `− [0] +` stepper aligned to the `♯` trigger button.

### Metronome Dropdown (`Start`-aligned, 232px)

![Metronome Dropdown (`Start`-aligned, 232px)](ui-baseline-screenshots/08-dropdown-metronome.png)

Mute/volume slider on top, 5 custom Cairo metronome sound-icon buttons below.

### Tuner Dropdown (`Start`-aligned, 248px)

![Tuner Dropdown (`Start`-aligned, 248px)](ui-baseline-screenshots/09-dropdown-tuner.png)

Note readout placeholder, horizontal cent bar, `A4 440` calibration stepper (`−`/`+`).

### Looper Dropdown (`End`-aligned, 328px)

![Looper Dropdown (`End`-aligned, 328px)](ui-baseline-screenshots/10-dropdown-looper.png)

**Count-In** / **Silent Count-In** toggle, speed slider, start/end nudgers, 4 saved **Loops** with inline `✎`/`×`, and **`ADD FROM SCENE` horizontal strip where Scene `5` clips off the right edge**.

### Scene Editor Dropdown (`End`-aligned, 310px)

![Scene Editor Dropdown (`End`-aligned, 310px)](ui-baseline-screenshots/11-dropdown-scene-editor.png)

Amber auto-switch lightning button, `1 2 3 4` **Scene** indicator row (dimmed while BIAS stopped), 11 **Scene Change Timestamp** rows with colored dots and `−`/time/`+`/`×`.

### Recording Session View (replaces Tabs)

![Recording Session View (replaces Tabs)](ui-baseline-screenshots/12-view-recording.png)

**Recording Loop** pills (`S1 ✓`–`S4 ✓`), waveform with yellow **Recording Start** window, `● Record Loop`, `▶ Backing`, `Count-In (4)`, `BPM`, `Start 2.62s ↺`, DI meter, and 5 **Takes** with green `★ MAIN TAKE` badge. Mixes Unicode glyphs with Cairo icons above.

### Practice Recording Dropdown (`End`-aligned, 430px)

![Practice Recording Dropdown (`End`-aligned, 430px)](ui-baseline-screenshots/13-dropdown-practice-rec.png)

Red `BIAS FX 2 not running` banner with **`Launch BIAS`** CTA, `↻ New Pass` / `Clear`, `▶ Review`, `Mix`/`Both`/`Rec`, `Mute Rec`, blend slider, latency offset nudgers.

### Recall Buffer Dropdown (`Start`-aligned, 480px)

![Recall Buffer Dropdown (`Start`-aligned, 480px)](ui-baseline-screenshots/14-dropdown-recall-buffer.png)

Header `FROZEN 0:00` badge, red banner with **`Launch BIAS FX 2`** CTA (inconsistent with `Launch BIAS` in #13), empty buffer box, `Export File` / `Save as Lick`, filename entry, `FLAC`/`WAV` toggles.

### Practice Hub — Licks Tab (`End`-aligned, 440px)

![Practice Hub — Licks Tab (`End`-aligned, 440px)](ui-baseline-screenshots/15-practice-hub-licks.png)

`Routines`/`Licks` segmented header, search input, `★` fav chip, `Newest` sort, `+` import, `All`/`Bass`/`Guitar` chips; empty state.

### Practice Hub — Routines Tab (`End`-aligned, 440px)

![Practice Hub — Routines Tab (`End`-aligned, 440px)](ui-baseline-screenshots/16-practice-hub-routines.png)

`New routine…` input, amber `+` button, bell cue-chime toggle; empty state.

### Songs Drawer — Catalog Tab

![Songs Drawer — Catalog Tab](ui-baseline-screenshots/17-songs-drawer-catalog.png)

Center overlay with `Catalog` / `Parts` / `Playlists (0)` strip, 4 **Songs** with durations and `▾` expanders, and amber `+ Add / Separate Song` button; **overlays directly over the center of the 9-icon Audio Mix bar**.

### Songs Drawer — Parts (Repertoire) Tab

![Songs Drawer — Parts (Repertoire) Tab](ui-baseline-screenshots/18-songs-drawer-repertoire.png)

**Mastery State** filter chips (`All`, `In Progress`, `Learned`, `Not Started`), `Sort: Suggested`, amber `⚡ 4` queue button, per-**Song** status pills and `+` buttons.

### Songs Drawer — Playlists Tab

![Songs Drawer — Playlists Tab](ui-baseline-screenshots/19-songs-drawer-playlists.png)

`New playlist…` input + amber `+` button, empty state; overlays center of **Audio Mix** bar.

### Separate Audio Mixes Dialog (Transient Window)

![Separate Audio Mixes Dialog (Transient Window)](ui-baseline-screenshots/20-dialog-stem.png)

Centered 520px window (`SOURCE`: `YouTube URL`/`Local File`/`Re-separate`, Title/Slug inputs, `QUALITY`: `SOTA (3-Stage, Best)`/`Fast (Quick Preview)`, progress bar, log box, `Start Separation`/`Close`).

### App Settings Dropdown (`End`-aligned)

![App Settings Dropdown (`End`-aligned)](ui-baseline-screenshots/21-dropdown-app-settings.png)

Window width/height sliders and presets, DI input port, `Launch BIAS FX 2 on start`, `Enable Recall Buffer` (`2m`/`5m`/`10m`), export dir. **Checked `Enable Recall Buffer` uses default GTK blue accent, clashing with Fretline's amber palette.**

### Tabs Settings Inline Popup

![Tabs Settings Inline Popup](ui-baseline-screenshots/22-tabs-settings-popup.png)

URL entry, `Replace .gp`, `×`, `Unroll`, `OFFSET` `−`/`+0.78s`/`+`, and `SYNC ANCHORS` section anchored right below the **Tabs** header bar.
