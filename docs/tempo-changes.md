# Tempo and time-signature changes along the song

Roadmap item: "Tempo and time signature changes along the song". This note lists what assumes one tempo and one signature today, and the decisions taken for the difficult places.

## Steps

1. **Done:** `justice-core/src/tempo_map.rs`. `TempoMap` is built from a project (one tempo, one signature) or from lists of changes. Its look-ups are binary searches with no allocation and no lock, so the audio thread can use them. With one tempo it gives exactly the frames `ticks_to_frames` and `frames_to_ticks` give.
2. **Done:** the engine uses the map, still with one segment, so nothing changes in what is heard or saved: an older project renders byte for byte as before. Events, audio clip regions, the export's length, automation's tick, the plug-in transport (tempo and signature per block), the live engine's position, loop and metronome all go through it; `swap` maps the playhead old frame → tick → new frame. Note and clip offsets use `frames_after`, which rounds as `ticks_to_frames` did. Left for the steps that change their callers: `arrange.rs` and `sections.rs` (they take frames per tick from the interface), `ticks_per_bar` and `ticks_per_beat`, and `Transport::beats_at` (PPQ from seconds × tempo, equal with one tempo).
3. **Done:** the project format keeps `tempo` and `time_signature` as the first segment and adds `tempo_changes` and `signature_changes`, left out when empty, so a song without changes is written as before and needs no migration; an older Justice keeps opening it. A `SetTempoMap` edit swaps the whole `SongTime` (shared), with what it does to audio clips; `SetTempo` and `SetTimeSignature` edit the first segment. Insert, Delete and Duplicate Time move the changes. `arrange.rs` and `sections.rs` take a `Timing` (the map and the rate) in place of frames per tick, `follow_time` re-lengths audio clips between two maps, and the engine splits an audio clip that follows the tempo at each change inside it. The plug-in transport counts quarter notes and bars through the map once there are changes.
   - An audio clip that lands under another tempo (moved, copied, pasted, cut, trimmed, or by a section edit) is retimed by `AudioClip::retime` from where it was: one that follows the tempo is stretched for the tempo at its new start, one that keeps its speed gets the ticks its seconds take there. `follow_time` does the same for every clip. With one tempo nothing changes.
   - Limits kept: a following clip's stretch is set by the tempo where it starts; a change inside a plug-in's block reaches it at the next block.
   - Recording across a change: a take that crosses a tempo change is placed as a clip that keeps its speed, since its file is in seconds; recorded over a clip that follows the tempo, the take joins that clip in its own mode.
4. **Done:** the interface reads the map (the playhead, clock, recording, imports, clip drawing and the audio clip editor); the grid, snapping and ruler measure each signature's bars (`grid::Span`), the piano roll keeping a clip's own bars unless another bar length starts before its end; the tempo lane and the top bar edit the changes.
   - Moving or adding a signature change keeps each later signature change on the bar number it had: signature changes are saved by bar, so they stay on bar lines and the ticks of their bars move. Tempo changes are saved by tick and stay where they are, so after such an edit one can fall inside a bar.
   - A dragged change stops one grid step before its neighbour (a signature, one bar) and never reaches the song's start.

## Decisions

- **A change inside a deleted range:** the last one in it survives at the cut, since what follows was heard in it. Insert and Delete Time move the changes after the range, as they move markers.
- **Signature changes** fall on bar lines: they are given by bar.
- **Segments** are private to `tempo_map.rs`. Each tempo segment stores the seconds at its start, so ramps only change that file.

## What assumes one tempo or signature

### justice-core

- `model.rs`, `Project::duration_seconds`: map. Plain.
- `model.rs`, `ticks_per_bar` and `ticks_per_beat`: kept as "at tick 0" during the move, then removed. Each caller says which tick it means.
- `model.rs`, `AudioClip::shift_start(ticks, frames_per_tick)`: takes frames, `frames_between(new, old)`. Plain once callers pass the map.
- `arrange.rs`, `split_clips`, slicing and trimming: pass `&TempoMap`, use `frames_between` at the cut. Plain.
- `arrange.rs`, `follow_tempo`: see "Audio clips" below.
- `sections.rs`: the map for `split_clips`. Insert and Delete Time also shift the changes (above).
- `edit.rs`, `SetTempo` and `SetTimeSignature`: they become edits of the change list. `place()` words "bar N" with `bar_beat`.

### justice-engine

- `event.rs`: note frames from `map.tick_to_frame(clip start + note start)` for each note end. Plain.
- `audio_clips.rs`, `regions`: clip start and end frames from the map. Plain; how fast a clip plays across a change is under "Audio clips".
- `offline.rs`, the export's length: map. Plain.
- `render.rs`: automation and plug-in transport through `frame_to_tick`, with the tempo and signature at each block's tick. Plain.
- `live.rs`:
  - `State` holds an `Arc<TempoMap>` in place of `frames_per_tick`, `ticks_per_beat` and `ticks_per_bar`.
  - Automation's tick comes from `map.frame_to_tick`.
  - The plug-in transport is per block.
  - `swap()` and the metronome are under "Decisions for the difficult places".
- `plugin.rs`, `beats_at`: PPQ from the tick (tick / 960), not seconds × one tempo.

### justice-plugins

`processor.rs`, `vst2.rs` and `vst3` pass on the tempo and signature they are given, once per block. A change inside a block reaches the plug-in at the next block, as in most hosts; blocks can be split at changes later.

### justice-ui

- `app.rs`, `Transport::position(ticks_per_second)`, read by about 30 callers: elapsed seconds go through `seconds_to_tick` from the seconds at the origin. The transport keeps an `Arc<TempoMap>`, and `ticks_per_second()` goes away. Plain, but wide.
- `app.rs`, rounding the song's end and the loop to bars: `bar_start(bar_beat(t).bar + 1)`. Plain.
- `app.rs`, the count-in of one bar: the bar before the start tick.
- The clock (`app.rs`, `format.rs`): `bar_beat`. Plain.
- The top bar's tempo field, the signature digits, `text_input.rs` and `tap.rs`: they show and edit the tempo and signature at the playhead.
- `grid.rs`, `timeline.rs`, the grid lines in `arrangement.rs`, `piano_roll.rs`, `dock.rs` and `step_grid.rs`: see "Grid and ruler" below.
- The ruler's bar numbers: walk bars with `bar_start`. Plain.
- Clip painting, `take_lanes.rs`, `audio_editor.rs`, `slicing.rs`, `clips.rs` and `tools.rs`:
  - The frames in a clip come from `frames_between(clip start, tick)`.
  - Waveforms are drawn in pieces at a change.
  - Plain but fiddly.
- Fades in milliseconds (`clips.rs`, `arrangement.rs`): the tempo at the clip's start.
- `export.rs`, the song and loop frames: map. Plain.
- `slicing.rs` and `audio_tracks.rs`, a file's length in ticks: `seconds_to_tick(seconds_at(start) + length) − start`. Plain.
- One bar or beat here (`backups.rs`, `save_panel.rs`, `time_edit.rs`, `drag.rs`, `piano_roll.rs`, `song_markers.rs`, `clipboard.rs`): `bar_length_at` the tick meant. Plain.
- `recording.rs`, `note_take.rs`, `audio_tracks.rs` and `monitoring.rs`: see "Recording" below.
- `justice-app`, `main.rs`: print the first tempo, or the range.

Not in the code yet: tempo-synced effects, and MIDI export (export is WAV only). A synced effect will read the tempo at its block's tick from the transport.

## Decisions for the difficult places

1. **The live engine's position on a map change** (`live.rs`, `swap`): old frame → old map's tick → new map's frame, for the position and the loop's ends, in place of the ratio. Exact for any edit, also one before the playhead; once per swap, with no allocation. The engine keeps its position in frames.
2. **Audio clips and takes across a change:**
   - Following the tempo: the clip's region is split at each change into pieces with their own stretch, as comp pieces are. No new DSP.
   - Keeping speed: the clip plays from its start frame, and its length in ticks is `seconds_to_tick(start + seconds) − start`. A tempo edit re-lengths these clips: `follow_tempo(base, old map, new map)`.
   - `shift_start` takes `frames_between`.
3. **Recording:**
   - Takes are recorded in frames from their start, and placed with `frame_to_tick` at their start and end.
   - Note takes are timed in seconds and placed with `seconds_to_tick` from the take's start.
   - The tempo cannot change while recording, as time edits cannot now.
4. **Plug-in transport:** per block, the tempo and signature at the block's start tick; PPQ = tick / 960; the bar's start PPQ = `bar_start(bar_beat(tick).bar) / 960`.
5. **Metronome:** beats are walked with `bar_beat` and `bar_start`, each converted with `tick_to_frame`; the downbeat is beat 0. A cursor per block, no allocation.
6. **Loop range:** kept in ticks in the interface; converted with the map when the engine gets it, and in `swap` as in point 1.
7. **Grid and ruler with changing bar lengths:**
   - The step is chosen from the bar and beat at the view's left edge.
   - Lines are drawn per signature segment, from its first bar, so bar lines are true bar lines.
   - Snapping walks to the segment holding the tick. The piano roll does the same from its clip's start.
   - The ruler steps bars with `bar_start`, spaced for the narrowest bar in view.
   - The largest interface change: a step of its own.
8. **The top bar's tempo field** shows the tempo at the playhead and edits the segment it is in. The tempo lane adds changes.
