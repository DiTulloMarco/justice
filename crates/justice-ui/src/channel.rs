//! The Channel panel: the selected track's effects in the browser's place, as Logic's
//! inspector. Its EQ is a curve with a handle per band; under it is the effect chain, each
//! effect folded to its name until a click opens its knobs, then its sends, pan and fader. Two tabs switch the panel between the browser and this.

use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    arrangement::BoundsCell,
    controls, curve,
    effects::{DeviceKey, EffectType},
    format,
    icons::{self, Icon},
    meters::{self, MeterSlots},
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Rgba, ScrollWheelEvent, SharedString, Stateful, Window, canvas,
    div, fill, point, prelude::*, px, quad, size,
};
use justice_core::{
    Coalesce, Effect, EffectId, EffectKind, EffectParam, EqSettings, Param, Track, TrackId,
};
use justice_i18n::{msg, tr};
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

/// An EQ band: its handle moves the frequency across and the gain up and down (a cut has
/// no gain, only a frequency).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Band {
    LowCut,
    Low,
    Bell1,
    Bell2,
    #[default]
    Mid,
    Bell3,
    High,
    HighCut,
}

impl Band {
    const ALL: [Self; 8] = [
        Self::LowCut,
        Self::Low,
        Self::Bell1,
        Self::Bell2,
        Self::Mid,
        Self::Bell3,
        Self::High,
        Self::HighCut,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::LowCut => tr("Low cut"),
            Self::Low => tr("Low shelf"),
            Self::Bell1 => tr("Bell 1"),
            Self::Bell2 => tr("Bell 2"),
            Self::Mid => tr("Mid"),
            Self::Bell3 => tr("Bell 3"),
            Self::High => tr("High shelf"),
            Self::HighCut => tr("High cut"),
        }
    }

    /// What its handle on the curve says: its name's short form ("1" for Bell 1, "L" for
    /// the low shelf, "LC" for the low cut).
    fn tag(self) -> &'static str {
        match self {
            Self::LowCut => tr("LC"),
            Self::Low => "L",
            Self::Bell1 => "1",
            Self::Bell2 => "2",
            Self::Mid => "M",
            Self::Bell3 => "3",
            Self::High => "H",
            Self::HighCut => tr("HC"),
        }
    }

    fn freq(self) -> EffectParam {
        match self {
            Self::LowCut => EffectParam::EqLowCut,
            Self::Low => EffectParam::EqLowFreq,
            Self::Bell1 => EffectParam::EqBell1Freq,
            Self::Bell2 => EffectParam::EqBell2Freq,
            Self::Mid => EffectParam::EqMidFreq,
            Self::Bell3 => EffectParam::EqBell3Freq,
            Self::High => EffectParam::EqHighFreq,
            Self::HighCut => EffectParam::EqHighCut,
        }
    }

    fn gain(self) -> Option<EffectParam> {
        match self {
            Self::LowCut | Self::HighCut => None,
            Self::Low => Some(EffectParam::EqLowGain),
            Self::Bell1 => Some(EffectParam::EqBell1Gain),
            Self::Bell2 => Some(EffectParam::EqBell2Gain),
            Self::Mid => Some(EffectParam::EqMidGain),
            Self::Bell3 => Some(EffectParam::EqBell3Gain),
            Self::High => Some(EffectParam::EqHighGain),
        }
    }

    fn width(self) -> Option<EffectParam> {
        match self {
            Self::Bell1 => Some(EffectParam::EqBell1Q),
            Self::Bell2 => Some(EffectParam::EqBell2Q),
            Self::Mid => Some(EffectParam::EqMidQ),
            Self::Bell3 => Some(EffectParam::EqBell3Q),
            Self::LowCut | Self::Low | Self::High | Self::HighCut => None,
        }
    }

    fn of(self, eq: &EqSettings) -> (f32, f32) {
        match self {
            Self::LowCut => (eq.low_cut_hz, 0.0),
            Self::Low => (eq.low_hz, eq.low_gain_db),
            Self::Bell1 => (eq.bells[0].hz, eq.bells[0].gain_db),
            Self::Bell2 => (eq.bells[1].hz, eq.bells[1].gain_db),
            Self::Mid => (eq.mid_hz, eq.mid_gain_db),
            Self::Bell3 => (eq.bells[2].hz, eq.bells[2].gain_db),
            Self::High => (eq.high_hz, eq.high_gain_db),
            Self::HighCut => (eq.high_cut_hz, 0.0),
        }
    }

    /// Where its handle is on the curve, as fractions of its width and height.
    fn place(self, eq: &EqSettings) -> (f32, f32) {
        let (hz, db) = self.of(eq);
        (x_of(hz), y_of(db))
    }
}

/// A cut's frequency, or that it is off.
pub(crate) fn low_cut(hz: f64) -> String {
    if hz <= f64::from(EqSettings::LOW_CUT_OFF) {
        tr("Off").to_owned()
    } else {
        format::hertz(hz as f32)
    }
}

pub(crate) fn high_cut(hz: f64) -> String {
    if hz >= f64::from(EqSettings::HIGH_CUT_OFF) {
        tr("Off").to_owned()
    } else {
        format::hertz(hz as f32)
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

pub(crate) fn x_of(hz: f32) -> f32 {
    (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()
}

pub(crate) fn hz_at(x: f32) -> f32 {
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
pub(crate) fn first_eq(track: &Track) -> Option<(&Effect, &EqSettings)> {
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
    /// Where its button is painted.
    pub button: BoundsCell,
    /// Where the curve is painted, and the band whose values are under it.
    pub curve: BoundsCell,
    pub band: Band,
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
                .text_size(px(11.0))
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
            .child(track_title(t, track))
            .child(self.eq(t, ws, index, track))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(3.0))
                    .child(heading(t, tr("EFFECTS")))
                    .children(
                        track
                            .effects
                            .iter()
                            .map(|effect| self.effect(t, ws, track, effect)),
                    )
                    .child(add_effect(t, ws, self.adding, self.button.clone())),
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
            .border_t_1()
            .border_color(t.border)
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
                            .child(div().text_size(px(10.0)).text_color(t.text_muted).child(
                                controls::value_text(ws, &self.project, pan, |v| {
                                    format::pan(v as f32)
                                }),
                            ))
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
        let found = first_eq(track);
        let rate = self.project.sample_rate.as_f64() as f32;
        let on = found.is_some_and(|(effect, _)| effect.enabled);
        let settings = found.map(|(_, eq)| eq.clone());
        let ink = if on { t.accent } else { t.text_disabled };
        let (grid, handle, canvas_color) = (t.border, t.text_muted, t.canvas);
        let label_ink = t.text_muted;
        let (picked, picked_ink) = (self.band, t.text);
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
                    move |bounds, (), window, cx| {
                        paint_grid(window, bounds, grid);
                        let mut avoid = Vec::new();
                        if let Some(eq) = &settings {
                            let ys = paint_curve(window, bounds, eq, rate, ink);
                            avoid = avoided(bounds, eq, &ys);
                        }
                        paint_labels(window, cx, bounds, &avoid, label_ink);
                        if let Some(eq) = &settings {
                            for band in Band::ALL {
                                let ink = if band == picked { picked_ink } else { handle };
                                paint_handle(
                                    window,
                                    cx,
                                    bounds,
                                    band.place(eq),
                                    band.tag(),
                                    ink,
                                    canvas_color,
                                );
                            }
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
                    .child(tr("Click to add an EQ"))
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
            .on_scroll_wheel(
                ws.listener(move |this, event: &ScrollWheelEvent, window, cx| {
                    let Some((band, ..)) = this.band_at(id, effect, event.position) else {
                        return;
                    };
                    if let Some(width) = band.width() {
                        let param = Param::Effect(id, effect, width);
                        if this.wheel_turns(param, cx) {
                            this.eq_band = band;
                            this.wheel_param(param, event, window, cx);
                        }
                    }
                }),
            );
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
                    .child(div().text_color(t.text_muted).child(self.band.name()))
                    .child(value(
                        self.band.freq(),
                        match self.band {
                            Band::LowCut => low_cut,
                            Band::HighCut => high_cut,
                            _ => |v| format::hertz(v as f32),
                        },
                    ))
                    .children(
                        self.band
                            .gain()
                            .map(|gain| value(gain, |v| format::decibels(v as f32))),
                    )
                    .children(
                        self.band
                            .width()
                            .map(|width| value(width, |v| format!("Q {v:.2}"))),
                    ),
            )
    }

    /// A row of the chain: on or off, the name (which opens its knobs), move and remove.
    fn effect(&self, t: &Theme, ws: &WorkspaceHandle, track: &Track, effect: &Effect) -> Div {
        let (track, id, on) = (track.id, effect.id, effect.enabled);
        let open = self.open == Some(id);
        let enabled = Param::Effect(track, id, EffectParam::Enabled);
        let hover = widgets::mix_over(t.control, t.text, 0.08);
        let key = |what: &str| SharedString::from(format!("channel-{what}-{}", id.get()));
        let button = |what: &str, icon, ink: Rgba, tip: &'static str| {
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
                    "Effect: click to show or hide its controls, double-click for its window; drag \
                 to move it in the chain",
                )
            } else {
                tr("Effect: click to show or hide its knobs; drag to move it in the chain")
            })
            .child(
                button(
                    "power",
                    Icon::Power,
                    if on { t.accent } else { t.text_disabled },
                    if on { tr("Turn off") } else { tr("Turn on") },
                )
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
                    .text_size(px(12.0))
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
                        crate::hosted::plugin_body(t, ws, key, device, self.plugins.get(&key))
                    }
                    _ => crate::effects::effect_body(t, ws, &self.project, track, effect, true),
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

fn add_effect(t: &Theme, ws: &WorkspaceHandle, open: bool, bounds: BoundsCell) -> Stateful<Div> {
    let hover = t.control;
    let ink = if open { t.accent } else { t.text_muted };
    div()
        .id("channel-add-effect")
        .relative()
        .child(crate::effect_picker::report_bounds(bounds))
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
        .child(tr("Add effect"))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(|this, event: &ClickEvent, window, cx| {
            let from = crate::effect_picker::AddButton::Channel;
            this.toggle_effect_picker(from, event.position(), window, cx);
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

/// A handle's radius, big enough for its tag.
const HANDLE_RADIUS: f32 = 6.5;

/// A grid label's text and its box (left, top, width, height) in pixels from the curve's
/// corner: 100 / 1k / 10k at the foot, right of their lines; +12 / 0 / −12 at the left edge,
/// over theirs.
fn grid_labels(width: f32, height: f32) -> Vec<(&'static str, [f32; 4])> {
    const TALL: f32 = 9.0;
    let wide = |text: &str| 4.5 * text.chars().count() as f32 + 2.0;
    let mut labels = Vec::new();
    for (hz, text) in [(100.0, "100"), (1_000.0, "1k"), (10_000.0, "10k")] {
        labels.push((
            text,
            [
                width * x_of(hz) + 2.0,
                height - TALL - 1.0,
                wide(text),
                TALL,
            ],
        ));
    }
    for (db, text) in [(12.0, "+12"), (0.0, "0"), (-12.0, "\u{2212}12")] {
        labels.push((
            text,
            [2.0, height * y_of(db) - TALL - 2.0, wide(text), TALL],
        ));
    }
    labels
}

/// Whether a label's box is clear of every point in `avoid` (pixels, each with the room it
/// needs around it).
fn clear_of(rect: [f32; 4], avoid: &[(f32, f32, f32)]) -> bool {
    let [left, top, width, height] = rect;
    avoid.iter().all(|&(x, y, room)| {
        x < left - room || x > left + width + room || y < top - room || y > top + height + room
    })
}

/// What labels keep away from: each band's handle and the curve's two ends, in pixels.
fn avoided(bounds: Bounds<Pixels>, eq: &EqSettings, ys: &[f32]) -> Vec<(f32, f32, f32)> {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let mut avoid: Vec<(f32, f32, f32)> = Band::ALL
        .iter()
        .map(|band| {
            let (x, y) = band.place(eq);
            (x * width, y * height, HANDLE_RADIUS + 1.0)
        })
        .collect();
    // The curve, a point every few pixels: a flat one along the 0 dB line under its label
    // leaves it, one crossing a label hides it.
    let last = ys.len().saturating_sub(1).max(1) as f32;
    for (column, y) in ys.iter().enumerate().step_by(3) {
        avoid.push((column as f32 / last * width, y * height, 1.0));
    }
    avoid
}

/// The grid's labels, small and muted, each left out where a handle or the curve's end
/// would be under it.
fn paint_labels(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    avoid: &[(f32, f32, f32)],
    ink: Rgba,
) {
    let font = gpui::font(theme::mono_font());
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    for (text, rect) in grid_labels(width, height) {
        if clear_of(rect, avoid) {
            widgets::paint_text(
                window,
                cx,
                text,
                &font,
                px(8.0),
                ink,
                point(
                    bounds.left() + px(rect[0]),
                    bounds.top() + px(rect[1] - 1.0),
                ),
                widgets::Align::Left,
            );
        }
    }
}

/// The EQ's response: a line with a faint fill to 0 dB. Returns its height at each
/// column (fractions of the curve's box).
fn paint_curve(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    eq: &EqSettings,
    rate: f32,
    ink: Rgba,
) -> Vec<f32> {
    let filters = justice_dsp::eq::filters(&justice_engine::effects::eq_settings(eq), rate);
    let ys = curve::sample(window, bounds, |x| {
        let hz = hz_at(x);
        y_of(filters.iter().map(|filter| filter.gain_db(rate, hz)).sum())
    });
    curve::fill_to(window, bounds, &ys, y_of(0.0), Rgba { a: 0.18, ..ink });
    curve::line(window, bounds, &ys, 2.0, ink);
    ys
}

/// A band's handle at `x`, `y` (fractions of the curve), whole at the curve's ends, with
/// its tag inside in the canvas colour.
fn paint_handle(
    window: &mut Window,
    cx: &mut App,
    bounds: Bounds<Pixels>,
    (x, y): (f32, f32),
    tag: &str,
    color: Rgba,
    edge: Rgba,
) {
    const RADIUS: f32 = HANDLE_RADIUS;
    let left = (f32::from(bounds.size.width) * x - RADIUS)
        .clamp(0.0, (f32::from(bounds.size.width) - 2.0 * RADIUS).max(0.0));
    let top = f32::from(bounds.size.height) * y - RADIUS;
    window.paint_quad(quad(
        Bounds::new(
            point(bounds.left() + px(left), bounds.top() + px(top)),
            size(px(2.0 * RADIUS), px(2.0 * RADIUS)),
        ),
        px(RADIUS),
        color,
        px(1.5),
        edge,
        gpui::BorderStyle::default(),
    ));
    widgets::paint_text(
        window,
        cx,
        tag,
        &gpui::font(theme::mono_font()),
        px(if tag.len() > 1 { 6.5 } else { 8.0 }),
        edge,
        point(
            bounds.left() + px(left + RADIUS),
            bounds.top() + px(top + RADIUS - if tag.len() > 1 { 4.5 } else { 5.5 }),
        ),
        widgets::Align::Center,
    );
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
            open: self.channel_open,
            plugins: self.hosted.views.clone(),
            adding: self.adding_from(crate::effect_picker::AddButton::Channel),
            button: self.effect_buttons.channel.clone(),
            curve: self.eq_curve.clone(),
            band: self.eq_band,
            meter: self.channel_meter.clone(),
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
            .child(tab(tr("Browser"), LeftTab::Browser))
            .child(tab(tr("Channel"), LeftTab::Channel))
    }

    /// The band whose handle is nearest a point on the curve, and where that handle is.
    fn band_at(
        &mut self,
        track: TrackId,
        effect: EffectId,
        position: Point<Pixels>,
    ) -> Option<(Band, (f32, f32))> {
        let project = self.devices_project();
        let bounds = self.eq_curve.0.get()?;
        let eq = eq_of(&project, track, effect)?;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let at = (
            f32::from(position.x - bounds.left()) / width,
            f32::from(position.y - bounds.top()) / height,
        );
        let band = nearest_band(eq, at, (width, height));
        Some((band, band.place(eq)))
    }

    /// A press on the curve takes the nearest band; a double-click sets it back to 0 dB, or
    /// a cut to off.
    fn press_eq(
        &mut self,
        track: TrackId,
        effect: EffectId,
        event: &MouseDownEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((band, at)) = self.band_at(track, effect, event.position) else {
            return;
        };
        self.eq_band = band;
        cx.notify();
        if event.click_count >= 2 {
            let reset = band.gain().unwrap_or(band.freq());
            self.reset_param(Param::Effect(track, effect, reset), cx);
            return;
        }
        self.drag = Some(Drag::EqBand(BandDrag {
            track,
            effect,
            band,
            at,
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
        let values: Vec<(Param, f64)> = std::iter::once((drag.band.freq(), hz_at(drag.at.0)))
            .chain(drag.band.gain().map(|gain| (gain, db_at(drag.at.1))))
            .map(|(param, value)| {
                let param = Param::Effect(drag.track, drag.effect, param);
                (param, f64::from(value))
            })
            .collect();
        let coalesce = if drag.committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        drag.committed |= self.set_params(&values, msg("Set EQ Band"), coalesce, cx);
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
    fn grid_labels_stay_clear_of_handles_and_the_curves_ends() {
        let labels = grid_labels(240.0, 112.0);
        let texts: Vec<&str> = labels.iter().map(|(text, _)| *text).collect();
        assert_eq!(texts, ["100", "1k", "10k", "+12", "0", "\u{2212}12"]);
        // All inside the curve.
        for (text, [left, top, width, height]) in &labels {
            assert!(*left >= 0.0 && *top >= 0.0, "{text}");
            assert!(left + width <= 240.0 && top + height <= 112.0, "{text}");
        }
        let zero = labels[4].1;
        // Nothing near: shown. The curve starting at 0 dB, on the label: hidden.
        assert!(clear_of(zero, &[(200.0, 10.0, 7.5)]));
        assert!(!clear_of(zero, &[(4.0, zero[1] + 4.0, 1.0)]));
        // A flat curve on the 0 dB line under the label leaves it.
        assert!(clear_of(zero, &[(4.0, 112.0 * y_of(0.0), 1.0)]));
        // A handle sitting on the "1k" label hides it.
        let k = labels[1].1;
        assert!(!clear_of(k, &[(k[0] + 3.0, k[1] + 4.0, 7.5)]));
    }

    #[test]
    fn each_band_has_a_tag_matching_its_name() {
        for band in Band::ALL {
            let tag = band.tag();
            let name = band.name();
            // "Bell 1" ends in 1; "Low shelf" starts with L; "Low cut" is L…C.
            assert!(
                name.ends_with(tag)
                    || name.starts_with(tag)
                    || tag.chars().all(|c| name
                        .split(' ')
                        .any(|word| word.to_uppercase().starts_with(c))),
                "{name} {tag}"
            );
        }
    }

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
        assert_eq!(nearest_band(&eq, (0.0, 0.0), size), Band::LowCut);
        assert_eq!(nearest_band(&eq, (1.0, 0.5), size), Band::HighCut);
        // Two bands at one frequency: the height tells them apart.
        eq.low_hz = 1_000.0;
        eq.low_gain_db = -12.0;
        eq.mid_gain_db = 12.0;
        assert_eq!(nearest_band(&eq, (x_of(1_000.0), 0.1), size), Band::Mid);
        assert_eq!(nearest_band(&eq, (x_of(1_000.0), 0.9), size), Band::Low);
    }
}
