//! The user's own synth presets, listed after the factory ones in the device's preset menu.
//! They belong to the user, not to a project: `presets.json` in Justice's settings folder.

use crate::{
    app::Workspace,
    arrangement::BoundsCell,
    text_input::{TextEdit, TextTarget, Typed},
};
use gpui::{Context, SharedString};
use justice_core::{Instrument, SubtractiveSettings, TrackId};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct UserPreset {
    pub name: String,
    pub settings: SubtractiveSettings,
}

/// The user's presets by name. Shared: regions take it as a prop.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct UserPresets(Arc<Vec<UserPreset>>);

fn path() -> Option<PathBuf> {
    Some(justice_audio::config_dir()?.join("presets.json"))
}

/// The presets in a file; none when there is no file yet.
fn read(path: &Path) -> io::Result<Vec<UserPreset>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Changes the presets in a file and returns them. The file is read again first, so what
/// another Justice saved is kept; one that can't be read is left as it is.
fn change(path: &Path, edit: impl FnOnce(&mut Vec<UserPreset>)) -> io::Result<Vec<UserPreset>> {
    let mut presets = read(path)?;
    edit(&mut presets);
    presets.sort_by_key(|preset| preset.name.to_lowercase());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.new");
    std::fs::write(&temporary, serde_json::to_string_pretty(&presets)?)?;
    std::fs::rename(&temporary, path)?;
    Ok(presets)
}

/// Adds a preset, in the place of the one with the same name.
fn put(presets: &mut Vec<UserPreset>, name: &str, settings: SubtractiveSettings) {
    presets.retain(|preset| preset.name != name);
    presets.push(UserPreset {
        name: name.to_owned(),
        settings,
    });
}

impl UserPresets {
    pub(crate) fn load() -> Self {
        let presets = path().and_then(|path| read(&path).ok()).unwrap_or_default();
        Self(Arc::new(presets))
    }

    pub(crate) fn all(&self) -> &[UserPreset] {
        &self.0
    }

    /// The user's preset that `settings` match exactly.
    pub(crate) fn matching(&self, settings: &SubtractiveSettings) -> Option<usize> {
        self.0
            .iter()
            .position(|preset| preset.settings == *settings)
    }

    /// The preset `settings` match exactly, the user's before a factory one.
    pub(crate) fn name_of(&self, settings: &SubtractiveSettings) -> Option<SharedString> {
        if let Some(index) = self.matching(settings) {
            return Some(self.0[index].name.clone().into());
        }
        justice_core::presets::presets()
            .into_iter()
            .find(|preset| preset.settings == *settings)
            .map(|preset| preset.name.into())
    }
}

/// What the device's preset button shows.
#[derive(Clone, PartialEq)]
pub(crate) struct PresetSlot {
    pub own: UserPresets,
    /// The name being typed for a new preset of a track's sound.
    pub naming: Option<(TrackId, Typed)>,
    pub field: BoundsCell,
}

impl Workspace {
    pub(crate) fn preset_slot(&self) -> PresetSlot {
        PresetSlot {
            own: self.user_presets.clone(),
            naming: self.text_edit.as_ref().and_then(|edit| match edit.target {
                TextTarget::PresetName(id) => Some((id, edit.typed())),
                _ => None,
            }),
            field: self.text_bounds.clone(),
        }
    }

    /// The selected track's synth settings.
    pub(crate) fn selected_synth(&self) -> Option<&SubtractiveSettings> {
        match &self.project.tracks.get(self.selected_track?)?.instrument {
            Some(Instrument::Subtractive(settings)) => Some(settings),
            _ => None,
        }
    }

    /// Starts typing a name for the selected track's sound, in the preset button's place.
    pub(crate) fn name_preset(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        if self.selected_synth().is_none() {
            return;
        }
        let Some(track) = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index))
        else {
            return;
        };
        let target = TextTarget::PresetName(track.id);
        self.text_edit = Some(TextEdit::new(target, String::new(), false));
        cx.notify();
    }

    /// Saves a track's synth sound under `name`; no name, no preset.
    pub(crate) fn save_preset(&mut self, track: TrackId, name: &str, cx: &mut Context<'_, Self>) {
        let name = name.trim();
        let track = self.project.tracks.iter().find(|t| t.id == track);
        let Some(Instrument::Subtractive(settings)) = track.and_then(|t| t.instrument.as_ref())
        else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let settings = settings.clone();
        let mut replaced = false;
        let done = self.change_presets(cx, |presets| {
            replaced = presets.iter().any(|preset| preset.name == name);
            put(presets, name, settings);
        });
        if done {
            let what = if replaced { "Replaced" } else { "Saved" };
            self.notify_user(format!("{what} preset “{name}”."), cx);
        }
    }

    /// Deletes one of the user's presets. Tracks playing it keep their sound.
    pub(crate) fn delete_preset(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(name) = self.user_presets.all().get(index).map(|p| p.name.clone()) else {
            return;
        };
        if self.change_presets(cx, |presets| presets.retain(|p| p.name != name)) {
            self.notify_user(
                format!("Deleted preset “{name}”. The track keeps its sound."),
                cx,
            );
        }
    }

    /// Changes the stored presets; says so and returns false when that fails.
    fn change_presets(
        &mut self,
        cx: &mut Context<'_, Self>,
        edit: impl FnOnce(&mut Vec<UserPreset>),
    ) -> bool {
        let changed = path()
            .ok_or_else(|| io::Error::other("there is no settings folder"))
            .and_then(|path| change(&path, edit));
        match changed {
            Ok(presets) => {
                self.user_presets = UserPresets(Arc::new(presets));
                cx.notify();
                true
            }
            Err(error) => {
                self.notify_user(format!("Can't change your presets: {error}"), cx);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_kept_replaced_and_deleted() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("justice/presets.json");
        assert!(read(&path).expect("no file yet").is_empty());
        let factory = justice_core::presets::presets();
        let (one, two) = (factory[1].settings.clone(), factory[2].settings.clone());
        change(&path, |all| put(all, "Zed", one.clone())).expect("save");
        change(&path, |all| put(all, "air", one.clone())).expect("save");
        change(&path, |all| put(all, "Zed", two.clone())).expect("replace");
        let own = UserPresets(Arc::new(read(&path).expect("read")));
        let names: Vec<_> = own.all().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["air", "Zed"]);
        // The user's name for a sound comes before the factory's.
        assert_eq!(own.name_of(&two), Some("Zed".into()));
        assert_eq!(
            own.name_of(&factory[3].settings),
            Some(factory[3].name.into())
        );
        change(&path, |all| all.retain(|p| p.name != "Zed")).expect("delete");
        assert_eq!(read(&path).expect("read").len(), 1);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_overwritten() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("presets.json");
        std::fs::write(&path, "[{\"name\": ").expect("write");
        assert!(change(&path, Vec::clear).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "[{\"name\": "
        );
    }
}
