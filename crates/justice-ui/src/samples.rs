//! Sample files for the browser: the WAV and FLAC files in the sample library
//! (`justice_project::sample_library`), which the installer creates.
//!
//! The scan is shallow and capped so a huge library cannot stall the window: a few levels
//! deep, a bounded number of folders read and files kept.

use std::path::{Path, PathBuf};

/// An audio file the browser lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SampleFile {
    /// File name without its extension.
    pub name: String,
    /// Extension, lower case ("wav").
    pub kind: String,
    pub path: PathBuf,
}

/// What can be loaded: other formats are left out rather than listed and refused.
const EXTENSIONS: [&str; 2] = justice_engine::SAMPLE_EXTENSIONS;
const MAX_DEPTH: usize = 3;
const MAX_FOLDERS: usize = 400;
const MAX_FILES: usize = 500;

/// The sample library, created if missing so it is there to put files in.
#[must_use]
pub(crate) fn folder() -> Option<PathBuf> {
    let folder = justice_project::sample_library()?;
    std::fs::create_dir_all(&folder).ok();
    Some(folder)
}

/// The samples in [`folder`], sorted by name.
#[must_use]
pub(crate) fn scan() -> Vec<SampleFile> {
    folder().map(|dir| scan_dir(&dir)).unwrap_or_default()
}

fn scan_dir(root: &Path) -> Vec<SampleFile> {
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0)];
    let mut folders = 0;
    while let Some((dir, depth)) = pending.pop() {
        folders += 1;
        if folders > MAX_FOLDERS || found.len() >= MAX_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let hidden = path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with('.'));
                if depth < MAX_DEPTH && !hidden {
                    pending.push((path, depth + 1));
                }
            } else if let Some(ext) = path.extension().map(|e| e.to_string_lossy().to_lowercase())
                && EXTENSIONS.contains(&ext.as_str())
                && let Some(stem) = path.file_stem()
            {
                found.push(SampleFile {
                    name: stem.to_string_lossy().into_owned(),
                    kind: ext,
                    path,
                });
                if found.len() >= MAX_FILES {
                    break;
                }
            }
        }
    }
    found.sort_by_key(|sample| sample.name.to_lowercase());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_audio_files_and_skips_the_rest() {
        let root = std::env::temp_dir().join(format!("justice-samples-{}", std::process::id()));
        let kicks = root.join("Drums").join("Kicks");
        std::fs::create_dir_all(&kicks).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(kicks.join("Kick 01.WAV"), b"").unwrap();
        std::fs::write(root.join("pad.flac"), b"").unwrap();
        std::fs::write(root.join("notes.txt"), b"").unwrap();
        std::fs::write(root.join(".hidden").join("secret.wav"), b"").unwrap();
        let found = scan_dir(&root);
        std::fs::remove_dir_all(&root).ok();
        let names: Vec<_> = found
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(names, [("Kick 01", "wav"), ("pad", "flac")]);
    }
}
