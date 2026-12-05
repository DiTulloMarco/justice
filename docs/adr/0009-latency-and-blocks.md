# ADR-0009: Configurable latency and fixed internal block

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0003

## Context

Latency is not a single product setting. It depends on what the user is doing:

- Recording and live monitoring need the smallest stable buffer.
- Mixing a dense project with many plugins needs CPU headroom and a larger buffer.
- Offline rendering should ignore the device entirely.

The audio device, the driver and the DAW all influence latency. A DAW that hardcodes a buffer size is either unstable on modest hardware or unusable for recording.

## Decision

Latency is **user-configurable**, with presets and per-device persistence:

- Sample rate: 44.1, 48, 88.2, 96, 176.4, 192 kHz (device-dependent).
- Buffer size: 64–2048 frames (device-dependent).
- Presets:
  - **Recording:** lowest stable buffer, monitoring enabled.
  - **Balanced:** 128–256 frames, default for most work.
  - **Mixing:** 512–1024 frames, maximum headroom.
  - **Offline:** no device; render as fast as possible.
- The selected configuration is stored per device and shown with measured latency.

Internally, the engine always processes **64-frame blocks**, regardless of the device buffer. A device callback of N frames is split into internal blocks; the remainder is carried to the next callback. This ensures:

- Sample-accurate scheduling independent of buffer size.
- Identical rendered output for the same project at any device buffer.
- Stable behavior for automation and PDC.
- Tests can run offline with the same block size.

The engine reports measured callback time, CPU load and xrun count. If the callback misses its deadline, the UI warns and suggests a larger buffer.

## Consequences

Positive:

- The user can choose the right trade-off for the task.
- Recording is viable without compromising mixing.
- Offline rendering is independent of the device.
- Deterministic tests across buffer sizes.

Negative:

- More configuration UI and device-specific edge cases.
- Internal block splitting adds a small amount of code.
- Some devices only support specific rates/buffer sizes; the app must negotiate and report failures clearly.

## Alternatives considered

- **Fixed 128-frame buffer:** simple, but wrong for both recording and heavy mixing.
- **Follow the device buffer directly:** less code, but scheduling and tests become buffer-dependent.
- **Very small internal block (16 frames):** lower scheduling granularity but more per-block overhead.
- **Very large internal block (512 frames):** efficient but coarse event timing.
