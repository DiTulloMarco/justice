# Vision

## The problem

Making music on Linux is possible, but it is rarely pleasant. The ecosystem has powerful low-level infrastructure (PipeWire, JACK, ALSA) and a handful of capable applications, yet most DAWs are ports, are tied to older UI stacks, or assume a Windows/macOS workflow. Producers who want a modern, fast, native Linux DAW often have to choose between stability, workflow and interface quality.

At the same time, Rust now has a credible real-time audio ecosystem (`cpal`, `rtrb`, `midir`, `clack`) and a GPU-accelerated UI framework in GPUI. The ingredients for a new kind of DAW exist. What is missing is a project that treats Linux as the primary platform and treats the audio engine as a first-class engineering artifact.

## The product

Justice is a native, open-source DAW for Linux with:

- **A hybrid workflow.** A clip launcher for sketching and performing, plus a linear arrangement for finishing a track. Neither view is a bolt-on: both edit the same project model.
- **A built-in instrument and effect suite.** A subtractive synth, drum machine, sampler, EQ, compressor, delay, reverb, filter, limiter, saturation and modulation effects. A new project should make sound in under a minute.
- **A fast, keyboard-first interface.** GPU-rendered timeline, piano roll and mixer, designed for dense projects and low input latency.
- **Self-contained projects.** A folder with a versioned JSON document, audio assets, renders, backups and a regenerable cache. No database lock-in, no proprietary blob.
- **Deterministic offline rendering.** Playback and bounce use the same graph. Rendering is faster than real time and reproducible.
- **Real-time safety by construction.** The audio callback never allocates, locks, performs I/O or waits. This is enforced by architecture, review and tests.

## Who it is for

1. **Electronic producers and beatmakers** who want a fast pattern/clip workflow, built-in synths and drums, and a mixer that does not get in the way.
2. **Songwriters and composers** who need MIDI editing, arrangement, audio recording and a clean mixing path.
3. **Linux users** who are tired of compromising on native integration, latency or interface quality.
4. **Rust and audio developers** who want a readable, well-tested codebase to learn from and contribute to.

## What makes Justice different

| Dimension | Justice |
| --- | --- |
| Platform | Linux first: PipeWire, JACK and ALSA, Wayland and X11 |
| UI | GPUI, GPU-rendered, single dockable window, keyboard-first |
| Engine | Rust, fixed internal block, sample-accurate events, PDC from day one |
| Workflow | Clip launcher and arrangement in the same project |
| Project | Folder + versioned `.jstc` JSON + audio pool + backups |
| Rendering | Same graph online and offline, deterministic bounce |
| Licensing | MIT/Apache-2.0, no telemetry, no account |

## Non-goals for v1

- Windows and macOS as officially supported platforms. The engine is portable, but the UI and packaging target Linux first.
- Video editing, scoring to picture, or post-production workflows.
- Cloud collaboration, accounts, marketplaces or subscription features.
- AI generation. Justice is a tool for making your own music.
- VST3 hosting under the current permissive license. This is a legal constraint, not a technical preference; see ADR-0006.
- A full modular patching environment. Routing is flexible, but the product is a DAW, not a modular synth.

## Product principles

1. **Audio first.** A beautiful interface that crackles is a failure. Engine correctness, latency and stability outrank visual polish.
2. **No allocation in the callback.** Real-time safety is a hard invariant, not a best effort.
3. **Everything is undoable.** Edits are commands with deterministic inverses. Destructive operations are explicit.
4. **The project is the user's.** Plain, documented, versioned formats. Assets travel with the project. No lock-in.
5. **Keyboard-first, mouse-friendly.** Every frequent action has a shortcut; every shortcut is discoverable.
6. **Measurable performance.** We track callback time, xruns, UI frame time and render speed. Regressions are bugs.
7. **Boring where it matters.** The engine uses well-understood DSP and synchronization primitives. Cleverness belongs in the workflow, not in the audio callback.
8. **Open by default.** Public roadmap, public design decisions (ADRs), public issues, permissive license.

## Success criteria

These are targets, not guarantees, and will be refined as the engine matures:

- 48 kHz, 128-frame buffer, 24 tracks with built-in devices, no xruns for one hour on the reference machine.
- Audio callback CPU below 50% in the same scenario, with headroom for plugins.
- UI frame time below 16 ms while scrolling a 500-clip arrangement.
- Offline render at least 10x faster than real time for a built-in-only project.
- 100% round-trip fidelity for project save/load, including unknown-field preservation where practical.
- Zero panics on malformed project files; all input validated.
- A new user can create a project, add a synth, draw a melody and export a WAV without reading documentation.

## Open questions

- How far should the clip launcher and arrangement share editing semantics? (See ADR-0008 and future ADRs.)
- Which time-stretch algorithm gives the best quality/CPU trade-off for v1? (Offline first, real-time later.)
- Should the mixer support arbitrary bus routing in v1 or a fixed master + group hierarchy?
- Which plugin format order after CLAP: LV2, then VST3 only with a licensing decision?
- ~~Should the UI follow the desktop's Omarchy/GTK palette?~~ Yes, on Omarchy; see ADR-0014.
- FL-style pattern reuse is linked clips on per-track clips (ADR-0013, accepted): Ctrl+D links, Alt+D copies.
