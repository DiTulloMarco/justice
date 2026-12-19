//! Rescuing a project that will not open or crashes Justice: reading a damaged document as
//! far as it goes, listing what may be wrong (plug-ins, missing samples), and fixing it.
//! Repairs never touch the original: [`write_repaired`] saves a new project folder beside it.

use crate::store::find_document_in;
use crate::{FORMAT, ProjectError, ProjectFile, ProjectStore};
use justice_core::{Clip, EffectKind, Instrument, PluginDevice, Project, SampleRate, Tempo, Track};
use serde_json::Value;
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
    if let Some(object) = project_value.as_object_mut() {
        object.insert("tracks".to_owned(), Value::Array(Vec::new()));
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
        if let Some(track) = rescue_track(track_value, index, &mut left_out) {
            let mut trial = project.clone();
            trial.tracks.push(Arc::new(track.clone()));
            trial.next_id = trial.next_id.max(highest_id(&trial) + 1);
            match trial.validate() {
                Ok(()) => project = trial,
                Err(error) => left_out.push(format!("track \"{}\" ({error})", track.name)),
            }
        }
    }
    project.next_id = project.next_id.max(highest_id(&project) + 1);
    Ok(Rescued {
        root,
        project,
        left_out,
    })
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
        Err(_) => {
            // The instrument is the usual culprit (a plug-in's fields): try without it.
            if let Some(object) = value.as_object_mut() {
                object.insert("instrument".to_owned(), Value::Null);
            }
            match serde_json::from_value(value) {
                Ok(track) => {
                    left_out.push(format!("the instrument of \"{name}\""));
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
    let mut highest = 0;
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
    let mut add = |track: &Track, effect: Option<usize>, device: &PluginDevice| {
        uses.push(PluginUse {
            track: track.name.clone(),
            effect,
            name: device.name.clone(),
            format: device.format.label(),
        });
    };
    for track in &project.tracks {
        if let Some(Instrument::Plugin(device)) = &track.instrument {
            add(track, None, device);
        }
        for (place, effect) in track.effects.iter().enumerate() {
            if let EffectKind::Plugin(device) = &effect.kind {
                add(track, Some(place), device);
            }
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
                dropped.push(format!("the sample of \"{name}\"'s sampler"));
                sampler.sample = String::new();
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

/// Saves `project` as a new folder beside `root`, "<name> (repaired)" (numbered when that
/// exists), with the samples the original folder holds. The original is not touched.
pub fn write_repaired(root: &Path, project: &Project) -> Result<PathBuf, ProjectError> {
    let name = root.file_name().map_or_else(
        || "Project".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let parent = root.parent().unwrap_or_else(|| Path::new("."));
    let target = std::iter::once(format!("{name} (repaired)"))
        .chain((2..).map(|n| format!("{name} (repaired {n})")))
        .map(|candidate| parent.join(candidate))
        .find(|candidate| !candidate.exists())
        .expect("an unused name");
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
}
