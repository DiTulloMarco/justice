//! The Backups sheet: a project's backups, newest first, each with when it was written,
//! whether saving or the automatic backup made it, and what differs from the project now
//! (tracks added or gone, length). Open brings one in as unsaved changes; Restore puts it
//! back as the project's document, the current document going to the backups first.

use crate::{
    app::Workspace,
    palette,
    projects::Opening,
    theme::{self, Theme},
};
use gpui::{ClickEvent, Context, Div, MouseButton, SharedString, div, prelude::*, px};
use justice_core::Project;
use justice_i18n::{tr, tr_format, tr_plural};
use justice_project::ProjectStore;
use std::path::PathBuf;
use std::time::SystemTime;

/// What the sheet shows of one backup.
#[derive(Clone, Debug)]
pub(crate) struct BackupRow {
    pub path: PathBuf,
    pub written: SystemTime,
    /// Made by the automatic backup (not by saving).
    pub automatic: bool,
    /// What it holds, or why it could not be read.
    pub summary: Result<Summary, String>,
}

/// The parts of a project the sheet compares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub tracks: Vec<String>,
    pub bars: u64,
}

impl Summary {
    pub(crate) fn of(project: &Project) -> Self {
        let per_bar = project.ticks_per_bar().max(1);
        Self {
            tracks: project
                .tracks
                .iter()
                .map(|track| track.name.clone())
                .collect(),
            bars: project.duration_ticks().div_ceil(per_bar),
        }
    }
}

/// How `backup` differs from `now`, in words: "+1 track (Pad) · 4 bars shorter".
pub(crate) fn difference(backup: &Summary, now: &Summary) -> String {
    let mut parts = Vec::new();
    let only = |a: &Summary, b: &Summary| -> Vec<String> {
        a.tracks
            .iter()
            .filter(|name| !b.tracks.contains(name))
            .cloned()
            .collect()
    };
    let named = |names: &[String]| {
        let shown: Vec<&str> = names.iter().take(3).map(String::as_str).collect();
        let more = names.len().saturating_sub(3);
        if more > 0 {
            format!("{} +{more}", shown.join(", "))
        } else {
            shown.join(", ")
        }
    };
    let extra = only(backup, now);
    let missing = only(now, backup);
    if !extra.is_empty() {
        parts.push(tr_plural!(
            "+{n} track ({names})",
            "+{n} tracks ({names})",
            extra.len(),
            names = named(&extra)
        ));
    }
    if !missing.is_empty() {
        parts.push(tr_plural!(
            "−{n} track ({names})",
            "−{n} tracks ({names})",
            missing.len(),
            names = named(&missing)
        ));
    }
    match backup.bars.cmp(&now.bars) {
        std::cmp::Ordering::Less => parts.push(tr_plural!(
            "{n} bar shorter",
            "{n} bars shorter",
            now.bars - backup.bars
        )),
        std::cmp::Ordering::Greater => parts.push(tr_plural!(
            "{n} bar longer",
            "{n} bars longer",
            backup.bars - now.bars
        )),
        std::cmp::Ordering::Equal => {}
    }
    if parts.is_empty() {
        tr("same tracks and length").to_owned()
    } else {
        parts.join(" · ")
    }
}

/// Reads every backup of the project in `store`, newest first.
fn read_rows(store: &ProjectStore) -> Vec<BackupRow> {
    let saved = store.backups().unwrap_or_default();
    let automatic = store.autosaves().unwrap_or_default();
    let mut rows: Vec<BackupRow> = saved
        .into_iter()
        .map(|path| (path, false))
        .chain(automatic.into_iter().map(|path| (path, true)))
        .filter_map(|(path, automatic)| {
            let written = std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok()?;
            let summary = store
                .read_backup(&path)
                .map(|project| Summary::of(&project))
                .map_err(|error| error.to_string());
            Some(BackupRow {
                path,
                written,
                automatic,
                summary,
            })
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.written));
    rows
}

/// The open sheet: `None` rows while they are being read.
#[derive(Clone, Debug, Default)]
pub(crate) struct BackupsSheet {
    pub rows: Option<Vec<BackupRow>>,
}

impl Workspace {
    /// Gear menu → Backups…: reads the backups in the background and shows them.
    pub(crate) fn open_backups(&mut self, cx: &mut Context<'_, Self>) {
        let Some(store) = self.store.clone() else {
            self.notify_user(
                tr(
                    "This project has not been saved yet, so it has no backups (unsaved sessions \
                 are under Recent projects).",
                ),
                cx,
            );
            return;
        };
        self.backups = Some(BackupsSheet::default());
        let task = cx
            .background_executor()
            .spawn(async move { read_rows(&store) });
        cx.spawn(async move |this, cx| {
            let rows = task.await;
            this.update(cx, |this, cx| {
                if let Some(sheet) = &mut this.backups {
                    sheet.rows = Some(rows);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn close_backups(&mut self, cx: &mut Context<'_, Self>) {
        self.backups = None;
        cx.notify();
    }

    /// Open: the project again with the backup's contents as unsaved changes.
    fn open_backup(&mut self, backup: PathBuf, cx: &mut Context<'_, Self>) {
        self.backups = None;
        self.request_opening(Opening::Recover(backup), cx);
    }

    /// Restore: the backup becomes the document (the current one is backed up first).
    fn restore_backup(&mut self, backup: PathBuf, cx: &mut Context<'_, Self>) {
        self.backups = None;
        self.request_opening(Opening::Restore(backup), cx);
    }

    pub(crate) fn backups_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        let sheet = self.backups.as_ref()?;
        let now = Summary::of(&self.project);
        let body: Vec<gpui::AnyElement> = match &sheet.rows {
            None => vec![message(t, tr("Reading the backups…")).into_any_element()],
            Some(rows) if rows.is_empty() => vec![
                message(
                    t,
                    tr(
                        "No backups yet. Saving keeps the previous version here, and the \
                        automatic backup adds its own while there are unsaved changes.",
                    ),
                )
                .into_any_element(),
            ],
            Some(rows) => rows
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let (detail, readable) = match &row.summary {
                        Ok(summary) => (
                            [
                                tr_plural!("{n} track", "{n} tracks", summary.tracks.len()),
                                tr_plural!("{n} bar", "{n} bars", summary.bars),
                                difference(summary, &now),
                            ]
                            .join(" · "),
                            true,
                        ),
                        Err(error) => (tr_format!("Cannot be read: {error}", error = error), false),
                    };
                    let path = row.path.clone();
                    let restore_path = row.path.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(16.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(t.border)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(8.0))
                                        .items_baseline()
                                        .child(
                                            div()
                                                .text_size(crate::theme::FONT_TEXT)
                                                .text_color(t.text)
                                                .child(crate::recovery::ago(row.written)),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::FONT_SMALL)
                                                .text_color(t.text_muted)
                                                .child(if row.automatic {
                                                    tr("automatic")
                                                } else {
                                                    tr("before a save")
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(crate::theme::FONT_TEXT)
                                        .text_color(if readable { t.text_muted } else { t.record })
                                        .child(detail),
                                ),
                        )
                        .when(readable, |row| {
                            row.child(
                                button(t, ("backup-open", index).into(), tr("Open"), false)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.open_backup(path.clone(), cx);
                                    })),
                            )
                            .child(
                                button(t, ("backup-restore", index).into(), tr("Restore"), true)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.restore_backup(restore_path.clone(), cx);
                                    })),
                            )
                        })
                        .into_any_element()
                })
                .collect(),
        };
        let card = div()
            .id("backups")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(560.0))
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
                            .flex_1()
                            .text_size(crate::theme::FONT_LARGE)
                            .text_color(t.text)
                            .child(tr_format!(
                                "Backups of {project}",
                                project = self.project.name
                            )),
                    )
                    .child(palette::keycap(t, "Esc"))
                    .child(palette::close_button(t, "backups-close").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_backups(cx)),
                    )),
            )
            .child(crate::widgets::scroller(
                "backups-list",
                div().flex().flex_col().children(body),
            ))
            .child(
                div()
                    .flex_none()
                    .px(px(16.0))
                    .py(px(10.0))
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text_muted)
                    .child(tr(
                        "Open: the backup as unsaved changes (Save keeps it, Save as… makes a \
                         copy). Restore: it becomes the project; the current version is backed \
                         up first.",
                    )),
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
                    cx.listener(|this, _, _, cx| this.close_backups(cx)),
                )
                .child(card),
        )
    }
}

fn message(t: &Theme, text: &'static str) -> Div {
    div()
        .px(px(16.0))
        .py(px(18.0))
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text_muted)
        .child(text)
}

fn button(
    t: &Theme,
    id: gpui::ElementId,
    label: &'static str,
    primary: bool,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(if primary { t.accent } else { t.border })
        .bg(t.control)
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if primary { t.accent } else { t.text })
        .cursor_pointer()
        .child(SharedString::from(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(tracks: &[&str], bars: u64) -> Summary {
        Summary {
            tracks: tracks.iter().map(|name| (*name).to_owned()).collect(),
            bars,
        }
    }

    #[test]
    fn differences_read_as_words() {
        let now = summary(&["Lead", "Bass"], 8);
        assert_eq!(
            difference(&summary(&["Lead", "Bass"], 8), &now),
            "same tracks and length"
        );
        assert_eq!(
            difference(&summary(&["Lead", "Bass", "Pad"], 4), &now),
            "+1 track (Pad) · 4 bars shorter"
        );
        assert_eq!(
            difference(&summary(&["Lead"], 12), &now),
            "−1 track (Bass) · 4 bars longer"
        );
    }
}
