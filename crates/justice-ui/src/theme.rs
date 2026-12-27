//! Visual tokens shared by the Justice interface.
//!
//! Colours live in a [`Theme`] stored as a GPUI global, so every view reads the same palette and
//! a theme change only needs a window refresh. Two sources exist:
//!
//! - **Omarchy:** on an [Omarchy](https://omarchy.org) desktop the palette is derived from the
//!   current theme's `colors.toml` and follows `omarchy theme set` while the app is running.
//! - **Built-in:** everywhere else, the "Industrial Dark Studio" palette from `DESIGN.md`.
//!
//! Spacing and sizes are plain constants: they do not change with the theme.

use gpui::{App, Global, Pixels, Rgba, SharedString, px, rgb};
use justice_i18n::{msg, tr, tr_format};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Environment variable that points Justice at a specific `colors.toml`, overriding Omarchy's.
pub const COLORS_PATH_ENV: &str = "JUSTICE_THEME_COLORS";
/// Environment variable that, when set to `builtin`, ignores the desktop theme entirely.
pub const THEME_ENV: &str = "JUSTICE_THEME";

/// How often the colour file is checked for changes.
const WATCH_INTERVAL: Duration = Duration::from_millis(750);

/// Whether a palette is meant for a dark or a light environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Light text on dark surfaces.
    Dark,
    /// Dark text on light surfaces.
    Light,
}

/// Where the active palette came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The palette compiled into Justice.
    Builtin,
    /// A `colors.toml` file, such as the current Omarchy theme.
    File {
        /// Theme name, when known (Omarchy writes it next to the theme directory).
        name: Option<SharedString>,
    },
}

/// The resolved colour tokens used by every view.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Where the palette came from.
    pub source: Source,
    /// Dark or light.
    pub mode: Mode,
    /// Base canvas: timeline background.
    pub canvas: Rgba,
    /// Primary panels: browser, track headers, bars.
    pub panel: Rgba,
    /// Elevated surfaces: clip containers, device cards, alternate rows.
    pub elevated: Rgba,
    /// Interactive controls at rest.
    pub control: Rgba,
    /// One-pixel hairlines and dividers.
    pub border: Rgba,
    /// Primary text.
    pub text: Rgba,
    /// Secondary metadata text.
    pub text_muted: Rgba,
    /// Disabled text.
    pub text_disabled: Rgba,
    /// Selection and active-state accent.
    pub accent: Rgba,
    /// Text drawn on top of [`Theme::accent`] or a clip colour.
    pub on_accent: Rgba,
    /// Playhead, automation dots and errors: the theme's red.
    pub record: Rgba,
    /// Recording (armed, the take, punch): a true red in every theme.
    pub recording: Rgba,
    /// Meter: nominal signal.
    pub meter_ok: Rgba,
    /// Meter: headroom warning.
    pub meter_warn: Rgba,
    /// Meter: clipping.
    pub meter_clip: Rgba,
    /// Track and clip colours, cycled by track index.
    pub clips: [Rgba; justice_core::TRACK_COLORS as usize],
}

impl Global for Theme {}

/// What kind of thing a colour marks: see [`Theme::hue`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hue {
    Instrument,
    Effect,
    Sample,
    Folder,
}

/// The red of recording. Not the theme's: some themes' red is nearer orange or brown.
const RECORDING: u32 = 0x00e5_1f2b;

impl Default for Theme {
    fn default() -> Self {
        Self::builtin()
    }
}

impl Theme {
    /// The "Industrial Dark Studio" palette from `DESIGN.md`.
    #[must_use]
    pub fn builtin() -> Self {
        let text = rgb(0xebebfa);
        Self {
            source: Source::Builtin,
            mode: Mode::Dark,
            canvas: rgb(0x141619),
            panel: rgb(0x1c1e24),
            elevated: rgb(0x252830),
            control: rgb(0x2e323c),
            border: rgb(0x323642),
            text: with_alpha(text, 0.87),
            text_muted: grey(text, rgb(0x2e323c), 0.68, READABLE),
            text_disabled: grey(text, rgb(0x1c1e24), 0.38, FAINT),
            accent: rgb(0xc82333),
            on_accent: rgb(0xebebfa),
            record: rgb(0xc82333),
            recording: rgb(RECORDING),
            meter_ok: rgb(0x3b9e6e),
            meter_warn: rgb(0xd4a338),
            meter_clip: rgb(0xff1e27),
            // Slate blue, muted teal, ochre, plum, olive, rust.
            clips: [
                rgb(0x5b6f9a),
                rgb(0x4a8a86),
                rgb(0xb08a3e),
                rgb(0x8a5f86),
                rgb(0x7d8a4a),
                rgb(0xa0634a),
            ],
        }
    }

    /// Builds a palette from an Omarchy-style `colors.toml`.
    ///
    /// Only `background` and `foreground` are required; every other key falls back to a value
    /// derived from those two or to the built-in palette.
    ///
    /// # Errors
    ///
    /// Returns an error if `background` or `foreground` is missing or not a hex colour.
    pub fn from_colors_toml(source: &str) -> Result<Self, ThemeError> {
        let colors = ColorFile::parse(source);
        let background = colors.require("background")?;
        let foreground = colors.require("foreground")?;
        let builtin = Self::builtin();

        let mode = match colors.raw("mode") {
            Some("light") => Mode::Light,
            Some("dark") => Mode::Dark,
            _ if luminance(background) > 0.5 => Mode::Light,
            _ => Mode::Dark,
        };

        // Surfaces are mixed from background towards foreground rather than taken from
        // `lighter_background`, whose meaning differs between dark and light themes.
        let surface = |amount| mix(background, foreground, amount);
        // Without lines between regions, the step from one surface to the next separates
        // them: each is found at least `SURFACE_STEP` lighter or darker than the one before
        // (`stepped`), and the arrangement's canvas moves away from the foreground. A
        // background at the end of the scale (white, black) leaves the canvas there and
        // moves the panel instead.
        let canvas = colors
            .get("dark_background")
            .filter(|canvas| apart_enough(*canvas, background))
            .or_else(|| stepped(background, background, (background, foreground), -1.0));
        let (canvas, panel) = match canvas {
            Some(canvas) => (canvas, background),
            None => {
                let canvas = surface(-1.0);
                let panel = stepped(canvas, background, (background, foreground), 1.0)
                    .unwrap_or(background);
                (canvas, panel)
            }
        };
        let further = |base: Rgba, usual: Rgba| {
            let found = stepped(base, base, (background, foreground), 1.0).unwrap_or(usual);
            if lightness_gap(usual, base) >= lightness_gap(found, base) {
                usual
            } else {
                found
            }
        };
        let elevated = further(panel, surface(0.06));
        let control = further(elevated, surface(0.10));
        let border = further(control, surface(0.16));
        let red = colors.get("red").unwrap_or(builtin.record);
        let accent = colors.get("accent").unwrap_or(builtin.accent);

        // Clip colours: the theme's hues, pulled slightly towards the panel so they sit with it.
        let matte =
            |key: &str, fallback: Rgba| mix(colors.get(key).unwrap_or(fallback), background, 0.12);

        Ok(Self {
            source: Source::File { name: None },
            mode,
            canvas,
            panel,
            elevated,
            control,
            border,
            text: foreground,
            text_muted: grey(foreground, control, 0.70, READABLE),
            text_disabled: grey(foreground, panel, 0.38, FAINT),
            accent,
            on_accent: readable_on(accent, background, foreground),
            record: red,
            recording: rgb(RECORDING),
            meter_ok: colors.get("green").unwrap_or(builtin.meter_ok),
            meter_warn: colors.get("yellow").unwrap_or(builtin.meter_warn),
            // A warning has to look like one: some themes' bright red is brown, grey or blue.
            meter_clip: builtin.meter_clip,
            clips: apart([
                matte("blue", builtin.clips[0]),
                matte("cyan", builtin.clips[1]),
                matte("yellow", builtin.clips[2]),
                matte("magenta", builtin.clips[3]),
                matte("green", builtin.clips[4]),
                matte("orange", red),
            ]),
        })
    }

    /// A clip colour, cycled by track index.
    #[must_use]
    pub fn clip_color(&self, index: usize) -> Rgba {
        self.clips[index % self.clips.len()]
    }

    /// The colour that says what kind of thing something is: an instrument, an effect, a
    /// sample or a folder. Taken from the track colours, so it follows the
    /// desktop theme.
    #[must_use]
    pub fn hue(&self, hue: Hue) -> Rgba {
        match hue {
            Hue::Instrument => self.clips[0],
            Hue::Effect => self.clips[3],
            Hue::Sample => self.clips[1],
            Hue::Folder => self.clips[2],
        }
    }

    /// [`Theme::hue`] made legible as text or an icon on a panel: lifted towards the text
    /// colour so a dark hue still reads.
    #[must_use]
    pub fn hue_ink(&self, hue: Hue) -> Rgba {
        crate::widgets::mix_over(self.hue(hue), self.text, 0.3)
    }

    /// A clip's body under its title strip: its track colour at about 30% over the lanes'
    /// panel, a little stronger while selected. Notes and waveforms are drawn on it in the
    /// full colour.
    #[must_use]
    pub fn clip_body(&self, color: Rgba, selected: bool) -> Rgba {
        // In a theme with little contrast of its own the body goes fainter, until its notes
        // can still reach 3:1 on it.
        let ink = self.clip_ink_end();
        let mut amount: f32 = if selected { 0.40 } else { 0.30 };
        loop {
            let body = crate::widgets::mix_over(self.panel, color, amount);
            if amount <= 0.06 || contrast(ink, body) >= FAINT {
                return body;
            }
            amount -= 0.02;
        }
    }

    /// Where a clip's notes are lifted towards: `text` on dark themes, black on light ones.
    fn clip_ink_end(&self) -> Rgba {
        match self.mode {
            Mode::Light => rgb(0x000000),
            Mode::Dark => self.text,
        }
    }

    /// A clip's notes and waveform on its body: the track colour, lifted only until it shows
    /// there (3:1), so it keeps its hue: towards `text` on dark themes, towards black on
    /// light ones.
    #[must_use]
    pub fn clip_content(&self, color: Rgba, selected: bool) -> Rgba {
        let body = self.clip_body(color, selected);
        let toward = self.clip_ink_end();
        let mut lift: f32 = 0.0;
        loop {
            let ink = crate::widgets::mix_over(color, toward, lift.min(1.0));
            if lift >= 1.0 || contrast(ink, body) >= FAINT {
                return ink;
            }
            lift += 0.02;
        }
    }

    /// A track's colour. It follows the track, not its row: adding or moving tracks leaves
    /// every other track its colour.
    #[must_use]
    pub fn track_color(&self, track: &justice_core::Track) -> Rgba {
        self.clip_color(color_slot(track))
    }

    /// Text drawn on a clip of a track.
    #[must_use]
    pub fn on_track(&self, track: &justice_core::Track) -> Rgba {
        self.on_clip(color_slot(track))
    }

    /// Text drawn on a clip of the given track.
    #[must_use]
    pub fn on_clip(&self, index: usize) -> Rgba {
        self.ink_on(self.clip_color(index))
    }

    /// Text on any filled colour: the theme's own dark or light where one of them reads well
    /// on it, else black or white, of which one always does.
    #[must_use]
    pub fn ink_on(&self, surface: Rgba) -> Rgba {
        let own = readable_on(surface, self.canvas, self.text);
        if contrast(surface, own) >= READABLE {
            own
        } else {
            readable_on(surface, rgb(0x000000), rgb(0xffffff))
        }
    }

    /// A knob's ring on `surface`: a grey that shows the knob's whole travel, at least 3:1
    /// there.
    #[must_use]
    pub fn knob_track(&self, surface: Rgba) -> Rgba {
        grey(with_alpha(self.text, 1.0), surface, 0.22, FAINT)
    }

    /// `text_muted` for a tinted surface (a selected track's wash): as strong as it must be
    /// to keep 4.5:1 there, as `text_muted` does on the plain surfaces.
    #[must_use]
    pub fn muted_on(&self, surface: Rgba) -> Rgba {
        grey(
            with_alpha(self.text, 1.0),
            surface,
            self.text_muted.a,
            READABLE,
        )
    }

    /// Human-readable description of where the palette came from.
    #[must_use]
    pub fn label(&self) -> SharedString {
        match &self.source {
            Source::Builtin => tr("built-in theme").into(),
            Source::File { name: Some(name) } => tr_format!("theme: {name}", name = name).into(),
            Source::File { name: None } => tr("custom theme").into(),
        }
    }

    /// Loads the palette Justice should start with.
    ///
    /// Never fails: an unreadable or malformed colour file falls back to the built-in palette.
    #[must_use]
    pub fn load() -> Self {
        let Some(path) = colors_path() else {
            return Self::builtin();
        };
        match std::fs::read_to_string(&path) {
            Ok(source) => Self::from_file_contents(&path, &source).unwrap_or_else(Self::builtin),
            Err(_) => Self::builtin(),
        }
    }

    fn from_file_contents(path: &Path, source: &str) -> Option<Self> {
        let mut theme = Self::from_colors_toml(source).ok()?;
        theme.source = Source::File {
            name: theme_name(path),
        };
        Some(theme)
    }
}

/// An error while reading a colour file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeError {
    /// A required key is missing or is not a `#rrggbb` / `#rrggbbaa` colour.
    MissingColor(&'static str),
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingColor(key) => write!(f, "colour `{key}` is missing or invalid"),
        }
    }
}

impl std::error::Error for ThemeError {}

/// What a person would call a colour: the track colours come from the desktop theme, so
/// their names are read from the colours themselves.
#[must_use]
pub fn color_name(color: Rgba) -> &'static str {
    let max = color.r.max(color.g).max(color.b);
    let min = color.r.min(color.g).min(color.b);
    let (light, spread) = (f32::midpoint(max, min), max - min);
    if spread < 0.07 {
        return match light {
            l if l < 0.2 => msg("Black"),
            l if l > 0.85 => msg("White"),
            _ => msg("Grey"),
        };
    }
    let sector = if max == color.r {
        ((color.g - color.b) / spread).rem_euclid(6.0)
    } else if max == color.g {
        (color.b - color.r) / spread + 2.0
    } else {
        (color.r - color.g) / spread + 4.0
    };
    // Dull yellows and oranges have names of their own.
    let dark = light < 0.45;
    match sector * 60.0 {
        h if h < 12.0 => msg("Red"),
        h if h < 24.0 && dark => msg("Rust"),
        h if h < 40.0 && dark => msg("Brown"),
        h if h < 40.0 => msg("Orange"),
        h if h < 52.0 => msg("Amber"),
        h if h < 82.0 && dark => msg("Olive"),
        h if h < 68.0 => msg("Yellow"),
        h if h < 82.0 => msg("Lime"),
        h if h < 158.0 => msg("Green"),
        h if h < 190.0 => msg("Teal"),
        h if h < 205.0 => msg("Cyan"),
        h if h < 250.0 => msg("Blue"),
        h if h < 285.0 => msg("Violet"),
        h if h < 320.0 => msg("Purple"),
        h if h < 346.0 => msg("Rose"),
        _ => msg("Red"),
    }
}

/// The track colours' names, no two alike: colours that share a name are told apart as
/// light and dark, or numbered when that does not do it.
#[must_use]
pub fn color_names(colors: &[Rgba]) -> Vec<String> {
    let light = |color: &Rgba| {
        let max = color.r.max(color.g).max(color.b);
        f32::midpoint(max, color.r.min(color.g).min(color.b))
    };
    colors
        .iter()
        .enumerate()
        .map(|(index, color)| {
            let name = color_name(*color);
            let alike: Vec<usize> = (0..colors.len())
                .filter(|other| color_name(colors[*other]) == name)
                .collect();
            if let [a, b] = alike[..] {
                let other = if a == index { b } else { a };
                let lighter = light(color) - light(&colors[other]);
                if lighter.abs() >= 0.05 {
                    let color = tr(name).to_lowercase();
                    return if lighter > 0.0 {
                        tr_format!("Light {color}", color = color)
                    } else {
                        tr_format!("Dark {color}", color = color)
                    };
                }
            }
            match alike.iter().position(|other| *other == index) {
                Some(place) if alike.len() > 1 => format!("{} {}", tr(name), place + 1),
                _ => tr(name).to_owned(),
            }
        })
        .collect()
}

/// The active theme.
#[must_use]
pub fn active(cx: &App) -> &Theme {
    match cx.try_global::<Theme>() {
        Some(theme) => theme,
        None => builtin_ref(),
    }
}

fn builtin_ref() -> &'static Theme {
    static BUILTIN: std::sync::OnceLock<Theme> = std::sync::OnceLock::new();
    BUILTIN.get_or_init(Theme::builtin)
}

/// Installs the theme as a global and, when it comes from a file, keeps it in sync with that
/// file for the lifetime of the app.
pub fn init(cx: &mut App) {
    cx.set_global(Theme::load());

    let Some(path) = colors_path() else {
        return;
    };

    // Omarchy replaces the whole theme directory on `omarchy theme set` (remove, then rename),
    // which breaks file-level inotify watches. Polling one small file is cheap and robust.
    cx.spawn(async move |cx| {
        let executor = cx.background_executor().clone();
        let mut last = std::fs::read_to_string(&path).ok();
        loop {
            executor.timer(WATCH_INTERVAL).await;
            let read_path = path.clone();
            let current = executor
                .spawn(async move { std::fs::read_to_string(read_path).ok() })
                .await;
            // A missing file is usually a theme switch in progress: keep the current palette.
            let Some(source) = current else { continue };
            if last.as_deref() == Some(source.as_str()) {
                continue;
            }
            last = Some(source.clone());
            let Some(theme) = Theme::from_file_contents(&path, &source) else {
                continue;
            };
            let updated = cx.update(|cx| {
                cx.set_global(theme);
                cx.refresh_windows();
            });
            if updated.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// The colour file to follow, if any.
#[must_use]
pub fn colors_path() -> Option<PathBuf> {
    if std::env::var(THEME_ENV).is_ok_and(|value| value == "builtin") {
        return None;
    }
    if let Some(path) = std::env::var_os(COLORS_PATH_ENV).filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/state")))?;
    let path = state_home.join("omarchy/current/theme/colors.toml");
    // Only follow Omarchy when it is installed; otherwise stay on the built-in palette.
    path.parent()
        .and_then(Path::parent)
        .is_some_and(Path::is_dir)
        .then_some(path)
}

/// Omarchy stores the theme name in `current/theme.name`, next to `current/theme/`.
fn theme_name(colors: &Path) -> Option<SharedString> {
    let name_file = colors.parent()?.parent()?.join("theme.name");
    let name = std::fs::read_to_string(name_file).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| SharedString::from(name.to_owned()))
}

/// A flat `key = "value"` file, the subset of TOML Omarchy's `colors.toml` uses.
struct ColorFile<'a> {
    entries: Vec<(&'a str, &'a str)>,
}

impl<'a> ColorFile<'a> {
    fn parse(source: &'a str) -> Self {
        let entries = source
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                    return None;
                }
                let (key, value) = line.split_once('=')?;
                let value = value.trim();
                let value = value
                    .strip_prefix('"')
                    .and_then(|rest| rest.split_once('"').map(|(inner, _)| inner))
                    .or_else(|| {
                        value
                            .strip_prefix('\'')
                            .and_then(|rest| rest.split_once('\'').map(|(inner, _)| inner))
                    })?;
                Some((key.trim(), value))
            })
            .collect();
        Self { entries }
    }

    fn raw(&self, key: &str) -> Option<&'a str> {
        self.entries
            .iter()
            .rev()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
    }

    fn get(&self, key: &str) -> Option<Rgba> {
        self.raw(key).and_then(parse_hex)
    }

    fn require(&self, key: &'static str) -> Result<Rgba, ThemeError> {
        self.get(key).ok_or(ThemeError::MissingColor(key))
    }
}

/// Parses `#rgb`, `#rrggbb` or `#rrggbbaa`.
fn parse_hex(value: &str) -> Option<Rgba> {
    let hex = value.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
    let (r, g, b, a) = match hex.len() {
        3 => {
            let short = |index: usize| {
                u8::from_str_radix(&hex[index..=index], 16)
                    .ok()
                    .map(|v| v * 17)
            };
            (short(0)?, short(1)?, short(2)?, 255)
        }
        6 => (channel(0)?, channel(2)?, channel(4)?, 255),
        8 => (channel(0)?, channel(2)?, channel(4)?, channel(6)?),
        _ => return None,
    };
    Some(Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    })
}

/// Linear interpolation from `from` towards `to`. Negative amounts move away from `to`.
fn mix(from: Rgba, to: Rgba, amount: f32) -> Rgba {
    let lerp = |a: f32, b: f32| (a + (b - a) * amount).clamp(0.0, 1.0);
    Rgba {
        r: lerp(from.r, to.r),
        g: lerp(from.g, to.g),
        b: lerp(from.b, to.b),
        a: from.a,
    }
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..color }
}

/// The least difference in lightness (OKLab L) between neighbouring surfaces: canvas and
/// panel, panel and elevated, elevated and control.
const SURFACE_STEP: f32 = 0.035;

/// Lightness in OKLab, 0 (black) to 1 (white).
fn oklab_lightness(color: Rgba) -> f32 {
    let linear = |c: f32| {
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (linear(color.r), linear(color.g), linear(color.b));
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s
}

fn lightness_gap(a: Rgba, b: Rgba) -> f32 {
    (oklab_lightness(a) - oklab_lightness(b)).abs()
}

fn apart_enough(a: Rgba, b: Rgba) -> bool {
    lightness_gap(a, b) >= SURFACE_STEP
}

/// The first colour on the way from `from` in the direction from `background` to
/// `foreground` (`direction` 1) or the other way (-1), as far past the foreground as need
/// be, whose lightness is `SURFACE_STEP` from `base`'s; `None` if the way reaches the end
/// of the scale first.
fn stepped(
    base: Rgba,
    from: Rgba,
    (background, foreground): (Rgba, Rgba),
    direction: f32,
) -> Option<Rgba> {
    let along = |a: f32, b: f32, c: f32, amount: f32| (a + (c - b) * amount).clamp(0.0, 1.0);
    (0..=800)
        .map(|step| {
            let amount = direction * step as f32 * 0.005;
            Rgba {
                r: along(from.r, background.r, foreground.r, amount),
                g: along(from.g, background.g, foreground.g, amount),
                b: along(from.b, background.b, foreground.b, amount),
                a: from.a,
            }
        })
        .find(|color| apart_enough(*color, base))
}

/// Relative luminance per WCAG 2.
fn luminance(color: Rgba) -> f32 {
    let linear = |c: f32| {
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The least contrast of text that is read (WCAG AA), and of what is switched off.
const READABLE: f32 = 4.5;
const FAINT: f32 = 3.0;

/// `text` as a grey on `surface`: translucent, from the strength `least` up to where it
/// reaches the contrast `reach` there.
fn grey(text: Rgba, surface: Rgba, least: f32, reach: f32) -> Rgba {
    let mut alpha = least;
    while alpha < 1.0 && contrast(mix(surface, text, alpha), surface) < reach {
        alpha += 0.02;
    }
    with_alpha(text, alpha.min(1.0))
}

/// Whether `text` reads on `surface` as body text must (WCAG AA, 4.5:1).
pub(crate) fn reads_on(text: Rgba, surface: Rgba) -> bool {
    contrast(text, surface) >= READABLE
}

/// Picks whichever of two candidate text colours reads better on `surface`.
pub(crate) fn readable_on(surface: Rgba, first: Rgba, second: Rgba) -> Rgba {
    let second = with_alpha(second, 1.0);
    if contrast(surface, first) >= contrast(surface, second) {
        first
    } else {
        second
    }
}

/// The monospace family used for every numeric readout (tabular by construction).
///
/// Resolved once through fontconfig, so it matches `omarchy font set` at launch.
#[must_use]
pub fn mono_font() -> SharedString {
    static FONT: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        std::process::Command::new("fc-match")
            .args(["monospace", "-f", "%{family}"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|families| families.split(',').next().map(str::trim).map(str::to_owned))
            .filter(|family| !family.is_empty())
            .unwrap_or_else(|| "JetBrains Mono".to_owned())
            .into()
    })
    .clone()
}

/// The text sizes: numbers and labels in tight places, everything else, and titles; the
/// top bar's position, the one display read from across the room, is larger still.
pub const FONT_SMALL: Pixels = px(10.0);
pub const FONT_TEXT: Pixels = px(12.0);
pub const FONT_LARGE: Pixels = px(15.0);
pub const FONT_DISPLAY: Pixels = px(20.0);
/// Standard horizontal gap.
pub const GAP: Pixels = px(8.0);
/// Standard panel padding.
pub const PADDING: Pixels = px(10.0);
/// Corner radii (`DESIGN.md` §1): small for chips, meters and notes, standard for buttons,
/// controls and clips, large for cards, strips and floating layers.
pub const RADIUS_SMALL: Pixels = px(4.0);
pub const RADIUS: Pixels = px(6.0);
pub const RADIUS_LARGE: Pixels = px(9.0);
/// The window's canvas between two regions, and around them.
pub const REGION_GAP: Pixels = px(6.0);
/// Height of the top transport bar.
pub const TOP_BAR_HEIGHT: Pixels = px(44.0);
/// Height of the status bar.
pub const STATUS_BAR_HEIGHT: Pixels = px(24.0);
/// Height of a panel title strip (ruler, dock tabs, browser header).
pub const STRIP_HEIGHT: Pixels = px(28.0);
/// Height of the arrangement's tools row, above its overview: the tools and the grid.
pub const TOOLS_ROW_HEIGHT: Pixels = px(34.0);
/// Height of the arrangement's ruler: its markers' lane, bar strip and lower strip
/// (`crate::ruler`).
pub const RULER_HEIGHT: Pixels = px(40.0);
/// Default width of the browser.
pub const BROWSER_WIDTH: Pixels = px(240.0);
/// Default and smallest height of the bottom dock: fits a whole mixer strip.
pub const DOCK_HEIGHT: Pixels = px(282.0);
/// The dock's height once an EQ is first shown in it, unless it has been given one.
pub const EQ_DEVICES_HEIGHT: Pixels = px(352.0);
/// Width of the track header column.
pub const TRACK_HEADER_WIDTH: Pixels = px(200.0);
/// Height of a single track lane.
pub const TRACK_ROW_HEIGHT: Pixels = px(56.0);

/// How far apart (red, green and blue as a distance) two track colours are at least.
const APART: f32 = 0.2;

/// Track colours with none too like an earlier one: some themes' yellow and orange are nearly
/// the same. Such a colour goes round the colour wheel, by as little as sets it apart.
fn apart<const N: usize>(mut colors: [Rgba; N]) -> [Rgba; N] {
    let distance =
        |a: Rgba, b: Rgba| ((a.r - b.r).powi(2) + (a.g - b.g).powi(2) + (a.b - b.b).powi(2)).sqrt();
    for index in 1..N {
        let (before, rest) = colors.split_at_mut(index);
        let nearest = |color: Rgba| {
            before
                .iter()
                .map(|&other| distance(color, other))
                .fold(f32::INFINITY, f32::min)
        };
        if nearest(rest[0]) >= APART {
            continue;
        }
        let from = gpui::Hsla::from(rest[0]);
        let turned = |turn: f32| {
            Rgba::from(gpui::Hsla {
                h: (from.h + turn).rem_euclid(1.0),
                // A grey theme has no hue to turn.
                s: from.s.max(0.3),
                ..from
            })
        };
        let turns = (1..=12).flat_map(|n| [n as f32 / 24.0, -(n as f32) / 24.0]);
        let mut best = rest[0];
        for color in turns.map(turned) {
            if nearest(color) > nearest(best) {
                best = color;
            }
            if nearest(best) >= APART {
                break;
            }
        }
        rest[0] = best;
    }
    colors
}

/// The palette slot of a track's colour.
fn color_slot(track: &justice_core::Track) -> usize {
    track.color_slot()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_have_the_names_people_give_them() {
        for (color, name) in [
            (0xff0000, "Red"),
            (0xff8800, "Orange"),
            (0xffff00, "Yellow"),
            (0x808000, "Olive"),
            (0x00c040, "Green"),
            (0x008080, "Teal"),
            (0x2060e0, "Blue"),
            (0xe0508c, "Rose"),
            (0x808080, "Grey"),
        ] {
            assert_eq!(color_name(rgb(color)), name, "{color:06x}");
        }
        // Two of one name: light and dark, or numbers when they are as light as each other.
        let names = |colors: &[u32]| {
            color_names(&colors.iter().map(|color| rgb(*color)).collect::<Vec<_>>())
        };
        assert_eq!(
            names(&[0x208020, 0xff0000, 0x60d060]),
            ["Dark green", "Red", "Light green"]
        );
        assert_eq!(names(&[0x20a020, 0x20a040]), ["Green 1", "Green 2"]);
        assert_eq!(
            names(&[0x808080, 0x909090, 0xa0a0a0]),
            ["Grey 1", "Grey 2", "Grey 3"]
        );
    }

    #[test]
    fn track_colours_that_look_alike_are_set_apart() {
        let distance = |a: Rgba, b: Rgba| {
            ((a.r - b.r).powi(2) + (a.g - b.g).powi(2) + (a.b - b.b).powi(2)).sqrt()
        };
        let colors = apart([
            rgb(0x7daea3),
            rgb(0xe0a050),
            rgb(0xe09a48),
            rgb(0xd89c50),
            rgb(0x808080),
            rgb(0x828282),
        ]);
        assert_eq!(colors[0], rgb(0x7daea3), "one that is apart stays");
        assert_eq!(colors[1], rgb(0xe0a050));
        for (index, a) in colors.iter().enumerate() {
            for b in &colors[..index] {
                assert!(distance(*a, *b) >= APART * 0.95, "{a:?} {b:?}");
            }
        }
    }

    const GRUVBOX: &str = r##"mode = "dark"

accent = "#7daea3"
background = "#282828"
dark_background = "#1e1e1e"
foreground = "#d4be98"
red = "#ea6962"
yellow = "#d8a657"
green = "#a9b665"
blue = "#7daea3"
"##;

    #[test]
    fn parses_hex_forms() {
        assert_eq!(parse_hex("#ffffff"), Some(rgb(0xffffff)));
        assert_eq!(parse_hex("#FFF"), Some(rgb(0xffffff)));
        assert_eq!(parse_hex("#00000080").map(|c| c.a), Some(128.0 / 255.0));
        assert_eq!(parse_hex("ffffff"), None);
        assert_eq!(parse_hex("#ggg"), None);
        assert_eq!(parse_hex("#12345"), None);
    }

    #[test]
    fn reads_omarchy_colors() {
        let theme = Theme::from_colors_toml(GRUVBOX).unwrap();
        assert_eq!(theme.mode, Mode::Dark);
        assert_eq!(theme.panel, rgb(0x282828));
        assert_eq!(theme.canvas, rgb(0x1e1e1e));
        assert_eq!(theme.accent, rgb(0x7daea3));
        assert_eq!(theme.record, rgb(0xea6962));
        assert_eq!(theme.meter_warn, rgb(0xd8a657));
        // Missing `bright_red` falls back to `red`.
        assert_eq!(theme.meter_clip, Theme::builtin().meter_clip);
    }

    #[test]
    fn surfaces_step_towards_foreground() {
        let theme = Theme::from_colors_toml(GRUVBOX).unwrap();
        let lum = luminance;
        assert!(lum(theme.canvas) < lum(theme.panel));
        assert!(lum(theme.panel) < lum(theme.elevated));
        assert!(lum(theme.elevated) < lum(theme.control));
        assert!(lum(theme.control) < lum(theme.border));
    }

    #[test]
    fn light_themes_are_detected_and_readable() {
        let theme = Theme::from_colors_toml(
            "background = \"#ffffff\"\nforeground = \"#000000\"\naccent = \"#205ea6\"\n",
        )
        .unwrap();
        assert_eq!(theme.mode, Mode::Light);
        assert!(contrast(theme.accent, theme.on_accent) > 4.5);
        for index in 0..theme.clips.len() {
            assert!(contrast(theme.clip_color(index), theme.on_clip(index)) >= READABLE);
        }
    }

    /// The greys reach their contrast, or are the theme's full text colour, which a theme
    /// with little contrast of its own cannot better.
    fn check_greys(theme: &Theme, name: &str) {
        let on = |ink: Rgba, surface: Rgba| contrast(mix(surface, ink, ink.a), surface);
        for (ink, surface, reach) in [
            (theme.text_muted, theme.control, READABLE),
            (theme.text_muted, theme.panel, READABLE),
            (theme.text_muted, theme.elevated, READABLE),
            (theme.text_muted, theme.canvas, READABLE),
            (theme.text_disabled, theme.panel, FAINT),
            // Knob rings show a knob's travel.
            (theme.knob_track(theme.elevated), theme.elevated, FAINT),
            (theme.knob_track(theme.control), theme.control, FAINT),
        ] {
            let got = on(ink, surface);
            assert!(got >= reach - 0.01 || ink.a >= 0.999, "{name}: {got}");
        }
        for index in 0..theme.clips.len() {
            let clip = theme.clip_color(index);
            let got = contrast(clip, theme.on_clip(index));
            assert!(got >= READABLE, "{name}, clip {index}: {got}");
            // A clip's title strip is its colour, its name in the ink that reads there.
            let got = contrast(clip, theme.ink_on(clip));
            assert!(got >= READABLE, "{name}, clip title {index}: {got}");
            // The body stands apart from the lanes and from its title, and its notes and
            // waveform, in the full colour, show on it, selected or not.
            for selected in [false, true] {
                let body = theme.clip_body(clip, selected);
                assert!(body != theme.panel, "{name}, clip body {index}");
                let got = contrast(theme.clip_content(clip, selected), body);
                // A theme whose own text does not reach 3:1 on its panel cannot do better.
                let limit = contrast(theme.clip_ink_end(), theme.panel) < FAINT;
                assert!(
                    got >= FAINT - 0.01 || limit,
                    "{name}, clip notes {index}: {got}"
                );
            }
            // A selected track's header, washed with its colour where its texts start.
            let wash = mix(theme.panel, clip, 0.22);
            let ink = theme.muted_on(wash);
            let got = on(ink, wash);
            assert!(
                got >= READABLE - 0.01 || ink.a >= 0.999,
                "{name}, wash {index}: {got}"
            );
        }
    }

    /// Neighbouring surfaces are far enough apart to stand without lines between them.
    fn check_steps(theme: &Theme, name: &str) {
        for (a, b, pair) in [
            (theme.canvas, theme.panel, "canvas, panel"),
            (theme.panel, theme.elevated, "panel, elevated"),
            (theme.elevated, theme.control, "elevated, control"),
        ] {
            let gap = lightness_gap(a, b);
            assert!(gap >= SURFACE_STEP - 0.001, "{name}: {pair} only {gap}");
        }
    }

    #[test]
    fn every_surface_steps_from_the_next() {
        check_steps(&Theme::builtin(), "built-in");
        check_steps(&Theme::from_colors_toml(GRUVBOX).unwrap(), "gruvbox");
        for (name, source) in [
            (
                "latte",
                "background = \"#eff1f5\"\nforeground = \"#4c4f69\"\n",
            ),
            (
                "white",
                "background = \"#ffffff\"\nforeground = \"#000000\"\n",
            ),
            (
                "black",
                "background = \"#000000\"\nforeground = \"#ffffff\"\n",
            ),
            (
                "flat",
                "background = \"#808080\"\nforeground = \"#8c8c8c\"\n",
            ),
        ] {
            let theme = Theme::from_colors_toml(source).unwrap();
            check_steps(&theme, name);
            check_greys(&theme, name);
        }
    }

    #[test]
    fn greys_and_clip_names_are_readable() {
        check_greys(&Theme::builtin(), "built-in");
        check_greys(&Theme::from_colors_toml(GRUVBOX).unwrap(), "gruvbox");
    }

    #[test]
    fn requires_background_and_foreground() {
        assert_eq!(
            Theme::from_colors_toml("foreground = \"#ffffff\""),
            Err(ThemeError::MissingColor("background"))
        );
        assert_eq!(
            Theme::from_colors_toml("background = \"#000000\""),
            Err(ThemeError::MissingColor("foreground"))
        );
    }

    #[test]
    fn ignores_comments_and_tables() {
        let file = ColorFile::parse("# note\n[extra]\naccent = \"#123456\" # trailing\n");
        assert_eq!(file.get("accent"), Some(rgb(0x123456)));
    }

    #[test]
    fn every_installed_omarchy_theme_parses() {
        let Ok(entries) = std::fs::read_dir("/usr/share/omarchy/themes") else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path().join("colors.toml");
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let theme = Theme::from_colors_toml(&source)
                .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
            assert!(
                contrast(theme.panel, with_alpha(theme.text, 1.0)) > 3.0,
                "{}: text unreadable",
                path.display()
            );
            check_greys(&theme, &path.display().to_string());
            check_steps(&theme, &path.display().to_string());
        }
    }
}
