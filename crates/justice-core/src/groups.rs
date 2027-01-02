//! Group tracks: tracks that play through another track before the master.
//!
//! A track's [`Track::output`] names its group; without one it plays into the master. A
//! group is a track without clips or instrument: what its members play is its input, and it
//! has effects, sends, a volume and an output of its own, so groups go into groups. An output
//! that names no group (a missing track, say) plays into the master.

use crate::{Project, Track, TrackId, TrackKind};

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
    use std::sync::Arc;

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
