//! The arrangement's rows: where each track's lane is, how tall, and which is under a point.
//!
//! Tracks scroll. Return tracks come after them in the project and stay in view at the foot
//! of the lanes, at half height, with the button that adds one under them; in the automation
//! view they are full height, to have room for their lanes, and the master's lane follows
//! them. When these would take more than half of the height, they scroll with the tracks.
//!
//! A track whose clips have takes is taller: its clips stay at the top of the row, with the
//! takes under them, one strip each (`take_lanes.rs`).
//!
//! Heights are measured from the top of the lanes (under the ruler). Rows are numbered as
//! the project's tracks, the master's lane last.

use crate::theme;
use std::{ops::Range, sync::Arc};

/// Height of the "Add track" row under the tracks, and of "Add return" under the returns.
pub(crate) const ADD_TRACK: f32 = 36.0;
pub(crate) const ADD_RETURN: f32 = 24.0;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rows {
    /// Tracks that are not returns; the returns follow them.
    pub tracks: usize,
    /// The top of each track's row from the first one's, and the end of the last.
    pub tops: Arc<Vec<f32>>,
    pub returns: usize,
    /// The automation view: returns full height, and the master's lane after them.
    pub automation: bool,
    pub scroll: f32,
    /// Height of the lanes in view; 0 before they are laid out.
    pub height: f32,
    /// Where the lanes begin under the timeline's top: the ruler, and the tempo lane when it
    /// is shown.
    pub top: f32,
}

impl Rows {
    fn full() -> f32 {
        f32::from(theme::TRACK_ROW_HEIGHT)
    }

    /// [`Rows::tops`] for tracks that need `extra` room each under their clips.
    pub fn tops(extra: impl Iterator<Item = f32>) -> Arc<Vec<f32>> {
        let mut top = 0.0;
        let ends = extra.map(|extra| {
            top += Self::full() + extra;
            top
        });
        Arc::new(std::iter::once(0.0).chain(ends).collect())
    }

    /// These rows in a timeline laid out over `bounds`, ruler included.
    pub fn in_lanes(self, bounds: gpui::Bounds<gpui::Pixels>) -> Self {
        Self {
            height: f32::from(bounds.size.height) - self.top,
            ..self
        }
    }

    /// Every row, the master's included.
    pub fn count(&self) -> usize {
        self.tracks + self.returns + usize::from(self.automation)
    }

    pub fn row_height(&self, index: usize) -> f32 {
        if index < self.tracks {
            self.tops[index + 1] - self.tops[index]
        } else if !self.automation {
            Self::full() / 2.0
        } else {
            Self::full()
        }
    }

    /// The rows kept at the foot: the returns and the master's lane.
    pub fn foot(&self) -> Range<usize> {
        self.tracks..self.count()
    }

    pub fn foot_height(&self) -> f32 {
        self.foot().len() as f32 * self.row_height(self.tracks) + ADD_RETURN
    }

    /// Whether the foot stays in view while the tracks scroll.
    pub fn pinned(&self) -> bool {
        self.foot_height() <= self.height / 2.0
    }

    fn tracks_height(&self) -> f32 {
        self.tops[self.tracks] + ADD_TRACK
    }

    /// Where the foot starts.
    pub fn foot_top(&self) -> f32 {
        if self.pinned() {
            self.height - self.foot_height()
        } else {
            self.tracks_height() - self.scroll
        }
    }

    /// The top of row `index`.
    pub fn top(&self, index: usize) -> f32 {
        if index < self.tracks {
            self.tops[index] - self.scroll
        } else {
            self.foot_top() + (index - self.tracks) as f32 * self.row_height(index)
        }
    }

    /// The row under `y`.
    pub fn at(&self, y: f32) -> Option<usize> {
        if y < 0.0 {
            return None;
        }
        let into_foot = y - self.foot_top();
        if into_foot >= 0.0 {
            let row = (into_foot / self.row_height(self.tracks)) as usize;
            return (row < self.foot().len()).then_some(self.tracks + row);
        }
        let row = self.track_at(y + self.scroll);
        (row < self.tracks).then_some(row)
    }

    /// The track `y` from the first one's top; past the last, how many there are.
    fn track_at(&self, y: f32) -> usize {
        self.tops[1..].partition_point(|end| *end <= y)
    }

    /// The tracks (not the foot) that show in lanes `height` tall.
    pub fn visible_tracks(&self, height: f32) -> Range<usize> {
        let first = self.track_at(self.scroll);
        // The rows that start above the bottom.
        let bottom = self.scroll + height;
        let last = self.tops[..self.tracks].partition_point(|top| *top < bottom);
        first..last.max(first)
    }

    /// The height the tracks show in: the lanes, less a pinned foot.
    pub fn tracks_view(&self) -> f32 {
        if self.pinned() {
            self.height - self.foot_height()
        } else {
            self.height
        }
    }

    pub fn max_scroll(&self) -> f32 {
        let content = if self.pinned() {
            self.tracks_height()
        } else {
            self.tracks_height() + self.foot_height()
        };
        (content - self.tracks_view()).max(0.0)
    }

    /// The scroll that brings row `index` fully into view, moving as little as needed.
    pub fn scroll_to(&self, index: usize) -> f32 {
        if self.height <= 0.0 || (index >= self.tracks && self.pinned()) {
            return self.scroll;
        }
        let top = self.top(index);
        let bottom = top + self.row_height(index);
        if top < 0.0 {
            self.scroll + top
        } else if bottom > self.tracks_view() {
            self.scroll + bottom - self.tracks_view()
        } else {
            self.scroll
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(tracks: usize, returns: usize, height: f32) -> Rows {
        Rows {
            tracks,
            tops: Rows::tops((0..tracks).map(|_| 0.0)),
            returns,
            automation: false,
            scroll: 0.0,
            height,
            top: f32::from(theme::RULER_HEIGHT),
        }
    }

    #[test]
    fn returns_stay_at_the_foot_at_half_height() {
        // 560 px: two returns of 28 and the 24 px button take the last 80.
        let mut rows = rows(30, 2, 560.0);
        assert!(rows.pinned());
        assert_eq!(
            (rows.top(0), rows.top(30), rows.top(31)),
            (0.0, 480.0, 508.0)
        );
        assert_eq!(rows.at(10.0), Some(0));
        assert_eq!(rows.at(479.0), Some(8));
        assert_eq!(rows.at(480.0), Some(30));
        assert_eq!(rows.at(535.0), Some(31));
        assert_eq!(rows.at(540.0), None, "the button");
        // They stay as the tracks scroll under them.
        rows.scroll = 100.0;
        assert_eq!((rows.top(0), rows.top(30)), (-100.0, 480.0));
        assert_eq!(rows.at(12.0), Some(2));
    }

    #[test]
    fn many_returns_scroll_with_the_tracks() {
        let rows = rows(2, 12, 400.0);
        assert!(!rows.pinned());
        assert_eq!(rows.top(2), 2.0 * 56.0 + ADD_TRACK);
        assert_eq!(rows.at(113.0), None, "the add-track row");
        assert_eq!(rows.at(149.0), Some(2));
        assert_eq!(rows.max_scroll(), 148.0 + 12.0 * 28.0 + 24.0 - 400.0);
    }

    #[test]
    fn the_automation_view_gives_returns_room_and_adds_the_master() {
        let rows = Rows {
            automation: true,
            ..rows(3, 1, 600.0)
        };
        assert_eq!(rows.count(), 5);
        assert_eq!(rows.row_height(3), 56.0);
        assert_eq!(rows.at(rows.top(4) + 1.0), Some(4));
    }

    #[test]
    fn a_row_is_revealed_with_the_least_scrolling() {
        let mut rows = rows(20, 1, 560.0);
        // The tracks show in 508 px.
        assert_eq!(rows.scroll_to(3), 0.0);
        assert_eq!(rows.scroll_to(9), 560.0 - 508.0);
        rows.scroll = 300.0;
        assert_eq!(rows.scroll_to(1), 56.0);
        assert_eq!(rows.scroll_to(20), 300.0, "a pinned return is in view");
        assert_eq!(rows.max_scroll(), 20.0 * 56.0 + 36.0 - 508.0);
    }

    #[test]
    fn a_track_with_takes_is_taller() {
        let rows = Rows {
            tops: Rows::tops([0.0, 52.0, 0.0].into_iter()),
            ..rows(3, 0, 560.0)
        };
        assert_eq!((rows.row_height(1), rows.top(2)), (108.0, 164.0));
        assert_eq!((rows.at(163.0), rows.at(164.0)), (Some(1), Some(2)));
        assert_eq!(rows.visible_tracks(100.0), 0..2);
    }

    #[test]
    fn only_tracks_in_view_are_visible() {
        let mut rows = rows(200, 0, 560.0);
        assert_eq!(rows.visible_tracks(560.0), 0..10);
        rows.scroll = 28.0;
        assert_eq!(rows.visible_tracks(560.0), 0..11);
        rows.scroll = 56.0 * 500.0;
        assert_eq!(rows.visible_tracks(560.0), 200..200);
    }
}
