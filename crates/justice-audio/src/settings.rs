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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// The audio input; off unless the user chose a device, so Justice never opens a
    /// microphone on its own. Files from before inputs existed load with it off.
    #[serde(skip_serializing_if = "InputSettings::is_off")]
    pub input: InputSettings,
}

/// Which input to record from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputSettings {
    /// The input device's id; `None` opens no input.
    pub device: Option<String>,
    /// Which of its channels to take.
    pub channels: InputChannels,
    /// Milliseconds added to where a take lands, per input device id: what the measured
    /// latency misses (positive moves takes later).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub offsets_ms: BTreeMap<String, f32>,
    /// Round trips measured by loopback, per setup: what places takes when the setup
    /// recording matches one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub measured: Vec<MeasuredRoundTrip>,
}

/// A setup's round trip measured by loopback: from the engine handing a sound to the
/// output device to the input device delivering it back, both devices' latency together
/// (the engine's own lag is counted separately).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeasuredRoundTrip {
    /// Output device id (empty: the system default).
    pub output: String,
    /// Input device id.
    pub input: String,
    /// The output's buffer, frames, and the rate, Hz.
    pub buffer_frames: u32,
    pub sample_rate: u32,
    /// The round trip, ms.
    pub ms: f32,
}

/// The recording offsets offered, in milliseconds.
pub const RECORD_OFFSET_RANGE_MS: std::ops::RangeInclusive<f32> = -200.0..=200.0;

impl InputSettings {
    /// Whether nothing about the input is set: no device chosen and no offsets.
    #[must_use]
    pub fn is_off(&self) -> bool {
        self.device.is_none() && self.offsets_ms.is_empty() && self.measured.is_empty()
    }

    /// The round trip measured for a setup, ms, if there is one.
    #[must_use]
    pub fn measured_ms(
        &self,
        output: &str,
        input: &str,
        buffer_frames: u32,
        sample_rate: u32,
    ) -> Option<f32> {
        self.measured
            .iter()
            .find(|m| {
                m.output == output
                    && m.input == input
                    && m.buffer_frames == buffer_frames
                    && m.sample_rate == sample_rate
            })
            .map(|m| m.ms)
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
    }

    /// Saves a setup's measured round trip, replacing an older one.
    pub fn set_measured(&mut self, measured: MeasuredRoundTrip) {
        self.measured.retain(|m| {
            (&m.output, &m.input, m.buffer_frames, m.sample_rate)
                != (
                    &measured.output,
                    &measured.input,
                    measured.buffer_frames,
                    measured.sample_rate,
                )
        });
        self.measured.push(measured);
    }

    /// The recording offset of device `id`, ms, within [`RECORD_OFFSET_RANGE_MS`].
    #[must_use]
    pub fn offset_ms(&self, id: &str) -> f32 {
        self.offsets_ms
            .get(id)
            .copied()
            .filter(|ms| ms.is_finite())
            .unwrap_or(0.0)
            .clamp(
                *RECORD_OFFSET_RANGE_MS.start(),
                *RECORD_OFFSET_RANGE_MS.end(),
            )
    }

    /// Sets the recording offset of device `id`; 0 forgets it.
    pub fn set_offset_ms(&mut self, id: &str, ms: f32) {
        let ms = ms.clamp(
            *RECORD_OFFSET_RANGE_MS.start(),
            *RECORD_OFFSET_RANGE_MS.end(),
        );
        if ms == 0.0 {
            self.offsets_ms.remove(id);
        } else {
            self.offsets_ms.insert(id.to_owned(), ms);
        }
    }
}

/// The channels of an input device recorded: one (mono) or a pair (stereo). Channels count
/// from 0 here and from 1 in [`InputChannels::label`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputChannels {
    /// One channel, by index.
    Mono(u16),
    /// Two neighbouring channels, by the first one's index: `Stereo(2)` takes 3 and 4.
    Stereo(u16),
}

impl Default for InputChannels {
    fn default() -> Self {
        Self::Mono(0)
    }
}

impl InputChannels {
    /// Every choice a device with `count` channels offers: each channel alone, then each
    /// pair (1/2, 3/4, …; an odd last channel has no pair).
    #[must_use]
    pub fn choices(count: u16) -> Vec<Self> {
        let mono = (0..count).map(Self::Mono);
        let stereo = (0..count / 2).map(|pair| Self::Stereo(pair * 2));
        mono.chain(stereo).collect()
    }

    /// How many channels it records: 1 or 2.
    #[must_use]
    pub const fn width(self) -> usize {
        match self {
            Self::Mono(_) => 1,
            Self::Stereo(_) => 2,
        }
    }

    /// The first channel's index.
    #[must_use]
    pub const fn first(self) -> u16 {
        match self {
            Self::Mono(first) | Self::Stereo(first) => first,
        }
    }

    /// Whether a device with `count` channels has them.
    #[must_use]
    pub fn fits(self, count: u16) -> bool {
        usize::from(self.first()) + self.width() <= usize::from(count)
    }

    /// The channels as the user counts them: "1", "3/4".
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Mono(first) => format!("{}", first + 1),
            Self::Stereo(first) => format!("{}/{}", first + 1, first + 2),
        }
    }

    /// Its samples from one interleaved frame of the device: one or two, in `out`.
    /// Returns how many were written; 0 when the frame is too short.
    #[inline]
    pub fn take(self, frame: &[f32], out: &mut [f32; 2]) -> usize {
        let first = usize::from(self.first());
        let width = self.width();
        let Some(samples) = frame.get(first..first + width) else {
            return 0;
        };
        out[..width].copy_from_slice(samples);
        width
    }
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

    #[test]
    fn a_measured_round_trip_belongs_to_its_exact_setup() {
        let mut input = InputSettings::default();
        let setup = |buffer, ms| MeasuredRoundTrip {
            output: "card".into(),
            input: "mic".into(),
            buffer_frames: buffer,
            sample_rate: 48_000,
            ms,
        };
        input.set_measured(setup(512, 44.3));
        input.set_measured(setup(256, 30.0));
        input.set_measured(setup(512, 44.1));
        assert_eq!(
            input.measured.len(),
            2,
            "a new measurement replaces the old"
        );
        assert_eq!(input.measured_ms("card", "mic", 512, 48_000), Some(44.1));
        assert_eq!(input.measured_ms("card", "mic", 1024, 48_000), None);
        assert_eq!(input.measured_ms("card", "mic", 512, 44_100), None);
        assert!(!input.is_off(), "measurements are saved");
    }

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
    fn input_is_off_by_default_and_round_trips() {
        let path = scratch("input");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        // A file from before inputs: no input.
        std::fs::write(&path, r#"{"device": "alsa:hw:1", "devices": {}}"#).expect("write");
        let old = AudioSettings::load_from(&path).expect("load");
        assert!(old.input.is_off());
        assert_eq!(AudioSettings::default().input, InputSettings::default());
        // Off is not written at all.
        old.save_to(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(!text.contains("input"), "{text}");

        for channels in [InputChannels::Mono(0), InputChannels::Stereo(2)] {
            let mut input = InputSettings {
                device: Some("pipewire:mic".to_owned()),
                channels,
                ..InputSettings::default()
            };
            input.set_offset_ms("pipewire:mic", 12.5);
            let settings = AudioSettings {
                input,
                ..old.clone()
            };
            settings.save_to(&path).expect("save");
            assert_eq!(AudioSettings::load_from(&path).expect("load"), settings);
        }
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains(r#""stereo": 2"#), "{text}");
    }

    #[test]
    fn recording_offsets_are_kept_per_device_and_in_range() {
        let mut input = InputSettings::default();
        assert_eq!(input.offset_ms("a"), 0.0);
        input.set_offset_ms("a", 7.0);
        input.set_offset_ms("b", 900.0);
        assert_eq!(input.offset_ms("a"), 7.0);
        assert_eq!(input.offset_ms("b"), 200.0);
        assert!(!input.is_off(), "an offset is kept with no device chosen");
        input.set_offset_ms("a", 0.0);
        input.set_offset_ms("b", 0.0);
        assert!(input.is_off());
    }

    #[test]
    fn channel_choices_and_pairs() {
        use InputChannels::{Mono, Stereo};
        assert_eq!(InputChannels::choices(0), []);
        assert_eq!(InputChannels::choices(1), [Mono(0)]);
        assert_eq!(InputChannels::choices(2), [Mono(0), Mono(1), Stereo(0)]);
        assert_eq!(
            InputChannels::choices(5),
            [
                Mono(0),
                Mono(1),
                Mono(2),
                Mono(3),
                Mono(4),
                Stereo(0),
                Stereo(2)
            ]
        );
        assert_eq!(Stereo(2).label(), "3/4");
        assert_eq!(Mono(0).label(), "1");
        assert!(Stereo(2).fits(4));
        assert!(!Stereo(2).fits(3));
        assert!(!Mono(1).fits(1));
        for count in 0..9 {
            assert!(InputChannels::choices(count).iter().all(|c| c.fits(count)));
        }

        let frame = [0.1, 0.2, 0.3, 0.4];
        let mut out = [0.0; 2];
        assert_eq!(Stereo(2).take(&frame, &mut out), 2);
        assert_eq!(out, [0.3, 0.4]);
        assert_eq!(Mono(1).take(&frame, &mut out), 1);
        assert_eq!(out[0], 0.2);
        assert_eq!(Stereo(4).take(&frame, &mut out), 0, "past the frame");
    }

    #[test]
    fn a_broken_file_is_an_error_not_a_panic() {
        let path = scratch("broken");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, "{ not json").expect("write");
        assert!(AudioSettings::load_from(&path).is_err());
    }
}
