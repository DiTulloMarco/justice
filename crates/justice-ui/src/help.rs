//! The bar at the window's foot that says what the control under the pointer is and does.
//!
//! An element gives its text with [`Help::help`], or [`Help::hint`] when it has a tooltip
//! too. On every pointer move the hovered ones offer theirs and the smallest wins, so a
//! button is told from the panel it is on. Nothing is read or laid out for it: the listeners
//! are replayed with their cached region.

use crate::app::Workspace;
use crate::palette::Command;
use crate::region::{Props, WorkspaceHandle};
use crate::theme::Theme;
use crate::widgets;
use gpui::{
    AnyElement, App, Hitbox, HitboxBehavior, IntoElement, MouseMoveEvent, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use justice_core::{DrumParam, EffectParam, Param, PianoParam, SamplerParam, SynthParam};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::cell::RefCell;

/// The bar's height.
pub(crate) const BAR_HEIGHT: f32 = 24.0;
/// Height of its text, and about how wide a letter of it is: an explanation asks for the
/// room it needs, and shrinks from there.
const LINE_HEIGHT: f32 = 18.0;
const LETTER: f32 = 6.4;

thread_local! {
    /// The smallest area offered so far on this pointer move, and its text.
    static OFFERED: RefCell<Option<(f32, SharedString)>> = const { RefCell::new(None) };
}

/// Takes `text` for an area if none smaller has offered on this move.
fn offer(offered: &mut Option<(f32, SharedString)>, size: f32, text: &SharedString) {
    if offered.as_ref().is_none_or(|(least, _)| size < *least) {
        *offered = Some((size, text.clone()));
    }
}

/// Covers the parent (which it does not block) and offers `text` while it is hovered.
fn area(text: impl Into<SharedString>) -> impl IntoElement {
    let text = text.into();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let size = f32::from(bounds.size.width) * f32::from(bounds.size.height);
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
                if phase.bubble() && hitbox.is_hovered(window) {
                    OFFERED.with_borrow_mut(|offered| offer(offered, size, &text));
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Offers `text` while one of `places` is hovered: for what a canvas paints itself.
pub(crate) fn over(places: Vec<Hitbox>, text: &'static str, window: &mut Window) {
    if places.is_empty() {
        return;
    }
    let text = SharedString::from(text);
    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
        if phase.bubble()
            && let Some(place) = places.iter().find(|place| place.is_hovered(window))
        {
            let size = f32::from(place.bounds.size.width) * f32::from(place.bounds.size.height);
            OFFERED.with_borrow_mut(|offered| offer(offered, size, &text));
        }
    });
}

/// "Name: what it does" → ("Name", "what it does"): the bar sets the name apart, a tooltip
/// shows only it. A text without ": " is all name.
pub(crate) fn split(text: &str) -> (&str, &str) {
    text.split_once(": ").unwrap_or((text, ""))
}

/// What a control does, and its gestures as (keys, what they do), from the part of a text
/// after its name: "how loud it is [Drag] adjust [Double-click] reset". The brackets are in
/// the translated texts too, so each language orders and words them as it needs.
fn gestures(rest: &str) -> (&str, Vec<(&str, &str)>) {
    let mut parts = rest.split('[');
    let what = parts.next().unwrap_or_default().trim();
    let gestures = parts
        .filter_map(|part| part.split_once(']'))
        .map(|(keys, does)| (keys.trim(), does.trim()))
        .collect();
    (what, gestures)
}

/// Text for the bar. "Name: what it does [Drag] how": the name is set apart, and what is in
/// brackets is drawn as keys.
pub(crate) trait Help: ParentElement + Sized {
    fn help(self, text: impl Into<SharedString>) -> Self {
        self.child(area(text))
    }

    /// [`Help::help`], and a tooltip of its name (see [`split`]) with the shortcut of
    /// `command`. A control whose label already is its name and that has no shortcut needs
    /// no tooltip: give it [`Help::help`] instead.
    fn hint(self, text: impl Into<SharedString>, command: Option<Command>) -> Self
    where
        Self: StatefulInteractiveElement,
    {
        let text = text.into();
        let bar = command.map_or_else(|| text.clone(), |command| with_keys(&text, command));
        let name = SharedString::from(split(&text).0.to_owned());
        self.tooltip(widgets::tip(name, command)).help(bar)
    }
}

impl<E: ParentElement> Help for E {}

/// `text` with the keys of `command`, as the bar shows them.
pub(crate) fn with_keys(text: &str, command: Command) -> SharedString {
    match crate::app::shortcut_for(command) {
        Some(keys) => format!("{text} [{keys}]").into(),
        None => text.to_owned().into(),
    }
}

/// `text` for a strip `height` tall at the parent's top, such as a ruler.
pub(crate) fn top_strip(text: &'static str, height: Pixels) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(height)
        .help(text)
}

/// Follows the pointer for the bar. The first child of the window: listeners bubble last to
/// first, so it hears a move after every area has offered.
pub(crate) fn listener(ws: &WorkspaceHandle) -> impl IntoElement {
    let show = ws.listener(|this: &mut Workspace, text: &SharedString, _, cx| {
        this.show_help(text.clone(), cx);
    });
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    OFFERED.with_borrow_mut(|offered| *offered = None);
                } else {
                    let text = OFFERED
                        .with_borrow_mut(Option::take)
                        .map_or_else(SharedString::default, |(_, text)| text);
                    show(&text, window, cx);
                }
            });
        },
    )
    .absolute()
}

/// Props of the bar.
#[derive(PartialEq)]
pub(crate) struct HelpProps {
    pub text: SharedString,
    /// What is selected, at the bar's left.
    pub selection: SharedString,
}

impl Workspace {
    /// The bar as it is now.
    pub(crate) fn help_props(&self) -> HelpProps {
        HelpProps {
            text: self.help_text.clone(),
            selection: self.selection_text(),
        }
    }

    /// The selected track, and how many clips or notes are selected and from which bar.
    fn selection_text(&self) -> SharedString {
        let track = self
            .selected_track
            .and_then(|index| self.project.tracks.get(index));
        let mut parts: Vec<String> = track.map(|track| track.name.clone()).into_iter().collect();
        if self.has_selected_notes() {
            let count = self.piano.selection.len();
            parts.push(tr_plural!("{n} note", "{n} notes", count));
        } else if !self.clips.selection.is_empty() {
            let count = self.clips.selection.len();
            parts.push(tr_plural!("{n} clip", "{n} clips", count));
            let first = self
                .project
                .tracks
                .iter()
                .flat_map(|track| track.clips.iter())
                .filter(|clip| self.clips.selection.contains(&clip.id()))
                .map(justice_core::Clip::start_tick)
                .min();
            if let Some(first) = first {
                let bar = first / self.ticks_per_bar().max(1) + 1;
                parts.push(tr_format!("bar {bar}", bar = bar));
            }
        }
        parts.join(" · ").into()
    }
}

impl Props for HelpProps {
    fn render(&self, t: &Theme, _: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let (name, rest) = split(&self.text);
        let (what, gestures) = gestures(rest);
        // A text without ": " may have its keys after the name.
        let (name, keys) = self::gestures(name);
        let gestures: Vec<_> = keys.into_iter().chain(gestures).collect();
        let bar = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .size_full()
            .px(px(10.0))
            .bg(t.panel)
            .border_t_1()
            .border_color(t.border)
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text_muted)
            .child(
                div()
                    .flex()
                    .flex_basis(px(220.0))
                    .flex_grow()
                    .flex_shrink()
                    .min_w(px(0.0))
                    .h_full()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .h(px(LINE_HEIGHT))
                            .child(widgets::line(self.selection.clone())),
                    ),
            );
        if self.text.is_empty() {
            return bar
                .child(
                    div()
                        .flex_none()
                        .text_color(t.text_disabled)
                        .child(tr("Point at a control to see what it does")),
                )
                .into_any_element();
        }
        // From the right, so that the gestures stay whole and the explanation is what is cut
        // short in a narrow window.
        let keycap = |key: &str| {
            crate::palette::keycap(t, key)
                .h(px(16.0))
                .line_height(px(13.0))
        };
        bar.child(
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child(name.to_owned()),
        )
        .when(!what.is_empty(), |bar| {
            bar.child(
                div()
                    .flex()
                    .flex_shrink()
                    .flex_basis(px(what.chars().count() as f32 * LETTER))
                    .min_w(px(0.0))
                    .h(px(LINE_HEIGHT))
                    .child(widgets::line(what.to_owned())),
            )
        })
        .children(gestures.into_iter().map(|(keys, does)| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .children(crate::palette::split_keys(keys).map(keycap))
                .when(!does.is_empty(), |gesture| gesture.child(does.to_owned()))
        }))
        .into_any_element()
    }
}

/// How a knob or fader is moved, after what it does.
const MOVES: &str = msg("[Drag] adjust [Shift] fine [Double-click] reset [Right-click] MIDI Learn");

/// How a value shown as a number alone is moved.
const VALUE_MOVES: &str =
    msg("[Drag] adjust [Shift] fine [Double-click] type [Right-click] MIDI Learn");

/// The bar's text for a value of `param` shown as a number alone.
pub(crate) fn value_text(param: Param) -> String {
    text_of(param, tr(VALUE_MOVES))
}

/// The bar's text for a knob or fader of `param`.
pub(crate) fn param_text(param: Param) -> String {
    text_of(param, tr(MOVES))
}

/// The bar's text for a selector of `param`.
pub(crate) fn choice_text(param: Param) -> String {
    text_of(
        param,
        tr("[Click] next [Scroll] any [Right-click] MIDI Learn"),
    )
}

fn text_of(param: Param, moves: &str) -> String {
    let what = match param {
        Param::TrackVolume(_) => tr("how loud the track is in the mix"),
        Param::TrackPan(_) => tr("where the track sits between left and right"),
        Param::Send(..) => tr("how much of the track goes to this return"),
        Param::MasterVolume => tr("how loud the whole song is"),
        Param::MasterLimiter => tr("keeps the song's peaks under -1 dB"),
        Param::Piano(_, param) => match param {
            PianoParam::Tone => tr("softer, mellow strings to the left, bright ones to the right"),
            PianoParam::Decay => tr("how long a held note rings"),
            PianoParam::Release => tr("how long a note sounds after its key is let go"),
            PianoParam::Gain => tr("how loud the piano is"),
        },
        Param::Synth(_, param) => match param {
            SynthParam::Waveform => tr("the raw sound the filter then shapes"),
            SynthParam::Octave => tr("moves the sound up or down by octaves"),
            SynthParam::Detune => tr("moves the pitch by a little, in cents"),
            SynthParam::PulseWidth => tr("how wide the pulse wave is: narrow is thin and nasal"),
            SynthParam::FilterKind => tr("which part of the sound the filter lets through"),
            SynthParam::Cutoff => tr("where the filter starts to cut"),
            SynthParam::Resonance => tr("a peak at the cutoff: more whistle and bite"),
            SynthParam::EnvAmount => tr("how far the filter's envelope moves the cutoff"),
            SynthParam::AmpAttack => tr("how long a note takes to reach full level"),
            SynthParam::AmpDecay => tr("how long it takes to fall from there to the sustain level"),
            SynthParam::AmpSustain => tr("the level it holds while the key is down"),
            SynthParam::AmpRelease => tr("how long it fades after the key is let go"),
            SynthParam::FilterAttack => tr("how long the filter takes to open"),
            SynthParam::FilterDecay => tr("how long it takes to fall to its sustain"),
            SynthParam::FilterSustain => tr("how open it stays while the key is down"),
            SynthParam::FilterRelease => tr("how long it takes to close after the key is let go"),
            SynthParam::Gain => tr("how loud the synth is"),
            SynthParam::Voices => tr("how many notes can sound at once"),
        },
        Param::Sampler(_, param) => match param {
            SamplerParam::Root => tr("the key that plays the sample at its own pitch"),
            SamplerParam::Tune => tr("moves the pitch by a little"),
            SamplerParam::Gain => tr("how loud the sample is"),
            SamplerParam::Attack => tr("how long it fades in"),
            SamplerParam::Release => tr("how long it fades after the key is let go"),
            SamplerParam::Start => tr("where in the file it starts"),
            SamplerParam::End => tr("where in the file it ends"),
            SamplerParam::LowKey => tr("the lowest key that plays it"),
            SamplerParam::HighKey => tr("the highest key that plays it"),
            SamplerParam::Sensitivity => tr("how small a hit still starts a slice"),
            SamplerParam::Slices => tr("how many slices the file is cut into"),
        },
        Param::Effect(_, _, param) => effect_text(param),
        Param::Drum(_, _, param) => match param {
            DrumParam::Level => tr("how loud the pad is"),
            DrumParam::Tune => tr("moves its pitch up or down"),
            DrumParam::Decay => tr("how long it rings: less is shorter and drier"),
            DrumParam::Pan => tr("where it sits between left and right"),
        },
        Param::Plugin(..) => "",
    };
    let name = crate::names::param_name(param);
    if what.is_empty() {
        format!("{name}: {moves}")
    } else {
        format!("{name}: {what} {moves}")
    }
}

fn effect_text(param: EffectParam) -> &'static str {
    match param {
        EffectParam::EqLowGain | EffectParam::EqMidGain | EffectParam::EqHighGain => {
            tr("how much louder or quieter this part of the sound gets")
        }
        EffectParam::EqBell1Gain | EffectParam::EqBell2Gain | EffectParam::EqBell3Gain => {
            tr("how much louder or quieter the sound gets around this band's frequency")
        }
        EffectParam::EqLowFreq
        | EffectParam::EqMidFreq
        | EffectParam::EqHighFreq
        | EffectParam::EqBell1Freq
        | EffectParam::EqBell2Freq
        | EffectParam::EqBell3Freq => {
            tr("the frequency this band works at: low is bass, high is air")
        }
        EffectParam::EqMidQ
        | EffectParam::EqBell1Q
        | EffectParam::EqBell2Q
        | EffectParam::EqBell3Q => tr("how narrow the band is: higher touches less around it"),
        EffectParam::EqLowCut => tr("removes what is below this frequency, such as rumble"),
        EffectParam::EqHighCut => tr("removes what is above this frequency, such as hiss"),
        EffectParam::CompThreshold => tr("sound louder than this is turned down"),
        EffectParam::CompRatio => {
            tr("how hard it is turned down: 4:1 lets 1 dB through for every 4")
        }
        EffectParam::CompAttack => tr("how quickly it turns down: slower lets the hits through"),
        EffectParam::CompRelease => tr("how quickly it lets go again"),
        EffectParam::CompMakeup => tr("makes up the level that was lost"),
        EffectParam::DelayTime => tr("the time between echoes"),
        EffectParam::DelayFeedback => tr("how many echoes follow: each is this much of the last"),
        EffectParam::DelayPingPong => tr("echoes go from side to side"),
        EffectParam::ReverbSize => tr("how large the room is: larger rings longer"),
        EffectParam::ReverbDamping => tr("how fast the room's high end dies away: more is darker"),
        EffectParam::ReverbPredelay => tr("the gap before the room answers: keeps the sound clear"),
        EffectParam::DelayMix
        | EffectParam::ReverbMix
        | EffectParam::FilterMix
        | EffectParam::SaturationMix
        | EffectParam::ChorusMix => tr(
            "how much of the effect is heard against the sound without it. On a return track, all",
        ),
        EffectParam::FilterType => tr("which part of the sound the filter lets through"),
        EffectParam::FilterCutoff => tr("where the filter starts to cut"),
        EffectParam::FilterResonance => tr("a peak at the cutoff: more whistle and bite"),
        EffectParam::SaturationDrive => tr("how hard the sound is pushed: warm, then distorted"),
        EffectParam::SaturationOutput => tr("the level after it, to make up for the drive"),
        EffectParam::ChorusRate => tr("how fast the copies waver"),
        EffectParam::ChorusDepth => tr("how far they waver"),
        EffectParam::Enabled => tr("whether the effect is heard"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tooltip_is_the_name_and_the_bar_the_rest() {
        assert_eq!(
            split("Punch: record only inside the loop range"),
            ("Punch", "record only inside the loop range")
        );
        assert_eq!(split("Menu and settings"), ("Menu and settings", ""));
        // Only the first ": " parts them.
        assert_eq!(split("Gain: 0 dB: unity"), ("Gain", "0 dB: unity"));
    }

    #[test]
    fn gestures_are_told_from_what_a_control_does() {
        assert_eq!(
            gestures("how loud it is [Drag] adjust [Shift+drag] fine [Ctrl+L]"),
            (
                "how loud it is",
                vec![("Drag", "adjust"), ("Shift+drag", "fine"), ("Ctrl+L", "")]
            )
        );
        assert_eq!(gestures("no gesture here"), ("no gesture here", vec![]));
        // A bracket never closed is dropped, not shown broken.
        assert_eq!(gestures("a [Drag"), ("a", vec![]));
    }

    #[test]
    fn the_smallest_area_under_the_pointer_wins() {
        let mut offered = None;
        for (size, text) in [(900.0, "panel"), (20.0, "button"), (400.0, "row")] {
            offer(&mut offered, size, &text.into());
        }
        assert_eq!(offered.map(|(_, text)| text), Some("button".into()));
    }

    #[test]
    fn a_control_is_named_and_explained() {
        let track = justice_core::TrackId::new(1);
        let send = param_text(Param::Send(track, justice_core::TrackId::new(2)));
        assert!(send.contains(": how much of the track goes"), "{send}");
        assert!(send.ends_with("MIDI Learn"));
    }
}
