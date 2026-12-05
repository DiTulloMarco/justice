# ADR-0002: Workspace architecture and engine/UI separation

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0007, ADR-0009, ADR-0011

## Context

A DAW couples two very different workloads: a hard-real-time audio engine and a latency-tolerant, allocation-heavy UI. Sharing mutable state between them is the classic source of dropouts, race conditions and unreproducible bugs.

## Decision

Use a Cargo workspace with explicit crate boundaries:

- `justice-core`: model, IDs, time, validation, edit commands. No audio, UI or filesystem.
- `justice-dsp`: pure DSP primitives. No project knowledge.
- `justice-engine`: scheduling, voices, graph, offline render. No UI, no device required.
- `justice-project`: `.jstc` persistence, migrations, backups.
- `justice-audio`: device backend abstraction (CPAL implementation).
- `justice-midi`: MIDI input and mapping.
- `justice-ui`: GPUI views and interaction.
- `justice-app`: binary, CLI, logging, process-level concerns.
- `justice-testkit`: signal analysis and test helpers.

The UI owns the editable project model. The engine owns DSP state. They communicate through:

- A preallocated SPSC command queue for parameter and transport changes.
- Immutable graph snapshots for structural changes, prepared off-thread and swapped at a block boundary.
- A preallocated SPSC telemetry queue for playhead, meters, CPU and xruns.

No `Mutex` or shared mutable project is allowed on the audio path.

## Consequences

Positive:

- The engine is testable without a window or audio device.
- UI freezes cannot stall audio.
- Clear ownership and review boundaries.
- Crates can be reused (e.g., a future headless renderer or CLI).

Negative:

- More crates and more boilerplate than a single binary.
- Snapshot swapping and command queues add complexity.
- Cross-crate changes require discipline and versioned internal APIs.

## Alternatives considered

- **Single crate:** simpler at the start, but no enforced boundaries and easy accidental coupling.
- **Separate processes (UI ↔ engine over IPC):** strongest isolation and crash containment, but higher latency, more complexity and harder debugging. Revisit if plugin sandboxing requires it.
- **Shared state behind a lock:** simple, but unacceptable on the audio thread.
