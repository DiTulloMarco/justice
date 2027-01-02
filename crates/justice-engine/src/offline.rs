//! Offline rendering entry points.

use crate::error::EngineError;
use crate::render::{RenderedAudio, Renderer};
use justice_core::{Project, seconds_to_frames};
use std::path::Path;

/// Renders a project offline, including `tail_seconds` of release after the last clip.
/// Sample paths relative to a project folder are not found: see [`render_project_folder`].
pub fn render_offline(project: &Project, tail_seconds: f64) -> Result<RenderedAudio, EngineError> {
    render_project_folder(project, None, tail_seconds)
}

/// Renders a project offline, reading sample paths relative to `folder`, the project's.
pub fn render_project_folder(
    project: &Project,
    folder: Option<&Path>,
    tail_seconds: f64,
) -> Result<RenderedAudio, EngineError> {
    let duration_frames = project
        .tempo_map()
        .tick_to_frame(project.duration_ticks(), project.sample_rate);
    let tail_frames = seconds_to_frames(tail_seconds.max(0.0), project.sample_rate);
    let total = duration_frames.saturating_add(tail_frames);
    let mut renderer = Renderer::with_sample_folder(project, total, folder.map(Path::to_path_buf))?;
    renderer.render()
}

/// [`render_project_folder`], playing plugin devices through `plugins`.
pub fn render_with_plugins(
    project: &Project,
    folder: Option<&Path>,
    tail_seconds: f64,
    plugins: &crate::plugin::PluginSlots,
) -> Result<RenderedAudio, EngineError> {
    let duration_frames = project
        .tempo_map()
        .tick_to_frame(project.duration_ticks(), project.sample_rate);
    let tail_frames = seconds_to_frames(tail_seconds.max(0.0), project.sample_rate);
    let total = duration_frames.saturating_add(tail_frames);
    let mut renderer =
        Renderer::with_plugins(project, total, folder.map(Path::to_path_buf), plugins)?;
    renderer.render()
}

/// The longest sound after the song's end that [`record_track`] keeps.
const RECORD_TAIL_SECONDS: f64 = 10.0;

/// Records the sound of `track` alone, before its volume, pan and sends, from the song's start
/// until it falls silent: what freezing and bouncing play in its place. With `clips`, only
/// those of its clips sound.
pub fn record_track(
    project: &Project,
    track: justice_core::TrackId,
    clips: Option<&std::collections::BTreeSet<justice_core::ClipId>>,
    folder: Option<&Path>,
    plugins: &crate::plugin::PluginSlots,
) -> Result<RenderedAudio, EngineError> {
    let alone = justice_core::freeze::alone(project, track, clips);
    let mut audio = render_with_plugins(&alone, folder, RECORD_TAIL_SECONDS, plugins)?;
    // A centred track plays at cos 45°, and so will the recording.
    let (centre, _) = justice_dsp::math::equal_power_pan(0.0);
    for sample in &mut audio.samples {
        *sample /= centre;
    }
    // Under -120 dB nothing is heard, not even turned up.
    let end = audio
        .samples
        .chunks_exact(2)
        .rposition(|pair| pair.iter().any(|sample| sample.abs() > 1.0e-6))
        .map_or(0, |last| last as u64 + 1);
    Ok(audio.frames(0, end))
}

/// Renders exactly `total_frames` frames offline.
pub fn render_offline_frames(
    project: &Project,
    total_frames: u64,
) -> Result<RenderedAudio, EngineError> {
    let mut renderer = Renderer::new(project, total_frames)?;
    renderer.render()
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{SampleRate, Tempo, demo_project};
    use justice_testkit::{all_finite, is_silent};

    #[test]
    fn demo_renders_cleanly() {
        let project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        );
        let audio = render_offline(&project, 0.25).expect("render");

        assert!(audio.stats.frames > 0);
        assert!(audio.stats.seconds > 7.0);
        assert_eq!(audio.stats.nan_samples, 0);
        assert!(audio.stats.peak <= 1.0);
        assert!(audio.stats.rms > 0.001);
        assert!(all_finite(&audio.samples));
        assert_eq!(audio.samples.len(), audio.stats.frames as usize * 2);
    }

    #[test]
    fn rendering_is_deterministic() {
        let project = demo_project(
            "Demo",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(124.0).expect("tempo"),
        );
        let a = render_offline(&project, 0.1).expect("render a");
        let b = render_offline(&project, 0.1).expect("render b");
        assert_eq!(a.samples, b.samples);
        assert_eq!(a.stats.frames, b.stats.frames);
        assert_eq!(a.stats.peak, b.stats.peak);
    }

    #[test]
    fn silence_before_the_first_note() {
        use justice_core::{
            Clip, ClipId, Instrument, MidiClip, Note, NoteId, SubtractiveSettings, Track, TrackId,
        };

        let sample_rate = SampleRate::new(48_000).expect("sample rate");
        let tempo = Tempo::new(120.0).expect("tempo");
        let mut project = Project::new("Silence", sample_rate, tempo);
        let mut track = Track::instrument(
            TrackId::new(1),
            "Lead",
            Instrument::Subtractive(SubtractiveSettings::default()),
        );
        let mut clip = MidiClip::new(ClipId::new(2), "Clip", 3_840, 3_840);
        std::sync::Arc::make_mut(&mut clip.notes).push(Note::new(
            NoteId::new(3),
            69,
            100,
            0,
            1_920,
        ));
        track.clips.push(Clip::Midi(clip));
        project.tracks.push(track.into());
        project.next_id = 4;

        let first_note_frame = justice_core::ticks_to_frames(3_840, sample_rate, tempo) as usize;
        let audio =
            render_offline_frames(&project, first_note_frame as u64 + 24_000).expect("render");

        let before = &audio.samples[..first_note_frame * 2];
        let after = &audio.samples[first_note_frame * 2..];
        assert!(is_silent(before, 1.0e-7));
        assert!(!is_silent(after, 1.0e-5));
    }

    #[test]
    fn a_frozen_song_sounds_as_it_did() {
        use justice_core::{AudioClip, ClipId, Effect, EffectId, EffectKind, freeze::Frozen};
        let rate = SampleRate::new(48_000).expect("sample rate");
        let mut project = demo_project("Freeze", rate, Tempo::new(120.0).expect("tempo"));
        let folder = tempfile::tempdir().expect("a folder");
        let effect = EffectId::new(project.alloc_id());
        for (index, track) in project.tracks.iter_mut().enumerate() {
            let track = std::sync::Arc::make_mut(track);
            track.volume_db = -4.0;
            track.pan = if index == 0 { -0.4 } else { 0.3 };
            if index == 0 {
                let kind = EffectKind::Saturation(justice_core::SaturationSettings::default());
                track.effects.push(Effect::new(effect, kind));
            }
        }
        std::fs::create_dir_all(folder.path().join("samples/frozen")).expect("made");
        let tail = 2.0;
        let before = render_project_folder(&project, Some(folder.path()), tail).expect("render");

        let plugins = crate::plugin::PluginSlots::new();
        for index in 0..project.tracks.len() {
            let id = project.tracks[index].id;
            let audio =
                record_track(&project, id, None, Some(folder.path()), &plugins).expect("recorded");
            let name = format!("samples/frozen/{index}.wav");
            crate::write_audio(
                folder.path().join(&name),
                &audio,
                crate::ExportFormat::WavFloat,
            )
            .expect("written");
            let map = project.tempo_map();
            let length = map.frame_to_tick(audio.stats.frames, rate) + 1;
            let clip = AudioClip::new(ClipId::new(project.alloc_id()), "F", 0, length, &name);
            std::sync::Arc::make_mut(&mut project.tracks[index]).frozen =
                Some(Box::new(Frozen { clip, mark: 0 }));
        }
        let after = render_project_folder(&project, Some(folder.path()), tail).expect("render");
        assert!(before.stats.peak > 0.05);
        let apart = before
            .samples
            .iter()
            .zip(&after.samples)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(apart < 2.0e-5, "{apart}");
    }

    #[test]
    fn empty_project_renders_silence() {
        let project = Project::new(
            "Empty",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let audio = render_offline(&project, 0.0).expect("render");
        assert!(audio.samples.is_empty());
        assert_eq!(audio.stats.nan_samples, 0);
    }
}
