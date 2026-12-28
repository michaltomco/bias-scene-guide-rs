# Lick Libraries, Practice Routines, and Repertoire Mastery Workflows

**Ticket**: [bias-scene-guide-rs#67](https://github.com/michaltomco/bias-scene-guide-rs/issues/67) (Parent map: [#45](https://github.com/michaltomco/bias-scene-guide-rs/issues/45))
**Branch**: `research/repertoire-lick-library-routines`
**Scope**: Competitive primary-source research and Fretline-grounded architecture options for **Lick** libraries, unified **Practice Routines** (timed drills + timerless setlists), and **Repertoire** mastery roll-ups inside the compact `520px` Play-mode shell.
**Out of Scope**: Multi-pane permanent sidebars, DAW arrangement timelines, cloud sync/collaboration, and algorithmic note-grading.

---

## Executive Summary & Local Codebase Grounding

Fretline already has (or has locked specs for) the core storage, playback, audio capture, and UI primitives needed to support all three pillars without widening the `520px` Play-mode card:

| Capability | Existing / Spec'd Location | Key Symbols / Contracts |
| :--- | :--- | :--- |
| **Song Catalog** & saved **Loops** | `src/song_catalog.rs`, `src/util.rs` | `SongInfo`, `SavedLoop`, `LoopCoord`, `PresetSet`, `TabsCfg`, `atomic_write_json`; catalog lives at `~/Documents/BIAS-FX2/songs/songs.json` (`songs_file_path()`). |
| **Speed Ramp** & **Mastery State** (spec'd in [#54](https://github.com/michaltomco/bias-scene-guide-rs/issues/54)) | `src/speed_ramp.rs` (planned), `src/song_catalog.rs` | `MasteryState` (`New`, `Learning`, `CleanSlow`, `Mastered`), `LoopPracticeStats` (`best_clean_speed_pct`, `practice_time_s`, `last_practiced_at` ISO-8601 UTC), `RampConfig`, `RampSession`, `PracticeTimer` (`5 s` min stint, `30 s` flush). |
| **Recall Buffer** & wet audio seam (spec'd in [#56](https://github.com/michaltomco/bias-scene-guide-rs/issues/56)) | `src/recall_buffer.rs`, `src/audio_io.rs` (planned), `src/util.rs` | `RecallRing` (48 kHz 16-bit stereo `i16`), `export_recall_slice` (pure-Rust `flacenc` FLAC default or WAV with `5 ms` raised-cosine de-click fade), `AudioPlayback` (48 kHz stereo `f32` with start frame, `loop_playback`, progress & completion callbacks), `recall_dir_path()` (`~/Documents/BIAS-FX2/recalls`). |
| Playback, speed & **Transpose** | `src/mpv.rs` | `MpvPlayer`, `MpvSnapshot`, `MIN_SPEED = 0.5` (expanding to `0.25` in #54), `MAX_SPEED = 1.5`, `--audio-pitch-correction=yes`, `@transpose:rubberband`, native A-B loop (`set_ab_loop`). |
| User prefs & card bounds | `src/prefs.rs` | `UserPrefs` in `~/.local/share/bias-guide/state.json` (`state_file_path()`), `MIN_CARD_W = 520`, `DEFAULT_CARD_W = 1040`, `MIN_CARD_H = 420`. |
| Floating dropdowns & Play-mode shell | `docs/ui-map.md`, `AGENTS.md` | Left-side dropdowns (`Sound`, `Transpose`, `BiasSound`, `Metronome`, `Tuner`, and spec'd **Recall Buffer** pill) use `DropdownAlign::Start`; right-side dropdowns (`Edit`, `Looper`) use `DropdownAlign::End`. `Songs` picker (`set_songs_open`, `rebuild_songs_rows`) is the existing catalog browsing overlay. |

---

## Focus 1: **Lick** Library

### Primary-Source Competitive Comparison

| App | Capture & Storage Model | Naming, Tagging & Metadata | Browsing & Auditioning | Primary Source |
| :--- | :--- | :--- | :--- | :--- |
| **Soundslice** ("Clips" & "Slices") | Clips are **bookmarks inside a Slice** (bar range + display preferences + chosen recording source); clicking a Clip activates **Focus Mode** and loops it automatically. Standalone ideas become their own short Slice. | Custom title, practice notes, bar range, preferred recording source/audio track. | Filtered inside the player's **Clips** button; instant loop audition without leaving the Slice. | [Soundslice — Saving specific clips](https://www.soundslice.com/help/en/player/saving-clips/) · [Slices overview](https://www.soundslice.com/help/en/creating/slices/) |
| **Transcribe!** (Seventh String) | Audio remains untouched on disk; **saved loops** and markers live in lightweight text `.xsc` transcription files pointing back to the source media path. | Named loops in the Fx Misc tab; Section/Measure/Beat markers locked to SMPTE time; folders of `.xsc` files double as playlists. | Jump to saved loop, slow down/pitch-shift non-destructively, or use **Speed Up** to ramp tempo. | [Seventh String — Transcribe! FAQ](https://www.seventhstring.com/xscribe/faq.html) · [Markers & Sections](https://www.seventhstring.com/xscribe/markers.html) |
| **BIAS FX 2** ("Rewind") | Continuous rolling buffer (5 / 10 / 15 min) with ~10 s silence auto-pause; exports trimmed audio as standalone **WAV** files. No built-in tagged phrase library after export. | Manual file save dialog; no instrument, key, BPM, or **Preset** back-link stored with exported WAVs. | Scrub/trim/play inside the Rewind tab before export; once exported, files live outside BIAS FX 2. | [Positive Grid — BIAS FX 2 Rewind](https://help.positivegrid.com/hc/en-us/articles/11590665107981-Rewind-Feature-in-BIAS-FX-2-Desktop) |
| **Ableton Live Browser** | Audio clips/samples stored as files on disk (`.wav`, `.aif`, `.alc`); user tags & 7-color **Collections** persist separately as `.xmp` sidecars inside `User Library/Ableton Folder Info`. | 7 customizable color Collections (keys `1`–`7`, `0` clears), Quick Tags, Filter View categories, and saved custom sidebar labels. | Single-click **Preview** switch (speaker icon) + inline waveform preview tab; optional tempo-synced loop audition. | [Ableton Live Manual — Working with the Browser](https://www.ableton.com/en/live-manual/12/working-with-the-browser/) · [Collections](https://www.ableton.com/en/live-manual/12/working-with-the-browser/#collections) |
| **Logic Pro Loop Browser** | Apple Loops & user sounds indexed with tag metadata; user-added files can be edited via **View Info → Edit** without altering audio files. | Tag taxonomy: **Instruments, Genres, Moods, Descriptors**, plus a one-click **Favorites** (heart) flag and natural-language search. | Click-to-audition automatically plays (and optionally syncs to project tempo/key); click again or press `Space` to stop. | [Apple Support — Logic Pro Loop Browser](https://support.apple.com/guide/logicpro/use-the-loop-browser-lgcp1f6d9b1b/mac) · [Favorites & Filters](https://support.apple.com/guide/logicpro/search-and-filter-loops-lgcpb198b44c/mac) |
| **Moises** | Section-level loops (`Intro`, `Verse`, `Chorus`) attached to uploaded stem-separated tracks; no standalone unseparated phrase library. | Automatic section labels; per-track tempo, key, and pitch settings saved per user. | One-tap loop of detected sections with smart metronome following speed changes. | [Moises Help — Loop Sections](https://help.moises.ai/) |

### Key Patterns & Fretline Design Options

1. **Why a standalone Lick library (never extending `SongCatalog` as fake Songs)**:
   - A **Song** in `SongCatalog` expects stem-separated **Audio Mixes** (`full`, `no_bass`, `bass`, etc.), **Scene Change Timestamps**, **Preset Sets**, and optional **Tabs**. Shoving a 6-second **Recall Buffer** capture into `songs.json` pollutes stem separation, **Preset** matching, and **Repertoire** readiness counts.
   - **Recommended storage layout**: dedicated directory `~/Documents/BIAS-FX2/licks/` (`licks_dir_path()` in `src/util.rs`, mirroring `songs_dir_path()` and `recall_dir_path()`):
     - Audio files: `<id>-<slug>.flac` (default, written via the pure-Rust `flacenc` pipeline from #56 at 48 kHz 16-bit stereo with `5 ms` de-click fades) or `.wav`.
     - Metadata index: `licks.json` persisted via existing `atomic_write_json`.
   - **Trade-off vs. sidecar `.json` per audio file**: Ableton's `.xmp` sidecars survive external file moves better, but a single `licks.json` index loads instantaneously in memory for filtering/sorting inside the `520px` popover, matches `songs.json` conventions, and makes **orphan-file hygiene** trivial:
     - On library open (or explicit verify), reconcile `licks.json` against `licks/*.{flac,wav}`:
       - Entry whose file is missing → flag as `missing_file` (don't silently delete metadata — user may have moved it, or offer one-click remove).
       - Audio file not referenced in `licks.json` → surface as an unindexed importable file or allow dragging/dropping files into `licks/` to auto-register.

2. **Recommended minimal `Lick` schema** (pure-Rust struct, zero GTK dependencies):
   - `id: String` (stable UUID/slug-safe key, so **Practice Routines** can reference `Lick` items cleanly)
   - `title: String` (defaults from **Recall Buffer** filename template)
   - `file: String` (relative filename inside `licks/`, e.g., `my-blues-turnaround.flac`)
   - `duration_s: f64`
   - `created_at: String` (ISO-8601 UTC, reusing #54's civil-from-days helper)
   - `instrument: Option<String>` (`"bass" | "guitar"` — pre-filled from active **Preset**'s instrument)
   - `tuning: Option<String>` (e.g., `"E Standard"`, `"Drop D"`, `"BEADG"`)
   - `key: Option<String>` (optional freeform/normalized tag, e.g., `"Am"`, `"F#"`)
   - `bpm: Option<u16>` (optional)
   - `tags: Vec<String>` (lightweight flat tags; no Ableton-scale nested ontology)
   - `favorite: bool` (Logic Pro-style quick star/heart filter)
   - `preset_uuid: Option<String>` (linked **Preset** from active BIAS FX 2 state on capture)
   - `song_slug: Option<String>` (optional linked **Song** if captured while a **Song** was loaded)
   - `practice: Option<LoopPracticeStats>` (optional reuse of #54's `MasteryState` + `best_clean_speed_pct` + `practice_time_s` + `last_practiced_at` so **Licks** can appear in **Practice Routines** with uniform tracking)

3. **Direct "Save as Lick" handoff from Recall Buffer (#56)**:
   - In the **Recall Buffer** popover's bottom export rail, add a secondary compact action **`Save as Lick`** next to **`Export`** (or a split/mode action).
   - It reuses `export_recall_slice` verbatim to write into `licks_dir_path()`, pre-fills `song_slug` (loaded **Song**), `preset_uuid` (active **Preset**), `instrument`, and `duration_s`, and opens a lightweight inline title/tag row without leaving the popover.

4. **Playback engine: `AudioPlayback` vs. `mpv` for Licks**:

   | Engine | Speed Control (Slow-Down / **Speed Ramp**) | Pitch Correction / **Transpose** | Startup & Memory | Recommendation |
   | :--- | :--- | :--- | :--- | :--- |
   | **`AudioPlayback` (#56)** | Not built-in (raw 48 kHz `pw-cat` PCM stream) | None | Instant, zero IPC, ideal for quick audition inside **Recall Buffer** | Good only for 1× hover/click audition previews. |
   | **`MpvPlayer` (`src/mpv.rs`)** | Native `0.25×–1.50×` (#54) with `--audio-pitch-correction=yes` | Native `@transpose:rubberband` (`-12..+12` st) | Already running in Play mode; loading a local FLAC/WAV replaces active media with zero extra daemon | **Use `MpvPlayer` for practicing a Lick** (slow-down, looping, **Transpose**, optional **Speed Ramp**); optionally use `AudioPlayback` only for quick non-destructive preview while a **Song** stays paused. |

   - Practical rule: clicking a **Lick**'s `Play/Preview` button auditions it quickly (pausing any active **Song**); clicking **`Practice`** (or loading it from a **Practice Routine**) hands it to `MpvPlayer` so **Looper**, speed slider, **Speed Ramp**, and **Transpose** all work identically to a **Song**.

5. **Fitting inside the `520px` Play-mode shell**:
   - **No permanent sidebar.** Surface **Licks** as a tab/filter segment inside the existing `Songs` picker overlay (`Songs | Licks | Routines | Repertoire`) or a dedicated compact dropdown toggled from the `Songs` picker header — keeping the Play card header uncluttered with zero new permanent rows.

---

## Focus 2: **Practice Routines** (Timed Drills & Timerless Setlists)

### Primary-Source Competitive Comparison

| App | Queue Model | Timer / Pacing Behavior | Transition & Preset Automation | Session Summary | Primary Source |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **JustinGuitar Practice Assistant** | Ordered list of custom or lesson-derived items (drills + repertoire **Songs**). | Per-item countdown timer (e.g., 1 min, 3 min, 10 min); audible alert at `0:00` moves player through the routine. | Manual transition to next item; built-in metronome and note box stay in workspace. | Logs scores (e.g., One Minute Changes) and historical practice totals over time. | [JustinGuitar — Practice Assistant](https://www.justinguitar.com/modules/practice-assistant) · [Grade 1 Practice Routine](https://www.justinguitar.com/guitar-lessons/grade-1-practice-routine-b1-109) |
| **Modacity** | Customizable practice playlists / routines of discrete items (scales, pieces, excerpts). | Active per-item timer (target duration or open-ended elapsed tracking). | Smooth next-item progression prompt when timer finishes or user marks item done. | Post-item 1–5 self-rating, notes, and audio recording history. | [Modacity App Overview](https://www.modacity.co/) · [Double Bass HQ Review (workflow)](https://doublebasshq.com/2020/08/modacity-practice-app-review/) |
| **Fender Play / Yousician** | Guided paths & custom collections/favorites; micro-session framing (e.g., Fender "3×10" 10-min blocks). | Yousician auto-tracks daily session length (~17 min avg) + reminders; Fender Play uses lesson-scoped practice sessions. | Guided next-step progression inside lesson flow; manual song picking in collections. | Completion %, bronze/silver/gold accuracy stars (Yousician). | [Fender Play Support](https://play-support.fender.com/) · [Yousician Practice Mode](https://support.yousician.com/) |
| **BandHelper** | Ordered setlists of **Songs** with optional backing tracks and attached **MIDI Presets**. | Timerless live flow by default, with optional **Auto-Advance Through Songs** in App Control. | Automatically sends registered **MIDI Program Change / Bank Select** presets on song selection (zero tap-dancing). | Live performance logs & setlist duration estimates. | [BandHelper — Sending MIDI](https://www.bandhelper.com/doc/sending_midi.html) · [App Control](https://www.bandhelper.com/doc/app_control.html) |
| **OnSong** | Ordered setlists of charts/sections; **Flow** arranges sections dynamically; **Timeline** syncs to backing tracks. | Timerless manual swipe/pedal advance, or timeline-driven cueing. | Fires outgoing MIDI PC/CC commands automatically on song change or section header jump. | Live setlist notes and metadata. | [OnSong Docs — MIDI](https://onsongapp.com/docs/) · [Flow & Timeline](https://onsongapp.com/docs/) |
| **Moises Setlists** | Ordered collaborative playlists of stem-separated tracks (up to 7 members). | Timerless play-through queue; each user keeps independent mix/pitch settings. | Manual track selection; no external amp/pedal **Preset** switching. | None (lightweight shared song queue). | [Moises Help — Setlist Collaboration](https://help.moises.ai/) |

### Key Patterns & Unified Fretline Model

1. **One ordered-queue model serves both structured practice and timerless setlists**:
   - A **Practice Routine** is simply a named, persisted `Vec<RoutineItem>` where each item has an **optional** `target_duration_s: Option<u32>`.
     - All items have `target_duration_s: Some(...)` → behaves like a timed JustinGuitar / Modacity practice session.
     - All items have `target_duration_s: None` → behaves like a timerless BandHelper / OnSong / Moises play-through setlist.
     - Mixed items → e.g., 3-minute **Lick** warmup, 5-minute **Loop** drill with **Speed Ramp**, then two timerless full **Song** run-throughs.
   - **Persistence**: `~/Documents/BIAS-FX2/routines.json` (via `atomic_write_json`, parallel to `songs.json` and `licks.json`). Keeps `songs.json` untouched and handles cross-entity references cleanly.

2. **Recommended `RoutineItem` variants**:
   - `Song { slug: String, preset_uuid: Option<String>, preset_set_id: Option<String> }`
   - `Loop { song_slug: String, loop_id: String, preset_uuid: Option<String>, preset_set_id: Option<String>, start_ramp: bool }`
   - `Lick { lick_id: String }`
   - Shared item fields: `id: String`, `target_duration_s: Option<u32>`, `note: String` (one-line cue such as *"Focus on alternate picking"* or *"Clean transitions into Chorus"*), `auto_play: bool`.
   - **Dangling-reference resilience**: if a referenced **Song**, **Loop**, or **Lick** is deleted or renamed, keep the row rendered dimmed with a `Missing` badge + one-click `Skip` / `Remove` rather than crashing or silently dropping items.

3. **Soft-cue timer expiry (never mid-bar yank)**:
   - Hard auto-advance abruptly stops a musician mid-phrase when a countdown hits `0:00`.
   - **Recommended default**: **soft-cue expiry** — when `elapsed_s >= target_duration_s`, emit a gentle visual badge (amber progress ring/pill `Done · Next ▸`) and optional short cue tone (respecting `metronome_volume` / mute). Playback keeps running until the user taps **`Next`**, presses a hotkey, or finishes the current pass/song.
   - Offer an opt-in per-routine `advance_mode: SoftCue | AutoAtBoundary` (where `AutoAtBoundary` waits for the current **Loop** wrap or **Song** end before advancing, never cutting a note in half).

4. **Clean Preset / Song / Loop transitions on item advance**:
   - Borrowing directly from BandHelper and OnSong's "fire preset on song selection" pattern:
     1. Flush pending `PracticeTimer` stats (#54) for the outgoing **Loop** / **Lick**.
     2. Disarm any active **Speed Ramp** session and stop any **Count-In** cleanly.
     3. Load the target **Song** (or **Lick**) in `MpvPlayer`.
     4. Apply the item's **Preset** or **Preset Set** override (if specified; otherwise fall back to the **Song**'s default/last-used **Preset**, avoiding redundant MIDI Program Change sends if already active).
     5. If `RoutineItem::Loop`, enable Looper on `loop_id` (and optionally arm **Speed Ramp** if `start_ramp == true`).
     6. If `RoutineItem::Lick` has `preset_uuid`, switch BIAS FX 2 to that **Preset** so the player's tone immediately matches the captured phrase.
   - **Lightweight end-of-session summary**: when the queue finishes (or user ends the routine early), show a compact inline card inside the routine overlay: total real time practiced, items completed vs. skipped, and one-click **Mark Clean** / **Mastery State** bump buttons for any practiced **Loops** (echoing Modacity's quick reflection step without forcing a mandatory survey).

5. **Fitting inside the `520px` Play-mode shell**:
   - While a **Practice Routine** is **inactive**: zero permanent chrome on the Play card; create/edit/start routines from the `Routines` tab inside the `Songs` picker overlay.
   - While a **Practice Routine** is **active**: reuse the Play card's existing centered Row 3 `meta` slot (or a single slim dismissible queue strip inside the Looper/Routine banner) showing `2/5 · Chorus · 1:42/3:00 [▸]`, yielding to **Count-In** cues exactly like #54's **Speed Ramp** pill.

---

## Focus 3: **Repertoire** Overview

### Primary-Source Competitive Comparison

| App | Readiness / Mastery Model | Recency / Spaced Repetition Signal | Filtering & "What to Practice Next" | Primary Source |
| :--- | :--- | :--- | :--- | :--- |
| **Modacity** | 1–5 self-assessed mastery rating per item, plus accumulated practice time and dated audio history. | Last practiced timestamp and session history log highlight neglected items. | Sort/filter routines and items by rating or time spent to focus weak spots. | [Modacity App Overview](https://www.modacity.co/) · [Double Bass HQ Review](https://doublebasshq.com/2020/08/modacity-practice-app-review/) |
| **Anki / FSRS** (DSR memory model) | Tracks **Stability** ($S$: days for recall to fall 100% → 90%), **Difficulty** ($D$), and **Retrievability** ($R$: current recall probability). | Dynamically computes overdue items when $R$ drops below target retention (e.g., 90%). | Single actionable "Due" queue ranked by urgency rather than forcing users to inspect every item. | [FSRS4Anki Wiki — The Algorithm](https://github.com/open-spaced-repetition/fsrs4anki/wiki/The-Algorithm) · [Anki Manual — FSRS](https://docs.ankiweb.net/deck-options.html#fsrs) |
| **JustinGuitar Repertoire** | Qualitative song readiness (learning, can play along, memorized/performance-ready) emphasized as ~50% of session time. | Explicit separation between **active learning** songs and **maintenance** songs to prevent forgetting old songs. | Keep a compact set of maintenance songs cycling through routines alongside new songs. | [JustinGuitar — Practice Assistant](https://www.justinguitar.com/modules/practice-assistant) · [Grade 1 Routine](https://www.justinguitar.com/guitar-lessons/grade-1-practice-routine-b1-109) |
| **Guitar Pro 8** | File-centric library (`Recent` + pinned files + local folders + `mySongBook` favorites). | Recency via `Recent` list; no built-in per-section mastery roll-up or staleness alert. | Pin key songs, filter `mySongBook` by difficulty/genre/instrument. | [Guitar Pro 8 User Guide](https://support.guitar-pro.com/hc/en-us) |

### Key Patterns & Fretline Roll-Up Design

1. **Derive Song-level Repertoire readiness from #54's per-Loop stats (zero redundant state)**:
   - Never ask users to manually maintain a *second* mastery state at the **Song** level when the **Song** already has saved **Loops** with `MasteryState` (`New`, `Learning`, `CleanSlow`, `Mastered`), `best_clean_speed_pct`, `practice_time_s`, and `last_practiced_at`.
   - **Recommended roll-up rules** (pure function over `SongInfo`):
     - **With ≥ 1 saved Loop**:
       - `song_mastery`: **weakest-link roll-up** across the **Song**'s **Loops**:
         - `Mastered` iff *all* **Loops** are `Mastered`.
         - `CleanSlow` iff *all* **Loops** are `>= CleanSlow` (at least one `< Mastered`).
         - `Learning` iff *any* **Loop** is `>= Learning` (or has `practice_time_s > 0`).
         - `New` otherwise.
       - `loop_counts`: e.g., `2/4 mastered` (compact fraction pill so a song with 3 `Mastered` loops and 1 `Learning` solo clearly communicates *why* it isn't `Mastered` yet).
       - `min_best_clean_speed_pct`: lowest `best_clean_speed_pct` among loops (or `None` if any loop lacks one — avoids hiding a slow bottleneck behind an average).
       - `total_practice_s`: sum of `practice_time_s` across all loops.
       - `last_practiced_at`: **most recent** ISO-8601 timestamp across all loops (determines **staleness**).
     - **With 0 saved Loops**:
       - Do **not** hide the **Song** from **Repertoire**, and do **not** falsely label it `New` forever if the user plays it end-to-end.
       - Report `No loops` / `Unsegmented` explicitly in the readiness badge, with a lightweight optional song-level fallback (`practice_time_s`, `last_practiced_at`, and manual `MasteryState` stored only when `loops.is_empty()`), or simply surface a one-click **`Add Loop`** / **`Play`** affordance and keep it sortable by `Last played`.

2. **Lightweight staleness buckets (FSRS intuition without FSRS math)**:
   - Full FSRS (`S`, `D`, `R` parameter optimization) is overkill for a desktop guitar/bass app with no pass/fail flashcard grading cadence.
   - Instead, borrow the *core insight* — **decaying confidence since last practice, scaled by Mastery State** — as a simple, deterministic staleness rule in pure Rust:

   | **Mastery State** | Fresh | Due Soon (Amber) | Stale / Rusty (Alert) |
   | :--- | :--- | :--- | :--- |
   | `New` / `Learning` | `<= 2 days` | `3–5 days` | `>= 6 days` (or never practiced) |
   | `CleanSlow` | `<= 5 days` | `6–10 days` | `>= 11 days` |
   | `Mastered` | `<= 14 days` | `15–29 days` | `>= 30 days` |

   - Because `Mastered` songs tolerate longer intervals than `Learning` songs, this naturally separates *active woodshedding* from *repertoire maintenance* (matching JustinGuitar's philosophy and FSRS's Stability intuition) in ~15 lines of pure Rust with zero external crates.

3. **Actionable "What to practice next" filters & sorts (inside `520px`)**:
   - **Quick filter chips** (single scrollable row, matching compact `520px` width):
     - `All` · `Needs Work` (`Learning` / `CleanSlow` / stale) · `Rusty` (due/stale `Mastered` songs for maintenance) · `Unstarted` (`New` or `No loops`)
   - **Sort selector**:
     - `Suggested` (deterministic priority: due/stale `Learning` & `CleanSlow` first → rusty `Mastered` → `New` → fresh `Mastered`)
     - `Most Rusty` (oldest `last_practiced_at` first)
     - `Weakest` (`New` → `Learning` → `CleanSlow` → `Mastered`, breaking ties by `min_best_clean_speed_pct`)
     - `Title` (alphabetical)
   - **One-tap actions on each Repertoire row**:
     - Tap row → jump straight to the **Song** (or directly to its **weakest/stalest Loop** with a secondary chip like `Solo · 75%`).
     - `+ Queue` button → append the **Song** or weakest **Loop** to the active/draft **Practice Routine**.
   - **Catalog-wide summary header**: single compact strip (e.g., `4 Mastered · 3 In Progress · 2 Rusty · 1.8h total`) — no charts, no multi-pane dashboards.

---

## Cross-Cutting Recommendations & `520px` Shell Architecture

All three features fit cleanly into Fretline's existing architecture without adding permanent chrome to the main Play card:

1. **Pure-Rust domain modules (zero GTK/Cairo/PipeWire deps)**:
   - `src/lick_library.rs` — `Lick`, `LickCatalog`, filtering/tagging, orphan-file reconciliation, JSON persistence (`~/Documents/BIAS-FX2/licks/licks.json`).
   - `src/practice_routine.rs` — `PracticeRoutine`, `RoutineItem`, timer/soft-cue state machine, session summary accumulator, JSON persistence (`~/Documents/BIAS-FX2/routines.json`).
   - `src/repertoire.rs` — pure read-only roll-up functions over `&[SongInfo]` (`SongReadiness`, staleness bucket, `Suggested` sort, summary counts). Zero new required persistence file for **Songs** with **Loops**.
2. **Reuse existing UI surface (`Songs` picker overlay)**:
   - Add a compact 4-segment mode strip at the top of the existing `Songs` overlay: **`Songs` | `Repertoire` | `Licks` | `Routines`**.
   - Everything stays strictly inside `MIN_CARD_W = 520` (`520px`) with zero new permanent rows on the Play card.
   - Only transient active-session pills (**Speed Ramp** from #54, **Practice Routine** progress) appear in the existing Row 3 `meta` slot, yielding to **Count-In**.
3. **Recommended implementation order (dependency-minimal)**:
   1. **#54** (**Speed Ramp** & **Mastery State**) + **#56** (**Recall Buffer** & `AudioPlayback`) — already spec'd and provide the data & audio foundations.
   2. **Repertoire** (`src/repertoire.rs`) — smallest delta; pure read-only roll-up immediately lighting up #54's per-**Loop** stats.
   3. **Lick Library** (`src/lick_library.rs`) — plugs directly into #56's `export_recall_slice` via `Save as Lick`.
   4. **Practice Routines** (`src/practice_routine.rs`) — ties together **Songs**, **Loops**, and **Licks** into one ordered queue.
