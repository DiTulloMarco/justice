//! Audio preferences: which output device to use, and its sample rate and buffer size.
//!
//! Stored per machine, not per project, in `$XDG_CONFIG_HOME/justice/audio.json` (or
//! `~/.config/justice/audio.json`; `JUSTICE_CONFIG_DIR` overrides the folder). Rate and buffer
//! are remembered per device, so switching from headphones to an interface and back restores
//! each one's own setup.

use crate::config::{LatencyPreset, MAX_BUFFER_FRAMES, MIN_BUFFER_FRAMES};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// Buffer sizes offered in the settings, in frames.
pub const BUFFER_CHOICES: [u32; 6] = [64, 128, 256, 512, 1_024, 2_048];

/// The audio preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// The chosen output device's id; `None` follows the system default.
    pub device: Option<String>,
    /// Settings remembered per device id.
    pub devices: BTreeMap<String, DeviceSettings>,
    /// Each device's name as last seen, by id: what to call a chosen device while it is
    /// unplugged, when only its id is known.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
}

/// What is remembered for one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSettings {
    /// Buffer size in frames.
    pub buffer_frames: u32,
    /// Sample rate in hertz; `None` uses the project's rate when the device supports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            buffer_frames: LatencyPreset::Balanced.buffer_frames(),
            sample_rate: None,
        }
    }
}

impl AudioSettings {
    /// A device's name as last seen, or its id when it has never been seen.
    #[must_use]
    pub fn name_of<'a>(&'a self, id: &'a str) -> &'a str {
        self.names.get(id).map_or(id, String::as_str)
    }

    /// Remembers a device's name; returns whether it changed.
    pub fn remember_name(&mut self, id: &str, name: &str) -> bool {
        if self.names.get(id).is_some_and(|known| known == name) {
            return false;
        }
        self.names.insert(id.to_owned(), name.to_owned());
        true
    }

    /// Where the settings live.
    #[must_use]
    pub fn path() -> Option<PathBuf> {
        Some(config_dir()?.join("audio.json"))
    }

    /// Loads the settings. A missing file gives the defaults; so does an unreadable one, since
    /// a broken preference must never keep the app from making sound.
    #[must_use]
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| Self::load_from(&path).ok())
            .unwrap_or_default()
    }

    /// Loads the settings from a file.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or parsed.
    pub fn load_from(path: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        serde_json::from_str(&text)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// Saves the settings where [`AudioSettings::path`] says.
    ///
    /// # Errors
    ///
    /// Returns an error if there is no config folder or the file cannot be written.
    pub fn save(&self) -> io::Result<()> {
        let path = Self::path()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no config folder"))?;
        self.save_to(&path)
    }

    /// Saves the settings to a file, atomically: a crash leaves the old file or the new one.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, text + "\n")?;
        std::fs::rename(&temporary, path)
    }

    /// What is remembered for a device, or the defaults. The buffer is kept in range.
    #[must_use]
    pub fn for_device(&self, id: &str) -> DeviceSettings {
        let mut settings = self.devices.get(id).copied().unwrap_or_default();
        settings.buffer_frames = settings
            .buffer_frames
            .clamp(MIN_BUFFER_FRAMES, MAX_BUFFER_FRAMES);
        settings
    }

    /// Changes what is remembered for a device.
    pub fn update_device(&mut self, id: &str, change: impl FnOnce(&mut DeviceSettings)) {
        let mut settings = self.for_device(id);
        change(&mut settings);
        self.devices.insert(id.to_owned(), settings);
    }
}

/// Justice's settings folder: `$JUSTICE_CONFIG_DIR`, else `$XDG_CONFIG_HOME/justice`, else
/// `~/.config/justice`. `None` without a home folder.
#[must_use]
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("JUSTICE_CONFIG_DIR") {
        Some(PathBuf::from(dir))
    } else if let Some(config) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(PathBuf::from(config).join("justice"))
    } else {
        Some(
            PathBuf::from(std::env::var_os("HOME")?)
                .join(".config")
                .join("justice"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "justice-audio-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("audio.json")
    }

    #[test]
    fn settings_round_trip_per_device() {
        let path = scratch("round-trip");
        let mut settings = AudioSettings {
            device: Some("alsa:hw:1".to_owned()),
            ..AudioSettings::default()
        };
        settings.update_device("alsa:hw:1", |device| {
            device.buffer_frames = 128;
            device.sample_rate = Some(96_000);
        });
        settings.update_device("alsa:default", |device| device.buffer_frames = 1_024);
        settings.save_to(&path).expect("save");
        let loaded = AudioSettings::load_from(&path).expect("load");
        assert_eq!(loaded, settings);
        assert_eq!(loaded.for_device("alsa:hw:1").buffer_frames, 128);
        assert_eq!(loaded.for_device("alsa:default").sample_rate, None);
        assert_eq!(
            loaded.for_device("unknown"),
            DeviceSettings::default(),
            "a new device starts from the balanced preset"
        );
    }

    #[test]
    fn missing_fields_and_bad_buffers_fall_back() {
        let path = scratch("partial");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, r#"{"devices": {"x": {"buffer_frames": 1}}}"#).expect("write");
        let loaded = AudioSettings::load_from(&path).expect("load");
        assert_eq!(loaded.device, None);
        assert_eq!(loaded.for_device("x").buffer_frames, MIN_BUFFER_FRAMES);
    }

    #[test]
    fn a_broken_file_is_an_error_not_a_panic() {
        let path = scratch("broken");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, "{ not json").expect("write");
        assert!(AudioSettings::load_from(&path).is_err());
    }
}
