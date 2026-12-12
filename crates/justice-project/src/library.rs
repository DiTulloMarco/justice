//! The sample library: one folder for every sample Justice lists, created by the installer.
//!
//! It is `<music folder>/Justice/Samples`, where the music folder is the desktop's
//! (`XDG_MUSIC_DIR` from `~/.config/user-dirs.dirs`) or `~/Music`. `JUSTICE_SAMPLES`
//! overrides the whole path.

use std::path::{Path, PathBuf};

/// The sample library folder, whether or not it exists yet. `None` without a home folder.
#[must_use]
pub fn sample_library() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("JUSTICE_SAMPLES") {
        return Some(PathBuf::from(dir));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let config =
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let music = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|dirs| music_dir(&dirs, &home))
        .unwrap_or_else(|| home.join("Music"));
    Some(music.join("Justice").join("Samples"))
}

/// Where new projects are saved by default: `Projects` beside the sample library
/// (`<music folder>/Justice/Projects`).
#[must_use]
pub fn projects_folder() -> Option<PathBuf> {
    let library = sample_library()?;
    Some(library.parent().unwrap_or(&library).join("Projects"))
}

/// `XDG_MUSIC_DIR` from a `user-dirs.dirs` file: `"$HOME/Music"` style, quoted.
fn music_dir(dirs: &str, home: &Path) -> Option<PathBuf> {
    let line = dirs
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("XDG_MUSIC_DIR="))?;
    let value = line["XDG_MUSIC_DIR=".len()..].trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // A music dir set to the home folder itself means "none" to xdg-user-dirs.
    (path != home && path.is_absolute()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_music_folder_from_user_dirs() {
        let home = Path::new("/home/me");
        let dirs = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_MUSIC_DIR=\"$HOME/Musica\"\n";
        assert_eq!(music_dir(dirs, home), Some(home.join("Musica")));
        assert_eq!(music_dir("XDG_MUSIC_DIR=\"$HOME/\"", home), None);
        assert_eq!(
            music_dir("XDG_MUSIC_DIR=\"/data/music\"", home),
            Some(PathBuf::from("/data/music"))
        );
    }
}
