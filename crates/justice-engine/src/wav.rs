//! 24-bit WAV export.

use crate::error::EngineError;
use crate::render::RenderedAudio;
use hound::{SampleFormat, WavSpec, WavWriter};
use std::path::Path;

/// Writes interleaved stereo audio as a 24-bit PCM WAV file.
/// Writes mono audio as a 24-bit WAV file.
///
/// # Errors
///
/// Returns an error if the file cannot be written.
pub fn write_mono_wav(
    path: impl AsRef<Path>,
    sample_rate: u32,
    samples: &[f32],
) -> Result<(), EngineError> {
    if sample_rate == 0 {
        return Err(EngineError::InvalidWavSampleRate(sample_rate));
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
        writer.write_sample(value)?;
    }
    writer.finalize()?;
    Ok(())
}

pub fn write_wav(path: impl AsRef<Path>, audio: &RenderedAudio) -> Result<(), EngineError> {
    let sample_rate = audio.stats.sample_rate;
    if sample_rate == 0 {
        return Err(EngineError::InvalidWavSampleRate(sample_rate));
    }

    let spec = WavSpec {
        channels: 2,
        sample_rate,
        bits_per_sample: 24,
        sample_format: SampleFormat::Int,
    };

    let mut writer = WavWriter::create(path, spec)?;
    for sample in &audio.samples {
        let value = (sample.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
        writer.write_sample(value)?;
    }
    writer.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{SampleRate, Tempo, demo_project};
    use tempfile::tempdir;

    #[test]
    fn writes_a_valid_24_bit_stereo_wav() {
        let project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        );
        let audio = crate::offline::render_offline_frames(&project, 24_000).expect("render");
        let directory = tempdir().expect("tempdir");
        let path = directory.path().join("out.wav");

        write_wav(&path, &audio).expect("write wav");

        let reader = hound::WavReader::open(&path).expect("open wav");
        let spec = reader.spec();
        assert_eq!(spec.channels, 2);
        assert_eq!(spec.sample_rate, 48_000);
        assert_eq!(spec.bits_per_sample, 24);
        assert_eq!(spec.sample_format, SampleFormat::Int);

        let samples: Vec<i32> = reader
            .into_samples::<i32>()
            .collect::<Result<_, _>>()
            .expect("read samples");
        assert_eq!(samples.len(), audio.samples.len());
    }

    #[test]
    fn rejects_zero_sample_rate() {
        let audio = RenderedAudio {
            samples: Vec::new(),
            stats: crate::render::RenderStats::default(),
        };
        let directory = tempdir().expect("tempdir");
        let error = write_wav(directory.path().join("out.wav"), &audio).expect_err("must fail");
        assert!(matches!(error, EngineError::InvalidWavSampleRate(0)));
    }
}
