//! End-to-end tests for the `justice` command-line interface.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::tempdir;

fn justice() -> Command {
    Command::cargo_bin("justice").expect("binary builds")
}

#[test]
fn new_creates_project_folder_and_document() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Song");

    justice()
        .args(["new", root.to_str().expect("utf-8 path")])
        .assert()
        .success()
        .stdout(predicate::str::contains("Created"));

    assert!(root.join("Song.jstc").is_file());
    for asset in ["samples", "renders", "backups", "cache"] {
        assert!(root.join(asset).is_dir(), "{asset} missing");
    }
}

#[test]
fn new_demo_contains_tracks() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Demo");

    justice()
        .args(["new", root.to_str().expect("utf-8 path"), "--demo"])
        .assert()
        .success()
        .stdout(predicate::str::contains("tracks: 3"));

    justice()
        .args(["info", root.to_str().expect("utf-8 path")])
        .assert()
        .success()
        .stdout(predicate::str::contains("Lead"))
        .stdout(predicate::str::contains("Bass"))
        .stdout(predicate::str::contains("Pad"));
}

#[test]
fn info_reports_tempo_and_sample_rate() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Song");

    justice()
        .args([
            "new",
            root.to_str().expect("utf-8 path"),
            "--tempo",
            "128",
            "--sample-rate",
            "44100",
        ])
        .assert()
        .success();

    justice()
        .args(["info", root.to_str().expect("utf-8 path")])
        .assert()
        .success()
        .stdout(predicate::str::contains("128.00 BPM"))
        .stdout(predicate::str::contains("44100 Hz"));
}

#[test]
fn render_writes_a_wav_file() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Song");
    let wav = directory.path().join("out.wav");

    justice()
        .args(["new", root.to_str().expect("utf-8 path"), "--demo"])
        .assert()
        .success();

    justice()
        .args([
            "render",
            root.to_str().expect("utf-8 path"),
            "--output",
            wav.to_str().expect("utf-8 path"),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Rendered"));

    let metadata = fs::metadata(&wav).expect("wav exists");
    assert!(metadata.len() > 44, "wav should contain audio data");
}

#[test]
fn render_defaults_to_the_renders_folder() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Song");

    justice()
        .args(["new", root.to_str().expect("utf-8 path"), "--demo"])
        .assert()
        .success();

    justice()
        .args(["render", root.to_str().expect("utf-8 path")])
        .assert()
        .success();

    assert!(root.join("renders").join("Song.wav").is_file());
}

#[test]
fn duplicate_new_is_rejected() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Song");

    justice()
        .args(["new", root.to_str().expect("utf-8 path")])
        .assert()
        .success();

    justice()
        .args(["new", root.to_str().expect("utf-8 path")])
        .assert()
        .failure()
        .stderr(predicate::str::contains("could not create project"));
}

#[test]
fn render_missing_project_is_rejected() {
    let directory = tempdir().expect("tempdir");
    let missing = directory.path().join("Missing");

    justice()
        .args(["render", missing.to_str().expect("utf-8 path")])
        .assert()
        .failure()
        .stderr(predicate::str::contains("could not open project"));
}

#[test]
fn invalid_tempo_is_rejected() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Song");

    justice()
        .args(["new", root.to_str().expect("utf-8 path"), "--tempo", "0"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid tempo"));
}

#[test]
fn plugins_scans_the_clap_path_and_reports_bundles_that_fail() {
    let directory = tempdir().expect("tempdir");
    let plugins = directory.path().join("clap");
    fs::create_dir_all(&plugins).expect("mkdir");
    fs::write(plugins.join("Broken.clap"), b"not a library").expect("write");

    let output = justice()
        .args(["plugins", "--json"])
        .env("CLAP_PATH", &plugins)
        .env("HOME", directory.path())
        .env("XDG_CACHE_HOME", directory.path().join("cache"))
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&output).expect("json");
    // The system's own plugins (/usr/lib/clap) are scanned too: look only at this bundle.
    let broken = plugins.join("Broken.clap");
    let broken = broken.to_str().expect("utf-8 path");
    let failed = report["failed"].as_array().expect("failed");
    assert_eq!(
        failed.iter().filter(|entry| entry[0] == broken).count(),
        1,
        "{failed:?}"
    );
    let found = report["plugins"].as_array().expect("plugins");
    assert!(found.iter().all(|plugin| plugin["path"] != broken));
    assert!(
        directory
            .path()
            .join("cache/justice/plugins.json")
            .is_file()
    );
}

#[test]
fn render_plays_a_missing_plugin_as_silence_and_says_so() {
    let directory = tempdir().expect("tempdir");
    let root = directory.path().join("Song");
    justice()
        .args(["new", root.to_str().expect("utf-8 path"), "--demo"])
        .assert()
        .success();
    let document = root.join("Song.jstc");
    let mut project: serde_json::Value =
        serde_json::from_slice(&fs::read(&document).expect("read")).expect("json");
    project["project"]["tracks"][0]["instrument"] = serde_json::json!({
        "type": "plugin",
        "plugin_id": "org.example.missing",
        "name": "Missing Synth",
    });
    fs::write(&document, serde_json::to_vec(&project).expect("json")).expect("write");

    justice()
        .args(["render", root.to_str().expect("utf-8 path")])
        .env("CLAP_PATH", directory.path().join("none"))
        .env("HOME", directory.path())
        .env("XDG_CACHE_HOME", directory.path().join("cache"))
        .assert()
        .success()
        .stderr(predicate::str::contains("Missing Synth is not installed"));
}

/// The test synth (`justice-test-plugin`) as a CLAP bundle in `folder`, from the build.
fn install_test_synth(folder: &std::path::Path) {
    let program = std::path::PathBuf::from(env!("CARGO_BIN_EXE_justice"));
    let deps = program.parent().expect("target folder").join("deps");
    let library = deps.join("libjustice_test_plugin.so");
    assert!(
        library.is_file(),
        "build justice-test-plugin first: {}",
        library.display()
    );
    fs::create_dir_all(folder).expect("clap folder");
    fs::copy(&library, folder.join("TestSynth.clap")).expect("copy the test synth");
}

/// A demo project whose Bass track plays the test synth, plus `extra` notes on it.
fn test_synth_song(root: &std::path::Path, extra: &[serde_json::Value]) {
    justice()
        .args(["new", root.to_str().expect("utf-8 path"), "--demo"])
        .assert()
        .success();
    let document = root.join(format!(
        "{}.jstc",
        root.file_name().expect("name").to_string_lossy()
    ));
    let mut project: serde_json::Value =
        serde_json::from_slice(&fs::read(&document).expect("read")).expect("json");
    let tracks = project["project"]["tracks"].as_array_mut().expect("tracks");
    let bass = tracks
        .iter_mut()
        .find(|track| track["name"] == "Bass")
        .expect("a Bass track");
    bass["instrument"] = serde_json::json!({
        "type": "plugin",
        "format": "clap",
        "plugin_id": "org.justice.test-synth",
        "name": "Test Synth",
    });
    let notes = bass["clips"][0]["notes"].as_array_mut().expect("notes");
    notes.extend(extra.iter().cloned());
    project["project"]["next_id"] = serde_json::json!(100_000);
    fs::write(&document, serde_json::to_vec(&project).expect("json")).expect("write");
}

fn render_frames(
    directory: &std::path::Path,
    root: &std::path::Path,
    output: &std::path::Path,
    in_process: bool,
) -> Vec<u8> {
    let mut command = justice();
    command
        .args(["render", root.to_str().expect("utf-8 path"), "-o"])
        .arg(output)
        .env("CLAP_PATH", directory.join("clap"))
        .env("HOME", directory)
        .env("XDG_CACHE_HOME", directory.join("cache"));
    if in_process {
        command.env("JUSTICE_PLUGINS_IN_PROCESS", "1");
    } else {
        command.env_remove("JUSTICE_PLUGINS_IN_PROCESS");
    }
    command.assert().success();
    let bytes = fs::read(output).expect("rendered file");
    // The samples, after the 44-byte header Justice writes.
    bytes[44..].to_vec()
}

#[test]
fn a_plugin_in_its_helper_process_sounds_as_in_justice_itself() {
    let directory = tempdir().expect("tempdir");
    install_test_synth(&directory.path().join("clap"));
    let root = directory.path().join("Song");
    test_synth_song(&root, &[]);
    let helper = render_frames(
        directory.path(),
        &root,
        &directory.path().join("a.wav"),
        false,
    );
    let local = render_frames(
        directory.path(),
        &root,
        &directory.path().join("b.wav"),
        true,
    );
    assert_eq!(helper.len(), local.len());
    assert!(
        helper == local,
        "the helper's render differs from the in-process one"
    );
    assert!(helper.iter().any(|byte| *byte != 0), "silent render");
}

#[test]
fn a_plugin_that_crashes_takes_only_its_helper_down() {
    let directory = tempdir().expect("tempdir");
    install_test_synth(&directory.path().join("clap"));
    let clean = directory.path().join("Clean");
    test_synth_song(&clean, &[]);
    // The test synth aborts its process on key 0; here at 4 s (tick 7680 at 120 BPM).
    let crash = directory.path().join("Crash");
    test_synth_song(
        &crash,
        &[serde_json::json!({
            "id": 99_999, "pitch": 0, "velocity": 100, "start_tick": 7680, "duration_ticks": 100
        })],
    );
    let expected = render_frames(
        directory.path(),
        &clean,
        &directory.path().join("a.wav"),
        false,
    );
    let crashed = render_frames(
        directory.path(),
        &crash,
        &directory.path().join("b.wav"),
        false,
    );
    assert_eq!(expected.len(), crashed.len());
    // Up to the crash the song is the same; after it the synth is silent.
    let crash_byte = 4 * 48_000 * 2 * 3;
    assert!(expected[..crash_byte] == crashed[..crash_byte]);
    assert!(expected[crash_byte..] != crashed[crash_byte..]);
}
