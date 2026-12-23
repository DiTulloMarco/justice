//! Sends and return tracks in the window: a knob per return on each mixer strip and in the
//! selected track's device panel, a click on the return's letter for before or after the
//! fader, and adding a return track. The sound side is `justice_engine`'s `sends`.

use crate::app::Workspace;
use crate::region::WorkspaceHandle;
use crate::theme::{self, Theme};
use gpui::{ClickEvent, Context, Div, FontWeight, MouseButton, SharedString, div, prelude::*, px};
use justice_core::{
    Coalesce, Param, Project, SEND_OFF_DB, Track, TrackId, TrackKind, TrackSend, arrange,
};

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

impl Workspace {
    /// Adds a return track after the others, selected: effects go on it, and tracks send to it.
    pub(crate) fn add_return_track(&mut self, cx: &mut Context<'_, Self>) {
        let index = self.project.tracks.len();
        let name = self.free_track_name("Return");
        let track = Track::new(TrackId::new(self.alloc_id()), name, TrackKind::Bus);
        let after = arrange::insert_track(&self.project.tracks, index, track);
        if self.set_tracks(after, "Add Return Track", Coalesce::No, cx) {
            self.select_track(index, cx);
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
        self.set_tracks(after, "Toggle Send Pre-Fader", Coalesce::No, cx);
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

/// One send: the knob over the return's letter, which says "pre" when before the fader and
/// switches it on a click.
fn send_control(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
    letter: &'static str,
    to: &Track,
    name: bool,
) -> Div {
    let pre = track.send_to(to.id).is_some_and(|send| send.pre_fader);
    let level = track.send_level(to.id);
    let (from, bus) = (track.id, to.id);
    // On a strip one short line: the letter and the level in whole dB (amber when
    // before the fader, like the arc).
    let label: SharedString = match (name, pre) {
        (true, true) => format!("{letter} {} · pre", to.name).into(),
        (true, false) => format!("{letter} {}", to.name).into(),
        (false, _) if level <= SEND_OFF_DB => format!("{letter} off").into(),
        (false, _) => format!("{letter} {:.0}", level).into(),
    };
    let hover = t.control;
    // On a strip the label sits beside the knob: one short row, so the fader keeps its room.
    div()
        .flex()
        // The knob in the middle of the strip, as the pan knob and the fader; the label hangs
        // beside it.
        .when(!name, |control| {
            control.relative().w_full().justify_center()
        })
        .when(name, |control| control.flex_col())
        .items_center()
        .gap(px(if name { 1.0 } else { 3.0 }))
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
                    .text_size(px(9.0))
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
                .when(!name, |label| {
                    label
                        .absolute()
                        .left(gpui::relative(0.5))
                        .ml(px(crate::widgets::PAN_KNOB_SIZE / 2.0))
                })
                .px(px(3.0))
                .rounded(theme::RADIUS_SMALL)
                .max_w(px(if name { 96.0 } else { 36.0 }))
                .truncate()
                .text_size(px(9.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if pre { t.meter_warn } else { t.text_muted })
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(label)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_send_pre_fader(from, bus, cx);
                })),
        )
}

/// A mixer strip's sends, one small knob per return (their empty room on a return); none
/// without returns.
pub(crate) fn strip_sends(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
) -> Option<Div> {
    // A return has no sends, but keeps their room: its fader lines up with the others.
    let hidden = track.kind == TrackKind::Bus;
    let controls: Vec<Div> = returns(project)
        .map(|(letter, to)| send_control(t, ws, project, track, letter, to, false))
        .collect();
    (!controls.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .justify_center()
            .gap(px(4.0))
            .w_full()
            .px(px(4.0))
            .when(hidden, Styled::invisible)
            .children(controls)
    })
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
    let controls: Vec<Div> = returns(project)
        .map(|(letter, to)| send_control(t, ws, project, track, letter, to, true))
        .collect();
    if controls.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(theme::RADIUS)
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .child(
                div()
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_muted)
                    .child("SENDS"),
            )
            .child(div().flex().flex_wrap().gap(px(10.0)).children(controls)),
    )
}
