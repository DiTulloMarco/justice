//! The drum editor's pads and pattern commands: what its menus and buttons do. The grid
//! itself is `step_grid.rs`.
//!
//! **Kits** are folders of samples in the library and the linked folders: one with files, or
//! folders of files, named after at least three of the built-in sounds ("Kick 01", "BD",
//! "Snares"). Loading one
//! puts each file on the pad of its sound, so a pattern keeps playing on the new kit; files
//! of other sounds (a cowbell) become pads of their own.

use crate::{
    app::{Drag, Workspace},
    menu::{MenuAction, MenuItem, MenuKind},
    piano_roll::Target,
    places::{Entry, Place},
    samples::SampleFile,
    text_input::{TextEdit, TextTarget},
};
use gpui::{Context, Pixels, Point};
use justice_core::{
    CHOKE_GROUPS, Clip, ClipId, Coalesce, DrumPad, DrumSettings, DrumSound, Edit, Instrument,
    MAX_DRUM_PADS, MidiClip, Note, Param, Track, TrackId, patterns,
    swing::{Swing, SwingStep},
};
use justice_i18n::{msg, tr, tr_format};
use std::{path::PathBuf, sync::Arc};

/// The length of one step of the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum StepSize {
    #[default]
    Sixteenth,
    ThirtySecond,
    EighthTriplet,
}

impl StepSize {
    pub(crate) const ALL: [Self; 3] = [Self::Sixteenth, Self::ThirtySecond, Self::EighthTriplet];

    pub(crate) const fn ticks(self) -> u64 {
        match self {
            Self::Sixteenth => justice_core::TICKS_PER_QUARTER / 4,
            Self::ThirtySecond => justice_core::TICKS_PER_QUARTER / 8,
            Self::EighthTriplet => justice_core::TICKS_PER_QUARTER / 3,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Sixteenth => "1/16",
            Self::ThirtySecond => "1/32",
            Self::EighthTriplet => "1/8T",
        }
    }
}

/// What the drum editor's menus do. Pads are by their place in the kit.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DrumAction {
    Step(StepSize),
    /// The built-in sounds, or the kit at this place in the list.
    Kit(Option<usize>),
    LinkFolder,
    Rename(usize),
    Duplicate(usize),
    Delete(usize),
    ClearSample(usize),
    /// A step on every `n`th step of the pad's row.
    Fill(usize, u64),
    Shift(usize, i64),
    ClearRow(usize),
    Choke(usize, Option<u8>),
}

/// A folder of samples that can be loaded as a kit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Kit {
    pub name: String,
    /// The library or linked folder it is in.
    pub place: String,
    pub path: PathBuf,
}

/// How far kits are looked for: folders below a place, folders in all, kits listed.
const KIT_DEPTH: usize = 3;
const KIT_FOLDERS: usize = 300;
const KITS_LISTED: usize = 30;
/// A folder is a kit when its files name this many different drum sounds.
const KIT_SOUNDS: usize = 3;
/// Pointer travel over the whole range of the swing.
const SWING_TRAVEL: f32 = 150.0;

/// The built-in sound a sample's name stands for ("BD 02" is a kick), if any.
fn sound_named(name: &str) -> Option<DrumSound> {
    let text = name.to_lowercase();
    // "BD02" and "bd_02" are both "bd".
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| !word.is_empty())
        .collect();
    let is = |names: &[&str]| words.iter().any(|word| names.contains(word));
    let has = |part: &str| words.iter().any(|word| word.contains(part));
    let hat = words
        .iter()
        .any(|word| word.ends_with("hat") || word.ends_with("hats"))
        || is(&["hh"]);
    let tom = words.iter().any(|word| word.starts_with("tom")) || is(&["lowtom", "hightom"]);
    if (hat && has("open")) || is(&["oh", "ohh"]) {
        Some(DrumSound::OpenHat)
    } else if hat || is(&["ch", "chh"]) {
        Some(DrumSound::ClosedHat)
    } else if is(&["rim", "rimshot", "rs", "sidestick"]) {
        Some(DrumSound::Rim)
    } else if has("clap") || is(&["cp"]) {
        Some(DrumSound::Clap)
    } else if has("snare") || is(&["sd", "sn"]) {
        Some(DrumSound::Snare)
    } else if has("kick") || is(&["bd", "bassdrum"]) {
        Some(DrumSound::Kick)
    } else if (tom && is(&["high", "hi", "hightom"])) || is(&["ht"]) {
        Some(DrumSound::HighTom)
    } else if (tom && is(&["low", "lo", "lowtom"])) || is(&["lt"]) {
        Some(DrumSound::LowTom)
    } else {
        None
    }
}

/// A sample of a kit and the sound it is for, if its name or its folder's says one.
type KitFile = (SampleFile, Option<DrumSound>);

/// The samples of a kit's folder: its own, then those in its folders named after a sound
/// ("Kicks"), where a file's own name still says more ("Hats/Open 2" is an open hat).
fn kit_files(entries: &[Entry]) -> Vec<KitFile> {
    let own = entries.iter().filter_map(|entry| match entry {
        Entry::Sample(sample) => Some((sample.clone(), sound_named(&sample.name))),
        Entry::Folder { .. } => None,
    });
    let sorted = entries.iter().flat_map(|entry| match entry {
        Entry::Folder { name, path } => sound_named(name).map_or_else(Vec::new, |sound| {
            crate::places::list(path)
                .into_iter()
                .filter_map(|entry| match entry {
                    Entry::Sample(sample) => {
                        let named = sound_named(&format!("{name} {}", sample.name));
                        Some((sample, named.or(Some(sound))))
                    }
                    Entry::Folder { .. } => None,
                })
                .collect()
        }),
        Entry::Sample(_) => Vec::new(),
    });
    own.chain(sorted).collect()
}

/// The kits in `places`, by place then name.
fn find_kits(places: &[Place]) -> Vec<Kit> {
    let mut kits = Vec::new();
    let mut folders = 0;
    for place in places {
        let mut found = Vec::new();
        let mut pending = vec![(place.path.clone(), 0)];
        while let Some((folder, depth)) = pending.pop() {
            folders += 1;
            if folders > KIT_FOLDERS {
                break;
            }
            let entries = crate::places::list(&folder);
            let mut sounds: Vec<DrumSound> = Vec::new();
            for (_, sound) in kit_files(&entries) {
                if let Some(sound) = sound.filter(|sound| !sounds.contains(sound)) {
                    sounds.push(sound);
                }
            }
            for entry in entries {
                if let Entry::Folder { path, .. } = entry
                    && depth < KIT_DEPTH
                {
                    pending.push((path, depth + 1));
                }
            }
            if sounds.len() >= KIT_SOUNDS {
                found.push(Kit {
                    name: crate::places::folder_name(&folder),
                    place: place.name.clone(),
                    path: folder,
                });
            }
        }
        found.sort_by_key(|kit| kit.name.to_lowercase());
        kits.extend(found);
    }
    kits.truncate(KITS_LISTED);
    kits
}

/// Which file each pad plays, and the files that become new pads, as places in `files`.
/// A sound's first pad takes the first file named after it; files of other sounds go to
/// the pads that are not on a built-in sound's note, then to new pads.
fn plan_kit(pads: &[DrumPad], files: &[KitFile]) -> (Vec<Option<usize>>, Vec<usize>) {
    let mut others = (0..files.len()).filter(|&file| files[file].1.is_none());
    let plays = pads
        .iter()
        .map(|pad| {
            if is_factory(pad) {
                files
                    .iter()
                    .position(|(_, sound)| *sound == Some(pad.sound))
            } else {
                others.next()
            }
        })
        .collect();
    let room = MAX_DRUM_PADS.saturating_sub(pads.len());
    (plays, others.take(room).collect())
}

/// Whether a pad is on its built-in sound's own note, as in the factory kit.
fn is_factory(pad: &DrumPad) -> bool {
    pad.pitch == pad.sound.pitch()
}

/// A note no pad has yet: from the kick's up, then below it.
pub(crate) fn free_pitch(taken: &[DrumPad]) -> Option<u8> {
    (DrumSound::Kick.pitch()..=127)
        .chain((0..DrumSound::Kick.pitch()).rev())
        .find(|pitch| taken.iter().all(|pad| pad.pitch != *pitch))
}

/// A name no pad has yet: "Kick 2" after "Kick".
fn free_name(name: &str, taken: &[DrumPad]) -> String {
    let base = name
        .rsplit_once(' ')
        .filter(|(_, n)| n.parse::<u32>().is_ok())
        .map_or(name, |(base, _)| base);
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| taken.iter().all(|pad| pad.name != *name))
        .unwrap_or_else(|| name.to_owned())
}

/// `param` once pad `removed` of `track` is gone: `None` for that pad's own, one pad lower
/// for the pads after it.
fn without_pad(param: Param, track: TrackId, removed: usize) -> Option<Param> {
    match param {
        Param::Drum(id, pad, control) if id == track => {
            let removed = removed as u8;
            match pad.cmp(&removed) {
                std::cmp::Ordering::Less => Some(param),
                std::cmp::Ordering::Equal => None,
                std::cmp::Ordering::Greater => Some(Param::Drum(id, pad - 1, control)),
            }
        }
        other => Some(other),
    }
}

/// Takes a pad out of a drum track, with its steps in every clip and its automation.
fn remove_pad(track: &mut Track, pad: usize) -> bool {
    let id = track.id;
    let Some(Instrument::Drums(drums)) = track.instrument.as_mut() else {
        return false;
    };
    if drums.pads.len() < 2 || pad >= drums.pads.len() {
        return false;
    }
    let pitch = drums.pads.remove(pad).pitch;
    for clip in &mut track.clips {
        if let Clip::Midi(midi) = clip
            && midi.notes.iter().any(|note| note.pitch == pitch)
        {
            midi.notes = Arc::new(patterns::clear_row(&midi.notes, pitch));
        }
    }
    track.automation = std::mem::take(&mut track.automation)
        .into_iter()
        .filter_map(|mut lane| {
            lane.param = without_pad(lane.param, id, pad)?;
            Some(lane)
        })
        .collect();
    true
}

/// The pads that go when a kit is chosen that has nothing for them (`plays`, by pad): with a
/// sample, off the built-in sounds' notes, and nothing that would be lost with it: no step
/// in any clip, no automation and no controller (nor on a later pad). They came with another
/// kit.
fn left_over(
    track: &Track,
    map: &[justice_core::MidiMapping],
    has_file: impl Fn(usize) -> bool,
) -> Vec<usize> {
    let Some(Instrument::Drums(drums)) = &track.instrument else {
        return Vec::new();
    };
    let used = |pad: usize, pitch: u8| {
        let its = |param: Param| matches!(param, Param::Drum(id, one, _) if id == track.id && usize::from(one) == pad);
        track.automation.iter().any(|lane| its(lane.param))
            // A controller on a later pad too: it would turn the pad that takes its place.
            || map.iter().any(|mapping| {
                matches!(mapping.param, Param::Drum(id, one, _)
                    if id == track.id && usize::from(one) >= pad)
            })
            || track.clips.iter().any(|clip| {
                matches!(clip, Clip::Midi(midi)
                    if midi.notes.iter().any(|note| note.pitch == pitch))
            })
    };
    (0..drums.pads.len())
        .filter(|&index| {
            let pad = &drums.pads[index];
            pad.sample.is_some() && !is_factory(pad) && !has_file(index) && !used(index, pad.pitch)
        })
        .collect()
}

/// The start of the first clip after `start` on a track.
fn next_start(track: &Track, start: u64) -> Option<u64> {
    track
        .clips
        .iter()
        .map(Clip::start_tick)
        .filter(|&at| at > start)
        .min()
}

impl Workspace {
    /// The pad the velocity lane and the fields under the grid are for.
    pub(crate) fn chosen_pad(&self) -> Option<usize> {
        let (_, _, drums) = self.step_clip()?;
        Some(self.sequencer.pad.min(drums.pads.len().saturating_sub(1)))
    }

    pub(crate) fn choose_pad(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        if self.sequencer.pad != pad {
            self.sequencer.pad = pad;
            cx.notify();
        }
    }

    /// Changes the open pattern's drum machine as one undo step.
    fn edit_drums(
        &mut self,
        label: &'static str,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut DrumSettings),
    ) -> bool {
        let Some((index, _, _)) = self.step_clip() else {
            return false;
        };
        let mut after = self.project.tracks.clone();
        let Some(Instrument::Drums(drums)) = Arc::make_mut(&mut after[index]).instrument.as_mut()
        else {
            return false;
        };
        change(drums);
        self.set_tracks(after, label, Coalesce::No, cx)
    }

    /// Changes one pad of the open pattern's kit.
    fn edit_pad(
        &mut self,
        pad: usize,
        label: &'static str,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&mut DrumPad),
    ) {
        let Some(target) = self.sequencer.target else {
            return;
        };
        if let Some(edit) = patterns::pad_edit(&self.project, target.track, pad, label, change) {
            self.commit(edit, Coalesce::No, cx);
        }
    }

    pub(crate) fn mute_pad(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        self.edit_pad(pad, msg("Mute Pad"), cx, |pad| pad.mute = !pad.mute);
    }

    pub(crate) fn solo_pad(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        self.edit_pad(pad, msg("Solo Pad"), cx, |pad| pad.solo = !pad.solo);
    }

    /// Types a new name for a pad.
    pub(crate) fn rename_pad(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        let Some((target, name)) =
            self.sequencer
                .target
                .zip(self.step_clip().and_then(|(_, _, drums)| {
                    drums.pads.get(pad).map(|settings| settings.name.clone())
                }))
        else {
            return;
        };
        self.finish_text(true, cx);
        self.sequencer.pad = pad;
        self.text_edit = Some(TextEdit::new(
            TextTarget::PadName(target.track, pad),
            name,
            true,
        ));
        cx.notify();
    }

    /// The end of typing a pad's name.
    pub(crate) fn finish_pad_name(
        &mut self,
        track: TrackId,
        pad: usize,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let name = text.trim();
        if name.is_empty() {
            return;
        }
        if let Some(edit) =
            patterns::pad_edit(&self.project, track, pad, msg("Rename Pad"), |pad| {
                name.clone_into(&mut pad.name);
            })
        {
            self.commit(edit, Coalesce::No, cx);
        }
    }

    /// "+ Pad": one more pad on a free note, on a built-in sound until a sample is dropped.
    pub(crate) fn add_pad(&mut self, cx: &mut Context<'_, Self>) {
        let mut added = None;
        self.edit_drums(msg("Add Pad"), cx, |drums| {
            if drums.pads.len() >= MAX_DRUM_PADS {
                return;
            }
            let Some(pitch) = free_pitch(&drums.pads) else {
                return;
            };
            // Whatever built-in sound is not in the kit any more, else another kick.
            let missing = DrumSound::ALL
                .into_iter()
                .find(|sound| drums.pad_for(sound.pitch()).is_none());
            let pad = match missing {
                Some(sound) => DrumPad::new(sound),
                None => DrumPad {
                    name: tr_format!("Pad {n}", n = drums.pads.len() + 1),
                    pitch,
                    ..DrumPad::new(DrumSound::Kick)
                },
            };
            drums.pads.push(pad);
            added = Some(drums.pads.len() - 1);
        });
        if let Some(pad) = added {
            self.choose_pad(pad, cx);
        }
    }

    fn duplicate_pad(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        let mut added = None;
        self.edit_drums(msg("Duplicate Pad"), cx, |drums| {
            if drums.pads.len() < MAX_DRUM_PADS
                && let Some(pitch) = free_pitch(&drums.pads)
                && let Some(original) = drums.pads.get(pad)
            {
                let copy = DrumPad {
                    name: free_name(&original.name, &drums.pads),
                    pitch,
                    ..original.clone()
                };
                drums.pads.push(copy);
                added = Some(drums.pads.len() - 1);
            }
        });
        if let Some(pad) = added {
            self.choose_pad(pad, cx);
        }
    }

    fn delete_pad(&mut self, pad: usize, cx: &mut Context<'_, Self>) {
        let Some((index, _, _)) = self.step_clip() else {
            return;
        };
        let mut after = self.project.tracks.clone();
        let track = Arc::make_mut(&mut after[index]);
        let id = track.id;
        if !remove_pad(track, pad) {
            return;
        }
        // Hardware knobs keep turning the pad they were set to.
        let before = self.project.midi_map.clone();
        let map: Vec<_> = before
            .iter()
            .filter_map(|mapping| {
                Some(justice_core::MidiMapping {
                    param: without_pad(mapping.param, id, pad)?,
                    ..*mapping
                })
            })
            .collect();
        self.set_tracks(after, msg("Delete Pad"), Coalesce::No, cx);
        if map != before {
            self.commit(
                Edit::SetMidiMap {
                    label: msg("Delete Pad"),
                    before,
                    after: map,
                },
                Coalesce::No,
                cx,
            );
        }
        if self.sequencer.pad >= pad {
            self.sequencer.pad = self.sequencer.pad.saturating_sub(1);
        }
        cx.notify();
    }

    /// Puts a kit on the pads (see the module's notes), each at its neutral level, tune,
    /// decay and pan. `None`: the built-in sounds.
    fn load_kit(&mut self, kit: Option<usize>, cx: &mut Context<'_, Self>) {
        let files = match kit {
            Some(index) => match self.sequencer.kits.get(index) {
                Some(kit) => kit_files(&crate::places::list(&kit.path)),
                None => return,
            },
            None => Vec::new(),
        };
        let Some((index, _, drums)) = self.step_clip() else {
            return;
        };
        let (plays, new) = plan_kit(&drums.pads, &files);
        let map = &self.project.midi_map;
        let gone = left_over(&self.project.tracks[index], map, |pad| plays[pad].is_some());
        // Only the files that are played are copied into the project.
        let mut source = |this: &mut Self, file: usize| {
            let source = this.import_sample(&files[file].0, cx);
            this.forget_sample(&source);
            (source, files[file].0.name.clone())
        };
        let plays: Vec<_> = plays
            .into_iter()
            .map(|file| file.map(|file| source(self, file)))
            .collect();
        let new: Vec<_> = new.into_iter().map(|file| source(self, file)).collect();
        let mut after = self.project.tracks.clone();
        let track = Arc::make_mut(&mut after[index]);
        if let Some(Instrument::Drums(drums)) = track.instrument.as_mut() {
            for (pad, file) in drums.pads.iter_mut().zip(plays) {
                let neutral = DrumPad {
                    pitch: pad.pitch,
                    choke: pad.choke,
                    ..DrumPad::new(pad.sound)
                };
                match file {
                    Some((source, name)) => {
                        *pad = DrumPad {
                            sample: Some(source),
                            name,
                            ..neutral
                        }
                    }
                    None if is_factory(pad) => *pad = neutral,
                    // A pad of the user's own that the kit has nothing for stays.
                    None => {}
                }
            }
            for (source, name) in new {
                if let Some(pitch) = free_pitch(&drums.pads) {
                    drums.pads.push(DrumPad {
                        sample: Some(source),
                        name,
                        pitch,
                        ..DrumPad::new(DrumSound::Kick)
                    });
                }
            }
        }
        // From the last, so that the places before stay right.
        for &pad in gone.iter().rev() {
            remove_pad(track, pad);
        }
        self.set_tracks(after, msg("Load Kit"), Coalesce::No, cx);
    }

    /// Looks for kits: when their menu opens, so new folders are in it.
    pub(crate) fn find_drum_kits(&mut self) {
        self.sequencer.kits = find_kits(&crate::places::places(&self.browser_settings));
    }

    /// Changes the notes of a pad's row.
    fn edit_row(
        &mut self,
        pad: usize,
        label: &'static str,
        cx: &mut Context<'_, Self>,
        change: impl FnOnce(&MidiClip, u8, &mut dyn FnMut() -> u64) -> Vec<Note>,
    ) {
        let Some((_, clip, drums)) = self.step_clip() else {
            return;
        };
        let (Some(target), Some(pitch)) = (
            self.sequencer.target,
            drums.pads.get(pad).map(|pad| pad.pitch),
        ) else {
            return;
        };
        let clip = clip.clone();
        let mut next = || Arc::make_mut(&mut self.project).alloc_id();
        let notes = change(&clip, pitch, &mut next);
        self.set_clip_notes(target, notes, label, Coalesce::No, cx);
        self.choose_pad(pad, cx);
    }

    /// Makes the open pattern `length` ticks long, playing `notes`; refused with a notice
    /// when the next clip is in the way.
    fn set_pattern(
        &mut self,
        notes: Arc<Vec<Note>>,
        length: u64,
        label: &'static str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((index, clip, _)) = self.step_clip() else {
            return;
        };
        let Some(target) = self.sequencer.target else {
            return;
        };
        let (start, was, before) = (clip.start_tick, clip.length_ticks, Arc::clone(&clip.notes));
        if length == was && *notes == *before {
            return;
        }
        if length > was
            && next_start(&self.project.tracks[index], start)
                .is_some_and(|next| start + length > next)
        {
            self.notify_user(
                tr(
                    "There is no room for a longer pattern: another clip starts before its end. \
                    Move that clip away first.",
                )
                .to_owned(),
                cx,
            );
            return;
        }
        self.commit(
            Edit::SetNotes {
                track: target.track,
                clip: target.clip,
                label,
                before,
                after: notes,
                length: (was, length),
            },
            Coalesce::No,
            cx,
        );
    }

    /// The pattern as long as `bars`; steps past a shorter end are kept, not played.
    pub(crate) fn set_pattern_bars(&mut self, bars: u64, cx: &mut Context<'_, Self>) {
        if let Some((_, clip, _)) = self.step_clip() {
            // Bars where the pattern starts, each as long as its own.
            let length = self.transport.map().bars_from(clip.start_tick, bars.max(1));
            let notes = Arc::clone(&clip.notes);
            self.set_pattern(notes, length, msg("Set Pattern Length"), cx);
        }
    }

    /// Twice the pattern, one after the other.
    pub(crate) fn double_pattern(&mut self, cx: &mut Context<'_, Self>) {
        let Some((_, clip, _)) = self.step_clip() else {
            return;
        };
        let (notes, length) = (Arc::clone(&clip.notes), clip.length_ticks);
        let (notes, length) = patterns::double(&notes, length, || {
            Arc::make_mut(&mut self.project).alloc_id()
        });
        self.set_pattern(Arc::new(notes), length, msg("Double Pattern"), cx);
    }

    fn set_swing(&mut self, swing: Swing, coalesce: Coalesce, cx: &mut Context<'_, Self>) -> bool {
        let Some(target) = self.sequencer.target else {
            return false;
        };
        let Some(edit) = patterns::swing_edit(&self.project, target.track, target.clip, swing)
        else {
            return false;
        };
        self.commit(edit, coalesce, cx);
        true
    }

    fn swing(&self) -> Option<Swing> {
        self.step_clip().map(|(_, clip, _)| clip.swing)
    }

    /// A press on the swing: a drag changes it, a double-click plays straight again.
    pub(crate) fn press_swing(
        &mut self,
        at: Point<Pixels>,
        clicks: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(swing) = self.swing() else {
            return;
        };
        if clicks >= 2 {
            self.set_swing(
                Swing {
                    amount: 0.0,
                    ..swing
                },
                Coalesce::No,
                cx,
            );
        } else {
            self.drag = Some(Drag::Swing {
                from: at,
                start: swing.amount,
                committed: false,
            });
        }
    }

    /// Up or right is more swing, in whole percent.
    pub(crate) fn drag_swing(&mut self, to: Point<Pixels>, cx: &mut Context<'_, Self>) {
        let (
            Some(Drag::Swing {
                from,
                start,
                committed,
            }),
            Some(swing),
        ) = (self.drag, self.swing())
        else {
            return;
        };
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let amount = swing_at(start, f32::from(from.y - to.y) + f32::from(to.x - from.x));
        let changed = self.set_swing(Swing { amount, ..swing }, coalesce, cx);
        self.drag = Some(Drag::Swing {
            from,
            start,
            committed: committed || changed,
        });
    }

    /// The other step for the swing to work on.
    pub(crate) fn toggle_swing_step(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(swing) = self.swing() {
            let step = match swing.step {
                SwingStep::Sixteenth => SwingStep::Eighth,
                SwingStep::Eighth => SwingStep::Sixteenth,
            };
            self.set_swing(Swing { step, ..swing }, Coalesce::No, cx);
        }
    }

    /// Opens a drum track in the drum editor: its pattern at the playhead, else its first.
    pub(crate) fn edit_drum_track(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.select_track(index, cx);
        self.sequencer.target = None;
        let tab = crate::panels::PanelId::Sequencer;
        self.open_editor_height(tab);
        self.panels.show(tab);
        // The next frame aims it at a pattern (`aim_sequencer`).
        cx.notify();
    }

    /// An empty two-bar pattern at the start of a drum track that has none.
    pub(crate) fn add_first_pattern(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let next = self
            .project
            .tracks
            .get(index)
            .and_then(|track| track.clips.iter().map(justice_core::Clip::start_tick).min());
        let length = crate::clips::new_clip_length(self.transport.map(), 0, next);
        if length == 0 {
            return;
        }
        let id = ClipId::new(Arc::make_mut(&mut self.project).alloc_id());
        let mut after = self.project.tracks.clone();
        let Some(slot) = after.get_mut(index) else {
            return;
        };
        let track = slot.id;
        Arc::make_mut(slot)
            .clips
            .push(Clip::Midi(MidiClip::new(id, "Pattern", 0, length)));
        if self.set_tracks(after, msg("Add Pattern"), Coalesce::No, cx) {
            self.sequencer.target = Some(Target { track, clip: id });
        }
        cx.notify();
    }

    pub(crate) fn run_drum_action(&mut self, action: DrumAction, cx: &mut Context<'_, Self>) {
        let step = self.sequencer.step.ticks();
        match action {
            DrumAction::Step(size) => self.sequencer.step = size,
            DrumAction::Kit(kit) => self.load_kit(kit, cx),
            DrumAction::LinkFolder => self.prompt_link_folder(cx),
            DrumAction::Rename(pad) => self.rename_pad(pad, cx),
            DrumAction::Duplicate(pad) => self.duplicate_pad(pad, cx),
            DrumAction::Delete(pad) => self.delete_pad(pad, cx),
            DrumAction::ClearSample(pad) => {
                if let Some((index, _, _)) = self.step_clip() {
                    self.clear_pad_sample(index, pad, cx);
                }
            }
            DrumAction::Fill(pad, every) => {
                self.edit_row(pad, msg("Fill Steps"), cx, |clip, pitch, next| {
                    patterns::fill_row(
                        &clip.notes,
                        pitch,
                        step,
                        every,
                        clip.length_ticks,
                        crate::step_grid::STEP_VELOCITY,
                        next,
                    )
                });
            }
            DrumAction::Shift(pad, by) => {
                self.edit_row(pad, msg("Shift Steps"), cx, |clip, pitch, _| {
                    patterns::shift_row(&clip.notes, pitch, step, clip.length_ticks, by)
                });
            }
            DrumAction::ClearRow(pad) => {
                self.edit_row(pad, msg("Clear Steps"), cx, |clip, pitch, _| {
                    patterns::clear_row(&clip.notes, pitch)
                });
            }
            DrumAction::Choke(pad, group) => {
                if let Some(target) = self.sequencer.target
                    && let Some(edit) =
                        patterns::choke_edit(&self.project, target.track, pad, group)
                {
                    self.commit(edit, Coalesce::No, cx);
                }
            }
        }
        cx.notify();
    }

    /// The items of the drum editor's menus.
    pub(crate) fn drum_menu(&self, kind: MenuKind) -> Vec<MenuItem> {
        let choice = |label: String, checked: bool, action| MenuItem {
            swatch: None,
            label: label.into(),
            hint: None,
            checked,
            separated: false,
            enabled: true,
            command: false,
            action: MenuAction::Drums(action),
        };
        let command = |label: &'static str, separated: bool, enabled: bool, action| MenuItem {
            swatch: None,
            label: label.into(),
            hint: None,
            checked: false,
            separated,
            enabled,
            command: true,
            action: MenuAction::Drums(action),
        };
        let Some((_, _, drums)) = self.step_clip() else {
            return Vec::new();
        };
        match kind {
            MenuKind::DrumStep => StepSize::ALL
                .into_iter()
                .map(|size| {
                    choice(
                        size.label().to_owned(),
                        self.sequencer.step == size,
                        DrumAction::Step(size),
                    )
                })
                .collect(),
            MenuKind::DrumKit => {
                let mut items = vec![
                    // Not a choice: what choosing one does.
                    command(
                        tr("A kit replaces every pad's sound:"),
                        false,
                        false,
                        DrumAction::Kit(None),
                    ),
                    command(tr("Built-in sounds"), false, true, DrumAction::Kit(None)),
                ];
                items.extend(
                    self.sequencer
                        .kits
                        .iter()
                        .enumerate()
                        .map(|(index, kit)| MenuItem {
                            swatch: None,
                            label: kit.name.clone().into(),
                            hint: (kit.place != kit.name).then(|| tr_place(&kit.place).into()),
                            separated: index == 0,
                            ..command("", false, true, DrumAction::Kit(Some(index)))
                        }),
                );
                items.push(command(
                    tr("Link a folder of kits…"),
                    true,
                    true,
                    DrumAction::LinkFolder,
                ));
                items
            }
            MenuKind::DrumChoke(pad) => {
                let group = drums.pads.get(pad).and_then(|pad| pad.choke);
                std::iter::once((tr("None").to_owned(), None))
                    .chain((1..=CHOKE_GROUPS).map(|n| (tr_format!("Group {n}", n = n), Some(n))))
                    .map(|(label, choke)| {
                        choice(label, group == choke, DrumAction::Choke(pad, choke))
                    })
                    .collect()
            }
            MenuKind::DrumPad(pad) => {
                let sampled = drums.pads.get(pad).is_some_and(|pad| pad.sample.is_some());
                let room = drums.pads.len() < MAX_DRUM_PADS;
                vec![
                    command(tr("Rename Pad"), false, true, DrumAction::Rename(pad)),
                    command(tr("Duplicate Pad"), false, room, DrumAction::Duplicate(pad)),
                    command(
                        tr("Back to the built-in sound"),
                        false,
                        sampled,
                        DrumAction::ClearSample(pad),
                    ),
                    command(tr("Fill every step"), true, true, DrumAction::Fill(pad, 1)),
                    command(
                        tr("Fill every 2nd step"),
                        false,
                        true,
                        DrumAction::Fill(pad, 2),
                    ),
                    command(
                        tr("Fill every 4th step"),
                        false,
                        true,
                        DrumAction::Fill(pad, 4),
                    ),
                    command(tr("Shift left"), false, true, DrumAction::Shift(pad, -1)),
                    command(tr("Shift right"), false, true, DrumAction::Shift(pad, 1)),
                    command(tr("Clear steps"), false, true, DrumAction::ClearRow(pad)),
                    command(
                        tr("Delete Pad"),
                        true,
                        drums.pads.len() > 1,
                        DrumAction::Delete(pad),
                    ),
                ]
            }
            _ => Vec::new(),
        }
    }
}

/// A place's name as shown: the library's is Justice's own word, a folder's is not.
fn tr_place(name: &str) -> String {
    if name == "Library" {
        tr("Library").to_owned()
    } else {
        name.to_owned()
    }
}

/// The swing after dragging `travel` pixels from `start`, in whole percent.
fn swing_at(start: f32, travel: f32) -> f32 {
    let amount = start + travel / SWING_TRAVEL * Swing::MAX;
    ((amount * 100.0).round() / 100.0).clamp(0.0, Swing::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{AutomationLane, DrumParam, NoteId, TrackKind};

    fn file(name: &str) -> KitFile {
        let sample = SampleFile {
            name: name.to_owned(),
            kind: "wav".to_owned(),
            path: PathBuf::from(format!("/kit/{name}.wav")),
        };
        (sample, sound_named(name))
    }

    #[test]
    fn samples_are_known_by_their_names() {
        for (name, sound) in [
            ("Kick", DrumSound::Kick),
            ("BD02", DrumSound::Kick),
            ("808_Snare_01", DrumSound::Snare),
            ("Handclap", DrumSound::Clap),
            ("Closed Hat", DrumSound::ClosedHat),
            ("HiHat 3", DrumSound::ClosedHat),
            ("CH", DrumSound::ClosedHat),
            ("Hi-Hat Open", DrumSound::OpenHat),
            ("OH-1", DrumSound::OpenHat),
            ("Low Tom", DrumSound::LowTom),
            ("Tom Hi", DrumSound::HighTom),
            ("Snare Rim", DrumSound::Rim),
        ] {
            assert_eq!(sound_named(name), Some(sound), "{name}");
        }
        for name in ["Cowbell", "Custom", "Ride", "Shaker", "Trimmed", "Chord"] {
            assert_eq!(sound_named(name), None, "{name}");
        }
    }

    #[test]
    fn a_kit_goes_on_the_pads_of_its_sounds() {
        let pads = DrumSettings::default().pads;
        let files = [file("BD 1"), file("BD 2"), file("Cowbell"), file("Snare")];
        let (plays, new) = plan_kit(&pads, &files);
        assert_eq!(plays[0], Some(0), "the first kick");
        assert_eq!(plays[1], Some(3));
        assert!(plays[2..].iter().all(Option::is_none));
        assert_eq!(new, [2], "not the second kick");
    }

    #[test]
    fn other_sounds_go_to_the_added_pads_first_and_never_past_sixteen() {
        let mut pads = DrumSettings::default().pads;
        pads.push(DrumPad {
            pitch: 60,
            ..DrumPad::new(DrumSound::Kick)
        });
        let files: Vec<_> = (0..20).map(|n| file(&format!("Perc {n}"))).collect();
        let (plays, new) = plan_kit(&pads, &files);
        assert_eq!(plays[8], Some(0));
        assert_eq!(new, (1..8).collect::<Vec<_>>());
    }

    #[test]
    fn a_new_kit_takes_the_unused_pads_of_the_one_before_with_it() {
        let mut track = Track::new(TrackId::new(1), "Drums", TrackKind::Instrument);
        let mut drums = DrumSettings::default();
        for (pitch, sample) in [(60, Some("bell.wav")), (61, Some("clave.wav")), (62, None)] {
            drums.pads.push(DrumPad {
                pitch,
                sample: sample.map(str::to_owned),
                ..DrumPad::new(DrumSound::Kick)
            });
        }
        track.instrument = Some(Instrument::Drums(drums));
        let mut clip = MidiClip::new(ClipId::new(2), "Beat", 0, 960);
        Arc::make_mut(&mut clip.notes).push(Note::new(NoteId::new(3), 61, 100, 0, 240));
        track.clips.push(Clip::Midi(clip));
        // The bell has no steps; the clave has one, and the last is the built-in sound.
        assert_eq!(left_over(&track, &[], |_| false), [8]);
        assert!(left_over(&track, &[], |pad| pad == 8).is_empty());
    }

    #[test]
    fn only_folders_that_name_several_drums_are_kits() {
        let root = std::env::temp_dir().join(format!("justice-kits-{}", std::process::id()));
        let put = |folder: &str, names: &[&str]| {
            let folder = root.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            for name in names {
                std::fs::write(folder.join(format!("{name}.wav")), b"").unwrap();
            }
        };
        put("Kits/Dusty", &["Kick", "Snare", "Closed Hat"]);
        put("Loose/More", &["Kick 1", "Kick 2", "Kick 3"]);
        // Sorted by sound, as sample packs are.
        put("Pack/- KICKS", &["Deep", "Snare-like"]);
        put("Pack/_(Snares)", &["Fat"]);
        put("Pack/Hats", &["Tight", "Open 2"]);
        put("Pack/Loops", &["Kick loop"]);
        let place = Place {
            path: root.clone(),
            name: "Mine".to_owned(),
            linked: true,
        };
        let names: Vec<_> = find_kits(&[place])
            .into_iter()
            .map(|kit| kit.name)
            .collect();
        let pack = kit_files(&crate::places::list(&root.join("Pack")));
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(names, ["Dusty", "Pack"]);
        let sound = |name: &str| pack.iter().find(|(file, _)| file.name == name).map(|f| f.1);
        assert_eq!(sound("Deep"), Some(Some(DrumSound::Kick)));
        assert_eq!(sound("Tight"), Some(Some(DrumSound::ClosedHat)));
        assert_eq!(sound("Open 2"), Some(Some(DrumSound::OpenHat)));
        assert_eq!(sound("Kick loop"), None, "loops are not hits");
    }

    #[test]
    fn a_deleted_pad_takes_its_steps_and_automation_along() {
        let id = TrackId::new(1);
        let mut track = Track::new(id, "Drums", TrackKind::Instrument);
        track.instrument = Some(Instrument::Drums(DrumSettings::default()));
        let (kick, snare) = (DrumSound::Kick.pitch(), DrumSound::Snare.pitch());
        let mut clip = MidiClip::new(ClipId::new(2), "Pattern", 0, 3840);
        clip.notes = Arc::new(vec![
            Note::new(NoteId::new(3), kick, 100, 0, 240),
            Note::new(NoteId::new(4), snare, 100, 960, 240),
        ]);
        track.clips.push(Clip::Midi(clip));
        let lane = |pad| AutomationLane::new(Param::Drum(id, pad, DrumParam::Tune));
        track.automation = vec![lane(0), lane(1), lane(2)];

        assert!(remove_pad(&mut track, 1));
        let Some(Instrument::Drums(drums)) = &track.instrument else {
            panic!("still a drum track");
        };
        assert_eq!(drums.pads.len(), 7);
        assert_eq!(drums.pads[1].sound, DrumSound::Clap);
        let Clip::Midi(clip) = &track.clips[0] else {
            panic!("still a pattern");
        };
        assert!(clip.notes.iter().all(|note| note.pitch == kick));
        // The clap was pad 2 and is pad 1 now: its automation goes with it.
        assert_eq!(track.automation, [lane(0), lane(1)]);
    }

    #[test]
    fn the_last_pad_stays() {
        let mut track = Track::new(TrackId::new(1), "Drums", TrackKind::Instrument);
        track.instrument = Some(Instrument::Drums(DrumSettings {
            pads: vec![DrumPad::new(DrumSound::Kick)],
            choke_groups: true,
        }));
        assert!(!remove_pad(&mut track, 0));
    }

    #[test]
    fn copies_and_new_pads_get_names_and_notes_of_their_own() {
        let mut pads = DrumSettings::default().pads;
        assert_eq!(free_name("Kick", &pads), "Kick 2");
        pads[1].name = "Kick 2".to_owned();
        assert_eq!(free_name("Kick 2", &pads), "Kick 3");
        let pitch = free_pitch(&pads).unwrap();
        assert!(pads.iter().all(|pad| pad.pitch != pitch));
    }

    #[test]
    fn swing_moves_in_whole_percent_and_stays_in_range() {
        assert_eq!(swing_at(0.0, 0.0), 0.0);
        assert_eq!(swing_at(0.0, 100.0), 0.5);
        assert_eq!(swing_at(0.5, 1000.0), Swing::MAX);
        assert_eq!(swing_at(0.5, -1000.0), 0.0);
    }
}
