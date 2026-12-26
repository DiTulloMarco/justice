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
use justice_i18n::{plural, tr, tr_format};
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

/// The folder name a repair of the project at `path` is saved as.
fn repaired_name(path: &Path) -> String {
    let root = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent().map_or_else(PathBuf::new, Path::to_path_buf)
    };
    justice_project::repair::repaired_target(&root)
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// `text` starting with a capital letter.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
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
pub(crate) fn shorten_middle(path: &str, max: usize) -> String {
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

/// What waits on a question: opening a saved project, a new one, quitting (all over
/// unsaved changes), or a Save as onto a project folder that exists.
#[derive(Clone, Debug)]
pub(crate) enum Opening {
    Project(PathBuf),
    New,
    /// The automatic backup of an unsaved session, opened as unsaved changes.
    Unsaved(PathBuf),
    /// A backup of the open project, opened as unsaved changes.
    Recover(PathBuf),
    /// A backup of the open project restored as its document.
    Restore(PathBuf),
    Quit,
    /// Save as into this existing project folder.
    Replace(PathBuf),
    /// A project that cannot be opened (the reason): saved repaired beside it, then opened.
    Repair(PathBuf, String),
}

/// An answer to the question.
#[derive(Clone, Copy, Debug)]
enum Answer {
    Cancel,
    /// Go on without saving (or, for Replace, replace).
    GoOn,
    /// Save, then go on.
    SaveThen,
    /// Never saved: Save as, then go on once it is saved.
    SaveAsThen,
}

/// The unsaved-changes question's buttons for each way in: going on without saving and
/// saving first; and the question itself ("Save them before quitting?").
/// Replace and Repair ask questions of their own, with their own buttons.
fn question_labels(opening: &Opening) -> (&'static str, &'static str, String) {
    let open = |question: String| (tr("Open without saving"), tr("Save and open"), question);
    match opening {
        Opening::New => (
            tr("Start without saving"),
            tr("Save and start new"),
            tr("Save them before starting a new project?").to_owned(),
        ),
        Opening::Project(path) | Opening::Replace(path) | Opening::Repair(path, _) => {
            open(tr_format!(
                "Save them before opening {name}?",
                name = project_name(path)
            ))
        }
        Opening::Unsaved(_) => open(tr("Save them before opening the unsaved session?").to_owned()),
        Opening::Recover(_) => open(tr("Save them before opening the backup?").to_owned()),
        Opening::Restore(_) => (
            tr("Restore without saving"),
            tr("Save and restore"),
            tr("Save them before restoring the backup?").to_owned(),
        ),
        Opening::Quit => (
            tr("Quit without saving"),
            tr("Save and quit"),
            tr("Save them before quitting?").to_owned(),
        ),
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
            prompt: Some(tr("Open").into()),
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
                    this.notify_user(
                        tr_format!("The file picker did not open ({error}).", error = error),
                        cx,
                    );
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
            // Ask about repairing it (nothing is left, so nothing to save first).
            self.pending_open = Some(Opening::Repair(path, error.to_string()));
            cx.notify();
            return;
        }
        self.request_opening(Opening::Project(path), cx);
    }

    /// Recent projects → an unsaved session's backup, after asking about unsaved changes.
    pub(crate) fn open_unsaved(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if let Some((backup, _)) = self.unsaved_sessions().into_iter().nth(index) {
            self.request_opening(Opening::Unsaved(backup), cx);
        }
    }

    /// Ctrl+N: a new, empty project, after asking about unsaved changes.
    pub(crate) fn request_new_project(&mut self, cx: &mut Context<'_, Self>) {
        self.request_opening(Opening::New, cx);
    }

    pub(crate) fn request_opening(&mut self, opening: Opening, cx: &mut Context<'_, Self>) {
        if !self.history.is_dirty() {
            // Nothing to ask: straight on (Restore writes before reopening).
            self.go_on(opening, cx);
            return;
        }
        self.pending_open = Some(opening);
        cx.notify();
    }

    /// The answer to "unsaved changes": save first (when it can), go on anyway, or cancel.
    fn answer_open(&mut self, answer: Answer, cx: &mut Context<'_, Self>) {
        let Some(opening) = self.pending_open.take() else {
            return;
        };
        cx.notify();
        match answer {
            Answer::Cancel => {
                // A cancelled replace drops what waited on that save too.
                if matches!(opening, Opening::Replace(_)) {
                    self.after_save = None;
                }
            }
            Answer::GoOn => {
                // A project never saved keeps its changes as an unsaved session.
                if self.store.is_none()
                    && !matches!(opening, Opening::Replace(_) | Opening::Repair(..))
                {
                    self.backup_unsaved_now(cx);
                }
                self.go_on(opening, cx);
            }
            Answer::SaveThen => {
                if self.save_now(cx) {
                    self.go_on(opening, cx);
                }
            }
            Answer::SaveAsThen => {
                // Never saved: the save dialog first; a successful save goes on.
                self.after_save = Some(opening);
                self.run_save_as(cx);
            }
        }
    }

    /// Does what was asked once unsaved changes are dealt with.
    pub(crate) fn go_on(&mut self, opening: Opening, cx: &mut Context<'_, Self>) {
        self.save_view();
        match opening {
            Opening::Project(_) | Opening::New | Opening::Unsaved(_) | Opening::Recover(_) => {
                self.reopen_on(&opening, cx);
            }
            Opening::Restore(backup) => {
                let Some(store) = self.store.clone() else {
                    return;
                };
                match store.restore_backup(&backup) {
                    Ok(_) => self.reopen_on(&Opening::Project(store.root().to_path_buf()), cx),
                    Err(error) => {
                        self.notify_user(tr_format!("Restore failed: {error}", error = error), cx)
                    }
                }
            }
            Opening::Quit => cx.quit(),
            Opening::Replace(root) => self.save_into(root, true, cx),
            Opening::Repair(path, _) => self.repair_project(&path, cx),
        }
    }

    /// Asks about repairing the project at `path`, which could not be opened.
    pub(crate) fn ask_to_repair(&mut self, path: PathBuf, error: String) {
        self.pending_open = Some(Opening::Repair(path, error));
    }

    /// Reads what it can of the broken project at `path`, saves it as "<name> (repaired)"
    /// beside it (the original is not changed), and opens that.
    fn repair_project(&mut self, path: &std::path::Path, cx: &mut Context<'_, Self>) {
        use justice_project::repair;
        let repaired = repair::rescue(path)
            .and_then(|rescued| repair::write_repaired(&rescued.root, &rescued.project));
        match repaired {
            Ok(target) => self.request_opening(Opening::Project(target), cx),
            Err(error) => {
                self.notify_user(
                    tr_format!("It could not be repaired: {error}", error = error),
                    cx,
                );
            }
        }
    }

    /// Ctrl+Q, the window's close button: quits, asking first about unsaved changes.
    /// Returns whether it may close now.
    pub(crate) fn request_quit(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if !self.history.is_dirty() {
            self.save_view();
            cx.quit();
            return true;
        }
        self.pending_open = Some(Opening::Quit);
        cx.notify();
        false
    }

    /// The question before opening another project, starting a new one or quitting over
    /// unsaved changes, or before replacing a project of the same name on Save as.
    pub(crate) fn open_question_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        let opening = self.pending_open.as_ref()?;
        let saveable = self.store.is_some();
        let button = |id: &'static str, label: String, primary: bool, answer: Answer| {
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
                .text_size(crate::theme::FONT_TEXT)
                .text_color(if primary { t.accent } else { t.text })
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.answer_open(answer, cx)))
        };
        let (title, detail, buttons) = match opening {
            // Nothing there at all: nothing to repair, only to say so.
            Opening::Repair(path, _) if !path.exists() => (
                tr_format!("“{name}” is missing.", name = project_name(path)),
                tr_format!(
                    "Nothing is at {path}: it may have been moved, renamed or deleted. Justice \
                     opened a new song instead.",
                    path = path.display()
                ),
                vec![button("open-cancel", tr("OK").into(), true, Answer::Cancel)],
            ),
            Opening::Repair(path, error) => (
                tr_format!("“{name}” cannot be opened.", name = project_name(path)),
                tr_format!(
                    "{error}. Justice can read what it still can and save it as “{name}” \
                     beside it. The original is not changed.",
                    error = sentence(error),
                    name = repaired_name(path)
                ),
                vec![
                    button("open-cancel", tr("Cancel").into(), false, Answer::Cancel),
                    button("open-discard", tr("Repair").into(), true, Answer::GoOn),
                ],
            ),
            Opening::Replace(root) => {
                let name = root
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                let place = root
                    .parent()
                    .map_or_else(String::new, |parent| parent.display().to_string());
                (
                    tr_format!("“{name}” already exists.", name = name),
                    tr_format!(
                        "A project of that name is in {place}. Replace it with this one? Its \
                         current version is kept in its backups folder.",
                        place = place
                    ),
                    vec![
                        button("open-cancel", tr("Cancel").into(), false, Answer::Cancel),
                        button("open-discard", tr("Replace").into(), true, Answer::GoOn),
                    ],
                )
            }
            _ => {
                let (go_on, save_label, question) = question_labels(opening);
                let mut buttons = vec![
                    button("open-cancel", tr("Cancel").into(), false, Answer::Cancel),
                    button("open-discard", go_on.into(), false, Answer::GoOn),
                ];
                buttons.push(if saveable {
                    button("open-save", save_label.into(), true, Answer::SaveThen)
                } else {
                    button("open-save", tr("Save as…").into(), true, Answer::SaveAsThen)
                });
                let detail = if saveable {
                    question
                } else {
                    tr(
                        "It has never been saved. Save as… asks for a name and a folder, then \
                         goes on. Without saving, it is kept for a while under Recent \
                         projects → Unsaved sessions.",
                    )
                    .to_owned()
                };
                (
                    tr_format!("{name} has unsaved changes.", name = self.project.name),
                    detail,
                    buttons,
                )
            }
        };
        let panel = div()
            .id("open-question")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(460.0))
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
                    .text_size(crate::theme::FONT_LARGE)
                    .text_color(t.text)
                    .child(title),
            )
            .child(
                div()
                    .pt(px(6.0))
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text_muted)
                    .child(detail),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .pt(px(14.0))
                    .children(buttons),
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
                self.notify_not_saved(&error, cx);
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
            Opening::Unsaved(backup) => {
                command.arg("--unsaved").arg(backup);
            }
            Opening::Recover(backup) => {
                let Some(store) = &self.store else {
                    return;
                };
                command.arg(store.root()).arg("--recover").arg(backup);
            }
            Opening::Quit | Opening::Replace(_) | Opening::Restore(_) | Opening::Repair(..) => {
                return;
            }
        }
        match command.spawn() {
            Ok(_) => cx.quit(),
            Err(error) => self.notify_user(
                tr_format!("Could not open the project: {error}", error = error),
                cx,
            ),
        }
    }

    pub(crate) fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        (self.languages, self.language_problems) = crate::languages::available();
        self.palette = None;
        self.audio_sheet = None;
        self.preferences_open = true;
        window.focus(&self.palette_focus);
        cx.notify();
    }

    fn close_preferences(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        // A template being typed is kept.
        self.close_language_list(cx);
        self.finish_text(true, cx);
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
        let save_preferences = self.save_preferences(t, cx);
        let sizes = crate::places::RowSize::ALL.into_iter().map(|size| {
            let selected = size == current;
            choice(
                t,
                ("prefs-row-size", size as usize).into(),
                tr(size.label()).to_owned(),
                tr_format!("{size} px rows", size = format!("{:.0}", size.row())),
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
                    tr(choice_value.label()).to_owned(),
                    tr(choice_value.detail()).to_owned(),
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
                    0 => (tr("Off").to_owned(), tr("no backups").to_owned()),
                    n => (
                        n.to_string(),
                        plural("minute", "minutes", u64::from(n)).to_owned(),
                    ),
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
        let keep = self.app_settings.autosave_keep;
        let keeps = crate::recovery::KEEP_CHOICES.into_iter().map(|count| {
            let selected = count == keep;
            choice(
                t,
                ("prefs-autosave-keep", count).into(),
                count.to_string(),
                plural("backup", "backups", count as u64).to_owned(),
                selected,
                true,
            )
            .when(!selected, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_autosave_keep(count, cx);
                }))
            })
            .into_any_element()
        });

        let body = div()
.flex()
.flex_col()
            .pb(px(14.0))
            .child(palette::group_heading(t, tr("Browser entries")))
            .child(choice_row().children(sizes))
            .child(note(t, tr("The height of every entry in the browser, with its text, icons and waveforms.").to_owned()))
            .child(palette::group_heading(t, tr("Double-click on a sample")))
            .child(choice_row().children(double_clicks))
            .child(note(t, tr("What a double-click (or Enter) on a sample in the browser does: an audio clip on \
                 a new track at the playhead, or a new track whose sampler plays it.").to_owned()))
            .children(save_preferences)
            .child(palette::group_heading(t, tr("Auto-backup")))
            .child(choice_row().children(intervals))
            .child(choice_row().mt(px(6.0)).children(keeps))
            .child(note(t, tr("How often a saved project with changes is backed up beside it, and how many \
                 backups it keeps (the oldest goes first). After a crash Justice offers the \
                 newest. Your own saves are never overwritten.").to_owned()))
            .child(palette::group_heading(t, tr("Language")))
            .child(self.language_chooser(t, cx))
            .child(note(t, self.languages_note()));

        let body = crate::widgets::scroller("preferences-body", body);
        let panel = div()
            .id("preferences")
            .key_context(palette::CONTEXT)
            .track_focus(&self.palette_focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.language_list_open {
                    this.close_language_list(cx);
                } else {
                    this.close_preferences(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_language_list(cx);
                }),
            )
            .flex()
            .flex_col()
            .w(px(560.0))
            .max_h(px(680.0))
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
                            .child(tr("Preferences")),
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
    fn the_question_says_what_happens_next() {
        let song = PathBuf::from("/music/Song.jstc");
        let backup = PathBuf::from("/music/backups/b.jstc.gz");
        let open = |verb: &str| {
            (
                "Open without saving",
                "Save and open",
                format!("Save them before {verb}?"),
            )
        };
        let cases = [
            (
                Opening::New,
                (
                    "Start without saving",
                    "Save and start new",
                    "Save them before starting a new project?".to_owned(),
                ),
            ),
            (Opening::Project(song), open("opening Song")),
            (
                Opening::Unsaved(backup.clone()),
                open("opening the unsaved session"),
            ),
            (Opening::Recover(backup.clone()), open("opening the backup")),
            (
                Opening::Restore(backup),
                (
                    "Restore without saving",
                    "Save and restore",
                    "Save them before restoring the backup?".to_owned(),
                ),
            ),
            (
                Opening::Quit,
                (
                    "Quit without saving",
                    "Save and quit",
                    "Save them before quitting?".to_owned(),
                ),
            ),
        ];
        for (opening, labels) in cases {
            assert_eq!(question_labels(&opening), labels, "{opening:?}");
        }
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
