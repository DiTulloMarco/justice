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
