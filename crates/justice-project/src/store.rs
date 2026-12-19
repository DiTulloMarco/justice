//! Project folder lifecycle: create, load, atomic save, backups and restore.

use crate::error::ProjectError;
use crate::file::ProjectFile;
use justice_core::Project;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Backups kept per project from saving: the last few. A document with plug-ins can be
/// several MB, so more would soon weigh more than the project's samples.
pub const MAX_BACKUPS: usize = 5;
/// Automatic backups kept per project (separately from the backups saving makes).
pub const MAX_AUTOSAVES: usize = 3;
/// How automatic backups are named in `backups/`: `autosave-<milliseconds>.jstc.gz`.
const AUTOSAVE_PREFIX: &str = "autosave-";

const ASSET_DIRS: [&str; 4] = ["samples", "renders", "backups", "cache"];

/// A project folder and its document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectStore {
    root: PathBuf,
    document: PathBuf,
}

impl ProjectStore {
    /// Creates a new project folder and writes the initial document.
    ///
    /// The folder may already exist, but it must not contain a `.jstc` document.
    pub fn create(root: impl Into<PathBuf>, project: &Project) -> Result<Self, ProjectError> {
        project.validate()?;

        let root = root.into();
        if root.exists()
            && let Some(existing) = find_document_in(&root)?
        {
            return Err(ProjectError::AlreadyExists(existing));
        }

        fs::create_dir_all(&root).map_err(|source| io(&root, source))?;
        for directory in ASSET_DIRS {
            let path = root.join(directory);
            fs::create_dir_all(&path).map_err(|source| io(&path, source))?;
        }

        let file_name = format!("{}.jstc", project.name.trim());
        if file_name == ".jstc" {
            return Err(ProjectError::InvalidProjectName(project.name.clone()));
        }

        let document = root.join(file_name);
        if document.exists() {
            return Err(ProjectError::AlreadyExists(document));
        }

        let store = Self { root, document };
        store.write_document(project, false)?;
        Ok(store)
    }

    /// Saves an existing project into a new folder, creating the standard asset layout.
    ///
    /// The destination folder may already exist, but it must not contain a `.jstc` document.
    pub fn save_as(root: impl Into<PathBuf>, project: &Project) -> Result<Self, ProjectError> {
        Self::create(root, project)
    }

    /// Copies the samples another project folder holds into this one (a "save as" from it),
    /// so samples the project names by relative path are found in the new folder too. Files
    /// already here are kept.
    pub fn copy_samples_from(&self, other_root: &Path) -> Result<(), ProjectError> {
        fn copy(from: &Path, to: &Path) -> Result<(), ProjectError> {
            let entries = match fs::read_dir(from) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(source) => return Err(io(from, source)),
            };
            fs::create_dir_all(to).map_err(|source| io(to, source))?;
            for entry in entries.flatten() {
                let (source, target) = (entry.path(), to.join(entry.file_name()));
                if source.is_dir() {
                    copy(&source, &target)?;
                } else if !target.exists() {
                    fs::copy(&source, &target).map_err(|error| io(&source, error))?;
                }
            }
            Ok(())
        }
        if other_root == self.root {
            return Ok(());
        }
        copy(&other_root.join("samples"), &self.root.join("samples"))
    }

    /// Opens a project folder or a `.jstc` document.
    pub fn open(path: impl AsRef<Path>) -> Result<(Self, Project), ProjectError> {
        let path = path.as_ref();
        let (root, document) = if path.is_dir() {
            let document = find_document_in(path)?
                .ok_or_else(|| ProjectError::DocumentNotFound(path.to_path_buf()))?;
            (path.to_path_buf(), document)
        } else {
            if !path.exists() {
                return Err(ProjectError::DocumentNotFound(path.to_path_buf()));
            }
            let root = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            (root, path.to_path_buf())
        };

        let store = Self { root, document };
        let project = store.load()?;
        Ok((store, project))
    }

    /// Loads the document.
    pub fn load(&self) -> Result<Project, ProjectError> {
        let json =
            fs::read_to_string(&self.document).map_err(|source| io(&self.document, source))?;
        let file = ProjectFile::from_json(&json)?;
        Ok(file.project)
    }

    /// Saves the project, backing up the previous document first.
    pub fn save(&self, project: &Project) -> Result<(), ProjectError> {
        project.validate()?;
        self.write_document(project, true)
    }

    /// Returns the project folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns the document path.
    #[must_use]
    pub fn document_path(&self) -> &Path {
        &self.document
    }

    /// Lists the backups saving made, oldest first (not the automatic ones).
    pub fn backups(&self) -> Result<Vec<PathBuf>, ProjectError> {
        Ok(self
            .backup_files()?
            .into_iter()
            .filter(|path| !is_autosave(path))
            .collect())
    }

    /// Lists the automatic backups, oldest first.
    pub fn autosaves(&self) -> Result<Vec<PathBuf>, ProjectError> {
        Ok(self
            .backup_files()?
            .into_iter()
            .filter(|path| is_autosave(path))
            .collect())
    }

    /// Writes an automatic backup of `project` (with its unsaved changes) into `backups/`,
    /// keeping the newest [`MAX_AUTOSAVES`]. The document itself is not touched.
    pub fn autosave(&self, project: &Project) -> Result<PathBuf, ProjectError> {
        self.autosave_keeping(project, MAX_AUTOSAVES)
    }

    /// [`Self::autosave`], keeping the newest `keep` automatic backups (at least one).
    pub fn autosave_keeping(
        &self,
        project: &Project,
        keep: usize,
    ) -> Result<PathBuf, ProjectError> {
        let keep = keep.max(1);
        let directory = self.root.join("backups");
        fs::create_dir_all(&directory).map_err(|source| io(&directory, source))?;
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let path = directory.join(format!(
            "{AUTOSAVE_PREFIX}{millis:013}{}",
            crate::compress::COMPRESSED
        ));
        let json = ProjectFile::new(project.clone()).to_json_pretty()?;
        crate::compress::write(&path, &json)?;
        let mut autosaves = self.autosaves()?;
        while autosaves.len() > keep {
            let oldest = autosaves.remove(0);
            fs::remove_file(&oldest).map_err(|source| io(&oldest, source))?;
        }
        Ok(path)
    }

    /// The newest automatic backup written after the document was last saved: the changes
    /// that would be lost after a crash. `None` when every change was saved.
    #[must_use]
    pub fn unsaved_autosave(&self) -> Option<(PathBuf, SystemTime)> {
        let saved = fs::metadata(&self.document)
            .and_then(|meta| meta.modified())
            .ok()?;
        let newest = self.autosaves().ok()?.pop()?;
        let written = fs::metadata(&newest)
            .and_then(|meta| meta.modified())
            .ok()?;
        (written > saved).then_some((newest, written))
    }

    /// Reads a backup (automatic or not) without changing the document.
    pub fn read_backup(&self, backup: impl AsRef<Path>) -> Result<Project, ProjectError> {
        let backup = backup.as_ref();
        if !backup.exists() {
            return Err(ProjectError::BackupNotFound(backup.to_path_buf()));
        }
        let json = crate::compress::read(backup)?;
        Ok(ProjectFile::from_json(&json)?.project)
    }

    /// Every `.jstc` in `backups/`, oldest first.
    fn backup_files(&self) -> Result<Vec<PathBuf>, ProjectError> {
        let directory = self.root.join("backups");
        if !directory.exists() {
            return Ok(Vec::new());
        }

        let mut paths = Vec::new();
        for entry in fs::read_dir(&directory).map_err(|source| io(&directory, source))? {
            let entry = entry.map_err(|source| io(&directory, source))?;
            let path = entry.path();
            if path.is_file() && crate::compress::is_backup(&path) {
                paths.push(path);
            }
        }
        paths.sort();
        Ok(paths)
    }

    /// Restores a backup over the current document, backing up the current state first.
    pub fn restore_backup(&self, backup: impl AsRef<Path>) -> Result<Project, ProjectError> {
        let backup = backup.as_ref();
        if !backup.exists() {
            return Err(ProjectError::BackupNotFound(backup.to_path_buf()));
        }

        let json = crate::compress::read(backup)?;
        let file = ProjectFile::from_json(&json)?;
        self.write_document(&file.project, true)?;
        Ok(file.project)
    }

    fn write_document(&self, project: &Project, backup_existing: bool) -> Result<(), ProjectError> {
        let file = ProjectFile::new(project.clone());
        let json = file.to_json_pretty()?;
        let temp = self.document.with_extension("jstc.tmp");

        let mut handle = File::create(&temp).map_err(|source| io(&temp, source))?;
        handle
            .write_all(json.as_bytes())
            .map_err(|source| io(&temp, source))?;
        handle.sync_all().map_err(|source| io(&temp, source))?;
        drop(handle);

        if backup_existing && self.document.exists() {
            self.backup_document()?;
        }

        fs::rename(&temp, &self.document).map_err(|source| io(&self.document, source))?;
        Ok(())
    }

    fn backup_document(&self) -> Result<(), ProjectError> {
        let directory = self.root.join("backups");
        fs::create_dir_all(&directory).map_err(|source| io(&directory, source))?;

        let stem = self
            .document
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("project");
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let backup = directory.join(format!(
            "{stem}-{millis:013}{}",
            crate::compress::COMPRESSED
        ));
        let json =
            fs::read_to_string(&self.document).map_err(|source| io(&self.document, source))?;
        crate::compress::write(&backup, &json)?;
        self.prune_backups()?;
        Ok(())
    }

    fn prune_backups(&self) -> Result<(), ProjectError> {
        let mut backups = self.backups()?;
        while backups.len() > MAX_BACKUPS {
            let oldest = backups.remove(0);
            fs::remove_file(&oldest).map_err(|source| io(&oldest, source))?;
        }
        Ok(())
    }
}

/// Whether a backup is an automatic one.
fn is_autosave(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(AUTOSAVE_PREFIX))
}

pub(crate) fn find_document_in(root: &Path) -> Result<Option<PathBuf>, ProjectError> {
    if !root.is_dir() {
        return Ok(None);
    }

    let mut documents = Vec::new();
    for entry in fs::read_dir(root).map_err(|source| io(root, source))? {
        let entry = entry.map_err(|source| io(root, source))?;
        let path = entry.path();
        if path.is_file()
            && path.extension().and_then(|extension| extension.to_str()) == Some("jstc")
        {
            documents.push(path);
        }
    }

    match documents.len() {
        0 => Ok(None),
        1 => Ok(documents.pop()),
        _ => Err(ProjectError::MultipleDocuments(root.to_path_buf())),
    }
}

fn io(path: &Path, source: std::io::Error) -> ProjectError {
    ProjectError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{SampleRate, Tempo, demo_project};
    use tempfile::tempdir;

    fn demo(name: &str) -> Project {
        demo_project(
            name,
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        )
    }

    #[test]
    fn create_writes_folder_and_document() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("Song");
        let project = demo("Song");
        let store = ProjectStore::create(&root, &project).expect("create");

        assert!(root.join("Song.jstc").is_file());
        for asset in ["samples", "renders", "backups", "cache"] {
            assert!(root.join(asset).is_dir(), "{asset} missing");
        }
        assert_eq!(store.document_path(), root.join("Song.jstc"));
        assert!(!root.join("Song.jstc.tmp").exists());
    }

    #[test]
    fn save_and_load_round_trip() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("Song");
        let project = demo("Song");
        let store = ProjectStore::create(&root, &project).expect("create");

        let mut changed = project.clone();
        changed.master.volume_db = -9.0;
        store.save(&changed).expect("save");

        let loaded = store.load().expect("load");
        assert_eq!(loaded, changed);

        let (opened_store, opened_project) = ProjectStore::open(&root).expect("open folder");
        assert_eq!(opened_store, store);
        assert_eq!(opened_project, changed);

        let (_, opened_from_file) = ProjectStore::open(root.join("Song.jstc")).expect("open file");
        assert_eq!(opened_from_file, changed);
    }

    #[test]
    fn saving_creates_backups_and_prunes_them() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("Song");
        let project = demo("Song");
        let store = ProjectStore::create(&root, &project).expect("create");

        for index in 0..(MAX_BACKUPS + 5) {
            let mut changed = project.clone();
            changed.master.volume_db = -1.0 - index as f32;
            store.save(&changed).expect("save");
        }

        let backups = store.backups().expect("backups");
        assert!(backups.len() <= MAX_BACKUPS);
        assert!(!backups.is_empty());
    }

    #[test]
    fn restore_backup_restores_previous_content() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("Song");
        let project = demo("Song");
        let store = ProjectStore::create(&root, &project).expect("create");

        let mut changed = project.clone();
        changed.master.volume_db = -12.0;
        store.save(&changed).expect("save");

        let backups = store.backups().expect("backups");
        let backup = backups.last().expect("backup");
        let restored = store.restore_backup(backup).expect("restore");
        assert_eq!(restored.master.volume_db, project.master.volume_db);
    }

    #[test]
    fn duplicate_create_is_rejected() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("Song");
        let project = demo("Song");
        ProjectStore::create(&root, &project).expect("create");
        assert!(matches!(
            ProjectStore::create(&root, &project),
            Err(ProjectError::AlreadyExists(_))
        ));
    }

    #[test]
    fn multiple_documents_are_rejected() {
        let directory = tempdir().expect("tempdir");
        fs::write(directory.path().join("A.jstc"), "{}").expect("write");
        fs::write(directory.path().join("B.jstc"), "{}").expect("write");
        assert!(matches!(
            ProjectStore::open(directory.path()),
            Err(ProjectError::MultipleDocuments(_))
        ));
    }

    #[test]
    fn missing_document_is_reported() {
        let directory = tempdir().expect("tempdir");
        assert!(matches!(
            ProjectStore::open(directory.path()),
            Err(ProjectError::DocumentNotFound(_))
        ));
    }

    #[test]
    fn invalid_project_is_not_written() {
        let directory = tempdir().expect("tempdir");
        let root = directory.path().join("Song");
        let mut project = demo("Song");
        project.name = String::new();
        assert!(matches!(
            ProjectStore::create(&root, &project),
            Err(ProjectError::Validation(_))
        ));
        assert!(!root.exists());
    }

    #[test]
    fn save_as_creates_a_new_folder() {
        let directory = tempdir().expect("tempdir");
        let project = demo("Song");
        let root = directory.path().join("Copy");
        let store = ProjectStore::save_as(&root, &project).expect("save as");
        assert_eq!(store.root(), root);
        assert_eq!(store.load().expect("load"), project);
    }

    #[test]
    fn saving_as_a_new_folder_brings_the_samples_along() {
        let directory = tempdir().expect("tempdir");
        let old = ProjectStore::create(directory.path().join("Old"), &demo("Old")).expect("create");
        fs::create_dir_all(old.root().join("samples/kit")).expect("dir");
        fs::write(old.root().join("samples/kit/kick.wav"), b"kick").expect("write");

        let mut renamed = demo("Song");
        renamed.name = "Song".to_owned();
        let new = ProjectStore::save_as(directory.path().join("elsewhere/Song"), &renamed)
            .expect("save as");
        new.copy_samples_from(old.root()).expect("copy");
        assert_eq!(
            new.document_path(),
            directory.path().join("elsewhere/Song/Song.jstc")
        );
        assert_eq!(
            fs::read(new.root().join("samples/kit/kick.wav")).expect("copied"),
            b"kick"
        );
        // Saving as again over a folder holding a project is refused.
        assert!(ProjectStore::save_as(new.root(), &renamed).is_err());
    }

    #[test]
    fn autosaves_keep_as_many_as_asked() {
        let directory = tempdir().expect("tempdir");
        let project = demo("Keep");
        let store = ProjectStore::create(directory.path().join("Keep"), &project).expect("create");
        for _ in 0..12 {
            store.autosave_keeping(&project, 10).expect("autosave");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(store.autosaves().expect("list").len(), 10);
        store.autosave_keeping(&project, 0).expect("autosave");
        assert_eq!(
            store.autosaves().expect("list").len(),
            1,
            "at least one stays"
        );
    }

    #[test]
    fn autosaves_leave_the_document_and_are_kept_apart() {
        let directory = tempdir().expect("tempdir");
        let mut project = demo("Auto");
        let store = ProjectStore::create(directory.path().join("Auto"), &project).expect("create");
        let saved = fs::read_to_string(store.document_path()).expect("document");
        assert!(store.unsaved_autosave().is_none(), "nothing unsaved yet");

        std::thread::sleep(std::time::Duration::from_millis(20));
        project.name = "Auto, edited".to_owned();
        for _ in 0..(MAX_AUTOSAVES + 3) {
            store.autosave(&project).expect("autosave");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // The document is untouched; the automatic backups are capped and not counted
        // with the saved ones.
        assert_eq!(
            fs::read_to_string(store.document_path()).expect("document"),
            saved
        );
        assert_eq!(store.autosaves().expect("autosaves").len(), MAX_AUTOSAVES);
        assert!(store.backups().expect("backups").is_empty());
        let (newest, _) = store.unsaved_autosave().expect("unsaved changes");
        assert_eq!(
            store.read_backup(&newest).expect("read").name,
            "Auto, edited"
        );

        // Saving makes them old news.
        std::thread::sleep(std::time::Duration::from_millis(20));
        store.save(&project).expect("save");
        assert!(store.unsaved_autosave().is_none());
    }
}
