# Translating Justice

Justice's interface is written in English and translated with gettext `.po` files, one per language, in `languages/`.

## For translators

1. Copy `languages/justice.pot` to a file named after your language's code, such as `it.po` or `pt_BR.po`. [Poedit](https://poedit.net) opens it; a text editor works too.
2. In its header, fill in `Language` (`it`), `X-Language-Name` (the language's own name, `Italiano`) and `Plural-Forms` (the language's usual gettext rule).
3. Translate. Keep the words in braces, such as `{folder}`, as they are: Justice puts a value there. They may move within the sentence. A translation that lacks one is not used.
4. To try it, put the file in `~/.config/justice/languages/`, open Preferences and choose the language. After changing the file, choose another language and yours again.

Many texts have the form "Name: what it does". Keep the colon and the space after it: Justice shows the name apart from the rest.

What is not translated, or is marked fuzzy, shows in English. Track, preset and plug-in names are the user's or the plug-in's and are never translated.

## For developers

- Write whole sentences with named values. Never join a sentence from pieces, and never add an "s" for a plural: other languages order and count differently.
  - `tr("Save")`
  - `tr_format!("Could not read {file}", file = name)`
  - `tr_plural!("{n} clip", "{n} clips", count)`
  - `tr_in("musical key", "Key")` when one English word has two meanings
- A text kept in a table or returned by a `label()` is marked with `msg("…")`, and `tr` is called where it is shown. Text that code compares or saves, such as the names of undo steps, stays English inside.
- After adding or changing a text, run `make texts`. A test fails while `languages/justice.pot` is out of date. Another fails when a text is shown without being marked.
- `JUSTICE_TEST_LANGUAGE=/some/folder/qps.po cargo test -p justice-i18n` writes a made-up language with longer, accented words. With it chosen, plain English on screen is a text that is not marked yet, and a cut-off one needs more room.
- A finished language is added to `BUILT_IN` in `crates/justice-ui/src/languages.rs`.
