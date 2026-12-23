//! The Channel panel: the selected track's effects in the browser's place, as Logic's
//! inspector. Its EQ is a curve with a handle per band; under it is the effect chain, each
//! effect opening on its knobs. Two tabs switch the panel between the browser and this.

use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    controls,
    effects::{DeviceKey, EffectType},
    format,
    icons::{self, Icon},
    menu::MenuKind,
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Rgba, SharedString, Stateful, Window, canvas, div, fill, point,
    prelude::*, px, quad, size,
};
use justice_core::{
    Coalesce, Effect, EffectId, EffectKind, EffectParam, EqSettings, Param, Track, TrackId,
};
use std::{collections::HashMap, sync::Arc};

/// What the panel left of the arrangement shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LeftTab {
    #[default]
    Browser,
    Channel,
}

/// The frequencies the curve spans, and the gain at its top (the bands reach ±18 dB).
const LOW_HZ: f32 = 20.0;
const HIGH_HZ: f32 = 20_000.0;
const TOP_DB: f32 = 21.0;
const CURVE_HEIGHT: f32 = 112.0;
/// Shift divides the speed of a drag by this, as for knobs.
const FINE: f32 = 10.0;

/// An EQ band: its handle moves the frequency across and the gain up and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    Low,
    Mid,
    High,
}

impl Band {
    const ALL: [Self; 3] = [Self::Low, Self::Mid, Self::High];

    fn name(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Mid => "Mid",
            Self::High => "High",
        }
    }

    fn params(self) -> (EffectParam, EffectParam) {
        match self {
            Self::Low => (EffectParam::EqLowFreq, EffectParam::EqLowGain),
            Self::Mid => (EffectParam::EqMidFreq, EffectParam::EqMidGain),
            Self::High => (EffectParam::EqHighFreq, EffectParam::EqHighGain),
        }
    }

    fn of(self, eq: &EqSettings) -> (f32, f32) {
        match self {
            Self::Low => (eq.low_hz, eq.low_gain_db),
            Self::Mid => (eq.mid_hz, eq.mid_gain_db),
            Self::High => (eq.high_hz, eq.high_gain_db),
        }
    }

    /// Where its handle is on the curve, as fractions of its width and height.
    fn place(self, eq: &EqSettings) -> (f32, f32) {
        let (hz, db) = self.of(eq);
        (x_of(hz), y_of(db))
    }
}

/// A band being dragged on the curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandDrag {
    track: TrackId,
    effect: EffectId,
    band: Band,
    /// Where the drag has brought it, as fractions of the curve; may be past the band's
    /// range, so it comes back only when the pointer does.
    at: (f32, f32),
    pointer: Point<Pixels>,
    /// Whether an edit has been committed during this drag.
    committed: bool,
}

fn x_of(hz: f32) -> f32 {
    (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()
}

fn hz_at(x: f32) -> f32 {
    LOW_HZ * (HIGH_HZ / LOW_HZ).powf(x)
}

fn y_of(db: f32) -> f32 {
    0.5 - db / (2.0 * TOP_DB)
}

fn db_at(y: f32) -> f32 {
    (0.5 - y) * 2.0 * TOP_DB
}

/// The band whose handle is nearest `at` (fractions) on a curve of `size` pixels.
fn nearest_band(eq: &EqSettings, at: (f32, f32), (width, height): (f32, f32)) -> Band {
    let distance = |band: &Band| {
        let (x, y) = band.place(eq);
        ((x - at.0) * width).hypot((y - at.1) * height)
    };
    Band::ALL
        .into_iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .unwrap_or(Band::Mid)
}

/// The EQ the curve shows: the first in the chain.
fn first_eq(track: &Track) -> Option<(&Effect, &EqSettings)> {
    track.effects.iter().find_map(|effect| match &effect.kind {
        EffectKind::Eq(eq) => Some((effect, eq)),
        _ => None,
    })
}

/// Props of the Channel region.
#[derive(Clone, PartialEq)]
pub(crate) struct ChannelProps {
    pub project: ProjectRef,
    pub selected: Option<usize>,
    /// The effect showing its knobs.
    pub open: Option<EffectId>,
    pub plugins: Arc<HashMap<DeviceKey, crate::hosted::PluginView>>,
    /// The "Add effect" menu is open.
    pub adding: bool,
    /// Where the curve is painted.
    pub curve: BoundsCell,
}

impl Props for ChannelProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let Some((index, track)) = self
            .selected
            .and_then(|index| Some((index, self.project.tracks.get(index)?)))
        else {
            return div()
                .p(px(12.0))
                .text_size(px(11.0))
                .text_color(t.text_muted)
                .child("Select a track to see its EQ and effects.")
                .into_any_element();
        };
        div()
            .id("channel")
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .p(px(8.0))
            .gap(px(8.0))
            .child(track_title(t, track))
            .child(self.eq(t, ws, index, track))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(3.0))
                    .child(heading(t, "EFFECTS"))
                    .children(
                        track
                            .effects
                            .iter()
                            .map(|effect| self.effect(t, ws, track, effect)),
                    )
                    .child(add_effect(t, ws, self.adding)),
            )
            .into_any_element()
    }
}

impl ChannelProps {
    /// The curve and its bands' values, or an empty curve that adds an EQ.
    fn eq(&self, t: &Theme, ws: &WorkspaceHandle, index: usize, track: &Track) -> Div {
        let found = first_eq(track);
        let rate = self.project.sample_rate.as_f64() as f32;
        let on = found.is_some_and(|(effect, _)| effect.enabled);
        let settings = found.map(|(_, eq)| eq.clone());
        let ink = if on { t.accent } else { t.text_disabled };
        let (grid, handle, canvas_color) = (t.border, t.text, t.canvas);
        let cell = self.curve.0.clone();
        let curve = div()
            .id("eq-curve")
            .relative()
            .flex_none()
            .w_full()
            .h(px(CURVE_HEIGHT))
            .rounded(theme::RADIUS)
            .overflow_hidden()
            .bg(t.canvas)
            .border_1()
            .border_color(t.border)
            .cursor_pointer()
            .child(
                canvas(
                    move |bounds, _, _| cell.set(Some(bounds)),
                    move |bounds, (), window, _| {
                        paint_grid(window, bounds, grid);
                        if let Some(eq) = &settings {
                            paint_curve(window, bounds, eq, rate, ink);
                            paint_handles(window, bounds, eq, handle, canvas_color);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        let Some((effect, _)) = found else {
            let hover = widgets::mix_over(t.canvas, t.text, 0.04);
            return div().flex().flex_col().flex_none().gap(px(4.0)).child(
                curve
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .text_color(t.text_muted)
                    .hover(move |style| style.bg(hover))
                    .child("Click to add an EQ")
                    .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                        this.add_effect(index, EffectType::Eq, cx);
                    })),
            );
        };
        let (id, effect) = (track.id, effect.id);
        let curve = curve
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.press_eq(id, effect, event, cx);
                }),
            )
            .on_scroll_wheel(ws.listener(move |this, event, window, cx| {
                let width = Param::Effect(id, effect, EffectParam::EqMidQ);
                this.wheel_param(width, event, window, cx);
            }));
        let value = |param, format: fn(f64) -> String| {
            controls::value_text(ws, &self.project, Param::Effect(id, effect, param), format)
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(4.0))
            .child(curve)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(px(4.0))
                    .text_size(px(10.0))
                    .children(Band::ALL.map(|band| {
                        let (freq, gain) = band.params();
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(1.0))
                            .child(div().text_color(t.text_muted).child(band.name()))
                            .child(value(freq, |v| format::hertz(v as f32)))
                            .child(value(gain, |v| format::decibels(v as f32)))
                            .when(band == Band::Mid, |column| {
                                column.child(value(EffectParam::EqMidQ, |v| format!("Q {v:.2}")))
                            })
                    })),
            )
    }

    /// A row of the chain: on or off, the name (which opens its knobs), move and remove.
    fn effect(&self, t: &Theme, ws: &WorkspaceHandle, track: &Track, effect: &Effect) -> Div {
        let (track, id, on) = (track.id, effect.id, effect.enabled);
        let open = self.open == Some(id);
        let enabled = Param::Effect(track, id, EffectParam::Enabled);
        let hover = widgets::mix_over(t.control, t.text, 0.08);
        let key = |what: &str| SharedString::from(format!("channel-{what}-{}", id.get()));
        let button = |what: &str, icon, ink: Rgba| {
            div()
                .id(key(what))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(theme::RADIUS_SMALL)
                .hover(move |style| style.bg(hover))
                .child(icons::icon(icon, 10.0, ink))
        };
        let row = div()
            .id(key("effect"))
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(24.0))
            .px(px(3.0))
            .cursor_pointer()
            .child(
                button(
                    "power",
                    Icon::Power,
                    if on { t.accent } else { t.text_disabled },
                )
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_param(enabled, if on { 0.0 } else { 1.0 }, Coalesce::No, cx);
                })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(if on { t.text } else { t.text_muted })
                    .child(SharedString::from(effect.kind.name().to_owned())),
            )
            .child(
                button("earlier", Icon::ArrowLeft, t.text_muted).on_click(ws.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.move_effect(track, id, -1, cx);
                    },
                )),
            )
            .child(
                button("later", Icon::ArrowRight, t.text_muted).on_click(ws.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.move_effect(track, id, 1, cx);
                    },
                )),
            )
            .child(
                button("remove", Icon::Close, t.text_muted).on_click(ws.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.remove_effect(track, id, cx);
                    },
                )),
            )
            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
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
            .child(row)
            .when(open, |card| {
                let key = (track, Some(id));
                let body = match &effect.kind {
                    EffectKind::Plugin(device) => {
                        crate::hosted::plugin_body(t, ws, key, device, self.plugins.get(&key))
                    }
                    _ => crate::effects::effect_body(t, ws, &self.project, track, effect)
                        .min_w(px(0.0))
                        .flex_wrap(),
                };
                card.child(
                    div()
                        .flex()
                        .w_full()
                        .bg(t.elevated)
                        .border_t_1()
                        .border_color(t.border)
                        .child(body),
                )
            })
    }
}

fn track_title(t: &Theme, track: &Track) -> Div {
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
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .child(SharedString::from(track.name.clone())),
        )
}

fn heading(t: &Theme, text: &'static str) -> Div {
    div()
        .text_size(px(9.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(text)
}

fn add_effect(t: &Theme, ws: &WorkspaceHandle, open: bool) -> Stateful<Div> {
    let hover = t.control;
    let ink = if open { t.accent } else { t.text_muted };
    div()
        .id("channel-add-effect")
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .px(px(7.0))
        .rounded(theme::RADIUS_SMALL)
        .text_size(px(11.0))
        .text_color(ink)
        .cursor_pointer()
        .when(open, |row| row.bg(widgets::menu_open(t)))
        .hover(move |style| style.bg(hover))
        .child(icons::icon(Icon::Plus, 12.0, ink))
        .child("Add effect")
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(|this, event: &ClickEvent, window, cx| {
            this.toggle_menu(MenuKind::AddEffect, event, window, cx);
        }))
}

/// Lines at 100 Hz, 1 kHz and 10 kHz, and at 0 and ±12 dB.
fn paint_grid(window: &mut Window, bounds: Bounds<Pixels>, color: Rgba) {
    let faint = Rgba { a: 0.5, ..color };
    for hz in [100.0, 1_000.0, 10_000.0] {
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left() + bounds.size.width * x_of(hz), bounds.top()),
                size(px(1.0), bounds.size.height),
            ),
            faint,
        ));
    }
    for (db, color) in [(12.0, faint), (0.0, color), (-12.0, faint)] {
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left(), bounds.top() + bounds.size.height * y_of(db)),
                size(bounds.size.width, px(1.0)),
            ),
            color,
        ));
    }
}

/// The EQ's response: a line with a faint fill to 0 dB, one column per pixel.
fn paint_curve(window: &mut Window, bounds: Bounds<Pixels>, eq: &EqSettings, rate: f32, ink: Rgba) {
    let bands = justice_dsp::eq::bands(
        &justice_dsp::eq::EqSettings {
            low_hz: eq.low_hz,
            low_gain_db: eq.low_gain_db,
            mid_hz: eq.mid_hz,
            mid_q: eq.mid_q,
            mid_gain_db: eq.mid_gain_db,
            high_hz: eq.high_hz,
            high_gain_db: eq.high_gain_db,
        },
        rate,
    );
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let y_at = |x: f32| {
        let hz = hz_at(x / width);
        let db: f32 = bands.iter().map(|band| band.gain_db(rate, hz)).sum();
        (y_of(db) * height).clamp(0.0, height)
    };
    let zero = y_of(0.0) * height;
    let column = |window: &mut Window, x: f32, from: f32, to: f32, color: Rgba| {
        window.paint_quad(fill(
            Bounds::new(
                point(bounds.left() + px(x), bounds.top() + px(from.min(to))),
                size(px(1.0), px((to - from).abs())),
            ),
            color,
        ));
    };
    let mut last = y_at(0.0);
    let mut x = 0.0;
    while x < width {
        let y = y_at(x);
        column(window, x, zero, y, Rgba { a: 0.18, ..ink });
        // As tall as the step from the last column, so a steep curve has no gaps.
        column(window, x, last.min(y) - 1.0, last.max(y) + 1.0, ink);
        last = y;
        x += 1.0;
    }
}

fn paint_handles(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    eq: &EqSettings,
    color: Rgba,
    edge: Rgba,
) {
    for band in Band::ALL {
        let (x, y) = band.place(eq);
        let centre = point(
            bounds.left() + bounds.size.width * x,
            bounds.top() + bounds.size.height * y,
        );
        window.paint_quad(quad(
            Bounds::new(
                point(centre.x - px(4.5), centre.y - px(4.5)),
                size(px(9.0), px(9.0)),
            ),
            px(4.5),
            color,
            px(1.5),
            edge,
            gpui::BorderStyle::default(),
        ));
    }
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
            project: self.devices_project(),
            selected: self.selected_track,
            open: self.channel_open,
            plugins: self.hosted.views.clone(),
            adding: self
                .menu
                .is_some_and(|menu| menu.kind == MenuKind::AddEffect),
            curve: self.eq_curve.clone(),
        }
    }

    /// The left panel's title: a tab for the browser and one for the channel.
    pub(crate) fn left_tabs(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        let tab = |name: &'static str, tab: LeftTab| {
            let current = self.left_tab == tab;
            div()
                .id(name)
                .text_size(px(11.0))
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
            .child(tab("Browser", LeftTab::Browser))
            .child(tab("Channel", LeftTab::Channel))
    }

    /// A press on the curve takes the nearest band; a double-click sets it back to 0 dB.
    fn press_eq(
        &mut self,
        track: TrackId,
        effect: EffectId,
        event: &MouseDownEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let project = self.devices_project();
        let Some((bounds, eq)) = self.eq_curve.0.get().zip(eq_of(&project, track, effect)) else {
            return;
        };
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let at = (
            f32::from(event.position.x - bounds.left()) / width,
            f32::from(event.position.y - bounds.top()) / height,
        );
        let band = nearest_band(eq, at, (width, height));
        if event.click_count >= 2 {
            self.reset_param(Param::Effect(track, effect, band.params().1), cx);
            return;
        }
        self.drag = Some(Drag::EqBand(BandDrag {
            track,
            effect,
            band,
            at: band.place(eq),
            pointer: event.position,
            committed: false,
        }));
    }

    /// Follows a band's drag: frequency across, gain up and down, as one undo step.
    pub(crate) fn drag_eq_band(
        &mut self,
        mut drag: BandDrag,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(bounds) = self.eq_curve.0.get() else {
            return;
        };
        let speed = if event.modifiers.shift { FINE } else { 1.0 };
        let moved = event.position - drag.pointer;
        drag.pointer = event.position;
        drag.at.0 += f32::from(moved.x) / f32::from(bounds.size.width).max(1.0) / speed;
        drag.at.1 += f32::from(moved.y) / f32::from(bounds.size.height).max(1.0) / speed;
        let (freq, gain) = drag.band.params();
        let targets = [(freq, hz_at(drag.at.0)), (gain, db_at(drag.at.1))]
            .map(|(param, value)| (Param::Effect(drag.track, drag.effect, param), value));
        let coalesce = if drag.committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        let automated = targets
            .iter()
            .any(|(param, _)| crate::automation::is_automated(&self.project, *param));
        let changed = if automated {
            // An automated one writes its lane at the playhead: each by itself.
            let mut changed = false;
            for (param, value) in targets {
                changed |= self.set_param(param, f64::from(value), coalesce, cx);
            }
            changed
        } else {
            let mut project = (*self.project).clone();
            for (param, value) in targets {
                let value = param.spec().quantize(f64::from(value));
                if param.set(&mut project, value).is_err() {
                    return;
                }
            }
            self.set_tracks(project.tracks, "Set EQ Band", coalesce, cx)
        };
        drag.committed |= changed;
        self.drag = Some(Drag::EqBand(drag));
    }
}

fn eq_of(project: &justice_core::Project, track: TrackId, effect: EffectId) -> Option<&EqSettings> {
    let track = project.tracks.iter().find(|t| t.id == track)?;
    match &track.effects.iter().find(|e| e.id == effect)?.kind {
        EffectKind::Eq(eq) => Some(eq),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curve_maps_there_and_back() {
        assert!(x_of(LOW_HZ).abs() < 1e-6 && (x_of(HIGH_HZ) - 1.0).abs() < 1e-6);
        for hz in [30.0, 440.0, 18_000.0] {
            assert!((hz_at(x_of(hz)) / hz - 1.0).abs() < 1e-4);
        }
        for db in [-18.0, 0.0, 7.5] {
            assert!((db_at(y_of(db)) - db).abs() < 1e-4);
        }
        assert!(y_of(6.0) < y_of(0.0), "louder is higher");
    }

    #[test]
    fn a_press_takes_the_nearest_band() {
        let mut eq = EqSettings::default();
        let size = (222.0, CURVE_HEIGHT);
        for band in Band::ALL {
            assert_eq!(nearest_band(&eq, band.place(&eq), size), band);
        }
        assert_eq!(nearest_band(&eq, (0.0, 0.0), size), Band::Low);
        // Two bands at one frequency: the height tells them apart.
        eq.low_hz = 1_000.0;
        eq.low_gain_db = -12.0;
        eq.mid_gain_db = 12.0;
        assert_eq!(nearest_band(&eq, (x_of(1_000.0), 0.1), size), Band::Mid);
        assert_eq!(nearest_band(&eq, (x_of(1_000.0), 0.9), size), Band::Low);
    }
}
