//! An audio clip's takes in the arrangement: strips under the clip, one per recording, the
//! playing one lit. A click on a strip plays that take, for the section under the pointer;
//! the clip's menu deletes one, or all those not playing. Cutting the clip lets each piece
//! play another take.

use crate::{
    app::Workspace,
    help::Help as _,
    menu::{MenuAction, MenuItem},
    region::WorkspaceHandle,
    rows::Rows,
    theme::{self, Theme},
    waveform::{WaveColors, Waveforms},
    widgets,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ContentMask, Context, Font, MouseButton, Pixels, Rgba,
    SharedString, Window, div, fill, point, prelude::*, px,
};
use justice_core::{AudioClip, Clip, ClipId, Coalesce, Track, TrackId};
use std::{collections::BTreeSet, sync::Arc};

/// Height of a take's strip.
const STRIP: f32 = 26.0;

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
        .help("Takes: click to show or hide this track's recordings under its clips")
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(crate::icons::icon(mark, 11.0, t.text))
        .child(format!("{takes} takes"))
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
) {
    let width = f32::from(right - left);
    if audio.takes.len() < 2 || width <= 1.0 {
        return;
    }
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
        if width > 70.0 {
            let ink = if audio.plays_take(index) {
                t.text
            } else {
                t.text_muted
            };
            window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                widgets::paint_text(
                    window,
                    cx,
                    &take.name,
                    font,
                    px(10.0),
                    ink,
                    point(strip.left() + px(5.0), strip.top() + px(1.0)),
                    widgets::Align::Left,
                );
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

    /// A press on a take's strip plays that take for the section under the pointer, and
    /// selects its clip. False when there is no strip there.
    pub(crate) fn press_take(
        &mut self,
        lane: usize,
        x: f32,
        y: f32,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some((id, take)) = self.take_under(lane, x, y) else {
            return false;
        };
        let tick = self.timeline.x_to_tick(x).max(0.0) as u64;
        self.edit_audio_clip(id, "Pick Take", Coalesce::No, cx, |audio| {
            audio.play_take_at(tick.saturating_sub(audio.start_tick), take);
        });
        self.select_track(lane, cx);
        self.clips.selection = Arc::new(BTreeSet::from([id]));
        self.clips.focused = true;
        cx.notify();
        true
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
            items.push(item(format!("Delete “{name}”"), None, false, true, action));
        }
        items.push(item(
            "Delete takes not playing".to_owned(),
            Some(idle.to_string().into()),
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
        if removed > 0 && self.set_tracks(after, "Delete Takes", Coalesce::No, cx) {
            let takes = if removed == 1 { "take" } else { "takes" };
            self.notify_user(
                format!("Deleted {removed} {takes} not playing. Ctrl+Z brings them back."),
                cx,
            );
            self.scroll_tracks(0.0);
        }
    }
}
