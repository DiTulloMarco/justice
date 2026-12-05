# ADR-0011: Undo model

- **Status:** Accepted
- **Date:** 2026-12-05
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0002

## Context

A DAW is an editor. Users expect every destructive action to be undoable, with sensible granularity: drawing ten notes should not create ten separate undo steps if they happened in one gesture, but a parameter sweep should be one step per gesture, not per sample.

There are two common models:

- **Command pattern:** each edit is an object with `apply` and `undo`.
- **Immutable snapshots:** every edit produces a new project; undo restores a previous snapshot.

## Decision

Use a **command pattern with deterministic inverses**, plus snapshot-based engine updates:

- Every project edit is a command that can be applied and reverted.
- The UI records committed commands in an undo stack.
- Continuous gestures (drag, knob sweep) coalesce into one command with a begin/update/end lifecycle.
- UI-only state (selection, zoom, panel sizes, playhead) is not undoable.
- The engine receives an immutable snapshot after each committed command, debounced to a block boundary.
- Undo/redo restore the model and schedule an engine snapshot update.

Command examples:

```rust
enum Edit {
    AddTrack { track: Track },
    RemoveTrack { track: Track, index: usize },
    AddNote { clip: ClipId, note: Note },
    RemoveNote { clip: ClipId, note: Note, index: usize },
    SetTrackVolume { track: TrackId, before: f32, after: f32 },
    MoveClip { clip: ClipId, before: Tick, after: Tick },
}
```

Every command has a stable inverse. Commands that cannot be inverted safely (e.g., destructive audio processing) are explicit, confirmed and may use a snapshot fallback.

## Consequences

Positive:

- Fine-grained, memory-efficient undo.
- Clear semantics for gestures and coalescing.
- Testable: apply then undo must restore the exact previous state.
- Engine updates are immutable and safe.

Negative:

- Every edit needs an inverse and tests.
- Some operations are awkward to invert and need a snapshot fallback.
- Command history must be bounded or memory grows with session length.

## Alternatives considered

- **Full snapshots for every edit:** simple and robust, but memory-heavy for large projects and slow for frequent edits.
- **No undo:** unacceptable.
- **Undo at the UI level only:** breaks when the engine or project format changes state outside the UI.
