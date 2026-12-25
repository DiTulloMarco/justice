//! A project made before the drum kit had pan, mute, solo and choke groups, and before
//! clips had swing, renders byte for byte as it did: the hash below was taken from the
//! render before those were added.

use justice_core::{
    Clip, ClipId, DrumPad, DrumSettings, DrumSound, Instrument, MidiClip, Note, NoteId, SampleRate,
    Tempo, Track, TrackId, demo_project,
};
use justice_engine::Renderer;
use std::sync::Arc;

/// FNV-1a over the samples' bits.
fn hash(samples: &[f32]) -> u64 {
    samples.iter().fold(0xcbf2_9ce4_8422_2325, |hash, sample| {
        sample
            .to_bits()
            .to_le_bytes()
            .iter()
            .fold(hash, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
            })
    })
}

#[test]
fn an_older_project_renders_byte_for_byte_as_before() {
    let mut project = demo_project(
        "Old",
        SampleRate::new(48_000).expect("rate"),
        Tempo::new(124.0).expect("tempo"),
    );
    // The kit as it was saved before choke groups: every pad on its own.
    for track in &mut project.tracks {
        let track = Arc::make_mut(track);
        if let Some(Instrument::Drums(_)) = track.instrument {
            track.instrument = Some(Instrument::Drums(DrumSettings {
                pads: DrumSound::ALL.into_iter().map(DrumPad::new).collect(),
                choke_groups: false,
            }));
        }
    }
    // A drum track too: every sound, an open hat choked by closed ones, on sixteenths.
    let kit = DrumSettings {
        pads: DrumSound::ALL.into_iter().map(DrumPad::new).collect(),
        choke_groups: false,
    };
    let mut drums = Track::instrument(TrackId::new(9_000), "Drums", Instrument::Drums(kit));
    let mut clip = MidiClip::new(ClipId::new(9_001), "Beat", 0, 4 * 3_840);
    let notes = Arc::make_mut(&mut clip.notes);
    for step in 0..64_u64 {
        let sound = match step % 8 {
            0 => DrumSound::Kick,
            2 => DrumSound::OpenHat,
            3 => DrumSound::ClosedHat,
            4 => DrumSound::Snare,
            5 => DrumSound::Rim,
            6 => DrumSound::Clap,
            _ if step % 16 == 7 => DrumSound::LowTom,
            _ => DrumSound::HighTom,
        };
        notes.push(Note::new(
            NoteId::new(9_100 + step),
            sound.pitch(),
            60 + (step % 5 * 15) as u8,
            step * 240,
            240,
        ));
    }
    drums.clips.push(Clip::Midi(clip));
    project.tracks.push(Arc::new(drums));
    project.next_id = project.next_id.max(9_200);
    let mut renderer = Renderer::new(&project, 48_000 * 8).expect("renderer");
    let audio = renderer.render().expect("render");
    assert_eq!(
        hash(&audio.samples),
        OLD_HASH,
        "{:#x}",
        hash(&audio.samples)
    );
}

const OLD_HASH: u64 = 0x972f_2668_e661_0e4e;
