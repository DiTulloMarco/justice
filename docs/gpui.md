# GPUI usage policy

Rules for UI code in `justice-ui`. They exist because a DAW is drawn continuously: during playback, while a panel is dragged, and while a knob turns. A frame that misses the display's refresh shows up as stutter or lag. The rules below are requirements for new code and for review.

## The budget

- **Smoothness is more than frame time.** A drag that misses pointer events jumps however fast frames are (rule 10), and GPU time counts as much as CPU time (rule 11).
- **Target:** a frame takes at most **4 ms median and 6 ms at the 99th percentile** in the dev profile (`make run`), at 3440 × 1440, while playing or while dragging a floating panel. Today both situations take about 3.5 ms.
  - At 144 Hz the whole frame budget is 6.9 ms, and the compositor and GPU need their share of it.
  - At 60 Hz this leaves plenty of room. That is why problems hide on a 60 Hz laptop, so always measure against 144 Hz.
- **Measure** with GPUI's own timer, which includes layout, paint and GPU submission:

  ```sh
  ZED_MEASUREMENTS=1 make run 2>&1 | grep "frame duration"
  ```

  Make the window large, then play and drag a floating panel. Look at the median and the 90th percentile, not the best frame.
- A change that adds UI to a region that redraws often says in its pull request what it measured.

## Where frame time goes

GPUI rebuilds what it draws every frame. Each element costs `request_layout` (taffy), `prepaint` (hitboxes, element state), `paint` (scene primitives) and allocations, whether or not anything changed. On the reference laptop (Ryzen with Radeon Vega, dev profile), that is roughly 10 µs per element and about 1 µs per primitive. The GPU part is under 0.5 ms and does not grow with the window size, so the cost is almost all CPU.

Before the window was split into cached regions, it was one view: about 350 elements and 8 ms per frame. Now a drag lays out about 90 elements and a playing frame about 30, at about 3.5 ms. About 1 ms of that is GPUI's fixed cost per frame, so there is little left to gain from caching more. The rules keep it that way.

## Rules

### 1. Every region of the window is a cached view

- A region is a `Region<P>` (`region.rs`), drawn through `region::cached`, which uses GPUI's `AnyView::cached`.
  - Examples: the top bar, the clock, the arrangement's timeline, its track headers, the browser, the devices panel and the mixer.
  - The headers are apart from the timeline because Follow scrolls the timeline on every frame of playback, and nearly all the arrangement's elements are in the headers.
- GPUI reuses a cached view's layout and paint until that view is notified, or until its bounds change.
- The root `Workspace` renders only the chrome: panel frames, the palette, toasts and the playhead. Everything else is a region.
- **A cached view that draws again draws everything inside it again**, cached or not (GPUI turns caching off for it). The mixer is therefore not cached itself: it lays out little more than its strips, and each strip in view is a cached region, so a hover costs one strip.
- **A new panel, editor or other large area is a new region.** The piano roll, the plug-in host panel and the browser tree are each a region of their own.

### 2. Regions get props, not access

- A region's props are a `PartialEq` value. The workspace hands them over whenever it notifies (`observe_self` in `Workspace::new`), and the region re-renders only when they differ.
- Hand props over before the frame, not only from the workspace's `render`. Props pushed during the render arrive after the regions were drawn from cache for that frame, and GPUI asks for no further frame until an unrelated event: a keyboard undo showed up seconds late.
- The project travels as a `ProjectRef`, compared by revision. Never compare or clone the project data itself.
- **A region never reads the workspace or any other entity in `render`.** GPUI tracks every entity read during a cached view's render and re-renders the view whenever one of them notifies. One read of the workspace undoes the cache.
- Interaction goes back through `WorkspaceHandle::listener`, which updates the workspace. The workspace changes its state, notifies, and hands new props to whatever needs them.

### 3. What changes every frame lives in the smallest possible view

- Anything that changes on every frame gets a view or overlay of its own. Examples: the playhead, the clock, meters and the CPU load.
- Never put it in the props of a large region. The playhead is painted over the cached arrangement (`arrangement::playhead`), and the clock is a region inside the top bar.
- Meters follow the same rule: the cached fader paints empty wells, a slot records where they are, and `meters::overlay`, laid over the mixer and painted every frame, fills them from telemetry.
- Long rows of strips are culled like the arrangement's rows: the mixer builds only the strips in view and stands spacers in for the rest, since even a cached replay costs time per element.

### 4. Dense, repeated controls are one element

- A control that appears many times is a single `canvas` with a fixed size that paints its own quads, sprites and text. Knobs, faders, meters, steps and pads all qualify.
- Do not build it as a `div` tree: a knob as a tree was nine elements, and a panel of knobs was most of a frame.
- `widgets::knob` and `widgets::fader` are the pattern.
- Text inside a canvas goes through `widgets::paint_text`. GPUI caches shaped lines between frames, so this is cheap.
- Hit-testing for such controls uses the same geometry as painting, as the timeline does.

### 5. Curves are SVG, never paths

- `PathBuilder` and `Window::paint_path` are banned by Clippy (`clippy.toml`).
  - GPUI tessellates and rasterises a path again on every frame it is painted, and paths render in a separate pass.
- Fixed shapes are SVG files in `assets/icons/`.
- Shapes that depend on a value are SVGs generated by the asset source and quantised to a fixed number of steps. An example is the knob's value arc (`icons::knob_arc`).
  - GPUI rasterises each path and size once, supersampled and antialiased, and keeps it in the sprite atlas.
- A curve that changes too freely for that (the EQ's response, a live spectrum: every frame would add a sprite) goes through `curve.rs`: one quad per run of pixels, its opacity how much of them the shape covers, and none overlap.
- One that stays as it is for many frames (an automation lane) is a `curve::Picture`: drawn once, then a few sprites. Free it when it is replaced or out of view, or its sprites stay in the atlas.
- Circles and rounded bars are quads with a corner radius, which are antialiased and instanced.
- Do not build a shape from many overlapping quads: it looks faceted, and every primitive costs a bounds-tree insert on every frame, cached or not.

### 6. Keep primitive counts proportional to what is visible

- Cull to the viewport, as the timeline does. Overflow clipping does not count: a clipped element is still built, laid out and replayed every frame.
- Lists that grow with the project use `uniform_list` or a computed visible range (`arrangement::visible_rows`, shared by the track headers and the lanes). Give `uniform_list` items `w_full()`: they size to their content otherwise.
- Test with a large project, not only the demo: 200 tracks must cost at most a millisecond more per frame than 3.
- Draw one primitive per visual, and skip invisible lines. For example, grid subdivisions closer than 12 px are not drawn.
- Paint a shape made of many quads (a waveform, a curve, a clip's notes) inside one `Window::paint_layer`: GPUI then finds a paint order for the whole, not for each quad, on every frame, cached or not. Inside a layer quads stay in the order they are painted.
- Even a cached region replays its primitives into the frame, so a region with thousands of quads still costs time while it sits unchanged.

### 7. Never force a full redraw

- `Window::refresh` is banned by Clippy, because it bypasses every view cache.
- Notify the view that changed: `cx.notify()` in that view, or new props from the workspace.
- GPUI itself refreshes the window for a single frame on clicks and tooltips. That is acceptable.

### 8. A cached region is sized by its parent

- The `StyleRefinement` passed to `region::cached` sets the region's size: flex, a fixed width, or `size_full`.
- The region's content cannot grow it. Give a region a size that fits its content, as the clock does.

### 9. Render functions build elements and do nothing else

- No I/O, no locking, no blocking and no sorting of project data in `render`.
- Format strings for the values shown, and nothing more.
- Clone `Arc`s and `SharedString`s, not data.
- Work that takes time goes to the background executor (as the CPU monitor and saving do), and its result arrives as state.

### 10. Drags listen to the whole window

- An element's `on_mouse_move` and `on_mouse_up` fire only while that element is hovered. During a drag the cursor is over whatever is being dragged, often an occluding floating panel, so a listener on the root misses most moves and the dragged thing jumps.
- Drags (panels, value fields, and later clips, notes and knobs) are driven by capture-phase listeners registered with `window.on_mouse_event`, which see every pointer event in the window. `Workspace::drag_listener` is the pattern.
- Test a drag by grabbing the thing itself and moving in all four directions: every move must reach the handler.

### 11. Paint every pixel once

- GPUI redraws the whole window on every frame. On an integrated GPU at 3440 × 1440, each full-window layer costs about 1 ms of GPU time, and the compositor needs its share of the same 6.9 ms at 144 Hz.
- The root has no background: the regions tile the window and paint their own, with the gaps between them as their borders and their round corners painted over (`region::corners`). Do not fill an area with the colour its parent already has (the timeline skips lanes that are the panel colour).
- A quad with rounded corners or a border runs GPUI's slower shader over its whole area. Keep full-size backgrounds square and plain.

### 12. Small, static UI is fine as `div`s

Frames, headers, buttons, menus and the palette are `div`s. The rules above are about what is repeated, dense, or redrawn often. Clarity comes first everywhere else.

## Checklist for review

- [ ] New large areas are regions; their props are `PartialEq` and cheap to compare.
- [ ] No entity is read inside a region's `render`.
- [ ] Per-frame state (time, levels, positions) is not in the props of a large region.
- [ ] Repeated controls are one element each.
- [ ] No paths and no `Window::refresh` (Clippy enforces both).
- [ ] Drags use window-wide capture listeners and were tested in all four directions.
- [ ] No full-size area is painted twice.
- [ ] Measured with `ZED_MEASUREMENTS=1` if the change touches anything that redraws during playback or a drag.
