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
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

impl Workspace {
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
                        format!("Could not copy the sample into the project ({error}); linked it instead."),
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
            for clip in &track.clips {
                if let Clip::Audio(clip) = clip {
                    sources.push(&clip.source);
                }
            }
            if let Some(Instrument::Sampler(sampler)) = &track.instrument {
                sources.push(&sampler.sample);
            }
        }
        let missing: Vec<String> = sources
            .into_iter()
            .filter(|source| !self.waveforms.0.contains_key(*source))
            .map(str::to_owned)
            .collect();
        if missing.is_empty() {
            return;
        }
        let rate = self.project.sample_rate.get();
        let mut map: HashMap<_, _> = self.waveforms.0.as_ref().clone();
        for source in missing {
            let peaks = Peaks::load(&self.resolve_sample(&source), rate).map(Arc::new);
            map.insert(source, peaks);
        }
        self.waveforms = crate::waveform::Waveforms(Arc::new(map));
    }

    /// A sample dropped on the timeline at window x: an audio clip there.
    pub(crate) fn drop_sample_on_timeline(
        &mut self,
        sample: &SampleFile,
        lane: Option<usize>,
        x: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let start = self.tick_at(f32::from(x - bounds.origin.x), false).max(0.0) as u64;
        let source = self.import_sample(sample, cx);
        let rate = self.project.sample_rate.get();
        let Some(peaks) = Peaks::load(&self.resolve_sample(&source), rate) else {
            self.notify_user(format!("{} could not be read.", sample.name), cx);
            return;
        };
        let seconds = peaks.seconds();
        let length = (seconds * self.ticks_per_second()).ceil().max(1.0) as u64;
        let clip_id = ClipId::new(self.alloc_id());
        let clip = Clip::Audio(AudioClip {
            id: clip_id,
            name: sample.name.clone(),
            start_tick: start,
            length_ticks: length,
            source,
            offset_frames: 0,
            gain_db: 0.0,
            fade_in_ms: 0.0,
            fade_out_ms: 0.0,
        });
        let audio_lane = lane.filter(|&index| {
            self.project
                .tracks
                .get(index)
                .is_some_and(|track| track.kind == TrackKind::Audio)
        });
        let (after, index) = match audio_lane {
            Some(index) => {
                let added = arrange::add_clip(&self.project.tracks, index, clip);
                (
                    self.clear_under(&added, &std::iter::once(clip_id).collect()),
                    index,
                )
            }
            None => {
                let index = self.project.tracks.len();
                let mut track = Track::new(
                    TrackId::new(self.alloc_id()),
                    self.free_track_name("Audio"),
                    TrackKind::Audio,
                );
                track.clips.push(clip);
                (
                    arrange::insert_track(&self.project.tracks, index, track),
                    index,
                )
            }
        };
        if self.set_tracks(after, "Add Audio Clip", Coalesce::No, cx) {
            self.clips.selection = Arc::new(std::iter::once(clip_id).collect());
            self.select_track(index, cx);
        }
    }

    /// A sample dropped on the track headers: a sampler track playing it, after `after`
    /// (or last).
    pub(crate) fn add_sampler_track(
        &mut self,
        sample: &SampleFile,
        after: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let source = self.import_sample(sample, cx);
        let index = after.map_or(self.project.tracks.len(), |index| index + 1);
        let track = Track::instrument(
            TrackId::new(self.alloc_id()),
            self.unique_track_name(&sample.name),
            Instrument::Sampler(SamplerSettings::new(source)),
        );
        let after = arrange::insert_track(&self.project.tracks, index, track);
        if self.set_tracks(after, "Add Sampler Track", Coalesce::No, cx) {
            self.select_track(index, cx);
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
        self.set_tracks(after, "Load Sample", Coalesce::No, cx);
    }
}
