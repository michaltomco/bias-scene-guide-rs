# Native Windows x64 port and local Inno Setup USB installer

Maple targets native Windows x64 via MSYS2 UCRT64 GTK4/Cairo, `mpv.exe` named pipes (`--ao=wasapi`), `cpal` WASAPI playback and dry DI capture, Win32 WASAPI Application Loopback and Volume Mixer (`ISimpleAudioVolume`) for wet BIAS FX 2 audio, `midir` WinMM MIDI with a configurable virtual loopback port (`loopMIDI`), and Win32 minimize/restore window control. Public CI builds only the clean Maple runtime (`windows-latest`), while a local Inno Setup 6 bundler script assembles a private single-file `Maple-Setup.exe` USB installer that optionally packs a locally supplied BIAS FX 2 installer and selected **Song**/**Preset** bundles (staging **Presets** for one-click import in Maple when BIAS FX 2 has not initialized its **BIAS Library** yet).

## Considered Options

- **WSL2/WSLg wrapper**: Rejected because routing low-latency audio, USB MIDI footswitches, and a native Windows BIAS FX 2 installation across the WSL boundary adds fragile bridge setup.
- **Steinberg ASIO SDK integration**: Rejected because the SDK carries proprietary licensing constraints and exclusive ASIO mode prevents sharing BIAS FX 2 audio with Maple's playback/capture streams.
- **Committing the BIAS FX 2 installer or audio assets to git**: Rejected because BIAS FX 2 is commercial proprietary software and multi-hundred-MB audio assets do not belong in the public repository.

## Consequences

- When BIAS FX 2 runs in exclusive ASIO mode on Windows, Maple gracefully reports wet **Recall Buffer** / **Practice Recording** capture and per-app instrument volume as unavailable rather than failing.
- Automated `AUTO` **Scene** switching on Windows requires a virtual MIDI loopback driver (such as `loopMIDI`) because Windows has no built-in equivalent to Linux ALSA `Midi Through`.
- On a fresh Windows machine where BIAS FX 2 has never been launched, the installer stages bundled **Presets** and `midi.json` under `%LOCALAPPDATA%\Maple\pending-bundle\` and Maple offers a one-click import after BIAS FX 2 initializes its **BIAS Library**.
