# ADR-0005: Licensing

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0006

## Context

Justice is a public open-source project. The license affects adoption, contribution, plugin compatibility and the ability to ship binaries.

## Decision

License Justice under **MIT OR Apache-2.0**, at the user's option. Contributions are accepted under the same dual license.

This is the Rust ecosystem norm. It is permissive, compatible with GPUI (Apache-2.0), CPAL (Apache-2.0), `clap` (MIT/Apache-2.0), `serde` (MIT/Apache-2.0), `hound` (Apache-2.0), `midir` (MIT) and CLAP (MIT).

## Consequences

Positive:

- Maximum adoption and contribution.
- Compatible with most of the Rust and audio ecosystem.
- Companies can embed or distribute Justice without copyleft obligations.

Negative:

- **VST3 hosting is not possible without a separate license.** The VST3 SDK is dual-licensed under GPLv3 or a commercial Steinberg license. Linking it into an MIT/Apache host would violate the SDK terms.
- Some GPL-only LV2 plugins cannot be bundled, though hosting them at runtime is a separate question.
- A proprietary fork can be shipped without contributing back.

## Follow-up

If VST3 support becomes a hard requirement, the project must choose one of:

1. Stay MIT/Apache and use CLAP + LV2 only.
2. Relicense to GPLv3 and accept the copyleft obligations.
3. Obtain a commercial Steinberg license and keep the VST3 host component under compatible terms.
4. Implement a clean-room VST3 host without the SDK, subject to legal review.

This decision is recorded in ADR-0006 and must be revisited before any VST3 work starts.

## Amendment (2026-12-11): MPL-2.0 dependencies

Audio files other than WAV and FLAC (MP3, OGG Vorbis, M4A/AAC, AIFF) are decoded with
`symphonia`, licensed **MPL-2.0**. The MPL is a file-level copyleft: its terms apply to
Symphonia's own source files, which stay MPL and available from crates.io, and put no
condition on Justice's code or on distributing Justice binaries under MIT OR Apache-2.0.
Changes made to Symphonia's files themselves would have to be published under the MPL;
Justice uses the crate unmodified. Further MPL dependencies are acceptable on the same
terms; GPL and LGPL dependencies are not.

## Amendment (2026-12-13): MP3 export

The MP3 encoders that could be linked into Justice (LAME and its bindings) are LGPL, which
this record rules out. MP3 export therefore runs the system's own `lame` (or `ffmpeg`) as a
separate program on a temporary 24-bit WAV; nothing LGPL is linked. Without either installed,
the format is shown as unavailable. FLAC export uses `flacenc` (Apache-2.0).
