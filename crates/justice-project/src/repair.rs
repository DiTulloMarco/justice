//! Rescuing a project that will not open or crashes Justice: reading a damaged document as
//! far as it goes, listing what may be wrong (plug-ins, missing samples), and fixing it.
//! Repairs never touch the original: [`write_repaired`] saves a new project folder beside it.

use crate::store::find_document_in;
use crate::{FORMAT, ProjectError, ProjectFile, ProjectStore};
use justice_core::{Clip, EffectKind, Instrument, PluginDevice, Project, SampleRate, Tempo, Track};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A document read as far as it goes.
#[derive(Debug)]
pub struct Rescued {
    /// The project folder.
    pub root: PathBuf,
    pub project: Project,
    /// What could not be read and was left out, in words.
    pub left_out: Vec<String>,
}

/// A plug-in in the project: where it is and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginUse {
    pub track: String,
    /// The effect's place in the track's chain; `None` for the instrument.
    pub effect: Option<usize>,
    pub name: String,
    pub format: &'static str,
}

/// Opens `path` (a project folder or its `.jstc`), leaving out what cannot be read instead
/// of failing: tracks, effects or clips the document cannot describe, or bad values.
pub fn rescue(path: &Path) -> Result<Rescued, ProjectError> {
    let (root, document) = if path.is_dir() {
        let document = find_document_in(path)?
            .ok_or_else(|| ProjectError::DocumentNotFound(path.to_path_buf()))?;
        (path.to_path_buf(), document)
    } else {
        let root = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        (root, path.to_path_buf())
    };
    let json = crate::compress::read(&document)?;
    // A sound document needs no rescue.
    if let Ok(file) = ProjectFile::from_json(&json) {
        return Ok(Rescued {
            root,
            project: file.project,
            left_out: Vec::new(),
        });
    }
    let mut left_out = Vec::new();
    let value: Value = serde_json::from_str(&json)?;
    if value.get("format").and_then(Value::as_str) != Some(FORMAT) {
        left_out.push("the format marker was missing or wrong".to_owned());
    }
    let mut project_value = value.get("project").cloned().unwrap_or(Value::Null);
    let track_values = match project_value.get_mut("tracks").map(Value::take) {
        Some(Value::Array(tracks)) => tracks,
        _ => Vec::new(),
    };
    let marker_values = match project_value.get_mut("markers").map(Value::take) {
        Some(Value::Array(markers)) => markers,
        _ => Vec::new(),
    };
    // Tempo and signature changes one by one too: a bad one costs itself.
    let mut take_list = |key: &str| match project_value.get_mut(key).map(Value::take) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    };
    let tempo_values = take_list("tempo_changes");
    let signature_values = take_list("signature_changes");
    // The master's effects one by one: a bad one must not cost the project's settings.
    let effect_values = match project_value
        .get_mut("master")
        .and_then(Value::as_object_mut)
        .and_then(|master| master.remove("effects"))
    {
        Some(Value::Array(effects)) => effects,
        _ => Vec::new(),
    };
    if let Some(object) = project_value.as_object_mut() {
        object.insert("tracks".to_owned(), Value::Array(Vec::new()));
        object.remove("markers");
        object.remove("tempo_changes");
        object.remove("signature_changes");
    }
    let mut project: Project = match serde_json::from_value(project_value.clone()) {
        Ok(project) => project,
        Err(error) => {
            left_out.push(format!("project settings ({error}); defaults used"));
            let name = project_value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Rescued")
                .to_owned();
            Project::new(
                name,
                SampleRate::new(48_000).expect("valid rate"),
                Tempo::new(120.0).expect("valid tempo"),
            )
        }
    };
    for (index, track_value) in track_values.into_iter().enumerate() {
        if let Some(mut track) = rescue_track(track_value, index, &mut left_out) {
            mend(&mut track);
            let mut trial = project.clone();
            trial.tracks.push(Arc::new(track.clone()));
            trial.next_id = trial.next_id.max(highest_id(&trial) + 1);
            trial.renumber_repeated_notes();
            match trial.validate() {
                Ok(()) => project = trial,
                Err(error) => left_out.push(format!("track \"{}\" ({error})", track.name)),
            }
        }
    }
    for (place, value) in effect_values.into_iter().enumerate() {
        let added = serde_json::from_value(value)
            .map_err(|error| error.to_string())
            .and_then(|effect| {
                let mut trial = project.clone();
                trial.master.effects.push(effect);
                trial.next_id = trial.next_id.max(highest_id(&trial) + 1);
                trial.validate().map_err(|error| error.to_string())?;
                Ok(trial)
            });
        match added {
            Ok(trial) => project = trial,
            Err(error) => {
                left_out.push(format!("effect {} of the master ({error})", place + 1));
            }
        }
    }
    // Markers one by one: what reads is put in order, the rest left out.
    let total = marker_values.len();
    let read: Vec<justice_core::Marker> = marker_values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect();
    let unread = total - read.len();
    let (markers, dropped) = justice_core::markers::tidy(read);
    if unread + dropped > 0 {
        left_out.push(match unread + dropped {
            1 => "1 song marker".to_owned(),
            n => format!("{n} song markers"),
        });
    }
    project.markers = markers;
    let (tempo_total, signature_total) = (tempo_values.len(), signature_values.len());
    let mut time = justice_core::SongTime::of(&project);
    time.tempo_changes = tempo_values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect();
    time.signature_changes = signature_values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect();
    time.tidy();
    let dropped =
        tempo_total + signature_total - time.tempo_changes.len() - time.signature_changes.len();
    if dropped > 0 {
        left_out.push(match dropped {
            1 => "1 tempo or signature change".to_owned(),
            n => format!("{n} tempo or signature changes"),
        });
    }
    time.put(&mut project);
    project.next_id = project.next_id.max(highest_id(&project) + 1);
    Ok(Rescued {
        root,
        project,
        left_out,
    })
}

/// Puts a pad's pan and choke group and a clip's swing back in range, so a value out of
/// range costs that value, not the track.
fn mend(track: &mut Track) {
    if let Some(justice_core::Instrument::Drums(drums)) = track.instrument.as_mut() {
        drums.mend();
    }
    for clip in &mut track.clips {
        if let justice_core::Clip::Midi(clip) = clip {
            clip.swing.mend();
        }
    }
}

/// A track from its document value; its effects and clips one by one when it does not read
/// whole.
fn rescue_track(mut value: Value, index: usize, left_out: &mut Vec<String>) -> Option<Track> {
    if let Ok(track) = serde_json::from_value::<Track>(value.clone()) {
        return Some(track);
    }
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map_or_else(|| format!("track {}", index + 1), str::to_owned);
    let mut parts: Vec<(&str, Vec<Value>)> = Vec::new();
    for key in ["effects", "clips"] {
        let items = match value.get_mut(key).map(Value::take) {
            Some(Value::Array(items)) => items,
            _ => Vec::new(),
        };
        parts.push((key, items));
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("effects".to_owned(), Value::Array(Vec::new()));
        object.insert("clips".to_owned(), Value::Array(Vec::new()));
    }
    let mut track: Track = match serde_json::from_value(value.clone()) {
        Ok(track) => track,
        Err(first) => {
            // The instrument is the usual culprit (a plug-in's fields): try without it.
            if let Some(object) = value.as_object_mut() {
                object.insert("instrument".to_owned(), Value::Null);
            }
            match serde_json::from_value(value) {
                Ok(track) => {
                    left_out.push(format!("the instrument of \"{name}\" ({first})"));
                    track
                }
                Err(error) => {
                    left_out.push(format!("track \"{name}\" ({error})"));
                    return None;
                }
            }
        }
    };
    for (key, items) in parts {
        for (place, item) in items.into_iter().enumerate() {
            let read = if key == "effects" {
                serde_json::from_value(item).map(|effect| track.effects.push(effect))
            } else {
                serde_json::from_value(item).map(|clip| track.clips.push(clip))
            };
            if let Err(error) = read {
                let what = if key == "effects" { "effect" } else { "clip" };
                left_out.push(format!("{what} {} of \"{name}\" ({error})", place + 1));
            }
        }
    }
    Some(track)
}

/// The highest id in use, so new ones do not collide.
fn highest_id(project: &Project) -> u64 {
    let mut highest = project
        .markers
        .iter()
        .map(|marker| marker.id.get())
        .max()
        .unwrap_or(0);
    for effect in &project.master.effects {
        highest = highest.max(effect.id.get());
    }
    for track in &project.tracks {
        highest = highest.max(track.id.get());
        for effect in &track.effects {
            highest = highest.max(effect.id.get());
        }
        for clip in &track.clips {
            highest = highest.max(clip.id().get());
            if let Clip::Midi(midi) = clip {
                for note in midi.notes.iter() {
                    highest = highest.max(note.id.get());
                }
            }
        }
    }
    highest
}

/// Every plug-in in the project, track by track.
#[must_use]
pub fn plugins(project: &Project) -> Vec<PluginUse> {
    let mut uses = Vec::new();
    let mut add = |track: &str, effect: Option<usize>, device: &PluginDevice| {
        uses.push(PluginUse {
            track: track.to_owned(),
            effect,
            name: device.name.clone(),
            format: device.format.label(),
        });
    };
    for track in &project.tracks {
        if let Some(Instrument::Plugin(device)) = &track.instrument {
            add(&track.name, None, device);
        }
        for (place, effect) in track.effects.iter().enumerate() {
            if let EffectKind::Plugin(device) = &effect.kind {
                add(&track.name, Some(place), device);
            }
        }
    }
    for (place, effect) in project.master.effects.iter().enumerate() {
        if let EffectKind::Plugin(device) = &effect.kind {
            add("Master", Some(place), device);
        }
    }
    uses
}

/// Removes the plug-ins `remove` picks (by name, case ignored; all when it is empty): an
/// instrument plug-in leaves its track empty (its notes stay), an effect leaves the chain.
/// Returns what was removed, in words.
pub fn remove_plugins(project: &mut Project, names: &[String]) -> Vec<String> {
    let picked = |device: &PluginDevice| {
        names.is_empty()
            || names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&device.name))
    };
    let mut removed = Vec::new();
    for track in &mut project.tracks {
        let track = Arc::make_mut(track);
        if let Some(Instrument::Plugin(device)) = &track.instrument
            && picked(device)
        {
            removed.push(format!(
                "{} (instrument of \"{}\")",
                device.name, track.name
            ));
            track.instrument = None;
        }
        let name = track.name.clone();
        track.effects.retain(|effect| match &effect.kind {
            EffectKind::Plugin(device) if picked(device) => {
                removed.push(format!("{} (effect on \"{name}\")", device.name));
                false
            }
            _ => true,
        });
    }
    project.master.effects.retain(|effect| match &effect.kind {
        EffectKind::Plugin(device) if picked(device) => {
            removed.push(format!("{} (effect on the master)", device.name));
            false
        }
        _ => true,
    });
    removed
}

/// The samples the project names that are not found (relative ones under `root`).
#[must_use]
pub fn missing_samples(project: &Project, root: &Path) -> Vec<String> {
    project
        .sample_sources()
        .into_iter()
        .filter(|source| {
            let path = Path::new(source);
            let path = if path.is_relative() {
                root.join(path)
            } else {
                path.to_path_buf()
            };
            !path.exists()
        })
        .collect()
}

/// Drops what plays the missing `samples`: audio clips go, a sampler is emptied, a drum pad
/// goes back to its built-in sound. Returns what changed, in words.
pub fn drop_samples(project: &mut Project, samples: &[String]) -> Vec<String> {
    let gone = |source: &str| samples.iter().any(|sample| sample == source);
    let mut dropped = Vec::new();
    for track in &mut project.tracks {
        let track = Arc::make_mut(track);
        let name = track.name.clone();
        track.clips.retain(|clip| match clip {
            Clip::Audio(audio) if gone(&audio.source) => {
                dropped.push(format!("audio clip \"{}\" on \"{name}\"", audio.name));
                false
            }
            _ => true,
        });
        match &mut track.instrument {
            Some(Instrument::Sampler(sampler)) if gone(&sampler.sample) => {
                // A sampler needs its sample: the track is left empty (its notes stay).
                dropped.push(format!("the sampler of \"{name}\" (its sample is missing)"));
                track.instrument = None;
            }
            Some(Instrument::Drums(drums)) => {
                for (pad, settings) in drums.pads.iter_mut().enumerate() {
                    if settings.sample.as_deref().is_some_and(gone) {
                        dropped.push(format!("the sample of pad {} on \"{name}\"", pad + 1));
                        settings.sample = None;
                    }
                }
            }
            _ => {}
        }
    }
    dropped
}

/// Every file under `roots` by file name (lower case), at most `cap` files.
pub fn index_files(roots: &[PathBuf], cap: usize) -> HashMap<String, Vec<PathBuf>> {
    let mut index: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut pending: Vec<(PathBuf, usize)> = roots.iter().map(|root| (root.clone(), 0)).collect();
    let mut seen = 0;
    while let Some((folder, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < 12 {
                    pending.push((path, depth + 1));
                }
            } else if kind.is_file() {
                seen += 1;
                if seen > cap {
                    return index;
                }
                if let Some(name) = path.file_name() {
                    index
                        .entry(name.to_string_lossy().to_lowercase())
                        .or_default()
                        .push(path);
                }
            }
        }
    }
    index
}

/// The best stand-in for `missing` among files of the same name: the one sharing the most
/// trailing folder names with it (ties: none, unless only one exists).
pub fn best_match(missing: &Path, candidates: &[PathBuf]) -> Option<PathBuf> {
    let parents = |path: &Path| -> Vec<String> {
        path.parent()
            .map(|parent| {
                parent
                    .components()
                    .rev()
                    .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
                    .collect()
            })
            .unwrap_or_default()
    };
    let wanted = parents(missing);
    let score = |candidate: &PathBuf| {
        parents(candidate)
            .iter()
            .zip(&wanted)
            .take_while(|(a, b)| a == b)
            .count()
    };
    let best = candidates.iter().map(score).max()?;
    let mut top = candidates
        .iter()
        .filter(|candidate| score(candidate) == best);
    let first = top.next()?;
    // Two equally good copies elsewhere: no guess, unless they are the same file.
    match top.next() {
        Some(other)
            if std::fs::metadata(other).map(|m| m.len()).ok()
                != std::fs::metadata(first).map(|m| m.len()).ok() =>
        {
            None
        }
        _ => Some(first.clone()),
    }
}

/// Looks for `missing` samples (the project's source, and where it should be) by file name
/// under `roots`; where a folder name matches too, that copy wins. Returns the new path of
/// each one found (by source) and the file names of those still missing.
#[must_use]
pub fn find_samples(
    missing: &[(String, PathBuf)],
    roots: &[PathBuf],
) -> (HashMap<String, String>, Vec<String>) {
    let index = index_files(roots, 400_000);
    let mut found = HashMap::new();
    let mut still_missing = Vec::new();
    for (source, path) in missing {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match index
            .get(&name)
            .and_then(|candidates| best_match(path, candidates))
        {
            Some(stand_in) => {
                found.insert(source.clone(), stand_in.display().to_string());
            }
            None => still_missing.push(
                path.file_name()
                    .map_or_else(|| source.clone(), |n| n.to_string_lossy().into_owned()),
            ),
        }
    }
    (found, still_missing)
}

/// Where each of the project's samples should be, for those that are not there.
#[must_use]
pub fn missing_sample_paths(project: &Project, root: &Path) -> Vec<(String, PathBuf)> {
    project
        .sample_sources()
        .into_iter()
        .map(|source| {
            let path = Path::new(&source);
            let path = if path.is_relative() {
                root.join(path)
            } else {
                path.to_path_buf()
            };
            (source, path)
        })
        .filter(|(_, path)| !path.is_file())
        .collect()
}

/// Where [`write_repaired`] saves the project at `root`: "<name> (repaired)" beside it,
/// numbered when that exists.
#[must_use]
pub fn repaired_target(root: &Path) -> PathBuf {
    let name = root.file_name().map_or_else(
        || "Project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let parent = root.parent().unwrap_or_else(|| Path::new("."));
    std::iter::once(format!("{name} (repaired)"))
        .chain((2..).map(|n| format!("{name} (repaired {n})")))
        .map(|candidate| parent.join(candidate))
        .find(|candidate| !candidate.exists())
        .expect("an unused name")
}

/// Saves `project` as [`repaired_target`], with the samples the original folder holds. The
/// original is not touched.
pub fn write_repaired(root: &Path, project: &Project) -> Result<PathBuf, ProjectError> {
    let name = root.file_name().map_or_else(
        || "Project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let target = repaired_target(root);
    let mut repaired = project.clone();
    repaired.name = target
        .file_name()
        .map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned());
    let store = ProjectStore::save_as(&target, &repaired)?;
    store.copy_samples_from(root)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{Effect, EffectId, TrackId, TrackKind};

    fn project() -> Project {
        let mut project = Project::new(
            "Song",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let mut synth = Track::new(TrackId::new(1), "Lead", TrackKind::Instrument);
        synth.instrument = Some(Instrument::Plugin(PluginDevice::new("com.vital", "Vital")));
        synth.effects.push(Effect {
            id: EffectId::new(2),
            enabled: true,
            kind: EffectKind::Plugin(PluginDevice::new("com.verb", "Verb")),
        });
        project.tracks.push(Arc::new(synth));
        project.next_id = 3;
        project
    }

    #[test]
    fn plugins_are_listed_and_removed_by_name() {
        let mut song = project();
        assert_eq!(plugins(&song).len(), 2);
        let removed = remove_plugins(&mut song, &["vital".to_owned()]);
        assert_eq!(removed.len(), 1);
        assert!(song.tracks[0].instrument.is_none());
        assert_eq!(plugins(&song).len(), 1);
        remove_plugins(&mut song, &[]);
        assert!(plugins(&song).is_empty());
        assert_eq!(song.validate(), Ok(()));
    }

    #[test]
    fn missing_samples_are_found_by_name_in_other_folders() {
        let dir = tempfile::tempdir().expect("temp dir");
        let kit = dir.path().join("Kits/808");
        std::fs::create_dir_all(&kit).expect("kit");
        std::fs::write(kit.join("Kick.wav"), b"RIFF").expect("kick");
        let mut song = project();
        let mut drums = Track::new(TrackId::new(9), "Drums", TrackKind::Audio);
        drums.clips.push(Clip::Audio(justice_core::AudioClip::new(
            justice_core::ClipId::new(10),
            "Kick",
            0,
            480,
            "/gone/808/Kick.wav",
        )));
        song.tracks.push(Arc::new(drums));
        let root = dir.path().join("Song");
        let wanted = missing_sample_paths(&song, &root);
        assert_eq!(wanted.len(), 1);
        let (found, still) = find_samples(&wanted, &[dir.path().join("Kits")]);
        assert!(still.is_empty());
        assert_eq!(
            found["/gone/808/Kick.wav"],
            kit.join("Kick.wav").display().to_string()
        );
    }

    #[test]
    fn a_damaged_document_is_read_as_far_as_it_goes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("Song");
        ProjectStore::save_as(&root, &project()).expect("save");
        let (store, _) = ProjectStore::open(&root).expect("open");
        // Break the effect: an unknown field in a plug-in device.
        let json = std::fs::read_to_string(store.document_path()).expect("read");
        let broken = json.replacen("\"plugin_id\": \"com.verb\"", "\"plugin_id\": 7", 1);
        assert_ne!(json, broken);
        std::fs::write(store.document_path(), broken).expect("write");
        assert!(ProjectStore::open(&root).is_err());
        let rescued = rescue(&root).expect("rescue");
        assert_eq!(rescued.project.tracks.len(), 1);
        assert!(rescued.project.tracks[0].effects.is_empty());
        assert_eq!(rescued.left_out.len(), 1, "{:?}", rescued.left_out);
        let repaired = write_repaired(&root, &rescued.project).expect("write");
        assert!(repaired.ends_with("Song (repaired)"));
        assert!(ProjectStore::open(&repaired).is_ok());
        // The original is untouched (still broken).
        assert!(ProjectStore::open(&root).is_err());
    }

    #[test]
    fn a_song_with_tempo_changes_saves_and_opens_and_a_bad_change_costs_itself() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("Song");
        let mut song = project();
        song.tempo_changes = vec![justice_core::TempoChange {
            tick: 7_680,
            tempo: Tempo::new(90.0).unwrap(),
        }];
        ProjectStore::save_as(&root, &song).expect("save");
        let (store, opened) = ProjectStore::open(&root).expect("open");
        assert_eq!(opened.tempo_changes, song.tempo_changes);
        let json = std::fs::read_to_string(store.document_path()).expect("read");
        let mut value: Value = serde_json::from_str(&json).expect("json");
        value["project"]["tempo_changes"] = serde_json::json!([
            {"tick": 3840, "tempo": 140.0},
            {"tick": 7680, "tempo": 90.0},
            {"tick": 0, "tempo": 60.0},
            {"tick": "later", "tempo": 100.0}
        ]);
        std::fs::write(store.document_path(), value.to_string()).expect("write");
        assert!(ProjectStore::open(&root).is_err());
        let rescued = rescue(&root).expect("rescue");
        let ticks: Vec<u64> = rescued
            .project
            .tempo_changes
            .iter()
            .map(|c| c.tick)
            .collect();
        assert_eq!(ticks, [3_840, 7_680]);
        assert_eq!(rescued.left_out, ["2 tempo or signature changes"]);
        assert!(rescued.project.validate().is_ok());
    }

    /// The first object under `value` holding `key`.
    fn find<'a>(value: &'a mut Value, key: &str) -> Option<&'a mut Value> {
        if value.get(key).is_some() {
            return Some(value);
        }
        match value {
            Value::Object(map) => map.values_mut().find_map(|v| find(v, key)),
            Value::Array(items) => items.iter_mut().find_map(|v| find(v, key)),
            _ => None,
        }
    }

    #[test]
    fn a_pad_or_swing_out_of_range_is_mended_and_the_track_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("Song");
        let mut song = project();
        let mut drums = Track::new(
            justice_core::TrackId::new(500),
            "Drums",
            justice_core::TrackKind::Instrument,
        );
        drums.instrument = Some(justice_core::Instrument::Drums(
            justice_core::DrumSettings::default(),
        ));
        drums
            .clips
            .push(justice_core::Clip::Midi(justice_core::MidiClip::new(
                justice_core::ClipId::new(501),
                "Beat",
                0,
                3_840,
            )));
        song.tracks.push(Arc::new(drums));
        song.next_id = 600;
        ProjectStore::save_as(&root, &song).expect("save");
        let (store, _) = ProjectStore::open(&root).expect("open");
        let json = std::fs::read_to_string(store.document_path()).expect("read");
        let mut value: Value = serde_json::from_str(&json).expect("json");
        let last = value["project"]["tracks"].as_array().unwrap().len() - 1;
        let track = &mut value["project"]["tracks"][last];
        let pad = find(track, "pads").expect("pads");
        pad["pads"][0]["pan"] = serde_json::json!(5.0);
        pad["pads"][0]["choke"] = serde_json::json!(40);
        let clip = find(track, "notes").expect("a clip");
        clip["swing"] = serde_json::json!({"amount": 2.0});
        std::fs::write(store.document_path(), value.to_string()).expect("write");
        assert!(ProjectStore::open(&root).is_err());
        let rescued = rescue(&root).expect("rescue");
        assert!(rescued.left_out.is_empty(), "{:?}", rescued.left_out);
        assert!(rescued.project.validate().is_ok());
        assert_eq!(rescued.project.tracks.len(), song.tracks.len());
    }

    #[test]
    fn broken_markers_are_mended_and_the_rest_reads() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("Song");
        ProjectStore::save_as(&root, &project()).expect("save");
        let (store, _) = ProjectStore::open(&root).expect("open");
        let json = std::fs::read_to_string(store.document_path()).expect("read");
        let mut value: Value = serde_json::from_str(&json).expect("json");
        value["project"]["markers"] = serde_json::json!([
            {"id": 9001, "tick": 3840, "name": "Verse"},
            {"id": 9000, "tick": 0, "name": "Intro"},
            {"id": 9002, "tick": 3840, "name": "Same tick"},
            {"id": "not a number", "tick": 7680, "name": "Unreadable"}
        ]);
        std::fs::write(store.document_path(), value.to_string()).expect("write");
        assert!(ProjectStore::open(&root).is_err());
        let rescued = rescue(&root).expect("rescue");
        let names: Vec<&str> = rescued
            .project
            .markers
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(names, ["Intro", "Verse"]);
        assert_eq!(rescued.left_out, ["2 song markers"]);
        assert!(rescued.project.validate().is_ok());
        assert!(rescued.project.next_id > 9001);
    }
}
