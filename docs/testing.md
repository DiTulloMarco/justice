# Testing

Justice is audio software. A test suite that only checks that code compiles is not enough. The strategy has four layers: deterministic unit tests, integration tests over the project and engine, golden-audio checks with tolerances, and manual/hardware validation for latency and device behavior.

## Commands

```bash
cargo test --workspace                 # all tests
cargo test -p justice-dsp              # DSP only
cargo test -p justice-engine -- --nocapture
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
make ci                                # format + lint + test
```

## Test layers

### 1. Unit tests

Live next to the code. Cover:

- Musical time conversions (ticks ↔ frames) at several tempos and sample rates
- ID allocation and uniqueness
- Parameter validation and rejection of malformed values
- Oscillator frequency, phase wrapping and polyBLEP behavior
- Envelope attack/decay/sustain/release timing
- Filter stability and cutoff response
- Gain, pan and dB conversion
- Limiter ceiling and release

Unit tests must be deterministic. No randomness, no wall-clock time, no audio device.

### 2. Integration tests

Exercise the public API of a crate:

- `justice-project`: create → save → load → compare; backups; migration; invalid schema; path traversal
- `justice-engine`: build a project, render offline, inspect the buffer
- `justice-app`: run the binary with `assert_cmd`, check exit codes and output files

Integration tests use `tempfile::TempDir` and never write into the repository.

### 3. Golden audio

For DSP and rendering, compare against reference audio with a tolerance, not a byte-for-byte hash. Floating-point results can differ across CPUs and optimization levels.

A golden test should check:

- No NaN or infinity
- Peak below the ceiling
- RMS within a tolerance
- Spectral centroid or band energy within a tolerance for tonal material
- Silence before the first note and after the tail
- Exact determinism when rendering twice in the same build (bitwise equality)

Golden files live in `crates/justice-engine/tests/fixtures/` and are small (a few seconds, mono or stereo 16-bit WAV) to keep the repository lean. Large references are generated on demand and not committed.

### 4. Hardware and manual tests

These cannot run in CI:

- Playback through PipeWire, JACK and ALSA
- Device hotplug and sample-rate changes
- Buffer sizes 64, 128, 256, 512, 1024
- One-hour xrun soak test
- MIDI controller input and MIDI Learn
- Recording latency and monitoring
- UI frame time while scrolling a dense arrangement

Record the machine, distribution, kernel, PipeWire/JACK version and buffer size in the test report.

## Real-time allocation checks

The audio callback must not allocate. A dedicated harness (planned) will install a counting global allocator and assert zero allocations during a prepared render block. Until then:

- Review against [real-time-safety.md](real-time-safety.md)
- Run stress tests with maximum polyphony and a full command queue
- Use `perf`/`flamegraph` on the audio thread

## Property and fuzz testing

Planned:

- `proptest` for tick/frame conversions, envelope monotonicity and filter stability
- `cargo-fuzz` for the `.jstc` parser and edit commands
- Round-trip property: any valid project serializes and deserializes to an equal project

## Benchmarks

`criterion` benchmarks will track:

- Voices per track and total polyphony
- Render speed (seconds of audio per second of CPU)
- Project load/save time
- Timeline paint time (once the UI exists)

Benchmarks are not part of `make ci` until the numbers are stable; they run on demand and before releases.

## CI

The GitHub Actions workflow runs on Linux:

1. Format check
2. Clippy with warnings as errors
3. Workspace tests
4. Release build

System dependencies for GPUI, ALSA and MIDI are installed in the workflow. The engine tests do not require an audio device; the offline renderer is the primary path. UI tests that need a display are gated or run under Xvfb when they become available.

## Definition of done

A change is done when:

- It has tests proportional to its risk
- `make ci` passes
- Real-time paths follow the safety checklist
- Public APIs have doc comments where behavior is non-obvious
- The project format change has a migration and a fixture
- The roadmap or the design documents are updated if the change alters a decision
