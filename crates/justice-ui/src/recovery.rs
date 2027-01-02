//! Automatic backups and crash recovery.
//!
//! - **Auto-backup**: while the project has unsaved changes, it is written to
//!   `backups/autosave-<time>.jstc` in its folder every few minutes (the user's choice in the
//!   settings menu: off, 1, 2, 5, 10 or 30; 5 by default). The document is never touched;
//!   the newest 3 are kept. A project never saved has no folder: its backups go to
//!   `unsaved/<session>.jstc` in the settings folder, one file per session (each backup
//!   replaces the last), and only the newest 3 sessions keep theirs. The settings menu's
//!   Recent projects lists them under "Unsaved sessions".
//! - **Crash recovery**: each running Justice leaves a marker, `sessions/<pid>.json` in the
//!   settings folder, naming its project, and removes it when it quits. A marker whose
//!   process is gone means Justice closed unexpectedly: if that project has an automatic
//!   backup newer than its last save (or, never saved, a backup of its session), the next
//!   start offers to open it. Opening it starts
//!   Justice again on the project with the backup's contents as unsaved changes; the saved
//!   document stays as it was until the user saves.

use crate::app::Workspace;
use crate::theme::{self, Theme};
use gpui::{ClickEvent, Context, Div, SharedString, div, prelude::*, px};
use justice_i18n::{tr, tr_format, tr_plural};
use justice_project::ProjectStore;
use justice_project::unsaved::{UnsavedBackups, new_session_name};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// The intervals offered, in minutes; 0 is off.
pub(crate) const AUTOSAVE_CHOICES: [u32; 6] = [0, 1, 2, 5, 10, 30];

/// How many automatic backups a project may keep.
pub(crate) const KEEP_CHOICES: [usize; 5] = [1, 3, 5, 10, 20];
/// How often the workspace checks whether a backup is due.
const CHECK_EVERY: Duration = Duration::from_secs(10);

/// Settings that are Justice's own (not the audio's or the browser's).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AppSettings {
    /// Minutes between automatic backups; 0 turns them off.
    pub autosave_minutes: u32,
    /// How many automatic backups each project keeps (the newest).
    pub autosave_keep: usize,
    /// The Export sheet's last choices.
    pub export: crate::export::ExportSettings,
    /// What a double-click (or Enter) on a sample in the browser does.
    pub sample_double_click: SampleDoubleClick,
    /// Where Save as puts new projects; `None` is the projects folder.
    pub save_folder: Option<PathBuf>,
    /// The name Save as suggests (`save_panel`).
    pub name_template: String,
    /// The metronome clicks while playing.
    pub metronome: bool,
    /// The arrangement follows the cursor while playing.
    pub follow_cursor: bool,
    /// Bars counted before a recording starts: 0, 1 or 2.
    pub count_in: u32,
    /// Seconds counted instead of bars, when not 0.
    pub count_in_seconds: u32,
    /// Automation goes along when clips move or are copied.
    pub automation_follows: bool,
    /// The interface's language, such as "it"; `None` follows the system.
    pub language: Option<String>,
}

/// Where a sample double-clicked in the browser goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SampleDoubleClick {
    /// An audio clip on a new audio track, at the playhead.
    #[default]
    Arrangement,
    /// A new track whose sampler plays it.
    Sampler,
}

impl SampleDoubleClick {
    pub(crate) const ALL: [Self; 2] = [Self::Arrangement, Self::Sampler];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Arrangement => justice_i18n::msg("Arrangement"),
            Self::Sampler => justice_i18n::msg("Sampler"),
        }
    }

    pub(crate) fn detail(self) -> &'static str {
        match self {
            Self::Arrangement => justice_i18n::msg("audio clip at the playhead"),
            Self::Sampler => justice_i18n::msg("new track's sampler"),
        }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            autosave_minutes: 5,
            autosave_keep: justice_project::MAX_AUTOSAVES,
            export: crate::export::ExportSettings::default(),
            sample_double_click: SampleDoubleClick::default(),
            save_folder: None,
            name_template: crate::save_panel::DEFAULT_TEMPLATE.to_owned(),
            metronome: false,
            follow_cursor: true,
            count_in: 0,
            count_in_seconds: 0,
            automation_follows: true,
            language: None,
        }
    }
}

impl AppSettings {
    /// What is counted before a recording.
    pub(crate) fn lead(&self) -> crate::app::Lead {
        match self.count_in_seconds.min(60) {
            0 => crate::app::Lead::Bars(self.count_in.min(2)),
            seconds => crate::app::Lead::Seconds(seconds),
        }
    }

    fn path() -> Option<PathBuf> {
        Some(justice_audio::config_dir()?.join("settings.json"))
    }

    pub(crate) fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save(&self) {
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
}

/// What a session marker records.
#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    /// The project's document, if the session had one (not the built-in demo). Markers of
    /// older versions name its folder.
    project: Option<PathBuf>,
    /// Without a folder: the session's automatic backup.
    #[serde(default)]
    unsaved: Option<PathBuf>,
}

/// A session that did not end: its project's document, or its unsaved-session backup.
#[derive(Clone, Debug)]
pub(crate) enum Crashed {
    Project(PathBuf),
    Unsaved(PathBuf),
}

/// Where unsaved sessions' backups go.
pub(crate) fn unsaved_backups() -> UnsavedBackups {
    let dir = justice_audio::config_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("justice"))
        .join("unsaved");
    UnsavedBackups::new(dir)
}

fn sessions_dir() -> Option<PathBuf> {
    Some(justice_audio::config_dir()?.join("sessions"))
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Leaves this session's marker, and returns the earlier sessions that did not end (their
/// markers are removed: each is offered once).
pub(crate) fn begin_session(project: Option<&Path>, unsaved: Option<&Path>) -> Vec<Crashed> {
    let Some(dir) = sessions_dir() else {
        return Vec::new();
    };
    let mut crashed = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(pid) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.parse::<u32>().ok())
            else {
                continue;
            };
            if pid == std::process::id() || alive(pid) {
                continue;
            }
            let marker = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_json::from_str::<Marker>(&text).ok());
            std::fs::remove_file(&path).ok();
            match marker {
                Some(Marker {
                    project: Some(project),
                    ..
                }) => crashed.push(Crashed::Project(project)),
                Some(Marker {
                    unsaved: Some(backup),
                    ..
                }) => crashed.push(Crashed::Unsaved(backup)),
                _ => {}
            }
        }
    }
    std::fs::create_dir_all(&dir).ok();
    let marker = Marker {
        project: project.map(Path::to_path_buf),
        unsaved: unsaved.map(Path::to_path_buf),
    };
    if let Ok(text) = serde_json::to_string(&marker) {
        std::fs::write(dir.join(format!("{}.json", std::process::id())), text).ok();
    }
    crashed
}

/// Removes this session's marker: Justice is quitting normally.
pub(crate) fn end_session() {
    if let Some(dir) = sessions_dir() {
        std::fs::remove_file(dir.join(format!("{}.json", std::process::id()))).ok();
    }
}

/// A backup offered after a crash.
#[derive(Clone, Debug)]
pub(crate) struct Offer {
    /// The project's document; `None` for an unsaved session.
    pub project: Option<PathBuf>,
    pub name: String,
    pub backup: PathBuf,
    pub written: SystemTime,
}

impl Offer {
    /// The project's folder name, when it is not the song's own name: the banner then
    /// names both, so the song can be told apart from others of the same name.
    pub(crate) fn folder(&self) -> Option<String> {
        let folder = self
            .project
            .as_ref()?
            .parent()?
            .file_name()?
            .to_string_lossy();
        (folder.trim() != self.name.trim()).then(|| folder.into_owned())
    }
}

/// The first crashed session with changes newer than its last save: a project's, or an
/// unsaved session's backup.
pub(crate) fn find_offer(crashed: &[Crashed]) -> Option<Offer> {
    crashed.iter().find_map(|session| match session {
        Crashed::Project(root) => {
            let (store, project) = ProjectStore::open(root).ok()?;
            let (backup, written) = store.unsaved_autosave()?;
            Some(Offer {
                project: Some(store.document_path().to_path_buf()),
                name: project.name,
                backup,
                written,
            })
        }
        Crashed::Unsaved(backup) => {
            let written = std::fs::metadata(backup)
                .and_then(|meta| meta.modified())
                .ok()?;
            Some(Offer {
                project: None,
                name: tr("An unsaved project").to_owned(),
                backup: backup.clone(),
                written,
            })
        }
    })
}

/// How long ago, in words: "2 minutes ago".
pub(crate) fn ago(time: SystemTime) -> String {
    let seconds = SystemTime::now()
        .duration_since(time)
        .unwrap_or_default()
        .as_secs();
    let minutes = seconds / 60;
    match minutes {
        // Counted, so that several within a minute can be told apart.
        0 if seconds == 0 => tr("just now").to_owned(),
        0 => tr_plural!("{n} second ago", "{n} seconds ago", seconds),
        1..=89 => tr_plural!("{n} minute ago", "{n} minutes ago", minutes),
        90..=2879 => tr_plural!("{n} hour ago", "{n} hours ago", (minutes + 30) / 60),
        _ => tr_plural!("{n} day ago", "{n} days ago", minutes / 1440),
    }
}

/// Automatic backup state of a workspace.
pub(crate) struct Autosave {
    /// This session's name, for its backup while the project has never been saved.
    pub(crate) session: String,
    /// The project as last backed up, to skip a backup when nothing changed since.
    last: Option<Arc<justice_core::Project>>,
    /// A plugin changed its state since the last backup (that is not in the project yet).
    pub(crate) plugins_changed: bool,
    pub(crate) last_at: Option<Instant>,
    pub(crate) running: bool,
}

impl Default for Autosave {
    fn default() -> Self {
        Self {
            session: new_session_name(),
            last: None,
            plugins_changed: false,
            last_at: None,
            running: false,
        }
    }
}

impl Workspace {
    /// Where this session's backup goes while the project has never been saved.
    pub(crate) fn unsaved_backup_path(&self) -> PathBuf {
        unsaved_backups().path(&self.autosave.session)
    }

    /// Writes this unsaved session's backup now, on this thread (before quitting or
    /// opening another project without saving).
    pub(crate) fn backup_unsaved_now(&mut self, cx: &mut Context<'_, Self>) {
        if self.store.is_some() || !self.history.is_dirty() {
            return;
        }
        let mut project = (*self.project).clone();
        self.hosted.host.store_states(&mut project);
        if let Err(error) = unsaved_backups().write(&self.autosave.session, &project) {
            self.notify_user(
                tr_format!("The automatic backup failed: {error}", error = error),
                cx,
            );
        }
    }

    /// Other unsaved sessions' backups, newest first (Recent projects).
    pub(crate) fn unsaved_sessions(&self) -> Vec<(PathBuf, SystemTime)> {
        let own = self.unsaved_backup_path();
        unsaved_backups()
            .list()
            .into_iter()
            .filter(|(path, _)| *path != own)
            .collect()
    }

    /// Starts the timer that writes automatic backups.
    pub(crate) fn start_autosave(&mut self, cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                if this
                    .update(cx, |this, cx| this.autosave_if_due(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Writes a backup when the interval has passed and there are unsaved changes.
    fn autosave_if_due(&mut self, cx: &mut Context<'_, Self>) {
        let minutes = self.app_settings.autosave_minutes;
        let store = self.store.clone();
        if minutes == 0 || self.autosave.running || !self.history.is_dirty() {
            return;
        }
        let interval = Duration::from_secs(u64::from(minutes) * 60);
        // The first backup comes one interval after the first change, not at once.
        let since = *self.autosave.last_at.get_or_insert_with(Instant::now);
        if since.elapsed() < interval {
            return;
        }
        let same = self
            .autosave
            .last
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, &self.project));
        if same && !self.autosave.plugins_changed {
            return;
        }
        // Plugins keep their settings themselves: read them into the copy being written.
        let mut project = (*self.project).clone();
        self.hosted.host.store_states(&mut project);
        self.autosave.last = Some(Arc::clone(&self.project));
        self.autosave.plugins_changed = false;
        self.autosave.last_at = Some(Instant::now());
        self.autosave.running = true;
        let session = self.autosave.session.clone();
        let keep = self.app_settings.autosave_keep;
        let task = cx.background_executor().spawn(async move {
            match store {
                Some(store) => store.autosave_keeping(&project, keep),
                // Never saved: the session's one backup in the shared folder.
                None => unsaved_backups().write(&session, &project),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.autosave.running = false;
                if let Err(error) = result {
                    this.notify_user(
                        tr_format!("The automatic backup failed: {error}", error = error),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// Changes how often backups are written (the settings menu).
    pub(crate) fn set_sample_double_click(
        &mut self,
        choice: SampleDoubleClick,
        cx: &mut Context<'_, Self>,
    ) {
        self.app_settings.sample_double_click = choice;
        self.app_settings.save();
        cx.notify();
    }

    /// Changes how many automatic backups a project keeps (Preferences); the extra ones go
    /// at the next backup.
    pub(crate) fn set_autosave_keep(&mut self, keep: usize, cx: &mut Context<'_, Self>) {
        self.app_settings.autosave_keep = keep;
        self.app_settings.save();
        cx.notify();
    }

    pub(crate) fn set_autosave_minutes(&mut self, minutes: u32, cx: &mut Context<'_, Self>) {
        self.app_settings.autosave_minutes = minutes;
        self.app_settings.save();
        self.autosave.last_at = Some(Instant::now());
        cx.notify();
    }

    /// Opens the offered backup: Justice starts again on its project, with the backup's
    /// contents as unsaved changes.
    /// "Open backup" (`safe`: without loading plug-ins, for one that crashed Justice).
    pub(crate) fn restore_offer(&mut self, safe: bool, cx: &mut Context<'_, Self>) {
        let Some(offer) = self.recovery.clone() else {
            return;
        };
        if self.history.is_dirty() {
            self.notify_user(
                tr("Save or undo your changes first: opening the backup starts Justice again."),
                cx,
            );
            return;
        }
        // By its own path, so the new process is named `justice` like this one.
        let program = std::env::current_exe().unwrap_or_else(|_| "/proc/self/exe".into());
        let mut command = std::process::Command::new(program);
        command.arg("ui");
        match &offer.project {
            Some(project) => command.arg(project).arg("--recover").arg(&offer.backup),
            None => command.arg("--unsaved").arg(&offer.backup),
        };
        if safe {
            command.arg("--safe");
        }
        let started = command.spawn();
        match started {
            Ok(_) => cx.quit(),
            Err(error) => self.notify_user(
                tr_format!("Could not open the backup: {error}", error = error),
                cx,
            ),
        }
    }

    pub(crate) fn dismiss_offer(&mut self, cx: &mut Context<'_, Self>) {
        self.recovery = None;
        // Plug-ins held for the banner start now (unless Justice started in safe mode).
        if self.plugins_held_for_offer() {
            self.load_plugins(cx);
        }
        cx.notify();
    }

    /// Whether the offered backup is of the project open now (not another one).
    pub(crate) fn offer_is_here(&self) -> bool {
        match (&self.recovery, &self.store) {
            (
                Some(Offer {
                    project: Some(document),
                    ..
                }),
                Some(store),
            ) => {
                let same = |path: &Path| std::fs::canonicalize(path).unwrap_or(path.to_path_buf());
                same(store.document_path()) == same(document)
            }
            _ => false,
        }
    }

    /// Whether plug-ins wait only for the crash banner's answer.
    fn plugins_held_for_offer(&self) -> bool {
        self.hosted.host.is_safe()
            && !crate::hosted::START_SAFE.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The banner offering a backup after a crash.
    pub(crate) fn recovery_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        let offer = self.recovery.as_ref()?;
        let when = ago(offer.written);
        let folder = offer.folder();
        let text = SharedString::from(match (&offer.project, folder) {
            (Some(_), Some(folder)) if self.offer_is_here() => tr_format!(
                "Justice closed unexpectedly. “{name}” (folder “{folder}”) has an automatic \
                 backup from {when} with changes that were not saved.",
                name = offer.name,
                folder = folder,
                when = when
            ),
            (Some(_), None) if self.offer_is_here() => tr_format!(
                "Justice closed unexpectedly. “{name}” has an automatic backup from {when} \
                 with changes that were not saved.",
                name = offer.name,
                when = when
            ),
            (Some(_), Some(folder)) => tr_format!(
                "Justice closed unexpectedly while another project, “{name}” (folder \
                 “{folder}”), was open. Its automatic backup from {when} has changes that were \
                 not saved.",
                name = offer.name,
                folder = folder,
                when = when
            ),
            (Some(_), None) => tr_format!(
                "Justice closed unexpectedly while another project, “{name}”, was open. Its \
                 automatic backup from {when} has changes that were not saved.",
                name = offer.name,
                when = when
            ),
            (None, _) => tr_format!(
                "Justice closed unexpectedly while an unsaved project was open. Its automatic \
                 backup is from {when}.",
                when = when
            ),
        });
        let text = if self.plugins_held_for_offer() {
            SharedString::from(format!("{text} {}", tr("Plug-ins wait until you choose.")))
        } else {
            text
        };
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex_none()
                .px(px(10.0))
                .py(px(4.0))
                .rounded(theme::RADIUS)
                .text_size(crate::theme::FONT_TEXT)
                .when(primary, |b| b.bg(t.accent).text_color(t.canvas))
                .when(!primary, |b| {
                    b.bg(t.control)
                        .text_color(t.text)
                        .border_1()
                        .border_color(t.border)
                })
                .child(label)
        };
        Some(
            div()
                .absolute()
                .top(px(56.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .w(px(640.0))
                        .px(px(14.0))
                        .py(px(8.0))
                        // A press or scroll on the banner stays on it, not on the clips under
                        // it; beside it the window takes them as usual.
                        .occlude()
                        .rounded(theme::RADIUS_LARGE)
                        .bg(t.elevated)
                        .border_1()
                        .border_color(t.accent)
                        .shadow_lg()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(crate::theme::FONT_TEXT)
                                .text_color(t.text)
                                .child(text),
                        )
                        .child(button("recovery-open", tr("Open backup"), true).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.restore_offer(false, cx);
                            }),
                        ))
                        .child(
                            button("recovery-safe", tr("Without plug-ins"), false).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.restore_offer(true, cx);
                                }),
                            ),
                        )
                        .child(button("recovery-dismiss", tr("Not now"), false).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss_offer(cx)),
                        )),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_banner_names_the_folder_only_when_it_differs() {
        let offer = |document: Option<&str>, name: &str| super::Offer {
            project: document.map(std::path::PathBuf::from),
            name: name.to_owned(),
            backup: std::path::PathBuf::new(),
            written: std::time::SystemTime::UNIX_EPOCH,
        };
        let same = offer(Some("/music/Night Drive/Night Drive.jstc"), "Night Drive");
        assert_eq!(same.folder(), None);
        let other = offer(Some("/music/Night Drive 2/Night Drive.jstc"), "Night Drive");
        assert_eq!(other.folder().as_deref(), Some("Night Drive 2"));
        assert_eq!(offer(None, "Untitled").folder(), None);
    }

    use super::*;

    #[test]
    fn a_crash_offers_the_song_that_was_open_among_others_in_its_folder() {
        let directory = tempfile::tempdir().expect("tempdir");
        let mut project = justice_core::demo_project(
            "First",
            justice_core::SampleRate::default(),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        let folder = directory.path().join("Songs");
        let first = ProjectStore::create(&folder, &project).expect("create");
        // A second song in the same folder.
        project.name = "Second".to_owned();
        let second = folder.join("Second.jstc");
        std::fs::copy(first.document_path(), &second).expect("copy");
        let (store, _) = ProjectStore::open(&second).expect("open");
        store.save(&project).expect("save");
        assert!(find_offer(&[Crashed::Project(second.clone())]).is_none());

        std::thread::sleep(Duration::from_millis(20));
        store.autosave(&project).expect("autosave");
        let offer = find_offer(&[Crashed::Project(second.clone())]).expect("an offer");
        assert_eq!(offer.name, "Second");
        assert_eq!(offer.project, Some(second));
    }
}
