//! Samples in the arrangement: audio tracks with audio clips, and sampler tracks.
//!
//! A sample dropped on the timeline becomes an audio clip where it was dropped: on that
//! lane when it is an audio track, else on a new audio track at the end. A sample dropped
//! on the track headers becomes a sampler track (an instrument track playing it by note),
//! or a new pad when dropped on a drum track's header.
//!
//! When the project has a folder, the file is copied into its `samples/` folder first, so
//! the project keeps working wherever it is moved; otherwise it is linked where it is.

use crate::{app::Workspace, samples::SampleFile, waveform::Peaks};
use gpui::{Context, Pixels};
use justice_core::{
    AudioClip, Clip, ClipId, Coalesce, Instrument, SamplerSettings, Track, TrackId, TrackKind,
    arrange,
};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

impl Workspace {
    /// Loops Follow the Tempo: audio clips that kept their speed but are whole loops, at
    /// the tempo now or the one before the last change, follow it, stretched onto its
    /// bars, as one undo step. Never done to old clips without the command.
    pub(crate) fn loops_follow_tempo(&mut self, cx: &mut Context<'_, Self>) {
        let map = self.tempo_map();
        let loops = crate::loops::unfollowing_loops(&self.project.tracks, &map, self.tempo_before);
        if loops.is_empty() {
            self.notify_user(tr("No audio clip that keeps its speed is a whole loop"), cx);
            return;
        }
        let after = crate::loops::follow(&self.project.tracks, &loops, &map);
        self.set_tracks(after, msg("Loops Follow the Tempo"), Coalesce::No, cx);
    }

    /// Where a sample path as the project stores it is on disk.
    pub(crate) fn resolve_sample(&self, source: &str) -> PathBuf {
        let path = Path::new(source);
        match &self.store {
            Some(store) if path.is_relative() => store.root().join(path),
            _ => path.to_path_buf(),
        }
    }

    /// The path a project stores for a sample: copied into the project's `samples/` folder
    /// when there is one (an identical file already there is reused), else the file itself.
    pub(crate) fn import_sample(
        &mut self,
        sample: &SampleFile,
        cx: &mut Context<'_, Self>,
    ) -> String {
        let linked = sample.path.display().to_string();
        let Some(store) = self.store.clone() else {
            return linked;
        };
        let folder = store.root().join("samples");
        let Some(file_name) = sample
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
        else {
            return linked;
        };
        let size = std::fs::metadata(&sample.path).map(|m| m.len()).ok();
        let (stem, extension) = (sample.name.clone(), sample.kind.clone());
        let candidates = std::iter::once(file_name)
            .chain((2..).map(|n| format!("{stem} {n}.{extension}")))
            .take(100);
        for name in candidates {
            let target = folder.join(&name);
            match std::fs::metadata(&target) {
                Ok(meta) if Some(meta.len()) == size => return format!("samples/{name}"),
                Ok(_) => continue,
                Err(_) => {}
            }
            let copied = std::fs::create_dir_all(&folder)
                .and_then(|()| std::fs::copy(&sample.path, &target));
            return match copied {
                Ok(_) => format!("samples/{name}"),
                Err(error) => {
                    self.notify_user(
                        tr_format!("Could not copy the sample into the project ({error}); linked it instead.", error = error),
                        cx,
                    );
                    linked
                }
            };
        }
        linked
    }

    /// Loads the waveforms of every audio clip and sampler the project has, once each.
    pub(crate) fn refresh_waveforms(&mut self) {
        let mut sources: Vec<&str> = Vec::new();
        for track in &self.project.tracks {
            sources.extend(
                track
                    .frozen
                    .iter()
                    .map(|frozen| frozen.clip.source.as_str()),
            );
            for clip in &track.clips {
                if let Clip::Audio(clip) = clip {
                    sources.push(&clip.source);
                    // Every take shows its waveform in the clip editor.
                    sources.extend(clip.takes.iter().map(|take| take.source.as_str()));
                }
            }
            if let Some(Instrument::Sampler(sampler)) = &track.instrument {
                sources.push(&sampler.sample);
            }
        }
        let missing: Vec<String> = sources
            .into_iter()
            // A sampler without a sample has none to draw.
            .filter(|source| !source.is_empty() && !self.waveforms.0.contains_key(*source))
            .map(str::to_owned)
            .collect();
        if missing.is_empty() {
            return;
        }
        let rate = self.project.sample_rate.get();
        let mut map: HashMap<_, _> = self.waveforms.0.as_ref().clone();
        for source in missing {
            let path = self.resolve_sample(&source);
            // The engine's copy when it has one (read once, one copy in memory).
            let shared = self
                .transport
                .audio_mut()
                .and_then(|audio| audio.engine.sample(&source, rate));
            let peaks = match shared {
                Some(buffer) => Some(Peaks::from_buffer(buffer, rate)),
                None => Peaks::load(&path, rate),
            }
            .map(Arc::new);
            // A file that is not there (yet) is tried again on the next change, so a
            // sample that turns up later still gets its waveform.
            if peaks.is_some() || path.is_file() {
                map.insert(source, peaks);
            }
        }
        if map.len() != self.waveforms.0.len() {
            self.waveforms = crate::waveform::Waveforms(Arc::new(map));
        }
    }

    /// Samples dropped on the timeline at window x: audio clips starting there, as one undo
    /// step. The first goes on the lane under the pointer when that is an audio track; the
    /// others (or all, elsewhere) each on a new audio track at the end, so stems dropped
    /// together line up.
    pub(crate) fn drop_samples_on_timeline(
        &mut self,
        samples: &[SampleFile],
        lane: Option<usize>,
        x: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let start = self.tick_at(f32::from(x - bounds.origin.x), false).max(0.0) as u64;
        self.place_samples(samples, lane, start, cx);
    }

    /// A sample double-clicked in the browser (or Enter on it): as Preferences say, an audio
    /// track playing it from the playhead, on the grid, or a new track's sampler.
    /// A MIDI file's parts go on tracks of their own, from the playhead.
    pub(crate) fn add_sample_track(&mut self, sample: &SampleFile, cx: &mut Context<'_, Self>) {
        if crate::midi_files::is_midi(&sample.path) {
            self.import_midi(std::slice::from_ref(&sample.path), None, cx);
            return;
        }
        if self.app_settings.sample_double_click == crate::recovery::SampleDoubleClick::Sampler {
            self.add_sampler_tracks(std::slice::from_ref(sample), None, cx);
            return;
        }
        let position = self.transport.position().max(0.0);
        let start = self.snap_tick(position, false) as u64;
        self.place_samples(std::slice::from_ref(sample), None, start, cx);
    }

    /// Audio clips of `samples` starting at `start`: on track `lane` when it is an audio track,
    /// otherwise each on a new audio track. One undo step. The files are decoded in the
    /// background (a song takes about a second), then placed.
    fn place_samples(
        &mut self,
        samples: &[SampleFile],
        lane: Option<usize>,
        start: u64,
        cx: &mut Context<'_, Self>,
    ) {
        let rate = self.project.sample_rate.get();
        let jobs: Vec<(SampleFile, String, std::path::PathBuf)> = samples
            .iter()
            .map(|sample| {
                let source = self.import_sample(sample, cx);
                let path = self.resolve_sample(&source);
                (sample.clone(), source, path)
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        if jobs.len() > 1 || jobs.iter().any(|(sample, ..)| is_long(&sample.path)) {
            let notice = match jobs.as_slice() {
                [(sample, ..)] => tr_format!("Reading {file}…", file = sample.name),
                _ => tr_plural!("Reading {n} file…", "Reading {n} files…", jobs.len()),
            };
            self.notify_user(notice, cx);
        }
        let task = cx.background_executor().spawn(async move {
            jobs.into_iter()
                .map(|(sample, source, path)| {
                    let decoded = justice_engine::load_sample(&path, rate).ok().map(|buffer| {
                        let buffer = Arc::new(buffer);
                        let peaks = Peaks::from_buffer(Arc::clone(&buffer), rate);
                        (buffer, Arc::new(peaks))
                    });
                    (sample, source, decoded)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let decoded = task.await;
            this.update(cx, |this, cx| this.place_decoded(decoded, lane, start, cx))
                .ok();
        })
        .detach();
    }

    /// The second half of [`Self::place_samples`], with the files decoded.
    fn place_decoded(
        &mut self,
        decoded: Vec<Decoded>,
        lane: Option<usize>,
        start: u64,
        cx: &mut Context<'_, Self>,
    ) {
        let rate = self.project.sample_rate.get();
        let mut audio_lane = lane.filter(|&index| {
            self.project
                .tracks
                .get(index)
                .is_some_and(|track| track.kind == TrackKind::Audio)
        });
        let mut tracks = self.project.tracks.clone();
        let mut placed: Vec<(ClipId, usize)> = Vec::new();
        let mut waveforms: HashMap<_, _> = self.waveforms.0.as_ref().clone();
        for (sample, source, read) in &decoded {
            // Read once: its length sizes the clip, it is the clip's waveform, and the
            // engine plays it without reading it again.
            let Some((buffer, peaks)) = read else {
                self.notify_user(
                    tr_format!("{file} could not be read.", file = sample.name),
                    cx,
                );
                continue;
            };
            if let Some(audio) = self.transport.audio_mut() {
                audio.engine.share_sample(source, Arc::clone(buffer), rate);
            }
            // A loop follows the tempo; one made at another tempo is stretched to this one.
            let map = self.tempo_map();
            let bpm = map.tempo_at(start as f64).bpm();
            let bar_beats =
                map.bar_length_at(start) as f64 / justice_core::TICKS_PER_QUARTER as f64;
            let (follow_tempo, stretch) =
                match crate::loops::detect(&sample.name, peaks.seconds(), bpm, bar_beats) {
                    crate::loops::Loop::No => (false, 1.0),
                    crate::loops::Loop::Bars(_) => (true, 1.0),
                    crate::loops::Loop::Tempo(made) => {
                        let stretch = made / bpm;
                        let (shortest, longest) = justice_core::STRETCH_RANGE;
                        if (shortest..=longest).contains(&stretch) {
                            if (stretch - 1.0).abs() > 1e-9 {
                                self.notify_user(
                                    tr_format!(
                                        "{file} is a loop at {made} BPM: stretched to {bpm} and \
                                         following the tempo",
                                        file = sample.name,
                                        made = format!("{made:.0}"),
                                        bpm = format!("{bpm:.0}")
                                    ),
                                    cx,
                                );
                            }
                            (true, stretch)
                        } else {
                            (false, 1.0)
                        }
                    }
                };
            // One that follows the tempo plays its file at the tempo where it starts; one
            // that keeps its speed lasts its seconds through any change.
            let seconds = peaks.seconds() * stretch;
            let ticks = if follow_tempo {
                seconds * bpm / 60.0 * justice_core::TICKS_PER_QUARTER as f64
            } else {
                map.advance(start as f64, seconds) - start as f64
            };
            let length = ticks.ceil().max(1.0) as u64;
            waveforms.insert(source.to_string(), Some(Arc::clone(peaks)));
            let clip_id = ClipId::new(self.alloc_id());
            let clip = Clip::Audio(AudioClip {
                id: clip_id,
                name: sample.name.clone(),
                start_tick: start,
                length_ticks: length,
                source: source.to_string(),
                offset_frames: 0,
                gain_db: 0.0,
                fade_in_ms: 0.0,
                fade_out_ms: 0.0,
                gain_points: Vec::new(),
                pitch_semitones: 0.0,
                stretch,
                follow_tempo,
                muted: false,
                takes: Vec::new(),
                comp: Vec::new(),
                crossfade: Default::default(),
                reversed: false,
            });
            match audio_lane.take() {
                Some(index) => {
                    let added = arrange::add_clip(&tracks, index, clip);
                    tracks = self.clear_under(&added, &std::iter::once(clip_id).collect());
                    placed.push((clip_id, index));
                }
                None => {
                    let index = arrange::first_return(&tracks);
                    let mut track = Track::new(
                        TrackId::new(self.alloc_id()),
                        crate::clips::unique_track_name_in(&tracks, &sample.name),
                        TrackKind::Audio,
                    );
                    track.clips.push(clip);
                    tracks = arrange::insert_track(&tracks, index, track);
                    placed.push((clip_id, index));
                }
            }
        }
        let Some(&(_, first)) = placed.first() else {
            return;
        };
        self.waveforms = crate::waveform::Waveforms(Arc::new(waveforms));
        let label = if placed.len() == 1 {
            msg("Add Audio Clip")
        } else {
            msg("Add Audio Clips")
        };
        if self.set_tracks(tracks, label, Coalesce::No, cx) {
            self.clips.selection = Arc::new(placed.iter().map(|(id, _)| *id).collect());
            self.select_track(first, cx);
        }
    }

    /// Samples dropped on the track headers: a sampler track playing each, after `after`
    /// (or last), as one undo step.
    pub(crate) fn add_sampler_tracks(
        &mut self,
        samples: &[SampleFile],
        after: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let last = arrange::first_return(&self.project.tracks);
        let first = after.map_or(last, |index| (index + 1).min(last));
        let mut tracks = self.project.tracks.clone();
        for (offset, sample) in samples.iter().enumerate() {
            let source = self.import_sample(sample, cx);
            let track = Track::instrument(
                TrackId::new(self.alloc_id()),
                crate::clips::unique_track_name_in(&tracks, &sample.name),
                Instrument::Sampler(SamplerSettings::new(source)),
            );
            tracks = arrange::insert_track(&tracks, first + offset, track);
        }
        if samples.is_empty() {
            return;
        }
        let label = if samples.len() == 1 {
            msg("Add Sampler Track")
        } else {
            msg("Add Sampler Tracks")
        };
        if self.set_tracks(tracks, label, Coalesce::No, cx) {
            self.select_track(first, cx);
            self.panels.show(crate::panels::PanelId::Devices);
        }
    }

    /// Plays another sample on a sampler track, keeping its settings.
    pub(crate) fn set_sampler_sample(
        &mut self,
        index: usize,
        sample: &SampleFile,
        cx: &mut Context<'_, Self>,
    ) {
        let source = self.import_sample(sample, cx);
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(index) else {
            return;
        };
        let Some(Instrument::Sampler(sampler)) = Arc::make_mut(track).instrument.as_mut() else {
            return;
        };
        sampler.sample = source;
        self.set_tracks(after, msg("Load Sample"), Coalesce::No, cx);
    }
}

/// A dropped file after decoding: the file, the path the project stores, and its audio
/// with its waveform (`None` when it could not be read).
type Decoded = (
    SampleFile,
    String,
    Option<(Arc<justice_engine::SampleBuffer>, Arc<Peaks>)>,
);

/// Files over this size get a "Reading…" notice while they decode.
const LONG_FILE_BYTES: u64 = 8 * 1024 * 1024;

fn is_long(path: &std::path::Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.len() > LONG_FILE_BYTES)
}
