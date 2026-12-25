//! The browser's settings and its sample places.
//!
//! Places are the sample library (`justice_project::sample_library`, which the installer
//! creates) and the folders the user links, such as a folder of drum kits. Each is shown as
//! a tree: a folder opens to its subfolders and the audio files in it, read when opened.
//!
//! Settings live in `browser.json` beside `audio.json`: how plug-ins are grouped, the linked
//! folders, and which folders and groups are open.

use crate::{app::Workspace, samples::SampleFile};
use gpui::{Context, PathPromptOptions, Pixels};
use justice_i18n::{msg, tr, tr_format};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How installed plug-ins are grouped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GroupBy {
    /// By what they are: synths, EQ, reverb…
    #[default]
    Type,
    /// By who made them.
    Maker,
}

/// A key the browser answers while it has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
}

/// How big the browser's entries are: chosen in the settings menu, never from the space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RowSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl RowSize {
    pub(crate) const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Small => justice_i18n::msg("Small"),
            Self::Medium => justice_i18n::msg("Medium"),
            Self::Large => justice_i18n::msg("Large"),
        }
    }

    /// Every entry's height, folders, samples, plug-ins and groups alike.
    pub(crate) fn row(self) -> f32 {
        match self {
            Self::Small => 22.0,
            Self::Medium => 28.0,
            Self::Large => 34.0,
        }
    }

    pub(crate) fn text(self) -> f32 {
        match self {
            Self::Small => 11.0,
            Self::Medium => 12.0,
            Self::Large => 13.5,
        }
    }

    /// Folder and sample icons.
    pub(crate) fn icon(self) -> f32 {
        match self {
            Self::Small => 12.0,
            Self::Medium => 14.0,
            Self::Large => 16.0,
        }
    }

    /// A sample's waveform thumbnail.
    pub(crate) fn thumbnail(self) -> (f32, f32) {
        match self {
            Self::Small => (44.0, 13.0),
            Self::Medium => (56.0, 17.0),
            Self::Large => (60.0, 22.0),
        }
    }
}

/// What the browser remembers between sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct BrowserSettings {
    pub group_by: GroupBy,
    /// Folders linked into the browser, in the order they were linked.
    pub folders: Vec<PathBuf>,
    /// Folders shown open.
    pub open_folders: BTreeSet<PathBuf>,
    /// Plug-in groups opened or closed by hand; the others follow [`group_open_by_default`].
    pub open_groups: BTreeSet<String>,
    pub closed_groups: BTreeSet<String>,
    /// How big its entries are.
    pub row_size: RowSize,
    /// Sections folded to their heading: "instruments", "effects", "samples".
    pub closed_sections: BTreeSet<String>,
    /// Installed plug-ins the user starred, by id: the browser lists them.
    pub starred: BTreeSet<String>,
    /// Installed plug-ins loaded last, by id, newest first: the browser lists them too.
    pub recent_plugins: Vec<String>,
}

/// How many recently loaded plug-ins the browser lists.
pub(crate) const RECENT_PLUGINS: usize = 8;

/// Groups this small start open; bigger ones start closed so a long list stays short.
pub(crate) const OPEN_GROUP_LIMIT: usize = 8;

/// Whether a group with `count` items starts open.
#[must_use]
pub(crate) fn group_open_by_default(count: usize) -> bool {
    count <= OPEN_GROUP_LIMIT
}

impl BrowserSettings {
    fn path() -> Option<PathBuf> {
        Some(justice_audio::config_dir()?.join("browser.json"))
    }

    /// The saved settings; the defaults when there are none or they cannot be read.
    #[must_use]
    pub(crate) fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str::<Self>(&text).ok())
            .unwrap_or_default()
            .started()
    }

    /// The settings as a new session starts with them: the Instruments section open, so a
    /// double-click meant for an instrument never lands on an effect below a folded list.
    /// Everything else stays as it was left, the groups inside the sections too.
    #[must_use]
    pub(crate) fn started(mut self) -> Self {
        self.closed_sections.remove("instruments");
        self
    }

    /// Saves the settings. A failure is not worth interrupting anyone for: the browser
    /// works the same, it only forgets on quit.
    pub(crate) fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            std::fs::write(path, text).ok();
        }
    }

    /// Whether the browser lists an installed plug-in without a search.
    #[must_use]
    pub(crate) fn shows_plugin(&self, id: &str) -> bool {
        self.starred.contains(id) || self.recent_plugins.iter().any(|kept| kept == id)
    }

    /// Puts a plug-in first among the recent ones.
    pub(crate) fn used_plugin(&mut self, id: &str) {
        self.recent_plugins.retain(|kept| kept != id);
        self.recent_plugins.insert(0, id.to_owned());
        self.recent_plugins.truncate(RECENT_PLUGINS);
    }

    /// Whether a group is open, given how many items it has.
    #[must_use]
    pub(crate) fn group_open(&self, key: &str, count: usize) -> bool {
        if self.open_groups.contains(key) {
            true
        } else if self.closed_groups.contains(key) {
            false
        } else {
            group_open_by_default(count)
        }
    }

    /// Opens or closes a group.
    pub(crate) fn toggle_group(&mut self, key: &str, count: usize) {
        let open = !self.group_open(key, count);
        self.open_groups.remove(key);
        self.closed_groups.remove(key);
        if open != group_open_by_default(count) {
            if open {
                self.open_groups.insert(key.to_owned());
            } else {
                self.closed_groups.insert(key.to_owned());
            }
        }
    }

    /// Links a folder; returns false if it was linked already (or is the library).
    pub(crate) fn link(&mut self, folder: PathBuf) -> bool {
        let library = justice_project::sample_library();
        if self.folders.contains(&folder) || library.as_ref() == Some(&folder) {
            return false;
        }
        self.open_folders.insert(folder.clone());
        self.folders.push(folder);
        true
    }

    /// Unlinks a folder, forgetting which of its folders were open.
    pub(crate) fn unlink(&mut self, folder: &Path) {
        self.folders.retain(|linked| linked != folder);
        self.open_folders.retain(|open| !open.starts_with(folder));
    }
}

/// A place at the top of the samples tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub path: PathBuf,
    pub name: String,
    /// Linked by the user (and so can be unlinked); false for the library.
    pub linked: bool,
}

/// The library, then the linked folders.
#[must_use]
pub(crate) fn places(settings: &BrowserSettings) -> Vec<Place> {
    let library = crate::samples::folder().map(|path| Place {
        path,
        name: msg("Library").to_owned(),
        linked: false,
    });
    library
        .into_iter()
        .chain(settings.folders.iter().map(|path| Place {
            name: folder_name(path),
            path: path.clone(),
            linked: true,
        }))
        .collect()
}

/// A folder's last component, or the whole path for `/`.
#[must_use]
pub(crate) fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// One row inside an open folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Folder { name: String, path: PathBuf },
    Sample(crate::samples::SampleFile),
}

/// The most rows one folder shows: a folder of thousands of files still opens at once.
const MAX_ENTRIES: usize = 2000;
/// Thumbnails are made at a low rate: they only need the shape.
const THUMBNAIL_RATE: u32 = 11_025;
/// Columns of a thumbnail.
pub(crate) const THUMBNAIL_COLUMNS: usize = 48;
/// Files larger than this get no thumbnail: decoding them only for it costs seconds.
const THUMBNAIL_MAX_BYTES: u64 = 40 * 1024 * 1024;

/// A folder's subfolders then its audio files, each sorted by name; hidden ones left out.
/// An unreadable folder lists nothing.
#[must_use]
pub(crate) fn list(folder: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in read.flatten().take(MAX_ENTRIES * 4) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // Follows links, so a linked kit inside a linked folder opens too.
        if path.is_dir() {
            folders.push(Entry::Folder { name, path });
        } else if let Some(sample) = crate::samples::sample_file(&path) {
            files.push(Entry::Sample(sample));
        }
    }
    let key = |entry: &Entry| match entry {
        Entry::Folder { name, .. } => name.to_lowercase(),
        Entry::Sample(sample) => sample.name.to_lowercase(),
    };
    folders.sort_by_key(key);
    files.sort_by_key(key);
    folders.extend(files);
    folders.truncate(MAX_ENTRIES);
    folders
}

impl Workspace {
    /// Reads the places again: the open folders' contents and every sample, for search.
    pub(crate) fn refresh_places(&mut self) {
        self.places = Arc::new(places(&self.browser_settings));
        let listings = self
            .browser_settings
            .open_folders
            .iter()
            .map(|folder| (folder.clone(), Arc::new(list(folder))))
            .collect();
        self.folder_listings = Arc::new(listings);
        self.samples = Arc::new(crate::samples::scan(&self.places));
    }

    fn save_browser_settings(&self) {
        self.browser_settings.save();
    }

    /// Changes the browser's settings through the file, read again first, so what another
    /// Justice window saved there is kept.
    fn change_browser_settings(&mut self, edit: impl Fn(&mut BrowserSettings)) {
        let changed = crate::user_file::path("browser.json")
            .and_then(|path| crate::user_file::change(&path, &edit).ok());
        match changed {
            Some(settings) => self.browser_settings = Arc::new(settings),
            // The file can't be read: this window keeps the change, and saves nothing.
            None => edit(Arc::make_mut(&mut self.browser_settings)),
        }
    }

    /// Stars an installed plug-in, or takes its star away.
    pub(crate) fn toggle_plugin_star(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let starred = !self.browser_settings.starred.contains(id);
        self.change_browser_settings(|settings| {
            // Set rather than flipped: another window may have starred it already.
            if starred {
                settings.starred.insert(id.to_owned());
            } else {
                settings.starred.remove(id);
            }
        });
        cx.notify();
    }

    /// Remembers that an installed plug-in was loaded, for the browser to list it.
    pub(crate) fn remember_plugin(&mut self, id: &str) {
        if self
            .browser_settings
            .recent_plugins
            .first()
            .map(String::as_str)
            != Some(id)
        {
            self.change_browser_settings(|settings| settings.used_plugin(id));
        }
    }

    /// Opens or closes a folder in the samples tree, reading it as it opens.
    pub(crate) fn toggle_folder(&mut self, folder: &Path, cx: &mut Context<'_, Self>) {
        let settings = Arc::make_mut(&mut self.browser_settings);
        if !settings.open_folders.remove(folder) {
            settings.open_folders.insert(folder.to_path_buf());
            let mut listings = self.folder_listings.as_ref().clone();
            listings.insert(folder.to_path_buf(), Arc::new(list(folder)));
            self.folder_listings = Arc::new(listings);
        }
        self.save_browser_settings();
        cx.notify();
    }

    /// Folds a browser section (instruments, effects, samples) to its heading, or opens it.
    pub(crate) fn toggle_browser_section(&mut self, key: &'static str, cx: &mut Context<'_, Self>) {
        let settings = Arc::make_mut(&mut self.browser_settings);
        if !settings.closed_sections.remove(key) {
            settings.closed_sections.insert(key.to_owned());
        }
        self.save_browser_settings();
        cx.notify();
    }

    /// Opens or closes a plug-in group.
    pub(crate) fn toggle_browser_group(
        &mut self,
        key: &str,
        count: usize,
        cx: &mut Context<'_, Self>,
    ) {
        Arc::make_mut(&mut self.browser_settings).toggle_group(key, count);
        self.save_browser_settings();
        cx.notify();
    }

    /// Groups plug-ins by type or by maker.
    pub(crate) fn set_group_by(&mut self, by: GroupBy, cx: &mut Context<'_, Self>) {
        if self.browser_settings.group_by != by {
            Arc::make_mut(&mut self.browser_settings).group_by = by;
            self.save_browser_settings();
            cx.notify();
        }
    }

    /// From the search field to the list: picks the first result, and gives the list the
    /// keys, so Enter adds it and the arrows go on.
    pub(crate) fn browser_results(&mut self, cx: &mut Context<'_, Self>) {
        use crate::browser::NavItem;
        let entries = self.browser_props().nav_entries();
        let first = entries
            .iter()
            .find(|entry| matches!(entry.item, NavItem::Plugin(_) | NavItem::Sample(_)));
        if let Some(entry) = first {
            self.browser_focused = true;
            self.browser_cursor = Some(entry.id.clone());
            self.browser_selected = match &entry.item {
                NavItem::Sample(sample) => Some(sample.path.clone()),
                _ => None,
            };
            if let Some(&row) = self.browser_rows.0.borrow().get(&entry.id) {
                self.browser_scroll.0.scroll_to_item(row);
            }
        }
        cx.notify();
    }

    /// An arrow key or Enter while the browser has the keyboard. Up and Down move through
    /// every entry (landing on a sample plays it); Left closes an open folder or group, or
    /// goes to the one holding the entry; Right opens a closed one, goes into an open one, or plays a sample; Enter
    /// loads a plug-in, adds a sample as a track, or opens or closes a folder or group.
    pub(crate) fn browser_key(&mut self, key: BrowserKey, cx: &mut Context<'_, Self>) {
        use crate::browser::NavItem;
        let entries = self.browser_props().nav_entries();
        if entries.is_empty() {
            return;
        }
        let current = self
            .browser_cursor
            .as_ref()
            .and_then(|id| entries.iter().position(|entry| entry.id == *id));
        let land = |this: &mut Self, index: usize, cx: &mut Context<'_, Self>| {
            let entry = &entries[index];
            this.browser_cursor = Some(entry.id.clone());
            // One highlighted row: a sample becomes the selected one, anything else clears it.
            if let NavItem::Sample(sample) = &entry.item {
                this.browser_selected = Some(sample.path.clone());
                this.preview_sample(sample, cx);
            } else {
                this.browser_selected = None;
            }
            if let Some(&row) = this.browser_rows.0.borrow().get(&entry.id) {
                this.browser_scroll.0.scroll_to_item(row);
            }
            cx.notify();
        };
        let Some(index) = current else {
            // Nothing yet: the first entry.
            land(self, 0, cx);
            return;
        };
        let entry = entries[index].clone();
        match key {
            BrowserKey::Up => land(self, index.saturating_sub(1), cx),
            BrowserKey::Down => land(self, (index + 1).min(entries.len() - 1), cx),
            BrowserKey::Left => match &entry.item {
                NavItem::Group {
                    key,
                    count,
                    open: true,
                } => {
                    self.toggle_browser_group(key, *count, cx);
                }
                NavItem::Folder { path, open: true } => self.toggle_folder(path, cx),
                _ => {
                    // To the folder or group that holds it.
                    if let Some(parent) = entries[..index]
                        .iter()
                        .rposition(|other| other.depth < entry.depth)
                    {
                        land(self, parent, cx);
                    }
                }
            },
            BrowserKey::Right => match &entry.item {
                NavItem::Group {
                    key,
                    count,
                    open: false,
                } => {
                    self.toggle_browser_group(key, *count, cx);
                }
                NavItem::Folder { path, open: false } => self.toggle_folder(path, cx),
                NavItem::Group { open: true, .. } | NavItem::Folder { open: true, .. }
                    if entries
                        .get(index + 1)
                        .is_some_and(|next| next.depth > entry.depth) =>
                {
                    land(self, index + 1, cx);
                }
                // On a sample: play it (again, from the start).
                NavItem::Sample(sample) => {
                    self.browser_selected = Some(sample.path.clone());
                    self.preview_sample(sample, cx);
                    cx.notify();
                }
                _ => {}
            },
            BrowserKey::Enter => match entry.item {
                NavItem::Group { key, count, .. } => self.toggle_browser_group(&key, count, cx),
                NavItem::Folder { path, .. } => self.toggle_folder(&path, cx),
                NavItem::Sample(sample) => {
                    self.stop_preview(cx);
                    self.add_sample_track(&sample, cx);
                }
                NavItem::Plugin(crate::browser::Action::Builtin(kind)) => {
                    match (kind.effect().is_some(), self.selected_track) {
                        (false, Some(track)) => self.load_plugin_on(kind, track, cx),
                        _ => self.add_plugin_track(kind, cx),
                    }
                }
                NavItem::Plugin(crate::browser::Action::Hosted(info)) => {
                    self.load_hosted(&info, self.selected_track, cx);
                }
            },
        }
    }

    /// Sets how big the browser's entries are (the settings menu).
    pub(crate) fn set_browser_row_size(&mut self, size: RowSize, cx: &mut Context<'_, Self>) {
        if self.browser_settings.row_size != size {
            Arc::make_mut(&mut self.browser_settings).row_size = size;
            self.save_browser_settings();
            cx.notify();
        }
    }

    /// Asks for folders to link, with the desktop's folder picker.
    pub(crate) fn prompt_link_folder(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("Link").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            this.update(cx, |this, cx| match result {
                Ok(Ok(Some(folders))) => this.link_folders(&folders, cx),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => this.notify_user(
                    tr_format!(
                        "The folder picker did not open ({error}). You can drop a folder on the \
                         browser from your file manager instead.",
                        error = error
                    ),
                    cx,
                ),
                Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    /// Links folders into the browser; anything that is not a folder is skipped.
    pub(crate) fn link_folders(&mut self, paths: &[PathBuf], cx: &mut Context<'_, Self>) {
        let settings = Arc::make_mut(&mut self.browser_settings);
        let linked: Vec<String> = paths
            .iter()
            .filter(|path| path.is_dir())
            .filter(|path| settings.link((*path).clone()))
            .map(|path| folder_name(path))
            .collect();
        if linked.is_empty() {
            return;
        }
        self.save_browser_settings();
        self.browser_filter = match self.browser_filter {
            crate::browser::BrowserFilter::All => crate::browser::BrowserFilter::All,
            _ => crate::browser::BrowserFilter::Samples,
        };
        self.refresh_places();
        self.notify_user(
            tr_format!("Linked {folders}.", folders = linked.join(", ")),
            cx,
        );
    }

    /// Removes a linked folder from the browser (its files stay where they are).
    pub(crate) fn unlink_folder(&mut self, folder: &Path, cx: &mut Context<'_, Self>) {
        Arc::make_mut(&mut self.browser_settings).unlink(folder);
        self.save_browser_settings();
        self.refresh_places();
        self.notify_user(
            tr_format!(
                "Unlinked {folder}. Its files are untouched.",
                folder = folder_name(folder)
            ),
            cx,
        );
    }

    /// Files and folders dropped on the browser from outside: folders are linked.
    pub(crate) fn drop_paths_on_browser(&mut self, paths: &[PathBuf], cx: &mut Context<'_, Self>) {
        let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.iter().cloned().partition(|path| path.is_dir());
        self.link_folders(&folders, cx);
        if folders.is_empty() && !files.is_empty() {
            self.notify_user(
                tr(
                    "Drop audio files on the timeline or the track list to use them; drop a \
                 folder here to browse it.",
                ),
                cx,
            );
        }
    }

    /// A click on a sample in the browser: selects it and plays it from the start, also
    /// when it is already playing. A double-click adds it to the arrangement or a new sampler (Preferences).
    pub(crate) fn click_sample(
        &mut self,
        sample: &SampleFile,
        clicks: usize,
        cx: &mut Context<'_, Self>,
    ) {
        if clicks >= 2 {
            self.stop_preview(cx);
            self.add_sample_track(sample, cx);
            return;
        }
        self.browser_selected = Some(sample.path.clone());
        self.preview_sample(sample, cx);
    }

    /// Stops the preview playing, if any.
    pub(crate) fn stop_preview(&mut self, cx: &mut Context<'_, Self>) {
        self.preview_generation += 1;
        if let Some(audio) = self.transport.audio_mut() {
            audio.engine.preview(None);
        }
        self.previewing = None;
        cx.notify();
    }

    /// Plays a sample once through the output, from its start. The file is decoded in the
    /// background; the last one stays decoded, so playing it again starts at once.
    pub(crate) fn preview_sample(&mut self, sample: &SampleFile, cx: &mut Context<'_, Self>) {
        self.stop_preview(cx);
        let generation = self.preview_generation;
        let Some(rate) = self
            .transport
            .audio()
            .map(|audio| audio.engine.sample_rate().get())
        else {
            self.notify_user(tr("No audio device: samples cannot be previewed."), cx);
            return;
        };
        self.previewing = Some(sample.path.clone());
        if let Some((path, buffer)) = &self.preview_cache
            && *path == sample.path
            && !buffer.is_empty()
        {
            let buffer = buffer.clone();
            self.play_preview(buffer, rate, generation, cx);
            return;
        }
        let path = sample.path.clone();
        let name = sample.name.clone();
        let decoding = cx
            .background_executor()
            .spawn(async move { justice_engine::load_sample(&path, rate) });
        let path = sample.path.clone();
        cx.spawn(async move |this, cx| {
            let decoded = decoding.await;
            this.update(cx, |this, cx| {
                if this.preview_generation != generation {
                    return;
                }
                match decoded {
                    Ok(buffer) => {
                        let buffer = Arc::new(buffer);
                        this.preview_cache = Some((path, buffer.clone()));
                        this.play_preview(buffer, rate, generation, cx);
                    }
                    Err(error) => {
                        this.previewing = None;
                        this.notify_user(
                            tr_format!(
                                "{name} could not be read: {error}",
                                name = name,
                                error = error
                            ),
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sends a decoded preview to the output and clears the playing mark when it ends.
    fn play_preview(
        &mut self,
        buffer: Arc<justice_engine::SampleBuffer>,
        rate: u32,
        generation: u64,
        cx: &mut Context<'_, Self>,
    ) {
        let seconds = buffer.len() as f64 / f64::from(rate.max(1));
        if let Some(audio) = self.transport.audio_mut() {
            audio.engine.preview(Some(buffer));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs_f64(seconds))
                .await;
            this.update(cx, |this, cx| {
                if this.preview_generation == generation {
                    this.previewing = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Makes the small waveforms of the samples in open folders that have none yet, in the
    /// background, one file at a time; the browser fills in as they arrive.
    pub(crate) fn request_thumbnails(&mut self, cx: &mut Context<'_, Self>) {
        let wanted: Vec<PathBuf> = self
            .folder_listings
            .values()
            .flat_map(|entries| entries.iter())
            .filter_map(|entry| match entry {
                Entry::Sample(sample) => Some(sample.path.clone()),
                Entry::Folder { .. } => None,
            })
            .filter(|path| !self.thumbnails_asked.contains(path))
            .collect();
        if wanted.is_empty() {
            return;
        }
        self.thumbnails_asked.extend(wanted.iter().cloned());
        cx.spawn(async move |this, cx| {
            for path in wanted {
                let read = path.clone();
                let thumbnail = cx
                    .background_executor()
                    .spawn(async move {
                        let small = std::fs::metadata(&read)
                            .is_ok_and(|meta| meta.len() <= THUMBNAIL_MAX_BYTES);
                        small
                            .then(|| justice_engine::load_sample(&read, THUMBNAIL_RATE).ok())
                            .flatten()
                            .map(|buffer| crate::waveform::thumbnail(&buffer, THUMBNAIL_COLUMNS))
                    })
                    .await;
                let alive = this
                    .update(cx, |this, cx| {
                        if let Some(thumbnail) = thumbnail {
                            let mut map = this.thumbnails.as_ref().clone();
                            map.insert(path, Arc::new(thumbnail));
                            this.thumbnails = Arc::new(map);
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        })
        .detach();
    }

    /// The audio files among dropped paths. Says which were left out and why.
    fn dropped_samples(
        &mut self,
        paths: &[PathBuf],
        cx: &mut Context<'_, Self>,
    ) -> Vec<SampleFile> {
        let mut samples = Vec::new();
        let mut folders = 0;
        let mut unreadable = Vec::new();
        for path in paths {
            if path.is_dir() {
                folders += 1;
            } else if let Some(sample) = crate::samples::sample_file(path) {
                samples.push(sample);
            } else {
                unreadable.push(path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                ));
            }
        }
        if !unreadable.is_empty() {
            self.notify_user(
                tr_format!(
                    "Justice cannot read {files}: it reads WAV, FLAC, MP3, OGG, M4A/AAC and AIFF.",
                    files = unreadable.join(", ")
                ),
                cx,
            );
        } else if folders > 0 && samples.is_empty() {
            self.notify_user(tr("Drop a folder on the browser to link it."), cx);
        }
        samples
    }

    /// The first audio file among dropped paths, for targets that take one sample.
    pub(crate) fn first_dropped_sample(
        &mut self,
        paths: &[PathBuf],
        cx: &mut Context<'_, Self>,
    ) -> Option<SampleFile> {
        self.dropped_samples(paths, cx).into_iter().next()
    }

    /// Files dropped on the timeline from outside: audio clips, as browser samples are.
    pub(crate) fn drop_paths_on_timeline(
        &mut self,
        paths: &[PathBuf],
        lane: Option<usize>,
        x: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        let samples = self.dropped_samples(paths, cx);
        if !samples.is_empty() {
            self.drop_samples_on_timeline(&samples, lane, x, cx);
        }
    }

    /// Files dropped on the track headers from outside: sampler tracks, or pads on a drum
    /// track.
    pub(crate) fn drop_paths_on_header(
        &mut self,
        paths: &[PathBuf],
        track: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let samples = self.dropped_samples(paths, cx);
        match track {
            Some(index) if self.is_drum_track(index) => {
                for sample in &samples {
                    self.drop_on_header(&crate::drag::Dragged::Sample(sample.clone()), track, cx);
                }
            }
            _ if !samples.is_empty() => self.add_sampler_tracks(&samples, track, cx),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_lists_its_folders_then_its_audio_files() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["Snares", "kicks", ".hidden"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
        }
        for file in ["b.wav", "A.flac", "notes.txt", ".c.wav", "song.mp3"] {
            std::fs::write(dir.path().join(file), b"").unwrap();
        }
        let names: Vec<String> = list(dir.path())
            .into_iter()
            .map(|entry| match entry {
                Entry::Folder { name, .. } => format!("{name}/"),
                Entry::Sample(sample) => format!("{}.{}", sample.name, sample.kind),
            })
            .collect();
        assert_eq!(names, ["kicks/", "Snares/", "A.flac", "b.wav", "song.mp3"]);
    }

    #[test]
    fn groups_remember_only_what_differs_from_their_default() {
        let mut settings = BrowserSettings::default();
        assert!(settings.group_open("small", 3));
        assert!(!settings.group_open("big", 40));
        settings.toggle_group("big", 40);
        assert!(settings.group_open("big", 40));
        settings.toggle_group("big", 40);
        assert!(!settings.group_open("big", 40));
        assert!(settings.open_groups.is_empty() && settings.closed_groups.is_empty());
        settings.toggle_group("small", 3);
        assert!(!settings.group_open("small", 3));
    }

    #[test]
    fn the_browser_lists_starred_and_recent_plugins() {
        // A file saved before stars existed still loads, with its other settings.
        let old: BrowserSettings =
            serde_json::from_str(r#"{"group_by":"maker","open_groups":["a"]}"#).unwrap();
        // A new session opens the Instruments section and keeps the rest.
        let left: BrowserSettings = serde_json::from_str(
            r#"{"closed_sections":["instruments","effects"],"closed_groups":["i:Synths"]}"#,
        )
        .unwrap();
        let started = left.clone().started();
        assert!(!started.closed_sections.contains("instruments"));
        assert!(started.closed_sections.contains("effects"));
        assert_eq!(started.closed_groups, left.closed_groups);
        assert_eq!(old.group_by, GroupBy::Maker);
        assert!(old.starred.is_empty() && old.recent_plugins.is_empty());

        let mut settings = BrowserSettings::default();
        assert!(!settings.shows_plugin("surge"));
        settings.starred.insert("surge".to_owned());
        assert!(settings.shows_plugin("surge"));
        for n in 0..12 {
            settings.used_plugin(&n.to_string());
        }
        settings.used_plugin("3");
        assert_eq!(settings.recent_plugins.len(), RECENT_PLUGINS);
        assert_eq!(
            settings.recent_plugins[0], "3",
            "used again, it comes first"
        );
        assert_eq!(
            settings
                .recent_plugins
                .iter()
                .filter(|id| *id == "3")
                .count(),
            1
        );
        assert!(settings.shows_plugin("11") && !settings.shows_plugin("0"));
    }

    #[test]
    fn unlinking_forgets_the_folders_open_inside() {
        let mut settings = BrowserSettings::default();
        let kits = PathBuf::from("/tmp/kits");
        assert!(settings.link(kits.clone()));
        assert!(!settings.link(kits.clone()), "linked once");
        settings.open_folders.insert(kits.join("808"));
        settings.open_folders.insert(PathBuf::from("/tmp/other"));
        settings.unlink(&kits);
        assert!(settings.folders.is_empty());
        assert_eq!(
            settings.open_folders,
            BTreeSet::from([PathBuf::from("/tmp/other")])
        );
    }
}
