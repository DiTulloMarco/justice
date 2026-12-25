//! Writing rendered audio to files: WAV (24-bit or 32-bit float), FLAC and MP3.
//!
//! WAV and FLAC are written here. MP3 is encoded by an MP3 encoder installed on the system
//! (`lame`, else `ffmpeg`), run as its own program on a 24-bit WAV: the encoders that could
//! be linked in are LGPL, which the permissive licence rules out.

use crate::error::EngineError;
use crate::render::{RenderStats, RenderedAudio};
use justice_dsp::loudness::Loudness;
use justice_i18n::{msg, tr, tr_format};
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
            Self::WavFloat => msg("WAV float"),
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
        }
    }

    /// What it is, in a few words.
    #[must_use]
    pub fn detail(self) -> &'static str {
        match self {
            Self::Wav24 => msg("24-bit"),
            Self::WavFloat => msg("32-bit float"),
            Self::Flac => msg("24-bit lossless"),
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

/// About how many bytes of memory rendering `frames` frames and writing them as `format`
/// takes at its peak, on the generous side. The whole song is held at once; FLAC also keeps
/// the encoded file and decodes it again to compare (measured: 38 bytes a frame).
#[must_use]
pub fn export_memory(frames: u64, format: ExportFormat) -> u64 {
    /// Samples, plug-ins and everything else that does not grow with the length.
    const FIXED: u64 = 256 << 20;
    let per_frame = match format {
        ExportFormat::Flac => 48,
        ExportFormat::Wav24 | ExportFormat::WavFloat | ExportFormat::Mp3 => 24,
    };
    frames.saturating_mul(per_frame).saturating_add(FIXED)
}

/// Bytes of memory programs can still take without swapping, as Linux counts them; `None`
/// where that is not known.
#[must_use]
pub fn free_memory() -> Option<u64> {
    available(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

fn available(meminfo: &str) -> Option<u64> {
    let line = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kib.checked_mul(1024)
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
    let sample_rate = audio.stats.sample_rate;
    if sample_rate == 0 {
        return Err(EngineError::InvalidWavSampleRate(sample_rate));
    }
    let samples: Vec<i32> = audio.samples.iter().map(|s| to_24_bit(*s)).collect();
    let write = |bytes: &[u8]| {
        std::fs::write(path, bytes)
            .map_err(|error| EngineError::Export(format!("{}: {error}", path.display())))
    };
    // Decoded and compared before it counts as written: a lossless file must be one.
    for prediction in [Prediction::Best, Prediction::Fixed, Prediction::None] {
        let bytes = encode_flac(&samples, sample_rate, prediction)?;
        if flac_holds(&bytes, &samples) {
            return write(&bytes);
        }
    }
    Err(EngineError::Export(
        tr("FLAC: the encoded file does not decode to the audio; export a WAV instead").to_owned(),
    ))
}

/// How the FLAC encoder may predict a block's samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prediction {
    /// Whatever it finds smallest.
    Best,
    /// FLAC's fixed predictors only.
    Fixed,
    /// None: plain samples.
    None,
}

fn encode_flac(
    samples: &[i32],
    sample_rate: u32,
    prediction: Prediction,
) -> Result<Vec<u8>, EngineError> {
    use flacenc::component::{BitRepr, Stream};
    use flacenc::error::Verify;
    use flacenc::source::{Fill, FrameBuf, MemSource};
    let failed = |what: String| EngineError::Export(format!("FLAC: {what}"));
    let config = |prediction: Prediction| {
        let mut config = flacenc::config::Encoder::default();
        config.subframe_coding.use_lpc = prediction == Prediction::Best;
        config.subframe_coding.use_fixed = prediction != Prediction::None;
        // Its threads write each block out in memory as soon as it is encoded: with
        // oversized ones (below) that took many gigabytes at once.
        config.multithread = false;
        config
            .into_verified()
            .map_err(|(_, error)| failed(format!("{error:?}")))
    };
    let best = config(prediction)?;
    let block = best.block_size;
    let source = MemSource::from_samples(samples, 2, 24, sample_rate as usize);
    let mut stream = flacenc::encode_with_fixed_block_size(&best, source, block)
        .map_err(|error| failed(format!("{error:?}")))?;
    // flacenc 0.5.1 estimates a block's size in 32 bits. A predictor gone wild (a loud hit
    // after near silence) overflows that, and a block of hundreds of megabytes passes for
    // the smallest. No block needs more than its plain samples, so one that takes more is
    // encoded again with less prediction, before anything is written out.
    let plain = |frames: usize| frames * 2 * 25 + 1_024;
    let oversized =
        |frame: &flacenc::component::Frame| frame.count_bits() > plain(frame.block_size());
    let count = stream.frame_count();
    if (0..count).filter_map(|n| stream.frame(n)).any(&oversized) {
        let error = |error: flacenc::error::VerifyError| failed(format!("{error:?}"));
        let mut mended = Stream::new(sample_rate as usize, 2, 24).map_err(error)?;
        for n in 0..count {
            let Some(frame) = stream.frame(n) else {
                continue;
            };
            let mut frame = frame.clone();
            for simpler in [Prediction::Fixed, Prediction::None] {
                if !oversized(&frame) {
                    break;
                }
                let from = n * block * 2;
                let part = &samples[from..(from + block * 2).min(samples.len())];
                let mut buffer = FrameBuf::with_size(2, part.len() / 2).map_err(error)?;
                buffer
                    .fill_interleaved(part)
                    .map_err(|error| failed(format!("{error:?}")))?;
                frame = flacenc::encode_fixed_size_frame(
                    &config(simpler)?,
                    &buffer,
                    n,
                    stream.stream_info(),
                )
                .map_err(|error| failed(format!("{error:?}")))?;
            }
            mended.add_frame(frame);
        }
        let digest = *stream.stream_info().md5_digest();
        let info = mended.stream_info_mut();
        info.set_md5_digest(&digest);
        info.set_total_samples(samples.len() / 2);
        stream = mended;
    }
    // The last block is shorter, which must not make the stream one of varying block sizes:
    // players then misread the block numbers when seeking.
    stream
        .stream_info_mut()
        .set_block_sizes(block, block)
        .map_err(|error| failed(format!("{error:?}")))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|error| failed(format!("{error:?}")))?;
    Ok(sink.as_slice().to_vec())
}

/// Whether a FLAC file decodes to exactly `samples`.
fn flac_holds(bytes: &[u8], samples: &[i32]) -> bool {
    let Ok(mut reader) = claxon::FlacReader::new(bytes) else {
        return false;
    };
    let mut wanted = samples.iter();
    for sample in reader.samples() {
        if sample.ok().as_ref() != wanted.next() {
            return false;
        }
    }
    wanted.next().is_none()
}

fn write_mp3(path: &Path, audio: &RenderedAudio) -> Result<(), EngineError> {
    let encoder = mp3_encoder().ok_or_else(|| {
        EngineError::Export(
            tr("MP3 needs lame or ffmpeg installed (sudo pacman -S lame)").to_owned(),
        )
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
        EngineError::Export(tr_format!(
            "could not run {program}: {error}",
            program = encoder.display(),
            error = error
        ))
    })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(EngineError::Export(tr_format!(
            "{program} failed: {error}",
            program = encoder.display(),
            error = String::from_utf8_lossy(&output.stderr).trim()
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
    fn memory_needed_grows_with_the_song_and_free_memory_is_read() {
        // Ten minutes at 48 kHz took 1.1 GB as FLAC.
        let ten_minutes = 48_000 * 600;
        assert!(export_memory(ten_minutes, ExportFormat::Flac) > 1_100_000_000);
        assert!(
            export_memory(ten_minutes, ExportFormat::Wav24)
                < export_memory(ten_minutes, ExportFormat::Flac)
        );
        assert_eq!(export_memory(u64::MAX, ExportFormat::Flac), u64::MAX);
        let meminfo = "MemTotal:       32000000 kB\nMemAvailable:    2048 kB\n";
        assert_eq!(available(meminfo), Some(2 << 20));
        assert_eq!(available("MemTotal: 1 kB\n"), None);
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
    fn flac_stays_small_through_hits_after_near_silence() {
        // Nearly nothing, then full-scale hits: what made one block hundreds of megabytes.
        let mut seed = 1_u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / 8_388_608.0 - 1.0
        };
        let samples: Vec<f32> = (0..96_000)
            .flat_map(|i| {
                let into = i % 12_000;
                let v = if into < 11_000 {
                    (i as f32 * 0.002).sin() * 2e-6
                } else {
                    noise() * 0.99
                };
                [v, if i % 24_000 < 12_000 { v } else { -v }]
            })
            .collect();
        let audio = RenderedAudio::measured(samples, 48_000);
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("hits.flac");
        write_audio(&path, &audio, ExportFormat::Flac).expect("write");
        let size = std::fs::metadata(&path).expect("file").len();
        assert!(size < 96_000 * 6 + 10_000, "{size} bytes");
        let wanted: Vec<i32> = audio.samples.iter().map(|s| to_24_bit(*s)).collect();
        let bytes = std::fs::read(&path).expect("read");
        assert!(flac_holds(&bytes, &wanted));
        assert!(!flac_holds(&bytes[..bytes.len() / 2], &wanted));
        for prediction in [Prediction::Fixed, Prediction::None] {
            let bytes = encode_flac(&wanted, 48_000, prediction).expect("encode");
            assert!(flac_holds(&bytes, &wanted), "{prediction:?}");
        }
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
