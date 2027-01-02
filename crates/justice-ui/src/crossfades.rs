//! Crossfades on the arrangement (editing_tools.png part 5): where an audio clip crosses from
//! the one that ends at its start, both waveforms and the two curves are drawn over the
//! crossfade; its edges are dragged (the right one changes its length, the left one moves the
//! boundary between the clips, the right edge staying), and a right-click chooses its curve.

use crate::{app::Workspace, theme::Theme, timeline::Timeline};
use gpui::{Bounds, ContentMask, Context, Pixels, Rgba, Window, fill, point, px, size};
use justice_core::{AudioClip, Clip, ClipId, Coalesce, FadeCurve, Timing, Track, arrange};
use justice_i18n::msg;
use std::collections::BTreeSet;
use std::sync::Arc;

/// How near an edge the pointer grabs it, in pixels.
const EDGE_GRAB: f32 = 4.0;

/// Which edge of a crossfade is dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrossEdge {
    /// The boundary between the clips (the later clip's start).
    Start,
    /// Where the crossfade ends, inside the later clip.
    End,
}

/// A crossfade on a track: the clip before, the clip it crosses into, and the ticks it runs
/// over.
pub(crate) struct Span<'a> {
    pub before: &'a AudioClip,
    pub after: &'a AudioClip,
    pub start: u64,
    pub end: u64,
}

/// The crossfades on `track`; none on a frozen one, which shows its recording.
pub(crate) fn spans<'a>(track: &'a Track, timing: &Timing) -> Vec<Span<'a>> {
    if track.frozen.is_some() {
        return Vec::new();
    }
    let audio = || {
        track.clips.iter().filter_map(|clip| match clip {
            Clip::Audio(audio) => Some(audio),
            Clip::Midi(_) => None,
        })
    };
    audio()
        .filter(|after| after.crossfade.ms > 0.0)
        .filter_map(|after| {
            let before = audio().find(|before| {
                before.id != after.id && before.start_tick + before.length_ticks == after.start_tick
            })?;
            let start = after.start_tick;
            let end = (start + timing.ticks_in_ms(start, after.crossfade.ms))
                .min(after.start_tick + after.length_ticks);
            (end > start).then_some(Span {
                before,
                after,
                start,
                end,
            })
        })
        .collect()
}

/// The two curves' levels a share `f` of the way through: (the clip before, the clip after).
pub(crate) fn levels(curve: FadeCurve, f: f32) -> (f32, f32) {
    let f = f.clamp(0.0, 1.0);
    match curve {
        FadeCurve::EqualPower => {
            let angle = f * std::f32::consts::FRAC_PI_2;
            (angle.cos(), angle.sin())
        }
        FadeCurve::Linear => (1.0 - f, f),
    }
}

/// Draws the crossfades of `track`, whose lane starts at `top`: a tint, the clip before's
/// waveform going on under the later one, the two curves, and the edges with their handles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint(
    window: &mut Window,
    t: &Theme,
    track: &Track,
    timeline: &Timeline,
    origin_x: Pixels,
    top: Pixels,
    timing: &Timing,
    waveforms: &crate::waveform::Waveforms,
) {
    let body_top = f32::from(top) + 4.0 + crate::clips::CLIP_TITLE;
    let body_height = f32::from(crate::theme::TRACK_ROW_HEIGHT) - 9.0 - crate::clips::CLIP_TITLE;
    let color = t.track_color(track);
    for span in spans(track, timing) {
        let x0 = timeline.tick_to_x(span.start as f64);
        let x1 = timeline.tick_to_x(span.end as f64);
        if x1 - x0 < 2.0 {
            continue;
        }
        let area = Bounds::new(
            point(origin_x + px(x0), px(body_top)),
            size(px(x1 - x0), px(body_height)),
        );
        window.paint_quad(fill(area, Rgba { a: 0.18, ..t.panel }));
        // The clip before plays on under the later one: its file, as if it were longer.
        if span.before.takes.is_empty()
            && let Some(peaks) = waveforms.get(&span.before.source)
        {
            let longer = span.before.length_ticks + (span.end - span.start);
            let a0 = timeline.tick_to_x(span.before.start_tick as f64);
            let a1 = timeline.tick_to_x((span.before.start_tick + longer) as f64);
            let bounds = Bounds::new(
                point(origin_x + px(a0 + 1.0), px(body_top + 2.0)),
                size(px((a1 - a0 - 2.0).max(1.0)), px(body_height - 4.0)),
            );
            let ticks_per_px = longer as f64 / f64::from(bounds.size.width).max(1.0);
            let mut wave = crate::waveform::WaveColors::on(t, color);
            wave.ink.a *= 0.55;
            window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
                // Reversed, it reads on backwards, as the engine plays it.
                crate::waveform::paint_played(
                    window,
                    bounds,
                    peaks,
                    span.before.offset_frames as f64,
                    (ticks_per_px, span.before.stretch),
                    &span.before.clip_time(timing),
                    (wave, span.before.reversed),
                    &|_| 1.0,
                );
            });
        }
        // The curves: the clip before going down, the later one coming up.
        let curve = span.after.crossfade.curve;
        let mut x = x0.floor();
        while x <= x1 {
            let (out, into) = levels(curve, (x - x0) / (x1 - x0));
            for level in [out, into] {
                let y = body_top + body_height * (1.0 - level);
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin_x + px(x), px(y - 0.75)),
                        size(px(1.0), px(1.5)),
                    ),
                    t.text,
                ));
            }
            x += 1.0;
        }
        // The edges, each with a handle in its middle.
        for x in [x0, x1] {
            window.paint_quad(fill(
                Bounds::new(
                    point(origin_x + px(x.floor()), px(body_top)),
                    size(px(1.0), px(body_height)),
                ),
                Rgba { a: 0.7, ..t.text },
            ));
            crate::arrangement::paint_fade_handle(
                window,
                t,
                origin_x + px(x.floor() + 0.5),
                px(body_top + body_height / 2.0),
                t.text,
            );
        }
    }
}

/// The crossfade edge at `x` (timeline pixels) and `y` (pixels into the lane), if any: the
/// later clip's id and which edge.
pub(crate) fn edge_at(
    track: &Track,
    x: f32,
    y: f32,
    timeline: &Timeline,
    timing: &Timing,
) -> Option<(ClipId, CrossEdge)> {
    let row = f32::from(crate::theme::TRACK_ROW_HEIGHT);
    if !(4.0 + crate::clips::CLIP_TITLE..row - 5.0).contains(&y) {
        return None;
    }
    spans(track, timing).into_iter().find_map(|span| {
        let x0 = timeline.tick_to_x(span.start as f64);
        let x1 = timeline.tick_to_x(span.end as f64);
        if (x - x1).abs() <= EDGE_GRAB {
            Some((span.after.id, CrossEdge::End))
        } else if (x - x0).abs() <= EDGE_GRAB {
            Some((span.after.id, CrossEdge::Start))
        } else {
            None
        }
    })
}

/// The later clip of the crossfade under `x`, if any.
pub(crate) fn span_at(
    track: &Track,
    x: f32,
    timeline: &Timeline,
    timing: &Timing,
) -> Option<ClipId> {
    spans(track, timing).into_iter().find_map(|span| {
        let x0 = timeline.tick_to_x(span.start as f64);
        let x1 = timeline.tick_to_x(span.end as f64);
        (x0..=x1).contains(&x).then_some(span.after.id)
    })
}

/// The tracks after a crossfade's edge is dragged to `tick` (see
/// [`Workspace::drag_crossfade`]). The clips are found by id, not through [`spans`], so a
/// crossfade dragged down to nothing comes back when the drag goes on.
pub(crate) fn dragged(
    tracks: &[Arc<Track>],
    timing: &Timing,
    (clip, edge, fixed): (ClipId, CrossEdge, u64),
    tick: u64,
) -> Option<Vec<Arc<Track>>> {
    let (lane, after) = tracks.iter().enumerate().find_map(|(lane, track)| {
        track.clips.iter().find_map(|c| match c {
            Clip::Audio(audio) if audio.id == clip => Some((lane, audio.clone())),
            _ => None,
        })
    })?;
    let before = tracks[lane].clips.iter().find_map(|c| match c {
        Clip::Audio(audio)
            if audio.id != clip && audio.start_tick + audio.length_ticks == after.start_tick =>
        {
            Some(audio.clone())
        }
        _ => None,
    });
    let after_end = after.start_tick + after.length_ticks;
    let mut tracks = tracks.to_vec();
    match edge {
        CrossEdge::End => {
            let end = tick.clamp(after.start_tick, after_end);
            let ms = timing.ms_between(after.start_tick, end).max(0.0);
            if let Some(Clip::Audio(audio)) = Arc::make_mut(&mut tracks[lane])
                .clips
                .iter_mut()
                .find(|c| c.id() == clip)
            {
                audio.crossfade.ms = ms;
            }
        }
        CrossEdge::Start => {
            let before = before?;
            let boundary = tick
                .max(before.start_tick + 1)
                .min(fixed.saturating_sub(1))
                .min(after_end.saturating_sub(1));
            let delta = boundary as i64 - after.start_tick as i64;
            tracks = arrange::trim_starts(&tracks, &BTreeSet::from([clip]), delta, 1, timing);
            let track = Arc::make_mut(&mut tracks[lane]);
            let start = track
                .clips
                .iter()
                .find(|c| c.id() == clip)
                .map_or(boundary, Clip::start_tick);
            for c in &mut track.clips {
                match c {
                    Clip::Audio(audio) if audio.id == before.id => {
                        audio.length_ticks = start - audio.start_tick;
                        audio.sync_from_comp();
                    }
                    Clip::Audio(audio) if audio.id == clip => {
                        audio.crossfade.ms = timing.ms_between(start, fixed.max(start));
                    }
                    _ => {}
                }
            }
        }
    }
    Some(tracks)
}

impl Workspace {
    /// A drag of a crossfade's edge to `tick`: the end changes its length; the start moves the
    /// boundary between the clips (the clip before ends there, the later one starts there,
    /// as far as its file has sound before it), the end staying at `fixed`. One undo step
    /// per drag. Returns whether anything changed.
    pub(crate) fn drag_crossfade(
        &mut self,
        drag: (ClipId, CrossEdge, u64),
        tick: u64,
        committed: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let timing = Timing::of(&self.project);
        let Some(tracks) = dragged(&self.project.tracks, &timing, drag, tick) else {
            return false;
        };
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        self.set_tracks(tracks, msg("Crossfade"), coalesce, cx)
    }

    /// The crossfade's curve, from its menu.
    pub(crate) fn set_crossfade_curve(
        &mut self,
        clip: ClipId,
        curve: FadeCurve,
        cx: &mut Context<'_, Self>,
    ) {
        let mut tracks = self.project.tracks.clone();
        for track in &mut tracks {
            let Some(index) = track.clips.iter().position(|c| c.id() == clip) else {
                continue;
            };
            if let Clip::Audio(audio) = &mut Arc::make_mut(track).clips[index] {
                audio.crossfade.curve = curve;
            }
        }
        self.set_tracks(tracks, msg("Crossfade Curve"), Coalesce::No, cx);
    }

    /// The crossfade's current curve, for its menu.
    pub(crate) fn crossfade_curve(&self, clip: ClipId) -> FadeCurve {
        self.project
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find_map(|c| match c {
                Clip::Audio(audio) if audio.id == clip => Some(audio.crossfade.curve),
                _ => None,
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curves_cross_as_the_engine_plays_them() {
        let (out, into) = levels(FadeCurve::EqualPower, 0.5);
        assert!((out - into).abs() < 1e-6);
        assert!((out * out + into * into - 1.0).abs() < 1e-5);
        assert_eq!(levels(FadeCurve::Linear, 0.25), (0.75, 0.25));
        assert_eq!(levels(FadeCurve::Linear, 2.0), (0.0, 1.0));
    }

    #[test]
    fn a_crossfade_spans_from_the_later_clip_start_for_its_length() {
        let mut track = Track::new(
            justice_core::TrackId::new(1),
            "a",
            justice_core::TrackKind::Audio,
        );
        let a = AudioClip::new(ClipId::new(2), "a", 0, 960, "a.wav");
        let mut b = AudioClip::new(ClipId::new(3), "b", 960, 960, "b.wav");
        // 25 frames a tick at 48 kHz: 48 ticks are 25 ms.
        b.crossfade.ms = 25.0;
        track.clips = vec![Clip::Audio(a), Clip::Audio(b)];
        let timing = Timing::steady(25.0);
        let found = spans(&track, &timing);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].start, found[0].end), (960, 1008));
        assert_eq!(found[0].before.id, ClipId::new(2));
    }

    #[test]
    fn a_crossfade_dragged_down_to_nothing_comes_back() {
        let mut track = Track::new(
            justice_core::TrackId::new(1),
            "a",
            justice_core::TrackKind::Audio,
        );
        let a = AudioClip::new(ClipId::new(2), "a", 0, 960, "a.wav");
        let mut b = AudioClip::new(ClipId::new(3), "b", 960, 960, "b.wav");
        b.crossfade.ms = 25.0;
        track.clips = vec![Clip::Audio(a), Clip::Audio(b)];
        let timing = Timing::steady(25.0);
        let drag = (ClipId::new(3), CrossEdge::End, 960);
        let tracks = vec![Arc::new(track)];
        // Onto the left edge: no crossfade left.
        let gone = dragged(&tracks, &timing, drag, 900).expect("found by id");
        assert!(spans(&gone[0], &timing).is_empty());
        // And on to the right again: it is back.
        let back = dragged(&gone, &timing, drag, 1008).expect("still found");
        let found = spans(&back[0], &timing);
        assert_eq!((found[0].start, found[0].end), (960, 1008));
    }
}
