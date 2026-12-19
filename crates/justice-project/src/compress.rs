//! Backups are written gzip-compressed (`.jstc.gz`): a document is mostly repeated JSON and
//! plug-in state, so it shrinks several times. Plain `.jstc` backups (from older versions)
//! are still read.

use crate::ProjectError;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The extension of a compressed backup.
pub const COMPRESSED: &str = ".jstc.gz";
const PLAIN: &str = ".jstc";

fn io(path: &Path, source: std::io::Error) -> ProjectError {
    ProjectError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Whether `path` is a backup: `.jstc` or `.jstc.gz`.
#[must_use]
pub fn is_backup(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(PLAIN) || name.ends_with(COMPRESSED))
}

/// The file name without `.jstc` or `.jstc.gz`.
#[must_use]
pub fn stem(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    name.strip_suffix(COMPRESSED)
        .or_else(|| name.strip_suffix(PLAIN))
}

/// Writes `text` compressed to `path`, atomically (a temporary file renamed over it).
pub fn write(path: &Path, text: &str) -> Result<(), ProjectError> {
    let temp = PathBuf::from(format!("{}.tmp", path.display()));
    let handle = File::create(&temp).map_err(|source| io(&temp, source))?;
    let mut encoder = GzEncoder::new(handle, Compression::default());
    encoder
        .write_all(text.as_bytes())
        .map_err(|source| io(&temp, source))?;
    let handle = encoder.finish().map_err(|source| io(&temp, source))?;
    handle.sync_all().map_err(|source| io(&temp, source))?;
    drop(handle);
    fs::rename(&temp, path).map_err(|source| io(path, source))
}

/// Reads a backup, compressed or not.
pub fn read(path: &Path) -> Result<String, ProjectError> {
    let bytes = fs::read(path).map_err(|source| io(path, source))?;
    // Gzip starts with 1f 8b, whatever the name says.
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut text = String::new();
        GzDecoder::new(bytes.as_slice())
            .read_to_string(&mut text)
            .map_err(|source| io(path, source))?;
        Ok(text)
    } else {
        String::from_utf8(bytes).map_err(|error| {
            io(
                path,
                std::io::Error::new(std::io::ErrorKind::InvalidData, error),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_backups_read_back_and_shrink() {
        let dir = tempfile::tempdir().expect("temp dir");
        let text = "{\"tracks\": [".to_owned() + &"{\"name\": \"Lead\"},".repeat(2000) + "]}";
        let packed = dir.path().join("a.jstc.gz");
        write(&packed, &text).expect("write");
        assert_eq!(read(&packed).expect("read"), text);
        assert!(fs::metadata(&packed).expect("meta").len() * 4 < text.len() as u64);
        // Plain backups from older versions still read.
        let plain = dir.path().join("b.jstc");
        fs::write(&plain, &text).expect("write");
        assert_eq!(read(&plain).expect("read"), text);
        assert_eq!(stem(&packed), Some("a"));
        assert_eq!(stem(&plain), Some("b"));
        assert!(is_backup(&packed) && is_backup(&plain));
        assert!(!is_backup(&dir.path().join("c.wav")));
    }
}
