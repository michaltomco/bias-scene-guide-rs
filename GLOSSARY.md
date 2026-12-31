# Maple

Native guitar & bass practice studio with first-class BIAS FX 2 integration, pairing **Songs**, **Audio Mixes**, live **Tabs**, **Loops**, and dry DI **Take** capture with BIAS FX 2 **Presets**, **Preset Sets**, and automated **Scene** switching.

## Language

**Song**:
A piece of music shared across one or more **Presets** or **Preset Sets**, owning its **Audio Mixes**, default per-**Instrument** **Scene Change Timestamps**, and optional **Tabs**.

**Song Catalog**:
The persisted collection of **Songs**, their **Preset** links, **Preset Sets**, **Scene Change Timestamps**, **Loops**, and **Tabs** metadata.
_Avoid_: Song store, song config, songs cache

**BIAS Library**:
BIAS FX 2's local read-only installation data (`GlobalPresets/`, MIDI mappings, and app settings) from which the app reads **Banks**, **Presets**, MIDI bindings, and active **Scene** state.
_Avoid_: GlobalPresets store, preset cache, BIAS config

**Bank**:
A named group of **Presets** inside the **BIAS Library** (factory or custom, including the `AI Bass` and `AI Guitar` auto-matching banks).
_Avoid_: Preset folder, bank folder

**Preset**:
A saved BIAS FX 2 rig configuration of four **Scenes** that can be linked to one or more **Songs** (standalone or inside a **Preset Set**), with a per-**Song** preferred **Part** when viewing **Tabs**.
_Avoid_: Effect, patch

**Preset Set**:
An ordered group of two to four **Presets** owned by a **Song** and acting as one seamless multi-**Scene** setup (up to 16 **Scenes**), with its own customizable copy of the **Song**'s **Scene Change Timestamps** and preferred **Part**; can be copied from another **Song** as an independent setup.
_Avoid_: Effect set, preset group, rig, setup

**Scene**:
One of four switchable pedal/amp states (`1`–`4`) inside a **Preset**, or one of up to 16 continuously numbered states (`1`–`N`) spanning the member **Presets** of a **Preset Set**.

**Instrument**:
One of the four selectable musical parts of a **Song** (`Bass`, `Guitar`, `Vocals`, or `Drums`), distinct from a **Tabs** **Part**.
_Avoid_: Channel, track

**Audio Mix**:
One of a **Song**'s pre-rendered playable audio recordings: `Full`, `No <Instrument>`, or `Isolated <Instrument>` across `Bass`, `Guitar`, `Vocals`, and `Drums`.
_Avoid_: Track, stem, copy, mode

**Stem**:
An intermediate isolated **Instrument** signal produced by a separation model in `stems/` before rendering a **Song**'s final **Audio Mixes**.

**Song Bundle**:
A portable exported archive of a **Song**'s compressed **Audio Mixes** and optional **Tabs** and portable metadata (**Sync Anchors**, **Loops**, and default **Scene Change Timestamps**), suitable for both external playback and import into a **Song Catalog** without machine-specific **Preset** links.
_Avoid_: Portable export, stem zip, song pack, share pack

**Scene Change Timestamp**:
A timestamped point in a **Song** (or a **Preset Set**'s customized timeline) for a specific **Instrument** (`Bass` or `Guitar`) where BIAS FX 2 switches to a numbered **Scene**.
_Avoid_: Marker, scene cue, timeline item

**Tabs**:
The persisted notation attached to a **Song**, composed of one or more instrument **Parts**.
_Avoid_: Tablature, tab file, sheet

**Part**:
A single instrument notation line within **Tabs** (such as Bass, Lead Guitar, or Drums), divided into measures.
_Avoid_: Tab track, channel

**Sync Anchor**:
A mapping between a specific measure in **Tabs** and an exact timestamp in the **Song**'s audio recording.
_Avoid_: Timestamp override, beat marker

**Playback Timeline**:
The horizontal progress bar for a **Song** showing **Scene** spans, active and inactive **Loops**, and the **Playhead**.
_Avoid_: Scrubber bar, progress bar, song bar

**Tab Timeline**:
The live measure-and-beat view of a **Song**'s **Tabs** showing notation, **Loop** repeat signs, and the **Playhead**.
_Avoid_: Tab viewer, tab canvas, sheet view

**Loop**:
A beat-aligned playback range saved on a **Song** for repeated practice across the **Playback Timeline** and **Tab Timeline**.
_Avoid_: A-B loop, practice loop, range

**Playhead**:
The moving vertical bar showing the current playback position across the **Playback Timeline**, waveform, and **Tab Timeline**.
_Avoid_: Cursor, scrubber, placement shower, tracker

**Count-In**:
A synthesized multi-beat cue ending at a **Loop** start or **Recording Start**, played only to monitoring output and never captured in a **Take**; plays either over the preceding **Song** audio or as a **Silent Count-In** (pausing **Song** audio during the **Count-In**).
_Avoid_: Stick click, pre-roll, lead-in, metronome counter

**Transpose**:
A session-only relative semitone offset (`-12` to `+12`) applied to Play-mode **Song** playback across all **Audio Mixes**, shifting fretted **Part** tuning labels on the **Tab Timeline** while leaving fret numbers (unless overridden by **Re-Tuning**), **Tuner**, and **Takes** unshifted.
_Avoid_: Pitch shift, key change, detune

**Speed Ramp**:
An automatic tempo progression attached to a **Loop** that steps playback speed from a starting percentage toward a target percentage (including optional overshoot above 100%) after a configured number of passes, with optional step-transition **Count-In**.
_Avoid_: Riff Repeater, auto-speed, speed trainer

**Mastery State**:
A self-assessed practice status attached to a **Loop** (`Not Started`, `In Progress`, or `Learned`) tracking progress alongside best clean speed and practice time.
_Avoid_: Skill level, progress status, rank

**Re-Tuning**:
A global physical string tuning (4–7 strings) set in the **Tuner** that persists across **Songs** (remembered separately for `Bass` and `Guitar` when **Instrument Detection** is active) and automatically recalculates string and fret positions on any loaded fretted **Part** whose original tuning differs (composing any active session **Transpose**) while leaving playback audio unshifted, distinct from **Transpose**.
_Avoid_: Tab transpose, part re-tuning, re-fingering, fret shift

**Instrument Detection**:
Continuous silent monitoring of the live dry instrument input against saved **Instrument Profiles** to identify whether `Bass`, `Guitar`, or `Unplugged` is connected and automatically align the active **Preset** or **Preset Set**, **Audio Mix**, **Tabs** **Part**, **Re-Tuning**, and **Lick** **Instrument**.
_Avoid_: Instrument auto-switch, cable detect, guitar detector, hum detector

**Instrument Profile**:
A machine-local set of calibrated silent input signatures for `Unplugged`, `Guitar`, or `Bass` used by **Instrument Detection** to identify the plugged-in **Instrument** without playing a note.
_Avoid_: Noise profile, hum fingerprint, floor sample, input preset

### Recording

**Recording Session**:
A **Song**'s persisted dry DI recording setup and captures, owning its **Recording Loops**, **Takes**, and per-loop **Main Takes** (including **Scene** grouping).
_Avoid_: Recording store, manifest store, recording slots

**Recording Loop**:
A timed window of a **Song** assigned to a target **Scene**, defining the loop range, tempo, and **Recording Start** used to capture dry DI recordings for that **Scene**; multiple **Recording Loops** may be grouped onto the same **Scene**, and loops with no **Takes** are implicitly skipped.
_Avoid_: Recording slot, playalong clip, scene clip, recording section

**Recording Start**:
The timestamp inside a **Recording Loop** where the **Count-In** ends and captured audio begins being kept for each **Take**.
_Avoid_: Rec start, entry point, entry_s, start offset

**Take**:
A single completed mono dry DI recording captured across one full loop of a **Recording Loop** from **Recording Start** to the end of the loop.
_Avoid_: Clip, recording, pass

**Main Take**:
The single **Take** chosen for a **Recording Loop** to represent that loop's section of its assigned **Scene** during offline re-amping and tone-matching.
_Avoid_: Selected take, active take, FX take

### Practice Capture

**Recall Buffer**:
A rolling in-memory audio buffer that continuously captures recent wet (post-BIAS FX 2) playing with silence auto-pause for retrospective trimming and export.
_Avoid_: Rewind buffer, flashback buffer, always-on recorder

**Practice Recording**:
A wet (post-BIAS FX 2) stereo capture recorded in Play mode over a **Song** or **Loop** for synchronous in-mix self-review against **Audio Mixes**, distinct from a dry DI **Take** in a **Recording Session**.
_Avoid_: Play-mode take, wet take, self-review take

### Repertoire & Practice

**Lick**:
A short, standalone captured audio phrase stored in its own lightweight library (often saved from the **Recall Buffer**) and optionally linked to a **Preset** or **Song**, distinct from a full stem-separated **Song** in the **Song Catalog**.
_Avoid_: Riff, clip, idea, snippet

**Lick Library**:
The persisted collection of **Licks** and their standalone audio files, supporting quick preview, local import, metadata editing, and orphan-file reconciliation.
_Avoid_: Lick store, lick catalog, riff library

**Practice Routine**:
An ordered queue of practice items (**Songs**, **Loops**, and **Licks**) with optional per-item time targets, serving as both a structured practice session and a timerless play-through setlist, distinct from a **Playlist**.
_Avoid_: Setlist, drill list, schedule

**Playlist**:
An ordered list of **Songs** for continuous back-to-back playback with automatic **Song**-end advance and BIAS FX 2 **Preset** switching, distinct from a **Practice Routine**.
_Avoid_: Queue, song list, setlist, mixtape

**Repertoire**:
The catalog-wide readiness view across **Songs** and their **Loops** in the **Song Catalog**, rolling up **Mastery State**, best clean speed, and practice recency.
_Avoid_: Progress dashboard, song tracker, readiness board, Parts tab

**Practice Hub**:
The unified practice space grouping **Practice Routines** and the **Lick Library**.
_Avoid_: Practice drawer, Routines drawer, Licks menu
