//! Glue for audio clips: two or more audio clips of one track become one clip playing a new
//! file, recorded from them in the background as they sounded: their fades, crossfades,
//! gain, volume lines, pitch and stretch, with muted clips and the gaps between them silent.
//! The track's effects, volume, pan and sends are left out of the file; they go on working on
//! the glued clip. One undo step brings the clips back; the file stays, as recordings do.

use crate::app::Workspace;
use gpui::Context;
use justice_core::{AudioClip, Clip, ClipId, Coalesce, Project, TrackId};
use justice_engine::ExportFormat;
use justice_i18n::{msg, tr, tr_format};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The project a glue records from: only `track`, without its effects and their automation,
/// so what is recorded is its clips' own sound. `kept_crossfade`: the first clip's crossfade
/// from a clip left out, which the glued clip keeps: it is recorded without it (and without
/// the fade-in the crossfade stands in for), so the engine does not fade it twice.
fn clips_only(project: &Project, track: TrackId, kept_crossfade: Option<ClipId>) -> Project {
    let mut project = project.clone();
    project.tracks.retain(|other| other.id == track);
    for track in &mut project.tracks {
        let track = Arc::make_mut(track);
        track.effects.clear();
        track.automation.clear();
        track.frozen = None;
        for clip in &mut track.clips {
            if let Clip::Audio(audio) = clip
                && Some(audio.id) == kept_crossfade
            {
                audio.crossfade = justice_core::Crossfade::default();
                audio.fade_in_ms = 0.0;
            }
        }
    }
    project
}

/// `samples` (interleaved stereo) from frame `from`, exactly `frames` long: cut, or made
/// longer with silence.
fn span(samples: &[f32], from: u64, frames: u64) -> Vec<f32> {
    let mut out = vec![0.0; frames as usize * 2];
    let first = (from as usize * 2).min(samples.len());
    let take = (samples.len() - first).min(out.len());
    out[..take].copy_from_slice(&samples[first..first + take]);
    out
}

/// A name for a new file in `folder`, from `name`, that no file has yet.
fn free_name(folder: &Path, name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c == '/' || c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.trim();
    (1..)
        .map(|n| {
            if n == 1 {
                format!("{clean} glued.wav")
            } else {
                format!("{clean} glued {n}.wav")
            }
        })
        .find(|candidate| !folder.join(candidate).exists())
        .unwrap_or_else(|| format!("{clean} glued.wav"))
}

impl Workspace {
    /// Glues the audio clips `ids` of the track at `index`: records them in the background,
    /// then puts one clip playing the recording in their place.
    pub(crate) fn glue_audio_clips(
        &mut self,
        index: usize,
        ids: BTreeSet<ClipId>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(track) = self.project.tracks.get(index).cloned() else {
            return;
        };
        if track.frozen.is_some() {
            self.say_frozen(&track.name, cx);
            return;
        }
        if self.clips.gluing {
            self.notify_user(tr("Clips are being glued: a moment."), cx);
            return;
        }
        let chosen: Vec<&AudioClip> = track
            .clips
            .iter()
            .filter_map(|clip| match clip {
                Clip::Audio(audio) if ids.contains(&audio.id) => Some(audio),
                _ => None,
            })
            .collect();
        let (Some(start), Some(end)) = (
            chosen.iter().map(|clip| clip.start_tick).min(),
            chosen
                .iter()
                .map(|clip| clip.start_tick + clip.length_ticks)
                .max(),
        ) else {
            return;
        };
        let Some(first_clip) = chosen
            .iter()
            .min_by_key(|clip| (clip.start_tick, clip.id))
            .copied()
        else {
            return;
        };
        let first = first_clip.name.clone();
        // A crossfade into the first clip from one left out: the glued clip keeps it.
        let crossfade = (!first_clip.crossfade.is_none()
            && track
                .clips
                .iter()
                .any(|clip| !ids.contains(&clip.id()) && clip.end_tick() == first_clip.start_tick))
        .then_some(first_clip.crossfade);
        // What the clips were: if they change while the file is made, it is not used.
        let before: Vec<Clip> = track
            .clips
            .iter()
            .filter(|clip| ids.contains(&clip.id()))
            .cloned()
            .collect();
        let (folder, named) = match &self.store {
            Some(store) => (
                store.root().join("samples").join("glued"),
                Some("samples/glued".to_owned()),
            ),
            None => match crate::recording::recordings_dir() {
                Some(dir) => (dir.join("glued"), None),
                None => {
                    self.notify_user(tr("There is no folder to keep the glued clip in."), cx);
                    return;
                }
            },
        };
        let name = free_name(&folder, &track.name);
        let path: PathBuf = folder.join(&name);
        let source = match named {
            Some(named) => format!("{named}/{name}"),
            None => path.display().to_string(),
        };
        let project = clips_only(&self.project, track.id, crossfade.map(|_| first_clip.id));
        let map = self.project.tempo_map();
        let rate = self.project.sample_rate;
        let from = map.tick_to_frame(start, rate);
        let frames = map.tick_to_frame(end, rate).saturating_sub(from).max(1);
        let root = self.store.as_ref().map(|store| store.root().to_path_buf());
        let (id, only) = (track.id, ids.clone());
        self.clips.gluing = true;
        self.notify_user(tr("Gluing the clips…"), cx);
        let task = cx.background_executor().spawn(async move {
            let audio = justice_engine::record_track(
                &project,
                id,
                Some(&only),
                root.as_deref(),
                &justice_engine::PluginSlots::new(),
            )
            .map_err(|error| error.to_string())?;
            let glued = justice_engine::RenderedAudio::measured(
                span(&audio.samples, from, frames),
                audio.stats.sample_rate,
            );
            std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
            justice_engine::write_audio(&path, &glued, ExportFormat::WavFloat)
                .map_err(|error| error.to_string())?;
            Ok::<(), String>(())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.clips.gluing = false;
                if let Err(error) = result {
                    this.notify_user(
                        tr_format!("The clips were not glued: {error}", error = error),
                        cx,
                    );
                    return;
                }
                let Some(index) = this.project.tracks.iter().position(|t| t.id == id) else {
                    return;
                };
                let now: Vec<Clip> = this.project.tracks[index]
                    .clips
                    .iter()
                    .filter(|clip| ids.contains(&clip.id()))
                    .cloned()
                    .collect();
                if now != before {
                    this.notify_user(
                        tr("The clips changed while they were glued: glue them again."),
                        cx,
                    );
                    return;
                }
                let new_id = ClipId::new(this.alloc_id());
                let mut glued = AudioClip::new(new_id, first, start, end - start, source);
                glued.follow_tempo = this.project.tempo_map().is_steady();
                if let Some(crossfade) = crossfade {
                    glued.crossfade = crossfade;
                }
                let mut after = this.project.tracks.clone();
                let track = Arc::make_mut(&mut after[index]);
                let at = track
                    .clips
                    .iter()
                    .position(|clip| ids.contains(&clip.id()))
                    .unwrap_or(track.clips.len());
                track.clips.retain(|clip| !ids.contains(&clip.id()));
                track
                    .clips
                    .insert(at.min(track.clips.len()), Clip::Audio(glued));
                if this.set_tracks(after, msg("Glue Clips"), Coalesce::No, cx) {
                    this.clips.selection = Arc::new(BTreeSet::from([new_id]));
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_is_cut_or_filled_with_silence() {
        let samples = [1.0, 1.0, 2.0, 2.0, 3.0, 3.0];
        assert_eq!(span(&samples, 1, 1), vec![2.0, 2.0]);
        assert_eq!(span(&samples, 2, 3), vec![3.0, 3.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(span(&samples, 9, 1), vec![0.0, 0.0]);
    }

    #[test]
    fn the_recording_keeps_the_clips_and_drops_the_effects() {
        let project = justice_core::demo_project(
            "glue",
            justice_core::SampleRate::new(48_000).unwrap(),
            justice_core::Tempo::new(120.0).unwrap(),
        );
        let id = project.tracks[0].id;
        let only = clips_only(&project, id, None);
        assert_eq!(only.tracks.len(), 1);
        assert!(only.tracks[0].effects.is_empty());
        assert_eq!(only.tracks[0].clips, project.tracks[0].clips);
    }

    #[test]
    fn a_kept_crossfade_is_left_out_of_the_recording() {
        let mut project = justice_core::Project::new(
            "glue",
            justice_core::SampleRate::new(48_000).unwrap(),
            justice_core::Tempo::new(120.0).unwrap(),
        );
        let mut track =
            justice_core::Track::new(TrackId::new(1), "Voice", justice_core::TrackKind::Audio);
        let mut clip = AudioClip::new(ClipId::new(2), "a", 480, 480, "a.wav");
        clip.crossfade.ms = 30.0;
        clip.fade_in_ms = 10.0;
        track.clips.push(Clip::Audio(clip));
        project.tracks.push(Arc::new(track));
        let only = clips_only(&project, TrackId::new(1), Some(ClipId::new(2)));
        let Clip::Audio(recorded) = &only.tracks[0].clips[0] else {
            panic!("audio");
        };
        assert!(recorded.crossfade.is_none());
        assert_eq!(recorded.fade_in_ms, 0.0);
    }
}
