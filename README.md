# Justice

**A Linux-first, GPU-accelerated DAW built in Rust and GPUI.**

Justice is a digital audio workstation for electronic music, songwriting and recording. It works on a linear arrangement, ships built-in instruments and effects, hosts CLAP, VST3 and VST2 plug-ins, and keeps the audio engine deterministic, real-time safe and independent from the interface.

> **Status: in development, no release yet.** You can write, record, mix and export a whole song in it today; it is built from source. What is done and what is missing is in the [roadmap](docs/roadmap.md).

## What it does

- **Arrangement.** Instrument, audio and return tracks, clips to draw, cut, duplicate and loop, song markers, and tempo and time signature changes along the song.
- **Notes.** A piano roll (quantize, legato, rolls, scale-aware note names) and a drum editor with up to 16 pads, kits from folders, swing and Fill Steps. Play from a MIDI keyboard, with MIDI Learn for the knobs, or from the computer keyboard.
- **Audio.** Recording with latency compensation measured on your own setup, monitoring, punch in and out, loop takes and comping; trim, fades, a volume line, slicing at hits, and loops that follow the tempo. Imports WAV, FLAC, MP3, OGG, M4A and AIFF.
- **Built-in sound.** A subtractive synth, drum machine, sampler and piano; EQ, compressor with sidechain, delay, reverb, filter, limiter, saturation and chorus.
- **Plug-ins.** CLAP, VST3 and VST2, each in a process of its own, so one that crashes silences its device and not Justice. Latency is compensated.
- **Mixing.** Channel strips, sends and returns, a master limiter with LUFS and true-peak metering, and automation for the mixer, built-in devices and plug-in parameters.
- **Export.** The song or the loop to WAV, FLAC or MP3, with stems.
- **MIDI files.** Import one onto new tracks; export the song or a clip.
- **Nothing lost.** Undo history, automatic backups, crash recovery, and a repair helper for damaged projects.

## Why another DAW?

Linux has excellent audio infrastructure (PipeWire, JACK, ALSA) but few native, modern, open-source DAWs designed around it. Most options are ports, are built on older UI toolkits, or treat Linux as a second-class platform. Justice starts from the opposite direction:

- **Linux first.** PipeWire, JACK and ALSA are the primary targets, not an afterthought.
- **Rust and GPUI.** A memory-safe real-time engine and a GPU-rendered interface that stays smooth with thousands of clips and notes.
- **Self-contained projects.** A project is a folder with a versioned `.jstc` document, its audio, renders and backups.
- **Deterministic rendering.** The same graph used for playback renders offline, faster than real time, with reproducible results.
- **No telemetry, no account, no cloud requirement.**

## Quick start

Requirements: Linux, Rust 1.95, and the system libraries listed in [CONTRIBUTING.md](CONTRIBUTING.md).

```bash
# Create a demo project (folder with a .jstc document)
cargo run -- new ~/Music/JusticeDemo --demo

# Render it to a 24-bit WAV
cargo run -- render ~/Music/JusticeDemo -o ~/Music/JusticeDemo.wav

# Inspect the project
cargo run -- info ~/Music/JusticeDemo

# Open it in the interface
cargo run --release -- ui ~/Music/JusticeDemo
```

New to music software? [docs/guide.md](docs/guide.md) takes you from a first sound to an exported song.

The interface follows the current Omarchy theme live. [DESIGN.md](DESIGN.md) describes the layout, theme tokens and key bindings.

## Install

```sh
make install     # ~/.local/bin/justice, a desktop entry (default app for .jstc projects) and the sample library (PREFIX=... to change)
make uninstall   # removes them; projects, settings and samples stay
```

The sample library is `~/Music/Justice/Samples` (your desktop's music folder, if it
has another name): put WAV, FLAC, MP3, OGG, M4A or AIFF files there and they appear in
the browser. The installer fills "Justice Kit" in it with the drum machine's own sounds.
Other folders, such as your drum kits, can be linked into the browser with "Link a
folder…" or by dropping them on it.

On Hyprland with a Lua config (Omarchy included), the installer also adds
`~/.config/hypr/justice.lua` and a `require("hypr.justice")` line to
`hyprland.lua` (backing it up first). While a Justice window has focus it turns
off `cursor.hide_on_key_press` and `input.touchpad.disable_while_typing`, so the
pointer and touchpad keep working while the computer keyboard plays notes; the
configured values come back when focus moves on. The file also has the rules for
Justice's windows: plug-in editors float, and the logo at the start stands without a
frame or a title bar. With a `hyprland.conf` the installer adds only those rules (`justice.conf` and a
`source` line), takes them back if Hyprland reports an error, and says which two settings
to turn off.

## Project format

A Justice project is a directory, not a single opaque blob:

```text
JusticeDemo/
├── JusticeDemo.jstc     # versioned JSON document
├── samples/             # imported and recorded audio
├── renders/             # bounced, frozen and resampled audio
├── backups/             # timestamped copies of the .jstc document
└── cache/               # waveform peaks and other regenerable data
```

See [docs/project-format.md](docs/project-format.md) for the schema, versioning and backup policy.

## Architecture at a glance

```text
┌──────────────────────┐    commands / snapshots    ┌──────────────────────┐
│  GPUI interface      │ ─────────────────────────> │  Real-time engine    │
│  main thread         │ <───────────────────────── │  audio thread        │
└──────────┬───────────┘    playhead / meters       └──────────┬───────────┘
           │                                                   │
           └────────────── Project model (serde) ──────────────┘
                                  │
                    ┌─────────────┴─────────────┐
                    │  Offline renderer / WAV   │
                    └───────────────────────────┘
```

The UI never calls into the audio thread. It edits a validated project model and sends commands through lock-free queues; the engine consumes immutable snapshots and reports transport state and meters back. See [docs/architecture.md](docs/architecture.md).

## Repository layout

| Crate | Responsibility |
| --- | --- |
| `justice-core` | IDs, musical time, project model, validation |
| `justice-dsp` | Oscillators, envelopes, filters, dynamics |
| `justice-engine` | Voice allocation, scheduling, graph, offline render |
| `justice-project` | `.jstc` schema, load/save, migrations, backups |
| `justice-audio` | Audio devices, input and output (CPAL), their settings |
| `justice-midi` | Live MIDI input (ALSA sequencer) and MIDI Learn |
| `justice-plugins` | CLAP, VST3 and VST2 scanning and hosting |
| `justice-i18n` | Translations of the interface |
| `justice-ui` | GPUI interface: arrangement, editors, mixer |
| `justice-app` | `justice` binary and CLI |
| `justice-testkit` | Signal analysis and test helpers |
| `justice-test-plugin` | A small CLAP synth the tests host (not shipped) |

## Development

```bash
make fmt       # format
make lint      # clippy, warnings as errors
make test      # workspace tests
make ci        # format check + lint + test
make build     # release build
```

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request, and [docs/real-time-safety.md](docs/real-time-safety.md) before touching the engine.

## Roadmap

The milestone plan lives in [docs/roadmap.md](docs/roadmap.md). The short version:

1. Foundations and offline rendering (done)
2. Interface with transport and timeline (done)
3. Live audio (done)
4. MIDI editing and built-in instruments (done)
5. Audio recording and editing (done)
6. Mixer, effects and automation (done but for some metering)
7. Clip launcher (planned; song markers and tempo changes are done)
8. Plug-in hosting (CLAP, VST3 and VST2 work; LV2 planned)
9. Packaging (an AUR package is written, not yet published; AppImage planned)

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Justice shall be dual-licensed as above, without additional terms or conditions.

### A note on VST

VST3 hosting uses the [`vst3`](https://crates.io/crates/vst3) bindings; the VST3 SDK is MIT-licensed since 3.8. VST2 hosting uses the clean-room [`vst`](https://crates.io/crates/vst) crate, without Steinberg's SDK.
