//! Keeping a project's samples with it.
//!
//! - **Saving copies linked samples in.** A sample dropped before the project had a folder
//!   is linked where it is (an absolute path). Every save copies such files into the
//!   project's `samples/` folder and points the project at the copies, so moving or renaming
//!   a sample library never breaks a saved project.
//! - **Opening finds moved samples.** A sample the project points at that is not there any
//!   more is looked for, by file name, in the folders linked in the browser, the sample
//!   library and the project's own `samples/`; where its folder's name matches too, that
//!   copy wins. Found ones are pointed at in one undo step, and a notice says what was found
//!   and what is still missing.

use crate::app::Workspace;
use gpui::Context;
use justice_core::{Coalesce, Edit, Project};
use justice_i18n::{msg, tr_format, tr_plural};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;

/// Copies a file into `folder` and returns the path a project stores for it
/// (`samples/<name>`); a file of the same name and size already there is reused, others get
/// a number ("Kick 2.wav").
pub(crate) fn copy_into(source: &Path, root: &Path) -> std::io::Result<String> {
    let folder = root.join("samples");
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| std::io::Error::other("no file name"))?;
    let stem = source
        .file_stem()
        .map_or_else(|| name.clone(), |stem| stem.to_string_lossy().into_owned());
    let extension = source
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let size = std::fs::metadata(source)?.len();
    for candidate in
        std::iter::once(name.clone()).chain((2..100).map(|n| format!("{stem} {n}{extension}")))
    {
        let target = folder.join(&candidate);
        match std::fs::metadata(&target) {
            Ok(meta) if meta.len() == size => return Ok(format!("samples/{candidate}")),
            Ok(_) => continue,
            Err(_) => {
                std::fs::create_dir_all(&folder)?;
                std::fs::copy(source, &target)?;
                return Ok(format!("samples/{candidate}"));
            }
        }
    }
    Err(std::io::Error::other("too many files of that name"))
}

/// Copies every linked (absolute) sample of `project` that exists into the project folder
/// at `root`, and points the project at the copies. Returns old path → new path.
pub(crate) fn collect_into(project: &mut Project, root: &Path) -> HashMap<String, String> {
    let mut renamed = HashMap::new();
    for source in project.sample_sources() {
        let path = Path::new(&source);
        if path.is_absolute()
            && path.is_file()
            && let Ok(stored) = copy_into(path, root)
        {
            renamed.insert(source, stored);
        }
    }
    if !renamed.is_empty() {
        project.rename_samples(|source| renamed.get(source).cloned());
    }
    renamed
}

impl Workspace {
    /// Looks for the project's samples that are not where it says, and points it at the
    /// copies found (one undo step, so the project counts as changed and the next save
    /// copies them in).
    pub(crate) fn find_moved_samples(&mut self, cx: &mut Context<'_, Self>) {
        let missing: Vec<(String, PathBuf)> = self
            .project
            .sample_sources()
            .into_iter()
            .map(|source| {
                let path = self.resolve_sample(&source);
                (source, path)
            })
            .filter(|(_, path)| !path.is_file())
            .collect();
        if missing.is_empty() {
            return;
        }
        let mut roots: Vec<PathBuf> = self.browser_settings.folders.clone();
        roots.extend(justice_project::sample_library());
        if let Some(store) = &self.store {
            roots.push(store.root().join("samples"));
        }
        let (found, still_missing) = justice_project::repair::find_samples(&missing, &roots);
        if !found.is_empty() {
            let mut after = (*self.project).clone();
            after.rename_samples(|source| found.get(source).cloned());
            let before = self.project.tracks.clone();
            self.commit(
                Edit::SetTracks {
                    label: msg("Find Moved Samples"),
                    before,
                    after: after.tracks,
                },
                Coalesce::No,
                cx,
            );
        }
        let mut message = String::new();
        if !found.is_empty() {
            message = tr_plural!(
                "Found {n} moved sample in your folders; save to keep it with the project.",
                "Found {n} moved samples in your folders; save to keep them with the project.",
                found.len()
            );
        }
        if !still_missing.is_empty() {
            let shown: Vec<&str> = still_missing.iter().take(3).map(String::as_str).collect();
            let more = still_missing.len().saturating_sub(shown.len());
            let mut names = shown.join(", ");
            if more > 0 {
                names = tr_format!("{names} and {more} more", names = names, more = more);
            }
            if !message.is_empty() {
                message.push(' ');
            }
            message.push_str(&tr_plural!(
                "{n} sample is missing: {names}",
                "{n} samples are missing: {names}",
                still_missing.len(),
                names = names
            ));
        }
        self.notify_device(message, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_sample_is_found_by_name_and_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let kit = dir.path().join("Kit/Claps");
        let other = dir.path().join("Other/Claps");
        let third = dir.path().join("Loose");
        for folder in [&kit, &other, &third] {
            std::fs::create_dir_all(folder).expect("dir");
        }
        std::fs::write(kit.join("Clap.wav"), b"kit clap").expect("write");
        std::fs::write(other.join("Clap.wav"), b"another clap!").expect("write");
        std::fs::write(third.join("Snare.wav"), b"snare").expect("write");
        let index = justice_project::repair::index_files(&[dir.path().to_path_buf()], 1_000);
        // Its folder was renamed ("Kit @label" → "Kit"), but "Claps" still matches both:
        // two different files tie, so no guess.
        let missing = Path::new("/gone/Kit @label/Claps/Clap.wav");
        assert_eq!(
            justice_project::repair::best_match(missing, &index["clap.wav"]),
            None
        );
        // One more folder in common picks one.
        let missing = Path::new("/gone/Kit/Claps/Clap.wav");
        assert_eq!(
            justice_project::repair::best_match(missing, &index["clap.wav"]),
            Some(kit.join("Clap.wav"))
        );
        // A single file of that name is taken wherever it is.
        let missing = Path::new("/gone/Snares/Snare.wav");
        assert_eq!(
            justice_project::repair::best_match(missing, &index["snare.wav"]),
            Some(third.join("Snare.wav"))
        );
    }

    #[test]
    fn saving_copies_linked_samples_into_the_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        let library = dir.path().join("Library");
        std::fs::create_dir_all(&library).expect("dir");
        std::fs::write(library.join("Kick.wav"), b"kick").expect("write");
        let root = dir.path().join("Song");
        let mut project = justice_core::demo_project(
            "Song",
            justice_core::SampleRate::new(48_000).expect("rate"),
            justice_core::Tempo::new(120.0).expect("tempo"),
        );
        let linked = library.join("Kick.wav").display().to_string();
        let track = Arc::make_mut(&mut project.tracks[0]);
        track.instrument = Some(justice_core::Instrument::Sampler(
            justice_core::SamplerSettings::new(linked.clone()),
        ));
        let renamed = collect_into(&mut project, &root);
        assert_eq!(renamed[&linked], "samples/Kick.wav");
        assert_eq!(
            std::fs::read(root.join("samples/Kick.wav")).expect("copied"),
            b"kick"
        );
        assert_eq!(project.sample_sources(), ["samples/Kick.wav"]);
    }
}
