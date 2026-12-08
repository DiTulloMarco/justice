# ADR-0016: Cached regions, with the workspace rendering only chrome

- **Status:** Accepted
- **Date:** 2026-12-08
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0001 (Rust and GPUI), ADR-0008, ADR-0015, `docs/gpui.md`

## Context

Dragging a floating panel lagged visibly on a 3440 × 1440, 144 Hz display, even after the device panel was cached and the knob paths were replaced with quads.

We measured with GPUI's frame timer (`ZED_MEASUREMENTS=1`) and real pointer events. The window was 3440 × 1400 and the app ran in the dev profile.

- Every frame took about 8 ms, against a 6.9 ms budget at 144 Hz.
- The GPU and presentation took under 0.7 ms, and the time did not change with the window size.
- Layout and prepaint took 4.2 ms and paint took 2.3 ms, spread over about 350 elements. That is GPUI's fixed cost per element, with no single hotspot.

The workspace was one view. Any change re-rendered the whole window: a pointer move during a drag, a playhead step, a tempo drag. The partial fixes moved the cost around but did not remove it.

The overlapping quads that replaced the knob paths made the value arcs look faceted.

Two more causes turned up after the first version of this ADR, which is why it now covers them too:

- **Missed pointer events.** The drag listened with `on_mouse_move` on the root element, which GPUI calls only while the root is hovered. With the cursor on the dragged panel's title, which occludes the root, 0 of 40 moves reached the handler when dragging right or left, and the panel jumped whenever the cursor slipped off it. This was the visible stepping.
- **GPU fill.** GPU time per frame was 6.3 ms at 3440 × 1400 (2.5 ms at 1440 × 880): the root background and the timeline both painted the full window, and the compositor shares the same integrated GPU.

## Decision

1. **Every region is a cached view.** The top bar, clock, arrangement, browser, devices panel and mixer are each a `Region<P>` drawn through `AnyView::cached`.
2. **The workspace owns the state and renders only chrome.** That means panel frames, the palette, toasts and the playhead.
3. **Regions get props.** On each render the workspace hands every region a `PartialEq` props value, and a region re-renders only when its props differ. The project is passed as a `ProjectRef`, compared by a revision counter that every edit, undo and redo bumps.
4. **Regions never read entities while rendering.** They reach the workspace through `WorkspaceHandle::listener`.
5. **Per-frame state stays out of large regions.** The playhead is a one-element overlay painted over the cached arrangement, and the clock is its own region inside the top bar.
6. **Dense controls are one element.**
   - Knobs and faders are a single `canvas` each.
   - The knob's value arc is an SVG that the asset source generates, quantised to 120 steps. GPUI rasterises each step once, antialiased.
7. **Paths and full-window refreshes are banned by Clippy.** `docs/gpui.md` lists the rules that come with this ADR.
8. **Drags use window-wide capture listeners** (`window.on_mouse_event`), so every pointer move reaches them whatever is under the cursor.
9. **Every pixel is painted once.** The root has no background; regions tile the window. Overdraw went from 2.5 to 1.4 full-window layers, and GPU time from 6.3 ms to 4.7 ms per frame.

## Consequences

Measured as above:

| Situation | Before | After |
|---|---|---|
| Dragging a floating panel: median frame, dev profile | 8.0 ms | 3.7 ms |
| Dragging a floating panel: median frame, release | — | 3.2 ms |
| Playback: median frame, dev profile | ~8 ms | 3.4 ms |
| Dragging a floating panel: layout nodes | ~350 | ~90 |
| Playback: layout nodes | ~350 | ~30 |
| UI-thread busy time during a drag | ~26% | ~8% |
| Drag moves reaching the handler, cursor on the panel | 0–18 of 40 | 40 of 40, every direction |
| GPU time per frame at 3440 × 1400 | 6.3 ms | 4.7 ms |

Positive:

- Frames fit comfortably in a 144 Hz budget on the reference laptop.
- Knob arcs are smooth again.
- The cost of a frame now tracks what changed, so the piano roll, the plug-in host and the meters can each be added as a region without slowing the others.

Negative:

- Props must hold everything a region shows. Forgetting a field means a stale region; reading an entity instead silently disables the cache.
- `docs/gpui.md` and review guard against both.
- A moving floating panel still lays out its own content on every frame, because GPUI keys the cache on absolute bounds. Panel content must stay cheap, which the one-element controls make sure of.
- A cached region replays its primitives every frame, so primitive counts still matter.

## Alternatives considered

- **Keep one view and optimise each widget.** That was tried first. It reached about 5 ms at 60 Hz, still missed 144 Hz, and the overlapping quads made the knobs look worse.
- **Move panels as an outline during a drag** (as some window managers do) and lay out once on release. It hides the problem only for drags, not for playback or value edits, and feels dated.
- **A release-only fix** by raising the dev profile's optimisation. Our code is only part of the cost: GPUI already builds at `opt-level = 2` in dev. The per-element cost remains in any profile.
