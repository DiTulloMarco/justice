//! The Undo History sheet: the steps by name, newest first, the current one marked and
//! the undone ones greyed. A click goes to a step by undoing or redoing one at a time,
//! as Ctrl+Z and Ctrl+Y do, so plug-in edits are replayed on the way.

use crate::{
    app::Workspace,
    palette::{self, Command},
    theme::{self, Theme},
};
use gpui::{ClickEvent, Context, Div, MouseButton, Window, div, prelude::*, px};
use justice_core::Place;
use justice_i18n::{tr, tr_format};

/// What a row of the list is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Done, before the current step.
    Done,
    /// The step the project is at now.
    Current,
    /// Undone: a redo brings it back.
    Undone,
}

/// A row: the state it stands for (how many steps are applied there), its label and kind.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    state: usize,
    label: String,
    kind: Kind,
}

/// The list, newest first: the undone steps (the last to be redone at the top), the
/// current one, the steps before it, and the start of the history (500 steps are kept).
fn rows(done: &[String], undone: &[String]) -> Vec<Row> {
    let mut rows: Vec<Row> = undone
        .iter()
        .enumerate()
        .rev()
        .map(|(index, label)| Row {
            state: done.len() + index + 1,
            label: label.clone(),
            kind: Kind::Undone,
        })
        .collect();
    rows.extend(done.iter().enumerate().rev().map(|(index, label)| Row {
        state: index + 1,
        label: label.clone(),
        kind: if index + 1 == done.len() {
            Kind::Current
        } else {
            Kind::Done
        },
    }));
    rows.push(Row {
        state: 0,
        label: tr("Start of the history").to_owned(),
        kind: if done.is_empty() {
            Kind::Current
        } else {
            Kind::Done
        },
    });
    rows
}

/// A step's name in the list, with where it acted: whole sentences with named values,
/// for translation. The label itself stays English for the code that compares it.
fn name((label, place): &justice_core::Step) -> String {
    let label = tr(label);
    match place {
        None => label.to_owned(),
        Some(Place::Bar(bar)) => tr_format!("{label}, bar {bar}", label = label, bar = bar),
        Some(Place::Bars(first, last)) => tr_format!(
            "{label}, bars {first}–{last}",
            label = label,
            first = first,
            last = last
        ),
        Some(Place::Track(track)) => format!("{label}, {track}"),
    }
}

/// The steps from `now` to `to`: redos when positive, undos when negative.
fn steps(now: usize, to: usize) -> isize {
    to as isize - now as isize
}

impl Workspace {
    pub(crate) fn open_undo_history(&mut self, cx: &mut Context<'_, Self>) {
        self.undo_history_open = true;
        cx.notify();
    }

    pub(crate) fn close_undo_history(&mut self, cx: &mut Context<'_, Self>) {
        self.undo_history_open = false;
        cx.notify();
    }

    /// Goes to the state after `to` steps, one undo or redo at a time.
    fn jump_history(&mut self, to: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let now = self.history.undo_count();
        let count = steps(now, to);
        let command = if count > 0 {
            Command::Redo
        } else {
            Command::Undo
        };
        for _ in 0..count.unsigned_abs() {
            self.run_command(command, window, cx);
        }
    }

    pub(crate) fn undo_history_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        if !self.undo_history_open {
            return None;
        }
        let (done, undone) = self.history.steps(&self.project);
        let (done, undone): (Vec<String>, Vec<String>) = (
            done.iter().map(name).collect(),
            undone.iter().map(name).collect(),
        );
        let hover = t.control;
        let list = rows(&done, &undone).into_iter().map(|row| {
            let (ink, mark) = match row.kind {
                Kind::Current => (t.text, "●"),
                Kind::Done => (t.text, ""),
                Kind::Undone => (t.text_disabled, ""),
            };
            let to = row.state;
            div()
                .id(("undo-history-row", row.state))
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(26.0))
                .px(px(16.0))
                .flex_none()
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .when(row.kind == Kind::Current, |row| row.bg(t.control))
                .child(
                    div()
                        .w(px(10.0))
                        .text_size(crate::theme::FONT_SMALL)
                        .text_color(t.accent)
                        .child(mark),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(ink)
                        .child(row.label),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.jump_history(to, window, cx);
                }))
        });
        let card = div()
            .id("undo-history")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(360.0))
            .max_h(px(520.0))
            .mt(px(56.0))
            .rounded(theme::RADIUS_LARGE)
            .overflow_hidden()
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(44.0))
                    .px(px(16.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::theme::FONT_LARGE)
                            .text_color(t.text)
                            .child(tr("Undo History")),
                    )
                    .child(palette::keycap(t, "Esc"))
                    .child(palette::close_button(t, "undo-history-close").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_undo_history(cx)),
                    )),
            )
            .child(crate::widgets::scroller(
                "undo-history-list",
                div().flex().flex_col().children(list),
            ))
            .child(
                div()
                    .flex_none()
                    .px(px(16.0))
                    .py(px(8.0))
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text_muted)
                    .child(tr(
                        "A click goes to that step, undoing or redoing the ones between.",
                    )),
            );
        Some(
            div()
                .absolute()
                .inset_0()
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
                    cx.listener(|this, _, _, cx| this.close_undo_history(cx)),
                )
                .child(card),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_newest_first_with_the_current_step_marked() {
        let owned = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let list = rows(
            &owned(&["Add Track", "Set Tempo"]),
            &owned(&["Mute Track", "Add Clip"]),
        );
        let seen: Vec<(usize, &str, Kind)> = list
            .iter()
            .map(|row| (row.state, row.label.as_str(), row.kind))
            .collect();
        assert_eq!(
            seen,
            [
                (4, "Add Clip", Kind::Undone),
                (3, "Mute Track", Kind::Undone),
                (2, "Set Tempo", Kind::Current),
                (1, "Add Track", Kind::Done),
                (0, "Start of the history", Kind::Done),
            ]
        );
        // Nothing done: the start of the history (500 steps are kept) is current.
        assert_eq!(rows(&[], &[])[0].kind, Kind::Current);
    }

    #[test]
    fn a_name_says_where() {
        assert_eq!(
            name(&("Insert Time", Some(Place::Bar(21)))),
            "Insert Time, bar 21"
        );
        assert_eq!(
            name(&("Delete Time", Some(Place::Bars(21, 24)))),
            "Delete Time, bars 21\u{2013}24"
        );
        assert_eq!(
            name(&("Move Clip", Some(Place::Track("Bass".into())))),
            "Move Clip, Bass"
        );
        assert_eq!(name(&("Set Tempo", None)), "Set Tempo");
    }

    #[test]
    fn a_jump_is_undos_back_and_redos_forward() {
        assert_eq!(steps(2, 4), 2);
        assert_eq!(steps(2, 0), -2);
        assert_eq!(steps(2, 2), 0);
    }
}
