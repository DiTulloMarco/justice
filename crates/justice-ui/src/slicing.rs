//! The Sampler's slice mode: cutting its sample at transients or into equal parts, and
//! moving, adding and removing the markers on the device's waveform. Slice `i` plays on
//! key C4 + `i` (`justice_engine::sampler`).

use crate::app::Workspace;
use gpui::Context;
use justice_core::{
    Clip, ClipId, Coalesce, FIRST_SLICE_KEY, Instrument, MAX_SLICES, MidiClip, Note, NoteId, Param,
    SamplerParam, SamplerSettings, SliceBy,
};
use std::sync::Arc;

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

impl Workspace {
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
            self.notify_device("The sample is still being read: try again in a moment.", cx);
            return;
        };
        // Tuned up, a slice plays faster and is over sooner.
        let speed = 2.0_f64.powf(f64::from(sampler.tune) / 12.0);
        let ticks = seconds * self.ticks_per_second() / speed;
        let times = slice_times(&sampler.slices, sampler.end, ticks);
        let Some(end) = times.iter().map(|(start, length)| start + length).max() else {
            return;
        };
        let bar = self.ticks_per_bar().max(1);
        let length = end.div_ceil(bar).max(1) * bar;
        let position = self.transport.position(self.ticks_per_second()).max(0.0) as u64;
        let mut start = position / bar * bar;
        let clips = &self.project.tracks[index].clips;
        if clips
            .iter()
            .any(|clip| clip.start_tick() < start + length && start < clip.end_tick())
        {
            let last = clips.iter().map(Clip::end_tick).max().unwrap_or(0);
            start = last.div_ceil(bar) * bar;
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
        });
        let after = justice_core::arrange::add_clip(&self.project.tracks, index, clip);
        if self.set_tracks(after, "Clip from Slices", Coalesce::No, cx) {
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
        self.edit_sampler(index, "Slice Sample", coalesce, cx, |sampler| {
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
            SamplerParam::Sensitivity | SamplerParam::Slices => "Slice Sample",
            SamplerParam::Start | SamplerParam::End
                if sampler.slice && sampler.slice_by == SliceBy::Equal =>
            {
                if which == SamplerParam::Start {
                    "Set Sample Start"
                } else {
                    "Set Sample End"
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
        let label = if on { "Slice Sample" } else { "Stop Slicing" };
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
                format!("Sliced into {count}: {first} to {last} each play one slice. Drag a marker to move it; double-click to add or remove one."),
                cx,
            );
        }
    }

    /// Cuts at transients or into equal parts, and cuts again that way.
    pub(crate) fn set_slice_by(&mut self, index: usize, by: SliceBy, cx: &mut Context<'_, Self>) {
        if self.edit_sampler(index, "Slice Sample", Coalesce::No, cx, |sampler| {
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
        self.edit_sampler(index, "Move Slice", coalesce, cx, |sampler| {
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
            self.notify_device(format!("A sampler holds at most {MAX_SLICES} slices."), cx);
            return;
        }
        let at = at.clamp(0.0, 0.999);
        match near {
            Some(_) if sampler.slices.len() <= 1 => {}
            Some(marker) => {
                self.edit_sampler(index, "Remove Slice", Coalesce::No, cx, |sampler| {
                    sampler.slices.remove(marker);
                });
            }
            None => {
                self.edit_sampler(index, "Add Slice", Coalesce::No, cx, |sampler| {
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
    fn the_nearest_marker_within_reach_is_grabbed() {
        let slices = [0.0, 0.3, 0.32, 0.8];
        assert_eq!(marker_near(&slices, 0.315, 0.02), Some(2));
        assert_eq!(marker_near(&slices, 0.5, 0.02), None);
        assert_eq!(slice_key(FIRST_SLICE_KEY, 0), "C4");
        assert_eq!(slice_key(48, 13), "C#4");
    }
}
