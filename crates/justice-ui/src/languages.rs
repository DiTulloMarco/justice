//! The interface's language: which ones there are, and the one in use.
//!
//! Languages come with Justice ([`BUILT_IN`]) or as `.po` files in the `languages` folder of
//! its settings folder, where a translator can try one without building Justice. A file there
//! replaces the built-in language of the same code.

use crate::app::Workspace;
use crate::recovery::AppSettings;
use crate::theme;
use gpui::{App, Context};
use justice_i18n::{Catalog, set_catalog, tr_format};
use std::path::PathBuf;

/// The `.po` files that come with Justice.
const BUILT_IN: &[&str] = &[];

/// The code of the texts in the source.
pub(crate) const ENGLISH: &str = "en";

/// A language to choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Language {
    /// Such as "it" or `pt_BR`.
    pub code: String,
    /// Its own name for itself.
    pub name: String,
}

/// Where a user's own language files go.
pub(crate) fn folder() -> Option<PathBuf> {
    Some(justice_audio::config_dir()?.join("languages"))
}

/// Every language but English, with the files that could not be read and why.
fn catalogs() -> (Vec<Catalog>, Vec<String>) {
    let mut catalogs: Vec<Catalog> = BUILT_IN
        .iter()
        .filter_map(|source| Catalog::parse(source).ok())
        .collect();
    let mut problems = Vec::new();
    let mut files: Vec<PathBuf> = folder()
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "po"))
        .collect();
    files.sort();
    for path in files {
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let read = std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|source| Catalog::parse(&source).map_err(|error| error.to_string()));
        match read {
            Ok(mut catalog) => {
                if catalog.language.is_empty() {
                    catalog.language = stem;
                }
                catalogs.retain(|other| other.language != catalog.language);
                catalogs.push(catalog);
            }
            Err(error) => problems.push(format!("{stem}.po: {error}")),
        }
    }
    (catalogs, problems)
}

/// The languages to choose from, English first, and the files that could not be read.
pub(crate) fn available() -> (Vec<Language>, Vec<String>) {
    let (catalogs, problems) = catalogs();
    let mut languages = vec![Language {
        code: ENGLISH.to_owned(),
        name: "English".to_owned(),
    }];
    languages.extend(catalogs.into_iter().map(|catalog| Language {
        name: if catalog.name.is_empty() {
            catalog.language.clone()
        } else {
            catalog.name
        },
        code: catalog.language,
    }));
    (languages, problems)
}

/// The system's language, as `it_IT`: the first of the usual variables that is set.
fn system() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

/// Which of `codes` fits `wanted` (`it_IT.UTF-8`): the same region, else the same language.
fn best<'a>(codes: &[&'a str], wanted: &str) -> Option<&'a str> {
    let wanted = wanted
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('-', "_");
    let language = wanted.split('_').next().unwrap_or("");
    let find = |code: &str| codes.iter().copied().find(|c| c.replace('-', "_") == code);
    find(&wanted).or_else(|| find(language))
}

/// Uses the language `chosen`, or the system's when `None`. English when there is no such one.
pub(crate) fn apply(chosen: Option<&str>) {
    let (mut catalogs, _) = catalogs();
    let wanted = chosen.map_or_else(system, str::to_owned);
    let codes: Vec<&str> = catalogs.iter().map(|c| c.language.as_str()).collect();
    let code = best(&codes, &wanted).map(str::to_owned);
    let index = code.and_then(|code| catalogs.iter().position(|c| c.language == code));
    set_catalog(index.map(|index| catalogs.swap_remove(index)));
}

/// Uses the language from the settings, before the window opens.
pub(crate) fn start() {
    apply(AppSettings::load().language.as_deref());
}

impl Workspace {
    /// Preferences > Language; `None` follows the system.
    pub(crate) fn set_language(&mut self, code: Option<String>, cx: &mut Context<'_, Self>) {
        apply(code.as_deref());
        self.app_settings.language = code;
        self.app_settings.save();
        redraw(cx);
        cx.notify();
    }

    /// What Preferences says under the languages.
    pub(crate) fn languages_note(&self) -> String {
        let folder = folder().map_or_else(String::new, |folder| folder.display().to_string());
        let mut note = tr_format!(
            "What is not translated yet shows in English. To add or try a language, put its \
             .po file in {folder} and open Preferences again.",
            folder = folder
        );
        for problem in &self.language_problems {
            note.push('\n');
            note.push_str(&tr_format!("Could not read {problem}", problem = problem));
        }
        note
    }
}

/// Draws every cached region again, as a new theme does: their props hold no language.
fn redraw(cx: &mut App) {
    let theme = theme::active(cx).clone();
    cx.set_global(theme);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_language_finds_its_nearest_translation() {
        let codes = ["it", "pt_BR", "pt"];
        assert_eq!(best(&codes, "it_IT.UTF-8"), Some("it"));
        assert_eq!(best(&codes, "pt_BR.UTF-8"), Some("pt_BR"));
        assert_eq!(best(&codes, "pt-PT"), Some("pt"));
        assert_eq!(best(&codes, "en_US.UTF-8"), None);
        assert_eq!(best(&codes, "C"), None);
        assert_eq!(best(&codes, ""), None);
    }

    #[test]
    fn the_languages_that_come_with_justice_are_whole() {
        for source in BUILT_IN {
            let catalog = Catalog::parse(source).expect("a valid file");
            assert!(!catalog.language.is_empty() && !catalog.name.is_empty());
            assert_eq!(catalog.rejected, Vec::<String>::new());
        }
    }
}
