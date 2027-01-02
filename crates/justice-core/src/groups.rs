//! Group tracks: tracks that play through another track before the master.
//!
//! A track's [`Track::output`] names its group; without one it plays into the master. A
//! group is a track without clips or instrument: what its members play is its input, and it
//! has effects, sends, a volume and an output of its own, so groups go into groups. An output
//! that names no group (a missing track, say) plays into the master.

use crate::{Project, Track, TrackId, TrackKind};
use std::collections::BTreeSet;
use std::sync::Arc;

/// The group `track` plays into; `None` for the master.
#[must_use]
pub fn group_of<'a>(project: &'a Project, track: &Track) -> Option<&'a Track> {
    project
        .track(track.output?)
        .filter(|group| group.kind == TrackKind::Group && track.kind != TrackKind::Bus)
}

/// The groups `track` plays through, its own first. Ends in a file whose groups form a loop.
#[must_use]
pub fn groups_of<'a>(project: &'a Project, track: &Track) -> Vec<&'a Track> {
    let mut groups: Vec<&Track> = Vec::new();
    let mut next = group_of(project, track);
    while let Some(group) = next {
        if group.id == track.id || groups.iter().any(|seen| seen.id == group.id) {
            break;
        }
        groups.push(group);
        next = group_of(project, group);
    }
    groups
}

/// Whether `track` plays through group `group`, directly or through others.
#[must_use]
pub fn is_inside(project: &Project, track: &Track, group: TrackId) -> bool {
    groups_of(project, track)
        .iter()
        .any(|outer| outer.id == group)
}

/// The groups `track` may play into: every group but itself and those inside it, and none
/// that a sidechain already makes it listen to (which would close a loop).
#[must_use]
pub fn choices(project: &Project, track: TrackId) -> Vec<TrackId> {
    if !project
        .track(track)
        .is_some_and(|track| track.kind != TrackKind::Bus)
    {
        return Vec::new();
    }
    project
        .tracks
        .iter()
        .filter(|group| group.kind == TrackKind::Group && group.id != track)
        .filter(|group| !crate::sidechain::feeds(project, group.id, track))
        .map(|group| group.id)
        .collect()
}

/// What solo says about a track while something is soloed: it sounds when it is soloed, when
/// a group it is in is, or when it is a group with a soloed track inside.
#[must_use]
pub fn solo_lets_through(project: &Project, track: &Track) -> bool {
    track.solo
        || !track.mute
            && (groups_of(project, track).iter().any(|group| group.solo)
                || track.kind == TrackKind::Group
                    && project
                        .tracks
                        .iter()
                        .any(|inner| inner.solo && is_inside(project, inner, track.id)))
}

/// The place among `tracks` of the group each one plays into.
fn parents(tracks: &[Arc<Track>]) -> Vec<Option<usize>> {
    tracks
        .iter()
        .map(|track| {
            let output = track.output.filter(|_| track.kind != TrackKind::Bus)?;
            tracks
                .iter()
                .position(|group| group.id == output && group.kind == TrackKind::Group)
        })
        .collect()
}

/// The places of `tracks` with each group's members beside it, in their order: after it, or
/// before it when `group_last`. Return tracks are last.
fn gathered(tracks: &[Arc<Track>], group_last: bool) -> Vec<usize> {
    fn visit(
        at: usize,
        parents: &[Option<usize>],
        group_last: bool,
        seen: &mut [bool],
        order: &mut Vec<usize>,
    ) {
        if std::mem::replace(&mut seen[at], true) {
            return;
        }
        if !group_last {
            order.push(at);
        }
        for inner in (0..parents.len()).filter(|&inner| parents[inner] == Some(at)) {
            visit(inner, parents, group_last, seen, order);
        }
        if group_last {
            order.push(at);
        }
    }
    let parents = parents(tracks);
    let mut seen = vec![false; tracks.len()];
    let mut order = Vec::with_capacity(tracks.len());
    let top = (0..tracks.len()).filter(|&at| parents[at].is_none());
    // Groups that form a loop, in a damaged file, have no top: they come as they are.
    for at in top.chain(0..tracks.len()) {
        visit(at, &parents, group_last, &mut seen, &mut order);
    }
    order.sort_by_key(|&at| tracks[at].kind == TrackKind::Bus);
    order
}

/// Puts each group's members right after it, and the return tracks last: the order tracks are
/// kept in. Returns whether any moved.
pub fn gather(tracks: &mut [Arc<Track>]) -> bool {
    let order = gathered(tracks, false);
    if order.is_sorted() {
        return false;
    }
    let sorted: Vec<Arc<Track>> = order.iter().map(|&at| Arc::clone(&tracks[at])).collect();
    tracks.clone_from_slice(&sorted);
    true
}

/// The places of `tracks` in the mixer's order: a group comes after its members, as the sound
/// flows.
#[must_use]
pub fn mixer_order(tracks: &[Arc<Track>]) -> Vec<usize> {
    gathered(tracks, true)
}

/// Whether `track` is `group` or plays through it.
fn within(tracks: &[Arc<Track>], parents: &[Option<usize>], track: usize, group: usize) -> bool {
    std::iter::successors(Some(track), |&at| parents[at])
        .take(tracks.len() + 1)
        .any(|at| at == group)
}

/// The places of the tracks in `ids` that are not inside a group in `ids` too: moving those
/// moves the others with them. Return tracks are left out.
fn topmost(tracks: &[Arc<Track>], ids: &BTreeSet<TrackId>) -> Vec<usize> {
    let parents = parents(tracks);
    (0..tracks.len())
        .filter(|&at| ids.contains(&tracks[at].id) && tracks[at].kind != TrackKind::Bus)
        .filter(|&at| {
            !std::iter::successors(parents[at], |&at| parents[at])
                .take(tracks.len())
                .any(|outer| ids.contains(&tracks[outer].id))
        })
        .collect()
}

/// Which of `tracks` are inside one of the groups in `folded`, directly or through others.
#[must_use]
pub fn inside_any(tracks: &[Arc<Track>], folded: &BTreeSet<TrackId>) -> Vec<bool> {
    if folded.is_empty() {
        return vec![false; tracks.len()];
    }
    let parents = parents(tracks);
    (0..tracks.len())
        .map(|at| {
            std::iter::successors(parents[at], |&at| parents[at])
                .take(tracks.len())
                .any(|outer| folded.contains(&tracks[outer].id))
        })
        .collect()
}

/// Makes the tracks in `ids` play into group `to`, or the master, each after the members it
/// has. A group goes with its members; one that would end up inside itself stays.
#[must_use]
pub fn set_output(
    base: &[Arc<Track>],
    ids: &BTreeSet<TrackId>,
    to: Option<TrackId>,
) -> Vec<Arc<Track>> {
    let mut tracks = base.to_vec();
    let place = to.and_then(|to| {
        base.iter()
            .position(|group| group.id == to && group.kind == TrackKind::Group)
    });
    if to.is_some() && place.is_none() {
        return tracks;
    }
    let parents = parents(base);
    for at in topmost(base, ids) {
        if place.is_none_or(|group| !within(base, &parents, group, at)) && base[at].output != to {
            Arc::make_mut(&mut tracks[at]).output = to;
        }
    }
    gather(&mut tracks);
    tracks
}

/// Puts the tracks in `ids` into `group`, a new group track, which takes the first one's
/// place and plays where they all did (the master when they differed).
#[must_use]
pub fn group_tracks(
    base: &[Arc<Track>],
    ids: &BTreeSet<TrackId>,
    mut group: Track,
) -> Vec<Arc<Track>> {
    let members = topmost(base, ids);
    let Some(&first) = members.first() else {
        return base.to_vec();
    };
    let parents = parents(base);
    group.output = if members.iter().all(|&at| parents[at] == parents[first]) {
        base[first].output
    } else {
        None
    };
    let id = group.id;
    let mut tracks = base.to_vec();
    for &at in &members {
        Arc::make_mut(&mut tracks[at]).output = Some(id);
    }
    tracks.insert(first, Arc::new(group));
    gather(&mut tracks);
    tracks
}

/// Moves the tracks in `ids` one place up or down among those that play into the same group
/// (or the master), a group with its members. None when one of them is already at the end.
#[must_use]
pub fn move_tracks(
    base: &[Arc<Track>],
    ids: &BTreeSet<TrackId>,
    up: bool,
) -> Option<Vec<Arc<Track>>> {
    if !base.iter().any(|track| track.kind == TrackKind::Group) {
        return crate::arrange::move_tracks(base, ids, up);
    }
    let parents = parents(base);
    let is_return = |at: usize| base[at].kind == TrackKind::Bus;
    let mut chosen = topmost(base, ids);
    chosen.extend((0..base.len()).filter(|&at| is_return(at) && ids.contains(&base[at].id)));
    let mut tracks = base.to_vec();
    let beside: BTreeSet<(bool, Option<usize>)> = chosen
        .iter()
        .map(|&at| (is_return(at), parents[at]))
        .collect();
    if beside.is_empty() {
        return None;
    }
    let chosen: BTreeSet<TrackId> = chosen.iter().map(|&at| base[at].id).collect();
    for kin in beside {
        let places: Vec<usize> = (0..base.len())
            .filter(|&at| (is_return(at), parents[at]) == kin)
            .collect();
        let row: Vec<Arc<Track>> = places.iter().map(|&at| Arc::clone(&base[at])).collect();
        let moved = crate::arrange::move_tracks(&row, &chosen, up)?;
        for (at, track) in places.into_iter().zip(moved) {
            tracks[at] = track;
        }
    }
    gather(&mut tracks);
    Some(tracks)
}

/// What is wrong with a track as a group or with its output, if anything.
pub(crate) fn fault(project: &Project, track: &Track) -> Option<&'static str> {
    if track.kind == TrackKind::Group && !track.clips.is_empty() {
        return Some("a group has no clips");
    }
    let output = track.output?;
    if track.kind == TrackKind::Bus {
        return Some("a return plays into the master");
    }
    // Followed by hand: `groups_of` stops quietly at a loop.
    let mut at = Some(output);
    for _ in 0..=project.tracks.len() {
        let id = at?;
        if id == track.id {
            return Some("it plays into itself");
        }
        at = project
            .track(id)
            .filter(|next| next.kind == TrackKind::Group)
            .and_then(|next| next.output);
    }
    // A loop further on is that group's own fault.
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SampleRate, Tempo};

    /// Kick (1) and snare (2) in Drums (3), Drums in All (4), Bass (5) on its own.
    fn project() -> Project {
        let mut project = Project::new(
            "Groups",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        for (id, kind, output) in [
            (4, TrackKind::Group, None),
            (3, TrackKind::Group, Some(4)),
            (1, TrackKind::Instrument, Some(3)),
            (2, TrackKind::Instrument, Some(3)),
            (5, TrackKind::Instrument, None),
        ] {
            let mut track = Track::new(TrackId::new(id), format!("T{id}"), kind);
            track.output = output.map(TrackId::new);
            project.tracks.push(Arc::new(track));
        }
        project.next_id = 6;
        project
    }

    fn edit(project: &mut Project, id: u64, change: impl FnOnce(&mut Track)) {
        change(project.track_mut(TrackId::new(id)).expect("track"));
    }

    fn sounding(project: &Project) -> Vec<u64> {
        let mut ids: Vec<u64> = project
            .tracks
            .iter()
            .filter(|track| solo_lets_through(project, track))
            .map(|track| track.id.get())
            .collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn groups_nest_and_solo_reaches_in_and_out() {
        let mut project = project();
        project.validate().expect("valid");
        let kick = project.track(TrackId::new(1)).expect("kick");
        let through: Vec<u64> = groups_of(&project, kick)
            .iter()
            .map(|g| g.id.get())
            .collect();
        assert_eq!(through, [3, 4]);
        // A soloed member sounds through its groups, alone.
        edit(&mut project, 1, |kick| kick.solo = true);
        assert_eq!(sounding(&project), [1, 3, 4]);
        // A soloed group sounds with all its members but the muted ones.
        edit(&mut project, 1, |kick| kick.solo = false);
        edit(&mut project, 3, |drums| drums.solo = true);
        edit(&mut project, 2, |snare| snare.mute = true);
        assert_eq!(sounding(&project), [1, 3, 4]);
    }

    #[test]
    fn loops_are_refused_and_never_offered() {
        let mut project = project();
        let offered = |id| choices(&project, TrackId::new(id));
        assert_eq!(offered(5), [TrackId::new(4), TrackId::new(3)]);
        assert_eq!(offered(3), [TrackId::new(4)]);
        assert!(offered(4).is_empty(), "Drums is inside All");
        edit(&mut project, 4, |all| all.output = Some(TrackId::new(3)));
        assert!(project.validate().is_err());
        // Following it ends all the same.
        let kick = project.track(TrackId::new(1)).expect("kick");
        assert_eq!(groups_of(&project, kick).len(), 2);
    }

    #[test]
    fn a_track_without_a_group_is_saved_as_before() {
        let project = project();
        let bass = serde_json::to_string(&*project.tracks[4]).expect("json");
        assert!(!bass.contains("output"));
        let json = serde_json::to_string(&project).expect("json");
        assert_eq!(
            serde_json::from_str::<Project>(&json).expect("read"),
            project
        );
    }

    fn set(ids: &[u64]) -> BTreeSet<TrackId> {
        ids.iter().copied().map(TrackId::new).collect()
    }

    fn order(tracks: &[Arc<Track>]) -> Vec<u64> {
        tracks.iter().map(|track| track.id.get()).collect()
    }

    #[test]
    fn a_group_stands_above_its_members_and_after_them_in_the_mixer() {
        let mut tracks = project().tracks;
        assert!(!gather(&mut tracks), "4 All, 3 Drums, 1, 2, 5 Bass");
        let strips: Vec<u64> = mixer_order(&tracks)
            .into_iter()
            .map(|at| tracks[at].id.get())
            .collect();
        assert_eq!(strips, [1, 2, 3, 4, 5]);
        // Left anywhere, its members come back to it; a return stays last.
        tracks.insert(
            0,
            Arc::new(Track::new(TrackId::new(9), "R", TrackKind::Bus)),
        );
        tracks.swap(1, 4);
        assert!(gather(&mut tracks));
        assert_eq!(order(&tracks), [4, 3, 2, 1, 5, 9]);
    }

    #[test]
    fn tracks_join_leave_and_make_groups() {
        let project = project();
        let joined = set_output(&project.tracks, &set(&[5]), Some(TrackId::new(3)));
        assert_eq!(order(&joined), [4, 3, 1, 2, 5]);
        // Drums leaves All with its members; All never goes inside Drums.
        let left = set_output(&project.tracks, &set(&[3, 1]), None);
        assert_eq!(left[1].output, None, "Drums");
        assert_eq!(
            left[2].output,
            Some(TrackId::new(3)),
            "its kick stays in it"
        );
        let inside = set_output(&project.tracks, &set(&[4]), Some(TrackId::new(3)));
        assert_eq!(inside, project.tracks);

        let group = Track::new(TrackId::new(6), "New", TrackKind::Group);
        let grouped = group_tracks(&project.tracks, &set(&[1, 2]), group.clone());
        assert_eq!(order(&grouped), [4, 3, 6, 1, 2, 5]);
        assert_eq!(
            grouped[2].output,
            Some(TrackId::new(3)),
            "where they played"
        );
        let grouped = group_tracks(&project.tracks, &set(&[2, 5]), group);
        assert_eq!(
            grouped.iter().find(|t| t.id.get() == 6).unwrap().output,
            None
        );
        let mut whole = project.clone();
        whole.tracks = grouped;
        whole.next_id = 7;
        whole.validate().expect("valid");
    }

    #[test]
    fn moving_up_and_down_stays_in_the_group_and_takes_a_group_whole() {
        let project = project();
        let down = move_tracks(&project.tracks, &set(&[1]), false).expect("moves");
        assert_eq!(order(&down), [4, 3, 2, 1, 5]);
        assert!(move_tracks(&project.tracks, &set(&[2]), false).is_none());
        let down = move_tracks(&project.tracks, &set(&[4]), false).expect("moves");
        assert_eq!(order(&down), [5, 4, 3, 1, 2]);
    }

    #[test]
    fn a_dropped_track_joins_the_group_it_lands_in() {
        let project = project();
        let drop = |id, at| crate::arrange::place_tracks(&project.tracks, &set(&[id]), at);
        // On the group's header, on a member, and out again on the bass.
        assert_eq!(drop(5, Some(1))[1].id, TrackId::new(3));
        for at in [1, 2] {
            let after = drop(5, Some(at));
            let bass = after.iter().find(|t| t.id.get() == 5).expect("bass");
            assert_eq!(bass.output, Some(TrackId::new(3)), "{at}");
        }
        let after = drop(1, Some(4));
        assert_eq!(order(&after), [4, 3, 2, 5, 1]);
        assert_eq!(after[4].output, None);
        // A group dropped on its own member changes nothing.
        assert_eq!(drop(3, Some(2)), project.tracks);
    }

    #[test]
    fn removing_a_group_leaves_its_members_where_it_played() {
        let project = project();
        let after = crate::arrange::remove_track(&project.tracks, TrackId::new(3));
        let outputs: Vec<Option<u64>> = after
            .iter()
            .map(|track| track.output.map(TrackId::get))
            .collect();
        assert_eq!(outputs, [None, Some(4), Some(4), None]);
    }
}
