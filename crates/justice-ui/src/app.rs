//! The GPUI application shell: window, workspace state, commands and layout.
//!
//! ```text
//! ┌──────────────────────────── top bar ────────────────────────────────┐
//! │ browser │ track headers │ arrangement timeline   ┌──floating──┐     │
//! │ (dock)  │               │                        │  panels    │     │
//! ├─────────┴───────────────┴────────────────────────└────────────┘─────┤
//! │ bottom dock: docked panels as tabs (devices, mixer)                 │
//! ```
//!
//! View state (selection, zoom, panels, playhead) is not undoable. Project changes go through
//! [`Workspace::commit`] as [`Edit`]s recorded in the [`History`].
//!
//! The workspace owns all state but renders only the window chrome: panel frames, the palette,
//! toasts and the playhead. Everything else is a cached [`Region`] that it hands props to on
//! each render, so a frame costs what changed (`docs/gpui.md`).

use crate::audio::LiveAudio;
use crate::meters::{self, MeterSlots};
use crate::{
    arrangement::{self, ArrangementProps, BoundsCell},
    browser::BrowserProps,
    dock::{DevicesProps, MixerProps},
    palette::{self, Command, Entry, Mode, Palette},
    panels::{PanelId, Panels, Placement},
    region::{self, ProjectRef, Region, WorkspaceHandle, new_region, update_region},
    theme::{self, Theme},
    timeline::Timeline,
    topbar::{ClockProps, TopBarProps},
};
use gpui::{
    App, Application, Bounds, Context, DispatchPhase, Entity, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle,
    SharedString, StyleRefinement, Window, WindowBounds, WindowOptions, actions, canvas, div,
    prelude::*, px, size,
};
use justice_audio::AudioSettings;
use justice_core::{Coalesce, Edit, History, Param, Project, TICKS_PER_QUARTER};
use justice_i18n::{tr, tr_format};
use justice_project::ProjectStore;
use std::{cell::Cell, sync::Arc, time::Duration, time::Instant};

actions!(
    justice,
    [
        /// Start playback from the start marker, or stop.
        TogglePlayback,
        /// Resume playback from where it stopped.
        ContinuePlayback,
        /// Move the start marker to the beginning of the arrangement.
        ReturnToStart,
        /// Fill the arrangement with the docked editor, or give it back its height.
        FillEditor,
        /// Add a song marker.
        AddMarker,
        /// Go to the next song marker.
        NextMarker,
        /// Go to the song marker before.
        PreviousMarker,
        /// Arm or disarm recording.
        ToggleRecord,
        /// Loop the selected range, or stop looping.
        ToggleLoop,
        /// Turn the metronome on or off.
        ToggleMetronome,
        /// Follow the cursor while playing, or keep the view where it is.
        ToggleFollow,
        /// Open the command palette.
        OpenCommandPalette,
        /// Open the shortcuts guide.
        ShowShortcuts,
        /// Open the audio settings.
        OpenAudioSettings,
        /// Open the preferences.
        OpenPreferences,
        /// Open another project.
        OpenProject,
        /// Start a new project.
        NewProject,
        /// Show or hide the browser.
        ToggleBrowser,
        /// Show or hide the device chain.
        ToggleDevices,
        /// Show or hide the mixer.
        ToggleMixer,
        /// Show or hide the piano roll.
        TogglePianoRoll,
        /// Show or hide the drum editor.
        ToggleSequencer,
        /// Delete the selected notes, or else the selected clips.
        DeleteNotes,
        /// Duplicate the selection after itself.
        Duplicate,
        /// Split clips at the playhead.
        SplitClips,
        /// Glue the selected clips of a track into one.
        GlueClips,
        TogglePaint,
        ToggleFold,
        /// Open the Export sheet.
        OpenExport,
        /// The arrangement's pointer tool.
        PointerTool,
        /// The slice tool.
        SliceTool,
        /// The mute tool.
        MuteTool,
        /// The automation view.
        ToggleAutomation,
        /// Add an instrument track.
        AddTrack,
        /// Add an audio track.
        AddAudioTrack,
        /// Cut, copy and paste clips or notes.
        Cut,
        Copy,
        Paste,
        /// Delete the selected track.
        DeleteTrack,
        DuplicateTrack,
        /// Put the selected tracks into a new group.
        GroupTracks,
        /// Clear the selection.
        ClearSelection,
        /// Move the selected notes, or all of them when none is selected, a semitone up.
        ShiftNotesUp,
        /// … a semitone down.
        ShiftNotesDown,
        /// … a grid step earlier.
        ShiftNotesLeft,
        /// … a grid step later.
        ShiftNotesRight,
        /// Move the selected tracks left in the mixer (Ctrl+Shift+Left).
        MoveTracksLeft,
        /// … right (Ctrl+Shift+Right).
        MoveTracksRight,
        /// Enter in the browser: load the plug-in, add the sample, open or close the folder.
        ActivateBrowserEntry,
        /// Move the selected notes an octave up.
        OctaveUp,
        /// Move the selected notes an octave down.
        OctaveDown,
        /// Move the selected notes a grid step earlier.
        NudgeLeft,
        /// Move the selected notes a grid step later.
        NudgeRight,
        /// Quantize note starts to the grid.
        Quantize,
        /// Quantize note lengths to the grid.
        QuantizeLengths,
        /// Stretch each note to the next one.
        Legato,
        /// Split the selected notes into repeats (opens the Roll panel).
        RollNotes,
        /// Raise the velocity of the selected notes.
        VelocityUp,
        /// Lower the velocity of the selected notes.
        VelocityDown,
        /// Turn snapping to the grid on or off.
        ToggleSnap,
        /// Rename the selected track.
        RenameTrack,
        /// Select every note of the edited clip.
        SelectAllNotes,
        /// Play the selected track from the computer keyboard, or stop.
        ToggleComputerKeyboard,
        /// Zoom the arrangement in.
        ZoomIn,
        /// Zoom the arrangement out.
        ZoomOut,
        /// Fit the whole arrangement in view.
        ZoomToFit,
        /// Select the track above.
        SelectPreviousTrack,
        /// Select the track below.
        SelectNextTrack,
        /// Undo the last edit.
        Undo,
        /// Redo the last undone edit.
        Redo,
        /// Save the project.
        Save,
        /// Save the project into a new folder, choosing its name and place.
        SaveAs,
        /// Quit Justice.
        Quit,
    ]
);

const CONTEXT: &str = "Workspace";

/// Key bindings. Panel keys follow FL Studio (F6, F9, Alt+F8); the rest follow Ableton.
fn key_bindings() -> Vec<KeyBinding> {
    let mut bindings = vec![
        KeyBinding::new("space", TogglePlayback, Some(CONTEXT)),
        KeyBinding::new("shift-space", ContinuePlayback, Some(CONTEXT)),
        KeyBinding::new("home", ReturnToStart, Some(CONTEXT)),
        KeyBinding::new("alt-m", AddMarker, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-f", FillEditor, Some(CONTEXT)),
        KeyBinding::new("alt-right", NextMarker, Some(CONTEXT)),
        KeyBinding::new("alt-left", PreviousMarker, Some(CONTEXT)),
        KeyBinding::new("ctrl-r", ToggleRecord, Some(CONTEXT)),
        KeyBinding::new("ctrl-l", ToggleLoop, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-m", ToggleMetronome, Some(CONTEXT)),
        KeyBinding::new("ctrl-p", OpenCommandPalette, None),
        KeyBinding::new("ctrl-k", ShowShortcuts, None),
        KeyBinding::new("ctrl-,", OpenAudioSettings, None),
        KeyBinding::new("ctrl-.", OpenPreferences, None),
        KeyBinding::new("ctrl-o", OpenProject, Some(CONTEXT)),
        KeyBinding::new("ctrl-n", NewProject, Some(CONTEXT)),
        KeyBinding::new("alt-f8", ToggleBrowser, Some(CONTEXT)),
        KeyBinding::new("ctrl-alt-b", ToggleBrowser, Some(CONTEXT)),
        KeyBinding::new("f6", ToggleDevices, Some(CONTEXT)),
        KeyBinding::new("f9", ToggleMixer, Some(CONTEXT)),
        KeyBinding::new("f7", TogglePianoRoll, Some(CONTEXT)),
        KeyBinding::new("f8", ToggleSequencer, Some(CONTEXT)),
        KeyBinding::new("delete", DeleteNotes, Some(CONTEXT)),
        KeyBinding::new("backspace", DeleteNotes, Some(CONTEXT)),
        KeyBinding::new("ctrl-a", SelectAllNotes, Some(CONTEXT)),
        KeyBinding::new("ctrl-d", Duplicate, Some(CONTEXT)),
        KeyBinding::new("ctrl-x", Cut, Some(CONTEXT)),
        KeyBinding::new("ctrl-c", Copy, Some(CONTEXT)),
        KeyBinding::new("ctrl-v", Paste, Some(CONTEXT)),
        KeyBinding::new("ctrl-e", SplitClips, Some(CONTEXT)),
        KeyBinding::new("ctrl-j", GlueClips, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-r", OpenExport, Some(CONTEXT)),
        KeyBinding::new("alt-1", PointerTool, Some(CONTEXT)),
        KeyBinding::new("alt-2", SliceTool, Some(CONTEXT)),
        KeyBinding::new("alt-3", MuteTool, Some(CONTEXT)),
        KeyBinding::new("alt-4", TogglePaint, Some(CONTEXT)),
        KeyBinding::new("alt-a", ToggleAutomation, Some(CONTEXT)),
        KeyBinding::new("ctrl-t", AddTrack, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-t", AddAudioTrack, Some(CONTEXT)),
        KeyBinding::new("ctrl-delete", DeleteTrack, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-d", DuplicateTrack, Some(CONTEXT)),
        KeyBinding::new("ctrl-g", GroupTracks, Some(CONTEXT)),
        KeyBinding::new("escape", ClearSelection, Some(CONTEXT)),
        KeyBinding::new("ctrl-up", OctaveUp, Some(CONTEXT)),
        KeyBinding::new("ctrl-down", OctaveDown, Some(CONTEXT)),
        KeyBinding::new("shift-up", ShiftNotesUp, Some(CONTEXT)),
        KeyBinding::new("shift-down", ShiftNotesDown, Some(CONTEXT)),
        KeyBinding::new("shift-left", ShiftNotesLeft, Some(CONTEXT)),
        KeyBinding::new("shift-right", ShiftNotesRight, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-left", MoveTracksLeft, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-right", MoveTracksRight, Some(CONTEXT)),
        KeyBinding::new("left", NudgeLeft, Some(CONTEXT)),
        KeyBinding::new("right", NudgeRight, Some(CONTEXT)),
        KeyBinding::new("ctrl-u", Quantize, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-u", QuantizeLengths, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-l", Legato, Some(CONTEXT)),
        KeyBinding::new("alt-r", RollNotes, Some(CONTEXT)),
        KeyBinding::new("alt-up", VelocityUp, Some(CONTEXT)),
        KeyBinding::new("alt-down", VelocityDown, Some(CONTEXT)),
        KeyBinding::new("ctrl-4", ToggleSnap, Some(CONTEXT)),
        KeyBinding::new("f2", RenameTrack, Some(CONTEXT)),
        KeyBinding::new("ctrl-m", ToggleComputerKeyboard, Some(CONTEXT)),
        KeyBinding::new("ctrl-=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("ctrl-+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("ctrl--", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("ctrl-0", ZoomToFit, Some(CONTEXT)),
        KeyBinding::new("enter", ActivateBrowserEntry, Some(CONTEXT)),
        KeyBinding::new("up", SelectPreviousTrack, Some(CONTEXT)),
        KeyBinding::new("down", SelectNextTrack, Some(CONTEXT)),
        KeyBinding::new("ctrl-z", Undo, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-z", Redo, Some(CONTEXT)),
        KeyBinding::new("ctrl-y", Redo, Some(CONTEXT)),
        KeyBinding::new("ctrl-s", Save, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-s", SaveAs, Some(CONTEXT)),
        KeyBinding::new("ctrl-q", Quit, None),
    ];
    bindings.extend(palette::key_bindings());
    bindings
}

/// A documented shortcut: what the shortcuts guide lists and the palette shows as keycaps.
pub(crate) struct Shortcut {
    /// Section in the guide.
    pub group: &'static str,
    /// Keys as written for people, `+`-separated.
    pub keys: &'static str,
    /// What it does.
    pub action: &'static str,
    /// The command it runs, if it is a key and not a mouse gesture.
    pub command: Option<Command>,
}

const fn shortcut(
    group: &'static str,
    keys: &'static str,
    action: &'static str,
    command: Option<Command>,
) -> Shortcut {
    Shortcut {
        group,
        keys,
        action,
        command,
    }
}

/// Every shortcut, in guide order. The single source for the guide (Ctrl+K) and the keycaps in
/// the palette (Ctrl+P); keep it in step with [`key_bindings`] and `DESIGN.md` §8.
pub(crate) const SHORTCUTS: &[Shortcut] = &[
    shortcut(
        "General",
        "Ctrl+P",
        "Command palette",
        Some(Command::OpenCommandPalette),
    ),
    shortcut(
        "General",
        "Ctrl+K",
        "Keyboard shortcuts",
        Some(Command::ShowShortcuts),
    ),
    shortcut(
        "General",
        "Ctrl+,",
        "Audio settings",
        Some(Command::AudioSettings),
    ),
    shortcut(
        "General",
        "Ctrl+.",
        "Preferences",
        Some(Command::Preferences),
    ),
    shortcut(
        "General",
        "Ctrl+N",
        "New project",
        Some(Command::NewProject),
    ),
    shortcut(
        "General",
        "Ctrl+O",
        "Open a project",
        Some(Command::OpenProject),
    ),
    shortcut("General", "Ctrl+S", "Save project", Some(Command::Save)),
    shortcut(
        "General",
        "Ctrl+Shift+S",
        "Save as: choose the project's name and folder",
        Some(Command::SaveAs),
    ),
    shortcut(
        "General",
        "Ctrl+Shift+R",
        "Export: the song or the loop to WAV, FLAC or MP3, with stems if wanted",
        Some(Command::Export),
    ),
    shortcut("General", "Ctrl+Q", "Quit", Some(Command::Quit)),
    shortcut("Edit", "Ctrl+Z", "Undo", Some(Command::Undo)),
    shortcut("Edit", "Ctrl+Shift+Z", "Redo", Some(Command::Redo)),
    shortcut("Edit", "Ctrl+Y", "Redo", Some(Command::Redo)),
    shortcut(
        "Transport",
        "Space",
        "Play from start marker / stop",
        Some(Command::PlayStop),
    ),
    shortcut(
        "Transport",
        "Shift+Space",
        "Continue from stop position",
        Some(Command::Continue),
    ),
    shortcut(
        "Transport",
        "Home",
        "Start marker to the beginning",
        Some(Command::ReturnToStart),
    ),
    shortcut(
        "Transport",
        "Alt+M",
        "Add a song marker (on one: rename it)",
        Some(Command::AddMarker),
    ),
    shortcut(
        "Transport",
        "Alt+Right",
        "Next song marker",
        Some(Command::NextMarker),
    ),
    shortcut(
        "Transport",
        "Alt+Left",
        "Previous song marker",
        Some(Command::PreviousMarker),
    ),
    shortcut(
        "Transport",
        "Ctrl+R",
        "Record on the armed tracks / stop recording",
        Some(Command::ToggleRecord),
    ),
    shortcut(
        "Transport",
        "Ctrl+L",
        "Loop the selection / stop looping",
        Some(Command::ToggleLoop),
    ),
    shortcut(
        "Transport",
        "Ctrl+Shift+M",
        "Metronome on / off",
        Some(Command::ToggleMetronome),
    ),
    shortcut(
        "Transport",
        "Click ruler's lower strip",
        "Place the start marker on the grid",
        None,
    ),
    shortcut(
        "Transport",
        "Drag ruler's lower strip",
        "Move the start marker",
        None,
    ),
    shortcut(
        "Transport",
        "Drag bar numbers",
        "Select a time range to loop",
        None,
    ),
    shortcut("Transport", "Click bar numbers", "Select that bar", None),
    shortcut(
        "Transport",
        "Click markers' lane",
        "Add a song marker there",
        None,
    ),
    shortcut(
        "Transport",
        "Double-click+Drag lanes",
        "Select a time range to loop",
        None,
    ),
    shortcut(
        "Transport",
        "Drag selection edge",
        "Resize the selection",
        None,
    ),
    shortcut(
        "Transport",
        "Esc, or the range's ×",
        "Clear the selection",
        None,
    ),
    shortcut(
        "Transport",
        "Alt+Click ruler's lower strip",
        "Place the start marker without snapping",
        None,
    ),
    shortcut(
        "Panels",
        "Alt+F8",
        "Browser",
        Some(Command::TogglePanel(PanelId::Browser)),
    ),
    shortcut(
        "Panels",
        "Ctrl+Alt+B",
        "Browser",
        Some(Command::TogglePanel(PanelId::Browser)),
    ),
    shortcut(
        "Panels",
        "F6",
        "Devices",
        Some(Command::TogglePanel(PanelId::Devices)),
    ),
    shortcut(
        "Panels",
        "F9",
        "Mixer",
        Some(Command::TogglePanel(PanelId::Mixer)),
    ),
    shortcut(
        "Panels",
        "F7",
        "Piano roll",
        Some(Command::TogglePanel(PanelId::PianoRoll)),
    ),
    shortcut(
        "Panels",
        "F8",
        "Drum editor",
        Some(Command::TogglePanel(PanelId::Sequencer)),
    ),
    shortcut(
        "Panels",
        "Drag the dock's top edge",
        "Resize the bottom dock",
        None,
    ),
    shortcut(
        "Panels",
        "Ctrl+Shift+F",
        "The docked editor over the arrangement / back",
        Some(Command::FillEditor),
    ),
    shortcut("Panels", "Drag title", "Move a floating panel", None),
    shortcut("Panels", "Drag corner", "Resize a floating panel", None),
    shortcut(
        "Arrangement",
        "Scroll on the ruler, Ctrl+Scroll",
        "Zoom at the pointer",
        None,
    ),
    shortcut("Arrangement", "Ctrl+=", "Zoom in", Some(Command::ZoomIn)),
    shortcut("Arrangement", "Ctrl+-", "Zoom out", Some(Command::ZoomOut)),
    shortcut(
        "Arrangement",
        "Ctrl+0",
        "Zoom to fit",
        Some(Command::ZoomToFit),
    ),
    shortcut("Arrangement", "Scroll", "Scroll through tracks", None),
    shortcut("Arrangement", "Shift+Scroll", "Scroll in time", None),
    shortcut("Arrangement", "Middle-drag", "Pan", None),
    shortcut("Arrangement", "Up", "Select the track above", None),
    shortcut("Arrangement", "Down", "Select the track below", None),
    shortcut("Mixer", "Shift+Click", "Add a strip to the selection", None),
    shortcut(
        "Mixer",
        "Shift+Left/Right",
        "Grow or shrink the selection",
        None,
    ),
    shortcut(
        "Mixer",
        "Ctrl+Shift+Left/Right",
        "Move the selected tracks",
        None,
    ),
    shortcut(
        "Arrangement",
        "Double-click track",
        "Open the track's devices",
        None,
    ),
    shortcut(
        "Arrangement",
        "Double-click clip",
        "Open the clip in the piano roll",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Click",
        "Draw a note; drag to set its length",
        None,
    ),
    shortcut("Piano Roll", "Drag note", "Move the selected notes", None),
    shortcut(
        "Piano Roll",
        "Drag note end",
        "Resize the selected notes",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Shift+Click",
        "Add a note to the selection",
        None,
    ),
    shortcut(
        "Arrangement",
        "Ctrl+T",
        "Add an instrument track",
        Some(Command::AddTrack),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+Shift+T",
        "Add an audio track, to record on",
        Some(Command::AddAudioTrack),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+A",
        "Select every clip",
        Some(Command::SelectAllClips),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+Delete",
        "Delete the selected track",
        Some(Command::DeleteTrack),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+Shift+D",
        "Duplicate the selected tracks, with their clips and devices",
        Some(Command::DuplicateTrack),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+G",
        "Group the selected tracks: they play through one strip",
        Some(Command::GroupTracks),
    ),
    shortcut(
        "Arrangement",
        "Double-click empty lane",
        "Create a two-bar clip and edit it",
        None,
    ),
    shortcut(
        "Arrangement",
        "Drag a clip",
        "Move it (Shift duplicates, Alt: no snapping)",
        None,
    ),
    shortcut("Arrangement", "Drag a clip's end", "Resize it", None),
    shortcut(
        "Arrangement",
        "Ctrl+D",
        "Duplicate what is selected: clips, a time range on every track, else the selected \
         tracks (notes in the piano roll)",
        Some(Command::Duplicate),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+X",
        "Cut the selected clips (notes in the piano roll)",
        Some(Command::Cut),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+C",
        "Copy the selected clips (notes in the piano roll)",
        Some(Command::Copy),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+V",
        "Paste at the playhead",
        Some(Command::Paste),
    ),
    shortcut(
        "Arrangement",
        "Delete",
        "Delete the selected clips",
        Some(Command::DeleteClips),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+E",
        "Split the selected clips (or the selected track's) at the playhead",
        Some(Command::SplitClips),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+J",
        "Glue the selected MIDI clips of a track into one",
        Some(Command::GlueClips),
    ),
    shortcut(
        "Arrangement",
        "Alt+A",
        "Automation view: draw a parameter over each track; press to add a point, drag one to \
         move it, double-click to remove it",
        Some(Command::ToggleAutomation),
    ),
    shortcut(
        "Arrangement",
        "Alt+1",
        "Pointer tool: select, move, resize and draw clips (notes, in the piano roll)",
        Some(Command::SetTool(crate::tools::Tool::Pointer)),
    ),
    shortcut(
        "Arrangement",
        "Alt+2",
        "Slice tool: cut clips where you press; drag up or down to cut other tracks there too \
         (notes, in the piano roll)",
        Some(Command::SetTool(crate::tools::Tool::Slice)),
    ),
    shortcut(
        "Arrangement",
        "Alt+3",
        "Mute tool: mute or unmute the clip you press, and the ones you drag across (notes, in \
         the piano roll)",
        Some(Command::SetTool(crate::tools::Tool::Mute)),
    ),
    shortcut(
        "Piano Roll",
        "Alt+4",
        "Paint mode: drag over empty grid to lay notes, one per grid step",
        Some(Command::TogglePaint),
    ),
    shortcut(
        "Piano Roll",
        "Fold (toolbar)",
        "Scale fold: only the rows of the scale chosen in the top bar",
        Some(Command::ToggleFold),
    ),
    shortcut(
        "Arrangement",
        "Ctrl+drag a clip's end",
        "Stretch it: audio plays slower or faster at the same pitch, notes spread out",
        None,
    ),
    shortcut(
        "Arrangement",
        "Esc",
        "Clear the selection",
        Some(Command::ClearSelection),
    ),
    shortcut(
        "Piano Roll",
        "Up / Down",
        "Transpose the selected notes a semitone (Ctrl: an octave)",
        None,
    ),
    shortcut(
        "Arrangement",
        "Shift+Up / Down",
        "Move the selected tracks up or down (also Shift+scroll on track names)",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Shift+arrows",
        "Move the selected notes, or every note when none is selected, a semitone or a grid step",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Left / Right",
        "Move the selected notes a grid step",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Ctrl+D",
        "Duplicate the selected notes right after themselves",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Ctrl+U",
        "Quantize the selected notes (or all) to the grid",
        Some(Command::Quantize),
    ),
    shortcut(
        "Piano Roll",
        "Ctrl+Shift+U",
        "Quantize the lengths of the selected notes (or all)",
        Some(Command::QuantizeLengths),
    ),
    shortcut(
        "Piano Roll",
        "Ctrl+Shift+L",
        "Legato: each selected note (or all) lasts until the next",
        Some(Command::Legato),
    ),
    shortcut(
        "Piano Roll",
        "Alt+R",
        "Roll: split the selected notes into repeats",
        Some(Command::RollNotes),
    ),
    shortcut(
        "Piano Roll",
        "Alt+Up / Down",
        "Raise or lower the velocity of the selected notes (or all)",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Right-click",
        "Delete a note (or the selection)",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Delete",
        "Delete the selected notes",
        Some(Command::DeleteNotes),
    ),
    shortcut(
        "Piano Roll",
        "Ctrl+A",
        "Select every note",
        Some(Command::SelectAllNotes),
    ),
    shortcut(
        "Piano Roll",
        "Drag stem",
        "Set velocity (velocity lane)",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Shift-drag, Ctrl-drag",
        "Select notes in a box, instead of the old ones (Ctrl+Shift adds them)",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Click keyboard",
        "Hear a pitch; slide to hear others",
        None,
    ),
    shortcut(
        "Keyboard",
        "Ctrl+M",
        "Play the selected track from the computer keyboard",
        Some(Command::ToggleComputerKeys),
    ),
    shortcut(
        "Values",
        "Right-click a knob or fader",
        "MIDI Learn: bind a controller's knob or fader to it",
        None,
    ),
    shortcut(
        "Keyboard",
        "\\ Z X C V B N M , .",
        "White keys from C; A S F G H K L the black keys",
        None,
    ),
    shortcut(
        "Keyboard",
        "Q W E R T Y U I O P",
        "White keys from the C above; 2 3 5 6 7 9 0 the black keys",
        None,
    ),
    shortcut("Keyboard", "- / =", "Octave down / up", None),
    shortcut("Keyboard", "[ / ]", "Velocity down / up", None),
    shortcut(
        "Piano Roll",
        "Alt+Drag",
        "Move or resize without snapping",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Scroll / Shift / Ctrl",
        "Pitches / time / zoom",
        None,
    ),
    shortcut(
        "Piano Roll",
        "Middle-drag",
        "Move the view in time and pitch",
        None,
    ),
    shortcut("Values", "Drag", "Change tempo or time signature", None),
    shortcut("Values", "Shift+Drag", "Fine tempo steps (0.01 BPM)", None),
    shortcut("Values", "Scroll", "Step tempo or time signature", None),
    shortcut(
        "Values",
        "Click time",
        "Switch bars and minutes:seconds",
        Some(Command::ToggleTimeFormat),
    ),
    shortcut("Values", "Click M / S", "Mute / solo a track", None),
];

/// `shortcuts` with each group's rows together, groups in the order they first appear and
/// rows in their order within a group.
fn grouped(shortcuts: &[Shortcut]) -> Vec<&Shortcut> {
    let mut groups: Vec<&str> = Vec::new();
    for shortcut in shortcuts {
        if !groups.contains(&shortcut.group) {
            groups.push(shortcut.group);
        }
    }
    let mut rows: Vec<&Shortcut> = shortcuts.iter().collect();
    rows.sort_by_key(|shortcut| groups.iter().position(|group| *group == shortcut.group));
    rows
}

/// The first key shortcut for a command, for keycaps in the palette.
pub(crate) fn shortcut_for(command: Command) -> Option<&'static str> {
    SHORTCUTS
        .iter()
        .find(|shortcut| shortcut.command == Some(command))
        .map(|shortcut| shortcut.keys)
}

/// What the time display shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeFormat {
    /// `BAR.BEAT.SIXTEENTH`.
    Bars,
    /// `M:SS.mmm`.
    Clock,
}

/// A value edited by dragging or scrolling in the top bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Project tempo.
    Tempo,
    /// Beats per bar.
    Numerator,
    /// Beat note value.
    Denominator,
}

/// Which parts of the window show what an edit changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    arrangement: bool,
    mixer: bool,
    devices: bool,
    piano: bool,
}

impl Scope {
    pub(crate) const ALL: Self = Self {
        arrangement: true,
        mixer: true,
        devices: true,
        piano: true,
    };

    /// A synth knob redraws the device chain only, not the arrangement and mixer: with
    /// hundreds of tracks those cost milliseconds per pointer move.
    fn of(edit: &Edit) -> Self {
        let only = |arrangement, mixer, devices| Self {
            arrangement,
            mixer,
            devices,
            piano: false,
        };
        match edit {
            Edit::SetTempo { .. } | Edit::SetTimeSignature { .. } | Edit::SetTempoMap { .. } => {
                Self::ALL
            }
            // Drawn over the arrangement, and on the ruler.
            Edit::SetPunch { .. } | Edit::SetMarkers { .. } => only(true, false, false),
            // Headers show mute, solo, volume and pan; strips show everything but the synth.
            Edit::SetTrackMute { .. }
            | Edit::SetTrackSolo { .. }
            | Edit::SetTrackMonitor { .. }
            | Edit::SetTrackInput { .. }
            | Edit::SetTrackMidi { .. } => only(true, true, false),
            Edit::SetParam { param, .. } => match param {
                Param::TrackVolume(_) | Param::TrackPan(_) => only(true, true, false),
                Param::MasterVolume | Param::MasterLimiter => only(false, true, true),
                Param::MasterCeiling => only(false, false, true),
                Param::Synth(..) | Param::Sampler(..) | Param::Piano(..) => {
                    only(false, false, true)
                }
                // Pads are edited beside their steps.
                Param::Drum(..) => Self {
                    piano: true,
                    ..only(false, false, true)
                },
                // The mixer shows each effect's power.
                Param::Effect(..) => only(false, true, true),
                // Send knobs are on the strips and the track's device panel.
                Param::Send(..) => only(false, true, true),
                // A plug-in's parameter shows on its card.
                Param::Plugin(..) => only(false, false, true),
            },
            // Linked controls of a plug-in, on its card.
            Edit::SetParams { .. } => only(false, false, true),
            Edit::SetTracks { .. }
            | Edit::SetTime { .. }
            | Edit::SetMidiMap { .. }
            | Edit::SetScale { .. }
            | Edit::SetMasterEffects { .. }
            | Edit::SetMasterAutomation { .. } => Self::ALL,
            // The arrangement previews the clip's notes.
            Edit::SetNotes { .. } => Self {
                arrangement: true,
                mixer: false,
                devices: false,
                piano: true,
            },
        }
    }
}

/// Change counters, one per part of the window that shows the project.
#[derive(Clone, Copy, Debug, Default)]
struct Revisions {
    arrangement: u64,
    mixer: u64,
    devices: u64,
    piano: u64,
    /// The Channel panel shows a track's devices and its mixer strip.
    channel: u64,
    /// Any change of the project.
    any: u64,
}

impl Revisions {
    fn bump(&mut self, scope: Scope) {
        self.arrangement += u64::from(scope.arrangement);
        self.mixer += u64::from(scope.mixer);
        self.devices += u64::from(scope.devices);
        self.piano += u64::from(scope.piano);
        self.channel += u64::from(scope.mixer || scope.devices);
        self.any += 1;
    }
}

impl Drag {
    /// The button that holds it: a drag ends once that one is up.
    pub(crate) fn button(&self) -> MouseButton {
        match self {
            Self::Audio {
                what: crate::audio_editor::AudioDrag::Pan { .. },
                ..
            } => MouseButton::Middle,
            _ => MouseButton::Left,
        }
    }
}

/// What the pointer is dragging.
#[derive(Clone, Copy, Debug)]
pub enum Drag {
    /// A value field: vertical travel changes the value, one undo step per drag.
    Value {
        /// The field.
        field: Field,
        /// Pointer y at the start.
        start_y: Pixels,
        /// Value at the start.
        start: f64,
        /// Whether an edit has been committed during this drag.
        committed: bool,
    },
    /// The sampler's start or end point, dragged along its waveform.
    SampleEdge {
        /// `Sampler(_, Start)` or `Sampler(_, End)`.
        param: Param,
        /// The waveform's left edge and width, in window pixels.
        left: Pixels,
        width: Pixels,
        /// Whether an edit has been committed during this drag.
        committed: bool,
    },
    /// A band of the EQ curve (`channel.rs`).
    EqBand(crate::eq::BandDrag),
    /// A dot of the synth's envelopes or filter (`synth_graphs.rs`).
    SynthGraph(crate::synth_graphs::GraphDrag),
    /// The drum pattern's swing: the pointer and the amount at the press, and whether it
    /// changed yet (one undo step per drag).
    Swing {
        from: Point<Pixels>,
        start: f32,
        committed: bool,
    },
    /// A slice marker on the sampler's waveform (`slicing.rs`).
    SliceMarker {
        /// The sampler's track, and which marker.
        index: usize,
        marker: usize,
        /// The waveform's left edge and width, in window pixels.
        left: Pixels,
        width: Pixels,
        /// Whether an edit has been committed during this drag.
        committed: bool,
    },
    /// A knob, fader or other parameter control (`controls.rs`).
    Param {
        /// The parameter.
        param: Param,
        /// Where the pointer was when the current speed took effect.
        from: Point<Pixels>,
        /// Normalised position at `from`.
        start: f64,
        /// Pointer travel, in pixels, across the whole range at normal speed.
        travel: f32,
        /// Whether Shift (fine control) was held at the last move.
        fine: bool,
        /// Whether an edit has been committed during this drag.
        committed: bool,
    },
    /// A hosted plugin's knob: vertical travel sets the value (the plugin keeps it; no
    /// undo step).
    PluginParam {
        /// The device.
        key: crate::effects::DeviceKey,
        /// The plugin's parameter id.
        id: u32,
        /// Its range.
        min: f64,
        max: f64,
        /// Whole numbers only.
        stepped: bool,
        /// Pointer y at the start.
        start_y: Pixels,
        /// Normalised value at the start.
        start: f64,
    },
    /// Moving the time cursor along the ruler.
    Cursor,
    /// A press in the ruler's bar strip: a drag past a few pixels selects a range from
    /// `anchor`; let go before that, it selects the bar at `press_x`.
    Bars { anchor: f64, press_x: f32 },
    /// A tempo change's handle or a signature's flag in the tempo lane
    /// (`crate::tempo_lane`); where it started is in `Workspace::tempo_drag_base`.
    TempoLane {
        pick: crate::tempo_lane::TempoPick,
        /// Pointer at the press, in the timeline.
        press: (f32, f32),
        /// The tempo at the press, BPM.
        start: f64,
        /// Up and down sets the tempo; sideways moves. Picked once the pointer has moved.
        vertical: Option<bool>,
        /// It has changed the song: later steps join the first undo step.
        moved: bool,
    },
    /// A song marker's flag along the ruler (`crate::song_markers`).
    Marker {
        id: justice_core::MarkerId,
        /// Pointer x at the press, in the timeline.
        press_x: f32,
        /// It has moved: later steps join the first undo step.
        moved: bool,
    },
    /// Selecting a time range: double-click, then drag.
    Select {
        /// Where the drag started, in ticks.
        anchor: f64,
        /// The track double-clicked, if the drag started on a lane.
        lane: Option<usize>,
        /// The MIDI clip double-clicked, if any: opened in the piano roll without a drag.
        clip: Option<justice_core::ClipId>,
        /// Whether the pointer has left the anchor.
        moved: bool,
        /// Whether an existing selection's edge is being dragged (shows the resize cursor).
        resizing: bool,
    },
    /// Moving a floating panel by its title bar.
    MovePanel {
        /// The panel.
        id: PanelId,
        /// Pointer position at the start.
        start_mouse: Point<Pixels>,
        /// Panel origin at the start.
        start_origin: Point<Pixels>,
    },
    /// Resizing a floating panel by its corner grip.
    ResizePanel {
        /// The panel.
        id: PanelId,
        /// Pointer position at the start.
        start_mouse: Point<Pixels>,
        /// Panel size at the start.
        start_size: gpui::Size<Pixels>,
    },
    /// Shift+drag from empty space in the arrangement: a box that adds the clips it touches.
    ClipBox {
        /// Where the press was: a tick, and a height from the top of the first lane.
        from: (f64, f32),
        /// Where the pointer is now, in the same terms.
        to: (f64, f32),
    },
    /// Drawing a new MIDI clip on an empty part of a lane: press, drag to its length.
    DrawClip {
        lane: usize,
        /// Where it starts, on the grid at or before the press.
        start: u64,
        /// Pointer x (timeline pixels) at the press, to tell a click from a drag.
        press_x: f32,
        /// The clip, once the drag has made it.
        clip: Option<justice_core::ClipId>,
    },
    /// A point of the piano roll's controller strip: its control and tick now.
    ControlPoint {
        control: justice_core::controls::Control,
        tick: u64,
        committed: bool,
    },
    /// A crossfade's edge: the later clip, which edge, where the other edge is.
    Crossfade {
        clip: justice_core::ClipId,
        edge: crate::crossfades::CrossEdge,
        fixed: u64,
        committed: bool,
    },
    /// An audio clip's fade handle.
    ClipFade {
        clip: justice_core::ClipId,
        fade_in: bool,
        committed: bool,
    },
    /// Slicing with the slice tool: where, and the lane reached last.
    Slice { at: u64, last_lane: usize },
    /// An automation point: its lane, parameter and tick now.
    Automation {
        lane: usize,
        param: justice_core::Param,
        tick: u64,
        committed: bool,
    },
    /// Bending the automation segment that starts at `tick` (Shift and a drag).
    AutomationBend {
        lane: usize,
        param: justice_core::Param,
        tick: u64,
        start_y: f32,
        start_curve: f64,
        committed: bool,
    },
    /// Muting with the mute tool: the state clips crossed take.
    MuteClips { muted: bool, committed: bool },
    /// Slicing notes: where, and the pitch reached last.
    SliceNotes { at: u64, last_pitch: u8 },
    /// Muting notes with the mute tool: the state notes crossed take.
    MuteNotes { muted: bool },
    /// A minimap's view box.
    Minimap {
        which: crate::minimap::Minimap,
        grab: crate::minimap::Grab,
        /// The ticks the strip spanned at the press: kept, so the strip holds still.
        span: f64,
    },
    /// Something in the audio clip editor.
    Audio {
        what: crate::audio_editor::AudioDrag,
        /// Whether an edit has been made yet: later ones join its undo step.
        committed: bool,
    },
    /// Choosing a stretch of a take on its strip: a click takes the section under it.
    Take {
        clip: justice_core::ClipId,
        take: usize,
        /// Pointer x (timeline pixels) at the press, to tell a click from a drag.
        press_x: f32,
        /// The press and the pointer, in ticks: as they are, and on the grid.
        press: f64,
        anchor: f64,
        to: f64,
        moved: bool,
    },
    /// Moving or resizing clips in the arrangement.
    Clips {
        mode: crate::clips::ClipDrag,
        /// Tick under the pointer at the start.
        anchor_tick: f64,
        /// Lane under the pointer at the start.
        anchor_lane: usize,
        /// The grabbed clip's start and end.
        grab_start: u64,
        grab_end: u64,
        /// Whether an edit has been committed during this drag.
        committed: bool,
    },
    /// Turning the Roll panel's knob: pointer y and repeats at the start.
    RollKnob { start_y: Pixels, start: u32 },
    /// Turning a knob of the Fill Steps panel: pointer y and its value at the start.
    FillKnob {
        knob: crate::fill_panel::FillKnob,
        start_y: Pixels,
        start: u64,
    },
    /// Turning a knob of the Quantize panel: pointer y and its value at the start.
    QuantizeKnob {
        knob: crate::quantize_panel::QuantizeKnob,
        start_y: Pixels,
        start: u8,
    },
    /// Turning a knob of the Strum panel: pointer y and its value at the start.
    StrumKnob {
        knob: crate::strum_panel::StrumKnob,
        start_y: Pixels,
        start: i32,
    },
    /// Resizing the bottom dock by its top edge.
    ResizeDock {
        /// Pointer y at the start.
        start_y: Pixels,
        /// Dock height at the start.
        start_height: f32,
    },
    /// Editing notes in the piano roll (`piano_roll.rs`).
    Notes {
        /// What the drag does.
        mode: crate::piano_roll::NoteDrag,
        /// Clip tick under the pointer at the start.
        anchor_tick: f64,
        /// Pitch under the pointer at the start.
        anchor_pitch: u8,
        /// Start of the grabbed note: moves snap it to the grid.
        grab_start: u64,
        /// End of the grabbed note: resizes snap it to the grid.
        grab_end: u64,
        /// Undo label of the gesture.
        label: &'static str,
        /// Whether an edit has been committed during this drag.
        committed: bool,
    },
}

/// How much is counted before a recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lead {
    Bars(u32),
    Seconds(u32),
}

impl Lead {
    pub(crate) fn is_none(self) -> bool {
        matches!(self, Self::Bars(0) | Self::Seconds(0))
    }
}

/// A count-in: clicks alone, and before a punch the song with clicks over it.
#[derive(Clone, Copy, Debug)]
struct CountIn {
    /// Beats of clicks alone, before the song starts.
    beats: u32,
    /// Beats of the song after them, before the recording starts.
    song: f64,
    per_bar: u32,
    beat_seconds: f64,
    beat_ticks: f64,
    /// Where the recording starts, ticks.
    start: f64,
    /// It counts seconds: each of its beats is one.
    timed: bool,
}

/// What the clock shows of a count-in: the bars to go and the beat of the bar, both from 1, and
/// where the recording starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Counting {
    pub bars: u32,
    pub beat: u32,
    pub start: f64,
    /// The seconds to go, when seconds are counted.
    pub seconds: Option<u32>,
}

impl CountIn {
    /// `bars` bars of clicks at the tempo and the time signature at `tick`, as the engine
    /// counts them.
    fn new(bars: u32, tick: f64, map: &justice_core::TempoMap) -> Self {
        let at = tick.max(0.0);
        let beat = map.beat_length_at(at as u64).max(1);
        let per_bar = (map.bar_length_at(at as u64) / beat).max(1) as u32;
        Self {
            beats: bars.saturating_mul(per_bar),
            song: 0.0,
            per_bar,
            beat_seconds: map.tempo_at(at).bpm().recip() * 60.0 * beat as f64
                / TICKS_PER_QUARTER as f64,
            beat_ticks: beat as f64,
            start: at,
            timed: false,
        }
    }

    /// `seconds` seconds before `tick`.
    fn timed(seconds: u32, tick: f64) -> Self {
        Self {
            beats: seconds,
            song: 0.0,
            per_bar: 1,
            beat_seconds: 1.0,
            beat_ticks: 1.0,
            start: tick.max(0.0),
            timed: true,
        }
    }

    /// The `seconds` seconds before a punch at `punch`, and the tick the song starts from, as
    /// the engine finds them.
    fn timed_to_punch(punch: u64, seconds: u32, map: &justice_core::TempoMap) -> (f64, Self) {
        let (from, lacking) = map.seconds_before(punch as f64, seconds);
        let count = Self {
            song: f64::from(seconds - lacking),
            ..Self::timed(lacking, punch as f64)
        };
        (from, count)
    }

    /// The same for bars or seconds.
    fn before(punch: u64, lead: Lead, map: &justice_core::TempoMap) -> (f64, Self) {
        match lead {
            Lead::Bars(bars) => {
                let (from, count) = Self::to_punch(punch, bars, map);
                (from as f64, count)
            }
            Lead::Seconds(seconds) => Self::timed_to_punch(punch, seconds, map),
        }
    }

    /// The `bars` bars before a punch at `punch`, and the tick the song starts from: the same
    /// as [`justice_engine::live::EngineHandle::play_to_punch`] finds.
    fn to_punch(punch: u64, bars: u32, map: &justice_core::TempoMap) -> (u64, Self) {
        let (mut from, mut lacking) = (punch, 0);
        for _ in 0..bars {
            let bar = map.bar_length_at(from.saturating_sub(1));
            lacking += bar.saturating_sub(from);
            from = from.saturating_sub(bar);
        }
        let count = Self::new(0, from as f64, map);
        let count = Self {
            beats: lacking.div_ceil(count.beat_ticks as u64) as u32,
            song: (punch - from) as f64 / count.beat_ticks,
            start: punch as f64,
            ..count
        };
        (from, count)
    }

    /// How long the clicks alone take.
    fn seconds(self) -> f64 {
        f64::from(self.beats) * self.beat_seconds
    }

    /// With `left` beats to go.
    fn at(self, left: f64) -> Counting {
        let all = (f64::from(self.beats) + self.song).ceil().max(1.0);
        let beats = (left - 1e-6).ceil().clamp(1.0, all) as u32;
        Counting {
            bars: (beats - 1) / self.per_bar + 1,
            beat: self.per_bar - (beats - 1) % self.per_bar,
            start: self.start,
            seconds: self.timed.then_some(beats),
        }
    }
}

/// UI-side transport: play, stop and the playhead, driving the live engine.
pub struct Transport {
    playing: bool,
    started: Option<Instant>,
    origin_tick: f64,
    /// Where Space starts playback from (FL and Ableton both return here on stop).
    pub marker_tick: f64,
    stopped_tick: f64,
    /// The engine on the audio device; `None` when no device could be opened, in which case
    /// the playhead runs on the UI clock, silently.
    audio: Option<LiveAudio>,
    /// Where the playhead was last placed and when: it moves on the clock from there, and is
    /// pulled back to the engine's position when they drift apart. The engine reports a new
    /// position once per device buffer, which would make the playhead step.
    anchor: Cell<(f64, Instant)>,
    /// Range playback loops between, in ticks.
    pub(crate) loop_range: Option<(f64, f64)>,
    /// The metronome clicks while playing.
    metronome: bool,
    /// From the start to the end of the last clip (whole bars): with no loop set, playback
    /// that reaches the end of the song starts again from the top.
    song: Option<(f64, f64)>,
    /// Recording straight on: playback does not wrap, neither in the loop nor at the end.
    straight: bool,
    /// The count-in playback began with, if it did.
    count: Option<CountIn>,
    /// The song's tempo map, kept with the project: the playhead runs through it.
    map: Arc<justice_core::TempoMap>,
    /// The project folder: sample paths relative to it are read from there.
    sample_folder: Option<std::path::PathBuf>,
    /// The running plugins, for the engine (and the next one, after a device change).
    plugins: justice_engine::PluginSlots,
}

impl Transport {
    fn new(audio: Option<LiveAudio>) -> Self {
        Self {
            playing: false,
            started: None,
            origin_tick: 0.0,
            marker_tick: 0.0,
            stopped_tick: 0.0,
            audio,
            anchor: Cell::new((0.0, Instant::now())),
            count: None,
            loop_range: None,
            metronome: false,
            song: None,
            straight: false,
            map: Arc::new(justice_core::TempoMap::from_changes(&[], &[])),
            sample_folder: None,
            plugins: justice_engine::PluginSlots::new(),
        }
    }

    fn set_metronome(&mut self, on: bool) {
        self.metronome = on;
        if let Some(audio) = &mut self.audio {
            audio.engine.set_metronome(on);
        }
    }

    /// One metronome click now (tap tempo).
    pub(crate) fn click(&mut self, downbeat: bool) {
        if let Some(audio) = &mut self.audio {
            audio.engine.click(downbeat);
        }
    }

    /// The range playback wraps in: the loop if one is set, else the whole song.
    fn wrap_range(&self) -> Option<(f64, f64)> {
        self.loop_range.or(self.song).filter(|_| !self.straight)
    }

    /// Plays on past the loop's and the song's end while `on`.
    pub(crate) fn play_straight(&mut self, on: bool) {
        if self.straight != on {
            self.straight = on;
            let wrap = self.wrap_range();
            if let Some(audio) = &mut self.audio {
                audio.engine.set_loop(wrap);
            }
        }
    }

    /// Follows the song's length as clips come and go.
    fn set_song(&mut self, project: &Project) {
        let map = project.tempo_map();
        if *self.map != map {
            self.map = Arc::new(map);
        }
        let end = self.map.bar_ceil(project.duration_ticks());
        let song = (end > 0).then_some((0.0, end as f64));
        if song != self.song {
            self.song = song;
            if let Some(audio) = &mut self.audio {
                audio
                    .engine
                    .set_loop(self.loop_range.or(song).filter(|_| !self.straight));
            }
        }
    }

    /// Loops playback between two ticks, or stops looping.
    fn set_loop(&mut self, range: Option<(f64, f64)>) {
        self.loop_range = range.filter(|(start, end)| end > start);
        let wrap = self.wrap_range();
        if let Some(audio) = &mut self.audio {
            audio.engine.set_loop(wrap);
        }
    }

    /// Where a playhead that moved from `from` to `tick` really is: back inside the loop if
    /// it crossed the loop's end. The engine wraps the same way.
    fn wrap(&self, from: f64, tick: f64) -> f64 {
        match self.wrap_range() {
            Some((start, end)) if from < end && tick >= end => start + (tick - end) % (end - start),
            _ => tick,
        }
    }

    /// The song's tempo map, as of the last project change.
    #[must_use]
    pub(crate) fn map(&self) -> &Arc<justice_core::TempoMap> {
        &self.map
    }

    /// Whether the playhead is moving.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Current playhead position in ticks.
    #[must_use]
    pub fn position(&self) -> f64 {
        if !self.playing {
            return self.marker_tick;
        }
        let Some(audio) = &self.audio else {
            return match self.started {
                Some(started) => self.wrap(
                    self.origin_tick,
                    self.map
                        .advance(self.origin_tick, started.elapsed().as_secs_f64()),
                ),
                None => self.origin_tick,
            };
        };
        let engine = &audio.engine;
        let reported = engine.position_ticks();
        if !engine.is_caught_up() {
            self.anchor.set((reported, Instant::now()));
            return reported;
        }
        if self.count_left_at(Instant::now()).is_some() {
            self.anchor.set((self.origin_tick, Instant::now()));
            return self.origin_tick;
        }
        let (tick, at) = self.anchor.get();
        let predicted = self.wrap(tick, self.map.advance(tick, at.elapsed().as_secs_f64()));
        // Two device buffers of slack: more means the clocks disagree, so trust the engine.
        let buffer = f64::from(audio.stream.config.buffer_frames)
            / self.map.frames_per_tick_at(reported, engine.sample_rate());
        if (predicted - reported).abs() > 2.0 * buffer {
            self.anchor.set((reported, Instant::now()));
            return reported;
        }
        predicted
    }

    /// Plays from `tick` after counting in; the playhead waits there meanwhile.
    pub(crate) fn play_counted(&mut self, tick: f64, lead: Lead) {
        self.playing = true;
        self.started = Some(Instant::now());
        self.origin_tick = tick;
        self.anchor.set((tick, Instant::now()));
        // Without a device nothing clicks, so there is nothing to wait for.
        self.count = (!lead.is_none() && self.audio.is_some()).then(|| match lead {
            Lead::Bars(bars) => CountIn::new(bars, tick, &self.map),
            Lead::Seconds(seconds) => CountIn::timed(seconds, tick),
        });
        if let Some(audio) = &mut self.audio {
            match lead {
                Lead::Bars(bars) => audio.engine.play_counted(tick, bars),
                Lead::Seconds(seconds) => audio.engine.play_counted_seconds(tick, seconds),
            }
        }
    }

    /// Plays what comes before a punch at `punch` with clicks over it, and on into it.
    pub(crate) fn play_to_punch(&mut self, punch: u64, lead: Lead) {
        let (from, count) = CountIn::before(punch, lead, &self.map);
        self.playing = true;
        self.started = Some(Instant::now());
        self.origin_tick = from;
        self.anchor.set((from, Instant::now()));
        self.count = self.audio.is_some().then_some(count);
        if let Some(audio) = &mut self.audio {
            match lead {
                Lead::Bars(bars) => {
                    audio.engine.play_to_punch(punch, bars);
                }
                Lead::Seconds(seconds) => {
                    audio.engine.play_to_punch_seconds(punch, seconds);
                }
            }
        }
    }

    /// Where the song starts to play that long before a punch at `punch`.
    pub(crate) fn before_punch(&self, punch: u64, lead: Lead) -> f64 {
        CountIn::before(punch, lead, &self.map).0
    }

    /// The seconds of clicks alone left at `at`; `None` once the song plays.
    pub(crate) fn count_left_at(&self, at: Instant) -> Option<f64> {
        let (audio, count) = (
            self.audio.as_ref()?,
            self.count.filter(|count| count.beats > 0)?,
        );
        if audio.engine.is_caught_up() {
            audio.engine.count_left_at(at)
        } else {
            Some(count.seconds())
        }
    }

    /// What is left to count before the recording starts.
    pub(crate) fn counting(&self) -> Option<Counting> {
        let count = self.count.filter(|_| self.playing)?;
        if let Some(seconds) = self.count_left_at(Instant::now()) {
            return Some(count.at(seconds / count.beat_seconds + count.song));
        }
        let position = self.position();
        let left = if count.timed {
            self.map.tick_to_seconds(count.start) - self.map.tick_to_seconds(position)
        } else {
            (count.start - position) / count.beat_ticks
        };
        (left > 0.0).then(|| count.at(left))
    }

    /// How long the count-in that just began takes, seconds.
    pub(crate) fn count_seconds(&self) -> f64 {
        self.count.map_or(0.0, CountIn::seconds)
    }

    pub(crate) fn play_from(&mut self, tick: f64) {
        self.play_counted(tick, Lead::Bars(0));
    }

    fn stop(&mut self) {
        self.stopped_tick = self.position();
        self.count = None;
        self.playing = false;
        self.started = None;
        if let Some(audio) = &mut self.audio {
            audio.engine.stop();
        }
    }

    fn locate(&mut self, tick: f64) {
        self.marker_tick = tick.max(0.0);
        if self.playing {
            self.play_from(self.marker_tick);
        }
    }

    /// The running plugins; the engine plays them from the next [`Transport::project_changed`].
    pub(crate) fn set_plugins(&mut self, plugins: justice_engine::PluginSlots) {
        if let Some(audio) = &mut self.audio {
            audio.engine.set_plugins(plugins.clone());
        }
        self.plugins = plugins;
    }

    /// Sends the edited project to the engine. With no engine, keeps the UI clock's playhead
    /// where it was when the tempo changes under it; the engine does that itself.
    pub(crate) fn project_changed(&mut self, project: &Project, position: f64) {
        self.set_song(project);
        match &mut self.audio {
            Some(audio) => audio.engine.set_project(project),
            None if self.playing => {
                self.started = Some(Instant::now());
                self.origin_tick = position;
            }
            None => {}
        }
    }

    /// Puts a new engine in place of the current one (or none), carrying over the project, the
    /// loop and playback. The old engine must already be gone: some devices open only once.
    fn replace_audio(&mut self, audio: Option<LiveAudio>, project: &Project, position: f64) {
        self.audio = audio;
        self.count = None;
        let loop_range = self.wrap_range();
        if let Some(audio) = &mut self.audio {
            audio.engine.set_sample_folder(self.sample_folder.clone());
            audio.engine.set_plugins(self.plugins.clone());
            audio.engine.set_project(project);
            audio.engine.set_loop(loop_range);
            audio.engine.set_metronome(self.metronome);
            if self.playing {
                audio.engine.play(position);
                self.anchor.set((position, Instant::now()));
            }
        } else if self.playing {
            // Silent from here: the UI clock carries the playhead on.
            self.started = Some(Instant::now());
            self.origin_tick = position;
        }
    }

    /// Stops the engine and closes its device; returns the playhead position.
    fn close_audio(&mut self) -> f64 {
        let position = self.position();
        self.audio = None;
        position
    }

    /// The engine on the audio device, if one could be opened.
    pub(crate) fn audio(&self) -> Option<&LiveAudio> {
        self.audio.as_ref()
    }

    /// The engine on the audio device, if one could be opened.
    pub(crate) fn audio_mut(&mut self) -> Option<&mut LiveAudio> {
        self.audio.as_mut()
    }
}

/// The cached regions of the window (`docs/gpui.md`).
pub(crate) struct Regions {
    pub top_bar: Entity<Region<TopBarProps>>,
    pub clock: Entity<Region<ClockProps>>,
    pub headers: Entity<Region<arrangement::HeadersProps>>,
    pub arrangement: Entity<Region<ArrangementProps>>,
    pub browser: Entity<Region<BrowserProps>>,
    pub channel: Entity<Region<crate::channel::ChannelProps>>,
    pub devices: Entity<Region<DevicesProps>>,
    pub mixer: Entity<Region<MixerProps>>,
    pub help: Entity<Region<crate::help::HelpProps>>,
    pub piano: Entity<Region<crate::piano_roll::PianoProps>>,
    pub sequencer: Entity<Region<crate::step_grid::SequencerProps>>,
    pub audio_clip: Entity<Region<crate::audio_editor::AudioEditorProps>>,
}

/// The root view of the Justice window.
pub struct Workspace {
    pub(crate) project: Arc<Project>,
    /// Change counters per part of the window; regions compare these instead of the project.
    revisions: Revisions,
    pub(crate) store: Option<Arc<ProjectStore>>,
    pub(crate) history: History,
    /// Justice's own settings (auto-backup).
    pub(crate) app_settings: crate::recovery::AppSettings,
    /// The projects opened or saved last, for the settings menu.
    pub(crate) recent: crate::projects::RecentProjects,
    /// The Preferences sheet is open.
    pub(crate) preferences_open: bool,
    /// The Settings window's page, when it is open.
    pub(crate) settings_page: Option<crate::settings::SettingsPage>,
    /// The plug-in manager is open (`plugin_manager.rs`).
    pub(crate) plugin_manager_open: bool,
    /// Hosted plug-ins' parameters as the window knows them (`plugin_params.rs`).
    pub(crate) plugin_params: crate::plugin_params::PluginParams,
    /// Room the mixer strips had for effect rows (`dock.rs`).
    pub(crate) strip_room: crate::dock::StripRoom,
    pub(crate) strips: crate::dock::Strips,
    /// How far the strips' sends are scrolled (`sends.rs`).
    pub(crate) sends_scroll: crate::sends::SendsScroll,
    /// Where the sampler card's waveform is, and the part of it in view.
    pub(crate) sample_wave: crate::dock::WaveSlot,
    /// The Export sheet is open.
    pub(crate) export_open: bool,
    /// The name and folder chosen in it.
    pub(crate) export_to: crate::export::ExportTo,
    /// An export is running.
    pub(crate) export_busy: bool,
    /// A project to open once unsaved changes are answered for.
    pub(crate) pending_open: Option<crate::projects::Opening>,
    /// What to do once the Save as under way has saved (quit, open another project…).
    pub(crate) after_save: Option<crate::projects::Opening>,
    /// What goes on once the recording it ended is in the song.
    pub(crate) after_take: Option<crate::projects::Opening>,
    pub(crate) autosave: crate::recovery::Autosave,
    /// A backup offered after Justice closed unexpectedly.
    pub(crate) recovery: Option<crate::recovery::Offer>,
    pub(crate) timeline: Timeline,
    /// Vertical scroll of the track lanes, in pixels.
    pub(crate) track_scroll: f32,
    pub(crate) transport: Transport,
    pub(crate) selected_track: Option<usize>,
    /// The master is selected; counts only while no track is
    /// ([`Workspace::effects_owner`]).
    pub(crate) master_selected: bool,
    /// Tracks selected besides `selected_track`, with Shift+click on their headers.
    pub(crate) also_selected: Arc<std::collections::BTreeSet<justice_core::TrackId>>,
    /// When tracks were last moved, so quick moves make one undo step.
    pub(crate) last_track_move: Option<std::time::Instant>,
    /// Shift+scroll over the track names not yet turned into a move.
    pub(crate) track_move_scroll: f32,
    /// The open dropdown menu, if any.
    pub(crate) menu: Option<crate::menu::OpenMenu>,
    /// The text field being edited, if any: it takes keystrokes before key bindings.
    pub(crate) text_edit: Option<crate::text_input::TextEdit>,
    /// Where the edited field was painted: a click outside it ends the edit.
    pub(crate) text_bounds: crate::arrangement::BoundsCell,
    /// The song markers' flags as last painted, for the pointer.
    pub(crate) marker_flags: crate::song_markers::Flags,
    /// Where the ruler's menu was opened, snapped: "Add Marker Here" puts one there.
    pub(crate) marker_menu_tick: u64,
    /// The faint "+" in the ruler's markers lane, at the x a click would add one.
    pub(crate) marker_plus: Option<f32>,
    /// The audio clip under the pointer in the lanes, and the fade handle it is on (true: the
    /// fade-in): its handles show only then.
    pub(crate) fade_hover: Option<(justice_core::ClipId, Option<bool>)>,
    /// The browser's search text and category filter.
    pub(crate) browser_query: String,
    /// Whether the left panel shows the browser or the channel (`channel.rs`), the effect
    /// whose knobs the channel shows, and where its EQ curve is painted.
    pub(crate) left_tab: crate::channel::LeftTab,
    pub(crate) channel_open: Option<justice_core::EffectId>,
    pub(crate) eq_curve: crate::arrangement::BoundsCell,
    /// Where the device chain's first EQ is painted, the band the EQs show the values of,
    /// and the one under the pointer.
    pub(crate) eq_large: crate::arrangement::BoundsCell,
    pub(crate) eq_band: justice_core::EqBand,
    pub(crate) eq_hover: Option<(justice_core::EffectId, justice_core::EqBand)>,
    pub(crate) analyser: crate::spectrum::Analyser,
    pub(crate) browser_filter: crate::browser::BrowserFilter,
    /// Sample files found on disk, for the browser.
    pub(crate) samples: Arc<Vec<crate::samples::SampleFile>>,
    /// The browser sample being previewed, and a count that tells a stale preview (one
    /// replaced while it decoded) from the current one.
    pub(crate) previewing: Option<std::path::PathBuf>,
    /// Tap tempo: its panel and the taps so far.
    pub(crate) tap: crate::tap::TapTempo,
    /// The Backups sheet, while open.
    pub(crate) backups: Option<crate::backups::BackupsSheet>,
    /// The Undo History sheet is open.
    pub(crate) undo_history_open: bool,
    /// The tempo before the last tempo change (BPM), for Loops Follow the Tempo: clips
    /// that kept their speed through it are found as loops at it.
    pub(crate) tempo_before: Option<f64>,
    /// The tempo lane is shown under the ruler (`crate::tempo_lane`).
    pub(crate) tempo_lane: bool,
    /// Its selected handle or flag; [`Workspace::tempo_pick`] says whether it shows.
    pub(crate) tempo_pick: Option<crate::tempo_lane::TempoPick>,
    /// A value typed into it.
    pub(crate) tempo_typing: Option<crate::tempo_lane::TempoTyping>,
    /// The song's time and tracks where a drag in the lane began.
    pub(crate) tempo_drag_base:
        Option<(Arc<justice_core::SongTime>, Vec<Arc<justice_core::Track>>)>,
    /// Where the playhead was when a top-bar gesture on tempo or signature began: the
    /// gesture edits the segment there, even when playback crosses a change.
    pub(crate) field_tick: Cell<Option<u64>>,
    /// The save panel, while open.
    pub(crate) save_panel: Option<crate::save_panel::SavePanel>,
    /// The open "Save as template" sheet.
    pub(crate) template_panel: Option<crate::templates::TemplatePanel>,
    /// The panel open beside an editor: Roll, Fill Steps.
    pub(crate) side: Option<crate::side_panel::SidePanel>,
    pub(crate) preview_generation: u64,
    /// The last sample previewed, decoded: clicking it again restarts it at once.
    pub(crate) preview_cache: Option<(std::path::PathBuf, Arc<justice_engine::SampleBuffer>)>,
    /// The sample selected in the browser.
    pub(crate) browser_selected: Option<std::path::PathBuf>,
    /// The browser entry the arrow keys move from (its element id), and whether the browser
    /// has the keyboard: it does after a press inside it, until a press elsewhere.
    pub(crate) browser_cursor: Option<SharedString>,
    pub(crate) browser_focused: bool,
    /// Where the last press was: keys that edit act there and nowhere else.
    pub(crate) pane: Pane,
    /// The resizable ends under the pointer, for Justice's own resize cursor.
    pub(crate) edge_cursor: crate::edge_cursor::EdgeCursor,
    lane_pictures: crate::automation::LanePictures,
    /// Tracks whose takes are folded away.
    pub(crate) folded_takes: crate::take_lanes::FoldedTakes,
    /// The groups whose members the arrangement does not show.
    pub(crate) folded_groups: crate::take_lanes::FoldedTakes,
    pub(crate) moving_knobs: arrangement::MovingKnobs,
    /// Where the browser is painted, to tell presses inside it from others.
    pub(crate) browser_bounds: crate::arrangement::BoundsCell,
    /// The browser's list: scrolled to keep the cursor in view.
    pub(crate) browser_scroll: crate::browser::ListScroll,
    /// Each entry's position among the list's rows, from the last render.
    pub(crate) browser_rows: crate::browser::RowIndex,
    /// Small waveforms of the browser's samples, made in the background.
    pub(crate) thumbnails: crate::waveform::Thumbnails,
    /// Samples whose thumbnail is being made or could not be.
    pub(crate) thumbnails_asked: std::collections::HashSet<std::path::PathBuf>,
    /// The folder listings thumbnails were last asked for (by address): only new listings
    /// are looked through again.
    pub(crate) thumbnails_seen: usize,
    /// The browser's remembered settings: grouping, linked and open folders.
    pub(crate) browser_settings: Arc<crate::places::BrowserSettings>,
    /// The sample library and the linked folders.
    pub(crate) places: Arc<Vec<crate::places::Place>>,
    /// What each open folder of the samples tree holds.
    pub(crate) folder_listings:
        Arc<std::collections::HashMap<std::path::PathBuf, Arc<Vec<crate::places::Entry>>>>,
    /// Each view's grid, and whether the pointer snaps to it (Ctrl+4).
    pub(crate) arrangement_grid: crate::grid::GridMode,
    pub(crate) piano_grid: crate::grid::GridMode,
    pub(crate) snap: bool,
    /// Recording is armed: the record button is lit. Capturing input arrives with M5.
    pub(crate) record_armed: bool,
    /// The take being recorded, if any.
    pub(crate) take: Option<crate::recording::Take>,
    /// Takes that ended and are being read back, before they are placed in the song.
    pub(crate) takes_placing: usize,
    pub(crate) freezing: crate::freezing::Freezing,
    /// The played notes being recorded.
    pub(crate) note_take: Option<crate::note_take::NoteTake>,
    /// The clips or notes cut or copied last.
    pub(crate) clipboard: crate::clipboard::Clipboard,
    /// The open "Add effect" list, the effects added last, and where its button is.
    pub(crate) effect_picker: Option<crate::effect_picker::EffectPicker>,
    pub(crate) recent_effects: crate::effect_picker::RecentEffects,
    pub(crate) user_presets: crate::user_presets::UserPresets,
    /// The preset each track played at the last change, as its header shows it.
    sound_names: Vec<Option<SharedString>>,
    pub(crate) effect_buttons: crate::effect_picker::AddButtons,
    /// The control whose value is being typed.
    pub(crate) typed_value: Option<crate::typed_value::TypedValue>,
    /// The "estimated latency" note was shown in this session.
    pub(crate) estimated_noted: bool,
    /// Recording while looping records pass after pass, each a take (else it records
    /// straight on past the loop).
    pub(crate) loop_takes: bool,
    /// A latency measurement under way.
    pub(crate) measuring: Option<crate::latency_check::Measuring>,
    pub(crate) panels: Panels,
    pub(crate) time_format: TimeFormat,
    pub(crate) drag: Option<Drag>,
    /// The arrangement was scrolled by hand during playback: it does not follow the cursor
    /// until playback starts again.
    pub(crate) follow_paused: bool,
    pub(crate) last_wheel: Option<(Field, Instant)>,
    pub(crate) tempo_gesture: Option<crate::topbar::TempoGesture>,
    /// Last scrolled parameter control, to make quick successive scrolls one undo step.
    pub(crate) last_param_wheel: Option<(Param, Instant)>,
    /// What the current turn of the wheel acts on (`controls.rs`).
    pub(crate) wheel: crate::controls::Wheel,
    /// Process CPU usage in percent of one core, sampled once a second.
    pub(crate) cpu_percent: Option<f32>,
    /// Audio dropouts already reported to the user.
    reported_xruns: u64,
    /// Where the mixer laid out its meters, and the levels they show.
    pub(crate) meter_slots: MeterSlots,
    pub(crate) channel_meter: MeterSlots,
    pub(crate) header_meters: MeterSlots,
    mixer_scroll: ScrollHandle,
    pub(crate) new_device: crate::dock::NewDevice,
    /// Last title given to the window: project name, unsaved mark.
    window_title: String,
    /// Device, rate and buffer preferences (machine-wide, not saved with the project).
    pub(crate) audio_settings: AudioSettings,
    /// The audio settings sheet, while open.
    pub(crate) audio_sheet: Option<crate::audio_sheet::AudioSheet>,
    /// Waveforms of the project's audio files, loaded once each.
    pub(crate) waveforms: crate::waveform::Waveforms,
    /// Watching for the chosen device to come back while playing on another.
    pub(crate) device_watch: crate::audio_sheet::DeviceWatch,
    /// Time range selected by double-click and drag, in ticks.
    pub(crate) selection: Option<(f64, f64)>,
    /// The time was selected after any track: Ctrl+D and Delete act on it. False with a
    /// range only while it loops (`range_after_leaving`).
    pub(crate) range_active: bool,
    /// The track was selected for the keyboards to play, by arming or recording, not chosen:
    /// Delete and Ctrl+D leave it alone.
    pub(crate) selected_to_play: bool,
    /// Whether playback loops the selection.
    pub(crate) looping: bool,
    /// The loop button chose the time selection itself (from the clips, or the song).
    pub(crate) loop_picked_range: bool,
    pub(crate) levels: meters::Levels,
    pub(crate) toast: Option<SharedString>,
    /// The languages Preferences offers, read when it opens, and the files that failed.
    pub(crate) languages: Vec<crate::languages::Language>,
    pub(crate) language_problems: Vec<String>,
    /// The list of languages in Preferences is open.
    pub(crate) language_list_open: bool,
    toast_generation: u64,
    /// Bounds of the timeline canvas from the last paint, used for hit-testing.
    pub(crate) timeline_bounds: BoundsCell,
    /// Last pointer x while middle-dragging the timeline.
    pub(crate) pan_anchor: Option<Pixels>,
    /// While the middle button drags the piano roll: where the pointer was.
    pub(crate) piano_pan: Option<gpui::Point<Pixels>>,
    /// While true, the arrangement re-fits whenever the view width changes.
    pub(crate) auto_fit: bool,
    fit_width: Option<f32>,
    pub(crate) palette: Option<Palette>,
    pub(crate) palette_focus: FocusHandle,
    pub(crate) palette_scroll: ScrollHandle,
    pub(crate) focus: FocusHandle,
    pub(crate) handle: WorkspaceHandle,
    /// Created on the first render, from the workspace's own state.
    regions: Option<Regions>,
    /// What the bar at the foot says of the control under the pointer.
    pub(crate) help_text: SharedString,
    /// The piano roll's clip, view and note selection.
    pub(crate) piano: crate::piano_roll::PianoRoll,
    /// The drum editor: its own clip, independent of the piano roll's.
    pub(crate) sequencer: crate::step_grid::Sequencer,
    /// The audio clip editor: its own clip.
    pub(crate) audio_editor: crate::audio_editor::AudioEditor,
    /// Stretched or pitched files the engine waits for, newest last, and whether one is
    /// being made.
    pub(crate) processing: Vec<(
        justice_engine::ProcessKey,
        Option<Arc<justice_engine::SampleBuffer>>,
    )>,
    pub(crate) processing_busy: bool,
    /// Where the minimap strips were painted.
    pub(crate) minimaps: crate::minimap::Minimaps,
    /// The arrangement's tool.
    pub(crate) tool: crate::tools::Tool,
    /// The automation lanes that show, and of what.
    pub(crate) automation: crate::automation::AutomationState,
    /// MIDI keyboards and controllers.
    pub(crate) midi: crate::midi::Midi,
    /// Device cards folded to a strip, by track and device.
    pub(crate) folded_devices: crate::effects::Folded,
    /// Clip selection and the state of a clip drag.
    pub(crate) clips: crate::clips::ClipEdit,
    /// Height of the bottom dock, in pixels; its top edge can be dragged.
    /// Each bottom tab keeps its own height: the device chain is short, the piano roll tall.
    pub(crate) dock_heights: std::collections::HashMap<PanelId, f32>,
    /// Window height at the last render.
    pub(crate) viewport_height: f32,
    /// The docked editor fills the arrangement (`editor_height`): a state, not a height.
    pub(crate) editor_filled: bool,
    /// The room floating panels have, from the last render.
    pub(crate) floating_room: gpui::Size<Pixels>,
    /// The computer keyboard as a MIDI keyboard.
    pub(crate) keys: crate::computer_keys::ComputerKeys,
    /// Third-party plugins: the installed ones, and those the project runs.
    pub(crate) hosted: crate::hosted::Hosted,
}

/// The one key the dock's height is kept under, whichever tab it shows (the map keeps
/// its old shape, so saved view states still read).
pub(crate) const DOCK_HEIGHT_KEY: PanelId = PanelId::Devices;

impl Workspace {
    /// Creates the root view for a project, optionally backed by a project folder.
    pub fn new(
        mut project: Project,
        store: Option<ProjectStore>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // Never open listening to a microphone: with speakers it could howl at once.
        for track in &mut project.tracks {
            if track.armed {
                Arc::make_mut(track).armed = false;
            }
        }
        let selected_track = (!project.tracks.is_empty()).then_some(0);
        crate::topbar::start_cpu_monitor(cx);
        let mut audio_settings = AudioSettings::load();
        let sample_folder = store.as_ref().map(|store| store.root().to_path_buf());
        let (audio, audio_error) = match LiveAudio::start(&audio_settings, project.sample_rate) {
            Ok(mut audio) => {
                audio.engine.set_sample_folder(sample_folder.clone());
                audio.engine.set_project(&project);
                if audio_settings.device.is_some() {
                    let device = &audio.stream.device;
                    if audio_settings.remember_name(&device.id, &device.name) {
                        audio_settings.save().ok();
                    }
                }
                (Some(audio), None)
            }
            Err(error) => (
                None,
                Some(crate::audio_sheet::output_trouble(&audio_settings, &error)),
            ),
        };
        // A field being edited takes keystrokes before key bindings: typing a space into the
        // search must not start playback.
        let editor = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            let keystroke = event.keystroke.clone();
            editor
                .update(cx, |this, cx| {
                    if this.text_key(&keystroke, window, cx) {
                        cx.stop_propagation();
                    } else if this.side.is_some() && keystroke.key == "enter" {
                        // Its highlighted Done.
                        this.close_side(true, cx);
                        cx.stop_propagation();
                    }
                })
                .ok();
        })
        .detach();
        // Regions get their new props as soon as the workspace changes, before the next frame
        // is drawn. Props pushed during the workspace's own render arrive after the regions
        // have been drawn from cache for that frame, and nothing asks for another frame until
        // some unrelated event: an undo showed up seconds late (`docs/gpui.md` rule 2).
        cx.observe_self(|this, cx| {
            let listings = Arc::as_ptr(&this.folder_listings) as usize;
            if listings != this.thumbnails_seen {
                this.thumbnails_seen = listings;
                this.request_thumbnails(cx);
            }
            // Another clip or tab: the panel beside the editor was for the notes before.
            this.end_stale_side();
            if this.regions.is_some() {
                let position = this.transport.position();
                this.sync_regions(position, cx);
            }
        })
        .detach();
        // Plugins run at the device's rate (the project's without a device).
        let plugin_rate = audio
            .as_ref()
            .map_or(project.sample_rate.as_f64(), |audio| {
                audio.engine.sample_rate().as_f64()
            });
        // Returns are shown after the other tracks: older projects may have them between.
        let mut project = project;
        justice_core::groups::gather(&mut project.tracks);
        // A song with changes shows them (a saved view can say otherwise).
        let has_changes =
            !project.tempo_changes.is_empty() || !project.signature_changes.is_empty();
        let mut workspace = Self {
            project: Arc::new(project),
            revisions: Revisions::default(),
            store: store.map(Arc::new),
            history: History::default(),
            app_settings: crate::recovery::AppSettings::load(),
            recent: crate::projects::RecentProjects::load(),
            preferences_open: false,
            settings_page: None,
            plugin_manager_open: false,
            plugin_params: crate::plugin_params::PluginParams::default(),
            strip_room: crate::dock::StripRoom::default(),
            strips: crate::dock::Strips::default(),
            sends_scroll: crate::sends::SendsScroll::default(),
            sample_wave: crate::dock::WaveSlot::default(),
            export_open: false,
            export_to: Default::default(),
            export_busy: false,
            pending_open: None,
            after_save: None,
            after_take: None,
            tap: crate::tap::TapTempo::default(),
            side: None,
            save_panel: None,
            template_panel: None,
            backups: None,
            undo_history_open: false,
            tempo_before: None,
            tempo_lane: has_changes,
            tempo_pick: None,
            tempo_typing: None,
            tempo_drag_base: None,
            field_tick: Cell::new(None),
            autosave: crate::recovery::Autosave::default(),
            recovery: None,
            timeline: Timeline::new(32.0, TICKS_PER_QUARTER),
            track_scroll: 0.0,
            transport: Transport::new(audio),
            selected_track,
            master_selected: false,
            also_selected: Arc::default(),
            last_track_move: None,
            track_move_scroll: 0.0,
            menu: None,
            text_edit: None,
            text_bounds: crate::arrangement::BoundsCell::default(),
            marker_flags: crate::song_markers::Flags::default(),
            marker_menu_tick: 0,
            marker_plus: None,
            fade_hover: None,
            browser_query: String::new(),
            left_tab: crate::channel::LeftTab::default(),
            channel_open: None,
            eq_curve: crate::arrangement::BoundsCell::default(),
            eq_large: crate::arrangement::BoundsCell::default(),
            eq_band: justice_core::EqBand::default(),
            eq_hover: None,
            analyser: crate::spectrum::Analyser::default(),
            browser_filter: crate::browser::BrowserFilter::default(),
            samples: Arc::default(),
            previewing: None,
            preview_generation: 0,
            preview_cache: None,
            browser_selected: None,
            browser_cursor: None,
            browser_focused: false,
            pane: Pane::Arrangement,
            edge_cursor: crate::edge_cursor::EdgeCursor::default(),
            lane_pictures: crate::automation::LanePictures::default(),
            folded_takes: Default::default(),
            folded_groups: Default::default(),
            moving_knobs: arrangement::MovingKnobs::default(),
            browser_bounds: crate::arrangement::BoundsCell::default(),
            browser_scroll: crate::browser::ListScroll::default(),
            browser_rows: crate::browser::RowIndex::default(),
            thumbnails: Arc::default(),
            thumbnails_asked: std::collections::HashSet::new(),
            thumbnails_seen: 0,
            browser_settings: Arc::new(crate::places::BrowserSettings::load()),
            places: Arc::default(),
            folder_listings: Arc::default(),
            arrangement_grid: crate::grid::GridMode::Fixed(crate::grid::Division::Sixteenth),
            piano_grid: crate::grid::GridMode::default(),
            snap: true,
            record_armed: false,
            take: None,
            note_take: None,
            takes_placing: 0,
            freezing: Default::default(),
            clipboard: Default::default(),
            effect_picker: None,
            recent_effects: crate::effect_picker::RecentEffects::load(),
            user_presets: crate::user_presets::UserPresets::load(),
            sound_names: Vec::new(),
            effect_buttons: Default::default(),
            typed_value: None,
            estimated_noted: false,
            loop_takes: true,
            measuring: None,
            panels: Panels::default(),
            time_format: TimeFormat::Clock,
            drag: None,
            follow_paused: false,
            last_wheel: None,
            tempo_gesture: None,
            last_param_wheel: None,
            wheel: Default::default(),
            cpu_percent: None,
            reported_xruns: 0,
            device_watch: crate::audio_sheet::DeviceWatch::default(),
            waveforms: crate::waveform::Waveforms::default(),
            meter_slots: MeterSlots::default(),
            channel_meter: MeterSlots::default(),
            header_meters: MeterSlots::default(),
            mixer_scroll: ScrollHandle::new(),
            new_device: Default::default(),
            window_title: String::new(),
            audio_settings,
            audio_sheet: None,
            selection: None,
            range_active: false,
            selected_to_play: false,
            looping: false,
            loop_picked_range: false,
            levels: meters::Levels::default(),
            toast: None,
            languages: Vec::new(),
            language_problems: Vec::new(),
            language_list_open: false,
            toast_generation: 0,
            timeline_bounds: BoundsCell::default(),
            pan_anchor: None,
            piano_pan: None,
            auto_fit: true,
            fit_width: None,
            palette: None,
            palette_focus: cx.focus_handle(),
            palette_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            handle: WorkspaceHandle::new(cx.weak_entity()),
            regions: None,
            help_text: SharedString::default(),
            piano: crate::piano_roll::PianoRoll::default(),
            sequencer: crate::step_grid::Sequencer::default(),
            audio_editor: crate::audio_editor::AudioEditor::default(),
            processing: Vec::new(),
            processing_busy: false,
            minimaps: crate::minimap::Minimaps::default(),
            tool: crate::tools::Tool::default(),
            automation: crate::automation::AutomationState::default(),
            midi: crate::midi::Midi::default(),
            folded_devices: crate::effects::Folded::default(),
            clips: crate::clips::ClipEdit::default(),
            dock_heights: std::collections::HashMap::new(),
            viewport_height: 0.0,
            editor_filled: false,
            floating_room: gpui::Size::default(),
            keys: crate::computer_keys::ComputerKeys::default(),
            hosted: crate::hosted::Hosted::new(plugin_rate),
        };
        workspace.transport.set_song(&workspace.project);
        workspace
            .transport
            .set_metronome(workspace.app_settings.metronome);
        workspace.transport.sample_folder = sample_folder;
        workspace.refresh_waveforms();
        workspace.start_midi(cx);
        // A session marker, and a backup to offer if an earlier session crashed.
        let root = workspace
            .store
            .as_ref()
            // The document, not its folder, which may hold several; whole, as the next
            // start may be from another directory.
            .map(|store| {
                let document = store.document_path();
                std::fs::canonicalize(document).unwrap_or_else(|_| document.to_path_buf())
            });
        let unsaved = root.is_none().then(|| workspace.unsaved_backup_path());
        let crashed = crate::recovery::begin_session(root.as_deref(), unsaved.as_deref());
        workspace.recovery = crate::recovery::find_offer(&crashed);
        // After a crash, plug-ins wait for the banner's answer: one that crashed Justice
        // while loading must not stop "Without plug-ins" being chosen.
        if workspace.offer_is_here() && workspace.has_plugins() {
            workspace.hosted.host.set_safe(true);
        }
        workspace.start_plugins(cx);
        workspace.restore_view();
        workspace.look_at_frozen();
        cx.on_app_quit(|this, _| {
            this.save_view();
            async { crate::recovery::end_session() }
        })
        .detach();
        workspace.start_autosave(cx);
        workspace.refresh_places();
        workspace.remember_project();
        workspace.find_moved_samples(cx);
        workspace.collect_wanted_processing();
        if let Some(error) = audio_error {
            workspace.notify_device(error, cx);
        }
        workspace
    }

    /// Periodic audio housekeeping: frees what the engine has finished with, warns about
    /// dropouts, and returns the audio thread's peak load in percent (the top bar's CPU
    /// meter), or `None` without an engine.
    pub(crate) fn poll_audio(&mut self, cx: &mut Context<'_, Self>) -> Option<f32> {
        if let Some(lost) = self
            .transport
            .audio()
            .filter(|audio| audio.is_lost())
            .map(|audio| audio.stream.device.name.clone())
        {
            // Unplugged: playback stops, and never goes on by itself on other speakers.
            if self.transport.is_playing() {
                self.toggle_playback();
            }
            let notice = match self.restart_audio() {
                Ok(name) => tr_format!(
                    "{lost} was disconnected; playback stopped. Play uses {name}.",
                    lost = lost,
                    name = name
                ),
                Err(error) => tr_format!(
                    "{lost} was disconnected; playback stopped. {trouble}",
                    lost = lost,
                    trouble = crate::audio_sheet::output_trouble(&self.audio_settings, &error)
                ),
            };
            self.notify_device(notice, cx);
            self.refresh_audio_devices(cx);
        }
        self.watch_chosen_device(cx);
        self.poll_audio_input(cx);
        self.poll_recording(cx);
        self.go_on_after_take(cx);
        self.poll_track_inputs();
        self.poll_frozen(cx);
        // Here and not only after an edit: a song just opened, and an engine just started on
        // another device, wait for their stretched and pitched files too.
        self.collect_wanted_processing();
        let audio = self.transport.audio_mut()?;
        audio.engine.collect_garbage();
        let telemetry = audio.engine.telemetry();
        let load = telemetry.take_load() * 100.0;
        let xruns = telemetry.xruns();
        let buffer = audio.stream.config.buffer_frames;
        if xruns > self.reported_xruns {
            self.reported_xruns = xruns;
            self.notify_user(
                tr_format!(
                    "Audio dropout ({xruns} so far). The project needs more than a \
                     {buffer}-frame buffer allows.",
                    xruns = xruns,
                    buffer = buffer
                ),
                cx,
            );
        }
        Some(load)
    }

    /// Closes the device and opens the one the settings choose, keeping playback going.
    /// Returns the name of the device now playing.
    pub(crate) fn restart_audio(&mut self) -> Result<String, justice_audio::AudioError> {
        self.keep_take_timing();
        let position = self.transport.close_audio();
        match LiveAudio::start(&self.audio_settings, self.project.sample_rate) {
            Ok(audio) => {
                let name = audio.stream.device.name.clone();
                if self.audio_settings.device.is_some() {
                    let device = &audio.stream.device;
                    if self.audio_settings.remember_name(&device.id, &device.name) {
                        self.audio_settings.save().ok();
                    }
                }
                self.transport
                    .replace_audio(Some(audio), &self.project, position);
                self.reported_xruns = 0;
                Ok(name)
            }
            Err(error) => {
                self.transport.replace_audio(None, &self.project, position);
                Err(error)
            }
        }
    }

    /// The song's tempo map (kept by the transport with each change of the project).
    pub(crate) fn tempo_map(&self) -> Arc<justice_core::TempoMap> {
        Arc::clone(self.transport.map())
    }

    pub(crate) fn ticks_per_beat(&self) -> u64 {
        self.project.ticks_per_beat()
    }

    pub(crate) fn ticks_per_bar(&self) -> u64 {
        self.project.ticks_per_bar()
    }

    /// Length shown when fitting: the arrangement plus one bar, at least four bars.
    pub(crate) fn content_ticks(&self) -> u64 {
        let map = self.transport.map();
        let end = self.project.duration_ticks();
        (end + map.bar_length_at(end).max(1)).max(map.bar_start(4))
    }

    /// Height of the bottom dock: the shown tab's own, or the default; a filled editor's
    /// (`editor_height`), and never more than the window leaves.
    pub(crate) fn dock_height(&self) -> f32 {
        if self.editor_filled_now() {
            return crate::editor_height::filled_height(self.viewport_height)
                .max(f32::from(theme::DOCK_HEIGHT));
        }
        // One height for every tab: switching between Devices and an editor moves nothing
        // under the pointer.
        let least = f32::from(theme::DOCK_HEIGHT);
        let stored = self
            .dock_heights
            .get(&DOCK_HEIGHT_KEY)
            .copied()
            .unwrap_or(0.0)
            .max(least);
        if self.viewport_height > 0.0 {
            crate::editor_height::shown_height(
                stored,
                self.viewport_height,
                least,
                crate::editor_height::min_above(self.tempo_lane),
            )
        } else {
            stored
        }
    }

    /// The first EQ shown in the dock gives it the height its graph needs, unless it has one
    /// already. It keeps that height for the tracks without an EQ: the arrangement over it
    /// must not move with every track selected.
    fn make_room_for_eq(&mut self) {
        if self.panels.bottom_tab() == Some(PanelId::Devices) && self.eq_in_dock() {
            self.dock_heights
                .entry(DOCK_HEIGHT_KEY)
                .or_insert(f32::from(theme::EQ_DEVICES_HEIGHT));
        }
    }

    pub(crate) fn select_track(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index < self.project.tracks.len() {
            self.selected_track = Some(index);
            self.master_selected = false;
            self.selected_to_play = false;
            self.leave_range();
            self.also_selected = Arc::default();
            self.reveal_track(index);
            self.hosted.invalidate();
            cx.notify();
        }
    }

    /// Selects the track above or below, past those inside folded groups.
    fn step_track(&mut self, down: bool, cx: &mut Context<'_, Self>) {
        let hidden = justice_core::groups::inside_any(&self.project.tracks, &self.folded_groups);
        let shown = |index: &usize| !hidden[*index];
        let next = match self.selected_track.filter(|index| *index < hidden.len()) {
            None => (0..hidden.len()).find(shown),
            Some(index) if down => (index + 1..hidden.len()).find(shown),
            Some(index) => (0..index).rev().find(shown),
        };
        if let Some(index) = next.or(self.selected_track) {
            self.select_track(index, cx);
        }
    }

    /// Selects a track so that the keyboards play it, as arming and recording do. A time
    /// range keeps Delete and Ctrl+D: nobody chose the track for them.
    pub(crate) fn select_to_play(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let (selection, range_active) = (self.selection, self.range_active);
        self.select_track(index, cx);
        (self.selection, self.range_active) = (selection, range_active);
        self.selected_to_play = true;
    }

    /// Whether Delete and Ctrl+D may act on the selected track: says what to do when it is
    /// only selected to be played.
    fn track_was_chosen(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if self.selected_to_play {
            self.notify_user(
                tr("Nothing is selected: click a track's name first to delete or duplicate it."),
                cx,
            );
        }
        !self.selected_to_play
    }

    /// Selects a track and shows its device chain.
    pub(crate) fn open_track_devices(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.select_track(index, cx);
        self.panels.show(PanelId::Devices);
        cx.notify();
    }

    /// Something else is selected now (a track, a clip): the time range is dropped, unless
    /// it is the loop, which stays as the loop with the keys elsewhere.
    pub(crate) fn leave_range(&mut self) {
        let (selection, active) = range_after_leaving(self.selection, self.looping);
        self.selection = selection;
        self.range_active = active;
    }

    /// Sets the time selection; a looping transport follows it.
    pub(crate) fn set_selection(&mut self, selection: Option<(f64, f64)>) {
        self.selection = selection;
        self.range_active = selection.is_some();
        self.loop_picked_range = false;
        if self.looping {
            if selection.is_none() {
                self.looping = false;
            }
            self.transport.set_loop(selection);
        }
    }

    /// Loops the time selection, else the selected clips, else the whole song; or stops.
    pub(crate) fn toggle_loop(&mut self, cx: &mut Context<'_, Self>) {
        if !self.looping && self.selection.is_none() {
            self.selection = self.selected_clips_range().or(self.transport.song);
            self.loop_picked_range = self.selection.is_some();
            self.range_active = false;
        }
        if self.looping {
            self.looping = false;
            self.transport.set_loop(None);
            // A range the loop button chose goes with the loop, so the next press looks at
            // the clips again.
            // So does one a track or clip was selected after: it was kept only as the loop.
            if std::mem::take(&mut self.loop_picked_range) || !self.range_active {
                self.selection = None;
                self.range_active = false;
            }
        } else if let Some(selection) = self.selection {
            self.looping = true;
            self.transport.set_loop(Some(selection));
        } else {
            self.notify_user(
                tr("Nothing to loop yet: add a clip, or double-click on the timeline and drag."),
                cx,
            );
        }
        cx.notify();
    }

    /// What the loop commands say they do now: stop, or what [`Self::toggle_loop`] would loop.
    pub(crate) fn loop_label(&self) -> &'static str {
        if self.looping {
            tr("Stop looping")
        } else if self.selection.is_some() {
            tr("Loop selected time")
        } else if !self.clips.selection.is_empty() {
            tr("Loop selected clips")
        } else {
            tr("Loop the whole song")
        }
    }

    /// Whether the loop commands have anything to do: a loop to stop, or something to loop.
    pub(crate) fn can_toggle_loop(&self) -> bool {
        self.looping
            || self.selection.is_some()
            || !self.clips.selection.is_empty()
            || self.transport.song.is_some()
    }

    /// Loops the selected clips, whatever loops or is selected now.
    pub(crate) fn loop_selected_clips(&mut self, cx: &mut Context<'_, Self>) {
        let Some(range) = self.selected_clips_range() else {
            return;
        };
        self.selection = Some(range);
        // As when the loop button picks them: the range goes with the loop.
        self.loop_picked_range = true;
        self.range_active = false;
        self.looping = true;
        self.transport.set_loop(Some(range));
        cx.notify();
    }

    pub(crate) fn locate(&mut self, tick: f64, cx: &mut Context<'_, Self>) {
        if self.take.is_some() || self.note_take.is_some() {
            // Moving the playhead would end the take: only the marker moves.
            self.transport.marker_tick = tick.max(0.0);
        } else {
            self.transport.locate(tick);
        }
        cx.notify();
    }

    /// Shows a short message over the workspace for a few seconds.
    pub(crate) fn notify_user(
        &mut self,
        message: impl Into<SharedString>,
        cx: &mut Context<'_, Self>,
    ) {
        self.notify_user_for(message, Duration::from_secs(3), cx);
    }

    /// Shows a notice for longer: one about the audio device, worth reading in full.
    pub(crate) fn notify_device(
        &mut self,
        message: impl Into<SharedString>,
        cx: &mut Context<'_, Self>,
    ) {
        self.notify_user_for(message, Duration::from_secs(8), cx);
    }

    /// A save that failed: long enough to be seen, since quitting now would lose work.
    pub(crate) fn notify_not_saved(
        &mut self,
        error: &impl std::fmt::Display,
        cx: &mut Context<'_, Self>,
    ) {
        self.notify_user_for(
            tr_format!(
                "NOT saved, your changes are only in this window: {error}",
                error = error
            ),
            Duration::from_secs(20),
            cx,
        );
    }

    pub(crate) fn notify_user_for(
        &mut self,
        message: impl Into<SharedString>,
        shown: Duration,
        cx: &mut Context<'_, Self>,
    ) {
        self.toast = Some(message.into());
        self.toast_generation += 1;
        let generation = self.toast_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown).await;
            this.update(cx, |this, cx| {
                if this.toast_generation == generation {
                    this.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Applies an edit to the project and records it for undo.
    pub(crate) fn commit(&mut self, edit: Edit, coalesce: Coalesce, cx: &mut Context<'_, Self>) {
        if let Some(track) = crate::freezing::blocked(&self.project, &edit) {
            self.say_frozen(&track, cx);
            return;
        }
        let position = self.transport.position();
        let scope = Scope::of(&edit);
        let result = self
            .history
            .commit(Arc::make_mut(&mut self.project), edit, coalesce);
        self.after_project_change(position, scope);
        if let Err(error) = result {
            self.notify_user(tr_format!("Edit failed: {error}", error = error), cx);
        }
        cx.notify();
    }

    /// Keeps the playhead where it was when the tempo changes under it.
    pub(crate) fn after_project_change(&mut self, position: f64, scope: Scope) {
        // A track's header names the preset its synth plays, which a knob can change.
        let sounds = self.preset_names();
        let scope = Scope {
            arrangement: scope.arrangement || sounds != self.sound_names,
            ..scope
        };
        self.sound_names = sounds;
        self.revisions.bump(scope);
        self.refresh_waveforms();
        self.look_at_frozen();
        self.sync_plugins();
        self.hosted.invalidate();
        self.transport.project_changed(&self.project, position);
        self.collect_wanted_processing();
        self.end_stale_side();
        self.drop_stale_lanes();
        self.close_stale_editors();
        if self
            .selected_track
            .is_some_and(|index| index >= self.project.tracks.len())
        {
            self.selected_track = self.project.tracks.len().checked_sub(1);
        }
    }

    fn undo(&mut self, cx: &mut Context<'_, Self>) {
        // The tempo lane's pick is a place in its lists, which undo can change.
        self.tempo_pick = None;
        let position = self.transport.position();
        let scope = self.history.next_undo().map_or(Scope::ALL, Scope::of);
        let edit = self.history.next_undo().cloned();
        let tracks = self.project.tracks.clone();
        let result = self.history.undo(Arc::make_mut(&mut self.project));
        if let (Ok(Some(_)), Some(edit)) = (&result, &edit) {
            self.replay_plugin_edit(edit, false);
        }
        self.keep_selected_track(&tracks);
        self.after_project_change(position, scope);
        match result {
            Ok(Some(label)) => self.notify_user(tr_format!("Undo {label}", label = label), cx),
            Ok(None) => self.notify_user(tr("Nothing to undo"), cx),
            Err(error) => self.notify_user(tr_format!("Undo failed: {error}", error = error), cx),
        }
    }

    fn redo(&mut self, cx: &mut Context<'_, Self>) {
        self.tempo_pick = None;
        let position = self.transport.position();
        let scope = self.history.next_redo().map_or(Scope::ALL, Scope::of);
        let edit = self.history.next_redo().cloned();
        let tracks = self.project.tracks.clone();
        let result = self.history.redo(Arc::make_mut(&mut self.project));
        if let (Ok(Some(_)), Some(edit)) = (&result, &edit) {
            self.replay_plugin_edit(edit, true);
        }
        self.keep_selected_track(&tracks);
        self.after_project_change(position, scope);
        match result {
            Ok(Some(label)) => self.notify_user(tr_format!("Redo {label}", label = label), cx),
            Ok(None) => self.notify_user(tr("Nothing to redo"), cx),
            Err(error) => self.notify_user(tr_format!("Redo failed: {error}", error = error), cx),
        }
    }

    /// Asks where to save the project: the name typed becomes the project's folder and its
    /// document (`Name/Name.jstc`), with its samples, backups and renders folders.
    /// Save as, or the first save: Justice's own save panel (name template, folder).
    pub(crate) fn run_save_as(&mut self, cx: &mut Context<'_, Self>) {
        self.open_save_panel(cx);
    }

    /// Saves the project as a new folder at `path`, named after its last part. A project
    /// folder that is already there is asked about first, then (`replace`) saved over: its
    /// document is backed up like on any save.
    pub(crate) fn save_into(
        &mut self,
        path: std::path::PathBuf,
        replace: bool,
        cx: &mut Context<'_, Self>,
    ) {
        // "Song" or "Song.jstc": either way the folder and the document are "Song".
        let root = if path.extension().is_some_and(|ext| ext == "jstc") {
            path.with_extension("")
        } else {
            path
        };
        let Some(name) = root
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
        else {
            self.after_save = None;
            self.notify_user(tr("Give the project a name to save it."), cx);
            return;
        };
        let exists = ProjectStore::open(&root).is_ok();
        let same = self
            .store
            .as_ref()
            .is_some_and(|store| store.root().canonicalize().ok() == root.canonicalize().ok());
        if exists && same {
            // Save as onto the open project: an ordinary save.
            self.save(cx);
            if let Some(next) = self.after_save.take() {
                self.go_on(next, cx);
            }
            return;
        }
        if exists && !replace {
            self.pending_open = Some(crate::projects::Opening::Replace(root));
            cx.notify();
            return;
        }
        self.hosted
            .host
            .store_states(Arc::make_mut(&mut self.project));
        let mut project = (*self.project).clone();
        project.name = name.clone();
        let previous = self.store.as_ref().map(|store| store.root().to_path_buf());
        let task = cx.background_executor().spawn({
            let root = root.clone();
            async move {
                let store = if replace {
                    let (store, _) = ProjectStore::open(&root)?;
                    store.save(&project)?;
                    store
                } else {
                    ProjectStore::save_as(&root, &project)?
                };
                if let Some(previous) = previous {
                    store.copy_samples_from(&previous)?;
                }
                let mut project = project;
                if !crate::sample_files::collect_into(&mut project, store.root()).is_empty() {
                    store.save(&project)?;
                }
                Ok::<_, justice_project::ProjectError>((store, project))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok((store, project)) => {
                    let current = Arc::make_mut(&mut this.project);
                    current.name = project.name;
                    current.tracks = project.tracks;
                    crate::recovery::begin_session(Some(store.root()), None);
                    // Saved as a project now: its unsaved-session backup is not needed.
                    crate::recovery::unsaved_backups().remove(&this.autosave.session);
                    this.store = Some(Arc::new(store));
                    // Samples were copied in under new names: their waveforms and the
                    // engine's buffers are looked up by those names.
                    let position = this.transport.position();
                    this.after_project_change(position, Scope::ALL);
                    this.remember_project();
                    this.history.mark_saved();
                    this.notify_user(tr_format!("Saved as {place}", place = root.display()), cx);
                    if let Some(next) = this.after_save.take() {
                        this.go_on(next, cx);
                    }
                }
                Err(error) => {
                    this.after_save = None;
                    this.notify_not_saved(&error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<'_, Self>) {
        let Some(store) = self.store.clone() else {
            // Not saved yet: ask for a name and a place.
            self.run_save_as(cx);
            return;
        };
        // Plugins keep their settings themselves: read them into the project first.
        self.hosted
            .host
            .store_states(Arc::make_mut(&mut self.project));
        let mut project = (*self.project).clone();
        self.history.mark_saved();
        cx.notify();
        // Samples linked from elsewhere are copied in, so the project keeps working when
        // they move.
        let task = cx.background_executor().spawn(async move {
            let renamed = crate::sample_files::collect_into(&mut project, store.root());
            store.save(&project).map(|()| renamed)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(renamed) => {
                    if !renamed.is_empty() {
                        // Not an edit: the saved file already says the same.
                        Arc::make_mut(&mut this.project)
                            .rename_samples(|source| renamed.get(source).cloned());
                        let position = this.transport.position();
                        this.after_project_change(position, Scope::ALL);
                    }
                    this.save_view();
                    this.notify_user(tr("Saved"), cx);
                }
                Err(error) => {
                    this.history.mark_unsaved();
                    this.notify_not_saved(&error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn toggle_playback(&mut self) {
        if self.transport.is_playing() {
            self.transport.stop();
            // The playhead goes back to the start marker: if following playback scrolled
            // that off screen, bring it back, a bar in from the left edge when possible.
            let marker = self.transport.marker_tick;
            if self.app_settings.follow_cursor
                && !self.follow_paused
                && let Some(width) = self.timeline_width()
            {
                let visible = f64::from(width / self.timeline.px_per_tick);
                let scroll = self.timeline.scroll_tick;
                if marker < scroll || marker > scroll + visible {
                    let bar = self.transport.map().bar_length_at(marker.max(0.0) as u64) as f64;
                    self.timeline.scroll_tick = (marker - bar).max(0.0);
                }
            }
        } else {
            // A note the pointer is auditioning stops: playback is not previewed.
            self.audition(None);
            self.transport.play_from(self.transport.marker_tick);
        }
    }

    fn zoom_to_fit(&mut self, width: f32) {
        let ticks = self.content_ticks() as f32;
        if width > 0.0 && ticks > 0.0 {
            let current = self.timeline.px_per_tick;
            self.timeline.scroll_tick = 0.0;
            self.timeline
                .zoom_at(width / ticks / current, 0.0, TICKS_PER_QUARTER);
            self.timeline.scroll_tick = 0.0;
        }
    }

    fn timeline_width(&self) -> Option<f32> {
        self.timeline_bounds
            .0
            .get()
            .map(|bounds| f32::from(bounds.size.width))
    }

    /// Runs a command from a key binding, a button or the command palette.
    pub(crate) fn run_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        match command {
            Command::Save => self.save(cx),
            Command::SaveAs => self.run_save_as(cx),
            Command::Quit => {
                self.request_quit(cx);
            }
            Command::Undo => self.undo(cx),
            Command::Redo => self.redo(cx),
            Command::PlayStop => {
                if self.transport.is_playing() || self.output_is_here(cx) {
                    self.toggle_playback();
                }
            }
            Command::Continue => {
                if !self.transport.is_playing() && self.output_is_here(cx) {
                    self.transport.play_from(self.transport.stopped_tick);
                }
            }
            Command::ReturnToStart => {
                self.locate(0.0, cx);
                self.timeline.scroll_tick = 0.0;
            }
            Command::ToggleRecord => self.toggle_recording(cx),
            Command::TogglePunch => self.toggle_punch(cx),
            Command::SetPunchFromSelection => self.set_punch_from_selection(cx),
            Command::ToggleLoopTakes => self.toggle_loop_takes(cx),
            Command::ToggleLoop => self.toggle_loop(cx),
            Command::ToggleMetronome => {
                let on = !self.transport.metronome;
                self.transport.set_metronome(on);
                self.app_settings.metronome = on;
                self.app_settings.save();
                self.notify_user(
                    if on {
                        tr("Metronome on")
                    } else {
                        tr("Metronome off")
                    },
                    cx,
                );
            }
            Command::ToggleFollow => {
                let on = !self.app_settings.follow_cursor;
                self.app_settings.follow_cursor = on;
                self.app_settings.save();
                self.follow_paused = false;
                cx.notify();
            }
            Command::TogglePanel(id) => {
                self.panels.toggle(id);
                if id == PanelId::PianoRoll {
                    self.piano_opened();
                }
            }
            Command::TogglePlacement(id) => self.panels.toggle_placement(id),
            Command::ZoomIn | Command::ZoomOut => {
                let factor = if command == Command::ZoomIn {
                    1.5
                } else {
                    1.0 / 1.5
                };
                let anchor = self.timeline_width().unwrap_or(0.0) / 2.0;
                self.auto_fit = false;
                self.timeline.zoom_at(factor, anchor, TICKS_PER_QUARTER);
            }
            Command::ZoomToFit => {
                self.auto_fit = true;
                self.fit_width = None;
            }
            Command::OpenCommandPalette => self.open_palette(Mode::Commands, window, cx),
            Command::ShowShortcuts => self.open_palette(Mode::Shortcuts, window, cx),
            Command::AudioSettings => {
                self.open_settings(crate::settings::SettingsPage::Audio, window, cx);
            }
            Command::Preferences => {
                self.open_settings(crate::settings::SettingsPage::Look, window, cx);
            }
            Command::Export => self.open_export(window, cx),
            Command::ImportMidi => self.prompt_import_midi(cx),
            Command::ExportMidi => self.export_song_midi(cx),
            Command::OpenProject => self.prompt_open_project(cx),
            Command::NewProject => self.request_new_project(cx),
            Command::SaveAsTemplate => self.open_template_panel(cx),
            Command::Backups => self.open_backups(cx),
            Command::UndoHistory => self.open_undo_history(cx),
            Command::LoopsFollowTempo => self.loops_follow_tempo(cx),
            Command::AddMarker => self.add_marker(cx),
            Command::FillEditor => self.toggle_editor_fill(cx),
            Command::NextMarker => self.jump_to_marker(true, cx),
            Command::PreviousMarker => self.jump_to_marker(false, cx),
            Command::PluginManager => {
                self.open_settings(crate::settings::SettingsPage::PlugIns, window, cx);
            }
            // Delete acts in the focused pane: the piano roll's selected notes; the
            // arrangement's selected clips, else its selected track.
            Command::DeleteNotes => match self.pane {
                Pane::Panel(PanelId::PianoRoll) if self.has_selected_notes() => {
                    self.delete_selected_notes(cx);
                }
                Pane::Arrangement if self.tempo_pick().is_some() => {
                    self.delete_tempo_pick(cx);
                }
                Pane::Arrangement if self.time_has_keys() => self.delete_time(cx),
                Pane::Arrangement | Pane::Panel(PanelId::Mixer) => {
                    if self.clips.selection.is_empty() {
                        if self.track_was_chosen(cx) {
                            self.delete_selected_track(cx);
                        }
                    } else {
                        self.delete_selected_clips(cx);
                    }
                }
                _ => {}
            },
            Command::DeleteClips => self.delete_selected_clips(cx),
            Command::DuplicateTime => self.duplicate_time(cx),
            Command::DeleteTime => self.delete_time(cx),
            Command::InsertTime => self.insert_time(cx),
            Command::InsertBar => self.insert_bar(cx),
            Command::SplitClips => self.split_clips_at_playhead(cx),
            Command::GlueClips => self.glue_selected_clips(cx),
            Command::TogglePaint => self.toggle_paint(cx),
            Command::ToggleFold => self.toggle_fold(cx),
            // The piano roll has its own tool, picked with the same keys while it has them.
            Command::SetTool(tool) if self.notes_have_keys() => self.set_piano_tool(tool, cx),
            Command::SetTool(tool) => self.set_tool(tool, cx),
            Command::ToggleAutomation => self.toggle_automation_view(cx),
            // Ctrl+D, like Delete, acts on what is selected in the focused pane: the piano
            // roll's notes; the arrangement's clips, else its selected tracks.
            Command::Duplicate => match self.pane {
                Pane::Panel(PanelId::PianoRoll) => {
                    self.duplicate_selected_notes(cx);
                }
                Pane::Arrangement if self.time_has_keys() => self.duplicate_time(cx),
                Pane::Arrangement | Pane::Panel(PanelId::Mixer) => {
                    if self.clips.selection.is_empty() {
                        if self.track_was_chosen(cx) {
                            self.duplicate_selected_tracks(cx);
                        }
                    } else {
                        self.duplicate_selected_clips(cx);
                    }
                }
                _ => {}
            },
            Command::Cut => self.cut_selected(cx),
            Command::Copy => {
                self.copy_selected(cx);
            }
            Command::Paste => self.paste(cx),
            Command::Quantize => self.quantize_notes(cx),
            Command::QuantizeLengths => {
                self.edit_notes(crate::piano_roll::NoteEdit::QuantizeLengths, cx)
            }
            Command::Legato => self.edit_notes(crate::piano_roll::NoteEdit::Legato, cx),
            Command::RollNotes => self.open_roll_panel(cx),
            Command::FillSteps => self.open_fill_panel(None, cx),
            Command::AddTrack => self.add_track(cx),
            Command::AddAudioTrack => self.add_audio_track(cx),
            Command::AddReturnTrack => self.add_return_track(cx),
            Command::DeleteTrack => self.delete_selected_track(cx),
            Command::DuplicateTrack => self.duplicate_selected_tracks(cx),
            Command::GroupTracks => self.group_selected_tracks(cx),
            Command::ClearSelection => {
                // Esc first answers "unsaved changes" with Cancel, then ends a sample's
                // preview, then clears selections.
                if self.pending_open.take().is_some() {
                    cx.notify();
                } else if self.tap.is_open() {
                    self.close_tap_panel(cx);
                } else if self.template_panel.is_some() {
                    self.close_template_panel(cx);
                } else if self.save_panel.is_some() {
                    self.close_save_panel(cx);
                } else if self.backups.is_some() {
                    self.close_backups(cx);
                } else if self.undo_history_open {
                    self.close_undo_history(cx);
                } else if self.settings_page.is_some() {
                    self.close_settings(window, cx);
                } else if self.side.is_some() {
                    self.close_side(false, cx);
                } else if self.previewing.is_some() {
                    self.stop_preview(cx);
                } else {
                    self.clear_selection(cx);
                }
            }
            Command::SelectAllNotes => self.select_all_notes(cx),
            Command::SelectAllClips => self.select_all_clips(cx),
            Command::ToggleComputerKeys => self.toggle_computer_keys(cx),
            Command::ToggleTempoLane => self.toggle_tempo_lane(cx),
            Command::ToggleTimeFormat => {
                self.time_format = match self.time_format {
                    TimeFormat::Bars => TimeFormat::Clock,
                    TimeFormat::Clock => TimeFormat::Bars,
                };
            }
        }
        // Keep keyboard focus on the workspace unless a command opened something else.
        if self.palette.is_none()
            && self.audio_sheet.is_none()
            && !self.preferences_open
            && !self.export_open
            && !self.focus.is_focused(window)
        {
            window.focus(&self.focus);
        }
        cx.notify();
    }

    /// Every command, grouped, as the command palette lists them.
    pub(crate) fn command_entries(&self) -> Vec<Entry> {
        let entry = |group, label: SharedString, command, enabled| Entry {
            command: Some(command),
            group,
            label,
            shortcut: shortcut_for(command),
            enabled,
        };
        let undo = self.history.undo_label();
        let redo = self.history.redo_label();
        let mut entries = vec![
            entry("Project", tr("Save").into(), Command::Save, true),
            entry("Project", tr("Save as…").into(), Command::SaveAs, true),
            entry("Project", tr("Quit").into(), Command::Quit, true),
            entry(
                "Edit",
                undo.map_or(tr("Undo").into(), |step| {
                    tr_format!("Undo {step}", step = tr(step)).into()
                }),
                Command::Undo,
                undo.is_some(),
            ),
            entry(
                "Edit",
                redo.map_or(tr("Redo").into(), |step| {
                    tr_format!("Redo {step}", step = tr(step)).into()
                }),
                Command::Redo,
                redo.is_some(),
            ),
            entry(
                "Transport",
                if self.transport.is_playing() {
                    tr("Stop").into()
                } else {
                    tr("Play").into()
                },
                Command::PlayStop,
                true,
            ),
            entry(
                "Transport",
                tr("Continue from Stop Position").into(),
                Command::Continue,
                !self.transport.is_playing(),
            ),
            entry(
                "Transport",
                tr("Return to Start").into(),
                Command::ReturnToStart,
                true,
            ),
            entry(
                "Transport",
                tr("Add Marker").into(),
                Command::AddMarker,
                true,
            ),
            entry(
                "Transport",
                tr("Next Marker").into(),
                Command::NextMarker,
                !self.project.markers.is_empty(),
            ),
            entry(
                "Transport",
                tr("Previous Marker").into(),
                Command::PreviousMarker,
                !self.project.markers.is_empty(),
            ),
            entry(
                "Transport",
                if self.take.is_some() || self.note_take.is_some() {
                    tr("Stop Recording").into()
                } else {
                    tr("Record").into()
                },
                Command::ToggleRecord,
                true,
            ),
            entry(
                "Transport",
                if self.project.punch.is_some() {
                    tr("Clear Punch Range").into()
                } else {
                    tr("Punch In/Out").into()
                },
                Command::TogglePunch,
                self.project.punch.is_some()
                    || self.selection.is_some()
                    || self.transport.loop_range.is_some(),
            ),
            entry(
                "Transport",
                tr("Set Punch from Selection").into(),
                Command::SetPunchFromSelection,
                self.selection.is_some(),
            ),
            entry(
                "Transport",
                if self.loop_takes {
                    tr("Loop Recording Off (Record Straight On)").into()
                } else {
                    tr("Loop Recording On (A Take Each Pass)").into()
                },
                Command::ToggleLoopTakes,
                true,
            ),
            entry(
                "Transport",
                if self.looping {
                    tr("Stop Looping").into()
                } else {
                    tr("Loop Selection").into()
                },
                Command::ToggleLoop,
                self.can_toggle_loop(),
            ),
            entry(
                "Transport",
                if self.transport.metronome {
                    tr("Metronome Off").into()
                } else {
                    tr("Metronome On").into()
                },
                Command::ToggleMetronome,
                true,
            ),
            entry(
                "Transport",
                if self.app_settings.follow_cursor {
                    tr("Stop Following the Cursor").into()
                } else {
                    tr("Follow the Cursor").into()
                },
                Command::ToggleFollow,
                true,
            ),
        ];

        entries.push(entry(
            "Panels",
            if self.editor_filled_now() {
                tr("Editor Back to Its Height").into()
            } else {
                tr("Fill the Arrangement with the Editor").into()
            },
            Command::FillEditor,
            self.panels
                .bottom_tab()
                .is_some_and(crate::editor_height::is_editor),
        ));
        for id in PanelId::ALL {
            let visible = self.panels.is_visible(id);
            entries.push(entry(
                "Panels",
                if visible {
                    tr_format!("Hide {panel}", panel = tr(id.title()))
                } else {
                    tr_format!("Show {panel}", panel = tr(id.title()))
                }
                .into(),
                Command::TogglePanel(id),
                true,
            ));
            if id.can_float() {
                let floating = self.panels.get(id).placement == Placement::Floating;
                entries.push(entry(
                    "Panels",
                    if floating {
                        tr_format!("Dock {panel}", panel = tr(id.title()))
                    } else {
                        tr_format!("Float {panel}", panel = tr(id.title()))
                    }
                    .into(),
                    Command::TogglePlacement(id),
                    true,
                ));
            }
        }

        entries.extend([
            entry(
                "Settings",
                tr("Audio Settings").into(),
                Command::AudioSettings,
                true,
            ),
            entry(
                "Settings",
                tr("Preferences").into(),
                Command::Preferences,
                true,
            ),
            entry(
                "Settings",
                tr("Plug-in Manager").into(),
                Command::PluginManager,
                true,
            ),
            entry(
                "Project",
                tr("New Project").into(),
                Command::NewProject,
                true,
            ),
            entry(
                "Project",
                tr("Open Project…").into(),
                Command::OpenProject,
                true,
            ),
            entry(
                "Project",
                tr("Import MIDI file…").into(),
                Command::ImportMidi,
                true,
            ),
            entry(
                "Project",
                tr("Export song as MIDI…").into(),
                Command::ExportMidi,
                true,
            ),
            entry("Project", tr("Export…").into(), Command::Export, true),
            entry(
                "Edit",
                tr("Undo History…").into(),
                Command::UndoHistory,
                true,
            ),
            entry(
                "Edit",
                tr("Loops Follow the Tempo").into(),
                Command::LoopsFollowTempo,
                true,
            ),
            entry(
                "Transport",
                if self.keys.enabled {
                    tr("Stop Computer Keyboard").into()
                } else {
                    tr("Play from Computer Keyboard").into()
                },
                Command::ToggleComputerKeys,
                true,
            ),
            entry(
                "Edit",
                tr("Delete Notes").into(),
                Command::DeleteNotes,
                self.has_selected_notes(),
            ),
            entry(
                "Edit",
                tr("Delete Clips").into(),
                Command::DeleteClips,
                !self.clips.selection.is_empty(),
            ),
            entry(
                "Edit",
                tr("Duplicate Time (Every Track)").into(),
                Command::DuplicateTime,
                self.selection.is_some(),
            ),
            entry(
                "Edit",
                tr("Delete Time (Every Track)").into(),
                Command::DeleteTime,
                self.selection.is_some(),
            ),
            entry(
                "Edit",
                tr("Insert Empty Time").into(),
                Command::InsertTime,
                self.selection.is_some(),
            ),
            entry(
                "Edit",
                tr("Insert a Bar at the Playhead").into(),
                Command::InsertBar,
                true,
            ),
            entry(
                "Edit",
                tr("Split Clips at Playhead").into(),
                Command::SplitClips,
                true,
            ),
            entry(
                "Edit",
                tr("Glue Clips").into(),
                Command::GlueClips,
                self.clips.selection.len() > 1,
            ),
            entry(
                "Edit",
                tr("Cut").into(),
                Command::Cut,
                self.has_selected_notes() || !self.clips.selection.is_empty(),
            ),
            entry(
                "Edit",
                tr("Copy").into(),
                Command::Copy,
                self.has_selected_notes() || !self.clips.selection.is_empty(),
            ),
            entry(
                "Edit",
                tr("Paste").into(),
                Command::Paste,
                !matches!(self.clipboard, crate::clipboard::Clipboard::Empty),
            ),
            entry(
                "Edit",
                tr("Duplicate").into(),
                Command::Duplicate,
                self.has_selected_notes() || !self.clips.selection.is_empty(),
            ),
            entry(
                "Edit",
                if self.has_selected_notes() {
                    tr("Quantize Selected Notes").into()
                } else {
                    tr("Quantize Notes").into()
                },
                Command::Quantize,
                self.piano_clip().is_some() && self.panels.is_visible(PanelId::PianoRoll),
            ),
            entry(
                "Edit",
                tr("Quantize Note Lengths").into(),
                Command::QuantizeLengths,
                self.piano_clip().is_some() && self.panels.is_visible(PanelId::PianoRoll),
            ),
            entry(
                "Edit",
                tr("Legato").into(),
                Command::Legato,
                self.piano_clip().is_some() && self.panels.is_visible(PanelId::PianoRoll),
            ),
            entry(
                "Edit",
                tr("Roll Selected Notes…").into(),
                Command::RollNotes,
                self.has_selected_notes() && self.panels.is_visible(PanelId::PianoRoll),
            ),
            entry(
                "Edit",
                tr("Fill Steps…").into(),
                Command::FillSteps,
                self.step_clip().is_some() && self.panels.is_visible(PanelId::Sequencer),
            ),
            entry(
                "Edit",
                tr("Clear Selection").into(),
                Command::ClearSelection,
                true,
            ),
            entry(
                "Track",
                tr("Add Instrument Track").into(),
                Command::AddTrack,
                true,
            ),
            entry(
                "Track",
                tr("Add Audio Track").into(),
                Command::AddAudioTrack,
                true,
            ),
            entry(
                "Track",
                tr("Add Return Track").into(),
                Command::AddReturnTrack,
                true,
            ),
            entry(
                "Track",
                tr("Delete Track").into(),
                Command::DeleteTrack,
                self.selected_track.is_some(),
            ),
            entry(
                "Track",
                tr("Duplicate Track").into(),
                Command::DuplicateTrack,
                self.selected_track.is_some(),
            ),
            entry(
                "Track",
                tr("Group Selected Tracks").into(),
                Command::GroupTracks,
                self.selected_track.is_some(),
            ),
            entry(
                "Edit",
                tr("Select All Clips").into(),
                Command::SelectAllClips,
                true,
            ),
            entry(
                "Edit",
                tr("Select All Notes").into(),
                Command::SelectAllNotes,
                self.piano_clip().is_some() && self.panels.is_visible(PanelId::PianoRoll),
            ),
            entry("View", tr("Zoom In").into(), Command::ZoomIn, true),
            entry("View", tr("Zoom Out").into(), Command::ZoomOut, true),
            entry("View", tr("Zoom to Fit").into(), Command::ZoomToFit, true),
            entry(
                "View",
                if self.tempo_lane {
                    tr("Hide Tempo Lane").into()
                } else {
                    tr("Show Tempo Lane").into()
                },
                Command::ToggleTempoLane,
                true,
            ),
            entry(
                "View",
                match self.time_format {
                    TimeFormat::Bars => tr("Show Time as Minutes and Seconds").into(),
                    TimeFormat::Clock => tr("Show Time as Bars and Beats").into(),
                },
                Command::ToggleTimeFormat,
                true,
            ),
            entry(
                "Help",
                tr("Keyboard Shortcuts").into(),
                Command::ShowShortcuts,
                true,
            ),
        ]);
        entries
    }

    /// Every shortcut, as the shortcuts guide lists them.
    /// Each group's rows together, in the order the groups first appear (one heading each).
    pub(crate) fn shortcut_entries(&self) -> Vec<Entry> {
        grouped(SHORTCUTS)
            .into_iter()
            .map(|shortcut| Entry {
                command: shortcut.command,
                group: shortcut.group,
                label: tr(shortcut.action).into(),
                shortcut: Some(shortcut.keys),
                enabled: true,
            })
            .collect()
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        // The markers' "+" goes when the pointer leaves their lane, also onto a panel that
        // lies over the timeline and keeps it from seeing the move.
        if self.marker_plus.is_some()
            && !self.timeline_bounds.0.get().is_some_and(|bounds| {
                bounds.contains(&event.position)
                    && event.position.y - bounds.origin.y < gpui::px(crate::ruler::MARKER_LANE)
            })
        {
            self.marker_plus = None;
            cx.notify();
        }
        self.track_fade_hover(event.position, cx);
        let Some(drag) = self.drag else { return };
        if event.pressed_button != Some(drag.button()) {
            self.drag = None;
            return;
        }
        match drag {
            Drag::Cursor | Drag::Select { .. } => self.drag_timeline(event, cx),
            Drag::Marker { .. } => self.drag_marker(event, cx),
            Drag::TempoLane { .. } => self.drag_tempo_lane(event, cx),
            Drag::Bars { .. } => self.drag_bars(event, cx),
            Drag::Notes { .. } => self.drag_piano(event, cx),
            Drag::ControlPoint {
                control,
                tick,
                committed,
            } => self.drag_control_point(
                (control, tick, committed),
                event.position,
                event.modifiers.alt,
                cx,
            ),
            Drag::Clips { .. } => self.drag_clips(event, cx),
            Drag::Take { .. } => self.drag_take(event, cx),
            Drag::Audio { what, committed } => {
                self.drag_audio_editor(what, committed, event, cx);
            }
            Drag::Slice { at, last_lane } => self.drag_slice(at, last_lane, event, cx),
            Drag::Crossfade {
                clip,
                edge,
                fixed,
                committed,
            } => {
                if let Some(bounds) = self.timeline_bounds.0.get() {
                    let x = f32::from(event.position.x - bounds.origin.x);
                    let tick = self.timeline.x_to_tick(x).max(0.0).round() as u64;
                    if self.drag_crossfade((clip, edge, fixed), tick, committed, cx) {
                        self.drag = Some(Drag::Crossfade {
                            clip,
                            edge,
                            fixed,
                            committed: true,
                        });
                    }
                }
            }
            Drag::ClipFade {
                clip,
                fade_in,
                committed,
            } => self.drag_clip_fade(clip, fade_in, committed, event, cx),
            Drag::MuteClips { muted, .. } => self.drag_mute(muted, event, cx),
            Drag::SliceNotes { at, last_pitch } => {
                self.drag_slice_notes(at, last_pitch, event, cx);
            }
            Drag::MuteNotes { muted } => self.drag_mute_notes(muted, event, cx),
            Drag::Automation {
                lane,
                param,
                tick,
                committed,
            } => self.drag_automation(lane, param, tick, committed, event, cx),
            Drag::AutomationBend {
                lane,
                param,
                tick,
                start_y,
                start_curve,
                committed,
            } => self.drag_bend(
                lane,
                param,
                tick,
                start_y,
                start_curve,
                committed,
                event,
                cx,
            ),
            Drag::Minimap { which, grab, span } => {
                self.drag_minimap(which, grab, span, event, cx);
            }
            Drag::DrawClip { .. } => self.drag_draw_clip(event, cx),
            Drag::RollKnob { start_y, start } => self.drag_roll_knob(start_y, start, event, cx),
            Drag::FillKnob {
                knob,
                start_y,
                start,
            } => self.drag_fill_knob(knob, (start_y, start), event, cx),
            Drag::QuantizeKnob {
                knob,
                start_y,
                start,
            } => self.drag_quantize_knob(knob, (start_y, start), event, cx),
            Drag::StrumKnob {
                knob,
                start_y,
                start,
            } => self.drag_strum_knob(knob, (start_y, start), event, cx),
            Drag::ClipBox { .. } => self.drag_clip_box(event, cx),
            Drag::ResizeDock {
                start_y,
                start_height,
            } => {
                let min = f32::from(theme::DOCK_HEIGHT);
                // Room above for the top bar and a whole track, under the tempo lane too.
                let max = f32::from(window.viewport_size().height)
                    - crate::editor_height::min_above(self.tempo_lane);
                let height =
                    (start_height - f32::from(event.position.y - start_y)).clamp(min, max.max(min));
                self.dock_heights.insert(DOCK_HEIGHT_KEY, height);
                cx.notify();
            }
            Drag::Value { .. } => self.drag_value(event, cx),
            Drag::Param { .. } => self.drag_param(event.position, event.modifiers.shift, cx),
            Drag::EqBand(drag) => self.drag_eq_band(drag, event, cx),
            Drag::SynthGraph(drag) => self.drag_synth_graph(drag, event, cx),
            Drag::Swing { .. } => self.drag_swing(event.position, cx),
            Drag::SampleEdge {
                param,
                left,
                width,
                committed,
            } => {
                let value = (f64::from(f32::from(event.position.x - left))
                    / f64::from(f32::from(width).max(1.0)))
                .clamp(0.0, 1.0);
                let coalesce = if committed {
                    Coalesce::WithPrevious
                } else {
                    Coalesce::No
                };
                let changed = self.set_param(param, value, coalesce, cx);
                self.drag = Some(Drag::SampleEdge {
                    param,
                    left,
                    width,
                    committed: committed || changed,
                });
            }
            Drag::SliceMarker {
                index,
                marker,
                left,
                width,
                committed,
            } => {
                let at = f32::from(event.position.x - left) / f32::from(width).max(1.0);
                let coalesce = if committed {
                    Coalesce::WithPrevious
                } else {
                    Coalesce::No
                };
                let changed = self.move_slice_marker(index, marker, at, coalesce, cx);
                self.drag = Some(Drag::SliceMarker {
                    index,
                    marker,
                    left,
                    width,
                    committed: committed || changed,
                });
            }
            Drag::PluginParam { .. } => {
                self.drag_plugin_param(event.position.y, event.modifiers.shift, cx);
            }
            Drag::MovePanel {
                id,
                start_mouse,
                start_origin,
            } => {
                let area = self.floating_area(window);
                self.panels
                    .move_to(id, start_origin + (event.position - start_mouse), area);
                cx.notify();
            }
            Drag::ResizePanel {
                id,
                start_mouse,
                start_size,
            } => {
                let delta = event.position - start_mouse;
                let area = self.floating_area(window);
                self.panels.resize_to(
                    id,
                    size(start_size.width + delta.x, start_size.height + delta.y),
                    area,
                );
                cx.notify();
            }
        }
    }

    /// The project as seen by a region that redraws when `revision` changes.
    fn project_ref(&self, revision: u64) -> ProjectRef {
        ProjectRef {
            project: self.project.clone(),
            revision,
        }
    }

    fn clock_props(&self, position: f64) -> ClockProps {
        ClockProps::at(
            position,
            self.time_format,
            self.transport.map(),
            self.transport.is_playing(),
        )
    }

    fn top_bar_props(&self, clock: Entity<Region<ClockProps>>) -> TopBarProps {
        // The tempo and signature at the playhead (or where a gesture on them began).
        let (time, tempo_segment, meter) = self.field_segments();
        let signature = time.signature_of(meter);
        let tempo = time.tempo_of(tempo_segment);
        let has_changes = !time.tempo_changes.is_empty() || !time.signature_changes.is_empty();
        let segments_from = has_changes.then(|| {
            let map = time.map();
            let tempo_bar =
                tempo_segment.map_or(0, |index| map.bar_beat(time.tempo_changes[index].tick).bar);
            let meter_bar = meter.map_or(0, |index| time.signature_changes[index].bar);
            (tempo_bar + 1, meter_bar + 1)
        });
        let shown = self.clock_props(self.transport.position());
        TopBarProps {
            clock_text: shown.letters(),
            // The example song goes by the J alone.
            name: match self.project.name.as_str() {
                "Justice Demo" => SharedString::default(),
                name => name.to_owned().into(),
            },
            unsaved: self.history.is_dirty(),
            keys: self.keys.enabled.then(|| {
                format!(
                    "{} · {}",
                    crate::computer_keys::pitch_name(self.keys.base),
                    self.keys.velocity
                )
                .into()
            }),
            keyboard: self.keys.enabled.then(|| {
                format!(
                    "{}–{} · {}",
                    crate::computer_keys::pitch_name(self.keys.base),
                    crate::computer_keys::pitch_name(
                        self.keys
                            .base
                            .saturating_add(crate::computer_keys::SPAN)
                            .min(127),
                    ),
                    self.keys.velocity
                )
                .into()
            }),
            playing: self.transport.is_playing(),
            looping: self.looping,
            loop_takes: self.loop_takes,
            metronome: self.transport.metronome,
            follow: self.app_settings.follow_cursor,
            record_armed: self.record_armed,
            punch: self.project.punch.is_some(),
            tempo: format!("{:.2}", tempo.bpm()).into(),
            tapping: self.tap.is_open(),
            numerator: signature.numerator(),
            denominator: signature.denominator(),
            segments_from,
            scale: self.project.scale,
            scale_menu: self.menu.map(|menu| menu.kind).filter(|kind| {
                matches!(
                    kind,
                    crate::menu::MenuKind::ScaleRoot | crate::menu::MenuKind::ScaleMode
                )
            }),
            active_field: match self.drag {
                Some(Drag::Value { field, .. }) => Some(field),
                _ => None,
            },
            typing: self.text_edit.as_ref().and_then(|edit| match edit.target {
                crate::text_input::TextTarget::Field(field) => Some((field, edit.typed())),
                _ => None,
            }),
            field_bounds: self.text_bounds.clone(),
            app_menu_open: self
                .menu
                .is_some_and(|menu| menu.kind == crate::menu::MenuKind::App),
            visible: PanelId::ALL.map(|id| self.panels.is_visible(id)),
            cpu: self.cpu_percent.map(|percent| percent.round() as u32),
            clock,
        }
    }

    /// The arrangement's own row of tools, over its overview: Select, Split, Mute and the
    /// Automation view in one segmented control, then the grid.
    fn arrangement_tools(&self, t: &Theme) -> gpui::Div {
        let ws = &self.handle;
        let at = self.timeline.scroll_tick.max(0.0) as u64;
        let map = self.transport.map();
        let (beat, bar) = (map.beat_length_at(at), map.bar_length_at(at));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(theme::TOOLS_ROW_HEIGHT)
            .px(theme::PADDING)
            .bg(t.elevated)
            .rounded_t(theme::RADIUS_LARGE)
            .child(
                crate::tools::picker(t, ws, "arrangement", self.tool, Workspace::set_tool).child(
                    arrangement::automation_button(t, ws, self.automation_shown()),
                ),
            )
            .child(arrangement::grid_button(
                t,
                ws,
                "arrangement-grid",
                crate::grid::label(self.arrangement_grid, &self.timeline, beat, bar, 12.0),
                self.arrangement_grid,
                self.snap,
                crate::menu::MenuKind::ArrangementGrid,
                self.menu.map(|menu| menu.kind) == Some(crate::menu::MenuKind::ArrangementGrid),
            ))
    }

    fn arrangement_props(&self) -> ArrangementProps {
        ArrangementProps {
            edge_cursor: self.edge_cursor.clone(),
            lane_pictures: self.lane_pictures.clone(),
            folded_takes: self.folded_takes.clone(),
            folded_groups: self.folded_groups.clone(),
            take_pick: self.take_pick(),
            presets: self.user_presets.clone(),
            moving_knobs: self.moving_knobs.clone(),
            meters: self.header_meters.clone(),
            tool: self.tool,
            lanes: self.automation.open.clone(),
            touched: self.automation.touched,
            master_lane: self.master_lane(),
            tempo: format!(
                "{:.2}",
                self.tempo_map()
                    .tempo_at(self.transport.position().max(0.0))
                    .bpm()
            )
            .into(),
            param_names: self.plugin_params.names.clone(),
            held_param: match self.drag {
                Some(Drag::Param { param, .. }) => self
                    .param_value(param)
                    .map(|value| (param, crate::names::param_value(param, value).into())),
                _ => None,
            },
            project: self.project_ref(self.revisions.arrangement),
            timeline: self.timeline,
            track_scroll: self.track_scroll,
            selected: self.selected_track,
            also_selected: self.also_selected.clone(),
            selected_clips: self.clips.selection.clone(),
            grid: self.arrangement_grid,
            snap: self.snap,
            open_menu: self.menu.map(|menu| menu.kind),
            renaming: self.text_edit.as_ref().and_then(|edit| match edit.target {
                crate::text_input::TextTarget::TrackName(id) => Some((id, edit.typed())),
                _ => None,
            }),
            marker_renaming: self.text_edit.as_ref().and_then(|edit| match edit.target {
                crate::text_input::TextTarget::MarkerName(id) => Some((id, edit.typed())),
                _ => None,
            }),
            marker_flags: self.marker_flags.clone(),
            tempo_lane: self.lane_props(),
            field_bounds: self.text_bounds.clone(),
            bounds: self.timeline_bounds.clone(),
            waveforms: self.waveforms.clone(),
        }
    }

    /// What the browser shows: also walked by its arrow keys.
    pub(crate) fn browser_props(&self) -> BrowserProps {
        let selected = self.selected_track;
        BrowserProps {
            target_plays: selected
                .and_then(|index| self.project.tracks.get(index))
                .is_some_and(|track| track.kind == justice_core::TrackKind::Instrument),
            filter: self.browser_filter,
            query: SharedString::from(self.browser_query.clone()),
            searching: self
                .text_edit
                .as_ref()
                .filter(|edit| edit.target == crate::text_input::TextTarget::BrowserSearch)
                .map(crate::text_input::TextEdit::typed),
            samples: self.samples.clone(),
            hosted: self.hosted.listed.clone(),
            settings: self.browser_settings.clone(),
            places: self.places.clone(),
            listings: self.folder_listings.clone(),
            previewing: self.previewing.clone(),
            selected_sample: self.browser_selected.clone(),
            thumbnails: self.thumbnails.clone(),
            field_bounds: self.text_bounds.clone(),
            cursor: self.browser_cursor.clone().filter(|_| self.browser_focused),
            bounds: self.browser_bounds.clone(),
            scroll: self.browser_scroll.clone(),
            row_index: self.browser_rows.clone(),
        }
    }

    /// The project as the device controls show it (automated values at the playhead).
    pub(crate) fn devices_project(&mut self) -> crate::region::ProjectRef {
        self.controls_project(self.revisions.devices, self.revisions.any)
    }

    /// The project as the Channel panel shows it: the devices and the mixer strip.
    pub(crate) fn channel_project(&mut self) -> crate::region::ProjectRef {
        self.controls_project(self.revisions.channel, self.revisions.any)
    }

    /// Hands every region its props; each re-renders only if they changed.
    fn sync_regions(&mut self, position: f64, cx: &mut Context<'_, Self>) {
        self.make_room_for_eq();
        let counting = self.transport.counting().filter(|_| self.record_armed);
        let clock = match counting {
            Some(count) => ClockProps::counted(count, self.transport.map()),
            None => self.clock_props(position),
        };
        let (headers, arrangement) = self.arrangement_props().split();
        let selected = self.selected_track;
        let browser = self.browser_props();
        let channel = self.channel_props();
        let devices = DevicesProps {
            project: self.devices_project(),
            selected,
            master: self.effects_owner() == Some(justice_core::TrackId::MASTER),
            waveforms: self.waveforms.clone(),
            folded: self.folded_devices.clone(),
            eq: self.eq_slot(self.eq_large.clone()),
            plugins: self.hosted.views.clone(),
            sample_wave: self.sample_wave.clone(),
            open_menu: self.menu.map(|menu| menu.kind),
            adding: self.adding_from(crate::effect_picker::AddButton::Devices),
            add_button: self.effect_buttons.devices.clone(),
            presets: self.preset_slot(),
            new: self.new_device.clone(),
        };
        let mixer = MixerProps {
            project: self.controls_project(self.revisions.mixer, self.revisions.any),
            selected,
            master_selected: self.effects_owner() == Some(justice_core::TrackId::MASTER),
            also_selected: self.also_selected.clone(),
            meters: self.meter_slots.clone(),
            scroll: self.mixer_scroll.clone(),
            room: self.strip_room.clone(),
            sends_scroll: self.sends_scroll.clone(),
            strips: self.strips.clone(),
        };
        mixer.sync_strips(cx);
        let piano = self.piano_props(self.project_ref(self.revisions.piano));
        let sequencer = crate::step_grid::SequencerProps {
            project: self.project_ref(self.revisions.piano),
            target: self.sequencer.target,
            pad: self.sequencer.pad,
            step: self.sequencer.step,
            renaming: self.text_edit.as_ref().and_then(|edit| match edit.target {
                crate::text_input::TextTarget::PadName(track, pad)
                    if self
                        .sequencer
                        .target
                        .is_some_and(|open| open.track == track) =>
                {
                    Some((pad, edit.typed()))
                }
                _ => None,
            }),
            field_bounds: self.text_bounds.clone(),
            open_menu: self.menu.map(|menu| menu.kind),
            without_pattern: self
                .selected_track
                .filter(|&index| self.is_drum_track(index)),
            list: self.sequencer.list.clone(),
            velocities: self.sequencer.velocities.clone(),
            pressed: self
                .step_clip()
                .map_or(0, |(track, _, _)| self.pressed_pitches_on(track)),
            bounds: self.sequencer.bounds.clone(),
            scroll_x: self.sequencer.scroll_x,
            lane: self.sequencer.steps.lane,
        };
        let audio_clip = crate::audio_editor::AudioEditorProps {
            project: self.project_ref(self.revisions.arrangement),
            target: self.audio_editor.target,
            waveforms: self.waveforms.clone(),
            bounds: self.audio_editor.bounds.clone(),
            view: self.audio_editor.view,
        };

        match &self.regions {
            Some(regions) => {
                let top_bar = self.top_bar_props(regions.clock.clone());
                update_region(&regions.clock, clock, cx);
                update_region(&regions.top_bar, top_bar, cx);
                update_region(&regions.headers, headers, cx);
                update_region(&regions.arrangement, arrangement, cx);
                update_region(&regions.browser, browser, cx);
                update_region(&regions.channel, channel, cx);
                update_region(&regions.devices, devices, cx);
                update_region(&regions.mixer, mixer, cx);
                update_region(&regions.piano, piano, cx);
                update_region(&regions.sequencer, sequencer, cx);
                update_region(&regions.audio_clip, audio_clip, cx);
                update_region(&regions.help, self.help_props(), cx);
            }
            None => {
                let ws = &self.handle;
                let clock = new_region(clock, ws, cx);
                let top_bar = new_region(self.top_bar_props(clock.clone()), ws, cx);
                self.regions = Some(Regions {
                    top_bar,
                    clock,
                    headers: new_region(headers, ws, cx),
                    arrangement: new_region(arrangement, ws, cx),
                    browser: new_region(browser, ws, cx),
                    channel: new_region(channel, ws, cx),
                    devices: new_region(devices, ws, cx),
                    mixer: new_region(mixer, ws, cx),
                    help: new_region(self.help_props(), ws, cx),
                    piano: new_region(piano, ws, cx),
                    sequencer: new_region(sequencer, ws, cx),
                    audio_clip: new_region(audio_clip, ws, cx),
                });
            }
        }
    }

    /// Shows `text` in the bar at the window's foot (nothing when empty).
    pub(crate) fn show_help(&mut self, text: SharedString, cx: &mut Context<'_, Self>) {
        self.help_text = text;
        if let Some(regions) = &self.regions {
            update_region(&regions.help, self.help_props(), cx);
        }
    }

    /// The regions; they exist from the first render on.
    pub(crate) fn regions(&self) -> &Regions {
        self.regions
            .as_ref()
            .expect("regions are created before anything renders them")
    }

    /// Window-wide pointer tracking for drags (panels, value fields).
    ///
    /// An element's `on_mouse_move` only fires while that element is hovered, and the panel
    /// being dragged sits under the cursor and occludes everything behind it, so a drag that
    /// listened on the root missed most moves and the panel jumped. Capture-phase listeners
    /// see every pointer event in the window, whatever is under it.
    fn drag_listener(&self) -> impl IntoElement {
        let on_move = self.handle.listener(Self::on_mouse_move);
        let text_bounds = self.text_bounds.clone();
        let browser_bounds = self.browser_bounds.clone();
        let on_down = self
            .handle
            .listener(move |this, event: &MouseDownEvent, _, cx| {
                // The browser takes the arrow keys after a press inside it, and gives them
                // back after a press anywhere else.
                let inside = browser_bounds
                    .0
                    .get()
                    .is_some_and(|bounds| bounds.contains(&event.position));
                if inside != this.browser_focused {
                    this.browser_focused = inside;
                    cx.notify();
                }
                // Panels under the pointer claim the keys after this (capture runs
                // outside in).
                // The top bar leaves them where they were: after Play or a panel's button,
                // Ctrl+D and Delete still act on what is selected. So does a menu.
                if event.position.y >= theme::TOP_BAR_HEIGHT && this.menu.is_none() {
                    this.pane = Pane::Elsewhere;
                }
                // A press anywhere else ends a sample's preview.
                if !inside && this.previewing.is_some() {
                    this.stop_preview(cx);
                }
                // Plug-in windows float over Justice's: a press in Justice hides them.
                this.hide_plugin_editors(cx);
                // (The effect list closes by its own backdrop, the languages by their sheet.)
                if this.text_edit.is_some()
                    && this.effect_picker.is_none()
                    && !this.language_list_open
                    && !text_bounds
                        .0
                        .get()
                        .is_some_and(|bounds| bounds.contains(&event.position))
                {
                    this.finish_text(true, cx);
                }
            });
        let on_up = self.handle.listener(|this, event: &MouseUpEvent, _, cx| {
            if event.button == MouseButton::Left
                && let Some(drag) = this.drag.take()
            {
                this.finish_piano_drag(&drag, cx);
                this.finish_clip_drag(&drag);
                if let Drag::DrawClip {
                    lane,
                    clip: Some(clip),
                    ..
                } = drag
                    && let Some(track) = this.project.tracks.get(lane).map(|track| track.id)
                {
                    this.open_clip(track, clip, cx);
                }
                this.choose_dragged_take(&drag, cx);
                this.end_timeline_drag(drag, cx);
                cx.notify();
            }
        });
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        on_move(event, window, cx);
                    }
                });
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        on_down(event, window, cx);
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        on_up(event, window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Size of the area floating panels live in: everything below the top bar.
    pub(crate) fn floating_area(&self, window: &Window) -> gpui::Size<Pixels> {
        let viewport = window.viewport_size();
        size(viewport.width, viewport.height - theme::TOP_BAR_HEIGHT)
    }

    fn toast_view(&self, t: &Theme) -> Option<gpui::Div> {
        let message = self.toast.clone()?;
        Some(
            div()
                .absolute()
                .bottom(px(16.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(6.0))
                        .rounded(theme::RADIUS)
                        .bg(t.control)
                        .border_1()
                        .border_color(t.border)
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(t.text)
                        .child(message),
                ),
        )
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

macro_rules! on_command {
    ($action:ty, $command:expr) => {
        |this: &mut Workspace, _: &$action, window: &mut Window, cx: &mut Context<'_, Workspace>| {
            if this.key_reaches($command) {
                this.run_command($command, window, cx)
            }
        }
    };
}

/// The part of the window the last press was in. Keys that edit act only there: the piano
/// roll's keys do nothing while the arrangement has the focus, and the other way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pane {
    Arrangement,
    Panel(PanelId),
    /// The top bar, a menu, a dialog.
    Elsewhere,
}

impl Workspace {
    /// Whether a shortcut for `command` acts in the focused pane.
    fn key_reaches(&self, command: Command) -> bool {
        match command {
            Command::Quantize
            | Command::QuantizeLengths
            | Command::Legato
            | Command::RollNotes
            | Command::SelectAllNotes => self.notes_have_keys(),
            _ => true,
        }
    }

    /// The piano roll has the focus, so the note keys act on its notes.
    pub(crate) fn notes_have_keys(&self) -> bool {
        self.pane == Pane::Panel(PanelId::PianoRoll)
    }

    /// Marks presses inside an element as presses in `pane`.
    pub(crate) fn pane_listener(
        &self,
        pane: Pane,
        cx: &Context<'_, Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static {
        cx.listener(move |this, _: &MouseDownEvent, _, _| this.pane = pane)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = theme::active(cx).clone();
        let t = &theme;
        self.viewport_height = f32::from(window.viewport_size().height);
        self.floating_room = self.floating_area(window);
        if !self.processing_busy && !self.processing.is_empty() {
            self.process_next_clip_audio(cx);
        }

        // The canvas reports its size after it is painted. Until the user zooms or scrolls, keep
        // the whole arrangement in view, including when the tiling compositor resizes us.
        if self.auto_fit {
            match self.timeline_width() {
                Some(width) if self.fit_width != Some(width) => {
                    self.zoom_to_fit(width);
                    self.fit_width = Some(width);
                    // The new zoom reaches the cached arrangement through its props, next
                    // frame: without one, it stays drawn at the old zoom while clicks and
                    // drops already use the new one.
                    cx.notify();
                }
                Some(_) => {}
                None => window.request_animation_frame(),
            }
        }

        // A clip just opened in the piano roll is centred once the roll has been laid out.
        if self.piano.center_pending && self.panels.is_visible(PanelId::PianoRoll) {
            self.center_piano_roll();
            if self.piano.center_pending {
                window.request_animation_frame();
            } else {
                // The new view reaches the cached region through the props, next frame.
                cx.notify();
            }
        }

        let position = self.transport.position();
        if self.transport.is_playing() {
            // Not while something is dragged: it would slide under the pointer.
            if self.app_settings.follow_cursor
                && !self.follow_paused
                && self.drag.is_none()
                && let Some(width) = self.timeline_width()
            {
                self.timeline.follow(position, width);
            }
            window.request_animation_frame();
        } else {
            self.follow_paused = false;
        }

        let metering = self.levels.update(
            self.transport.audio_mut().map(|audio| &audio.engine),
            self.project.tracks.len(),
        );
        let spectrum = self.update_spectrum();
        if metering || spectrum || self.sample_playhead().is_some() {
            window.request_animation_frame();
        }

        let title = format!(
            "{}{} — Justice",
            self.project.name,
            if self.history.is_dirty() { " •" } else { "" }
        );
        if self.window_title != title {
            window.set_window_title(&title);
            self.window_title = title;
        }

        self.aim_sequencer(position);
        self.follow_sequencer(position);
        crate::widgets::NO_TIPS.store(
            self.menu.is_some()
                || self.effect_picker.is_some()
                || self.plugin_manager_open
                || self.preferences_open
                || self.export_open
                || self.audio_sheet.is_some()
                || self.palette.is_some(),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.sync_regions(position, cx);
        let regions = self.regions();
        let browser = self.panels.get(PanelId::Browser);
        let browser_docked = browser.open && browser.placement == Placement::Docked;

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(on_command!(TogglePlayback, Command::PlayStop)))
            .on_action(cx.listener(on_command!(ContinuePlayback, Command::Continue)))
            .on_action(cx.listener(on_command!(ReturnToStart, Command::ReturnToStart)))
            .on_action(cx.listener(on_command!(AddMarker, Command::AddMarker)))
            .on_action(cx.listener(on_command!(FillEditor, Command::FillEditor)))
            .on_action(cx.listener(on_command!(NextMarker, Command::NextMarker)))
            .on_action(cx.listener(on_command!(PreviousMarker, Command::PreviousMarker)))
            .on_action(cx.listener(on_command!(ToggleRecord, Command::ToggleRecord)))
            .on_action(cx.listener(on_command!(ToggleLoop, Command::ToggleLoop)))
            .on_action(cx.listener(on_command!(ToggleMetronome, Command::ToggleMetronome)))
            .on_action(cx.listener(on_command!(ToggleFollow, Command::ToggleFollow)))
            .on_action(cx.listener(on_command!(
                ToggleBrowser,
                Command::TogglePanel(PanelId::Browser)
            )))
            .on_action(cx.listener(on_command!(
                ToggleDevices,
                Command::TogglePanel(PanelId::Devices)
            )))
            .on_action(cx.listener(on_command!(
                ToggleMixer,
                Command::TogglePanel(PanelId::Mixer)
            )))
            .on_action(cx.listener(on_command!(
                TogglePianoRoll,
                Command::TogglePanel(PanelId::PianoRoll)
            )))
            .on_action(cx.listener(on_command!(
                ToggleSequencer,
                Command::TogglePanel(PanelId::Sequencer)
            )))
            .on_action(cx.listener(on_command!(DeleteNotes, Command::DeleteNotes)))
            .on_action(cx.listener(on_command!(Duplicate, Command::Duplicate)))
            .on_action(cx.listener(on_command!(Cut, Command::Cut)))
            .on_action(cx.listener(on_command!(Copy, Command::Copy)))
            .on_action(cx.listener(on_command!(Paste, Command::Paste)))
            .on_action(cx.listener(on_command!(SplitClips, Command::SplitClips)))
            .on_action(cx.listener(on_command!(GlueClips, Command::GlueClips)))
            .on_action(cx.listener(on_command!(TogglePaint, Command::TogglePaint)))
            .on_action(cx.listener(on_command!(ToggleFold, Command::ToggleFold)))
            .on_action(cx.listener(on_command!(
                PointerTool,
                Command::SetTool(crate::tools::Tool::Pointer)
            )))
            .on_action(cx.listener(on_command!(
                SliceTool,
                Command::SetTool(crate::tools::Tool::Slice)
            )))
            .on_action(cx.listener(on_command!(
                MuteTool,
                Command::SetTool(crate::tools::Tool::Mute)
            )))
            .on_action(cx.listener(on_command!(ToggleAutomation, Command::ToggleAutomation)))
            .on_action(cx.listener(on_command!(AddTrack, Command::AddTrack)))
            .on_action(cx.listener(on_command!(AddAudioTrack, Command::AddAudioTrack)))
            .on_action(cx.listener(on_command!(DeleteTrack, Command::DeleteTrack)))
            .on_action(cx.listener(on_command!(DuplicateTrack, Command::DuplicateTrack)))
            .on_action(cx.listener(on_command!(GroupTracks, Command::GroupTracks)))
            .on_action(cx.listener(on_command!(ClearSelection, Command::ClearSelection)))
            // Everything in the pane that has the keys: clips, or notes.
            .on_action(cx.listener(|this, _: &SelectAllNotes, window, cx| {
                if this.pane == Pane::Arrangement {
                    this.run_command(Command::SelectAllClips, window, cx);
                } else if this.key_reaches(Command::SelectAllNotes) {
                    this.run_command(Command::SelectAllNotes, window, cx);
                }
            }))
            .on_action(cx.listener(on_command!(
                ToggleComputerKeyboard,
                Command::ToggleComputerKeys
            )))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_action(cx.listener(on_command!(ZoomIn, Command::ZoomIn)))
            .on_action(cx.listener(on_command!(ZoomOut, Command::ZoomOut)))
            .on_action(cx.listener(on_command!(ZoomToFit, Command::ZoomToFit)))
            .on_action(cx.listener(on_command!(Undo, Command::Undo)))
            .on_action(cx.listener(on_command!(Redo, Command::Redo)))
            .on_action(cx.listener(on_command!(Save, Command::Save)))
            .on_action(cx.listener(on_command!(SaveAs, Command::SaveAs)))
            .on_action(cx.listener(on_command!(OpenCommandPalette, Command::OpenCommandPalette)))
            .on_action(cx.listener(on_command!(ShowShortcuts, Command::ShowShortcuts)))
            .on_action(cx.listener(on_command!(OpenAudioSettings, Command::AudioSettings)))
            .on_action(cx.listener(on_command!(OpenPreferences, Command::Preferences)))
            .on_action(cx.listener(on_command!(OpenExport, Command::Export)))
            .on_action(cx.listener(on_command!(OpenProject, Command::OpenProject)))
            .on_action(cx.listener(on_command!(NewProject, Command::NewProject)))
            .on_action(cx.listener(|this, _: &OctaveUp, _, cx| {
                if this.notes_have_keys() {
                    this.move_notes_or_all(0, 12, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OctaveDown, _, cx| {
                if this.notes_have_keys() {
                    this.move_notes_or_all(0, -12, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShiftNotesUp, _, cx| {
                if this.notes_have_keys() {
                    this.move_notes_or_all(0, 1, cx);
                } else if this.pane == Pane::Arrangement {
                    this.move_selected_tracks(true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShiftNotesDown, _, cx| {
                if this.notes_have_keys() {
                    this.move_notes_or_all(0, -1, cx);
                } else if this.pane == Pane::Arrangement {
                    this.move_selected_tracks(false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShiftNotesLeft, _, cx| {
                if this.notes_have_keys() {
                    this.move_notes_or_all(-1, 0, cx);
                } else if this.pane == Pane::Panel(PanelId::Mixer) {
                    this.extend_track_selection(false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShiftNotesRight, _, cx| {
                if this.notes_have_keys() {
                    this.move_notes_or_all(1, 0, cx);
                } else if this.pane == Pane::Panel(PanelId::Mixer) {
                    this.extend_track_selection(true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MoveTracksLeft, _, cx| {
                if this.pane == Pane::Panel(PanelId::Mixer) {
                    this.move_selected_tracks(true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MoveTracksRight, _, cx| {
                if this.pane == Pane::Panel(PanelId::Mixer) {
                    this.move_selected_tracks(false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NudgeLeft, _, cx| {
                // With a menu open the arrows are the menu's: Left closes its submenu.
                if this.menu.is_some() {
                    this.close_submenu(cx);
                } else if this.browser_focused {
                    this.browser_key(crate::places::BrowserKey::Left, cx);
                } else if this.notes_have_keys() {
                    this.move_selected_notes(-1, 0, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NudgeRight, _, cx| {
                // Right opens the open menu's submenu.
                if this.open_submenu_by_key(cx) {
                } else if this.browser_focused {
                    this.browser_key(crate::places::BrowserKey::Right, cx);
                } else if this.notes_have_keys() {
                    this.move_selected_notes(1, 0, cx);
                }
            }))
            .on_action(cx.listener(on_command!(Quantize, Command::Quantize)))
            .on_action(cx.listener(on_command!(QuantizeLengths, Command::QuantizeLengths)))
            .on_action(cx.listener(on_command!(Legato, Command::Legato)))
            .on_action(cx.listener(on_command!(RollNotes, Command::RollNotes)))
            .on_action(cx.listener(|this, _: &VelocityUp, _, cx| {
                if this.notes_have_keys() {
                    this.edit_notes(crate::piano_roll::NoteEdit::Velocity(10), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &VelocityDown, _, cx| {
                if this.notes_have_keys() {
                    this.edit_notes(crate::piano_roll::NoteEdit::Velocity(-10), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSnap, _, cx| this.toggle_snap(cx)))
            .on_action(cx.listener(|this, _: &RenameTrack, _, cx| {
                if let Some(index) = this.selected_track {
                    this.rename_track(index, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ActivateBrowserEntry, _, cx| {
                if this.browser_focused {
                    this.browser_key(crate::places::BrowserKey::Enter, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectPreviousTrack, _, cx| {
                // The browser, when it has the keyboard, takes the arrows.
                if this.browser_focused {
                    this.browser_key(crate::places::BrowserKey::Up, cx);
                    return;
                }
                // In the piano roll, Up and Down transpose the selected notes.
                if this.notes_have_keys() {
                    this.move_selected_notes(0, 1, cx);
                    return;
                }
                this.step_track(false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNextTrack, _, cx| {
                if this.browser_focused {
                    this.browser_key(crate::places::BrowserKey::Down, cx);
                    return;
                }
                if this.notes_have_keys() {
                    this.move_selected_notes(0, -1, cx);
                    return;
                }
                this.step_track(true, cx);
            }))
            .child(crate::help::listener(&self.handle))
            .child(self.drag_listener())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            // No background: the top bar, panels and timeline tile the window and paint their
            // own, the gaps between them as borders, so every pixel is filled once. A root fill under them would double the fill
            // rate the GPU spends on every frame (docs/gpui.md rule 6).
            .text_color(t.text)
            .text_sm()
            .child(region::cached(
                &regions.top_bar,
                StyleRefinement::default()
                    .flex_none()
                    .w_full()
                    .h(theme::TOP_BAR_HEIGHT),
            ))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(0.0))
                            .when(browser_docked, |row| row.child(self.docked_browser(t, cx)))
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h_full()
                                    .flex_col()
                                    .border(theme::REGION_GAP)
                                    .border_color(t.canvas)
                                    .capture_any_mouse_down(
                                        self.pane_listener(Pane::Arrangement, cx),
                                    )
                                    .child(self.arrangement_tools(t))
                                    .child(self.arrangement_minimap(t, position))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .min_h(px(0.0))
                                            .overflow_hidden()
                                            .child(region::cached(
                                                &regions.headers,
                                                StyleRefinement::default()
                                                    .flex_none()
                                                    .w(theme::TRACK_HEADER_WIDTH)
                                                    .h_full(),
                                            ))
                                            .child(region::cached(
                                                &regions.arrangement,
                                                StyleRefinement::default()
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .h_full(),
                                            )),
                                    )
                                    .child(region::corners(t)),
                            ),
                    )
                    // Over the cached arrangement, under the dock and floating panels.
                    .child(
                        arrangement::overlay(
                            t,
                            self.timeline,
                            position,
                            self.selection,
                            self.range_active,
                            self.looping,
                            matches!(self.drag, Some(Drag::Select { resizing: true, .. })),
                            match &self.drag {
                                Some(Drag::ClipBox { from, to, .. }) => {
                                    Some((*from, *to, self.track_scroll))
                                }
                                _ => None,
                            },
                            self.marker_plus,
                            self.lanes_top(),
                            &self.timeline_bounds,
                            self.edge_cursor.clone(),
                            matches!(self.drag, Some(Drag::Cursor)),
                            self.fade_rings(t),
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        meters::overlay(t, &self.header_meters, &self.levels)
                            .absolute()
                            .inset_0(),
                    )
                    .child(self.moving_knobs_overlay(t, position).absolute().inset_0())
                    .children(self.take_overlay(t, position))
                    // The slice and mute tools' cursors over the lanes: under every panel,
                    // sheet and menu, which bring the system's cursor back over them.
                    .child(
                        crate::tools::overlay_where(
                            self.tool,
                            cx.entity_id(),
                            &self.timeline_bounds,
                            (px(self.lanes_top()), px(0.0), px(0.0)),
                            self.arrangement_cut(),
                            self.arrangement_tools_act(),
                            t,
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .children(self.bottom_dock(t, cx))
                    .children(self.floating_panels(t, cx))
                    .children(self.toast_view(t))
                    .children(self.recovery_view(t, cx)),
            )
            .child(region::cached(
                &regions.help,
                StyleRefinement::default()
                    .flex_none()
                    .w_full()
                    .h(px(crate::help::BAR_HEIGHT)),
            ))
            // MIDI Learn: the control it waits for, outlined (window coordinates).
            .children(crate::midi::learn_outline(t, &self.midi))
            .children(self.command_center(t, cx))
            .children(self.settings_view(t, cx))
            .children(self.export_view(t, cx))
            .children(self.backups_view(t, cx))
            .children(self.undo_history_view(t, cx))
            .children(self.save_panel_view(t, cx))
            .children(self.template_panel_view(t, cx))
            .children(self.open_question_view(t, cx))
            .children(self.menu_view(t, cx))
            .children(self.effect_picker_view(t, cx))
            .children(self.typed_value_view(t))
            .children(self.tap_panel_view(t, cx))
            // Justice's resize cursor, over everything.
            .child(
                crate::edge_cursor::overlay(
                    self.edge_cursor.clone(),
                    cx.entity_id(),
                    matches!(
                        self.drag,
                        Some(Drag::Clips {
                            mode: crate::clips::ClipDrag::Resize
                                | crate::clips::ClipDrag::TrimStart,
                            ..
                        }) | Some(Drag::Notes {
                            mode: crate::piano_roll::NoteDrag::Resize
                                | crate::piano_roll::NoteDrag::Draw,
                            ..
                        }) | Some(Drag::Select { resizing: true, .. })
                    ),
                    gpui::hsla(0.0, 0.0, 0.97, 1.0),
                    gpui::hsla(0.0, 0.0, 0.0, 0.85),
                )
                .absolute()
                .inset_0(),
            )
    }
}

/// Opens the Justice window for a project, optionally backed by a project folder for saving.
/// Opens Justice's window on `project`. `recovered`: the project comes from a backup, so it
/// starts with unsaved changes.
/// `unsaved` is the automatic backup this session was opened from, when it was an unsaved
/// session's: its backups go on replacing that file.
pub fn run(
    project: Project,
    store: Option<ProjectStore>,
    recovered: bool,
    unsaved: Option<std::path::PathBuf>,
    broken: Option<(std::path::PathBuf, String)>,
    safe: bool,
) {
    crate::hosted::START_SAFE.store(safe, std::sync::atomic::Ordering::Relaxed);
    Application::new()
        .with_assets(crate::icons::Assets)
        .run(move |cx: &mut App| {
            theme::init(cx);
            crate::languages::start();
            cx.bind_keys(key_bindings());
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            crate::splash::start(cx, move |cx| {
                let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
                let window = cx
                    .open_window(
                        WindowOptions {
                            window_bounds: Some(WindowBounds::Windowed(bounds)),
                            app_id: Some("justice".to_owned()),
                            ..Default::default()
                        },
                        |_, cx| {
                            cx.new(|cx| {
                                let mut workspace = Workspace::new(project, store, cx);
                                if let Some(session) =
                                    unsaved.as_deref().and_then(justice_project::compress::stem)
                                {
                                    workspace.autosave.session = session.to_owned();
                                    // The marker names the backup this session writes.
                                    crate::recovery::begin_session(
                                        None,
                                        Some(&workspace.unsaved_backup_path()),
                                    );
                                }
                                if safe && workspace.has_plugins() {
                                    workspace.notify_user(
                                        tr("Safe mode: plug-ins are not loaded. \u{201c}Load \
                                     plug-ins\u{201d} on any of their devices starts them."),
                                        cx,
                                    );
                                }
                                if let Some((path, error)) = broken {
                                    workspace.ask_to_repair(path, error);
                                }
                                if recovered {
                                    workspace.history.mark_unsaved();
                                    workspace.notify_user(
                                        tr("Opened the automatic backup: save to keep it."),
                                        cx,
                                    );
                                }
                                workspace
                            })
                        },
                    )
                    .expect("failed to open the Justice window");

                window
                    .update(cx, |workspace, window, cx| {
                        window.focus(&workspace.focus_handle(cx));
                        // Closing the window asks first about unsaved changes.
                        let this = cx.entity();
                        window.on_window_should_close(cx, move |_, cx| {
                            this.update(cx, |this, cx| this.request_quit(cx))
                        });
                    })
                    .ok();
                // Ctrl+Q, wherever the focus is.
                // Deferred: the window is still handling the key that sent the action.
                cx.on_action(move |_: &Quit, cx| {
                    cx.defer(move |cx| {
                        window
                            .update(cx, |workspace, _, cx| {
                                workspace.request_quit(cx);
                            })
                            .ok();
                    });
                });
                cx.activate(true);
            });
        });
}

/// The time range and whether it has the keys, once something else is selected: dropped,
/// unless it loops (it stays as the loop). A range nobody can see must not steer Ctrl+L or
/// Export.
pub(crate) fn range_after_leaving(
    selection: Option<(f64, f64)>,
    looping: bool,
) -> (Option<(f64, f64)>, bool) {
    (selection.filter(|_| looping), false)
}

#[cfg(test)]
mod count_in_tests {
    use super::*;
    use justice_core::{Tempo, TimeSignature};

    #[test]
    fn it_counts_bars_to_go_and_beats() {
        let signature = TimeSignature::new(4, 4).expect("signature");
        let tempo = Tempo::new(120.0).expect("tempo");
        let map = justice_core::TempoMap::from_changes(&[(0, tempo)], &[(0, signature)]);
        let two = CountIn::new(2, 0.0, &map);
        assert!((two.seconds() - 4.0).abs() < 1e-9);
        let said: Vec<(u32, u32)> = [8.02, 8.0, 7.2, 7.0, 4.2, 4.0, 1.8, 1.0, 0.02]
            .into_iter()
            .map(|left| two.at(left))
            .map(|count| (count.bars, count.beat))
            .collect();
        assert_eq!(
            said,
            [
                (2, 1),
                (2, 1),
                (2, 1),
                (2, 2),
                (2, 4),
                (1, 1),
                (1, 3),
                (1, 4),
                (1, 4)
            ]
        );
        // 7/8: seven beats of an eighth.
        let signature = TimeSignature::new(7, 8).expect("signature");
        let map = justice_core::TempoMap::from_changes(&[(0, tempo)], &[(0, signature)]);
        let one = CountIn::new(1, 0.0, &map);
        assert!((one.seconds() - 1.75).abs() < 1e-9);
        assert_eq!(one.at(7.0).beat, 1);
        assert_eq!(one.at(0.4).beat, 7);
    }

    #[test]
    fn seconds_are_counted_down_whatever_the_tempo() {
        let tempo = Tempo::new(90.0).expect("tempo");
        let map = justice_core::TempoMap::from_changes(&[(0, tempo)], &[]);
        let three = CountIn::timed(3, 0.0);
        assert!((three.seconds() - 3.0).abs() < 1e-9);
        let said: Vec<_> = [3.01, 3.0, 2.1, 2.0, 1.0, 0.1]
            .into_iter()
            .map(|left| three.at(left).seconds)
            .collect();
        assert_eq!(said, [3, 3, 3, 2, 1, 1].map(Some));
        // 1.5 s in (at 90 BPM, 2 160 ticks): one second of song, the other two counted.
        let (from, count) = CountIn::timed_to_punch(2_160, 3, &map);
        assert!((from - 720.0).abs() < 1e-6);
        assert_eq!((count.beats, count.song), (2, 1.0));
        assert_eq!(count.at(3.0).seconds, Some(3));
    }

    #[test]
    fn before_a_punch_the_song_plays_and_clicks_fill_what_it_lacks() {
        let map = justice_core::TempoMap::from_changes(&[], &[]);
        // Two bars before bar 4: all song.
        let (from, count) = CountIn::to_punch(11_520, 2, &map);
        assert_eq!((from, count.beats, count.song), (3_840, 0, 8.0));
        let first = Counting {
            bars: 2,
            beat: 1,
            start: 11_520.0,
            seconds: None,
        };
        assert_eq!(count.at(8.0), first);
        // Two bars before the third beat: two beats of song, the other six counted.
        let (from, count) = CountIn::to_punch(1_920, 2, &map);
        assert_eq!((from, count.beats, count.song), (0, 6, 2.0));
        assert_eq!((count.at(8.0).bars, count.at(8.0).beat), (2, 1));
        assert_eq!((count.at(2.0).bars, count.at(2.0).beat), (1, 3));
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn what_a_track_header_shows_redraws_the_headers() {
        let track = justice_core::TrackId::new(1);
        for param in [Param::TrackVolume(track), Param::TrackPan(track)] {
            let edit = Edit::SetParam {
                param,
                before: 0.0,
                after: 0.5,
            };
            assert!(Scope::of(&edit).arrangement, "{param:?}");
        }
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn each_shortcut_group_is_listed_once() {
        let rows = grouped(SHORTCUTS);
        assert_eq!(rows.len(), SHORTCUTS.len());
        let mut seen: Vec<&str> = Vec::new();
        for pair in rows.windows(2) {
            if pair[0].group != pair[1].group {
                assert!(!seen.contains(&pair[1].group), "{} twice", pair[1].group);
                seen.push(pair[0].group);
            }
        }
    }
}
