//! Song markers: named places in the arrangement ("Intro", "Verse", "Drop"). A project
//! keeps them sorted by tick, at most one on a tick. The functions here are pure: each
//! returns the new list, or `None` when the change is refused, for an
//! [`crate::Edit::SetMarkers`].

use crate::MarkerId;
use serde::{Deserialize, Serialize};

/// A named place in the song.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    /// Unique within the project, from [`crate::Project::next_id`] like every other id.
    pub id: MarkerId,
    /// Where it is, ticks from the song's start.
    pub tick: u64,
    /// What it is called.
    pub name: String,
    /// Its colour: a place among the track colours, as [`crate::Track::color`]; `None`
    /// for the interface's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
}

/// The undo steps' names, for an [`crate::Edit::SetMarkers`]: English inside, compared
/// by the coalescing of a drag, and translated where they are shown.
pub const ADD: &str = justice_i18n::msg("Add Marker");
/// Renaming one.
pub const RENAME: &str = justice_i18n::msg("Rename Marker");
/// Moving one; a drag's steps share it and so make one undo step.
pub const MOVE: &str = justice_i18n::msg("Move Marker");
/// Deleting one.
pub const DELETE: &str = justice_i18n::msg("Delete Marker");
/// Choosing its colour.
pub const SET_COLOR: &str = justice_i18n::msg("Set Marker Colour");

/// The name a marker without one gets.
pub const DEFAULT_NAME: &str = "Marker";

/// Index of the marker with `id`.
fn index(markers: &[Marker], id: MarkerId) -> Option<usize> {
    markers.iter().position(|marker| marker.id == id)
}

/// Sorted by tick.
fn sorted(mut markers: Vec<Marker>) -> Vec<Marker> {
    markers.sort_by_key(|marker| marker.tick);
    markers
}

/// The list with `marker` added; `None` when another is already on its tick.
#[must_use]
pub fn add(markers: &[Marker], marker: Marker) -> Option<Vec<Marker>> {
    if markers.iter().any(|other| other.tick == marker.tick) {
        return None;
    }
    let mut after = markers.to_vec();
    after.push(marker);
    Some(sorted(after))
}

/// The list with marker `id` moved to `tick`; `None` when it is not there or another
/// marker is on that tick.
#[must_use]
pub fn move_to(markers: &[Marker], id: MarkerId, tick: u64) -> Option<Vec<Marker>> {
    let at = index(markers, id)?;
    if markers
        .iter()
        .any(|other| other.id != id && other.tick == tick)
    {
        return None;
    }
    let mut after = markers.to_vec();
    after[at].tick = tick;
    Some(sorted(after))
}

/// The list with marker `id` renamed; `None` when it is not there or the name is blank.
#[must_use]
pub fn rename(markers: &[Marker], id: MarkerId, name: &str) -> Option<Vec<Marker>> {
    let at = index(markers, id)?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut after = markers.to_vec();
    name.clone_into(&mut after[at].name);
    Some(after)
}

/// The list with marker `id`'s colour set; `None` when it is not there.
#[must_use]
pub fn set_color(markers: &[Marker], id: MarkerId, color: Option<u8>) -> Option<Vec<Marker>> {
    let at = index(markers, id)?;
    let mut after = markers.to_vec();
    after[at].color = color;
    Some(after)
}

/// The list without marker `id`; `None` when it is not there.
#[must_use]
pub fn remove(markers: &[Marker], id: MarkerId) -> Option<Vec<Marker>> {
    let at = index(markers, id)?;
    let mut after = markers.to_vec();
    after.remove(at);
    Some(after)
}

/// The section `tick` is in: from the marker at or before it to the next one, or to
/// `song_end` after the last. `None` before the first marker, or past the song's end
/// after the last.
#[must_use]
pub fn section_at(markers: &[Marker], tick: u64, song_end: u64) -> Option<(u64, u64)> {
    let at = markers.iter().rposition(|marker| marker.tick <= tick)?;
    let from = markers[at].tick;
    let to = markers.get(at + 1).map_or(song_end, |next| next.tick);
    (to > from && tick < to).then_some((from, to))
}

/// The first marker after `tick`.
#[must_use]
pub fn next(markers: &[Marker], tick: u64) -> Option<&Marker> {
    markers.iter().find(|marker| marker.tick > tick)
}

/// The last marker before `tick`.
#[must_use]
pub fn previous(markers: &[Marker], tick: u64) -> Option<&Marker> {
    markers.iter().rev().find(|marker| marker.tick < tick)
}

/// What a time edit does to the markers: those at or after `at` move by `length` later.
#[must_use]
pub fn insert_time(markers: &[Marker], at: u64, length: u64) -> Vec<Marker> {
    markers
        .iter()
        .cloned()
        .map(|mut marker| {
            if marker.tick >= at {
                marker.tick += length;
            }
            marker
        })
        .collect()
}

/// Deleting `from..to`: the markers inside go, those at or after `to` (a marker on `to`
/// belongs to what follows) move back. One that lands on a marker kept before the cut
/// replaces it: the one from after the cut stays.
#[must_use]
pub fn delete_time(markers: &[Marker], from: u64, to: u64) -> Vec<Marker> {
    let length = to - from;
    let mut after: Vec<Marker> = markers
        .iter()
        .filter(|marker| !(from..to).contains(&marker.tick))
        .cloned()
        .map(|mut marker| {
            if marker.tick >= to {
                marker.tick -= length;
            }
            marker
        })
        .collect();
    // Sorted already. With the range half-open two never meet; should they, the later
    // one in the list, from after the cut, is kept.
    let mut kept: Vec<Marker> = Vec::with_capacity(after.len());
    for marker in after.drain(..) {
        if kept.last().is_some_and(|last| last.tick == marker.tick) {
            kept.pop();
        }
        kept.push(marker);
    }
    kept
}

/// Duplicating `from..to` after itself: the markers at or after `to` move on, and those
/// inside are copied into the new stretch with ids from `alloc`.
#[must_use]
pub fn duplicate_time(
    markers: &[Marker],
    from: u64,
    to: u64,
    alloc: &mut dyn FnMut() -> u64,
) -> Vec<Marker> {
    let length = to - from;
    let mut after = insert_time(markers, to, length);
    let copies: Vec<Marker> = markers
        .iter()
        .filter(|marker| (from..to).contains(&marker.tick))
        .map(|marker| Marker {
            id: MarkerId::new(alloc()),
            tick: marker.tick + length,
            ..marker.clone()
        })
        .collect();
    after.extend(copies);
    sorted(after)
}

/// A list read from a damaged document made sound: sorted, one marker per id and per
/// tick (the first kept), blank names given [`DEFAULT_NAME`]. Returns it with how many
/// were dropped.
#[must_use]
pub fn tidy(markers: Vec<Marker>) -> (Vec<Marker>, usize) {
    let before = markers.len();
    let mut ids = std::collections::HashSet::new();
    let mut kept: Vec<Marker> = Vec::new();
    for mut marker in sorted(markers) {
        if !ids.insert(marker.id) || kept.last().is_some_and(|last| last.tick == marker.tick) {
            continue;
        }
        if marker.name.trim().is_empty() {
            DEFAULT_NAME.clone_into(&mut marker.name);
        }
        kept.push(marker);
    }
    let dropped = before - kept.len();
    (kept, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(id: u64, tick: u64, name: &str) -> Marker {
        Marker {
            id: MarkerId::new(id),
            tick,
            name: name.to_owned(),
            color: None,
        }
    }

    fn ticks(markers: &[Marker]) -> Vec<(u64, u64)> {
        markers.iter().map(|m| (m.id.get(), m.tick)).collect()
    }

    #[test]
    fn add_keeps_them_sorted_and_refuses_a_taken_tick() {
        let list = add(&[marker(1, 100, "Verse")], marker(2, 0, "Intro")).expect("free");
        assert_eq!(ticks(&list), [(2, 0), (1, 100)]);
        assert!(add(&list, marker(3, 100, "Drop")).is_none());
    }

    #[test]
    fn move_rename_colour_and_remove() {
        let list = vec![marker(1, 0, "Intro"), marker(2, 100, "Verse")];
        assert_eq!(
            ticks(&move_to(&list, MarkerId::new(1), 200).expect("free")),
            [(2, 100), (1, 200)]
        );
        assert!(move_to(&list, MarkerId::new(1), 100).is_none());
        assert_eq!(
            ticks(&move_to(&list, MarkerId::new(2), 100).expect("its own tick")),
            [(1, 0), (2, 100)]
        );
        assert!(move_to(&list, MarkerId::new(9), 5).is_none());
        assert_eq!(
            rename(&list, MarkerId::new(2), " Chorus ").expect("there")[1].name,
            "Chorus"
        );
        assert!(rename(&list, MarkerId::new(2), "  ").is_none());
        assert_eq!(
            set_color(&list, MarkerId::new(1), Some(3)).expect("there")[0].color,
            Some(3)
        );
        assert_eq!(
            ticks(&remove(&list, MarkerId::new(1)).expect("there")),
            [(2, 100)]
        );
        assert!(remove(&list, MarkerId::new(9)).is_none());
    }

    #[test]
    fn a_section_runs_to_the_next_marker_or_the_end() {
        let list = vec![marker(1, 100, "Intro"), marker(2, 400, "Verse")];
        assert_eq!(section_at(&list, 50, 1000), None);
        assert_eq!(section_at(&list, 100, 1000), Some((100, 400)));
        assert_eq!(section_at(&list, 399, 1000), Some((100, 400)));
        assert_eq!(section_at(&list, 400, 1000), Some((400, 1000)));
        assert_eq!(section_at(&list, 1000, 1000), None);
        assert_eq!(next(&list, 100).map(|m| m.tick), Some(400));
        assert_eq!(next(&list, 400), None);
        assert_eq!(previous(&list, 400).map(|m| m.tick), Some(100));
        assert_eq!(previous(&list, 100), None);
    }

    #[test]
    fn time_edits_carry_the_markers() {
        let list = vec![marker(1, 0, "A"), marker(2, 100, "B"), marker(3, 200, "C")];
        assert_eq!(
            ticks(&insert_time(&list, 100, 50)),
            [(1, 0), (2, 150), (3, 250)]
        );
        // 100..200 deleted: B inside goes, C on the end belongs after and moves back.
        assert_eq!(ticks(&delete_time(&list, 100, 200)), [(1, 0), (3, 100)]);
        // 50..100 deleted: B and C move back.
        assert_eq!(
            ticks(&delete_time(&list, 50, 100)),
            [(1, 0), (2, 50), (3, 150)]
        );
        let mut next_id = 10;
        let mut alloc = || {
            next_id += 1;
            next_id
        };
        // 100..200 duplicated: B copied to 200, C moves to 300.
        assert_eq!(
            ticks(&duplicate_time(&list, 100, 200, &mut alloc)),
            [(1, 0), (2, 100), (11, 200), (3, 300)]
        );
    }

    #[test]
    fn the_marker_on_the_cuts_end_takes_its_start() {
        // A marker before the cut ends below `from` and one from after it lands on `from`
        // at the earliest, so with a half-open range two never meet; the one on the end
        // ("Drop" at 100) is what the song now has at the cut.
        let list = vec![marker(1, 0, "Intro"), marker(2, 100, "Drop")];
        assert_eq!(ticks(&delete_time(&list, 0, 100)), [(2, 0)]);
        assert_eq!(ticks(&delete_time(&list, 50, 100)), [(1, 0), (2, 50)]);
    }

    #[test]
    fn tidy_mends_a_damaged_list() {
        let (list, dropped) = tidy(vec![
            marker(2, 100, ""),
            marker(1, 0, "Intro"),
            marker(3, 100, "Same tick"),
            marker(1, 50, "Same id"),
        ]);
        assert_eq!(dropped, 2);
        assert_eq!(ticks(&list), [(1, 0), (2, 100)]);
        assert_eq!(list[1].name, DEFAULT_NAME);
    }

    #[test]
    fn a_marker_reads_back_the_same() {
        let marker = Marker {
            color: Some(2),
            ..marker(4, 960, "Drop")
        };
        let json = serde_json::to_string(&marker).expect("json");
        assert_eq!(json, r#"{"id":4,"tick":960,"name":"Drop","color":2}"#);
        assert_eq!(serde_json::from_str::<Marker>(&json).expect("read"), marker);
    }
}
