//! The Export sheet (Ctrl+Shift+R): renders the song, or the loop, to WAV, float WAV, FLAC
//! or MP3, as one file or one per track (stems).
//!
//! It renders offline, exactly as `justice render` does, on a background thread with its own
//! copies of the plug-ins, so playback and editing carry on meanwhile. Files go to the
//! project's `renders` folder, or `<music>/Justice/Exports` for a project not saved yet.

use crate::{
    app::Workspace,
    audio_sheet::{choice, choice_row, note},
    palette::{self, Dismiss},
    theme::{self, Theme},
};
use gpui::{Context, Div, FontWeight, MouseButton, Window, div, prelude::*, px};
use justice_core::Project;
use justice_engine::{ExportFormat, RenderedAudio};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Tails offered, in seconds: how long reverbs and releases ring on after the end.
const TAILS: [f32; 4] = [0.0, 1.0, 2.0, 5.0];

/// What to export, remembered between exports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ExportSettings {
    /// `wav`, `wav32`, `flac` or `mp3`.
    pub format: String,
    /// The loop rather than the whole song.
    pub loop_only: bool,
    pub tail_seconds: f32,
    /// One file per track as well as the mix.
    pub stems: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: "wav".into(),
            loop_only: false,
            tail_seconds: 2.0,
            stems: false,
        }
    }
}

impl ExportSettings {
    fn format(&self) -> ExportFormat {
        ExportFormat::parse(&self.format).unwrap_or_default()
    }
}

fn format_key(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Wav24 => "wav",
        ExportFormat::WavFloat => "wav32",
        ExportFormat::Flac => "flac",
        ExportFormat::Mp3 => "mp3",
    }
}

/// One export: everything the background thread needs.
struct Job {
    project: Project,
    folder: Option<PathBuf>,
    catalog: Vec<justice_plugins::PluginInfo>,
    format: ExportFormat,
    /// Frames to keep: from, to (before the tail).
    range: (u64, u64),
    tail_frames: u64,
    stems: bool,
    out_dir: PathBuf,
    name: String,
}

/// What an export wrote.
pub(crate) struct Written {
    pub files: Vec<PathBuf>,
    pub mix: Option<justice_engine::RenderStats>,
    pub warnings: Vec<String>,
}

fn render(job: &Job, project: &Project) -> Result<(RenderedAudio, Vec<String>), String> {
    let mut plugins = justice_plugins::render_host(
        project,
        PathBuf::from("/proc/self/exe"),
        false,
        Some(job.catalog.clone()),
    );
    let mut warnings = plugins.take_errors();
    let frames_per_tick = project.sample_rate.as_f64() * 60.0
        / (project.tempo.bpm() * justice_core::TICKS_PER_QUARTER as f64);
    // Render up to the range's end plus the tail, then keep the range.
    let song_frames = (project.duration_ticks() as f64 * frames_per_tick) as u64;
    let tail_seconds = (job.range.1 + job.tail_frames).saturating_sub(song_frames) as f64
        / project.sample_rate.as_f64();
    let audio = justice_engine::render_with_plugins(
        project,
        job.folder.as_deref(),
        tail_seconds,
        &plugins.slots(),
    )
    .map_err(|error| error.to_string())?;
    plugins.tick();
    warnings.extend(plugins.take_errors());
    Ok((
        audio.frames(job.range.0, job.range.1 + job.tail_frames),
        warnings,
    ))
}

fn run(job: Job) -> Result<Written, String> {
    std::fs::create_dir_all(&job.out_dir)
        .map_err(|error| format!("could not create {}: {error}", job.out_dir.display()))?;
    let extension = job.format.extension();
    let mut written = Written {
        files: Vec::new(),
        mix: None,
        warnings: Vec::new(),
    };
    let (mix, warnings) = render(&job, &job.project)?;
    written.warnings.extend(warnings);
    let path = job.out_dir.join(format!("{}.{extension}", job.name));
    justice_engine::write_audio(&path, &mix, job.format).map_err(|error| error.to_string())?;
    written.mix = Some(mix.stats);
    written.files.push(path);
    if job.stems {
        let dir = job.out_dir.join(format!("{} stems", job.name));
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("could not create {}: {error}", dir.display()))?;
        // Each track alone, as the mixer has it (so the stems add up to the mix), but
        // without the master limiter, which would shape each differently.
        let playing: Vec<usize> = (0..job.project.tracks.len())
            .filter(|index| {
                let track = &job.project.tracks[*index];
                let soloing = job.project.tracks.iter().any(|track| track.solo);
                !track.mute && (!soloing || track.solo)
            })
            .collect();
        for (number, index) in playing.into_iter().enumerate() {
            let mut alone = job.project.clone();
            alone.master.limiter_enabled = false;
            for (other, track) in alone.tracks.iter_mut().enumerate() {
                let track = Arc::make_mut(track);
                track.solo = false;
                track.mute = other != index;
            }
            let (audio, _) = render(&job, &alone)?;
            let track_name = sanitize(&job.project.tracks[index].name);
            let path = dir.join(format!("{:02} {track_name}.{extension}", number + 1));
            justice_engine::write_audio(&path, &audio, job.format)
                .map_err(|error| error.to_string())?;
            written.files.push(path);
        }
    }
    Ok(written)
}

/// A name safe as a file name.
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c == '/' || c == '\0' { '-' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "Track".into()
    } else {
        cleaned.into()
    }
}

/// Where exports go: the project's `renders`, else `<music>/Justice/Exports`.
fn out_dir(store: Option<&Path>) -> PathBuf {
    match store {
        Some(root) => root.join("renders"),
        None => justice_project::projects_folder()
            .and_then(|projects| projects.parent().map(|justice| justice.join("Exports")))
            .unwrap_or_else(|| PathBuf::from("Exports")),
    }
}

impl Workspace {
    pub(crate) fn open_export(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.palette = None;
        self.audio_sheet = None;
        self.preferences_open = false;
        self.export_open = true;
        window.focus(&self.palette_focus);
        cx.notify();
    }

    fn close_export(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.export_open = false;
        window.focus(&self.focus);
        cx.notify();
    }

    fn set_export(&mut self, cx: &mut Context<'_, Self>, change: impl FnOnce(&mut ExportSettings)) {
        change(&mut self.app_settings.export);
        self.app_settings.save();
        cx.notify();
    }

    /// The name of the file: the project's.
    fn export_name(&self) -> String {
        let name = self
            .store
            .as_ref()
            .and_then(|store| {
                store
                    .document_path()
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| self.project.name.clone());
        sanitize(&name)
    }

    /// Starts the export with the sheet's settings.
    fn start_export(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.export_busy {
            return;
        }
        let settings = self.app_settings.export.clone();
        let format = settings.format();
        if !format.available() {
            self.notify_user("MP3 needs lame or ffmpeg: sudo pacman -S lame", cx);
            return;
        }
        // Plugins keep their settings themselves: read them into the project first.
        self.hosted
            .host
            .store_states(Arc::make_mut(&mut self.project));
        let project = (*self.project).clone();
        let frames_per_tick = project.sample_rate.as_f64() * 60.0
            / (project.tempo.bpm() * justice_core::TICKS_PER_QUARTER as f64);
        let ticks = if settings.loop_only {
            self.transport.loop_range
        } else {
            None
        }
        .unwrap_or((0.0, project.duration_ticks() as f64));
        if ticks.1 <= ticks.0 {
            self.notify_user("Nothing to export: the song is empty", cx);
            return;
        }
        let range = (
            (ticks.0 * frames_per_tick) as u64,
            (ticks.1 * frames_per_tick) as u64,
        );
        let folder = self.store.as_ref().map(|store| store.root().to_path_buf());
        let job = Job {
            tail_frames: (f64::from(settings.tail_seconds) * project.sample_rate.as_f64()) as u64,
            catalog: (*self.hosted.catalog).clone(),
            out_dir: out_dir(folder.as_deref()),
            name: self.export_name(),
            project,
            folder,
            format,
            range,
            stems: settings.stems,
        };
        self.export_busy = true;
        self.close_export(window, cx);
        self.notify_user(
            if settings.stems {
                "Exporting the mix and stems…"
            } else {
                "Exporting…"
            },
            cx,
        );
        let task = cx.background_executor().spawn(async move { run(job) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.export_busy = false;
                let message = match result {
                    Ok(written) => {
                        let place = written
                            .files
                            .first()
                            .and_then(|file| file.parent())
                            .map(|dir| dir.display().to_string())
                            .unwrap_or_default();
                        let first = written
                            .files
                            .first()
                            .and_then(|file| file.file_name())
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let level = written.mix.map_or_else(String::new, |stats| {
                            format!(
                                " ({:.1} LUFS, peak {:.1} dBTP)",
                                stats.loudness, stats.true_peak_db
                            )
                        });
                        let stems = if written.files.len() > 1 {
                            format!(" and {} stems", written.files.len() - 1)
                        } else {
                            String::new()
                        };
                        let warned = written
                            .warnings
                            .first()
                            .map(|warning| format!(". {warning}: it is silent"))
                            .unwrap_or_default();
                        format!("Exported {first}{stems} to {place}{level}{warned}")
                    }
                    Err(error) => format!("Export failed: {error}"),
                };
                this.notify_device(message, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The Export sheet.
    pub(crate) fn export_view(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<Div> {
        if !self.export_open {
            return None;
        }
        let settings = &self.app_settings.export;
        let current = settings.format();
        let formats = ExportFormat::ALL.into_iter().map(|format| {
            let selected = format == current;
            let allowed = format.available();
            choice(
                t,
                ("export-format", format as usize).into(),
                format.label().to_owned(),
                if allowed {
                    format.detail().to_owned()
                } else {
                    "needs lame".to_owned()
                },
                selected,
                allowed,
            )
            .when(!selected && allowed, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_export(cx, |settings| settings.format = format_key(format).into());
                }))
            })
            .into_any_element()
        });
        let has_loop = self.transport.loop_range.is_some();
        let ranges = [
            (false, "Song", "start to end"),
            (true, "Loop", "loop range"),
        ]
        .into_iter()
        .map(|(loop_only, value, detail)| {
            let selected = settings.loop_only == loop_only && (has_loop || !loop_only);
            let allowed = has_loop || !loop_only;
            choice(
                t,
                ("export-range", usize::from(loop_only)).into(),
                value.to_owned(),
                if allowed { detail } else { "no loop set" }.to_owned(),
                selected,
                allowed,
            )
            .when(!selected && allowed, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_export(cx, |settings| settings.loop_only = loop_only);
                }))
            })
            .into_any_element()
        });
        let tails = TAILS.into_iter().enumerate().map(|(index, seconds)| {
            let selected = (settings.tail_seconds - seconds).abs() < 0.01;
            choice(
                t,
                ("export-tail", index).into(),
                if seconds == 0.0 {
                    "None".to_owned()
                } else {
                    format!("{seconds:.0} s")
                },
                if seconds == 0.0 {
                    "cut at the end"
                } else {
                    "after the end"
                }
                .to_owned(),
                selected,
                true,
            )
            .when(!selected, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_export(cx, |settings| settings.tail_seconds = seconds);
                }))
            })
            .into_any_element()
        });
        let what = [
            (false, "Mix", "one file"),
            (true, "Mix + stems", "and one per track"),
        ]
        .into_iter()
        .map(|(stems, value, detail)| {
            let selected = settings.stems == stems;
            choice(
                t,
                ("export-stems", usize::from(stems)).into(),
                value.to_owned(),
                detail.to_owned(),
                selected,
                true,
            )
            .when(!selected, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_export(cx, |settings| settings.stems = stems);
                }))
            })
            .into_any_element()
        });
        let destination = out_dir(self.store.as_ref().map(|store| store.root())).join(format!(
            "{}.{}",
            self.export_name(),
            current.extension()
        ));
        let busy = self.export_busy;
        let accent = t.accent;
        let on_accent = t.canvas;
        let hover = crate::widgets::mix_over(t.accent, t.text, 0.15);

        let body = div()
            .id("export-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .pb(px(6.0))
            .overflow_y_scroll()
            .child(palette::group_heading(t, "Format"))
            .child(choice_row().children(formats))
            .child(palette::group_heading(t, "Range"))
            .child(choice_row().children(ranges))
            .child(palette::group_heading(t, "Tail"))
            .child(choice_row().children(tails))
            .child(palette::group_heading(t, "Files"))
            .child(choice_row().children(what))
            .child(note(
                t,
                "Stems are each track alone through its own effects and the master volume, \
                 without the master limiter, so together they add up to the mix."
                    .to_owned(),
            ))
            .child(note(t, format!("Saved as {}", destination.display())));

        let footer = div()
            .flex()
            .flex_none()
            .justify_end()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(t.border)
            .child(
                div()
                    .id("export-go")
                    .px(px(16.0))
                    .py(px(6.0))
                    .rounded(theme::RADIUS)
                    .bg(accent)
                    .text_color(on_accent)
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(busy, |button| button.opacity(0.5))
                    .when(!busy, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_export(window, cx);
                            }))
                    })
                    .child(if busy { "Exporting…" } else { "Export" }),
            );

        let panel = div()
            .id("export")
            .key_context(palette::CONTEXT)
            .track_focus(&self.palette_focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.close_export(window, cx);
            }))
            .on_action(cx.listener(|this, _: &palette::Confirm, window, cx| {
                this.start_export(window, cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(560.0))
            .max_h(px(600.0))
            .mt(px(56.0))
            .rounded(theme::RADIUS_LARGE)
            .overflow_hidden()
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
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(48.0))
                    .px(px(16.0))
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(15.0))
                            .text_color(t.text)
                            .child("Export"),
                    )
                    .child(palette::keycap(t, "Enter"))
                    .child(palette::keycap(t, "Esc")),
            )
            .child(body)
            .child(footer);

        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .bg(gpui::Rgba {
                    a: 0.45,
                    ..t.canvas
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_export(window, cx)),
                )
                .child(panel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_names_become_safe_file_names() {
        assert_eq!(sanitize("Lead/Pad"), "Lead-Pad");
        assert_eq!(sanitize("   "), "Track");
    }

    #[test]
    fn the_settings_name_a_format() {
        let mut settings = ExportSettings::default();
        assert_eq!(settings.format(), ExportFormat::Wav24);
        settings.format = format_key(ExportFormat::Flac).into();
        assert_eq!(settings.format(), ExportFormat::Flac);
    }
}
