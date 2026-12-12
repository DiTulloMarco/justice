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
| VST3 | MIT (since SDK 3.8, October 2025) | Limited (`vst3-sys`, `vst3`) | Largest commercial catalog; C++ SDK |
| VST2 | Deprecated, licensed | Legacy | Not recommended for a new host |

The project also ships built-in devices, which are part of the product and the test suite.

## Decision

1. **Built-in devices first.** The v1 instruments and effects are native Justice devices.
2. **CLAP next**, using `clack-host`. It is permissive, modern and designed for hosts.
3. **LV2 after CLAP**, using the C API or a maintained Rust binding.
4. **VST3 after CLAP.** ~~Only after an explicit licensing decision~~: superseded, see the amendment below.
5. **VST2 is not a goal.**

Plugin hosting must be isolated from the core engine:

- A plugin wrapper implements the same `Device` trait as built-in devices.
- Plugin scanning runs off the audio thread.
- Plugin editors are optional; a generic parameter UI is the fallback.
- A crashing plugin must not take down the app. The long-term design is out-of-process hosting; the first version may run in-process with a watchdog and clear warnings.

## Amendment (2026-12-11): VST3 is MIT

In October 2025 Steinberg released the VST 3.8 SDK under the MIT license ([Sound On Sound](https://www.soundonsound.com/news/steinberg-adopt-mit-license-vst3), [Steinberg's licensing page](https://steinbergmedia.github.io/vst3_dev_portal/pages/VST+3+Licensing/VST3+License)). The licensing block on point 4 is gone: Justice can host VST3 without relicensing. It stays after CLAP for engineering reasons (a COM-style C++ API, and on Linux the editor runs its own X11 event loop through `IRunLoop`).

## Implementation notes (2026-12-11)

The first CLAP host is `justice-plugins`, on `clack-host` 0.2:

- **Scanning** runs in a child process (`justice plugins --json`), so a plugin that crashes while loading does not take Justice down; the result is cached in `$XDG_CACHE_HOME/justice/plugins.json`. Paths: `$CLAP_PATH`, then `~/.clap`, `/usr/lib/clap`, `/usr/local/lib/clap`.
- **Running plugins are out of process** (since 2026-12-12). Each instance runs in a helper, Justice's own binary started as `justice plugin-host` (argv[0] `/proc/self/exe`), killed if Justice dies (`PR_SET_PDEATHSIG`). The helper hosts the plug-in in-process exactly as Justice used to: the instance on its main thread, the audio processor in a `try_lock` slot, parameters through lock-free rings, main-thread work on a 16 ms tick.
  - **Audio:** a shared-memory block (memfd) per helper holds the block's events and stereo buffers; Justice's audio thread writes them, wakes the helper with a futex and waits (spinning 30 µs, then the futex) up to two blocks' time (at least 2 ms) live, or without a deadline offline (checking every 50 ms that the helper is alive). A late block is silence for that plug-in and counted. The helper's audio thread is real-time through rtkit, with the same guard as Justice's.
  - **Control:** length-prefixed JSON over a Unix socket: start, state, parameters, editor, latency; the helper sends ticks, keys typed in the editor (forwarded to Justice's shortcuts) and its state once a second while it changes, kept for a reload.
  - **Failure:** a helper that exits, closes its socket or misses an 8 s request (60 s to start) is killed and its device marked crashed: silent, with Reload on the card.
  - `JUSTICE_PLUGINS_IN_PROCESS=1` (and the tests) run plug-ins in Justice instead.
- **Latency compensation:** each plug-in's latency (CLAP latency extension, VST3 `getLatencySamples`, VST2 `initialDelay`) is read at start and on every tick and kept on its slot; the engine delays every track to the slowest (instrument plus enabled effects in a row) and the metronome too, and an export renders that much longer and trims it. Before an export each plug-in processes a block of silence first (`PluginHost::settle`), for plug-ins that only report latency once running.
- **Editors** are embedded in an X11 window (XWayland) when the plugin supports it, else floating.
- **State** is saved into the project as base64 and restored when the project opens. A plugin that is not installed plays silence and keeps its saved state untouched.

**VST3 and VST2 (amendment, December 2026).** Most plug-ins users own are VST3 or VST2, so both joined CLAP behind the same `Instance` interface:

- **VST3** on the `vst3` crate (MIT/Apache bindings generated from the now-MIT SDK). Justice implements the host side itself: component handler, parameter changes, event lists, memory streams, `IPlugFrame` and the Linux `IRunLoop`. State is the component's and the controller's, in one blob.
- **VST2** through the VST 2.4 C interface directly, with the struct and event layouts of the `vst` crate (MIT, a clean-room implementation of the ABI, no Steinberg code). The crate's own host was not enough: it never sends editor idle calls, which JUCE plug-ins need for their timers, and its callbacks cannot tell instances apart. Justice keeps each instance's host state in `AEffect::user`. VST2 is frozen, so it gets no more than it needs. State is the plug-in's chunk, or its parameter values when it has no chunks. Shell plug-ins are not supported.
- Paths: `$VST3_PATH`, `~/.vst3`, `/usr/lib/vst3`, `/usr/local/lib/vst3`; `$VST_PATH`, `~/.vst`, `/usr/lib/vst`, `/usr/local/lib/vst`. Files inside other formats' bundles (`.lv2`, `.vst3`) are not mistaken for VST2.
- The same plug-in in two formats (a VST3 and a VST2 of one synth) does not start twice in one process: some share globals between their copies and crash. With helpers each runs alone, so this applies only with `JUSTICE_PLUGINS_IN_PROCESS`.

## Consequences

Positive:

- A legally clean path for a permissive open-source DAW.
- CLAP gives modern features (polyphonic modulation, robust parameter discovery) and a good Rust story.
- LV2 covers the Linux free-plugin ecosystem.
- Built-ins guarantee a usable product without third-party plugins.

Negative:

- VST3 users wait until after CLAP (no longer a licensing question).
- Supporting three plugin formats is a large long-term maintenance burden.
- Out-of-process hosting adds IPC, shared memory and lifecycle complexity.
- Plugin latency must feed the graph's PDC.

## Alternatives considered

- **VST3 first:** broadest commercial compatibility, but incompatible with the chosen license and a heavy SDK.
- **VST2 first:** large legacy catalog, but deprecated and legally awkward.
- **No plugins:** simplest, but limits professional adoption.
- **Built-ins only forever:** coherent but too restrictive for a serious DAW.
