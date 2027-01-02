//! The interface's language: which ones there are, and the one in use.
//!
//! Languages come with Justice ([`BUILT_IN`]) or as `.po` files in the `languages` folder of
//! its settings folder, where a translator can try one without building Justice. A file there
//! replaces the built-in language of the same code.

use crate::app::Workspace;
use crate::recovery::AppSettings;
use crate::text_input::{TextEdit, TextTarget};
use crate::theme;
use crate::theme::Theme;
use crate::widgets;
use gpui::{App, Context, Div, MouseButton, div, prelude::*, px};
use justice_i18n::{Catalog, set_catalog, tr, tr_format};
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

/// Up to this many languages are all listed; more are searched.
const FEW: usize = 8;
/// Letters typed before a search lists anything.
const LEAST_TYPED: usize = 2;

/// The languages the list shows: all when they are `FEW`, else those whose name or code
/// fits `query`; `None` while too little is typed.
fn listed<'a>(languages: &'a [Language], query: &str) -> Option<Vec<&'a Language>> {
    if languages.len() <= FEW {
        return Some(languages.iter().collect());
    }
    let query = query.trim().to_lowercase();
    if query.chars().count() < LEAST_TYPED {
        return None;
    }
    let fits = |language: &&Language| {
        language.name.to_lowercase().contains(&query)
            || language.code.to_lowercase().starts_with(&query)
    };
    Some(languages.iter().filter(fits).collect())
}

impl Workspace {
    pub(crate) fn open_language_list(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        self.language_list_open = true;
        if self.languages.len() > FEW {
            self.text_edit = Some(TextEdit::new(
                TextTarget::LanguageSearch,
                String::new(),
                false,
            ));
        }
        cx.notify();
    }

    pub(crate) fn close_language_list(&mut self, cx: &mut Context<'_, Self>) {
        if !std::mem::take(&mut self.language_list_open) {
            return;
        }
        self.text_edit
            .take_if(|edit| edit.target == TextTarget::LanguageSearch);
        cx.notify();
    }

    /// Enter in the search: the first language that fits.
    pub(crate) fn choose_first_language(&mut self, query: &str, cx: &mut Context<'_, Self>) {
        let first = listed(&self.languages, query)
            .and_then(|fitting| fitting.first().map(|language| language.code.clone()));
        if first.is_some() {
            self.set_language(first, cx);
        }
    }

    /// Preferences > Language: a button with the language in use, and over it, when open,
    /// the list. It opens upwards, as it is the sheet's last setting.
    pub(crate) fn language_chooser(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Div {
        let chosen = self.app_settings.language.as_deref();
        let current = match chosen {
            None => tr("System").to_owned(),
            Some(code) => self
                .languages
                .iter()
                .find(|language| language.code == code)
                .map_or_else(|| code.to_owned(), |language| language.name.clone()),
        };
        let open = self.language_list_open;
        let hover = widgets::mix_over(t.control, t.text, 0.08);
        let button = div()
            .id("prefs-language")
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(28.0))
            .px(px(10.0))
            .rounded(theme::RADIUS)
            .border_1()
            .border_color(if open { t.accent } else { t.border })
            .bg(t.control)
            .hover(move |style| style.bg(hover))
            .cursor_pointer()
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(widgets::line(current)),
            )
            .child(crate::icons::icon(
                crate::icons::Icon::ChevronDown,
                12.0,
                t.text_muted,
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                if this.language_list_open {
                    this.close_language_list(cx);
                } else {
                    this.open_language_list(cx);
                }
            }));
        div()
            .relative()
            .mx(px(16.0))
            .w(px(280.0))
            .child(button)
            .when(open, |chooser| chooser.child(self.language_list(t, cx)))
    }

    fn language_list(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Div {
        let typing = self
            .text_edit
            .as_ref()
            .filter(|edit| edit.target == TextTarget::LanguageSearch);
        let query = typing.map_or("", |edit| edit.text.as_str());
        let fitting = listed(&self.languages, query);
        let hint = match &fitting {
            None => Some(tr("Type the first letters of a language")),
            Some(fitting) if fitting.is_empty() => Some(tr("No language fits")),
            Some(_) => None,
        };
        let system = (
            None,
            tr("System").to_owned(),
            tr("your computer's language"),
        );
        let rows = std::iter::once(system).chain(fitting.into_iter().flatten().map(|language| {
            (
                Some(language.code.clone()),
                language.name.clone(),
                language.code.as_str(),
            )
        }));
        let hover = widgets::mix_over(t.elevated, t.text, 0.08);
        let rows = rows.enumerate().map(|(index, (code, name, detail))| {
            let selected = code == self.app_settings.language;
            div()
                .id(("prefs-language-row", index))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .h(px(26.0))
                .px(px(10.0))
                .text_size(crate::theme::FONT_TEXT)
                .text_color(if selected { t.accent } else { t.text })
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(widgets::line(name)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::theme::FONT_SMALL)
                        .text_color(t.text_muted)
                        .child(detail.to_owned()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_language_list(cx);
                    this.set_language(code.clone(), cx);
                }))
        });
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(32.0))
            // What it lies over takes no clicks, and a press in it does not close it.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .rounded(theme::RADIUS)
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .child(
                div()
                    .id("prefs-language-list")
                    .flex()
                    .flex_col()
                    .max_h(px(240.0))
                    .py(px(4.0))
                    .overflow_y_scroll()
                    .children(rows)
                    .children(hint.map(|hint| {
                        div()
                            .px(px(10.0))
                            .py(px(5.0))
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .child(hint)
                    })),
            )
            // Under the list, so it stays where it is while the list grows and shrinks.
            .when(typing.is_some(), |list| {
                list.child(div().p(px(6.0)).child(self.text_field(
                    t,
                    "prefs-language-search".into(),
                    TextTarget::LanguageSearch,
                    query,
                    typing,
                )))
            })
    }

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
             .po file in {folder} and open Settings → Language again.",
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

    #[test]
    fn few_languages_are_listed_and_many_are_searched() {
        let language = |name: &str, code: &str| Language {
            code: code.to_owned(),
            name: name.to_owned(),
        };
        let mut languages = vec![language("English", "en"), language("Italiano", "it")];
        assert_eq!(listed(&languages, "").map(|l| l.len()), Some(2));
        for (name, code) in [
            ("Deutsch", "de"),
            ("Español", "es"),
            ("Français", "fr"),
            ("Português", "pt"),
            ("Português (Brasil)", "pt_BR"),
            ("Polski", "pl"),
            ("Svenska", "sv"),
        ] {
            languages.push(language(name, code));
        }
        let names = |query: &str| -> Option<Vec<&str>> {
            Some(
                listed(&languages, query)?
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect(),
            )
        };
        assert_eq!(names(""), None);
        assert_eq!(names("i"), None);
        assert_eq!(names("ITA"), Some(vec!["Italiano"]));
        assert_eq!(names("port"), Some(vec!["Português", "Português (Brasil)"]));
        assert_eq!(names("de"), Some(vec!["Deutsch"]));
        assert_eq!(names("xx"), Some(vec![]));
    }
}
