# Changelog

All notable changes to Justice are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Reverse an audio clip from its right-click menu: it plays backwards in the same place and as long, its fades and volume line where they were. With several selected, each turns around where it is; choosing it again turns them back. The file is not changed; a reversed clip shows ◂ before its name. A reversed clip that follows the tempo keeps the speed it starts with through tempo changes inside it.
- Follow, in the top bar: while it is on, the cursor stays in the middle of the arrangement during playback and the song slides under it. Off, the view stays where you put it. Scrolling by hand stops it until you play again.
- The count-in can count seconds (3, 5 or 10) instead of bars: right-click Record.
- Templates: keep a song with Save as template… and start others from it with New from template, in the app menu.
- A plug-in effect with a sidechain input can listen to another track: choose it under Sidechain on its card.
- The piano roll's strip under the notes shows pitch bend, the mod wheel, sustain, expression or any other controller of the clip, chosen at its left, in place of the velocities. Click to add a point, drag to move it, double-click to remove it.
- Paint mode in the piano roll (Alt+4, or its button): drag over empty grid to lay notes, one per grid step.
- Scale fold in the piano roll: with a scale chosen in the top bar, Fold shows only its rows.
- Glue (Ctrl+J) joins audio clips of one track too: they are recorded, as they sound with their fades, crossfades, gain and stretch, into one new clip. The track's effects, volume, pan and sends go on working on it; muted clips and gaps stay silent. Undo brings the clips back.
- Drum steps have a chance, repeats and a nudge. Tabs beside the bars under the drum grid switch them from velocity to how likely each step of the chosen pad plays, how many even hits it plays in its step, or how early or late it plays; draw across the bars to set them. The steps show what the open tab is about: their percent, their hits, or their place off the grid.
- Each instrument track can choose the MIDI keyboard and the channel that play it, in the Channel panel. Such a track also plays while it is armed and not selected, so two keyboards play, and record, two tracks at once.
- Each audio track has its own input, in the Channel panel: a pair of the audio input's channels, one of them, or none. Several tracks record at once, each its own file, and start together to the sample. A track that never chose follows the input in Settings.
- The pitch wheel, the mod wheel, expression, volume and the other controllers of a MIDI keyboard play the selected track's instrument, plug-ins included, and are recorded into its clips with the notes. The synth, the sampler and the piano bend by two semitones; the mod wheel is vibrato on the synth and the sampler.
- Freeze a track from its right-click menu: it plays a recording of itself and its plug-ins are unloaded, while its volume, pan, sends and their automation go on working. Unfreeze brings everything back. After an undo or a tempo change it is recorded again by itself.
- Bounce a track, or the clips selected on one, to a new audio track; what it was made from is muted.
- Automation follows clips: moving, duplicating or pasting a clip takes the automation under it along, and what is around both places keeps its values. On another track its volume, pan and sends go. A right-click on the automation button turns it off.
- A count-in before recording: right-click the record button for one or two bars. The metronome clicks, on or off, and the position counts down in red while the song waits. A note struck just before the first beat lands on it; what you play earlier is heard and not recorded. With a punch range, the one or two bars before it play with clicks over them, and clicks alone stand in for what the song lacks there.
- MIDI files: "Import MIDI file…" in the app menu adds a file's parts to the song at the playhead, each on an instrument track of its own (drums on the drum machine), with their names, velocities, lengths, pitch bend and controllers, as one undo step. A .mid file also drags in from the browser or the file manager. Its tempo and time signatures come along into a song that has no clips yet. "Export song as MIDI…", and "Export clip as MIDI…" in a MIDI clip's right-click menu, write the notes as they sound, with swing, repeats and nudges.
- Group tracks: Ctrl+G, or a track's right-click menu, puts the selected tracks into a group they play through on their way to the master, with its own effects, sends, volume, mute and solo. Groups go into groups. In the arrangement a group stands above its members, which are set in under it; its arrow folds them away, and its lane sums up their clips. In the mixer a group's strip follows its members, and a chip at every strip's foot says where it plays and changes it; a track dragged onto a group joins it, dragged out it leaves.
- The master takes effects: a click on its strip selects it, and the Devices panel shows its chain, ahead of its volume and the limiter. The limiter's ceiling can be set (-12 to 0 dB) and automated.
- A "+" under the effects on every mixer strip adds one there. In a mixer too short for the list, one line over the fader shows the effect, or how many there are, and the "+".
- Automation lanes open under their track, as many as you want, and no longer over its clips, which stay in sight and in use. The curve button on a track's header opens and closes them; each lane has a list to choose its parameter and a ×, which closes it and leaves its automation playing. The point you press shows its value in its unit. Returns have lanes too, and the master has one. Alt+A opens the lanes of every track that has automation, or closes them all.
- Volume and pan are two small knobs on a track's header, in place of the numbers.
- A Tempo button left of the ruler opens the tempo lane, with the tempo at the playhead beside it.
- One Settings window (Ctrl+, or Ctrl+.) in place of the Audio, Preferences and Plug-in Manager sheets, which opened over each other: a list of pages on its left (Audio, MIDI, Look, Editing, Files & backups, Plug-ins, Keys, Language). The new MIDI page lists the keyboards connected, says why MIDI couldn't start, and turns the computer keyboard on or off; Keys lists every shortcut.
- Roll and Fill Steps open beside the notes or steps they change, no longer over them, so the editor stays in sight and in use. × keeps the change, as Done does; Esc undoes it.
- The top bar says what is on: "Takes" beside Loop while each pass of the loop records a take, and the first note and velocity ("C4 · 100") beside the computer keyboard. Their room is always kept, so the bar does not move.
- A clip's right-click menu loops it ("Loop this clip", or "Loop selected clips"), and the loop command in the ruler's and the loop button's menus says what it will loop: the selected time, the selected clips or the whole song.
- The audio clip panel zooms: Ctrl+Scroll around the pointer, down to the samples themselves, drawn as a smooth line; Scroll or a drag with the middle button moves along, and Show whole file goes back. A stereo file shows its two channels apart.
- The save panel's preview shows the project's name once, instead of the folder and the file of the same name in it.
- The arrangement's ruler numbers the beats when there is room (1, 1.2, 1.3, 1.4), so the middle of a bar is easy to find; zoomed out, it counts bars as before.
- The monitor button of an audio track shows only while the track is armed (or while monitoring is always on), before M, S and ●, which now stand at the same place on every track.
- A double-click renames a track only on the name itself, not in the empty room beside it.
- The help bar follows a click: when a button changes what it does, its text changes at once, not on the next move of the pointer.
- A piano button in the top bar, beside the metronome, plays the selected track from the computer keyboard (Ctrl+M). It is always there, so the bar no longer changes shape when it goes on.
- Esc drops a time range at once, also while clips are selected or the song loops (the loop stays).
- Fill Steps in the drum editor: a panel with two knobs sets a pad's row at once, heard and seen as you turn them. Every (Keep, or 1 to 32 steps) and Start make a kick on every beat (4 from 1), hats between them (4 from 3) or a snare on 2 and 4 (8 from 5); on Keep the second knob shifts the row's own steps round. Click another pad's name to go on with its row; each row is one undo step, Esc puts it back. Open it with the new Fill button, Fill Steps… in a pad's menu (in place of the three Fill every… entries) or the palette.
- The browser, the arrangement and the dock are separate panels with rounded corners and small gaps between them, so the parts of the window are told apart at a glance. Drag the gap over the dock to resize it.
- The logo at the start has no title bar where Hyprland's hyprbars plugin gives windows one; the installer adds the rule, for Lua configs and hyprland.conf alike.
- A getting-started guide (docs/guide.md) for people new to music software: a first sound, a beat, a bass, recording, arranging, mixing, tempo changes, saving and exporting.
- The dock keeps one height for Devices and the editors, so switching between them moves nothing; the piano roll's black-key rows are clearly darker; a project that is not there any more is said to be missing instead of offered a repair.
- The piano roll offers New Clip for an instrument track without clips: an empty two-bar clip at the start marker's bar, opened at once.
- Sidechain: a compressor can be turned down by another track, such as the kick under a bass. Choose the track under Sidechain on the Compressor card; a muted track works too, as a silent trigger. Playback and export sound the same, with plug-in latency lined up.
- Tempo and time signature changes along the song: a tempo lane under the ruler (the Time menu or the palette) shows the tempo as a line with a handle at each change and the signatures on their bar lines. Double-click to add a change, drag to move it or set its tempo, type its value, Delete to remove it, each one undo step. The top bar shows and edits the tempo and signature at the playhead. The grid, the ruler, snapping, the metronome, recording, export and the plug-ins follow every change; audio clips that follow the tempo keep their beats across one. A song without changes is saved exactly as before.
- The drum editor (F8) replaces the step sequencer and the Drums card's knobs: every pad is a row with its play button, name, sound, mute, solo, level and steps. Click a name to see that pad's velocities as bars to draw, and its tune, decay, pan and choke group. Steps can be 1/16, 1/32 or 1/8 triplets, a pattern 1, 2 or 4 bars long or doubled with one click. Right-click a pad to fill, shift or clear its row, or to rename, duplicate or delete it; "+ Pad" adds up to 16. Kit loads a folder of drum samples onto the pads by their names.
- Drum pads have pan, mute, solo and choke groups (the new kit's hats choke each other), and a MIDI clip can swing its 1/16 or 1/8 off-steps by up to 75%, heard the same in playback and exports. Older projects sound exactly as before.
- Clip editors (piano roll, sequencer, audio clip) open at 60% of the window the first time, then keep the height you give them. Ctrl+Shift+F, or the button with two arrows in the dock's title bar, makes the editor fill the arrangement up to its ruler, and the same again brings it back; Devices and the Mixer keep their own heights meanwhile.
- The browser lists plug-ins as one flat list per tab, starred first, then built-in, then by name, with a maker or format tag and an always-visible +. A double-click, the + or Enter puts an instrument on a new track and an effect on the selected track; only a drag onto a track replaces an instrument. The Group by Type/Maker switch is gone, but the search still finds type and maker words. A new session opens every section.
- A new EQ: a large graph in Devices with a coloured dot per band over the live spectrum, and one row of values for the band picked, instead of 17 knobs. Drag a dot for frequency and gain, scroll on it (or Alt+drag) for its width, double-click it to switch the band off or on, double-click empty space to add a band. The Channel panel has the same EQ, small. Existing projects sound the same.
- The Devices dock can be made taller, and remembers it.
- Track headers show a level meter.
- The ruler has three strips. Click the markers' lane to add a song marker. Drag the bar numbers to select a range, or click them to select a bar. The lower strip places the start marker and shows the loop's brace. The selected range is outlined in the accent colour and has a × that clears it. Selecting a track or clip drops it instead of leaving it dimmed; a loop that is on stays, shown by its brace. Each strip has its own cursor and help text.
- Justice can be translated: Preferences has a Language list at its foot (searched by name when there are many), and languages are `.po` files that can be added without building Justice (`docs/translating.md`).
- Song markers: named places such as Intro, Verse and Drop, flags in the arrangement's ruler. Alt+M adds one (named "Marker 1"… and ready for typing), Alt+Right and Alt+Left go to the next and previous one; drag a flag to move it, double-click it to select its section, right-click it to rename, colour, loop or delete it. Insert, Delete and Duplicate Time carry them along.
- Arranging by sections: select a time range (double-click on the ruler and drag), then Ctrl+D repeats it after itself on every track, Delete removes it and closes the gap, and a right-click on the ruler also inserts empty time. Clips are cut at the edges; automation and the punch range move along.
- Undo History…: the steps by name, newest first; a click goes to one, undoing or redoing step by step.
- An audio clip's right-click menu has "Slice at hits", which cuts it at every hit, and "Slice to Sampler", which makes a track with a key for each hit and the notes that play them in time.
- A track's instrument can be removed: the ✕ on its card, or "Remove instrument" in the track's right-click menu. Clips and effects stay.
- Takes on the track: recording over a clip stacks the recordings under it, with the playing one lit. Click a take to play it, drag across it to play only that stretch, split the clip to choose one for each piece, right-click to delete a take or all those not playing. The arrow and number beside the track's name fold them.
- Recording over part of a clip, or several, keeps the audio that was there as takes; the clip is cut at the ends of what was recorded.
- Takes can go on being added to a clip after a tempo change stretched it: each take has its own stretch, and all stay on their beats.
- "All plug-ins…" in the browser opens a panel with every installed plug-in, to search, star and add. The browser lists only Justice's own devices and the plug-ins starred or loaded last; its search still finds them all.
- Choose the knobs on a plug-in's card: move a control in its editor and the card offers it; right-click a knob to take it off. Kept for that plug-in in every project.
- Your own synth presets: "Save preset…" in the device's preset menu, which lists them after the built-in ones.
- The Channel panel has the track's sends, pan, mute, solo and fader with its meter, so one track can be mixed without the Mixer.
- A bar at the window's foot says what the control under the pointer is, what it does and how to use it.
- Tooltips on mute, solo, arm, input monitoring and the limiter.
- Audio follows a tempo change: recordings stretch to stay on their beats, at the same pitch; other audio keeps its speed and its length in seconds. "Follow tempo" in the clip editor chooses for each clip.
- Export warns before it starts when the song may not fit in the free memory.
- The time shows hundredths of a second, and its display is as wide as its text.
- Mixer sends alternate left and right, each a little lower; with many returns they scroll and the fader stays usable.
- The sound coming in is drawn in the red band while recording, red where it clips.
- Sampler: "Make clip" writes a clip that plays the slices in order, in the sample's own time.
- Effects can be dragged into another order in the Channel panel.
- dB marks beside every mixer fader, one scale for the fader and its meter; pan, sends and fader stand in the middle of the strip.
- A project reopens as you left it: loop, zoom, selected track, open panels and the clip in each editor (kept in `cache/view.json`).
- The Export sheet has a name and a folder. An export of the same name is kept, and the new one numbered, unless you choose Replace.
- A new effect is scrolled into view in the Devices strip and outlined for a moment.
- The top bar shows the project's name, with a dot while it has unsaved changes.
- The sequencer opens the selected drum track's pattern by itself when none is open.
- Triplet and dotted steps in the grid menus.
- A track's header names its sound (the preset, instrument or plug-in), and its volume can be dragged, scrolled or typed there.
- Browser search: Enter or Down goes to the first result; Enter then adds it.
- Double-click the number of a knob, fader or strip to type its value ("-6", "1.2k", "25L", "off"); a double-click on the control itself still resets it. The number under a fader can be dragged.
- Icon buttons say what they do, with their shortcut, when the pointer rests on them.
- The plug-in manager lists the files that could not be loaded and why (a Windows plug-in needs a bridge such as yabridge), and a scan says how many there are.
- Quantize says how many notes it merged.
- "Add effect" opens a list with a search field: recently added effects first, then built-in and installed ones by type. Type part of a name, type or maker; the arrows and Enter pick.
- Cut, copy and paste (Ctrl+X, Ctrl+C, Ctrl+V) for clips and for notes, at the playhead; a stopped playhead moves on, so pasting again adds the next copy after it. In text fields they use the desktop's clipboard.
- Tracks are moved by dragging their header, or their name in the mixer.
- Track colours: the header's right-click menu. A new track gets a colour its neighbours don't have.
- Empty audio tracks: "Audio track" beside "Add track" under the headers, Ctrl+Shift+T, and the command palette.
- Ctrl+A in the arrangement selects every clip. A plain drag below the tracks or on an empty part of an audio track draws a selection box; Shift still draws one anywhere and adds to the selection.
- The browser lists Filter, Saturation and Chorus, and "+ Add effect" lists the installed plug-in effects.
- Instrument tracks can be armed (●) too: record then keeps what you play on a MIDI keyboard or the computer keyboard, where you heard it. Notes played over a clip join it, the rest get a clip of their own, and over a loop each pass adds to the last. Arming an instrument track selects it, so the keyboards play it.

- Recording: arm audio tracks and press record; the input goes into a new clip on each, named after its track and placed where you heard it. Measure latency, in Audio settings, plays a few chirps through your interface to learn its round trip. Run it again if you measured with an earlier build.

- Punch and takes: PUNCH keeps only a range of the recording, with a bar of pre-roll. Recording over a loop makes a take of each pass, and the newest whole one plays; recording over a clip adds a take to it.

- Comping: the clip editor shows a clip's takes in lanes. Click a lane to play that take, or drag over it to play it for a range; the joins crossfade.

- Piano roll: Slice and Mute tools, as in the arrangement (Alt+2, Alt+3).

- The Sampler shows where it is in its sample while it plays, with the part already played darker; with slices, only within the slice that plays.

- Text fields have a caret: the arrow keys and clicks move through the text.

- Shift+click on a bottom panel's × closes all of them.

- Channel panel: a tab beside Browser shows the selected track's EQ and effects, as Logic's inspector. The EQ is a curve with a handle per band: drag one for frequency and gain, scroll for a bell's width, double-click for 0 dB. The track's live spectrum moves behind it.

- The EQ has eight bands: a low cut, a low shelf, four bells, a high shelf and a high cut. Existing projects sound the same.

- In the Channel panel, the effects below the EQ open on their knobs, and can be added, switched off, moved and removed.

- Master automation: in the automation view the master has its own lane after the last track, for its volume and its limiter (the chip picks which); a right-click on the master fader offers "Show automation". It plays live and in exports alike, and the master's volume now glides in exports as it does live.

- Automation curves: Shift and a drag up or down between two points bends the line between them (slow then fast, or fast then slow); Shift and a double-click makes it straight again. Live playback and export follow the curve; projects without curves are saved as before.

- The master meter shows its RMS level (400 ms) as a line across the meter, under the peaks.

- VST2 shell libraries (one file holding several plug-ins, as some vendors ship them): each plug-in inside is listed in the browser and loads on its own.

- Plug-ins follow the song: they are told the tempo, time signature, whether it is playing, the song position and the loop (CLAP transport event, VST3 process context, VST2 `audioMasterGetTime`), so tempo-synced LFOs, delays and arpeggiators lock to the project, in live playback and exports alike.

- Plug-in parameters can be automated and undone: turning one on its device card or in the plug-in's own window is one undo step (or writes its lane while one is shown), the automation menu lists each plug-in's parameters by device, and a right-click on a card parameter opens its lane. Playback is sample-accurate in CLAP and VST3 (VST2 at block starts); live playback and export match.

- Return tracks and sends: Add return (at the foot of the arrangement) makes a return track for shared effects; returns stay in view there at half height, and beside the master in the mixer; every mixer strip gets a send knob per return (A, B, C…), and the device panel a Sends card. Sends are post-fader by default; a click on the letter makes one pre-fader. Send levels can be automated; live playback and export match.

- An app icon (`packaging/justice.svg`), installed by `make install` for launchers and the window.

- Plug-in manager (Settings → Plug-ins…): every plug-in with its maker, format, version, path, status and where the project uses it. Turn plug-ins or whole formats off, prefer a format when a plug-in is installed in several (VST3 first by default), block a plug-in that crashed (never loaded or scanned again), add scan folders per format, and rescan one plug-in or all. A library that crashes the scan no longer loses the whole list: the rest are found and the crashed ones are offered for blocking.

- Three built-in effects: Filter (low-, band- or high-pass with resonance), Saturation (warm, anti-aliased drive) and Chorus (stereo width). All can be automated.
- Alt+R opens Roll for the selected notes in the piano roll.
- Ctrl+. opens Preferences, next to Ctrl+, for Audio settings.
- Esc in the Roll panel cancels the roll (Done or a click outside keeps it).
- Preferences → "Automatic backups kept": how many automatic backups each project keeps (1, 3, 5, 10 or 20; 3 by default).

- `justice repair --relink FOLDER…` looks for missing samples by file name in those folders.
- After a crash, plug-ins wait until the recovery banner is answered ("Open backup", "Without plug-ins" or "Not now"), so a plug-in that crashed Justice while loading cannot stop you choosing to open without it.

- Sampler slicing: the Slice chip cuts the sample at its hits (with a sensitivity knob) or into equal parts, and plays slice after slice on the keys from C4 up. Markers can be dragged on the waveform, and a double-click adds or removes one.
- Sampler key range: Low and High knobs set the notes that play the sample.

- `justice repair <project>`: reads a damaged project as far as it goes and lists what was left out, its plug-ins and its missing samples; `--remove-plugins [NAME…]` and `--drop-missing-samples` fix them. The result is saved as "<name> (repaired)" beside the original, which is never changed.
- A project that cannot be opened (from Recent or Open, or when Justice starts on it) offers Repair instead of only an error, then opens the repaired copy.

- Backups are compressed (`.jstc.gz`), several times smaller; older `.jstc` backups still open and restore.

- Backups… in the settings menu: a project's backups, newest first, with how they differ from the project now (tracks added or gone, length). Open one as unsaved changes, or Restore it as the project (the current version is backed up first).

- Mixer: select several strips with Shift-click, or Shift+Left/Right to grow or shrink the selection. M, S and the volume fader of one of them then act on all of them, as one undo step (each volume moves by the same number of dB). Moving tracks in the mixer is now Ctrl+Shift+Left/Right.

- Piano roll: notes partly on top of each other (same pitch, overlapping) show their outlines faintly through each other, and a note placed exactly on another (same pitch, start and length) replaces it.
- Piano roll: hold Ctrl while moving or resizing a note (or while dragging one you just drew) to snap it to half the grid step, e.g. 1/32 at a 1/16 grid.

- Justice's own save panel for Save as… and a project's first save: it asks for a name (or every `{input.…}` of your template), shows the folder with Change…, and previews the saved name, warning when it already exists.
- Preferences → Save folder: where new projects are saved by default (Change… or Reset to the projects folder).
- Preferences → Project name: a template for the suggested name, e.g. "{input.name} - {project.scale} - {project.bpm}BPM" gives "keep it - Bm - 108BPM"; also {project.date} and {project.name}, with a live example.

- Piano roll: Ctrl+D (or Duplicate in the Notes menu) with no note selected duplicates every note of the clip, after the last one.
- Tap tempo: each tap sounds the metronome's click (the higher one starts a series), playing or stopped.

- Automatic backups of projects never saved: each session keeps one backup (rewritten as you work, at the Auto-backup interval, and once more when you leave without saving), and the newest 3 sessions keep theirs. They are under Recent projects → Unsaved sessions, and after a crash the next start offers to open them.

- Piano roll: Roll… in the Notes menu (or "Roll Selected Notes…" in the palette) splits the selected notes into fast repeats. A small panel with a Repeats knob (×1 to ×32, drag or scroll) re-splits as you turn it, shows what each repeat is ("1/32 each"); Reset puts the notes back, Done or Esc closes it, and the whole roll is one undo step.
- Quitting (Ctrl+Q or the window's close button) with unsaved changes asks first: Save and quit, Quit without saving, or Cancel. A project never saved offers Save as…, which quits once it is saved.
- Save as onto the name of a project that exists asks whether to replace it; its current version is kept in its backups folder.

- The Sampler is in the instrument browser (under Samplers). Loaded on its own it is empty, ready for a sample to be dropped on it.
- Preferences: "Double-click on a sample" chooses what a double-click (or Enter) on a sample in the browser does: an audio clip at the playhead (as before) or a new track whose sampler plays it.
- Tap tempo: the small ring over "bpm" opens a tap panel. Tap any key of the computer keyboard, a key of a MIDI keyboard or the pad in time with the music; the pad lights on each tap and the tempo follows from the second tap (one undo step per series). Esc or a click outside closes it.
- New project (Ctrl+N, or in the settings menu): starts Justice on an empty project, asking first about unsaved changes.
- The settings menu's recent projects are in a "Recent projects" submenu that opens on hover; long names and folders are cut short so every row lines up.
- The Audio and Preferences sheets have a close button (×) in their title bar.

- Audio clips have a Pitch and a Stretch knob in the clip editor, and Gain is a knob too. Pitch moves the clip in semitones without changing its timing; Stretch plays the same part of the file slower or faster at the same pitch. Ctrl+drag a clip's end in the arrangement to stretch it (MIDI clips' notes spread out with it).
- With several tracks selected, M or S on one of them mutes or solos them all (one undo step).
- Move tracks up and down: Shift+Up/Down in the arrangement (Ctrl+Shift+Left/Right in the mixer), or Shift+scroll over the track names; the Shift-selected tracks move together, and quick moves undo as one step.
- Piano roll: Ctrl+D places the copies right after the selected notes (rounded up to the grid), not in the next bar.
- Piano roll: Shift-click a note adds it to the selection (again: takes it out), and a Shift-drag box on empty grid adds its notes; Shift-dragging a note still duplicates the selection.
- Duplicate track (Ctrl+D after clicking a track's name, Ctrl+Shift+D from anywhere, or the track header's right-click menu): copies the selected tracks, each just below itself, with clips, devices (plug-ins with their current sound), automation and mixer settings, named "Bass 2" and so on; one undo step.
- Audio clips in the arrangement: drag a clip's start to trim it (the audio keeps its place in the song; MIDI clips too), drag the small handles under an audio clip's title to fade it in or out (shaded on the clip), and Normalize from its right-click menu (peaks at -0.3 dB).
- Automation: the automation view (the button in the arrangement header, or Alt+A) draws a parameter over each track's clips; a chip under the track's name picks which (volume, pan, the instrument's or an effect's settings). Press to add a point, drag one to move it, double-click to remove it. A knob with automation shows its value at the playhead and a red dot, and turning it writes a point there (during playback, as the song plays). Right-click a knob for Show and Clear automation. Plays the same live and in exports.
- Export from the app (Ctrl+Shift+R, or Export… in the settings menu): WAV 24-bit, WAV 32-bit float, FLAC or MP3 (through lame or ffmpeg), the whole song or the loop, with a tail of 0 to 5 s, and optionally one file per track (stems) that add up to the mix. Files go to the project's `renders` folder; the notice gives the loudness and true peak.
- `justice render --format wav|wav32|flac|mp3` (or from the output's extension).
- Arrangement tools, as in FL Studio: Pointer, Slice and Mute, in the arrangement header or with Alt+1, Alt+2, Alt+3. Slice and Mute have their own cursors (scissors, a crossed speaker); the slice tool shows where it will cut and can cut several tracks in one drag.
- Clips can be muted: greyed out and silent. Use the mute tool, or Mute in a clip's right-click menu.
- Split clips at the playhead with Ctrl+E, or where you right-click with "Split here".
- Minimaps over the arrangement and the piano roll: the whole song or clip at a glance; drag the box to scroll, its ends to zoom.
- An audio clip editor, like Ableton's clip view: double-click an audio clip to see its whole file large in the "Audio Clip" tab. Drag the markers to choose the part that plays, set the clip's gain, and shape its volume line there.

### Changed

- An audio clip's fade handles show only while the pointer is over the clip: small faint rings, solid on the one you point at or drag.
- The pointer over the playhead's head is an open hand, closed while you drag it.
- A marker's name field is as wide as the name, not a fixed wide box.
- Waveforms keep their true shape and get finer as you zoom in, also in files over 90 seconds: zoomed in, each column is read from the samples it spans, never a flat block, and its edges fall between pixels so the outline is smooth. A stereo sound on one side keeps its size when you zoom in. The file is kept in memory once, shared with playback.
- Slicing at transients listens to both channels of a stereo file, not to their mix: a hit on one side is found. New slices of a stereo file can fall a little differently than before; slices already made stay where they are.
- The arrangement's tools and grid have a row of their own across its top, above the overview; a filled editor and the dock's largest height leave room for it and a whole track.
- The browser's section headings are quiet small capitals with their count; "All plug-ins ›" and "+ Link folder" are now a quiet "All ›" and "+ Folder" at the heading's right.
- Clips have a solid title strip in their track's colour with the name in a dark or light ink that reads on it, over a body of the colour at 30%; notes and waveforms stay in the full colour. Selected clips keep their ring, muted ones stay grey and hatched.
- Track headers are calmer: the name, the instrument smaller below it, and M, S and arm centred in one row. Volume and pan show on hover and on the selected track (still dragged, scrolled or typed in, and in the header's menu); an automated volume always shows. The selected header is a rounded, lighter card.
- Mixer strips are cards: a rounded surface a shade above the dock, a little apart, the selected one tinted, with a short bar of the track's colour at the top.
- The piano roll's keyboard is shaped like a piano, in the theme's greys instead of bright white, with each C named.
- The piano roll's bar, beat and step lines are three clear strengths, in the notes and the velocity lane alike.
- Piano roll notes are rounded, brighter when louder, with a darker edge where they start and their name in the interface's font.
- The piano roll's velocity lane shows thin bars on guides at 64 and 127.
- The piano roll's tools and grid sit beside the editor instead of in the dock's header, its overview strip is gone, and a middle-drag moves its view.
- The top bar reads left to right without boxes: Stop, a filled Play and a red Record, the position large with the other format beside it, Loop, Punch and the metronome as toggles, the tempo, metre and key; the panel buttons in two groups and a quiet CPU load at the right edge.
- Waveforms are one solid shape, mirrored, with no lighter loudness layer and no line along the middle, in clips, the audio editor and the browser. The slice tool's cursor over a clip is only the dashed cut line, and the tools' cursors are their buttons' pictures.
- The drum editor uses a tall dock for larger rows and steps instead of a large empty velocity lane, and the beat numbers stand over their steps.
- A new clip is two bars wherever it is made (a double-click in a lane, New Clip, New Pattern), shorter only where the next clip begins.
- Loop Recording shows: a small mark on the loop button while each pass of the loop records a take, and a right-click on the loop button turns it on or off ("A take each pass").
- No lines between the arrangement, the browser, the dock and the help bar: each region is one surface step from the next, and device cards lose their border. Every theme, built in or from a file, keeps those steps visible.
- The browser is quieter: plug-ins are plain names (no "built-in" tag on each), the + shows on the row you point at, headings are a name and a count, the filter is one segmented control, folders lose their icons for thin nesting lines, and samples show their length and a small grey waveform instead of a bright block.
- The mixer's faders are one track holding the meters, the level a line with a small handle, the marks 6, 0, 6, 12, 24, 48 and ∞ beside it and the level in dB above; it takes all the height the strip has left, and the strip has M S ● under it. A red line holds each meter's peak for a few seconds before it falls. The Channel panel uses the same fader.
- Knobs are a thin ring with a short tick inside it, without the raised cap.
- The Channel panel's title says what the track plays; "+ Add" sits on the effects heading, and an effect's move and remove buttons show on the row you point at. A track without an EQ shows a small "+ Add an EQ" slot.
- The browser builds only the rows in view: a folder of 2 000 samples scrolls as smoothly as a short one.
- With a knob's automation lane shown, turning the knob while the song plays records the movement, also when the lane is still empty.
- Calmer clips in the arrangement: a faint body in the track's colour with a thin border and the name on it, instead of a solid title band; notes and waveforms are drawn in the full colour.
- A MIDI clip's preview shows its notes as short bars placed by pitch over the clip's height, so its melody can be read.
- A muted clip is grey, hatched, with a dashed outline and "· muted" after its name, instead of a faded wash.
- The arrangement's grid is calmer: bar lines clear, beats faint, finer lines only when there is room for them, every other 4-bar phrase lightly shaded, and no grid under the last track. Snapping is unchanged.
- Track headers: the name in semibold, M, S and arm in one row at the top right (an audio track's input monitor as a headphones button beside them), and volume and pan on one line.
- The arrangement's tools (Select, Split, Mute, Automation) are one segmented control of 16 px icons that say what they do, beside Snap with its step and menu arrow.
- The ruler's bar numbers are larger, every 4th one in the text colour so phrases stand out.
- The drum editor keeps its steps at least 14 px wide: with 4 bars of 1/32 they scroll sideways (Shift+wheel or a trackpad), with their ruler and velocity lane, and follow the playhead a page at a time while playing.
- The synth's wave is chosen from buttons with the waves' shapes; the square one follows the pulse width. A number typed over a control sets exactly that value.
- The synth's envelopes and filter are graphs with dots to drag, in place of ten knobs. Their values are under them, to drag, type, automate or map to a controller.
- Device cards are as tall as the dock: the sampler's waveform and the knobs use the room that was empty under them.
- Justice has a logo: the whole name, alone on the desktop, while it starts, its J in the top bar, and a new app icon.
- The synth filter's type is three buttons in the filter's own section, and PW is dimmed while the wave has no pulse.
- The bar at the window's foot shows what is selected on the left, and on the right the name of the control under the pointer with its gestures as keys (Drag, Double-click, Shift).
- Steps in the drum editor are dots that grow with their velocity, and empty steps small marks, in place of grey blocks.
- Knobs have a visible ring showing their whole travel, a raised cap and a line pointer, instead of a dot on a cap the colour of the card; the mixer's pan and send knobs too.
- Punch In/Out in the transport is an icon button like Loop and the metronome, instead of the word PUNCH, and stays in narrower windows.
- The browser no longer keeps two lines of instructions under Instruments and Effects; the help bar says them when you point at the browser.
- Text is easier to read: three text sizes instead of fifteen, greys that reach a readable contrast in every theme, clip and marker names dark or light by the colour under them, and values all in one face and size. Grid lines closer than 8 px are left out, and bar lines stand out more.
- Piano roll: a drag on empty grid always draws a note, also with notes selected; Shift- or Ctrl-drag selects by box.
- Piano roll: dragging while drawing a note sets its length, instead of moving it.
- The list of effects to add starts with its categories closed; the recent ones stay shown, and typing still searches everything.
- When the chosen audio output is not connected, playback stops and Justice says so and stays silent. It no longer moves to the system output.
- The loop button and Ctrl+L without a time range loop the selected clips, or else the whole song.
- Reverb, Delay and Chorus start fully wet on a return track.
- Projects open with every track disarmed, so a microphone is never monitored by surprise.
- A folded device is a narrow strip with its name turned to read upwards.
- Effects in the Channel panel move with up and down arrows.
- Notes can be placed past a clip's end, where they are dimmed and do not play; the clip no longer grows on its own, and lengthening it takes them in.
- Sampler slices start on C4, where the computer keyboard does.
- The Roll panel can be moved by its title.
- Bottom panels are at least as high as the step sequencer needs.
- The time box shows minutes and seconds only.
- The template's example in Preferences is always the same one, not made from the open project.
- Piano roll selection: clicking a note of a larger selection selects it alone (when it is not dragged); Shift-drag on empty grid now replaces the selection like a plain box, and Ctrl+Shift-drag adds to it.
- "Add track" (Ctrl+T) adds an empty instrument track, with no devices, instead of a Subtractive synth; patterns can be drawn on it before an instrument is loaded.
- Projects keep fewer backups: the newest 5 from saving (was 20) and the newest 3 automatic ones (was 10). Older ones are removed at the next save or automatic backup.
- Waveforms are drawn like FL Studio's: filled in a light tint of the clip colour with a brighter loudness core, on a linear scale, more detailed when zoomed in, and as the actual wave at the deepest zoom. Browser thumbnails show each sample's real shape.
- The volume line is no longer drawn or edited on the arrangement's clips; it lives in the audio clip editor.

### Fixed

- Closing Justice or opening another song while recording keeps the take: the recording ends, joins the song, and then Justice asks about saving.
- LSP's VST3 plug-ins crashed when a saved song was opened or exported.
- On an audio device at another sample rate than the song's, trimmed and cut audio clips started at the wrong place in their file. Exports were right.
- A click on one of several selected clips selects it alone, as with notes, so Delete after splitting a clip removes only the piece clicked.
- An audio clip that follows the tempo played at the wrong pitch after a tempo change inside it (exports were right).
- VST2 plug-ins that come in a folder named .vst, as LSP's do on Arch, are found.
- Stretched and pitched audio clips were silent after opening a song, or after changing the audio device, until the first edit. They play now as soon as they are ready.
- A recording no longer gets a short silence, and everything after it late, when the audio input delivers a moment late.
- The sustain pedal holds only notes on the tracks its own MIDI channel plays, so a keyboard split over two tracks keeps them apart.
- Stems add up to the mix again in songs with returns: a return's stem was silent, and what the tracks send to it was in no file. It now holds all that is sent to it.
- The slice and mute tools' cursors no longer stay over a question, menu or floating panel that opens above the lanes.
- Adding Drums no longer puts an empty pattern clip on the new track: the drum editor shows the track with its "New Pattern" button.
- A selected track's instrument, volume and pan stay readable on its colour wash, and the top bar's "Key" is no longer drawn in the grey of something unavailable.
- In a light theme, waveforms are drawn darker than their clip instead of lighter, so they show, on muted clips too.
- Preferences, Audio, Export, the plug-in manager and the other sheets scroll to their very end, and are never taller than a small window.
- In another language, the command palette also finds commands by their English names; units, export formats and plug-in statuses are translated; and longer texts no longer push the browser's Samples button out of view.
- The Audio track button's tooltip no longer covers the new track's arm button; the help bar shows it.
- The browser's Instruments section starts open in every session; the groups inside it and the other sections stay as they were left.
- The crash banner names the project's folder too when it differs from the song's name.
- Arming a track lets go of the selected clips, so Delete does not remove the take just recorded; and Delete after a MIDI take into a clip that was there no longer removes that clip with its older notes.
- A time range started a few pixels beside a bar line starts on the bar, also where the 1/16 lines show.
- Delete after a MIDI recording no longer deletes the track: the recorded clip is selected, as after an audio recording, and arming a track only selects it for the keyboards: Delete and Ctrl+D leave it alone until its name is clicked. Deleting a track says so.
- A click on a ruler while recording moves the start marker and no longer ends the recording. Delete and Ctrl+D pressed for a time range as a recording ends no longer remove or copy the recording.
- A time range and the start marker snap to the grid lines that show, bars first, so a range picked with the whole song in view starts on its bar.
- A time range left behind is drawn faintly and no longer catches presses near its edges; Escape clears it.
- Pasting right after using a menu works, and says where to click when it cannot.
- A click in a VST3 editor such as Vital's preset arrow no longer waits, at random, up to several seconds before the plug-in sees it.
- The piano roll no longer slides sideways when the clip shown is clicked again after notes drawn past its end grew it.
- Loops imported before loops followed the tempo: a tempo change says which clips are loops, and Loops Follow the Tempo (palette, audio clip menu) makes them follow, on the bars, in one undo step.
- The Undo History names where each step acted: the bars of a time edit, the track of a one-track edit or parameter.
- After a crash, the backup is offered also when the project's folder holds other songs, and always for the song that was open.
- Undoing a deleted track selects it again; a selected time range stands out more over the tracks.
- Undoing a duplicated track selects the track it was made from, not the next one; pressing a fader, pan or send in the Mixer selects that strip. Delete can no longer remove another track than the one last touched.
- Ctrl+D and Delete still act on the selection after a press in the top bar.
- A drag on an empty part of a return track selects clips by box, as on audio tracks and below the tracks; the help bar names Shift+drag for a box anywhere.
- After Ctrl+D on clips the arrangement scrolls just enough to show the copies.
- The "Justice closed unexpectedly" banner no longer lets a click through to the clips under it.
- Loops dropped in or added from the browser follow the tempo: a whole number of bars at the project's tempo, or a tempo in the name with a length to match (stretched to the project's on import). A tempo change says how many audio clips keep their speed.
- The audio clip editor shows the clip's fades, each with a handle to drag.
- Automation is easier to find: "Show automation" is in a track's and a clip's right-click menus, and the help bar says what the toolbar's button does. A right-click beside the clips opens the track's menu.
- Track colours have names (Blue, Teal, Olive…) instead of "Colour 1" to "Colour 6", no two alike.
- The master limiter's -1 dBTP ceiling holds on other meters too: peaks between samples were read up to 0.4 dB too low, so an export said -1.0 dBTP and measured -0.8.
- The Samples browser has one short line under its list instead of an 8-line paragraph cut off at the panel's foot; the help bar over a sample says the rest.
- MIDI Learn outlines the control it waits for in the accent colour, on knobs, faders, selectors, sends and pan alike, until it is learned or cancelled.
- The Channel panel's EQ curve labels its grid (100, 1k, 10k, ±12 dB) and tags each band's handle (LC, L, 1, 2, M, 3, H, HC), so Bell 1 can be told from Mid before grabbing it.
- The Channel panel keeps an effect added there folded (name, on/off and a chevron), so its knobs no longer push the sends and fader out of view; a click opens them.
- Pointing at the step sequencer's steps says in the help bar what they do: click, drag across, and scroll for velocity.
- The step sequencer counts 6/8, 9/8 and 12/8 in dotted quarters: its shading and beat labels group six steps, not two.
- The tail of an exported loop is its own sound dying away, not the start of the bars after the loop.
- An empty clip opens in the piano roll where the track's other notes are, or low for a bass, instead of always at C4. The help bar says how to draw, resize and select notes.
- Removing an instrument keeps the name of a track that has clips.
- The step sequencer shades every other beat clearly, following the time signature, so the beats show at a glance.
- The browser's help bar says what its hint does (double-click loads, + adds a new track), and after + the highlighted row is the instrument just added.
- A song's first return comes with a fully wet Reverb, so a send is heard at once; later returns start empty.
- A send dragged up from "off" starts at about -24 dB and reaches -6 dB within 40 px, finest around 0 dB; saved send levels are unchanged. As on faders, a double-click on its value types it.
- Export's Tail defaults to "Until silence" (up to 10 s), so reverbs and delays ring out instead of being cut at the last bar; None, 1, 2 and 5 s stay, and a choice is remembered.
- A track header without an instrument says "No sound", which fits beside the volume, instead of a cut "No instrum…".
- A song with a Sampler that has no sample yet could not be saved ("instrument parameter sample = 60 is out of range"). A save that fails now says so for 20 seconds instead of 3.
- Undo of a plug-in card turn works after a preset load in Vital's window. Its value came back from the plug-in rounded (1e-8 off) and was taken for a turn in the window, an empty undo step over the card's; a change smaller than a millionth of the parameter's range is now no turn. Separately, Vital tells a preset in two parts, so changes read within 2 s of a preset belong to it: a card turn between the parts, which the second part may overwrite, keeps no step.
- A click or scroll beside an open dialog no longer reaches the song behind it.
- Tooltips are short: the control's name and its shortcut; the help bar keeps the whole sentence. Buttons already labelled with their name and without a shortcut show none.
- A plug-in card that shows some of its parameters says where to find the rest: "Turn a knob in its window to add it."
- "All plug-ins…" leaves out Starred and Recent when every group is open below them, and is as tall as its rows (up to its usual size), keeping that height while open.
- Mixer sends that do not fit a short strip are no longer cut through: only whole knobs show, and a "▾ 2" mark says how many are below and scrolls to them.
- The Channel panel's sends are readable: a row each with the return's name, the level and pre/post at the panel's text size.
- Volume faders are finer around 0 dB (−6 to +6 dB is a third of the travel), their marks have minus signs and "6" and "0" stand apart; the Channel panel's fader takes the free height. Saved volumes are unchanged.
- Two takes meeting where a clip was cut cross over instead of dipping.
- A VST3 plug-in's card follows a preset loaded in its window (Vital), within about a second.
- The "+ Add effect" list fits the rows a search leaves, its search field staying where it is, and gets its height back when the search is cleared.
- A plug-in's card with every knob taken off offers its first parameters again.
- Mixer strips with five returns or more show how many effects they have ("3 fx", beside the pan knob) without taking height from the fader.
- At narrow widths (down to 800 px) the top bar no longer cuts off its right end: spacing, the CPU meter and the least needed buttons give way first, and the transport stays whole.
- An undo, redo or edit that takes away the clip open in the piano roll, step sequencer or audio clip editor (or its track) closes that editor and brings back the tab shown before, instead of leaving it open and empty; an editor follows its clip moved to another track.
- The unsaved-changes question for a new project offers "Start without saving" and "Save and start new", not "Open".
- Stretched audio keeps its attacks on time: they could land up to 40 ms early or 20 ms late, the more the further it was stretched.
- A scroll that began on a knob turned every knob it passed: the wheel stays with the first one until it rests.
- A plug-in's card shows its whole note and its "+" button in a low dock, and a knob's full name and value in the bar below.
- Loading a preset in a plug-in's window no longer makes one undo step per parameter, and Ctrl+Z after it no longer turns single knobs of the new preset. Linked controls moving together are one step.
- An audio clip cut in two plays on over the cut without a short dip.
- Scrolling the Channel panel, the devices or the mixer no longer turns the controls that pass under the pointer.
- In a song with automation, the mixer and the devices were drawn again on every frame.
- An edit that changes the sound under the playhead (a new tempo, a stretched file now ready) fades over instead of clicking.
- A comp of takes from several recordings no longer loses the sound of some of them when it is stretched or pitched.
- Moving the pointer over the mixer, or dragging a fader, costs one strip, not all of them.
- In the Channel panel, the knob groups of an effect are on rows of their own with a line between them; the dividers stood at a different place in each row.
- A take is placed in the song even when the audio output is unplugged or changed while recording; it stayed only as a file.
- The master's fader lines up with the tracks' after the mixer is resized while scrolled sideways.
- Putting an automation point and dragging it on is one undo step.
- Clipping is a clear red in every theme.
- Automation lines are smooth.
- Soloing or muting while stopped no longer lets the silenced audio tracks through for a moment when playback starts.
- Notes and keys are named after the project's key: Eb and not D# in C minor.
- Replacing an export with stems removes the stems of tracks that are gone; files of your own in that folder stay.
- Plug-in manager rows no longer overlap when a plug-in is in use.
- Menus are as wide as their longest line, and tooltips no longer lie over them.
- A double-click on a plug-in in the Channel panel opens its window, and plug-in cards no longer spend knobs on bypass and display settings.
- A quick sweep over the step sequencer no longer skips steps.
- Automation menus say which return a send goes to ("Send A: Reverb").
- A recorded clip is named after its track, not after a take that may not be the one playing.
- Adding a synth while the Sequencer tab is open shows the synth's devices.
- `justice info … | head` no longer ends in an error.
- Track colours are told apart in themes whose hues are nearly the same.
- Recorded notes no longer land one device buffer late.
- A click in the browser no longer replaces the track's instrument: it picks the row, and a double-click, Enter or a drag loads it.
- Hints, shortcuts and other small text are easier to read, and long names end in "…" instead of in the middle of a letter.
- Mixer faders line up: every strip keeps the same room for sends and effects, so equal volumes are at the same height.
- The Roll panel no longer undoes edits made while it is open: it closes on them. Enter presses Done.
- An empty project shows "Add track" in the track list.
- Drawing a clip leftwards from the press works, instead of leaving a stray short clip.
- A click below the tracks clears the clip selection.
- The master's loudness shows a dash as soon as the sound has died away, not numbers like -1431.
- FLAC export could write a huge file that no player opens, when a loud hit followed near silence. Every FLAC file is now decoded and compared with the audio before the export counts as done.
- Playing with audio clips in view made the window slow to draw, the more so the wider it was: every column of a waveform was sorted again for each frame. A waveform is now sorted as one.

- Exports let a moment of sound through at full level when a volume lane starts far below the fader.

- The metronome's on/off setting is kept across restarts.

- Save as on a project named by the template no longer applies the template again.

- Recording is shown in a true red in every theme.

- After duplicating a track with notes the project could not be saved ("duplicate note id"), and its automatic backups would not open. Copied notes get their own ids now, and such backups open again.

- `make install` no longer claims Justice is the default app for `.jstc` projects when setting it failed (a missing config folder); it creates the folder first.

- The Sampler plays a sample exactly as recorded at its root note (the band-limited reader no longer dulls the top of the band when nothing is pitched), and in Equal slice mode moving Start or End cuts the slices again.

- The shortcuts sheet lists each group once (the Arrangement heading appeared three times).

- Notes played on the computer keyboard or a MIDI keyboard keep their timing: each starts a fixed time after the key (one audio buffer and 1.3 ms) instead of anywhere up to a buffer late.

- Dropping a long audio file (a song) into the arrangement no longer freezes the window for a second: it is decoded in the background, with a "Reading…" notice.

- The shortcuts sheet (Ctrl+K) no longer overlaps long key lists with their descriptions or runs text off its right edge: descriptions wrap, keys wrap within their column, and a key too long for it ends in "…".

- Turning (or automating) the EQ's bands, the compressor's threshold and ratio, delay feedback, reverb size and damping, or an instrument's level no longer steps or zippers: they glide over about 5 ms like volume and pan.

- The Sampler and drum pads sound clean far from a sample's own pitch: a band-limited (windowed-sinc) reader replaces linear interpolation. A pitched tone's spurious energy drops from -35 dB to -100 dB, and pitching up no longer aliases (-3 dB of alias before, -92 dB now).

- Piano roll: Ctrl+D (or a move, Roll, octave shift…) at the end of a clip followed right away by another put notes past the clip's end, and the project could no longer be saved ("note extends beyond clip").

- A project with an empty track (from Add track) could not be saved ("instrument track has no instrument"), so the save failed and the work stayed unsaved.
- Save as onto an existing project's name failed instead of saving.

- A sample's preview sounds as it does on a track. Previews skipped the master limiter, so a float file louder than full scale (some drum kits' kicks peak at +15 dB) reached the sound card clipped and about 9 dB too loud; they now go through a limiter of their own, at the level of a centred track at 0 dB, master volume included (with the limiter off, a preview and the same sample in the arrangement are the same signal).
- The Sampler plays stereo samples in stereo; it mixed them to mono.
- Plug-in tracks sometimes stayed silent for a note, or a note never stopped: when a plug-in answered a block late, the notes sent with the next block were thrown away. They now wait and play with the block after, at its start.
- Plug-in instruments used far more of the audio time than they needed: each was asked for audio again at every note of any track, and Justice waited for them one after another. Each now gets one request per 64-frame block, and all of them work at the same time. With six plug-ins the CPU meter went from 59% to 22%. Plug-in instruments now play one block (1.3 ms at 48 kHz) late, which the delay compensation makes up, so they stay in time with the rest and exports are unchanged.
- Audio clips lost their waveforms after a new project was first saved (Ctrl+S or Save as): the copied samples' waveforms were never loaded under their new names. A sample file that is missing is now looked for again on the next change.
- Keys pressed in a plug-in's window no longer played notes in Justice: XWayland sends each new press as a release and a press at the same moment, which Justice took for an auto-repeat. A press now repeats only a key already held.
- The piano roll's keys (arrows, Ctrl+A, quantize, velocity) acted on its notes after a press in the arrangement. Keys that edit now act only in the pane of the last press.
- Dragging from just past a clip's or note's end drew a new one instead of lengthening it: ends now grab from a little inside to 8 px past them.
- Dragging a sample from the browser kept its preview playing.
- Plug-ins whose editor draws on a surface inside their window (Vital) got no keys at all: Justice's own listener on that surface stopped them before they reached the plug-in.
- Typing in a plug-in's window (a preset search) also played notes or deleted the selected track or clip in Justice.
- Ctrl+D and Delete on clips picked in the arrangement acted on notes still selected in the piano roll.
- A clip dropped over part of an audio clip deleted the rest of that audio clip; the part after it now stays, playing the same part of the file.
- Ctrl+S on a project started without `justice new` now asks where to save it instead of refusing.
- Shift-drag on empty piano roll grid drew and duplicated a note instead of selecting.
- Clicking a track header after selecting a clip, then pressing Delete, deleted the clip instead of the track.

### Added

- Open project… (Ctrl+O) and the recent projects in the settings menu at the top left; with unsaved changes Justice asks first (save and open, open without saving, cancel).
- Preferences (settings menu): the browser's entry size and the auto-backup interval moved there from the menu.
- Audio clip volume line: a line over each audio clip's waveform; press on it to add a point and drag it, double-click a point to remove it, so the same audio can rise, fade or sit at different levels in different places. The waveform follows the line, and a clip cut in two keeps its part of the line.
- Right-click on a clip: Duplicate, Delete, and Reset volume line for audio clips.
- A sample's preview stops on a press outside the browser, or Esc.
- Test builds keep line tables only: about a fifth of the disk space per build.
- Save as (Ctrl+Shift+S, also Ctrl+S the first time): the desktop's save dialog picks the name and the place; the name becomes the project's folder and file (`Song/Song.jstc`), in `~/Music/Justice/Projects` by default, and its samples come along.
- Scrolling over the ruler zooms the arrangement and the piano roll, no Ctrl needed.
- Plug-ins run in helper processes: one that crashes silences only its device, which offers Reload; Justice and the project stay open.
- Plug-in latency compensation for CLAP, VST3 and VST2: the other tracks and the metronome wait for the slowest plug-in, and exports line up with the grid.
- Auto-backup every 1, 2, 5, 10 or 30 minutes (or off), and crash recovery: after an unexpected exit, the next start offers the newest backup.
- Loudness meters on the master strip: short-term and integrated LUFS, true peak and the limiter's gain reduction. `justice render` prints loudness and true peak.
- The master limiter looks 1.5 ms ahead, links both channels, adapts its release, and keeps true peaks under −1 dBTP instead of clipping softly.
- Faders, pans, mute, the master level, delay and reverb mix, compressor makeup and the synth's cutoff glide instead of jumping. Audio clips fade at cut edges and when playback stops, loops or jumps inside them. A repeated or stolen synth voice carries on instead of restarting from silence.
- Piano roll: with notes selected, a drag on empty grid selects the notes in its box instead of the old ones; Ctrl+Shift-click and Ctrl+Shift-drag add to the selection.
- Arrow keys move through the browser after a click in it; Right plays the sample it is on, Enter loads a plug-in or adds a sample.
- Shift+drag from empty space in the arrangement draws a box that selects the clips it touches.
- Shift+arrows in the piano roll move every note when none is selected.
- The browser's entry size (Small, Medium, Large) is chosen in Preferences.
- A project scale, picked in the top bar ("A min"); the piano roll lights its notes' rows and marks its keys.
- Press and drag on an empty part of an instrument lane to draw a new clip of that length.
- Shift+click track headers to select several tracks; Delete removes them together.
- `make install` makes Justice the default app for `.jstc` project files.
- Tempo and time signature can be typed: double-click the value.
- A settings button at the top bar's left opens audio settings, the keyboard shortcuts and all commands.
- The Sampler plays a region of its sample: drag Start and End on its waveform (or turn their knobs); a double-click gives back the whole file.
- The browser shows a small waveform of each sample. A click selects a sample and plays it, another click plays it again from the start, a double-click adds it as an audio track at the playhead.
- Cargo workspace with `core`, `dsp`, `engine`, `project`, `audio`, `midi`, `ui`, `app` and `testkit` crates.
- Project model with validation, IDs, musical time and a demo project.
- Subtractive synth DSP: polyBLEP oscillators, ADSR envelope, TPT state-variable filter.
- Polyphonic voice allocation, sample-accurate event scheduling and offline rendering.
- 24-bit WAV export.
- `.jstc` project format with atomic saves, backups and schema versioning.
- `justice new`, `justice info` and `justice render` CLI commands.
- Read-only GPUI shell (`justice ui`) with a transport bar, track list and arrangement overview.
- Workspace layout from `DESIGN.md`: transport bar, browser, track headers with a custom-painted timeline (grid, note previews, playhead), a dock with an Ableton-style device chain and a mixer, and a status bar.
- Playback (Space / Shift+Space), start marker on the ruler, zoom, zoom-to-fit, scroll and middle-drag pan.
- Live audio: a lock-free real-time engine on the default output device (CPAL: PipeWire natively where it runs, so the audio callback runs in PipeWire's real-time thread; ALSA otherwise, with the audio thread made real-time through rtkit on hardware devices). Playback is heard, the playhead follows the audio, and every edit, knobs included, is heard at once without cutting sounding notes. Output is sample-identical to `justice render`. Without a device, playback runs silently on the UI clock and says why.
- Time selection and loop: double-click and drag on the timeline selects a range (snapped, Alt for free), Ctrl+L or the loop button loops it, sample-accurately; drag either edge to resize it (column-resize cursor over an edge); double-click the ruler to clear it. The selection is not saved with the project.
- The time cursor (start marker) can be dragged along the ruler.
- Double-clicking a track header, lane or mixer strip opens that track's devices.
- Piano roll (F7, or double-click a MIDI clip): draw, move, resize and delete notes, edit velocity in a velocity lane, select with Shift-click or Ctrl+A, delete with right-click or Delete; snapping to the grid (Alt for free), one undo step per gesture, heard at once while playing.
- Arrangement editing: add tracks (Ctrl+T, or "Add track" under the headers), delete them (Ctrl+Delete); double-click an empty lane to create a clip and edit it; click, Shift-click, move (across tracks too), resize, duplicate (Shift-drag, Ctrl+D) and delete clips. Every gesture is one undo step.
- Piano roll: arrow keys transpose (Shift: an octave) and move the selected notes, Ctrl+D duplicates them into the next bar, Ctrl+U quantizes; drawing or moving notes past the clip's end grows the clip; with notes selected, a click on empty grid only deselects; taller rows, pitch names on notes and neutral piano keys.
- An unplugged output device: Justice now switches back to it on its own when it is plugged in again (it stayed on the default before), and the audio settings show what is really playing (the default "until the card is back") and call the missing device by its name, not its id; an open sheet updates as devices come and go.
- Notes held on the computer keyboard keep sounding and lit when a shortcut is pressed meanwhile (Ctrl+T while holding a chord). The piano roll's preview (clicking its keys, drawing or moving notes) is silent during playback.
- Drum machine: a new Drums instrument with eight built-in, synthesized sounds (kick, snare, clap, closed and open hat, two toms, rim), each pad with Level, Tune and Decay, and any pad can play a WAV or FLAC sample instead. Exports include it.
- Step grid: a drum track's clips open as a grid of pads by sixteenths: click or sweep to set steps, scroll for velocity, press a pad to hear it; the current step lights during playback.
- Drag and drop from the browser: plug-ins onto tracks (or below them for a new track); samples onto the timeline (an audio clip where dropped, on an audio track), onto the track headers (a sampler track), or onto drum pads.
- Effects: EQ, Compressor, Delay and Reverb in each track's device chain, in stereo before the mixer. Add them from the `+ Effect` slot or the browser (click, or drag onto a track or the chain); switch them off, move them and remove them from their title bar or switch them from the mixer strip. Their tails ring on after stopping. Every change is undoable and every knob is MIDI-learnable.
- Piano: a built-in instrument modelled on struck strings (stretched partials, a detuned unison, velocity-dependent brightness, hammer thump, dampers), with Tone, Decay, Release and Gain.
- Any device card can be folded to a narrow strip from its chevron.
- MIDI keyboards and controllers: every connected one plays the selected track (velocity, sustain pedal), including ones plugged in while Justice runs; `justice midi` lists them. MIDI Learn: right-click a knob, fader or selector, choose Learn MIDI and move a control on the controller; bindings are saved with the project, undoable, and marked with a dot.
- The step sequencer is a panel of its own (F8, with a top-bar button), separate from the piano roll: a drum clip opens there and a melody in the piano roll, each with its own clip, so both can be edited at once. A floating piano roll keeps its Notes and Grid menus in its title bar, and each editor's header names its clip's track.
- Piano roll: a Notes menu (wrench icon) in the header with every note command and its shortcut; Legato (Ctrl+Shift+L), Quantize lengths (Ctrl+Shift+U) and velocity ±10 (Alt+Up / Down) for the selection or every note.
- Audio tracks and clips: they play their WAV or FLAC file, live and in exports, and show its waveform.
- Sampler: a new instrument playing one sample by note, with Root, Tune, Gain, Attack and Release, and the sample's waveform in Devices (drop another sample on it to swap).
- Dropped samples are copied into the project's `samples/` folder, so projects stay self-contained. `justice render` and `justice play` read them from there.

- The sample library: `<music folder>/Justice/Samples`, created by `make install` with the drum machine's sounds as a starter kit. `justice samples` prints where it is; `justice kit <folder>` writes the kit.
- `make install` / `make uninstall`: the binary in ~/.local/bin, a desktop entry, and on Hyprland (Lua config) a focus integration that keeps the pointer visible and the touchpad working while Justice has focus, so playing notes from the keyboard no longer hides or freezes the mouse.
- Grid menu in the arrangement and piano roll headers: Adaptive or a fixed 1 bar to 1/32 (1/16 by default in the arrangement), and Snap to grid (Ctrl+4; Alt inverts). A fainter layer of lines between the grid lines; the grid also runs under the velocity lane.
- Piano roll: Alt+Scroll zooms the rows; a clip opens with room after its end to draw into; notes are less rounded.
- Clips never overlap: dropping, duplicating or resizing a clip over others cuts, removes or splits them, live while dragging and in the same undo step. A clip grown from the piano roll stops at the next clip.
- Rename tracks: double-click the name or F2.
- Metronome (top bar button, Ctrl+Shift+M): a click on each beat, higher on the downbeat; live playback only, never in renders.
- Playback with no loop starts again from the top when it reaches the end of the song.
- Tracks out of the mix because another track is soloed have their colour bar dimmed, as muted ones do.
- Mixer: a small pan knob per strip (left in the accent, right in amber), wider strips with ellipsized names, a proper 0 dB mark on faders.
- The Devices tab has a fixed height.
- The browser lists plug-ins, not presets, with a search field and All / Plug-ins / Samples filters; samples are found under ~/Music (or $JUSTICE_SAMPLES). Presets are picked from a menu in the device header.
- The top bar shows time in seconds by default.
- Synth presets (Deep Bass, Sub, Acid, Soft Pad, Glass Keys, Pluck, two leads, Air); tracks with automatic names take the preset's name.
- Drawing a note and dragging moves it, keeping its length (drag its right end afterwards to resize); a drawn note is no longer left selected, so the next click draws again. Transposing notes with the arrow keys scrolls them into view.
- Stopping playback scrolls the arrangement back to the start marker when following playback had scrolled it away.
- Softer shapes: one radius scale (4, 6 and 9 px) for notes, chips, buttons, clips, cards and floating panels; velocity stems end in a round head (filled when selected); the playhead is a cursor with a rounded pointer on the ruler, in the arrangement and the piano roll.
- Each bottom dock tab keeps its own height: going back from the piano roll to the device chain no longer leaves it oversized.
- Track colours follow the track: adding a track no longer recolours the ones below it.
- A clip plays only the notes inside its length; a note crossing its end stops there.
- Piano roll: hold Shift while dragging notes to duplicate them (one undo step); Shift-click on a selected note deselects it only if it is not dragged.
- Pressed notes light up in the piano roll: their keys in the track colour, their rows across the grid.
- A key held on the computer keyboard sounds as one steady note: auto-repeat used to restart it every 25 ms, an audible click.
- Piano roll box selection: Ctrl-drag on empty grid selects the notes in a box, Shift-drag adds them; selected notes now stand out clearly.
- Editing notes while they play no longer cuts and restarts the notes still sounding (an audible click), and no longer cuts notes held on the computer keyboard.
- The bottom dock can be resized by dragging its top edge.
- Computer keyboard as a MIDI keyboard (Ctrl+M, or the palette): the bottom row from `\` to `.` plays the white keys from C, S to ; the black keys, and an octave up Q to P the white keys, 2 to 0 the black keys; - and = shift the octave, [ and ] the velocity; notes play the selected track's instrument, stopped or playing. A chip in the top bar shows the range and velocity.
- The piano roll is heard as you edit: clicking its keyboard plays a pitch (slide for others), and a note sounds while it is drawn or moved.
- Audio settings (Ctrl+, or the palette): output device, buffer size (64–2048 frames, latency shown) and sample rate, applied at once without stopping playback and remembered per device in `~/.config/justice/audio.json`. A missing chosen device falls back to the default with a notice; a device that goes away while playing moves playback to the default.
- `justice play --loop --every N` loops the arrangement and reports every N seconds, for long stability runs.
- `justice devices` lists the output devices with their rates and buffer ranges.
- Starting playback, looping or reopening the device in the middle of held notes sounds them, as if playback had run through them.
- `justice play [project] [--seconds N]` plays a project through the chosen device without the interface, printing position, peak, load and dropouts.
- The top bar's CPU meter shows the audio thread's load while an engine runs; dropouts are reported.
- Stereo peak meters on every mixer strip and the master, after fader and pan, green to -12 dBFS, yellow to 0, red above, falling at 24 dB/s.
- Undoable edits with gesture coalescing and a modified indicator; Ctrl+Z, Ctrl+Shift+Z, Ctrl+S.
- Command palette (Ctrl+P) in place of menus and a keyboard shortcuts guide (Ctrl+K, as in Omarchy); FL-style panel toggles; panels dock or float inside the window.
- Tempo and time signature editable by drag or scroll; clickable mute and solo; process CPU meter.
- UI theme follows the current Omarchy theme live (`~/.local/state/omarchy/current/theme/colors.toml`), falling back to the built-in "Industrial Dark Studio" palette; override with `JUSTICE_THEME_COLORS=<path>` or `JUSTICE_THEME=builtin`.
- CLI integration tests covering create, info, render and error paths.
- Vision, architecture, roadmap, real-time safety, project format and testing documentation.
- Architecture decision records 0001–0011.
- GPUI usage policy (`docs/gpui.md`): every region of the window is a cached view fed with props, repeated controls are one painted element, curves are SVG; Clippy bans paths and full-window refreshes.
- CI workflow for format, clippy, tests and release build.
- CLAP plug-in hosting (`justice-plugins`, on `clack-host`): instruments and effects from the browser, by click or drag; device cards with the plug-in's editor and its first 8 parameters as knobs; state saved in the project; exports and `justice render` include plug-ins; `justice plugins` lists what is installed. Scanning runs in a child process.
- `justice-test-plugin`: a small CLAP synth the host's tests load.
- VST3 and VST2 plug-in hosting beside CLAP: scanned from `~/.vst3`, `/usr/lib/vst3`, `~/.vst`, `/usr/lib/vst` (and `$VST3_PATH`, `$VST_PATH`), listed in the browser with their format, loaded, saved and exported like CLAP plug-ins, with their editors. A plug-in installed in two formats can run in only one of them at a time, since some (Vital) crash when both copies run in one process; the card says which to use.
- Plug-in editors open floating and centred. On Hyprland, `make install` adds a rule for their window class, `justice-plugin`, so they open inside the area the bar leaves free.
- Justice's keys keep working while a plug-in's window has the keyboard: play/stop, shortcuts and the computer keyboard's notes. The plug-in still gets the keys too.
- Fixed: plug-in instruments in a project just opened were silent until the first edit. The engine received the project before the plug-ins had started.
- Plug-in processing runs with denormals flushed to zero, as other hosts do.
- Tracks can be deleted from a right-click menu on their header (with Rename), or with Delete when no notes or clips are selected. Ctrl+Delete still works. The track in its place is selected afterwards.
- Audio clips play in stereo: both channels of a file reach the mix and its effects. Before, every file was mixed down to mono.
- Files at another sample rate than the engine's are converted with a windowed-sinc filter (32 taps) instead of linear interpolation, which dulled the top end and added aliasing.
- A click on a sample in the browser plays it (a preview over the mix, also while stopped); a second click stops it.
- Dropping a long file decodes it once instead of twice: the engine reuses what was read for the waveform.
- The browser splits plug-ins into Instruments and Effects (also as filter chips), each grouped by type (Synths, EQ, Reverb…) or by maker, your choice. Groups open and close; big ones start closed. VST2 plug-ins now report their type too.
- Sample folders can be linked into the browser ("Link a folder…", or drop a folder on it) and browsed as trees, like a file manager: the library and each linked folder open to their subfolders and files. Linked and open folders are remembered.
- Files can be dropped in from the file manager: on the timeline they become audio clips (several at once line up as stems on their own tracks, one undo step), on the track list sampler tracks, on a drum pad or the Sampler's waveform their sound.
- MP3, OGG Vorbis, M4A/AAC and AIFF files can be loaded, besides WAV and FLAC, up to 10 minutes long (was 60 s), so a whole song can be dropped in.
- A folded device shows its name across the top instead of letter by letter down its side.
- The computer keyboard's lower black keys moved one key left, to A S F G H K L: each now sits above and between its two white keys, since the white keys start at the key left of Z.

### Changed

- The browser's Instruments, Effects and Samples sections fold to their heading with a click; which are folded is remembered.
- Over clip, note and selection ends, Justice draws its own resize cursor (a slim bar with an arrow either side) in place of the system's column-resize cursor.
- A press in Justice's window hides open plug-in windows; **Show editor** on the device brings one back as it was.
- Browser entries all have one height at a size; search results keep their folder on the same line.
- Octave up/down in the piano roll is Ctrl+Up/Down (Shift+arrows now move by a semitone or a grid step).
- New tracks are added at the end of the list.
- A selected clip has a clear white ring and a lit title.
- Waveforms are drawn as smooth filled shapes with more contrast, on a curve that keeps quiet parts visible.
- The piano roll fits the clip to the view every time it opens.
- Plug-in formats, "built-in" tags and counts are no longer coloured; instrument cards lose their INSTRUMENT tag.
- A fresher look: kinds of things have colours (instruments, effects, samples, folders, plug-in formats), the browser has icons, larger rows, coloured counts and format tags; a button whose menu is open is lit; selected tracks and device headers carry the track's colour. The grid button is a magnet. Waveforms show their body (RMS) solid inside faint peaks.
- Every synth knob and selector, track fader and pan, the master fader and the limiter can be edited: drag, scroll, double-click to reset, all undoable.
- Envelope decay and release times are the time to fall 60 dB, as on most synths; before, a 250 ms release rang for 2.7 s. Released voices are freed at -80 dB.
- The synth voice renders in blocks: with 200 tracks, export is about 3× faster (8.5 s of audio in 2.2 s, was 6.2 s) and live playback fits a 256-frame buffer.
- Scrolling over the arrangement moves through tracks; Shift+Scroll moves in time. Selecting a track scrolls it into view.
- The browser lists what can be added (instruments), not the project's tracks.
- The top bar no longer shows the wordmark, the project name or the Commands pill: the name and unsaved mark are the window title, and the palette is Ctrl+P.
- The device chain is always docked; only the browser and mixer float.
- Large projects: the arrangement builds and paints only the rows in view, and long clips only the notes in view. With 200 tracks a frame takes about 4.4 ms, not 5.4 ms (with 3 tracks, 2.8 ms).
- Project snapshots share tracks and notes, so an edit copies only the track it changes.
- The mixer builds only the strips in view: with 200 tracks playing and the mixer open, a frame takes about 3.4 ms, not 6.5 ms.

### Fixed

- Sample and folder rows in a long browser list were squeezed below the chosen entry size; every row now keeps its height.
- The piano roll's faint grid lines drifted off the bars and vanished on light rows, making a broken, dashed pattern.
- A plug-in whose audio processing ran longer than one buffer, as Vital does right after a preset loads, made the system kill Justice (`SIGXCPU`, the real-time CPU limit rtkit requires). The audio thread now drops to normal priority for a second instead, which costs one dropout.
- A freshly opened window drew the arrangement at one zoom while clicks and drops used another, until something else redrew it.
- Mixer strips kept a fixed 92 px fader when the mixer was resized or docked taller: faders and their meters now take the strip's full height, and the drag distance follows. A floating mixer cannot be made shorter than its strips need.
- Build against `libc` 0.2.180+ by forwarding the `xattr` 0.2 API to the maintained 1.x implementation.
- Floating panels jumped while dragged: the drag listened on the root element and missed every pointer move while the cursor was over the panel. Drags now use window-wide listeners.
- Frame cost on large, high-refresh displays: about 8 ms to 3.5 ms of CPU and 6.3 ms to 4.7 ms of GPU per frame at 3440 × 1440.
- Faceted knob arcs: value arcs are antialiased SVG again.
- Changes made from the keyboard (undo, redo) could take seconds to appear: the regions were updated during the frame they had already been drawn from cache.

### Security

- Project validation rejects malformed IDs, out-of-range notes, non-finite parameters and path traversal in audio references.

## [0.1.0] - TBD

First pre-alpha milestone. Not released yet.
