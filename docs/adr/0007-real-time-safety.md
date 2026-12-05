# ADR-0007: Real-time safety invariants

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0002, docs/real-time-safety.md

## Context

Audio dropouts are the most visible failure mode of a DAW. They are usually caused by operations that are harmless in normal code: allocating, locking, logging, touching the filesystem, or doing unbounded work in the audio callback.

## Decision

The audio callback and everything reachable from it must be **real-time safe**:

- No heap allocation or deallocation.
- No locks, blocking channels, `sleep`, `join` or `yield`.
- No file, network, device, logging or formatting operations.
- Bounded work per block; bounded command processing.
- No panics, `unwrap` or `expect` on user/device data.
- No NaN or infinity; denormal guards in feedback paths.
- All buffers allocated during `prepare`, never during `process`.

Communication uses preallocated SPSC rings (`rtrb`) and immutable snapshots. Structural graph changes are prepared off-thread and swapped at block boundaries; the old graph is freed off the audio thread.

## Consequences

Positive:

- Predictable latency and fewer dropouts.
- The engine is testable and deterministic.
- Clear review criteria.

Negative:

- More upfront design: arenas, pools, command queues, snapshots.
- Some convenient APIs (`Vec`, `String`, `Mutex`, `tracing`) are unavailable in the hot path.
- Plugin hosting must be carefully wrapped, because third-party code may violate the rules.

## Enforcement

- Review checklist in `docs/real-time-safety.md`.
- A future allocation-counting test harness.
- Stress tests with maximum polyphony and a full command queue.
- Benchmarks and long-running xrun tests.
