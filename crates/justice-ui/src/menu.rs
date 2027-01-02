//! Dropdown menus: a small card of choices under the control that opened it. One is open at
//! a time; a click outside or Escape closes it.

use crate::{
    app::Workspace,
    grid::{Division, GridMode},
    theme::{self, Theme},
};
use gpui::{
    AnyElement, BoxShadow, ClickEvent, Context, FontWeight, MouseButton, Pixels, Point,
    SharedString, Window, div, hsla, point, prelude::*, px,
};
use justice_i18n::{tr, tr_format, tr_plural};

/// Which menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuKind {
    /// The arrangement's grid.
    ArrangementGrid,
    /// The automation button among the tools: whether it follows clips.
    AutomationTool,
    /// The piano roll's grid.
    PianoGrid,
    /// The presets of the selected track's instrument.
    Presets,
    /// Note commands of the piano roll.
    Notes,
    /// A knob's, fader's or selector's menu: MIDI Learn.
    Control(justice_core::Param),
    /// The menu of a knob on a plug-in's card.
    CardParam(crate::effects::DeviceKey, u32),
    /// A track's menu (right-click on its header): rename, delete.
    Track(usize),
    /// A clip's menu (right-click on it): duplicate, delete; an audio clip's volume.
    Clip(justice_core::ClipId),
    /// The ruler's menu (right-click on it): edit the selected time on every track.
    Time,
    /// The settings button at the top bar's left: audio settings, shortcuts, commands.
    App,
    /// The recent projects, beside the App menu.
    Recent,
    /// The templates a song can start from, beside the App menu.
    Templates,
    /// Right-click on notes: the note tools.
    NoteContext,
    /// The chooser of the piano roll's strip: velocity or a controller lane.
    PianoLane,
    /// Right-click on a crossfade (its later clip): its curve.
    Crossfade(justice_core::ClipId),
    /// The Notes menu's submenus.
    NoteTranspose,
    NoteChord,
    NoteArpeggio,
    /// The scale's root note, in the top bar.
    ScaleRoot,
    /// The scale's mode, or none, in the top bar.
    ScaleMode,
    /// The parameters a track's automation lane can show (the chip under its name).
    Automation(usize),
    /// What an open automation lane shows: its track and its place under it.
    AutomationLane(usize, usize),
    /// A song marker's menu (right-click on its flag).
    Marker(justice_core::MarkerId),
    /// The drum editor's: the kit, the step size, a pad (right-click on it), its choke group.
    DrumKit,
    DrumStep,
    DrumPad(usize),
    DrumChoke(usize),
    /// The loop button's (right-click): loop, and Loop Recording.
    Loop,
    /// The record button's (right-click): the count-in.
    Record,
    /// A compressor's or a plug-in's sidechain: Off, or the track it listens to.
    Sidechain(justice_core::TrackId, justice_core::EffectId),
    /// Where a track plays: the master or a group.
    Output(justice_core::TrackId),
    /// The groups a track can go into.
    AddToGroup(justice_core::TrackId),
    /// What an audio track hears and records.
    TrackInput(justice_core::TrackId),
    /// The keyboard that plays an instrument track.
    TrackKeyboard(justice_core::TrackId),
    /// The MIDI channel that plays an instrument track.
    TrackMidiChannel(justice_core::TrackId),
}

/// An open menu, anchored in window coordinates at its top-left corner.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OpenMenu {
    pub kind: MenuKind,
    pub anchor: Point<Pixels>,
    /// The submenu open beside the row that opens it (the recent projects, a chord…).
    pub sub: Option<MenuKind>,
    /// Whether the submenu fits right of the menu; else it opens on the left.
    pub room_right: bool,
    /// As wide as its longest line needs.
    pub width: f32,
    /// A menu taller than the window fills its height and scrolls.
    pub max_height: Option<Pixels>,
}

/// What choosing an item does.
#[derive(Clone, Copy, Debug)]
pub(crate) enum MenuAction {
    /// Freeze a track, or unfreeze it.
    Freeze(usize),
    /// Bounce a track, or the selected clips, to a new audio track.
    BounceTrack(usize),
    BounceClips,
    /// Automation goes along with clips, or stays.
    AutomationFollows,
    /// Bars counted before a recording starts.
    CountIn(crate::app::Lead),
    Grid(MenuKind, GridMode),
    ToggleSnap,
    LoadPreset(usize),
    /// Write a MIDI clip's notes as a file.
    ExportClipMidi(justice_core::ClipId),
    /// Remove one take of an audio clip.
    DeleteTake(justice_core::ClipId, usize),
    /// Remove the takes the selected clips do not play.
    KeepPlayingTakes,
    /// Take a parameter off a plug-in's card.
    HideFromCard(crate::effects::DeviceKey, u32),
    /// A plug-in's card back to its first parameters.
    UsualCard(crate::effects::DeviceKey),
    /// The user's own presets, by their place in the list.
    LoadOwnPreset(usize),
    DeletePreset(usize),
    /// Type a name to save the selected track's sound under.
    SavePreset,
    Notes(NoteCommand),
    LearnMidi(justice_core::Param),
    /// Show a parameter's automation lane.
    ShowAutomation(justice_core::Param),
    /// Show a parameter in an open lane: the track, the lane's place, the parameter.
    ChooseLane(usize, usize, justice_core::Param),
    /// Open or close a track's automation lanes.
    ToggleLanes(usize),
    /// Remove a parameter's automation.
    ClearAutomation(justice_core::Param),
    ForgetMidi(justice_core::Param),
    RenameTrack(usize),
    RemoveInstrument(usize),
    DeleteTrack(usize),
    DuplicateTrack(usize),
    /// Give a track one of the track colours.
    TrackColor(usize, u8),
    /// The marker menu's items, and the ruler's "Add Marker Here".
    Marker(crate::song_markers::MarkerAction),
    /// The drum editor's menus.
    Drums(crate::drum_pads::DrumAction),
    /// A compressor (track, effect) listens to this track, or to its own (`None`).
    Sidechain(
        justice_core::TrackId,
        justice_core::EffectId,
        Option<justice_core::TrackId>,
    ),
    /// A track plays into this group, or the master (`None`).
    Output(justice_core::TrackId, Option<justice_core::TrackId>),
    /// An audio track hears and records this.
    TrackInput(justice_core::TrackId, justice_core::TrackInput),
    /// An instrument track is played from this keyboard of those listed, or from any.
    TrackKeyboard(justice_core::TrackId, Option<usize>),
    /// An instrument track is played from this MIDI channel, or from any.
    TrackMidiChannel(justice_core::TrackId, Option<u8>),
    /// Opens another menu in this one's place.
    Open(MenuKind),
    /// An audio clip's volume back to 0 dB.
    ResetClipGain(justice_core::ClipId),
    /// Split the selected clips at a tick.
    SplitAt(u64),
    /// Loop from the first selected clip's start to the last one's end.
    LoopSelectedClips,
    /// Mute (true) or unmute the selected clips.
    MuteSelected(bool),
    /// Split the selected audio clips at every hit.
    SliceAtHits,
    /// A Sampler track that plays an audio clip's hits as slices.
    SliceToSampler(justice_core::ClipId),
    /// Set an audio clip's gain so it peaks just under full scale.
    Normalize(justice_core::ClipId),
    /// A command, as the palette would run it.
    Run(crate::palette::Command),
    /// The project's scale, or none.
    SetScale(Option<justice_core::scale::Scale>),
    /// The `n`th recent project (other than the open one).
    OpenRecent(usize),
    /// A new song from the `n`th template.
    OpenTemplate(usize),
    /// The templates' folder, in the file manager.
    ManageTemplates,
    /// Open an unsaved session's automatic backup (by its place in the list).
    OpenUnsaved(usize),
    /// Show a submenu beside the menu: the recent projects, a chord…
    Submenu(MenuKind),
    /// What the piano roll's strip shows.
    PianoLane(Option<justice_core::controls::Control>),
    /// Reverse the selected audio clips, or turn them back.
    ReverseClips,
    /// A crossfade's curve.
    CrossfadeCurve(justice_core::ClipId, justice_core::FadeCurve),
}

/// A command of the piano roll's Notes menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteCommand {
    SelectAll,
    Quantize,
    Edit(crate::piano_roll::NoteEdit),
    Transpose(i32),
    Duplicate,
    /// Open the Roll panel.
    Roll,
    /// Open the Quantize panel.
    QuantizePanel,
    /// Open the Strum panel.
    StrumPanel,
    /// A note tool of the right-click menu.
    Tool(crate::piano_roll::NoteTool),
    Delete,
}

pub(crate) struct MenuItem {
    pub label: SharedString,
    /// Shown on the right, muted: a shortcut or what the item is.
    pub hint: Option<SharedString>,
    pub checked: bool,
    /// A hairline above this item.
    pub separated: bool,
    /// Greyed out and inert when false.
    pub enabled: bool,
    /// A command rather than a choice: its label reads in full text colour.
    pub command: bool,
    pub action: MenuAction,
    /// A dot of colour before the label: this track's.
    pub swatch: Option<justice_core::TrackId>,
}

const WIDTH: f32 = 224.0;
/// The widest a menu gets for a long line.
const WIDEST: f32 = 360.0;
const ITEM_HEIGHT: f32 = 24.0;
/// The recent projects' submenu: wide enough for a name and a short place.
const RECENT_WIDTH: f32 = 340.0;
/// Space a separated item takes above itself: margin, padding and the hairline.
const SEPARATOR: f32 = 9.0;

/// How wide a menu has to be to show its longest line whole: about 6.6 px a letter, 5.6 px in
/// a hint.
fn width_for(items: &[MenuItem]) -> f32 {
    let line = |item: &MenuItem| {
        let hint = item.hint.as_ref().map_or(0, |hint| hint.chars().count());
        item.label.chars().count() as f32 * 6.6 + hint as f32 * 5.6 + 54.0
    };
    items.iter().map(line).fold(WIDTH, f32::max).min(WIDEST)
}

/// `name`, cut to `most` letters with a "…" when it is longer: a menu has a widest.
fn shortened(name: &str, most: usize) -> String {
    if name.chars().count() <= most {
        return name.to_owned();
    }
    let kept: String = name.chars().take(most - 1).collect();
    format!("{}…", kept.trim_end())
}

impl Workspace {
    /// Opens `kind` under the pointer position of the click that asked for it, or closes it
    /// when it is already open.
    pub(crate) fn toggle_menu(
        &mut self,
        kind: MenuKind,
        event: &ClickEvent,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.menu.is_some_and(|menu| menu.kind == kind) {
            self.menu = None;
            cx.notify();
        } else {
            self.open_menu_at(kind, event.position(), window, cx);
        }
    }

    /// Opens `kind` at a window position (a right-click's), replacing any open menu.
    pub(crate) fn open_menu_at(
        &mut self,
        kind: MenuKind,
        at: Point<Pixels>,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) {
        if let MenuKind::Automation(index) | MenuKind::AutomationLane(index, _) = kind {
            // The plug-ins' parameters, read now, join the list.
            self.learn_track_plugin_params(index);
        }
        if kind == MenuKind::DrumKit {
            self.find_drum_kits();
        }
        {
            // Below the pointer, or above it when the window ends first; kept inside it.
            let items = self.menu_items(kind);
            let separators = items.iter().filter(|item| item.separated).count();
            let height =
                px(items.len() as f32 * ITEM_HEIGHT + separators as f32 * SEPARATOR + 10.0);
            let viewport = window.viewport_size();
            let below = at.y + px(12.0);
            let room = viewport.height - px(8.0);
            let (y, max_height) = if height > room {
                (px(4.0), Some(room))
            } else if below + height <= viewport.height {
                (below, None)
            } else {
                ((at.y - px(12.0) - height).max(px(4.0)), None)
            };
            let width = width_for(&items);
            let x = (at.x - px(12.0)).min(viewport.width - px(width + 4.0));
            self.menu = Some(OpenMenu {
                kind,
                anchor: point(x, y),
                sub: None,
                width,
                room_right: x + px(width + RECENT_WIDTH) <= viewport.width,
                max_height,
            });
        }
        cx.notify();
    }

    /// Freeze and bounce, in the menu of a track that makes a sound of its own.
    fn freeze_items(&self, index: usize) -> Vec<MenuItem> {
        use justice_core::TrackKind;
        let Some(track) = self
            .project
            .tracks
            .get(index)
            .filter(|track| matches!(track.kind, TrackKind::Instrument | TrackKind::Audio))
        else {
            return Vec::new();
        };
        let frozen = track.frozen.is_some();
        let can = justice_core::freeze::can_freeze(track);
        let item = |label: &'static str, separated, enabled, action| MenuItem {
            swatch: None,
            label: label.into(),
            hint: None,
            checked: false,
            separated,
            enabled,
            command: true,
            action,
        };
        let mut items = vec![
            item(
                if frozen {
                    tr("Unfreeze track")
                } else {
                    tr("Freeze track")
                },
                true,
                frozen || can,
                MenuAction::Freeze(index),
            ),
            item(
                tr("Bounce to new audio track"),
                false,
                can,
                MenuAction::BounceTrack(index),
            ),
        ];
        if !self.clips.selection.is_empty() {
            items.push(item(
                tr("Bounce selected clips"),
                false,
                true,
                MenuAction::BounceClips,
            ));
        }
        items
    }

    /// A track's menu: into a new group, into one that is there, out of its group, and where it
    /// plays.
    fn group_items(&self, index: usize) -> Vec<MenuItem> {
        let Some(track) = self
            .project
            .tracks
            .get(index)
            .filter(|track| track.kind != justice_core::TrackKind::Bus)
        else {
            return Vec::new();
        };
        let item = |label: &'static str, hint: Option<&'static str>, enabled, action| MenuItem {
            swatch: None,
            label: label.into(),
            hint: hint.map(Into::into),
            checked: false,
            separated: false,
            enabled,
            command: true,
            action,
        };
        let id = track.id;
        let others = !justice_core::groups::choices(&self.project, id).is_empty();
        let inside = justice_core::groups::group_of(&self.project, track).is_some();
        vec![
            MenuItem {
                separated: true,
                ..item(
                    tr("Group selected tracks"),
                    Some("Ctrl+G"),
                    true,
                    MenuAction::Run(crate::palette::Command::GroupTracks),
                )
            },
            item(
                tr("Add to group"),
                Some("▸"),
                others,
                MenuAction::Open(MenuKind::AddToGroup(id)),
            ),
            item(
                tr("Remove from group"),
                None,
                inside,
                MenuAction::Output(id, None),
            ),
            item(
                tr("Output"),
                Some("▸"),
                true,
                MenuAction::Open(MenuKind::Output(id)),
            ),
        ]
    }

    /// Opens `kind` where the open menu is, in its place.
    fn swap_menu(&mut self, kind: MenuKind, cx: &mut Context<'_, Self>) {
        let width = width_for(&self.menu_items(kind));
        if let Some(menu) = &mut self.menu {
            (menu.kind, menu.width, menu.max_height) = (kind, width, None);
        }
        cx.notify();
    }

    /// "Show automation" for a track's or a clip's menu, or "Hide" while the lanes show.
    /// `index` is the track's.
    fn automation_item(&self, index: usize) -> Option<MenuItem> {
        let track = self.project.tracks.get(index)?;
        let shown = self.automation.open.contains_key(&track.id);
        Some(MenuItem {
            swatch: None,
            label: if shown {
                tr("Hide automation")
            } else {
                tr("Show automation")
            }
            .into(),
            hint: None,
            checked: false,
            separated: true,
            enabled: true,
            command: true,
            action: MenuAction::ToggleLanes(index),
        })
    }

    /// The right-click menu on notes, and its submenus (editing_tools.png part 1).
    fn note_context_items(&self, kind: MenuKind) -> Vec<MenuItem> {
        use crate::piano_roll::{ChordKind, NoteTool};
        use justice_core::notes::tools::{Arpeggio, shapes};
        let item = |label: &str, hint: &str, separated, enabled, action| MenuItem {
            swatch: None,
            label: SharedString::from(label.to_owned()),
            hint: (!hint.is_empty()).then(|| SharedString::from(hint.to_owned())),
            checked: false,
            separated,
            enabled,
            command: true,
            action,
        };
        let note = |command| MenuAction::Notes(command);
        let tool = |tool| MenuAction::Notes(NoteCommand::Tool(tool));
        let scale = self.project.scale.is_some();
        match kind {
            MenuKind::NoteTranspose => vec![
                item(
                    tr("Up a semitone"),
                    "↑",
                    false,
                    true,
                    note(NoteCommand::Transpose(1)),
                ),
                item(
                    tr("Down a semitone"),
                    "↓",
                    false,
                    true,
                    note(NoteCommand::Transpose(-1)),
                ),
                item(
                    tr("Up an octave"),
                    "Ctrl+↑",
                    false,
                    true,
                    note(NoteCommand::Transpose(12)),
                ),
                item(
                    tr("Down an octave"),
                    "Ctrl+↓",
                    false,
                    true,
                    note(NoteCommand::Transpose(-12)),
                ),
            ],
            MenuKind::NoteChord => vec![
                item(
                    tr("Major"),
                    "",
                    false,
                    true,
                    tool(NoteTool::Chord(ChordKind::Shape(shapes::MAJOR))),
                ),
                item(
                    tr("Minor"),
                    "",
                    false,
                    true,
                    tool(NoteTool::Chord(ChordKind::Shape(shapes::MINOR))),
                ),
                item(
                    "7",
                    "",
                    false,
                    true,
                    tool(NoteTool::Chord(ChordKind::Shape(shapes::SEVENTH))),
                ),
                item(
                    "maj7",
                    "",
                    false,
                    true,
                    tool(NoteTool::Chord(ChordKind::Shape(shapes::MAJOR_SEVENTH))),
                ),
                item(
                    "m7",
                    "",
                    false,
                    true,
                    tool(NoteTool::Chord(ChordKind::Shape(shapes::MINOR_SEVENTH))),
                ),
                item(
                    "sus4",
                    "",
                    false,
                    true,
                    tool(NoteTool::Chord(ChordKind::Shape(shapes::SUS4))),
                ),
                item(
                    tr("Octave"),
                    "",
                    false,
                    true,
                    tool(NoteTool::Chord(ChordKind::Shape(shapes::OCTAVE))),
                ),
                item(
                    tr("From the scale"),
                    "",
                    false,
                    scale,
                    tool(NoteTool::Chord(ChordKind::FromScale(3))),
                ),
            ],
            MenuKind::NoteArpeggio => vec![
                item(
                    tr("Up"),
                    "",
                    false,
                    true,
                    tool(NoteTool::Arpeggio(Arpeggio::Up)),
                ),
                item(
                    tr("Down"),
                    "",
                    false,
                    true,
                    tool(NoteTool::Arpeggio(Arpeggio::Down)),
                ),
                item(
                    tr("Up and down"),
                    "",
                    false,
                    true,
                    tool(NoteTool::Arpeggio(Arpeggio::UpDown)),
                ),
            ],
            _ => vec![
                item(
                    tr("Quantize"),
                    "Ctrl+U",
                    false,
                    true,
                    note(NoteCommand::Quantize),
                ),
                item(
                    tr("Quantize…"),
                    "",
                    false,
                    true,
                    note(NoteCommand::QuantizePanel),
                ),
                item(
                    tr("Legato"),
                    "",
                    false,
                    true,
                    note(NoteCommand::Edit(crate::piano_roll::NoteEdit::Legato)),
                ),
                item(
                    tr("Transpose"),
                    "",
                    false,
                    true,
                    MenuAction::Submenu(MenuKind::NoteTranspose),
                ),
                item(
                    tr("Snap to scale"),
                    "",
                    false,
                    scale,
                    tool(NoteTool::SnapToScale),
                ),
                item(
                    tr("Chord"),
                    "",
                    true,
                    true,
                    MenuAction::Submenu(MenuKind::NoteChord),
                ),
                item(tr("Strum…"), "", false, true, note(NoteCommand::StrumPanel)),
                item(
                    tr("Arpeggio"),
                    "",
                    false,
                    true,
                    MenuAction::Submenu(MenuKind::NoteArpeggio),
                ),
                item(tr("Humanize"), "", false, true, tool(NoteTool::Humanize)),
                item(
                    tr("Velocity ramp"),
                    "",
                    false,
                    true,
                    tool(NoteTool::VelocityRamp),
                ),
                item(
                    tr("Duplicate"),
                    "Ctrl+D",
                    true,
                    true,
                    note(NoteCommand::Duplicate),
                ),
                item(tr("Delete"), "Del", false, true, note(NoteCommand::Delete)),
            ],
        }
    }

    fn menu_items(&self, kind: MenuKind) -> Vec<MenuItem> {
        match kind {
            MenuKind::ArrangementGrid | MenuKind::PianoGrid => {
                let current = if kind == MenuKind::PianoGrid {
                    self.piano_grid
                } else {
                    self.arrangement_grid
                };
                let mut items = vec![MenuItem {
                    swatch: None,
                    label: tr("Adaptive").into(),
                    hint: Some(tr("follows zoom").into()),
                    checked: current == GridMode::Adaptive,
                    separated: false,
                    enabled: true,
                    command: false,
                    action: MenuAction::Grid(kind, GridMode::Adaptive),
                }];
                items.extend(Division::ALL.into_iter().map(|division| MenuItem {
                    swatch: None,
                    label: division.label().into(),
                    hint: None,
                    checked: current == GridMode::Fixed(division),
                    separated: division.starts_group(),
                    enabled: true,
                    command: false,
                    action: MenuAction::Grid(kind, GridMode::Fixed(division)),
                }));
                items.push(MenuItem {
                    swatch: None,
                    label: tr("Snap to grid").into(),
                    hint: Some("Ctrl+4".into()),
                    checked: self.snap,
                    separated: true,
                    enabled: true,
                    command: false,
                    action: MenuAction::ToggleSnap,
                });
                items
            }
            MenuKind::NoteContext
            | MenuKind::NoteTranspose
            | MenuKind::NoteChord
            | MenuKind::NoteArpeggio => self.note_context_items(kind),
            // Drawn by its own view (recent_submenu), not as items.
            MenuKind::Recent => Vec::new(),
            MenuKind::Templates => {
                let item = |label: SharedString, separated, action| MenuItem {
                    swatch: None,
                    label,
                    hint: None,
                    checked: false,
                    separated,
                    enabled: true,
                    command: true,
                    action,
                };
                let templates = crate::templates::templates();
                let count = templates.len();
                templates
                    .iter()
                    .enumerate()
                    .map(|(index, template)| {
                        let name = crate::templates::name_of(template);
                        item(name.into(), false, MenuAction::OpenTemplate(index))
                    })
                    .chain(std::iter::once(item(
                        tr("Manage templates…").into(),
                        count > 0,
                        MenuAction::ManageTemplates,
                    )))
                    .collect()
            }
            MenuKind::PianoLane => {
                use justice_core::controls::Control;
                let clip = self.piano_clip().map(|(_, clip)| clip);
                crate::control_strip::choices(clip)
                    .into_iter()
                    .map(|shown| MenuItem {
                        swatch: None,
                        label: crate::control_strip::lane_name(shown).into(),
                        hint: match shown {
                            Some(Control::Cc(n))
                                if crate::control_strip::lane_name(shown) != format!("CC {n}") =>
                            {
                                Some(format!("CC {n}").into())
                            }
                            _ => None,
                        },
                        checked: self.piano.shown == shown,
                        separated: false,
                        enabled: true,
                        command: false,
                        action: MenuAction::PianoLane(shown),
                    })
                    .collect()
            }
            MenuKind::Crossfade(clip) => {
                use justice_core::FadeCurve;
                let now = self.crossfade_curve(clip);
                [
                    (tr("Equal power"), FadeCurve::EqualPower),
                    (tr("Linear"), FadeCurve::Linear),
                ]
                .into_iter()
                .map(|(label, curve)| MenuItem {
                    swatch: None,
                    label: label.into(),
                    hint: None,
                    checked: now == curve,
                    separated: false,
                    enabled: true,
                    command: false,
                    action: MenuAction::CrossfadeCurve(clip, curve),
                })
                .collect()
            }
            MenuKind::Notes => {
                use crate::piano_roll::NoteEdit;
                let selected = self.has_selected_notes();
                let scoped = |some: &str, all: &str| if selected { some } else { all }.to_owned();
                let item = |label: String, hint: &str, separated, enabled, command| MenuItem {
                    swatch: None,
                    label: label.into(),
                    hint: Some(SharedString::from(hint.to_owned())),
                    checked: false,
                    separated,
                    enabled,
                    command: true,
                    action: MenuAction::Notes(command),
                };
                vec![
                    item(
                        tr("Select all").into(),
                        "Ctrl+A",
                        false,
                        true,
                        NoteCommand::SelectAll,
                    ),
                    item(
                        scoped(
                            tr("Quantize starts (selected)"),
                            tr("Quantize starts (all)"),
                        ),
                        "Ctrl+U",
                        true,
                        true,
                        NoteCommand::Quantize,
                    ),
                    item(
                        scoped(
                            tr("Quantize lengths (selected)"),
                            tr("Quantize lengths (all)"),
                        ),
                        "Ctrl+Shift+U",
                        false,
                        true,
                        NoteCommand::Edit(NoteEdit::QuantizeLengths),
                    ),
                    item(
                        scoped(tr("Legato (selected)"), tr("Legato (all)")),
                        "Ctrl+Shift+L",
                        false,
                        true,
                        NoteCommand::Edit(NoteEdit::Legato),
                    ),
                    item(
                        tr("Velocity +10").into(),
                        "Alt+Up",
                        true,
                        true,
                        NoteCommand::Edit(NoteEdit::Velocity(10)),
                    ),
                    item(
                        tr("Velocity −10").into(),
                        "Alt+Down",
                        false,
                        true,
                        NoteCommand::Edit(NoteEdit::Velocity(-10)),
                    ),
                    item(
                        tr("Octave up").into(),
                        "Ctrl+Up",
                        true,
                        selected,
                        NoteCommand::Transpose(12),
                    ),
                    item(
                        tr("Octave down").into(),
                        "Ctrl+Down",
                        false,
                        selected,
                        NoteCommand::Transpose(-12),
                    ),
                    item(
                        scoped(tr("Duplicate (selected)"), tr("Duplicate (all)")),
                        "Ctrl+D",
                        false,
                        true,
                        NoteCommand::Duplicate,
                    ),
                    item(
                        tr("Roll…").into(),
                        "Alt+R",
                        false,
                        selected,
                        NoteCommand::Roll,
                    ),
                    item(
                        tr("Quantize…").into(),
                        "",
                        false,
                        true,
                        NoteCommand::QuantizePanel,
                    ),
                    item(
                        tr("Strum…").into(),
                        "",
                        false,
                        true,
                        NoteCommand::StrumPanel,
                    ),
                    item(
                        tr("Delete").into(),
                        "Del",
                        false,
                        selected,
                        NoteCommand::Delete,
                    ),
                ]
            }
            MenuKind::Clip(id) => {
                let audio_shaped = self.project.tracks.iter().find_map(|track| {
                    track.clips.iter().find_map(|clip| match clip {
                        justice_core::Clip::Audio(audio) if audio.id == id => {
                            Some(!audio.gain_points.is_empty() || audio.gain_db.abs() >= 0.05)
                        }
                        _ => None,
                    })
                });
                let several = self.clips.selection.len() > 1;
                // On a take's strip its own commands come first, and the clip's say "clip".
                let on_take = self.clips.menu_take.is_some();
                let mut items = if on_take {
                    self.take_items(id)
                } else {
                    Vec::new()
                };
                let named = !items.is_empty();
                items.extend([
                    {
                        // Already the loop: the same command stops it, as Ctrl+L does.
                        let looped = self.looping && self.selection == self.selected_clips_range();
                        MenuItem {
                            swatch: None,
                            label: if looped {
                                tr("Stop looping")
                            } else if several {
                                tr("Loop selected clips")
                            } else {
                                tr("Loop this clip")
                            }
                            .into(),
                            hint: (looped || (!self.looping && self.selection.is_none()))
                                .then(|| "Ctrl+L".into()),
                            checked: false,
                            separated: named,
                            enabled: true,
                            command: true,
                            action: if looped {
                                MenuAction::Run(crate::palette::Command::ToggleLoop)
                            } else {
                                MenuAction::LoopSelectedClips
                            },
                        }
                    },
                    MenuItem {
                        swatch: None,
                        label: if several {
                            tr("Duplicate clips")
                        } else if named {
                            tr("Duplicate clip")
                        } else {
                            tr("Duplicate")
                        }
                        .into(),
                        hint: Some("Ctrl+D".into()),
                        checked: false,
                        separated: true,
                        enabled: true,
                        command: true,
                        action: MenuAction::Run(crate::palette::Command::Duplicate),
                    },
                    MenuItem {
                        swatch: None,
                        label: if several {
                            tr("Delete clips")
                        } else if named {
                            tr("Delete clip and its takes")
                        } else {
                            tr("Delete")
                        }
                        .into(),
                        hint: Some("Del".into()),
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::Run(crate::palette::Command::DeleteClips),
                    },
                    MenuItem {
                        swatch: None,
                        label: tr("Split here").into(),
                        hint: Some(tr("Ctrl+E at the playhead").into()),
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::SplitAt(self.clips.menu_tick),
                    },
                    MenuItem {
                        swatch: None,
                        label: tr("Glue").into(),
                        hint: Some("Ctrl+J".into()),
                        checked: false,
                        separated: false,
                        enabled: self.clips.selection.len() > 1,
                        command: true,
                        action: MenuAction::Run(crate::palette::Command::GlueClips),
                    },
                    {
                        // Checked when every selected audio clip plays backwards.
                        let (any, all) = self.selected_audio_reversed();
                        MenuItem {
                            swatch: None,
                            label: tr("Reverse").into(),
                            hint: None,
                            checked: any && all,
                            separated: false,
                            enabled: any || audio_shaped.is_some(),
                            command: false,
                            action: MenuAction::ReverseClips,
                        }
                    },
                    {
                        // Mute when any selected clip plays; unmute when all are muted.
                        let mute = self.project.tracks.iter().any(|track| {
                            track.clips.iter().any(|clip| {
                                self.clips.selection.contains(&clip.id()) && !clip.muted()
                            })
                        });
                        MenuItem {
                            swatch: None,
                            label: if mute { tr("Mute") } else { tr("Unmute") }.into(),
                            hint: Some(tr("Alt+3: mute tool").into()),
                            checked: false,
                            separated: false,
                            enabled: true,
                            command: true,
                            action: MenuAction::MuteSelected(mute),
                        }
                    },
                ]);
                items.push(MenuItem {
                    swatch: None,
                    label: if several {
                        tr("Bounce selected clips")
                    } else {
                        tr("Bounce clip")
                    }
                    .into(),
                    hint: Some(tr("new audio track").into()),
                    checked: false,
                    separated: true,
                    enabled: true,
                    command: true,
                    action: MenuAction::BounceClips,
                });
                if !on_take {
                    items.extend(self.take_items(id));
                }
                if audio_shaped.is_some() {
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Slice at hits").into(),
                        hint: None,
                        checked: false,
                        separated: true,
                        enabled: true,
                        command: true,
                        action: MenuAction::SliceAtHits,
                    });
                    let one_file = self.plays_one_file(id);
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Slice to Sampler").into(),
                        hint: Some(
                            if one_file {
                                tr("a key for each hit")
                            } else {
                                tr("one take only")
                            }
                            .into(),
                        ),
                        checked: false,
                        separated: false,
                        enabled: one_file,
                        command: true,
                        action: MenuAction::SliceToSampler(id),
                    });
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Normalize").into(),
                        hint: Some(tr("peak at -0.3 dB").into()),
                        checked: false,
                        separated: true,
                        enabled: true,
                        command: true,
                        action: MenuAction::Normalize(id),
                    });
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Loops Follow the Tempo").into(),
                        hint: None,
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::Run(crate::palette::Command::LoopsFollowTempo),
                    });
                }
                if audio_shaped.is_none() {
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Export clip as MIDI…").into(),
                        hint: None,
                        checked: false,
                        separated: true,
                        enabled: true,
                        command: true,
                        action: MenuAction::ExportClipMidi(id),
                    });
                }
                if let Some(shaped) = audio_shaped {
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Reset volume line").into(),
                        hint: Some(tr("0 dB").into()),
                        checked: false,
                        separated: false,
                        enabled: shaped,
                        command: true,
                        action: MenuAction::ResetClipGain(id),
                    });
                }
                let track = self
                    .project
                    .tracks
                    .iter()
                    .position(|track| track.clips.iter().any(|clip| clip.id() == id));
                items.extend(track.and_then(|index| self.automation_item(index)));
                items
            }
            MenuKind::Track(index) => {
                let slot = self.project.tracks.get(index).map(|t| t.color_slot());
                let mut items = vec![
                    MenuItem {
                        swatch: None,
                        label: tr("Rename").into(),
                        hint: Some("F2".into()),
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::RenameTrack(index),
                    },
                    MenuItem {
                        swatch: None,
                        label: tr("Duplicate track").into(),
                        hint: Some("Ctrl+Shift+D".into()),
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::DuplicateTrack(index),
                    },
                    MenuItem {
                        swatch: None,
                        label: tr("Remove instrument").into(),
                        hint: None,
                        checked: false,
                        separated: true,
                        enabled: self
                            .project
                            .tracks
                            .get(index)
                            .is_some_and(|track| track.instrument.is_some()),
                        command: true,
                        action: MenuAction::RemoveInstrument(index),
                    },
                    MenuItem {
                        swatch: None,
                        label: tr("Delete track").into(),
                        hint: Some("Ctrl+Del".into()),
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::DeleteTrack(index),
                    },
                ];
                items.extend(self.freeze_items(index));
                items.extend(self.group_items(index));
                items.extend(self.automation_item(index));
                items.extend((0..justice_core::TRACK_COLORS).map(|color| MenuItem {
                    swatch: None,
                    // Named when drawn, from the theme's colour.
                    label: tr("Colour").into(),
                    hint: None,
                    checked: slot == Some(usize::from(color)),
                    separated: color == 0,
                    enabled: true,
                    command: true,
                    action: MenuAction::TrackColor(index, color),
                }));
                items
            }
            MenuKind::ScaleRoot | MenuKind::ScaleMode => {
                use justice_core::scale::{Mode, Scale};
                let current = self.project.scale;
                let item = |label: String, checked: bool, separated: bool, scale| MenuItem {
                    swatch: None,
                    label: SharedString::from(label),
                    hint: None,
                    checked,
                    separated,
                    enabled: true,
                    command: false,
                    action: MenuAction::SetScale(scale),
                };
                if kind == MenuKind::ScaleRoot {
                    let mode = current.map_or(Mode::Major, |scale| scale.mode);
                    (0..12_u8)
                        .map(|root| {
                            item(
                                Scale { root, mode }.note_name(root).to_owned(),
                                current.is_some_and(|scale| scale.root == root),
                                false,
                                Some(Scale { root, mode }),
                            )
                        })
                        .collect()
                } else {
                    let root = current.map_or(0, |scale| scale.root);
                    let mut items = vec![item(
                        tr("No scale").to_owned(),
                        current.is_none(),
                        false,
                        None,
                    )];
                    items.extend(Mode::ALL.iter().enumerate().map(|(index, &mode)| {
                        item(
                            tr(mode.name()).to_owned(),
                            current.is_some_and(|scale| scale.mode == mode),
                            index == 0,
                            Some(Scale { root, mode }),
                        )
                    }));
                    items
                }
            }
            MenuKind::Time => {
                use crate::palette::Command;
                let selected = self.selection.is_some();
                let item =
                    |label: &'static str, hint: &'static str, separated, enabled, command| {
                        MenuItem {
                            swatch: None,
                            label: label.into(),
                            hint: (!hint.is_empty()).then(|| hint.into()),
                            checked: false,
                            separated,
                            enabled,
                            command: true,
                            action: MenuAction::Run(command),
                        }
                    };
                let keys = |keys| if self.time_has_keys() { keys } else { "" };
                vec![
                    self.add_marker_here_item(),
                    item(
                        tr("Duplicate time"),
                        if selected {
                            keys("Ctrl+D")
                        } else {
                            tr("select a range")
                        },
                        false,
                        selected,
                        Command::DuplicateTime,
                    ),
                    item(
                        tr("Delete time"),
                        keys("Del"),
                        false,
                        selected,
                        Command::DeleteTime,
                    ),
                    item(
                        tr("Insert empty time"),
                        "",
                        false,
                        selected,
                        Command::InsertTime,
                    ),
                    item(
                        tr("Insert a bar at the playhead"),
                        "",
                        true,
                        true,
                        Command::InsertBar,
                    ),
                    item(
                        self.loop_label(),
                        "Ctrl+L",
                        true,
                        self.can_toggle_loop(),
                        Command::ToggleLoop,
                    ),
                    MenuItem {
                        swatch: None,
                        checked: self.tempo_lane,
                        ..item(tr("Tempo lane"), "", true, true, Command::ToggleTempoLane)
                    },
                ]
            }
            MenuKind::App => {
                use crate::palette::Command;
                let item = |label: &str, hint: &str, separated, command| MenuItem {
                    swatch: None,
                    label: SharedString::from(label.to_owned()),
                    hint: (!hint.is_empty()).then(|| SharedString::from(hint.to_owned())),
                    checked: false,
                    separated,
                    enabled: true,
                    command: true,
                    action: MenuAction::Run(command),
                };
                let recent =
                    !self.recent_projects().is_empty() || !self.unsaved_sessions().is_empty();
                let templates = !crate::templates::templates().is_empty();
                let mut items = vec![
                    item(tr("New project"), "Ctrl+N", false, Command::NewProject),
                    MenuItem {
                        swatch: None,
                        label: tr("New from template").into(),
                        hint: (!templates).then(|| tr("none").into()),
                        checked: false,
                        separated: false,
                        enabled: templates,
                        command: true,
                        action: MenuAction::Submenu(MenuKind::Templates),
                    },
                    item(tr("Open project…"), "Ctrl+O", false, Command::OpenProject),
                    MenuItem {
                        swatch: None,
                        label: tr("Recent projects").into(),
                        hint: (!recent).then(|| "none".into()),
                        checked: false,
                        separated: false,
                        enabled: recent,
                        command: true,
                        action: MenuAction::Submenu(MenuKind::Recent),
                    },
                    item(tr("Save"), "Ctrl+S", true, Command::Save),
                    item(tr("Save as…"), "Ctrl+Shift+S", false, Command::SaveAs),
                    item(tr("Save as template…"), "", false, Command::SaveAsTemplate),
                    item(tr("Import MIDI file…"), "", false, Command::ImportMidi),
                    item(tr("Export song as MIDI…"), "", false, Command::ExportMidi),
                    item(tr("Export…"), "Ctrl+Shift+R", false, Command::Export),
                    item(tr("Backups…"), "", false, Command::Backups),
                    item(tr("Undo History…"), "", true, Command::UndoHistory),
                ];
                items.extend([
                    item(tr("Preferences…"), "Ctrl+.", true, Command::Preferences),
                    item(
                        tr("Audio settings…"),
                        "Ctrl+,",
                        false,
                        Command::AudioSettings,
                    ),
                    item(tr("Plug-ins…"), "", false, Command::PluginManager),
                    item(
                        tr("Keyboard shortcuts"),
                        "Ctrl+K",
                        false,
                        Command::ShowShortcuts,
                    ),
                    item(
                        tr("All commands…"),
                        "Ctrl+P",
                        false,
                        Command::OpenCommandPalette,
                    ),
                ]);
                items
            }
            MenuKind::Control(param) => {
                let learning = self.midi.learning == Some(param);
                let mut items = vec![MenuItem {
                    swatch: None,
                    label: if learning {
                        tr("Learning: move a control…").into()
                    } else {
                        tr("Learn MIDI").into()
                    },
                    hint: Some(crate::names::param_name(param).into()),
                    checked: learning,
                    separated: false,
                    enabled: true,
                    command: true,
                    action: MenuAction::LearnMidi(param),
                }];
                if let Some(mapping) = self.project.midi_map.iter().find(|m| m.param == param) {
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Forget MIDI").into(),
                        hint: Some(
                            format!("CC {} · ch {}", mapping.controller, mapping.channel + 1)
                                .into(),
                        ),
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::ForgetMidi(param),
                    });
                }
                items.push(MenuItem {
                    swatch: None,
                    label: tr("Show automation").into(),
                    hint: Some("Alt+A".into()),
                    checked: false,
                    separated: true,
                    enabled: true,
                    command: true,
                    action: MenuAction::ShowAutomation(param),
                });
                if crate::automation::is_automated(&self.project, param) {
                    items.push(MenuItem {
                        swatch: None,
                        label: tr("Clear automation").into(),
                        hint: None,
                        checked: false,
                        separated: false,
                        enabled: true,
                        command: true,
                        action: MenuAction::ClearAutomation(param),
                    });
                }
                items
            }
            MenuKind::Marker(id) => self.marker_menu(id),
            MenuKind::DrumKit
            | MenuKind::DrumStep
            | MenuKind::DrumPad(_)
            | MenuKind::DrumChoke(_) => self.drum_menu(kind),
            MenuKind::Sidechain(track, effect) => self.sidechain_menu((track, effect)),
            MenuKind::TrackInput(track) => self.track_input_menu(track),
            MenuKind::TrackKeyboard(track) => self.track_keyboard_menu(track),
            MenuKind::TrackMidiChannel(track) => self.track_midi_channel_menu(track),
            MenuKind::Output(track) | MenuKind::AddToGroup(track) => {
                let current = self
                    .project
                    .track(track)
                    .and_then(|track| justice_core::groups::group_of(&self.project, track))
                    .map(|group| group.id);
                let item = |label: SharedString, to| MenuItem {
                    label,
                    hint: None,
                    checked: current == to,
                    separated: false,
                    enabled: true,
                    command: false,
                    action: MenuAction::Output(track, to),
                    swatch: to,
                };
                let master = matches!(kind, MenuKind::Output(_));
                master
                    .then(|| item(tr("Master").into(), None))
                    .into_iter()
                    .chain(
                        justice_core::groups::choices(&self.project, track)
                            .into_iter()
                            .filter_map(|id| self.project.track(id))
                            .map(|group| item(group.name.clone().into(), Some(group.id))),
                    )
                    .collect()
            }
            MenuKind::AutomationTool => vec![MenuItem {
                label: tr("Automation follows clips").into(),
                hint: None,
                checked: self.app_settings.automation_follows,
                separated: false,
                enabled: true,
                command: true,
                action: MenuAction::AutomationFollows,
                swatch: None,
            }],
            MenuKind::Record => {
                use crate::app::Lead;
                let now = self.app_settings.lead();
                let seconds = |n: u32| tr_plural!("{n} second", "{n} seconds", n as usize);
                let bars = |n: u32| tr_plural!("{n} bar", "{n} bars", n as usize);
                [
                    (Lead::Bars(0), tr("No count-in").to_owned(), false),
                    (Lead::Seconds(3), seconds(3), true),
                    (Lead::Seconds(5), seconds(5), false),
                    (Lead::Seconds(10), seconds(10), false),
                    (Lead::Bars(1), bars(1), true),
                    (Lead::Bars(2), bars(2), false),
                ]
                .into_iter()
                .map(|(lead, label, separated)| MenuItem {
                    label: label.into(),
                    hint: None,
                    checked: now == lead,
                    separated,
                    enabled: true,
                    command: false,
                    action: MenuAction::CountIn(lead),
                    swatch: None,
                })
                .collect()
            }
            MenuKind::Loop => {
                use crate::palette::Command;
                let item = |label: &'static str, checked, command| MenuItem {
                    label: label.into(),
                    hint: None,
                    checked,
                    separated: false,
                    enabled: true,
                    command: true,
                    action: MenuAction::Run(command),
                    swatch: None,
                };
                vec![
                    MenuItem {
                        hint: Some("Ctrl+L".into()),
                        ..item(self.loop_label(), false, Command::ToggleLoop)
                    },
                    MenuItem {
                        separated: true,
                        ..item(
                            tr("A take each pass"),
                            self.loop_takes,
                            Command::ToggleLoopTakes,
                        )
                    },
                ]
            }
            MenuKind::Automation(index) | MenuKind::AutomationLane(index, _) => {
                // The row after the last track is the master's.
                let (shown, mut groups, owner) = match self.project.tracks.get(index) {
                    Some(track) => (
                        self.shown_param(track),
                        justice_core::automatable(track),
                        track.id,
                    ),
                    None if index == self.project.tracks.len() => (
                        self.master_shown_param(),
                        justice_core::automatable_on_master(&self.project),
                        justice_core::TrackId::MASTER,
                    ),
                    None => return Vec::new(),
                };
                // A lane under its track chooses what that lane shows.
                let lane = match kind {
                    MenuKind::AutomationLane(_, place) => Some(place),
                    _ => None,
                };
                let shown = lane
                    .and_then(|place| self.automation.open.get(&owner)?.get(place).copied())
                    .unwrap_or(shown);
                groups.extend(self.plugin_param_groups(owner));
                let mut items = Vec::new();
                for (group, params) in groups {
                    for (position, param) in params.into_iter().enumerate() {
                        let automated = crate::automation::is_automated(&self.project, param);
                        items.push(MenuItem {
                            swatch: None,
                            label: self.param_name(param).into(),
                            hint: Some(
                                if automated {
                                    tr_format!("{group} · automated", group = group)
                                } else {
                                    group.clone()
                                }
                                .into(),
                            ),
                            checked: param == shown,
                            separated: position == 0 && !items.is_empty(),
                            enabled: true,
                            command: true,
                            action: match lane {
                                Some(place) => MenuAction::ChooseLane(index, place, param),
                                None => MenuAction::ShowAutomation(param),
                            },
                        });
                    }
                }
                items
            }
            MenuKind::CardParam(key, id) => {
                let item = |label: &'static str, separated, enabled, action| MenuItem {
                    swatch: None,
                    label: label.into(),
                    hint: None,
                    checked: false,
                    separated,
                    enabled,
                    command: true,
                    action,
                };
                let param = justice_core::Param::Plugin(key.0, key.1, id);
                vec![
                    item(
                        tr("Show automation"),
                        false,
                        true,
                        MenuAction::ShowAutomation(param),
                    ),
                    item(
                        tr("Remove from card"),
                        true,
                        true,
                        MenuAction::HideFromCard(key, id),
                    ),
                    item(
                        tr("Back to the first parameters"),
                        false,
                        self.has_card_choice(key),
                        MenuAction::UsualCard(key),
                    ),
                ]
            }
            MenuKind::Presets => {
                // The user's own come before the factory's: a saved sound shows its own name.
                let own = self
                    .selected_synth()
                    .and_then(|settings| self.user_presets.matching(settings));
                let current = self.selected_preset().filter(|_| own.is_none());
                let command = |label: SharedString, separated, action| MenuItem {
                    swatch: None,
                    label,
                    hint: None,
                    checked: false,
                    separated,
                    enabled: true,
                    command: true,
                    action,
                };
                // First: in reach however many presets there are, and far from Delete.
                let mut items = vec![command(
                    tr("Save preset…").into(),
                    false,
                    MenuAction::SavePreset,
                )];
                let factory = justice_core::presets::presets()
                    .into_iter()
                    .enumerate()
                    .map(|(index, preset)| MenuItem {
                        swatch: None,
                        label: preset.name.into(),
                        hint: Some(preset.kind.into()),
                        checked: current == Some(index),
                        separated: index == 0,
                        enabled: true,
                        command: false,
                        action: MenuAction::LoadPreset(index),
                    });
                items.extend(factory);
                let presets = self.user_presets.all();
                items.extend(presets.iter().enumerate().map(|(index, preset)| MenuItem {
                    swatch: None,
                    label: shortened(&preset.name, 40).into(),
                    hint: Some("yours".into()),
                    checked: own == Some(index),
                    separated: index == 0,
                    enabled: true,
                    command: false,
                    action: MenuAction::LoadOwnPreset(index),
                }));
                // Only the one that is loaded: a slip can be undone by saving it again.
                if let Some((index, preset)) = own.and_then(|i| Some((i, presets.get(i)?))) {
                    let label =
                        tr_format!("Delete “{name}”", name = shortened(&preset.name, 32)).into();
                    items.push(command(label, true, MenuAction::DeletePreset(index)));
                }
                items
            }
        }
    }

    /// The recent projects the App menu offers: those that exist, other than the open one.
    fn recent_projects(&self) -> Vec<std::path::PathBuf> {
        let current = self
            .store
            .as_ref()
            .map(|store| store.document_path().to_path_buf());
        let mut recent = self.recent.others(current.as_deref());
        recent.truncate(crate::projects::RECENT_KEPT);
        recent
    }

    fn choose(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<'_, Self>) {
        // A click on a row with a submenu shows it, as hovering does.
        if let MenuAction::Submenu(kind) = action {
            if let Some(menu) = &mut self.menu {
                menu.sub = Some(kind);
            }
            cx.notify();
            return;
        }
        if let MenuAction::Open(kind) = action {
            self.swap_menu(kind, cx);
            return;
        }
        self.menu = None;
        match action {
            // After the click that chose it is done: a sheet the command opens takes the
            // focus, and the click must not land on it.
            MenuAction::OpenRecent(index) => self.open_recent(index, cx),
            MenuAction::OpenUnsaved(index) => self.open_unsaved(index, cx),
            MenuAction::OpenTemplate(index) => self.open_template(index, cx),
            MenuAction::ManageTemplates => self.manage_templates(cx),
            MenuAction::Freeze(index) => self.toggle_freeze(index, cx),
            MenuAction::BounceTrack(index) => self.bounce_track(index, cx),
            MenuAction::BounceClips => self.bounce_selected_clips(cx),
            MenuAction::AutomationFollows => {
                let follows = &mut self.app_settings.automation_follows;
                *follows = !*follows;
                self.app_settings.save();
            }
            MenuAction::CountIn(lead) => {
                use crate::app::Lead;
                let (bars, seconds) = match lead {
                    Lead::Bars(bars) => (bars, 0),
                    Lead::Seconds(seconds) => (0, seconds),
                };
                self.app_settings.count_in = bars;
                self.app_settings.count_in_seconds = seconds;
                self.app_settings.save();
            }
            MenuAction::Submenu(_) => {}
            MenuAction::PianoLane(shown) => self.show_piano_lane(shown, cx),
            MenuAction::ReverseClips => self.reverse_selected_clips(cx),
            MenuAction::CrossfadeCurve(clip, curve) => self.set_crossfade_curve(clip, curve, cx),
            MenuAction::SetScale(scale) => {
                let before = self.project.scale;
                self.commit(
                    justice_core::Edit::SetScale {
                        before,
                        after: scale,
                    },
                    justice_core::Coalesce::No,
                    cx,
                );
            }
            MenuAction::Run(command) => {
                let this = cx.entity();
                window.defer(cx, move |window, cx| {
                    this.update(cx, |this, cx| this.run_command(command, window, cx));
                });
            }
            MenuAction::Grid(MenuKind::PianoGrid, mode) => {
                self.piano_grid = mode;
                self.requantize(cx);
            }
            MenuAction::Grid(_, mode) => self.arrangement_grid = mode,
            MenuAction::ToggleSnap => self.toggle_snap(cx),
            MenuAction::LoadPreset(index) => self.load_preset(index, false, cx),
            MenuAction::DeleteTake(clip, take) => self.remove_take(clip, take, cx),
            MenuAction::KeepPlayingTakes => self.keep_playing_takes(cx),
            MenuAction::HideFromCard(key, id) => self.hide_from_card(key, id, cx),
            MenuAction::UsualCard(key) => self.choose_card(key, None, cx),
            MenuAction::LoadOwnPreset(index) => self.load_own_preset(index, cx),
            MenuAction::DeletePreset(index) => self.delete_preset(index, cx),
            MenuAction::SavePreset => self.name_preset(cx),
            MenuAction::LearnMidi(param) => self.learn_midi(param, cx),
            MenuAction::RenameTrack(index) => self.rename_track(index, cx),
            MenuAction::ResetClipGain(id) => self.reset_volume_line(id, cx),
            MenuAction::Normalize(clip) => self.normalize_clip(clip, cx),
            MenuAction::MuteSelected(muted) => {
                let selection = (*self.clips.selection).clone();
                self.mute_clips(&selection, muted, false, cx);
            }
            MenuAction::LoopSelectedClips => self.loop_selected_clips(cx),
            MenuAction::ExportClipMidi(id) => self.export_clip_midi(id, cx),
            MenuAction::SliceAtHits => self.slice_clips_at_hits(cx),
            MenuAction::SliceToSampler(id) => self.slice_to_sampler(id, cx),
            MenuAction::SplitAt(tick) => {
                let selection = (*self.clips.selection).clone();
                self.split_clips(&selection, tick, cx);
            }
            MenuAction::RemoveInstrument(index) => {
                if let Some(track) = self.project.tracks.get(index).map(|track| track.id) {
                    self.remove_instrument(track, cx);
                }
            }
            // On one of several selected tracks, the menu deletes them all.
            MenuAction::DeleteTrack(_) if !self.also_selected.is_empty() => {
                self.delete_selected_track(cx);
            }
            MenuAction::DeleteTrack(index) => self.delete_track(index, cx),
            // On one of several selected tracks, the menu duplicates them all.
            MenuAction::DuplicateTrack(_) if !self.also_selected.is_empty() => {
                self.duplicate_selected_tracks(cx);
            }
            MenuAction::DuplicateTrack(index) => self.duplicate_tracks(&[index], cx),
            MenuAction::TrackColor(index, color) => self.set_track_color(index, color, cx),
            MenuAction::Marker(action) => self.run_marker_action(action, cx),
            MenuAction::Drums(action) => self.run_drum_action(action, cx),
            MenuAction::Sidechain(track, effect, source) => {
                self.set_sidechain((track, effect), source, cx);
            }
            MenuAction::Output(track, to) => self.set_track_output(track, to, cx),
            MenuAction::TrackInput(track, input) => self.set_track_input(track, input, cx),
            MenuAction::TrackKeyboard(track, place) => self.set_track_keyboard(track, place, cx),
            MenuAction::TrackMidiChannel(track, channel) => {
                self.change_track_midi(track, |from| from.channel = channel, cx);
            }
            MenuAction::Open(_) => {}
            MenuAction::ForgetMidi(param) => self.forget_midi(param, cx),
            MenuAction::ShowAutomation(param) => self.show_automation(param, cx),
            MenuAction::ChooseLane(index, place, param) => {
                self.choose_lane(index, place, param, cx);
            }
            MenuAction::ToggleLanes(index) => self.toggle_track_lanes(index, cx),
            MenuAction::ClearAutomation(param) => self.clear_automation(param, cx),
            MenuAction::Notes(command) => match command {
                NoteCommand::SelectAll => self.select_all_notes(cx),
                NoteCommand::Quantize => self.quantize_notes(cx),
                NoteCommand::Edit(edit) => self.edit_notes(edit, cx),
                NoteCommand::Transpose(semitones) => {
                    self.move_selected_notes(0, semitones, cx);
                }
                NoteCommand::Duplicate => {
                    self.duplicate_selected_notes(cx);
                }
                NoteCommand::Roll => self.open_roll_panel(cx),
                NoteCommand::QuantizePanel => self.open_quantize_panel(cx),
                NoteCommand::StrumPanel => self.open_strum_panel(cx),
                NoteCommand::Tool(tool) => self.note_tool(tool, cx),
                NoteCommand::Delete => self.delete_selected_notes(cx),
            },
        }
        cx.notify();
    }

    /// Ctrl+4: snapping on or off in every view. Alt still inverts it while held.
    pub(crate) fn toggle_snap(&mut self, cx: &mut Context<'_, Self>) {
        self.snap = !self.snap;
        self.notify_user(
            if self.snap {
                tr("Snap to grid on")
            } else {
                tr("Snap to grid off (Alt snaps while held)")
            },
            cx,
        );
    }

    /// The open menu, over everything, with a transparent backdrop that closes it; and its
    /// open submenu beside the row that opened it.
    pub(crate) fn menu_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let menu = self.menu?;
        let items = self.menu_items(menu.kind);
        // Where the open submenu's row sits.
        let mut sub_row = None;
        let mut y = menu.anchor.y + px(4.0);
        for item in &items {
            if item.separated {
                y += px(SEPARATOR);
            }
            if let (MenuAction::Submenu(kind), Some(open)) = (item.action, menu.sub)
                && kind == open
            {
                sub_row = Some(y);
            }
            y += px(ITEM_HEIGHT);
        }
        let submenu = sub_row.zip(menu.sub).map(|(row, kind)| {
            if kind == MenuKind::Recent {
                self.recent_submenu(t, menu, row, cx)
            } else {
                let sub_items = self.menu_items(kind);
                let width = width_for(&sub_items);
                let x = if menu.room_right {
                    menu.anchor.x + px(menu.width - 2.0)
                } else {
                    (menu.anchor.x - px(width - 2.0)).max(px(4.0))
                };
                self.menu_card(
                    t,
                    menu,
                    sub_items,
                    point(x, row - px(4.0)),
                    width,
                    None,
                    true,
                    cx,
                )
            }
        });
        let card = self.menu_card(
            t,
            menu,
            items,
            menu.anchor,
            menu.width,
            menu.max_height,
            false,
            cx,
        );
        Some(
            div()
                .id("menu-backdrop")
                .absolute()
                .inset_0()
                // The click that closes the menu goes no further: on the button that opened
                // it, it would open it again.
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                )
                .child(card)
                .children(submenu)
                .into_any_element(),
        )
    }

    /// A menu's card of `items` at `anchor`: the open menu's own, or (`sub`) its submenu's.
    #[allow(clippy::too_many_arguments)]
    fn menu_card(
        &self,
        t: &Theme,
        menu: OpenMenu,
        items: Vec<MenuItem>,
        anchor: Point<Pixels>,
        width: f32,
        max_height: Option<Pixels>,
        sub: bool,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let color_names = theme::color_names(&t.clips);
        let hover = t.control;
        div()
            .id(if sub { "menu-sub" } else { "menu" })
            .absolute()
            .left(anchor.x)
            .top(anchor.y)
            .w(px(width))
            .py(px(4.0))
            .flex()
            .flex_col()
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .rounded(theme::RADIUS)
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
            }])
            .when_some(max_height, |card, height| {
                card.max_h(height).overflow_y_scroll()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(items.into_iter().enumerate().map(|(index, item)| {
                let action = item.action;
                let enabled = item.enabled;
                let opens = match action {
                    MenuAction::Submenu(kind) => Some(kind),
                    _ => None,
                };
                let label_color = if !enabled {
                    t.text_disabled
                } else if item.checked || item.command {
                    t.text
                } else {
                    t.text_muted
                };
                div()
                    .when(item.separated, |row| {
                        row.mt(px(4.0))
                            .pt(px(4.0))
                            .border_t_1()
                            .border_color(t.border)
                    })
                    .child(
                        div()
                            .id((if sub { "menu-sub-item" } else { "menu-item" }, index))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(ITEM_HEIGHT))
                            .mx(px(4.0))
                            .px(px(6.0))
                            .rounded(theme::RADIUS_SMALL)
                            .when(enabled, |row| {
                                row.cursor_pointer().hover(move |style| style.bg(hover))
                            })
                            .when(opens.is_some() && opens == menu.sub, |row| row.bg(hover))
                            // Hovering a row of the menu shows the submenu on its own row,
                            // hides it on any other.
                            .when(!sub, |row| {
                                row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                    let want = opens.filter(|_| enabled);
                                    if let Some(open) = &mut this.menu
                                        && *hovered
                                        && open.sub != want
                                    {
                                        open.sub = want;
                                        cx.notify();
                                    }
                                }))
                            })
                            .text_size(crate::theme::FONT_TEXT)
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(12.0))
                                    .text_color(t.accent)
                                    .font_weight(FontWeight::BOLD)
                                    .child(if item.checked { "✓" } else { "" }),
                            )
                            .when_some(
                                item.swatch
                                    .and_then(|id| self.project.track(id))
                                    .map(|track| t.track_color(track))
                                    .or(match action {
                                        MenuAction::TrackColor(_, color)
                                        | MenuAction::Marker(
                                            crate::song_markers::MarkerAction::Color(
                                                _,
                                                Some(color),
                                            ),
                                        ) => Some(t.clip_color(usize::from(color))),
                                        _ => None,
                                    }),
                                |row, color| {
                                    row.child(
                                        div().flex_none().size(px(10.0)).rounded_full().bg(color),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_color(label_color)
                                    .child(match action {
                                        MenuAction::TrackColor(_, color)
                                        | MenuAction::Marker(
                                            crate::song_markers::MarkerAction::Color(
                                                _,
                                                Some(color),
                                            ),
                                        ) => color_names[usize::from(color)].clone().into(),
                                        _ => item.label,
                                    }),
                            )
                            .children(item.hint.map(|hint| {
                                div()
                                    .flex_none()
                                    .max_w(px(width * 0.5))
                                    .truncate()
                                    .text_size(crate::theme::FONT_SMALL)
                                    .text_color(t.text_muted)
                                    .child(hint)
                            }))
                            .when(opens.is_some(), |row| {
                                row.child(crate::icons::icon(
                                    crate::icons::Icon::ChevronRight,
                                    10.0,
                                    if enabled {
                                        t.text_muted
                                    } else {
                                        t.text_disabled
                                    },
                                ))
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                if enabled {
                                    this.choose(action, window, cx);
                                }
                            })),
                    )
            }))
            .into_any_element()
    }

    /// Right arrow: opens the open menu's submenu (the first it has). True if it did.
    pub(crate) fn open_submenu_by_key(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some(menu) = self.menu else {
            return false;
        };
        if menu.sub.is_some() {
            return true;
        }
        let first = self
            .menu_items(menu.kind)
            .into_iter()
            .find_map(|item| match item.action {
                MenuAction::Submenu(kind) if item.enabled => Some(kind),
                _ => None,
            });
        if let (Some(kind), Some(open)) = (first, &mut self.menu) {
            open.sub = Some(kind);
            cx.notify();
        }
        true
    }

    /// Left arrow or Esc: closes only the open submenu. True if there was one.
    pub(crate) fn close_submenu(&mut self, cx: &mut Context<'_, Self>) -> bool {
        match &mut self.menu {
            Some(menu) if menu.sub.is_some() => {
                menu.sub = None;
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Recent projects' "Unsaved sessions": the automatic backups of projects never saved
    /// (this session's own left out), newest first, each tr("Unsaved session") and its age.
    fn unsaved_rows(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Vec<AnyElement> {
        let sessions = self.unsaved_sessions();
        if sessions.is_empty() {
            return Vec::new();
        }
        let hover = t.control;
        let mut rows = vec![
            div()
                .mx(px(12.0))
                .pt(px(if self.recent_projects().is_empty() {
                    4.0
                } else {
                    8.0
                }))
                .pb(px(4.0))
                .when(!self.recent_projects().is_empty(), |header| {
                    header.mt(px(4.0)).border_t_1().border_color(t.border)
                })
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(tr("UNSAVED SESSIONS"))
                .into_any_element(),
        ];
        rows.extend(sessions.iter().enumerate().map(|(index, (_, written))| {
            div()
                .id(("menu-unsaved-item", index))
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(ITEM_HEIGHT))
                .mx(px(4.0))
                .px(px(8.0))
                .rounded(theme::RADIUS_SMALL)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .text_size(crate::theme::FONT_TEXT)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_color(t.text)
                        .child(tr("Unsaved session")),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::theme::FONT_SMALL)
                        .text_color(t.text_muted)
                        .child(crate::recovery::ago(*written)),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.choose(MenuAction::OpenUnsaved(index), window, cx);
                }))
                .into_any_element()
        }));
        rows
    }

    /// The recent projects, beside the App menu's row at `row`: one line each, the name in
    /// full colour and its place muted, both cut short with an ellipsis rather than pushing
    /// the row out of line.
    fn recent_submenu(
        &self,
        t: &Theme,
        menu: OpenMenu,
        row: Pixels,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let hover = t.control;
        let x = if menu.room_right {
            menu.anchor.x + px(menu.width - 2.0)
        } else {
            (menu.anchor.x - px(RECENT_WIDTH - 2.0)).max(px(4.0))
        };
        div()
            .id("menu-recent")
            .absolute()
            .left(x)
            .top(row - px(4.0))
            .w(px(RECENT_WIDTH))
            .py(px(4.0))
            .flex()
            .flex_col()
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .rounded(theme::RADIUS)
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(
                self.recent_projects()
                    .iter()
                    .enumerate()
                    .map(|(index, document)| {
                        div()
                            .id(("menu-recent-item", index))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .h(px(ITEM_HEIGHT))
                            .mx(px(4.0))
                            .px(px(8.0))
                            .rounded(theme::RADIUS_SMALL)
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .text_size(crate::theme::FONT_TEXT)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_color(t.text)
                                    .child(crate::projects::project_name(document)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(RECENT_WIDTH * 0.45))
                                    .truncate()
                                    .text_size(crate::theme::FONT_SMALL)
                                    .text_color(t.text_muted)
                                    .child(crate::projects::project_place(document)),
                            )
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.choose(MenuAction::OpenRecent(index), window, cx);
                            }))
                    }),
            )
            .children(self.unsaved_rows(t, cx))
            .into_any_element()
    }
}
