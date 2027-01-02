//! The list behind "+ Add effect" and the "+ Effect" slot: every effect, built-in and
//! installed, with a search field that has the keys at once. Recently added ones come first,
//! then the browser's groups, closed until one is opened; typing searches them all, the
//! arrows and Enter pick or open.

use crate::app::Workspace;
use crate::arrangement::BoundsCell;
use crate::effects::EffectType;
use crate::help::Help as _;
use crate::icons::{self, Icon};
use crate::text_input::{TextEdit, TextTarget};
use crate::theme::{self, Theme};
use crate::widgets;
use gpui::{
    AnyElement, BoxShadow, Context, FontWeight, MouseButton, Pixels, Point, ScrollStrategy,
    SharedString, UniformListScrollHandle, Window, div, hsla, point, prelude::*, px, uniform_list,
};
use justice_i18n::{msg, tr, tr_format};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

/// Height of every row, headings included.
const ROW: f32 = 24.0;
/// Rows in view at most; the list scrolls past them.
const ROWS_IN_VIEW: usize = 16;
const SEARCH_HEIGHT: f32 = 34.0;
const WIDTH: f32 = 400.0;
/// The most a row gives its maker.
const DETAIL: f32 = 96.0;
/// How many recently added effects are kept.
const RECENT_KEPT: usize = 6;
/// The "All plug-ins" panel's size, at most.
const ALL_WIDTH: f32 = 560.0;
const ALL_HEIGHT: f32 = 620.0;
/// Up to this many plug-ins, its groups are open from the start.
const FEW: usize = 12;

/// An effect that can be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Builtin(EffectType),
    /// An installed plug-in, by its place in the list of them.
    Plugin(usize),
}

/// What the list holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Every effect, built-in and installed, beside the button that opened it.
    Effects,
    /// Every installed plug-in, instruments and effects, in the middle of the window
    /// ("All plug-ins…" in the browser).
    All,
}

#[derive(Clone, Debug, PartialEq)]
struct Choice {
    pick: Pick,
    /// Names it in the lists of recent and starred ones.
    key: String,
    name: SharedString,
    group: SharedString,
    /// Where its group is listed.
    rank: (usize, String),
    instrument: bool,
    maker: SharedString,
    /// The format of an installed one ("VST3").
    format: Option<SharedString>,
    starred: bool,
    /// Listed under Starred: starred when the list opened, so that starring one moves no row
    /// under the pointer.
    pinned: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// Over the recent ones, which are always shown, or over a section.
    Heading(&'static str),
    /// A group, how many it has and whether they are shown under it.
    Group {
        key: SharedString,
        name: SharedString,
        count: usize,
        open: bool,
    },
    Effect(Choice),
}

/// The buttons that open the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddButton {
    Channel,
    Devices,
    /// A mixer strip's: this track's, or the master's.
    Strip(justice_core::TrackId),
}

/// Where each of them was painted.
#[derive(Clone, Default)]
pub(crate) struct AddButtons {
    pub(crate) channel: BoundsCell,
    pub(crate) devices: BoundsCell,
}

/// The open picker.
pub(crate) struct EffectPicker {
    /// The button that opened it, which is lit; none for the "All plug-ins" panel.
    pub(crate) from: Option<AddButton>,
    mode: Mode,
    anchor: Point<Pixels>,
    width: f32,
    /// The height shown: `full`, or less while a search leaves fewer rows.
    height: f32,
    /// The height without a search; it never shrinks under the pointer.
    full: f32,
    /// Over its button rather than under it.
    above: bool,
    choices: Vec<Choice>,
    rows: Vec<Row>,
    /// The groups opened since the list was.
    open: BTreeSet<SharedString>,
    /// The highlighted row, an effect or a group; 0 when there is none.
    selected: usize,
    scroll: UniformListScrollHandle,
}

impl EffectPicker {
    /// Lights or clears the star of every row of a plug-in; the rows stay where they are.
    fn show_star(&mut self, key: &str, starred: bool) {
        let rows = self.rows.iter_mut().filter_map(|row| match row {
            Row::Effect(choice) => Some(choice),
            _ => None,
        });
        for choice in rows.chain(&mut self.choices) {
            if choice.key == key {
                choice.starred = starred;
            }
        }
    }
}

/// The groups open when the "All plug-ins" panel opens: all of them when the plug-ins are
/// few enough to see at once.
fn open_at_first(choices: &[Choice]) -> BTreeSet<SharedString> {
    if choices.len() > FEW {
        return BTreeSet::new();
    }
    rows_for(choices, Mode::All, &[], &BTreeSet::new(), "")
        .into_iter()
        .filter_map(|row| match row {
            Row::Group { key, .. } => Some(key),
            _ => None,
        })
        .collect()
}

/// The effects added last, newest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct RecentEffects(Vec<String>);

impl RecentEffects {
    fn path() -> Option<PathBuf> {
        Some(justice_audio::config_dir()?.join("recent-effects.json"))
    }

    pub(crate) fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn put_first(&mut self, key: String) {
        self.0.retain(|kept| *kept != key);
        self.0.insert(0, key);
        self.0.truncate(RECENT_KEPT);
    }

    /// Puts an effect first, and keeps the list for next time.
    pub(crate) fn remember(&mut self, key: String) {
        self.put_first(key);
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
}

/// How a built-in effect is named among the recent ones; plug-ins go by their id.
pub(crate) fn builtin_key(effect: EffectType) -> String {
    format!("justice:{}", effect.name())
}

/// How well `choice` fits every word of `query` (lowercase); lower is better, `None` not.
fn fit(choice: &Choice, query: &str) -> Option<u32> {
    // The English and the translated name both match: the list shows the translation,
    // and a search typed from habit or the manual finds the English.
    let name = choice.name.to_lowercase();
    let shown = crate::browser::shown(&choice.name).to_lowercase();
    let maker = choice.maker.to_lowercase();
    let group = format!(
        "{} {}",
        choice.group.to_lowercase(),
        crate::browser::shown(&choice.group).to_lowercase()
    );
    query.split_whitespace().try_fold(0, |total, word| {
        let worst = if name.starts_with(word) || shown.starts_with(word) {
            0
        } else if [&name, &shown].into_iter().any(|name| {
            name.split([' ', '-', '_'])
                .any(|part| part.starts_with(word))
        }) {
            1
        } else if name.contains(word) || shown.contains(word) {
            2
        } else if group.contains(word) || maker.contains(word) {
            3
        } else {
            return None;
        };
        Some(total + worst)
    })
}

/// The rows for `query`: with none, the starred ones (in the "All plug-ins" panel), the
/// recent ones, and then every group, with its members if it is `open`; else what fits,
/// best first.
fn rows_for(
    choices: &[Choice],
    mode: Mode,
    recent: &[String],
    open: &BTreeSet<SharedString>,
    query: &str,
) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        let mut fitting: Vec<(u32, &Choice)> = choices
            .iter()
            .filter_map(|choice| Some((fit(choice, &query)?, choice)))
            .collect();
        fitting.sort_by_key(|(fit, choice)| (*fit, choice.name.to_lowercase()));
        return fitting
            .into_iter()
            .map(|(_, choice)| Row::Effect(choice.clone()))
            .collect();
    }
    let mut rows = Vec::new();
    // With every group open the whole list shows below: Starred and Recent would only
    // repeat it.
    let everything_shown = mode == Mode::All
        && choices.iter().all(|choice| {
            let prefix = if choice.instrument { "i" } else { "e" };
            open.contains(&SharedString::from(format!("{prefix}:{}", choice.group)))
        });
    if everything_shown {
        return groups_rows(choices, mode, open, rows);
    }
    if mode == Mode::All {
        let mut starred: Vec<&Choice> = choices.iter().filter(|c| c.pinned).collect();
        starred.sort_by_key(|choice| choice.name.to_lowercase());
        if !starred.is_empty() {
            rows.push(Row::Heading(msg("Starred")));
            rows.extend(starred.into_iter().cloned().map(Row::Effect));
        }
    }
    let recent: Vec<Row> = recent
        .iter()
        .filter_map(|key| choices.iter().find(|choice| choice.key == *key))
        .map(|choice| Row::Effect(choice.clone()))
        .collect();
    if !recent.is_empty() {
        rows.push(Row::Heading(msg("Recent")));
        rows.extend(recent);
    }
    groups_rows(choices, mode, open, rows)
}

/// `rows` followed by the sections' groups, each with its members when open.
fn groups_rows(
    choices: &[Choice],
    mode: Mode,
    open: &BTreeSet<SharedString>,
    mut rows: Vec<Row>,
) -> Vec<Row> {
    let sections: &[(bool, &'static str, &'static str)] = match mode {
        Mode::Effects => &[(false, "", "e")],
        Mode::All => &[
            (true, msg("Instruments"), "i"),
            (false, msg("Effects"), "e"),
        ],
    };
    for &(instrument, title, prefix) in sections {
        let mut groups: Vec<(&(usize, String), &SharedString)> = choices
            .iter()
            .filter(|choice| choice.instrument == instrument)
            .map(|choice| (&choice.rank, &choice.group))
            .collect();
        groups.sort();
        groups.dedup();
        if groups.is_empty() {
            continue;
        }
        if !title.is_empty() {
            rows.push(Row::Heading(title));
        }
        for (_, group) in groups {
            // Built-in ones first, then by name.
            let mut inside: Vec<&Choice> = choices
                .iter()
                .filter(|c| c.instrument == instrument && c.group == *group)
                .collect();
            inside.sort_by_key(|choice| {
                (
                    matches!(choice.pick, Pick::Plugin(_)),
                    choice.name.to_lowercase(),
                )
            });
            let key = SharedString::from(format!("{prefix}:{group}"));
            let is_open = open.contains(&key);
            rows.push(Row::Group {
                key,
                name: group.clone(),
                count: inside.len(),
                open: is_open,
            });
            if is_open {
                rows.extend(inside.into_iter().cloned().map(Row::Effect));
            }
        }
    }
    rows
}

/// The hint at the "All plug-ins" panel's foot, two lines at most.
const ALL_FOOT: f32 = 40.0;

/// The "All plug-ins" panel's height for the rows it opens with: as tall as they need, up
/// to [`ALL_HEIGHT`]. It keeps that height while open; more rows scroll.
fn all_height(rows: usize) -> f32 {
    (SEARCH_HEIGHT + rows.max(1) as f32 * ROW + ALL_FOOT + 10.0).min(ALL_HEIGHT)
}

/// Height of the "No effect fits" line under the search field.
const NOTHING_FITS: f32 = 40.0;

/// The effect list's height for `query` with `rows` rows: `full` without a search, else
/// what the rows need, never more than `full`.
fn searched_height(query: &str, rows: usize, full: f32) -> f32 {
    if query.trim().is_empty() {
        return full;
    }
    let list = if rows == 0 {
        NOTHING_FITS
    } else {
        rows.min(ROWS_IN_VIEW) as f32 * ROW
    };
    (SEARCH_HEIGHT + list + 10.0).min(full)
}

/// The row `by` effects or groups away from `from`, going round at the ends.
fn step(rows: &[Row], from: usize, by: isize) -> usize {
    let effects: Vec<usize> = (0..rows.len())
        .filter(|&row| !matches!(rows[row], Row::Heading(_)))
        .collect();
    if effects.is_empty() {
        return 0;
    }
    let at = effects.iter().position(|&row| row >= from).unwrap_or(0);
    effects[(at as isize + by).rem_euclid(effects.len() as isize) as usize]
}

impl Workspace {
    /// Opens the list of effects beside its button, or closes it when it is open.
    pub(crate) fn toggle_effect_picker(
        &mut self,
        from: AddButton,
        at: Point<Pixels>,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.effect_picker.is_some() {
            self.close_effect_picker(cx);
            return;
        }
        self.finish_text(true, cx);
        self.menu = None;
        let choices = self.picker_choices(Mode::Effects);
        let open = BTreeSet::new();
        let rows = rows_for(&choices, Mode::Effects, &self.recent_effects.0, &open, "");
        let button = match from {
            AddButton::Channel => &self.effect_buttons.channel,
            AddButton::Devices => &self.effect_buttons.devices,
            // At the pointer, on the strip that was pressed.
            AddButton::Strip(_) => &BoundsCell::default(),
        };
        // Under the button, or above it when the window ends first.
        let viewport = window.viewport_size();
        let height = SEARCH_HEIGHT + rows.len().min(ROWS_IN_VIEW) as f32 * ROW + 10.0;
        let height = height.min(f32::from(viewport.height) - 16.0);
        let (x, top, bottom) = match button.0.get() {
            Some(bounds) => (bounds.left(), bounds.top(), bounds.bottom()),
            None => (at.x - px(12.0), at.y - px(8.0), at.y + px(8.0)),
        };
        // Its side is chosen for the list at its tallest, so opening groups has room.
        let tallest = SEARCH_HEIGHT + ROWS_IN_VIEW as f32 * ROW + 10.0;
        let above = bottom + px(2.0 + tallest) > viewport.height
            && (top > viewport.height - bottom || bottom + px(2.0 + height) > viewport.height);
        let y = if above {
            (top - px(2.0 + height)).max(px(8.0))
        } else {
            bottom + px(2.0)
        };
        let x = x.min(viewport.width - px(WIDTH + 8.0)).max(px(4.0));
        let selected = step(&rows, 0, 0);
        self.effect_picker = Some(EffectPicker {
            from: Some(from),
            mode: Mode::Effects,
            anchor: point(x, y),
            width: WIDTH,
            height,
            full: height,
            above,
            choices,
            rows,
            open,
            selected,
            scroll: UniformListScrollHandle::new(),
        });
        self.text_edit = Some(TextEdit::new(
            TextTarget::EffectSearch,
            String::new(),
            false,
        ));
        cx.notify();
    }

    /// What a list in `mode` offers.
    fn picker_choices(&self, mode: Mode) -> Vec<Choice> {
        let starred = &self.browser_settings.starred;
        let builtin = EffectType::ALL
            .into_iter()
            .filter(|_| mode == Mode::Effects)
            .map(|effect| {
                let group = crate::browser::builtin_effect_group(effect);
                Choice {
                    pick: Pick::Builtin(effect),
                    key: builtin_key(effect),
                    name: effect.name().into(),
                    group: group.into(),
                    rank: crate::browser::effect_group_rank(group),
                    instrument: false,
                    maker: "Justice".into(),
                    format: None,
                    starred: false,
                    pinned: false,
                }
            });
        let installed = self
            .hosted
            .listed
            .iter()
            .enumerate()
            .filter(|(_, info)| {
                mode == Mode::All || info.kind == justice_plugins::PluginKind::Effect
            })
            .map(|(index, info)| {
                let (group, rank) = crate::browser::hosted_group(info);
                Choice {
                    pick: Pick::Plugin(index),
                    key: info.id.clone(),
                    name: info.name.clone().into(),
                    group: group.into(),
                    rank,
                    instrument: info.kind == justice_plugins::PluginKind::Instrument,
                    maker: info.vendor.clone().into(),
                    format: Some(info.format.label().into()),
                    starred: starred.contains(&info.id),
                    pinned: starred.contains(&info.id),
                }
            });
        builtin.chain(installed).collect()
    }

    /// The recent ones a list in `mode` shows first.
    fn picker_recent(&self, mode: Mode) -> &[String] {
        match mode {
            Mode::Effects => &self.recent_effects.0,
            Mode::All => &self.browser_settings.recent_plugins,
        }
    }

    /// Opens the "All plug-ins" panel in the middle of the window, or closes it.
    pub(crate) fn open_plugin_picker(&mut self, window: &Window, cx: &mut Context<'_, Self>) {
        if self.effect_picker.is_some() {
            self.close_effect_picker(cx);
            return;
        }
        self.finish_text(true, cx);
        self.menu = None;
        let choices = self.picker_choices(Mode::All);
        let open = open_at_first(&choices);
        let rows = rows_for(
            &choices,
            Mode::All,
            self.picker_recent(Mode::All),
            &open,
            "",
        );
        let viewport = window.viewport_size();
        let width = ALL_WIDTH.min(f32::from(viewport.width) - 16.0);
        let height = all_height(rows.len()).min(f32::from(viewport.height) - 16.0);
        let selected = step(&rows, 0, 0);
        self.effect_picker = Some(EffectPicker {
            from: None,
            mode: Mode::All,
            anchor: point(
                (viewport.width - px(width)) / 2.0,
                (viewport.height - px(height)) / 2.0,
            ),
            width,
            height,
            full: height,
            above: false,
            choices,
            rows,
            open,
            selected,
            scroll: UniformListScrollHandle::new(),
        });
        self.text_edit = Some(TextEdit::new(
            TextTarget::EffectSearch,
            String::new(),
            false,
        ));
        cx.notify();
    }

    /// Stars the plug-in at row `index`, or takes its star away; the list stays as it is.
    fn star_picked(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(picker) = &self.effect_picker else {
            return;
        };
        let Some(Row::Effect(choice)) = picker.rows.get(index) else {
            return;
        };
        let key = choice.key.clone();
        self.toggle_plugin_star(&key, cx);
        let starred = self.browser_settings.starred.contains(&key);
        if let Some(picker) = &mut self.effect_picker {
            picker.show_star(&key, starred);
        }
    }

    /// Whether the list was opened by `button`.
    pub(crate) fn adding_from(&self, button: AddButton) -> bool {
        self.effect_picker
            .as_ref()
            .is_some_and(|picker| picker.from == Some(button))
    }

    pub(crate) fn close_effect_picker(&mut self, cx: &mut Context<'_, Self>) {
        self.effect_picker = None;
        if self
            .text_edit
            .as_ref()
            .is_some_and(|edit| edit.target == TextTarget::EffectSearch)
        {
            self.text_edit = None;
        }
        cx.notify();
    }

    /// Shows what fits the text typed so far.
    pub(crate) fn search_effects(&mut self, query: &str) {
        let Some(mode) = self.effect_picker.as_ref().map(|picker| picker.mode) else {
            return;
        };
        let recent = self.picker_recent(mode).to_vec();
        if let Some(picker) = &mut self.effect_picker {
            picker.rows = rows_for(&picker.choices, mode, &recent, &picker.open, query);
            picker.selected = step(&picker.rows, 0, 0);
            picker.scroll.scroll_to_item(0, ScrollStrategy::Top);
            // The effect list fits what a search leaves, its search field staying where it
            // is (opened upwards too: its foot leaves the button rather than the field
            // moving). The "All plug-ins" panel keeps its size.
            if mode == Mode::Effects {
                picker.height = searched_height(query, picker.rows.len(), picker.full);
            }
        }
    }

    /// Opens or closes the group at row `index`.
    fn toggle_effect_group(
        &mut self,
        index: usize,
        window_height: f32,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(mode) = self.effect_picker.as_ref().map(|picker| picker.mode) else {
            return;
        };
        let recent = self.picker_recent(mode).to_vec();
        let Some(picker) = &mut self.effect_picker else {
            return;
        };
        let Some(Row::Group {
            key, count, open, ..
        }) = picker.rows.get(index).cloned()
        else {
            return;
        };
        if open {
            picker.open.remove(&key);
        } else {
            picker.open.insert(key);
        }
        picker.rows = rows_for(&picker.choices, mode, &recent, &picker.open, "");
        picker.selected = index;
        if mode == Mode::All {
            // The panel keeps its size.
            if !open {
                picker
                    .scroll
                    .scroll_to_item((index + count).min(index + 8), ScrollStrategy::Bottom);
            }
            cx.notify();
            return;
        }
        // The list grows for what it now shows, never shrinks under the pointer.
        let wanted = SEARCH_HEIGHT + picker.rows.len().min(ROWS_IN_VIEW) as f32 * ROW + 10.0;
        let room = if picker.above {
            // Its foot stays at the button.
            f32::from(picker.anchor.y) + picker.height - 8.0
        } else {
            window_height - f32::from(picker.anchor.y) - 8.0
        };
        let height = wanted.min(room).max(picker.height);
        if picker.above {
            picker.anchor.y -= px(height - picker.height);
        }
        picker.height = height;
        picker.full = height;
        if !open {
            // As much of the group as fits, its name included.
            picker
                .scroll
                .scroll_to_item((index + count).min(index + 8), ScrollStrategy::Bottom);
        }
        cx.notify();
    }

    /// Up and Down in the list.
    pub(crate) fn step_effect_picker(&mut self, by: isize, cx: &mut Context<'_, Self>) {
        if let Some(picker) = &mut self.effect_picker {
            picker.selected = step(&picker.rows, picker.selected, by);
            picker
                .scroll
                .scroll_to_item(picker.selected, ScrollStrategy::Center);
            cx.notify();
        }
    }

    /// Adds the highlighted effect to the selected track, or opens the highlighted group.
    pub(crate) fn pick_effect(&mut self, window_height: f32, cx: &mut Context<'_, Self>) {
        let Some(picker) = &self.effect_picker else {
            return;
        };
        if let Some(Row::Group { .. }) = picker.rows.get(picker.selected) {
            self.toggle_effect_group(picker.selected, window_height, cx);
            return;
        }
        // Nothing fits what was typed: leave the list open to change it.
        let Some(Row::Effect(choice)) = picker.rows.get(picker.selected) else {
            return;
        };
        let pick = choice.pick;
        self.close_effect_picker(cx);
        match pick {
            Pick::Builtin(effect) => {
                if let Some(owner) = self.effects_owner() {
                    self.add_effect_to(owner, effect, cx);
                }
            }
            Pick::Plugin(index) => {
                if let Some(info) = self.hosted.listed.get(index).cloned() {
                    // An instrument goes on the selected track, as from the browser; an
                    // effect joins its chain.
                    let track = match info.kind {
                        justice_plugins::PluginKind::Instrument => self.selected_track,
                        justice_plugins::PluginKind::Effect => None,
                    };
                    self.load_hosted(&info, track, cx);
                }
            }
        }
    }

    pub(crate) fn effect_picker_view(
        &self,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        let picker = self.effect_picker.as_ref()?;
        let typed = self
            .text_edit
            .as_ref()
            .filter(|edit| edit.target == TextTarget::EffectSearch)
            .map(TextEdit::typed)?;
        let theme = t.clone();
        let width = picker.width;
        let all = picker.mode == Mode::All;
        let list = uniform_list(
            "effect-list",
            picker.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(picker) = &this.effect_picker else {
                    return Vec::new();
                };
                // Those of a group stand under its name; the recent ones come before any.
                let first_group = picker
                    .rows
                    .iter()
                    .position(|row| matches!(row, Row::Group { .. }))
                    .unwrap_or(usize::MAX);
                range
                    .filter_map(|index| Some((index, picker.rows.get(index)?)))
                    .map(|(index, row)| {
                        row_view(
                            &theme,
                            RowLook {
                                width,
                                all,
                                selected: picker.selected == index,
                                indented: index > first_group,
                            },
                            index,
                            row,
                            cx,
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(picker.scroll.clone())
        .flex_1()
        .min_h(px(0.0));
        let empty = picker.rows.is_empty();
        let search = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(SEARCH_HEIGHT))
            .px(px(10.0))
            .border_b_1()
            .border_color(t.border)
            .text_size(crate::theme::FONT_TEXT)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .relative()
                    .child(widgets::edited_text(t, &typed, 14.0))
                    .when(typed.text.is_empty(), |field| {
                        field.child(
                            div()
                                .absolute()
                                .left(px(4.0))
                                .top(px(0.0))
                                .text_color(t.text_muted)
                                .child(if all {
                                    tr("Search plug-ins: name, maker or type")
                                } else {
                                    tr("Search effects")
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .child(
                        if typed.text.trim().is_empty() {
                            picker.choices.len()
                        } else {
                            picker.rows.len()
                        }
                        .to_string(),
                    ),
            );
        let card = div()
            .id("effect-picker")
            .absolute()
            .left(picker.anchor.x)
            .top(picker.anchor.y)
            .w(px(width))
            .h(px(picker.height))
            .pb(px(4.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .rounded(theme::RADIUS)
            .shadow(vec![BoxShadow {
                color: hsla(0.0, 0.0, 0.0, 0.35),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
            }])
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(search)
            .map(|card| {
                if empty {
                    card.child(
                        div()
                            .p(px(12.0))
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .child(if all {
                                tr("No plug-in fits. Esc closes the list.")
                            } else {
                                tr("No effect fits. Esc closes the list.")
                            }),
                    )
                } else {
                    card.child(list)
                }
            })
            .when(all, |card| card.child(self.plugin_picker_hint(t)));
        Some(
            div()
                .id("effect-picker-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_effect_picker(cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_effect_picker(cx);
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

impl Workspace {
    /// The "All plug-ins" panel's foot: what a click or Enter does.
    fn plugin_picker_hint(&self, t: &Theme) -> impl IntoElement {
        let track = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index))
            .map(|track| track.name.clone());
        let text = match track {
            None if self.effects_owner() == Some(justice_core::TrackId::MASTER) => tr(
                "Enter or click: effects join the master's devices, an instrument gets a new \
                 track.  ☆ keeps a plug-in in the browser.  Esc closes.",
            )
            .to_owned(),
            Some(name) => tr_format!(
                "Enter or click: instruments load on {name}, effects join its devices.  \
                 ☆ keeps a plug-in in the browser.  Esc closes.",
                name = name
            ),
            None => tr(
                "Enter or click: an instrument on a new track; select a track for \
                        effects.  ☆ keeps a plug-in in the browser.  Esc closes.",
            )
            .to_owned(),
        };
        div()
            .flex_none()
            .px(px(10.0))
            .pt(px(6.0))
            .border_t_1()
            .border_color(t.border)
            .text_size(crate::theme::FONT_SMALL)
            .text_color(t.text_muted)
            .child(text)
    }
}

/// How the rows of a list look.
#[derive(Clone, Copy)]
struct RowLook {
    width: f32,
    /// In the "All plug-ins" panel: stars and formats are shown.
    all: bool,
    selected: bool,
    indented: bool,
}

fn row_view(
    t: &Theme,
    look: RowLook,
    index: usize,
    row: &Row,
    cx: &Context<'_, Workspace>,
) -> AnyElement {
    let RowLook {
        width,
        all,
        selected,
        indented,
    } = look;
    match row {
        Row::Heading(name) => div()
            .flex()
            .items_end()
            .h(px(ROW))
            .px(px(10.0))
            .pb(px(3.0))
            .text_size(crate::theme::FONT_SMALL)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.text_muted)
            .child(tr(name))
            .into_any_element(),
        Row::Group {
            name, count, open, ..
        } => {
            let hover = t.control;
            let chevron = if *open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            div()
                .id(("effect-group", index))
                .w(px(width - 2.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .h(px(ROW))
                .px(px(10.0))
                .cursor_pointer()
                .when(selected, |row| row.bg(widgets::menu_open(t)))
                .when(!selected, |row| row.hover(move |style| style.bg(hover)))
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .child(icons::icon(chevron, 10.0, t.text_muted))
                .child(widgets::line(crate::browser::shown(name)))
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::theme::FONT_SMALL)
                        .text_color(t.text_muted)
                        .child(count.to_string()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let height = f32::from(window.viewport_size().height);
                    this.toggle_effect_group(index, height, cx);
                }))
                .into_any_element()
        }
        Row::Effect(choice) => {
            let hover = t.control;
            div()
                .id(("effect-choice", index))
                // The list's width inside its border: a row of a list is only as wide as its
                // content, which would leave the name no room.
                .w(px(width - 2.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(ROW))
                .px(px(10.0))
                .when(indented, |row| row.pl(px(26.0)))
                .cursor_pointer()
                .when(selected, |row| row.bg(widgets::menu_open(t)))
                .when(!selected, |row| row.hover(move |style| style.bg(hover)))
                // The name takes all the room its maker leaves: plug-ins of a series differ
                // only at the end of their names.
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text)
                .child(widgets::line(crate::browser::shown(&choice.name)))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(DETAIL))
                        .truncate()
                        .text_size(crate::theme::FONT_SMALL)
                        .text_color(t.text_muted)
                        .child(choice.maker.clone()),
                )
                .when_some(choice.format.clone().filter(|_| all), |row, format| {
                    row.child(
                        div()
                            .flex_none()
                            .px(px(4.0))
                            .rounded(theme::RADIUS_SMALL)
                            .bg(t.control)
                            .text_size(crate::theme::FONT_SMALL)
                            .text_color(t.text_muted)
                            .child(format),
                    )
                })
                .when(matches!(choice.pick, Pick::Plugin(_)), |row| {
                    row.child(star(t, index, choice.starred, cx))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(picker) = &mut this.effect_picker {
                        picker.selected = index;
                    }
                    this.pick_effect(f32::from(window.viewport_size().height), cx);
                }))
                .into_any_element()
        }
    }
}

/// The star at the end of an installed plug-in's row.
fn star(t: &Theme, index: usize, starred: bool, cx: &Context<'_, Workspace>) -> impl IntoElement {
    let hover = t.border;
    div()
        .id(("effect-star", index))
        .flex_none()
        .px(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if starred { t.accent } else { t.text_muted })
        .hover(move |style| style.bg(hover))
        .child(if starred { "★" } else { "☆" })
        .help(if starred {
            tr("Starred: the browser lists it [Click] take the star away")
        } else {
            tr("Star: the browser lists it, and it comes first here")
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.star_picked(index, cx);
        }))
}

/// Where a button is, for the list to open under it.
pub(crate) fn report_bounds(cell: BoundsCell) -> impl IntoElement {
    gpui::canvas(
        move |bounds, _, _| cell.0.set(Some(bounds)),
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(pick: Pick, name: &'static str, group: &'static str, maker: &'static str) -> Choice {
        Choice {
            pick,
            key: name.to_owned(),
            name: name.into(),
            group: group.into(),
            rank: crate::browser::effect_group_rank(group),
            instrument: false,
            maker: maker.into(),
            format: None,
            starred: false,
            pinned: false,
        }
    }

    fn choices() -> Vec<Choice> {
        vec![
            choice(
                Pick::Builtin(EffectType::Reverb),
                "Reverb",
                "Reverb",
                "Justice",
            ),
            choice(Pick::Builtin(EffectType::Eq), "EQ", "EQ", "Justice"),
            choice(Pick::Plugin(0), "Parametric Equalizer x16", "EQ", "LSP"),
            choice(Pick::Plugin(1), "Impulse Reverb Mono", "Reverb", "LSP"),
        ]
    }

    /// Installed plug-ins only, as the "All plug-ins" panel has them.
    fn all_choices() -> Vec<Choice> {
        let mut synth = choice(Pick::Plugin(2), "Surge XT", "Synths", "Surge");
        synth.instrument = true;
        synth.rank = (3, "synths".to_owned());
        let mut drums = choice(Pick::Plugin(3), "Drumkv1", "Drums", "rncbc");
        drums.instrument = true;
        drums.rank = (0, "drums".to_owned());
        drums.starred = true;
        drums.pinned = true;
        let mut out = vec![synth, drums];
        out.extend(
            choices()
                .into_iter()
                .filter(|c| matches!(c.pick, Pick::Plugin(_))),
        );
        out
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Heading(name) => format!("[{name}]"),
                Row::Group {
                    name, count, open, ..
                } => {
                    format!("{} {name} {count}", if *open { "v" } else { ">" })
                }
                Row::Effect(choice) => choice.name.to_string(),
            })
            .collect()
    }

    fn open(keys: &[&'static str]) -> BTreeSet<SharedString> {
        keys.iter().map(|key| SharedString::from(*key)).collect()
    }

    #[test]
    fn the_all_plugins_panel_fits_its_rows_and_repeats_nothing() {
        assert_eq!(all_height(3), SEARCH_HEIGHT + 3.0 * ROW + ALL_FOOT + 10.0);
        assert_eq!(all_height(500), ALL_HEIGHT);
        // Every group open: no Starred or Recent over the whole list.
        let mut choices = all_choices();
        choices[0].pinned = true;
        let open = open_at_first(&choices);
        let recent = ["Impulse Reverb Mono".to_owned()];
        let rows = names(&rows_for(&choices, Mode::All, &recent, &open, ""));
        assert!(!rows.contains(&"[Starred]".to_owned()), "{rows:?}");
        assert!(!rows.contains(&"[Recent]".to_owned()), "{rows:?}");
        // Some groups closed: they are back.
        let rows = names(&rows_for(
            &choices,
            Mode::All,
            &recent,
            &BTreeSet::new(),
            "",
        ));
        assert!(rows.contains(&"[Starred]".to_owned()) && rows.contains(&"[Recent]".to_owned()));
    }

    #[test]
    fn a_search_fits_the_list_to_its_rows_and_clearing_it_brings_back_the_height() {
        let full = SEARCH_HEIGHT + ROWS_IN_VIEW as f32 * ROW + 10.0;
        assert_eq!(searched_height("", 1, full), full);
        assert_eq!(searched_height("  ", 0, full), full);
        assert_eq!(searched_height("rev", 1, full), SEARCH_HEIGHT + ROW + 10.0);
        assert_eq!(
            searched_height("zzz", 0, full),
            SEARCH_HEIGHT + NOTHING_FITS + 10.0
        );
        assert_eq!(searched_height("e", 500, full), full, "never taller");
        // A short window's list is shorter than its rows: still never taller.
        assert_eq!(searched_height("e", 5, 100.0), 100.0);
    }

    #[test]
    fn recent_ones_come_first_then_the_groups() {
        let mut recent = RecentEffects::default();
        recent.put_first("gone".to_owned());
        recent.put_first("Impulse Reverb Mono".to_owned());
        assert_eq!(
            names(&rows_for(
                &choices(),
                Mode::Effects,
                &recent.0,
                &open(&["e:EQ"]),
                " "
            )),
            [
                "[Recent]",
                "Impulse Reverb Mono",
                "v EQ 2",
                "EQ",
                "Parametric Equalizer x16",
                "> Reverb 2",
            ]
        );
        for n in 0..10 {
            recent.put_first(n.to_string());
        }
        assert_eq!(recent.0.len(), RECENT_KEPT);
    }

    #[test]
    fn typing_finds_by_name_then_group_and_maker() {
        // In closed groups too.
        let find = |query| {
            names(&rows_for(
                &choices(),
                Mode::Effects,
                &[],
                &BTreeSet::new(),
                query,
            ))
        };
        assert_eq!(find("rev"), ["Reverb", "Impulse Reverb Mono"]);
        assert_eq!(find("lsp eq"), ["Parametric Equalizer x16"]);
        assert_eq!(find("EQ"), ["EQ", "Parametric Equalizer x16"]);
        assert!(find("zzz").is_empty());
    }

    #[test]
    fn all_plugins_lists_starred_and_recent_then_closed_sections() {
        let recent = ["Impulse Reverb Mono".to_owned()];
        assert_eq!(
            names(&rows_for(
                &all_choices(),
                Mode::All,
                &recent,
                &BTreeSet::new(),
                ""
            )),
            [
                "[Starred]",
                "Drumkv1",
                "[Recent]",
                "Impulse Reverb Mono",
                "[Instruments]",
                "> Drums 1",
                "> Synths 1",
                "[Effects]",
                "> EQ 1",
                "> Reverb 1",
            ]
        );
        // A group of the same name in the other section stays closed.
        let rows = rows_for(&all_choices(), Mode::All, &[], &open(&["i:Synths"]), "");
        assert!(names(&rows).contains(&"Surge XT".to_owned()));
        // Searching looks through every one, closed groups and both sections.
        let rows = rows_for(&all_choices(), Mode::All, &[], &BTreeSet::new(), "su");
        assert_eq!(names(&rows), ["Surge XT"]);
    }

    #[test]
    fn the_arrows_skip_the_heading_and_go_round() {
        let mut recent = RecentEffects::default();
        recent.put_first("EQ".to_owned());
        let rows = rows_for(&choices(), Mode::Effects, &recent.0, &BTreeSet::new(), "");
        // [Recent], EQ, > EQ, > Reverb.
        let first = step(&rows, 0, 0);
        assert_eq!(first, 1);
        assert_eq!(step(&rows, 1, 1), 2, "groups are stepped on");
        assert_eq!(step(&rows, first, -1), rows.len() - 1);
        assert_eq!(step(&rows, rows.len() - 1, 1), first);
        assert_eq!(step(&[], 0, 1), 0);
    }

    #[test]
    fn a_star_moves_no_row_and_few_plugins_show_at_once() {
        let choices = all_choices();
        let open = open_at_first(&choices);
        let rows = rows_for(&choices, Mode::All, &[], &open, "");
        assert!(names(&rows).contains(&"Surge XT".to_owned()));
        let before = names(&rows);
        let mut picker = EffectPicker {
            from: None,
            mode: Mode::All,
            anchor: point(px(0.0), px(0.0)),
            width: ALL_WIDTH,
            height: ALL_HEIGHT,
            full: ALL_HEIGHT,
            above: false,
            choices,
            rows,
            open,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
        };
        picker.show_star("Surge XT", true);
        assert_eq!(names(&picker.rows), before);
        // Opening a group makes the rows again: still no new section.
        let rows = rows_for(&picker.choices, Mode::All, &[], &picker.open, "");
        assert_eq!(names(&rows), before);
        assert!(
            picker
                .choices
                .iter()
                .any(|c| c.key == "Surge XT" && c.starred)
        );
        let many: Vec<_> = (0..4).flat_map(|_| all_choices()).collect();
        assert!(open_at_first(&many).is_empty());
    }
}
