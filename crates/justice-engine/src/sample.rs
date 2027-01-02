//! Audio files for audio clips, drum pads, the sampler and previews: decoded once, off the
//! audio thread, to stereo (or mono) at the engine's rate, and shared by reference.

use justice_core::{Instrument, MAX_DRUM_PADS};
use justice_i18n::{tr, tr_format};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The longest file loaded; longer files are cut. Ten minutes holds a whole song dropped
/// onto the timeline (about 230 MB in stereo at 48 kHz).
pub const MAX_SAMPLE_SECONDS: u32 = 600;

/// File extensions that can be loaded.
pub const SAMPLE_EXTENSIONS: [&str; 8] = ["wav", "flac", "mp3", "ogg", "m4a", "aac", "aif", "aiff"];

/// A decoded sample at the engine's rate: one channel, or two.
#[derive(Clone, PartialEq)]
pub struct SampleBuffer {
    /// The left channel, or the only one.
    pub left: Vec<f32>,
    /// The right channel; empty for a mono file.
    pub right: Vec<f32>,
}

impl SampleBuffer {
    /// A one-channel sample.
    #[must_use]
    pub fn mono(frames: Vec<f32>) -> Self {
        Self {
            left: frames,
            right: Vec::new(),
        }
    }

    /// A two-channel sample; the channels are cut to the shorter one's length.
    #[must_use]
    pub fn stereo(mut left: Vec<f32>, mut right: Vec<f32>) -> Self {
        let frames = left.len().min(right.len());
        left.truncate(frames);
        right.truncate(frames);
        Self { left, right }
    }

    /// Frames in the sample.
    #[must_use]
    pub fn len(&self) -> usize {
        self.left.len()
    }

    /// Whether it holds no frames.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.left.is_empty()
    }

    /// Whether it has two channels.
    #[must_use]
    pub fn is_stereo(&self) -> bool {
        !self.right.is_empty()
    }

    /// A frame as one value (the channels' average). Panics past the end.
    #[must_use]
    #[inline]
    pub fn mono_at(&self, frame: usize) -> f32 {
        if self.right.is_empty() {
            self.left[frame]
        } else {
            0.5 * (self.left[frame] + self.right[frame])
        }
    }

    /// A frame as left and right (a mono sample on both). Panics past the end.
    #[must_use]
    #[inline]
    pub fn stereo_at(&self, frame: usize) -> (f32, f32) {
        let left = self.left[frame];
        (left, self.right.get(frame).copied().unwrap_or(left))
    }
}

impl fmt::Debug for SampleBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let channels = if self.is_stereo() { "stereo" } else { "mono" };
        write!(f, "SampleBuffer({} frames, {channels})", self.len())
    }
}

/// Why a sample could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum SampleError {
    /// The file could not be read.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// Not a format Justice reads.
    #[error(
        "{}",
        tr("only WAV, FLAC, MP3, OGG, M4A/AAC and AIFF files can be loaded")
    )]
    Unsupported,
    /// The file is damaged or in a variant the decoder does not read.
    #[error("{}", tr_format!("cannot decode: {error}", error = .0))]
    Decode(String),
}

/// Decodes an audio file at `rate`, cut at [`MAX_SAMPLE_SECONDS`]: mono files to one
/// channel, others to two (the first two of more).
///
/// # Errors
///
/// Returns an error if the file cannot be read or decoded.
pub fn load_sample(path: &Path, rate: u32) -> Result<SampleBuffer, SampleError> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    let (source_rate, (left, right)) = match extension.as_deref() {
        Some("wav") => decode_wav(path)?,
        Some("flac") => decode_flac(path)?,
        Some(other) if SAMPLE_EXTENSIONS.contains(&other) => decode_other(path, other)?,
        _ => return Err(SampleError::Unsupported),
    };
    let left = resample(&left, source_rate, rate);
    Ok(if right.is_empty() {
        SampleBuffer::mono(left)
    } else {
        SampleBuffer::stereo(left, resample(&right, source_rate, rate))
    })
}

/// Decoded channels: left (or the only one) and right (empty for mono).
type Channels = (Vec<f32>, Vec<f32>);

fn decode_wav(path: &Path) -> Result<(u32, Channels), SampleError> {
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
    Ok((spec.sample_rate, split(&interleaved, channels)))
}

fn decode_flac(path: &Path) -> Result<(u32, Channels), SampleError> {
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
    Ok((info.sample_rate, split(&interleaved, channels)))
}

/// Compressed and other formats, through Symphonia.
fn decode_other(path: &Path, extension: &str) -> Result<(u32, Channels), SampleError> {
    use symphonia::core::audio::SampleBuffer as Interleaved;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let decode = |error: Error| SampleError::Decode(error.to_string());
    let file = std::fs::File::open(path)?;
    let source = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(extension);
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(decode)?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| SampleError::Decode(tr("no audio track").to_owned()))?;
    let track_id = track.id;
    let mut rate = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels = track
        .codec_params
        .channels
        .map_or(0, |channels| channels.count());
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(decode)?;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut buffer: Option<Interleaved<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(Error::ResetRequired) => break,
            Err(error) => return Err(decode(error)),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // A damaged packet: skip it, as players do.
            Err(Error::DecodeError(_)) => continue,
            Err(error) => return Err(decode(error)),
        };
        let spec = *decoded.spec();
        rate = spec.rate;
        channels = spec.channels.count();
        let buffer =
            buffer.get_or_insert_with(|| Interleaved::new(decoded.capacity() as u64, spec));
        if buffer.capacity() < decoded.capacity() * channels {
            *buffer = Interleaved::new(decoded.capacity() as u64, spec);
        }
        buffer.copy_interleaved_ref(decoded);
        interleaved.extend_from_slice(buffer.samples());
        if rate > 0 && interleaved.len() >= rate as usize * MAX_SAMPLE_SECONDS as usize * channels {
            interleaved.truncate(rate as usize * MAX_SAMPLE_SECONDS as usize * channels);
            break;
        }
    }
    if rate == 0 || channels == 0 {
        return Err(SampleError::Decode("no sample rate".into()));
    }
    Ok((rate, split(&interleaved, channels)))
}

/// Interleaved frames to channels: one for mono, else the first two.
fn split(interleaved: &[f32], channels: usize) -> Channels {
    if channels <= 1 {
        return (interleaved.to_vec(), Vec::new());
    }
    let left = interleaved
        .chunks_exact(channels)
        .map(|frame| frame[0])
        .collect();
    let right = interleaved
        .chunks_exact(channels)
        .map(|frame| frame[1])
        .collect();
    (left, right)
}

/// Taps on each side of a resampled frame.
const TAPS: usize = 16;
/// Fractional positions the filter is tabulated at.
const PHASES: usize = 1024;

/// Band-limited resampling with a windowed-sinc filter (32 taps, Blackman window), done
/// once at load. Going down in rate, the filter's cutoff follows the new Nyquist frequency
/// so nothing above it folds back; going up, it keeps the whole original band.
fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || from == 0 || to == 0 {
        return input.to_vec();
    }
    let ratio = f64::from(to) / f64::from(from);
    // A little under the lower Nyquist frequency, so the band's edge falls inside the
    // filter's transition and not past it.
    let cutoff = 0.95 * ratio.min(1.0);
    let width = 2 * TAPS;
    let mut table = vec![0.0_f32; (PHASES + 1) * width];
    for phase in 0..=PHASES {
        let fraction = phase as f64 / PHASES as f64;
        let row = &mut table[phase * width..(phase + 1) * width];
        let mut sum = 0.0;
        for (tap, value) in row.iter_mut().enumerate() {
            // Distance in input frames from the output's position to this input frame.
            let x = tap as f64 - (TAPS as f64 - 1.0) - fraction;
            let t = x / TAPS as f64;
            let window = if t.abs() >= 1.0 {
                0.0
            } else {
                let angle = std::f64::consts::PI * t;
                0.42 + 0.5 * angle.cos() + 0.08 * (2.0 * angle).cos()
            };
            let y = std::f64::consts::PI * cutoff * x;
            let sinc = if y.abs() < 1e-9 { 1.0 } else { y.sin() / y };
            let h = cutoff * sinc * window;
            *value = h as f32;
            sum += h;
        }
        // Unity gain at 0 Hz for every position.
        for value in row.iter_mut() {
            *value = (f64::from(*value) / sum) as f32;
        }
    }
    let length = (input.len() as f64 * ratio).round() as usize;
    let step = 1.0 / ratio;
    let mut output = Vec::with_capacity(length);
    for index in 0..length {
        let position = index as f64 * step;
        let base = position.floor() as usize;
        let phase = ((position - base as f64) * PHASES as f64).round() as usize;
        let row = &table[phase * width..(phase + 1) * width];
        // The input frames under the filter: `base - TAPS + 1 ..= base + TAPS`.
        let first = base as isize - (TAPS as isize - 1);
        let value = if first >= 0 && first as usize + width <= input.len() {
            dot(&input[first as usize..first as usize + width], row)
        } else {
            row.iter()
                .enumerate()
                .filter_map(|(tap, h)| {
                    let frame = first + tap as isize;
                    usize::try_from(frame)
                        .ok()
                        .and_then(|frame| input.get(frame))
                        .map(|sample| sample * h)
                })
                .sum()
        };
        output.push(value);
    }
    output
}

/// A dot product of the filter's width, over eight lanes: fixed lengths and separate sums
/// let the compiler use SIMD (one running sum cannot be, float addition not being
/// associative).
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let (Ok(a), Ok(b)) = (
        <&[f32; 2 * TAPS]>::try_from(a),
        <&[f32; 2 * TAPS]>::try_from(b),
    ) else {
        return a.iter().zip(b).map(|(a, b)| a * b).sum();
    };
    let mut lanes = [0.0_f32; 8];
    for chunk in 0..2 * TAPS / 8 {
        for lane in 0..8 {
            lanes[lane] += a[chunk * 8 + lane] * b[chunk * 8 + lane];
        }
    }
    lanes.iter().sum()
}

/// Samples loaded so far, by path, at one rate. Holding them here also means the audio
/// thread never frees one: it only drops a reference.
pub struct SampleCache {
    rate: u32,
    /// Where relative sample paths start: the project folder.
    base: Option<PathBuf>,
    loaded: HashMap<PathBuf, Option<Arc<SampleBuffer>>>,
    /// Samples stretched or pitched for audio clips: [`ProcessKey`] to the result.
    processed: HashMap<ProcessKey, Arc<SampleBuffer>>,
    /// Whether [`Self::processed`] leaves missing results for later (live playback, where
    /// the UI makes them in the background) instead of making them at once (exports).
    defer: bool,
    /// Results [`Self::processed`] was asked for and deferred.
    wanted: Vec<ProcessKey>,
}

/// A sample at a stretch and a pitch: the file's resolved path and the two values' bits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProcessKey {
    pub path: PathBuf,
    stretch: u64,
    semitones: u32,
}

impl ProcessKey {
    /// The key of `path` at `stretch` and `semitones`.
    #[must_use]
    pub fn new(path: PathBuf, stretch: f64, semitones: f32) -> Self {
        Self {
            path,
            stretch: stretch.to_bits(),
            semitones: semitones.to_bits(),
        }
    }

    /// The stretch.
    #[must_use]
    pub fn stretch(&self) -> f64 {
        f64::from_bits(self.stretch)
    }

    /// The pitch shift in semitones.
    #[must_use]
    pub fn semitones(&self) -> f32 {
        f32::from_bits(self.semitones)
    }
}

impl SampleCache {
    /// An empty cache for the engine's rate.
    #[must_use]
    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            base: None,
            loaded: HashMap::new(),
            processed: HashMap::new(),
            defer: false,
            wanted: Vec::new(),
        }
    }

    /// Leaves stretched and pitched samples for later instead of making them on request;
    /// see [`Self::take_wanted`].
    pub fn defer_processing(&mut self) {
        self.defer = true;
    }

    /// `sample` stretched `stretch` times and `semitones` higher
    /// ([`crate::stretch::process`]); the file as it is when both are neutral. Made on
    /// the first request and kept, unless processing is deferred: then `None` until
    /// [`Self::insert_processed`] brings it.
    pub fn processed(
        &mut self,
        sample: &str,
        stretch: f64,
        semitones: f32,
    ) -> Option<Arc<SampleBuffer>> {
        if stretch == 1.0 && semitones == 0.0 {
            return self.get(sample);
        }
        let key = ProcessKey::new(self.resolve(sample), stretch, semitones);
        if let Some(done) = self.processed.get(&key) {
            return Some(done.clone());
        }
        if self.defer {
            if !self.wanted.contains(&key) {
                self.wanted.push(key);
            }
            return None;
        }
        let source = self.get(sample)?;
        let done = Arc::new(crate::stretch::process(
            &source, self.rate, stretch, semitones,
        ));
        self.processed.insert(key, done.clone());
        Some(done)
    }

    /// What an audio clip plays of `sample` now, and how many times its frames are to be
    /// drawn out while playing: 1 for the file ready as [`Self::processed`] makes it. While
    /// that one is deferred, the file itself, if loaded, with the stretch: it keeps time,
    /// at another pitch.
    pub fn playable(
        &mut self,
        sample: &str,
        stretch: f64,
        semitones: f32,
    ) -> Option<(Arc<SampleBuffer>, f64)> {
        if let Some(ready) = self.processed(sample, stretch, semitones) {
            return Some((ready, 1.0));
        }
        let path = self.resolve(sample);
        self.loaded(&path).map(|source| (source, stretch))
    }

    /// Forgets processed samples no audio clip of `project` plays any more.
    pub fn keep_processed_for(&mut self, project: &justice_core::Project) {
        let map = project.tempo_map();
        let mut used = Vec::new();
        for track in &project.tracks {
            for clip in &track.clips {
                if let justice_core::Clip::Audio(audio) = clip {
                    for (source, stretch) in crate::audio_clips::played_stretches(audio, &map) {
                        if stretch != 1.0 || audio.pitch_semitones != 0.0 {
                            used.push(ProcessKey::new(
                                self.resolve(source),
                                stretch,
                                audio.pitch_semitones,
                            ));
                        }
                    }
                }
            }
        }
        self.processed.retain(|key, _| used.contains(key));
        self.wanted.retain(|key| used.contains(key));
    }

    /// The processed samples asked for and deferred since the last call.
    pub fn take_wanted(&mut self) -> Vec<ProcessKey> {
        std::mem::take(&mut self.wanted)
    }

    /// A processed sample made elsewhere (at this cache's rate).
    pub fn insert_processed(&mut self, key: ProcessKey, buffer: Arc<SampleBuffer>) {
        self.processed.insert(key, buffer);
    }

    /// The file at a resolved path, if loaded.
    #[must_use]
    pub fn loaded(&self, path: &Path) -> Option<Arc<SampleBuffer>> {
        self.loaded.get(path).cloned().flatten()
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

    /// Takes a sample decoded elsewhere at this cache's rate, so it is not read twice.
    pub fn insert(&mut self, sample: &str, buffer: Arc<SampleBuffer>) {
        let path = self.resolve(sample);
        self.loaded.insert(path, Some(buffer));
    }

    /// The rate samples are decoded at.
    #[must_use]
    pub fn rate(&self) -> u32 {
        self.rate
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

    /// Zero crossings per second / 2: the pitch of a plain tone.
    fn pitch(frames: &[f32], rate: u32) -> f32 {
        let crossings = frames
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count();
        crossings as f32 * rate as f32 / frames.len() as f32
    }

    #[test]
    fn compressed_files_decode_to_the_right_length_and_pitch() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for name in ["tone-440.mp3", "tone-440.ogg", "tone-440.m4a"] {
            let sample = load_sample(&fixtures.join(name), 48_000).expect(name);
            // Half a second of 440 Hz; encoders add some padding.
            let seconds = sample.len() as f32 / 48_000.0;
            assert!((0.45..0.65).contains(&seconds), "{name}: {seconds} s");
            let middle = &sample.left[4_800..19_200];
            let hz = pitch(middle, 48_000);
            assert!((hz - 440.0).abs() < 10.0, "{name}: {hz} Hz");
        }
    }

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
    fn stereo_wav_keeps_both_channels_and_is_resampled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stereo.wav");
        // 24 kHz stereo: left full scale, right silent, 400 frames.
        let frames: Vec<i16> = (0..400).flat_map(|_| [i16::MAX, 0]).collect();
        write_wav(&path, 24_000, 2, &frames);
        let buffer = load_sample(&path, 48_000).unwrap();
        assert!(buffer.is_stereo());
        assert_eq!(buffer.len(), 800);
        // Away from the edges, where the filter runs past the file.
        for frame in 40..760 {
            let (left, right) = buffer.stereo_at(frame);
            assert!((left - 1.0).abs() < 0.01, "left {left} at {frame}");
            assert!(right.abs() < 0.01, "right {right} at {frame}");
            assert!((buffer.mono_at(frame) - 0.5).abs() < 0.01);
        }
    }

    #[test]
    fn resampling_keeps_a_tone_clean() {
        // 1 kHz at 44.1 kHz to 48 kHz: the result must be that tone, with the error of a
        // good resampler (linear interpolation leaves about -50 dB here).
        let tone = |rate: f64, frames: usize| -> Vec<f32> {
            (0..frames)
                .map(|n| (std::f64::consts::TAU * 1_000.0 * n as f64 / rate).sin() as f32)
                .collect()
        };
        let output = resample(&tone(44_100.0, 44_100), 44_100, 48_000);
        assert_eq!(output.len(), 48_000);
        let expected = tone(48_000.0, 48_000);
        let error = output[1_000..47_000]
            .iter()
            .zip(&expected[1_000..47_000])
            .map(|(a, b)| f64::from(a - b).powi(2))
            .sum::<f64>()
            / 46_000.0;
        let db = 10.0 * (error / 0.5).log10();
        assert!(db < -80.0, "error {db:.1} dB");
    }

    #[test]
    fn going_down_in_rate_removes_what_would_fold_back() {
        // 20 kHz at 48 kHz, taken to 22.05 kHz (Nyquist 11.025 kHz): must vanish, not
        // become a 2.05 kHz alias.
        let input: Vec<f32> = (0..48_000)
            .map(|n| (std::f64::consts::TAU * 20_000.0 * f64::from(n) / 48_000.0).sin() as f32)
            .collect();
        let output = resample(&input, 48_000, 22_050);
        let rms = (output[500..21_500].iter().map(|s| s * s).sum::<f32>() / 21_000.0).sqrt();
        assert!(rms < 0.001, "rms {rms}");
    }

    #[test]
    fn a_missing_file_is_remembered_as_missing() {
        let mut cache = SampleCache::new(48_000);
        assert!(cache.get("/nowhere/kick.wav").is_none());
        assert!(matches!(
            load_sample(Path::new("x.mid"), 48_000),
            Err(SampleError::Unsupported)
        ));
    }
}
