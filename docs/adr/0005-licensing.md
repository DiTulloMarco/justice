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
