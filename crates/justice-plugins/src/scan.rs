//! Finding plugins: the CLAP, VST3 and VST2 libraries in the standard folders, and the
//! plugins each holds.
//!
//! Loading a library runs its code, and a broken one can crash the process; Justice scans
//! in a child process (`justice plugins --json`) and reads the list it prints.

use crate::PluginError;
use justice_core::PluginFormat;
use justice_i18n::msg;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What a plugin is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    /// Plays notes.
    Instrument,
    /// Processes audio.
    Effect,
}

/// A plugin found by a scan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInfo {
    /// The plugin's identifier: a CLAP id ("org.surge-synth-team.surge-xt"), or for VST3
    /// and VST2 the format and the plugin's own id ("vst3:56535453…", "vst2:5653…").
    pub id: String,
    /// Its name ("Surge XT").
    pub name: String,
    /// Its vendor.
    pub vendor: String,
    /// Its version.
    pub version: String,
    /// The library (or bundle) it is in.
    pub path: PathBuf,
    /// Its format.
    #[serde(default)]
    pub format: PluginFormat,
    /// Instrument or effect.
    pub kind: PluginKind,
    /// Feature tags ("instrument", "synthesizer", "reverb"; for VST3 its categories, "Fx",
    /// "Delay"…).
    pub features: Vec<String>,
}

/// The folders each format's plugins are installed in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchPaths {
    /// `$CLAP_PATH`, `~/.clap`, `/usr/lib/clap`, `/usr/local/lib/clap`.
    pub clap: Vec<PathBuf>,
    /// `$VST3_PATH`, `~/.vst3`, `/usr/lib/vst3`, `/usr/local/lib/vst3`.
    pub vst3: Vec<PathBuf>,
    /// `$VST_PATH`, `~/.vst`, `~/.lxvst`, `/usr/lib/vst`, `/usr/lib/lxvst`,
    /// `/usr/local/lib/vst`, `/usr/local/lib/lxvst`.
    pub vst2: Vec<PathBuf>,
    /// Libraries never loaded (blocked in the plug-in manager): `$JUSTICE_PLUGIN_SKIP`.
    pub skip: Vec<PathBuf>,
    /// Only this library, when rescanning one: `$JUSTICE_PLUGIN_ONLY`.
    pub only: Option<PathBuf>,
}

impl SearchPaths {
    /// Every folder, with its format.
    pub fn iter(&self) -> impl Iterator<Item = (PluginFormat, &PathBuf)> {
        self.clap
            .iter()
            .map(|path| (PluginFormat::Clap, path))
            .chain(self.vst3.iter().map(|path| (PluginFormat::Vst3, path)))
            .chain(self.vst2.iter().map(|path| (PluginFormat::Vst2, path)))
    }
}

/// The standard folders (see [`SearchPaths`]), environment variables first.
#[must_use]
pub fn default_paths() -> SearchPaths {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let paths = |variable: &str, home_dirs: &[&str], system: &[&str]| -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = std::env::var_os(variable)
            .map(|value| std::env::split_paths(&value).collect())
            .unwrap_or_default();
        if let Some(home) = &home {
            paths.extend(home_dirs.iter().map(|dir| home.join(dir)));
        }
        paths.extend(system.iter().map(PathBuf::from));
        paths
    };
    SearchPaths {
        skip: std::env::var_os(crate::manager::SKIP_VARIABLE)
            .map(|value| std::env::split_paths(&value).collect())
            .unwrap_or_default(),
        only: std::env::var_os(crate::manager::ONLY_VARIABLE)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        clap: paths(
            "CLAP_PATH",
            &[".clap"],
            &["/usr/lib/clap", "/usr/local/lib/clap"],
        ),
        vst3: paths(
            "VST3_PATH",
            &[".vst3"],
            &["/usr/lib/vst3", "/usr/local/lib/vst3"],
        ),
        vst2: paths(
            "VST_PATH",
            &[".vst", ".lxvst"],
            &[
                "/usr/lib/vst",
                "/usr/lib/lxvst",
                "/usr/local/lib/vst",
                "/usr/local/lib/lxvst",
            ],
        ),
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
}

/// Every plugin library under `paths`, recursively, in a stable order: `.clap` files,
/// `.vst3` bundles (folders) or files, and VST2 `.so` files.
#[must_use]
pub fn find_bundles(paths: &SearchPaths) -> Vec<(PluginFormat, PathBuf)> {
    fn walk(
        format: PluginFormat,
        dir: &Path,
        depth: usize,
        out: &mut Vec<(PluginFormat, PathBuf)>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let found = match format {
                PluginFormat::Clap => has_extension(&path, "clap") && path.is_file(),
                // A bundle is a folder; old plugins are a single file.
                PluginFormat::Vst3 => has_extension(&path, "vst3"),
                PluginFormat::Vst2 => has_extension(&path, "so") && path.is_file(),
            };
            if found {
                out.push((format, path));
            } else if path.is_dir()
                && depth < 4
                // Other formats' bundles (an LV2 bundle holds a `.so` too). Some VST2 plug-ins
                // come in a `.vst` folder.
                && !["vst3", "lv2", "clap"].iter().any(|ext| has_extension(&path, ext))
                && (format == PluginFormat::Vst2 || !has_extension(&path, "vst"))
            {
                walk(format, &path, depth + 1, out);
            }
        }
    }
    let mut bundles = Vec::new();
    for (format, path) in paths.iter() {
        walk(format, path, 0, &mut bundles);
    }
    bundles.sort();
    bundles.dedup();
    bundles.retain(|(_, path)| {
        !paths.skip.contains(path) && paths.only.as_ref().is_none_or(|only| only == path)
    });
    bundles
}

/// The plugins in one library (loads it: see the module docs).
pub fn scan_bundle(format: PluginFormat, path: &Path) -> Result<Vec<PluginInfo>, PluginError> {
    match format {
        PluginFormat::Clap => scan_clap(path),
        PluginFormat::Vst3 => crate::vst3::scan(path),
        PluginFormat::Vst2 => crate::vst2::scan(path),
    }
}

fn scan_clap(path: &Path) -> Result<Vec<PluginInfo>, PluginError> {
    let entry = crate::clap::load_entry(path)?;
    let Some(factory) = entry.get_plugin_factory() else {
        return Ok(Vec::new());
    };
    let text = |value: Option<&std::ffi::CStr>| {
        value
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut found = Vec::new();
    for descriptor in factory.plugin_descriptors() {
        let id = text(descriptor.id());
        if id.is_empty() {
            continue;
        }
        let features: Vec<String> = descriptor
            .features()
            .map(|feature| feature.to_string_lossy().into_owned())
            .collect();
        let has = |tag: &str| features.iter().any(|feature| feature == tag);
        let kind = if has("instrument") {
            PluginKind::Instrument
        } else if has("audio-effect") || has("analyzer") {
            PluginKind::Effect
        } else {
            // Note effects and the like: nothing Justice can place yet.
            continue;
        };
        found.push(PluginInfo {
            name: text(descriptor.name()).trim().to_owned(),
            vendor: text(descriptor.vendor()).trim().to_owned(),
            version: text(descriptor.version()),
            path: path.to_path_buf(),
            format: PluginFormat::Clap,
            kind,
            features,
            id,
        });
    }
    Ok(found)
}

/// Why a library made for another system cannot load here, or `None` for one that is not.
fn foreign(path: &Path) -> Option<&'static str> {
    const WINDOWS: &str = msg("Windows plug-in: needs a bridge such as yabridge");
    if path.is_dir() {
        let has = |folder: &str| path.join("Contents").join(folder).is_dir();
        return if has("x86_64-linux") || has("aarch64-linux") {
            None
        } else if has("x86_64-win") || has("x86-win") {
            Some(WINDOWS)
        } else if has("MacOS") {
            Some(msg("macOS plug-in: does not run on Linux"))
        } else {
            None
        };
    }
    let mut start = [0_u8; 2];
    std::io::Read::read_exact(&mut std::fs::File::open(path).ok()?, &mut start).ok()?;
    (start == *b"MZ").then_some(WINDOWS)
}

/// Scans every library under `paths`, skipping the ones that fail to load. Returns the
/// plugins, sorted by name, and the libraries that failed with why.
#[must_use]
pub fn scan(paths: &SearchPaths) -> (Vec<PluginInfo>, Vec<(PathBuf, String)>) {
    let mut plugins = Vec::new();
    let mut failed = Vec::new();
    for (format, bundle) in find_bundles(paths) {
        match scan_bundle(format, &bundle) {
            Ok(found) => plugins.extend(found),
            Err(error) => {
                let why = foreign(&bundle).map_or_else(|| error.to_string(), str::to_owned);
                failed.push((bundle, why));
            }
        }
    }
    plugins.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.format.cmp(&b.format))
            .then_with(|| a.id.cmp(&b.id))
    });
    plugins.dedup_by(|a, b| a.id == b.id);
    (plugins, failed)
}

/// What `justice plugins --json` prints: the plugins found, and the bundles that failed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanReport {
    /// Plugins found.
    pub plugins: Vec<PluginInfo>,
    /// Bundles that could not be loaded, with why.
    pub failed: Vec<(PathBuf, String)>,
}

/// Scans in-process (see the module docs) and reports.
#[must_use]
pub fn scan_report(paths: &SearchPaths) -> ScanReport {
    let (plugins, failed) = scan(paths);
    ScanReport { plugins, failed }
}

/// Scans in a child process running `program plugins --json`, so a bundle that crashes
/// takes only the child down. Blocks until it is done: call off the UI thread.
pub fn scan_isolated(program: &Path) -> Result<ScanReport, String> {
    scan_isolated_with(program, &[])
}

/// [`scan_isolated`], with the child's `environment` set (extra folders, libraries to skip
/// or the one to scan: [`crate::manager::PluginSettings::scan_environment`]).
pub fn scan_isolated_with(
    program: &Path,
    environment: &[(String, std::ffi::OsString)],
) -> Result<ScanReport, String> {
    let output = std::process::Command::new(program)
        .args(["plugins", "--json"])
        .envs(environment.iter().map(|(name, value)| (name, value)))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("could not run the plugin scan: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "the plugin scan stopped ({}): a plugin crashed while loading",
            output.status
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| format!("bad scan output: {error}"))
}

/// Where the last scan's plugin list is kept: `$XDG_CACHE_HOME/justice/plugins.json`.
#[must_use]
pub fn cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")))?;
    Some(base.join("justice").join("plugins.json"))
}

/// The plugin list the last scan saved, if any.
#[must_use]
pub fn load_cache() -> Option<Vec<PluginInfo>> {
    let bytes = std::fs::read(cache_path()?).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The libraries the last scan could not load, with why.
#[must_use]
pub fn load_failed() -> Vec<(PathBuf, String)> {
    cache_path()
        .and_then(|path| std::fs::read(path.with_file_name("plugins-failed.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Saves the libraries a scan could not load, for the next start.
pub fn save_failed(failed: &[(PathBuf, String)]) -> std::io::Result<()> {
    let path = cache_path()
        .ok_or_else(|| std::io::Error::other("no cache folder"))?
        .with_file_name("plugins-failed.json");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(failed).map_err(std::io::Error::other)?;
    std::fs::write(path, json)
}

/// Saves a plugin list for the next start.
pub fn save_cache(plugins: &[PluginInfo]) -> std::io::Result<()> {
    let path = cache_path().ok_or_else(|| std::io::Error::other("no cache folder"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(plugins).map_err(std::io::Error::other)?;
    std::fs::write(path, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_of_other_systems_are_told_apart() {
        let dir = std::env::temp_dir().join(format!("justice-foreign-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Win.vst3/Contents/x86_64-win")).unwrap();
        std::fs::create_dir_all(dir.join("Both.vst3/Contents/x86_64-win")).unwrap();
        std::fs::create_dir_all(dir.join("Both.vst3/Contents/x86_64-linux")).unwrap();
        std::fs::write(dir.join("Old.vst3"), b"MZ\x90\0").unwrap();
        std::fs::write(dir.join("Broken.vst3"), b"\x7fELF").unwrap();
        let why = |name: &str| foreign(&dir.join(name));
        assert!(why("Win.vst3").unwrap().starts_with("Windows"));
        assert!(why("Old.vst3").unwrap().starts_with("Windows"));
        assert_eq!(why("Both.vst3"), None);
        assert_eq!(why("Broken.vst3"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bundles_are_found_in_nested_folders_and_other_files_are_not() {
        let dir = tempfile::tempdir().expect("dir");
        let vendor = dir.path().join("Vendor");
        std::fs::create_dir_all(&vendor).expect("mkdir");
        std::fs::write(vendor.join("Synth.clap"), b"").expect("write");
        std::fs::write(dir.path().join("Reverb.CLAP"), b"").expect("write");
        std::fs::write(dir.path().join("readme.txt"), b"").expect("write");
        let vst3 = dir.path().join("vst3");
        std::fs::create_dir_all(vst3.join("Pad.vst3/Contents/x86_64-linux")).expect("mkdir");
        std::fs::write(vst3.join("Pad.vst3/Contents/x86_64-linux/Pad.so"), b"").expect("write");
        let vst2 = dir.path().join("vst2");
        std::fs::create_dir_all(vst2.join("Vendor")).expect("mkdir");
        std::fs::write(vst2.join("Vendor/Old.so"), b"").expect("write");
        std::fs::create_dir_all(vst2.join("Suite.vst")).expect("mkdir");
        std::fs::write(vst2.join("Suite.vst/Suite.so"), b"").expect("write");
        std::fs::create_dir_all(vst2.join("Other.lv2")).expect("mkdir");
        std::fs::write(vst2.join("Other.lv2/Other.so"), b"").expect("write");
        let paths = SearchPaths {
            clap: vec![dir.path().to_path_buf(), dir.path().join("missing")],
            vst3: vec![vst3],
            vst2: vec![vst2],
            ..SearchPaths::default()
        };
        let found: Vec<_> = find_bundles(&paths)
            .iter()
            .map(|(format, path)| {
                (
                    *format,
                    path.file_name().unwrap().to_string_lossy().into_owned(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (PluginFormat::Clap, "Reverb.CLAP".to_owned()),
                (PluginFormat::Clap, "Synth.clap".to_owned()),
                (PluginFormat::Vst3, "Pad.vst3".to_owned()),
                (PluginFormat::Vst2, "Suite.so".to_owned()),
                (PluginFormat::Vst2, "Old.so".to_owned()),
            ]
        );
    }

    #[test]
    fn a_file_that_is_no_plugin_fails_to_scan_without_crashing() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("Broken.clap"), b"not a library").expect("write");
        let (plugins, failed) = scan(&SearchPaths {
            clap: vec![dir.path().to_path_buf()],
            ..SearchPaths::default()
        });
        assert!(plugins.is_empty());
        assert_eq!(failed.len(), 1);
    }

    #[test]
    fn blocked_libraries_are_skipped_and_one_can_be_scanned_alone() {
        let dir = tempfile::tempdir().expect("dir");
        for name in ["A.clap", "B.clap", "C.clap"] {
            std::fs::write(dir.path().join(name), b"").expect("write");
        }
        let mut paths = SearchPaths {
            clap: vec![dir.path().to_path_buf()],
            skip: vec![dir.path().join("B.clap")],
            ..SearchPaths::default()
        };
        let names = |paths: &SearchPaths| -> Vec<String> {
            find_bundles(paths)
                .iter()
                .map(|(_, path)| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(names(&paths), ["A.clap", "C.clap"]);
        paths.only = Some(dir.path().join("C.clap"));
        assert_eq!(names(&paths), ["C.clap"]);
    }
}
