# DESIGN.md: Justice interface design

Justice is a native Linux DAW built in Rust and GPUI. The interface combines **FL Studio's speed of use** (immediate playback, fast pattern reuse, step programming) with **Ableton Live's professional structure** (one window, per-track device chains, clear signal flow).

This document describes the interface as built, with planned parts marked **(planned, Mx)** against [`docs/roadmap.md`](docs/roadmap.md). Decisions behind it live in [`docs/adr/`](docs/adr/): ADR-0008 (layout), ADR-0012 (device chain), ADR-0013 (hybrid workflow), ADR-0014 (theme).

---

## 1. Principles

- **High density, no decoration.** Every pixel conveys musical or technical state. No drop shadows, no gradients, compact padding.
- **Sharp and tactile.** Corner radii are 2–3 px (`theme::RADIUS` = 3 px); structure comes from 1 px hairlines and surface steps, not cards floating on shadows.
- **Honest controls.** Anything that cannot be used yet is drawn at the disabled text level and is not clickable. Empty browser categories name the milestone that fills them.
- **Native to the desktop.** Colours and the monospace font come from the desktop theme (ADR-0014).

---

## 2. Colour system

Views never use colour literals. They read a `Theme` (crate `justice-ui`, `theme.rs`) through `theme::active(cx)`.

### Sources

1. **Omarchy:** `~/.local/state/omarchy/current/theme/colors.toml`, followed live (polled every 750 ms) as the user switches themes. Works for dark and light themes.
2. **Built-in "Industrial Dark Studio"** when Omarchy is absent, or with `JUSTICE_THEME=builtin`.
3. **Override:** `JUSTICE_THEME_COLORS=<path>` loads any compatible `colors.toml`.

### Tokens

| Token | Used for | From Omarchy `colors.toml` | Built-in |
| --- | --- | --- | --- |
| `canvas` | Timeline background, wells | `dark_background` | `#141619` |
| `panel` | Browser, headers, bars, dock | `background` | `#1C1E24` |
| `elevated` | Device cards, selected rows | background → foreground 6% | `#252830` |
| `control` | Buttons, knob slots at rest | background → foreground 10% | `#2E323C` |
| `border` | 1 px hairlines, grid bar lines | background → foreground 16% | `#323642` |
| `text` / `text_muted` / `text_disabled` | Labels: primary / metadata / unavailable | `foreground` at 100 / 62 / 38% | `#EBEBFA` at 87 / 60 / 38% |
| `accent` | Selection, play, active tabs, knob value arcs | `accent` | `#C82333` |
| `on_accent` | Text on accent or clip colours | higher-contrast of panel / text | `#EBEBFA` |
| `record` | Record, playhead, wordmark | `red` | `#C82333` |
| `meter_ok` / `meter_warn` / `meter_clip` | Meters: nominal / headroom / clipping | `green` / `yellow` / `bright_red` | `#3B9E6E` / `#D4A338` / `#FF1E27` |
| `clips[0..6]` | Track and clip colours, cycled by track | blue, cyan, yellow, magenta, green, orange, each 25% towards `background` | slate blue, muted teal, ochre, plum, olive, rust |

Surfaces are mixed from `background` towards `foreground` rather than read from `lighter_background`, whose meaning differs between dark and light themes. Mute chips use `meter_warn`; solo chips use `accent`.

---

## 3. Typography

- **UI text:** GPUI's default sans family. Sizes: 9–10 px for labels and badges, 11–12 px for controls and lists, 13–14 px for track names, 15 px for the position display.
- **Numbers:** every value that changes during playback or editing (position, time, tempo, dB, Hz, ms, pan, grid, counts) uses the fontconfig `monospace` family (`theme::mono_font()`; on Omarchy, the font chosen with `omarchy font set`). A monospace face makes digits fixed width, so readouts never jitter.
- **Formats** (`format.rs`): position `BAR.BEAT.SIXTEENTH` (one-based), time `M:SS.mmm`, gain `-6.0 dB` / `+3.0 dB` / `-inf dB`, pan `C` / `25L` / `40R`, frequency `440 Hz` / `2.20 kHz`, durations `5 ms` / `1.50 s`, grid `1/16` / `1 bar` / `4 bars`.

---

## 4. Layout

One window (ADR-0008), five fixed zones:

```text
┌──────────────────────────── top bar (44 px) ────────────────────────────┐
│ JUSTICE  project    ■ ▶ ● LOOP  TEMPO SIG [1.1.1] TIME    48 kHz · CPU  │
├──────────┬──────────────┬───────────────────────────────────────────────┤
│ browser  │ track headers│ ruler (28 px)                                 │
│ (240 px) │ (200 px)     │ arrangement timeline: lanes of 56 px          │
│          │              │                                               │
├──────────┴──────────────┴───────────────────────────────────────────────┤
│ dock (220 px): [Devices | Mixer] tabs (28 px) · selected track          │
│ device chain of the selected track, or channel strips + pinned master   │
├──────────────────────────── status bar (24 px) ─────────────────────────┤
```

1. **Top bar.** Left: wordmark and project name. Centre: stop, play (latched while playing), record and loop (disabled until M5 and M3), tempo, time signature, position display, time. Right: sample-rate and device badge, CPU (placeholder until M3).
2. **Browser** (toggle Ctrl+Alt+B). Ableton categories: Instruments, Audio Effects, Plug-ins, Current Project. Project tracks are clickable and select the track. Drag and drop and search are **(planned, M4)**.
3. **Arrangement.** Track headers (colour bar, number, name, kind, volume, pan, mute and solo chips) beside a custom-painted timeline. The clip launcher is **(planned, M7)** and will share this centre zone (Tab switches views).
4. **Dock** (toggle Ctrl+Alt+L, switch view with Shift+Tab):
   - **Devices:** the selected track's chain, left to right in signal order: instrument card, audio-effects slot, then the track's channel card (ADR-0012). Scrolls horizontally when wider than the window.
   - **Mixer:** one 84 px strip per track (colour bar, name, pan, fader, meter well, dB, mute and solo), master pinned on the right with the limiter chip. Meters fill once the engine publishes levels **(planned, M3)**.
   - **Piano roll and step grid** open here for the selected clip **(planned, M4)**.
5. **Status bar.** Transport state, key hints, grid resolution, theme name.

---

## 5. The device chain

The device chain is how instruments, effects and plugins are handled (ADR-0012):

- **Card frame:** 160 px tall, `elevated` surface, 22 px title bar on `control` with a power dot (`accent` when on), name, and kind (`INSTRUMENT`, `AUDIO EFFECT`, `PLUG-IN`, `MIXER`).
- **Body:** parameter sections separated by hairlines, each with a 9 px caption (`OSC`, `FILTER`, `AMP ENV`, …). Continuous parameters are knobs; discrete ones (waveform, filter type) are selector slots.
- **Knobs:** 26 px, a 270° track arc in `border`, a value arc in `accent` (bipolar parameters fill from the centre), and a pointer in `text`. Label above, monospace value below. Frequencies and envelope times use logarithmic travel.
- **Plugins (planned, M8):** the same card with the parameters the user picks; the plugin's own editor opens in a floating window.
- **Empty slot:** a bordered card saying where the next device goes. Dropping devices from the browser arrives with editing **(planned, M4/M6)**.

---

## 6. Timeline

- **Painting:** one GPUI `canvas`. In paint order: lanes (selected lane tinted with `accent` at 7%), shading after the arrangement end, grid lines (bars in `border`, beats at 55%, subdivisions at 25%), clips, ruler, playhead. Only visible ticks and clips are drawn.
- **Clips:** body in the track colour mixed 35% towards `canvas`, 1 px border (full colour when the track is selected), 14 px title strip in the track colour with the name in `on_clip`. MIDI clips show a note preview scaled to the clip's own pitch range.
- **Grid:** the finest of 1/16, 1/8, 1/4, 1 bar, 2, 4, 8, 16 or 32 bars whose lines are at least 12 px apart; shown in the status bar.
- **Ruler:** bar numbers spaced at least 36 px apart, tick marks at labelled bars. Clicking places the start marker, snapped to the grid; hold Alt to bypass snapping.
- **Playhead:** 1 px `record` line with a cap in the ruler. During playback the view pages forward to keep it visible.
- **Zoom-to-fit:** on open, and on every window resize until the user zooms or scrolls; Ctrl+0 re-enables it.

---

## 7. Interaction

### Implemented

| Input | Action |
| --- | --- |
| Space | Play from the start marker / stop and return to it (FL and Ableton default) |
| Shift+Space | Continue from where playback stopped (Ableton) |
| Home | Start marker to the beginning |
| Ctrl+Scroll, Ctrl+= / Ctrl+- | Zoom horizontally, anchored at the pointer / view centre |
| Ctrl+0 | Zoom to fit |
| Scroll, Shift+Scroll | Scroll the timeline horizontally |
| Middle-drag | Pan the timeline |
| Click ruler | Place the start marker (Alt: no snapping) |
| Click lane, header, strip, browser item; Up / Down | Select a track (shows its device chain) |
| Shift+Tab | Dock: Devices ↔ Mixer |
| Ctrl+Alt+B / Ctrl+Alt+L | Toggle browser / dock |
| Ctrl+Q | Quit |

Playback is silent and driven by the UI clock until the live engine exists (M3); the engine will then drive the playhead through telemetry.

### Planned

- **Knobs (M4):** vertical drag (up increases), Shift for 0.1× precision, double-click or Alt+click to reset to the default.
- **Faders (M6):** logarithmic travel from -inf to +6 dB with a live readout while dragging.
- **Editing (M4):** B draw tool, Delete, Ctrl+D duplicate (ADR-0013: linked or unique), Ctrl+Z / Ctrl+Shift+Z undo and redo (ADR-0011), Ctrl+S save.
- **Vertical zoom (M4):** Alt+Scroll; lane height becomes adjustable.

### States

Every interactive widget defines rest, hover (+8% `text` over the surface), pressed (+16%), selected or latched (`accent` fill with `on_accent` text) and disabled (`text_disabled`, no pointer). Focus rings (1 px `accent`) arrive with keyboard focus traversal inside panels.

---

## 8. GPUI implementation rules

- **Pair `.rounded()` with `.overflow_hidden()`** on panels, clips and meters; GPUI does not clip children to rounded corners.
- **High-frequency views are painted, not composed.** Timeline, piano roll, waveforms and meters use `canvas` with `paint_quad` and `paint_path`, with viewport culling. Small fixed sets (track headers, strips, device cards) are `div`s.
- **Painting and hit-testing share geometry.** `timeline::Timeline` maps ticks to pixels for both; the canvas records its bounds during prepaint for mouse handling.
- **One key context per zone.** The workspace registers actions in the `Workspace` context today; the timeline, piano roll and mixer get their own contexts and focus handles as they gain editing shortcuts, so keys never collide.
- **View state is not project state.** Selection, zoom, scroll and playhead live in the view and are not undoable; project edits are commands (ADR-0011).
