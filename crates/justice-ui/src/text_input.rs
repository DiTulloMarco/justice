//! One-line text editing: the browser's search and renaming a track.
//!
//! While a field is edited it takes every keystroke before key bindings see it, so typing a
//! space or "m" does not start playback or mute a track. Enter keeps the text, Escape gives
//! it up, and a click anywhere else keeps it too.

use crate::app::Workspace;
use gpui::{Context, Keystroke};
use justice_core::{Coalesce, TrackId};
use std::sync::Arc;

/// What the text being edited is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextTarget {
    BrowserSearch,
    TrackName(TrackId),
    /// Tempo or a time-signature digit, typed instead of dragged.
    Field(crate::app::Field),
    /// A field of the save panel (by its place).
    SaveInput(usize),
    /// Preferences → Project name.
    NameTemplate,
}

/// A field being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextEdit {
    pub target: TextTarget,
    pub text: String,
    /// The whole text is selected: the first key typed replaces it.
    pub selected: bool,
}

/// Longest text a field accepts, in characters.
const MAX_CHARS: usize = 64;

impl Workspace {
    /// Starts editing the browser's search field.
    pub(crate) fn edit_search(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        self.text_edit = Some(TextEdit {
            target: TextTarget::BrowserSearch,
            text: self.browser_query.clone(),
            selected: false,
        });
        cx.notify();
    }

    /// Starts typing a top-bar value (double-click on it): the text starts as the value.
    pub(crate) fn edit_field(&mut self, field: crate::app::Field, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        self.drag = None;
        let signature = self.project.time_signature;
        let text = match field {
            crate::app::Field::Tempo => {
                let bpm = self.project.tempo.bpm();
                if bpm.fract() == 0.0 {
                    format!("{bpm:.0}")
                } else {
                    format!("{bpm:.2}")
                }
            }
            crate::app::Field::Numerator => signature.numerator().to_string(),
            crate::app::Field::Denominator => signature.denominator().to_string(),
        };
        self.text_edit = Some(TextEdit {
            target: TextTarget::Field(field),
            text,
            selected: true,
        });
        cx.notify();
    }

    /// Starts renaming track `index` (F2, or double-click on its name).
    pub(crate) fn rename_track(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(index) else {
            return;
        };
        let edit = TextEdit {
            target: TextTarget::TrackName(track.id),
            text: track.name.clone(),
            selected: true,
        };
        self.finish_text(true, cx);
        self.select_track(index, cx);
        self.text_edit = Some(edit);
        cx.notify();
    }

    /// Ends the edit: `keep` applies the text (a rename is one undo step), otherwise the
    /// field goes back to what it was.
    pub(crate) fn finish_text(&mut self, keep: bool, cx: &mut Context<'_, Self>) {
        let Some(edit) = self.text_edit.take() else {
            return;
        };
        match edit.target {
            TextTarget::BrowserSearch => {
                if !keep {
                    self.browser_query.clear();
                }
            }
            TextTarget::Field(field) => {
                if keep {
                    self.type_field(field, edit.text.trim(), cx);
                }
            }
            TextTarget::SaveInput(index) => {
                if keep
                    && let Some(panel) = &mut self.save_panel
                    && let Some(input) = panel.inputs.get_mut(index)
                {
                    input.1 = edit.text;
                }
            }
            TextTarget::NameTemplate => {
                if keep {
                    self.set_name_template(&edit.text, cx);
                }
            }
            TextTarget::TrackName(id) => {
                let name = edit.text.trim();
                if keep && !name.is_empty() {
                    let mut after = self.project.tracks.clone();
                    if let Some(track) = after.iter_mut().find(|track| track.id == id)
                        && track.name != name
                    {
                        Arc::make_mut(track).name = name.to_owned();
                        self.set_tracks(after, "Rename Track", Coalesce::No, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    /// A keystroke while a field is edited. Returns false when nothing is being edited.
    pub(crate) fn text_key(&mut self, keystroke: &Keystroke, cx: &mut Context<'_, Self>) -> bool {
        let Some(edit) = &mut self.text_edit else {
            return false;
        };
        let modifiers = keystroke.modifiers;
        let selected = std::mem::take(&mut edit.selected);
        if selected && matches!(keystroke.key.as_str(), "backspace" | "delete") {
            edit.text.clear();
            cx.notify();
            return true;
        }
        let saving = matches!(edit.target, TextTarget::SaveInput(_));
        match keystroke.key.as_str() {
            "enter" => {
                if saving {
                    self.confirm_save_panel(cx);
                } else {
                    self.finish_text(true, cx);
                }
                return true;
            }
            "escape" => {
                if saving {
                    self.close_save_panel(cx);
                } else {
                    // A template is kept when leaving it; other fields go back.
                    let keep = edit.target == TextTarget::NameTemplate;
                    self.finish_text(keep, cx);
                }
                return true;
            }
            "tab" if saving => {
                // The next field of the save panel.
                if let TextTarget::SaveInput(index) = edit.target {
                    let count = self
                        .save_panel
                        .as_ref()
                        .map_or(0, |panel| panel.inputs.len());
                    if count > 0 {
                        self.edit_save_input((index + 1) % count, cx);
                    }
                }
                return true;
            }
            "backspace" if modifiers.control => {
                // Back to the previous word.
                let trimmed = edit.text.trim_end();
                let cut = trimmed.rfind(' ').map_or(0, |at| at + 1);
                edit.text.truncate(cut);
            }
            "backspace" => {
                edit.text.pop();
            }
            "a" if modifiers.control => edit.text.clear(),
            _ => {
                if let Some(typed) = keystroke.key_char.as_deref()
                    && !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                {
                    let numeric = matches!(edit.target, TextTarget::Field(_));
                    if selected {
                        edit.text.clear();
                    }
                    for c in typed
                        .chars()
                        .filter(|c| !c.is_control())
                        .filter(|c| !numeric || c.is_ascii_digit() || *c == '.' || *c == ',')
                    {
                        if edit.text.chars().count() < MAX_CHARS {
                            edit.text.push(c);
                        }
                    }
                }
            }
        }
        if edit.target == TextTarget::BrowserSearch {
            self.browser_query.clone_from(&edit.text);
        }
        cx.notify();
        true
    }
}
