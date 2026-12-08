# ADR-0015: Toggleable panels, docked or floating, and a command palette instead of menus

- **Status:** Accepted
- **Date:** 2026-12-08
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0008 (amended by this ADR), ADR-0012

## Context

ADR-0008 chose a single window with fixed panels. Two things from FL Studio are worth keeping that it did not cover:

- **Panel toggles in the toolbar.** One click (or F-key) opens or closes the browser, channel rack, mixer and piano roll.
- **Floating windows**, which some people like for plugins and the mixer. Others prefer everything fixed, as in Ableton.

Menus are the other question. A classic File/Edit/View bar is familiar but slow, hides shortcuts, and Wayland has no global menu bar to put it in.

On Hyprland and other tiling compositors, separate OS windows are tiled unless a window rule floats them; the application cannot force it.

## Decision

1. **Every panel except the arrangement has a toolbar icon** that opens and closes it, with FL Studio's keys (Alt+F8 browser, F6 devices, F9 mixer; F7 piano roll when it exists). A click on an open panel that is hidden behind another brings it forward first; a second click closes it.
2. **Each panel is docked or floating, per panel.** Docked panels live in a fixed slot: the browser on the left, the others as tabs in the bottom dock. Floating panels hover over the workspace, can be moved by their title bar and resized from the corner, and remember their position. The arrangement is always docked. So is the device chain (amended 2026-12-08, owner's decision): it follows the selected track, as in Ableton, and belongs under it.
3. **Floating panels are drawn inside the main window**, not as OS windows, so they behave the same on every compositor and never fight the tiler. Plugin editors (M8) are the exception: CLAP editors are native windows; they are created as transient windows of the main window, which tiling compositors float by default.
4. **A command palette replaces menus.** Ctrl+P (or the Commands pill in the top bar) drops a searchable sheet listing every command, grouped (Project, Edit, Transport, Panels, View), each with its shortcut drawn as keycaps. Typing filters with fuzzy matching; arrows and Enter run a command; Esc closes. Unavailable commands are shown dimmed rather than hidden, so the list is stable.
5. **Ctrl+K shows every shortcut**, keys first, mouse gestures included, in the same sheet design. This follows Omarchy's convention (Super+K lists the desktop keybindings), so users look for shortcuts in one place across the desktop and the app. Both sheets read one shortcut table.

## Consequences

Positive:

- FL users get one-click panel toggles; Ableton users can keep a fixed layout; both can mix.
- Every shortcut is discoverable in one place, which `vision.md` asks for ("every shortcut is discoverable").
- No dependency on desktop menu integration.

Negative:

- In-window floating panels cannot move to a second monitor. Detached OS windows can be added later as a third placement.
- Panel layout is not yet persisted between sessions.
- A command palette is less familiar than a menu bar to first-time users; the Commands pill in the top bar mitigates this.
