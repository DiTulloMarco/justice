//! The browser: what can be added to the project.
//!
//! A search field and filter chips (All, Instruments, Effects, Samples) on top, then the
//! matching items. Instruments and effects (built-in and installed) are one flat list each,
//! starred first, then built-in, then plug-ins by name, each row tagged with its maker or
//! format; the search finds type and maker words too. Samples are shown as folder trees: the
//! library and the folders the user links (`places`). It lists plug-ins, not their presets:
//! presets are chosen on the device itself, in its header.

use crate::help::Help as _;
use crate::{
    arrangement::BoundsCell,
    drag::{Dragged, PluginKind},
    icons::Icon,
    places::{BrowserSettings, Entry, Place, RowSize},
    region::{Props, WorkspaceHandle},
    samples::SampleFile,
    theme::{self, Theme},
    widgets::mix_over,
};
use gpui::{
    AnyElement, App, ClickEvent, Div, ExternalPaths, FontWeight, MouseButton, SharedString,
    Stateful, Window, canvas, div, prelude::*, px,
};
use justice_i18n::{msg, tr, tr_format};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// The browser list's scroll position, shared with the workspace so the arrow keys can keep
/// the cursor in view. Never a reason to re-render.
#[derive(Clone, Default)]
pub(crate) struct ListScroll(pub gpui::ScrollHandle);

impl PartialEq for ListScroll {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Where each entry sits in the list (its top and height, from the list's top), written by
/// the last render, with the heights measured of the parts that are not rows.
#[derive(Clone, Default)]
pub(crate) struct RowIndex(pub Rc<RefCell<RowPlaces>>);

#[derive(Default)]
pub(crate) struct RowPlaces {
    pub at: HashMap<SharedString, (f32, f32)>,
    /// Painting writes them, the next render reads them.
    measured: Rc<RefCell<HashMap<usize, f32>>>,
}

/// Rows built past the visible part, above and below, so a quick scroll shows no gap.
const OVERSCAN: f32 = 240.0;
/// The visible height assumed before the list has been laid out once.
const FIRST_VIEW: f32 = 2000.0;

/// Scrolls the list just far enough to show the part from `top`, `height` tall.
pub(crate) fn reveal(scroll: &ListScroll, (top, height): (f32, f32)) {
    let handle = &scroll.0;
    let view = f32::from(handle.bounds().size.height);
    let mut offset = handle.offset();
    let shown = -f32::from(offset.y);
    if let Some(to) = reveal_offset(shown, view, top, height) {
        offset.y = px(-to);
        handle.set_offset(offset);
    }
}

/// The scroll position that shows the part, or `None` when it is in view already.
fn reveal_offset(shown: f32, view: f32, top: f32, height: f32) -> Option<f32> {
    if top < shown {
        Some(top)
    } else if top + height > shown + view {
        Some((top + height - view).max(0.0))
    } else {
        None
    }
}

/// Which part of a list, `0.0..total`, to build: the visible part and some on each side.
fn built_range(shown: f32, view: f32) -> (f32, f32) {
    let view = if view > 0.0 { view } else { FIRST_VIEW };
    ((shown - OVERSCAN).max(0.0), shown + view + OVERSCAN)
}

impl PartialEq for RowIndex {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// An entry the arrow keys can land on, in the order the browser shows them.
#[derive(Clone)]
pub(crate) struct Nav {
    pub id: SharedString,
    /// How deep it hangs: a group or top folder is 0.
    pub depth: usize,
    pub item: NavItem,
}

#[derive(Clone)]
pub(crate) enum NavItem {
    Plugin(Action),
    Folder { path: PathBuf, open: bool },
    Sample(SampleFile),
}

fn folder_id(path: &Path) -> SharedString {
    SharedString::from(format!("folder:{}", path.display()))
}

pub(crate) fn sample_id(path: &Path) -> SharedString {
    SharedString::from(format!("sample:{}", path.display()))
}

fn plugin_id(row: &Row) -> SharedString {
    SharedString::from(format!(
        "plugin:{}:{}:{}",
        row.section.key(),
        row.name,
        row.detail
    ))
}

/// The list being built: its rows, and where each entry landed among them.
/// The list being built. Only the rows in or near view are made; the rest of each run of
/// rows becomes one empty space of their height, so a folder of thousands costs what the
/// screenful does.
struct Rows {
    elements: Vec<AnyElement>,
    at: HashMap<SharedString, (f32, f32)>,
    /// The height of every row.
    row: f32,
    /// The part of the list to build, from its top.
    range: (f32, f32),
    /// The top of the next part.
    y: f32,
    /// Rows left out since the last part built.
    gap: f32,
    /// Heights of the parts that are not rows, as last painted.
    measured: Rc<RefCell<HashMap<usize, f32>>>,
    parts: usize,
}

impl Rows {
    fn new(row: f32, range: (f32, f32), measured: Rc<RefCell<HashMap<usize, f32>>>) -> Self {
        Self {
            elements: Vec::new(),
            at: HashMap::new(),
            row,
            range,
            y: 0.0,
            gap: 0.0,
            measured,
            parts: 0,
        }
    }

    fn close_gap(&mut self) {
        if self.gap > 0.0 {
            self.elements
                .push(div().flex_none().h(px(self.gap)).into_any_element());
            self.gap = 0.0;
        }
    }

    /// A part that is not a row (a heading, a note, a button): always built, its height
    /// measured for the next render.
    fn push(&mut self, element: impl IntoElement) {
        self.close_gap();
        let key = self.parts;
        self.parts += 1;
        let measured = self.measured.clone();
        self.elements.push(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .child(element)
                .child(
                    canvas(
                        move |bounds, _, _| {
                            measured
                                .borrow_mut()
                                .insert(key, f32::from(bounds.size.height));
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .into_any_element(),
        );
        let height = self.measured.borrow().get(&key).copied();
        self.y += height.unwrap_or(24.0);
    }

    /// A row, made only when it comes in or near view.
    fn entry<E: IntoElement>(&mut self, id: SharedString, build: impl FnOnce() -> E) {
        let (top, height) = (self.y, self.row);
        self.at.insert(id, (top, height));
        self.y += height;
        if top + height < self.range.0 || top > self.range.1 {
            self.gap += height;
        } else {
            self.close_gap();
            self.elements.push(build().into_any_element());
        }
    }

    fn is_empty(&self) -> bool {
        self.elements.is_empty() && self.gap == 0.0
    }
}

/// Which kinds of items the browser lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BrowserFilter {
    #[default]
    All,
    Instruments,
    Effects,
    Samples,
}

impl BrowserFilter {
    const ALL: [Self; 4] = [Self::All, Self::Instruments, Self::Effects, Self::Samples];

    fn label(self) -> &'static str {
        match self {
            Self::All => msg("All"),
            Self::Instruments => msg("Instruments"),
            Self::Effects => msg("Effects"),
            Self::Samples => msg("Samples"),
        }
    }

    fn shows_instruments(self) -> bool {
        matches!(self, Self::All | Self::Instruments)
    }

    fn shows_effects(self) -> bool {
        matches!(self, Self::All | Self::Effects)
    }

    fn shows_samples(self) -> bool {
        matches!(self, Self::All | Self::Samples)
    }
}

/// A built-in plug-in the browser offers.
struct Plugin {
    name: &'static str,
    /// Its group when grouped by type.
    group: &'static str,
    plugin: PluginKind,
}

/// Built-in instruments. Installed instruments (CLAP, VST3, VST2) are listed with them.
const PLUGINS: [Plugin; 4] = [
    Plugin {
        name: msg("Subtractive"),
        group: msg("Synths"),
        plugin: PluginKind::Subtractive,
    },
    Plugin {
        name: msg("Piano"),
        group: msg("Keys"),
        plugin: PluginKind::Piano,
    },
    Plugin {
        name: msg("Drums"),
        group: msg("Drums"),
        plugin: PluginKind::Drums,
    },
    Plugin {
        name: msg("Sampler"),
        group: msg("Samplers"),
        plugin: PluginKind::Sampler,
    },
];

/// Built-in effects.
const EFFECTS: [Plugin; 7] = {
    use crate::effects::EffectType;
    [
        Plugin {
            name: msg("EQ"),
            group: msg("EQ"),
            plugin: PluginKind::Effect(EffectType::Eq),
        },
        Plugin {
            name: msg("Compressor"),
            group: msg("Dynamics"),
            plugin: PluginKind::Effect(EffectType::Compressor),
        },
        Plugin {
            name: msg("Delay"),
            group: msg("Delay"),
            plugin: PluginKind::Effect(EffectType::Delay),
        },
        Plugin {
            name: msg("Reverb"),
            group: msg("Reverb"),
            plugin: PluginKind::Effect(EffectType::Reverb),
        },
        Plugin {
            name: msg("Filter"),
            group: msg("Filter"),
            plugin: PluginKind::Effect(EffectType::Filter),
        },
        Plugin {
            name: msg("Saturation"),
            group: msg("Distortion"),
            plugin: PluginKind::Effect(EffectType::Saturation),
        },
        Plugin {
            name: msg("Chorus"),
            group: msg("Modulation"),
            plugin: PluginKind::Effect(EffectType::Chorus),
        },
    ]
};

/// Instrument types, in the order their groups are listed, each with the words in a
/// plug-in's feature tags that put it there.
const INSTRUMENT_TYPES: [(&str, &[&str]); 4] = [
    (msg("Drums"), &["drum", "drums", "percussion"]),
    (msg("Samplers"), &["sampler", "sample"]),
    (msg("Keys"), &["piano", "keys", "organ", "ep"]),
    (
        msg("Synths"),
        &["synth", "synthesizer", "synthesiser", "generator"],
    ),
];

/// Effect types, likewise. The first match wins: an analyser tagged "utility" is analysis.
const EFFECT_TYPES: [(&str, &[&str]); 11] = [
    (msg("EQ"), &["eq", "equalizer", "equaliser"]),
    (
        msg("Dynamics"),
        &[
            "dynamics",
            "compressor",
            "limiter",
            "gate",
            "expander",
            "esser",
            "transient",
        ],
    ),
    (msg("Reverb"), &["reverb", "room", "hall"]),
    (msg("Delay"), &["delay", "echo"]),
    (
        msg("Modulation"),
        &[
            "modulation",
            "chorus",
            "flanger",
            "phaser",
            "tremolo",
            "vibrato",
        ],
    ),
    (
        msg("Distortion"),
        &[
            "distortion",
            "saturation",
            "saturator",
            "overdrive",
            "bitcrusher",
            "crusher",
            "waveshaper",
            "lofi",
        ],
    ),
    (msg("Filter"), &["filter"]),
    (msg("Pitch"), &["pitch", "shifter", "harmonizer", "tuner"]),
    (
        msg("Analysis"),
        &[
            "analyzer", "analyser", "analysis", "meter", "scope", "spectrum",
        ],
    ),
    (msg("Mastering"), &["mastering"]),
    (
        msg("Utility"),
        &["utility", "tools", "tool", "mixing", "spatial", "surround"],
    ),
];

/// `name` as shown: translated when it is one of the browser's own texts (a built-in's
/// name, a group, "built-in"), as it is otherwise (a plug-in's or maker's name). Rows and
/// groups keep the English, which ids and the saved open groups are made of.
pub(crate) fn shown(name: &str) -> String {
    let own = PLUGINS
        .iter()
        .chain(&EFFECTS)
        .flat_map(|plugin| [plugin.name, plugin.group])
        .chain(
            INSTRUMENT_TYPES
                .iter()
                .chain(&EFFECT_TYPES)
                .map(|(group, _)| *group),
        )
        .chain([OTHER, msg("built-in")])
        .find(|own| *own == name);
    own.map_or_else(|| name.to_owned(), |own| tr(own).to_owned())
}

/// The group a plug-in gets for anything its tags do not place.
const OTHER: &str = msg("Other");

/// An installed plug-in's type, from its feature tags ("audio-effect", "Fx|Delay"…).
pub(crate) fn hosted_type(info: &justice_plugins::PluginInfo) -> &'static str {
    let words: Vec<String> = info
        .features
        .iter()
        .flat_map(|feature| {
            feature
                .split(|c: char| !c.is_alphanumeric())
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        })
        .collect();
    let types: &[(&str, &[&str])] = match info.kind {
        justice_plugins::PluginKind::Instrument => &INSTRUMENT_TYPES,
        justice_plugins::PluginKind::Effect => &EFFECT_TYPES,
    };
    types
        .iter()
        .find(|(_, tags)| words.iter().any(|word| tags.contains(&word.as_str())))
        .map_or(OTHER, |(name, _)| name)
}

/// The group a built-in effect is listed in.
pub(crate) fn builtin_effect_group(effect: crate::effects::EffectType) -> &'static str {
    EFFECTS
        .iter()
        .find(|plugin| plugin.plugin.effect() == Some(effect))
        .map_or(OTHER, |plugin| plugin.group)
}

/// Where a type's group sits in the "All plug-ins" panel and the effect list.
fn group_rank(group: &str, section: Section) -> (usize, String) {
    let order: Vec<&str> = match section {
        Section::Instruments => INSTRUMENT_TYPES.iter().map(|(name, _)| *name).collect(),
        Section::Effects => EFFECT_TYPES.iter().map(|(name, _)| *name).collect(),
    };
    let rank = order
        .iter()
        .position(|name| *name == group)
        .unwrap_or(if group == OTHER {
            usize::MAX
        } else {
            order.len()
        });
    (rank, group.to_lowercase())
}

/// An installed plug-in's type group and its place among the groups.
pub(crate) fn hosted_group(info: &justice_plugins::PluginInfo) -> (String, (usize, String)) {
    let group = hosted_type(info).to_owned();
    let section = match info.kind {
        justice_plugins::PluginKind::Instrument => Section::Instruments,
        justice_plugins::PluginKind::Effect => Section::Effects,
    };
    let rank = group_rank(&group, section);
    (group, rank)
}

/// Where an effect group is listed among the effect types.
pub(crate) fn effect_group_rank(group: &str) -> (usize, String) {
    group_rank(group, Section::Effects)
}

/// The two plug-in sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Instruments,
    Effects,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Instruments => msg("Instruments"),
            Self::Effects => msg("Effects"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Instruments => "instruments",
            Self::Effects => "effects",
        }
    }
}

/// What a plug-in row does when clicked or dragged.
#[derive(Clone)]
pub(crate) enum Action {
    Builtin(PluginKind),
    Hosted(justice_plugins::PluginInfo),
}

/// A plug-in row.
struct Row {
    name: SharedString,
    /// Its tag: "built-in", or the plug-in's maker, else its format.
    detail: SharedString,
    section: Section,
    starred: bool,
    builtin: bool,
    action: Action,
}

/// Where a row sits in its tab: starred first, then built-in, then the rest, each by name.
fn row_order(starred: bool, builtin: bool, name: &str) -> (bool, bool, String) {
    (!starred, !builtin, name.to_lowercase())
}

/// What a double-click, the "+" or Enter does with a plug-in: an instrument always gets a
/// new track (only a drag onto a track replaces one), an effect goes on the selected track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PluginUse {
    /// A new track playing it.
    New,
    /// On this track (an effect).
    On(usize),
    /// An effect with no track selected: said so, no track guessed.
    Nowhere,
}

pub(crate) fn plugin_use(effect: bool, selected: Option<usize>) -> PluginUse {
    match (effect, selected) {
        (false, _) => PluginUse::New,
        (true, Some(track)) => PluginUse::On(track),
        (true, None) => PluginUse::Nowhere,
    }
}

impl Action {
    fn is_effect(&self) -> bool {
        match self {
            Self::Builtin(kind) => kind.effect().is_some(),
            Self::Hosted(info) => info.kind == justice_plugins::PluginKind::Effect,
        }
    }
}

impl crate::app::Workspace {
    /// A plug-in double-clicked in the browser, its "+", or Enter on it (`plugin_use`).
    pub(crate) fn use_browser_plugin(&mut self, action: &Action, cx: &mut gpui::Context<'_, Self>) {
        match (plugin_use(action.is_effect(), self.selected_track), action) {
            (PluginUse::Nowhere, _) => {
                self.notify_user(tr("Select a track to add the effect to."), cx);
            }
            (PluginUse::New, Action::Builtin(kind)) => self.add_plugin_track(*kind, cx),
            (PluginUse::New, Action::Hosted(info)) => self.load_hosted(info, None, cx),
            (PluginUse::On(track), Action::Builtin(kind)) => {
                self.load_plugin_on(*kind, track, cx);
            }
            (PluginUse::On(track), Action::Hosted(info)) => {
                self.load_hosted(info, Some(track), cx);
            }
        }
    }
}

/// Props of the browser region.
#[derive(Clone, PartialEq)]
pub(crate) struct BrowserProps {
    /// The target takes an instrument (not a return or audio track).
    pub target_plays: bool,
    pub filter: BrowserFilter,
    pub query: SharedString,
    /// The search field is being typed in.
    /// The search being typed.
    pub searching: Option<crate::text_input::Typed>,
    /// Every sample in the places, for search.
    pub samples: Arc<Vec<SampleFile>>,
    /// Installed plugins (CLAP, VST3, VST2).
    pub hosted: Arc<Vec<justice_plugins::PluginInfo>>,
    pub settings: Arc<BrowserSettings>,
    pub places: Arc<Vec<Place>>,
    /// What each open folder holds.
    pub listings: Arc<HashMap<PathBuf, Arc<Vec<Entry>>>>,
    /// The sample playing as a preview.
    pub previewing: Option<PathBuf>,
    /// The sample selected: a click on it again plays it again from the start.
    pub selected_sample: Option<PathBuf>,
    /// Small waveforms of the samples, as they are made.
    pub thumbnails: crate::waveform::Thumbnails,
    /// Where the search field is painted, while it is edited.
    pub field_bounds: BoundsCell,
    /// The entry the arrow keys are on, while the browser has the keyboard.
    pub cursor: Option<SharedString>,
    /// Where the browser is painted.
    pub bounds: BoundsCell,
    pub scroll: ListScroll,
    pub row_index: RowIndex,
}

impl BrowserProps {
    /// The rows of a section that match the search, in their order (`row_order`). The search
    /// also finds type words ("reverb") and makers ("LSP").
    fn rows(&self, section: Section, matches: &dyn Fn(&str) -> bool) -> Vec<Row> {
        let builtins: &[Plugin] = match section {
            Section::Instruments => &PLUGINS,
            Section::Effects => &EFFECTS,
        };
        let wanted = match section {
            Section::Instruments => justice_plugins::PluginKind::Instrument,
            Section::Effects => justice_plugins::PluginKind::Effect,
        };
        let builtin = builtins
            .iter()
            .filter(|plugin| {
                matches(plugin.name)
                    || matches(plugin.group)
                    || matches(tr(plugin.name))
                    || matches(tr(plugin.group))
            })
            .map(|plugin| Row {
                name: plugin.name.into(),
                // Most are built in: only the installed ones say whose they are.
                detail: SharedString::default(),
                section,
                starred: false,
                builtin: true,
                action: Action::Builtin(plugin.plugin),
            });
        let hosted = self
            .hosted
            .iter()
            .filter(|info| info.kind == wanted)
            // Without a search, only the starred and recent ones: the rest are in the
            // "All plug-ins" panel.
            .filter(|info| !self.query.is_empty() || self.settings.shows_plugin(&info.id))
            .filter(|info| {
                matches(&info.name)
                    || matches(&info.vendor)
                    || matches(hosted_type(info))
                    || info.features.iter().any(|feature| matches(feature))
            })
            .map(|info| Row {
                name: info.name.clone().into(),
                detail: if info.vendor.trim().is_empty() {
                    info.format.label().into()
                } else {
                    info.vendor.clone().into()
                },
                section,
                starred: self.settings.starred.contains(&info.id),
                builtin: false,
                action: Action::Hosted(info.clone()),
            });
        let mut rows: Vec<Row> = builtin.chain(hosted).collect();
        rows.sort_by_cached_key(|row| row_order(row.starred, row.builtin, &row.name));
        rows
    }

    /// The entries the arrow keys walk, in the order the browser shows them.
    pub(crate) fn nav_entries(&self) -> Vec<Nav> {
        let query = self.query.to_lowercase();
        let searching = !query.is_empty();
        let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let mut out = Vec::new();
        for (section, shown) in [
            (Section::Instruments, self.filter.shows_instruments()),
            (Section::Effects, self.filter.shows_effects()),
        ] {
            if !shown {
                continue;
            }
            if !searching && self.settings.closed_sections.contains(section.key()) {
                continue;
            }
            out.extend(self.rows(section, &matches).into_iter().map(|row| Nav {
                id: plugin_id(&row),
                depth: 0,
                item: NavItem::Plugin(row.action),
            }));
        }
        if self.filter.shows_samples() {
            if searching {
                out.extend(
                    self.samples
                        .iter()
                        .filter(|sample| matches(&sample.name))
                        .map(|sample| Nav {
                            id: sample_id(&sample.path),
                            depth: 0,
                            item: NavItem::Sample(sample.clone()),
                        }),
                );
            } else {
                for place in self.places.iter() {
                    self.folder_nav(&place.path, 0, &mut out);
                }
            }
        }
        out
    }

    fn folder_nav(&self, folder: &Path, depth: usize, out: &mut Vec<Nav>) {
        let open = self.settings.open_folders.contains(folder);
        out.push(Nav {
            id: folder_id(folder),
            depth,
            item: NavItem::Folder {
                path: folder.to_path_buf(),
                open,
            },
        });
        if !open || depth >= MAX_TREE_DEPTH {
            return;
        }
        let Some(entries) = self.listings.get(folder) else {
            return;
        };
        for entry in entries.iter() {
            match entry {
                Entry::Folder { path, .. } => self.folder_nav(path, depth + 1, out),
                Entry::Sample(sample) => out.push(Nav {
                    id: sample_id(&sample.path),
                    depth: depth + 1,
                    item: NavItem::Sample(sample.clone()),
                }),
            }
        }
    }

    /// A plug-in section: its heading, then one flat list.
    fn section(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        section: Section,
        searching: bool,
        matches: &dyn Fn(&str) -> bool,
        out: &mut Rows,
    ) {
        let rows = self.rows(section, matches);
        if rows.is_empty() && searching {
            return;
        }
        let key = section.key();
        let open = searching || !self.settings.closed_sections.contains(key);
        // On the first plug-in heading shown.
        let first = if self.filter.shows_instruments() {
            Section::Instruments
        } else {
            Section::Effects
        };
        let all = (section == first && !searching && !self.hosted.is_empty())
            .then(|| all_plugins_button(t, ws, self.hosted.len()).into_any_element());
        out.push(category(
            t,
            tr(section.title()),
            Some(rows.len()),
            (!searching).then_some((ws, key, open)),
            all,
        ));
        if !open {
            return;
        }
        // Each is a row of the list of its own, so the arrow keys can scroll to it; only
        // the plain rows are built, as cheap as before.
        for row in rows {
            let id = plugin_id(&row);
            out.entry(id, || self.plugin_row(t, ws, row));
        }
    }

    fn plugin_row(&self, t: &Theme, ws: &WorkspaceHandle, row: Row) -> Stateful<Div> {
        let theme = t.clone();
        let id = plugin_id(&row);
        let focused = self.cursor.as_ref() == Some(&id);
        let cursor = id.clone();
        let base = item(t, self.settings.row_size, shown(&row.name))
            .pl(px(8.0))
            .when(focused, |row| cursor_style(t, row))
            .when(!row.detail.is_empty(), |item| {
                item.child(format_tag(t, shown(&row.detail).into()))
            })
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, _, _, _| {
                    this.browser_cursor = Some(cursor.clone());
                }),
            )
            .id(id.clone());
        let used = row.action.clone();
        let base = base
            .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
                // One click only picks the row.
                if event.click_count() == 2 {
                    this.use_browser_plugin(&used, cx);
                }
                cx.notify();
            }))
            .child(add_button(t, ws, id, row.action.clone(), focused));
        match row.action {
            Action::Builtin(kind) => base
                .on_drag(Dragged::Plugin(kind), move |dragged, _, _, cx| {
                    crate::drag::ghost(dragged, &theme, cx)
                }),
            Action::Hosted(info) => {
                let starred = self.settings.starred.contains(&info.id);
                base.child(star_button(t, ws, &info.id, starred))
                    .on_drag(Dragged::Hosted(info), move |dragged, _, _, cx| {
                        crate::drag::ghost(dragged, &theme, cx)
                    })
            }
        }
    }

    /// The samples: while searching, every match across the places; otherwise the
    /// places as folder trees.
    fn samples_section(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        searching: bool,
        matches: &dyn Fn(&str) -> bool,
        out: &mut Rows,
    ) {
        if searching {
            let found: Vec<&SampleFile> = self
                .samples
                .iter()
                .filter(|sample| matches(&sample.name))
                .collect();
            if found.is_empty() {
                return;
            }
            out.push(category(t, tr("Samples"), Some(found.len()), None, None));
            let twins = twins(found.iter().map(|sample| sample.path.as_path()));
            for sample in found {
                let shown = twins.contains(file_stem(&sample.path));
                let folder = sample
                    .path
                    .parent()
                    .map(crate::places::folder_name)
                    .unwrap_or_default();
                out.entry(sample_id(&sample.path), || {
                    self.sample_row(t, ws, sample, folder, 0, shown)
                });
            }
            return;
        }
        let open = !self.settings.closed_sections.contains("samples");
        out.push(category(
            t,
            tr("Samples"),
            None,
            Some((ws, "samples", open)),
            Some(link_button(t, ws).into_any_element()),
        ));
        if !open {
            return;
        }
        for place in self.places.iter() {
            let open = self.settings.open_folders.contains(&place.path);
            let id = folder_id(&place.path);
            let focused = self.cursor.as_ref() == Some(&id);
            out.entry(id, || {
                folder_row(
                    t,
                    ws,
                    self.settings.row_size,
                    // The user's folders keep their names.
                    if place.linked {
                        &place.name
                    } else {
                        tr("Library")
                    },
                    &place.path,
                    0,
                    open,
                    place.linked,
                    focused,
                )
            });
            if open {
                self.folder_children(t, ws, &place.path, 1, out);
            }
        }
    }

    fn folder_children(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        folder: &Path,
        depth: usize,
        out: &mut Rows,
    ) {
        let Some(entries) = self.listings.get(folder) else {
            return;
        };
        if entries.is_empty() {
            out.push(
                note(t, tr("No folders or audio files here."))
                    .pl(px(INDENT * depth as f32 + 18.0))
                    .pt(px(2.0)),
            );
        }
        let twins = twins(entries.iter().filter_map(|entry| match entry {
            Entry::Sample(sample) => Some(sample.path.as_path()),
            Entry::Folder { .. } => None,
        }));
        for entry in entries.iter() {
            match entry {
                Entry::Folder { name, path } => {
                    let open = self.settings.open_folders.contains(path);
                    let id = folder_id(path);
                    let focused = self.cursor.as_ref() == Some(&id);
                    out.entry(id, || {
                        folder_row(
                            t,
                            ws,
                            self.settings.row_size,
                            name,
                            path,
                            depth,
                            open,
                            false,
                            focused,
                        )
                    });
                    if open && depth < MAX_TREE_DEPTH {
                        self.folder_children(t, ws, path, depth + 1, out);
                    }
                }
                Entry::Sample(sample) => {
                    out.entry(sample_id(&sample.path), || {
                        self.sample_row(
                            t,
                            ws,
                            sample,
                            sample.kind.clone(),
                            depth,
                            twins.contains(file_stem(&sample.path)),
                        )
                    });
                }
            }
        }
    }

    fn sample_row(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        sample: &SampleFile,
        detail: String,
        depth: usize,
        extension_shown: bool,
    ) -> Stateful<Div> {
        let theme = t.clone();
        let playing = self.previewing.as_deref() == Some(sample.path.as_path());
        let selected = self.selected_sample.as_deref() == Some(sample.path.as_path());
        let clicked = sample.clone();
        let hover = t.control;
        // Quiet, so the names lead; the accent while it plays or is picked.
        let wave_colors = if playing || selected {
            crate::waveform::WaveColors::on(t, t.accent)
        } else {
            let grey = mix_over(t.panel, t.text, 0.5);
            crate::waveform::WaveColors {
                ink: grey,
                flip: false,
            }
        };
        // Only where two files differ by it alone.
        let extension = extension_shown
            .then(|| sample.path.extension())
            .flatten()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        let found = self.thumbnails.get(&sample.path);
        let length = found.map(|found| length_text(found.seconds));
        let size = self.settings.row_size;
        let searched = depth == 0 && !detail.is_empty() && detail != sample.kind;
        // One line at every size: while searching, the folder follows the name, quieter.
        let name = div()
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .child(
                div()
                    .flex_none()
                    .text_color(if playing { t.accent } else { t.text })
                    .child(sample.name.clone()),
            )
            .child(div().flex_none().text_color(t.text_muted).child(extension))
            .when(searched, |name| {
                name.child(
                    div()
                        .min_w(px(0.0))
                        .ml(px(6.0))
                        .text_size(px(size.text() - 1.5))
                        .text_color(t.text_muted)
                        .truncate()
                        .child(detail.clone()),
                )
            });
        let (thumb_w, thumb_h) = size.thumbnail();
        let midi = crate::midi_files::is_midi(&sample.path);
        let dragged = if midi {
            Dragged::Midi(sample.clone())
        } else {
            Dragged::Sample(sample.clone())
        };
        let thumbnail = found.map(|found| found.peaks.clone());
        div()
            .id(SharedString::from(format!(
                "sample:{}",
                sample.path.display()
            )))
            .group("browser-item")
            .flex()
            .items_center()
            .gap(px(7.0))
            .flex_none()
            .h(px(size.row()))
            .mx(px(4.0))
            // Under its folder's name: past the folder's guides and chevron.
            .pl(px(4.0))
            .pr(px(6.0))
            .rounded(theme::RADIUS_SMALL)
            .cursor_pointer()
            .text_size(px(size.text()))
            .when(selected, |row| {
                row.bg(mix_over(t.panel, t.accent, 0.16))
                    .border_l_2()
                    .border_color(t.accent)
            })
            .when(!selected, |row| row.hover(move |style| style.bg(hover)))
            .child(guides(t, depth))
            .child(div().flex_none().w(px(9.0)))
            .child(name)
            .child(
                div().flex_none().w(px(thumb_w)).h(px(thumb_h)).child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), window, _| {
                            if let Some(columns) = &thumbnail {
                                crate::waveform::paint_thumbnail(
                                    window,
                                    bounds,
                                    columns,
                                    wave_colors,
                                );
                            }
                        },
                    )
                    .size_full(),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(34.0))
                    .text_right()
                    .font_family(theme::mono_font())
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .children(length),
            )
            .on_drag(dragged, {
                // Dragging a sample away ends its preview.
                let stop = ws.listener(|this, _: &(), _, cx| {
                    if this.previewing.is_some() {
                        this.stop_preview(cx);
                    }
                });
                move |dragged, _, window, cx| {
                    stop(&(), window, cx);
                    crate::drag::ghost(dragged, &theme, cx)
                }
            })
            .on_mouse_down(MouseButton::Left, {
                let cursor = sample_id(&sample.path);
                ws.listener(move |this, _, _, _| this.browser_cursor = Some(cursor.clone()))
            })
            // The whole file name leads the help bar's text, as the row may leave it out.
            .help({
                let (_, what) = crate::help::split(tr(if midi { MIDI_HELP } else { SAMPLE_HELP }));
                let file = sample
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                format!("{file}: {what}")
            })
            .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
                this.click_sample(&clicked, event.click_count(), cx);
            }))
    }
}

/// The help bar over a sample: what the Samples list's one line under it only begins.
const SAMPLE_HELP: &str = msg(
    "Sample: an audio file to hear and use [Click] hear it, again from the start \
     [Double-click] add it as Preferences say: the drum editor's chosen pad, the arrangement \
     or a new sampler [Drag] onto the timeline, the track list or a drum pad [Enter] add the \
     chosen one",
);

/// The help bar over a MIDI file.
const MIDI_HELP: &str = msg(
    "MIDI file: notes to add to the song, each part on a track of its own [Double-click] add \
     it at the playhead [Drag] onto the timeline",
);

/// A file's name without its extension.
fn file_stem(path: &Path) -> &std::ffi::OsStr {
    path.file_stem().unwrap_or_default()
}

/// The names (without extension) that more than one of `paths` share.
fn twins<'a>(
    paths: impl Iterator<Item = &'a Path>,
) -> std::collections::HashSet<&'a std::ffi::OsStr> {
    let mut seen = std::collections::HashSet::new();
    let mut twins = std::collections::HashSet::new();
    for path in paths {
        let stem = file_stem(path);
        if !seen.insert(stem) {
            twins.insert(stem);
        }
    }
    twins
}

/// A sample's length: "0.6 s" under a minute, "1:05" from one.
fn length_text(seconds: f32) -> String {
    if seconds < 59.95 {
        format!("{seconds:.1} s")
    } else {
        let whole = seconds.round() as u32;
        format!("{}:{:02}", whole / 60, whole % 60)
    }
}

/// Indent per folder level.
const INDENT: f32 = 12.0;
/// A row's nesting: a thin line per folder level it sits in, where that folder's chevron is.
fn guides(t: &Theme, depth: usize) -> Div {
    let line = mix_over(t.panel, t.text, 0.18);
    div()
        .flex_none()
        .flex()
        .h_full()
        .children((0..depth).map(move |_| {
            div()
                .flex_none()
                .w(px(INDENT))
                .h_full()
                .pl(px(4.5))
                .child(div().w(px(1.0)).h_full().bg(line))
        }))
}

/// The deepest a folder tree opens.
const MAX_TREE_DEPTH: usize = 12;

impl Props for BrowserProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let query = self.query.to_lowercase();
        let searching = !query.is_empty();
        let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);

        let shown = -f32::from(self.scroll.0.offset().y);
        let view = f32::from(self.scroll.0.bounds().size.height);
        let measured = self.row_index.0.borrow().measured.clone();
        let mut rows = Rows::new(
            self.settings.row_size.row(),
            built_range(shown, view),
            measured,
        );
        let shows_plugins = self.filter.shows_instruments() || self.filter.shows_effects();
        if self.filter.shows_instruments() {
            self.section(t, ws, Section::Instruments, searching, &matches, &mut rows);
        }
        if self.filter.shows_effects() {
            self.section(t, ws, Section::Effects, searching, &matches, &mut rows);
        }
        if shows_plugins && !searching {
            if self.hosted.is_empty() {
                rows.push(
                    note(
                        t,
                        tr(
                            "No installed plug-ins found. Justice looks for CLAP, VST3 and VST2 \
                         plug-ins in ~/.clap, ~/.vst3, ~/.vst and /usr/lib/{clap,vst3,vst}.",
                        ),
                    )
                    .into_any_element(),
                );
            }
            let hover = t.control;
            rows.push(
                div()
                    .id("clap-rescan")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(24.0))
                    .mx(px(4.0))
                    .mt(px(4.0))
                    .px(px(6.0))
                    .rounded(theme::RADIUS_SMALL)
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.accent)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .child(crate::icons::icon(Icon::Search, 12.0, t.accent))
                    .child(tr("Scan for plug-ins again"))
                    .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                        this.rescan_plugins(cx);
                        this.notify_user(tr("Scanning for plug-ins…"), cx);
                    }))
                    .into_any_element(),
            );
            rows.push(
                div()
                    .id("plugin-manager-open")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(24.0))
                    .mx(px(4.0))
                    .px(px(6.0))
                    .rounded(theme::RADIUS_SMALL)
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text_muted)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .child(tr("Manage plug-ins…"))
                    .on_click(ws.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_settings(crate::settings::SettingsPage::PlugIns, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        if self.filter.shows_samples() {
            self.samples_section(t, ws, searching, &matches, &mut rows);
        }
        if rows.is_empty() && searching {
            rows.push(note(
                t,
                tr_format!("Nothing matches “{query}”.", query = self.query),
            ));
        }

        rows.close_gap();
        self.row_index.0.borrow_mut().at = std::mem::take(&mut rows.at);
        let rows = rows.elements;
        let list = div()
            .id("browser-list")
            .track_scroll(&self.scroll.0)
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .pb(px(8.0))
            .children(rows);

        let drop_tint = crate::widgets::mix_over(t.panel, t.accent, 0.22);
        let painted = self.bounds.0.clone();
        div()
            .id("browser")
            .relative()
            .help(tr(
                "Browser: double-click an instrument (or its +) for a new track playing it, an \
                 effect to add it to the selected track's devices; drag either onto a track to \
                 put it there; click a sample to hear it, drag it into the song",
            ))
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            // Where it is: a press inside gives it the arrow keys.
            .child(
                canvas(
                    move |bounds, _, _| painted.set(Some(bounds)),
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            // Files and folders from the file manager: folders are linked.
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_tint))
            .on_drop(ws.listener(|this, paths: &ExternalPaths, _, cx| {
                this.drop_paths_on_browser(paths.paths(), cx);
            }))
            .child(search_field(
                t,
                ws,
                &self.query,
                self.searching.as_ref(),
                &self.field_bounds,
            ))
            .child(
                // One segmented control, on one line.
                div()
                    .flex()
                    .mx(px(8.0))
                    .mb(px(8.0))
                    .p(px(2.0))
                    .rounded(theme::RADIUS)
                    .bg(t.control)
                    .children(BrowserFilter::ALL.into_iter().map(|filter| {
                        chip(t, tr(filter.label()), filter == self.filter)
                            .id(filter.label())
                            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                                this.browser_filter = filter;
                                // Files may have been added since: look again.
                                this.refresh_places();
                                cx.notify();
                            }))
                    })),
            )
            .child(div().h(px(1.0)).flex_none().bg(t.border))
            .child(list)
            .into_any_element()
    }
}

/// The star on an installed plug-in's row: a starred one stays in the browser.
pub(crate) fn star_button(
    t: &Theme,
    ws: &WorkspaceHandle,
    id: &str,
    starred: bool,
) -> Stateful<Div> {
    let plugin = id.to_owned();
    let hover = t.control;
    div()
        .id(SharedString::from(format!("star:{id}")))
        .flex_none()
        .px(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if starred { t.accent } else { t.text_muted })
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(if starred { "★" } else { "☆" })
        .help(if starred {
            tr("Starred: stays in the browser. Click to take the star away")
        } else {
            tr("Star: keep this plug-in in the browser")
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.toggle_plugin_star(&plugin, cx);
        }))
}

/// "All ›" on the first plug-in heading: opens the panel listing every installed
/// plug-in.
fn all_plugins_button(t: &Theme, ws: &WorkspaceHandle, count: usize) -> Stateful<Div> {
    heading_button(t, "all-plugins", tr("All ›"))
        .help(tr_format!(
            "All plug-ins: every installed plug-in ({count}), to search, star and add. The \
             browser lists only the starred and recent ones",
            count = count
        ))
        .on_click(ws.listener(|this, _: &ClickEvent, window, cx| {
            this.open_plugin_picker(window, cx);
        }))
}

/// A quiet text button at a heading's right, muted like the heading.
fn heading_button(t: &Theme, id: &'static str, label: &'static str) -> Stateful<Div> {
    let hover = t.control;
    div()
        .id(id)
        .flex_none()
        .px(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text_muted)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label)
}
/// The entry the arrow keys are on: the accent wash and bar of a selected sample.
fn cursor_style<E: Styled>(t: &Theme, row: E) -> E {
    row.bg(mix_over(t.panel, t.accent, 0.16))
        .border_l_2()
        .border_color(t.accent)
}

/// An installed plug-in's maker or format, as quiet text.
fn format_tag(t: &Theme, text: SharedString) -> Div {
    div()
        .flex_none()
        .max_w(px(90.0))
        .ml(px(6.0))
        .truncate()
        .text_size(crate::theme::FONT_SMALL)
        .text_color(t.text_muted)
        .child(text)
}
/// A folder in the samples tree; a linked folder at the top also offers to unlink it.
#[allow(clippy::too_many_arguments)]
fn folder_row(
    t: &Theme,
    ws: &WorkspaceHandle,
    size: RowSize,
    name: &str,
    path: &Path,
    depth: usize,
    open: bool,
    linked: bool,
    focused: bool,
) -> Stateful<Div> {
    let hover = t.control;
    let toggle = path.to_path_buf();
    let unlink = path.to_path_buf();
    let close_hover = t.border;
    let cursor = folder_id(path);
    div()
        .id(folder_id(path))
        .on_mouse_down(
            MouseButton::Left,
            ws.listener(move |this, _, _, _| {
                this.browser_cursor = Some(cursor.clone());
            }),
        )
        .when(focused, |row| cursor_style(t, row))
        .group("browser-item")
        .flex()
        .items_center()
        .gap(px(6.0))
        .flex_none()
        .h(px(size.row()))
        .mx(px(4.0))
        .pl(px(4.0))
        .pr(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(px(size.text()))
        .text_color(t.text)
        .font_weight(FontWeight::MEDIUM)
        .child(guides(t, depth))
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            this.toggle_folder(&toggle, cx);
        }))
        .child(crate::icons::icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            10.0,
            t.text_muted,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .child(name.to_owned()),
        )
        .when(linked, |row| {
            row.child(
                div()
                    .id(SharedString::from(format!("unlink:{}", unlink.display())))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.0))
                    .rounded(theme::RADIUS_SMALL)
                    .invisible()
                    .group_hover("browser-item", |style| style.visible())
                    .hover(move |style| style.bg(close_hover))
                    .child(crate::icons::icon(Icon::Close, 10.0, t.text_muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.unlink_folder(&unlink, cx);
                    })),
            )
        })
}

/// "+ Folder" on the Samples heading: picks folders to show in the browser.
fn link_button(t: &Theme, ws: &WorkspaceHandle) -> Stateful<Div> {
    heading_button(t, "link-folder", tr("+ Folder"))
        .help(tr("Link folder: show a folder of yours here"))
        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.prompt_link_folder(cx);
        }))
}
/// The search field: a click starts typing; while typing it shows a caret.
fn search_field(
    t: &Theme,
    ws: &WorkspaceHandle,
    query: &SharedString,
    typing: Option<&crate::text_input::Typed>,
    bounds: &BoundsCell,
) -> Stateful<Div> {
    let cell = bounds.0.clone();
    let empty = query.is_empty();
    let focused = typing.is_some();
    div()
        .id("browser-search")
        .relative()
        .flex()
        .items_center()
        .gap(px(6.0))
        .m(px(8.0))
        .h(px(26.0))
        .px(px(8.0))
        .rounded(theme::RADIUS)
        .bg(t.control)
        .border_1()
        .border_color(if focused { t.accent } else { t.control })
        .cursor(gpui::CursorStyle::IBeam)
        .text_size(crate::theme::FONT_TEXT)
        .child(crate::icons::icon(
            crate::icons::Icon::Search,
            12.0,
            t.text_muted,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(!empty && !focused, |row| {
                    row.text_color(t.text).child(query.clone())
                })
                .when_some(typing, |row, typed| {
                    row.text_color(t.text)
                        .child(crate::widgets::edited_text(t, typed, 14.0))
                })
                .when(empty && !focused, |row| {
                    row.text_color(t.text_muted).child(tr("Search"))
                }),
        )
        .when(focused, |field| {
            // Reports where the field is, so a click outside it ends the edit.
            field.child(
                canvas(move |b, _, _| cell.set(Some(b)), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.edit_search(cx)))
}

/// One segment of the filter control: the chosen one raised, the others quiet.
fn chip(t: &Theme, label: &'static str, active: bool) -> Div {
    let raised = mix_over(t.control, t.text, 0.12);
    div()
        .flex_auto()
        .flex()
        .items_center()
        .justify_center()
        .h(px(20.0))
        .px(px(2.0))
        .rounded(theme::RADIUS_SMALL)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_size(crate::theme::FONT_SMALL)
        .cursor_pointer()
        .when(active, |chip| {
            chip.bg(raised)
                .text_color(t.text)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |chip| {
            chip.text_color(t.text_muted)
                .hover(move |style| style.bg(raised))
        })
        .child(label)
}
/// The "+" at a plug-in row's right: what a double-click does (`plugin_use`). Shown on the
/// row under the pointer or the keyboard's cursor; its room is kept, so names stay put.
fn add_button(
    t: &Theme,
    ws: &WorkspaceHandle,
    id: SharedString,
    action: Action,
    focused: bool,
) -> impl IntoElement {
    let hover = t.border;
    let effect = action.is_effect();
    div()
        .id(SharedString::from(format!("add:{id}")))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.0))
        .ml(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(t.control)
        .when(!focused, |button| {
            button
                .invisible()
                .group_hover("browser-item", |style| style.visible())
        })
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(crate::icons::Icon::Plus, 12.0, t.text))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .help(if effect {
            tr("Add: on the selected track's devices")
        } else {
            tr("New track: a new track playing it")
        })
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            // The row stays the one just used, not the one pressed before.
            this.browser_cursor = Some(id.clone());
            this.use_browser_plugin(&action, cx);
        }))
}
/// A section's heading: a quiet label and how many it holds, and a button at its right.
/// With `fold` (the workspace, the section's key and whether it is open) a click folds
/// the section to it or opens it again.
fn category(
    t: &Theme,
    label: &'static str,
    count: Option<usize>,
    fold: Option<(&WorkspaceHandle, &'static str, bool)>,
    action: Option<AnyElement>,
) -> Stateful<Div> {
    let hover = t.control;
    let chevron = fold.map(|(_, _, open)| {
        crate::icons::icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            10.0,
            t.text_muted,
        )
    });
    div()
        .id(SharedString::from(format!("browser-section-{label}")))
        .when_some(fold, |row, (ws, key, _)| {
            row.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_browser_section(key, cx);
                }))
        })
        .mx(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(26.0))
        .mt(px(8.0))
        .pl(px(6.0))
        .pr(px(4.0))
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .children(chevron)
        // Small capitals, so a heading reads apart from the rows without being louder.
        .child(label.to_uppercase())
        .children(count.map(|count| {
            div()
                .font_weight(FontWeight::NORMAL)
                .child(count.to_string())
        }))
        .child(div().flex_1())
        .children(action)
}
fn note(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(theme::PADDING)
        .pt(px(6.0))
        .text_size(crate::theme::FONT_SMALL)
        .text_color(t.text_muted)
        .child(text.into())
}

fn item(t: &Theme, size: RowSize, label: impl Into<SharedString>) -> Div {
    let hover = t.control;
    div()
        .group("browser-item")
        .flex()
        .items_center()
        .flex_none()
        .h(px(size.row()))
        .mx(px(4.0))
        .px(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(px(size.text()))
        .text_color(t.text)
        .child(crate::widgets::line(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a list of `n` rows, 20 px each, after one 30 px heading, over `range`.
    fn built(n: usize, range: (f32, f32)) -> (usize, Rows) {
        let mut rows = Rows::new(
            20.0,
            range,
            Rc::new(RefCell::new(HashMap::from([(0, 30.0)]))),
        );
        rows.push(div());
        let mut made = 0;
        for i in 0..n {
            rows.entry(SharedString::from(format!("r{i}")), || {
                made += 1;
                div()
            });
        }
        rows.close_gap();
        (made, rows)
    }

    #[test]
    fn only_rows_near_the_view_are_built() {
        // At the top: the heading and the rows down to the view's foot and past it.
        let (made, rows) = built(2000, built_range(0.0, 400.0));
        assert_eq!(made, 31);
        // Heading, rows, one space for the rest.
        assert_eq!(rows.elements.len(), 1 + 31 + 1);
        assert_eq!(rows.y, 30.0 + 2000.0 * 20.0);
        // In the middle: a space above and below.
        let (made, rows) = built(2000, built_range(20_000.0, 400.0));
        assert_eq!(made, 45);
        assert_eq!(rows.elements.len(), 1 + 1 + 45 + 1);
        assert_eq!(rows.at["r1000"], (30.0 + 20_000.0, 20.0));
        // At the end: no space after the last row.
        let (made, rows) = built(2000, built_range(39_630.0, 400.0));
        assert_eq!(made, 33);
        assert_eq!(rows.elements.len(), 1 + 1 + 33);
        // A list shorter than the view: every row, no space.
        let (made, rows) = built(5, built_range(0.0, 400.0));
        assert_eq!(made, 5);
        assert_eq!(rows.elements.len(), 6);
        // Before the first layout the view counts as tall.
        assert_eq!(built_range(0.0, 0.0), (0.0, FIRST_VIEW + OVERSCAN));
    }

    #[test]
    fn a_target_outside_the_view_scrolls_just_far_enough() {
        // In view: no scroll.
        assert_eq!(reveal_offset(100.0, 400.0, 200.0, 20.0), None);
        // Below: its foot lands on the view's foot.
        assert_eq!(reveal_offset(0.0, 400.0, 1000.0, 20.0), Some(620.0));
        // Above: its top lands on the view's top.
        assert_eq!(reveal_offset(5000.0, 400.0, 40.0, 20.0), Some(40.0));
        // Half out at the foot counts as out.
        assert_eq!(reveal_offset(0.0, 400.0, 390.0, 20.0), Some(10.0));
    }

    #[test]
    fn a_double_click_never_replaces_an_instrument() {
        // An instrument: a new track, whatever is selected.
        assert_eq!(plugin_use(false, Some(2)), PluginUse::New);
        assert_eq!(plugin_use(false, None), PluginUse::New);
        // An effect: on the selected track, or said so.
        assert_eq!(plugin_use(true, Some(2)), PluginUse::On(2));
        assert_eq!(plugin_use(true, None), PluginUse::Nowhere);
    }

    #[test]
    fn lengths_read_short_and_long() {
        assert_eq!(length_text(0.62), "0.6 s");
        assert_eq!(length_text(8.0), "8.0 s");
        assert_eq!(length_text(65.2), "1:05");
    }

    #[test]
    fn only_names_shared_by_two_files_show_their_extension() {
        let paths = [
            Path::new("a/Kick.wav"),
            Path::new("a/Kick.flac"),
            Path::new("a/Snare.wav"),
        ];
        let found = twins(paths.into_iter());
        assert!(found.contains(std::ffi::OsStr::new("Kick")));
        assert!(!found.contains(std::ffi::OsStr::new("Snare")));
    }

    #[test]
    fn starred_first_then_built_in_then_by_name() {
        let mut rows = [
            ("Zebra", false, false),
            ("drums", false, true),
            ("Surge", true, false),
            ("Piano", false, true),
            ("amp", false, false),
        ];
        rows.sort_by_key(|(name, starred, builtin)| row_order(*starred, *builtin, name));
        let names: Vec<&str> = rows.iter().map(|(name, ..)| *name).collect();
        assert_eq!(names, ["Surge", "drums", "Piano", "amp", "Zebra"]);
    }
}
