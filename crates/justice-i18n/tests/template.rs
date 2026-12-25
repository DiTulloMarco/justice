//! `languages/justice.pot` lists every text of the interface: `make texts` writes it.

use justice_i18n::Catalog;
use justice_i18n::extract::{Text, texts, unmarked, write_po};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("a folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|kind| kind == "rs") {
            found.push(path);
        }
    }
}

fn all_texts() -> BTreeMap<Text, Vec<String>> {
    let root = root();
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root.join("crates"))
        .expect("crates")
        .flatten()
    {
        let source = entry.path().join("src");
        if entry.file_name() != "justice-i18n" && source.is_dir() {
            sources(&source, &mut files);
        }
    }
    files.sort();
    let mut all: BTreeMap<Text, Vec<String>> = BTreeMap::new();
    for file in files {
        let source = std::fs::read_to_string(&file).expect("a source file");
        let name = file
            .strip_prefix(&root)
            .expect("in the project")
            .display()
            .to_string();
        for text in texts(&source) {
            let places = all.entry(text).or_default();
            if places.last() != Some(&name) {
                places.push(name.clone());
            }
        }
    }
    all
}

/// Longer and accented, with its `{names}` kept: shows what is cut off or not translated.
fn pseudo(text: &str) -> String {
    let mut inside = false;
    let mut out = String::from("[");
    for c in text.chars() {
        inside = (inside || c == '{') && c != '}';
        out.push(match c {
            _ if inside => c,
            'a' => 'á',
            'e' => 'ë',
            'i' => 'ï',
            'o' => 'ö',
            'u' => 'ü',
            _ => c,
        });
    }
    out.push_str(&"~".repeat(text.chars().count() * 3 / 10));
    out.push(']');
    out
}

#[test]
fn the_template_has_every_text() {
    let all = all_texts();
    let header = "Content-Type: text/plain; charset=UTF-8\nLanguage: \nX-Language-Name: \nPlural-Forms: nplurals=2; plural=(n != 1);\n";
    let template = write_po(header, &all, |_| String::new());
    let path = root().join("languages/justice.pot");
    if std::env::var_os("JUSTICE_UPDATE_TEXTS").is_some() {
        std::fs::write(&path, &template).expect("the template is written");
    }
    // Compared without the long text a failed assert_eq would print.
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        current == template,
        "languages/justice.pot is out of date: run `make texts`"
    );

    let header = "Language: qps\nX-Language-Name: Test (longer texts)\nPlural-Forms: nplurals=2; plural=(n != 1);\n";
    let test_language = write_po(header, &all, pseudo);
    let catalog = Catalog::parse(&test_language).expect("the test language is valid");
    assert_eq!(catalog.rejected, Vec::<String>::new());
    assert_eq!(catalog.len(), all.len());
    if let Some(path) = std::env::var_os("JUSTICE_TEST_LANGUAGE") {
        std::fs::write(path, test_language).expect("the test language is written");
    }
}

#[test]
fn every_text_the_interface_shows_is_marked() {
    let mut files = Vec::new();
    sources(&root().join("crates/justice-ui/src"), &mut files);
    let mut missed = Vec::new();
    for file in files {
        let source = std::fs::read_to_string(&file).expect("a source file");
        let name = file.file_name().unwrap_or_default().display().to_string();
        missed.extend(
            unmarked(&source)
                .into_iter()
                .map(|text| format!("{name}: {text}")),
        );
    }
    assert!(
        missed.is_empty(),
        "these texts cannot be translated (docs/translating.md: tr or tr_format!):\n{}",
        missed.join("\n")
    );
}
