//! The Sampler's slice mode: cutting its sample at transients or into equal parts, and
//! moving, adding and removing the markers on the device's waveform. Slice `i` plays on
//! key C4 + `i` (`justice_engine::sampler`).

use crate::app::Workspace;
use gpui::Context;
use justice_core::{
    AudioClip, Clip, ClipId, Coalesce, FIRST_SLICE_KEY, Instrument, MAX_SLICES, MidiClip, Note,
    NoteId, Param, SamplerParam, SamplerSettings, SliceBy, Track, TrackId,
};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::{collections::BTreeSet, sync::Arc};

/// How readily a rise in level counts as a hit when an audio clip is sliced: the Sampler's
/// own default.
const CLIP_SENSITIVITY: f32 = 0.5;

/// A stretch of a clip played from one file: its ticks into the clip, the file, the file's
/// frame at the clip's start (negative: it begins later) and how much it is stretched.
type Part<'a> = (u64, u64, &'a str, i64, f64);

/// The files a clip plays, in time order: its own, or those of its comp's takes.
fn parts(audio: &AudioClip) -> Vec<Part<'_>> {
    if audio.takes.is_empty() {
        return vec![(
            0,
            audio.length_ticks,
            &audio.source,
            audio.offset_frames as i64,
            audio.stretch,
        )];
    }
    crate::audio_editor::segments(audio)
        .into_iter()
        .filter_map(|(from, to, take)| {
            let take = audio.takes.get(take)?;
            Some((
                from,
                to,
                take.source.as_str(),
                take.frame_at_start(),
                audio.take_stretch(take),
            ))
        })
        .collect()
}

/// Where hits fall in a clip, in ticks from its start, none nearer than `near` to its ends
/// or to one another. `time` is where its file runs (`ClipTime`). `onsets` gives a file's
/// hits, in frames; `None` when it has not been read yet.
fn hits_in_clip(
    audio: &AudioClip,
    time: &justice_core::ClipTime,
    near: u64,
    onsets: impl Fn(&str) -> Option<Vec<usize>>,
) -> Option<Vec<u64>> {
    let mut hits = Vec::new();
    for (from, to, source, at_start, stretch) in parts(audio) {
        for frame in onsets(source)? {
            // Backwards, a frame plays as far into the clip as it is before the start frame.
            let into = if audio.reversed {
                at_start as f64 - frame as f64
            } else {
                frame as f64 - at_start as f64
            };
            let tick = time.tick_at(into * stretch);
            let tick = tick.round();
            if tick >= from as f64 && tick < to as f64 {
                hits.push(tick as u64);
            }
        }
    }
    hits.sort_unstable();
    let mut last = 0;
    hits.retain(|tick| {
        let keep = *tick >= last + near && *tick + near <= audio.length_ticks;
        if keep {
            last = *tick;
        }
        keep
    });
    Some(hits)
}

/// The closest two markers may be, as a fraction of the sample.
const MIN_SLICE: f32 = 0.002;

/// How near a marker a press must be to grab or remove it, in pixels.
pub(crate) const GRAB_PX: f32 = 5.0;

/// The key a slice plays on, as a name ("C4"); `first` is slice 0's.
pub(crate) fn slice_key(first: u8, slice: usize) -> String {
    crate::computer_keys::pitch_name(first.saturating_add(slice as u8))
}

/// The marker within `grab` (a fraction of the sample) of `at`, if any: the nearest.
pub(crate) fn marker_near(slices: &[f32], at: f32, grab: f32) -> Option<usize> {
    slices
        .iter()
        .enumerate()
        .map(|(index, marker)| (index, (marker - at).abs()))
        .filter(|(_, distance)| *distance <= grab)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Notes that play the slices one after another as the sample has them: each slice's start
/// and length in ticks. `ticks` is how long the whole sample lasts.
fn slice_times(slices: &[f32], end: f32, ticks: f64) -> Vec<(u64, u64)> {
    let first = slices.first().copied().unwrap_or(0.0);
    let at = |marker: f32| (f64::from((marker - first).max(0.0)) * ticks).round() as u64;
    slices
        .iter()
        .enumerate()
        .map(|(slice, &marker)| {
            let next = slices.get(slice + 1).copied().unwrap_or(end.max(marker));
            let start = at(marker);
            (start, at(next).saturating_sub(start).max(1))
        })
        .collect()
}

/// The sampler and the notes that play a clip's file cut at `onsets`, in the clip's own
/// timing (`time`, where its file runs): (slice, start, length) in ticks from the clip's
/// start. `frames` is the file's length. `None` when the clip plays nothing of the file.
fn sliced_sampler(
    audio: &AudioClip,
    time: &justice_core::ClipTime,
    onsets: &[usize],
    frames: usize,
    rate: f32,
) -> Option<(SamplerSettings, Vec<(u64, u64)>)> {
    let &[(_, length, source, at_start, stretch)] = parts(audio).as_slice() else {
        return None;
    };
    let ticks = |frames: f64| time.tick_at(frames * stretch);
    let total = frames as f64;
    let first = at_start.max(0) as f64;
    let last = (at_start as f64 + time.frame_at(length as f64) / stretch).min(total);
    if total <= 0.0 || last <= first {
        return None;
    }
    let mut sampler = SamplerSettings::new(source);
    sampler.gain_db = audio.gain_db.clamp(-60.0, 12.0);
    sampler.start = (first / total) as f32;
    sampler.end = (last / total) as f32;
    sampler.slice = true;
    sampler.slice_key = Some(FIRST_SLICE_KEY);
    sampler.slice_sensitivity = CLIP_SENSITIVITY;
    sampler.slices = justice_dsp::transients::slices_at(
        onsets,
        frames,
        sampler.start,
        sampler.end,
        rate,
        MAX_SLICES,
    );
    // A take whose recording begins after the clip does.
    let lead = ticks((-at_start).max(0) as f64).round() as u64;
    let notes = slice_times(&sampler.slices, sampler.end, ticks(total))
        .into_iter()
        .map(|(start, length)| (start + lead, length))
        .collect();
    Some((sampler, notes))
}

impl Workspace {
    /// Where hits start in a file, in frames; `None` until its waveform has been read.
    fn onsets_of(&self, source: &str) -> Option<Vec<usize>> {
        let peaks = self.waveforms.get(source)?;
        let (envelope, hop) = peaks.envelope();
        Some(justice_dsp::transients::onsets(
            &envelope,
            hop,
            peaks.rate as f32,
            CLIP_SENSITIVITY,
        ))
    }

    fn audio_clip(&self, id: ClipId) -> Option<(usize, &AudioClip)> {
        let tracks = self.project.tracks.iter().enumerate();
        tracks
            .flat_map(|(index, track)| track.clips.iter().map(move |clip| (index, clip)))
            .find_map(|(index, clip)| match clip {
                Clip::Audio(audio) if audio.id == id => Some((index, audio)),
                _ => None,
            })
    }

    /// Splits the selected audio clips at every hit in them, as one undo step.
    pub(crate) fn slice_clips_at_hits(&mut self, cx: &mut Context<'_, Self>) {
        let map = self.tempo_map();
        let mut cuts = Vec::new();
        for id in self.clips.selection.iter() {
            let Some((_, audio)) = self.audio_clip(*id) else {
                continue;
            };
            // Closer than 10 ms to a cut there is nothing to hear.
            let start = audio.start_tick as f64;
            let near = (map.advance(start, 0.01) - start).ceil().max(1.0) as u64;
            let time = self.clip_time(audio);
            let Some(hits) = hits_in_clip(audio, &time, near, |file| self.onsets_of(file)) else {
                self.notify_user(
                    tr("The audio is still being read: try again in a moment."),
                    cx,
                );
                return;
            };
            if !hits.is_empty() {
                let start = audio.start_tick;
                cuts.push((*id, hits.into_iter().map(|t| t + start).collect::<Vec<_>>()));
            }
        }
        let count: usize = cuts.iter().map(|(_, hits)| hits.len()).sum();
        if count == 0 {
            self.notify_user(tr("No hits found inside the clip to cut at."), cx);
            return;
        }
        let mut next = self.project.next_id;
        let mut tracks = self.project.tracks.clone();
        for (id, hits) in cuts {
            // Each cut is in the piece the one before left on its right.
            let mut piece = id;
            for at in hits {
                let (after, made) = justice_core::arrange::split_clips(
                    &tracks,
                    &BTreeSet::from([piece]),
                    at,
                    || {
                        next += 1;
                        next - 1
                    },
                    &justice_core::Timing::of(&self.project),
                );
                tracks = after;
                piece = made.first().copied().unwrap_or(piece);
            }
        }
        Arc::make_mut(&mut self.project).next_id = next;
        if self.set_tracks(tracks, msg("Slice at Hits"), Coalesce::No, cx) {
            self.notify_user(tr_plural!("Cut at {n} hit", "Cut at {n} hits", count), cx);
        }
    }

    /// Whether [`Workspace::slice_to_sampler`] can take the clip: one file plays in it.
    pub(crate) fn plays_one_file(&self, id: ClipId) -> bool {
        self.audio_clip(id)
            .is_some_and(|(_, audio)| parts(audio).len() == 1)
    }

    /// A new track under the clip's, with a Sampler that has a slice of its file for each
    /// hit and a clip whose notes play them as the audio did. The audio clip is muted, or
    /// both would sound.
    pub(crate) fn slice_to_sampler(&mut self, id: ClipId, cx: &mut Context<'_, Self>) {
        let Some((index, audio)) = self.audio_clip(id) else {
            return;
        };
        let audio = audio.clone();
        let file = parts(&audio).first().map(|part| part.2.to_owned());
        let Some((onsets, frames, rate)) = file.and_then(|file| {
            let peaks = self.waveforms.get(&file)?;
            Some((self.onsets_of(&file)?, peaks.frames, peaks.rate))
        }) else {
            self.notify_user(
                tr("The audio is still being read: try again in a moment."),
                cx,
            );
            return;
        };
        let Some((sampler, times)) = sliced_sampler(
            &audio,
            &self.clip_time(&audio),
            &onsets,
            frames,
            rate as f32,
        ) else {
            self.notify_user(
                tr("Several takes play in this clip: slice at hits instead."),
                cx,
            );
            return;
        };
        let notes: Vec<Note> = times
            .into_iter()
            .enumerate()
            .map(|(slice, (at, length))| {
                let pitch = FIRST_SLICE_KEY + slice as u8;
                // As loud as the audio itself.
                Note::new(NoteId::new(self.alloc_id()), pitch, 127, at, length)
            })
            .collect();
        let count = notes.len();
        let made = ClipId::new(self.alloc_id());
        let track_id = TrackId::new(self.alloc_id());
        let from = &self.project.tracks[index];
        let mut track = Track::instrument(
            track_id,
            self.free_track_name(&format!("{} slices", audio.name)),
            Instrument::Sampler(sampler),
        );
        track.volume_db = from.volume_db;
        track.pan = from.pan;
        track.sends.clone_from(&from.sends);
        track.clips.push(Clip::Midi(MidiClip {
            id: made,
            name: audio.name.clone(),
            start_tick: audio.start_tick,
            length_ticks: audio.length_ticks,
            notes: Arc::new(notes),
            muted: false,
            swing: justice_core::Swing::default(),
            controls: Vec::new(),
        }));
        let mut tracks = self.project.tracks.clone();
        for clip in &mut Arc::make_mut(&mut tracks[index]).clips {
            if let Clip::Audio(audio) = clip
                && audio.id == id
            {
                audio.muted = true;
            }
        }
        let after = justice_core::arrange::insert_track(&tracks, index + 1, track);
        if self.set_tracks(after, msg("Slice to Sampler"), Coalesce::No, cx) {
            if let Some(index) = self.project.tracks.iter().position(|t| t.id == track_id) {
                self.select_track(index, cx);
            }
            self.clips.selection = Arc::new(BTreeSet::from([made]));
            self.open_clip(track_id, made, cx);
            let last = slice_key(FIRST_SLICE_KEY, count.saturating_sub(1));
            self.notify_device(
                tr_format!(
                    "Sliced into {count}, on keys C4 to {last}. The audio clip is muted.",
                    count = count,
                    last = last
                ),
                cx,
            );
        }
    }

    /// A clip that plays track `index`'s slices in order, in the sample's own time: at the
    /// playhead's bar, or after the track's clips when that place is taken.
    pub(crate) fn clip_from_slices(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(sampler) = self.sampler_at(index).cloned() else {
            return;
        };
        let Some(seconds) = self
            .waveforms
            .get(&sampler.sample)
            .map(|peaks| peaks.frames as f64 / f64::from(peaks.rate.max(1)))
        else {
            self.notify_device(
                tr("The sample is still being read: try again in a moment."),
                cx,
            );
            return;
        };
        // Tuned up, a slice plays faster and is over sooner.
        let speed = 2.0_f64.powf(f64::from(sampler.tune) / 12.0);
        let map = self.tempo_map();
        let position = self.transport.position().max(0.0) as u64;
        // At the tempo and in the bars where the playhead is.
        let ticks = (map.advance(position as f64, seconds / speed) - position as f64).max(0.0);
        let times = slice_times(&sampler.slices, sampler.end, ticks);
        let Some(end) = times.iter().map(|(start, length)| start + length).max() else {
            return;
        };
        let bar = map.bar_length_at(position).max(1);
        let length = end.div_ceil(bar).max(1) * bar;
        let mut start = map.bar_floor(position);
        let clips = &self.project.tracks[index].clips;
        if clips
            .iter()
            .any(|clip| clip.start_tick() < start + length && start < clip.end_tick())
        {
            let last = clips.iter().map(Clip::end_tick).max().unwrap_or(0);
            start = map.bar_ceil(last);
        }
        let first = sampler.first_slice_key();
        let notes: Vec<Note> = times
            .into_iter()
            .enumerate()
            .filter_map(|(slice, (at, length))| {
                let pitch = u8::try_from(usize::from(first) + slice)
                    .ok()
                    .filter(|pitch| *pitch <= 127)?;
                Some(Note::new(
                    NoteId::new(self.alloc_id()),
                    pitch,
                    // As loud as the sample itself.
                    127,
                    at,
                    length,
                ))
            })
            .collect();
        let id = ClipId::new(self.alloc_id());
        let track = self.project.tracks[index].id;
        let clip = Clip::Midi(MidiClip {
            id,
            name: self.project.tracks[index].name.clone(),
            start_tick: start,
            length_ticks: length,
            notes: Arc::new(notes),
            muted: false,
            swing: justice_core::Swing::default(),
            controls: Vec::new(),
        });
        let after = justice_core::arrange::add_clip(&self.project.tracks, index, clip);
        if self.set_tracks(after, msg("Clip from Slices"), Coalesce::No, cx) {
            self.clips.selection = Arc::new(std::collections::BTreeSet::from([id]));
            self.open_clip(track, id, cx);
        }
    }

    fn sampler_at(&self, index: usize) -> Option<&SamplerSettings> {
        match self.project.tracks.get(index)?.instrument.as_ref()? {
            Instrument::Sampler(sampler) => Some(sampler),
            _ => None,
        }
    }

    /// Changes track `index`'s sampler settings as one edit; false if nothing changed.
    fn edit_sampler(
        &mut self,
        index: usize,
        label: &'static str,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut SamplerSettings),
    ) -> bool {
        let mut after = self.project.tracks.clone();
        let Some(track) = after.get_mut(index) else {
            return false;
        };
        let Some(Instrument::Sampler(sampler)) = Arc::make_mut(track).instrument.as_mut() else {
            return false;
        };
        change(sampler);
        self.set_tracks(after, label, coalesce, cx)
    }

    /// The slices `sampler` would get from its settings: at transients (from the waveform,
    /// once it is read) or in equal parts.
    fn make_slices(&self, sampler: &SamplerSettings) -> Vec<f32> {
        let (start, end) = (sampler.start, sampler.end);
        match sampler.slice_by {
            SliceBy::Equal => justice_dsp::transients::equal_slices(
                start,
                end,
                usize::from(sampler.slice_count),
                MAX_SLICES,
            ),
            SliceBy::Transients => {
                let Some(peaks) = self.waveforms.get(&sampler.sample) else {
                    return vec![start];
                };
                let (envelope, hop) = peaks.envelope();
                let onsets = justice_dsp::transients::onsets(
                    &envelope,
                    hop,
                    peaks.rate as f32,
                    sampler.slice_sensitivity,
                );
                justice_dsp::transients::slices_at(
                    &onsets,
                    peaks.frames,
                    start,
                    end,
                    peaks.rate as f32,
                    MAX_SLICES,
                )
            }
        }
    }

    /// Cuts track `index`'s sample again from its slice settings.
    pub(crate) fn reslice(&mut self, index: usize, coalesce: Coalesce, cx: &mut Context<'_, Self>) {
        let Some(sampler) = self.sampler_at(index) else {
            return;
        };
        let slices = self.make_slices(sampler);
        self.edit_sampler(index, msg("Slice Sample"), coalesce, cx, |sampler| {
            sampler.slices = slices;
        });
    }

    /// A slice knob (sensitivity, count), or Start and End with equal slices: the value and
    /// the slices it cuts change as one edit, so a whole drag is one undo step. `None` when
    /// `param` does not re-cut (it is set the usual way).
    pub(crate) fn set_param_and_reslice(
        &mut self,
        param: Param,
        value: f64,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> Option<bool> {
        let Param::Sampler(track, which) = param else {
            return None;
        };
        let index = self.project.tracks.iter().position(|t| t.id == track)?;
        let sampler = self.sampler_at(index)?;
        // Equal slices follow Start and End too; slices at hits keep their places.
        let label = match which {
            SamplerParam::Sensitivity | SamplerParam::Slices => msg("Slice Sample"),
            SamplerParam::Start | SamplerParam::End
                if sampler.slice && sampler.slice_by == SliceBy::Equal =>
            {
                if which == SamplerParam::Start {
                    msg("Set Sample Start")
                } else {
                    msg("Set Sample End")
                }
            }
            _ => return None,
        };
        let mut project = (*self.project).clone();
        param.set(&mut project, value).ok()?;
        let Some(Instrument::Sampler(changed)) = project.tracks[index].instrument.as_ref() else {
            return None;
        };
        let slices = self.make_slices(changed);
        let mut changed = changed.clone();
        changed.slices = slices;
        Some(self.edit_sampler(index, label, coalesce, cx, |sampler| *sampler = changed))
    }

    /// Turns slice mode on or off; the first time on, the sample is cut.
    pub(crate) fn toggle_slicing(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(sampler) = self.sampler_at(index) else {
            return;
        };
        let on = !sampler.slice;
        let slices = (on && sampler.slices.is_empty()).then(|| self.make_slices(sampler));
        let label = if on {
            msg("Slice Sample")
        } else {
            msg("Stop Slicing")
        };
        self.edit_sampler(index, label, Coalesce::No, cx, |sampler| {
            sampler.slice = on;
            if let Some(slices) = slices {
                sampler.slices = slices;
                // Nothing plays these slices yet, so they can start where the keyboard does.
                sampler.slice_key = Some(FIRST_SLICE_KEY);
            }
        });
        if on && let Some(sampler) = self.sampler_at(index) {
            let count = sampler.slices.len();
            let first = slice_key(sampler.first_slice_key(), 0);
            let last = slice_key(sampler.first_slice_key(), count.saturating_sub(1));
            self.notify_device(
                tr_format!("Sliced into {count}: {first} to {last} each play one slice. Drag a marker to move it; double-click to add or remove one.", count = count, first = first, last = last),
                cx,
            );
        }
    }

    /// Cuts at transients or into equal parts, and cuts again that way.
    pub(crate) fn set_slice_by(&mut self, index: usize, by: SliceBy, cx: &mut Context<'_, Self>) {
        if self.edit_sampler(index, msg("Slice Sample"), Coalesce::No, cx, |sampler| {
            sampler.slice_by = by;
        }) {
            self.reslice(index, Coalesce::WithPrevious, cx);
        }
    }

    /// Moves marker `marker` to `at` (a fraction of the sample), between its neighbours.
    pub(crate) fn move_slice_marker(
        &mut self,
        index: usize,
        marker: usize,
        at: f32,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        self.edit_sampler(index, msg("Move Slice"), coalesce, cx, |sampler| {
            let slices = &mut sampler.slices;
            if marker >= slices.len() {
                return;
            }
            let low = marker
                .checked_sub(1)
                .map_or(0.0, |previous| slices[previous] + MIN_SLICE);
            let high = slices.get(marker + 1).map_or(sampler.end, |next| *next) - MIN_SLICE;
            slices[marker] = at.clamp(low, high.max(low)).clamp(0.0, 0.999);
        })
    }

    /// A double-click on the waveform: removes the marker within `grab` of `at`, or adds
    /// one there. The last marker stays.
    pub(crate) fn toggle_slice_marker(
        &mut self,
        index: usize,
        at: f32,
        grab: f32,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(sampler) = self.sampler_at(index) else {
            return;
        };
        let near = marker_near(&sampler.slices, at, grab);
        if near.is_none() && sampler.slices.len() >= MAX_SLICES {
            self.notify_device(
                tr_format!(
                    "A sampler holds at most {slices} slices.",
                    slices = MAX_SLICES
                ),
                cx,
            );
            return;
        }
        let at = at.clamp(0.0, 0.999);
        match near {
            Some(_) if sampler.slices.len() <= 1 => {}
            Some(marker) => {
                self.edit_sampler(index, msg("Remove Slice"), Coalesce::No, cx, |sampler| {
                    sampler.slices.remove(marker);
                });
            }
            None => {
                self.edit_sampler(index, msg("Add Slice"), Coalesce::No, cx, |sampler| {
                    let place = sampler.slices.partition_point(|marker| *marker < at);
                    let clear =
                        |other: Option<&f32>| other.is_none_or(|m| (m - at).abs() >= MIN_SLICE);
                    if clear(sampler.slices.get(place))
                        && clear(place.checked_sub(1).and_then(|p| sampler.slices.get(p)))
                    {
                        sampler.slices.insert(place, at);
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    fn steady() -> justice_core::ClipTime {
        justice_core::ClipTime::steady(100.0)
    }

    use super::*;

    #[test]
    fn slices_play_one_after_another_in_the_samples_time() {
        // Two bars of 4/4 (7,680 ticks) cut in four, the first marker after a short silence.
        let times = slice_times(&[0.1, 0.35, 0.6, 0.85], 1.0, 7_680.0);
        assert_eq!(
            times,
            [(0, 1_920), (1_920, 1_920), (3_840, 1_920), (5_760, 1_152)]
        );
        assert!(slice_times(&[], 1.0, 7_680.0).is_empty());
        // A marker at the end still gives a note that can be stored.
        assert_eq!(slice_times(&[0.0, 1.0], 1.0, 960.0)[1], (960, 1));
    }

    #[test]
    fn hits_are_found_where_the_clip_plays_them() {
        // 100 frames a tick; the clip starts 1,000 frames into the file.
        let mut clip = AudioClip::new(ClipId::new(1), "Loop", 0, 100, "a.wav");
        clip.offset_frames = 1_000;
        let onsets = |_: &str| Some(vec![0, 1_000, 3_000, 3_050, 6_000, 10_950, 20_000]);
        // Not before the clip, on its start, right by its end or past it; near ones once.
        assert_eq!(
            hits_in_clip(&clip, &steady(), 2, onsets),
            Some(vec![20, 50])
        );
        // Twice as long: the hits come twice as late.
        clip.stretch = 2.0;
        clip.length_ticks = 200;
        assert_eq!(
            hits_in_clip(&clip, &steady(), 2, onsets),
            Some(vec![40, 100])
        );
        // Not read yet is not the same as no hits.
        assert_eq!(hits_in_clip(&clip, &steady(), 2, |_| None), None);
    }

    #[test]
    fn hits_come_from_the_take_that_plays() {
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 0, 100, "a.wav");
        clip.add_take(justice_core::AudioTake::at("Take 2", "b.wav", 0), None);
        clip.comp_range(50, 100, 0);
        // Take 2 plays first, then take 1 from tick 50.
        let onsets = |file: &str| {
            Some(match file {
                "a.wav" => vec![1_000, 7_000],
                _ => vec![2_000, 8_000],
            })
        };
        assert_eq!(
            hits_in_clip(&clip, &steady(), 2, onsets),
            Some(vec![20, 70])
        );
        assert!(sliced_sampler(&clip, &steady(), &[], 10_000, 48_000.0).is_none());
    }

    #[test]
    fn a_sliced_clip_keeps_its_timing_and_its_part_of_the_file() {
        // Frames 48,000 to 96,000 of a 192,000-frame file, played at half speed.
        let mut clip = AudioClip::new(ClipId::new(1), "Loop", 0, 960, "a.wav");
        clip.offset_frames = 48_000;
        clip.stretch = 2.0;
        let (sampler, notes) = sliced_sampler(
            &clip,
            &steady(),
            &[48_000, 72_000, 150_000],
            192_000,
            48_000.0,
        )
        .expect("one file");
        assert_eq!((sampler.start, sampler.end), (0.25, 0.5));
        assert_eq!(sampler.slices, [0.25, 0.375]);
        assert!(sampler.slice);
        assert_eq!(notes, [(0, 480), (480, 480)]);
    }

    #[test]
    fn the_nearest_marker_within_reach_is_grabbed() {
        let slices = [0.0, 0.3, 0.32, 0.8];
        assert_eq!(marker_near(&slices, 0.315, 0.02), Some(2));
        assert_eq!(marker_near(&slices, 0.5, 0.02), None);
        assert_eq!(slice_key(FIRST_SLICE_KEY, 0), "C4");
        assert_eq!(slice_key(48, 13), "C#4");
    }
}
