# ADR-0008: Single-window dockable UI

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0001

## Context

DAWs use different window models:

- Ableton Live: one main window, with optional secondary windows for detail views.
- FL Studio: a multi-window workspace with floating windows.
- Bitwig/Reaper: dockable panels and detached views.

GPUI supports multiple windows, but multi-window state, focus and platform quirks add complexity. A single window with dockable panels is easier to make coherent and to test.

## Decision

Use a **single main window with dockable/resizable panels**:

- Top: transport and global controls.
- Left: browser (collapsible).
- Center: track headers beside the arrangement or clip launcher.
- Bottom: dock with the selected track's device chain, the mixer, or the piano roll.
- Bottom edge: status bar.

> **Amended 2026-12-08:** the browser moved from the right to the left, and track headers now sit beside the timeline. Both Ableton Live and FL Studio put the browser on the left, and the device chain needs the full width of the dock (ADR-0012). `DESIGN.md` §4 has the sizes.
>
> **Amended again 2026-12-08 by ADR-0015:** every panel except the arrangement can be toggled from the toolbar and can float inside the main window.

Detached windows for the mixer and piano roll may be added later as a power-user feature. The layout is persisted per project or globally (decision deferred).

## Consequences

Positive:

- One focus model, one keyboard context, simpler state.
- Easier to make the UI feel like a single instrument.
- Better for small screens and tiling window managers (important on Omarchy/Hyprland).
- Simpler GPUI integration and testing.

Negative:

- Less flexible than a fully floating multi-window workspace.
- Users who want the mixer on a second monitor must wait for detached views.
- Panel layout persistence needs design.

## Alternatives considered

- **Multi-window from day one:** more flexible, but higher complexity and more platform edge cases.
- **Single view at a time:** simpler, but slow for real work.
- **Tiling-only workspace:** interesting for Hyprland users, but unfamiliar to most DAW users.
