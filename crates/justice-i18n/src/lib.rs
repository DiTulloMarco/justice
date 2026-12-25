//! Justice's interface in other languages.
//!
//! The English text in the code is the key: [`tr`] gives its translation, or the English
//! itself when there is none, so a half-finished language is usable and a text can never go
//! missing. Translations are gettext `.po` files, which translators edit with Poedit,
//! Weblate or a text editor, without building Justice.
//!
//! ```
//! use justice_i18n::{tr, tr_format, tr_plural};
//! assert_eq!(tr("Save"), "Save");
//! assert_eq!(tr_format!("Undo {step}", step = "Draw Note"), "Undo Draw Note");
//! assert_eq!(tr_plural!("{n} clip", "{n} clips", 3), "3 clips");
//! ```

pub mod extract;
mod plural;
mod po;

pub use po::{Catalog, PoError};

use std::fmt::Display;
use std::sync::RwLock;

/// The language in use. Catalogs are kept for the life of the program: a language is chosen a
/// few times at most, and texts can then be handed out as `&'static str`.
static CURRENT: RwLock<Option<&'static Catalog>> = RwLock::new(None);

/// Uses `catalog` from now on; `None` is English.
pub fn set_catalog(catalog: Option<Catalog>) {
    let catalog = catalog.map(|catalog| &*Box::leak(Box::new(catalog)));
    *CURRENT
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = catalog;
}

fn current() -> Option<&'static Catalog> {
    *CURRENT
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `text` in the language in use.
#[must_use]
pub fn tr(text: &'static str) -> &'static str {
    current()
        .and_then(|catalog| catalog.get(None, text))
        .unwrap_or(text)
}

/// [`tr`] for a text that was stored or sent in English, and marked with [`msg`] where it was
/// written: as it is when there is no such text.
#[must_use]
pub fn tr_stored(text: &str) -> &str {
    current()
        .and_then(|catalog| catalog.get(None, text))
        .unwrap_or(text)
}

/// The English of a text in the language in use, so that a search finds both.
#[must_use]
pub fn english(shown: &str) -> Option<&'static str> {
    current()?.english(shown)
}

/// Marks a text for the translators where it is only kept, in a table or a `label()`: what
/// shows it calls [`tr`].
#[must_use]
pub const fn msg(text: &'static str) -> &'static str {
    text
}

/// [`msg`] for the undo step of a control: "Set Drive". The translators get the control's own
/// name, "Drive", too: see [`control_name`].
#[must_use]
pub const fn control(step: &'static str) -> &'static str {
    step
}

/// The control's name in its undo step: "Set Drive" is "Drive", "Set Pad Tune" is "Tune".
#[must_use]
pub fn control_name(step: &'static str) -> &'static str {
    name_in(step)
}

fn name_in(step: &str) -> &str {
    let name = step
        .strip_prefix("Set ")
        .or_else(|| step.strip_prefix("Toggle "))
        .unwrap_or(step);
    name.strip_prefix("Pad ").unwrap_or(name)
}

/// `text` in the language in use, where the same English word means different things:
/// `context` tells the translator which ("the musical key", "a key of the keyboard").
#[must_use]
pub fn tr_in(context: &'static str, text: &'static str) -> &'static str {
    current()
        .and_then(|catalog| catalog.get(Some(context), text))
        .unwrap_or(text)
}

/// The form of a text for `n` things, by the language's own plural rule.
#[must_use]
pub fn plural(one: &'static str, many: &'static str, n: u64) -> &'static str {
    current()
        .and_then(|catalog| catalog.get_plural(one, n))
        .unwrap_or(if n == 1 { one } else { many })
}

/// Puts `values` in place of the `{name}`s of `template`. An unknown name stays as it is.
#[must_use]
pub fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            let name = &after[..close];
            let (_, value) = values.iter().find(|(known, _)| *known == name)?;
            Some((value, close))
        });
        if let Some((value, close)) = value {
            out.push_str(&value.to_string());
            rest = &after[close + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// A translated text with values in it: `tr_format!("Undo {step}", step = label)`. The
/// translation may put them in another order.
#[macro_export]
macro_rules! tr_format {
    ($text:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::fill($crate::tr($text), &[$((stringify!($name), &$value)),*])
    };
}

/// A translated text about a number of things, `{n}`: `tr_plural!("{n} clip", "{n} clips", 3)`.
#[macro_export]
macro_rules! tr_plural {
    ($one:literal, $many:literal, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        let n = u64::try_from($n).unwrap_or(u64::MAX);
        $crate::fill($crate::plural($one, $many, n), &[("n", &n) $(, (stringify!($name), &$value))*])
    }};
}

/// The names in `{}` of a template, sorted.
fn names(template: &str) -> Vec<&str> {
    let mut names: Vec<&str> = template
        .split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}').map(|(name, _)| name))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_go_where_the_translation_puts_them() {
        let values: [(&str, &dyn Display); 2] = [("from", &3), ("to", &7)];
        assert_eq!(fill("bars {from}–{to}", &values), "bars 3–7");
        assert_eq!(fill("{to} ← {from}", &values), "7 ← 3");
        // Unknown names and lone braces are left alone; values are not read again.
        assert_eq!(fill("{who} {from} {", &values), "{who} 3 {");
        assert_eq!(fill("{a}", &[("a", &"{b}"), ("b", &"no")]), "{b}");
    }

    // The language is shared by the whole program, so one test sets it.
    #[test]
    fn a_language_is_used_where_it_has_a_text_and_english_elsewhere() {
        let po = r#"
msgid ""
msgstr "Language: it\nPlural-Forms: nplurals=2; plural=(n != 1);\n"

msgid "Save"
msgstr "Salva"

msgctxt "music"
msgid "Key"
msgstr "Tonalità"

msgid "Undo {step}"
msgstr "Annulla {step}"

msgid "{n} clip"
msgid_plural "{n} clips"
msgstr[0] "{n} clip sola"
msgstr[1] "{n} clip insieme"
"#;
        set_catalog(Some(Catalog::parse(po).expect("parses")));
        assert_eq!(tr("Save"), "Salva");
        assert_eq!(tr("Open"), "Open");
        assert_eq!(tr_stored(&String::from("Save")), "Salva");
        assert_eq!(tr_stored("a file's own words"), "a file's own words");
        assert_eq!(english("Salva"), Some("Save"));
        assert_eq!(english("Save"), None);
        assert_eq!(tr_in("music", "Key"), "Tonalità");
        assert_eq!(tr("Key"), "Key");
        assert_eq!(tr_format!("Undo {step}", step = "X"), "Annulla X");
        assert_eq!(tr_plural!("{n} clip", "{n} clips", 1), "1 clip sola");
        assert_eq!(
            tr_plural!("{n} clip", "{n} clips", 4_usize),
            "4 clip insieme"
        );
        set_catalog(None);
        assert_eq!(tr("Save"), "Save");
        assert_eq!(tr_plural!("{n} clip", "{n} clips", 1), "1 clip");
    }
}
