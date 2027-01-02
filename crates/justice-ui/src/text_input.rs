//! One-line text editing: the browser's search and renaming a track.
//!
//! While a field is edited it takes every keystroke before key bindings see it, so typing a
//! space or "m" does not start playback or mute a track. Enter keeps the text, Escape gives
//! it up, and a click anywhere else keeps it too.

use crate::app::Workspace;
use gpui::{Context, Keystroke, SharedString, Window};
use justice_core::{Coalesce, TrackId};
use justice_i18n::msg;
use std::sync::Arc;

/// What the text being edited is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextTarget {
    BrowserSearch,
    /// The search field of the "Add effect" list.
    EffectSearch,
    /// A control's value, typed over its number.
    Value,
    TrackName(TrackId),
    /// A name for the sound of a track's synth, saved as a preset.
    PresetName(TrackId),
    /// Tempo or a time-signature digit, typed instead of dragged.
    Field(crate::app::Field),
    /// A field of the save panel (by its place).
    SaveInput(usize),
    /// The name in the "Save as template" sheet.
    TemplateName,
    /// Preferences → Project name.
    NameTemplate,
    /// The file name in the Export sheet.
    ExportName,
    /// The search field of the languages in Preferences.
    LanguageSearch,
    /// A song marker's name, typed in its flag.
    MarkerName(justice_core::MarkerId),
    /// A drum pad's name, by its place in the kit.
    PadName(TrackId, usize),
    /// A value in the tempo lane (`Workspace::tempo_typing` says which).
    TempoValue,
    /// A knob of the Fill Steps panel.
    FillValue(crate::fill_panel::FillKnob),
}

/// A field being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextEdit {
    pub target: TextTarget,
    pub text: String,
    /// The whole text is selected: the first key typed replaces it.
    pub selected: bool,
    /// Where the caret is: a byte offset into `text`, on a character boundary.
    pub cursor: usize,
}

/// What a region draws of a field being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Typed {
    pub text: SharedString,
    pub selected: bool,
    pub cursor: usize,
}

/// Longest text a field accepts, in characters.
const MAX_CHARS: usize = 64;
/// A name template spells its placeholders out, so it gets more.
const MAX_TEMPLATE_CHARS: usize = 200;

impl TextEdit {
    /// An edit of `text` with the caret at its end, or all of it selected.
    pub(crate) fn new(target: TextTarget, text: String, selected: bool) -> Self {
        Self {
            target,
            selected: selected && !text.is_empty(),
            cursor: text.len(),
            text,
        }
    }

    pub(crate) fn typed(&self) -> Typed {
        Typed {
            text: SharedString::from(self.text.clone()),
            selected: self.selected,
            cursor: self.cursor,
        }
    }

    /// Puts the caret at byte `at`, or at the nearest character before it.
    pub(crate) fn place(&mut self, at: usize) {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.cursor = at;
        self.selected = false;
    }

    /// One character (or word) before the caret.
    fn left(&self, word: bool) -> usize {
        let before = &self.text[..self.cursor];
        if word {
            let trimmed = before.trim_end();
            trimmed.rfind(' ').map_or(0, |at| at + 1)
        } else {
            before.char_indices().next_back().map_or(0, |(at, _)| at)
        }
    }

    /// One character (or word) after the caret.
    fn right(&self, word: bool) -> usize {
        let after = &self.text[self.cursor..];
        let step = if word {
            let blank = after.len() - after.trim_start().len();
            after[blank..]
                .find(' ')
                .map_or(after.len(), |at| blank + at)
        } else {
            after.chars().next().map_or(0, char::len_utf8)
        };
        self.cursor + step
    }

    /// A key that moves the caret or deletes. Returns false for any other key.
    fn edit_key(&mut self, key: &str, control: bool) -> bool {
        let selected = std::mem::take(&mut self.selected);
        match key {
            "backspace" | "delete" if selected => {
                self.text.clear();
                self.cursor = 0;
            }
            "backspace" => {
                let from = self.left(control);
                self.text.replace_range(from..self.cursor, "");
                self.cursor = from;
            }
            "delete" => {
                let to = self.right(control);
                self.text.replace_range(self.cursor..to, "");
            }
            // From a selection, an arrow goes to that end of it.
            "left" if selected => self.cursor = 0,
            "right" if selected => self.cursor = self.text.len(),
            "left" => self.cursor = self.left(control),
            "right" => self.cursor = self.right(control),
            "home" | "up" => self.cursor = 0,
            "end" | "down" => self.cursor = self.text.len(),
            "a" if control => {
                self.selected = !self.text.is_empty();
                self.cursor = self.text.len();
            }
            _ => {
                self.selected = selected;
                return false;
            }
        }
        true
    }

    /// Types `typed` at the caret, over the selection.
    fn insert(&mut self, typed: &str) {
        let (numeric, longest) = match self.target {
            TextTarget::Field(_) => (true, MAX_CHARS),
            TextTarget::NameTemplate => (false, MAX_TEMPLATE_CHARS),
            _ => (false, MAX_CHARS),
        };
        if std::mem::take(&mut self.selected) {
            self.text.clear();
            self.cursor = 0;
        }
        for c in typed
            .chars()
            .filter(|c| !c.is_control())
            .filter(|c| !numeric || c.is_ascii_digit() || *c == '.' || *c == ',')
        {
            if self.text.chars().count() < longest {
                self.text.insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
        }
    }
}

impl Workspace {
    /// Starts editing the browser's search field.
    pub(crate) fn edit_search(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        self.text_edit = Some(TextEdit::new(
            TextTarget::BrowserSearch,
            self.browser_query.clone(),
            false,
        ));
        cx.notify();
    }

    /// Starts typing a top-bar value (double-click on it): the text starts as the value.
    pub(crate) fn edit_field(&mut self, field: crate::app::Field, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        self.drag = None;
        let (time, tempo, meter) = self.field_segments();
        let signature = time.signature_of(meter);
        let text = match field {
            crate::app::Field::Tempo => {
                let bpm = time.tempo_of(tempo).bpm();
                if bpm.fract() == 0.0 {
                    format!("{bpm:.0}")
                } else {
                    format!("{bpm:.2}")
                }
            }
            crate::app::Field::Numerator => signature.numerator().to_string(),
            crate::app::Field::Denominator => signature.denominator().to_string(),
        };
        self.text_edit = Some(TextEdit::new(TextTarget::Field(field), text, true));
        cx.notify();
    }

    /// Starts renaming track `index` (F2, or double-click on its name).
    pub(crate) fn rename_track(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(index) else {
            return;
        };
        let edit = TextEdit::new(TextTarget::TrackName(track.id), track.name.clone(), true);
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
            TextTarget::EffectSearch => self.effect_picker = None,
            TextTarget::LanguageSearch => {
                self.language_list_open = false;
                if keep {
                    self.choose_first_language(&edit.text, cx);
                }
            }
            TextTarget::Value => self.finish_value(keep.then_some(edit.text.as_str()), cx),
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
            TextTarget::TemplateName => {
                if keep && let Some(panel) = &mut self.template_panel {
                    panel.name = edit.text;
                }
            }
            TextTarget::NameTemplate => {
                if keep {
                    self.set_name_template(&edit.text, cx);
                }
            }
            TextTarget::ExportName => {
                if keep {
                    self.export_to.name = Some(edit.text);
                }
            }
            TextTarget::PresetName(id) => {
                if keep {
                    self.save_preset(id, &edit.text, cx);
                }
            }
            TextTarget::FillValue(knob) => {
                if keep {
                    self.finish_fill_value(knob, &edit.text, cx);
                }
            }
            TextTarget::TempoValue => {
                self.finish_tempo_value(keep.then_some(edit.text.as_str()), cx);
            }
            TextTarget::MarkerName(id) => {
                if keep {
                    self.finish_marker_name(id, &edit.text, cx);
                }
            }
            TextTarget::PadName(track, pad) => {
                if keep {
                    self.finish_pad_name(track, pad, &edit.text, cx);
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
                        self.set_tracks(after, msg("Rename Track"), Coalesce::No, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    /// A keystroke while a field is edited. Returns false when nothing is being edited.
    pub(crate) fn text_key(
        &mut self,
        keystroke: &Keystroke,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if self.text_edit.is_none() {
            return false;
        }
        // A function key is never text: it ends the field (keeping it) and does its command,
        // so F7 right after a search in the browser opens the piano roll.
        if is_function_key(&keystroke.key) {
            self.finish_text(true, cx);
            return false;
        }
        let Some(edit) = &mut self.text_edit else {
            return false;
        };
        let modifiers = keystroke.modifiers;
        let saving = matches!(edit.target, TextTarget::SaveInput(_));
        if edit.target == TextTarget::EffectSearch {
            match keystroke.key.as_str() {
                "enter" => {
                    self.pick_effect(f32::from(window.viewport_size().height), cx);
                    return true;
                }
                "up" => {
                    self.step_effect_picker(-1, cx);
                    return true;
                }
                "down" => {
                    self.step_effect_picker(1, cx);
                    return true;
                }
                _ => {}
            }
        }
        if edit.target == TextTarget::BrowserSearch
            && matches!(keystroke.key.as_str(), "down" | "enter")
        {
            self.finish_text(true, cx);
            self.browser_results(cx);
            return true;
        }
        let before = edit.text.clone();
        match keystroke.key.as_str() {
            "enter" => {
                if edit.target == TextTarget::TemplateName {
                    self.confirm_template_panel(cx);
                } else if saving {
                    self.confirm_save_panel(cx);
                } else {
                    self.finish_text(true, cx);
                }
                return true;
            }
            "escape" => {
                if edit.target == TextTarget::TemplateName {
                    self.close_template_panel(cx);
                } else if saving {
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
            // The desktop's clipboard, for the whole selected text; never the clips'.
            key @ ("c" | "x" | "v") if modifiers.control => {
                if key == "v" {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        edit.insert(&text);
                    }
                } else if edit.selected {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(edit.text.clone()));
                    if key == "x" {
                        edit.insert("");
                    }
                }
            }
            key => {
                if !edit.edit_key(key, modifiers.control)
                    && let Some(typed) = keystroke.key_char.as_deref()
                    && !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                {
                    edit.insert(typed);
                }
            }
        }
        if edit.target == TextTarget::BrowserSearch {
            self.browser_query.clone_from(&edit.text);
        } else if edit.target == TextTarget::EffectSearch && edit.text != before {
            let query = edit.text.clone();
            self.search_effects(&query);
        }
        cx.notify();
        true
    }
}

/// F1 to F24: keys that never type anything.
fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .and_then(|number| number.parse::<u8>().ok())
        .is_some_and(|number| (1..=24).contains(&number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_keys_are_not_text() {
        assert!(is_function_key("f7") && is_function_key("f8") && is_function_key("f12"));
        assert!(!is_function_key("f") && !is_function_key("f0") && !is_function_key("fx"));
        assert!(!is_function_key("space") && !is_function_key("a"));
    }

    fn edit(text: &str) -> TextEdit {
        TextEdit::new(TextTarget::NameTemplate, text.to_owned(), false)
    }

    #[test]
    fn the_caret_moves_between_characters_and_types_there() {
        let mut edit = edit("sòng");
        assert!(edit.edit_key("left", false) && edit.edit_key("left", false));
        edit.insert("X");
        assert_eq!(edit.text, "sòXng");
        // Over the two-byte ò, in both directions.
        edit.edit_key("backspace", false);
        edit.edit_key("backspace", false);
        assert_eq!((edit.text.as_str(), edit.cursor), ("sng", 1));
        edit.edit_key("delete", false);
        assert_eq!(edit.text, "sg");
        edit.edit_key("home", false);
        edit.edit_key("left", false);
        edit.insert("a");
        edit.edit_key("end", false);
        edit.edit_key("right", false);
        edit.insert("z");
        assert_eq!(edit.text, "asgz");
    }

    #[test]
    fn control_moves_and_deletes_by_words() {
        let mut edit = edit("one two three");
        edit.edit_key("left", true);
        assert_eq!(edit.cursor, 8);
        edit.edit_key("backspace", true);
        assert_eq!(edit.text, "one three");
        edit.edit_key("right", true);
        assert_eq!(edit.cursor, edit.text.len());
    }

    #[test]
    fn a_selection_is_replaced_or_left_by_an_arrow() {
        let mut edit = edit("song");
        edit.edit_key("a", true);
        assert!(edit.selected);
        edit.edit_key("left", false);
        assert_eq!((edit.selected, edit.cursor), (false, 0));
        edit.edit_key("a", true);
        edit.insert("new");
        assert_eq!((edit.text.as_str(), edit.cursor), ("new", 3));
        // Between the bytes of a character: the caret goes before it.
        edit.text = "è".to_owned();
        edit.place(1);
        assert_eq!(edit.cursor, 0);
    }
}
