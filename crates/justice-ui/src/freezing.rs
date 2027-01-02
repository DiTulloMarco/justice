//! Freezing and bouncing (`justice_core::freeze`): a track's sound is recorded offline, in the
//! background, with its own copies of the plug-ins, and then plays in place of them.
//!
//! Freeze keeps the track as it is under the recording; nothing of it can be edited until it
//! is unfrozen. When what it was made from changes all the same (an undo, another tempo), it is
//! recorded again by itself. Bounce makes an audio track of the sound and mutes what it was
//! made from.

use crate::app::Workspace;
use gpui::Context;
use justice_core::{
    AudioClip, Clip, ClipId, Coalesce, Edit, Effect, EffectKind, Instrument, Project, SongTime,
    Track, TrackId, TrackKind,
    freeze::{self, Frozen},
};
use justice_engine::ExportFormat;
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long nothing must change before frozen tracks are looked at again.
const SETTLED: Duration = Duration::from_millis(600);

/// Freezing under way, and when frozen tracks are to be looked at.
#[derive(Debug, Default)]
pub(crate) struct Freezing {
    busy: bool,
    check_at: Option<Instant>,
    /// Recordings that could not be made again: not tried a second time by itself.
    failed: BTreeSet<(TrackId, u64)>,
}

/// One recording for the background thread to make.
struct Job {
    project: Project,
    folder: Option<PathBuf>,
    catalog: Vec<justice_plugins::PluginInfo>,
    track: TrackId,
    clips: Option<BTreeSet<ClipId>>,
    /// The frame it starts from.
    from: u64,
    path: PathBuf,
}

/// Makes the recording; returns its length in frames, and what went wrong with plug-ins.
fn record(job: &Job) -> Result<(u64, Vec<String>), String> {
    let alone = freeze::alone(&job.project, job.track, job.clips.as_ref());
    let mut plugins = justice_plugins::render_host(
        &alone,
        PathBuf::from("/proc/self/exe"),
        false,
        Some(job.catalog.clone()),
    );
    let mut warnings = plugins.take_errors();
    let audio = justice_engine::record_track(
        &job.project,
        job.track,
        job.clips.as_ref(),
        job.folder.as_deref(),
        &plugins.slots(),
    )
    .map_err(|error| error.to_string())?;
    plugins.tick();
    warnings.extend(plugins.take_errors());
    let audio = audio.frames(job.from, u64::MAX);
    if audio.stats.frames == 0 {
        return Err(tr("it makes no sound").to_owned());
    }
    if let Some(folder) = job.path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    justice_engine::write_audio(&job.path, &audio, ExportFormat::WavFloat)
        .map_err(|error| error.to_string())?;
    Ok((audio.stats.frames, warnings))
}

/// A mark of everything a recording of `track` is made from: FNV-1a of it as JSON.
fn mark_of(project: &Project, track: &Track) -> u64 {
    fn without_states(effects: &[Effect]) -> Vec<Effect> {
        let mut effects = effects.to_vec();
        for effect in &mut effects {
            if let EffectKind::Plugin(device) = &mut effect.kind {
                device.state = None;
            }
        }
        effects
    }
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut add = |text: &str| {
        for byte in text.bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    let json = |value: serde_json::Result<String>| value.unwrap_or_default();
    add(&format!("{:?}", SongTime::of(project)));
    add(&project.sample_rate.get().to_string());
    let lanes = |track: &Track| -> Vec<justice_core::AutomationLane> {
        let lanes = track.automation.iter();
        lanes
            .filter(|lane| !freeze::still_works(lane.param))
            .cloned()
            .collect()
    };
    add(&json(serde_json::to_string(&(
        &track.clips,
        &track.instrument,
        &track.effects,
        lanes(track),
    ))));
    // What its compressors listen to. The states of plug-ins that run are only known when the
    // project is saved: without them.
    for other in &project.tracks {
        if other.id != track.id && justice_core::sidechain::feeds(project, other.id, track.id) {
            let mut instrument = other.instrument.clone();
            if let Some(Instrument::Plugin(device)) = &mut instrument {
                device.state = None;
            }
            add(&json(serde_json::to_string(&(
                &other.clips,
                &instrument,
                without_states(&other.effects),
                lanes(other),
            ))));
        }
    }
    hash
}

/// What `edit` would change inside a frozen track, if anything: that track's name.
pub(crate) fn blocked(project: &Project, edit: &Edit) -> Option<String> {
    let frozen = |id: TrackId| {
        project
            .track(id)
            .filter(|track| track.frozen.is_some())
            .map(|track| track.name.clone())
    };
    let param = |param: &justice_core::Param| {
        if freeze::still_works(*param) {
            None
        } else {
            param.track().and_then(frozen)
        }
    };
    match edit {
        Edit::SetNotes { track, .. } => frozen(*track),
        Edit::SetParam { param: one, .. } => param(one),
        Edit::SetParams { changes, .. } => changes.iter().find_map(|(one, ..)| param(one)),
        Edit::SetTracks { after, .. } => after.iter().find_map(|new| {
            new.frozen.as_ref()?;
            let old = project.track(new.id).filter(|old| old.frozen.is_some())?;
            let inside = |track: &Track| {
                let lanes = track.automation.iter();
                lanes
                    .filter(|lane| !freeze::still_works(lane.param))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            (old.clips != new.clips
                || old.instrument != new.instrument
                || old.effects != new.effects
                || inside(old) != inside(new))
            .then(|| new.name.clone())
        }),
        _ => None,
    }
}

/// A file name in `folder` that is free, from `name`.
fn free_file(folder: &Path, name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c == '/' || c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.trim().trim_start_matches('.');
    let stem = if clean.is_empty() { "Track" } else { clean };
    (1..)
        .map(|n| format!("{stem} {n}.wav"))
        .find(|name| !folder.join(name).exists())
        .unwrap_or_else(|| format!("{stem}.wav"))
}

impl Workspace {
    /// Where recordings of kind `kind` go, and how a clip names a file there.
    fn bounce_folder(&self, kind: &str) -> Option<(PathBuf, Option<String>)> {
        match &self.store {
            Some(store) => Some((
                store.root().join("samples").join(kind),
                Some(format!("samples/{kind}")),
            )),
            None => Some((crate::recording::recordings_dir()?.join(kind), None)),
        }
    }

    /// A job to record `track`, and the source a clip of it names.
    fn freeze_job(
        &mut self,
        track: TrackId,
        clips: Option<BTreeSet<ClipId>>,
        from: u64,
        kind: &str,
    ) -> Option<(Job, String)> {
        let (folder, named) = self.bounce_folder(kind)?;
        // Plug-ins keep their settings themselves: read them into the project first.
        self.hosted
            .host
            .store_states(Arc::make_mut(&mut self.project));
        let name = free_file(&folder, &self.project.track(track)?.name);
        let path = folder.join(&name);
        let source = match named {
            Some(named) => format!("{named}/{name}"),
            None => path.display().to_string(),
        };
        let job = Job {
            project: (*self.project).clone(),
            folder: self.store.as_ref().map(|store| store.root().to_path_buf()),
            catalog: (*self.hosted.catalog).clone(),
            track,
            clips,
            from,
            path,
        };
        Some((job, source))
    }

    /// Whether a recording can begin; says why not.
    fn may_freeze(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if self.freezing.busy {
            self.notify_user(tr("Another track is being recorded: a moment."), cx);
            return false;
        }
        if self.take.is_some() || self.note_take.is_some() || self.takes_placing > 0 {
            self.notify_user(tr("End the recording first."), cx);
            return false;
        }
        true
    }

    /// Runs `job` in the background, then `done` with the frames it has.
    fn run_freeze(
        &mut self,
        job: Job,
        cx: &mut Context<'_, Self>,
        done: impl FnOnce(&mut Self, Result<u64, String>, &mut Context<'_, Self>) + 'static,
    ) {
        self.freezing.busy = true;
        let task = cx.background_executor().spawn(async move { record(&job) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.freezing.busy = false;
                match result {
                    Ok((frames, warnings)) => {
                        done(this, Ok(frames), cx);
                        if let Some(warning) = warnings.first() {
                            this.notify_device(warning.clone(), cx);
                        }
                    }
                    Err(error) => done(this, Err(error), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The clip that plays `frames` frames of `source` from tick `start`.
    fn recorded_clip(&mut self, name: &str, source: &str, start: u64, frames: u64) -> AudioClip {
        let (map, rate) = (self.project.tempo_map(), self.project.sample_rate);
        let first = map.tick_to_frame(start, rate);
        // Whole, or its last tick would be faded.
        let end = map
            .frame_to_tick_exact((first + frames) as f64, rate)
            .ceil() as u64
            + 1;
        let id = ClipId::new(self.alloc_id());
        AudioClip::new(id, name, start, end - start, source)
    }

    /// Freezes the track at `index`, or unfreezes it.
    pub(crate) fn toggle_freeze(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(index).cloned() else {
            return;
        };
        if track.frozen.is_some() {
            let mut after = self.project.tracks.clone();
            Arc::make_mut(&mut after[index]).frozen = None;
            self.set_tracks(after, msg("Unfreeze Track"), Coalesce::No, cx);
            return;
        }
        if !freeze::can_freeze(&track) {
            self.notify_user(
                tr("There is nothing to freeze: the track has no clips."),
                cx,
            );
            return;
        }
        if !self.may_freeze(cx) {
            return;
        }
        let id = track.id;
        let Some((job, source)) = self.freeze_job(id, None, 0, "frozen") else {
            return;
        };
        let mark = self
            .project
            .track(id)
            .map_or(0, |track| mark_of(&self.project, track));
        self.notify_user(tr_format!("Freezing {track}…", track = track.name), cx);
        self.run_freeze(job, cx, move |this, result, cx| {
            let Some(index) = this.project.tracks.iter().position(|track| track.id == id) else {
                return;
            };
            let name = this.project.tracks[index].name.clone();
            let frames = match result {
                Ok(frames) => frames,
                Err(error) => {
                    this.notify_user(
                        tr_format!(
                            "{track} was not frozen: {error}",
                            track = name,
                            error = error
                        ),
                        cx,
                    );
                    return;
                }
            };
            if this.take.is_some() || this.note_take.is_some() {
                this.notify_user(
                    tr_format!(
                        "{track} was not frozen: it is being recorded.",
                        track = name
                    ),
                    cx,
                );
                return;
            }
            let clip = this.recorded_clip(&name, &source, 0, frames);
            let mut after = this.project.tracks.clone();
            let track = Arc::make_mut(&mut after[index]);
            track.frozen = Some(Box::new(Frozen { clip, mark }));
            // Nothing can be recorded on it.
            track.armed = false;
            this.set_tracks(after, msg("Freeze Track"), Coalesce::No, cx);
            // Changed while it was recorded: once more.
            this.look_at_frozen();
            this.notify_user(
                tr_format!("{track} is frozen: its plug-ins are off.", track = name),
                cx,
            );
        });
    }

    /// Frozen tracks are checked against what they were made from once nothing has changed for
    /// a moment.
    pub(crate) fn look_at_frozen(&mut self) {
        if self
            .project
            .tracks
            .iter()
            .any(|track| track.frozen.is_some())
        {
            self.freezing.check_at = Some(Instant::now() + SETTLED);
        }
    }

    /// Records again, by itself, a frozen track whose recording is out of date or gone.
    pub(crate) fn poll_frozen(&mut self, cx: &mut Context<'_, Self>) {
        if self.freezing.check_at.is_none_or(|at| Instant::now() < at)
            || self.freezing.busy
            || self.drag.is_some()
            || self.take.is_some()
            || self.note_take.is_some()
        {
            return;
        }
        self.freezing.check_at = None;
        let stale = self.project.tracks.iter().find_map(|track| {
            let frozen = track.frozen.as_ref()?;
            let mark = mark_of(&self.project, track);
            let there = self.resolve_sample(&frozen.clip.source).exists();
            ((mark != frozen.mark || !there) && !self.freezing.failed.contains(&(track.id, mark)))
                .then(|| (track.id, track.name.clone(), mark))
        });
        let Some((id, name, mark)) = stale else {
            return;
        };
        let Some((job, source)) = self.freeze_job(id, None, 0, "frozen") else {
            return;
        };
        self.notify_user(
            tr_format!("{track} changed: freezing it again…", track = name),
            cx,
        );
        self.run_freeze(job, cx, move |this, result, cx| {
            match result {
                Ok(frames) => {
                    let clip = this.recorded_clip(&name, &source, 0, frames);
                    let position = this.transport.position();
                    // No step of its own in the history: nobody asked for it.
                    if let Some(track) = Arc::make_mut(&mut this.project).track_mut(id)
                        && track.frozen.is_some()
                    {
                        track.frozen = Some(Box::new(Frozen { clip, mark }));
                        this.history.mark_unsaved();
                        this.after_project_change(position, crate::app::Scope::ALL);
                    }
                }
                Err(error) => {
                    this.freezing.failed.insert((id, mark));
                    this.notify_device(
                        tr_format!(
                            "{track} could not be frozen again and plays its old sound: {error}. \
                             Unfreeze it to hear it as it is now.",
                            track = name,
                            error = error
                        ),
                        cx,
                    );
                }
            }
            // The next one, if any.
            this.look_at_frozen();
        });
    }

    /// Bounces the track at `index` to a new audio track under it, and mutes it.
    pub(crate) fn bounce_track(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(track) = self.project.tracks.get(index) else {
            return;
        };
        let clips: BTreeSet<ClipId> = track
            .clips
            .iter()
            .filter(|clip| !clip.muted())
            .map(Clip::id)
            .collect();
        self.bounce(index, clips, true, cx);
    }

    /// Bounces the selected clips, those of one track, to a new audio track, and mutes them.
    pub(crate) fn bounce_selected_clips(&mut self, cx: &mut Context<'_, Self>) {
        let selection = Arc::clone(&self.clips.selection);
        let chosen = |track: &Track| -> BTreeSet<ClipId> {
            let clips = track.clips.iter().filter(|clip| !clip.muted());
            clips
                .map(Clip::id)
                .filter(|id| selection.contains(id))
                .collect()
        };
        let tracks: Vec<usize> = (0..self.project.tracks.len())
            .filter(|&index| !chosen(&self.project.tracks[index]).is_empty())
            .collect();
        match tracks[..] {
            [] => self.notify_user(tr("Select the clips to bounce first."), cx),
            [index] => {
                let clips = chosen(&self.project.tracks[index]);
                self.bounce(index, clips, false, cx);
            }
            _ => self.notify_user(tr("Select clips on one track to bounce them."), cx),
        }
    }

    fn bounce(
        &mut self,
        index: usize,
        clips: BTreeSet<ClipId>,
        whole: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let track = Arc::clone(&self.project.tracks[index]);
        let Some(start) = track
            .clips
            .iter()
            .filter(|clip| clips.contains(&clip.id()))
            .map(Clip::start_tick)
            .min()
        else {
            self.notify_user(
                tr("There is nothing to bounce: the track has no clips."),
                cx,
            );
            return;
        };
        if !self.may_freeze(cx) {
            return;
        }
        let from = self
            .project
            .tempo_map()
            .tick_to_frame(start, self.project.sample_rate);
        let (id, count) = (track.id, clips.len());
        let only = (!whole).then(|| clips.clone());
        let Some((job, source)) = self.freeze_job(id, only, from, "bounced") else {
            return;
        };
        self.notify_user(tr_format!("Bouncing {track}…", track = track.name), cx);
        self.run_freeze(job, cx, move |this, result, cx| {
            let Some(index) = this.project.tracks.iter().position(|track| track.id == id) else {
                return;
            };
            let old = Arc::clone(&this.project.tracks[index]);
            let frames = match result {
                Ok(frames) => frames,
                Err(error) => {
                    this.notify_user(
                        tr_format!(
                            "{track} was not bounced: {error}",
                            track = old.name,
                            error = error
                        ),
                        cx,
                    );
                    return;
                }
            };
            let name = tr_format!("{track} bounced", track = old.name);
            let mut clip = this.recorded_clip(&old.name, &source, start, frames);
            clip.follow_tempo = this.project.tempo_map().is_steady();
            let mut new = Track::new(TrackId::new(this.alloc_id()), name, TrackKind::Audio);
            freeze::copy_mixer(&old, &mut new);
            new.color = Some(old.color_slot() as u8);
            new.clips.push(Clip::Audio(clip));
            let mut after = this.project.tracks.clone();
            let track = Arc::make_mut(&mut after[index]);
            if whole {
                track.mute = true;
            } else if track.frozen.is_none() {
                for clip in &mut track.clips {
                    if clips.contains(&clip.id()) {
                        clip.set_muted(true);
                    }
                }
            }
            after.insert(index + 1, Arc::new(new));
            let label = if whole {
                msg("Bounce Track")
            } else {
                msg("Bounce Clips")
            };
            if this.set_tracks(after, label, Coalesce::No, cx) {
                this.select_track(index + 1, cx);
                let message = if whole {
                    tr_format!("Bounced: {track} is muted.", track = old.name)
                } else {
                    tr_plural!(
                        "Bounced: {n} clip is muted.",
                        "Bounced: {n} clips are muted.",
                        count
                    )
                };
                this.notify_user(message, cx);
            }
        });
    }

    /// Says that a frozen track cannot be edited.
    pub(crate) fn say_frozen(&mut self, track: &str, cx: &mut Context<'_, Self>) {
        self.notify_user(
            tr_format!(
                "{track} is frozen: right-click its header and choose Unfreeze to edit it.",
                track = track
            ),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{Param, SampleRate, Tempo, demo_project};

    fn song() -> Project {
        let mut project = demo_project(
            "Freeze",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let clip = AudioClip::new(ClipId::new(project.alloc_id()), "F", 0, 960, "f.wav");
        Arc::make_mut(&mut project.tracks[0]).frozen = Some(Box::new(Frozen { clip, mark: 0 }));
        project
    }

    #[test]
    fn a_frozen_track_s_mixer_can_be_edited_and_its_inside_cannot() {
        let project = song();
        let id = project.tracks[0].id;
        let turn = |param| Edit::SetParam {
            param,
            before: 0.0,
            after: 0.5,
        };
        assert_eq!(blocked(&project, &turn(Param::TrackVolume(id))), None);
        let cutoff = Param::Synth(id, justice_core::SynthParam::Cutoff);
        assert!(blocked(&project, &turn(cutoff)).is_some());
        let change = |change: &dyn Fn(&mut Track)| {
            let mut after = project.tracks.clone();
            change(Arc::make_mut(&mut after[0]));
            let before = project.tracks.clone();
            blocked(
                &project,
                &Edit::SetTracks {
                    label: "Test",
                    before,
                    after,
                },
            )
        };
        assert!(change(&|track| track.clips.clear()).is_some());
        assert_eq!(change(&|track| track.name = "Other".into()), None);
        assert_eq!(change(&|track| track.frozen = None), None);
    }

    #[test]
    fn the_mark_changes_with_the_sound_and_not_with_the_mixer() {
        let mut project = song();
        let mark = |project: &Project| mark_of(project, &project.tracks[0]);
        let first = mark(&project);
        Arc::make_mut(&mut project.tracks[0]).volume_db = -9.0;
        assert_eq!(mark(&project), first);
        project.tempo = Tempo::new(90.0).expect("tempo");
        let slower = mark(&project);
        assert_ne!(slower, first);
        Arc::make_mut(&mut project.tracks[0]).clips.clear();
        assert_ne!(mark(&project), slower);
    }
}
