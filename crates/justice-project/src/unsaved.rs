//! Automatic backups of projects that were never saved.
//!
//! A project without a folder has nowhere to put its backups, so they go to one shared
//! folder (Justice's `unsaved/` in the settings folder). Each session has one file there,
//! `<session>.jstc`, rewritten at every backup; only the newest [`MAX_UNSAVED_SESSIONS`]
//! sessions' files are kept.

use crate::{ProjectError, ProjectFile};
use justice_core::Project;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many unsaved sessions keep their backup.
pub const MAX_UNSAVED_SESSIONS: usize = 3;

fn io(path: &Path, source: std::io::Error) -> ProjectError {
    ProjectError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// A name for this session's backup, unique and sorting by start time: `<millis>-<pid>`.
#[must_use]
pub fn new_session_name() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{millis:013}-{}", std::process::id())
}

/// The backups of unsaved sessions, in one folder.
#[derive(Clone, Debug)]
pub struct UnsavedBackups {
    dir: PathBuf,
}

impl UnsavedBackups {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Where `session`'s backup goes.
    #[must_use]
    pub fn path(&self, session: &str) -> PathBuf {
        self.dir.join(format!("{session}.jstc"))
    }

    /// Writes `session`'s backup (replacing its previous one), then removes the backups of
    /// all but the newest [`MAX_UNSAVED_SESSIONS`] sessions. Never removes this session's.
    pub fn write(&self, session: &str, project: &Project) -> Result<PathBuf, ProjectError> {
        fs::create_dir_all(&self.dir).map_err(|source| io(&self.dir, source))?;
        let path = self.path(session);
        let json = ProjectFile::new(project.clone()).to_json_pretty()?;
        let temp = path.with_extension("jstc.tmp");
        let mut handle = File::create(&temp).map_err(|source| io(&temp, source))?;
        handle
            .write_all(json.as_bytes())
            .map_err(|source| io(&temp, source))?;
        handle.sync_all().map_err(|source| io(&temp, source))?;
        drop(handle);
        fs::rename(&temp, &path).map_err(|source| io(&path, source))?;
        for (old, _) in self.list().into_iter().skip(MAX_UNSAVED_SESSIONS) {
            if old != path {
                fs::remove_file(&old).ok();
            }
        }
        Ok(path)
    }

    /// The backups, newest first, with when each was written.
    #[must_use]
    pub fn list(&self) -> Vec<(PathBuf, SystemTime)> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut backups: Vec<_> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "jstc"))
            .filter_map(|path| {
                let written = fs::metadata(&path).and_then(|meta| meta.modified()).ok()?;
                Some((path, written))
            })
            .collect();
        backups.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
        backups
    }

    /// Removes `session`'s backup (it was saved as a project).
    pub fn remove(&self, session: &str) {
        fs::remove_file(self.path(session)).ok();
    }
}

/// Reads a backup file of any kind.
pub fn read(path: impl AsRef<Path>) -> Result<Project, ProjectError> {
    let path = path.as_ref();
    if !path.exists() {
        return Err(ProjectError::BackupNotFound(path.to_path_buf()));
    }
    let json = fs::read_to_string(path).map_err(|source| io(path, source))?;
    Ok(ProjectFile::from_json(&json)?.project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{SampleRate, Tempo};

    fn project(name: &str) -> Project {
        Project::new(
            name,
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        )
    }

    #[test]
    fn each_session_keeps_one_backup_and_only_three_sessions_stay() {
        let dir = tempfile::tempdir().expect("temp dir");
        let backups = UnsavedBackups::new(dir.path().join("unsaved"));
        // A session's backups replace each other.
        backups.write("a", &project("One")).expect("write");
        backups.write("a", &project("Two")).expect("write");
        assert_eq!(backups.list().len(), 1);
        assert_eq!(read(backups.path("a")).expect("read").name, "Two");
        for session in ["b", "c", "d"] {
            std::thread::sleep(std::time::Duration::from_millis(20));
            backups.write(session, &project(session)).expect("write");
        }
        let left: Vec<_> = backups
            .list()
            .into_iter()
            .map(|(path, _)| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["d", "c", "b"]);
        backups.remove("d");
        assert_eq!(backups.list().len(), 2);
    }
}
