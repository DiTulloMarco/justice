//! The CLAP host against a real CLAP plugin: one built into this test with `clack-plugin`
//! and handed to the host as if it had been loaded from a bundle.

use clack_plugin::prelude::SinglePluginEntry;
use justice_core::{
    Effect, EffectId, EffectKind, Instrument, PluginDevice, Project, SampleRate, Tempo, Track,
    TrackId,
};
use justice_engine::{PluginEvent, PluginSlots, Transport};
use justice_plugins::{PluginHost, PluginInfo, PluginKind};
use justice_test_plugin::{
    DUCKER_ID, HEARD_BEATS, HEARD_TEMPO, LEVEL, PLUGIN_ID, TestDucker, TestSynth,
};
use std::path::PathBuf;

fn bundle() -> PathBuf {
    PathBuf::from("/test/TestSynth.clap")
}

/// A host that knows the test synth as an installed plugin.
fn host() -> PluginHost {
    let entry = clack_host::prelude::PluginEntry::load_from_clack::<SinglePluginEntry<TestSynth>>(
        c"/test/TestSynth.clap",
    )
    .expect("entry");
    let mut host = PluginHost::new(48_000.0);
    host.insert_entry(bundle(), entry);
    host.set_catalog(vec![PluginInfo {
        id: PLUGIN_ID.into(),
        name: "Test Synth".into(),
        vendor: "Justice".into(),
        version: "1".into(),
        path: bundle(),
        format: justice_plugins::PluginFormat::Clap,
        kind: PluginKind::Instrument,
        features: vec!["instrument".into()],
    }]);
    host
}

fn project(state: Option<String>) -> Project {
    let mut project = Project::new(
        "Plugins",
        SampleRate::new(48_000).expect("rate"),
        Tempo::new(120.0).expect("tempo"),
    );
    let mut device = PluginDevice::new(PLUGIN_ID, "Test Synth");
    device.state = state;
    project
        .tracks
        .push(Track::instrument(TrackId::new(1), "Synth", Instrument::Plugin(device)).into());
    project.next_id = 2;
    project
}

const KEY: (TrackId, Option<justice_core::EffectId>) = (TrackId::new(1), None);

/// Peak of a block from the plugin, with a note held from its start.
/// The test plug-in notes what it hears in statics shared by every test: blocks run one
/// at a time, so a test reads what its own block heard.
static PROCESSING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn peak(slots: &PluginSlots, events: &[PluginEvent]) -> f32 {
    let _serial = PROCESSING.lock().unwrap_or_else(|e| e.into_inner());
    let slot = slots.get(&KEY).expect("slot");
    let mut peak = 0.0_f32;
    let (mut left, mut right) = (vec![0.0; 64], vec![0.0; 64]);
    slot.process(&Transport::default(), events, [&mut left, &mut right]);
    for _ in 0..20 {
        slot.process(&Transport::default(), &[], [&mut left, &mut right]);
        peak = left.iter().chain(&right).fold(peak, |m, s| m.max(s.abs()));
    }
    peak
}

#[test]
fn a_clap_instrument_plays_notes_and_takes_parameter_changes() {
    let mut host = host();
    assert!(host.sync(&project(None)));
    assert!(host.take_errors().is_empty());
    let slots = host.slots();
    let on = PluginEvent::NoteOn {
        frame: 0,
        pitch: 69,
        velocity: 127,
    };
    let quiet = peak(&slots, &[on]);
    // 0.2 × velocity 1 × level 0.5.
    assert!((quiet - 0.1).abs() < 0.01, "{quiet}");

    let params = host.params(KEY);
    assert_eq!(params.len(), 1);
    assert_eq!(params[0].name, "Level");
    assert_eq!(params[0].text, "50 %");
    host.set_param(KEY, LEVEL, 1.0);
    let loud = peak(&slots, &[]);
    assert!((loud - 0.2).abs() < 0.01, "{loud}");

    // A note-off for every key stops it.
    let mut silent = peak(&slots, &[PluginEvent::AllNotesOff]);
    silent = silent.min(peak(&slots, &[]));
    assert_eq!(silent, 0.0);
}

#[test]
fn a_clap_plugin_hears_where_the_song_is() {
    use std::sync::atomic::Ordering;
    let mut host = host();
    host.sync(&project(None));
    let slots = host.slots();
    let slot = slots.get(&KEY).expect("slot");
    let (mut left, mut right) = (vec![0.0; 64], vec![0.0; 64]);
    // 97 BPM, three quarters in.
    let transport = Transport {
        frame: 48_000 * 60 * 3 / 97,
        playing: 1,
        ..Transport::stopped(48_000.0, 97.0, 4, 4)
    };
    let _serial = PROCESSING.lock().unwrap_or_else(|e| e.into_inner());
    slot.process(&transport, &[], [&mut left, &mut right]);
    let tempo = f64::from_bits(HEARD_TEMPO.load(Ordering::Relaxed));
    let beats = f64::from_bits(HEARD_BEATS.load(Ordering::Relaxed));
    assert_eq!(tempo, 97.0);
    assert!((beats - 3.0).abs() < 0.001, "{beats}");
}

#[test]
fn a_plugins_state_is_saved_and_restored() {
    let mut host = host();
    host.sync(&project(None));
    host.set_param(KEY, LEVEL, 0.25);
    peak(&host.slots(), &[]);
    let state = host.state(KEY).expect("state");

    let mut saved = project(None);
    host.store_states(&mut saved);
    match &saved.tracks[0].instrument {
        Some(Instrument::Plugin(device)) => assert_eq!(device.state.as_deref(), Some(&*state)),
        other => panic!("{other:?}"),
    }

    let mut restored = self::host();
    restored.sync(&project(Some(state)));
    assert_eq!(restored.params(KEY)[0].value, 0.25);
}

#[test]
fn a_removed_plugin_stops_and_comes_back_as_it_was() {
    let mut host = host();
    host.sync(&project(None));
    host.set_param(KEY, LEVEL, 0.75);
    peak(&host.slots(), &[]);

    let mut empty = project(None);
    empty.tracks.clear();
    assert!(host.sync(&empty));
    assert!(host.slots().is_empty());
    assert!(!host.is_running(KEY));

    // Undo puts the device back without a saved state: the plugin's last one returns.
    assert!(host.sync(&project(None)));
    assert_eq!(host.params(KEY)[0].value, 0.75);
}

#[test]
fn a_plugin_that_is_not_installed_is_reported_once() {
    let mut host = PluginHost::new(48_000.0);
    let project = project(None);
    assert!(!host.sync(&project));
    assert_eq!(
        host.take_errors(),
        ["Test Synth: Test Synth is not installed"]
    );
    host.sync(&project);
    assert!(host.take_errors().is_empty());
}

#[test]
fn a_new_sample_rate_restarts_plugins_with_their_state() {
    let mut host = host();
    host.sync(&project(None));
    host.set_param(KEY, LEVEL, 0.3);
    peak(&host.slots(), &[]);
    let before = host.slots()[&KEY].id();
    assert!(host.set_sample_rate(44_100.0));
    assert_ne!(host.slots()[&KEY].id(), before);
    assert!((host.params(KEY)[0].value - 0.3).abs() < 1.0e-6);
}

#[test]
fn an_effect_hears_another_track_at_its_sidechain_input() {
    let entry = clack_host::prelude::PluginEntry::load_from_clack::<SinglePluginEntry<TestDucker>>(
        c"/test/TestDucker.clap",
    )
    .expect("entry");
    let path = PathBuf::from("/test/TestDucker.clap");
    let mut host = PluginHost::new(48_000.0);
    host.insert_entry(path.clone(), entry);
    host.set_catalog(vec![PluginInfo {
        id: DUCKER_ID.into(),
        name: "Test Ducker".into(),
        vendor: "Justice".into(),
        version: "1".into(),
        path,
        format: justice_plugins::PluginFormat::Clap,
        kind: PluginKind::Effect,
        features: vec!["audio-effect".into()],
    }]);
    let mut song = project(None);
    let reader = std::sync::Arc::make_mut(&mut song.tracks[0]);
    reader.instrument = None;
    reader.effects.push(Effect::new(
        EffectId::new(5),
        EffectKind::Plugin(PluginDevice::new(DUCKER_ID, "Test Ducker")),
    ));
    assert!(host.sync(&song));
    assert!(host.take_errors().is_empty());
    let key = (TrackId::new(1), Some(EffectId::new(5)));
    assert!(host.has_sidechain(key) && !host.has_sidechain(KEY));
    let slots = host.slots();
    let slot = slots.get(&key).expect("slot");
    let (mut left, mut right) = (vec![0.5; 64], vec![0.25; 64]);
    let side = [vec![0.125; 64], vec![0.5; 64]];
    let transport = Transport::default();
    slot.process_keyed(
        &transport,
        &[],
        [&mut left, &mut right],
        [&side[0], &side[1]],
    );
    assert!(left.iter().all(|s| *s == 0.375) && right.iter().all(|s| *s == -0.25));
    // Without a sidechain the next block hears silence there, not the last one's sound.
    left.fill(0.5);
    right.fill(0.25);
    slot.process(&transport, &[], [&mut left, &mut right]);
    assert!(left.iter().all(|s| *s == 0.5) && right.iter().all(|s| *s == 0.25));
}
