//! Small lists the user makes, kept as JSON in Justice's settings folder.

use justice_i18n::tr;
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io,
    path::{Path, PathBuf},
};

/// Where the list called `name` is kept.
pub(crate) fn path(name: &str) -> Option<PathBuf> {
    Some(justice_audio::config_dir()?.join(name))
}

/// What a file holds; the default when there is no file yet.
pub(crate) fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, tr("the file isn't valid"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

/// Changes what a file holds and returns it. The file is read again first, so what another
/// Justice saved is kept; one that can't be read is left as it is.
pub(crate) fn change<T: DeserializeOwned + Default + Serialize>(
    path: &Path,
    edit: impl FnOnce(&mut T),
) -> io::Result<T> {
    let mut value = read(path)?;
    edit(&mut value);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.new");
    std::fs::write(&temporary, serde_json::to_string_pretty(&value)?)?;
    std::fs::rename(&temporary, path)?;
    Ok(value)
}
