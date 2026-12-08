# ADR-0013: Hybrid workflow, FL patterns on Ableton clips

- **Status:** Accepted
- **Date:** 2026-12-08
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0008, ADR-0012

## Context

Justice wants FL Studio's usability and Ableton Live's professionalism. Their arrangement models differ:

- **FL Studio:** a *pattern* holds notes for many channels at once and is placed in the Playlist as instances. Editing a pattern changes every instance. The Channel Rack's step sequencer makes drum programming immediate.
- **Ableton Live:** *clips* belong to one track. Duplicates are independent copies. The Session view launches clips; the Arrangement places them on a timeline.

The project model today (ADR-0004) has per-track MIDI and audio clips. `vision.md` promises a clip launcher plus arrangement; the earlier `DESIGN.md` draft assumed FL patterns. This needs one answer before the piano roll (M4) and clip launcher (M7) are built.

## Decision

1. **Clips stay per track** (Ableton). Mixing, devices and automation follow tracks, which keeps signal flow clear (ADR-0012).
2. **Linked clips give FL's pattern reuse.** A MIDI clip references a shared *pattern* (its notes). Duplicating with **Ctrl+D creates a linked instance**; editing any instance edits all of them, and every linked instance shows a link badge. **Alt+D duplicates as a unique copy**, and "Make unique" breaks the link of an existing instance.
3. **The step sequencer is an editor, not a separate model.** Drum Machine and Sampler tracks open a step grid in the dock (FL's channel rack feel); the piano roll and the step grid edit the same notes.
4. **The clip launcher (M7) uses the same clips**, so the two views never diverge.

Model impact: `Project` gains `patterns: Vec<Pattern>` (id, notes); `MidiClip` gains an optional `pattern` reference used in place of inline `notes`. Unlinked clips keep inline notes, so existing projects load unchanged.

## Consequences

Positive:

- FL's main time-saver (edit once, change everywhere) without giving up per-track mixing.
- Ableton users get the behaviour they expect by default.
- One note model for piano roll, step grid and launcher.

Negative:

- Multi-channel FL patterns (one pattern driving several instruments) are not reproduced; a scene or a group of linked clips is the closest equivalent.
- Linked editing needs clear visual cues to avoid surprise edits.

## Resolved questions

- Ctrl+D makes linked instances (FL), Alt+D unique copies (Ableton). Decided by the project owner on 2026-12-08: reusing a pattern is the common case, and the link badge makes it visible.
