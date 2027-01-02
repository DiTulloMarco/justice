//! The Export sheet (Ctrl+Shift+R): renders the song, or the loop, to WAV, float WAV, FLAC
//! or MP3, as one file or one per track (stems).
//!
//! It renders offline, exactly as `justice render` does, on a background thread with its own
//! copies of the plug-ins, so playback and editing carry on meanwhile. Files go to the
//! project's `renders` folder, or `<music>/Justice/Exports` for a project not saved yet,
//! unless the sheet names another place. A file already there is replaced only on request.

use crate::text_input::{TextEdit, TextTarget};
use crate::{
    app::Workspace,
    audio_sheet::{choice, choice_row, note},
    palette::{self, Dismiss},
    theme::{self, Theme},
};
use gpui::{Context, Div, FontWeight, MouseButton, PathPromptOptions, Window, div, prelude::*, px};
use justice_core::Project;
use justice_engine::{ExportFormat, RenderedAudio};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Tails offered, in seconds: how long reverbs and releases ring on after the end. `None`
/// is "until silence".
const TAILS: [Option<f32>; 5] = [None, Some(0.0), Some(1.0), Some(2.0), Some(5.0)];

/// "Until silence" renders this long after the end at most, then ends where the sound
/// falls silent.
const SILENCE_CAP_SECONDS: f64 = 10.0;

/// Below this (-90 dBFS) a sample counts as silent: under a 16-bit file's last bit.
const SILENT: f32 = 3.2e-5;

/// Where the sound ends: one frame past the last one from `from` on that is not silent
/// in either channel, and never before `from`. Interleaved stereo.
fn sound_end(samples: &[f32], from: u64) -> u64 {
    let start = (from as usize * 2).min(samples.len());
    samples[start..]
        .chunks_exact(2)
        .rposition(|pair| pair[0].abs() > SILENT || pair[1].abs() > SILENT)
        .map_or(from, |last| from + last as u64 + 1)
}

/// The song as it is up to tick `end`, with nothing played after it: what a loop's tail
/// needs, to be the sound dying away and not the bars that follow the loop.
fn ending_at(project: &Project, end: u64) -> Project {
    let mut song = project.clone();
    let clips = song.tracks.iter().flat_map(|track| track.clips.iter());
    let all = clips.map(justice_core::Clip::id).collect();
    let mut next = song.next_id;
    let alloc = || {
        next += 1;
        next - 1
    };
    let (mut tracks, _) = justice_core::arrange::split_clips(
        &song.tracks,
        &all,
        end,
        alloc,
        &justice_core::Timing::of(&song),
    );
    for track in &mut tracks {
        if track.clips.iter().any(|clip| clip.start_tick() >= end) {
            Arc::make_mut(track)
                .clips
                .retain(|clip| clip.start_tick() < end);
        }
    }
    song.tracks = tracks;
    song.next_id = next;
    song
}

/// What to export, remembered between exports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ExportSettings {
    /// `wav`, `wav32`, `flac` or `mp3`.
    pub format: String,
    /// The loop rather than the whole song.
    pub loop_only: bool,
    /// The tail in seconds, or `None` for until silence. Saved as `tail`: an older file's
    /// `tail_seconds` was most often the old default "None" rather than a choice.
    pub tail: Option<f32>,
    /// One file per track as well as the mix.
    pub stems: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: "wav".into(),
            loop_only: false,
            tail: None,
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

/// Where the sheet was told to export to; what is not chosen follows the project.
#[derive(Clone, Debug, Default)]
pub(crate) struct ExportTo {
    /// The name as typed.
    pub name: Option<String>,
    pub folder: Option<PathBuf>,
    /// The export asked for may not fit in memory. It goes ahead only with a click on the
    /// button that says so.
    short: Option<Short>,
    /// The project it was chosen for: another one starts afresh.
    project: Option<PathBuf>,
}

/// An export that needs more memory than is free, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Short {
    needed: u64,
    free: u64,
    /// The same as a WAV would fit.
    wav_fits: bool,
}

impl Short {
    /// `None` when `frames` frames as `format` fit in `free` bytes.
    fn of(frames: u64, format: ExportFormat, free: u64) -> Option<Self> {
        let needed = justice_engine::export_memory(frames, format);
        (needed > free).then(|| Self {
            needed,
            free,
            wav_fits: justice_engine::export_memory(frames, ExportFormat::Wav24) <= free,
        })
    }

    fn message(self) -> String {
        let gigabytes = |bytes: u64| bytes as f64 / 1e9;
        let (needed, free) = (
            format!("{:.1}", gigabytes(self.needed)),
            format!("{:.1}", gigabytes(self.free)),
        );
        if self.wav_fits {
            tr_format!(
                "Not enough memory: this export needs about {needed} GB and {free} GB is free. \
                 The computer could freeze. Close other programs, or export a WAV, which needs \
                 less.",
                needed = needed,
                free = free
            )
        } else {
            tr_format!(
                "Not enough memory: this export needs about {needed} GB and {free} GB is free. \
                 The computer could freeze. Close other programs first.",
                needed = needed,
                free = free
            )
        }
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
    /// The tail, or with `until_silence` the most it may be.
    tail_frames: u64,
    until_silence: bool,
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
    let map = project.tempo_map();
    // Render up to the range's end plus the tail, then keep the range.
    let song_frames =
        map.tick_to_frame_exact(project.duration_ticks() as f64, project.sample_rate) as u64;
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
    let end = if job.until_silence {
        sound_end(&audio.samples, job.range.1)
    } else {
        job.range.1 + job.tail_frames
    };
    Ok((audio.frames(job.range.0, end), warnings))
}

fn run(mut job: Job) -> Result<Written, String> {
    std::fs::create_dir_all(&job.out_dir).map_err(|error| {
        tr_format!(
            "could not create {folder}: {error}",
            folder = job.out_dir.display(),
            error = error
        )
    })?;
    let extension = job.format.extension();
    let mut written = Written {
        files: Vec::new(),
        mix: None,
        warnings: Vec::new(),
    };
    let (mix, warnings) = render(&job, &job.project)?;
    written.warnings.extend(warnings);
    // The stems end where the mix does, so that they line up with it.
    if job.until_silence {
        job.tail_frames = (mix.samples.len() as u64 / 2 + job.range.0).saturating_sub(job.range.1);
        job.until_silence = false;
    }
    let path = job.out_dir.join(format!("{}.{extension}", job.name));
    justice_engine::write_audio(&path, &mix, job.format).map_err(|error| error.to_string())?;
    written.mix = Some(mix.stats);
    written.files.push(path);
    // Its memory back before the stems are rendered.
    drop(mix.samples);
    if job.stems {
        let dir = job.out_dir.join(format!("{} stems", job.name));
        let mut names = Vec::new();
        std::fs::create_dir_all(&dir).map_err(|error| {
            tr_format!(
                "could not create {folder}: {error}",
                folder = dir.display(),
                error = error
            )
        })?;
        let playing = stem_tracks(&job.project);
        for (number, index) in playing.into_iter().enumerate() {
            let alone = alone(&job.project, index);
            let (audio, _) = render(&job, &alone)?;
            let track_name = sanitize(&job.project.tracks[index].name);
            let name = format!("{:02} {track_name}.{extension}", number + 1);
            let path = dir.join(&name);
            names.push(name);
            justice_engine::write_audio(&path, &audio, job.format)
                .map_err(|error| error.to_string())?;
            written.files.push(path);
        }
        clear_old_stems(&dir, &names);
    }
    Ok(written)
}

/// The project with only the track at `index` to be heard, as the mixer has it: a track
/// without what it sends, a return with all that is sent to it. So the stems add up to the
/// mix before its master effects and limiter, which would shape each differently.
fn alone(project: &Project, index: usize) -> Project {
    let mut alone = project.clone();
    alone.master.limiter_enabled = false;
    alone.master.effects.clear();
    // Through its groups, which have no stem of their own.
    let through: Vec<_> = justice_core::groups::groups_of(project, &project.tracks[index])
        .iter()
        .map(|group| group.id)
        .collect();
    let is_return = project.tracks[index].kind == justice_core::TrackKind::Bus;
    for (other, track) in alone.tracks.iter_mut().enumerate() {
        let silent = crate::arrangement::silenced(project, track);
        let track = Arc::make_mut(track);
        // A soloed return hears every track that is not muted.
        track.solo = is_return && other == index;
        track.mute = if is_return {
            silent
        } else {
            other != index && !through.contains(&track.id)
        };
    }
    alone
}

/// The places of the tracks that get a stem: those heard in the mix, but not the groups, which
/// only carry their members.
fn stem_tracks(project: &Project) -> Vec<usize> {
    (0..project.tracks.len())
        .filter(|&index| {
            let track = &project.tracks[index];
            track.kind != justice_core::TrackKind::Group
                && !crate::arrangement::silenced(project, track)
        })
        .collect()
}

/// The stems the last export wrote into a folder, one name a line.
const STEM_LIST: &str = ".justice-stems";

/// Removes the stems an earlier export left in `dir` that this one (`names`) did not write
/// again: a track deleted since would still be there. Only files on the list of what Justice
/// wrote go; anything else in the folder stays.
fn clear_old_stems(dir: &Path, names: &[String]) {
    let list = dir.join(STEM_LIST);
    let old = std::fs::read_to_string(&list).unwrap_or_default();
    for name in old.lines() {
        // A plain name only: the list may not reach outside the folder.
        let plain = Path::new(name).file_name().is_some_and(|file| file == name);
        if plain && !names.iter().any(|kept| kept == name) {
            std::fs::remove_file(dir.join(name)).ok();
        }
    }
    std::fs::write(list, names.join("\n")).ok();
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

/// The file name for what was typed: without the format's extension, which is added; `None`
/// when nothing is left.
fn typed_name(typed: &str, extension: &str) -> Option<String> {
    let typed = typed.trim();
    let split = typed.len().saturating_sub(extension.len() + 1);
    let name = match (typed.get(..split), typed.get(split..)) {
        (Some(name), Some(end)) if end.eq_ignore_ascii_case(&format!(".{extension}")) => name,
        _ => typed,
    };
    (!name.trim().is_empty()).then(|| sanitize(name))
}

/// Whether exporting under `name` would write over something.
fn taken(dir: &Path, name: &str, extension: &str, stems: bool) -> bool {
    dir.join(format!("{name}.{extension}")).exists()
        || (stems && dir.join(tr_format!("{name} stems", name = name)).exists())
}

/// `name`, or with the first number that makes it free: "Song 2".
fn free_name(dir: &Path, name: &str, extension: &str, stems: bool) -> String {
    if !taken(dir, name, extension, stems) {
        return name.to_owned();
    }
    (2_u32..)
        .map(|number| format!("{name} {number}"))
        .find(|name| !taken(dir, name, extension, stems))
        .unwrap_or_else(|| name.to_owned())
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
        self.end_settings(cx);
        let project = self.store.as_ref().map(|store| store.root().to_path_buf());
        if self.export_to.project != project {
            self.export_to = ExportTo {
                project,
                ..ExportTo::default()
            };
        }
        self.export_to.short = None;
        self.export_open = true;
        window.focus(&self.palette_focus);
        cx.notify();
    }

    fn close_export(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self
            .text_edit
            .as_ref()
            .is_some_and(|edit| edit.target == TextTarget::ExportName)
        {
            self.finish_text(true, cx);
        }
        self.export_open = false;
        window.focus(&self.focus);
        cx.notify();
    }

    fn set_export(&mut self, cx: &mut Context<'_, Self>, change: impl FnOnce(&mut ExportSettings)) {
        self.export_to.short = None;
        change(&mut self.app_settings.export);
        self.app_settings.save();
        cx.notify();
    }

    /// Starts typing the file's name.
    pub(crate) fn edit_export_name(&mut self, cx: &mut Context<'_, Self>) {
        let name = self.export_name();
        self.finish_text(true, cx);
        self.text_edit = Some(TextEdit::new(TextTarget::ExportName, name, true));
        cx.notify();
    }

    fn pick_export_folder(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            this.update(cx, |this, cx| match result {
                Ok(Ok(Some(mut folders))) => {
                    if let Some(folder) = folders.pop() {
                        this.export_to.folder = Some(folder);
                        cx.notify();
                    }
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    this.notify_user(
                        tr_format!("Could not open the folder chooser: {error}", error = error),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// The folder exports go to.
    fn export_folder(&self) -> PathBuf {
        self.export_to
            .folder
            .clone()
            .unwrap_or_else(|| out_dir(self.store.as_ref().map(|store| store.root())))
    }

    /// The name of the file: what is typed or was chosen, else the project's.
    fn export_name(&self) -> String {
        let typing = self
            .text_edit
            .as_ref()
            .filter(|edit| edit.target == TextTarget::ExportName)
            .map(|edit| edit.text.as_str());
        let extension = self.app_settings.export.format().extension();
        typing
            .or(self.export_to.name.as_deref())
            .and_then(|typed| typed_name(typed, extension))
            .unwrap_or_else(|| self.project_file_name())
    }

    fn project_file_name(&self) -> String {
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

    /// Starts the export with the sheet's settings. A file of that name is written over only
    /// when `replace` says so; otherwise the new one gets a number. One that may not fit in
    /// memory starts only with `anyway`.
    fn start_export(
        &mut self,
        replace: bool,
        anyway: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.export_busy {
            return;
        }
        let settings = self.app_settings.export.clone();
        let format = settings.format();
        if !format.available() {
            self.notify_user(tr("MP3 needs lame or ffmpeg: sudo pacman -S lame"), cx);
            return;
        }
        // Plugins keep their settings themselves: read them into the project first.
        self.hosted
            .host
            .store_states(Arc::make_mut(&mut self.project));
        let project = (*self.project).clone();
        let map = project.tempo_map();
        let frame = |tick: f64| map.tick_to_frame_exact(tick, project.sample_rate) as u64;
        let ticks = if settings.loop_only {
            self.transport.loop_range
        } else {
            None
        }
        .unwrap_or((0.0, project.duration_ticks() as f64));
        if ticks.1 <= ticks.0 {
            self.notify_user(tr("Nothing to export: the song is empty"), cx);
            return;
        }
        let range = (frame(ticks.0), frame(ticks.1));
        let tail_seconds = settings.tail.map_or(SILENCE_CAP_SECONDS, f64::from);
        let tail_frames = (tail_seconds * project.sample_rate.as_f64()) as u64;
        // Running out of memory can freeze the whole computer: say so before starting.
        let song_frames = frame(project.duration_ticks() as f64);
        let frames = song_frames.max(range.1 + tail_frames);
        if !anyway {
            self.export_to.short =
                justice_engine::free_memory().and_then(|free| Short::of(frames, format, free));
            if self.export_to.short.is_some() {
                cx.notify();
                return;
            }
        }
        let folder = self.store.as_ref().map(|store| store.root().to_path_buf());
        let out_dir = self.export_folder();
        let mut name = self.export_name();
        if !replace {
            name = free_name(&out_dir, &name, format.extension(), settings.stems);
        }
        let end = ticks.1.round() as u64;
        let project = if tail_frames > 0 && end < project.duration_ticks() {
            ending_at(&project, end)
        } else {
            project
        };
        let job = Job {
            tail_frames,
            until_silence: settings.tail.is_none(),
            catalog: (*self.hosted.catalog).clone(),
            out_dir,
            name,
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
                tr("Exporting the mix and stems…")
            } else {
                tr("Exporting…")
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
                        let stems = written.files.len().saturating_sub(1);
                        let mut message = if stems > 0 {
                            tr_plural!(
                                "Exported {first} and {n} stem to {place}",
                                "Exported {first} and {n} stems to {place}",
                                stems,
                                first = first,
                                place = place
                            )
                        } else {
                            tr_format!("Exported {first} to {place}", first = first, place = place)
                        };
                        if let Some(stats) = written.mix {
                            message = tr_format!(
                                "{message} ({loudness} LUFS, peak {peak} dBTP)",
                                message = message,
                                loudness = format!("{:.1}", stats.loudness),
                                peak = format!("{:.1}", stats.true_peak_db)
                            );
                        }
                        if let Some(warning) = written.warnings.first() {
                            message = tr_format!(
                                "{message}. {warning}: it is silent",
                                message = message,
                                warning = warning
                            );
                        }
                        message
                    }
                    Err(error) => tr_format!("Export failed: {error}", error = error),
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
                tr(format.label()).to_owned(),
                if allowed {
                    tr(format.detail()).to_owned()
                } else {
                    tr("needs lame").to_owned()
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
            (false, msg("Song"), msg("start to end")),
            (true, msg("Loop"), msg("loop range")),
        ]
        .into_iter()
        .map(|(loop_only, value, detail)| {
            let selected = settings.loop_only == loop_only && (has_loop || !loop_only);
            let allowed = has_loop || !loop_only;
            choice(
                t,
                ("export-range", usize::from(loop_only)).into(),
                tr(value).to_owned(),
                if allowed {
                    tr(detail)
                } else {
                    tr("no loop set")
                }
                .to_owned(),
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
            let selected = match (settings.tail, seconds) {
                (Some(now), Some(seconds)) => (now - seconds).abs() < 0.01,
                (now, seconds) => now.is_none() && seconds.is_none(),
            };
            let (label, detail) = match seconds {
                None => (
                    tr("Until silence").to_owned(),
                    tr_format!(
                        "up to {seconds} s",
                        seconds = format!("{SILENCE_CAP_SECONDS:.0}")
                    ),
                ),
                Some(0.0) => (tr("None").to_owned(), tr("cut at the end").to_owned()),
                Some(seconds) => (
                    tr_format!("{seconds} s", seconds = format!("{seconds:.0}")),
                    tr("after the end").to_owned(),
                ),
            };
            choice(
                t,
                ("export-tail", index).into(),
                label,
                detail,
                selected,
                true,
            )
            .when(!selected, |chip| {
                chip.on_click(cx.listener(move |this, _, _, cx| {
                    this.set_export(cx, |settings| settings.tail = seconds);
                }))
            })
            .into_any_element()
        });
        let what = [
            (false, msg("Mix"), msg("one file")),
            (true, msg("Mix + stems"), msg("and one per track")),
        ]
        .into_iter()
        .map(|(stems, value, detail)| {
            let selected = settings.stems == stems;
            choice(
                t,
                ("export-stems", usize::from(stems)).into(),
                tr(value).to_owned(),
                tr(detail).to_owned(),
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
        let folder = self.export_folder();
        let name = self.export_name();
        let extension = current.extension();
        let exists = taken(&folder, &name, extension, settings.stems);
        let saved_as = if exists {
            free_name(&folder, &name, extension, settings.stems)
        } else {
            name.clone()
        };
        let typing = self
            .text_edit
            .as_ref()
            .filter(|edit| edit.target == TextTarget::ExportName);
        let quiet_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(theme::RADIUS)
                .bg(t.control)
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text)
                .cursor_pointer()
                .hover(|style| style.bg(t.border))
                .child(label)
        };
        let row = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(16.0))
                .py(px(3.0))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(48.0))
                        .text_size(crate::theme::FONT_TEXT)
                        .text_color(t.text_muted)
                        .child(label),
                )
        };
        let name_row = row(tr("Name"))
            .child(
                self.text_field(
                    t,
                    "export-name".into(),
                    TextTarget::ExportName,
                    &name,
                    typing,
                )
                .flex_1(),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text_muted)
                    .child(format!(".{extension}")),
            );
        let folder_row = row(tr("Folder"))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(16.0))
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text)
                    .child(crate::widgets::line(folder.display().to_string())),
            )
            .when(self.export_to.folder.is_some(), |row| {
                row.child(
                    quiet_button("export-folder-default", tr("Default")).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.export_to.folder = None;
                            cx.notify();
                        },
                    )),
                )
            })
            .child(
                quiet_button("export-folder", tr("Change…"))
                    .on_click(cx.listener(|this, _, _, cx| this.pick_export_folder(cx))),
            );
        let busy = self.export_busy;
        let accent = t.accent;
        let on_accent = t.canvas;
        let hover = crate::widgets::mix_over(t.accent, t.text, 0.15);

        let body = div()
            .flex()
            .flex_col()
            .pb(px(14.0))
            .child(palette::group_heading(t, tr("Format")))
            .child(choice_row().children(formats))
            .child(palette::group_heading(t, tr("Range")))
            .child(choice_row().children(ranges))
            .child(palette::group_heading(t, tr("Tail")))
            .child(choice_row().children(tails))
            .child(palette::group_heading(t, tr("Files")))
            .child(choice_row().children(what))
            .child(note(
                t,
                tr(
                    "Stems are each track alone through its own effects and the master volume, \
                 without the master limiter, so together they add up to the mix.",
                )
                .to_owned(),
            ))
            .child(palette::group_heading(t, tr("Save as")))
            .child(name_row)
            .child(folder_row);

        let short = self.export_to.short.map(|short| {
            div()
                .flex_none()
                .px(px(16.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(t.border)
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.meter_warn)
                .child(short.message())
        });
        // The buttons then say "anyway". The second click of a double-click is not that
        // choice: it was aimed at the button before the warning.
        let anyway = self.export_to.short.is_some();
        let sure = move |event: &gpui::ClickEvent| anyway && event.click_count() < 2;

        let body = crate::widgets::scroller("export-body", body);
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(t.border)
            .when(exists, |footer| {
                footer
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.meter_warn)
                            .child(tr("An export of this name is already there.")),
                    )
                    .when(!busy, |footer| {
                        footer.child(
                            quiet_button(
                                "export-replace",
                                if anyway {
                                    tr("Replace anyway")
                                } else {
                                    tr("Replace")
                                },
                            )
                            .on_click(cx.listener(
                                move |this, event, window, cx| {
                                    this.start_export(true, sure(event), window, cx)
                                },
                            )),
                        )
                    })
            })
            .child(
                div()
                    .id("export-go")
                    .flex_none()
                    .px(px(16.0))
                    .py(px(6.0))
                    .rounded(theme::RADIUS)
                    .bg(accent)
                    .text_color(on_accent)
                    .text_size(crate::theme::FONT_TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(busy, |button| button.opacity(0.5))
                    .when(!busy, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .on_click(cx.listener(move |this, event, window, cx| {
                                this.start_export(false, sure(event), window, cx);
                            }))
                    })
                    .child(if busy {
                        tr("Exporting…").to_owned()
                    } else if exists && anyway {
                        tr("Keep both anyway").to_owned()
                    } else if exists {
                        tr_format!("Keep both ({name})", name = saved_as[name.len()..].trim())
                    } else if anyway {
                        tr("Export anyway").to_owned()
                    } else {
                        tr("Export").to_owned()
                    }),
            );

        let panel = div()
            .id("export")
            .key_context(palette::CONTEXT)
            .track_focus(&self.palette_focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.close_export(window, cx);
            }))
            .on_action(cx.listener(|this, _: &palette::Confirm, window, cx| {
                // Never past the memory warning: that takes a click.
                this.start_export(false, false, window, cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(560.0))
            .max_h(px(700.0))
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
                            .text_size(crate::theme::FONT_LARGE)
                            .text_color(t.text)
                            .child(tr("Export")),
                    )
                    .child(palette::keycap(t, "Enter"))
                    .child(palette::keycap(t, "Esc")),
            )
            .child(body)
            .children(short)
            .child(footer);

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
    fn until_silence_ends_where_the_sound_does() {
        // 4 frames of song, then a tail that dies after 2 frames, then silence.
        let mut samples = vec![0.5; 8];
        samples.extend([0.1, -0.1, 0.0, 0.01, 1e-6, 0.0, 0.0, 0.0]);
        assert_eq!(sound_end(&samples, 4), 6);
        // A song that stops dead gains nothing.
        let dead = [vec![0.5; 8], vec![0.0; 20]].concat();
        assert_eq!(sound_end(&dead, 4), 4);
        // Nothing past the end at all.
        assert_eq!(sound_end(&[0.5; 8], 4), 4);
    }

    #[test]
    fn a_loops_tail_is_not_the_bars_after_it() {
        use justice_core::{SampleRate, Tempo, demo_project};
        let song = demo_project(
            "Loop",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        // The first bar of four beats at 120 bpm: 2 s.
        let bar = 4 * justice_core::TICKS_PER_QUARTER;
        assert!(song.duration_ticks() > 2 * bar);
        let looped = ending_at(&song, bar);
        looped.validate().expect("valid");
        assert_eq!(looped.duration_ticks(), bar);
        let render = |song: &Project| justice_engine::render_offline(song, 10.0).expect("renders");
        let (whole, cut) = (render(&song), render(&looped));
        // Up to shortly before the end (where clips cut there fade) it is the same song.
        let same = 2 * 95_000;
        assert_eq!(whole.samples[..same], cut.samples[..same]);
        // After it the sound dies away instead of playing on.
        let quiet = 2 * 48_000 * 6;
        assert!(
            cut.samples[quiet..]
                .iter()
                .all(|sample| sample.abs() < 0.01)
        );
    }

    #[test]
    fn until_silence_adds_no_silence_to_a_song_without_effects() {
        use justice_core::{SampleRate, Tempo, demo_project};
        let mut song = demo_project(
            "Dry",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        song.tracks
            .retain(|track| track.kind != justice_core::TrackKind::Bus);
        for track in &mut song.tracks {
            let track = Arc::make_mut(track);
            track.effects.clear();
            track.sends.clear();
        }
        let rate = song.sample_rate.as_f64();
        let end = (song.duration_ticks() as f64 * rate * 60.0
            / (song.tempo.bpm() * justice_core::TICKS_PER_QUARTER as f64)) as u64;
        let audio = justice_engine::render_offline(&song, SILENCE_CAP_SECONDS).expect("renders");
        let tail = (sound_end(&audio.samples, end) - end) as f64 / rate;
        eprintln!("dry demo: until silence adds {tail:.3} s");
        // Only the instruments' own release rings on, never the 10 s cap.
        assert!(tail < 1.5, "{tail}");
    }

    #[test]
    fn a_group_has_no_stem_and_its_members_follow_its_mute() {
        use justice_core::{SampleRate, Tempo, Track, TrackId, TrackKind, demo_project};
        let mut song = demo_project(
            "Stems",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        let id = TrackId::new(song.alloc_id());
        let ids = [song.tracks[0].id, song.tracks[1].id].into();
        let group = Track::new(id, "Group", TrackKind::Group);
        let before = stem_tracks(&song).len();
        song.tracks = justice_core::groups::group_tracks(&song.tracks, &ids, group);
        assert_eq!(stem_tracks(&song).len(), before);
        song.track_mut(id).expect("group").mute = true;
        assert_eq!(stem_tracks(&song).len(), before - 2);
    }

    #[test]
    fn stems_with_sends_and_a_group_add_up_to_the_mix() {
        use justice_core::{SampleRate, Tempo, Track, TrackId, TrackKind, TrackSend, demo_project};
        let mut song = demo_project(
            "Stems",
            SampleRate::new(48_000).expect("sample rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        song.master.limiter_enabled = false;
        song.master.effects.clear();
        let (group, bus) = (TrackId::new(song.alloc_id()), TrackId::new(song.alloc_id()));
        let ids: Vec<_> = song.tracks.iter().map(|track| track.id).collect();
        let held = [ids[0], ids[1]].into();
        let new = Track::new(group, "Group", TrackKind::Group);
        song.tracks = justice_core::groups::group_tracks(&song.tracks, &held, new);
        song.tracks
            .push(Arc::new(Track::new(bus, "Return", TrackKind::Bus)));
        for (id, pre_fader) in [(ids[0], false), (group, false), (ids[2], true)] {
            song.track_mut(id).expect("track").sends.push(TrackSend {
                to: bus,
                level_db: -6.0,
                pre_fader,
            });
        }
        let render = |song: &Project| {
            justice_engine::Renderer::new(song, 48_000)
                .expect("renderer")
                .render()
                .expect("render")
                .samples
        };
        for muted in [None, Some(ids[2])] {
            if let Some(id) = muted {
                song.track_mut(id).expect("track").mute = true;
            }
            let mix = render(&song);
            let mut sum = vec![0.0_f32; mix.len()];
            for index in stem_tracks(&song) {
                let stem = render(&alone(&song, index));
                assert!(stem.iter().any(|s| s.abs() > 1e-3), "{index} sounds");
                for (sum, sample) in sum.iter_mut().zip(stem) {
                    *sum += sample;
                }
            }
            let off = mix.iter().zip(&sum).map(|(a, b)| (a - b).abs());
            let off = off.fold(0.0, f32::max);
            assert!(off < 1e-4, "off by {off}");
        }
    }

    #[test]
    fn until_silence_is_the_default_and_an_old_file_gets_it() {
        assert_eq!(ExportSettings::default().tail, None);
        let old: ExportSettings =
            serde_json::from_str(r#"{"format":"flac","tail_seconds":0.0}"#).expect("parses");
        assert_eq!((old.tail, old.format.as_str()), (None, "flac"));
        let picked: ExportSettings = serde_json::from_str(r#"{"tail":2.0}"#).expect("parses");
        assert_eq!(picked.tail, Some(2.0));
    }

    #[test]
    fn an_export_short_of_memory_suggests_only_what_fits() {
        let hour = 48_000 * 3_600;
        assert_eq!(Short::of(48_000, ExportFormat::Flac, 1 << 30), None);
        let flac = Short::of(hour, ExportFormat::Flac, 6_000_000_000).expect("short");
        assert!(flac.wav_fits && flac.message().contains("export a WAV"));
        let long = Short::of(6 * hour, ExportFormat::Flac, 10_700_000_000).expect("short");
        assert!(!long.wav_fits && !long.message().contains("WAV"));
        let wav = Short::of(6 * hour, ExportFormat::Wav24, 10_700_000_000).expect("short");
        assert!(!wav.wav_fits);
    }

    #[test]
    fn track_names_become_safe_file_names() {
        assert_eq!(sanitize("Lead/Pad"), "Lead-Pad");
        assert_eq!(sanitize("   "), "Track");
    }

    #[test]
    fn a_typed_name_loses_its_extension() {
        assert_eq!(typed_name("Mix.WAV", "wav").as_deref(), Some("Mix"));
        assert_eq!(typed_name(" v1.2 ", "wav").as_deref(), Some("v1.2"));
        assert_eq!(typed_name("é", "flac").as_deref(), Some("é"));
        assert_eq!(typed_name(".wav", "wav"), None);
        assert_eq!(typed_name("  ", "wav"), None);
    }

    #[test]
    fn only_old_stems_of_ours_are_cleared() {
        let dir = tempfile::tempdir().expect("a folder");
        let stems = dir.path().join("Song stems");
        std::fs::create_dir(&stems).expect("made");
        let outside = dir.path().join("keep.wav");
        for path in [
            stems.join("01 Lead.wav"),
            stems.join("02 Pad.wav"),
            stems.join("mine.wav"),
            outside.clone(),
        ] {
            std::fs::write(path, "").expect("written");
        }
        // Nothing is known to be ours yet.
        clear_old_stems(&stems, &["01 Lead.wav".into(), "02 Pad.wav".into()]);
        assert!(stems.join("mine.wav").exists());
        let list = "01 Lead.wav\n02 Pad.wav\n../keep.wav";
        std::fs::write(stems.join(STEM_LIST), list).expect("written");
        clear_old_stems(&stems, &["01 Lead.wav".into()]);
        assert!(stems.join("01 Lead.wav").exists());
        assert!(!stems.join("02 Pad.wav").exists());
        assert!(stems.join("mine.wav").exists() && outside.exists());
    }

    #[test]
    fn a_second_export_gets_a_number() {
        let dir = tempfile::tempdir().expect("a folder");
        let free = |stems| free_name(dir.path(), "Song", "wav", stems);
        assert_eq!(free(true), "Song");
        std::fs::write(dir.path().join("Song.wav"), "").expect("written");
        assert_eq!(free(false), "Song 2");
        std::fs::create_dir(dir.path().join("Song 2 stems")).expect("made");
        assert_eq!(free(false), "Song 2");
        assert_eq!(free(true), "Song 3");
    }

    #[test]
    fn the_settings_name_a_format() {
        let mut settings = ExportSettings::default();
        assert_eq!(settings.format(), ExportFormat::Wav24);
        settings.format = format_key(ExportFormat::Flac).into();
        assert_eq!(settings.format(), ExportFormat::Flac);
    }
}
