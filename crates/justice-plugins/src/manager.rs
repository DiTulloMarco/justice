//! The plug-in manager's settings: plug-ins and formats turned off, which format wins when a
//! plug-in is installed in several, plug-ins blocked after a crash, and extra folders to
//! scan. Kept in `plugins.json` in Justice's config folder.
//!
//! Turned off or blocked, a plug-in is left out of the browser and not started (its devices
//! keep their settings and say why). A blocked plug-in's library is not scanned either:
//! loading it is what crashed.

use crate::scan::PluginInfo;
use justice_core::PluginFormat;
use justice_i18n::{tr, tr_format};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Why a device's plug-in did not start, when it was turned off.
pub const DISABLED: &str = "Turned off in the plug-in manager";
/// Why a device's plug-in did not start, when it was blocked.
pub const BLOCKED: &str = "Blocked in the plug-in manager after it crashed";

/// The environment variable listing libraries the scan skips (blocked), as a path list.
pub const SKIP_VARIABLE: &str = "JUSTICE_PLUGIN_SKIP";
/// The environment variable naming the one library to scan (a rescan of one plug-in).
pub const ONLY_VARIABLE: &str = "JUSTICE_PLUGIN_ONLY";

/// A plug-in blocked after it crashed: its library, and what it held.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Blocked {
    /// The library (or bundle): it is never loaded or scanned.
    pub path: PathBuf,
    /// The plug-ins it held, by id: their devices are not started.
    pub ids: Vec<String>,
    /// Its name, for the list (it is no longer scanned).
    pub name: String,
    pub format: PluginFormat,
}

/// Extra folders to scan, per format, before the standard ones.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folders {
    #[serde(default)]
    pub clap: Vec<PathBuf>,
    #[serde(default)]
    pub vst3: Vec<PathBuf>,
    #[serde(default)]
    pub vst2: Vec<PathBuf>,
}

impl Folders {
    /// The folders of one format.
    #[must_use]
    pub fn of(&self, format: PluginFormat) -> &[PathBuf] {
        match format {
            PluginFormat::Clap => &self.clap,
            PluginFormat::Vst3 => &self.vst3,
            PluginFormat::Vst2 => &self.vst2,
        }
    }

    /// The folders of one format, to change.
    pub fn of_mut(&mut self, format: PluginFormat) -> &mut Vec<PathBuf> {
        match format {
            PluginFormat::Clap => &mut self.clap,
            PluginFormat::Vst3 => &mut self.vst3,
            PluginFormat::Vst2 => &mut self.vst2,
        }
    }
}

/// What the plug-in manager keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginSettings {
    /// Plug-ins turned off, by id.
    pub disabled: BTreeSet<String>,
    /// Formats turned off.
    pub disabled_formats: BTreeSet<PluginFormat>,
    /// Formats in order of preference: a plug-in installed in several is listed once, in the
    /// first.
    pub prefer: Vec<PluginFormat>,
    /// Plug-ins blocked after a crash.
    pub blocked: Vec<Blocked>,
    /// Extra folders to scan.
    pub folders: Folders,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            disabled: BTreeSet::new(),
            disabled_formats: BTreeSet::new(),
            prefer: vec![PluginFormat::Vst3, PluginFormat::Clap, PluginFormat::Vst2],
            blocked: Vec::new(),
            folders: Folders::default(),
        }
    }
}

/// Where a plug-in stands, for the manager's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Listed and started.
    On,
    /// Turned off on its own.
    Off,
    /// Its format is turned off.
    FormatOff,
    /// Installed in a preferred format too, which is listed instead.
    Duplicate(PluginFormat),
    /// Blocked after a crash.
    Blocked,
}

impl Status {
    /// The status in words.
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::On => tr("On").to_owned(),
            Self::Off => tr("Off").to_owned(),
            Self::FormatOff => tr("Format off").to_owned(),
            Self::Duplicate(format) => tr_format!("Using {format}", format = format.label()),
            Self::Blocked => tr("Blocked").to_owned(),
        }
    }
}

/// What makes two plug-ins one installed in two formats: the same name and maker.
fn same_plugin(info: &PluginInfo) -> (String, String) {
    (
        info.name.trim().to_lowercase(),
        info.vendor.trim().to_lowercase(),
    )
}

impl PluginSettings {
    /// Reads `path`; missing or unreadable, the defaults.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Writes to `path`, through a temporary file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, json)?;
        std::fs::rename(temporary, path)
    }

    /// How highly `format` is preferred (lower is better).
    fn rank(&self, format: PluginFormat) -> usize {
        self.prefer
            .iter()
            .position(|preferred| *preferred == format)
            .unwrap_or(self.prefer.len())
    }

    /// Whether the plug-in with this id is blocked.
    #[must_use]
    pub fn is_blocked(&self, id: &str) -> bool {
        self.blocked
            .iter()
            .any(|blocked| blocked.ids.iter().any(|blocked| blocked == id))
    }

    /// Why a plug-in may not start, if it may not: blocked, or turned off (on its own or by
    /// format).
    #[must_use]
    pub fn refusal(&self, id: &str, format: PluginFormat) -> Option<&'static str> {
        if self.is_blocked(id) {
            Some(BLOCKED)
        } else if self.disabled.contains(id) || self.disabled_formats.contains(&format) {
            Some(DISABLED)
        } else {
            None
        }
    }

    /// Where `info` stands among the `catalog`.
    #[must_use]
    pub fn status(&self, info: &PluginInfo, catalog: &[PluginInfo]) -> Status {
        if self.is_blocked(&info.id) {
            return Status::Blocked;
        }
        if self.disabled_formats.contains(&info.format) {
            return Status::FormatOff;
        }
        if self.disabled.contains(&info.id) {
            return Status::Off;
        }
        let key = same_plugin(info);
        let better = catalog
            .iter()
            .filter(|other| other.id != info.id && other.kind == info.kind)
            .filter(|other| same_plugin(other) == key)
            .filter(|other| self.refusal(&other.id, other.format).is_none())
            .map(|other| other.format)
            .filter(|format| self.rank(*format) < self.rank(info.format))
            .min_by_key(|format| self.rank(*format));
        better.map_or(Status::On, Status::Duplicate)
    }

    /// The plug-ins the browser lists: those [`Status::On`].
    #[must_use]
    pub fn listed(&self, catalog: &[PluginInfo]) -> Vec<PluginInfo> {
        catalog
            .iter()
            .filter(|info| self.status(info, catalog) == Status::On)
            .cloned()
            .collect()
    }

    /// Blocks the library `info` is in, with every plug-in of the catalog it holds.
    pub fn block(&mut self, info: &PluginInfo, catalog: &[PluginInfo]) {
        if self.blocked.iter().any(|blocked| blocked.path == info.path) {
            return;
        }
        let mut ids: Vec<String> = catalog
            .iter()
            .filter(|other| other.path == info.path)
            .map(|other| other.id.clone())
            .collect();
        if !ids.contains(&info.id) {
            ids.push(info.id.clone());
        }
        self.blocked.push(Blocked {
            path: info.path.clone(),
            ids,
            name: info.name.clone(),
            format: info.format,
        });
        self.blocked.sort();
    }

    /// Blocks a library that crashed while being scanned (what it holds is not known).
    pub fn block_library(&mut self, path: &Path, format: PluginFormat) {
        if self.blocked.iter().any(|blocked| blocked.path == path) {
            return;
        }
        let name = path.file_stem().map_or_else(
            || path.display().to_string(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        self.blocked.push(Blocked {
            path: path.to_path_buf(),
            ids: Vec::new(),
            name,
            format,
        });
        self.blocked.sort();
    }

    /// The folders a scan looks in: the extra ones first, then the standard ones; blocked
    /// libraries skipped.
    #[must_use]
    pub fn search_paths(&self) -> crate::scan::SearchPaths {
        let mut paths = crate::scan::default_paths();
        for format in [PluginFormat::Clap, PluginFormat::Vst3, PluginFormat::Vst2] {
            let list = match format {
                PluginFormat::Clap => &mut paths.clap,
                PluginFormat::Vst3 => &mut paths.vst3,
                PluginFormat::Vst2 => &mut paths.vst2,
            };
            let mut all = self.folders.of(format).to_vec();
            all.append(list);
            *list = all;
        }
        paths
            .skip
            .extend(self.blocked.iter().map(|blocked| blocked.path.clone()));
        paths
    }

    /// Unblocks the library at `path`.
    pub fn unblock(&mut self, path: &Path) {
        self.blocked.retain(|blocked| blocked.path != path);
    }

    /// The environment a scan runs in: the extra folders before each format's own variable,
    /// the blocked libraries to skip, and `only` the one library to scan, if given.
    #[must_use]
    pub fn scan_environment(&self, only: Option<&Path>) -> Vec<(String, OsString)> {
        let mut environment = Vec::new();
        for (format, variable) in [
            (PluginFormat::Clap, "CLAP_PATH"),
            (PluginFormat::Vst3, "VST3_PATH"),
            (PluginFormat::Vst2, "VST_PATH"),
        ] {
            let extra = self.folders.of(format);
            if extra.is_empty() {
                continue;
            }
            let existing = std::env::var_os(variable)
                .map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
                .unwrap_or_default();
            if let Ok(joined) = std::env::join_paths(extra.iter().cloned().chain(existing)) {
                environment.push((variable.to_owned(), joined));
            }
        }
        if let Ok(skip) = std::env::join_paths(self.blocked.iter().map(|b| b.path.clone())) {
            environment.push((SKIP_VARIABLE.to_owned(), skip));
        }
        if let Some(only) = only {
            environment.push((ONLY_VARIABLE.to_owned(), only.as_os_str().to_owned()));
        }
        environment
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::PluginKind;

    fn info(id: &str, name: &str, format: PluginFormat, path: &str) -> PluginInfo {
        PluginInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            vendor: "Matt Tytel".to_owned(),
            version: "1.5".to_owned(),
            path: PathBuf::from(path),
            format,
            kind: PluginKind::Instrument,
            features: Vec::new(),
        }
    }

    fn catalog() -> Vec<PluginInfo> {
        vec![
            info(
                "audio.vital.synth",
                "Vital",
                PluginFormat::Clap,
                "/c/Vital.clap",
            ),
            info("vst3:5669", "Vital", PluginFormat::Vst3, "/v3/Vital.vst3"),
            info("vst2:5669", "Vital", PluginFormat::Vst2, "/v2/Vital.so"),
            info("vst2:4f44", "Odin", PluginFormat::Vst2, "/v2/Odin.so"),
        ]
    }

    #[test]
    fn a_plugin_in_several_formats_is_listed_once_in_the_preferred_one() {
        let catalog = catalog();
        let mut settings = PluginSettings::default();
        let names = |listed: Vec<PluginInfo>| -> Vec<String> {
            listed.into_iter().map(|info| info.id).collect()
        };
        assert_eq!(names(settings.listed(&catalog)), ["vst3:5669", "vst2:4f44"]);
        assert_eq!(
            settings.status(&catalog[2], &catalog),
            Status::Duplicate(PluginFormat::Vst3)
        );
        // VST3 off: the next preferred (CLAP) takes its place.
        settings.disabled_formats.insert(PluginFormat::Vst3);
        assert_eq!(
            names(settings.listed(&catalog)),
            ["audio.vital.synth", "vst2:4f44"]
        );
        assert_eq!(settings.status(&catalog[1], &catalog), Status::FormatOff);
        // VST2 preferred over everything.
        settings.disabled_formats.clear();
        settings.prefer = vec![PluginFormat::Vst2, PluginFormat::Vst3, PluginFormat::Clap];
        assert_eq!(names(settings.listed(&catalog)), ["vst2:5669", "vst2:4f44"]);
    }

    #[test]
    fn turned_off_and_blocked_plugins_are_not_listed_or_started() {
        let catalog = catalog();
        let mut settings = PluginSettings::default();
        settings.disabled.insert("vst2:4f44".to_owned());
        assert_eq!(
            settings.refusal("vst2:4f44", PluginFormat::Vst2),
            Some(DISABLED)
        );
        settings.block(&catalog[1], &catalog);
        assert_eq!(
            settings.refusal("vst3:5669", PluginFormat::Vst3),
            Some(BLOCKED)
        );
        assert_eq!(settings.status(&catalog[1], &catalog), Status::Blocked);
        // With the VST3 blocked, the CLAP is listed.
        let listed: Vec<_> = settings
            .listed(&catalog)
            .into_iter()
            .map(|i| i.id)
            .collect();
        assert_eq!(listed, ["audio.vital.synth"]);
        let skip = settings
            .scan_environment(None)
            .into_iter()
            .find(|(name, _)| name == SKIP_VARIABLE)
            .map(|(_, value)| value);
        assert_eq!(skip, Some(OsString::from("/v3/Vital.vst3")));
        settings.unblock(Path::new("/v3/Vital.vst3"));
        assert_eq!(settings.refusal("vst3:5669", PluginFormat::Vst3), None);
    }

    #[test]
    fn settings_survive_a_save_and_an_old_file_loads() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("plugins.json");
        assert_eq!(PluginSettings::load(&path), PluginSettings::default());
        let mut settings = PluginSettings::default();
        settings.disabled.insert("x".to_owned());
        settings.folders.vst2.push(PathBuf::from("/opt/vst"));
        settings.save(&path).expect("saves");
        assert_eq!(PluginSettings::load(&path), settings);
        std::fs::write(&path, br#"{"disabled":["y"]}"#).expect("write");
        let partial = PluginSettings::load(&path);
        assert!(partial.disabled.contains("y"));
        assert_eq!(partial.prefer, PluginSettings::default().prefer);
    }
}
