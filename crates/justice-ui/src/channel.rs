//! The Channel panel: the selected track's effects in the browser's place, as Logic's
//! inspector. Its EQ is a small graph (`eq.rs`); under it is the effect chain, each
//! effect folded to its name until a click opens its knobs, then its sends, pan and fader. Two tabs switch the panel between the browser and this.

use crate::help::Help as _;
use crate::{
    app::Workspace,
    arrangement::BoundsCell,
    controls,
    effects::{DeviceKey, EffectType},
    eq, format,
    icons::{self, Icon},
    meters::{self, MeterSlots},
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, MouseButton, Rgba, SharedString,
    Stateful, Window, div, prelude::*, px,
};
use justice_core::{Coalesce, Effect, EffectId, EffectKind, EffectParam, Param, Track};
use justice_i18n::tr;
use std::{collections::HashMap, sync::Arc};

/// What the panel left of the arrangement shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LeftTab {
    #[default]
    Browser,
    Channel,
}

/// Props of the Channel region.
#[derive(Clone, PartialEq)]
pub(crate) struct ChannelProps {
    pub project: ProjectRef,
    pub selected: Option<usize>,
    /// What the selected track plays, for its title: the preset or the instrument.
    pub sound: SharedString,
    /// The effect showing its knobs.
    pub open: Option<EffectId>,
    pub plugins: Arc<HashMap<DeviceKey, crate::hosted::PluginView>>,
    /// The "Add effect" menu is open.
    pub adding: bool,
    /// Where its button is painted.
    pub button: BoundsCell,
    pub eq: eq::EqSlot,
    /// What a track without an input of its own hears.
    pub input: Option<justice_core::TrackInput>,
    /// Where the track's meter is laid out.
    pub meter: MeterSlots,
}

impl Props for ChannelProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let Some((index, track)) = self
            .selected
            .and_then(|index| Some((index, self.project.tracks.get(index)?)))
        else {
            return div()
                .p(px(12.0))
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text_muted)
                .child(tr("Select a track to see its EQ, effects and fader."))
                .into_any_element();
        };
        div()
            .id("channel")
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .on_scroll_wheel(ws.listener(|this, _, _, _| this.note_panel_scroll()))
            .p(px(8.0))
            .gap(px(8.0))
            .child(track_title(t, track, &self.sound))
            .when(track.kind == justice_core::TrackKind::Audio, |panel| {
                panel.child(crate::track_input::row(t, ws, track, self.input))
            })
            .when(track.instrument.is_some(), |panel| {
                panel.child(crate::track_input::midi_rows(t, ws, track))
            })
            .child(self.eq(t, ws, index, track))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(3.0))
                    .child(heading(t, tr("EFFECTS")).child(add_effect(
                        t,
                        ws,
                        self.adding,
                        self.button.clone(),
                    )))
                    .children(
                        track
                            .effects
                            .iter()
                            .map(|effect| self.effect(t, ws, track, effect)),
                    ),
            )
            // The fader takes the room left down to the panel's foot.
            .child(self.mix(t, ws, index, track))
            .into_any_element()
    }
}

/// The least height of the fader and its number; it grows into the room the panel has.
const MIX_HEIGHT: f32 = 170.0;

impl ChannelProps {
    /// The track's strip: its sends, pan, mute and solo, and its fader with the meter.
    fn mix(&self, t: &Theme, ws: &WorkspaceHandle, index: usize, track: &Track) -> Div {
        self.meter.keep(|shown| shown == index);
        let pan = Param::TrackPan(track.id);
        let sends = crate::sends::channel_sends(t, ws, &self.project, track);
        div()
            .flex()
            .flex_col()
            .flex_grow()
            .flex_shrink_0()
            .gap(px(8.0))
            .pt(px(8.0))
            .when(!sends.is_empty(), |mix| {
                mix.child(heading(t, tr("SENDS")))
                    .child(div().flex().flex_col().gap(px(2.0)).children(sends))
            })
            .child(heading(t, tr("MIX")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(16.0))
                    .flex_grow()
                    .min_h(px(MIX_HEIGHT))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.0))
                            .w(px(56.0))
                            .child(controls::pan_knob(t, ws, &self.project, pan))
                            .child(
                                div()
                                    .text_size(crate::theme::FONT_SMALL)
                                    .text_color(t.text_muted)
                                    .child(controls::value_text(ws, &self.project, pan, |v| {
                                        format::pan(v as f32)
                                    })),
                            )
                            .child(crate::dock::mute_solo(index, track, t, ws)),
                    )
                    .child(
                        crate::dock::strip_fader(
                            t,
                            ws,
                            &self.project,
                            Param::TrackVolume(track.id),
                            meters::slot(&self.meter, index),
                        )
                        .flex_none()
                        .h_full(),
                    ),
            )
    }

    /// The curve and its bands' values, or an empty curve that adds an EQ.
    fn eq(&self, t: &Theme, ws: &WorkspaceHandle, index: usize, track: &Track) -> Div {
        if let Some((effect, eq)) = eq::first_eq(&track.effects) {
            return eq::editor(t, ws, &self.project, track.id, effect, eq, &self.eq, false);
        }
        // No EQ yet: a small dashed slot that adds one, so the chain and fader keep the room.
        let hover = t.control;
        div().flex().flex_col().flex_none().child(
            div()
                .id("channel-add-eq")
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .h(px(28.0))
                .mx(px(8.0))
                .rounded(theme::RADIUS_SMALL)
                .border_1()
                .border_dashed()
                .border_color(t.border)
                .cursor_pointer()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .hover(move |style| style.bg(hover))
                .child(crate::icons::icon(
                    crate::icons::Icon::Plus,
                    10.0,
                    t.text_muted,
                ))
                .child(tr("Add an EQ"))
                .help(tr(
                    "Add an EQ: shape this track's sound, first in its chain",
                ))
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    this.add_effect(index, EffectType::Eq, cx);
                })),
        )
    }

    /// A row of the chain: on or off, the name (which opens its knobs), move and remove.
    fn effect(&self, t: &Theme, ws: &WorkspaceHandle, track: &Track, effect: &Effect) -> Div {
        let (track, id, on) = (track.id, effect.id, effect.enabled);
        let is_eq = matches!(effect.kind, EffectKind::Eq(_));
        let open = !is_eq && self.open == Some(id);
        let enabled = Param::Effect(track, id, EffectParam::Enabled);
        let hover = widgets::mix_over(t.control, t.text, 0.08);
        let key = |what: &str| SharedString::from(format!("channel-{what}-{}", id.get()));
        let button = |what: &str, icon, ink: Rgba, tip: &'static str| {
            div()
                .id(key(what))
                .invisible()
                .group_hover("channel-effect", |style| style.visible())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(theme::RADIUS_SMALL)
                .hover(move |style| style.bg(hover))
                .child(icons::icon(icon, 10.0, ink))
                .hint(tip, None)
        };
        let has_window = self
            .plugins
            .get(&(track, Some(id)))
            .is_some_and(|view| view.editor);
        let drop_tint = widgets::menu_open(t);
        let (name, theme) = (crate::names::effect_name(&effect.kind), t.clone());
        let row = div()
            .id(key("effect"))
            .group("channel-effect")
            .on_drag(crate::drag::DraggedEffect(track, id), move |_, _, _, cx| {
                crate::drag::track_ghost(&name, &theme, cx)
            })
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(24.0))
            .px(px(3.0))
            .cursor_pointer()
            .help(if has_window {
                tr(
                    "Effect [Click] show or hide its controls [Double-click] its window [Drag] \
                     move it in the chain",
                )
            } else if is_eq {
                tr("EQ [Click] open it large in Devices [Drag] move it in the chain")
            } else {
                tr("Effect [Click] show or hide its knobs [Drag] move it in the chain")
            })
            .child(
                button(
                    "power",
                    Icon::Power,
                    if on { t.accent } else { t.text_disabled },
                    if on { tr("Turn off") } else { tr("Turn on") },
                )
                .visible()
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_param(enabled, if on { 0.0 } else { 1.0 }, Coalesce::No, cx);
                })),
            )
            // Folded or open, as the effect list folds its groups.
            .child(icons::icon(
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
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(if on { t.text } else { t.text_muted })
                    .child(widgets::line(crate::names::effect_name(&effect.kind))),
            )
            .child(
                button("earlier", Icon::ArrowUp, t.text_muted, tr("Move earlier")).on_click(
                    ws.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.move_effect(track, id, -1, cx);
                    }),
                ),
            )
            .child(
                button("later", Icon::ArrowDown, t.text_muted, tr("Move later")).on_click(
                    ws.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.move_effect(track, id, 1, cx);
                    }),
                ),
            )
            .child(
                button("remove", Icon::Close, t.text_muted, tr("Remove")).on_click(ws.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.remove_effect(track, id, cx);
                    },
                )),
            )
            .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
                // The panel's curve is this EQ, small: its row opens it large.
                if is_eq {
                    this.open_eq(track, id, cx);
                    return;
                }
                // A double-click opens a plug-in's window (its first click unfolded or
                // folded the row).
                if has_window && event.click_count() == 2 {
                    this.channel_open = Some(id);
                    this.toggle_plugin_editor((track, Some(id)), cx);
                    return;
                }
                this.channel_open = (this.channel_open != Some(id)).then_some(id);
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .rounded(theme::RADIUS_SMALL)
            .overflow_hidden()
            .bg(t.control)
            .drag_over::<crate::drag::DraggedEffect>(move |style, dragged, _, _| {
                // Only within its own chain.
                if dragged.0 == track && dragged.1 != id {
                    style.bg(drop_tint)
                } else {
                    style
                }
            })
            .on_drop(
                ws.listener(move |this, dragged: &crate::drag::DraggedEffect, _, cx| {
                    if dragged.0 == track && dragged.1 != id {
                        this.drop_effect(*dragged, id, cx);
                    }
                }),
            )
            .child(row)
            .when(open, |card| {
                let key = (track, Some(id));
                let body = match &effect.kind {
                    EffectKind::Plugin(device) => {
                        let view = self.plugins.get(&key);
                        crate::hosted::plugin_body(t, ws, &self.project, key, device, view)
                    }
                    _ => crate::effects::effect_body(t, ws, &self.project, track, effect, true),
                };
                card.child(div().flex().w_full().bg(t.elevated).child(body))
            })
    }
}

fn track_title(t: &Theme, track: &Track, sound: &SharedString) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_none()
                .w(px(4.0))
                .h(px(16.0))
                .rounded(px(2.0))
                .bg(t.track_color(track)),
        )
        .child(
            div()
                .min_w(px(0.0))
                .truncate()
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .child(SharedString::from(track.name.clone())),
        )
        // What it plays, on the right, quieter.
        .child(
            div()
                .ml_auto()
                .flex_none()
                .max_w(px(120.0))
                .truncate()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(sound.clone()),
        )
}

/// A section's name, with room on its right for the section's action.
fn heading(t: &Theme, text: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(20.0))
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(text)
}

fn add_effect(t: &Theme, ws: &WorkspaceHandle, open: bool, bounds: BoundsCell) -> Stateful<Div> {
    let hover = t.control;
    let ink = if open { t.accent } else { t.text_muted };
    div()
        .id("channel-add-effect")
        .relative()
        .child(crate::effect_picker::report_bounds(bounds))
        .flex()
        .items_center()
        .gap(px(4.0))
        .h(px(20.0))
        .px(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(FontWeight::NORMAL)
        .text_color(ink)
        .cursor_pointer()
        .when(open, |row| row.bg(widgets::menu_open(t)))
        .hover(move |style| style.bg(hover))
        .child(icons::icon(Icon::Plus, 10.0, ink))
        .child(tr("Add"))
        .help(tr("Add effect: pick one for the end of this track's chain"))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(|this, event: &ClickEvent, window, cx| {
            let from = crate::effect_picker::AddButton::Channel;
            this.toggle_effect_picker(from, event.position(), window, cx);
        }))
}

impl Workspace {
    /// Shows the browser or the channel in the left panel.
    pub(crate) fn set_left_tab(&mut self, tab: LeftTab, cx: &mut Context<'_, Self>) {
        self.left_tab = tab;
        if tab == LeftTab::Channel {
            // The browser is out of sight: it no longer takes the arrow keys.
            self.browser_bounds.0.set(None);
            self.browser_focused = false;
        }
        cx.notify();
    }

    /// Whether the Channel panel can be seen.
    pub(crate) fn channel_visible(&self) -> bool {
        self.left_tab == LeftTab::Channel && self.panels.is_visible(crate::panels::PanelId::Browser)
    }

    pub(crate) fn channel_props(&mut self) -> ChannelProps {
        ChannelProps {
            project: self.channel_project(),
            selected: self.selected_track,
            sound: self
                .selected_track
                .and_then(|index| self.project.tracks.get(index))
                .map(|track| crate::arrangement::sound_name(track, &self.user_presets))
                .unwrap_or_default(),
            open: self.channel_open,
            plugins: self.hosted.views.clone(),
            adding: self.adding_from(crate::effect_picker::AddButton::Channel),
            button: self.effect_buttons.channel.clone(),
            eq: self.eq_slot(self.eq_curve.clone()),
            input: self.own_input(),
            meter: self.channel_meter.clone(),
        }
    }

    /// The left panel's title: a tab for the browser and one for the channel.
    pub(crate) fn left_tabs(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        let tab = |name: &'static str, tab: LeftTab| {
            let current = self.left_tab == tab;
            div()
                .id(name)
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if current { t.text } else { t.text_muted })
                .cursor_pointer()
                .hover(|style| style.text_color(t.text))
                .child(name)
                // Not a drag of a floating panel's title bar.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_left_tab(tab, cx);
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(tab(tr("Browser"), LeftTab::Browser))
            .child(tab(tr("Channel"), LeftTab::Channel))
    }
}
