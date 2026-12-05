# ADR-0003: Audio backend strategy

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0009

## Context

Linux audio has three relevant paths:

- **PipeWire:** the modern default on most desktop distributions, with a graph model and PulseAudio compatibility.
- **JACK:** low-latency professional routing, often used with PipeWire's JACK compatibility layer.
- **ALSA:** the kernel-level API, always present, but without a session graph.

`cpal` supports ALSA and JACK (and other platforms) and is the most mature cross-platform Rust audio I/O crate. Native PipeWire bindings exist but are more code and less portable.

## Decision

Use **CPAL** as the first backend, behind a `justice-audio` abstraction:

```rust
trait AudioBackend {
    fn devices(&self) -> Result<Vec<DeviceInfo>>;
    fn default_device(&self) -> Result<DeviceInfo>;
    fn start(&mut self, config: AudioConfig, callback: RenderCallback) -> Result<StreamHandle>;
}
```

- The engine depends only on the abstraction, not on CPAL.
- A `NullBackend` is used for tests and offline mode.
- Device selection, sample rate and buffer size are configurable and persisted per device.
- Latency presets (recording, balanced, mixing) set sensible defaults; they do not lock the user in.
- Native PipeWire and JACK backends can be added later without touching the engine.

The audio callback uses CPAL's buffer, but the engine processes fixed 64-frame internal blocks. The callback splits larger device buffers into internal blocks and handles the remainder at block boundaries. This makes scheduling and tests independent of the hardware buffer.

## Consequences

Positive:

- Fast path to working audio on ALSA, PipeWire (via its ALSA/JACK bridges) and JACK.
- Cross-platform engine for future ports.
- Testable without a device.
- Backend can be replaced if CPAL's latency or PipeWire integration is insufficient.

Negative:

- CPAL abstracts away some PipeWire-specific features (graph routing, per-node latency).
- The ALSA bridge under PipeWire may add latency compared to a native PipeWire client.
- Device hotplug and sample-rate negotiation need explicit handling.

## Alternatives considered

- **Native PipeWire:** best integration and latency, but more code, less portable, and harder to test in CI.
- **Native JACK:** excellent for pro users, poor default for desktop users.
- **Raw ALSA:** maximum control, but no session graph and a lot of platform code.
- **Rodio/miniaudio:** too high-level; no control over buffers or device configuration.

## Follow-up

Benchmark CPAL-over-PipeWire against a native PipeWire backend at 48 kHz/64 and 48 kHz/128. If the gap is significant, add a native backend behind the same trait.
