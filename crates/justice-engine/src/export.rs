//! Writing rendered audio to files: WAV (24-bit or 32-bit float), FLAC and MP3.
//!
//! WAV and FLAC are written here. MP3 is encoded by an MP3 encoder installed on the system
//! (`lame`, else `ffmpeg`), run as its own program on a 24-bit WAV: the encoders that could
//! be linked in are LGPL, which the permissive licence rules out.

use crate::error::EngineError;
use crate::render::{RenderStats, RenderedAudio};
use justice_dsp::loudness::Loudness;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A file format to export to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    /// 24-bit PCM WAV.
    #[default]
    Wav24,
    /// 32-bit float WAV: nothing over full scale is lost.
    WavFloat,
    /// 24-bit FLAC: lossless, about half the size.
    Flac,
    /// 320 kbit/s MP3, through the system's encoder.
    Mp3,
}

impl ExportFormat {
    /// Every format, in menu order.
    pub const ALL: [Self; 4] = [Self::Wav24, Self::WavFloat, Self::Flac, Self::Mp3];

    /// The file extension.
    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav24 | Self::WavFloat => "wav",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    /// Its name.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Wav24 => "WAV",
            Self::WavFloat => "WAV float",
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
        }
    }

    /// What it is, in a few words.
    #[must_use]
    pub fn detail(self) -> &'static str {
        match self {
            Self::Wav24 => "24-bit",
            Self::WavFloat => "32-bit float",
            Self::Flac => "24-bit lossless",
            Self::Mp3 => "320 kbit/s",
        }
    }

    /// The format named on a command line: `wav`, `wav32`, `flac` or `mp3`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "wav" | "wav24" => Some(Self::Wav24),
            "wav32" | "float" | "wavfloat" => Some(Self::WavFloat),
            "flac" => Some(Self::Flac),
            "mp3" => Some(Self::Mp3),
            _ => None,
        }
    }

    /// Whether it can be written here: MP3 needs an encoder on the system.
    #[must_use]
    pub fn available(self) -> bool {
        self != Self::Mp3 || mp3_encoder().is_some()
    }
}

/// The program that encodes MP3, if one is installed: `lame`, else `ffmpeg`.
#[must_use]
pub fn mp3_encoder() -> Option<PathBuf> {
    ["lame", "ffmpeg"].into_iter().find_map(find_program)
}

fn find_program(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
    })
}

/// Writes `audio` to `path` in `format`.
///
/// # Errors
///
/// When the file cannot be written, or (MP3) no encoder is installed or it fails.
pub fn write_audio(
    path: impl AsRef<Path>,
    audio: &RenderedAudio,
    format: ExportFormat,
) -> Result<(), EngineError> {
    let path = path.as_ref();
    match format {
        ExportFormat::Wav24 => crate::wav::write_wav(path, audio),
        ExportFormat::WavFloat => write_float_wav(path, audio),
        ExportFormat::Flac => write_flac(path, audio),
        ExportFormat::Mp3 => write_mp3(path, audio),
    }
}

fn write_float_wav(path: &Path, audio: &RenderedAudio) -> Result<(), EngineError> {
    let sample_rate = audio.stats.sample_rate;
    if sample_rate == 0 {
        return Err(EngineError::InvalidWavSampleRate(sample_rate));
    }
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for sample in &audio.samples {
        writer.write_sample(*sample)?;
    }
    writer.finalize()?;
    Ok(())
}

fn to_24_bit(sample: f32) -> i32 {
    (sample.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32
}

fn write_flac(path: &Path, audio: &RenderedAudio) -> Result<(), EngineError> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    let sample_rate = audio.stats.sample_rate;
    if sample_rate == 0 {
        return Err(EngineError::InvalidWavSampleRate(sample_rate));
    }
    let samples: Vec<i32> = audio.samples.iter().map(|s| to_24_bit(*s)).collect();
    let failed = |what: String| EngineError::Export(format!("FLAC: {what}"));
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, error)| failed(format!("{error:?}")))?;
    let source = flacenc::source::MemSource::from_samples(&samples, 2, 24, sample_rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|error| failed(format!("{error:?}")))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|error| failed(format!("{error:?}")))?;
    std::fs::write(path, sink.as_slice())
        .map_err(|error| EngineError::Export(format!("{}: {error}", path.display())))
}

fn write_mp3(path: &Path, audio: &RenderedAudio) -> Result<(), EngineError> {
    let encoder = mp3_encoder().ok_or_else(|| {
        EngineError::Export("MP3 needs lame or ffmpeg installed (sudo pacman -S lame)".into())
    })?;
    let temporary = path.with_extension("encoding.wav");
    crate::wav::write_wav(&temporary, audio)?;
    let lame = encoder.file_name().is_some_and(|name| name == "lame");
    let mut command = Command::new(&encoder);
    if lame {
        command
            .args(["--quiet", "-b", "320", "-q", "2"])
            .arg(&temporary)
            .arg(path);
    } else {
        command
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&temporary)
            .args(["-codec:a", "libmp3lame", "-b:a", "320k"])
            .arg(path);
    }
    let output = command.output();
    let _ = std::fs::remove_file(&temporary);
    let output = output.map_err(|error| {
        EngineError::Export(format!("could not run {}: {error}", encoder.display()))
    })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(EngineError::Export(format!(
            "{} failed: {}",
            encoder.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

impl RenderedAudio {
    /// The frames from `from` to `to` (clamped), with their statistics measured again.
    #[must_use]
    pub fn frames(&self, from: u64, to: u64) -> Self {
        let total = self.samples.len() as u64 / 2;
        let (from, to) = (from.min(total), to.min(total).max(from.min(total)));
        let samples = self.samples[from as usize * 2..to as usize * 2].to_vec();
        Self::measured(samples, self.stats.sample_rate)
    }

    /// Interleaved stereo `samples` with their statistics.
    #[must_use]
    pub fn measured(samples: Vec<f32>, sample_rate: u32) -> Self {
        let mut loudness = Loudness::new(sample_rate as f32);
        let (mut peak, mut sum, mut clipped) = (0.0_f32, 0.0_f64, 0u64);
        for pair in samples.chunks_exact(2) {
            let (l, r) = (pair[0], pair[1]);
            peak = peak.max(l.abs()).max(r.abs());
            clipped += u64::from(l.abs() > 1.0) + u64::from(r.abs() > 1.0);
            sum += f64::from(l) * f64::from(l) + f64::from(r) * f64::from(r);
            loudness.process(l, r);
        }
        let frames = samples.len() as u64 / 2;
        let reading = loudness.reading();
        Self {
            samples,
            stats: RenderStats {
                frames,
                sample_rate,
                seconds: frames as f64 / f64::from(sample_rate.max(1)),
                peak,
                rms: if frames > 0 {
                    (sum / (frames as f64 * 2.0)).sqrt() as f32
                } else {
                    0.0
                },
                nan_samples: 0,
                clipped_samples: clipped,
                loudness: reading.integrated,
                true_peak_db: reading.true_peak_db,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone() -> RenderedAudio {
        let samples = (0..48_000)
            .flat_map(|i| {
                let v = (i as f32 * 0.05).sin() * 0.5;
                [v, -v]
            })
            .collect();
        RenderedAudio::measured(samples, 48_000)
    }

    #[test]
    fn float_wav_keeps_the_samples_exactly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("out.wav");
        let audio = tone();
        write_audio(&path, &audio, ExportFormat::WavFloat).expect("write");
        let mut reader = hound::WavReader::open(&path).expect("open");
        assert_eq!(reader.spec().sample_format, hound::SampleFormat::Float);
        let read: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(read, audio.samples);
    }

    #[test]
    fn flac_decodes_back_to_the_24_bit_samples() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("out.flac");
        let audio = tone();
        write_audio(&path, &audio, ExportFormat::Flac).expect("write");
        let mut reader = claxon::FlacReader::open(&path).expect("open");
        assert_eq!(reader.streaminfo().bits_per_sample, 24);
        assert_eq!(reader.streaminfo().channels, 2);
        let read: Vec<i32> = reader.samples().map(Result::unwrap).collect();
        let wanted: Vec<i32> = audio.samples.iter().map(|s| to_24_bit(*s)).collect();
        assert_eq!(read, wanted);
    }

    #[test]
    fn a_range_is_measured_again() {
        let audio = tone();
        let half = audio.frames(0, 24_000);
        assert_eq!(half.stats.frames, 24_000);
        assert_eq!(half.samples.len(), 48_000);
        assert!(half.stats.peak > 0.49);
    }

    #[test]
    fn formats_parse_from_their_names() {
        assert_eq!(ExportFormat::parse("FLAC"), Some(ExportFormat::Flac));
        assert_eq!(ExportFormat::parse("wav32"), Some(ExportFormat::WavFloat));
        assert_eq!(ExportFormat::parse("ogg"), None);
    }
}
