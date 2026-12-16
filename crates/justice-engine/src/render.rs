//! Graph rendering: tracks, pan, master gain and limiter.
//!
//! The renderer processes fixed 64-frame internal blocks. Events are applied at sample offsets
//! inside a block, so timing is independent of the device buffer size. The same code path is
//! used for offline export and, later, live playback.

use crate::error::EngineError;
use crate::event::{EventKind, ScheduledEvent, build_events};
use crate::instrument::{InstrumentPlayer, InstrumentSpec};
use crate::sample::SampleCache;
use justice_core::{Project, TrackKind};
use justice_dsp::limiter::{DEFAULT_CEILING_DB, Limiter};
use justice_dsp::loudness::Loudness;
use justice_dsp::math::{db_to_linear, equal_power_pan};
use std::path::PathBuf;

/// Internal processing block size. The device buffer is split into blocks of this size.
pub const INTERNAL_BLOCK_FRAMES: usize = 64;

/// Statistics collected during a render.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    /// Number of frames rendered.
    pub frames: u64,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Duration in seconds.
    pub seconds: f64,
    /// Maximum absolute sample value.
    pub peak: f32,
    /// Root-mean-square level across both channels.
    pub rms: f32,
    /// Number of non-finite samples replaced with silence.
    pub nan_samples: u64,
    /// Number of samples at or above full scale after the limiter.
    pub clipped_samples: u64,
    /// Integrated loudness (EBU R128), LUFS; `-inf` for silence.
    pub loudness: f32,
    /// Highest true peak, dBTP.
    pub true_peak_db: f32,
}

/// Interleaved stereo audio plus render statistics.
#[derive(Clone, Debug)]
pub struct RenderedAudio {
    /// Interleaved stereo samples (left, right, left, right, ...).
    pub samples: Vec<f32>,
    /// Render statistics.
    pub stats: RenderStats,
}

struct TrackRenderer {
    synth: Option<InstrumentPlayer>,
    effects: crate::effects::EffectChain,
    audio: Vec<crate::audio_clips::AudioRegion>,
    gain: f32,
    pan_left: f32,
    pan_right: f32,
    /// The gain per side now, gliding to volume times pan as automation moves them (as
    /// live, so an export matches playback).
    current: [f32; 2],
    /// The track's automation, and the settings it changes.
    automation: crate::automation::Automated,
    settings: Option<InstrumentSpec>,
    effect_settings: Vec<justice_core::Effect>,
    volume_db: f32,
    pan: f32,
    audible: bool,
    /// Waits for the project's slowest plugin (see [`crate::latency`]).
    delay: crate::latency::Delay,
}

/// A compiled render graph for a project.
pub struct Renderer {
    sample_rate: u32,
    total_frames: u64,
    tracks: Vec<Option<TrackRenderer>>,
    events: Vec<ScheduledEvent>,
    next_event: usize,
    master_gain: f32,
    /// Always in the path (its look-ahead delay is trimmed off); limits when enabled.
    limiter: Limiter,
    limiter_enabled: bool,
    track_buf: Vec<f32>,
    /// A track's stereo signal, through its effects.
    effect_buf: [Vec<f32>; 2],
    /// A delayed track's mix, before its delay.
    delay_buf: [Vec<f32>; 2],
    /// The mix's plugin latency: rendered on past the end and trimmed off the start.
    latency: u64,
    frames_per_tick: f64,
    nyquist: f64,
    glide: f32,
}

impl Renderer {
    /// Compiles a project into a renderer for `total_frames` frames.
    pub fn new(project: &Project, total_frames: u64) -> Result<Self, EngineError> {
        Self::with_sample_folder(project, total_frames, None)
    }

    /// Like [`Renderer::new`], reading drum-pad samples with relative paths from `folder`
    /// (the project folder).
    pub fn with_sample_folder(
        project: &Project,
        total_frames: u64,
        folder: Option<PathBuf>,
    ) -> Result<Self, EngineError> {
        Self::with_plugins(
            project,
            total_frames,
            folder,
            &crate::plugin::PluginSlots::new(),
        )
    }

    /// Like [`Renderer::with_sample_folder`], playing each plugin device through its slot in
    /// `plugins` (silence for one without).
    pub fn with_plugins(
        project: &Project,
        total_frames: u64,
        folder: Option<PathBuf>,
        plugins: &crate::plugin::PluginSlots,
    ) -> Result<Self, EngineError> {
        project.validate()?;
        let mut samples = SampleCache::new(project.sample_rate.get());
        samples.set_base(folder);

        let any_solo = project.tracks.iter().any(|track| track.solo);
        let mut tracks = Vec::with_capacity(project.tracks.len());
        let (delays, latency) = crate::latency::compensation(project, plugins);

        for (track, delay) in project.tracks.iter().zip(delays) {
            let audible = if any_solo { track.solo } else { !track.mute };
            let gain = if audible {
                db_to_linear(track.volume_db)
            } else {
                0.0
            };
            let (pan_left, pan_right) = equal_power_pan(track.pan);

            let settings = match (&track.kind, &track.instrument) {
                (TrackKind::Instrument, Some(instrument)) => Some(
                    InstrumentSpec::new(instrument, &mut samples)
                        .with_plugin(plugins.get(&(track.id, None)).cloned()),
                ),
                _ => None,
            };
            let synth = settings.as_ref().map(|settings| {
                InstrumentPlayer::new(project.sample_rate.as_f64() as f32, settings)
            });

            let audio = crate::audio_clips::regions(track, project, &mut samples);
            tracks.push(
                (synth.is_some() || !audio.is_empty()).then(|| TrackRenderer {
                    synth,
                    effects: crate::effects::EffectChain::with_plugins(
                        project.sample_rate.as_f64() as f32,
                        &track.effects,
                        |effect| plugins.get(&(track.id, Some(effect))).cloned(),
                    ),
                    audio,
                    gain,
                    pan_left,
                    pan_right,
                    current: [gain * pan_left, gain * pan_right],
                    automation: crate::automation::Automated::new(track),
                    settings,
                    effect_settings: track.effects.clone(),
                    volume_db: track.volume_db,
                    pan: track.pan,
                    audible,
                    delay: crate::latency::Delay::new(delay),
                }),
            );
        }

        let events = build_events(project, total_frames);
        let limiter = Limiter::new(project.sample_rate.as_f64() as f32, DEFAULT_CEILING_DB);
        let latency = u64::from(latency) + limiter.latency() as u64;

        Ok(Self {
            sample_rate: project.sample_rate.get(),
            total_frames,
            tracks,
            events,
            next_event: 0,
            master_gain: db_to_linear(project.master.volume_db),
            limiter,
            limiter_enabled: project.master.limiter_enabled,
            track_buf: vec![0.0; INTERNAL_BLOCK_FRAMES],
            effect_buf: [
                vec![0.0; INTERNAL_BLOCK_FRAMES],
                vec![0.0; INTERNAL_BLOCK_FRAMES],
            ],
            delay_buf: [
                vec![0.0; INTERNAL_BLOCK_FRAMES],
                vec![0.0; INTERNAL_BLOCK_FRAMES],
            ],
            latency,
            frames_per_tick: project.sample_rate.as_f64() * 60.0
                / (project.tempo.bpm() * justice_core::TICKS_PER_QUARTER as f64),
            nyquist: project.sample_rate.nyquist(),
            glide: justice_dsp::smooth::coefficient(project.sample_rate.as_f64() as f32),
        })
    }

    /// Plays the tracks' automation at `frame`, the start of a block.
    fn automate(&mut self, frame: u64) {
        let tick = frame as f64 / self.frames_per_tick;
        for track in self.tracks.iter_mut().flatten() {
            if track.automation.is_empty() {
                continue;
            }
            let changes = track.automation.apply(
                tick,
                self.nyquist,
                &mut track.volume_db,
                &mut track.pan,
                track.settings.as_mut().map(|spec| &mut spec.instrument),
                &mut track.effect_settings,
            );
            if changes.mix {
                track.gain = if track.audible {
                    db_to_linear(track.volume_db)
                } else {
                    0.0
                };
                (track.pan_left, track.pan_right) = equal_power_pan(track.pan);
            }
            if changes.instrument
                && let (Some(synth), Some(settings)) = (track.synth.as_mut(), &track.settings)
            {
                synth.set_settings(settings);
            }
            if changes.effects {
                track.effects.set_settings(&track.effect_settings);
            }
        }
    }

    /// Returns the number of frames this renderer will produce.
    #[must_use]
    pub fn total_frames(&self) -> u64 {
        self.total_frames
    }

    /// Renders the complete project.
    pub fn render(&mut self) -> Result<RenderedAudio, EngineError> {
        let sample_count = usize::try_from(self.total_frames.saturating_mul(2))
            .map_err(|_| EngineError::AllocationFailed)?;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(sample_count)
            .map_err(|_| EngineError::AllocationFailed)?;

        let mut peak = 0.0_f32;
        let mut sum_sq = 0.0_f64;
        let mut nan_samples = 0_u64;
        let mut clipped_samples = 0_u64;
        let mut loudness = Loudness::new(self.sample_rate as f32);

        // With plugin latency the mix comes out late: render that much further and drop as
        // much from the start, so the export lines up with the arrangement.
        let rendered = self.total_frames + self.latency;
        let mut block_start = 0_u64;
        while block_start < rendered {
            let block_len = ((rendered - block_start) as usize).min(INTERNAL_BLOCK_FRAMES);
            let block_end = block_start + block_len as u64;

            let mut left = [0.0_f32; INTERNAL_BLOCK_FRAMES];
            let mut right = [0.0_f32; INTERNAL_BLOCK_FRAMES];
            let mut cursor = block_start;
            self.automate(block_start);
            for track in self.tracks.iter_mut().flatten() {
                if let Some(synth) = track.synth.as_mut() {
                    synth.prepare();
                }
            }

            while self.next_event < self.events.len()
                && self.events[self.next_event].frame < block_end
            {
                let event = self.events[self.next_event];
                let event_frame = event.frame.max(cursor);
                let offset = (event_frame - block_start) as usize;
                let segment_start = (cursor - block_start) as usize;

                if offset > segment_start {
                    self.render_segment(
                        &mut left[segment_start..offset],
                        &mut right[segment_start..offset],
                        cursor,
                    );
                }

                self.apply_event(event);
                cursor = event_frame;
                self.next_event += 1;
            }

            let segment_start = (cursor - block_start) as usize;
            if segment_start < block_len {
                self.render_segment(
                    &mut left[segment_start..block_len],
                    &mut right[segment_start..block_len],
                    cursor,
                );
            }

            for index in 0..block_len {
                let (mut l, mut r) = self.limiter.process(
                    left[index] * self.master_gain,
                    right[index] * self.master_gain,
                    self.limiter_enabled,
                );
                if block_start + (index as u64) < self.latency {
                    continue;
                }

                if !l.is_finite() {
                    l = 0.0;
                    nan_samples += 1;
                }
                if !r.is_finite() {
                    r = 0.0;
                    nan_samples += 1;
                }

                let abs_l = l.abs();
                let abs_r = r.abs();
                peak = peak.max(abs_l).max(abs_r);
                if abs_l > 1.0 {
                    clipped_samples += 1;
                }
                if abs_r > 1.0 {
                    clipped_samples += 1;
                }

                sum_sq += f64::from(l) * f64::from(l) + f64::from(r) * f64::from(r);
                loudness.process(l, r);
                samples.push(l);
                samples.push(r);
            }

            block_start = block_end;
        }

        let frames = self.total_frames;
        let rms = if frames > 0 {
            (sum_sq / (frames as f64 * 2.0)).sqrt() as f32
        } else {
            0.0
        };

        Ok(RenderedAudio {
            samples,
            stats: RenderStats {
                frames,
                sample_rate: self.sample_rate,
                seconds: frames as f64 / f64::from(self.sample_rate),
                peak,
                rms,
                nan_samples,
                clipped_samples,
                loudness: loudness.reading().integrated,
                true_peak_db: loudness.reading().true_peak_db,
            },
        })
    }

    fn render_segment(&mut self, left: &mut [f32], right: &mut [f32], frame: u64) {
        let frames = left.len().min(right.len()).min(self.track_buf.len());
        if frames == 0 {
            return;
        }

        let glide = self.glide;
        let Self {
            tracks,
            track_buf,
            effect_buf,
            delay_buf,
            ..
        } = self;

        for track in tracks.iter_mut().flatten() {
            let buffer = &mut track_buf[..frames];
            buffer.fill(0.0);
            let [effect_l, effect_r] = effect_buf;
            let mut stereo_ready = false;
            if let Some(synth) = track.synth.as_mut() {
                if synth.is_stereo() {
                    synth.render_stereo(&mut effect_l[..frames], &mut effect_r[..frames]);
                    stereo_ready = true;
                } else {
                    synth.render_add(buffer);
                }
            }
            if !track.audio.is_empty() {
                // Audio clips are stereo: they join the pair the effects run on.
                if !stereo_ready {
                    effect_l[..frames].fill(0.0);
                    effect_r[..frames].fill(0.0);
                    stereo_ready = true;
                }
                crate::audio_clips::render_add(
                    &track.audio,
                    frame,
                    &mut effect_l[..frames],
                    &mut effect_r[..frames],
                );
            }
            let target = [track.gain * track.pan_left, track.gain * track.pan_right];
            let delayed = track.delay.frames() > 0;
            let [delay_l, delay_r] = delay_buf;
            let (out_l, out_r) = if delayed {
                delay_l[..frames].fill(0.0);
                delay_r[..frames].fill(0.0);
                (&mut delay_l[..frames], &mut delay_r[..frames])
            } else {
                (&mut left[..frames], &mut right[..frames])
            };
            mix_track(
                buffer,
                stereo_ready,
                &mut track.effects,
                [&mut effect_l[..frames], &mut effect_r[..frames]],
                &mut track.current,
                target,
                glide,
                out_l,
                out_r,
            );
            if delayed {
                add_delayed(&mut track.delay, delay_buf, frames, left, right);
            }
        }
    }

    fn apply_event(&mut self, event: ScheduledEvent) {
        let Some(slot) = self.tracks.get_mut(event.track_index) else {
            return;
        };
        let Some(synth) = slot.as_mut().and_then(|track| track.synth.as_mut()) else {
            return;
        };

        match event.kind {
            EventKind::NoteOn {
                note_id,
                pitch,
                velocity,
            } => synth.note_on(note_id, pitch, velocity),
            EventKind::NoteOff { note_id, .. } => synth.note_off(note_id),
        }
    }
}

/// Adds a track's mono signal to the mix: through its effects (in stereo) when it has any,
/// then at its volume times pan per side. `gains` is where that gain is now; it glides to
/// `target` by `coefficient` per sample (live, after a fader or pan moved), so a change does
/// not click. Returns the peaks it added, per side.
///
/// `stereo_ready`: `stereo` already holds a stereo instrument's output; the mono signal is
/// added to it.
/// Runs a track's mix (in `scratch`) through its compensating delay and adds it to the
/// master pair.
pub(crate) fn add_delayed(
    delay: &mut crate::latency::Delay,
    scratch: &mut [impl AsMut<[f32]>; 2],
    frames: usize,
    left: &mut [f32],
    right: &mut [f32],
) {
    let [scratch_l, scratch_r] = scratch;
    let (scratch_l, scratch_r) = (
        &mut scratch_l.as_mut()[..frames],
        &mut scratch_r.as_mut()[..frames],
    );
    delay.process(scratch_l, scratch_r);
    for (out, add) in left.iter_mut().zip(scratch_l.iter()) {
        *out += add;
    }
    for (out, add) in right.iter_mut().zip(scratch_r.iter()) {
        *out += add;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mix_track(
    mono: &[f32],
    stereo_ready: bool,
    effects: &mut crate::effects::EffectChain,
    stereo: [&mut [f32]; 2],
    gains: &mut [f32; 2],
    target: [f32; 2],
    coefficient: f32,
    left: &mut [f32],
    right: &mut [f32],
) -> [f32; 2] {
    use justice_dsp::smooth::step;
    let mut peak = [0.0_f32; 2];
    if effects.is_empty() && !stereo_ready {
        for (index, sample) in mono.iter().enumerate() {
            let gain_l = step(&mut gains[0], target[0], coefficient);
            let gain_r = step(&mut gains[1], target[1], coefficient);
            let (l, r) = (*sample * gain_l, *sample * gain_r);
            left[index] += l;
            right[index] += r;
            peak = [peak[0].max(l.abs()), peak[1].max(r.abs())];
        }
    } else {
        let [effect_l, effect_r] = stereo;
        if stereo_ready {
            for ((l, r), sample) in effect_l.iter_mut().zip(effect_r.iter_mut()).zip(mono) {
                *l += *sample;
                *r += *sample;
            }
        } else {
            effect_l.copy_from_slice(mono);
            effect_r.copy_from_slice(mono);
        }
        effects.process(effect_l, effect_r);
        for index in 0..mono.len() {
            let gain_l = step(&mut gains[0], target[0], coefficient);
            let gain_r = step(&mut gains[1], target[1], coefficient);
            let (l, r) = (effect_l[index] * gain_l, effect_r[index] * gain_r);
            left[index] += l;
            right[index] += r;
            peak = [peak[0].max(l.abs()), peak[1].max(r.abs())];
        }
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{
        Clip, ClipId, Instrument, MidiClip, Note, NoteId, Project, SampleRate, SubtractiveSettings,
        Tempo, Track, TrackId,
    };
    use justice_testkit::is_silent;

    fn single_note_project(pan: f32) -> Project {
        let mut project = Project::new(
            "Pan",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut track = Track::instrument(
            TrackId::new(1),
            "Lead",
            Instrument::Subtractive(SubtractiveSettings::default()),
        );
        track.pan = pan;
        let mut clip = MidiClip::new(ClipId::new(2), "Clip", 0, 3_840);
        std::sync::Arc::make_mut(&mut clip.notes).push(Note::new(
            NoteId::new(3),
            69,
            100,
            0,
            1_920,
        ));
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(track.into());
        project.next_id = 4;
        project
    }

    fn deinterleave(samples: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let left = samples.iter().step_by(2).copied().collect();
        let right = samples.iter().skip(1).step_by(2).copied().collect();
        (left, right)
    }

    #[test]
    fn drum_hits_land_on_their_frames_and_a_pad_plays_its_sample() {
        let dir = tempfile::tempdir().expect("dir");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(dir.path().join("click.wav"), spec).unwrap();
        for _ in 0..10 {
            writer.write_sample(i16::MAX / 2).unwrap();
        }
        writer.finalize().unwrap();

        let mut project = single_note_project(0.0);
        let mut drums = justice_core::DrumSettings::default();
        // The snare pad plays the file, given relative to the project folder.
        drums.pads[1].sample = Some("click.wav".to_owned());
        let mut track = Track::instrument(TrackId::new(10), "Drums", Instrument::Drums(drums));
        let mut clip = MidiClip::new(ClipId::new(11), "Pattern", 0, 3_840);
        let kick = justice_core::DrumSound::Kick.pitch();
        let snare = justice_core::DrumSound::Snare.pitch();
        std::sync::Arc::make_mut(&mut clip.notes).extend([
            Note::new(NoteId::new(12), snare, 127, 960, 240),
            Note::new(NoteId::new(13), kick, 127, 1_920, 240),
        ]);
        track.clips.push(Clip::Midi(clip));
        project.tracks = vec![track.into()];
        project.next_id = 14;

        let mut renderer =
            Renderer::with_sample_folder(&project, 48_000, Some(dir.path().to_path_buf()))
                .expect("renderer");
        let audio = renderer.render().expect("render");
        let (left, _) = deinterleave(&audio.samples);
        // 120 bpm: beat two at 24000 frames (the sample, ten frames), beat three at 48000.
        let first = left.iter().position(|s| s.abs() > 1.0e-4).expect("a hit");
        assert_eq!(first, 24_000);
        assert!(
            left[24_000..24_010]
                .iter()
                .all(|s| (s - left[24_000]).abs() < 1.0e-6)
        );
        assert!(is_silent(&left[24_010..48_000], 1.0e-9));
    }

    #[test]
    fn hard_left_pan_silences_right_channel() {
        let project = single_note_project(-1.0);
        let mut renderer = Renderer::new(&project, 24_000).expect("renderer");
        let audio = renderer.render().expect("render");
        let (left, right) = deinterleave(&audio.samples);

        assert!(!is_silent(&left, 1.0e-5));
        assert!(is_silent(&right, 1.0e-9));
    }

    #[test]
    fn hard_right_pan_silences_left_channel() {
        let project = single_note_project(1.0);
        let mut renderer = Renderer::new(&project, 24_000).expect("renderer");
        let audio = renderer.render().expect("render");
        let (left, right) = deinterleave(&audio.samples);

        assert!(is_silent(&left, 1.0e-9));
        assert!(!is_silent(&right, 1.0e-5));
    }

    #[test]
    fn muted_track_is_silent() {
        let mut project = single_note_project(0.0);
        std::sync::Arc::make_mut(&mut project.tracks[0]).mute = true;
        let mut renderer = Renderer::new(&project, 24_000).expect("renderer");
        let audio = renderer.render().expect("render");
        assert!(is_silent(&audio.samples, 1.0e-9));
    }

    #[test]
    fn zero_frames_render_is_empty() {
        let project = single_note_project(0.0);
        let mut renderer = Renderer::new(&project, 0).expect("renderer");
        let audio = renderer.render().expect("render");
        assert!(audio.samples.is_empty());
        assert_eq!(audio.stats.frames, 0);
        assert_eq!(audio.stats.peak, 0.0);
    }
}
