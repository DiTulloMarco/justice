# Getting started with Justice

This guide takes you from nothing to an exported song. You need no experience with music
software. Each part is short; do them in order the first time.

Justice is pre-alpha: things change, and some steps may look a little different.

## 1. Install and start

Justice runs on Linux. Build it from the source folder:

```sh
make install
```

This puts `justice` in `~/.local/bin`, adds Justice to your app launcher, and fills the
sample library (`~/Music/Justice/Samples`) with the drum machine's sounds ("Justice Kit").
Start Justice from the launcher, or type `justice` in a terminal.

The first time, check the sound: press **Ctrl+,** to open **Settings**, and on its
**Audio** page choose your output (speakers or headphones).

## 2. Find your way

The window has a few parts that are always there:

- **The top bar.** Stop, Play, Record and Loop in the middle, then the tempo ("120 bpm"),
  the time signature ("4/4"), the key, and the position in the song. The gear at its left
  opens the menu: new, open, save, templates, import, export, backups and settings.
- **The browser** on the left: instruments, effects and samples to add.
- **The arrangement** in the middle: one row per track, with its clips on a timeline.
  The ruler above it shows the bars.
- **The dock** at the bottom: the editors (Piano roll, Drum editor, Audio clip), Devices
  and the Mixer.
- **The help bar** at the very bottom. Point at anything and it says what that is and
  what you can do with it, such as "[Click] select [Drag] move".

Press **Space** to play from the start marker, and **Space** again to stop.

## 3. Your first sound

1. In the browser, under **Instruments**, double-click **Subtractive**. A new track
   plays this synth.
2. Press **Ctrl+M** to play the selected track from the computer keyboard.
3. **Q W E R T Y U I O P** are the white keys from C, and **2 3 5 6 7 9 0** the black
   ones. The row below plays the octave under it: **\\ Z X C V B N M , .** the white keys
   (C is the key left of Z), **A S F G H K L** the black ones.
4. **-** and **=** move an octave down or up; **[** and **]** play softer or louder.

Press **Ctrl+M** again to give the keyboard back to the shortcuts.

## 4. A beat in the drum editor

1. In the browser, double-click **Drums**. A drum track is added, and the **Drum editor**
   opens in the dock. It says "This drum track has no pattern yet."
2. Click **New Pattern**. An empty two-bar pattern appears on the track.
3. Each row is a pad: kick, snare, hats and so on. Click a step to set it; click again to
   clear it. Hold the button and drag along a row to set several.
4. Press **Space** to hear it. Playback runs along the song, so the pattern plays once. To
   hear it again and again, click the pattern's clip in the arrangement to select it and
   press **Ctrl+L**; **Ctrl+L** again stops looping.
5. Scroll over a set step to make it louder or softer. Click a pad's name to see its
   velocities as bars below the pads, and drag across them to draw.
6. The bar above the pads has **Step** (1/16, 1/32 or 1/8T), **Bars** (1, 2 or 4),
   **Double**, **Fill** and **Swing**.
7. **Fill** sets a whole row in one go. Click the kick's name, then **Fill**: turn
   **Every** to 4 and the kick plays on every beat ("Steps 1, 5, 9, 13"). Without
   closing the panel, click the closed hat's name: Every 4 and **Start** 3 put the hats
   between the kicks. Then the snare: Every 8 from Start 5 puts it on beats 2 and 4.
   Turning a knob back brings the row back; **Done** (or Enter) keeps it, **Esc** puts
   the row back. With Every on **Keep**, the second knob is **Shift** and moves the row's
   own steps round.

Right-click a pad for more: fill, shift or clear its row, rename it, or delete it.

## 5. A bass in the piano roll

1. Add another **Subtractive** track (double-click it in the browser again).
2. With that track selected, the **Piano roll** (**F7**) says "This track has no clip
   yet." Click **New Clip**: an empty two-bar clip is added at the start marker's bar and
   opened.
   You can also double-click an empty spot in a track's row: that makes a two-bar clip
   there too.
3. In the piano roll, click to draw a note; drag while drawing to set its length. Each row
   is a pitch: the keyboard on the left names them.
4. Drag a note to move it, or its right end to make it longer or shorter. **Up** and
   **Down** move the selected notes a semitone.
5. The lane at the bottom shows how hard each note plays: drag a stem to change it.

The track's sound is in **Devices** (**F6**): turn the knobs on the synth's card.

## 6. Recording your voice

1. Press **Ctrl+Shift+T** to add an audio track.
2. Press **Ctrl+,** and choose your microphone as the input on the **Audio** page. Each
   audio track can also choose its own input in the **Channel** panel.
3. On the track's header, press the round arm button (●). The headphones button that
   then shows decides whether you hear yourself through the track: off, automatic (while
   armed) or always.
4. Press **Ctrl+R** to record, and **Ctrl+R** again to stop. The recording becomes a clip.
   Right-click the record button to have one or two bars counted in first.

**Takes:** to sing a part several times, select it on the ruler (part 7), turn the loop on
(**Ctrl+L**), and record. Each pass of the loop becomes a take while **A take each pass**
is checked: right-click the loop button in the top bar to see it. A small red mark on the
loop button shows it is on. The takes show as strips under
the clip. Click a strip to use that take for the section under the pointer, or drag to use
it over a stretch.

**Punch In/Out** (the Punch button in the top bar) keeps only what you record inside the
loop range.

## 7. Arranging

**Clips.** Drag a clip to move it; hold **Shift** while dragging to copy it. Drag its right
end to make it longer. **Ctrl+D** repeats the selected clips right after themselves.
**Delete** removes them.

**Ranges.** Drag across the bar numbers on the ruler to select a time range on every
track. Then:

- **Ctrl+L** loops it while you play.
- **Ctrl+D** repeats it: everything in the range, on every track, right after it.
- **Delete** removes the time, and what comes after moves up.
- **Esc** clears the selection.

Right-click the ruler for the **Time** menu: insert empty time, insert a bar, and the same
commands.

**Markers.** Click in the thin strip at the top of the ruler to add a song marker, and type
its name ("Verse", "Chorus"). **Alt+Right** and **Alt+Left** jump between markers.
Double-click a marker to select its section.

**The start marker.** Click in the lowest strip of the ruler to choose where playback
starts.

## 8. Mixing

**The mixer** (**F9**) has a strip per track: its volume fader, pan, **M** (mute) and
**S** (solo). The same controls are on each track's header.

**Effects.** Select a track and double-click an effect in the browser (**EQ**,
**Compressor**, **Delay**, **Reverb** and more): it joins the track's devices.

**Sends.** A return track shares one effect between many tracks. Click **Add return** at
the foot of the arrangement: the first return comes with a reverb. Each track then has a
small send knob per return in the mixer, and a **Sends** card in its devices. Turn it up to
send some of the track to the reverb.

**Sidechain.** To make the bass duck under the kick, add a **Compressor** to the bass. On
its card, under **Sidechain**, choose the kick's track. The kick now turns the bass down
each time it hits. A muted track works too, as a silent trigger.

**Automation.** Click the curve button on a track's header: a lane opens under the track,
and its clips stay where they are. Choose the parameter in the lane's header. Click to add a
point, drag a point to move it, and double-click a point to remove it. The × closes the lane;
what you drew still plays. **Alt+A** opens the lanes of every track that has automation, or
closes them all.

**Groups.** Select tracks and press **Ctrl+G**: they play through a group track, with its
own effects and fader. **Freeze track**, in a track's right-click menu, plays a recording
of it and unloads its plug-ins; **Unfreeze track** brings them back.

## 9. Tempo and time signature

Drag the tempo in the top bar up or down (**Shift** for fine steps), or double-click it and
type. The time signature works the same way.

**Changes along the song.** Click **Tempo**, left of the ruler. A lane opens
under the ruler:

- Double-click in its upper part to add a tempo change, then type its tempo.
- Double-click in its lower part to add a time signature change at a bar line ("3/4").
- Drag a change to move it, or up and down to set its tempo. **Delete** removes it.

The top bar then shows the tempo and signature where the playhead is.

## 10. Saving and exporting

- **Ctrl+S** saves. The first time, Justice asks for a name and a folder. A project is a
  folder: keep it whole when you move it.
- **Ctrl+Shift+R** opens **Export**: choose the format (WAV, FLAC or MP3), the range (the
  whole song, or the loop), and whether to write each track as a separate file (stems).
- **Import MIDI file…** in the menu (the gear) adds a MIDI file to the song, each of its parts
  on a track of its own; a .mid file can also be dragged in. **Export song as MIDI…** and,
  in a clip's right-click menu, **Export clip as MIDI…** write the notes for other programs.
- Justice keeps backups as you work (see **Settings**, **Files & backups**). **Backups…** in
  the menu (the gear, top left) opens or restores one.
- **Save as template…** in the menu keeps a song to start others from; **New from template**
  starts one.

## 11. Finding help

- **The help bar** at the bottom says what is under the pointer and what each gesture
  does.
- **Ctrl+K** lists every keyboard shortcut.
- **Ctrl+P** opens the command palette: type a few letters of what you want to do.
- **Ctrl+Z** undoes, **Ctrl+Shift+Z** redoes. Almost everything can be undone.
