//! Editing the selected time on every track at once: duplicate, delete, insert
//! (`justice_core::sections`). From the ruler's right-click menu, the command palette, and
//! Ctrl+D and Delete while a time range is what was selected last.

use crate::app::Workspace;
use gpui::Context;
use justice_core::{Coalesce, Edit, Project, sections};
use justice_i18n::tr;
use std::sync::Arc;

/// A time selection in whole ticks, or `None` when it is empty.
fn whole((start, end): (f64, f64)) -> Option<(u64, u64)> {
    let (start, end) = (start.max(0.0).round() as u64, end.max(0.0).round() as u64);
    (end > start).then_some((start, end))
}

impl Workspace {
    /// Whether Ctrl+D and Delete act on the selected time: it was selected after any track,
    /// and no clip is selected.
    pub(crate) fn time_has_keys(&self) -> bool {
        self.range_active && self.selection.is_some() && self.clips.selection.is_empty()
    }

    fn selected_time(&mut self, cx: &mut Context<'_, Self>) -> Option<(u64, u64)> {
        let range = self.selection.and_then(whole);
        if range.is_none() {
            self.notify_user(
                tr("Select a time range first: double-click on the ruler and drag."),
                cx,
            );
        }
        range
    }

    /// Repeats the selected time after itself, and selects the copy.
    pub(crate) fn duplicate_time(&mut self, cx: &mut Context<'_, Self>) {
        let Some((from, to)) = self.selected_time(cx) else {
            return;
        };
        if self.edit_time(cx, |project, alloc| {
            sections::duplicate(project, (from, to), alloc)
        }) {
            let copy = (to as f64, (to + to - from) as f64);
            self.set_selection(Some(copy));
            if let Some(bounds) = self.timeline_bounds.0.get() {
                self.timeline
                    .reveal(copy.0, copy.1, f32::from(bounds.size.width));
            }
        }
    }

    /// Removes the selected time; what follows closes the gap.
    pub(crate) fn delete_time(&mut self, cx: &mut Context<'_, Self>) {
        let Some(range) = self.selected_time(cx) else {
            return;
        };
        if self.edit_time(cx, |project, alloc| sections::delete(project, range, alloc)) {
            self.set_selection(None);
            self.notify_user(
                tr("Deleted the selected time from every track. Ctrl+Z brings it back."),
                cx,
            );
        }
    }

    /// Inserts empty time as long as the selection, where it starts.
    pub(crate) fn insert_time(&mut self, cx: &mut Context<'_, Self>) {
        let Some((from, to)) = self.selected_time(cx) else {
            return;
        };
        self.edit_time(cx, |project, alloc| {
            sections::insert(project, from, to - from, alloc)
        });
    }

    /// Inserts an empty bar at the playhead's start marker.
    pub(crate) fn insert_bar(&mut self, cx: &mut Context<'_, Self>) {
        let at = self.transport.marker_tick.max(0.0).round() as u64;
        let bar = self.transport.map().bar_length_at(at);
        self.edit_time(cx, |project, alloc| {
            sections::insert(project, at, bar, alloc)
        });
    }

    /// Commits one edit of the song's time; false when nothing changed.
    fn edit_time(
        &mut self,
        cx: &mut Context<'_, Self>,
        make: impl FnOnce(&Project, &mut dyn FnMut() -> u64) -> Option<Edit>,
    ) -> bool {
        if self.take.is_some() || self.note_take.is_some() {
            self.notify_user(
                tr("The song's time can change once the recording has ended and is saved."),
                cx,
            );
            return false;
        }
        if self.takes_placing > 0 {
            // It lands where it was recorded: the time must not move under it.
            self.notify_user(
                tr("The recording is being placed: try again in a moment."),
                cx,
            );
            return false;
        }
        let mut next = self.project.next_id;
        let edit = make(&self.project, &mut || {
            next += 1;
            next - 1
        });
        let Some(edit) = edit else {
            self.notify_user(
                tr("Nothing to change: the song has nothing there or after."),
                cx,
            );
            return false;
        };
        Arc::make_mut(&mut self.project).next_id = next;
        self.commit(edit, Coalesce::No, cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::whole;

    #[test]
    fn a_selection_is_edited_in_whole_ticks() {
        assert_eq!(whole((959.6, 1_920.4)), Some((960, 1_920)));
        assert_eq!(whole((-3.0, 960.0)), Some((0, 960)));
        assert_eq!(whole((960.1, 960.4)), None);
    }
}
