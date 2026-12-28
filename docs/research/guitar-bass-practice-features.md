# Guitar & Bass Practice Features, Tab Re-Tuning, and Rolling Audio Recall

**Ticket**: [bias-scene-guide-rs#51](https://github.com/michaltomco/bias-scene-guide-rs/issues/51) (Parent map: [#45](https://github.com/michaltomco/bias-scene-guide-rs/issues/45))
**Branch**: `research/guitar-bass-practice-features`
**Scope**: Practice mechanics, ear training, **Tabs** re-tuning, synchronous **Take** playback, and rolling audio recall grounded in the current Rust + GTK4 + PipeWire + BIAS FX 2 codebase.
**Out of Scope (explicitly excluded)**: Fretboard visualizers and chord/scale/interval tab overlays.

---

## Executive Summary & Local Codebase Grounding

The current codebase already contains strong foundational primitives for all five areas:

| Capability | Existing Repo Location | Key Symbols / Limits |
| :--- | :--- | :--- |
| Live DI pitch detection | `src/tuner.rs` | `TunerEngine`, `detect_pitch_yin`, `PitchTracker`, `freq_to_note`, `midi_to_freq`; `INPUT_SR = 48_000.0`, `DECIM = 2` (`WORK_SR = 24_000.0`), `HOP_48K = 768` (16 ms), `WIN_24K = 2048` (85.33 ms), `MIN_VALID_FREQ = 27.0` Hz (~low A0, covers 5-string bass low B0 ≈ 30.87 Hz) to `MAX_VALID_FREQ = 1250.0` Hz, `YIN_THRESHOLD = 0.15` (fallback `0.24`), RMS/peak noise gate (`-54 / -46 dBFS` open, `-60 / -52 dBFS` close), `pw-cat --record --latency=16ms` + `pw-link`. |
| Beat-aligned loops & metronome | `src/metronome.rs`, `src/song_catalog.rs` | `BeatGrid`, `BeatGridStep`, `build_beat_grid_from_tabs`, `build_beat_grid_from_beats`, `metric_beats_per_bar`, `SavedLoop`, `LoopCoord`. |
| Song playback, speed & transpose | `src/mpv.rs` | `MpvPlayer`, `MpvSnapshot`, `MIN_SPEED = 0.5`, `MAX_SPEED = 1.5`, `DEFAULT_SPEED = 1.0`, `MIN_TRANSPOSE = -12`, `MAX_TRANSPOSE = 12`; uses `mpv` IPC with `--audio-pitch-correction=yes`, `--ao=pipewire`, `--audio-buffer=0.05`, and `@transpose:rubberband=engine=finer:formant=preserved:pitch-scale=...`. |
| Tabs data model & rendering | `src/gp_parser.rs`, `src/tab_view.rs` | `TabScore`, `TabPart` (`is_fretted`, `is_percussion`, `string_count`, `tuning_midi`, `tuning_labels`), `TabMeasure`, `TabBeat`, `TabNote` (`string`, `fret`, `midi`, `tied`, `dead`, `ghost`, `hopo`, `slide`, `vibrato`, `bend`, `palm_mute`), `transpose_tuning_labels` (label-only shift), `TabCanvas` (Cairo row cache keyed by `RowSig`). |
| Audio Mixes & catalog | `src/song_catalog.rs` | `ALL_TRACK_MODES` (`full`, `no_bass`, `bass`, `no_guitar`, `guitar`, `no_vocals`, `vocals`, `no_drums`, `drums`), `TabsCfg`, `SavedLoop`. |
| Dry DI capture & playback | `src/rec_audio.rs`, `src/rec_engine.rs` | `SR = 48_000`, `REC_CHUNK_FRAMES = 768` (16 ms), `load_flac_window_stereo_f32` (via `claxon`), `load_wav_stereo_f32`, `load_mono_f32`, `compute_take_stats`, `find_di_input_port`, `LoopRecorderEngine` (`pw-cat --record --latency=20ms` + `pw-cat --playback --latency=20ms`), `PreviewPlayer`, dedicated `run_take_saver` thread. |
| BIAS FX 2 PipeWire routing & volume | `src/bias_audio.rs`, `src/instrument_audio.rs` | `parse_pw_links`, `plan_missing_bias_links`, `start_bias_audio_route_watcher` (suppresses healing when `reamp_play_` / `reamp_rec_` ports exist), `InstrumentAudioWorker` (`wpctl` stream volume/mute for `BIAS FX 2_x64`). |

---

## Focus 1: Progressive Speed-Ramping ("Riff Repeater") & Mastery Tracking

### Competitive Primary-Source Comparison

| App | Acceleration Trigger | Start / Cap Range | Step Size | Repeats per Step | Count-In / Misc | Primary Source |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Soundslice** ("Speed training…") | Fixed loop count | User initial % → final % (or BPM in synthetic playback) | User increment (e.g., 5% or 10%) | Configurable (`Each speed plays: N times`) | Optional count-in before each loop; works on real audio, video, and synthetic playback | [Soundslice Speed Training Docs](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQFeA1lwtDcT4NHa6-FbRGmyiz4baihIlIpCT22Vf8ha6AnByyM893RJHk2cVND3HlyxagGLwmslKTbKuwowf8kmKKzdi_kAdN46h83HSM8F8HTpc3ml2w7mQs3Ugb7b7MuNpVlodrTUiCqH0vFHkU3nFeFhCIvYZQn_) |
| **Guitar Pro 8** ("Progressive Speed") | Fixed loop count | 10% – 300% | Configurable increment coefficient | Configurable repetition count | Non-destructive to the score; pairs with bar selection looping | [Guitar Pro 8 Progressive Speed](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQFVmDC7sFHEwWfBDSfecOpOS5dfCpOU5sic0CayGIWIX2fB5caVPkws1Rr98XjED1vvbdO_hGZtHneMvjhi8SfKKs9dDZnBXURgjrJfQdE95feC33ie6OycAYzZjO2KtWWPw4sjxSL3vXoyGpnoCQ==) |
| **Songsterr Plus** | Manual speed slider (no auto-ramp documented in core tier) | Slow-down down to ~15%–50% | Manual | Manual A/B measure loop | Configurable 1–15s count-in; pitch shift; solo/mute mixer | [Songsterr App Store Listing](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHNk_8yGmAR-PaU5SN6snNbWLOzLu4TmV8g-RMCFmUxLFZDeVhdbO5chT5ELzNHjAEpTD4NZBNYMejAhoNUYpwkoFy1IW_evshHCSniNh8e5Yy30vv--e-qRiFgo0egV3Ti1MWjIv78SlrMvxot2R9k73nZ5dB_62c3Dg==) |
| **Rocksmith** ("Riff Repeater") | Performance-gated (`Speed Up` + `Rate`/`Miss Tolerance`) | Manual baseline → 100% | Automatic step-up on clean passes | Configurable consecutive clean passes (e.g., 1, 2, 3, 5) | Combines speed + Dynamic Difficulty note density; `Off` locks speed & level | [Ubisoft Support — Riff Repeater](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGTBcFeAyIdjGhkbQSFu_Fb_r5U1aE_J3MlWBoF9bVt0ZqywCG6H9Fs1nDVDyIBA0dVYqogEUmcBGis6acyMuusQg9d2vw6VAB2umZmeNIKZnRNY0FWt8zBZQDaKJwsP0jdBHwQuv2775pXnhyP7sERzXwpsSutsFihlNXTiwj_jePxxYaPWlrvshHdJHjovTTLTU0GRj-lISBHwvimWxSVjPfvAi3DOREc55-eW1Hs31U=) |
| **Transcribe!** ("Speed Up") | Repeat count **or** elapsed seconds at each speed | User start → target | Configurable | Repeats or seconds; pause/resume preserves state; `.xscscpt` automation scripts for multi-loop routines | Remembers settings between sessions | [Seventh String — Speed Up](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHp0wuChTGVKJfYcDZeTt2f9nMCx_GVnLwuaCLgEJky8FMPXbWtA_exus4PXBgMJU7sOpHhNjnt0d9it15M-AMiVWelHToEd9UQgZoGK0J7nhre_n8dajXDah6wQkDfdAeNyoQ0mWjUvzKjv6pbgR-UEo8=) |
| **Moises** | Manual tempo/BPM control | Variable (Pro/Premium unlimited) | Manual | AI-detected section loops (`Intro`/`Verse`/`Chorus`) | Smart metronome dynamically follows tempo changes; stem mute/isolate; count-in | [Moises Loop Sections](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGeCprfRJlTksRW8GpRW0n1pxsax7vJlG9zyi9DJVC87-gGcbLZ2tiYixOvg43gT8hjTfqeZ7W8PbzdkXaFlEYbG-EoUL0t-v7ge2UUEVPuAtQLPZWIWUrAEvvtCQlUulpD5OkvEU_DK) |

### Key Patterns & Technical Feasibility

1. **Deterministic loop-based ramping (no real-time grading required)** fits our architecture immediately:
   - `MpvPlayer` (`src/mpv.rs`) already supports live speed updates (`set_speed`, currently clamped to `MIN_SPEED = 0.5` .. `MAX_SPEED = 1.5`, extensible if slower practice like `0.25` is desired) with `--audio-pitch-correction=yes`.
   - `SavedLoop` (`src/song_catalog.rs`) and `BeatGrid` (`src/metronome.rs`) already define beat-aligned loop boundaries.
   - Detecting loop wrap (`pos` crossing back from near `loop_b` to `loop_a`) can drive a pure state machine: `{ start_speed, target_speed, step_pct, repeats_per_step, count_in_each_step, rep_counter }`, with **optional** overshoot cap (e.g., 105–110% for speed bursts, matching Guitar Pro 8 / Transcribe!).
2. **Count-In integration**: `GLOSSARY.md` already distinguishes normal vs. **Silent Count-In** before a **Loop** start. Soundslice's "Play a count-in before each loop" maps directly to our existing click engine (`src/metronome.rs`).
3. **Section mastery & practice timer tracking** (per `SavedLoop` in `Song Catalog`, without gamified note-grading):
   - Simple, honest **self-assessed mastery states** per **Loop** (e.g., `New` → `Learning` → `Clean Slow` → `Full Speed`), plus persisted `best_clean_speed_pct`, `total_practice_s`, and `last_practiced_at` timestamp.
   - Unlike Rocksmith (which needs polyphonic chord detection and chart-level dynamic difficulty), self-assessed + speed-milestone tracking works equally well for **Songs** with and without **Tabs**, and never mis-scores bends, palm mutes, or bass harmonics.

---

## Focus 2: Guitar & Bass Ear-Training Modes

### Pedagogy & App Patterns

Modern ear-training tools for fretted instruments emphasize bridging **aural input → physical execution** rather than abstract multiple-choice quizzes:

- **Call-and-Response loop** (*ReelEar*, *Relative Train*, *EarMaster*): play a prompt → short internalization pause → player responds on their physical guitar/bass → live pitch detection grades the response ([EarMaster](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQFHvhsPZ_GLOUyYoFT_NwPwvG1LQ-ZxPPWstlPQmljocCvBoDgbHbkCvy4sNCYwc8WeuCzx9ex2aYdV3B9TwpGPk7i70GFNdl0bzDXhCqtHfg==), [Relative Train](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHe1s6ENNOzKJMLwgwsT6Lo-10pbbxh8F1FaMaqhJIbagVC3nhIJdwfTiJYJ1_OzN65ZAeeSYltTrlczxA_qhSBnG46Rxv1mIarIhJmP6kHyXROT4evGbPRmMzPAgozvy5QXOkqQSNVvw==), [ReelEar](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGut2CZ5J5pLZkug1pDsaRB9p9D9WpdOjctXqAobAnrAEm26OEvy-xaZvyVZva8jkcMT7TnO7O_oGL_njyTsBOC7Z2J2DV1hgsySCOmVlz8d1xOFZxgiPowwcNVA83LZ9n5fGo=)).
- **Functional pitch (scale degrees)** over isolated intervals: training against a sustained tonic drone or the **Song**'s key context builds faster real-world recognition for bass lines and melodies than out-of-context interval quizzes ([Relative Train](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHe1s6ENNOzKJMLwgwsT6Lo-10pbbxh8F1FaMaqhJIbagVC3nhIJdwfTiJYJ1_OzN65ZAeeSYltTrlczxA_qhSBnG46Rxv1mIarIhJmP6kHyXROT4evGbPRmMzPAgozvy5QXOkqQSNVvw==)).
- **Audio-isolation transcription drills**: listening to an **Isolated Bass** or **Isolated Guitar** mix, finding the pitch/riff by ear, then switching to `No Bass` / `No Guitar` or `Full` to verify in context.

### Technical Feasibility with `src/tuner.rs` & **Audio Mixes**

Our `TunerEngine` (`src/tuner.rs`) already uses monophonic YIN pitch detection at `48 kHz → 24 kHz` with a `16 ms` hop (`HOP_48K = 768`) and `27.0–1250.0 Hz` range — **covering 4- and 5-string bass (B0 ≈ 30.87 Hz, E1 ≈ 41.20 Hz) through guitar high E-string upper frets (D6 ≈ 1175 Hz)**.

Modes that fit **without** polyphonic pitch detection or fretboard visualizers:

1. **Single-Note & Interval Call-and-Response**: app synthesizes a reference tone (or plays a note from a clean synthesized drone/pluck), waits for the player to match the target MIDI note (or interval above a played root) via `TunerEngine::start(...)` within a configurable tolerance (e.g., `±25–35 cents` held for `150–250 ms` to reject transient pick attack).
2. **Song-Anchored Bass/Guitar Riff Isolation**: leverages existing `ALL_TRACK_MODES` (`src/song_catalog.rs`). Plays a **Loop** in `Isolated Bass` or `Isolated Guitar` mode (optionally slowed down via `MpvPlayer::set_speed`), hides the **Tab Timeline** notation until the user clicks "Reveal", then switches to `No Bass` / `No Guitar` to play back over the band.
3. **Blind Pitch-Match / Intonation Check**: plays a target pitch (respecting `A4` calibration from `tuner.rs`) and tracks how quickly and accurately the player bends or frets into tune.

**Limitations to respect**:
- `detect_pitch_yin` is **monophonic only** — chords, double-stops, and heavy string bleed cannot be graded reliably via `tuner.rs`.
- Attack transients and low-B bass fundamentals have slightly higher latency (~85 ms analysis window `WIN_24K = 2048` at 24 kHz), so grading windows should debounce by holding a stable reading for several consecutive hops rather than firing on the first frame.
- `TunerEngine` reads the **dry DI** port (`find_di_input_port`), so distortion/fuzz in BIAS FX 2 does **not** degrade pitch detection — a major advantage over microphone-based apps.

---

## Focus 3: Custom Tabs Re-Tuning & Automatic Fret Recalculation

### Crucial Distinction: **Re-Tuning** vs. **Transpose**

Our `GLOSSARY.md` currently defines **Transpose** as:
> A session-only relative semitone offset (`-12` to `+12`) applied to Play-mode **Song** playback across all **Audio Mixes**, shifting fretted **Part** tuning labels on the **Tab Timeline** while leaving fret numbers, **Tuner**, and **Takes** unshifted.

In Guitar Pro 8 ([Guitar Pro 8 Tuning Documentation](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQG5EF8nzW3BsEaiBhYT8sl5DjHKksCGlMzwAxAyxCSoc32uGLd2z2E6tq2JO8A14bX7gjxMIDg9k6oVBfhD4ZezCXAyYVM5Va4VFabblGpPPdCMaOA593MIMydE3jA4fIM_-nyra8BHpVjp-Prj1RXiSSHQmA3WwwAnfs=)), changing a track's tuning offers two distinct operations:
1. **Keep fingering**: fret numbers stay identical; sounding pitch shifts with the new tuning (analogous to our **Transpose** + label shift in `gp_parser::transpose_tuning_labels`).
2. **Adjust fingering (Re-Tuning)**: the **physical string tuning** of a fretted **Part** changes (e.g., Standard `E A D G B E` → Drop D `D A D G B E`), **sounding pitch stays constant**, and **fret numbers are automatically recalculated** to playable positions on the new tuning.

**Recommended Glossary Addition**: add **Part Re-Tuning** (or **Re-Tuning**) as a distinct term from **Transpose**:
- **Transpose** = session-only playback audio pitch shift; fret numbers unchanged.
- **Re-Tuning** = recalculating a fretted **Part**'s `(string, fret)` assignments for a new physical `tuning_midi` while preserving each note's sounding `midi` pitch (never shifts playback audio).

### Algorithmic Literature: Dynamic Programming / Shortest Path

Guitar fingering optimization is classically modeled as finding a minimum-cost path through a **Directed Acyclic Graph (DAG)** / trellis where each layer corresponds to a note (or simultaneous chord voicing) and each state is a candidate `(string, fret)` assignment matching the target MIDI pitch ([MIT 6.006 Dynamic Programming IV](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQETUiJDlfq3fii--yMsomBbeOskKNSXiMUZhum8Ne02-3WZzo2ISudp5e9irLg2rC420JBGVINBR-7HrdW7gOZ9r0XTWDa7qbf6Qy21VdYtBIoL_rrSMt1XnZyJGzbtI3lxzwxjqbZbcKIjbreSFDm4onjyMM4gM5Y88eYsPD0c6aga7xg0eJW2JYERzdibG9juqlNubiTMWW5IBH6Rj9P-W6ECYFeyZWTB-u2RmtGQBdqAA==), [Hori & Sagayama, ISMIR 2016 — Minimax Viterbi](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQFsPfJ8IJFT6uthoDJwiiBeSfPLOeR8u_9UIG-Ka-uhIQ6OlFlrFN9SY_6SzcD5P4JZ1l1RlcfhL7vWn3-LBDu3CtNU9u8ZoP1Zapm38B4DvXVooskYuP6fVMILThjB2XUkg_PK6__04t4Xhg==)).

#### State Space & Cost Function Components
For a target **Part** with `tuning_midi[s]` for each string `s` and maximum fret `F_max` (e.g., 24):
- **Candidate positions** for note with MIDI pitch `p`: all `(s, fret)` where `fret = p - tuning_midi[s]` and `0 <= fret <= F_max`.
- **Static cost `C_s(state)`**:
  - Open string (`fret == 0`): slight bonus (no fretting hand stretch) or neutral if avoiding open-string timbre mismatch.
  - Very high frets (e.g., `> 15–17`): small penalty for cramped spacing / intonation unless justified.
  - **Locality bonus vs. original**: when re-tuning from an existing tab (e.g., Standard → Drop D), strongly reward keeping notes on the **same string** when the delta is small (e.g., low E→D adds +2 frets on string 6 rather than moving riffs unnecessarily to string 5).
- **Transition cost `C_t(prev, curr)`**:
  - **Hand/position shift**: `|fret_curr - fret_prev|` when both are fretted (`> 0`), steeper above a 4–5 fret hand span.
  - **String-crossing cost**: `|s_curr - s_prev|` (weighted lightly so adjacent strings are cheap and wide skips are penalized).
  - **Simultaneous chord constraints (`TabBeat.notes`)**: all notes in a chord must occupy **distinct strings**; total fretted span `max(frets > 0) - min(frets > 0)` heavily penalized beyond 4 frets (5 frets on bass/upper neck).
- **Minimax vs. Sum Viterbi**: Hori & Sagayama (2016) note that human playability is often bottlenecked by the *single hardest jump*, so a hybrid or minimax term prevents one impossible 10-fret leap from sneaking through just because the rest of the phrase is slightly cheaper.

#### Handling Real-World Tab Techniques (`TabNote` in `src/gp_parser.rs`)
Inspecting `TabNote` shows the exact fields we must respect:
- **`midi: Option<i32>`**: authoritative sounding pitch.
- **`tied: bool`**: must stay on the **same string and fret** as the note it ties from.
- **`hopo: String` / `slide: bool`**: hammer-ons, pull-offs, and slides must constrain source and target notes to the **same string**.
- **`bend: bool`**: bending on an open string (`fret == 0`) is physically impossible; disallow `fret == 0` for bent notes.
- **`dead: bool` / `ghost: bool`**: keep original string if still valid.
- **Out-of-range notes** (e.g., sounding pitch lower than lowest tuned string `min(tuning_midi)`): do **not** silently drop. Either flag the note visually (e.g., dim/warning marker), offer octave-up folding (`p + 12`), or leave the original unmapped string/fret with a warning badge.

#### Technical Feasibility in `src/gp_parser.rs` & `src/tab_view.rs`
Very clean and self-contained: a pure function `retune_part(part: &TabPart, new_tuning_midi: &[i32], opts: RetuneOptions) -> (TabPart, RetuneReport)` operates directly on `TabPart` with zero audio/IPC dependencies. `TabCanvas` (`src/tab_view.rs`) already hashes row state via `RowSig` and redraws from any `Rc<TabPart>`, so swapping in the re-tuned `TabPart` requires minimal UI plumbing. Re-tuning settings can be persisted per-Song/per-Part in `TabsCfg` (`src/song_catalog.rs`).

---

## Focus 4: Recording Self-Review & Synchronous In-Mix Take Playback

### Goal & UX Pattern
After capturing one or more dry DI **Takes** (or wet captures) on a **Recording Loop**, players need to audition their **Take** **inside the full band context** (`Full`, `No Guitar`, `No Bass`, etc.) — toggling solo/mute on their Take vs. the original instrument stem to evaluate timing, pocket/groove, and dynamics.

### Architecture Feasibility (`mpv` vs. `rec_audio` / `rec_engine`)

We already have **two** playback engines in the repo, with different synchronization characteristics:

| Approach | How It Works | Pros | Cons / Risks |
| :--- | :--- | :--- | :--- |
| **A. Dedicated PCM mix in `PreviewPlayer` (`src/rec_engine.rs`)** | `rec_audio::load_flac_window_stereo_f32` decodes the **Audio Mix** window into RAM and sums it sample-accurately with the mono **Take** (`f32`) into a **single** `pw-cat --playback` stream. | **Zero clock drift**, **zero inter-process latency offset**, instant A/B mute/solo toggle of Take vs. backing via `AtomicBool`/`AtomicU32` (same pattern as `LiveMixParams`), already implemented! | Works over the loop window (not arbitrary full-song seeking without reloading the window); uses `flac` decode into RAM (~11 MB stereo f32 per 30s loop). |
| **B. Dual-process (`MpvPlayer` + `pw-cat`)** | Run `MpvPlayer` for the **Song** **Audio Mix** and spawn a separate `pw-cat --playback` for the **Take**. | Reuses `MpvPlayer` speed/transpose/seek. | **Drift & offset risk**: `mpv` IPC polling (`MpvPlayer::poll_loop` is 80 ms while playing) cannot guarantee sample-accurate start alignment; two independent PipeWire streams drift unless compensated; speed/transpose changes in `mpv` won't automatically match the raw **Take**. |

**Recommendation**: Build synchronous in-mix **Take** self-review on **Approach A (`rec_audio` + `PreviewPlayer`)** for exact, drift-free timing assessment. To support **Transpose** or speed-adjusted review later, apply the time-stretch/pitch-shift offline or via a single `mpv` / `ffmpeg` filtergraph taking both inputs (`-lavfi amix`), rather than running two unsynchronized clocks.

### Latency Alignment & Timing/Groove Feedback
1. **Round-trip latency offset**: `LoopRecorderEngine` (`src/rec_engine.rs`) spawns separate `pw-cat --record --latency=20ms` and `pw-cat --playback --latency=20ms` processes. That introduces a small, mostly constant interface + PipeWire buffer offset (~20–45 ms depending on quantum). A user-adjustable or calibrated **latency offset (ms)** stored alongside the **Take** (or hardware profile) lets the mixer shift the Take by `round(offset_s * SR)` samples so it sits accurately on the beat grid.
2. **Visual groove feedback**: `rec_audio::compute_take_stats` already computes peak, active RMS, and clips. Overlaying the **Take**'s onset/waveform envelope (`WaveformPeaks`) directly beneath the **Audio Mix**'s `BeatGrid` (`src/metronome.rs`) gives immediate visual feedback on whether the player is rushing or dragging relative to the beat — no extra ML required.
3. **Dry vs. Wet self-review**: Dry DI **Takes** are crystal-clear for spotting pick-attack timing and string noise; wet (post-BIAS FX 2) takes are better for hearing sustain and amp feel in the mix.

---

## Focus 5: Rolling ~5-Minute "Always-On" Improvisation / Lick Recall Ring Buffer

### How Commercial Tools Do It
- **BIAS FX 2 "Rewind"** ([Positive Grid Help Center — Rewind](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGYWao4p-Rtg6i74YSyAX7TH5diPRPoASHMgrxCbWhLtSI-zA0JKSUytlghSUin9A8uvi5v0u8bnyFNMVqfzmWxlJEtsKwrWuKDpVqd3RwQLiqwdMbT387rj5rXtFFw-cigCISjvkZYT8vVQ2Ff0RHLvOlYflL5nGBBYA==)): background rolling recorder capturing the last **5, 10, or 15 minutes** continuously. Once full, it overwrites the oldest audio as new audio arrives. Crucially, it **auto-pauses after ~10 seconds of silence** to avoid filling the buffer with blank noise, and lets the user open the timeline, trim a section, and export as WAV.
- **Logic Pro 11.2 "Flashback Capture"** ([Sound On Sound](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQHVHkeuDLgLi0T8SSSUH-dSHGTl7IYEDt5s99c6zPZJkHqV7sTjKbg13OXX8Oq9hPgwbcqurwRVd10DHXJ110oOrh2C_bhC35vh11iZbAJfgBqsIcFucLK8qByVSF_bZfV6GP6KjypRUK938azpEY99cJv943KZRL), [Logic Pro Guide](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGbhuR5rw59oSnGUZrEplIDZTUE9QMzu5ubJ8rXXyN5BEAS0npgjtVtC6ZE7JGlHoEUMfdWg-mSciKAe_Eyv0vGAUvpODU4m-TmvqbRTQxfJrFQP8BrC3B1tE3kULJEv8tcorKsoP1sjg==)): buffers up to ~1 minute of recent audio on record-enabled tracks during playback (triggered via `Shift+R`), letting musicians recover spontaneous ideas without "red light fever".

### PipeWire Capture Graph Options on Linux

Using PipeWire's `pw-cat --record` / `pw-link` (the exact pattern already used in `src/tuner.rs` and `src/rec_engine.rs`) and documented properties ([PipeWire Properties Docs](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQGeNWGFyW49UerPkoQVDr8w2ZCnM691MoIK_L5AlwsRxP_vwTfv4B7H48Vc2O08wD57smh1xHXPHG1J_xv3asgr6d7eQlMRbGSPKYLMXn-PjrPei7CjqXi977wCf7WBVAQ_xXev), [PipeWire `pw-cat` target.object](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQFoC1krq2NhzpImq18n7XGbI-9o-YIaT3pzmx5UtRMonkL7Wxtmps5C5PlkEOB5iO7DpVGp-r7veQuk1yLGcETkaQvu3-cQA8Dm2oouXOfNDjC0i7HLSSfbqiUXpWOh_oniqAp4AhoY-Ca-Z7CZqfE8)):

| Source Option | PipeWire Port(s) | Channels | Pros | Cons |
| :--- | :--- | :--- | :--- | :--- |
| **Dry DI** (recommended default) | `find_di_input_port(...)` (e.g., `Scarlett ... Mic1__source:capture_MONO`) | Mono (`1 ch`) | Half the RAM; always available even if BIAS FX 2 crashes or isn't running; can be **re-amped** later through any BIAS FX 2 preset; never contains backing track bleed. | Sounds dry on immediate playback unless re-amped or played back through BIAS FX 2. |
| **Wet post-BIAS FX 2** | `BIAS FX 2_x64:out_1`, `:out_2` (see `src/bias_audio.rs`) | Stereo (`2 ch`) | Instant gratifying tone on recall playback (no re-amp step needed); captures wah/delay/reverb trails. | Requires BIAS FX 2 to be running; 2× RAM; cannot be cleanly re-amped with a different amp later; risk of link churn if BIAS restarts (watcher in `bias_audio.rs` handles restore). |
| **Dual (Dry + Wet)** | Both DI mono + BIAS out stereo | 3 ch | Best of both worlds (instant wet audition + clean dry archive for re-amping). | 3× RAM (~165 MiB for 5 min `f32`); slightly more graph setup. |

*Note*: `src/tuner.rs` already shows how to link to the Scarlett DI port with `stream.capture.sink=false node.autoconnect=false` without disrupting `BIAS FX 2_x64:in_1` (PipeWire fans out output ports natively to multiple capture consumers).

### Concrete Footprint Math (5 Minutes = 300 s @ 48 kHz)

`300 s × 48,000 Hz = 14,400,000 frames`

| Format | Mono (Dry DI) | Stereo (Wet BIAS FX 2) | Dual (Mono Dry + Stereo Wet) |
| :--- | :--- | :--- | :--- |
| **`f32` PCM (in-RAM ring)** | **54.9 MiB** (57.6 MB) | **109.9 MiB** (115.2 MB) | **164.8 MiB** (172.8 MB) |
| **`i24` PCM** | 41.2 MiB (43.2 MB) | 82.4 MiB (86.4 MB) | 123.6 MiB (129.6 MB) |
| **`i16` PCM (in-RAM ring)** | **27.5 MiB** (28.8 MB) | **54.9 MiB** (57.6 MB) | **82.4 MiB** (86.4 MB) |
| **FLAC 16-bit (disk export est., ~40–60%)** | ~11–17 MiB | ~22–34 MiB | ~33–51 MiB |

- For **10 min / 15 min** buffers, multiply linearly (`f32` mono = ~110 MiB / ~165 MiB).
- **CPU / I/O impact**: 48 kHz mono `f32` is only **192 KB/s** (`0.19 MB/s`), arriving in `768-frame / 16 ms` chunks (`HOP_48K` / `REC_CHUNK_FRAMES`). Writing into a pre-allocated fixed-size ring buffer is a single `copy_from_slice` with **zero heap allocations and zero disk writes** during normal play. CPU impact is negligible (< 0.1% of one core).
- **Hardware / SSD wear**: Because the rolling buffer stays strictly in RAM until the user explicitly hits **Save / Export**, there is **zero continuous SSD write wear**.
- **Silence auto-pause**: Reusing the `-60 dBFS` noise gate threshold pattern from `src/tuner.rs` lets the buffer auto-pause after ~10 s of silence (matching BIAS FX 2 Rewind) so an idle plugged-in guitar does not overwrite your last good riff.

### Trim & Export UX
- **Zero-pressure indicator**: compact status pill (e.g., `Recall: 4:12 / 5:00`, amber dot while actively capturing, muted/paused during silence).
- **Snapshot-on-open**: opening the Recall dialog clones/freezes the current ring view (or pauses overwrite) so the riff you're trimming doesn't scroll off the left edge while you adjust handles.
- **Trim & actions**: waveform preview (`WaveformPeaks` from `src/rec_audio.rs`), drag start/end handles, Play selection, and two export paths:
  1. **Export WAV/FLAC** to disk (with timestamped filename).
  2. **Send to Recording Session / Re-amp** (for dry DI captures, directly usable by our existing offline re-amping workflow).

---

## Summary of Recommended Glossary Additions

- **Part Re-Tuning** (distinct from **Transpose**): recalculating a fretted **Part**'s `(string, fret)` assignments for a new physical string tuning while preserving sounding MIDI pitches and leaving playback audio unshifted.
- **Recall Buffer** (if implemented): the rolling in-memory audio ring buffer continuously capturing recent dry DI (or wet BIAS FX 2) playing for retrospective trim and export.
