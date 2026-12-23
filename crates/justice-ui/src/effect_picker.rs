//! The list behind "+ Add effect" and the "+ Effect" slot: every effect, built-in and
//! installed, with a search field that has the keys at once. Recently added ones come first,
//! then the browser's groups, closed until one is opened; typing searches them all, the
//! arrows and Enter pick or open.

use crate::app::Workspace;
use crate::arrangement::BoundsCell;
use crate::effects::EffectType;
use crate::icons::{self, Icon};
use crate::text_input::{TextEdit, TextTarget};
use crate::theme::{self, Theme};
use crate::widgets;
use gpui::{
    AnyElement, BoxShadow, Context, FontWeight, MouseButton, Pixels, Point, ScrollStrategy,
    SharedString, UniformListScrollHandle, Window, div, hsla, point, prelude::*, px, uniform_list,
};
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

/// An effect that can be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Builtin(EffectType),
    /// An installed plug-in, by its place in the list of them.
    Plugin(usize),
}

#[derive(Clone, Debug, PartialEq)]
struct Choice {
    pick: Pick,
    /// Names it in the list of recent ones.
    key: String,
    name: SharedString,
    group: &'static str,
    maker: SharedString,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// Over the recent ones, which are always shown.
    Heading(&'static str),
    /// A group, how many effects it has and whether they are shown under it.
    Group {
        name: &'static str,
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
}

/// Where each of them was painted.
#[derive(Clone, Default)]
pub(crate) struct AddButtons {
    pub(crate) channel: BoundsCell,
    pub(crate) devices: BoundsCell,
}

/// The open picker.
pub(crate) struct EffectPicker {
    /// The button that opened it, which is lit.
    pub(crate) from: AddButton,
    anchor: Point<Pixels>,
    height: f32,
    /// Over its button rather than under it.
    above: bool,
    choices: Vec<Choice>,
    rows: Vec<Row>,
    /// The groups opened since the list was.
    open: BTreeSet<&'static str>,
    /// The highlighted row, an effect or a group; 0 when there is none.
    selected: usize,
    scroll: UniformListScrollHandle,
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
    let name = choice.name.to_lowercase();
    let maker = choice.maker.to_lowercase();
    let group = choice.group.to_lowercase();
    query.split_whitespace().try_fold(0, |total, word| {
        let worst = if name.starts_with(word) {
            0
        } else if name
            .split([' ', '-', '_'])
            .any(|part| part.starts_with(word))
        {
            1
        } else if name.contains(word) {
            2
        } else if group.contains(word) || maker.contains(word) {
            3
        } else {
            return None;
        };
        Some(total + worst)
    })
}

/// The rows for `query`: with none, the recent ones and then every group, with its effects
/// if it is `open`; else what fits, best first.
fn rows_for(
    choices: &[Choice],
    recent: &RecentEffects,
    open: &BTreeSet<&'static str>,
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
    let recent: Vec<Row> = recent
        .0
        .iter()
        .filter_map(|key| choices.iter().find(|choice| choice.key == *key))
        .map(|choice| Row::Effect(choice.clone()))
        .collect();
    if !recent.is_empty() {
        rows.push(Row::Heading("Recent"));
        rows.extend(recent);
    }
    for group in crate::browser::effect_groups() {
        // Built-in ones first (they come first in the list), then by name.
        let mut inside: Vec<&Choice> = choices.iter().filter(|c| c.group == group).collect();
        inside.sort_by_key(|choice| {
            (
                matches!(choice.pick, Pick::Plugin(_)),
                choice.name.to_lowercase(),
            )
        });
        if !inside.is_empty() {
            let open = open.contains(group);
            rows.push(Row::Group {
                name: group,
                count: inside.len(),
                open,
            });
            if open {
                rows.extend(inside.into_iter().cloned().map(Row::Effect));
            }
        }
    }
    rows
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
        let builtin = EffectType::ALL.into_iter().map(|effect| Choice {
            pick: Pick::Builtin(effect),
            key: builtin_key(effect),
            name: effect.name().into(),
            group: crate::browser::builtin_effect_group(effect),
            maker: "Justice".into(),
        });
        let installed = self
            .hosted
            .listed
            .iter()
            .enumerate()
            .filter(|(_, info)| info.kind == justice_plugins::PluginKind::Effect)
            .map(|(index, info)| Choice {
                pick: Pick::Plugin(index),
                key: info.id.clone(),
                name: info.name.clone().into(),
                group: crate::browser::hosted_type(info),
                maker: info.vendor.clone().into(),
            });
        let choices: Vec<Choice> = builtin.chain(installed).collect();
        let open = BTreeSet::new();
        let rows = rows_for(&choices, &self.recent_effects, &open, "");
        let button = match from {
            AddButton::Channel => &self.effect_buttons.channel,
            AddButton::Devices => &self.effect_buttons.devices,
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
            from,
            anchor: point(x, y),
            height,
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

    /// Whether the list was opened by `button`.
    pub(crate) fn adding_from(&self, button: AddButton) -> bool {
        self.effect_picker
            .as_ref()
            .is_some_and(|picker| picker.from == button)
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
        if let Some(picker) = &mut self.effect_picker {
            picker.rows = rows_for(&picker.choices, &self.recent_effects, &picker.open, query);
            picker.selected = step(&picker.rows, 0, 0);
            picker.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    /// Opens or closes the group at row `index`.
    fn toggle_effect_group(
        &mut self,
        index: usize,
        window_height: f32,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(picker) = &mut self.effect_picker else {
            return;
        };
        let Some(Row::Group { name, count, open }) = picker.rows.get(index).cloned() else {
            return;
        };
        if open {
            picker.open.remove(name);
        } else {
            picker.open.insert(name);
        }
        picker.rows = rows_for(&picker.choices, &self.recent_effects, &picker.open, "");
        picker.selected = index;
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
                if let Some(index) = self.selected_track {
                    self.add_effect(index, effect, cx);
                }
            }
            Pick::Plugin(index) => {
                if let Some(info) = self.hosted.listed.get(index).cloned() {
                    self.load_hosted(&info, None, cx);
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
                            index,
                            row,
                            picker.selected == index,
                            index > first_group,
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
            .text_size(px(12.0))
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
                                .child("Search effects"),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.0))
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
            .w(px(WIDTH))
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
                            .text_size(px(12.0))
                            .text_color(t.text_muted)
                            .child("No effect fits. Esc closes the list."),
                    )
                } else {
                    card.child(list)
                }
            });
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

fn row_view(
    t: &Theme,
    index: usize,
    row: &Row,
    selected: bool,
    indented: bool,
    cx: &Context<'_, Workspace>,
) -> AnyElement {
    match row {
        Row::Heading(name) => div()
            .flex()
            .items_end()
            .h(px(ROW))
            .px(px(10.0))
            .pb(px(3.0))
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.text_muted)
            .child(*name)
            .into_any_element(),
        Row::Group { name, count, open } => {
            let hover = t.control;
            let chevron = if *open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            div()
                .id(("effect-group", index))
                .w(px(WIDTH - 2.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .h(px(ROW))
                .px(px(10.0))
                .cursor_pointer()
                .when(selected, |row| row.bg(widgets::menu_open(t)))
                .when(!selected, |row| row.hover(move |style| style.bg(hover)))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .child(icons::icon(chevron, 10.0, t.text_muted))
                .child(widgets::line(*name))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(10.0))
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
                .w(px(WIDTH - 2.0))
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
                .text_size(px(12.0))
                .text_color(t.text)
                .child(widgets::line(choice.name.clone()))
                .child(
                    div()
                        .flex_none()
                        .max_w(px(DETAIL))
                        .truncate()
                        .text_size(px(10.0))
                        .text_color(t.text_muted)
                        .child(choice.maker.clone()),
                )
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

    fn choices() -> Vec<Choice> {
        let choice = |pick, name: &'static str, group, maker: &'static str| Choice {
            pick,
            key: name.to_owned(),
            name: name.into(),
            group,
            maker: maker.into(),
        };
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

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Heading(name) => format!("[{name}]"),
                Row::Group { name, count, open } => {
                    format!("{} {name} {count}", if *open { "v" } else { ">" })
                }
                Row::Effect(choice) => choice.name.to_string(),
            })
            .collect()
    }

    #[test]
    fn recent_ones_come_first_then_the_groups() {
        let mut recent = RecentEffects::default();
        recent.put_first("gone".to_owned());
        recent.put_first("Impulse Reverb Mono".to_owned());
        assert_eq!(
            names(&rows_for(&choices(), &recent, &BTreeSet::from(["EQ"]), " ")),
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
        let none = (RecentEffects::default(), BTreeSet::new());
        let find = |query| names(&rows_for(&choices(), &none.0, &none.1, query));
        assert_eq!(find("rev"), ["Reverb", "Impulse Reverb Mono"]);
        assert_eq!(find("lsp eq"), ["Parametric Equalizer x16"]);
        assert_eq!(find("EQ"), ["EQ", "Parametric Equalizer x16"]);
        assert!(find("zzz").is_empty());
    }

    #[test]
    fn the_arrows_skip_the_heading_and_go_round() {
        let mut recent = RecentEffects::default();
        recent.put_first("EQ".to_owned());
        let rows = rows_for(&choices(), &recent, &BTreeSet::new(), "");
        // [Recent], EQ, > EQ, > Reverb.
        let first = step(&rows, 0, 0);
        assert_eq!(first, 1);
        assert_eq!(step(&rows, 1, 1), 2, "groups are stepped on");
        assert_eq!(step(&rows, first, -1), rows.len() - 1);
        assert_eq!(step(&rows, rows.len() - 1, 1), first);
        assert_eq!(step(&[], 0, 1), 0);
    }
}
