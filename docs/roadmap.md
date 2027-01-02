# Roadmap

Milestones are ordered by dependency, not by marketing. Each milestone has an exit criterion; a milestone is done only when the criterion is met on the reference machine and covered by tests where possible.

Legend: `[ ]` planned, `[~]` in progress, `[x]` done.

## M0 — Foundations

**Goal:** a repository that a new contributor (or agent) can build, test and reason about.

- [x] Cargo workspace and crate boundaries
- [x] Dual MIT/Apache-2.0 license
- [x] Vision, architecture, real-time safety and project format documents
- [x] Initial design decisions
- [x] CI: format, clippy, tests, release build
- [x] `justice new`, `justice info`, `justice render` CLI skeleton
- [x] Demo project and offline WAV render
- [x] Project model validation and `.jstc` round-trip tests

**Exit criterion:** `make ci` passes on a clean checkout; `justice new` followed by `justice render` produces a valid WAV.

## M1 — Offline vertical slice (exit criterion met: three instruments and three effects render at about 58x real time)

**Goal:** a musically meaningful project rendered end-to-end without a device.

- [x] Subtractive synth: polyBLEP oscillators, ADSR, TPT state-variable filter
- [x] Polyphonic voice allocation and note scheduling
- [x] Track gain/pan, master gain, master limiter (now look-ahead with a true-peak ceiling)
- [x] Deterministic offline renderer
- [x] 24-bit WAV export
- [x] Export from the app: WAV 24-bit and float, FLAC, MP3, song or loop, stems
- [x] Demo project with lead and bass tracks
- [x] Unit and integration tests for DSP, scheduling and rendering
- [x] Drum machine (synthesized kick, snare, clap, hats, toms, rim; samples per pad)
- [x] Sampler with basic pitch/velocity playback
- [x] Effects: EQ, compressor, delay, reverb
- [~] Project duration, loop range and tail handling in the CLI (duration and `--tail` in `justice render`, `--loop` in `justice play`; rendering only a loop range to do)

**Exit criterion:** a demo project with at least three instruments and three effects renders reproducibly, with no NaN, no clipping and a measured render speed above 10x real time.

## M2 — GPUI shell (exit criterion met; editing items continue in M4)

**Goal:** the application opens, looks like a DAW and navigates a real project.

- [x] `justice-ui` crate with a single-window layout
- [x] Dark theme and design tokens
- [x] Top transport bar (play/stop, tempo, position, CPU/meter placeholders)
- [x] Track headers with mute/solo/volume/pan (volume and pan edited from the mixer)
- [x] Arrangement timeline: ruler, grid, clips with note previews, playhead
- [x] Custom canvas painting and hit-testing
- [x] Track selection, zoom, zoom-to-fit, horizontal scroll and middle-drag pan
- [x] Keyboard shortcuts: transport, zoom, panels, undo/redo, save
- [x] Undoable edit commands with gesture coalescing: tempo, signature, mute, solo
- [x] Command palette, shortcuts guide and toggleable docked/floating panels
- [x] Editable tempo and time signature
- [x] Browser, Ableton-style device chain and mixer views (the device chain became editable in M4)
- [x] Browser grouping (instruments and effects by type or maker) and linked sample folders as trees
- [x] Theme follows the Omarchy desktop live
- [x] Cached regions within a 144 Hz frame budget, and a GPUI usage policy (`docs/gpui.md`)
- [x] Open a project folder from the CLI (`justice ui <project>`)

**Exit criterion:** a user can open the demo project, see tracks and clips, scroll and zoom smoothly, and press play to animate the playhead (silent at this stage).

## M3 — Live audio (exit criterion met)

**Goal:** the engine plays through the system audio device with stable latency.

- [x] CPAL backend, with a choice of output device
- [x] Configurable sample rate and buffer size, persisted per device
- [x] Latency presets: recording, balanced, mixing
- [x] Fixed internal 64-frame block, device callback splitting
- [x] Lock-free UI → engine commands and engine → UI telemetry
- [x] Playhead and meters driven by engine telemetry
- [x] Xrun and CPU load reporting
- [x] Device hotplug and graceful fallback (losing the output stops playback, with a notice; a chosen device that is away leaves Justice silent, never on another output, and it is used again on its own when it is plugged in)

**Exit criterion:** 24-track demo plays for one hour at 48 kHz/128 without xruns; changing buffer size does not change rendered output.

## M4 — MIDI editing and instruments (exit criterion met; sampler slicing continues)

**Goal:** compose in the app.

- [x] Piano roll: draw, move, resize, delete, velocity editing
- [x] Quantize, transpose, duplicate, legato
- [x] MIDI input and MIDI Learn
- [x] Computer keyboard as MIDI input
- [x] Synth parameter UI and presets
- [x] Drum machine and drum editor (up to 16 pads with built-in sounds or samples, kits loaded from folders, steps of 1/16, 1/32 or 1/8 triplets, velocities, swing, choke groups)
- [x] Built-in piano (modelled strings: stretched partials, detuned unison, hammer, dampers)
- [x] Sampler mapping and slicing
- [x] Piano roll tools: strum, humanize, arpeggio, chords, snap to scale, velocity ramp, paint mode, scale fold, and a strip for pitch bend and controllers
- [x] Drum steps with chance, repeats and nudge
- [x] MIDI file import and export

**Exit criterion:** a user can create a two-bar melody and a drum pattern entirely in the UI and hear it immediately.

## M5 — Audio recording and editing

**Goal:** record and edit audio.

- [x] Input device selection, mono/stereo: the Audio settings sheet chooses an input device (none by default, so Justice opens no microphone on its own) and its channels, one (mono) or a pair (stereo), with a level meter; the input opens at the output's rate (no resampling: a device that cannot is refused with a notice) and its samples wait in a lock-free ring for recording. Input trouble never stops playback, and an input unplugged is opened again on its own when it is back.
- [x] Monitoring and latency compensation: each audio track hears the input Off, Auto (while armed; new audio tracks) or On, from the arm (●) and monitor buttons on its header, on top of its clips and through its effects, fader and sends; its lag stays bounded (silence when the input runs short, a pile-up skipped). Arming is saved but never undone. A built-in mic with built-in speakers gets a one-time "use headphones" notice. Recording: the record button records the input into a new audio clip on each armed audio track (one WAV file, written by its own thread, never on the audio thread; into the project's `samples/recordings/`, or Justice's recordings folder for an unsaved project, which Save As copies in). A take lands where it was heard: the engine's playhead at its first block, less plug-in compensation, the limiter's look-ahead, the input's wait and the devices' round trip, plus a per-input recording offset. The round trip comes from Measure latency in Audio settings (chirps played out and found in the input by cross-correlation, saved per output, input, buffer and rate; refused as unreliable if they disagree by over 1 ms), else a fixed estimate from the buffers. The devices' own latency reports are not used: on PipeWire they varied by 10 ms between runs. Passed the harness loopback check: measured once, six takes over four minutes each landed 1 to 2 samples late.
- [x] Punch-in/out and multiple takes: a punch range (the Punch button, or Set Punch from Selection) keeps only that range of a take, with a bar of pre-roll; recording while looping makes a take of each pass (the newest whole one plays), and recording over a clip adds a take to it. Comp segments crossfade (5 ms, equal power). Passed the harness check; picking takes is the comping item below.
- [x] Waveform display with peak cache
- [x] Trim, split, fade, gain, normalize
- [x] Basic comping (select best take regions): the clip editor shows a clip's takes in lanes; click a lane to play that take for the section, drag to play it over a range, pick or remove takes in the list. The arrangement draws each section from its take. Passed the harness check.
- [x] Import WAV, FLAC, MP3, OGG, M4A/AAC and AIFF (from the browser or dropped from the file manager) and copy assets into the project
- [x] Stereo audio clips, and windowed-sinc resampling of files at another rate
- [x] Crossfades between touching clips, glue (several clips recorded into one) and reverse
- [x] Count-in in bars or seconds, and an input per audio track, several recording at once
- [ ] Warp markers

**Exit criterion:** record a 30-second vocal take, comp two takes, and export the result with correct timing.

## M6 — Mixer, effects and automation

**Goal:** finish a track inside Justice.

- [x] Mixer with channel strips, sends and master (volume, pan, mute, solo, master volume and limiter editable; return tracks with sends, pre or post fader, automatable)
- [x] Built-in effects: EQ (eight bands, edited on a curve over the live spectrum in the Channel panel), compressor, delay, reverb, filter, limiter, saturation, chorus (all on tracks, the limiter on the master; saturation runs at four times the rate with antiderivative anti-aliasing: below −100 dB of fold-back on a C7 at full drive)
- [x] Effect chain editing and bypass (add, move, remove, power, fold; power from the mixer strip too)
- [x] Automation lanes for any parameter: built-in instruments', effects' and the mixer's, drawn in the arrangement, written by turning a knob, played live and in exports alike. Plug-in parameters too (CLAP, VST3, VST2). Curves between points (Shift and a drag bends a segment), and the master's volume and limiter, in a lane after the last track
- [x] Sidechain routing (the compressor, and plug-ins with a sidechain input)
- [x] Group tracks, and effects on the master
- [x] Freeze and bounce
- [x] Templates
- [~] Metering (peak, RMS, LUFS) (peak meters per track and master; short-term and integrated LUFS, true peak, limiter gain reduction and an RMS line on the master)
- [x] PDC verification with latency-inducing devices (a 300-frame test plug-in lines up live and exported; LSP's Limiter lines up in an export)

**Exit criterion:** a full track mixed and exported without leaving the app.

## M7 — Arrangement

**Goal:** the whole song on one timeline. (A clip launcher was planned here; it was left out on purpose, so that the work goes into the arrangement.)

- [x] Song markers (Intro, Verse, Drop) in the arrangement
- [x] Tempo and time signature changes along the song

**Exit criterion:** lay out a song with markers, tempo and time signature changes, jump between its sections, and export.

## M8 — Plugins

**Goal:** third-party sound.

- [~] CLAP host: scanning, instruments and effects, parameters, state, exports, latency compensation (CLAP, VST3 and VST2). Parameter undo and automation done (a turn on the card or in the plug-in's editor is one undo step; lanes for plug-in parameters, sample-accurate in CLAP and VST3, at block starts in VST2). The transport too: tempo, time signature, play state, song position and loop, as CLAP's transport event, VST3's process context and VST2's `audioMasterGetTime`, so tempo-synced LFOs, delays and arpeggiators follow the song, live as in an export. VST2 shell libraries (one file holding several plug-ins) are scanned and each plug-in in them listed and started.
- [~] Plugin editor windows: embedded X11 (through XWayland), else floating. Tried with Surge XT and LSP.
- [x] Crash isolation and rescanning: scanning runs in a child process and can be repeated from the browser; each running plug-in has its own helper process (`justice plugin-host`), so one that crashes or hangs silences its device (with Reload) instead of taking Justice down.
- [x] **Plug-ins in separate processes:** one `justice plugin-host` per plug-in, shared-memory audio, a crashed plug-in silences its device and offers a reload while Justice keeps running ([audio-quality.md](audio-quality.md) item 10). `JUSTICE_PLUGINS_IN_PROCESS=1` runs them inside Justice instead.
- [x] **Plug-in manager:** a sheet listing every installed plug-in (name, maker, format, version, path, status: OK, failed to scan, crashed, blocked):
  - enable or disable a plug-in, or a whole format, so it no longer shows in the browser;
  - prefer one format when a plug-in is installed in several (VST3 over VST2 by default), so the duplicate is hidden;
  - a blocklist: a plug-in that crashed is offered for blocking, and a blocked one is never loaded or scanned;
  - choose the folders scanned, per format; rescan one plug-in or all;
  - where each plug-in is used in the open project.
- [ ] LV2 host
- [~] VST3 host (on the `vst3` bindings; the SDK is MIT since 3.8): scanning, instruments and effects, parameters, state, editors. Tried with Surge XT, Surge XT Effects and Vital. Missing: the same as CLAP.
- [~] VST2 host (on the clean-room `vst` crate): scanning, instruments and effects, parameters, state (chunks or parameter values), editors. Tried with Vital. Shell libraries (one file holding several plug-ins) too. Missing: the same as CLAP.

**Exit criterion:** load a popular synth and effect in each format, automate them, save and restore state.

## Projects and recovery (alongside M8)

**Goal:** no work is lost, and a project that will not open can be rescued.

- [x] Backups: every save keeps the previous document in the project's `backups/` folder (the newest 5), and `ProjectStore::restore_backup` can bring one back, also from the app (Backups…).
- [x] **Auto-backup:** saves a backup copy of the open project in the background, at an interval the user chooses in settings (off, every 1, 2, 5, 10 or 30 minutes; 5 by default), only when something changed since the last one, never over the user's own save. Backups are kept per project with a limit the user sets (by count), oldest removed first. The audio thread never waits for it. Done: the interval, only when changed, never over the user's save, written in the background; Preferences → "Automatic backups kept" (1, 3, 5, 10 or 20; 3 by default).
- [x] **Restore a backup in the app:** a list of a project's backups with their time and what changed (tracks, length), opened as a copy or restored over the project (which backs up the current state first). Done: gear menu → Backups…, with Open (as unsaved changes) and Restore.
- [~] **Project repair helper** (`justice repair <project>` and, in the app, offered when a project fails to open or crashed Justice while open). Done: damaged documents are read as far as they go (tracks, effects, clips and instruments that cannot be read are left out and listed); `justice repair` lists what is left out, the plug-ins and the missing samples, and with `--remove-plugins [NAME…]` / `--drop-missing-samples` fixes them; the app offers Repair when a project cannot be opened (from the menu or at start); the result is saved as "<name> (repaired)" beside the original. Safe mode (`justice ui --safe`, "Without plug-ins" on the crash banner; after a crash plug-ins wait for the banner) and relinking (`--relink FOLDER…`, and automatically on opening) are done too. Missing: replacing a plug-in, fixing item by item in the app.
  - open in safe mode: no plug-ins loaded, each kept on its track as a placeholder with its saved state;
  - list what is wrong and fix it one item at a time: remove or replace a plug-in (with a built-in), relink missing samples (search a folder) or drop them, drop clips, effects or tracks the file cannot describe;
  - read damaged documents as far as they go (unknown fields, a bad value) and report what was left out;
  - every repair is written to a new document beside the original, which is never changed.
- [x] Crash recovery: after Justice ends unexpectedly, the next start offers the newest auto-backup of the projects that were open (a banner; "Open backup" restarts Justice on it, as unsaved changes).

Bonus:

- [x] **Compress backups:** write backups (from saving and automatic) compressed (done: gzip `.jstc.gz` with flate2, already in the build, instead of zstd); a document is mostly repeated text and plug-in state, so it should shrink several times. Restoring, crash recovery and `justice repair` read both forms.

**Exit criterion:** a project whose plug-in crashes on load opens in safe mode, the plug-in is removed with the helper, and the repaired project plays; with auto-backup at 1 minute, killing Justice loses at most a minute of work.

## M9 — Packaging and release

**Goal:** installable by normal users.

- [~] AUR package (`packaging/aur/PKGBUILD`, `justice-git`: builds from git, installs the binary, icon, desktop entry, file type and licences under `/usr`, namcap-clean; not yet published to the AUR)
- [ ] AppImage
- [x] Desktop entry and icon (`make install` adds a desktop entry with the icon, `packaging/justice.svg`, and makes Justice the default app for `.jstc` projects)
- [ ] Signed releases and checksums
- [ ] Crash reporting (opt-in, local-first)
- [~] Documentation and tutorial project (a getting-started guide, `docs/guide.md`; no tutorial project yet)
- [ ] 1.0 release criteria and versioning policy

**Exit criterion:** a user on a clean Arch install can install Justice from the AUR, open the tutorial, and export a track.

## M10 — After Justice is finished: song sections by analysis

**Goal:** Justice finds the parts of a song by itself. Work starts only when everything above is done.

- [ ] Analyse the song and add a marker for each part it finds: intro, verse, chorus, bridge and so on
- [ ] Click a marker to play that section
- [ ] The markers it adds are ordinary ones: they can be renamed, moved and removed, and one undo takes them all back
- [ ] A switch in Settings that turns off every AI feature, this one and any later one. Off means nothing is analysed and nothing of it shows in the interface

The analysis runs on the user's computer: nothing is uploaded.

**Exit criterion:** on a finished song, the parts are found and named well enough that only a few markers need a correction; with the switch off, Justice behaves as if the feature did not exist.

## Cross-cutting work

These continue across milestones:

- Audio quality: the known limitations in [audio-quality.md](audio-quality.md), starting with the declick pass (parameter smoothing, clip-edge fades, voice retrigger)
- Performance benchmarks and regression tracking
- Fuzzing the project parser and edit commands
- Accessibility and keyboard navigation
- Theme and UI polish
- Documentation and example projects
- Packaging and CI hardening
