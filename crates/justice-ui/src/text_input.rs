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
}

/// A field being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextEdit {
    pub target: TextTarget,
    pub text: String,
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
        match keystroke.key.as_str() {
            "enter" => {
                self.finish_text(true, cx);
                return true;
            }
            "escape" => {
                self.finish_text(false, cx);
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
                    for c in typed.chars().filter(|c| !c.is_control()) {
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
