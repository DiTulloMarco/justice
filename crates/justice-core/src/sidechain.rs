//! Which tracks a compressor or a plug-in may listen to as its sidechain.
//!
//! Sends, groups and sidechains make one graph: a track feeds the returns it sends to and the
//! group it plays into, and a source feeds the compressors that listen to it. A choice that would close a loop in it,
//! or that the engine could only hear a block late (a track listening to a return, which
//! renders after the tracks), is never offered.

use crate::{EffectKind, Project, TrackId, TrackKind};

/// Whether `from` feeds `to`, by sends, groups and sidechains, through any number of tracks.
#[must_use]
pub fn feeds(project: &Project, from: TrackId, to: TrackId) -> bool {
    let mut seen = vec![from];
    let mut at = 0;
    while at < seen.len() {
        let here = seen[at];
        at += 1;
        for next in fed_by(project, here) {
            if next == to {
                return true;
            }
            if !seen.contains(&next) {
                seen.push(next);
            }
        }
    }
    false
}

impl EffectKind {
    /// The track this effect listens to as its sidechain: a compressor's, or a plug-in's.
    #[must_use]
    pub fn sidechain(&self) -> Option<TrackId> {
        match self {
            Self::Compressor(settings) => settings.sidechain,
            Self::Plugin(device) => device.sidechain,
            _ => None,
        }
    }

    /// Sets the track it listens to. Returns whether that changed anything.
    pub fn set_sidechain(&mut self, source: Option<TrackId>) -> bool {
        let sidechain = match self {
            Self::Compressor(settings) => &mut settings.sidechain,
            Self::Plugin(device) => &mut device.sidechain,
            _ => return false,
        };
        std::mem::replace(sidechain, source) != source
    }
}

/// The tracks `id` feeds directly: the returns it sends to, and the tracks with an effect
/// listening to it.
fn fed_by(project: &Project, id: TrackId) -> Vec<TrackId> {
    let mut fed = Vec::new();
    for track in project.tracks.iter() {
        if track.id == id {
            fed.extend(track.sends.iter().map(|send| send.to));
            fed.extend(crate::groups::group_of(project, track).map(|group| group.id));
        }
        let listens = track
            .effects
            .iter()
            .any(|effect| effect.kind.sidechain() == Some(id));
        if listens && track.id != id {
            fed.push(track.id);
        }
    }
    fed
}

/// The tracks an effect on `reader` may listen to, in the project's order: on a track,
/// the other tracks; on a return, the tracks and the other returns; never one that `reader`
/// feeds, which would close a loop.
#[must_use]
pub fn sources(project: &Project, reader: TrackId) -> Vec<TrackId> {
    let Some(track) = project.track(reader) else {
        return Vec::new();
    };
    let on_return = track.kind == TrackKind::Bus;
    project
        .tracks
        .iter()
        .filter(|other| other.id != reader)
        .filter(|other| on_return || other.kind != TrackKind::Bus)
        .filter(|other| !feeds(project, reader, other.id))
        .map(|other| other.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompressorSettings, Effect, EffectId, SampleRate, Tempo, Track, TrackSend};
    use std::sync::Arc;

    fn track(id: u64, kind: TrackKind) -> Track {
        Track::new(TrackId::new(id), "T", kind)
    }

    fn listening(mut track: Track, to: u64) -> Track {
        track.effects.push(Effect::new(
            EffectId::new(track.id.get() * 10),
            EffectKind::Compressor(CompressorSettings {
                sidechain: Some(TrackId::new(to)),
                ..CompressorSettings::default()
            }),
        ));
        track
    }

    fn project(tracks: Vec<Track>) -> Project {
        let mut project = Project::new(
            "Sources",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.tracks = tracks.into_iter().map(Arc::new).collect();
        project
    }

    #[test]
    fn a_track_listens_to_other_tracks_and_never_closes_a_loop() {
        // Kick (1), Bass (2) listening to the kick, Pad (3), a return (4) fed by the pad.
        let mut pad = track(3, TrackKind::Instrument);
        pad.sends.push(TrackSend {
            to: TrackId::new(4),
            level_db: 0.0,
            pre_fader: false,
        });
        let song = project(vec![
            track(1, TrackKind::Instrument),
            listening(track(2, TrackKind::Instrument), 1),
            pad,
            track(4, TrackKind::Bus),
        ]);
        let ids = |ids: &[u64]| ids.iter().map(|id| TrackId::new(*id)).collect::<Vec<_>>();
        // The kick may not listen to the bass, which listens to it; returns are not offered.
        assert_eq!(sources(&song, TrackId::new(1)), ids(&[3]));
        assert_eq!(sources(&song, TrackId::new(2)), ids(&[1, 3]));
        // The pad feeds the return, so the return's compressor cannot be heard by the pad;
        // the return may listen to any track.
        assert_eq!(sources(&song, TrackId::new(3)), ids(&[1, 2]));
        assert_eq!(sources(&song, TrackId::new(4)), ids(&[1, 2, 3]));
        assert!(feeds(&song, TrackId::new(3), TrackId::new(4)));
        assert!(!feeds(&song, TrackId::new(4), TrackId::new(3)));
    }

    #[test]
    fn a_return_does_not_listen_to_a_return_it_feeds() {
        // Return 5 listens to return 6: 6 may not listen to 5.
        let song = project(vec![
            listening(track(5, TrackKind::Bus), 6),
            track(6, TrackKind::Bus),
        ]);
        assert!(sources(&song, TrackId::new(6)).is_empty());
        assert_eq!(sources(&song, TrackId::new(5)), [TrackId::new(6)]);
    }

    #[test]
    fn files_without_a_sidechain_read_and_write_as_before() {
        let plain = serde_json::to_string(&CompressorSettings::default()).expect("json");
        assert!(!plain.contains("sidechain"));
        let keyed = CompressorSettings {
            sidechain: Some(TrackId::new(7)),
            ..CompressorSettings::default()
        };
        let text = serde_json::to_string(&keyed).expect("json");
        assert_eq!(
            serde_json::from_str::<CompressorSettings>(&text).expect("read"),
            keyed
        );
        let old: CompressorSettings = serde_json::from_str(
            r#"{"threshold_db":-18.0,"ratio":4.0,"attack_ms":10.0,"release_ms":120.0,"makeup_db":0.0}"#,
        )
        .expect("an older file");
        assert_eq!(old, CompressorSettings::default());
    }

    #[test]
    fn a_plug_in_listens_like_a_compressor() {
        let mut kind = EffectKind::Plugin(crate::PluginDevice::new("test.duck", "Duck"));
        let plain = serde_json::to_string(&kind).expect("writes");
        assert!(!plain.contains("sidechain"));
        assert!(kind.set_sidechain(Some(TrackId::new(7))));
        assert!(!kind.set_sidechain(Some(TrackId::new(7))), "no change");
        let text = serde_json::to_string(&kind).expect("writes");
        let read: EffectKind = serde_json::from_str(&text).expect("reads");
        assert_eq!(read.sidechain(), Some(TrackId::new(7)));
        assert!(!EffectKind::Delay(crate::DelaySettings::default()).set_sidechain(None));
    }
}
