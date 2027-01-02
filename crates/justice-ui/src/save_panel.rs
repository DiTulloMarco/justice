//! Saving a project under a name made from a template, in Justice's own save panel.
//!
//! The template (Preferences → Project name) mixes text with placeholders:
//! `{input.<word>}` is asked for in the panel (one field each, "name" in the default
//! `{input.name}`), and `{project.bpm}`, `{project.scale}`, `{project.date}` and
//! `{project.name}` come from the project. "{input.name} - {project.scale} - {project.bpm}BPM"
//! gives "Keep it - Bm - 108BPM"; parts that come out empty are dropped with their " - ".
//! The panel shows the folder (Preferences → Save folder, or the projects folder) and a
//! live preview of the name, and saves there; a name that exists asks to replace it.

use crate::{
    app::Workspace,
    audio_sheet::note,
    palette,
    text_input::{TextEdit, TextTarget, Typed},
    theme::{self, Theme},
};
use gpui::{
    AnyElement, Bounds, ClickEvent, ContentMask, Context, Div, HitboxBehavior, MouseButton,
    MouseDownEvent, PathPromptOptions, SharedString, TextRun, canvas, div, fill, point, prelude::*,
    px,
};
use justice_core::Project;
use justice_core::scale::{Mode, Scale};
use justice_i18n::{tr, tr_format};
use std::path::PathBuf;

/// The name template when none is set.
pub(crate) const DEFAULT_TEMPLATE: &str = "{input.name}";
const INPUT: &str = "input.";

/// The `{input.<word>}` placeholders of `template`, each once, in order.
pub(crate) fn template_inputs(template: &str) -> Vec<String> {
    let mut inputs = Vec::new();
    for (key, _) in placeholders(template) {
        if let Some(word) = key.strip_prefix(INPUT)
            && !word.is_empty()
            && !inputs.iter().any(|known| known == word)
        {
            inputs.push(word.to_owned());
        }
    }
    inputs
}

/// The `{…}` placeholders of `template` with their byte ranges.
fn placeholders(template: &str) -> Vec<(&str, std::ops::Range<usize>)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = template[at..].find('{').map(|offset| at + offset) {
        let Some(close) = template[open..].find('}').map(|offset| open + offset) else {
            break;
        };
        found.push((template[open + 1..close].trim(), open..close + 1));
        at = close + 1;
    }
    found
}

/// The scale as musicians write it in a file name: "C", "Bm", "D dor".
fn compact_scale(scale: Option<Scale>) -> String {
    scale.map_or_else(String::new, |scale| {
        let full = scale.short_name();
        let root = full.split(' ').next().unwrap_or_default();
        match scale.mode {
            Mode::Major => root.to_owned(),
            Mode::Minor => format!("{root}m"),
            _ => full,
        }
    })
}

/// What the `{project.…}` placeholders stand for.
#[derive(Clone, Debug)]
pub(crate) struct Values {
    name: String,
    bpm: String,
    scale: String,
    date: String,
}

impl Values {
    pub(crate) fn of(project: &Project) -> Self {
        let bpm = project.tempo.bpm();
        Self {
            name: project.name.clone(),
            bpm: if (bpm - bpm.round()).abs() < 0.005 {
                format!("{bpm:.0}")
            } else {
                format!("{bpm:.1}")
            },
            scale: compact_scale(project.scale),
            date: today(),
        }
    }

    /// The ones Preferences shows a template with: always the same, whatever is open.
    fn example() -> Self {
        Self {
            name: tr("My project").to_owned(),
            bpm: "120".to_owned(),
            scale: "Am".to_owned(),
            date: "2026-01-31".to_owned(),
        }
    }
}

/// The name `template` gives with these inputs: placeholders filled in, characters a file
/// name cannot hold replaced, and " - " parts that came out empty dropped.
pub(crate) fn render(template: &str, inputs: &[(String, String)], values: &Values) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (key, range) in placeholders(template) {
        out.push_str(&template[at..range.start]);
        at = range.end;
        let value = if let Some(word) = key.strip_prefix(INPUT) {
            inputs
                .iter()
                .find(|(known, _)| known == word)
                .map_or_else(String::new, |(_, value)| value.trim().to_owned())
        } else {
            match key {
                "project.bpm" => values.bpm.clone(),
                "project.scale" | "project.key" => values.scale.clone(),
                "project.name" => values.name.clone(),
                "project.date" => values.date.clone(),
                // Unknown: kept as typed, so a mistake shows in the preview.
                _ => template[range.clone()].to_owned(),
            }
        };
        out.push_str(&value);
    }
    out.push_str(&template[at..]);
    let cleaned = clean(&out);
    let parts: Vec<&str> = cleaned
        .split(" - ")
        .map(str::trim)
        .filter(|part| !part.is_empty() && !part.chars().all(|c| c == '-'))
        .collect();
    let name = parts.join(" - ");
    file_name(&name)
}

/// `text` as a file or folder can be called.
pub(crate) fn file_name(text: &str) -> String {
    clean(text)
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_owned()
}

/// `text` with the characters a file name cannot hold replaced.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect()
}

/// Today as YYYY-MM-DD (UTC).
fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A piece of a template: text as it is, or a placeholder's key.
#[derive(Clone, Debug)]
enum Piece<'a> {
    Text(String),
    Key(&'a str),
}

/// The keys [`render`] knows; anything else in braces is text.
fn is_known_key(key: &str) -> bool {
    key.starts_with(INPUT)
        || matches!(
            key,
            "project.bpm" | "project.scale" | "project.key" | "project.name" | "project.date"
        )
}

fn pieces(part: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut at = 0;
    for (key, range) in placeholders(part) {
        if is_known_key(key) {
            out.push(Piece::Text(clean(&part[at..range.start])));
            out.push(Piece::Key(key));
            at = range.end;
        }
    }
    out.push(Piece::Text(clean(&part[at..])));
    out
}

/// Whether `text` could be the value of `key`: a tempo is a number, a scale a scale's name,
/// whatever the project's are now (they may have changed since it was saved).
fn could_be(key: &str, text: &str) -> bool {
    match key {
        "project.bpm" => {
            text.parse::<f64>().is_ok() && text.chars().all(|c| c.is_ascii_digit() || c == '.')
        }
        "project.scale" | "project.key" => (0..12).any(|root| {
            Mode::ALL
                .into_iter()
                .any(|mode| compact_scale(Some(Scale { root, mode })) == text)
        }),
        "project.date" => {
            text.len() == 10
                && text.char_indices().all(|(at, c)| match at {
                    4 | 7 => c == '-',
                    _ => c.is_ascii_digit(),
                })
        }
        _ => text.trim() == text,
    }
}

/// Reads `name` as `pieces`, adding what each key stood for to `found`.
fn read<'a>(pieces: &[Piece<'a>], name: &str, found: &mut Vec<(&'a str, String)>) -> bool {
    let Some((piece, rest)) = pieces.split_first() else {
        return name.is_empty();
    };
    match piece {
        Piece::Text(text) => name
            .strip_prefix(text.as_str())
            .is_some_and(|after| read(rest, after, found)),
        Piece::Key(key) => {
            // Longest first: a name may hold a " - " of its own.
            for end in (1..=name.len())
                .rev()
                .filter(|at| name.is_char_boundary(*at))
            {
                let value = &name[..end];
                let same = found
                    .iter()
                    .find(|(known, _)| known == key)
                    .is_none_or(|(_, before)| before == value);
                if !same || !could_be(key, value) {
                    continue;
                }
                let count = found.len();
                found.push((*key, value.to_owned()));
                if read(rest, &name[end..], found) {
                    return true;
                }
                found.truncate(count);
            }
            false
        }
    }
}

/// What was typed (`input.…`), and the project's own name, when `template` made `name`.
/// Empty when it did not. The tempo, scale and date in the name need not be the project's
/// current ones.
pub(crate) fn typed_inputs(template: &str, name: &str) -> Vec<(String, String)> {
    let parts: Vec<&str> = template.split(" - ").map(str::trim).collect();
    if parts.len() > 8 {
        return Vec::new();
    }
    // Parts that came out empty were dropped: try with every part, then with fewer.
    let mut kept: Vec<u32> = (1..1_u32 << parts.len()).collect();
    kept.sort_by_key(|mask| std::cmp::Reverse(mask.count_ones()));
    for mask in kept {
        let mut all = Vec::new();
        for (_, part) in parts
            .iter()
            .enumerate()
            .filter(|(at, _)| mask & (1 << at) != 0)
        {
            if !all.is_empty() {
                all.push(Piece::Text(" - ".to_owned()));
            }
            all.extend(pieces(part));
        }
        let named = all
            .iter()
            .any(|piece| matches!(piece, Piece::Key("input.name" | "project.name")));
        let mut found = Vec::new();
        if named && read(&all, name, &mut found) {
            return found
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect();
        }
    }
    Vec::new()
}

/// A word as a field label: "name" → "Name", "take_no" → "Take no".
fn label(word: &str) -> String {
    let spaced = word.replace(['_', '-'], " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

/// The open save panel.
#[derive(Clone, Debug)]
pub(crate) struct SavePanel {
    /// The template's inputs and what has been typed in each.
    pub(crate) inputs: Vec<(String, String)>,
    /// What `{project.name}` stands for: the project's name without what the template added.
    base_name: String,
    /// Where the project folder goes.
    pub(crate) folder: PathBuf,
}

impl Workspace {
    /// The folder projects are saved in unless the panel picks another.
    pub(crate) fn default_save_folder(&self) -> PathBuf {
        self.app_settings
            .save_folder
            .clone()
            .or_else(justice_project::projects_folder)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub(crate) fn name_template(&self) -> &str {
        let template = self.app_settings.name_template.trim();
        if template.is_empty() {
            DEFAULT_TEMPLATE
        } else {
            template
        }
    }

    /// Save as, or the first save: opens the save panel with the first field being typed.
    pub(crate) fn open_save_panel(&mut self, cx: &mut Context<'_, Self>) {
        let words = template_inputs(self.name_template());
        let current = self.project.name.trim();
        let named = self.store.is_some() || !matches!(current, "Untitled" | "Justice Demo");
        // A name the template made: what was typed, so Save as does not apply it twice.
        let typed = if named {
            typed_inputs(self.name_template(), current)
        } else {
            Vec::new()
        };
        let known = |key: &str| {
            typed
                .iter()
                .find(|(known, _)| known == key)
                .map(|(_, value)| value.clone())
        };
        let base_name = known("project.name").unwrap_or_else(|| current.to_owned());
        let inputs: Vec<(String, String)> = words
            .into_iter()
            .map(|word| {
                let value = known(&format!("{INPUT}{word}")).unwrap_or_else(|| {
                    // Not made by the template: the whole name.
                    if word == "name" && named && typed.is_empty() {
                        current.to_owned()
                    } else {
                        String::new()
                    }
                });
                (word, value)
            })
            .collect();
        // Next to the open project when it has a folder, else the save folder.
        let folder = self
            .store
            .as_ref()
            .and_then(|store| store.root().parent().map(std::path::Path::to_path_buf))
            .unwrap_or_else(|| self.default_save_folder());
        let first = !inputs.is_empty();
        self.save_panel = Some(SavePanel {
            inputs,
            base_name,
            folder,
        });
        if first {
            self.edit_save_input(0, cx);
        }
        cx.notify();
    }

    pub(crate) fn close_save_panel(&mut self, cx: &mut Context<'_, Self>) {
        if self
            .text_edit
            .as_ref()
            .is_some_and(|edit| matches!(edit.target, TextTarget::SaveInput(_)))
        {
            self.text_edit = None;
        }
        self.save_panel = None;
        // Whatever waited on this save (quit, open) waits no more.
        self.after_save = None;
        cx.notify();
    }

    /// Starts typing in field `index` of the save panel.
    pub(crate) fn edit_save_input(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        let Some(text) = self
            .save_panel
            .as_ref()
            .and_then(|panel| panel.inputs.get(index))
            .map(|(_, value)| value.clone())
        else {
            return;
        };
        self.text_edit = Some(TextEdit::new(TextTarget::SaveInput(index), text, true));
        cx.notify();
    }

    /// The panel's inputs with what is being typed right now.
    fn live_inputs(&self) -> Vec<(String, String)> {
        let Some(panel) = &self.save_panel else {
            return Vec::new();
        };
        let mut inputs = panel.inputs.clone();
        if let Some(TextEdit {
            target: TextTarget::SaveInput(index),
            text,
            ..
        }) = &self.text_edit
            && let Some(input) = inputs.get_mut(*index)
        {
            input.1.clone_from(text);
        }
        inputs
    }

    /// The name the panel would save under.
    fn save_panel_name(&self) -> String {
        let mut values = Values::of(&self.project);
        if let Some(panel) = &self.save_panel {
            values.name.clone_from(&panel.base_name);
        }
        render(self.name_template(), &self.live_inputs(), &values)
    }

    /// Save in the panel (or Enter): saves the project folder under the previewed name.
    pub(crate) fn confirm_save_panel(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        let name = self.save_panel_name();
        let Some(panel) = self.save_panel.take() else {
            return;
        };
        if name.is_empty() {
            self.save_panel = Some(panel);
            self.notify_user(tr("Give the project a name to save it."), cx);
            return;
        }
        if let Err(error) = std::fs::create_dir_all(&panel.folder) {
            self.save_panel = Some(panel);
            self.notify_user(
                tr_format!("Cannot use that folder: {error}", error = error),
                cx,
            );
            return;
        }
        self.save_into(panel.folder.join(name), false, cx);
        cx.notify();
    }

    /// The panel's "Change…": another folder for this save only.
    fn pick_save_panel_folder(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            this.update(cx, |this, cx| {
                if let Ok(Ok(Some(mut folders))) = result
                    && let Some(folder) = folders.pop()
                    && let Some(panel) = &mut this.save_panel
                {
                    panel.folder = folder;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Preferences → Save folder → Change…
    pub(crate) fn pick_default_save_folder(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            this.update(cx, |this, cx| {
                if let Ok(Ok(Some(mut folders))) = result
                    && let Some(folder) = folders.pop()
                {
                    this.set_default_save_folder(Some(folder), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sets (or with `None` resets to the projects folder) where saves go by default.
    pub(crate) fn set_default_save_folder(
        &mut self,
        folder: Option<PathBuf>,
        cx: &mut Context<'_, Self>,
    ) {
        self.app_settings.save_folder = folder;
        self.app_settings.save();
        cx.notify();
    }

    /// Preferences → Project name: starts typing the template.
    pub(crate) fn edit_name_template(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        self.text_edit = Some(TextEdit::new(
            TextTarget::NameTemplate,
            self.name_template().to_owned(),
            false,
        ));
        cx.notify();
    }

    /// A press in one of the fields here: it is typed in, with the caret where it was pressed.
    fn press_text_field(&mut self, target: TextTarget, at: usize, cx: &mut Context<'_, Self>) {
        if self
            .text_edit
            .as_ref()
            .is_none_or(|edit| edit.target != target)
        {
            match target {
                TextTarget::SaveInput(index) => self.edit_save_input(index, cx),
                TextTarget::NameTemplate => self.edit_name_template(cx),
                TextTarget::TemplateName => self.edit_template_name(cx),
                TextTarget::ExportName => self.edit_export_name(cx),
                TextTarget::LanguageSearch => self.open_language_list(cx),
                _ => return,
            }
        }
        if let Some(edit) = &mut self.text_edit {
            edit.place(at);
        }
        cx.notify();
    }

    /// The template typed in Preferences: kept (empty means the default).
    pub(crate) fn set_name_template(&mut self, template: &str, cx: &mut Context<'_, Self>) {
        let template = template.trim();
        self.app_settings.name_template = if template.is_empty() {
            DEFAULT_TEMPLATE.to_owned()
        } else {
            template.to_owned()
        };
        self.app_settings.save();
        cx.notify();
    }

    /// A one-line text field: the value, or what is being typed with a caret, lit while typed
    /// in. A press puts the caret there; text longer than the field follows the caret. It
    /// reports its bounds while typed in, so a click outside ends the typing.
    pub(crate) fn text_field(
        &self,
        t: &Theme,
        id: SharedString,
        target: TextTarget,
        value: &str,
        typing: Option<&TextEdit>,
    ) -> gpui::Stateful<Div> {
        let cell = self.text_bounds.0.clone();
        let handle = self.handle.clone();
        let focused = typing.is_some();
        let typed = typing.map_or_else(
            || Typed {
                text: value.to_owned().into(),
                selected: false,
                cursor: 0,
            },
            TextEdit::typed,
        );
        let (ink, caret) = (t.text, t.accent);
        let lit = crate::widgets::mix_over(t.canvas, t.accent, 0.35);
        div()
            .id(id)
            .relative()
            .h(px(28.0))
            .rounded(theme::RADIUS)
            .bg(t.canvas)
            .border_1()
            .border_color(if focused { t.accent } else { t.border })
            .cursor(gpui::CursorStyle::IBeam)
            .child(
                canvas(
                    move |bounds, window, _| {
                        if focused {
                            cell.set(Some(bounds));
                        }
                        window.insert_hitbox(bounds, HitboxBehavior::Normal)
                    },
                    move |bounds, hitbox, window, cx| {
                        let size = px(12.0);
                        let run = TextRun {
                            len: typed.text.len(),
                            font: window.text_style().font(),
                            color: ink.into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line =
                            window
                                .text_system()
                                .shape_line(typed.text.clone(), size, &[run], None);
                        let inset = px(8.0);
                        let room = bounds.size.width - inset * 2.0;
                        let caret_x = line.x_for_index(typed.cursor);
                        let scroll = (caret_x - room).max(px(0.0));
                        let left = bounds.left() + inset - scroll;
                        let (height, tall) = (size * 1.25, px(14.0));
                        let middle = bounds.center().y;
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            if typed.selected {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(left, middle - tall / 2.0),
                                        gpui::size(line.width, tall),
                                    ),
                                    lit,
                                ));
                            }
                            let _ =
                                line.paint(point(left, middle - height / 2.0), height, window, cx);
                            if focused && !typed.selected {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(left + caret_x, middle - tall / 2.0),
                                        gpui::size(px(1.0), tall),
                                    ),
                                    caret,
                                ));
                            }
                        });
                        let press = handle.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let at = line.closest_index_for_x(event.position.x - left);
                            this.press_text_field(target, at, cx);
                        });
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase.bubble()
                                && event.button == MouseButton::Left
                                && hitbox.is_hovered(window)
                            {
                                press(event, window, cx);
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .size_full(),
            )
    }

    /// Preferences' "Save folder" and "Project name" groups.
    pub(crate) fn save_preferences(
        &self,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let folder = self.default_save_folder();
        let custom = self.app_settings.save_folder.is_some();
        let typing = self
            .text_edit
            .as_ref()
            .filter(|edit| edit.target == TextTarget::NameTemplate);
        let template = typing.map_or_else(|| self.name_template().to_owned(), |e| e.text.clone());
        let example_inputs: Vec<(String, String)> = template_inputs(&template)
            .into_iter()
            .map(|word| {
                let value = if word == "name" {
                    tr("My song").to_owned()
                } else {
                    label(&word)
                };
                (word, value)
            })
            .collect();
        let example = render(&template, &example_inputs, &Values::example());
        vec![
            palette::group_heading(t, tr("Save folder")).into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .mx(px(16.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .font_family(theme::mono_font())
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(t.text)
                        .child(folder.display().to_string()),
                )
                .child(
                    button(t, "prefs-save-folder", tr("Change…"), false).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.pick_default_save_folder(cx)
                        }),
                    ),
                )
                .when(custom, |row| {
                    row.child(
                        button(t, "prefs-save-folder-reset", tr("Reset"), false).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.set_default_save_folder(None, cx);
                            }),
                        ),
                    )
                })
                .into_any_element(),
            note(
                t,
                tr(
                    "Where Save as… puts new projects (each in its own folder). Save as… can \
                    still pick another folder for one project.",
                )
                .to_owned(),
            )
            .into_any_element(),
            palette::group_heading(t, tr("Project name")).into_any_element(),
            div()
                .mx(px(16.0))
                .child(
                    self.text_field(
                        t,
                        "prefs-name-template".into(),
                        TextTarget::NameTemplate,
                        &template,
                        typing,
                    )
                    .font_family(theme::mono_font()),
                )
                .into_any_element(),
            div()
                .mx(px(16.0))
                .mt(px(6.0))
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text_muted)
                .child(tr_format!("Example: {example}", example = example))
                .into_any_element(),
            note(
                t,
                tr(
                    "The name Save as… suggests. {input.name} (or any {input.word}) is asked for \
                    in the save panel; {project.bpm}, {project.scale}, {project.date} and \
                    {project.name} come from the project. Parts left empty are dropped with \
                    their \" - \".",
                )
                .to_owned(),
            )
            .into_any_element(),
        ]
    }

    /// The save panel: one field per template input, the folder, a preview, Save.
    pub(crate) fn save_panel_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        let panel = self.save_panel.as_ref()?;
        let name = self.save_panel_name();
        let exists = !name.is_empty()
            && justice_project::ProjectStore::open(panel.folder.join(&name)).is_ok();
        let inputs = self.live_inputs();
        let fields = inputs.iter().enumerate().map(|(index, (word, value))| {
            let typing = self
                .text_edit
                .as_ref()
                .filter(|edit| edit.target == TextTarget::SaveInput(index));
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .min_w(px(70.0))
                        .flex_none()
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(t.text_muted)
                        .child(label(word)),
                )
                .child(
                    self.text_field(
                        t,
                        format!("save-input-{index}").into(),
                        TextTarget::SaveInput(index),
                        value,
                        typing,
                    )
                    .flex_1(),
                )
        });
        let place = crate::projects::shorten_middle(&panel.folder.display().to_string(), 34);
        let card = div()
            .id("save-panel")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(480.0))
            .mt(px(110.0))
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .rounded(theme::RADIUS_LARGE)
            .bg(t.elevated)
            .border_1()
            .border_color(t.border)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.45),
                offset: gpui::point(px(0.0), px(12.0)),
                blur_radius: px(32.0),
                spread_radius: px(0.0),
            }])
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::theme::FONT_LARGE)
                            .text_color(t.text)
                            .child(tr("Save project")),
                    )
                    .child(palette::keycap(t, "Esc")),
            )
            .children(fields)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .min_w(px(70.0))
                            .flex_none()
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .child(tr("Folder")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .font_family(theme::mono_font())
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text)
                            .child(place),
                    )
                    .child(button(t, "save-folder", tr("Change…"), false).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.pick_save_panel_folder(cx)),
                    )),
            )
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(theme::RADIUS)
                    .bg(t.canvas)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(crate::theme::FONT_SMALL)
                            .text_color(t.text_muted)
                            .child(tr("SAVED AS")),
                    )
                    .child(
                        div()
                            .font_family(theme::mono_font())
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(if name.is_empty() {
                                t.text_disabled
                            } else {
                                t.text
                            })
                            .truncate()
                            .child(if name.is_empty() {
                                tr("type a name").to_owned()
                            } else {
                                // Once: the folder and the document in it share the name.
                                name.clone()
                            }),
                    )
                    .when(!name.is_empty(), |preview| {
                        preview.child(
                            div()
                                .text_size(crate::theme::FONT_SMALL)
                                .text_color(t.text_muted)
                                .child(tr("A folder with the song and its samples")),
                        )
                    })
                    .when(exists, |preview| {
                        preview.child(
                            div()
                                .text_size(crate::theme::FONT_TEXT)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(t.meter_warn)
                                .child(tr(
                                    "A project of this name is there: saving asks to replace it.",
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(button(t, "save-cancel", tr("Cancel"), false).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_save_panel(cx)),
                    ))
                    .child(
                        button(t, "save-confirm", tr("Save"), !name.is_empty()).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_save_panel(cx)),
                        ),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                // Nothing behind it takes clicks or scrolls.
                .occlude()
                .flex()
                // A column: the sheet shrinks to a small window.
                .flex_col()
                .items_center()
                .pb(px(16.0))
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_save_panel(cx)),
                )
                .child(card),
        )
    }
}

/// A panel button; `primary` is lit in the accent.
pub(crate) fn button(
    t: &Theme,
    id: &'static str,
    label: &'static str,
    primary: bool,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(if primary { t.accent } else { t.border })
        .bg(if primary {
            crate::widgets::mix_over(t.control, t.accent, 0.25)
        } else {
            t.control
        })
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if primary { t.accent } else { t.text })
        .cursor_pointer()
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{SampleRate, Tempo};

    fn project(bpm: f64, scale: Option<Scale>) -> Project {
        let mut project = Project::new(
            "Untitled",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(bpm).expect("tempo"),
        );
        project.scale = scale;
        project
    }

    fn name(value: &str) -> Vec<(String, String)> {
        vec![("name".to_owned(), value.to_owned())]
    }

    #[test]
    fn a_template_fills_in_inputs_and_project_values() {
        let b_minor = Some(Scale {
            root: 11,
            mode: Mode::Minor,
        });
        let template = "{input.name} - {project.scale} - {project.bpm}BPM";
        assert_eq!(
            render(
                template,
                &name("keep it"),
                &Values::of(&project(108.0, b_minor))
            ),
            "keep it - Bm - 108BPM"
        );
        // No scale: its part goes, with its separator.
        assert_eq!(
            render(
                template,
                &name("creepy"),
                &Values::of(&project(133.5, None))
            ),
            "creepy - 133.5BPM"
        );
        // Slashes cannot be in a folder name.
        assert_eq!(
            render(
                "{input.name}",
                &name("a/b"),
                &Values::of(&project(120.0, None))
            ),
            "a-b"
        );
        assert_eq!(
            render(
                "{input.name}",
                &name("  "),
                &Values::of(&project(120.0, None))
            ),
            ""
        );
    }

    fn typed(template: &str, name: &str) -> Vec<(String, String)> {
        typed_inputs(template, name)
    }

    fn found(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn save_as_finds_what_was_typed_in_a_templated_name() {
        let template = "{input.name} - {project.scale} - {project.bpm}BPM";
        let of = |name| {
            typed(template, name)
                .into_iter()
                .find(|(key, _)| key == "input.name")
                .map(|(_, value)| value)
        };
        // Whatever the tempo and scale are now: they may have changed since.
        assert_eq!(of("keep it - Bm - 108BPM").as_deref(), Some("keep it"));
        // A name with its own " - " comes back whole, and a scale left out is no matter.
        assert_eq!(of("a - b - Bm - 108.5BPM").as_deref(), Some("a - b"));
        assert_eq!(of("song - 120BPM").as_deref(), Some("song"));
        // Not made by the template.
        assert_eq!(of("demo"), Some("demo".to_owned()));
        assert!(typed("{input.name} (demo)", "song").is_empty());
    }

    #[test]
    fn save_as_finds_every_input_and_the_project_name() {
        assert_eq!(
            typed("{input.name} - {input.take}", "song - 2"),
            found(&[("input.name", "song"), ("input.take", "2")])
        );
        // {project.name} would otherwise grow by the rest of the template on every save.
        assert_eq!(
            typed("{project.name} - {project.bpm}BPM", "song - 120BPM"),
            found(&[("project.name", "song"), ("project.bpm", "120")])
        );
        assert_eq!(
            typed("{project.date} {input.name}", "2026-12-23 song"),
            found(&[("project.date", "2026-12-23"), ("input.name", "song")])
        );
    }

    #[test]
    fn the_preferences_example_fills_in_every_value() {
        assert_eq!(
            render(
                "{input.name} - {project.scale} - {project.bpm}BPM - {project.date} - {project.name}",
                &name("My song"),
                &Values::example(),
            ),
            "My song - Am - 120BPM - 2026-01-31 - My project"
        );
    }

    #[test]
    fn inputs_are_found_once_each_in_order() {
        assert_eq!(
            template_inputs("{input.name} - {input.take} {input.name} {project.bpm}"),
            ["name", "take"]
        );
        assert_eq!(template_inputs("plain"), Vec::<String>::new());
        assert_eq!(label("take_no"), "Take no");
    }

    #[test]
    fn today_is_a_date() {
        let date = today();
        assert_eq!(date.len(), 10);
        assert_eq!(&date[4..5], "-");
    }
}
