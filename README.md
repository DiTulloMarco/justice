# Justice

**A Linux-first, GPU-accelerated DAW built in Rust and GPUI.**

Justice is a digital audio workstation for electronic music, songwriting and recording. It works on a linear arrangement, ships built-in instruments and effects, hosts CLAP, VST3 and VST2 plug-ins, and keeps the audio engine deterministic, real-time safe and independent from the interface.

> **Status: in development, no release yet.** You can write, record, mix and export a whole song in it today. It is built from source. The [roadmap](docs/roadmap.md) says what is done and what is missing.

## What it does

- **Tracks.** Instrument, audio, return and group tracks. Ctrl+G puts the selected tracks in a group, with its own effects, sends, volume, mute and solo; groups go into groups. Song markers, and tempo and time signature changes along the song.
- **Master.** The master takes effects ahead of its volume and limiter. The limiter's ceiling can be set and automated. LUFS and true-peak meters.
- **Freeze and bounce.** Freeze a track to play a recording of it with its plug-ins unloaded. Bounce a track, or selected clips, to a new audio track.
- **Automation.** Lanes open under their track, as many as you want, for the mixer, built-in devices and plug-in parameters. Automation moves with the clips over it.
- **Audio editing.** Trim, split, fades, a volume line, normalize, crossfades between touching clips, slicing at hits, and clips that follow the tempo. Glue (Ctrl+J) records several clips into one. Reverse plays a clip backwards without changing the file. Takes and comping. Imports WAV, FLAC, MP3, OGG, M4A and AIFF.
- **Piano roll.** Draw, move and resize notes; quantize, strum, legato, transpose, humanize, arpeggio, chords, snap to scale and a velocity ramp, from the note menu. Paint mode (Alt+4), scale fold, and a strip for velocity, pitch bend, the mod wheel, sustain or any controller.
- **Drums.** A drum editor with up to 16 pads, kits from folders, swing, choke groups and Fill Steps. Each step can have a chance, repeats and a nudge.
- **Recording.** Latency compensation measured on your own setup, monitoring, punch in and out, takes on each loop pass, and a count-in in bars or seconds. Each audio track chooses its input, so several record at once.
- **MIDI.** MIDI keyboards, each instrument track with its own keyboard and channel, MIDI Learn, and the computer keyboard as a keyboard. Import a MIDI file onto new tracks; export the song or a clip as MIDI.
- **Built-in sound.** A subtractive synth, drum machine, sampler and piano. EQ, compressor with sidechain, delay, reverb, filter, limiter, saturation and chorus.
- **Plug-ins.** CLAP, VST3 and VST2, each in a process of its own, so one that crashes silences its device and not Justice. Latency is compensated, and a plug-in with a sidechain input can listen to another track.
- **Templates.** Save a song as a template and start new ones from it.
- **Export.** The song or the loop to WAV, FLAC or MP3, with stems.
- **Nothing lost.** Undo history, automatic backups, crash recovery, and a repair helper for damaged projects.

## Not there yet

- Warp markers in audio clips: planned.
- Finding a song's sections (verse, chorus…) by analysis and marking them: an idea for after Justice is finished. This and any other AI feature can be turned off.
- LV2 plug-ins, an AppImage and a published AUR package: planned.

## Why another DAW?

Linux has excellent audio infrastructure (PipeWire, JACK, ALSA) but few native, modern, open-source DAWs designed around it. Most options are ports, are built on older UI toolkits, or treat Linux as a second-class platform. Justice starts from the opposite direction:

- **Linux first.** PipeWire, JACK and ALSA are the primary targets, not an afterthought.
- **Rust and GPUI.** A memory-safe real-time engine and a GPU-rendered interface that stays smooth with thousands of clips and notes.
- **Self-contained projects.** A project is a folder with a versioned `.jstc` document, its audio, renders and backups.
- **Deterministic rendering.** The same graph used for playback renders offline, faster than real time, with reproducible results.
- **No telemetry, no account, no cloud requirement.**

## Install and start

Requirements: Linux, Rust 1.95, and the system libraries listed in [CONTRIBUTING.md](CONTRIBUTING.md).

```sh
make install     # ~/.local/bin/justice, a desktop entry (default app for .jstc projects) and the sample library (PREFIX=... to change)
make uninstall   # removes them; projects, settings and samples stay
```

Start Justice from the app launcher, or type `justice` in a terminal. `justice ui ~/Music/MySong` opens a project. The first time, press Ctrl+, and choose your output under Audio.

New to music software? [docs/guide.md](docs/guide.md) takes you from a first sound to an exported song.

The command line works without the window too:

```sh
justice new ~/Music/JusticeDemo --demo                     # a demo project
justice render ~/Music/JusticeDemo -o ~/Music/JusticeDemo.wav
justice info ~/Music/JusticeDemo
justice repair ~/Music/JusticeDemo                         # list and fix what a damaged project lacks
```

The sample library is `~/Music/Justice/Samples` (your desktop's music folder, if it has another name). Put WAV, FLAC, MP3, OGG, M4A or AIFF files there and they appear in the browser. The installer fills "Justice Kit" in it with the drum machine's own sounds. Other folders can be linked into the browser with "Link a folder…" or by dropping them on it.

On Hyprland with a Lua config (Omarchy included), the installer also adds `~/.config/hypr/justice.lua` and a `require("hypr.justice")` line to `hyprland.lua`, backing it up first. While a Justice window has focus it turns off `cursor.hide_on_key_press` and `input.touchpad.disable_while_typing`, so the pointer and touchpad keep working while the computer keyboard plays notes. The file also floats plug-in editors and shows the start logo without a frame. With a `hyprland.conf` the installer adds only those window rules, takes them back if Hyprland reports an error, and says which two settings to turn off.

The interface follows the current Omarchy theme live. [DESIGN.md](DESIGN.md) describes the layout, theme tokens and key bindings.

## Main shortcuts

| Keys | What they do |
| --- | --- |
| Space, Shift+Space, Home | Play or stop, play on from where it stopped, back to the start |
| Ctrl+R, Ctrl+L | Record, loop |
| Ctrl+M, Ctrl+Shift+M | Play from the computer keyboard, metronome |
| Ctrl+T, Ctrl+Shift+T, Ctrl+G | Add an instrument track, an audio track, group the selected tracks |
| Ctrl+E, Ctrl+J, Ctrl+D | Split, glue, duplicate |
| Alt+1 to Alt+4 | Pointer, slice and mute tools; paint in the piano roll |
| Ctrl+U, Ctrl+Shift+L | Quantize, legato (piano roll) |
| Alt+A, Alt+M | Automation lanes, add a song marker |
| F6, F7, F8, F9, Alt+F8 | Devices, piano roll, drum editor, mixer, browser |
| Ctrl+Z, Ctrl+Shift+Z | Undo, redo |
| Ctrl+S, Ctrl+Shift+R | Save, export |
| Ctrl+P, Ctrl+K, Ctrl+, | Command palette, every shortcut, settings |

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

The milestones are in [docs/roadmap.md](docs/roadmap.md). Foundations, the interface, live audio, MIDI editing, recording and editing, and the mixer are done. Plug-in hosting works for CLAP, VST3 and VST2. Warp markers, LV2 and packaging are still to do.

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Justice shall be dual-licensed as above, without additional terms or conditions.

### A note on VST

VST3 hosting uses the [`vst3`](https://crates.io/crates/vst3) bindings; the VST3 SDK is MIT-licensed since 3.8. VST2 hosting uses the clean-room [`vst`](https://crates.io/crates/vst) crate, without Steinberg's SDK.
