//! The arrangement's rows: where each track's lane is, how tall, and which is under a point.
//!
//! Tracks scroll. Return tracks come after them in the project and stay in view at the foot
//! of the lanes, at half height (full height while they have an automation lane open), with
//! the button that adds one under them; the master's lane, while it is open, is the last
//! row. When these would take more than half of the height, they scroll with the tracks.
//!
//! A track's row is as tall as its parts ([`TrackRoom`]): its clips at the top, the takes'
//! strips under them (`take_lanes.rs`), then its open automation lanes (`automation.rs`).
//! [`rooms`] is the one place that says how tall they are.
//!
//! Heights are measured from the top of the lanes (under the ruler). Rows are numbered as
//! the project's tracks, the master's lane last.

use crate::{automation::OpenLanes, take_lanes::FoldedTakes, theme};
use justice_core::{Track, TrackId, TrackKind};
use std::{ops::Range, sync::Arc};

/// Height of the "Add track" row under the tracks, and of "Add return" under the returns.
pub(crate) const ADD_TRACK: f32 = 36.0;
pub(crate) const ADD_RETURN: f32 = 24.0;

/// Height of an open automation lane under its track.
pub(crate) const LANE: f32 = 50.0;

/// The parts of a track's row, from its top.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TrackRoom {
    /// Height of its clips, and of its header.
    pub clips: f32,
    /// Height of the takes' strips.
    pub takes: f32,
    /// How many automation lanes are open, each [`LANE`] tall.
    pub lanes: usize,
}

impl TrackRoom {
    pub fn height(self) -> f32 {
        self.clips + self.takes + self.lanes as f32 * LANE
    }

    /// Where its first automation lane starts.
    pub fn lanes_from(self) -> f32 {
        self.clips + self.takes
    }

    /// Whether it takes no room: nothing of it is drawn.
    pub fn is_hidden(self) -> bool {
        self.height() <= 0.0
    }
}

/// The room each of the project's `tracks` needs, and the master's lane while it is open. What
/// is inside a folded group needs none.
pub(crate) fn rooms(
    tracks: &[Arc<Track>],
    folded: &FoldedTakes,
    folded_groups: &std::collections::BTreeSet<TrackId>,
    open: &OpenLanes,
    master: bool,
) -> Vec<TrackRoom> {
    let master = master.then_some(TrackRoom {
        clips: LANE,
        ..TrackRoom::default()
    });
    let inside = justice_core::groups::inside_any(tracks, folded_groups);
    let room = |track: &Arc<Track>| TrackRoom {
        clips: if track.kind == TrackKind::Bus && !open.contains_key(&track.id) {
            Rows::full() / 2.0
        } else {
            Rows::full()
        },
        takes: if folded.contains(&track.id) || track.frozen.is_some() {
            0.0
        } else {
            crate::take_lanes::most_takes(track) as f32 * crate::take_lanes::STRIP
        },
        lanes: open.get(&track.id).map_or(0, Vec::len),
    };
    tracks
        .iter()
        .zip(inside)
        .map(|(track, hidden)| {
            if hidden {
                TrackRoom::default()
            } else {
                room(track)
            }
        })
        .chain(master)
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rows {
    /// Tracks that are not returns; the returns follow them.
    pub tracks: usize,
    /// The parts of each row: the tracks', the returns', the master's.
    pub rooms: Arc<Vec<TrackRoom>>,
    /// Where each row starts when all stand one under the other, and the end of the last.
    tops: Arc<Vec<f32>>,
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

    /// The rows of `rooms`, the first `tracks` of them scrolling; not laid out yet.
    pub fn new(rooms: Vec<TrackRoom>, tracks: usize) -> Self {
        let mut top = 0.0;
        let ends = rooms.iter().map(|room| {
            top += room.height();
            top
        });
        let tops = Arc::new(std::iter::once(0.0).chain(ends).collect());
        Self {
            tracks,
            rooms: Arc::new(rooms),
            tops,
            scroll: 0.0,
            height: 0.0,
            top: 0.0,
        }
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
        self.rooms.len()
    }

    pub fn row_height(&self, index: usize) -> f32 {
        self.room(index).height()
    }

    /// The parts of row `index`.
    pub fn room(&self, index: usize) -> TrackRoom {
        self.rooms.get(index).copied().unwrap_or_default()
    }

    /// The top of automation lane `lane` of track `index`.
    pub fn lane_top(&self, index: usize, lane: usize) -> f32 {
        self.top(index) + self.room(index).lanes_from() + lane as f32 * LANE
    }

    /// The automation lane of track `index` under `y`.
    pub fn lane_at(&self, index: usize, y: f32) -> Option<usize> {
        let room = self.room(index);
        let into = y - self.top(index) - room.lanes_from();
        (into >= 0.0)
            .then_some((into / LANE) as usize)
            .filter(|lane| *lane < room.lanes)
    }

    /// The rows kept at the foot: the returns and the master's lane.
    pub fn foot(&self) -> Range<usize> {
        self.tracks..self.count()
    }

    pub fn foot_height(&self) -> f32 {
        self.tops[self.count()] - self.tops[self.tracks] + ADD_RETURN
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
            self.foot_top() + self.tops[index.min(self.count())] - self.tops[self.tracks]
        }
    }

    /// The row under `y`.
    pub fn at(&self, y: f32) -> Option<usize> {
        if y < 0.0 {
            return None;
        }
        let into_foot = y - self.foot_top();
        if into_foot >= 0.0 {
            let row = self.row_at(self.tops[self.tracks] + into_foot);
            return (row < self.count()).then_some(row);
        }
        let row = self.row_at(y + self.scroll);
        (row < self.tracks).then_some(row)
    }

    /// The row `y` down all of them, one under the other; past the last, how many there are.
    fn row_at(&self, y: f32) -> usize {
        self.tops[1..].partition_point(|end| *end <= y)
    }

    /// The tracks (not the foot) that show in lanes `height` tall.
    pub fn visible_tracks(&self, height: f32) -> Range<usize> {
        let first = self.row_at(self.scroll).min(self.tracks);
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
        let half = TrackRoom {
            clips: 28.0,
            ..ROOM
        };
        let mut rooms = vec![ROOM; tracks];
        rooms.extend(vec![half; returns]);
        placed(rooms, tracks, height)
    }

    const ROOM: TrackRoom = TrackRoom {
        clips: 56.0,
        takes: 0.0,
        lanes: 0,
    };

    fn placed(rooms: Vec<TrackRoom>, tracks: usize, height: f32) -> Rows {
        Rows {
            height,
            top: f32::from(theme::RULER_HEIGHT),
            ..Rows::new(rooms, tracks)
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
    fn a_return_with_an_open_lane_grows_and_the_master_comes_last() {
        let half = TrackRoom {
            clips: 28.0,
            ..ROOM
        };
        let open = TrackRoom { lanes: 1, ..ROOM };
        let master = TrackRoom {
            clips: LANE,
            ..ROOM
        };
        let rows = placed(vec![ROOM, half, open, master], 1, 600.0);
        assert_eq!(rows.count(), 4);
        assert_eq!(rows.foot_height(), 28.0 + 106.0 + 50.0 + ADD_RETURN);
        assert!(rows.pinned());
        assert_eq!(rows.at(rows.top(2) - 1.0), Some(1));
        assert_eq!(rows.lane_at(2, rows.top(2) + 57.0), Some(0));
        assert_eq!(rows.at(rows.top(3) + 1.0), Some(3));
        assert_eq!(rows.at(rows.top(3) + 51.0), None, "the button");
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
        let takes = TrackRoom {
            takes: 52.0,
            ..ROOM
        };
        let rows = placed(vec![ROOM, takes, ROOM], 3, 560.0);
        assert_eq!((rows.row_height(1), rows.top(2)), (108.0, 164.0));
        assert_eq!((rows.at(163.0), rows.at(164.0)), (Some(1), Some(2)));
        assert_eq!(rows.visible_tracks(100.0), 0..2);
    }

    #[test]
    fn open_automation_lanes_stand_under_the_takes() {
        let both = TrackRoom {
            takes: 52.0,
            lanes: 2,
            ..ROOM
        };
        let mut rows = placed(vec![ROOM, both, ROOM], 3, 560.0);
        assert_eq!((rows.row_height(1), rows.top(2)), (208.0, 264.0));
        assert_eq!((rows.lane_top(1, 0), rows.lane_top(1, 1)), (164.0, 214.0));
        assert_eq!(rows.lane_at(1, 163.0), None, "on a take");
        assert_eq!(rows.lane_at(1, 164.0), Some(0));
        assert_eq!(rows.lane_at(1, 263.0), Some(1));
        assert_eq!(rows.lane_at(0, 40.0), None);
        rows.scroll = 50.0;
        assert_eq!(rows.lane_top(1, 0), 114.0);
    }

    #[test]
    fn a_hidden_track_takes_no_room_and_no_presses() {
        let rows = placed(vec![ROOM, TrackRoom::default(), ROOM], 3, 560.0);
        assert!(rows.room(1).is_hidden());
        assert_eq!((rows.top(1), rows.top(2)), (56.0, 56.0));
        assert_eq!((rows.at(55.0), rows.at(56.0)), (Some(0), Some(2)));
    }

    #[test]
    fn a_folded_group_hides_what_is_inside_it() {
        let track = |id: u64, kind, output: Option<u64>| {
            let mut track = Track::new(TrackId::new(id), "T", kind);
            track.output = output.map(TrackId::new);
            Arc::new(track)
        };
        let tracks = [
            track(1, TrackKind::Group, None),
            track(2, TrackKind::Group, Some(1)),
            track(3, TrackKind::Instrument, Some(2)),
            track(4, TrackKind::Instrument, None),
        ];
        let hidden = |folded: &[u64]| -> Vec<bool> {
            let folded = folded.iter().map(|&id| TrackId::new(id)).collect();
            rooms(
                &tracks,
                &Default::default(),
                &folded,
                &Default::default(),
                false,
            )
            .into_iter()
            .map(TrackRoom::is_hidden)
            .collect()
        };
        assert_eq!(hidden(&[]), [false; 4]);
        assert_eq!(hidden(&[2]), [false, false, true, false]);
        assert_eq!(hidden(&[1]), [false, true, true, false]);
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
