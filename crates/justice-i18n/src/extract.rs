//! Finding the texts to translate in Rust source, for the translators' template.

use std::collections::BTreeMap;
use std::fmt::Write;

/// A text to translate: its context, the English, and the plural form if it has one.
pub type Text = (Option<String>, String, Option<String>);

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Mark(char),
    Text(String),
}

/// The texts in `source` given to `tr`, `msg`, `tr_in`, `plural`, `tr_format!` or
/// `tr_plural!`, leaving out its tests.
#[must_use]
pub fn texts(source: &str) -> Vec<Text> {
    let code = source.split("#[cfg(test)]\nmod ").next().unwrap_or(source);
    let mut tokens = tokens(code);
    // A macro's "!" says nothing here.
    tokens.retain(|token| *token != Token::Mark('!'));
    let mut found = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let Token::Word(word) = token else { continue };
        let rest = &tokens[index + 1..];
        // The guide's rows and the palette's entries (justice-ui's app.rs): a group first.
        if word == "shortcut"
            && let [
                Token::Mark('('),
                Token::Text(group),
                Token::Mark(','),
                Token::Text(keys),
                Token::Mark(','),
                Token::Text(action),
                ..,
            ] = rest
        {
            found.push((None, group.clone(), None));
            // Gestures ("Drag ruler") are translated, keys ("Ctrl") are as on the keyboard.
            let gestures = keys.split('+').filter(|key| is_gesture(key));
            found.extend(gestures.map(|key| (None, key.to_owned(), None)));
            found.push((None, action.clone(), None));
            continue;
        }
        if word == "entry"
            && let [Token::Mark('('), Token::Text(group), Token::Mark(','), ..] = rest
        {
            found.push((None, group.clone(), None));
            continue;
        }
        let (first, second) = match rest {
            [
                Token::Mark('('),
                Token::Text(a),
                Token::Mark(','),
                Token::Text(b),
                ..,
            ] => (a, Some(b)),
            [Token::Mark('('), Token::Text(a), ..] => (a, None),
            _ => continue,
        };
        match (word.as_str(), second) {
            ("tr" | "msg" | "tr_format", _) => found.push((None, first.clone(), None)),
            ("control", _) => {
                found.push((None, first.clone(), None));
                let name = crate::name_in(first).to_owned();
                found.push((None, name, None));
            }
            ("tr_in", Some(text)) => found.push((Some(first.clone()), text.clone(), None)),
            ("plural" | "tr_plural", Some(many)) => {
                found.push((None, first.clone(), Some(many.clone())));
            }
            _ => {}
        }
    }
    found
}

/// Calls that show a text to the user.
const SHOWN_BY: [&str; 9] = [
    "child",
    "hint",
    "help",
    "tooltip",
    "button",
    "section",
    "notify_user",
    "notify_user_for",
    "notify_device",
];

/// The texts of `source` that are shown as they are written, not marked for translation:
/// given to a call that shows them, straight or through `format!`. Units and symbols
/// ("dB", "LUFS") are the same everywhere.
#[must_use]
pub fn unmarked(source: &str) -> Vec<String> {
    let code = source.split("#[cfg(test)]\nmod ").next().unwrap_or(source);
    let mut tokens = tokens(code);
    tokens.retain(|token| *token != Token::Mark('!'));
    // The calls and brackets around the token: what is before each.
    let mut around: Vec<&str> = Vec::new();
    let mut before = "";
    let mut found = Vec::new();
    for token in &tokens {
        match token {
            Token::Mark('(' | '[' | '{') => around.push(before),
            Token::Mark(')' | ']' | '}') => {
                around.pop();
            }
            Token::Text(text) if is_prose(text) => {
                let call = around
                    .iter()
                    .rev()
                    .find(|call| !matches!(**call, "" | "format" | "into" | "to_owned"));
                if call.is_some_and(|call| SHOWN_BY.contains(call)) {
                    found.push(text.clone());
                }
            }
            _ => {}
        }
        before = match token {
            Token::Word(word) => word,
            _ => "",
        };
    }
    found
}

/// Whether a text has words to translate, outside its `{names}`. Ids ("roll-done") have no
/// capital letter and no space; keys ("Ctrl+K") are as on the keyboard.
fn is_prose(text: &str) -> bool {
    let is_key = ["Ctrl+", "Shift+", "Alt+"]
        .iter()
        .any(|key| text.starts_with(key));
    if is_key && !text.contains(' ') {
        return false;
    }
    let mut depth = 0_usize;
    let plain: String = text
        .chars()
        .filter(|c| {
            match c {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ => return depth == 0,
            }
            false
        })
        .collect();
    let word = plain
        .split(|c: char| !c.is_alphabetic())
        .any(|word| word.chars().count() >= 4 && word.chars().any(char::is_lowercase));
    word && (plain.trim().contains(' ') || plain.trim().starts_with(char::is_uppercase))
}

/// Whether a part of a shortcut is something the pointer does, not a key.
fn is_gesture(part: &str) -> bool {
    ["lick", "rag", "croll"]
        .iter()
        .any(|word| part.contains(word))
        || part == "Delete"
}

/// A `.po` file of `texts` (each with the files it is in), translated by `translate`: empty
/// texts make a template.
#[must_use]
pub fn write_po(
    header: &str,
    texts: &BTreeMap<Text, Vec<String>>,
    translate: impl Fn(&str) -> String,
) -> String {
    let mut out = format!("msgid \"\"\nmsgstr {}\n", quoted(header));
    for ((context, one, many), files) in texts {
        out.push('\n');
        for file in files {
            let _ = writeln!(out, "#: {file}");
        }
        if let Some(context) = context {
            let _ = writeln!(out, "msgctxt {}", quoted(context));
        }
        let _ = writeln!(out, "msgid {}", quoted(one));
        if let Some(many) = many {
            let _ = writeln!(out, "msgid_plural {}", quoted(many));
            let _ = writeln!(out, "msgstr[0] {}", quoted(&translate(one)));
            let _ = writeln!(out, "msgstr[1] {}", quoted(&translate(many)));
        } else {
            let _ = writeln!(out, "msgstr {}", quoted(&translate(one)));
        }
    }
    out
}

fn quoted(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\t', "\\t")
        .replace('\n', "\\n");
    format!("\"{escaped}\"")
}

fn tokens(code: &str) -> Vec<Token> {
    let chars: Vec<char> = code.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        if c == '/' && next == Some('/') {
            while chars.get(at).is_some_and(|c| *c != '\n') {
                at += 1;
            }
        } else if c == '"' {
            let (text, end) = string(&chars, at + 1);
            tokens.push(Token::Text(text));
            at = end;
        } else if c == '\'' {
            // A character ('x', '\n', '"'), or else a lifetime.
            if next == Some('\\') {
                at += 3;
                while chars.get(at).is_some_and(|c| *c != '\'') {
                    at += 1;
                }
                at += 1;
            } else if chars.get(at + 2) == Some(&'\'') {
                at += 3;
            } else {
                at += 1;
            }
        } else if c.is_alphanumeric() || c == '_' {
            let start = at;
            while chars
                .get(at)
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                at += 1;
            }
            let word: String = chars[start..at].iter().collect();
            let hashes = chars[at..].iter().take_while(|c| **c == '#').count();
            if matches!(word.as_str(), "r" | "br") && chars.get(at + hashes) == Some(&'"') {
                // A raw string: to its closing quote and as many '#'.
                let from = at + hashes + 1;
                let mut end = from;
                while end < chars.len()
                    && !(chars[end] == '"'
                        && chars[end + 1..].iter().take(hashes).all(|c| *c == '#'))
                {
                    end += 1;
                }
                tokens.push(Token::Text(chars[from..end].iter().collect()));
                at = end + 1 + hashes;
            } else {
                tokens.push(Token::Word(word));
            }
        } else {
            if !c.is_whitespace() {
                tokens.push(Token::Mark(c));
            }
            at += 1;
        }
    }
    tokens
}

/// The string starting at `at`, after its quote, and where the code goes on.
fn string(chars: &[char], mut at: usize) -> (String, usize) {
    let mut text = String::new();
    while let Some(&c) = chars.get(at) {
        at += 1;
        match c {
            '"' => break,
            '\\' => {
                let escape = chars.get(at).copied().unwrap_or('\\');
                at += 1;
                match escape {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    '\n' => {
                        while chars.get(at).is_some_and(|c| c.is_whitespace()) {
                            at += 1;
                        }
                    }
                    'u' => {
                        let end = chars[at..].iter().position(|c| *c == '}');
                        let end = end.map_or(chars.len(), |end| at + end);
                        let code: String = chars[at..end].iter().filter(|c| **c != '{').collect();
                        text.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                        at = end + 1;
                    }
                    other => text.push(other),
                }
            }
            _ => text.push(c),
        }
    }
    (text, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marked_texts_are_found_and_others_are_not() {
        let source = r##"
            // tr("a comment")
            let quote = '"'; let x: &'static str = "plain"; let raw = r#"tr("raw")"#;
            tr("Save"); tr(label); tr_in("music", "Key");
            tr_format!(
                "One \
                 \"two\" {n}\u{2026}", n = 1);
            tr_plural!("{n} clip", "{n} clips", n);
            #[cfg(test)]
mod tests { tr("in a test") }
        "##;
        let one = |text: &str| (None, text.to_owned(), None);
        assert_eq!(
            texts(source),
            [
                one("Save"),
                (Some("music".to_owned()), "Key".to_owned(), None),
                one("One \"two\" {n}…"),
                (None, "{n} clip".to_owned(), Some("{n} clips".to_owned())),
            ]
        );
        let table = r#"shortcut("Mixer", "Ctrl+Drag ruler", "Move", None), entry("View", tr("Zoom")), control("Set Pad Tune")"#;
        let found: Vec<String> = texts(table).into_iter().map(|(_, text, _)| text).collect();
        assert_eq!(
            found,
            [
                "Mixer",
                "Drag ruler",
                "Move",
                "View",
                "Zoom",
                "Set Pad Tune",
                "Tune"
            ]
        );
    }

    #[test]
    fn texts_shown_without_a_mark_are_found() {
        let source = r#"
            div().id("the-id").child("Drag the knob.").child(tr("Marked"));
            button("open", "Save as…", true);
            this.notify_user(format!("Saved as {}", name), cx);
            this.notify_user(tr_format!("Saved as {name}", name = name), cx);
            label.child(format!("{v:.1} dB")).child("LUFS").child("Ctrl+K");
            eprintln!("Not shown here");
        "#;
        assert_eq!(
            unmarked(source),
            ["Drag the knob.", "Save as…", "Saved as {}"]
        );
    }
}
