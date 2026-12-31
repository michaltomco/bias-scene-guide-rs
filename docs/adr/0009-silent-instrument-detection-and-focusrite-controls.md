# Silent Instrument Detection and Focusrite Input Controls

Maple identifies whether `Bass`, `Guitar`, or `Unplugged` is connected without playing a note by running continuous silent **Instrument Detection** on a shared dry-DI capture hub against machine-local calibrated **Instrument Profiles**, and (on Linux Focusrite Scarlett interfaces) proactively enabling `INST` and `AIR` via ALSA. A confident `Bass` ↔ `Guitar` change while playback and **Recording Sessions** are stopped aligns the active **Preset** or **Preset Set**, `No <Instrument>` **Audio Mix**, **Tabs** **Part**, per-instrument **Re-Tuning**, and default **Lick** **Instrument**, while `Unplugged` or muted states hold the last active **Instrument**.

## Considered Options

- **Dual-input channel assignment (`Mic1` = Guitar, `Mic2` = Bass)**: Rejected for v1 because it requires two cables and a multi-input interface, breaking the single-cable workflow; can still be added later as an alternative mode.
- **Pitch-based detection on first played note**: Rejected as the primary trigger because it requires playing a note before BIAS FX 2 **Presets**, **Audio Mixes**, and **Re-Tuning** switch; pure calibrated noise-floor detection switches silently in ~2 s and refuses to switch when ambiguous.
- **Reactive `INST`/`AIR` enabling (only after detection)**: Rejected because a Scarlett starting in `Line` mode loads down passive pickups and flattens their resonant noise-floor peak, breaking detection before `INST` turns on.

## Consequences

- Dry DI capture moves behind a ref-counted shared hub (mirroring `WetAudioHub`) so **Instrument Detection**, **Tuner**, and **Recording Sessions** share the DI input concurrently on PipeWire; on Windows, shared WASAPI degrades gracefully when BIAS FX 2 holds exclusive ASIO (per ADR-0008).
- **Instrument Profiles** (supporting multiple takes per class for pickup/grounding variations) persist locally per machine and are excluded from portable **Song Bundles**.
- **Re-Tuning** persists separate last-used tunings for `Bass` and `Guitar`, and **SetupSession** tracks the last-used **Preset** per **Instrument** as a fallback when the current **Song** has no linked **Preset** or **Preset Set** for the detected **Instrument**.
- **Instrument Detection** stays off until calibrated once, exposes a master On/Off toggle in Settings and the header indicator (plus manual-override pause until physical change), and gates Focusrite ALSA `INST`/`AIR` auto-enabling behind an independent toggle that never touches `48V` phantom power.
