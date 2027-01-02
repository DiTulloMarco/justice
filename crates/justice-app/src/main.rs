//! The Justice command-line interface and application entry point.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use justice_audio::AudioSettings;
use justice_core::{Project, SampleRate, Tempo, demo_project};
use justice_engine::{ExportFormat, render_with_plugins, write_audio};
use justice_project::ProjectStore;
use std::path::{Path, PathBuf};

/// A Linux-first, GPU-accelerated DAW.
#[derive(Debug, Parser)]
#[command(name = "justice", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a new project folder.
    New {
        /// Folder that will contain the project.
        path: PathBuf,
        /// Project name. Defaults to the folder name.
        #[arg(long)]
        name: Option<String>,
        /// Tempo in beats per minute.
        #[arg(long, default_value_t = 120.0)]
        tempo: f64,
        /// Sample rate in hertz.
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Start from the built-in demo arrangement.
        #[arg(long)]
        demo: bool,
    },
    /// Render a project to an audio file: WAV, float WAV, FLAC or MP3.
    Render {
        /// Project folder or `.jstc` document.
        project: PathBuf,
        /// Output path. Defaults to `<project>/renders/<name>.<extension>`.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Seconds of release tail rendered after the last clip.
        #[arg(long, default_value_t = 0.5)]
        tail: f64,
        /// wav (24-bit), wav32 (float), flac or mp3 (needs lame or ffmpeg). Defaults to the
        /// output's extension, else wav.
        #[arg(short, long)]
        format: Option<String>,
    },
    /// Print a summary of a project.
    Info {
        /// Project folder or `.jstc` document.
        project: PathBuf,
    },
    /// Rescue a project that will not open or crashes Justice. With no options it only
    /// reports; fixes are saved as a new "<name> (repaired)" folder beside the original,
    /// which is never changed.
    #[command(
        after_help = "Put the project first, as options may take several values:\n  \
        justice repair MySong --remove-plugins Vital\n  \
        justice repair MySong --relink ~/Samples --drop-missing-samples"
    )]
    Repair {
        /// Project folder or `.jstc` document.
        project: PathBuf,
        /// Remove plug-ins: the ones named (case ignored), or all of them with no names.
        #[arg(long, num_args = 0.., value_name = "NAME")]
        remove_plugins: Option<Vec<String>>,
        /// Look for missing samples by file name in these folders (and their subfolders).
        #[arg(long, num_args = 1.., value_name = "FOLDER")]
        relink: Vec<PathBuf>,
        /// Drop what plays samples that are not found (audio clips, sampler and pad samples).
        #[arg(long)]
        drop_missing_samples: bool,
    },
    /// List the audio output devices and what each supports.
    Devices,
    /// List the MIDI keyboards and controllers Justice connects to.
    Midi,
    /// Runs one plug-in for a Justice process (started by Justice, not by hand).
    #[command(hide = true)]
    PluginHost,
    /// Scan for CLAP plugins and list them. The list is saved for the interface.
    Plugins {
        /// Print the result as JSON (the interface scans this way, in a child process).
        #[arg(long)]
        json: bool,
    },
    /// Play a project through the audio device chosen in the settings, without the interface.
    Play {
        /// Project folder or `.jstc` document. Defaults to the demo arrangement.
        project: Option<PathBuf>,
        /// Seconds to play. Defaults to the project's length plus one second of tail.
        #[arg(long)]
        seconds: Option<f64>,
        /// Loop the whole arrangement (for long stability runs with `--seconds`).
        #[arg(long = "loop")]
        looped: bool,
        /// Seconds between status lines; load is the peak over each interval.
        #[arg(long, default_value_t = 0.25)]
        every: f64,
    },
    /// Write the drum machine's built-in sounds as WAV files, for the sample library.
    Kit {
        /// Folder to write into. Defaults to `<sample library>/Justice Kit`.
        folder: Option<PathBuf>,
    },
    /// Print the sample library folder.
    Samples,
    /// Open the graphical interface.
    Ui {
        /// Project folder or `.jstc` document. Defaults to the demo arrangement.
        project: Option<PathBuf>,
        /// Open this backup of the project instead of its saved document, as unsaved
        /// changes (crash recovery).
        #[arg(long, requires = "project")]
        recover: Option<PathBuf>,
        /// Start on a new, empty project instead of the demo arrangement.
        #[arg(long, conflicts_with = "project")]
        new: bool,
        /// Start a new project from this template (a project folder).
        #[arg(long, conflicts_with_all = ["project", "new", "unsaved"])]
        template: Option<PathBuf>,
        /// Open this automatic backup of an unsaved session, as unsaved changes.
        #[arg(long, conflicts_with_all = ["project", "new"])]
        unsaved: Option<PathBuf>,
        /// Safe mode: open without loading plug-ins (they stay in the project, with their
        /// settings), for a project whose plug-in crashes Justice.
        #[arg(long)]
        safe: bool,
    },
}

/// Ends quietly when whatever reads the output stops early (`justice info … | head`), where
/// `println!` would panic.
fn end_with_the_pipe() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let closed = info.payload().downcast_ref::<String>().is_some_and(|text| {
            text.starts_with("failed printing to stdout") && text.contains("Broken pipe")
        });
        if closed {
            std::process::exit(0);
        }
        report(info);
    }));
}

fn main() -> Result<()> {
    end_with_the_pipe();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::New {
            path,
            name,
            tempo,
            sample_rate,
            demo,
        } => new_project(path, name, tempo, sample_rate, demo),
        Command::Render {
            project,
            output,
            tail,
            format,
        } => render_project(project, output, tail, format.as_deref()),
        Command::Info { project } => info_project(project),
        Command::Repair {
            project,
            remove_plugins,
            relink,
            drop_missing_samples,
        } => repair_project(&project, remove_plugins, &relink, drop_missing_samples),
        Command::Devices => devices(),
        Command::Midi => midi_sources(),
        Command::Plugins { json } => list_plugins(json),
        Command::PluginHost => std::process::exit(justice_plugins::remote::serve(|rate| {
            justice_audio::promote_audio_thread(justice_engine::INTERNAL_BLOCK_FRAMES as u32, rate);
        })),
        Command::Play {
            project,
            seconds,
            looped,
            every,
        } => play(project, seconds, looped, every),
        Command::Kit { folder } => write_kit(folder),
        Command::Samples => {
            let library = justice_project::sample_library().context("no home folder")?;
            println!("{}", library.display());
            Ok(())
        }
        Command::Ui {
            project,
            recover,
            new,
            template,
            unsaved,
            safe,
        } => ui(project, recover, new, template, unsaved, safe),
    }
}

fn write_kit(folder: Option<PathBuf>) -> Result<()> {
    let folder = match folder {
        Some(folder) => folder,
        None => justice_project::sample_library()
            .context("no home folder")?
            .join("Justice Kit"),
    };
    render_kit(&folder)?;
    println!(
        "Wrote {} sounds to {}",
        justice_core::DrumSound::ALL.len(),
        folder.display()
    );
    Ok(())
}

/// On the first start (no sample library yet), creates the library with the starter kit,
/// as `make install` does; a packaged install (AUR) has no per-user step to do it.
fn first_run_library() {
    let Some(library) = justice_project::sample_library() else {
        return;
    };
    if library.exists() {
        return;
    }
    if let Err(error) = render_kit(&library.join("Justice Kit")) {
        eprintln!("Could not create the sample library: {error:#}");
    }
}

/// Renders the built-in drum sounds as WAV files into `folder` (created if needed).
fn render_kit(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)
        .with_context(|| format!("could not create {}", folder.display()))?;
    for sound in justice_core::DrumSound::ALL {
        let path = folder.join(format!("{}.wav", sound.name()));
        let audio = justice_engine::render_sound(sound, 48_000.0);
        justice_engine::write_mono_wav(&path, 48_000, &audio)
            .with_context(|| format!("could not write {}", path.display()))?;
    }
    Ok(())
}

fn new_project(
    path: PathBuf,
    name: Option<String>,
    tempo: f64,
    sample_rate: u32,
    demo: bool,
) -> Result<()> {
    let name = match name {
        Some(name) => name,
        None => path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .context("project folder must have a valid name; pass --name")?,
    };

    let sample_rate = SampleRate::new(sample_rate)
        .with_context(|| format!("invalid sample rate {sample_rate} Hz"))?;
    let tempo = Tempo::new(tempo).with_context(|| format!("invalid tempo {tempo} BPM"))?;

    let project = if demo {
        demo_project(name, sample_rate, tempo)
    } else {
        Project::new(name, sample_rate, tempo)
    };

    let store = ProjectStore::create(&path, &project)
        .with_context(|| format!("could not create project at {}", path.display()))?;

    println!("Created {}", store.document_path().display());
    println!("  folder: {}", store.root().display());
    println!("  tempo:  {:.2} BPM", project.tempo.bpm());
    println!("  rate:   {} Hz", project.sample_rate.get());
    println!("  tracks: {}", project.tracks.len());
    Ok(())
}

fn midi_sources() -> Result<()> {
    let sources = justice_midi::sources().context("could not read the MIDI sources")?;
    if sources.is_empty() {
        println!("No MIDI keyboards or controllers connected.");
    }
    for source in sources {
        println!("{}  ({})", source.name, source.id);
    }
    Ok(())
}

fn list_plugins(json: bool) -> Result<()> {
    let report = justice_plugins::scan_report(&justice_plugins::default_paths());
    if let Err(error) = justice_plugins::save_cache(&report.plugins) {
        tracing::warn!("could not save the plugin list: {error}");
    }
    if json {
        println!("{}", serde_json::to_string(&report)?);
        return Ok(());
    }
    if report.plugins.is_empty() {
        println!("No plugins found. Justice looks in:");
        for (format, path) in justice_plugins::default_paths().iter() {
            println!("  {}  ({})", path.display(), format.label());
        }
    }
    for plugin in &report.plugins {
        let kind = match plugin.kind {
            justice_plugins::PluginKind::Instrument => "instrument",
            justice_plugins::PluginKind::Effect => "effect",
        };
        let format = plugin.format.label();
        if plugin.vendor.is_empty() {
            println!("{}  ({kind}, {format})", plugin.name);
        } else {
            println!("{}  ({kind}, {format}, {})", plugin.name, plugin.vendor);
        }
        println!("  {}  {}", plugin.id, plugin.path.display());
    }
    for (bundle, error) in &report.failed {
        println!("Could not load {}: {error}", bundle.display());
    }
    Ok(())
}

/// Starts the plugins a project uses, for an offline render.
fn project_plugins(project: &Project, realtime: bool) -> justice_plugins::PluginHost {
    let mut host =
        justice_plugins::render_host(project, PathBuf::from("/proc/self/exe"), realtime, None);
    for error in host.take_errors() {
        eprintln!("warning: {error}; it is silent in this render");
    }
    host
}

fn render_project(
    project: PathBuf,
    output: Option<PathBuf>,
    tail: f64,
    format: Option<&str>,
) -> Result<()> {
    let format = match format {
        Some(name) => ExportFormat::parse(name)
            .with_context(|| format!("unknown format {name}: use wav, wav32, flac or mp3"))?,
        None => output
            .as_deref()
            .and_then(|path| path.extension())
            .and_then(|extension| extension.to_str())
            .and_then(ExportFormat::parse)
            .unwrap_or_default(),
    };
    let (store, project) = ProjectStore::open(&project)
        .with_context(|| format!("could not open project at {}", project.display()))?;

    let output = output.unwrap_or_else(|| {
        let stem = store
            .document_path()
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("render");
        store
            .root()
            .join("renders")
            .join(format!("{stem}.{}", format.extension()))
    });

    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }

    let mut plugins = project_plugins(&project, false);
    let audio = render_with_plugins(&project, Some(store.root()), tail, &plugins.slots())
        .context("offline render failed")?;
    // A plug-in that crashed during the render is silent from then on: say so.
    plugins.tick();
    for error in plugins.take_errors() {
        eprintln!("warning: {error}");
    }
    drop(plugins);
    write_audio(&output, &audio, format)
        .with_context(|| format!("could not write {}", output.display()))?;

    let stats = &audio.stats;
    println!("Rendered {}", output.display());
    println!("  duration: {:.2} s", stats.seconds);
    println!("  frames:   {}", stats.frames);
    println!("  peak:     {:.4}", stats.peak);
    println!("  rms:      {:.4}", stats.rms);
    println!("  loudness: {:.1} LUFS integrated", stats.loudness);
    println!("  true peak: {:.1} dBTP", stats.true_peak_db);
    if stats.nan_samples > 0 {
        println!(
            "  warning:  {} non-finite samples were silenced",
            stats.nan_samples
        );
    }
    Ok(())
}

fn play(path: Option<PathBuf>, seconds: Option<f64>, looped: bool, every: f64) -> Result<()> {
    let (folder, project) = match path {
        Some(path) => {
            let (store, project) = ProjectStore::open(&path)
                .with_context(|| format!("could not open project at {}", path.display()))?;
            (Some(store.root().to_path_buf()), project)
        }
        None => (
            None,
            demo_project("Demo", SampleRate::default(), Tempo::new(120.0)?),
        ),
    };
    let mut audio =
        justice_ui::audio::LiveAudio::start(&AudioSettings::load(), project.sample_rate)
            .context("could not start audio output")?;
    let config = audio.stream.config;
    println!(
        "playing {} on {} ({} Hz, {} frames, {:.1} ms)",
        project.name,
        audio.stream.device.name,
        config.sample_rate.get(),
        config.buffer_frames,
        config.buffer_millis()
    );
    audio.engine.set_sample_folder(folder);
    // Its plug-ins, each in a helper process, live: a late block is dropped, not waited for.
    let mut plugins = project_plugins(&project, true);
    audio.engine.set_plugins(plugins.slots());
    audio.engine.set_project(&project);
    if audio.engine.make_wanted() {
        audio.engine.set_project(&project);
    }
    if looped {
        audio
            .engine
            .set_loop(Some((0.0, project.duration_ticks() as f64)));
    }
    audio.engine.play(0.0);
    let seconds = seconds.unwrap_or(project.duration_seconds() + 1.0);
    let start = std::time::Instant::now();
    let tick = std::time::Duration::from_millis(250);
    let mut next_report = every;
    let (mut peak, mut load, mut max_load) = (0.0_f32, 0.0_f32, 0.0_f32);
    while start.elapsed().as_secs_f64() < seconds {
        std::thread::sleep(tick);
        let telemetry = audio.engine.telemetry();
        let [l, r] = telemetry.take_master_peak();
        peak = peak.max(l.max(r));
        load = load.max(telemetry.take_load());
        let (position, xruns) = (telemetry.position(), telemetry.xruns());
        audio.engine.collect_garbage();
        let seen = plugins.tick();
        for error in plugins.take_errors() {
            eprintln!("warning: {error}");
        }
        if seen.slots_changed {
            audio.engine.set_plugins(plugins.slots());
            audio.engine.set_project(&project);
        }
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed >= next_report {
            next_report += every;
            max_load = max_load.max(load);
            println!(
                "  {elapsed:8.2} s  position {:6.2} s  peak {peak:5.3}  load {:4.1}%  xruns {}  \
                 late plug-in blocks {}",
                position as f64 / f64::from(config.sample_rate.get()),
                load * 100.0,
                xruns,
                justice_plugins::remote::late_blocks()
            );
            (peak, load) = (0.0, 0.0);
        }
    }
    let xruns = audio.engine.telemetry().xruns();
    audio.engine.stop();
    std::thread::sleep(std::time::Duration::from_millis(300));
    println!(
        "played {:.0} s: {xruns} xruns, {} late plug-in blocks, peak load {:.1}%",
        start.elapsed().as_secs_f64(),
        justice_plugins::remote::late_blocks(),
        max_load * 100.0
    );
    drop(plugins);
    Ok(())
}

fn devices() -> Result<()> {
    let settings = AudioSettings::load();
    let devices = justice_ui::audio::devices().context("could not list audio devices")?;
    if let Some(path) = AudioSettings::path() {
        println!("settings: {}", path.display());
    }
    for device in devices {
        let chosen = settings.device.as_deref() == Some(device.id.as_str());
        let remembered = settings.for_device(&device.id);
        let rates: Vec<String> = device
            .sample_rates
            .iter()
            .map(|hz| format!("{}", f64::from(*hz) / 1_000.0))
            .collect();
        println!(
            "{} {}{}\n    id: {}\n    rates (kHz): {}\n    buffer: {}, using {} frames",
            if chosen { "*" } else { "-" },
            device.name,
            if device.is_default { " (default)" } else { "" },
            device.id,
            rates.join(", "),
            device.buffer_range.map_or_else(
                || "any".to_owned(),
                |(min, max)| format!("{min}..{max} frames")
            ),
            remembered.buffer_frames,
        );
    }
    Ok(())
}

fn repair_project(
    path: &std::path::Path,
    remove_plugins: Option<Vec<String>>,
    relink: &[PathBuf],
    drop_missing_samples: bool,
) -> Result<()> {
    use justice_project::repair;
    let mut rescued = repair::rescue(path)
        .with_context(|| format!("could not read a project at {}", path.display()))?;
    let mut changed = !rescued.left_out.is_empty();
    if rescued.left_out.is_empty() {
        println!("The document reads correctly.");
    } else {
        println!("Left out, because it could not be read:");
        for what in &rescued.left_out {
            println!("  - {what}");
        }
    }
    let plugins = repair::plugins(&rescued.project);
    if plugins.is_empty() {
        println!("No plug-ins.");
    } else {
        println!("Plug-ins (a crashing one can be removed with --remove-plugins NAME):");
        for plugin in &plugins {
            let place = plugin
                .effect
                .map_or_else(|| "instrument".to_owned(), |n| format!("effect {}", n + 1));
            println!(
                "  - {} [{}] on \"{}\", {place}",
                plugin.name, plugin.format, plugin.track
            );
        }
    }
    let mut missing = repair::missing_samples(&rescued.project, &rescued.root);
    if !missing.is_empty() && !relink.is_empty() {
        let wanted = repair::missing_sample_paths(&rescued.project, &rescued.root);
        let (found, _) = repair::find_samples(&wanted, relink);
        for (source, path) in &found {
            println!("Found {source} at {path}.");
        }
        if !found.is_empty() {
            rescued
                .project
                .rename_samples(|source| found.get(source).cloned());
            changed = true;
            missing = repair::missing_samples(&rescued.project, &rescued.root);
        }
    }
    if missing.is_empty() {
        println!("All samples are found.");
    } else {
        println!("Samples not found (--drop-missing-samples removes what plays them):");
        for sample in &missing {
            println!("  - {sample}");
        }
    }
    if let Some(names) = remove_plugins {
        for name in &names {
            if !plugins
                .iter()
                .any(|plugin| plugin.name.eq_ignore_ascii_case(name))
            {
                println!("No plug-in named {name}.");
            }
        }
        for removed in counted(repair::remove_plugins(&mut rescued.project, &names)) {
            println!("Removed {removed}.");
            changed = true;
        }
    }
    if drop_missing_samples {
        for dropped in counted(repair::drop_samples(&mut rescued.project, &missing)) {
            println!("Dropped {dropped}.");
            changed = true;
        }
    }
    if changed {
        let target = repair::write_repaired(&rescued.root, &rescued.project)
            .context("could not save the repaired project")?;
        println!("Saved the repaired project as {}", target.display());
        println!("The original was not changed.");
    }
    Ok(())
}

/// Lines in their first order, each once, with "(×3)" when it came several times.
fn counted(lines: Vec<String>) -> Vec<String> {
    let mut unique: Vec<(String, usize)> = Vec::new();
    for line in lines {
        match unique.iter_mut().find(|(kept, _)| *kept == line) {
            Some((_, count)) => *count += 1,
            None => unique.push((line, 1)),
        }
    }
    unique
        .into_iter()
        .map(|(line, count)| {
            if count == 1 {
                line
            } else {
                format!("{line} (×{count})")
            }
        })
        .collect()
}

fn info_project(path: PathBuf) -> Result<()> {
    let (store, project) = ProjectStore::open(&path)
        .with_context(|| format!("could not open project at {}", path.display()))?;

    println!("{}", project.name);
    println!("  document: {}", store.document_path().display());
    println!("  folder:   {}", store.root().display());
    println!("  tempo:    {:.2} BPM", project.tempo.bpm());
    println!(
        "  meter:    {}/{}",
        project.time_signature.numerator(),
        project.time_signature.denominator()
    );
    println!("  rate:     {} Hz", project.sample_rate.get());
    println!("  length:   {:.2} s", project.duration_seconds());
    println!("  tracks:   {}", project.tracks.len());
    for track in &project.tracks {
        let kind = match track.kind {
            justice_core::TrackKind::Instrument => "instrument",
            justice_core::TrackKind::Audio => "audio",
            justice_core::TrackKind::Bus => "bus",
            justice_core::TrackKind::Group => "group",
        };
        println!(
            "    - {} [{kind}] {:.1} dB, pan {:.2}, {} clip(s)",
            track.name,
            track.volume_db,
            track.pan,
            track.clips.len()
        );
    }
    Ok(())
}

fn ui(
    project: Option<PathBuf>,
    recover: Option<PathBuf>,
    new: bool,
    template: Option<PathBuf>,
    unsaved: Option<PathBuf>,
    safe: bool,
) -> Result<()> {
    first_run_library();
    if let Some(backup) = unsaved {
        let project = justice_project::unsaved::read(&backup)
            .with_context(|| format!("could not read the backup {}", backup.display()))?;
        justice_ui::run(project, None, true, Some(backup), None, safe);
        return Ok(());
    }
    if let Some(template) = template {
        let project = justice_ui::new_from_template(&template)
            .with_context(|| format!("could not open the template {}", template.display()))?;
        justice_ui::run(project, None, false, None, None, safe);
        return Ok(());
    }
    let mut broken = None;
    let (project, store) = match project {
        // A project that cannot be opened: an empty one, asking about repairing it.
        Some(path) if recover.is_none() && ProjectStore::open(&path).is_err() => {
            let error = ProjectStore::open(&path).err().map(|e| e.to_string());
            broken = error.map(|error| (path, error));
            (
                Project::new(
                    "Untitled",
                    SampleRate::new(48_000).expect("valid sample rate"),
                    Tempo::new(120.0).expect("valid tempo"),
                ),
                None,
            )
        }
        Some(path) => {
            let (store, mut project) = ProjectStore::open(&path)
                .with_context(|| format!("could not open project at {}", path.display()))?;
            if let Some(backup) = &recover {
                project = store
                    .read_backup(backup)
                    .with_context(|| format!("could not read the backup {}", backup.display()))?;
            }
            (project, Some(store))
        }
        None if new => (
            Project::new(
                "Untitled",
                SampleRate::new(48_000).expect("valid sample rate"),
                Tempo::new(120.0).expect("valid tempo"),
            ),
            None,
        ),
        None => (
            demo_project(
                "Justice Demo",
                SampleRate::new(48_000).expect("valid sample rate"),
                Tempo::new(124.0).expect("valid tempo"),
            ),
            None,
        ),
    };

    justice_ui::run(project, store, recover.is_some(), None, broken, safe);
    Ok(())
}
