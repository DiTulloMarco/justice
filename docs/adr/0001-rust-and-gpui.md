# ADR-0001: Use Rust and GPUI

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0002, ADR-0008

## Context

Justice needs a real-time audio engine and a dense, GPU-accelerated interface. The engine must be memory-safe, predictable and free of garbage-collection pauses. The UI must render a timeline with thousands of clips and notes without dropping frames, and must feel native on Linux/Wayland.

Candidates for the UI were egui, Iced, Slint, Qt (C++ or bindings), and GPUI. Candidates for the language were Rust, C++ and Zig.

## Decision

Use **Rust 2024** for the whole project and **GPUI** for the interface.

- Rust provides memory safety without a GC, strong concurrency primitives, a mature audio ecosystem (`cpal`, `rtrb`, `midir`, `clack`) and a first-class testing story.
- GPUI is a GPU-rendered, hybrid immediate/retained UI framework used in production by Zed. It supports Wayland and X11 on Linux and is Apache-2.0.
- GPUI is pinned to an exact version (`=0.2.2`) and isolated behind the `justice-ui` crate. The engine has no GPUI dependency.

## Consequences

Positive:

- One language across engine, UI and tooling.
- No GC pauses; predictable audio behavior.
- GPU rendering for dense timelines.
- Apache-2.0 is compatible with the project's MIT/Apache-2.0 license.

Negative:

- GPUI is pre-1.0 and its API changes. Pinning and wrapping it limits the blast radius but requires periodic upgrades.
- GPUI documentation is thin; examples and Zed's source are the reference.
- The UI layer is Linux-first; Windows/macOS support depends on GPUI and is not a v1 goal.
- Rust compile times are significant; the workspace uses a fast dev profile for dependencies.

## Alternatives considered

- **egui:** mature and simple, but immediate-mode redraw cost and visual ceiling are a poor fit for a professional DAW timeline.
- **Iced:** good architecture, but custom GPU painting of a timeline is less direct and the ecosystem is smaller.
- **Slint:** strong declarative UI, but less suited to custom canvas-heavy editors and a smaller audio/UI community.
- **Qt:** mature, but C++/bindings add complexity and licensing considerations; the project would lose the single-language advantage.
- **C++/JUCE:** proven for audio, but memory safety and build complexity are worse, and the UI would not be GPU-modern by default.
