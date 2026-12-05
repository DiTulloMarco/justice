# ADR-0010: Testing strategy

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** docs/testing.md

## Context

Audio software fails in ways that are hard to see: silent NaNs, drift, aliasing, dropouts, non-deterministic renders, corrupt projects. A compile-only or UI-only test suite is insufficient.

## Decision

Use a four-layer strategy:

1. **Unit tests** for time conversions, validation, DSP primitives and parameter ranges.
2. **Integration tests** for project save/load, migrations, engine rendering and the CLI.
3. **Golden audio tests** with tolerances (RMS, peak, spectral centroid, silence) and bitwise determinism within a build.
4. **Hardware/manual tests** for devices, latency, xruns, MIDI and recording.

Additional practices:

- The offline renderer is the primary test path; tests never require an audio device.
- CI runs format, clippy, tests and a release build on Linux.
- A future allocation-counting harness enforces real-time safety.
- Property tests and fuzzing target time math and the project parser.
- Benchmarks track render speed and DSP cost, but are not gating until stable.

## Consequences

Positive:

- Regressions are caught before users hear them.
- The engine can be developed headlessly and in CI.
- Project format changes are protected by fixtures.

Negative:

- Golden audio needs careful tolerance design to avoid flaky tests.
- Hardware behavior still requires manual validation.
- Test infrastructure (fixtures, signal analysis, allocation harness) is real work.

## Alternatives considered

- **Only unit tests:** fast but blind to integration and format issues.
- **Only end-to-end tests:** slow and hard to diagnose.
- **Byte-for-byte golden files:** too brittle across CPUs and optimization levels.
- **Manual QA only:** unacceptable for a DAW.
