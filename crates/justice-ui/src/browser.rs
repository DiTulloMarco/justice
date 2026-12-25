//! The browser: what can be added to the project.
//!
//! A search field and filter chips (All, Instruments, Effects, Samples) on top, then the
//! matching items. Instruments and effects (built-in and installed) are grouped by type or by
//! maker, the user's choice; groups open and close. Samples are shown as folder trees: the
//! library and the folders the user links (`places`). It lists plug-ins, not their presets:
//! presets are chosen on the device itself, in its header.

use crate::help::Help as _;
use crate::{
    arrangement::BoundsCell,
    drag::{Dragged, PluginKind},
    icons::Icon,
    places::{BrowserSettings, Entry, GroupBy, Place, RowSize},
    region::{Props, WorkspaceHandle},
    samples::SampleFile,
    theme::{self, Hue, Theme},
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

/// Each entry's position among the list's rows, written by the last render.
#[derive(Clone, Default)]
pub(crate) struct RowIndex(pub Rc<RefCell<HashMap<SharedString, usize>>>);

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
    Group {
        key: String,
        count: usize,
        open: bool,
    },
    Plugin(Action),
    Folder {
        path: PathBuf,
        open: bool,
    },
    Sample(SampleFile),
}

fn group_id(key: &str) -> SharedString {
    SharedString::from(format!("group:{key}"))
}

fn folder_id(path: &Path) -> SharedString {
    SharedString::from(format!("folder:{}", path.display()))
}

pub(crate) fn sample_id(path: &Path) -> SharedString {
    SharedString::from(format!("sample:{}", path.display()))
}

fn plugin_id(row: &Row) -> SharedString {
    SharedString::from(format!("plugin:{}:{}:{}", row.group, row.name, row.detail))
}

/// The list being built: its rows, and where each entry landed among them.
struct Rows {
    elements: Vec<AnyElement>,
    index: HashMap<SharedString, usize>,
}

impl Rows {
    fn push(&mut self, element: impl IntoElement) {
        self.elements.push(element.into_any_element());
    }

    fn entry(&mut self, id: SharedString, element: impl IntoElement) {
        self.index.insert(id, self.elements.len());
        self.elements.push(element.into_any_element());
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

    /// The colour of the chip when chosen; All has none.
    fn hue(self) -> Option<Hue> {
        match self {
            Self::All => None,
            Self::Instruments => Some(Hue::Instrument),
            Self::Effects => Some(Hue::Effect),
            Self::Samples => Some(Hue::Sample),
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

/// The maker shown for built-in plug-ins.
const BUILT_IN_MAKER: &str = "Justice";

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

/// The group of plug-ins whose maker is not given.
const UNKNOWN_MAKER: &str = msg("Unknown maker");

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
        .chain([OTHER, UNKNOWN_MAKER, msg("built-in")])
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

/// Where a group sits in the list: the type order, or makers with Justice first.
fn group_rank(group: &str, by: GroupBy, section: Section) -> (usize, String) {
    let order: Vec<&str> = match (by, section) {
        (GroupBy::Maker, _) => vec![BUILT_IN_MAKER],
        (GroupBy::Type, Section::Instruments) => {
            INSTRUMENT_TYPES.iter().map(|(name, _)| *name).collect()
        }
        (GroupBy::Type, Section::Effects) => EFFECT_TYPES.iter().map(|(name, _)| *name).collect(),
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

/// An installed plug-in's group and its place among the groups, as the browser lists it.
pub(crate) fn hosted_group(
    info: &justice_plugins::PluginInfo,
    by: GroupBy,
) -> (String, (usize, String)) {
    let group = match by {
        GroupBy::Type => hosted_type(info).to_owned(),
        GroupBy::Maker if info.vendor.trim().is_empty() => UNKNOWN_MAKER.to_owned(),
        GroupBy::Maker => info.vendor.clone(),
    };
    let section = match info.kind {
        justice_plugins::PluginKind::Instrument => Section::Instruments,
        justice_plugins::PluginKind::Effect => Section::Effects,
    };
    let rank = group_rank(&group, by, section);
    (group, rank)
}

/// Where an effect group is listed among the effect types.
pub(crate) fn effect_group_rank(group: &str) -> (usize, String) {
    group_rank(group, GroupBy::Type, Section::Effects)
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

    fn hue(self) -> Hue {
        match self {
            Self::Instruments => Hue::Instrument,
            Self::Effects => Hue::Effect,
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Instruments => Icon::Piano,
            Self::Effects => Icon::Sparkles,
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
    detail: SharedString,
    group: String,
    action: Action,
}

/// Props of the browser region.
#[derive(Clone, PartialEq)]
pub(crate) struct BrowserProps {
    /// The track a plug-in loads onto, if one is selected.
    pub target: Option<SharedString>,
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
    /// The rows of a section that match the search, built-in first.
    fn rows(&self, section: Section, matches: &dyn Fn(&str) -> bool) -> Vec<Row> {
        let by = self.settings.group_by;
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
                detail: msg("built-in").into(),
                group: match by {
                    GroupBy::Type => plugin.group.to_owned(),
                    GroupBy::Maker => BUILT_IN_MAKER.to_owned(),
                },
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
                detail: info.format.label().into(),
                group: match by {
                    GroupBy::Type => hosted_type(info).to_owned(),
                    GroupBy::Maker if info.vendor.trim().is_empty() => UNKNOWN_MAKER.to_owned(),
                    GroupBy::Maker => info.vendor.clone(),
                },
                action: Action::Hosted(info.clone()),
            });
        builtin.chain(hosted).collect()
    }

    /// A section's rows in groups, sorted: groups by rank, members by name.
    fn groups(&self, section: Section, matches: &dyn Fn(&str) -> bool) -> Vec<(String, Vec<Row>)> {
        let by = self.settings.group_by;
        let mut groups: Vec<(String, Vec<Row>)> = Vec::new();
        for row in self.rows(section, matches) {
            match groups.iter_mut().find(|(name, _)| *name == row.group) {
                Some((_, members)) => members.push(row),
                None => groups.push((row.group.clone(), vec![row])),
            }
        }
        groups.sort_by_key(|(name, _)| group_rank(name, by, section));
        for (_, members) in &mut groups {
            members.sort_by_key(|row| row.name.to_lowercase());
        }
        groups
    }

    fn group_key(&self, section: Section, name: &str) -> String {
        format!(
            "{}:{}:{name}",
            section.key(),
            group_by_key(self.settings.group_by)
        )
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
            for (name, members) in self.groups(section, &matches) {
                let key = self.group_key(section, &name);
                let count = members.len();
                let open = searching || self.settings.group_open(&key, count);
                out.push(Nav {
                    id: group_id(&key),
                    depth: 0,
                    item: NavItem::Group { key, count, open },
                });
                if open {
                    out.extend(members.into_iter().map(|row| Nav {
                        id: plugin_id(&row),
                        depth: 1,
                        item: NavItem::Plugin(row.action),
                    }));
                }
            }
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

    /// A plug-in section: its groups, each with a header that opens and closes it.
    fn section(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        section: Section,
        searching: bool,
        matches: &dyn Fn(&str) -> bool,
        out: &mut Rows,
    ) {
        let groups = self.groups(section, matches);
        if groups.is_empty() && searching {
            return;
        }
        let hue = section.hue();
        let size = self.settings.row_size;
        let total: usize = groups.iter().map(|(_, members)| members.len()).sum();
        let key = section.key();
        let open = searching || !self.settings.closed_sections.contains(key);
        out.push(category(
            t,
            section.icon(),
            hue,
            tr(section.title()),
            Some(total),
            (!searching).then_some((ws, key, open)),
        ));
        if !open {
            return;
        }
        let guide = mix_over(t.panel, t.hue(hue), 0.45);
        for (name, members) in groups {
            let count = members.len();
            let key = self.group_key(section, &name);
            let open = searching || self.settings.group_open(&key, count);
            let id = group_id(&key);
            let focused = self.cursor.as_ref() == Some(&id);
            out.entry(
                id,
                group_header(
                    t,
                    ws,
                    size,
                    &key,
                    &shown(&name),
                    count,
                    open,
                    searching,
                    hue,
                    focused,
                ),
            );
            if open {
                // The group's members hang from a guide line in the section's colour; each is
                // a row of the list of its own, so the arrow keys can scroll to it.
                let last = members.len().saturating_sub(1);
                for (index, row) in members.into_iter().enumerate() {
                    let id = plugin_id(&row);
                    let element = div()
                        .flex_none()
                        .ml(px(13.0))
                        .when(index == last, |row| row.mb(px(2.0)))
                        .border_l_1()
                        .border_color(guide)
                        .child(self.plugin_row(t, ws, row));
                    out.entry(id, element);
                }
            }
        }
        let hint = match (section, &self.target) {
            (Section::Instruments, Some(track)) if !self.target_plays => {
                tr_format!(
                    "{track} takes effects, not instruments.  Double-click: on a new track.",
                    track = track
                )
            }
            (Section::Instruments, Some(track)) => {
                tr_format!(
                    "Double-click: load on {track}.  +: on a new track.  Or drag onto a track.",
                    track = track
                )
            }
            (Section::Instruments, None) => {
                tr("Double-click to add a track playing it, or drag onto a track.").to_owned()
            }
            (Section::Effects, Some(track)) => {
                tr_format!(
                    "Double-click: add to {track}'s devices.  Or drag onto a track.",
                    track = track
                )
            }
            (Section::Effects, None) => {
                tr("Select a track, then double-click to add it; or drag onto a track.").to_owned()
            }
        };
        out.push(note(t, hint));
    }

    fn plugin_row(&self, t: &Theme, ws: &WorkspaceHandle, row: Row) -> Stateful<Div> {
        let theme = t.clone();
        let id = plugin_id(&row);
        let focused = self.cursor.as_ref() == Some(&id);
        let cursor = id.clone();
        let base = item(t, self.settings.row_size, shown(&row.name))
            .pl(px(8.0))
            .when(focused, |row| cursor_style(t, row))
            .child(format_tag(t, shown(&row.detail).into()))
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, _, _, _| {
                    this.browser_cursor = Some(cursor.clone());
                }),
            )
            .id(id.clone());
        match row.action {
            Action::Builtin(kind) => {
                let effect = kind.effect().is_some();
                let base = base
                    .on_drag(Dragged::Plugin(kind), move |dragged, _, _, cx| {
                        crate::drag::ghost(dragged, &theme, cx)
                    })
                    .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
                        // One click only picks the row: loading replaces an instrument.
                        if event.click_count() != 2 {
                            cx.notify();
                        } else if effect {
                            this.add_plugin_track(kind, cx);
                        } else {
                            match this.selected_track {
                                Some(track) => this.load_plugin_on(kind, track, cx),
                                None => this.add_plugin_track(kind, cx),
                            }
                        }
                    }));
                if effect {
                    base
                } else {
                    base.child(add_button(t, ws, id, kind))
                }
            }
            Action::Hosted(info) => {
                let loaded = info.clone();
                let starred = self.settings.starred.contains(&info.id);
                base.child(star_button(t, ws, &info.id, starred))
                    .on_drag(Dragged::Hosted(info), move |dragged, _, _, cx| {
                        crate::drag::ghost(dragged, &theme, cx)
                    })
                    .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.click_count() == 2 {
                            this.load_hosted(&loaded, this.selected_track, cx);
                        }
                        cx.notify();
                    }))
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
            out.push(category(
                t,
                Icon::Wave,
                Hue::Sample,
                tr("Samples"),
                Some(found.len()),
                None,
            ));
            for sample in found {
                let folder = sample
                    .path
                    .parent()
                    .map(crate::places::folder_name)
                    .unwrap_or_default();
                out.entry(
                    sample_id(&sample.path),
                    self.sample_row(t, ws, sample, folder, 0),
                );
            }
            return;
        }
        let open = !self.settings.closed_sections.contains("samples");
        out.push(category(
            t,
            Icon::Wave,
            Hue::Sample,
            tr("Samples"),
            None,
            Some((ws, "samples", open)),
        ));
        if !open {
            return;
        }
        for place in self.places.iter() {
            let open = self.settings.open_folders.contains(&place.path);
            let id = folder_id(&place.path);
            let focused = self.cursor.as_ref() == Some(&id);
            out.entry(
                id,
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
                ),
            );
            if open {
                self.folder_children(t, ws, &place.path, 1, out);
            }
        }
        out.push(link_row(t, ws));
        // One line: the whole of it is the help bar's over a sample (SAMPLE_HELP).
        out.push(note(
            t,
            tr("Click to hear, double-click to add, or drag into the song."),
        ));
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
        for entry in entries.iter() {
            match entry {
                Entry::Folder { name, path } => {
                    let open = self.settings.open_folders.contains(path);
                    let id = folder_id(path);
                    let focused = self.cursor.as_ref() == Some(&id);
                    out.entry(
                        id,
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
                        ),
                    );
                    if open && depth < MAX_TREE_DEPTH {
                        self.folder_children(t, ws, path, depth + 1, out);
                    }
                }
                Entry::Sample(sample) => {
                    out.entry(
                        sample_id(&sample.path),
                        self.sample_row(t, ws, sample, sample.kind.clone(), depth),
                    );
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
    ) -> Stateful<Div> {
        let theme = t.clone();
        let playing = self.previewing.as_deref() == Some(sample.path.as_path());
        let selected = self.selected_sample.as_deref() == Some(sample.path.as_path());
        let clicked = sample.clone();
        let hover = t.control;
        let wave_color = if playing {
            t.accent
        } else {
            mix_over(t.panel, t.hue(Hue::Sample), 0.85)
        };
        let extension = sample
            .path
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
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
        let thumbnail = self.thumbnails.get(&sample.path).cloned();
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
            // Under its folder's name: past the folder's indent and chevron.
            .pl(px(4.0 + INDENT * depth as f32 + 15.0))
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
            .child(crate::icons::icon(
                Icon::Wave,
                size.icon() - 2.0,
                if playing {
                    t.accent
                } else {
                    t.hue_ink(Hue::Sample)
                },
            ))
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
                                    crate::waveform::WaveColors::on(wave_color),
                                );
                            }
                        },
                    )
                    .size_full(),
                ),
            )
            .on_drag(Dragged::Sample(sample.clone()), {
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
            .help(tr(SAMPLE_HELP))
            .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
                this.click_sample(&clicked, event.click_count(), cx);
            }))
    }
}

/// The help bar over a sample: what the Samples list's one line under it only begins.
const SAMPLE_HELP: &str = msg(
    "Sample: click to hear it, again from the start; double-click adds it \
     to the arrangement or a new sampler, as Preferences say; drag it onto the timeline for an \
     audio clip, the track list for a sampler or a drum pad. Files and folders can be dropped \
     here; arrow keys move through the list once clicked, Enter adds",
);

/// Indent per folder level.
const INDENT: f32 = 12.0;
/// The deepest a folder tree opens.
const MAX_TREE_DEPTH: usize = 12;

fn group_by_key(by: GroupBy) -> &'static str {
    match by {
        GroupBy::Type => "type",
        GroupBy::Maker => "maker",
    }
}

impl Props for BrowserProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let query = self.query.to_lowercase();
        let searching = !query.is_empty();
        let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);

        let mut rows = Rows {
            elements: Vec::new(),
            index: HashMap::new(),
        };
        let shows_plugins = self.filter.shows_instruments() || self.filter.shows_effects();
        // Above the sections: in reach in a low window, and for both kinds.
        if shows_plugins && !searching && !self.hosted.is_empty() {
            rows.push(all_plugins_row(t, ws, self.hosted.len()).into_any_element());
        }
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
                    .text_size(px(11.0))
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
                    .text_size(px(11.0))
                    .text_color(t.text_muted)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .child(tr("Manage plug-ins…"))
                    .on_click(ws.listener(|this, _: &ClickEvent, _, cx| {
                        this.open_plugin_manager(cx);
                    }))
                    .into_any_element(),
            );
        }
        if self.filter.shows_samples() {
            self.samples_section(t, ws, searching, &matches, &mut rows);
        }
        if rows.elements.is_empty() && searching {
            rows.push(note(
                t,
                tr_format!("Nothing matches “{query}”.", query = self.query),
            ));
        }

        *self.row_index.0.borrow_mut() = std::mem::take(&mut rows.index);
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
        let by = self.settings.group_by;
        let painted = self.bounds.0.clone();
        div()
            .id("browser")
            .relative()
            .help(tr(
                "Browser: double-click an instrument to load it on the selected track (+ on a \
                 new one) or an effect to add it to the track's devices, or drag either onto a \
                 track; click a sample to hear it, drag it into the song",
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
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(2.0))
                    .px(px(8.0))
                    .pb(px(8.0))
                    .children(BrowserFilter::ALL.into_iter().map(|filter| {
                        chip(t, tr(filter.label()), filter == self.filter, filter.hue())
                            .id(filter.label())
                            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                                this.browser_filter = filter;
                                // Files may have been added since: look again.
                                this.refresh_places();
                                cx.notify();
                            }))
                    })),
            )
            .when(shows_plugins, |column| {
                column.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .pb(px(8.0))
                        .text_size(px(10.5))
                        .text_color(t.text_muted)
                        .child(tr("Group by"))
                        .child(
                            div()
                                .flex()
                                .gap(px(2.0))
                                .p(px(2.0))
                                .rounded(theme::RADIUS)
                                .bg(t.canvas)
                                .border_1()
                                .border_color(t.border)
                                .children([GroupBy::Type, GroupBy::Maker].into_iter().map(
                                    |choice| {
                                        segment(
                                            t,
                                            match choice {
                                                GroupBy::Type => tr("Type"),
                                                GroupBy::Maker => tr("Maker"),
                                            },
                                            choice == by,
                                        )
                                        .id(group_by_key(choice))
                                        .on_click(
                                            ws.listener(move |this, _: &ClickEvent, _, cx| {
                                                this.set_group_by(choice, cx);
                                            }),
                                        )
                                    },
                                )),
                        ),
                )
            })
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
        .text_size(px(12.0))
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

/// "All plug-ins…": opens the panel listing every installed plug-in.
fn all_plugins_row(t: &Theme, ws: &WorkspaceHandle, count: usize) -> Stateful<Div> {
    let hover = t.control;
    div()
        .id("all-plugins")
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .mx(px(4.0))
        .mt(px(4.0))
        .px(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .text_size(px(11.0))
        .text_color(t.accent)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(Icon::Search, 12.0, t.accent))
        .child(div().flex_1().child(tr("All plug-ins…")))
        .child(pill(t, count.to_string()))
        .help(tr(
            "All plug-ins: every installed plug-in, to search, star and add. The browser lists \
             only the starred and recent ones",
        ))
        .on_click(ws.listener(|this, _: &ClickEvent, window, cx| {
            this.open_plugin_picker(window, cx);
        }))
}

/// A plug-in group's header: a chevron, the group, and how many it holds in a pill.
#[allow(clippy::too_many_arguments)]
fn group_header(
    t: &Theme,
    ws: &WorkspaceHandle,
    size: RowSize,
    key: &str,
    name: &str,
    count: usize,
    open: bool,
    searching: bool,
    hue: Hue,
    focused: bool,
) -> Stateful<Div> {
    let hover = t.control;
    let toggle = key.to_owned();
    let cursor = group_id(key);
    div()
        .id(group_id(key))
        .on_mouse_down(
            MouseButton::Left,
            ws.listener(move |this, _, _, _| {
                this.browser_cursor = Some(cursor.clone());
            }),
        )
        .when(focused, |row| cursor_style(t, row))
        .flex()
        .items_center()
        .gap(px(6.0))
        .flex_none()
        .h(px(size.row()))
        .mx(px(4.0))
        .px(px(5.0))
        .rounded(theme::RADIUS_SMALL)
        .text_size(px(size.text()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if open { t.text } else { t.text_muted })
        .when(!searching, |row| {
            row.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.toggle_browser_group(&toggle, count, cx);
                }))
        })
        .child(crate::icons::icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            10.0,
            if open {
                t.hue_ink(hue)
            } else {
                t.text_disabled
            },
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .child(name.to_owned()),
        )
        .child(pill(t, count.to_string()))
}

/// The entry the arrow keys are on: the accent wash and bar of a selected sample.
fn cursor_style<E: Styled>(t: &Theme, row: E) -> E {
    row.bg(mix_over(t.panel, t.accent, 0.16))
        .border_l_2()
        .border_color(t.accent)
}

/// A small rounded count or tag, quiet: numbers and formats carry no colour.
fn pill(t: &Theme, text: impl Into<SharedString>) -> Div {
    let (bg, ink) = (t.elevated, t.text_muted);
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(16.0))
        .px(px(6.0))
        .rounded(px(8.0))
        .bg(bg)
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(text.into())
}

/// A plug-in's format (or "built-in"), as a quiet tag.
fn format_tag(t: &Theme, text: SharedString) -> Div {
    pill(t, text).ml(px(6.0)).rounded(px(4.0)).px(px(5.0))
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
        .pl(px(4.0 + INDENT * depth as f32))
        .pr(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(px(size.text()))
        .text_color(if open { t.text } else { t.text_muted })
        .when(depth == 0, |row| row.font_weight(FontWeight::SEMIBOLD))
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
            t.text_disabled,
        ))
        .child(crate::icons::icon(
            if open { Icon::FolderOpen } else { Icon::Folder },
            size.icon(),
            t.hue_ink(Hue::Folder),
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

/// "Link a folder…": picks folders to show in the browser.
fn link_row(t: &Theme, ws: &WorkspaceHandle) -> Stateful<Div> {
    let hover = t.control;
    div()
        .id("link-folder")
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .mx(px(4.0))
        .mt(px(2.0))
        .px(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(px(11.0))
        .text_color(t.accent)
        .child(crate::icons::icon(Icon::Plus, 12.0, t.accent))
        .child(tr("Link a folder…"))
        .on_click(ws.listener(|this, _: &ClickEvent, _, cx| this.prompt_link_folder(cx)))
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
        .bg(t.canvas)
        .border_1()
        .border_color(if focused { t.accent } else { t.border })
        .cursor(gpui::CursorStyle::IBeam)
        .text_size(px(12.0))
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

/// A filter chip, lit in its kind's colour when chosen (All in plain grey).
fn chip(t: &Theme, label: &'static str, active: bool, hue: Option<Hue>) -> Div {
    let (active_bg, active_ink) = match hue {
        Some(hue) => (mix_over(t.panel, t.hue(hue), 0.3), t.hue_ink(hue)),
        None => (t.control, t.text),
    };
    let hover = t.control;
    div()
        .px(px(8.0))
        .h(px(22.0))
        .flex()
        .items_center()
        .rounded(px(11.0))
        .text_size(px(11.0))
        .cursor_pointer()
        .when(active, |chip| {
            chip.bg(active_bg)
                .text_color(active_ink)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |chip| {
            chip.text_color(t.text_muted)
                .hover(move |style| style.bg(hover))
        })
        .child(label)
}

/// One side of the grouping switch.
fn segment(t: &Theme, label: &'static str, active: bool) -> Div {
    let hover = t.control;
    div()
        .flex()
        .items_center()
        .h(px(18.0))
        .px(px(8.0))
        .rounded(px(4.0))
        .text_size(px(10.5))
        .cursor_pointer()
        .when(active, |segment| segment.bg(t.control).text_color(t.text))
        .when(!active, |segment| {
            segment
                .text_color(t.text_muted)
                .hover(move |style| style.bg(hover))
        })
        .child(label)
}

/// The "+" at an item's right: adds a track playing it. Shown on hover of the row.
fn add_button(
    t: &Theme,
    ws: &WorkspaceHandle,
    id: SharedString,
    kind: PluginKind,
) -> impl IntoElement {
    let hover = t.border;
    div()
        .id(SharedString::from(format!("add:{id}")))
        .flex()
        .items_center()
        .justify_center()
        .size(px(18.0))
        .ml(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .invisible()
        .group_hover("browser-item", |style| style.visible())
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(
            crate::icons::Icon::Plus,
            12.0,
            t.text_muted,
        ))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .help(tr("New track: a new track playing it"))
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            // The row stays the one just used, not the one pressed before.
            this.browser_cursor = Some(id.clone());
            this.add_plugin_track(kind, cx);
        }))
}

/// A section's title: its icon in the section's colour, the name, how many it holds, and a
/// rule to the edge.
/// A section's heading. With `fold` (the workspace, the section's key and whether it is
/// open) a click folds the section to it or opens it again.
fn category(
    t: &Theme,
    icon: Icon,
    hue: Hue,
    label: &'static str,
    count: Option<usize>,
    fold: Option<(&WorkspaceHandle, &'static str, bool)>,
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
            if open { t.text_muted } else { t.text_disabled },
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
        .gap(px(7.0))
        .h(px(30.0))
        .mt(px(8.0))
        .pl(px(6.0))
        .pr(px(6.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::BOLD)
        .text_color(t.text)
        .children(chevron)
        .child(crate::icons::icon(icon, 13.0, t.hue_ink(hue)))
        .child(label)
        .children(count.map(|count| {
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(t.text_muted)
                .child(count.to_string())
        }))
        .child(div().flex_1().h(px(1.0)).ml(px(4.0)).bg(t.border))
}

fn note(t: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(theme::PADDING)
        .pt(px(6.0))
        .text_size(px(10.0))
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
