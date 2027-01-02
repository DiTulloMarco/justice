//! Templates: songs kept to start others from, in the app menu.
//!
//! - **Save as template…** asks for a name, and whether the clips are kept. The template is
//!   a project folder of its own in Justice's settings folder (`templates/<name>`), with the
//!   samples it uses copied in, so it does not depend on the song it came from.
//! - **New from template** starts Justice on a copy without a name: saving asks for one, so
//!   the template is never written over. Its samples are read from the template until then.

use crate::{
    app::Workspace,
    projects::Opening,
    text_input::{TextEdit, TextTarget},
    theme::{self, Theme},
};
use gpui::{ClickEvent, Context, Div, MouseButton, div, prelude::*, px};
use justice_core::Project;
use justice_i18n::{tr, tr_format};
use justice_project::{ProjectError, ProjectStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The open "Save as template" sheet.
#[derive(Clone, Debug)]
pub(crate) struct TemplatePanel {
    pub name: String,
    keep_clips: bool,
}

/// Where templates are kept.
fn folder() -> Option<PathBuf> {
    Some(justice_audio::config_dir()?.join("templates"))
}

/// The templates in `folder`, by name: its folders that hold a song.
fn templates_in(folder: &Path) -> Vec<PathBuf> {
    let holds_song = |path: &Path| {
        std::fs::read_dir(path).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|ext| ext == "jstc"))
        })
    };
    let mut templates: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        // One being written starts with a dot.
        .filter(|path| !name_of(path).starts_with('.') && holds_song(path))
        .collect();
    templates.sort_by_key(|path| name_of(path).to_lowercase());
    templates
}

/// Every template, by name.
pub(crate) fn templates() -> Vec<PathBuf> {
    folder().map_or_else(Vec::new, |folder| templates_in(&folder))
}

pub(crate) fn name_of(template: &Path) -> String {
    template
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// Points samples kept in the folder `root` at their files, wherever the project goes.
fn name_samples_from(project: &mut Project, root: &Path) {
    project.rename_samples(|source| {
        (!source.is_empty() && Path::new(source).is_relative())
            .then(|| root.join(source).to_string_lossy().into_owned())
    });
}

/// `project` as a template called `name`: its samples named by where they are (`root` is its
/// folder, if it has one), its tracks not frozen, and without its clips and the automation
/// drawn for them unless they are kept.
fn as_template(project: &Project, root: Option<&Path>, name: &str, keep_clips: bool) -> Project {
    let mut template = project.clone();
    name.clone_into(&mut template.name);
    for track in &mut template.tracks {
        if track.frozen.is_some() || !keep_clips {
            let track = Arc::make_mut(track);
            // The recording of a frozen track stays with its song.
            track.frozen = None;
            if !keep_clips {
                track.clips.clear();
                track.automation.clear();
            }
        }
    }
    if !keep_clips {
        template.master_automation.clear();
    }
    if let Some(root) = root {
        name_samples_from(&mut template, root);
    }
    template
}

/// Writes `template` with its samples as a folder in `folder`, in place of one of that name.
/// `open` is the song it is made from: one started from the template being replaced reads its
/// samples from there until it is saved, so those stay, where they are.
fn write(folder: &Path, mut template: Project, open: &Project) -> Result<PathBuf, ProjectError> {
    let target = folder.join(&template.name);
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| ProjectError::Io { path, source }
    };
    // Whole before it takes the old one's place.
    let fresh = folder.join(format!(".{}.new", template.name));
    if fresh.exists() {
        std::fs::remove_dir_all(&fresh).map_err(io(&fresh))?;
    }
    let store = ProjectStore::create(&fresh, &template)?;
    for source in open.sample_sources() {
        let Ok(inside) = Path::new(&source).strip_prefix(&target) else {
            continue;
        };
        let (old, kept) = (target.join(inside), fresh.join(inside));
        if old.is_file() {
            if let Some(folder) = kept.parent() {
                std::fs::create_dir_all(folder).map_err(io(folder))?;
            }
            std::fs::copy(&old, &kept).map_err(io(&kept))?;
        }
    }
    if !crate::sample_files::collect_into(&mut template, &fresh).is_empty() {
        store.save(&template)?;
    }
    if target.exists() {
        std::fs::remove_dir_all(&target).map_err(io(&target))?;
    }
    std::fs::rename(&fresh, &target).map_err(io(&target))?;
    Ok(target)
}

/// A new song from the template at `path`.
pub fn new_from_template(path: &Path) -> Result<Project, ProjectError> {
    let (store, mut project) = ProjectStore::open(path)?;
    name_samples_from(&mut project, store.root());
    "Untitled".clone_into(&mut project.name);
    Ok(project)
}

impl Workspace {
    /// New from template → the `index`th, after asking about unsaved changes.
    pub(crate) fn open_template(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if let Some(template) = templates().into_iter().nth(index) {
            self.request_opening(Opening::Template(template), cx);
        }
    }

    /// Manage templates…: their folder in the desktop's file manager.
    pub(crate) fn manage_templates(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(folder) = folder() {
            cx.open_with_system(&folder);
        }
    }

    /// Save as template…: the sheet, with the name being typed.
    pub(crate) fn open_template_panel(&mut self, cx: &mut Context<'_, Self>) {
        let current = self.project.name.trim();
        let named = self.store.is_some();
        self.template_panel = Some(TemplatePanel {
            name: if named { current } else { "" }.to_owned(),
            keep_clips: true,
        });
        self.edit_template_name(cx);
    }

    pub(crate) fn edit_template_name(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_text(true, cx);
        if let Some(panel) = &self.template_panel {
            self.text_edit = Some(TextEdit::new(
                TextTarget::TemplateName,
                panel.name.clone(),
                true,
            ));
        }
        cx.notify();
    }

    pub(crate) fn close_template_panel(&mut self, cx: &mut Context<'_, Self>) {
        if self
            .text_edit
            .as_ref()
            .is_some_and(|edit| edit.target == TextTarget::TemplateName)
        {
            self.text_edit = None;
        }
        self.template_panel = None;
        cx.notify();
    }

    /// The name as typed so far, as a folder can have it.
    fn template_name(&self) -> String {
        let typed = match (&self.text_edit, &self.template_panel) {
            (Some(edit), _) if edit.target == TextTarget::TemplateName => &edit.text,
            (_, Some(panel)) => &panel.name,
            _ => return String::new(),
        };
        crate::save_panel::file_name(typed)
    }

    /// Save in the sheet (or Enter).
    pub(crate) fn confirm_template_panel(&mut self, cx: &mut Context<'_, Self>) {
        let name = self.template_name();
        if name.is_empty() {
            self.notify_user(tr("Give the template a name to save it."), cx);
            return;
        }
        let Some((panel, folder)) = self.template_panel.clone().zip(folder()) else {
            return;
        };
        self.close_template_panel(cx);
        // Plug-ins keep their settings themselves: read them into the project first.
        self.hosted
            .host
            .store_states(Arc::make_mut(&mut self.project));
        let root = self.store.as_ref().map(|store| store.root().to_path_buf());
        let project = self.project.clone();
        let task = cx.background_executor().spawn(async move {
            let template = as_template(&project, root.as_deref(), &name, panel.keep_clips);
            write(&folder, template, &project).map(|_| name)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let message = match result {
                    Ok(name) => tr_format!("Saved the template “{name}”.", name = name),
                    Err(error) => {
                        tr_format!("The template was not saved: {error}", error = error)
                    }
                };
                this.notify_user(message, cx);
            });
        })
        .detach();
    }

    /// The "Save as template" sheet.
    pub(crate) fn template_panel_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        use crate::save_panel::button;
        let panel = self.template_panel.as_ref()?;
        let name = self.template_name();
        let exists = !name.is_empty() && folder().is_some_and(|folder| folder.join(&name).is_dir());
        let typing = self
            .text_edit
            .as_ref()
            .filter(|edit| edit.target == TextTarget::TemplateName);
        let keep = panel.keep_clips;
        let card = div()
            .id("template-panel")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(420.0))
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
                    .text_size(theme::FONT_LARGE)
                    .text_color(t.text)
                    .child(tr("Save as template")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .min_w(px(50.0))
                            .flex_none()
                            .text_size(theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .child(tr("Name")),
                    )
                    .child(
                        self.text_field(
                            t,
                            "template-name".into(),
                            TextTarget::TemplateName,
                            &panel.name,
                            typing,
                        )
                        .flex_1(),
                    ),
            )
            .child(
                div().flex().child(
                    div()
                        .id("template-clips")
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .cursor_pointer()
                        .text_size(theme::FONT_TEXT)
                        .text_color(t.text)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(14.0))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(if keep { t.accent } else { t.text_muted })
                                .when(keep, |mark| {
                                    mark.bg(t.accent)
                                        .text_size(px(11.0))
                                        .text_color(t.canvas)
                                        .child("✓")
                                }),
                        )
                        .child(tr("Keep the clips"))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Some(panel) = &mut this.template_panel {
                                panel.keep_clips = !panel.keep_clips;
                            }
                            cx.notify();
                        })),
                ),
            )
            .when(exists, |card| {
                card.child(
                    div()
                        .text_size(theme::FONT_TEXT)
                        .text_color(t.meter_warn)
                        .child(tr("A template of this name is there: saving replaces it.")),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(button(t, "template-cancel", tr("Cancel"), false).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_template_panel(cx)),
                    ))
                    .child(
                        button(t, "template-save", tr("Save"), !name.is_empty()).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.confirm_template_panel(cx);
                            }),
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
                    cx.listener(|this, _, _, cx| this.close_template_panel(cx)),
                )
                .child(card),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use justice_core::{AudioClip, Clip, ClipId, SampleRate, Tempo, Track, TrackId, TrackKind};

    fn song() -> Project {
        let mut project = Project::new(
            "My song",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(97.0).expect("tempo"),
        );
        let mut track = Track::new(TrackId::new(1), "Guitar", TrackKind::Audio);
        track.volume_db = -4.0;
        let clip = AudioClip::new(
            ClipId::new(2),
            "Riff",
            0,
            960,
            "samples/Riff.wav".to_owned(),
        );
        track.clips.push(Clip::Audio(clip));
        project.tracks.push(Arc::new(track));
        project.next_id = 3;
        project
    }

    #[test]
    fn a_template_stands_alone_and_a_song_from_it_has_no_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("My song");
        std::fs::create_dir_all(root.join("samples")).expect("dir");
        std::fs::write(root.join("samples/Riff.wav"), b"riff").expect("write");
        std::fs::write(root.join("samples/Unused.wav"), b"unused").expect("write");
        let folder = dir.path().join("templates");

        let template = as_template(&song(), Some(&root), "Band", true);
        let path = write(&folder, template, &song()).expect("written");
        // The song it came from goes; only what the template uses was copied.
        std::fs::remove_dir_all(&root).expect("removed");
        assert!(path.join("samples/Riff.wav").is_file());
        assert!(!path.join("samples/Unused.wav").exists());
        let new = new_from_template(&path).expect("opens");
        assert_eq!(new.name, "Untitled");
        assert_eq!(new.tempo, song().tempo);
        let sources = new.sample_sources();
        assert_eq!(std::fs::read(&sources[0]).expect("found"), b"riff");

        // Again under the same name, without its clips: it takes the old one's place.
        let template = as_template(&song(), Some(&root), "Band", false);
        write(&folder, template, &song()).expect("written");
        write(&folder, as_template(&song(), None, "a duo", false), &song()).expect("written");
        let names: Vec<String> = templates_in(&folder).iter().map(|p| name_of(p)).collect();
        assert_eq!(names, ["a duo", "Band"]);
        let new = new_from_template(&path).expect("opens");
        assert!(new.tracks[0].clips.is_empty());
        assert!((new.tracks[0].volume_db + 4.0).abs() < f32::EPSILON);
        assert!(!path.join("samples/Riff.wav").exists());
    }

    #[test]
    fn a_recorded_take_goes_with_the_template() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("My song");
        std::fs::create_dir_all(root.join("samples/recordings")).expect("dir");
        std::fs::write(root.join("samples/recordings/Take 1.wav"), b"take").expect("write");
        let mut song = song();
        if let Clip::Audio(clip) = &mut Arc::make_mut(&mut song.tracks[0]).clips[0] {
            clip.source = "samples/recordings/Take 1.wav".to_owned();
            clip.takes = vec![justice_core::AudioTake::at(
                "Take 1".to_owned(),
                "samples/recordings/Take 1.wav",
                0,
            )];
            clip.comp_range(0, 960, 0);
        }
        let folder = dir.path().join("templates");
        let template = as_template(&song, Some(&root), "Band", true);
        let path = write(&folder, template, &song).expect("written");
        std::fs::remove_dir_all(&root).expect("removed");
        let new = new_from_template(&path).expect("opens");
        for source in new.sample_sources() {
            assert_eq!(std::fs::read(&source).expect(&source), b"take");
        }
        let Clip::Audio(clip) = &new.tracks[0].clips[0] else {
            panic!("audio");
        };
        assert_eq!(clip.takes[0].source, clip.source);
    }

    #[test]
    fn a_song_from_a_template_keeps_its_samples_when_it_replaces_that_template() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("My song");
        std::fs::create_dir_all(root.join("samples")).expect("dir");
        std::fs::write(root.join("samples/Riff.wav"), b"riff").expect("write");
        let folder = dir.path().join("templates");
        let template = as_template(&song(), Some(&root), "Band", true);
        let path = write(&folder, template, &song()).expect("written");

        // Not saved yet, its samples are the template's; the new one has no clips.
        let open = new_from_template(&path).expect("opens");
        let again = as_template(&open, None, "Band", false);
        write(&folder, again, &open).expect("written");
        let source = &open.sample_sources()[0];
        assert_eq!(std::fs::read(source).expect("still there"), b"riff");
        let new = new_from_template(&path).expect("opens");
        assert!(new.tracks[0].clips.is_empty(), "replaced");
    }
}
