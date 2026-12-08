# Architecture

This document describes the intended architecture. It is a living document: decisions that change it are recorded as ADRs in [`docs/adr/`](adr/).

## Goals

- A real-time audio engine that never allocates, locks, performs I/O or waits in the callback.
- A UI that stays responsive independently of audio load.
- A project model that is serializable, validated and easy to migrate.
- Deterministic offline rendering using the same graph as playback.
- Clear crate boundaries so the engine can be tested without a window or an audio device.

## High-level view

```text
┌─────────────────────────────────────────────────────────────────────┐
│ UI process (GPUI main thread)                                       │
│  ┌──────────────┐  ┌──────────────┐  ┌───────────────────────────┐  │
│  │ Transport UI │  │ Timeline     │  │ Piano roll / mixer / etc. │  │
│  └──────┬───────┘  └──────┬───────┘  └─────────────┬─────────────┘  │
│         └─────────────────┴────────────────────────┘                │
│                           │                                          │
│                  Project model + edits                              │
└───────────────────────────┼──────────────────────────────────────────┘
                            │ lock-free command queue / snapshots
┌───────────────────────────▼──────────────────────────────────────────┐
│ Audio engine (real-time thread)                                      │
│  Transport → event scheduler → tracks → instruments/effects → master │
│  Fixed internal block (64 frames), sample-accurate event offsets     │
└───────────────────────────┬──────────────────────────────────────────┘
                            │ lock-free telemetry queue
┌───────────────────────────▼──────────────────────────────────────────┐
│ UI (meters, playhead, CPU load, xrun count)                          │
└──────────────────────────────────────────────────────────────────────┘
```

The UI and the engine never share mutable state. The UI owns the editable `Project`; the engine receives immutable snapshots or compact edit commands and owns the DSP state. Snapshots are cheap by construction: tracks and clip notes sit behind `Arc`, so cloning a project copies one pointer per track, and an edit (`Arc::make_mut`, via `Project::track_mut`) copies only the track or note list it changes. This matters at scale: the UI's cached regions, the undo history and the engine all hold snapshots, and a value drag commits an edit on every pointer move. The audio callback writes telemetry into a preallocated SPSC ring buffer; the UI drains it.

## Crates

| Crate | Depends on | Responsibility |
| --- | --- | --- |
| `justice-core` | serde, thiserror | IDs, musical time, project model, validation, edit commands |
| `justice-dsp` | none (pure math) | Oscillators, envelopes, filters, dynamics, utilities |
| `justice-engine` | core, dsp, hound | Voice allocation, scheduling, graph, offline render, WAV |
| `justice-project` | core, serde_json | `.jstc` schema, atomic save, load, migrations, backups |
| `justice-audio` | core, cpal (later) | Device enumeration, backend abstraction, stream lifecycle |
| `justice-midi` | core, midir (later) | MIDI input, device hotplug, MIDI Learn |
| `justice-ui` | core, project, gpui | GPUI views, timeline painting, interaction |
| `justice-app` | all of the above | CLI parsing, app startup, logging, error reporting |
| `justice-testkit` | core | Signal analysis, golden audio helpers, fixtures |

Rules:

- `justice-core` has no audio, UI or filesystem dependencies.
- `justice-dsp` has no knowledge of projects, tracks or files.
- `justice-engine` can render without an audio device.
- `justice-ui` never contains DSP.
- Only `justice-app` decides process-level concerns (logging, panic handling, CLI).

## Threading model

| Thread | Owns | Must never |
| --- | --- | --- |
| UI main | Project model, GPUI entities, undo stack | Block on the audio thread, allocate in a paint hot loop without need |
| Audio callback | DSP graph, voices, transport, meters | Allocate, lock, perform I/O, log, panic, wait |
| MIDI input | Device handles, raw MIDI | Touch the DSP graph directly |
| Disk I/O worker | Save/load, asset decoding, waveform peaks | Mutate the live project without synchronization |
| Offline render worker | A private renderer and project snapshot | Touch the live audio device |

Communication:

- UI → engine: preallocated SPSC command ring (`rtrb`), or a pointer swap to an immutable snapshot prepared off-thread.
- Engine → UI: preallocated SPSC telemetry ring (playhead, peak meters, CPU load, xrun count).
- MIDI → engine: timestamped events merged into the same event queue as sequenced notes.
- Disk → UI: completion messages through the UI executor; the project model is updated on the UI thread.

The audio callback may only pop a bounded number of commands per block. If the queue is full, the UI retries; the engine never grows memory.

## Engine

### Block processing

The engine processes a fixed internal block of 64 frames. A device callback of 128, 256 or 1024 frames is split into internal blocks, so behavior is independent of the hardware buffer size. This makes scheduling, automation and tests deterministic across devices.

```
device callback (N frames) → for each 64-frame block → render graph → interleave → device
```

### Event scheduling

Musical positions are stored in ticks (960 PPQ) and converted to frames at the project tempo. Events carry a frame position and a sample offset inside the current block:

```rust
struct ScheduledEvent {
    frame: u64,
    offset_in_block: u16,
    target: TrackIndex,
    kind: EventKind, // NoteOn, NoteOff, Parameter, ...
}
```

Offline rendering precomputes and sorts the event list. Live playback uses a lookahead scheduler that fills a small event queue ahead of the playhead. Both paths share the same event types and voice code.

### Graph

The v1 graph is deliberately simple:

```text
Track 0: instrument → gain/pan ─┐
Track 1: instrument → gain/pan ─┼→ master gain → limiter → output
Track 2: audio clip  → gain/pan ─┘
```

Effects, sends and buses are inserted between a track and the master. Every node reports its latency in frames; the graph computes delay compensation so parallel paths stay aligned. Built-in devices are zero-latency in v1, but the mechanism exists before plugins arrive.

### Voice allocation

Each instrument owns a fixed pool of voices allocated at project load or device start. Note-on finds an idle voice or steals the oldest/quietest voice using a deterministic policy. No allocation occurs on note-on. Voice state includes oscillator phase, envelope stage and filter state.

### Denormals and NaN

Feedback paths (filters, reverbs, compressors) include a tiny DC offset or a flush-to-zero guard. Debug builds assert that rendered buffers contain no NaN or infinity. A NaN in the graph is a bug, not a valid signal.

## Project model

The project model is a plain Rust data structure with `serde` derives:

- `Project`: sample rate, tempo, time signature, tracks, master, ID allocator.
- `Track`: ID, name, kind, mute/solo, volume, pan, instrument, clips.
- `Clip`: MIDI or audio, start, length, notes or asset reference.
- `Note`: pitch, velocity, start, duration.
- `Instrument`: tagged enum, starting with `Subtractive`.
- `Effect`: tagged enum, added in the mixer milestone.

All IDs are newtypes over `u64` and are unique within a project. `Project::validate()` checks ranges, uniqueness, clip bounds and finite parameter values. Loading always validates; the engine may assume a valid model.

Edits are commands with deterministic inverses. The UI applies a command to the model, records the inverse for undo, and schedules an engine update. Commands that affect only the UI (selection, zoom) are not part of undo.

## UI

GPUI is pinned to an exact version because it is pre-1.0 and evolves quickly. The UI is a single main window with dockable panels:

- Top: transport, tempo, time signature, position, CPU/meter, project name.
- Left: browser.
- Center: track headers and the arrangement timeline or clip launcher.
- Bottom: dock with the selected track's device chain (ADR-0012), the mixer, or the piano roll.

Panels other than the arrangement are toggled from the toolbar and can be docked or float inside the window; commands live in a searchable command palette (Ctrl+P) instead of a menu bar, and Ctrl+K lists every shortcut (ADR-0015).

The window is split into cached regions (top bar, clock, arrangement, browser, devices, mixer). The workspace owns the state and hands each region props, and GPUI redraws a region only when its props change. Frame-time rules are in [`gpui.md`](gpui.md) (ADR-0016). The timeline and piano roll are custom-painted on a GPUI canvas, not composed from thousands of widgets. Interaction is handled by a small state machine (idle, drag clip, resize, draw note, select). Hit-testing uses the same geometry as painting (`timeline::Timeline`). Colours come from a `Theme` global that follows the desktop theme (ADR-0014). `DESIGN.md` is the visual and interaction specification.

The UI renders at display refresh rate; the playhead is driven by engine telemetry, not by the UI clock, to avoid drift.

## Project format

See [project-format.md](project-format.md). In short:

- A project is a folder.
- The document is `<name>.jstc`, JSON with a `schema_version`.
- `samples/` holds imported and recorded audio; `renders/` holds bounces and freezes.
- `backups/` holds timestamped document copies, pruned by count.
- `cache/` holds regenerable data (waveform peaks, analysis).
- Saves are atomic: write temp file, fsync, rename.

## Plugin strategy

1. Built-in devices first. They are part of the product and the test suite.
2. CLAP next, using `clack-host`. CLAP is permissive, modern and designed for hosts.
3. LV2 after CLAP, using the LV2 C API or a maintained Rust binding.
4. VST3 only after an explicit licensing decision. The SDK is GPLv3 or commercial; it is incompatible with an MIT/Apache host without a Steinberg license.

Plugin scanning, sandboxing and crash isolation are separate design problems, documented when that milestone starts.

## Error handling

- Libraries use typed errors (`thiserror`) and never panic on user input.
- The app uses `anyhow` for context at the boundary.
- Project loading validates and reports a path plus a precise reason.
- The audio thread has no error path that can panic; invalid commands are dropped and counted.
- A panic in the UI is caught at the app boundary and logged; the project autosave remains available.

## Performance budgets

| Metric | Target |
| --- | --- |
| Audio callback | < 50% of real time at 48 kHz/128 with 24 built-in tracks |
| UI frame | < 16 ms while scrolling a 500-clip arrangement |
| Note-on to sound | < 10 ms at 48 kHz/128 including MIDI input |
| Project load | < 1 s for a 500-track project without audio decoding |
| Offline render | > 10x real time for built-in-only projects |
| Memory | No per-block allocation; steady state after load |

## Open architectural questions

- Snapshot swap vs. command queue for structural edits (track add/remove, graph changes). The likely answer is a hybrid: commands for parameters, snapshots for graph topology.
- How to implement sample-rate conversion when the device rate differs from the project rate. v1 may require matching rates and warn otherwise.
- Whether the clip launcher and arrangement share clip instances or copy-on-write references.
- How to sandbox plugins without compromising low latency.
