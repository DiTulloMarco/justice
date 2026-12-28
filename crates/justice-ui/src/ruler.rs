//! The arrangement's ruler, in three strips from the top: the song markers' lane, the bar
//! strip (bar numbers; a drag selects a range, a click selects a bar) and the lower strip
//! (the start marker or the playhead, and the loop's brace).

use crate::{app::Drag, app::Workspace, theme};
use gpui::{Context, CursorStyle, IntoElement, ParentElement, Styled, div, px};
use justice_i18n::tr;

/// The song markers' lane: their flags, and a click on empty space adds one.
pub(crate) const MARKER_LANE: f32 = 14.0;
/// The bar numbers, where ranges are selected.
pub(crate) const BAR_STRIP: f32 = 18.0;
/// The start marker or playhead, and the loop's brace.
pub(crate) const LOWER_STRIP: f32 = 8.0;
/// The whole ruler: [`theme::RULER_HEIGHT`].
pub(crate) const HEIGHT: f32 = MARKER_LANE + BAR_STRIP + LOWER_STRIP;
/// The width of the "×" that clears the selected range, at its right end in the bar strip.
pub(crate) const CLEAR_WIDTH: f32 = 12.0;

/// A strip of the ruler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Strip {
    Markers,
    Bars,
    Lower,
}

/// The strip at `y` from the ruler's top; `None` below the ruler (or above it).
pub(crate) fn strip_at(y: f32) -> Option<Strip> {
    if y < 0.0 {
        None
    } else if y < MARKER_LANE {
        Some(Strip::Markers)
    } else if y < MARKER_LANE + BAR_STRIP {
        Some(Strip::Bars)
    } else if y < HEIGHT {
        Some(Strip::Lower)
    } else {
        None
    }
}

/// The bar holding `tick`, as a range, in the song's bars.
pub(crate) fn bar_around(tick: f64, map: &justice_core::TempoMap) -> (f64, f64) {
    let start = map.bar_floor(tick.max(0.0) as u64);
    (
        start as f64,
        (start + map.bar_length_at(start).max(1)) as f64,
    )
}

/// Whether `x` is on the "×" of a range drawn from `x0` to `x1` (the bar strip's y checked
/// by the caller). A range too narrow for it has none.
pub(crate) fn on_clear(x: f32, x0: f32, x1: f32) -> bool {
    x1 - x0 >= 2.0 * CLEAR_WIDTH && x >= x1 - CLEAR_WIDTH && x < x1
}

/// The three strips' cursors and help texts, over the ruler.
pub(crate) fn strips() -> impl IntoElement {
    let strip = |top: f32, height: f32, cursor: CursorStyle, text: &'static str| {
        div()
            .absolute()
            .top(px(top))
            .left_0()
            .right_0()
            .h(px(height))
            .cursor(cursor)
            .child(crate::help::top_strip(text, px(height)))
    };
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(theme::RULER_HEIGHT)
        .child(strip(
            0.0,
            MARKER_LANE,
            CursorStyle::PointingHand,
            tr(
                "Markers: the song's named places [Click] add one [Drag a flag] move it [Double-click a flag] select its section [Right-click] more",
            ),
        ))
        .child(strip(
            MARKER_LANE,
            BAR_STRIP,
            CursorStyle::IBeam,
            tr(
                "Bars: select a range on every track [Drag] select a range [Click] select a bar [Ctrl+L] loop it [Ctrl+D] repeat it [Esc] clear it [Right-click] more [Scroll] zoom",
            ),
        ))
        .child(strip(
            MARKER_LANE + BAR_STRIP,
            LOWER_STRIP,
            CursorStyle::ResizeLeftRight,
            tr(
                "Start marker: where playback starts, or the playhead while playing; the loop's brace shows here [Click] place it [Drag] move it [Alt] off the grid",
            ),
        ))
}

/// Whether `(x, y)` on the ruler is on the head of the playhead at `playhead` (timeline x),
/// where its hand shows.
fn on_head(x: f32, y: f32, playhead: f32) -> bool {
    let (width, height) = crate::icons::PLAYHEAD_SIZE;
    let foot = f32::from(theme::RULER_HEIGHT);
    let left = playhead.floor() - width / 2.0;
    (left..=left + width + 1.0).contains(&x) && (foot - height..foot).contains(&y)
}

impl Workspace {
    /// A left press on the ruler, at `x` in the timeline and `y` from its top. True when the
    /// ruler took it.
    pub(crate) fn press_ruler(
        &mut self,
        x: f32,
        y: f32,
        clicks: usize,
        free: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(mut strip) = strip_at(y) else {
            return false;
        };
        // The playhead's head reaches up into the bars: all of it moves the playhead, as its
        // hand says.
        if on_head(x, y, self.timeline.tick_to_x(self.transport.position())) {
            strip = Strip::Lower;
        }
        match strip {
            Strip::Markers => {
                // Flags first; empty space adds a marker (a second click does nothing more).
                if !self.press_marker(x, y, clicks, cx) && clicks == 1 {
                    let tick = self.tick_at(x, free).round() as u64;
                    self.add_marker_at(tick, cx);
                }
            }
            Strip::Bars => {
                if self.range_x().is_some_and(|(x0, x1)| on_clear(x, x0, x1)) {
                    self.set_selection(None);
                    self.drag = None;
                } else if let Some(anchor) = self.selection_edge_at(x).filter(|_| clicks == 1) {
                    // An edge of the range: drag it, the other edge stays.
                    self.drag = Some(Drag::Select {
                        anchor,
                        lane: None,
                        clip: None,
                        moved: true,
                        resizing: true,
                    });
                } else {
                    // A new range from here; a click without a drag selects the bar.
                    self.drag = Some(Drag::Bars {
                        anchor: self.tick_at(x, free),
                        press_x: x,
                    });
                }
            }
            Strip::Lower => {
                // The start marker on the grid (Alt bypasses snapping); keep the button down
                // to drag it. While recording only the marker moves: the take goes on.
                self.locate(self.tick_at(x, free), cx);
                self.drag = Some(Drag::Cursor);
            }
        }
        cx.notify();
        true
    }

    /// Where the active range is drawn, in timeline x.
    pub(crate) fn range_x(&self) -> Option<(f32, f32)> {
        let (start, end) = self.selection.filter(|_| self.range_active)?;
        Some((self.timeline.tick_to_x(start), self.timeline.tick_to_x(end)))
    }

    /// A drag in the bar strip: past a few pixels it is a new range from where it started.
    pub(crate) fn drag_bars(&mut self, event: &gpui::MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(Drag::Bars { anchor, press_x }) = self.drag else {
            return;
        };
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        if !crate::song_markers::drag_started(press_x, x) {
            return;
        }
        self.drag = Some(Drag::Select {
            anchor,
            lane: None,
            clip: None,
            moved: false,
            resizing: false,
        });
        self.drag_timeline(event, cx);
    }

    /// The button let go in the bar strip without a drag: the bar there is selected.
    pub(crate) fn click_bars(&mut self, press_x: f32, cx: &mut Context<'_, Self>) {
        let bar = bar_around(self.timeline.x_to_tick(press_x), self.transport.map());
        self.clips.selection = std::sync::Arc::default();
        self.set_selection(Some(bar));
        cx.notify();
    }

    /// The faint "+" in the markers' lane: where a click would add a marker, as timeline x;
    /// `None` off the lane or over a flag. Notifies only when it moves.
    pub(crate) fn hover_marker_lane(
        &mut self,
        x: f32,
        y: f32,
        alt: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let over = (strip_at(y) == Some(Strip::Markers)
            && crate::song_markers::hit(&self.marker_flags.0.borrow(), x).is_none()
            && self.drag.is_none())
        .then(|| self.timeline.tick_to_x(self.tick_at(x, alt)));
        if over != self.marker_plus {
            self.marker_plus = over;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_strip_gets_its_presses() {
        assert_eq!(strip_at(-1.0), None);
        assert_eq!(strip_at(0.0), Some(Strip::Markers));
        assert_eq!(strip_at(13.9), Some(Strip::Markers));
        assert_eq!(strip_at(14.0), Some(Strip::Bars));
        assert_eq!(strip_at(31.9), Some(Strip::Bars));
        assert_eq!(strip_at(32.0), Some(Strip::Lower));
        assert_eq!(strip_at(39.9), Some(Strip::Lower));
        assert_eq!(strip_at(40.0), None);
        assert_eq!(HEIGHT, f32::from(theme::RULER_HEIGHT));
    }

    #[test]
    fn a_range_left_for_a_track_or_clip_is_dropped_unless_it_loops() {
        use crate::app::range_after_leaving;
        let range = Some((960.0, 3_840.0));
        // Not looping: nothing is left behind for Ctrl+L or Export to find.
        assert_eq!(range_after_leaving(range, false), (None, false));
        // Looping: it stays as the loop, without the keys (Ctrl+D and Delete go elsewhere).
        assert_eq!(range_after_leaving(range, true), (range, false));
        assert_eq!(range_after_leaving(None, true), (None, false));
    }

    #[test]
    fn a_click_selects_its_bar() {
        let four_four = justice_core::TempoMap::from_changes(&[], &[]);
        assert_eq!(bar_around(0.0, &four_four), (0.0, 3_840.0));
        // After 3/4 from bar 2, the third bar is three beats long.
        let signature = |n| justice_core::TimeSignature::new(n, 4).expect("signature");
        let changed =
            justice_core::TempoMap::from_changes(&[], &[(0, signature(4)), (2, signature(3))]);
        assert_eq!(bar_around(8_000.0, &changed), (7_680.0, 10_560.0));
        assert_eq!(bar_around(3_839.9, &four_four), (0.0, 3_840.0));
        assert_eq!(bar_around(3_840.0, &four_four), (3_840.0, 7_680.0));
        assert_eq!(bar_around(-5.0, &four_four), (0.0, 3_840.0));
    }

    #[test]
    fn the_whole_head_of_the_playhead_takes_a_press() {
        let foot = f32::from(theme::RULER_HEIGHT);
        // Its upper part lies over the bars' strip.
        assert_eq!(strip_at(foot - 12.0), Some(Strip::Bars));
        assert!(on_head(300.0, foot - 12.0, 300.0));
        assert!(on_head(304.0, foot - 1.0, 300.0));
        // Above it and beside it the bars are the bars'.
        assert!(!on_head(300.0, foot - 14.0, 300.0));
        assert!(!on_head(310.0, foot - 12.0, 300.0));
    }

    #[test]
    fn the_cross_is_at_the_ranges_right_end() {
        assert!(on_clear(95.0, 0.0, 100.0));
        assert!(!on_clear(87.0, 0.0, 100.0));
        assert!(!on_clear(100.0, 0.0, 100.0));
        // Too narrow for one: the edges are what a press there grabs.
        assert!(!on_clear(19.0, 0.0, 20.0));
    }
}
