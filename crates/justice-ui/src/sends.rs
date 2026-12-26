//! Sends and return tracks in the window: a knob per return on each mixer strip and in the
//! selected track's device panel, a click on the return's letter for before or after the
//! fader, and adding a return track. The sound side is `justice_engine`'s `sends`.

use crate::app::Workspace;
use crate::help::Help as _;
use crate::region::WorkspaceHandle;
use crate::theme::{self, Theme};
use gpui::{
    ClickEvent, Context, Div, FontWeight, MouseButton, ScrollWheelEvent, SharedString, Window,
    canvas, div, prelude::*, px,
};
use justice_core::{
    Coalesce, Param, Project, SEND_OFF_DB, Track, TrackId, TrackKind, TrackSend, arrange,
};
use justice_i18n::{msg, tr, tr_format, tr_plural};

/// Returns are lettered in project order, as on a console.
const LETTERS: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z",
];

/// The project's return tracks, with their letters.
pub(crate) fn returns(project: &Project) -> impl Iterator<Item = (&'static str, &Track)> {
    project
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Bus)
        .zip(LETTERS.iter().copied().chain(std::iter::repeat("…")))
        .map(|(track, letter)| (letter, track.as_ref()))
}

/// The letter of return `id`, if it is one.
pub(crate) fn letter(project: &Project, id: TrackId) -> Option<&'static str> {
    returns(project)
        .find(|(_, track)| track.id == id)
        .map(|(letter, _)| letter)
}

/// A return track, with a fully wet Reverb when `reverb` gives its id: on a return the
/// dry sound already comes from the tracks that send to it.
fn new_return(id: TrackId, name: String, reverb: Option<justice_core::EffectId>) -> Track {
    let mut track = Track::new(id, name, TrackKind::Bus);
    if let Some(effect) = reverb {
        let mut kind = crate::effects::EffectType::Reverb.kind();
        if let justice_core::EffectKind::Reverb(settings) = &mut kind {
            settings.mix = 1.0;
        }
        track.effects.push(justice_core::Effect::new(effect, kind));
    }
    track
}

impl Workspace {
    /// Adds a return track after the others, selected: effects go on it, and tracks send to it.
    /// The song's first return comes with a Reverb, so a send does something at once.
    pub(crate) fn add_return_track(&mut self, cx: &mut Context<'_, Self>) {
        let index = self.project.tracks.len();
        let name = self.free_track_name("Return");
        let first = !self
            .project
            .tracks
            .iter()
            .any(|track| track.kind == TrackKind::Bus);
        let id = TrackId::new(self.alloc_id());
        let reverb = first.then(|| justice_core::EffectId::new(self.alloc_id()));
        let track = new_return(id, name.clone(), reverb);
        let after = arrange::insert_track(&self.project.tracks, index, track);
        if self.set_tracks(after, msg("Add Return Track"), Coalesce::No, cx) {
            self.select_track(index, cx);
            if first {
                self.notify_user(
                    tr_format!("Added {name}, with a Reverb: send to it", name = name),
                    cx,
                );
            }
        }
    }

    /// Switches track `track`'s send to `to` between before and after the fader (adding it,
    /// off, if there is none).
    pub(crate) fn toggle_send_pre_fader(
        &mut self,
        track: TrackId,
        to: TrackId,
        cx: &mut Context<'_, Self>,
    ) {
        let mut after = self.project.tracks.clone();
        let Some(slot) = after.iter_mut().find(|slot| slot.id == track) else {
            return;
        };
        let track = std::sync::Arc::make_mut(slot);
        match track.sends.iter_mut().find(|send| send.to == to) {
            Some(send) => send.pre_fader = !send.pre_fader,
            None => track.sends.push(TrackSend {
                to,
                level_db: SEND_OFF_DB,
                pre_fader: true,
            }),
        }
        self.set_tracks(after, msg("Toggle Send Pre-Fader"), Coalesce::No, cx);
    }
}

/// A send's level as its number shows it.
fn send_text(level: f64) -> String {
    if level as f32 <= SEND_OFF_DB {
        "off".into()
    } else {
        crate::format::decibels(level as f32)
    }
}

/// How a send's knob and label are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendPlace {
    /// In the device panel: the label under the knob, with the return's name.
    Named,
    /// Alone on a strip: the knob in the middle, as the pan knob and the fader, the label
    /// hanging beside it.
    Middle,
    /// One of several on a strip: the knob at that side, its label towards the middle.
    Left,
    Right,
}

/// How far each send on a strip is below the one before it, on the other side: less than a
/// knob's height, as in Ableton, so several take little of the fader's room.
const SEND_STEP: f32 = 16.0;

/// Height of a strip's `count` sends.
fn sends_height(count: usize) -> f32 {
    crate::widgets::PAN_KNOB_SIZE + count.saturating_sub(1) as f32 * SEND_STEP
}

/// A send's help: "Send to Reverb, before the fader: …", the tooltip up to the colon.
fn send_text_of(to: &str, pre: bool, then: &str) -> String {
    if pre {
        tr_format!(
            "Send to {to}, before the fader: the fader does not change it {then}",
            to = to,
            then = then
        )
    } else {
        tr_format!(
            "Send to {to}, after the fader: it follows the fader {then}",
            to = to,
            then = then
        )
    }
}

/// One send: the knob over the return's letter, which says "pre" when before the fader and
/// switches it on a click.
fn send_control(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
    letter: &'static str,
    to: &Track,
    place: SendPlace,
) -> Div {
    let name = place == SendPlace::Named;
    let middle = place == SendPlace::Middle;
    let pre = track.send_to(to.id).is_some_and(|send| send.pre_fader);
    let level = track.send_level(to.id);
    let (from, bus) = (track.id, to.id);
    // On a strip one short line: the letter and the level in whole dB (amber when
    // before the fader, like the arc).
    let label: SharedString = match (name, pre) {
        (true, true) => format!("{letter} {} · {}", to.name, tr("pre")).into(),
        (true, false) => format!("{letter} {}", to.name).into(),
        (false, _) if level <= SEND_OFF_DB => format!("{letter} {}", tr("off")).into(),
        (false, _) => format!("{letter} {:.0}", level).into(),
    };
    let hover = t.control;
    // On a strip the label sits beside the knob: one short row, so the fader keeps its room.
    div()
        .flex()
        .when(place == SendPlace::Right, |control| {
            control.flex_row_reverse()
        })
        .when(middle, |control| {
            control.relative().w_full().justify_center()
        })
        .when(name, |control| control.flex_col())
        .items_center()
        .gap(px(1.0))
        .child(crate::controls::send_knob(
            t,
            ws,
            project,
            Param::Send(track.id, to.id),
            pre,
        ))
        .when(name, |control| {
            control.child(
                div()
                    .text_size(crate::theme::FONT_SMALL)
                    .font_family(theme::mono_font())
                    .text_color(if level <= SEND_OFF_DB {
                        t.text_disabled
                    } else {
                        t.text
                    })
                    // Typed with a double-click, dragged like the knob.
                    .child(crate::controls::value_text(
                        ws,
                        project,
                        Param::Send(track.id, to.id),
                        send_text,
                    )),
            )
        })
        .child(
            div()
                .id(SharedString::from(format!(
                    "send-pre-{}-{}",
                    from.get(),
                    bus.get()
                )))
                .when(middle, |label| {
                    label
                        .absolute()
                        .left(gpui::relative(0.5))
                        .ml(px(crate::widgets::PAN_KNOB_SIZE / 2.0))
                })
                .px(px(3.0))
                .rounded(theme::RADIUS_SMALL)
                .max_w(px(if name { 96.0 } else { 36.0 }))
                .truncate()
                .text_size(crate::theme::FONT_SMALL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(if pre { t.meter_warn } else { t.text_muted })
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(label)
                .hint(
                    send_text_of(
                        &to.name,
                        pre,
                        tr("[Click] before or after the fader [Turn the knob] how much"),
                    ),
                    None,
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_send_pre_fader(from, bus, cx);
                })),
        )
}

/// How far the mixer's sends are scrolled when a strip is too short for them. One position
/// for all strips, so a row is the same return on each.
#[derive(Clone, Default)]
pub(crate) struct SendsScroll {
    offset: f32,
    /// The height the strips gave their sends at the last layout, shared with it; 0 before.
    view: std::rc::Rc<std::cell::Cell<f32>>,
    /// The same by track: each strip is drawn on its own, and has to notice for itself that
    /// its height changed.
    heights: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<justice_core::TrackId, f32>>>,
}

impl PartialEq for SendsScroll {
    fn eq(&self, other: &Self) -> bool {
        self.offset == other.offset
    }
}

/// The scroll position nearest to `offset` that `count` sends allow in `view` pixels.
fn scrolled(offset: f32, count: usize, view: f32) -> f32 {
    offset.clamp(0.0, (sends_height(count) - view).max(0.0))
}

/// Which of `count` sends show whole in `view` px scrolled by `offset`: one only partly in
/// view is left out (a cut knob reads as a fault). Returns (shown, hidden above, hidden
/// below); before the first layout (`view` 0) all show.
fn whole_sends(count: usize, view: f32, offset: f32) -> (Vec<usize>, usize, usize) {
    if view <= 0.0 {
        return ((0..count).collect(), 0, 0);
    }
    let knob = crate::widgets::PAN_KNOB_SIZE;
    let (mut shown, mut above, mut below) = (Vec::new(), 0, 0);
    for index in 0..count {
        let top = index as f32 * SEND_STEP - offset;
        if top < -0.5 {
            above += 1;
        } else if top + knob > view + 0.5 {
            below += 1;
        } else {
            shown.push(index);
        }
    }
    (shown, above, below)
}

impl Workspace {
    /// A click on a strip's "more sends" mark: one send further down (`by` 1) or up.
    fn step_sends(&mut self, by: f32, cx: &mut Context<'_, Self>) {
        let count = returns(&self.project).count();
        let view = self.sends_scroll.view.get();
        let to = scrolled(self.sends_scroll.offset + by * SEND_STEP, count, view);
        if to != self.sends_scroll.offset {
            self.sends_scroll.offset = to;
            cx.notify();
        }
    }

    /// The wheel over a strip's sends, between the knobs: scrolls them when they do not fit.
    fn scroll_sends(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let count = returns(&self.project).count();
        let view = self.sends_scroll.view.get();
        let delta = f32::from(event.delta.pixel_delta(window.line_height()).y);
        if delta == 0.0 || sends_height(count) <= view {
            return;
        }
        // Not the strips sideways as well.
        cx.stop_propagation();
        let from = scrolled(self.sends_scroll.offset, count, view);
        let to = scrolled(from - delta, count, view);
        if to != self.sends_scroll.offset {
            self.sends_scroll.offset = to;
            cx.notify();
        }
    }
}

/// A mixer strip's sends, one small knob per return (their empty room on a return); none
/// without returns. Several alternate left and right, each a little lower. When the strip is
/// too short for them all they scroll, so the fader keeps its room.
pub(crate) fn strip_sends(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
    scroll: &SendsScroll,
) -> Option<Div> {
    // A return has no sends, but keeps their room: its fader lines up with the others.
    let hidden = track.kind == TrackKind::Bus;
    let count = returns(project).count();
    if count == 0 {
        return None;
    }
    let height = sends_height(count);
    let view = scroll.view.clone();
    let heights = scroll.heights.clone();
    let drawn = heights.borrow().get(&track.id).copied().unwrap_or(0.0);
    let offset = scrolled(scroll.offset, count, drawn);
    let (whole, above, below) = whole_sends(count, drawn, offset);
    let (id, wanted) = (track.id, scroll.offset);
    let controls = returns(project)
        .enumerate()
        .filter(|(index, _)| whole.contains(index))
        .map(|(index, (letter, to))| {
            let place = match (count, index % 2) {
                (1, _) => SendPlace::Middle,
                (_, 0) => SendPlace::Left,
                _ => SendPlace::Right,
            };
            let control = send_control(t, ws, project, track, letter, to, place);
            div()
                .absolute()
                .top(px(index as f32 * SEND_STEP - offset))
                .map(|spot| match place {
                    SendPlace::Left => spot.left(px(6.0)),
                    SendPlace::Right => spot.right(px(6.0)),
                    SendPlace::Middle | SendPlace::Named => spot.left_0().right_0(),
                })
                .child(control)
        });
    let mut sends = div()
        .relative()
        .w_full()
        .h(px(height))
        .min_h(px(crate::widgets::PAN_KNOB_SIZE))
        .overflow_hidden()
        .when(hidden, Styled::invisible)
        .on_scroll_wheel(ws.listener(Workspace::scroll_sends))
        .child(
            canvas(
                move |bounds, window, _| {
                    let height = f32::from(bounds.size.height);
                    view.set(height);
                    heights.borrow_mut().insert(id, height);
                    // Taller or shorter than thought: other sends may fit.
                    let now = scrolled(wanted, count, height);
                    if !hidden
                        && (now != offset
                            || whole_sends(count, height, now) != whole_sends(count, drawn, offset))
                    {
                        window.request_animation_frame();
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .children(controls)
        // Sends out of view: a mark says how many, and a click brings the next one in.
        .when(!hidden && below > 0, |sends| {
            sends.child(more_mark(t, ws, track.id, false, below))
        })
        .when(!hidden && above > 0, |sends| {
            sends.child(more_mark(t, ws, track.id, true, above))
        });
    // They give way before the fader does.
    sends.style().flex_shrink = Some(crate::dock::GIVES_WAY);
    Some(sends)
}

/// "▾ 2" at the foot of a strip's sends (or "▴ 1" at their head): sends out of view.
fn more_mark(
    t: &Theme,
    ws: &WorkspaceHandle,
    track: justice_core::TrackId,
    up: bool,
    count: usize,
) -> gpui::Stateful<Div> {
    let hover = t.control;
    div()
        .id(SharedString::from(format!(
            "sends-more-{}-{}",
            track.get(),
            if up { "up" } else { "down" }
        )))
        .absolute()
        .left(gpui::relative(0.5))
        .ml(px(-12.0))
        .w(px(24.0))
        .map(|mark| if up { mark.top_0() } else { mark.bottom_0() })
        .h(px(11.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(t.panel)
        .text_size(crate::theme::FONT_SMALL)
        .text_center()
        .text_color(t.text_muted)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(format!("{} {count}", if up { "▴" } else { "▾" }))
        .hint(
            if up {
                tr_plural!(
                    "{n} more send above: click, or scroll between the knobs",
                    "{n} more sends above: click, or scroll between the knobs",
                    count
                )
            } else {
                tr_plural!(
                    "{n} more send below: click, or scroll between the knobs",
                    "{n} more sends below: click, or scroll between the knobs",
                    count
                )
            },
            None,
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.step_sends(if up { -1.0 } else { 1.0 }, cx);
        }))
}

/// A knob for each return the track can send to, with the return's name. A return has none.
pub(crate) fn named_sends(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
) -> Vec<Div> {
    if track.kind == TrackKind::Bus {
        return Vec::new();
    }
    returns(project)
        .map(|(letter, to)| send_control(t, ws, project, track, letter, to, SendPlace::Named))
        .collect()
}

/// The selected track's sends in the Channel panel: a row each, the knob, the return's
/// letter and name at the panel's text size, the level, and where it is taken.
pub(crate) fn channel_sends(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
) -> Vec<Div> {
    if track.kind == TrackKind::Bus {
        return Vec::new();
    }
    returns(project)
        .map(|(letter, to)| send_row(t, ws, project, track, letter, to))
        .collect()
}

fn send_row(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
    letter: &'static str,
    to: &Track,
) -> Div {
    let pre = track.send_to(to.id).is_some_and(|send| send.pre_fader);
    let level = track.send_level(to.id);
    let param = Param::Send(track.id, to.id);
    let (from, bus) = (track.id, to.id);
    let hover = t.control;
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(28.0))
        .child(crate::controls::send_knob(t, ws, project, param, pre))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text)
                .child(format!("{letter} · {}", to.name)),
        )
        .child(
            div()
                .flex_none()
                .w(px(54.0))
                .text_size(crate::theme::FONT_TEXT)
                .font_family(theme::mono_font())
                .text_color(if level <= SEND_OFF_DB {
                    t.text_disabled
                } else {
                    t.text
                })
                .child(crate::controls::value_text(ws, project, param, send_text)),
        )
        .child(
            div()
                .id(SharedString::from(format!(
                    "channel-send-pre-{}-{}",
                    from.get(),
                    bus.get()
                )))
                .flex_none()
                .px(px(4.0))
                .rounded(theme::RADIUS_SMALL)
                .text_size(crate::theme::FONT_SMALL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(if pre { t.meter_warn } else { t.text_muted })
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(if pre { tr("pre") } else { tr("post") })
                .hint(
                    send_text_of(&to.name, pre, tr("[Click] before or after the fader")),
                    None,
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_send_pre_fader(from, bus, cx);
                })),
        )
}

/// The selected track's sends in its device panel: a knob per return, named.
pub(crate) fn sends_card(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
) -> Option<Div> {
    if track.kind == TrackKind::Bus {
        return None;
    }
    let controls = named_sends(t, ws, project, track);
    if controls.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(theme::RADIUS)
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .child(
                div()
                    .text_size(crate::theme::FONT_SMALL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_muted)
                    .child(tr("SENDS")),
            )
            // In the middle of what a tall dock leaves, as on the device cards.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .justify_center()
                    .child(div().flex().flex_wrap().gap(px(10.0)).children(controls)),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_sends_show_and_the_rest_are_counted() {
        // Five in 65 px: the knobs at 0, 16 and 32 fit whole (32 + 22 = 54); 48 and 64
        // would be cut, so they are left out and counted below.
        assert_eq!(whole_sends(5, 65.0, 0.0), (vec![0, 1, 2], 0, 2));
        // Scrolled by two: the first two are above.
        assert_eq!(whole_sends(5, 65.0, 32.0), (vec![2, 3, 4], 2, 0));
        // Not laid out yet: all show.
        assert_eq!(whole_sends(5, 0.0, 0.0).0.len(), 5);
    }

    #[test]
    fn the_first_return_has_a_wet_reverb_and_later_ones_nothing() {
        let first = new_return(
            TrackId::new(1),
            "Return 1".into(),
            Some(justice_core::EffectId::new(2)),
        );
        assert_eq!(first.kind, TrackKind::Bus);
        match &first.effects[..] {
            [effect] => match &effect.kind {
                justice_core::EffectKind::Reverb(reverb) => assert_eq!(reverb.mix, 1.0),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
        assert!(
            new_return(TrackId::new(3), "Return 2".into(), None)
                .effects
                .is_empty()
        );
    }

    #[test]
    fn sends_scroll_to_the_last_and_no_further() {
        let knob = crate::widgets::PAN_KNOB_SIZE;
        // Six in a room for about four: the end shows the last knob whole.
        let end = scrolled(1_000.0, 6, 65.0);
        assert_eq!(end, sends_height(6) - 65.0);
        assert_eq!(5.0 * SEND_STEP - end + knob, 65.0);
        assert_eq!(scrolled(-20.0, 6, 65.0), 0.0);
        // They all fit: nothing to scroll.
        assert_eq!(scrolled(30.0, 2, 65.0), 0.0);
    }

    #[test]
    fn several_sends_take_less_room_than_a_row_each() {
        let knob = crate::widgets::PAN_KNOB_SIZE;
        assert_eq!(sends_height(1), knob);
        assert_eq!(sends_height(2), knob + SEND_STEP);
        assert!(sends_height(5) < 5.0 * knob);
        // Knobs on the same side, two steps apart, never touch.
        assert!(2.0 * SEND_STEP > knob);
    }
}
