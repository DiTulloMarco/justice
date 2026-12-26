# Project format

A Justice project is a **directory**, not a single opaque file. The directory contains a versioned JSON document, the audio assets it references, renders, backups and a regenerable cache.

## Layout

```text
MyProject/
├── MyProject.jstc          # project document (JSON, UTF-8)
├── samples/                # imported, recorded and copied audio
│   ├── kick.wav
│   └── vocal-take-01.flac
├── renders/                # bounced, frozen and resampled audio
│   └── lead-freeze-2026-12-05.wav
├── backups/                # timestamped copies of the document
│   ├── MyProject-2026-12-05T18-30-00.jstc
│   └── MyProject-2026-12-05T18-35-00.jstc
└── cache/                  # regenerable data
    ├── view.json           # loop, zoom, selected track and open panels, to go on where work stopped
    ├── peaks/
    └── analysis/
```

Rules:

- The document file is named after the project at creation time. Renaming the project does not silently rename the file; "Save As" creates a new folder and document.
- `samples/` and `renders/` are referenced with paths relative to the project directory. Absolute paths are never stored.
- `cache/` may be deleted at any time. The app rebuilds it.
- `backups/` is pruned by count: the newest 5 backups from saving and the newest 3 automatic ones.
- Unknown files in the project directory are ignored, not deleted.

## Document envelope

The `.jstc` file is UTF-8 JSON with a stable envelope:

```json
{
  "format": "justice-project",
  "schema_version": 1,
  "app_version": "0.1.0",
  "project": {
    "name": "JusticeDemo",
    "sample_rate": 48000,
    "tempo": 124.0,
    "time_signature": { "numerator": 4, "denominator": 4 },
    "master": { "volume_db": -3.0, "limiter_enabled": true },
    "next_id": 64,
    "tracks": []
  }
}
```

- `format` must be exactly `"justice-project"`.
- `schema_version` is an integer. The current version is `1`.
- `app_version` is informational; it records which build wrote the file.
- `project` is validated after deserialization.

## Schema versioning

- A **minor** change (new optional field with a default) keeps the schema version.
- A **breaking** change increments `schema_version` and adds a migration from the previous version.
- Loading a file with a newer schema than the app supports fails with a clear error; it never guesses.
- Loading an older schema runs migrations in order, then validates.
- Unknown fields are rejected by default (`deny_unknown_fields`) to catch typos and version mistakes. If forward-compatible extension is needed, it must be an explicit, documented exception.

Migration functions live in `justice-project/src/migrate.rs`. Each migration is a pure function from `serde_json::Value` to `serde_json::Value`, tested with a fixture of the old format.

## Model

### Project

| Field | Type | Notes |
| --- | --- | --- |
| `name` | string | Non-empty, no path separators |
| `sample_rate` | integer | 8000–384000 Hz; default 48000 |
| `tempo` | float | 20–999 BPM: the tempo from the song's start |
| `time_signature` | object | numerator 1–32, denominator power of two: the signature from the song's start |
| `tempo_changes` | array | Optional, omitted when empty: later tempos, below |
| `signature_changes` | array | Optional, omitted when empty: later signatures, below |
| `master` | object | volume in dB, limiter flag |
| `next_id` | integer | ID allocator; IDs are unique within the project (a note repeating another's id gets a new one on opening) |
| `tracks` | array | Ordered; index is the track order |
| `markers` | array | Optional, omitted when empty: song markers, below |

### Song marker

A named place in the song ("Intro", "Verse", "Drop"). The list is sorted by `tick`, with at most one marker on a tick; a damaged list is put in order on opening, keeping the first of any two that share an id or a tick. Insert, Delete and Duplicate Time move the markers with the time: a delete removes those inside the range, a duplicate copies them with new ids, and a marker exactly at a range's end belongs to what follows. Files from before markers have none, and are saved without the field.

| Field | Type | Notes |
| --- | --- | --- |
| `id` | integer | Unique among all the project's ids |
| `tick` | integer | Where it is, from the song's start (960 a quarter note) |
| `name` | string | Non-empty |
| `color` | integer | Optional: the place of its colour among the six track colours, from 0; without it, the interface's own |

### Tempo and signature changes

`tempo` and `time_signature` are the song's first segment; the changes after them are in two lists, sorted, each place after the one before and after the start. A song with one tempo and one signature has neither list, and its file is written exactly as before changes existed.

```json
"tempo": 120.0,
"time_signature": { "numerator": 4, "denominator": 4 },
"tempo_changes": [ { "tick": 7680, "tempo": 90.0 } ],
"signature_changes": [ { "bar": 4, "signature": { "numerator": 7, "denominator": 8 } } ]
```

- A tempo change starts at a `tick` (960 a quarter note), after 0. The tempo holds until the next change: there are no ramps.
- A signature change starts at a `bar`, counted from 0 in the bars before it, after bar 0: signature changes fall on bar lines.
- Insert, Delete and Duplicate Time move the changes with the time. A delete keeps the last change inside the range, at the cut, since what follows was heard in it. A duplicate copies the range's changes, and after the copy the song goes on in the tempo and signature it had.
- An audio clip that follows the tempo plays at its stretch at the tempo where it starts, and from a change inside it on, at that stretch times the start's tempo over the new one: its file keeps the beats. One that keeps its speed plays its file through the change as it is.
- A damaged list is put in order on opening: a change that cannot be read, one at the start, and the earlier of two on one place are left out.
- **An older Justice** rejects a file with changes as damaged, since it does not know the fields. Its repair opens the tracks, clips and markers, but sets the project's settings (tempo, signature, master) to their defaults. A file without changes opens in it as always.

### Track

| Field | Type | Notes |
| --- | --- | --- |
| `id` | integer | Unique |
| `name` | string | Display name |
| `kind` | `"instrument"`, `"audio"`, `"bus"` | `"bus"` is a return track: no instrument, no sends; it plays what tracks send it through its effects |
| `mute`, `solo` | bool | |
| `volume_db` | float | -96 to +24 |
| `pan` | float | -1.0 (left) to 1.0 (right) |
| `instrument` | object or null | Tagged by `type`; null on an instrument track that has none yet (Add track), and on audio tracks |
| `clips` | array | MIDI and audio clips |
| `sends` | array | Optional, omitted when empty: sends to return tracks, at most one per return |
| `color` | integer | Optional: the place of its colour among the six track colours, from 0. Without it, `(id - 1) % 6` |

A send:

| Field | Type | Notes |
| --- | --- | --- |
| `to` | integer | The return track's id; a send to a track that is missing or not a return is ignored |
| `level_db` | float | -60 (off) to +6 |
| `pre_fader` | bool | Optional, default false: taken after the track's volume and pan; true takes it before them |

A send is automated like the other mixer controls, with an automation lane whose parameter is `{"send": [track, return]}`. Deleting a return removes the sends to it.

An `eq` effect holds a low cut (`low_cut_hz`, off at 20), a low shelf (`low_hz`, `low_gain_db`), a high shelf (`high_hz`, `high_gain_db`), a high cut (`high_cut_hz`, off at 20000) and four bells: `mid_hz`, `mid_q`, `mid_gain_db`, and three in `bells` (`hz`, `q`, `gain_db` each). `off` lists the bands switched off, which keep their settings (`low_cut`, `low`, `bell1`, `bell2`, `mid`, `bell3`, `high`, `high_cut`); left out when all are on. Files from before the cuts and `bells` leave them out: off, and at 0 dB.

A hosted plug-in's parameter is automated with a lane whose parameter is `{"plugin": [track, effect, id]}`: the track's id, the effect's id (`null` for the track's instrument) and the plug-in's own parameter id. Its point values are normalized, 0 to 1 across the parameter's range, whatever range the plug-in reports.

### MIDI clip

```json
{
  "type": "midi",
  "id": 12,
  "name": "Lead 1",
  "start_tick": 0,
  "length_ticks": 7680,
  "notes": [
    { "id": 13, "pitch": 69, "velocity": 100, "start_tick": 0, "duration_ticks": 480 }
  ]
}
```

- `start_tick` is absolute in the arrangement.
- Note `start_tick` is relative to the clip start.
- Notes may lie past `length_ticks`: they are kept but not played, and a note that crosses the end stops there.
- A note with `"muted": true` is kept but not played; the field is left out when false.
- `pitch` is 0–127, `velocity` is 1–127.
- 960 ticks per quarter note.
- `swing` (left out when straight): `{ "amount": 0.5, "step": "eighth" }`. `amount` is 0–0.75, the share of a step the off-steps play late; `step` is `sixteenth` (the default, left out) or `eighth`. The notes stay on the grid: swing is applied at playback and in exports. The clip is cut into pairs of steps from its start; the middle of each pair moves later and what lies between is stretched or squeezed, so no note leaves its pair or the clip. A file with an amount out of range is mended to it on repair.
- A loop edge off the clip's step grid: a hit inside the loop on the grid but swung past its end plays at the loop's end, once per pass; one swung in from just before its start plays in each pass.

### Instrument: drums

```json
{
  "type": "drums",
  "pads": [
    { "name": "Kick", "pitch": 36, "sound": "kick", "level_db": 0.0, "tune": 0.0, "decay": 1.0 },
    { "name": "Open Hat", "pitch": 46, "sound": "open_hat", "level_db": 0.0, "tune": 0.0,
      "decay": 1.0, "pan": 0.3, "choke": 1 }
  ]
}
```

- 1–16 pads, each on its own `pitch`. `sample` (optional) is a file played instead of the built-in `sound`.
- `level_db` -60–12, `tune` -24–24 semitones, `decay` 0.1–4.
- Optional, each left out at its default: `pan` -1–1 (0), `mute` and `solo` (false), `choke` 1–8 (none). While any pad is soloed only soloed pads play; a muted pad never does.
- A hit silences the other pads of its `choke` group. `"choke_groups": true` on the instrument (left out when false) says that groups are all there is. Without it, a kit with no pad in a group chokes as kits always did: a closed hat silences open hats. New kits have it, and both hats in group 1.
- Repair puts a `pan` out of range back in it and drops a `choke` group outside 1–8.

### Instrument: subtractive

```json
{
  "type": "subtractive",
  "oscillator": {
    "waveform": "saw",
    "octave": 0,
    "detune_cents": 0.0,
    "pulse_width": 0.5
  },
  "filter": {
    "kind": "low_pass",
    "cutoff_hz": 1800.0,
    "resonance": 0.2,
    "env_amount": 0.35
  },
  "amp_envelope": {
    "attack_ms": 5.0,
    "decay_ms": 180.0,
    "sustain": 0.7,
    "release_ms": 250.0
  },
  "filter_envelope": {
    "attack_ms": 5.0,
    "decay_ms": 250.0,
    "sustain": 0.2,
    "release_ms": 300.0
  },
  "gain_db": -6.0,
  "polyphony": 16
}
```

Waveforms: `sine`, `saw`, `square`, `triangle`. Filter kinds: `low_pass`, `band_pass`, `high_pass`.

### Instrument: sampler

```json
{
  "type": "sampler",
  "sample": "samples/break.wav",
  "root": 60,
  "tune": 0.0,
  "gain_db": 0.0,
  "attack_ms": 0.0,
  "release_ms": 80.0,
  "start": 0.0,
  "end": 1.0,
  "low_key": 36,
  "high_key": 84,
  "slice": true,
  "slice_key": 60,
  "slices": [0.0, 0.125, 0.31, 0.5],
  "slice_by": "transients",
  "slice_sensitivity": 0.5,
  "slice_count": 8
}
```

- `sample` is absolute, or relative to the project folder. Empty: no sample yet, the sampler is silent. `start` and `end` are fractions of its length (`end` after `start`).
- `low_key`..`high_key` (0–127, low ≤ high) are the notes that play the sample; outside them notes are silent. Not used in slice mode.
- `slice`: slice mode. Slice `i` starts at `slices[i]` (fractions, rising, each below 1, at most 64) and ends at the next one (the last at `end`). It plays on key `slice_key` + `i` at its own pitch, plus `tune`.
- `slice_key` (0–64) is the key slice 0 plays on: 60 (C4) for samples sliced since it was added. Without it, 48 (C3), so older projects play as they did.
- `slice_by` (`transients` or `equal`), `slice_sensitivity` (0–1) and `slice_count` (2–64) say how the slices were last made. `slices` holds the markers as they are, moved by hand or not.
- Every field after `end` is optional, and left out when at its default: `low_key` 0, `high_key` 127, `slice` false, `slices` empty, `slice_by` `transients`, `slice_sensitivity` 0.5, `slice_count` 8. So projects from before slicing load as they are, and a sampler that doesn't use slicing saves as before.

### Audio clip (reserved)

Audio clips are part of the schema but not implemented in the first vertical slice:

```json
{
  "type": "audio",
  "id": 20,
  "name": "Vocal",
  "start_tick": 0,
  "length_ticks": 7680,
  "source": "samples/vocal-take-01.flac",
  "offset_frames": 0,
  "gain_db": 0.0,
  "fade_in_ms": 5.0,
  "fade_out_ms": 5.0
}
```

`follow_tempo` (bool, left out when false): a tempo change stretches the clip so it keeps its place among the beats; without it the clip keeps its speed and its length in seconds. New recordings have it on.

`source` is relative to the project directory and must stay inside it. Path traversal (`..`, absolute paths) is rejected on load.

## Saving

1. Serialize the envelope to pretty JSON.
2. Write to `<name>.jstc.tmp` in the project directory.
3. Flush and fsync the file.
4. If `<name>.jstc` exists, write it gzip-compressed to `backups/<name>-<millis>.jstc.gz` (older versions copied it as `.jstc`; both are read), where `millis` is the UTC Unix epoch in milliseconds, zero-padded to 13 digits.
5. Atomically rename the temp file over `<name>.jstc`.
6. Prune the oldest backups so that at most 5 remain.

A crash between steps leaves either the old document or the new one, never a truncated file. The `.tmp` file is removed on the next successful save.

## Loading

1. Resolve the project directory or the `.jstc` file.
2. Read the envelope, check `format`.
3. Check `schema_version`; migrate if older, fail if newer.
4. Deserialize the project.
5. Validate IDs, ranges, clip bounds, paths and finite values.
6. Return the project and its directory.

Validation errors include the file path and a precise message. A malformed project never reaches the engine.

## Backup policy

- Before every manual save, copy the existing document to `backups/`.
- Keep the newest 5 backups; older ones are deleted on save.
- Backup names use the UTC Unix epoch in milliseconds, zero-padded to 13 digits (`<name>-0000000000000.jstc`), so lexical order matches creation order.
- A "Restore backup" action copies a chosen backup over the main document after saving the current state as a new backup.
- Autosave writes `backups/autosave-<millis>.jstc.gz` (the newest 3 are kept). Unsaved projects are backed up to `unsaved/<session>.jstc.gz` in the config folder.

## Portability

- Paths are relative and use `/` as separator in the document.
- Audio assets are copied into `samples/` on import; the project never references files outside its directory.
- The document is UTF-8 and human-readable; users can diff and inspect it.
- The cache is disposable; copying a project without `cache/` is supported.
- The format is versioned independently of the application version.
