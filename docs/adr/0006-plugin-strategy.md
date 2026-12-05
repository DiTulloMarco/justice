# ADR-0006: Plugin strategy

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0005

## Context

A DAW becomes useful to professionals when it can host third-party instruments and effects. The main formats on Linux are:

| Format | License | Rust support | Notes |
| --- | --- | --- | --- |
| CLAP | MIT | Excellent (`clack`) | Modern, host-friendly, permissive |
| LV2 | ISC/MIT | Good (C API, bindings) | Linux-native, large free catalog |
| VST3 | GPLv3 or commercial | Limited (`vst3-sys`) | SDK license incompatible with MIT/Apache |
| VST2 | Deprecated, licensed | Legacy | Not recommended for a new host |

The project also ships built-in devices, which are part of the product and the test suite.

## Decision

1. **Built-in devices first.** The v1 instruments and effects are native Justice devices.
2. **CLAP next**, using `clack-host`. It is permissive, modern and designed for hosts.
3. **LV2 after CLAP**, using the C API or a maintained Rust binding.
4. **VST3 only after an explicit licensing decision.** Under MIT/Apache, the official SDK cannot be linked. Options are GPLv3 relicensing, a commercial Steinberg license, or a clean-room host with legal review.
5. **VST2 is not a goal.**

Plugin hosting must be isolated from the core engine:

- A plugin wrapper implements the same `Device` trait as built-in devices.
- Plugin scanning runs off the audio thread.
- Plugin editors are optional; a generic parameter UI is the fallback.
- A crashing plugin must not take down the app. The long-term design is out-of-process hosting; the first version may run in-process with a watchdog and clear warnings.

## Consequences

Positive:

- A legally clean path for a permissive open-source DAW.
- CLAP gives modern features (polyphonic modulation, robust parameter discovery) and a good Rust story.
- LV2 covers the Linux free-plugin ecosystem.
- Built-ins guarantee a usable product without third-party plugins.

Negative:

- VST3 users are not served until a licensing decision is made.
- Supporting three plugin formats is a large long-term maintenance burden.
- Out-of-process hosting adds IPC, shared memory and lifecycle complexity.
- Plugin latency must feed the graph's PDC.

## Alternatives considered

- **VST3 first:** broadest commercial compatibility, but incompatible with the chosen license and a heavy SDK.
- **VST2 first:** large legacy catalog, but deprecated and legally awkward.
- **No plugins:** simplest, but limits professional adoption.
- **Built-ins only forever:** coherent but too restrictive for a serious DAW.
