//! Audio files for drum pads (and, later, the sampler): decoded once, off the audio thread,
//! to mono at the engine's rate, and shared by reference.

use justice_core::{Instrument, MAX_DRUM_PADS};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The longest sample loaded; longer files are cut. Drum pads play one-shots.
pub const MAX_SAMPLE_SECONDS: u32 = 60;

/// File extensions that can be loaded.
pub const SAMPLE_EXTENSIONS: [&str; 2] = ["wav", "flac"];

/// A decoded sample: mono frames at the engine's rate.
pub struct SampleBuffer {
    /// Mono samples.
    pub frames: Vec<f32>,
}

impl fmt::Debug for SampleBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SampleBuffer({} frames)", self.frames.len())
    }
}

/// Why a sample could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum SampleError {
    /// The file could not be read.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// Not a WAV or FLAC file.
    #[error("only WAV and FLAC files can be loaded")]
    Unsupported,
    /// The file is damaged or in a variant the decoder does not read.
    #[error("cannot decode: {0}")]
    Decode(String),
}

/// Decodes an audio file to mono at `rate`, cut at [`MAX_SAMPLE_SECONDS`].
///
/// # Errors
///
/// Returns an error if the file cannot be read or decoded.
pub fn load_sample(path: &Path, rate: u32) -> Result<SampleBuffer, SampleError> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let (source_rate, mono) = match extension.as_deref() {
        Some("wav") => decode_wav(path)?,
        Some("flac") => decode_flac(path)?,
        _ => return Err(SampleError::Unsupported),
    };
    Ok(SampleBuffer {
        frames: resample(&mono, source_rate, rate),
    })
}

fn decode_wav(path: &Path) -> Result<(u32, Vec<f32>), SampleError> {
    let decode = |error: hound::Error| SampleError::Decode(error.to_string());
    let mut reader = hound::WavReader::open(path).map_err(decode)?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels.max(1));
    let limit = spec.sample_rate as usize * MAX_SAMPLE_SECONDS as usize * channels;
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .take(limit)
            .collect::<Result<_, _>>()
            .map_err(decode)?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1_i64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            reader
                .samples::<i32>()
                .take(limit)
                .map(|sample| sample.map(|value| value as f32 * scale))
                .collect::<Result<_, _>>()
                .map_err(decode)?
        }
    };
    Ok((spec.sample_rate, downmix(&interleaved, channels)))
}

fn decode_flac(path: &Path) -> Result<(u32, Vec<f32>), SampleError> {
    let decode = |error: claxon::Error| SampleError::Decode(error.to_string());
    let mut reader = claxon::FlacReader::open(path).map_err(decode)?;
    let info = reader.streaminfo();
    let channels = info.channels.max(1) as usize;
    let limit = info.sample_rate as usize * MAX_SAMPLE_SECONDS as usize * channels;
    let scale = 1.0 / (1_i64 << (info.bits_per_sample.clamp(1, 32) - 1)) as f32;
    let interleaved: Vec<f32> = reader
        .samples()
        .take(limit)
        .map(|sample| sample.map(|value| value as f32 * scale))
        .collect::<Result<_, _>>()
        .map_err(decode)?;
    Ok((info.sample_rate, downmix(&interleaved, channels)))
}

fn downmix(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels == 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Linear-interpolation resampling: enough for one-shots, done once at load.
fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 {
        return input.to_vec();
    }
    let step = f64::from(from) / f64::from(to);
    let length = (input.len() as f64 / step).floor() as usize;
    (0..length)
        .map(|index| {
            let position = index as f64 * step;
            let base = position.floor() as usize;
            let fraction = (position - base as f64) as f32;
            let a = input[base.min(input.len() - 1)];
            let b = input[(base + 1).min(input.len() - 1)];
            a + (b - a) * fraction
        })
        .collect()
}

/// Samples loaded so far, by path, at one rate. Holding them here also means the audio
/// thread never frees one: it only drops a reference.
pub struct SampleCache {
    rate: u32,
    /// Where relative sample paths start: the project folder.
    base: Option<PathBuf>,
    loaded: HashMap<PathBuf, Option<Arc<SampleBuffer>>>,
}

impl SampleCache {
    /// An empty cache for the engine's rate.
    #[must_use]
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            base: None,
            loaded: HashMap::new(),
        }
    }

    /// Sets the folder relative sample paths are read from.
    pub fn set_base(&mut self, base: Option<PathBuf>) {
        self.base = base;
    }

    /// Resolves a sample path as a project stores it.
    #[must_use]
    pub fn resolve(&self, sample: &str) -> PathBuf {
        let path = Path::new(sample);
        match &self.base {
            Some(base) if path.is_relative() => base.join(path),
            _ => path.to_path_buf(),
        }
    }

    /// The sample at a path, loading it the first time. A file that cannot be loaded is
    /// remembered as missing (the pad plays its built-in sound) until [`Self::forget`].
    pub fn get(&mut self, sample: &str) -> Option<Arc<SampleBuffer>> {
        let path = self.resolve(sample);
        let rate = self.rate;
        self.loaded
            .entry(path)
            .or_insert_with_key(|path| load_sample(path, rate).ok().map(Arc::new))
            .clone()
    }

    /// Drops what is known about a path, so the next [`Self::get`] reads it again.
    pub fn forget(&mut self, sample: &str) {
        let path = self.resolve(sample);
        self.loaded.remove(&path);
    }

    /// The samples an instrument's pads play, by pad.
    pub fn for_instrument(&mut self, instrument: &Instrument) -> Vec<Option<Arc<SampleBuffer>>> {
        match instrument {
            Instrument::Drums(drums) => drums
                .pads
                .iter()
                .take(MAX_DRUM_PADS)
                .map(|pad| pad.sample.as_deref().and_then(|sample| self.get(sample)))
                .collect(),
            Instrument::Sampler(sampler) => vec![self.get(&sampler.sample)],
            Instrument::Subtractive(_) | Instrument::Piano(_) | Instrument::Plugin(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_wav(path: &Path, rate: u32, channels: u16, frames: &[i16]) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for sample in frames {
            writer.write_sample(*sample).unwrap();
        }
        writer.finalize().unwrap();
    }

    #[test]
    fn stereo_wav_is_mixed_to_mono_and_resampled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hit.wav");
        // 24 kHz stereo: left full scale, right silent, 100 frames.
        let frames: Vec<i16> = (0..100).flat_map(|_| [i16::MAX, 0]).collect();
        write_wav(&path, 24_000, 2, &frames);
        let buffer = load_sample(&path, 48_000).unwrap();
        assert_eq!(buffer.frames.len(), 200);
        assert!(buffer.frames.iter().all(|s| (s - 0.5).abs() < 0.01));
    }

    #[test]
    fn a_missing_file_is_remembered_as_missing() {
        let mut cache = SampleCache::new(48_000);
        assert!(cache.get("/nowhere/kick.wav").is_none());
        assert!(matches!(
            load_sample(Path::new("x.mp3"), 48_000),
            Err(SampleError::Unsupported)
        ));
    }
}
