//! Sample files: the audio files in the sample library and linked folders, for searching
//! them all at once (the browser's folder tree reads folders as they open, `places`).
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
const EXTENSIONS: [&str; 8] = justice_engine::SAMPLE_EXTENSIONS;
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

/// The samples in all the places, for search: each place scanned within the caps, sorted
/// by name.
#[must_use]
pub(crate) fn scan(places: &[crate::places::Place]) -> Vec<SampleFile> {
    let mut found: Vec<SampleFile> = places
        .iter()
        .flat_map(|place| scan_dir(&place.path))
        .collect();
    found.sort_by_key(|sample| sample.name.to_lowercase());
    found
}

/// The browser's entry for a MIDI file: it drags and double-clicks into the song like a
/// sample, and has no sound of its own.
#[must_use]
pub(crate) fn midi_entry(path: &Path) -> Option<SampleFile> {
    if !crate::midi_files::is_midi(path) {
        return None;
    }
    Some(SampleFile {
        name: path.file_stem()?.to_string_lossy().into_owned(),
        kind: path.extension()?.to_string_lossy().to_lowercase(),
        path: path.to_path_buf(),
    })
}

/// The sample a path is, if it is an audio file Justice reads.
#[must_use]
pub(crate) fn sample_file(path: &Path) -> Option<SampleFile> {
    let kind = path.extension()?.to_string_lossy().to_lowercase();
    if !EXTENSIONS.contains(&kind.as_str()) {
        return None;
    }
    Some(SampleFile {
        name: path.file_stem()?.to_string_lossy().into_owned(),
        kind,
        path: path.to_path_buf(),
    })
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
            } else if let Some(sample) = sample_file(&path).or_else(|| midi_entry(&path)) {
                found.push(sample);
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
        std::fs::write(root.join("Riff.mid"), b"").unwrap();
        std::fs::write(root.join(".hidden").join("secret.wav"), b"").unwrap();
        let found = scan_dir(&root);
        std::fs::remove_dir_all(&root).ok();
        let names: Vec<_> = found
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            names,
            [("Kick 01", "wav"), ("pad", "flac"), ("Riff", "mid")]
        );
    }
}
