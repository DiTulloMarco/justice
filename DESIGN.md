# DESIGN.md: Justice interface design

Justice is a native Linux DAW built in Rust and GPUI. The interface combines **FL Studio's speed of use** (immediate playback, fast pattern reuse, step programming) with **Ableton Live's professional structure** (one window, per-track device chains, clear signal flow).

This document describes the interface as built, with planned parts marked **(planned, Mx)** against [`docs/roadmap.md`](docs/roadmap.md).

---

## 1. Principles

- **High density, no decoration.** Every pixel conveys musical or technical state. No gradients, compact padding, and shadows only on floating layers (panels, the command palette and shortcuts guide).
- **Soft and tactile.** Nothing is a bare square: corners follow one scale, `theme::RADIUS_SMALL` = 4 px (chips, meters, notes, selection boxes), `theme::RADIUS` = 6 px (buttons, controls, clips), `theme::RADIUS_LARGE` = 9 px (cards, strips, floating panels, the palette); round things are round (velocity heads, status dots), and the playhead is a pointer, not a bar. Structure still comes from 1 px hairlines and surface steps, not cards floating on shadows.
- **Only what works is shown.** Features arrive in the interface when they work; there are no placeholder buttons or empty categories. Commands that exist but cannot run right now (Undo with nothing to undo) are dimmed in the command palette.
- **Native to the desktop.** Colours and the monospace font come from the desktop theme.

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
| `record` | Playhead, automation dots, errors, wordmark | `red` | `#C82333` |
| `recording` | Record button, armed tracks, punch, the take being recorded | never the theme's: always a true red | `#E51F2B` |
| `meter_ok` / `meter_warn` / `meter_clip` | Meters: nominal / headroom / clipping | `green` / `yellow` / always this red | `#3B9E6E` / `#D4A338` / `#FF1E27` |
| `clips[0..6]` | Track and clip colours, cycled by track | blue, cyan, yellow, magenta, green, orange, each 25% towards `background` | slate blue, muted teal, ochre, plum, olive, rust |

Surfaces are mixed from `background` towards `foreground` rather than read from `lighter_background`, whose meaning differs between dark and light themes. Mute chips use `meter_warn`; solo chips use `accent`.

**Kinds have colours** (`Theme::hue`, taken from the track colours so they follow the theme): instruments blue, effects magenta, samples cyan, folders yellow. They mark section icons, filter chips, guide lines and the effect cards' kind tag. Numbers (counts) and plug-in formats (built-in, CLAP, VST3, VST2) are never coloured: they sit in quiet grey pills. On a panel they are lifted 30% towards `text` (`hue_ink`) so dark hues still read.

**State shows in colour:** a button whose menu is open is washed with the accent (`widgets::menu_open`); a selected track's header is washed with its own colour, fading from its tab; a device card's header carries its track's colour the same way; a selected clip has a 2 px ring in `text` just outside it and its title lit.

---

## 3. Typography

- **UI text:** GPUI's default sans family. Sizes: 9–10 px for labels and badges, 11–12 px for controls and lists, 13–14 px for track names, 15 px for the position display.
- **Numbers:** every value that changes during playback or editing (position, time, tempo, dB, Hz, ms, pan, grid, counts) uses the fontconfig `monospace` family (`theme::mono_font()`; on Omarchy, the font chosen with `omarchy font set`). A monospace face makes digits fixed width, so readouts never jitter.
- **Formats** (`format.rs`): position `BAR.BEAT.SIXTEENTH` (one-based), time `M:SS.mmm`, gain `-6.0 dB` / `+3.0 dB` / `-inf dB`, pan `C` / `25L` / `40R`, frequency `440 Hz` / `2.20 kHz`, durations `5 ms` / `1.50 s`, grid `1/16` / `1 bar` / `4 bars`.

---

## 4. Layout and panels

### Icons
SVG files in `crates/justice-ui/assets/icons/`, compiled into the binary and drawn with GPUI's `svg()`, which uses the shape as a mask and paints it in a theme colour, so the colours in the files do not matter. One style for the whole set: a 24 × 24 viewBox, 1.75 px strokes with round caps and joins, no fills except the transport glyphs. Toolbar icons are drawn at 17 px, frame buttons at 12 px. A new icon is a new file, an entry in `ASSETS` and a variant of `Icon` (`icons.rs`); a test checks that every variant is embedded. Icons taken from Lucide (ISC) are listed in `assets/icons/LICENSE-lucide.txt` with its notice; any other borrowed icon must come under a licence compatible with Justice's (MIT or Apache-2.0) and be credited the same way.


One window. The arrangement is always visible; every other panel can be opened and closed, and the browser and mixer can also float. The device chain is always docked.

```text
┌─────────────────────────────── top bar (44 px) ───────────────────────────────┐
│                       ■ ▶ ● ⟳ │ 120.00 BPM │ 4/4 │ [1.1.1]          ▯ ▯▯▯ ⫶ │ CPU │
├──────────┬──────────────┬─────────────────────────────────────────────────────┤
│ browser  │ track headers│ ruler (28 px)                ┌── floating panel ──┐ │
│ (240 px) │ (200 px)     │ arrangement: lanes of 56 px  │ title  ⇲ ×         │ │
│ docked   │              │                              │ content         ◢  │ │
├──────────┴──────────────┴──────────────────────────────└────────────────────┘─┤
│ bottom dock (220 px): tabs of docked panels · selected track · ⇱ ×            │
└───────────────────────────────────────────────────────────────────────────────┘
```

### Top bar
- **Left:** the **settings button** (a gear), lit while its menu is open. The menu: New project (Ctrl+N, an empty, unsaved project), Open project… (Ctrl+O, the desktop's file picker, for a `.jstc`), Recent projects ▸ (hover or click: a submenu beside the menu, on its left when the window ends first, with up to 8 projects opened or saved last, one line each, the name and where it is with middle folders shortened to "…", the open one and missing ones left out; kept in `~/.config/justice/recent.json`); Save, Save as…, Export…, Backups… (a sheet listing the project's backups newest first: how long ago, "automatic" or "before a save", tracks, bars and how it differs from the project now, such as "+1 track (Pad) · 4 bars shorter"; **Open** starts Justice on the project with the backup as unsaved changes, **Restore** makes it the document after backing up the current one, both asking first about unsaved changes); then Preferences… (Ctrl+.), Audio settings… (Ctrl+,), Keyboard shortcuts (Ctrl+K) and All commands… (Ctrl+P). Opening a project starts Justice again on it (one window, one project); with unsaved changes a sheet asks first: Save and open, Open without saving, or Cancel (Esc). Quitting (Ctrl+Q, the window's close button) asks the same (Save and quit, Quit without saving). New project asks it as Save and start new, Start without saving. A project that was never saved offers Save as… instead of Save, and goes on once it is saved. Save as onto a project folder that exists asks to Replace it (its document is backed up first, as on any save) or Cancel; Save as onto the open project is a plain save. Both sheets close with Esc, a click outside, or the × at the right of their title bar. **Preferences** is a sheet like Audio's, for what belongs to Justice rather than a project: the browser's entry size (Small, Medium, Large), what a double-click on a sample does, the **Save folder** (where Save as… puts new projects; Change… picks it with the desktop's folder picker, Reset goes back to the projects folder), the **Project name** template, and how often projects are backed up (off, 1, 2, 5, 10 or 30 minutes).

**Saving** a project never saved, or Save as…, opens Justice's own **save panel**, not the desktop's file dialog. Its fields come from the Project name template: each `{input.<word>}` is a field ("Name" for `{input.name}`, the default template), typed in at once (Tab goes to the next, Enter saves, Esc cancels); `{project.bpm}` ("108", or "133.5"), `{project.scale}` ("C", "Bm", "D dor"; empty without a scale), `{project.date}` (YYYY-MM-DD) and `{project.name}` are filled in from the project. Parts of the name separated by " - " that come out empty are dropped with their separator, and "/" becomes "-". With "{input.name} - {project.scale} - {project.bpm}BPM", typing "keep it" saves "keep it - Bm - 108BPM". The panel shows the folder (the open project's parent folder on Save as…, otherwise the Save folder) with a Change… for this save only, and a "Saved as" preview of `Name/Name.jstc`, warning when a project of that name is already there; Save then asks to Replace it. The section balances the right side so the transport stays centred. The project name, with a dot while there are unsaved changes, is the window title (`Demo • — Justice`); the command palette is Ctrl+P.
- **Centre:** one transport display on the `canvas` colour, 34 px high, 6 px radius, divided by hairlines: stop, play, record and loop icons (play and loop tinted with the accent while on, record with `recording` while armed; arming only lights the button until capture arrives in M5), **tempo** with a `bpm` unit (a 6 px ring over `bpm` opens the tap-tempo panel, and is filled in the accent while it is open), **time signature** (both edited in place, see §8: dragged, scrolled, or typed after a double-click), and the **position** in 17 px monospace with a quiet `bars` or `time` label; it shows `BAR.BEAT.16TH` or `M:SS.mmm` and switches on click.
- **Scale** (in the transport display, after the time signature), as small as it can be: "Key" (quiet) without one, else the root and the mode ("A min"), each a click target opening its menu (the twelve roots; No scale and twelve modes: major, minor, the church modes, harmonic and melodic minor, both pentatonics, blues). Saved with the project, one undo step. In the piano roll the scale's rows are the light ones (instead of the white keys'), the root's rows carry a faint accent, and the keyboard marks the scale's keys at its edge (the root with a longer mark).
- **Right:** a segmented group in the same style as the transport, one icon button per panel (Browser, Devices, Mixer), tinted with the accent while the panel is visible, then the **CPU** meter (the audio thread's load while the engine runs, process CPU without an audio device; green, amber from 60%, red from 85%).
- **Narrow windows** (`topbar::Fit`, chosen from the window width): first the transport stops being centred (the sides shrink to their content), then the spacing tightens (10 → 6 px), the CPU meter goes, then the Step sequencer and Audio clip buttons (their panels open from a clip, F8 and the palette), then PUNCH while it is off (still in the command palette), and last the KEYS chip keeps only its icon (its range in the help bar) and the project name may shrink away; the name shortens with "…" all along. Stop, Play, Record, Loop, the metronome, tempo, metre, key and time always stay: at 800 px nothing is cut.

### Panels
| Panel | Toggle | Docked slot | Default |
| --- | --- | --- | --- |
| Browser | icon, Alt+F8, Ctrl+Alt+B | left, 240 px | open, docked |
| Devices | icon, F6, double-click a track | bottom dock tab, never floats | open, docked |
| Mixer | icon, F9 | bottom dock tab | closed |
| Piano roll | icon, F7 | bottom dock tab | closed |
| Step sequencer | icon (a grid of steps), F8 | bottom dock tab | closed |
| Plugin editors **(planned, M8)** | from the device card | always floating | closed |

- **Toggling:** a click opens a closed panel; if the panel is open but hidden behind another (a background dock tab, or a floating panel underneath), the click brings it forward; otherwise it closes it.
- **Docked:** the browser sits left of the arrangement with a title strip; bottom panels share the 220 px dock as tabs, with the selected track's name and the panel's float (browser and mixer only) and close buttons on the right.
- **Floating:** drawn inside the window over the workspace, with a 26 px title bar (drag to move), float/dock and close buttons, and a resize grip in the bottom-right corner. The frontmost panel has a brighter border; clicking a panel raises it. Floating panels stay inside the workspace and have a minimum size of 220 × 140 px. They use the only shadow in the interface, to separate the layer.
- **Editors follow their clip:** the piano roll, step sequencer and audio clip editor follow their clip when it moves to another track. When any change (an undo or redo too) takes the clip or its track away, the editor closes and the bottom tab in front before it comes back; redo does not reopen it.
- Panel layout is not saved between sessions yet.

### Browser
Lists what can be added, never the project's own tracks, which the arrangement already shows. Plug-ins, not their presets: presets are chosen on the device.

- **Search** field on top (click and type; Enter keeps the text, Escape clears it). While it is edited it takes every key before shortcuts, so a space does not start playback.
- **Filter chips:** All, Instruments, Effects, Samples, on one line.
- **Instruments** and **Effects** are separate sections, each holding the built-ins and, of the installed plug-ins, only the ones **starred** (☆ on a row, ★ once starred) and the 8 loaded last, in groups. A search finds every installed plug-in. Hundreds of plug-ins would bury the list, so the rest are a click away:
  - **All plug-ins… N** above the sections opens a panel in the middle of the window, the effect list grown (`effect_picker.rs`): its search field has the keys at once (name, maker or type, across closed groups and both kinds); Starred and Recent come first, always shown, then Instruments and Effects, grouped as the browser groups them (Type or Maker), every group closed until clicked (open from the start with 12 plug-ins or fewer). Each row has the plug-in's maker, its format and a star; starring moves no row, the Starred section changes the next time the panel opens. Click or Enter adds it: an instrument loads on the selected track (one undo step, as from the browser; no track selected, it gets a new one), an effect joins the selected track's devices. Arrows move, Esc or a click outside closes. Stars and recent plug-ins are kept in `browser.json` (`starred`, `recent_plugins`), changed through the file so another Justice window's settings are kept; adding an effect also feeds the effect list's own Recent.
  - **Group plug-ins by** Type or Maker (a choice under the chips, remembered). By type, instruments fall in Drums, Samplers, Keys, Synths (the built-in Sampler is in Samplers: loaded on its own it is empty, showing "Drop a sample here"); effects in EQ, Dynamics, Reverb, Delay, Modulation, Distortion, Filter, Pitch, Analysis, Mastering, Utility, from the plug-in's own tags (CLAP features, VST3 categories, the VST2 category); anything else in Other, last. By maker, Justice's built-ins come first, then makers A–Z.
  - Each section has a title with its icon in its colour, its count, and a rule to the edge. Each group has a header with a chevron and its count in a grey pill; a click opens or closes it, and an open group's plug-ins hang from a guide line in the section's colour. Each plug-in shows its format in a grey tag. Groups of up to 8 start open, bigger ones closed; what the user changes is remembered. While searching, every group with a match shows open.
  - An instrument click loads it on the selected track, or adds a track when none is selected; **+** on hover adds a new track. A track still named automatically takes the new name. A new drum track starts with an empty two-bar pattern, open in the step sequencer. An effect click adds it to the selected track's chain.
- **Samples:** folder trees, one per place: **Library**, `<music folder>/Justice/Samples` (`$JUSTICE_SAMPLES` overrides; `justice samples` prints it), which the installer fills with the drum machine's own sounds ("Justice Kit"), then each **linked folder**.
  - **Entry size** is the user's choice, never the panel's width: Small, Medium (default) or Large in Preferences (settings menu), remembered in `browser.json`. Every entry (group, plug-in, folder, sample, search result) has the same height at a size (22, 28, 34 px), with text, icons and thumbnails scaled with it; a search result shows its folder after its name, on the same line.
  - **Keyboard:** a press inside the browser gives it the arrow keys (a press elsewhere gives them back). Up/Down move through every entry, with the accent wash and bar on the one reached; landing on a sample selects and plays it. Left closes an open folder or group, else goes to the one holding the entry; Right opens a closed one, steps into an open one, or plays the sample it is on (from the start, every press). Enter loads a plug-in (as a click), adds a sample as an audio track at the playhead, or opens/closes a folder or group. The list scrolls to keep the entry in view.
  - Folders show a folder icon (open or closed), samples a waveform icon, their name with the extension faded, and a small waveform of the file (48 columns, made in the background as folders open; files over 40 MB get none). A folder opens to its subfolders, then its audio files (WAV, FLAC, MP3, OGG, M4A/AAC, AIFF), each sorted by name; hidden ones are left out. A folder is read when it opens, and again when a filter chip is clicked.
  - **Link a folder…** opens the desktop's folder picker; dropping folders on the browser from the file manager links them too. A linked folder's × (on hover) unlinks it; its files are untouched.
  - While searching, the samples of every place that match are listed flat, with their folder under their name.
  - **Sections fold:** a click on the Instruments, Effects or Samples heading folds that section to its heading (a chevron shows which); which are folded is remembered. A search shows every section's matches regardless.
  - **A click on a sample selects it and previews it:** it plays from its start, over the mix and whether or not the transport runs, as loud as on a centred track at 0 dB (so at the master volume) and through a limiter of its own when the master limiter is on (so a float file louder than full scale previews as it plays on a track, not clipped by the output), and its name and waveform turn `accent` while it sounds. The selected sample has an accent wash and bar. Another click on it plays it again from the start (the last file previewed stays decoded, so this is immediate); a click on another sample replaces it; a press anywhere outside the browser, dragging the sample away, or Esc stops it. The file is decoded off the UI thread.
  - **A double-click adds it as a track** (so does Enter), as Preferences say: an audio track playing it from the playhead, on the grid (Arrangement, the default), or a new track whose sampler plays it (Sampler).
  - Linked folders and which folders are open are remembered in `browser.json`, beside `audio.json`.
- **Drag and drop:** plug-ins and samples drag out of the browser as a small chip.
  - A plug-in on a track header or lane replaces that track's instrument; below the tracks or on "+ Add track" it adds a track at the end.
  - A sample on the **timeline** becomes an audio clip where it was dropped (snapped to the grid), as long as the file: on that lane when it is an audio track, else on a new audio track at the end. Audio clips show the file's waveform.
  - A sample on the **track headers** becomes a sampler track named after the file, after the track it was dropped on (or at the end), with the Sampler open in Devices; on a drum track's header it adds a pad instead (up to 16).
  - A sample on a drum pad (its name in the step grid, its sound line on the device) makes that pad play it; on the Sampler's waveform it replaces the sample.
  - When the project has a folder, a dropped sample is copied into its `samples/` folder first (an identical file there is reused, a different one with the same name gets a number), so the project keeps working when moved or when the library changes. Otherwise it is linked by its absolute path, and the next save copies it in (every save copies any linked sample that exists, and points the project at the copy).
  - **Opening a project whose samples moved:** a sample that is not where the project says is looked for by file name in the browser's linked folders, the sample library and the project's `samples/`; when several files share the name, the one whose folders match the old path best wins, and a tie between different files is left missing rather than guessed. Found ones are pointed at in one undo step ("Find Moved Samples"), and a notice says how many were found and names what is still missing.
  - **From the file manager:** audio files dropped on the timeline, the track headers, a drum pad or the Sampler's waveform do what a browser sample does there. Several files on the timeline become one clip each at the same start, the first on the lane under the pointer when that is an audio track, the others on new audio tracks named after the files, so stems line up; on the headers, one sampler track each. Files Justice cannot read are named in a notice; folders belong on the browser.
  - Files are read up to 10 minutes long, so a whole song can be dropped in. Audio clips play in stereo (a mono file on both sides); the Sampler plays in stereo too; drum pads play a stereo file mixed to mono. The Sampler and drum pads read a sample between its frames with a band-limited windowed-sinc reader (`justice_dsp::interpolate`, 8 zero crossings each side, Kaiser window); pitched up, its kernel widens with the ratio (up to 4×) so what would pass the new Nyquist is filtered out instead of aliasing. About 0.4% of a core per stereo voice at the sample's pitch, 1.4% at 4×. Files at another sample rate are converted with a windowed-sinc filter when loaded.
  - Drop targets light up while something is dragged over them. Every drop is one undo step.

- **Installed plug-ins:** the CLAP, VST3 and VST2 plug-ins installed on the system (`~/.clap`, `~/.vst3`, `~/.vst`, their `/usr/lib` folders, and `$CLAP_PATH`, `$VST3_PATH`, `$VST_PATH`), listed in the Instruments and Effects groups with their format as detail ("VST3"; "built-in" for Justice's own). A plug-in installed in several formats is listed once per format. Click or drag them like the built-ins: an instrument replaces the track's instrument (below the tracks it adds one), an effect joins the track's chain (below the tracks it goes nowhere). "Scan for plug-ins again" looks for new ones; the scan runs in a separate process, so a broken plug-in cannot crash Justice.

### Channel

- The left panel's second tab, beside Browser (docked or floating): the selected track's EQ and effects, as Logic's inspector (`channel.rs`).
- **Mix**, at the panel's foot (or after the effects when they fill it): the track's sends by name, then pan, M and S beside a fader with its meter that takes the height left down to the panel's foot (at least 170 px): the mixer strip's own controls.
- **The wheel** stays with what it began on, a control or the panel around it (Channel, Devices, Mixer), until it rests for 0.4 s: controls passing under the pointer are not turned.
- **EQ curve:** the response of the first EQ in the chain, 20 Hz to 20 kHz on a log scale, ±21 dB, with lines at 100 Hz, 1 kHz, 10 kHz, 0 and ±12 dB. The line is `accent` with a faint fill to 0 dB, `text_disabled` while the EQ is off. Eight bands: a low cut and a high cut (24 dB per octave, off at 20 Hz and 20 kHz, where their handles rest at the curve's ends), a low and a high shelf, four bells. Each has a 9 px handle; a press takes the nearest one without a jump, a drag sets its frequency and gain (a cut's frequency alone) as one undo step (Shift for fine), scrolling sets the width of the bell nearest the pointer, a double-click puts the band at 0 dB, or a cut to off. The values of the band last touched are under the curve and drag like knobs; its handle is `text`, the others `text_muted`. Without an EQ, a click adds one. Over the curve moves the track's live spectrum (`spectrum.rs`), `text` at 16%: its sound after its effects and before its fader, over the last 85 ms, 84 dB from foot to top, lifted 3 dB an octave from 1 kHz, falling 48 dB a second.
- **Effects:** the chain in order. A row has the power button, the name (a click opens its knobs, one effect at a time), move and remove. An effect added while this panel is showing opens here, not in the Devices dock.

### Device presets
The device header shows the preset its settings match ("Deep Bass") or "Custom" once a knob moves; a click opens the preset menu (`justice_core::presets`). Choosing one is one undo step. The user's own follow the factory ones, marked "yours"; **Save preset…**, first in the menu, turns the button into a name field (Enter saves, Esc cancels, an existing name of theirs is replaced, and a message says so), and **Delete “name”** is there while that preset is loaded. They are kept in `presets.json` in the settings folder, for every project (`user_presets.rs`).

### Menus
Dropdowns (grid, presets, notes, effects, settings) open under the pointer, or above it when the window ends first, and stay inside the window. Escape or a click outside closes them.

## 5. Command palette and shortcuts guide

Justice has no File/Edit/View menu bar. Two sheets drop from the top of the window and share one design:

- **Ctrl+P, command palette**: every command, label first, shortcut on the right.
- **Ctrl+K, shortcuts guide:** every shortcut, keys first in a fixed column, including mouse gestures (Ctrl+Scroll, middle-drag, drag a value). This follows Omarchy's rule that the K key shows the keybindings (Super+K for the desktop), so the place to look is the same everywhere. Picking a key row runs it.

Both have:


- **Search field** with an accent prompt, a caret and the sheet's name (COMMANDS / SHORTCUTS); typing filters every command with fuzzy matching (letters in order, word starts and runs score higher). Group names match too, so "panels" lists every panel command.
- **Grouped list**: Project, Edit, Transport, Panels, View. Each row shows the label and its shortcut as keycaps; the selected row has an accent tint and a 2 px accent bar. Labels are contextual ("Undo Set Tempo", "Hide Mixer", "Float Devices"). Commands that cannot run now are dimmed and skipped by Enter.
- **Footer** with ↑↓ / ↵ / Esc hints, the key to switch to the other sheet, and the version.
- The rest of the window is dimmed; clicking outside or Esc closes the sheet.

Both read from one table of shortcuts in `app.rs` (`SHORTCUTS`), so the palette's keycaps and the guide cannot drift apart. Every new feature adds its commands and shortcuts there.

### Audio settings (Ctrl+,)

A third sheet in the same frame (header with Esc keycap, dimmed window, click outside to close), with no search field since it is short:

- **Output device:** "System default" (follows the system; shows which device that is now), then every device that plays 32-bit float stereo at a common rate, as radio rows with a mono id line. Devices are listed each time the sheet opens, on a background thread, so one plugged in since start appears. A chosen device that is unplugged stays chosen, shown by its last known name as "Not connected". Playback stops and a notice says why: Justice never moves to another output by itself, so speakers do not start unexpectedly, and Play and Record only repeat the notice. The list refreshes while the sheet is open. While the chosen device is away, the devices are listed every 2 s on a background thread, and Justice switches back to it, with a notice, as soon as it is plugged in again. The status line always names the device actually playing.
- **Buffer size:** 64 to 2048 frames as segmented chips, each with its latency in ms at the running rate; sizes the device refuses are dimmed.
- **Sample rate:** the common rates the device plays, the project's marked "project".
- **Footer:** device, rate, buffer and latency, dropouts, late plug-in blocks; red when there is no output.

Each choice applies at once: the device reopens (a gap of about 0.1 s) and playback carries on from the same place, held notes included. Rate and buffer are remembered per device in `~/.config/justice/audio.json` (`$XDG_CONFIG_HOME`, or `JUSTICE_CONFIG_DIR` for the folder), not in the project. If the device goes away while running, playback moves to the default device and a notice says so; device notices stay up 8 s.

### Auto-backup and recovery

Preferences has **Double-click on a sample** (Arrangement or Sampler, see the browser) and **Auto-backup**: Off, or every 1, 2, 5 (default), 10 or 30 minutes, remembered in `settings.json` in the config folder. A backup is written in the background only when there are unsaved changes, as `backups/autosave-*.jstc.gz` (gzip, like every backup; plain `.jstc` backups from before still open) is never touched, and the newest 3 are kept (beside the newest 5 that saving makes). A project that was never saved has no folder: its backups go to `unsaved/<session>.jstc.gz` in the config folder, one file per session that each backup replaces, and only the newest 3 sessions keep theirs. Leaving such a project without saving (Quit without saving, Open without saving) writes its backup first. Recent projects lists them under **Unsaved sessions** ("Unsaved session", and how long ago), and opening one starts Justice on it as unsaved changes (`justice ui --unsaved <file>`), going on in the same file; saving it as a project removes the file. If Justice did not quit normally, the next start shows a banner under the top bar (for an unsaved session too, as "An unsaved project"): "Justice closed unexpectedly. *Project* has an automatic backup from *N minutes ago* with changes that were not saved." with **Open backup** (Justice starts again on the backup, as unsaved changes, with a notice) and **Not now**.

## 6. The device chain

The device chain is how instruments, effects and plugins are handled. It shows the selected track's devices left to right in signal order.

- **Card frame:** 160 px tall, `elevated` surface, 22 px title bar on `control`: a fold chevron, the power state, name, and for effects an `EFFECT` tag (an instrument is plainly the first card and has none). An instrument is always on (a dot); an effect has a power button (`accent` when on; off dims the card to 60% and the signal passes through unchanged) and, at the right, ← → to move it along the chain and × to remove it. Power, move and remove are each one undo step.
- **Folding:** the chevron folds any card, instrument or effect, to a 26 px strip: the chevron, its power state, and its name turned to read upwards, cut short when long; a click on it unfolds it. Folding is a view setting, kept per track and device for the session, not saved in the project.
- **Body:** parameter sections separated by hairlines, each with a 9 px caption (`OSC`, `FILTER`, `AMP ENV`, …). Continuous parameters are knobs; discrete ones (waveform, filter type) are selector slots. Every control edits a `Param` (`justice_core::param`), which defines its range, scale and default; travel is normalised, so a log-scaled cutoff and a linear pan respond to the pointer alike.
- **Knobs:** 32 px: a 3 px, 270° groove in `control` with the value arc in `accent` laid in it (bipolar parameters fill from the centre), around a raised `control` cap with a pointer in `text`. Label above, monospace value below. Frequencies and envelope times use logarithmic travel. The groove and arc are SVG, so their curves are antialiased; the arc snaps to 120 steps (2.25°).
- **Drums:** a column per pad: its name (press to hear it), its sound line ("Built-in Kick" or the sample's file name, with × to go back to the built-in sound; a sample dropped here replaces the sound) and Level, Tune and Decay knobs. Columns are as wide as their three knobs; many pads scroll sideways.
- **Plugins (planned, M8):** the same card with the parameters the user picks; the plugin's own editor opens in a floating window.
- **Piano:** Tone (mellow to bright), Decay (how long notes ring, as a share of a real piano's), Release (how fast the dampers stop a released key) and Gain. See "The piano" below.
- **Effects:** EQ (low shelf, mid peak with width, high shelf), Compressor (threshold, ratio, attack, release, makeup; soft knee, both sides linked), Delay (time, feedback, mix, ping-pong; echoes darken as they repeat, time changes glide) and Reverb (size, damping, pre-delay, mix; stereo). They work in stereo after the instrument, before the mixer's volume and pan; their tails ring on after playback stops, and moving a knob never cuts them. Every continuous setting (theirs, the instruments' levels, volume and pan) glides over about 5 ms to a new value (`justice_dsp::smooth`), so turning or automating it does not step or zipper; the EQ recomputes its filters every 16 frames while a band moves.
- **Returns and sends:** a return track (Add return, at the foot of the arrangement; "Add Return Track" in the palette) has no instrument or clips: it plays what tracks send it, through its own effects (a reverb or delay shared by many tracks), then its volume and pan, to the master. Returns are lettered A, B, C… in track order; a return's strip shows its letter before its name. Returns come after the other tracks: in the arrangement they stay in view at the foot of the lanes at half height (full height in the automation view), and in the mixer they stay beside the master. When there are too many to leave room for the tracks, they scroll with them.
  - Every other mixer strip has a small knob per return under its name, and the selected track's device panel ends with a **Sends** card naming each return. Drag, scroll or double-click (off) like the pan knob; at -60 dB a send is off.
  - A send is taken after the track's effects and, by default, after its volume and pan (the knob's arc is the accent). A click on the letter under the knob takes it before the fader instead: the letter reads "A pre" and the arc turns amber. One undo step either way, and send levels can be automated.
  - With many returns the sends take the room a strip's effect rows and its "N effects" line would have; the strip then says "N fx" in the empty slot left of its pan knob, so the fader keeps its height.
  - Mute stops a track's sends. While something is soloed, a return sounds when it is soloed or a soloed track feeds it; soloing a return alone lets you hear just it, still fed by its tracks.
  - Live playback and export mix sends identically. Plugin latency is compensated through the returns: tracks wait for the slowest track, returns for the slowest return.
- **Plug-in parameters** are project parameters like the built-in knobs. A turn on the device card (drag, or double-click for the default) or in the plug-in's own window is one undo step; quick turns of one parameter in the window (within about a second) join one step. A few parameters moving together in one read (a macro, linked controls; up to 8) are one step, "Set Plug-in Controls". More than that is a preset loaded in the window: it is not an undo step, because Justice cannot put a running plug-in's whole earlier state back (wavetables, samples) and its parameters alone would restore half a sound; the device's earlier turn steps are dropped with it, so Ctrl+Z never turns one knob of the new preset, and the project counts as unsaved. While its automation lane exists, a turn writes the lane at the playhead instead. Right-click a card parameter to show its lane; the automation menu lists every plug-in parameter of the track, grouped by device, by the plug-in's own names. Lanes store values 0..1 across the plug-in's range. Changes in a plug-in's window are noticed for the selected track's devices (the ones whose cards are read). Some plug-ins change values without telling the host (Vital's presets). A VST3 one's controller then keeps the old values: while its window has the focus (and once after), its helper looks at the component's state twice a second and, when it changed, hands it to the controller, which reads the new values and says so; no look is taken while an edit from the window may still be on its way. For other formats, while the window is open, the parameters the card shows and up to 32 others are looked at 4 times a second, and one that moved reads the whole list again. `JUSTICE_PARAM_LOG=1` logs how changes arrive. A parameter with a lane is moved by its lane, not taken as a turn.
- **Adding effects:** the `+ Effect` slot after the last device and the Channel panel's `+ Add effect` open a list with a search field that has the keys at once (recently added ones first, always shown, then built-in and installed ones by type, each type closed until it is clicked; typing searches all of them, and the list shrinks to the rows left, its search field staying put; arrows and Enter pick or open, Esc closes); the browser's Effects (click: add to the selected track; drag onto a track header, lane or the device chain); each joins the end of the chain. Volume and pan live in the mixer, not in the chain.

### Piano roll

A bottom-dock tab (F7, as in FL Studio; it can also float), opened by double-clicking a MIDI clip in the arrangement. Opening it grows the dock to under half the window; the dock's top edge can be dragged to any height, and each bottom tab keeps its own height (the device chain stays short, the piano roll tall).

- **Layout:** a keyboard column in neutral greys whatever the desktop theme's tint (C labelled, C4 = MIDI 60; a hairline where white keys meet at E–F and B–C), the note grid (15 px rows, black-key rows darker, a line under each octave, bar/beat/step lines, the area after the clip's end shaded), a bar ruler counted from the clip's start, and a 64 px velocity lane with a stem per note.
- **Notes** take the track colour, fainter when softer, with their pitch written on them when at least 30 px wide. Notes partly on top of each other (the same pitch, overlapping in time) each get a faint outline (text colour at 45%) drawn over all the notes, so where each starts and ends shows through the others. Notes exactly on top of each other (same pitch, start and length) are one: an edit that makes such a copy (paste, duplicate, a drag ending there) drops it in its own undo step, keeping a selected note over the other, and nothing is dropped while a drag is still moving. Selected notes are lit close to the text colour with a text-colour outline. The selection box is an accent outline over a faint accent fill. The playhead runs across the roll during playback.
- **Notes menu** (a wrench icon in the header, left of Grid, followed by how many notes are selected when some are; a second click on it closes the menu, as for every menu; a floating piano roll has the same tools in its title bar): Select all, Quantize starts, Quantize lengths, Legato, Velocity ±10, Octave up/down (Ctrl+Up/Down), Duplicate, Roll…, Delete, each with its shortcut. **Roll…** (Alt+R, with the piano roll focused) opens a small panel over the roll's top left with one knob, Repeats (×1 to ×32; drag up for more, or scroll over it): each selected note is split into that many equal repeats over its length, redone from the notes as they were when the panel opened, so turning back to ×1 (or Reset) restores them; the panel shows what each repeat is ("1/32 each") and the whole roll is one undo step. Done or a click outside keeps the roll and closes the panel; Esc cancels it: the notes and the selection go back to how they were, with no undo step left behind. The first five and Duplicate act on the selection, or every note when none is selected, and say which (Ctrl+D with no note selected duplicates the whole clip's notes after the last one); the rest need a selection and are greyed out without one. Menus mark commands in full text colour and choices (Grid, presets) muted with a check.
- **Editing:** click empty grid to draw a note of the last used length, keep the button down to move it (it keeps its length) (with notes selected, the click only deselects them); notes can go past the clip's end, which grows the clip to the bar that holds them, but never over the next clip on the track: there, notes past the end are left out and notes across it end at it, with a notice (Ctrl+D, Roll, octave shifts, quantize, the step grid), while a dragged or resized note stops at the end instead; hold **Ctrl while moving or resizing** a note (the one being drawn too, as it follows the pointer) to snap to half the grid step (1/32 at a 1/16 grid) without changing the grid (Alt still moves freely); drag a note to move the selection (it moves as a block and stops at the clip's edges and the MIDI range); drag a note's right end to resize (it grabs from 6 px inside the end, less on short notes, to 8 px past it, up to the next note on the row, so missing the end by a little does not draw a new note; Justice's own resize cursor shows over it); hold Shift while dragging to duplicate instead (the originals stay, the selected copies move; one undo step); a click on a note selects it alone (on one of several selected notes, once the button is let go without a drag, so the group can still be dragged); Shift-click adds a note to the selection or, on a selected one, takes it out; Ctrl-drag or Shift-drag on empty grid selects the notes in a box instead of the old ones (Ctrl+Shift-drag adds them); right-click to delete; Delete removes the selection, Ctrl+A selects every note; drag a stem in the velocity lane to set velocity. Moves and resizes snap to the visible grid, Alt for free. Each gesture is one undo step and is heard at once.
- **Pressed keys light up:** a pitch sounding from the computer keyboard, a MIDI keyboard or the roll's own keys lights its key in the track colour and tints its row across the grid.
- **Hearing:** clicking the keyboard column plays that pitch on the track's instrument, sliding plays the next; a note sounds while it is drawn or moved (at its new pitch).
- **View:** Scroll moves through pitches, Shift+Scroll through time, Scroll over the ruler (or Ctrl+Scroll anywhere) zooms time at the pointer, Alt+Scroll zooms the rows (7–32 px). A clip opens (every time, even the one already shown) fitted to its length plus a quarter (a beat at least) of room after its end, centred on its notes; drawing after the end lengthens the clip up to the next clip on the track.
- **Grid:** the magnet and step in the dock header open the grid menu (as in the arrangement). The time grid runs under the velocity lane too.

### Step sequencer

A panel of its own (F8; a bottom-dock tab that can float), with its own open clip: double-clicking a drum track's clip opens it here, any other MIDI clip opens in the piano roll, so a pattern and a melody can be edited at once (float one of them to see both). Its header names the pattern's track. It shows (`step_grid.rs`): a row per pad, a column per sixteenth of the clip, numbered by bar and beat on top; every other beat is a shade lighter and a hairline marks each bar.

- **Steps:** click to turn on or off; keep the button down and sweep to set others the same way (one undo step). Scroll over a step to make it louder or softer, by 8 velocity steps a notch (quick scrolls are one undo step). A step's fill is the track colour, brighter when louder.
- **Pads:** press a pad's name to hear it; it lights while it sounds from the keyboard or the pointer. Drop a sample on it to play that instead.
- **Playback:** the step under the playhead is lit across the grid.
- **What a step is:** a note on the pad's pitch, a sixteenth long. A pattern is an ordinary MIDI clip, so it moves, duplicates, loops and undoes like any other, and patterns from other software map, since pads use General MIDI drum notes (kick 36, snare 38, closed hat 42, …).

### The sampler and audio clips

`justice_engine::sampler`: 16 voices playing one sample, in stereo (a mono file on both sides). The root note plays it as recorded; each semitone resamples it by 2^(1/12), Tune adds fine semitones. Notes play the part between **Start** and **End** (fractions of the file, kept at least 0.5% apart). A note sounds until it is released (then fades over Release, at least 2 ms so it never clicks) or reaches End (released there, so it fades too); Attack fades it in. The device shows the file's name and waveform, with Start and End as accent lines whose tabs sit inside the region and the parts left out shaded: a press on the waveform takes the nearer point to the pointer and drags it (one undo step), a double-click gives the whole file back. Then Start and End as knobs, Root, Tune and Gain, then Attack and Release.

**Keys and slices.** The KEYS section (Low, High) sets the notes that play the sample; others are silent. The **Slice** chip beside the file name turns on slice mode, which cuts the sample into slices: key C3 plays the first and each key up the next, at its own pitch (Tune still applies), from its marker to the next (the last to End), fading over its last 2 ms so it never plays into the next slice. While slicing, the card shows a SLICE section and drops the Root knob and the KEYS section:
- **Hits** cuts where the level jumps (`justice_dsp::transients`): a rise of 24 dB (Sens. 0%) down to 4 dB (100%) above the loudest of the 30 ms that ended 5 ms earlier, more than 48 dB above the quietest the file goes, at least 50 ms apart, each marker moved back to where its rise began. The first slice always starts at Start.
- **Equal** cuts Start to End into 2–64 equal parts (Slices).
- On the waveform each marker is an accent line with a tab at the bottom, every other slice is banded, and each slice's key is written at its top where there is room. Drag a marker to move it, between its neighbours; double-click to add one, or to remove the one there (the last stays).
- Turning Sens. or Slices, or choosing Hits or Equal, cuts again and replaces markers moved by hand (one undo step each).

`justice_engine::audio_clips`: an audio track plays its clips from the file, from the clip's offset, with its gain and fades; nothing is played past the file's end. Playback depends only on the frame, so seeking, loops and any buffer size give the same samples as an export. A clip with a stretch or a pitch shift plays its file processed once by `justice_engine::stretch` (WSOLA: 42 ms Hann segments overlapping by half, each placed within ±10.5 ms of its nominal spot where its waveform best continues the last one; pitch is a stretch by the pitch ratio read back at that speed with Catmull-Rom interpolation), cached per file, stretch and pitch (`SampleCache::processed`); results no clip uses any more are dropped. Exports make it on the spot. Live, the engine leaves it to the UI, which makes the newest one wanted off the UI thread (about 2 s for a 4-minute stereo song) and hands it over; the clip is silent until then. Pitching up does not filter first, so very high shifts can alias a little. Waveforms (`waveform.rs`) are reduced once per file to min/max pairs per 256 frames and per 16 frames, an RMS level per 256 frames, and (files up to 90 s) the samples themselves. They are drawn in FL Studio's manner, one 1 px column per pixel over the visible part: the range of the column's samples filled in a light tint of the clip colour (`WaveColors::on`), its loudness (RMS) as a brighter core inside, over a faint zero line. Zoomed in, the 16-frame level takes over; under 3 frames a pixel, the wave itself is drawn as a line through the samples. Levels are linear, scaled so the file's loudest sample reaches 95% of the height: quiet passages look quiet. The browser's thumbnails are the same drawing at 48 columns (peak and RMS per slice).

**Tempo changes** (`arrange::follow_tempo`): an audio clip with **Follow tempo** on (recordings, from the start) is stretched to stay on its beats, ×0.25 to ×4; any other (files dropped in) keeps its speed, so its length in bars changes. Clips keep where they start. The clips change in the tempo's own undo step. A take recorded over a stretched clip joins its takes as recorded: each take has a stretch of its own, times the clip's (`AudioTake::stretch`); only over a clip whose pitch is changed does a recording replace that part. A clip that then reaches past the start of the next one plays only up to it, so going back to the old tempo loses nothing. While a stretched file is being made, the clip plays in time but at another pitch. Attacks (`transients::onsets`) are pinned: each is played once, within a millisecond of its place, and only what lies between them is stretched freely.

**Help bar** (`help.rs`): 22 px at the window's foot, `panel` with a top hairline, 11 px text: the name of the control under the pointer in `text`, what it does and how to move it in `text_muted`, one line. The smallest area under the pointer speaks, a panel only where nothing on it does. A button's tooltip and its help are the same words (`Help::hint`); knobs and faders get theirs from their parameter (`help::param_text`).

**Takes on the track** (`take_lanes.rs`), as Reaper's: under a clip with two or more takes, a 26 px strip for each, its waveform in the track's colour, lit where it plays and dimmed elsewhere. The clip above keeps its place and shows what plays. A click on a strip plays that take for the section under the pointer (one undo step), a drag plays it over the stretch dragged (on the grid, Alt off it) and shows it on the strips before the button is let go. Its name stands on a tag, in the track's colour while it plays. Two takes meeting at a cut of the clip cross over 5 ms, as inside a comp; cutting the clip gives each piece all the takes and its own choice. Recording over part of a longer clip (or looping inside it) cuts the clip at the ends of what was recorded, so a take is only where it was played. Within 20 ms of a clip's edge no sliver is left: the recording ends on the edge, or the scrap of the older clip goes. The clip's menu has **Delete "Take 2"** (on a strip) and **Delete takes not playing** (every selected clip, with how many); a clip left with one take is a plain clip again. "▾ 3 takes" under the track's name folds the strips; the automation view hides them. Recording over part of a clip cuts it at the recording's ends and adds the take to the piece between (`arrange::record_over`); where nothing was, it makes a clip.

**Audio clip editor** (`audio_editor.rs`, the "Audio Clip" dock tab, as Ableton's clip view): a double-click on an audio clip shows its whole file, large. The part the clip plays is lit and the rest shaded; an accent marker at each end, with a tab in the strip above, drags to change where in the file the clip starts (its offset; the clip keeps its end in the file, and volume points stay on the same moments) and ends (its length). A press above the waveform takes the nearer marker. On the left: the file's name, what part of it plays, three knobs and **Reset volume line**. The knobs (drag up or down, 200 px for the whole travel, Shift five times finer; double-click for the neutral value): **Gain** (−60 to +12 dB, 0.1 dB steps), **Pitch** (−24 to +24 semitones, whole semitones, tenths with Shift; the timing stays) and **Stretch** (×0.25 to ×4 on a logarithmic travel, ×1 in the middle; the clip plays the same part of the file over a longer or shorter time at the same pitch, and its length and volume points scale with it). The clip's volume line is drawn over the waveform and edited there only (see §11); the waveform follows it. Each gesture is one undo step. The playhead is drawn over it while playing inside the clip.

### MIDI input and MIDI Learn

`justice-midi` (ALSA sequencer; PipeWire exposes USB devices there too) opens one input port, "Justice: MIDI In", and connects every MIDI source to it, including ones plugged in later; a notice says when one connects or goes away, and `justice midi` lists them. There is no device to choose: every keyboard plays the selected track, as the computer keyboard does, with its velocity; the sustain pedal (CC 64) holds released notes until lifted. Notes reach the engine as soon as they arrive (the input thread's channel is awaited, not polled per frame) and light their keys in the piano roll and pads in the sequencer.

MIDI Learn binds a controller (channel and CC number) to any parameter: right-click the control, Learn MIDI, move a knob or fader on the controller. The controller then sets the parameter across its whole range; one sweep is one undo step. Bindings live in the project (`midi_map`), are saved with it and are undoable; a controller drives one parameter, and binding it again moves it.

### Hosted plug-ins

A plug-in gets an ordinary device card marked with its format (**CLAP**, **VST3**, **VST2**): **Open editor** shows the plug-in's own window (and its label turns to Close editor); a press anywhere in Justice's window hides open plug-in windows, keeping them as they were, and the button then reads **Show editor**, and its first automatable parameters are knobs (4 when it has an editor, else 8; unassigned slots such as "M1: -" are skipped), or the ones the user chose: a control moved in the editor is offered under the knobs ("+ Cutoff"; it goes first, and a full card loses its last), and a right-click on a knob shows its automation, removes it or brings the first ones back. The choice is the plug-in's, for every project (`plugin_cards.rs`), showing the plug-in's own value text (drag to change, double-click to reset). A plug-in that did not start says why. Each plug-in runs in its own helper process: if it crashes or stops answering, its device goes silent, the card says "*Name* crashed. This device is silent." with a **Reload** button (it restarts with the settings it last reported), a notice names it, and Justice and the project carry on. Plug-ins are told where the song is with every block: tempo, time signature, playing or stopped, the position in samples, seconds and beats, the bar it is in, and the loop while one is on (an export always plays). An instrument plug-in, which plays a block late, is told the song as of the block its notes were queued in, so its tempo-synced parts line up with the rest after delay compensation. A block a plug-in answers too late is silence for that plug-in only; Audio settings counts them ("N late plug-in blocks"). A plug-in that is not installed shows a notice and **Scan again**; it plays silence and its saved settings are kept untouched. The plug-in's state is saved into the project with every save. **Keys in an editor window** go to the plug-in (Justice listens for them only on the plug-in's own windows that take keys: listening on a drawing surface inside them would stop the keys there), so its own text fields (a preset search) can be typed in. Justice also gets shortcuts with Ctrl, Alt or Super and the F keys; plain keys reach it only while the computer keyboard plays notes, and Backspace, Delete, Enter, Esc, Tab and the arrows never do.

**The plug-in manager** (Settings → Plug-ins…, Plug-in Manager in the command palette, or "Manage plug-ins…" in the browser) lists every plug-in found, instruments first. Each row shows the name, maker and version, the library's path, Instrument or Effect, the format, a status, and where the open project uses it ("Used on Lead (instrument), Bus (effect 2)"). The settings live in `plugins.json` beside `browser.json` (`justice_plugins::manager`).
- **On / Off** per plug-in and per format. Off, it leaves the browser, and its devices stop and say why ("Turned off in the plug-in manager"), keeping their settings for when it is back on.
- **Preferred format:** a plug-in installed in several formats (same name and maker) is listed once, in the first format of the preference order (VST3, CLAP, VST2 by default; **Prefer** moves a format first). The others show "Using VST3".
- **Blocking:** a crashed device's card offers **Block plug-in** beside Reload. A plug-in library that crashes the scan is found by scanning library by library, each in its own process, after the full scan fails. The others are kept, and the crashed ones are listed under "Crashed while scanning", each with **Block**. A blocked library is never loaded or scanned; **Unblock** scans it again.
- **Folders:** extra folders per format, scanned before the standard ones (which are shown). Adding or removing one rescans.
- **Rescan** on a row scans that library again; **Rescan all** in the footer scans everything. The footer counts the plug-ins found, listed and blocked.

### The piano

A built-in instrument modelled on struck strings rather than recordings, so it costs no samples and plays the same everywhere. Each note is up to 18 partials on two strings a fraction of a cent apart: the beating of the pair gives a unison's slow swell and two-stage decay. Partials are stretched like a stiff string's (more in the treble), the hammer strikes at 1/7 of the string (so the 7th partial is weak), and a harder blow or a brighter tone leaves more high partials. Low notes ring for many seconds, high ones briefly, and high partials die first; a short filtered-noise burst is the hammer's thump. Releasing a key lowers the damper, except on the top keys (F6 up), which have none. 24 voices; the same key struck again cuts the ringing string short.

### The drum machine

`justice_engine::drums`: one voice per pad. A hit starts its pad again from the top and note lengths do not matter; a closed hat chokes an open hat. The eight built-in sounds are synthesized (kick: a falling sine with a click; snare: tone under high-passed noise; clap: bursts of band-passed noise; hats: six square waves after the TR-808, high-passed, with noise; toms: falling sines; rim: a short, high knock), deterministic so renders repeat exactly. A pad with a sample plays it instead, mono, tuned by resampling; a Decay under 100% shortens it with a fade. Samples are decoded once, off the audio thread, at the engine's rate and kept while the program runs, so the audio thread never frees one.

---

## 7. Timeline

- **Painting:** one GPUI `canvas`. In paint order: lanes (selected lane tinted with `accent` at 7%), shading after the arrangement end, grid lines (bars in `border`, beats at 55%, the grid step at 30%, and a finer layer between at 13% where it stays at least 5 px apart, so scrolling has texture), clips, ruler. Only visible ticks and clips are drawn. The playhead is painted over the arrangement by the workspace, so playback does not redraw the arrangement.
- **Clips:** 6 px radius (`theme::RADIUS`); clips never overlap: one dropped, duplicated or resized over others clears the space under it (a covered clip goes, an overlapped one is cut back or starts later, one it sits inside is split), live during the drag and in the same undo step; body in the track colour at 38% over `canvas`, 1 px border in the track colour (`text` when the track is selected), 15 px title strip in full track colour with the 11 px name in `on_clip`. MIDI clips show rounded note bars, the track colour lifted 35% towards `text`, scaled to the clip's own pitch range.
- **Shading after the end:** `text` at 3% (dark themes) or 6% (light), so it reads as "outside the song" without muddying light themes.
- **Grid:** 1/16 by default. The magnet icon and the step ("1/16") in the arrangement header open the grid menu: Adaptive (the finest step whose lines are at least 12 px apart, following the zoom), 1 bar, 1/2, 1/4, 1/8, 1/16, 1/32, and **Snap to grid** (Ctrl+4, for every view; Alt inverts it while held). A fixed grid that would crowd is drawn at a multiple but still snaps to its step. The magnet is lit (accent) while the pointer snaps; without snapping it and the step fade and the step reads "1/16 · off".
- **Track headers:** double-click the name (or F2) to rename; Enter keeps, Escape gives up, one undo step. A track out of the mix (muted, or another track is soloed) has its colour bar and name dimmed, here and in the mixer.
- **Live notes** (computer keyboard, and MIDI stamped in its input thread) are stamped when they arrive and play a fixed time later, one device buffer and one 64-frame block, at their own frame inside the buffer. Their timing is kept to the frame instead of moving by up to a buffer with when they happened to arrive.
- **End of the song:** with no loop set, playback that reaches the end of the last clip (whole bars) starts again from the top, sample-accurately.
- **Ruler:** bar numbers spaced at least 36 px apart, tick marks at labelled bars. Clicking places the start marker, snapped to the grid; hold Alt to bypass snapping.
- **Playhead:** a 2 px `record` line under a rounded pointer in the ruler. During playback the view pages forward to keep it visible.
- **Zoom-to-fit:** on open, and on every window resize until the user zooms or scrolls; Ctrl+0 re-enables it.

---

## 8. Interaction

### Implemented

| Input | Action |
| --- | --- |
| Ctrl+P | Command palette |
| Ctrl+K | Keyboard shortcuts guide |
| Ctrl+, | Audio settings: output device, buffer size, sample rate |
| Ctrl+. | Preferences |
| Space | Play from the start marker / stop and return to it (FL and Ableton default) |
| Shift+Space | Continue from where playback stopped (Ableton) |
| Home | Start marker to the beginning |
| Ctrl+R | Record on the armed tracks, or stop: audio tracks take the input, instrument tracks the notes played on them |
| Ctrl+L or the loop button | Loop the time selection, else the selected clips, else the whole song / stop looping; the loop is sample-accurate in the engine, and playback started after its end plays on. The selection is not saved with the project |
| Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y | Undo / redo (a toast names the step) |
| Ctrl+S / Ctrl+Shift+S | Save; Save as. A project not saved yet (and Save as) opens the desktop's save dialog, in `~/Music/Justice/Projects` (or beside the current project); the name typed becomes the folder and the document, `Name/Name.jstc`, and the project's samples are copied along |
| Ctrl+S | Save to the project folder (the built-in demo cannot be saved) |
| Alt+F8 or Ctrl+Alt+B, F6, F9 | Toggle browser, devices, mixer |
| Drag tempo or signature up/down | Change it; Shift for 0.01 BPM steps; one undo step per drag |
| Scroll over tempo or signature | Step it; Shift for fine tempo steps; quick successive scrolls are one undo step |
| Click the ring over `bpm` | Tap tempo: a small panel under it with a pad. Every key of the computer keyboard (without Ctrl or Alt), every note from a MIDI keyboard and every click on the pad is a tap, and plays no note: it sounds the metronome's click instead (the higher one on the first tap of a series), at once, playing or stopped; the pad lights on each tap and shows the tempo, which from the second tap follows the average gap of the last 8 taps (rounded to 0.1 BPM). A pause over 2 s starts a new series; each series is one undo step. Esc, a click outside or the ring closes it |
| Double-click tempo or either signature digit | Type it: the value starts selected, so typing replaces it; Enter (or a click elsewhere) applies it, Escape gives up. Out-of-range values are refused with a notice (the beat note is 1, 2, 4, 8, 16 or 32) |
| Click the time display | Switch bars ↔ minutes:seconds |
| Click M / S | Mute / solo the track (undoable) |
| Drag a knob, fader or pan value up/down | Change it (a volume fader on its own scale, shared with its meter and marks, finest around 0 dB: −6 to +6 dB is a third of its travel; the volume is still saved in dB); Shift for 10× finer control, switchable mid-drag; one undo step per drag. A knob's full range is 200 px of travel; a fader's cap follows the pointer |
| Right-click a knob, fader or selector | Its menu: Learn MIDI (then move a control on a MIDI controller; Esc cancels), Forget MIDI. A bound control shows an accent dot at its top right |
| Scroll over a knob, fader, pan or selector | Step it (2% of the range, Shift 0.2%; one choice for selectors); quick successive scrolls are one undo step |
| Double-click a knob, fader or pan value | Reset it to its default (0 dB for track faders, centre for pan) |
| Click a selector (Wave, Type) | Next choice, wrapping around |
| Click L on the master strip | Toggle the master limiter (look-ahead, −1 dBTP ceiling; it glides on and off) |
| Scroll over the ruler, Ctrl+Scroll, Ctrl+= / Ctrl+- | Zoom horizontally, anchored at the pointer / view centre |
| Ctrl+0 | Zoom to fit |
| Scroll | Scroll through tracks (a horizontal swipe still moves in time) |
| Shift+Scroll | Scroll the timeline horizontally |
| Middle-drag | Pan the timeline |
| Click ruler | Place the start marker (Alt: no snapping) |
| Drag ruler | Move the start marker (time cursor) along the grid; during playback, playback follows it |
| Double-click, then drag (ruler or lanes) | Select a time range, snapped to the grid (Alt: free); a looped selection is drawn in the accent colour |
| Drag an edge of the selection (ruler or lanes) | Resize it; Justice's resize cursor shows over an edge, and a loop follows the new range |
| Double-click the ruler | Clear the selection (and stop looping) |
| Click lane, header, strip; Up / Down | Select a track; the arrangement scrolls to keep it in view |
| Double-click a track header or mixer strip | Open that track's devices |
| Double-click a MIDI clip | Open it in the piano roll |
| Press and drag on an empty part of an instrument lane | Draw a new clip from the grid line at the press to the one past the pointer (at least one step, never over the next clip); one undo step; it opens in the piano roll (or sequencer) on release |
| Double-click an empty lane | Create a one-bar clip at that bar and open it in the piano roll |
| Click a clip, Shift-click | Select it, add it to the selection (or remove it, if not dragged) |
| Drag below the tracks or on an empty part of an audio track; Shift+drag from empty space anywhere | A selection box (a faint fill, a 1 px outline): every clip it touches is selected; with Shift they join the clips selected before the box |
| Drag a clip, its right end | Move the selection in time and across tracks / resize it, on the grid (Alt: free); Shift while moving duplicates |
| M / S with several tracks selected | On one of the selected tracks: sets mute (solo) on all of them to the opposite of that track's, as one undo step; on a track outside the selection, only that track |
| Shift+Up/Down (arrangement), Ctrl+Shift+Left/Right (mixer), Shift+scroll over track names | Move the selected tracks (all Shift-selected ones together) a row; none moves past the first or last row. A wheel notch is one row; a touchpad moves a row per track height. Quick moves (under 0.7 s apart) are one undo step. In the piano roll, Shift+arrows move notes instead |
| Ctrl+D, Delete, Esc | Duplicate the selected clips after themselves, delete them, clear the selection. They act where the last press was: on clips after a press in the arrangement, on notes after one in the piano roll. With no clips selected (a click on a track header deselects clips and notes), Delete and Ctrl+D in the arrangement or mixer delete or duplicate the selected tracks; Ctrl+Shift+D duplicates them from anywhere. Right-click on a clip: Duplicate, Delete, Split here (on the grid where it was clicked), and (audio) Reset volume line |
| Clip edges | A clip's start, from its left edge to 6 px inside (a third of a short clip), trims it: the end stays and the content keeps its place in the song (`arrange::trim_starts`; an audio clip goes no earlier than its file's start; MIDI notes before the new start go, one crossing it is cut there). Its end resizes it, Ctrl+drag stretches. An audio clip has two 7 px handles 20 px below its lane's top, just inside its edges (or where its fades end): dragging one sets the fade in or out (linear, never overlapping the other); the fade is shaded over the body, darker where quieter. Right-click Normalize sets the clip gain so the played part peaks at -0.3 dBFS with its volume line's highest point (within the gain knob's -60..+12 dB) |
| Alt+A (or the wave button right of the tools) | The automation view (`automation.rs`), as Ableton's: each lane dims its clips under a wash of `canvas` and draws one parameter of its track as a line (the track colour towards `text`; the parameter's own value, faint, while it has no points), with a faint fill under it and 8 px points. The track header's volume line becomes a chip naming the parameter (a `record` dot when it has points); it opens a menu of the track's parameters grouped Mixer, the instrument, then each effect. A press on the lane adds a point (on the grid; Alt anywhere) and drags it; a press on a point drags it between its neighbours; a double-click removes it; a lane left without points goes. Values move in a straight line on the control's scale between points and hold before the first and after the last. Knobs with automation carry a `record` dot, show the value at the playhead, and write a point there when turned (during playback, replacing the points they pass). The engine applies automation at each 64-frame block, the same live and in exports |
| Ctrl+Shift+R | The Export sheet (`export.rs`), like Preferences: Format (WAV 24-bit, WAV float, FLAC 24-bit, MP3 320 kbit/s; MP3 is dimmed "needs lame" without `lame` or `ffmpeg`), Range (Song, or Loop when one is set), Tail (None, 1, 2, 5 s), Files (Mix, or Mix + stems). The choices are remembered in `settings.json`. Export (or Enter) closes the sheet and renders on a background thread with its own plug-in helpers, as `justice render` does; a notice says where the files went with the mix's loudness and true peak. Stems are each playing track alone (mute and solo as the mixer has them), with the master volume but not the limiter, in `<name> stems/NN Track.ext` |
| Alt+1, Alt+2, Alt+3 (or the tool buttons at the left of the arrangement header) | The arrangement's tool (`tools.rs`), as FL Studio's. **Pointer**: everything as usual, with the system cursor. **Slice**: a press on a clip cuts it there (on the grid; Alt for anywhere), and dragging up or down cuts the clips of the tracks crossed at the same place, one undo step; the cursor is scissors and a cut line shows where it will cut, in the lane under the pointer. **Mute**: a press mutes or unmutes the clip, and dragging gives every clip crossed the same state, one undo step; the cursor is a crossed speaker. The custom cursors are the tool's icon at 18 px in `text` over a 1 px `canvas` outline, drawn by an overlay over the lanes where the system cursor is hidden. The ruler works as usual with any tool. Presses on empty space with Slice or Mute do nothing |
| Muted clips | A muted clip (`muted` on MIDI and audio clips; the right-click menu's Mute/Unmute acts on the selection) stays in place, under a wash of `canvas` at 62% with a muted outline, and is not played, live or in exports |
| Ctrl+E | Split the selected clips at the playhead (with none selected, the selected track's). The first part keeps the clip; the second is a new clip, selected too: an audio clip's plays on from the same moment of its file with its share of the volume line; a MIDI clip's notes go to the part they start in, and notes that cross the cut end there. One undo step |
| Ctrl+drag a clip's end | Stretch: the content stretches with the clip. An audio clip plays the same part of its file over the new length at the same pitch (×0.25 to ×4, where it stops); a MIDI clip's notes move and lengthen in proportion |
| Minimap (over the arrangement, and over the piano roll) | The whole song (each track a band of its clips) or the clip (its notes by pitch), with the playhead and a box around what is in view, lined up with the timeline under it. Drag the box to scroll; drag either end of it to zoom (the other end stays); press outside it to centre the view there and keep dragging |
| Keys that edit | Act only in the pane of the last press (arrangement, piano roll, sequencer, mixer, browser, devices): after a press in the arrangement the piano roll's keys (arrows, Shift/Ctrl/Alt+arrows, Ctrl+A, Ctrl+U, Ctrl+Shift+L) do nothing, and the other way. Transport, panels, undo and saving work everywhere |
| Clip and note ends | Grab from 6 px inside the end (less on short items, so they can still be moved) to 8 px past it, up to the next item. Over one, the system cursor is hidden and Justice draws its own: a slim bar with an arrow either side, light with a dark outline |
| Audio clip's volume line (in the audio clip editor) | Press on the line: a point there, dragged with the pointer (time between its neighbours, level from silence at the bottom to +6 dB at the top); press on a point: drag it; double-click a point: remove it. One undo step a gesture. Between points the level moves in a straight line; before the first and after the last it holds. The line is faint while flat at 0 dB; the waveform follows it. "Reset volume line" in the clip's menu flattens it |
| Ctrl+Shift+T, "Audio track" under the headers | Add an empty audio track ("Audio 2") at the end, to record on |
| Ctrl+A in the arrangement | Select every clip |
| Ctrl+X, Ctrl+C, Ctrl+V | Cut, copy, paste at the playhead: clips in the arrangement, notes in the piano roll. Clips from one track go to the selected track if it plays such clips, else to their own |
| Drag a track header, or a strip's name in the mixer | Move the track, with those selected with it; returns stay last |
| Ctrl+T, "Add track" under the headers | Add an empty instrument track ("Track 2") at the end: no devices ("No instrument" in the device panel) until one is loaded from the browser, but it takes patterns already |
| Shift+click a track header or mixer strip; Shift+Left/Right in the mixer | Add it to the selected tracks, or take it out (Shift+Left/Right grows the selection by the next strip that way, or shrinks it when that strip is already selected); Delete (or the header menu's Delete) removes them all in one undo step. With several selected, M or S on one of them, and dragging (or scrolling, or double-clicking) the fader of one of them, act on all of them as one undo step: every volume moves by the same number of dB, each within its range |
| Ctrl+Delete | Delete the selected track (also in a track header's right-click menu, with Rename) |
| F7 | Show or hide the piano roll |
| F8 | Show or hide the step sequencer |
| Drag the bottom dock's top edge | Resize the dock |
| Piano roll: click, drag, drag the end, right-click | Draw (and lengthen), move, resize, delete notes; a click selects that note alone, Shift-click adds it (or takes it out), Shift-drag on a note duplicates the selection; Alt: no snapping |
| Piano roll: Delete or Backspace, Ctrl+A | Delete the selected notes, select every note (only while the piano roll is in view) |
| Piano roll: Shift while dragging notes | Duplicate them: the copies move, the originals stay |
| Piano roll: drag on empty grid with notes selected, Ctrl-drag or Shift-drag; Ctrl+Shift-drag | Select the notes in a box instead of the old ones; add them to the selection |
| Piano roll: Up / Down, Left / Right | Transpose the selected notes a semitone; move them a grid step |
| Piano roll: Shift+arrows | The same on the selected notes, or on every note of the clip when none is selected |
| Piano roll: Ctrl+Up / Down | An octave, on the selection or every note |
| Piano roll: Ctrl+D, Ctrl+U | Duplicate the selected notes right after themselves (the block from the first start to the last end, rounded up to the grid); quantize the selection (or every note) to the grid |
| Piano roll: Ctrl+Shift+U, Ctrl+Shift+L | Quantize note lengths to the grid (at least one step); legato: each note lasts until the next starts (chords together, the last keeps its length). The selection, or every note |
| Piano roll: Alt+Up / Down | Velocity of the selection (or every note) ±10, within 1–127; quick steps are one undo step |
| Piano roll: drag a velocity stem | Set the velocity of that note, or of the selection it belongs to |
| Ctrl+M | Play the selected track from the computer keyboard, or stop (a "KEYS" chip in the top bar shows range and velocity) |
| (MIDI keyboard) | Every connected MIDI keyboard plays the selected track, with velocity and the sustain pedal |
| Keyboard on: \ Z X C V B N M , . / A S F G H K L | White keys from C to the E above / the black keys between them (the key left of Z is `\` or `<` by layout) |
| Keyboard on: Q W E R T Y U I O P / 2 3 5 6 7 9 0 | The same an octave up: white keys / black keys |
| Keyboard on: - / =, [ / ] | Octave down / up, velocity down / up (steps of 20) |
| Drag a floating panel's title / corner | Move / resize it |
| Ctrl+Q | Quit |

Playback goes through the live engine, which drives the playhead through telemetry; without an audio device it runs silently on the UI clock. Changing the tempo during playback keeps the playhead, and the loop, on the same beats.

### Planned

- **Faders:** -inf at the bottom of the travel (now -60 dB), and typed values after a double-click on the readout.
- **Parameters:** a hover tooltip with the full name and value, and MIDI Learn.
- **Typed values:** a double-click on a control's number opens a field over it; the text is read the way the control writes it ("-6", "1.2k", "25L", "C3", "off"). A number without a unit takes the one on screen when that is in range. A double-click on the control itself resets it.
- **Icon buttons** have a tooltip with what they do and their shortcut (`widgets::tip`).
- **One axis:** a strip's name, pan knob, a single send's knob, fader cap, value and M/S share the strip's middle. The dB marks left of the fader (6, 0, 12, 24, 36, 48; fewer when short) hold for the fader and the meter, whose wells are as long as the cap's travel.
- **Sends on a strip:** one stands in the middle; several alternate left and right, each 16 px lower than the last (`sends.rs`). On a strip too short for them all they scroll, on every strip together, and the fader keeps its room.
- **Faders line up:** every mixer strip, the returns and the master included, keeps the room the longest effect list and the sends need.
- **Editing (M4):** B draw tool, Delete, Ctrl+D linked duplicate, Alt+D unique duplicate.
- **Vertical zoom (M4):** Alt+Scroll; lane height becomes adjustable.

### States

Every interactive widget defines rest, hover (+8% `text` over the surface, or `control`), pressed (+16%), selected or latched (accent tint or fill with an `accent` border) and disabled (`text_disabled`, no pointer). Draggable values (knobs, faders, pan, tempo, signature) keep the standard cursor. Focus rings (1 px `accent`) arrive with keyboard focus traversal inside panels.

---

## 9. GPUI implementation rules

- **Pair `.rounded()` with `.overflow_hidden()`** on panels, clips and meters; GPUI does not clip children to rounded corners.
- **Follow `docs/gpui.md`.** It sets the frame budget (3 ms of UI-thread time at 3440 × 1440, measured at 144 Hz) and the rules that keep frames within it.
- **Every region is a cached view.** The top bar, clock, arrangement, browser, devices panel and mixer each re-render only when their props change. The workspace draws only the chrome and the playhead.
- **High-frequency views are painted, not composed.** Timeline, piano roll, waveforms and meters use a `canvas` with quads, SVG sprites and text, with viewport culling. Repeated controls (knobs, faders) are one painted element each. Curves are SVG (static, or generated and quantised like the knob arc), never paths. Small fixed sets (track headers, strip frames, device cards) are `div`s.
- **What is an SVG and what GPUI draws.** The rule is the shape, not the place:
  - **SVG** (a file in `assets/icons/`, drawn with `svg()` as a mask in a theme colour) for every *fixed drawn shape* that is not a rectangle: icons and glyphs (toolbar, transport, panel frames, tabs, menus, device markers), and curves of a fixed form, such as the knob arc (generated and quantised, `controls.rs`). An SVG carries no colour, text or size that means anything: the theme colours it, the caller sizes it.
  - **GPUI directly** (`div`s, or quads and text in a `canvas`) for everything made of rectangles, everything sized by content or by a value, and all text: surfaces, borders and hairlines, grids, rulers, clips, notes, piano keys, meters, faders and fader caps, selection boxes, the playhead, highlights; and every label or number in the theme's UI or monospace font.
  - **Never:** text baked into an SVG; colours that matter inside an SVG; raster images for interface parts; an SVG stretched to a value (a meter, a fader, a clip); GPUI paths for curves.
- **Painting and hit-testing share geometry.** `timeline::Timeline` maps ticks to pixels for both; the canvas records its bounds during prepaint for mouse handling.
- **One key context per zone.** The workspace registers actions in the `Workspace` context and the palette in `CommandCenter`, whose bindings (Space, arrows, Enter, Esc) win while it is open; the timeline, piano roll and mixer get their own contexts and focus handles as they gain editing shortcuts, so keys never collide.
- **View state is not project state.** Selection, zoom, scroll and playhead live in the view and are not undoable; project edits are commands.
