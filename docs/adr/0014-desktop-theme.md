# ADR-0014: Follow the desktop theme

- **Status:** Accepted
- **Date:** 2026-12-08
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0008

## Context

`vision.md` left open whether the UI should follow the desktop palette. Omarchy, the primary target desktop, publishes the current theme as `~/.local/state/omarchy/current/theme/colors.toml` (24 colour keys, dark or light) and swaps that directory atomically on `omarchy theme set`. Apps that follow it (terminals, editors, the shell) change colour live.

A DAW is used for hours in one session; matching the rest of the desktop reduces visual friction, and users switch themes for day and night work.

## Decision

1. **Colours come from a `Theme` value derived from a palette**, never from literals in views.
2. **On Omarchy, the palette is the current theme's `colors.toml`**, polled every 750 ms and applied live. Polling is used because the theme directory is replaced, not edited, which breaks inotify watches.
3. **Elsewhere, the built-in "Industrial Dark Studio" palette** from `DESIGN.md` is used.
4. **Surfaces are derived** by mixing `background` towards `foreground`, so the depth hierarchy works for dark and light themes alike. Text and clip colours pick whichever candidate has the higher contrast.
5. **Overrides:** `JUSTICE_THEME_COLORS=<path>` points at any compatible `colors.toml`; `JUSTICE_THEME=builtin` ignores the desktop.
6. **Numeric readouts use the fontconfig `monospace` family**, which Omarchy sets with `omarchy font set`. It is resolved at launch.

## Consequences

Positive:

- Justice looks native on Omarchy in all 24 stock themes, including light ones, and follows theme changes without a restart.
- The palette format is plain TOML; GTK or other desktops can be supported by adding another source.

Negative:

- Brand colour is not fixed: the accent is the theme's, and record/playhead use the theme's red.
- Some themes have low-contrast accents; contrast is protected for text, not for every decorative colour.
- A font change applies on the next launch.
