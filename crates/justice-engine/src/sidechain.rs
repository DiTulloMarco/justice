//! Sidechains: a compressor turned down by another track's sound (a kick under a bass), or
//! a plug-in that hears another track at its sidechain input. What is said of compressors
//! here holds for such plug-ins.
//!
//! The source is taken after its effects and before its volume, so a muted track still
//! works as a trigger. A [`Plan`] is made off the audio thread with each project: the order
//! tracks render in, so a source is written before the compressors that read it, and the
//! delays that line the source up in time with the reader's own sound at its compressor.
//!
//! Order: tracks before returns, as for sends; among each, sources before their readers.
//! A group comes after its members. Sends, groups and sidechains are one graph. A loop in it (which the interface does not offer, but
//! a file can hold) is broken at the remaining track with the lowest id, never at a group
//! that still waits for a member: the compressors on it read their sources' previous block. A track keyed by a return reads it a block late
//! too. Both are fixed by the project, so playback and export agree.
//!
//! Latency: a source reaches its tap as late as its own latency (and a return as late as
//! the tracks' compensation before it); the reader's sound reaches its compressor as late
//! as its instrument and the plugin effects before it. The earlier of the two waits for the
//! later: the key is delayed, or the reader's sound before the compressor, which then counts
//! in the reader's latency. Nothing of this exists without a sidechain, so a compressor
//! without one sounds bit for bit as before.

use crate::latency::Delay;
use crate::plugin::PluginSlots;
use crate::render::INTERNAL_BLOCK_FRAMES;
use justice_core::{Project, TrackKind};

/// One compressor's sidechain, as planned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkSpec {
    /// The compressor's place in its track's effects.
    pub unit: usize,
    /// The source track's place in the project.
    pub source: usize,
    /// Frames the key waits.
    pub key_delay: u32,
    /// Frames the reader's sound waits before the compressor.
    pub pre_delay: u32,
}

/// The project's sidechains: the order tracks render in, each track's links and the latency
/// they add to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Track places in render order: tracks, then returns.
    pub order: Vec<usize>,
    /// Each track's compressors with a sidechain, by track place.
    pub links: Vec<Vec<LinkSpec>>,
    /// Frames of latency each track's sidechains add, by track place.
    pub extra: Vec<u32>,
    /// How late each group's input is, by track place: as late as its slowest member (0 for
    /// other tracks).
    pub input: Vec<u32>,
    /// Which tracks are read as a sidechain, by track place.
    pub sources: Vec<bool>,
}

impl Plan {
    /// Whether there is no sidechain at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.links.iter().all(Vec::is_empty)
    }
}

/// How late a track's instrument and its plugin effects before effect `unit` are.
fn latency_before(project: &Project, index: usize, unit: usize, plugins: &PluginSlots) -> u32 {
    let track = &project.tracks[index];
    let instrument = plugins.get(&(track.id, None)).map_or(0, |slot| {
        slot.latency()
            .saturating_add(crate::plugin::INSTRUMENT_LATENCY)
    });
    track.effects[..unit]
        .iter()
        .filter(|effect| effect.enabled)
        .filter_map(|effect| plugins.get(&(track.id, Some(effect.id))))
        .map(crate::plugin::PluginSlot::latency)
        .fold(instrument, u32::saturating_add)
}

/// Each enabled effect with a sidechain to another track that exists: (reader place,
/// unit, source place).
fn keys(project: &Project) -> Vec<(usize, usize, usize)> {
    let mut keys = Vec::new();
    for (reader, track) in project.tracks.iter().enumerate() {
        for (unit, effect) in track.effects.iter().enumerate() {
            let Some(id) = effect.kind.sidechain().filter(|_| effect.enabled) else {
                continue;
            };
            if let Some(source) = project.tracks.iter().position(|track| track.id == id)
                && source != reader
            {
                keys.push((reader, unit, source));
            }
        }
    }
    keys
}

/// Each track that plays into a group: (its place, the group's place).
fn members(project: &Project) -> Vec<(usize, usize)> {
    project
        .tracks
        .iter()
        .enumerate()
        .filter_map(|(index, track)| Some((index, crate::sends::group_place(project, track)?)))
        .collect()
}

/// The render order: tracks before returns; within each, every source before its readers
/// and every track before the returns it sends to, a loop broken at the lowest track id.
#[must_use]
pub fn order(project: &Project) -> Vec<usize> {
    let count = project.tracks.len();
    let is_bus = |index: usize| project.tracks[index].kind == TrackKind::Bus;
    // Edges that keep their order: a source before its reader, of the same kind (a track
    // keyed by a return reads it late).
    let mut edges: Vec<(usize, usize)> = keys(project)
        .into_iter()
        .map(|(reader, _, source)| (source, reader))
        .filter(|&(source, reader)| is_bus(source) == is_bus(reader))
        .collect();
    // A member before its group.
    let members: Vec<(usize, usize)> = members(project);
    edges.extend(&members);
    edges.sort_unstable();
    edges.dedup();
    let mut order = Vec::with_capacity(count);
    for bus in [false, true] {
        let mut left: Vec<usize> = (0..count).filter(|&index| is_bus(index) == bus).collect();
        let mut edges: Vec<(usize, usize)> = edges
            .iter()
            .copied()
            .filter(|&(from, _)| is_bus(from) == bus)
            .collect();
        while !left.is_empty() {
            let ready = left
                .iter()
                .position(|&node| !edges.iter().any(|&(_, to)| to == node));
            let at = ready.unwrap_or_else(|| {
                // A loop: the remaining track with the lowest id goes next, its sources late.
                // Not a group before its members: their sound would be lost, not late.
                (0..left.len())
                    .filter(|&at| {
                        !members
                            .iter()
                            .any(|&(from, to)| to == left[at] && left.contains(&from))
                    })
                    .min_by_key(|&at| project.tracks[left[at]].id.get())
                    .unwrap_or(0)
            });
            let node = left.remove(at);
            edges.retain(|&(from, to)| from != node && to != node);
            order.push(node);
        }
    }
    order
}

/// The project's sidechain plan with these plugins.
#[must_use]
pub fn plan(project: &Project, plugins: &PluginSlots) -> Plan {
    let count = project.tracks.len();
    let keys = keys(project);
    let members = members(project);
    let plain = keys.is_empty() && members.is_empty();
    let mut plan = Plan {
        order: if plain {
            (0..count)
                .filter(|&index| project.tracks[index].kind != TrackKind::Bus)
                .chain((0..count).filter(|&index| project.tracks[index].kind == TrackKind::Bus))
                .collect()
        } else {
            order(project)
        },
        links: vec![Vec::new(); count],
        extra: vec![0; count],
        input: vec![0; count],
        sources: vec![false; count],
    };
    if plain {
        return plan;
    }
    let own: Vec<u32> = project
        .tracks
        .iter()
        .map(|track| crate::latency::track_latency(track, plugins))
        .collect();
    let is_bus = |index: usize| project.tracks[index].kind == TrackKind::Bus;
    let place: Vec<usize> = {
        let mut place = vec![0; count];
        for (at, &index) in plan.order.iter().enumerate() {
            place[index] = at;
        }
        place
    };
    // The tracks' compensation before the returns (sends wait for the slowest track),
    // counted with their sidechains as tracks are planned.
    let mut done = vec![false; count];
    for &reader in &plan.order {
        plan.input[reader] = members
            .iter()
            .filter(|&&(_, group)| group == reader)
            .map(|&(member, _)| own[member] + plan.extra[member] + plan.input[member])
            .max()
            .unwrap_or(0);
        // Returns hear the tracks after the slowest of them.
        let tracks_late = (0..count)
            .filter(|&index| !is_bus(index))
            .map(|index| own[index] + plan.extra[index] + plan.input[index])
            .max()
            .unwrap_or(0);
        let mut added = 0;
        for &(_, unit, source) in keys.iter().filter(|key| key.0 == reader) {
            let late = !done[source] || place[source] > place[reader];
            let source_late = own[source]
                + plan.extra[source]
                + plan.input[source]
                + if is_bus(source) { tracks_late } else { 0 }
                + if late {
                    INTERNAL_BLOCK_FRAMES as u32
                } else {
                    0
                };
            let reader_late = latency_before(project, reader, unit, plugins)
                + plan.input[reader]
                + added
                + if is_bus(reader) { tracks_late } else { 0 };
            let (key_delay, pre_delay) = if source_late > reader_late {
                (0, source_late - reader_late)
            } else {
                (reader_late - source_late, 0)
            };
            added += pre_delay;
            plan.sources[source] = true;
            plan.links[reader].push(LinkSpec {
                unit,
                source,
                key_delay,
                pre_delay,
            });
        }
        plan.extra[reader] = added;
        done[reader] = true;
    }
    plan
}

/// A compressor's sidechain, running: its delays and a block of key to delay in place.
/// Built off the audio thread; nothing in it allocates while it runs.
#[derive(Clone, Debug)]
pub struct Link {
    pub unit: usize,
    pub source: usize,
    pub key_delay: Delay,
    pub pre_delay: Delay,
    pub scratch: [Vec<f32>; 2],
}

impl Link {
    #[must_use]
    pub fn new(spec: LinkSpec) -> Self {
        Self {
            unit: spec.unit,
            source: spec.source,
            key_delay: Delay::new(spec.key_delay),
            pre_delay: Delay::new(spec.pre_delay),
            scratch: [
                vec![0.0; INTERNAL_BLOCK_FRAMES],
                vec![0.0; INTERNAL_BLOCK_FRAMES],
            ],
        }
    }
}

/// The running links of each track.
#[must_use]
pub fn links(plan: &Plan) -> Vec<Vec<Link>> {
    plan.links
        .iter()
        .map(|specs| specs.iter().copied().map(Link::new).collect())
        .collect()
}

/// The sources' sound this block, after their effects and before their volume, by track
/// place; only sources have room.
#[derive(Clone, Debug, Default)]
pub struct KeyBank {
    bufs: Vec<Option<[Vec<f32>; 2]>>,
}

impl KeyBank {
    /// Room for the plan's sources (allocates: off the audio thread).
    #[must_use]
    pub fn new(plan: &Plan) -> Self {
        Self {
            bufs: plan
                .sources
                .iter()
                .map(|&source| {
                    source.then(|| {
                        [
                            vec![0.0; INTERNAL_BLOCK_FRAMES],
                            vec![0.0; INTERNAL_BLOCK_FRAMES],
                        ]
                    })
                })
                .collect(),
        }
    }

    /// Keeps track `index`'s sound for its readers, if it is a source.
    pub fn write(&mut self, index: usize, source: [&[f32]; 2]) {
        if let Some(Some([left, right])) = self.bufs.get_mut(index) {
            let frames = source[0].len().min(left.len());
            left[..frames].copy_from_slice(&source[0][..frames]);
            right[..frames].copy_from_slice(&source[1][..frames]);
        }
    }

    /// Track `index` is silent this block.
    pub fn silence(&mut self, index: usize, frames: usize) {
        if let Some(Some([left, right])) = self.bufs.get_mut(index) {
            let frames = frames.min(left.len());
            left[..frames].fill(0.0);
            right[..frames].fill(0.0);
        }
    }

    /// Track `index`'s sound as last written.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<[&[f32]; 2]> {
        self.bufs
            .get(index)?
            .as_ref()
            .map(|[left, right]| [&left[..], &right[..]])
    }
}

/// A track's links and the bank they read, for its effect chain.
pub struct Keys<'a> {
    pub links: &'a mut [Link],
    pub bank: &'a KeyBank,
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{
        CompressorSettings, Effect, EffectId, EffectKind, SampleRate, Tempo, Track, TrackId,
    };
    use std::sync::Arc;

    fn keyed(id: u64, kind: TrackKind, key: Option<u64>) -> Track {
        let mut track = Track::new(TrackId::new(id), "T", kind);
        track.effects.push(Effect::new(
            EffectId::new(id * 10),
            EffectKind::Compressor(CompressorSettings {
                sidechain: key.map(TrackId::new),
                ..CompressorSettings::default()
            }),
        ));
        track
    }

    fn project(tracks: Vec<Track>) -> Project {
        let mut project = Project::new(
            "Keys",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        project.tracks = tracks.into_iter().map(Arc::new).collect();
        project
    }

    #[test]
    fn a_source_renders_before_its_reader_and_tracks_before_returns() {
        // Bass (1) keyed by Kick (2), listed after it; a return (3) keyed by the bass.
        let song = project(vec![
            keyed(1, TrackKind::Instrument, Some(2)),
            keyed(2, TrackKind::Instrument, None),
            keyed(3, TrackKind::Bus, Some(1)),
        ]);
        assert_eq!(order(&song), [1, 0, 2]);
        let plan = plan(&song, &PluginSlots::new());
        assert_eq!(plan.links[0][0].source, 1);
        assert!(plan.sources[1] && plan.sources[0] && !plan.sources[2]);
        // No plug-ins: nothing waits.
        assert_eq!(
            plan.links[0][0],
            LinkSpec {
                unit: 0,
                source: 1,
                key_delay: 0,
                pre_delay: 0
            }
        );
    }

    #[test]
    fn a_loop_is_broken_at_the_lowest_id() {
        // 5 keys 7 and 7 keys 5: 5 goes first and reads 7 a block late.
        let song = project(vec![
            keyed(7, TrackKind::Instrument, Some(5)),
            keyed(5, TrackKind::Instrument, Some(7)),
        ]);
        assert_eq!(order(&song), [1, 0]);
        let plan = plan(&song, &PluginSlots::new());
        let late = plan.links[1][0];
        assert_eq!(late.source, 0);
        // The late key is a block behind: the reader's sound waits for it, and 7, keyed by
        // 5, waits as long for 5.
        assert_eq!(late.pre_delay, INTERNAL_BLOCK_FRAMES as u32);
        assert_eq!(plan.links[0][0].pre_delay, INTERNAL_BLOCK_FRAMES as u32);
    }

    #[test]
    fn a_group_follows_its_members_even_in_a_loop() {
        // 2 plays into group 1 and is keyed by it: the key is late, never 2's own sound.
        let mut member = keyed(2, TrackKind::Instrument, Some(1));
        member.output = Some(TrackId::new(1));
        let song = project(vec![keyed(1, TrackKind::Group, None), member]);
        assert_eq!(order(&song), [1, 0]);
        let plan = plan(&song, &PluginSlots::new());
        assert_eq!(plan.order, [1, 0]);
        assert_eq!(
            plan.input,
            [INTERNAL_BLOCK_FRAMES as u32, 0],
            "the group waits for its member's wait"
        );
    }

    #[test]
    fn without_a_sidechain_nothing_is_planned() {
        let song = project(vec![
            keyed(1, TrackKind::Instrument, None),
            // A sidechain to a track that is gone counts as none.
            keyed(2, TrackKind::Instrument, Some(99)),
        ]);
        let plan = plan(&song, &PluginSlots::new());
        assert!(plan.is_empty());
        assert_eq!(plan.extra, [0, 0]);
        assert_eq!(plan.order, [0, 1]);
    }
}
