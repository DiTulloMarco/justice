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
