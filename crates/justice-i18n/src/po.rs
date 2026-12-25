//! Reading gettext `.po` files.

use crate::{names, plural::Rule};
use std::collections::HashMap;

/// One language's texts.
#[derive(Debug, Default)]
pub struct Catalog {
    /// The header's `Language`, such as "it".
    pub language: String,
    /// The language's own name, from the header's `X-Language-Name` ("Italiano").
    pub name: String,
    /// Texts left out because their `{names}` differ from the English.
    pub rejected: Vec<String>,
    texts: HashMap<Option<String>, HashMap<String, Vec<String>>>,
    rule: Rule,
}

/// Why a file could not be read, and on which line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoError {
    /// Counted from 1.
    pub line: usize,
    /// What is wrong there.
    pub problem: String,
}

impl std::fmt::Display for PoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.problem)
    }
}

impl std::error::Error for PoError {}

/// Which text of an entry a continued line adds to.
#[derive(Clone, Copy)]
enum Part {
    Context,
    Id,
    Plural,
    Text(usize),
}

#[derive(Default)]
struct Entry {
    context: Option<String>,
    id: Option<String>,
    plural: Option<String>,
    texts: Vec<String>,
    fuzzy: bool,
}

impl Catalog {
    /// Reads a `.po` file. Entries without a translation, and those marked fuzzy (a guess
    /// no one has checked), are left out: they show in English.
    ///
    /// # Errors
    ///
    /// Returns the first line that is not valid.
    pub fn parse(source: &str) -> Result<Self, PoError> {
        let mut catalog = Self::default();
        let mut entry = Entry::default();
        let mut part = None;
        for (index, line) in source.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.trim();
            let fail = |problem: &str| PoError {
                line: index + 1,
                problem: problem.to_owned(),
            };
            if line.starts_with("#~") {
                continue; // A text Justice no longer has.
            }
            let starts = line.is_empty()
                || line.starts_with('#')
                || line.starts_with("msgctxt")
                || (line.starts_with("msgid ") && !matches!(part, Some(Part::Context)));
            if starts && !entry.texts.is_empty() {
                catalog
                    .add(std::mem::take(&mut entry))
                    .map_err(|e| fail(&e))?;
                part = None;
            }
            if line.is_empty() {
                continue;
            }
            if let Some(comment) = line.strip_prefix('#') {
                if comment.starts_with(',') && comment.contains("fuzzy") {
                    entry.fuzzy = true;
                }
                continue;
            }
            let (now, text) = if line.starts_with('"') {
                (part.ok_or_else(|| fail("a text outside an entry"))?, line)
            } else {
                let (word, text) = line
                    .split_once(char::is_whitespace)
                    .ok_or_else(|| fail("expected a text in quotes"))?;
                let now = match word {
                    "msgctxt" => Part::Context,
                    "msgid" => Part::Id,
                    "msgid_plural" => Part::Plural,
                    "msgstr" => Part::Text(0),
                    _ => word
                        .strip_prefix("msgstr[")
                        .and_then(|rest| rest.strip_suffix(']'))
                        .and_then(|form| form.parse().ok())
                        .filter(|form| *form < 8)
                        .map(Part::Text)
                        .ok_or_else(|| fail("expected msgid or msgstr"))?,
                };
                (now, text.trim())
            };
            let text = unquote(text).ok_or_else(|| fail("the quotes do not match"))?;
            match now {
                Part::Context => entry.context.get_or_insert_default().push_str(&text),
                Part::Id => entry.id.get_or_insert_default().push_str(&text),
                Part::Plural => entry.plural.get_or_insert_default().push_str(&text),
                Part::Text(form) => {
                    if entry.texts.len() <= form {
                        entry.texts.resize(form + 1, String::new());
                    }
                    entry.texts[form].push_str(&text);
                }
            }
            part = Some(now);
        }
        let last = source.lines().count();
        catalog.add(entry).map_err(|problem| PoError {
            line: last,
            problem,
        })?;
        Ok(catalog)
    }

    fn add(&mut self, entry: Entry) -> Result<(), String> {
        let Some(id) = entry.id else {
            return if entry.texts.is_empty() {
                Ok(())
            } else {
                Err("a msgstr without its msgid".to_owned())
            };
        };
        if id.is_empty() && entry.context.is_none() {
            return self.read_header(entry.texts.first().map_or("", String::as_str));
        }
        if entry.fuzzy || entry.texts.iter().any(String::is_empty) || entry.texts.is_empty() {
            return Ok(());
        }
        // A translation with another set of names would show a raw "{name}", or lose a value.
        // A plural form may leave the number out ("one clip").
        let wanted = names(entry.plural.as_deref().unwrap_or(&id));
        let fits = entry.texts.iter().all(|text| {
            let has = names(text);
            has.iter().all(|name| wanted.contains(name))
                && wanted
                    .iter()
                    .all(|name| has.contains(name) || (entry.plural.is_some() && *name == "n"))
        });
        if fits {
            self.texts
                .entry(entry.context)
                .or_default()
                .insert(id, entry.texts);
        } else {
            self.rejected.push(id);
        }
        Ok(())
    }

    fn read_header(&mut self, header: &str) -> Result<(), String> {
        for line in header.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "Language" => value.clone_into(&mut self.language),
                "X-Language-Name" => value.clone_into(&mut self.name),
                "Plural-Forms" => {
                    self.rule = Rule::parse(value)
                        .ok_or_else(|| format!("unknown plural rule: {value}"))?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// How many texts are translated.
    #[must_use]
    pub fn len(&self) -> usize {
        self.texts.values().map(HashMap::len).sum()
    }

    /// Whether nothing is translated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The English of a translated text.
    pub(crate) fn english(&self, shown: &str) -> Option<&str> {
        self.texts
            .get(&None)?
            .iter()
            .find(|(_, forms)| forms.iter().any(|form| form == shown))
            .map(|(english, _)| english.as_str())
    }

    pub(crate) fn get(&self, context: Option<&str>, id: &str) -> Option<&str> {
        // Contexts are few: a look through them needs no owned key.
        let (_, texts) = self
            .texts
            .iter()
            .find(|(known, _)| known.as_deref() == context)?;
        texts.get(id)?.first().map(String::as_str)
    }

    pub(crate) fn get_plural(&self, id: &str, n: u64) -> Option<&str> {
        let forms = self.texts.get(&None)?.get(id)?;
        forms.get(self.rule.form(n)).map(String::as_str)
    }
}

/// The text between quotes, its escapes undone.
fn unquote(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return None,
            '\\' => out.push(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            }),
            _ => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_escapes_and_old_entries_are_read() {
        let po = "\u{feff}# A translator's note\nmsgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n\"X-Language-Name: Deutsch\\n\"\n\n#: menu.rs:12\nmsgid \"\"\n\"One \"\n\"\\\"two\\\"\"\nmsgstr \"Eins \"\n\"zwei\"\nmsgid \"Next\"\nmsgstr \"Weiter\"\n#~ msgid \"Gone\"\n#~ msgstr \"Weg\"\n";
        let catalog = Catalog::parse(po).expect("parses");
        assert_eq!(
            (catalog.language.as_str(), catalog.name.as_str()),
            ("de", "Deutsch")
        );
        assert_eq!(catalog.get(None, "One \"two\""), Some("Eins zwei"));
        assert_eq!(catalog.get(None, "Next"), Some("Weiter"));
        assert_eq!(catalog.len(), 2);
    }

    #[test]
    fn unchecked_missing_and_unsafe_texts_stay_english() {
        let po = "#, fuzzy\nmsgid \"A\"\nmsgstr \"x\"\n\nmsgid \"B\"\nmsgstr \"\"\n\nmsgid \"C {n}\"\nmsgstr \"x\"\n\nmsgid \"D {n}\"\nmsgstr \"x {m}\"\n\nmsgid \"E\"\nmsgstr \"e\"\n";
        let catalog = Catalog::parse(po).expect("parses");
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog.get(None, "E"), Some("e"));
        assert_eq!(catalog.rejected, ["C {n}", "D {n}"]);
    }

    #[test]
    fn a_mistake_names_its_line() {
        let line = |po: &str| Catalog::parse(po).expect_err("invalid").line;
        assert_eq!(line("msgid \"A\"\nmsgstr \"x\n"), 2);
        assert_eq!(line("\nmsgid \"A\"\nmsgtxt \"x\"\n"), 3);
        assert_eq!(line("\"loose\"\n"), 1);
    }
}
