//! An audio clip's takes in the arrangement: strips under the clip, one per recording, the
//! playing one lit. A click on a strip plays that take, for the section under the pointer, and
//! a drag for the stretch it covers;
//! the clip's menu deletes one, or all those not playing. Cutting the clip lets each piece
//! play another take.

use crate::{
    app::{Drag, Workspace},
    help::Help as _,
    menu::{MenuAction, MenuItem},
    region::WorkspaceHandle,
    rows::Rows,
    theme::{self, Theme},
    waveform::{WaveColors, Waveforms},
    widgets,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ContentMask, Context, Font, MouseButton, MouseMoveEvent,
    Pixels, Rgba, SharedString, TextRun, Window, div, fill, point, prelude::*, px,
};
use justice_core::{AudioClip, Clip, ClipId, Coalesce, Track, TrackId};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::{collections::BTreeSet, sync::Arc};

/// Height of a take's strip.
pub(crate) const STRIP: f32 = 26.0;

/// Tracks whose takes are folded away.
pub(crate) type FoldedTakes = Arc<BTreeSet<TrackId>>;

/// The most takes a clip of the track has; 0 when none has a choice.
fn most_takes(track: &Track) -> usize {
    track
        .clips
        .iter()
        .map(|clip| match clip {
            Clip::Audio(audio) => audio.takes.len(),
            Clip::Midi(_) => 0,
        })
        .max()
        .filter(|takes| *takes > 1)
        .unwrap_or(0)
}

/// The rows' tops, with room for the takes that show (none in the automation view, whose
/// lanes take the row).
pub(crate) fn tops(tracks: &[Arc<Track>], folded: &FoldedTakes, automation: bool) -> Arc<Vec<f32>> {
    Rows::tops(tracks.iter().map(|track| {
        if automation || folded.contains(&track.id) {
            0.0
        } else {
            most_takes(track) as f32 * STRIP
        }
    }))
}

/// The line under a track's name: what it plays, or, with takes, how many and the switch
/// that folds them.
pub(crate) fn sound_line(
    t: &Theme,
    ws: &WorkspaceHandle,
    track: &Track,
    sound: SharedString,
    folded: &FoldedTakes,
    automation: bool,
) -> AnyElement {
    let takes = most_takes(track);
    if takes == 0 || automation {
        return widgets::line(sound).into_any_element();
    }
    let id = track.id;
    let mark = if folded.contains(&id) {
        crate::icons::Icon::ChevronRight
    } else {
        crate::icons::Icon::ChevronDown
    };
    let hover = t.accent;
    div()
        .id(("track-takes", id.get()))
        .flex_1()
        .min_w(px(0.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .text_color(t.text)
        .hover(move |style| style.text_color(hover))
        .help(tr(
            "Takes: click to show or hide this track's recordings under its clips",
        ))
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(crate::icons::icon(mark, 11.0, t.text))
        .child(tr_plural!("{n} take", "{n} takes", takes))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            let folded = Arc::make_mut(&mut this.folded_takes);
            if !folded.remove(&id) {
                folded.insert(id);
            }
            this.scroll_tracks(0.0);
            cx.notify();
        }))
        .into_any_element()
}

/// What the bar says over the strips.
pub(crate) const HELP: &str = msg(
    "Take: click to play it here, between the nearest cuts; drag to play it over that stretch \
     only (Alt: off the grid); right-click to delete it",
);

/// How far the pointer may move and still be a click, pixels.
const CLICK_SLOP: f32 = 3.0;

/// A stretch of a take being chosen: which, from and to where in the song, ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TakePick {
    clip: ClipId,
    take: usize,
    from: u64,
    to: u64,
}

impl TakePick {
    /// Plays the take over the stretch, as far as the clip goes.
    fn apply(self, audio: &mut AudioClip) {
        let within = |tick: u64| {
            tick.saturating_sub(audio.start_tick)
                .min(audio.length_ticks)
        };
        let (from, to) = (within(self.from), within(self.to));
        audio.comp_range(from, to, self.take);
    }
}

/// Paints a clip's takes from `top` down, between `left` and `right`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
    window: &mut Window,
    cx: &mut App,
    t: &Theme,
    font: &Font,
    audio: &AudioClip,
    track: &Track,
    (left, right): (Pixels, Pixels),
    top: Pixels,
    waveforms: &Waveforms,
    frames_per_tick: f64,
    // Where the lanes begin: names stay in view of a clip that starts before.
    lanes_left: Pixels,
    pick: Option<&TakePick>,
) {
    let width = f32::from(right - left);
    if audio.takes.len() < 2 || width <= 1.0 {
        return;
    }
    // While a stretch is dragged out, as it will be.
    let picked = pick.filter(|pick| pick.clip == audio.id).map(|pick| {
        let mut audio = audio.clone();
        pick.apply(&mut audio);
        audio
    });
    let audio = picked.as_ref().unwrap_or(audio);
    let color = t.track_color(track);
    let ticks_per_px = audio.length_ticks as f64 / f64::from(width);
    let segments = crate::audio_editor::segments(audio);
    for (index, take) in audio.takes.iter().enumerate() {
        let y = top + px(index as f32 * STRIP - 3.0);
        let strip = Bounds::from_corners(point(left, y), point(right, y + px(STRIP - 2.0)));
        window.paint_quad(fill(strip, widgets::mix_over(t.canvas, color, 0.10)));
        // Lit where it plays.
        for &(from, to, _) in segments.iter().filter(|segment| segment.2 == index) {
            let at = |tick: u64| left + px((tick as f64 / ticks_per_px) as f32);
            window.paint_quad(fill(
                Bounds::from_corners(point(at(from), strip.top()), point(at(to), strip.bottom())),
                widgets::mix_over(t.canvas, color, 0.42),
            ));
        }
        if let Some(peaks) = waveforms.get(&take.source) {
            let frames_per_px = ticks_per_px * frames_per_tick / audio.take_stretch(take);
            // A take that begins later is silent before.
            let at = take.frame_at_start() as f64;
            let skip = ((-at).max(0.0) / frames_per_px) as f32;
            let wave =
                Bounds::from_corners(point(left + px(skip), strip.top()), strip.bottom_right());
            if wave.size.width > px(0.0) {
                window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                    crate::waveform::paint(
                        window,
                        wave,
                        peaks,
                        at.max(0.0),
                        frames_per_px,
                        WaveColors::on(color),
                    );
                });
            }
        }
        // Dimmed where it does not.
        let shade = Rgba { a: 0.5, ..t.canvas };
        for &(from, to, playing) in &segments {
            if playing != index {
                let at = |tick: u64| left + px((tick as f64 / ticks_per_px) as f32);
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(at(from), strip.top()),
                        point(at(to), strip.bottom()),
                    ),
                    shade,
                ));
            }
        }
        // Its name on a tag over the waveform: in the track's colour while it plays.
        if width > 70.0 {
            let plays = audio.plays_take(index);
            let back = if plays { color } else { t.elevated };
            let ink = if plays {
                theme::readable_on(back, t.text, t.canvas)
            } else {
                t.text
            };
            let run = TextRun {
                len: take.name.len(),
                font: font.clone(),
                color: ink.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let size = px(10.0);
            let line =
                window
                    .text_system()
                    .shape_line(take.name.clone().into(), size, &[run], None);
            let tag = Bounds::new(
                point(strip.left().max(lanes_left), strip.top()),
                gpui::size(line.width + px(10.0), px(14.0)),
            );
            window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                window.paint_quad(fill(tag, back));
                line.paint(
                    point(tag.left() + px(5.0), tag.top()),
                    tag.size.height,
                    window,
                    cx,
                )
                .ok();
            });
        }
    }
}

impl Workspace {
    /// The clip and take whose strip is at `x`, `y` in the lanes, on track `lane`.
    pub(crate) fn take_under(&self, lane: usize, x: f32, y: f32) -> Option<(ClipId, usize)> {
        let rows = self.rows();
        let into = y - rows.top(lane) - f32::from(theme::TRACK_ROW_HEIGHT) + 3.0;
        if lane >= rows.tracks
            || into < 0.0
            || rows.row_height(lane) <= f32::from(theme::TRACK_ROW_HEIGHT)
        {
            return None;
        }
        let tick = self.timeline.x_to_tick(x).max(0.0) as u64;
        match justice_core::arrange::clip_at(&self.project.tracks, lane, tick)? {
            Clip::Audio(audio) if audio.takes.len() > 1 => {
                let take = (into / STRIP) as usize;
                (take < audio.takes.len()).then_some((audio.id, take))
            }
            _ => None,
        }
    }

    /// A press on a take's strip selects its clip and begins choosing that take: a click
    /// for the section under the pointer, a drag for the stretch it covers. False when there
    /// is no strip there.
    pub(crate) fn press_take(
        &mut self,
        lane: usize,
        x: f32,
        y: f32,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some((clip, take)) = self.take_under(lane, x, y) else {
            return false;
        };
        let anchor = self.tick_at(x, free);
        self.drag = Some(Drag::Take {
            clip,
            take,
            press_x: x,
            press: self.timeline.x_to_tick(x).max(0.0),
            anchor,
            to: anchor,
            moved: false,
        });
        self.select_track(lane, cx);
        self.clips.selection = Arc::new(BTreeSet::from([clip]));
        self.clips.focused = true;
        cx.notify();
        true
    }

    /// Follows the pointer along the strip pressed.
    pub(crate) fn drag_take(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        let now = self.tick_at(x, event.modifiers.alt);
        if let Some(Drag::Take {
            press_x, to, moved, ..
        }) = &mut self.drag
        {
            *moved |= (x - *press_x).abs() > CLICK_SLOP;
            *to = now;
            cx.notify();
        }
    }

    /// The stretch being dragged out, for the strips to show.
    pub(crate) fn take_pick(&self) -> Option<TakePick> {
        match self.drag? {
            Drag::Take {
                clip,
                take,
                anchor,
                to,
                moved: true,
                ..
            } => Some(TakePick {
                clip,
                take,
                from: anchor.min(to) as u64,
                to: anchor.max(to) as u64,
            }),
            _ => None,
        }
    }

    /// Lets go of a strip: the take plays there, one undo step.
    pub(crate) fn choose_dragged_take(&mut self, drag: &Drag, cx: &mut Context<'_, Self>) {
        let Drag::Take {
            clip,
            take,
            press,
            anchor,
            to,
            moved,
            ..
        } = *drag
        else {
            return;
        };
        self.edit_audio_clip(clip, msg("Pick Take"), Coalesce::No, cx, |audio| {
            if moved {
                let pick = TakePick {
                    clip,
                    take,
                    from: anchor.min(to) as u64,
                    to: anchor.max(to) as u64,
                };
                pick.apply(audio);
            } else {
                audio.play_take_at((press as u64).saturating_sub(audio.start_tick), take);
            }
        });
    }

    /// The clip menu's lines for takes: the one right-clicked, and those not playing.
    pub(crate) fn take_items(&self, id: ClipId) -> Vec<MenuItem> {
        let selected = |clip: &Clip| clip.id() == id || self.clips.selection.contains(&clip.id());
        let clips = || {
            let clips = self.project.tracks.iter().flat_map(|track| &track.clips);
            clips.filter_map(|clip| match clip {
                Clip::Audio(audio) if selected(clip) && audio.takes.len() > 1 => Some(audio),
                _ => None,
            })
        };
        let idle: usize = clips()
            .map(|audio| {
                (0..audio.takes.len())
                    .filter(|n| !audio.plays_take(*n))
                    .count()
            })
            .sum();
        if clips().next().is_none() {
            return Vec::new();
        }
        let item =
            |label: String, hint: Option<SharedString>, separated, enabled, action| MenuItem {
                label: label.into(),
                hint,
                checked: false,
                separated,
                enabled,
                command: true,
                action,
            };
        let mut items = Vec::new();
        let picked = self.clips.menu_take.and_then(|take| {
            let audio = clips().find(|audio| audio.id == id)?;
            Some((take, audio.takes.get(take)?.name.clone()))
        });
        if let Some((take, name)) = &picked {
            let action = MenuAction::DeleteTake(id, *take);
            items.push(item(
                tr_format!("Delete “{name}”", name = name),
                None,
                false,
                true,
                action,
            ));
        }
        items.push(item(
            tr("Delete takes not playing").to_owned(),
            Some(format!("{idle} {}", if idle == 1 { "take" } else { "takes" }).into()),
            picked.is_none(),
            idle > 0,
            MenuAction::KeepPlayingTakes,
        ));
        items
    }

    /// Removes the takes the selected clips do not play, as one undo step. The recordings
    /// stay on disk.
    pub(crate) fn keep_playing_takes(&mut self, cx: &mut Context<'_, Self>) {
        let mut after = self.project.tracks.clone();
        let mut removed = 0;
        for track in &mut after {
            let chosen = |clip: &Clip| self.clips.selection.contains(&clip.id());
            if !track.clips.iter().any(chosen) {
                continue;
            }
            for clip in &mut Arc::make_mut(track).clips {
                if chosen(clip)
                    && let Clip::Audio(audio) = clip
                    && audio.takes.len() > 1
                {
                    removed += audio.keep_playing_takes();
                    audio.settle_single_take();
                }
            }
        }
        if removed > 0 && self.set_tracks(after, msg("Delete Takes"), Coalesce::No, cx) {
            self.notify_user(
                tr_plural!(
                    "Deleted {n} take not playing. Ctrl+Z brings it back.",
                    "Deleted {n} takes not playing. Ctrl+Z brings them back.",
                    removed
                ),
                cx,
            );
            self.scroll_tracks(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::AudioTake;

    #[test]
    fn a_drag_plays_the_take_over_that_stretch_only() {
        let mut clip = AudioClip::new(ClipId::new(1), "Voice", 1_000, 960, "a.wav");
        clip.add_take(AudioTake::at("Take 2", "b.wav", 0), None);
        let pick = |from, to| TakePick {
            clip: clip.id,
            take: 0,
            from,
            to,
        };
        let plays = |audio: &AudioClip| -> Vec<(u64, u32)> {
            let comp = audio.comp.iter();
            comp.map(|segment| (segment.from_tick, segment.take))
                .collect()
        };
        let mut inside = clip.clone();
        pick(1_240, 1_480).apply(&mut inside);
        assert_eq!(plays(&inside), [(0, 1), (240, 0), (480, 1)]);
        // Past the clip's ends: as far as it goes.
        let mut past = clip.clone();
        pick(500, 1_480).apply(&mut past);
        assert_eq!(plays(&past), [(0, 0), (480, 1)]);
        // Nowhere on the clip, or no length: nothing changes.
        let mut same = clip.clone();
        pick(100, 900).apply(&mut same);
        pick(1_240, 1_240).apply(&mut same);
        assert_eq!(same, clip);
    }
}
