//! Opening projects and the Preferences sheet, both reached from the settings button at the
//! top bar's left.
//!
//! - **Open project… (Ctrl+O)**: the desktop's file picker, for a `.jstc` document (or a
//!   project folder dropped in as a path).
//! - **Recent projects**: the last ones opened or saved, kept in
//!   `~/.config/justice/recent.json`; those whose document is gone are left out.
//! - Opening a project starts Justice again on it, as "Open backup" does: one window, one
//!   project. Unsaved changes are asked about first.
//! - **Preferences**: the browser's entry size and how often the project is backed up.

use crate::{
    app::Workspace,
    audio_sheet::{choice, choice_row, note},
    palette::{self, Dismiss},
    theme::{self, Theme},
};
use gpui::{Context, Div, MouseButton, PathPromptOptions, Window, div, prelude::*, px};
use justice_project::ProjectStore;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How many recent projects are kept, and shown in the menu.
pub(crate) const RECENT_KEPT: usize = 8;

/// The projects opened or saved last, newest first: their `.jstc` documents.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct RecentProjects {
    pub documents: Vec<PathBuf>,
}

impl RecentProjects {
    fn path() -> Option<PathBuf> {
        Some(justice_audio::config_dir()?.join("recent.json"))
    }

    pub(crate) fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            std::fs::write(path, text).ok();
        }
    }

    /// Puts a document first (once), keeping [`RECENT_KEPT`].
    pub(crate) fn remember(&mut self, document: &Path) {
        let document = document
            .canonicalize()
            .unwrap_or_else(|_| document.to_path_buf());
        self.documents.retain(|kept| *kept != document);
        self.documents.insert(0, document);
        self.documents.truncate(RECENT_KEPT);
        self.save();
    }

    /// The documents that still exist, other than `current`.
    pub(crate) fn others(&self, current: Option<&Path>) -> Vec<PathBuf> {
        let current = current.and_then(|path| path.canonicalize().ok());
        self.documents
            .iter()
            .filter(|document| document.is_file() && current.as_ref() != Some(*document))
            .cloned()
            .collect()
    }
}

/// A recent project's name in the menu: its document's name without `.jstc`.
pub(crate) fn project_name(document: &Path) -> String {
    document
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Project")
        .to_owned()
}

/// Where a recent project is, short: the folder holding its folder, `~` for home.
pub(crate) fn project_place(document: &Path) -> String {
    let place = document
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("/"));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let full = match home
        .as_deref()
        .and_then(|home| place.strip_prefix(home).ok())
    {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => place.display().to_string(),
    };
    shorten_middle(&full, PLACE_CHARS)
}

/// The longest place a recent project shows before its middle folders give way to "…".
const PLACE_CHARS: usize = 30;

/// `path` with its middle folders replaced by "…" until it fits `max` characters, keeping
/// the first and the last: the last folders are the ones that tell projects apart.
fn shorten_middle(path: &str, max: usize) -> String {
    if path.chars().count() <= max {
        return path.to_owned();
    }
    let parts: Vec<&str> = path.split('/').collect();
    let head = parts[0];
    // As many trailing folders as fit (at least one) after "head/…/".
    let mut tail: Vec<&str> = Vec::new();
    for part in parts[1..].iter().rev() {
        let length = head.chars().count()
            + 3
            + tail
                .iter()
                .map(|kept| kept.chars().count() + 1)
                .sum::<usize>()
            + part.chars().count();
        if !tail.is_empty() && length > max {
            break;
        }
        tail.insert(0, part);
    }
    if tail.len() + 1 >= parts.len() {
        return path.to_owned();
    }
    format!("{head}/…/{}", tail.join("/"))
}

/// What replaces the open project: a saved one, or a new, empty one.
#[derive(Clone, Debug)]
pub(crate) enum Opening {
    Project(PathBuf),
    New,
}

impl Opening {
    fn name(&self) -> String {
        match self {
            Self::Project(path) => project_name(path),
            Self::New => "a new project".to_owned(),
        }
    }
}

impl Workspace {
    /// Remembers the open project among the recent ones.
    pub(crate) fn remember_project(&mut self) {
        if let Some(store) = &self.store {
            self.recent.remember(store.document_path());
        }
    }

    /// Ctrl+O: the desktop's file picker, for a project document.
    pub(crate) fn prompt_open_project(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        this.request_open(path, cx);
                    }
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    this.notify_user(format!("The file picker did not open ({error})."), cx);
                }
            });
        })
        .detach();
    }

    /// Opens a recent project.
    pub(crate) fn open_recent(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let current = self
            .store
            .as_ref()
            .map(|store| store.document_path().to_path_buf());
        if let Some(document) = self.recent.others(current.as_deref()).get(index) {
            self.request_open(document.clone(), cx);
        }
    }

    /// Opens `path` (a `.jstc` or a project folder) after asking about unsaved changes.
    fn request_open(&mut self, path: PathBuf, cx: &mut Context<'_, Self>) {
        // Check it opens before anything else, so a wrong file costs nothing.
        if let Err(error) = ProjectStore::open(&path) {
            self.notify_user(format!("Cannot open {}: {error}", path.display()), cx);
            return;
        }
        self.request_opening(Opening::Project(path), cx);
    }

    /// Ctrl+N: a new, empty project, after asking about unsaved changes.
    pub(crate) fn request_new_project(&mut self, cx: &mut Context<'_, Self>) {
        self.request_opening(Opening::New, cx);
    }

    fn request_opening(&mut self, opening: Opening, cx: &mut Context<'_, Self>) {
        if !self.history.is_dirty() {
            self.reopen_on(&opening, cx);
            return;
        }
        self.pending_open = Some(opening);
        cx.notify();
    }

    /// The answer to "unsaved changes": save first (when it can), open anyway, or cancel.
    fn answer_open(&mut self, save: bool, open: bool, cx: &mut Context<'_, Self>) {
        let Some(opening) = self.pending_open.take() else {
            return;
        };
        cx.notify();
        if !open || (save && !self.save_now(cx)) {
            return;
        }
        self.reopen_on(&opening, cx);
    }

    /// The question before opening another project over unsaved changes.
    pub(crate) fn open_question_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        let opening = self.pending_open.as_ref()?;
        let saveable = self.store.is_some();
        let other = opening.name();
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .px(px(12.0))
                .py(px(6.0))
                .rounded(theme::RADIUS)
                .border_1()
                .border_color(if primary { t.accent } else { t.border })
                .bg(if primary {
                    crate::widgets::mix_over(t.control, t.accent, 0.25)
                } else {
                    t.control
                })
                .text_size(px(12.0))
                .text_color(if primary { t.accent } else { t.text })
                .cursor_pointer()
                .child(label)
        };
        let mut buttons = div().flex().justify_end().gap(px(8.0)).pt(px(14.0));
        buttons = buttons.child(
            button("open-cancel", "Cancel", false)
                .on_click(cx.listener(|this, _, _, cx| this.answer_open(false, false, cx))),
        );
        buttons = buttons.child(
            button("open-discard", "Open without saving", !saveable)
                .on_click(cx.listener(|this, _, _, cx| this.answer_open(false, true, cx))),
        );
        if saveable {
            buttons = buttons.child(
                button("open-save", "Save and open", true)
                    .on_click(cx.listener(|this, _, _, cx| this.answer_open(true, true, cx))),
            );
        }
        let detail = if saveable {
            format!("Save them before opening {other}?")
        } else {
            format!(
                "It has never been saved: opening {other} leaves them behind. Cancel, then \
                 Ctrl+S, to keep them."
            )
        };
        let panel = div()
            .id("open-question")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(420.0))
            .mt(px(120.0))
            .p(px(18.0))
            .rounded(theme::RADIUS_LARGE)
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
                    .text_size(px(14.0))
                    .text_color(t.text)
                    .child(format!("{} has unsaved changes.", self.project.name)),
            )
            .child(
                div()
                    .pt(px(6.0))
                    .text_size(px(12.0))
                    .text_color(t.text_muted)
                    .child(detail),
            )
            .child(buttons);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.answer_open(false, false, cx)),
                )
                .child(panel),
        )
    }

    /// Saves the project right away, on this thread (the open waits for it); false on
    /// failure, which is shown.
    fn save_now(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some(store) = self.store.clone() else {
            return false;
        };
        self.hosted
            .host
            .store_states(std::sync::Arc::make_mut(&mut self.project));
        match store.save(&self.project) {
            Ok(()) => {
                self.history.mark_saved();
                true
            }
            Err(error) => {
                self.notify_user(format!("Save failed: {error}"), cx);
                false
            }
        }
    }

    /// Starts Justice again on another project, then quits this one.
    fn reopen_on(&mut self, opening: &Opening, cx: &mut Context<'_, Self>) {
        // By its own path, so the new process is named `justice` like this one.
        let program = std::env::current_exe().unwrap_or_else(|_| "/proc/self/exe".into());
        let mut command = std::process::Command::new(program);
        command.arg("ui");
        match opening {
            Opening::Project(path) => {
                if let Ok((store, _)) = ProjectStore::open(path) {
                    self.recent.remember(store.document_path());
                }
                command.arg(path);
            }
            Opening::New => {
                command.arg("--new");
            }
        }
        match command.spawn() {
            Ok(_) => cx.quit(),
            Err(error) => self.notify_user(format!("Could not open the project: {error}"), cx),
        }
    }

    pub(crate) fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.palette = None;
        self.audio_sheet = None;
        self.preferences_open = true;
        window.focus(&self.palette_focus);
        cx.notify();
    }

    fn close_preferences(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.preferences_open = false;
        window.focus(&self.focus);
        cx.notify();
    }

    /// The Preferences sheet: what applies to Justice rather than to one project.
    pub(crate) fn preferences_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        if !self.preferences_open {
            return None;
        }
        let current = self.browser_settings.row_size;
        let sizes = crate::places::RowSize::ALL.into_iter().map(|size| {
            let selected = size == current;
            choice(
                t,
                ("prefs-row-size", size as usize).into(),
                size.label().to_owned(),
                format!("{:.0} px rows", size.row()),
                selected,
                true,
            )
            .when(!selected, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_browser_row_size(size, cx);
                }))
            })
            .into_any_element()
        });
        let current = self.app_settings.sample_double_click;
        let double_clicks = crate::recovery::SampleDoubleClick::ALL
            .into_iter()
            .enumerate()
            .map(|(index, choice_value)| {
                let selected = choice_value == current;
                choice(
                    t,
                    ("prefs-double-click", index).into(),
                    choice_value.label().to_owned(),
                    choice_value.detail().to_owned(),
                    selected,
                    true,
                )
                .when(!selected, |chip| {
                    chip.on_click(cx.listener(move |this, _, _, cx| {
                        this.set_sample_double_click(choice_value, cx);
                    }))
                })
                .into_any_element()
            });
        let minutes = self.app_settings.autosave_minutes;
        let intervals = crate::recovery::AUTOSAVE_CHOICES
            .into_iter()
            .map(|choice_minutes| {
                let selected = choice_minutes == minutes;
                let (value, detail) = match choice_minutes {
                    0 => ("Off".to_owned(), "no backups".to_owned()),
                    1 => ("1".to_owned(), "minute".to_owned()),
                    n => (n.to_string(), "minutes".to_owned()),
                };
                choice(
                    t,
                    ("prefs-autosave", choice_minutes as usize).into(),
                    value,
                    detail,
                    selected,
                    true,
                )
                .when(!selected, |chip| {
                    chip.on_click(cx.listener(move |this, _, _, cx| {
                        this.set_autosave_minutes(choice_minutes, cx);
                    }))
                })
                .into_any_element()
            });

        let body = div()
            .id("preferences-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .pb(px(14.0))
            .overflow_y_scroll()
            .child(palette::group_heading(t, "Browser entries"))
            .child(choice_row().children(sizes))
            .child(note(
                t,
                "The height of every entry in the browser, with its text, icons and waveforms."
                    .to_owned(),
            ))
            .child(palette::group_heading(t, "Double-click on a sample"))
            .child(choice_row().children(double_clicks))
            .child(note(
                t,
                "What a double-click (or Enter) on a sample in the browser does: an audio clip on \
                 a new track at the playhead, or a new track whose sampler plays it."
                    .to_owned(),
            ))
            .child(palette::group_heading(t, "Auto-backup"))
            .child(choice_row().children(intervals))
            .child(note(
                t,
                "How often a saved project with changes is backed up, beside it; after a crash \
                 Justice offers the newest backup. Your own saves are never overwritten."
                    .to_owned(),
            ));

        let panel = div()
            .id("preferences")
            .key_context(palette::CONTEXT)
            .track_focus(&self.palette_focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.close_preferences(window, cx);
            }))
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
                            .text_size(px(15.0))
                            .text_color(t.text)
                            .child("Preferences"),
                    )
                    .child(palette::keycap(t, "Esc"))
                    .child(palette::close_button(t, "preferences-close").on_click(
                        cx.listener(|this, _, window, cx| this.close_preferences(window, cx)),
                    )),
            )
            .child(body);

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_preferences(window, cx)),
                )
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_projects_keep_the_newest_first_once_each() {
        let dir = tempfile::tempdir().expect("tempdir");
        let documents: Vec<PathBuf> = (0..10)
            .map(|n| {
                let path = dir.path().join(format!("P{n}/P{n}.jstc"));
                std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
                std::fs::write(&path, "{}").expect("write");
                path.canonicalize().expect("canonical")
            })
            .collect();
        let mut recent = RecentProjects::default();
        // Without touching the real config: remember() saves, so build the list by hand.
        for document in &documents {
            recent.documents.retain(|kept| kept != document);
            recent.documents.insert(0, document.clone());
            recent.documents.truncate(RECENT_KEPT);
        }
        assert_eq!(recent.documents.len(), RECENT_KEPT);
        assert_eq!(recent.documents[0], documents[9]);
        // The open project and missing ones are left out.
        std::fs::remove_file(&documents[8]).expect("remove");
        let others = recent.others(Some(&documents[9]));
        assert_eq!(others[0], documents[7]);
        assert_eq!(others.len(), RECENT_KEPT - 2);
        assert_eq!(project_name(&documents[7]), "P7");
    }

    #[test]
    fn a_long_place_keeps_its_first_and_last_folders() {
        assert_eq!(shorten_middle("~/Music", 30), "~/Music");
        assert_eq!(
            shorten_middle("~/.cache/justice-harness/scratch/long/deeper", 20),
            "~/…/long/deeper"
        );
        // One very long last folder is kept whole; truncation cuts it in the view.
        assert_eq!(
            shorten_middle("/srv/projects/a-very-long-folder-name-indeed", 20),
            "/…/a-very-long-folder-name-indeed"
        );
    }
}
