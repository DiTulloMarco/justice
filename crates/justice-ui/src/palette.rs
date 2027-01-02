//! The command palette and the shortcuts guide: Justice's menu and its key reference.
//!
//! Instead of a row of File/Edit/View dropdowns, one sheet drops from the top of the window.
//!
//! - **Ctrl+P, command palette:** every command, grouped, with its shortcut.
//! - **Ctrl+K, shortcuts guide:** every shortcut, keys first, including mouse gestures, following
//!   Omarchy's rule that the K key shows the keybindings. Picking a row runs it when it can.
//!
//! Both filter with fuzzy matching as you type; arrows move; Enter runs; Esc closes.

use crate::{
    app::Workspace,
    panels::PanelId,
    theme::{self, Theme},
    widgets,
};
use gpui::{
    Context, Div, FontWeight, KeyDownEvent, MouseButton, SharedString, Window, actions, div,
    prelude::*, px,
};
use justice_i18n::{tr, tr_format};

actions!(
    command_center,
    [
        /// Close the command center.
        Dismiss,
        /// Run the selected command.
        Confirm,
        /// Select the previous command.
        SelectPrevious,
        /// Select the next command.
        SelectNext,
        /// Delete the last character of the query.
        Backspace,
        /// Type a space into the query.
        Space,
    ]
);

/// Key context of the command center; its bindings win over the workspace's.
pub const CONTEXT: &str = "CommandCenter";

/// Key bindings active while the command center is open.
pub fn key_bindings() -> Vec<gpui::KeyBinding> {
    use gpui::KeyBinding;
    vec![
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm, Some(CONTEXT)),
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("backspace", Backspace, Some(CONTEXT)),
        KeyBinding::new("space", Space, Some(CONTEXT)),
    ]
}

/// Something the command center can run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Save the project.
    Save,
    /// Save the project into a new folder, choosing its name and place.
    SaveAs,
    /// Quit Justice.
    Quit,
    /// Undo the last edit.
    Undo,
    /// Redo the last undone edit.
    Redo,
    /// Play or stop.
    PlayStop,
    /// Continue playback from where it stopped.
    Continue,
    /// Start marker to the beginning.
    ReturnToStart,
    /// Arm or disarm recording.
    ToggleRecord,
    /// Punch in and out over the selection (or the loop), or stop punching.
    TogglePunch,
    /// Set the punch range to the selected time range.
    SetPunchFromSelection,
    /// Record a take a pass while looping, or record straight on.
    ToggleLoopTakes,
    /// Loop the selected time range, or stop looping.
    ToggleLoop,
    /// Turn the metronome on or off.
    ToggleMetronome,
    /// Follow the cursor while playing, or keep the view where it is.
    ToggleFollow,
    /// Show or hide a panel.
    TogglePanel(PanelId),
    /// Dock or float a panel.
    TogglePlacement(PanelId),
    /// Zoom in.
    ZoomIn,
    /// Zoom out.
    ZoomOut,
    /// Fit the arrangement.
    ZoomToFit,
    /// Switch the time display between bars and clock.
    ToggleTimeFormat,
    /// Show or hide the tempo lane under the ruler.
    ToggleTempoLane,
    /// Open the command palette.
    OpenCommandPalette,
    /// Open the shortcuts guide.
    ShowShortcuts,
    /// Open the audio settings.
    AudioSettings,
    /// Open the preferences.
    Preferences,
    /// Open the plug-in manager.
    PluginManager,
    /// Open the Export sheet.
    Export,
    /// Add a MIDI file to the song, chosen with the file picker.
    ImportMidi,
    /// Write the song's notes as a MIDI file.
    ExportMidi,
    /// Open a project with the file picker.
    OpenProject,
    /// Start a new, empty project.
    NewProject,
    /// Keeps the song as a template to start others from.
    SaveAsTemplate,
    /// The project's backups (open or restore one).
    Backups,
    /// The undo history: a list of the steps, a click jumping to one.
    UndoHistory,
    /// Audio clips that kept their speed but are whole loops follow the tempo, stretched
    /// onto its bars, as one undo step.
    LoopsFollowTempo,
    /// The docked clip editor over the whole arrangement, or back to its height.
    FillEditor,
    /// A song marker at the start marker (the playhead while playing), named for typing.
    AddMarker,
    /// The start marker to the next song marker.
    NextMarker,
    /// The start marker to the song marker before it.
    PreviousMarker,
    /// Delete the notes selected in the piano roll.
    DeleteNotes,
    /// Select every note in the piano roll.
    SelectAllNotes,
    /// Select every clip in the arrangement.
    SelectAllClips,
    /// Play the selected track from the computer keyboard, or stop.
    ToggleComputerKeys,
    /// Add an instrument track after the selected one.
    AddTrack,
    /// Cut, copy and paste clips, or notes in the piano roll.
    Cut,
    Copy,
    Paste,
    /// Add an audio track.
    AddAudioTrack,
    /// Add a return track at the end.
    AddReturnTrack,
    /// Delete the selected track.
    DeleteTrack,
    /// Duplicate the selected tracks after themselves.
    DuplicateTrack,
    /// Put the selected tracks into a new group.
    GroupTracks,
    /// Duplicate the selected notes, or else clips, after themselves.
    Duplicate,
    /// Delete the selected clips.
    DeleteClips,
    /// Repeat the selected time after itself, on every track.
    DuplicateTime,
    /// Remove the selected time from every track.
    DeleteTime,
    /// Insert empty time as long as the selection, at its start.
    InsertTime,
    /// Insert an empty bar at the playhead.
    InsertBar,
    /// Split the selected clips (or the selected track's) at the playhead.
    SplitClips,
    /// Glue the selected MIDI clips of a track into one.
    GlueClips,
    /// Paint mode in the piano roll on or off.
    TogglePaint,
    /// Scale fold in the piano roll on or off.
    ToggleFold,
    /// Pick the arrangement's tool.
    SetTool(crate::tools::Tool),
    /// Turn the automation view on or off.
    ToggleAutomation,
    /// Clear the note or clip selection.
    ClearSelection,
    /// Quantize note starts to the grid.
    Quantize,
    /// Quantize note lengths to the grid.
    QuantizeLengths,
    /// Stretch each note to the next.
    Legato,
    /// Split the selected notes into repeats (the Roll panel).
    RollNotes,
    /// Set a drum pad's row every so many steps (the Fill Steps panel).
    FillSteps,
}

/// Which list the sheet shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Commands, with their shortcuts.
    #[default]
    Commands,
    /// Shortcuts, with what they do.
    Shortcuts,
}

/// One row of the command center.
#[derive(Clone, Debug)]
pub struct Entry {
    /// What runs; `None` for rows that only describe a gesture.
    pub command: Option<Command>,
    /// Section heading.
    pub group: &'static str,
    /// Row text.
    pub label: SharedString,
    /// Shortcut shown as keycaps, e.g. `Ctrl+Shift+Z`.
    pub shortcut: Option<&'static str>,
    /// Whether the command can run right now.
    pub enabled: bool,
}

/// Open command center state.
#[derive(Clone, Debug, Default)]
pub struct Palette {
    /// What the user typed.
    pub query: String,
    /// Index into the filtered entries.
    pub selected: usize,
    /// Commands or shortcuts.
    pub mode: Mode,
}

/// Scores how well `query` matches `text`: every query character must appear in order.
/// Higher is better; `None` means no match. Case-insensitive.
#[must_use]
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if query.is_empty() {
        return Some(0);
    }
    let text: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();

    let mut score = 0;
    let mut position = 0;
    let mut previous: Option<usize> = None;
    for wanted in query {
        let found = text[position..].iter().position(|c| *c == wanted)? + position;
        let word_start = found == 0 || !text[found - 1].is_alphanumeric();
        score += if word_start { 10 } else { 1 };
        if previous.is_some_and(|p| p + 1 == found) {
            score += 5;
        }
        score -= (found - position).min(10) as i32;
        previous = Some(found);
        position = found + 1;
    }
    Some(score)
}

/// Entries matching the query, best first when filtering, in menu order otherwise.
#[must_use]
pub fn filter(entries: &[Entry], query: &str) -> Vec<Entry> {
    if query.trim().is_empty() {
        return entries.to_vec();
    }
    let mut scored: Vec<(i32, usize, &Entry)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let label = fuzzy_score(query, &entry.label);
            let with_group = fuzzy_score(query, &format!("{} {}", entry.group, entry.label))
                .map(|score| score - 3);
            // In another language, by its English name too: a guide or a video may use it.
            let english = justice_i18n::english(&entry.label)
                .and_then(|english| fuzzy_score(query, english))
                .map(|score| score - 1);
            label
                .max(with_group)
                .max(english)
                .map(|score| (score + if entry.enabled { 0 } else { -20 }, index, entry))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .map(|(_, _, entry)| entry.clone())
        .collect()
}

impl Workspace {
    pub(crate) fn open_palette(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.audio_sheet = None;
        self.palette = Some(Palette {
            mode,
            ..Palette::default()
        });
        self.palette_scroll.scroll_to_item(0);
        window.focus(&self.palette_focus);
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.palette = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn palette_entries(&self) -> Vec<Entry> {
        let Some(palette) = self.palette.as_ref() else {
            return Vec::new();
        };
        let entries = match palette.mode {
            Mode::Commands => self.command_entries(),
            Mode::Shortcuts => self.shortcut_entries(),
        };
        filter(&entries, &palette.query)
    }

    fn palette_move(&mut self, delta: isize, cx: &mut Context<'_, Self>) {
        let count = self.palette_entries().len();
        if let Some(palette) = self.palette.as_mut()
            && count > 0
        {
            palette.selected =
                (palette.selected as isize + delta).rem_euclid(count as isize) as usize;
            let selected = palette.selected;
            let filtering = !palette.query.trim().is_empty();
            let entries = self.palette_entries();
            self.palette_scroll
                .scroll_to_item(child_index(&entries, selected, filtering));
            cx.notify();
        }
    }

    fn palette_run(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(entry) = self.palette_entries().get(index).cloned() else {
            return;
        };
        let Some(command) = entry.command.filter(|_| entry.enabled) else {
            return;
        };
        self.close_palette(window, cx);
        self.run_command(command, window, cx);
    }

    fn palette_type(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        if let Some(palette) = self.palette.as_mut() {
            palette.query.push_str(text);
            palette.selected = 0;
            self.palette_scroll.scroll_to_item(0);
            cx.notify();
        }
    }

    pub(crate) fn command_center(&self, t: &Theme, cx: &Context<'_, Self>) -> Option<Div> {
        let palette = self.palette.as_ref()?;
        let entries = self.palette_entries();
        let selected = palette.selected.min(entries.len().saturating_sub(1));
        let filtering = !palette.query.trim().is_empty();
        let mode = palette.mode;

        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let mut last_group = "";
        for (index, entry) in entries.iter().enumerate() {
            if entry.group != last_group && !filtering {
                last_group = entry.group;
                rows.push(group_heading(t, tr(entry.group)).into_any_element());
            }
            rows.push(
                entry_row(t, entry, index == selected, filtering, mode)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.palette_run(index, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        if entries.is_empty() {
            rows.push(
                div()
                    .px(px(16.0))
                    .py(px(18.0))
                    .text_color(t.text_muted)
                    .child(tr_format!(
                        "Nothing matches “{query}”",
                        query = palette.query
                    ))
                    .into_any_element(),
            );
        }

        let (title, placeholder) = match mode {
            Mode::Commands => (tr("COMMANDS"), tr("Type a command, a panel or a setting")),
            Mode::Shortcuts => (tr("SHORTCUTS"), tr("Search shortcuts by key or action")),
        };
        let query = if palette.query.is_empty() {
            div().text_color(t.text_muted).child(placeholder)
        } else {
            div()
                .text_color(t.text)
                .child(SharedString::from(palette.query.clone()))
        };

        let sheet = div()
            .id("command-center")
            .key_context(CONTEXT)
            .track_focus(&self.palette_focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.close_palette(window, cx)))
            .on_action(cx.listener(move |this, _: &Confirm, window, cx| {
                this.palette_run(selected, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.palette_move(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.palette_move(1, cx)))
            .on_action(cx.listener(|this, _: &Space, _, cx| this.palette_type(" ", cx)))
            .on_action(cx.listener(|this, _: &Backspace, _, cx| {
                if let Some(palette) = this.palette.as_mut() {
                    palette.query.pop();
                    palette.selected = 0;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let modifiers = event.keystroke.modifiers;
                if modifiers.control || modifiers.alt || modifiers.platform {
                    return;
                }
                if let Some(text) = event.keystroke.key_char.as_deref()
                    && !text.chars().any(char::is_control)
                {
                    this.palette_type(text, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(620.0))
            .max_h(px(520.0))
            .mt(px(56.0))
            .rounded(theme::RADIUS_LARGE)
            .overflow_hidden()
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.45),
                offset: gpui::point(px(0.0), px(12.0)),
                blur_radius: px(32.0),
                spread_radius: px(0.0),
            }])
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(48.0))
                    .px(px(16.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .text_size(crate::theme::FONT_LARGE)
                            .text_color(t.accent)
                            .child("\u{203a}"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .text_size(crate::theme::FONT_LARGE)
                            .child(query)
                            .child(div().w(px(2.0)).h(px(18.0)).ml(px(1.0)).bg(t.accent)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::FONT_SMALL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_muted)
                            .child(title),
                    )
                    .child(keycap(t, "Esc")),
            )
            .child(
                div()
                    .id("command-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .py(px(6.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.palette_scroll)
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(14.0))
                    .h(px(30.0))
                    .px(px(16.0))
                    .border_t_1()
                    .border_color(t.border)
                    .bg(t.panel)
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text_muted)
                    .child(hint(t, "\u{2191}\u{2193}", tr("move")))
                    .child(hint(t, "\u{21b5}", tr("run")))
                    .child(hint(t, "Esc", tr("close")))
                    .child(match mode {
                        Mode::Commands => hint(t, "Ctrl+K", tr("shortcuts")),
                        Mode::Shortcuts => hint(t, "Ctrl+P", tr("commands")),
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .font_family(theme::mono_font())
                            .text_color(t.text_muted)
                            .child(concat!("Justice ", env!("CARGO_PKG_VERSION"))),
                    ),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                // Nothing behind it takes clicks or scrolls.
                .occlude()
                .flex()
                // A column: the sheet shrinks to a small window.
                .flex_col()
                .items_center()
                .pb(px(16.0))
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                )
                .child(sheet),
        )
    }
}

/// Position of an entry among the list's children, which include group headings when the
/// query is empty.
fn child_index(entries: &[Entry], selected: usize, filtering: bool) -> usize {
    if filtering {
        return selected;
    }
    let mut headings = 0;
    let mut last = "";
    for entry in entries.iter().take(selected + 1) {
        if entry.group != last {
            headings += 1;
            last = entry.group;
        }
    }
    selected + headings
}

pub(crate) fn group_heading(t: &Theme, group: &'static str) -> Div {
    div()
        .flex_none()
        .px(px(16.0))
        .pt(px(10.0))
        .pb(px(4.0))
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(group.to_uppercase())
}

fn entry_row(
    t: &Theme,
    entry: &Entry,
    selected: bool,
    filtering: bool,
    mode: Mode,
) -> gpui::Stateful<Div> {
    let tint = widgets::mix_over(t.elevated, t.accent, 0.16);
    let runnable = entry.enabled && entry.command.is_some();
    let keys = entry.shortcut.map(|shortcut| {
        div()
            .flex()
            .flex_wrap()
            .gap(px(3.0))
            .children(split_keys(shortcut).map(|key| keycap(t, tr(key)).max_w(px(KEYS_WIDTH))))
    });
    // Commands keep to one line; a shortcut's description wraps, so it is read whole.
    let label = div()
        .flex_1()
        .min_w(px(0.0))
        .when(mode == Mode::Commands, |label| label.truncate())
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if entry.enabled {
            t.text
        } else {
            t.text_disabled
        })
        .child(entry.label.clone());
    let group = filtering.then(|| {
        div()
            .flex_none()
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text_muted)
            .child(tr(entry.group))
    });

    let row = div()
        .id(SharedString::from(format!(
            "row-{}-{}",
            entry.group, entry.label
        )))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.0))
        .min_h(px(30.0))
        .py(px(4.0))
        .mx(px(6.0))
        .px(px(10.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(if selected { tint } else { t.elevated })
        .border_l_2()
        .border_color(if selected { t.accent } else { t.elevated })
        .when(runnable, |row| {
            row.cursor_pointer()
                .hover(move |style| style.bg(if selected { tint } else { t.control }))
        });

    match mode {
        // Commands read label first; shortcuts read keys first, in a fixed column.
        Mode::Commands => row
            .child(label)
            .children(group)
            .children(keys.map(|keys| keys.flex_none())),
        Mode::Shortcuts => row
            .child(div().w(px(KEYS_WIDTH)).flex_none().children(keys))
            .child(label)
            .children(group),
    }
}

/// Splits `Ctrl+Shift+Z` into keys, keeping a literal `+` or `-` key intact (`Ctrl+-`).
pub(crate) fn split_keys(shortcut: &str) -> impl Iterator<Item = &str> {
    let mut keys = Vec::new();
    let mut rest = shortcut;
    while !rest.is_empty() {
        match rest.find('+') {
            Some(0) => {
                keys.push(&rest[..1]);
                rest = rest[1..].strip_prefix('+').unwrap_or(&rest[1..]);
            }
            Some(index) => {
                keys.push(&rest[..index]);
                rest = &rest[index + 1..];
            }
            None => {
                keys.push(rest);
                rest = "";
            }
        }
    }
    keys.into_iter()
}

/// A sheet's close button, at the right of its title bar beside the Esc keycap.
pub(crate) fn close_button(t: &Theme, id: &'static str) -> gpui::Stateful<Div> {
    let hover = t.control;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(
            crate::icons::Icon::Close,
            12.0,
            t.text_muted,
        ))
}

/// The shortcuts sheet's key column: keys that do not fit on one line wrap to the next.
const KEYS_WIDTH: f32 = 170.0;

/// A key as a keycap. Given a `max_w`, a long one ends in "…".
pub(crate) fn keycap(t: &Theme, key: &str) -> Div {
    div()
        .flex_none()
        .min_w(px(20.0))
        .h(px(18.0))
        .px(px(5.0))
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .text_center()
        .line_height(px(15.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(t.control)
        .border_1()
        .border_b_2()
        .border_color(t.border)
        .text_size(crate::theme::FONT_SMALL)
        .font_family(theme::mono_font())
        .text_color(t.text_muted)
        .child(SharedString::from(key.to_owned()))
}

fn hint(t: &Theme, keys: &'static str, label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .gap(px(3.0))
                .children(split_keys(keys).map(|key| keycap(t, key))),
        )
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(group: &'static str, label: &'static str) -> Entry {
        Entry {
            command: Some(Command::Quit),
            group,
            label: label.into(),
            shortcut: None,
            enabled: true,
        }
    }

    #[test]
    fn keys_split_on_plus_but_keep_symbol_keys() {
        assert_eq!(
            split_keys("Ctrl+Shift+Z").collect::<Vec<_>>(),
            ["Ctrl", "Shift", "Z"]
        );
        assert_eq!(split_keys("Ctrl+-").collect::<Vec<_>>(), ["Ctrl", "-"]);
        assert_eq!(split_keys("Ctrl++").collect::<Vec<_>>(), ["Ctrl", "+"]);
        assert_eq!(split_keys("Space").collect::<Vec<_>>(), ["Space"]);
    }

    #[test]
    fn fuzzy_requires_order() {
        assert!(fuzzy_score("mxr", "Show Mixer").is_some());
        assert!(fuzzy_score("rxm", "Show Mixer").is_none());
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }

    #[test]
    fn word_starts_and_runs_score_higher() {
        let start = fuzzy_score("mix", "Show Mixer").unwrap();
        let scattered = fuzzy_score("mix", "Make it eXtra").unwrap();
        assert!(start > scattered);
    }

    #[test]
    fn filtering_ranks_and_can_match_groups() {
        let entries = vec![
            entry("Project", "Save"),
            entry("View", "Show Mixer"),
            entry("View", "Float Mixer"),
            entry("Transport", "Play / Stop"),
        ];
        let found = filter(&entries, "mixer");
        assert_eq!(found.len(), 2);
        let by_group = filter(&entries, "transport");
        assert_eq!(by_group[0].label.as_ref(), "Play / Stop");
        assert_eq!(filter(&entries, "").len(), 4);
    }
}
