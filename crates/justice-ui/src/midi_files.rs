//! MIDI files in and out of the song ([`justice_core::midi_file`] reads and writes them).
//!
//! An imported file's parts each get a new instrument track, a drum machine for the drum
//! channel and the built-in synth for the others, as one undo step. Its tempo and time
//! signatures come along only into a song without clips; otherwise the notes keep their beats
//! and follow the song's. Exporting asks where with the desktop's file picker.

use crate::app::Workspace;
use gpui::{Context, PathPromptOptions, Pixels};
use justice_core::midi_file::{self, DRUM_CHANNEL, MidiFile, Part};
use justice_core::{
    Clip, ClipId, Coalesce, DrumSettings, Edit, Instrument, MidiClip, SongTime, TempoMap, Track,
    TrackId, arrange,
};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Files larger than this are no song: they are refused before they are read.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Whether a path is a MIDI file, by its extension.
#[must_use]
pub(crate) fn is_midi(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        ["mid", "midi", "smf"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Reads a file; the error is for the user.
fn load(path: &Path) -> Result<MidiFile, String> {
    let size = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    if size > MAX_BYTES {
        return Err(tr("it is too large for a MIDI file").to_owned());
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    midi_file::read(&bytes).map_err(|error| error.to_string())
}

/// A file's tempo and signatures moved later in the song, to the bar line nearest `start`:
/// that bar's tick, and the song's time.
fn time_from(file: &MidiFile, start: u64) -> (u64, SongTime) {
    let mut time = file.song_time();
    let bar = time.time_signature.ticks_per_bar();
    let bars = (start + bar / 2) / bar;
    for change in &mut time.tempo_changes {
        change.tick += bars * bar;
    }
    for change in &mut time.signature_changes {
        change.bar += bars;
    }
    (bars * bar, time)
}

/// A part's track: the name it has in the file, else the file's own.
fn track_name(part: &Part, file_name: &str) -> String {
    if part.name.is_empty() {
        file_name.to_owned()
    } else {
        part.name.clone()
    }
}

/// `path` with the extension of a MIDI file, when it has none.
fn with_extension(path: PathBuf) -> PathBuf {
    if is_midi(&path) {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".mid");
    PathBuf::from(name)
}

/// A name that can be a file's.
fn file_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|letter| match letter {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            letter if letter.is_control() => '-',
            letter => letter,
        })
        .collect();
    let safe = safe.trim().trim_start_matches('.');
    format!("{}.mid", if safe.is_empty() { "MIDI" } else { safe })
}

impl Workspace {
    /// The app menu's "Import MIDI file…": the desktop's file picker, then the playhead.
    pub(crate) fn prompt_import_midi(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Import").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            this.update(cx, |this, cx| match result {
                Ok(Ok(Some(paths))) => this.import_midi(&paths, None, cx),
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => this.notify_user(
                    tr_format!("The file picker did not open ({error}).", error = error),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    /// Drops MIDI files on the timeline, at window x.
    pub(crate) fn drop_midi_on_timeline(
        &mut self,
        paths: &[PathBuf],
        x: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let start = self.tick_at(f32::from(x - bounds.origin.x), false).max(0.0) as u64;
        self.import_midi(paths, Some(start), cx);
    }

    /// Adds MIDI files to the song, each from `start` (else the playhead, on the grid).
    pub(crate) fn import_midi(
        &mut self,
        paths: &[PathBuf],
        start: Option<u64>,
        cx: &mut Context<'_, Self>,
    ) {
        let start = start.unwrap_or_else(|| {
            let position = self.transport.position().max(0.0);
            self.snap_tick(position, false) as u64
        });
        for path in paths {
            let name = path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            match load(path) {
                Ok(file) if file.parts.is_empty() => self.notify_user(
                    tr_format!("{name} has no notes to import.", name = name),
                    cx,
                ),
                Ok(file) => self.place_midi(&file, &name, start, cx),
                Err(error) => self.notify_user(
                    tr_format!(
                        "{name} could not be read: {error}",
                        name = name,
                        error = error
                    ),
                    cx,
                ),
            }
        }
    }

    /// Each part of `file` on a new track, as one undo step.
    fn place_midi(&mut self, file: &MidiFile, name: &str, start: u64, cx: &mut Context<'_, Self>) {
        let before = self.project.tracks.clone();
        let time_before = SongTime::of(&self.project);
        let empty = before.iter().all(|track| track.clips.is_empty());
        let (start, time_after) = if empty {
            time_from(file, start)
        } else {
            (start, time_before.clone())
        };
        let map: TempoMap = time_after.map();
        let first = arrange::first_return(&before);
        let mut after = before.clone();
        for (offset, part) in file.parts.iter().enumerate() {
            let name = crate::clips::unique_track_name_in(&after, &track_name(part, name));
            let instrument = if part.channel == DRUM_CHANNEL {
                Instrument::Drums(DrumSettings::default())
            } else {
                Instrument::default()
            };
            let mut track =
                Track::instrument(TrackId::new(self.alloc_id()), name.clone(), instrument);
            let length = map.bar_ceil(start + part.end()) - start;
            let mut clip = MidiClip::new(ClipId::new(self.alloc_id()), name, start, length);
            let project = Arc::make_mut(&mut self.project);
            clip.notes = Arc::new(midi_file::clip_notes(part, 0, &mut project.next_id));
            clip.controls.clone_from(&part.controls);
            track.clips.push(Clip::Midi(clip));
            after = arrange::insert_track(&after, first + offset, track);
        }
        let end = file.parts.iter().map(Part::end).max().unwrap_or(0);
        let label = msg("Import MIDI File");
        if time_after == time_before {
            self.set_tracks(after, label, Coalesce::No, cx);
        } else {
            let master = self.project.master_automation.clone();
            let punch = self.project.punch;
            let markers = Arc::new(self.project.markers.clone());
            self.commit(
                Edit::SetTime {
                    tracks: Box::new(Edit::SetTracks {
                        label,
                        before,
                        after,
                    }),
                    master_before: master.clone(),
                    master_after: master,
                    punch_before: punch,
                    punch_after: punch,
                    range: (start, start + end),
                    markers_before: Arc::clone(&markers),
                    markers_after: markers,
                    time_before: Arc::new(time_before),
                    time_after: Arc::new(time_after),
                },
                Coalesce::No,
                cx,
            );
        }
        self.select_track(first, cx);
        let count = file.parts.len();
        self.notify_user(
            tr_plural!(
                "Imported {name}: {n} track.",
                "Imported {name}: {n} tracks.",
                count,
                name = name
            ),
            cx,
        );
    }

    /// The app menu's "Export song as MIDI…".
    pub(crate) fn export_song_midi(&mut self, cx: &mut Context<'_, Self>) {
        let file = midi_file::of_song(&self.project);
        self.save_midi(file, file_name(&self.project.name), cx);
    }

    /// A MIDI clip's "Export clip as MIDI…".
    pub(crate) fn export_clip_midi(&mut self, id: ClipId, cx: &mut Context<'_, Self>) {
        let found = self.project.tracks.iter().find_map(|track| {
            track.clips.iter().find_map(|clip| match clip {
                Clip::Midi(clip) if clip.id == id => Some((track, clip)),
                _ => None,
            })
        });
        let Some((track, clip)) = found else {
            return;
        };
        let file = midi_file::of_clip(&self.project, track, clip);
        let name = file_name(&clip.name);
        self.save_midi(file, name, cx);
    }

    /// Asks where, then writes `file` there.
    fn save_midi(&mut self, file: MidiFile, name: String, cx: &mut Context<'_, Self>) {
        if file.parts.is_empty() {
            self.notify_user(tr("There are no notes to export."), cx);
            return;
        }
        let folder = self
            .store
            .as_ref()
            .map(|store| store.root().to_path_buf())
            .or_else(justice_project::projects_folder)
            .filter(|folder| folder.is_dir())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_default();
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            this.update(cx, |this, cx| match result {
                Ok(Ok(Some(chosen))) => this.write_midi(&file, chosen, cx),
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => this.notify_user(
                    tr_format!("The file picker did not open ({error}).", error = error),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    fn write_midi(&mut self, file: &MidiFile, chosen: PathBuf, cx: &mut Context<'_, Self>) {
        let path = with_extension(chosen.clone());
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // The picker asked about the name typed, not about the one with its extension.
        if path != chosen && path.exists() {
            self.notify_user(
                tr_format!("{file} is there already: choose another name.", file = name),
                cx,
            );
            return;
        }
        let text = match std::fs::write(&path, midi_file::write(file)) {
            Ok(()) => tr_format!(
                "Exported {first} to {place}",
                first = name,
                place = path.parent().unwrap_or(Path::new("")).display()
            ),
            Err(error) => tr_format!("Export failed: {error}", error = error),
        };
        self.notify_user(text, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{Tempo, TimeSignature};

    #[test]
    fn midi_files_are_known_by_their_extension() {
        assert!(is_midi(Path::new("a/Song.MID")) && is_midi(Path::new("b.midi")));
        assert!(!is_midi(Path::new("mid")) && !is_midi(Path::new("c.wav")));
        assert_eq!(with_extension("x/v1.2".into()), Path::new("x/v1.2.mid"));
        assert_eq!(with_extension("x/a.midi".into()), Path::new("x/a.midi"));
        assert_eq!(file_name("../A: B/C"), "-A- B-C.mid");
        assert_eq!(file_name(" "), "MIDI.mid");
    }

    #[test]
    fn a_files_time_starts_at_the_nearest_bar() {
        let tempo = |bpm| Tempo::new(bpm).expect("tempo");
        let three = TimeSignature::new(3, 4).expect("signature");
        let four = TimeSignature::new(4, 4).expect("signature");
        let file = MidiFile {
            tempos: vec![(0, tempo(90.0)), (960, tempo(100.0))],
            signatures: vec![(0, three), (2_880, four)],
            ..MidiFile::default()
        };
        // 3/4 bars of 2880 ticks: 5000 is nearest to the third.
        let (start, time) = time_from(&file, 5_000);
        assert_eq!(start, 5_760);
        assert_eq!((time.tempo, time.time_signature), (tempo(90.0), three));
        assert_eq!(time.tempo_changes[0].tick, 6_720);
        assert_eq!(time.signature_changes[0].bar, 3);
    }
}
