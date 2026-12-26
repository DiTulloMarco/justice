//! The top bar: transport and tempo in the centre, panel toggles and CPU on the right.
//!
//! Tempo and time signature are edited in place, the way both FL and Ableton do it: drag up or
//! down (Shift for fine steps) or scroll over the value. A drag is one undo step.

use crate::help::Help as _;
use crate::{
    app::{Drag, Field, TimeFormat, Workspace},
    format,
    icons::{self, Icon},
    palette::Command,
    panels::PanelId,
    region::{self, Props, Region, WorkspaceHandle},
    text_input::TextTarget,
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, CursorStyle, Div, Entity, MouseButton, MouseDownEvent,
    MouseMoveEvent, ScrollWheelEvent, SharedString, Stateful, StyleRefinement, Window, canvas, div,
    prelude::*, px,
};
use justice_core::{Coalesce, Edit, Tempo, TempoMap, TimeSignature, arrange};
use justice_i18n::{msg, tr, tr_format, tr_plural};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Denominators a time signature can have, in order.
const DENOMINATORS: [u8; 6] = [1, 2, 4, 8, 16, 32];
/// Scroll ticks on the same field closer together than this are one undo step.
const WHEEL_GESTURE: Duration = Duration::from_millis(700);
/// Width of the left and right sections, so the transport stays centred.
const SIDE_WIDTH: f32 = 330.0;

/// What the top bar keeps at a window width. As the window narrows, in this order: the
/// transport stops being centred (the sides shrink to their content), the spacing
/// tightens, the CPU meter goes, then the Drum editor and Audio clip buttons (their
/// panels open from a clip, F8 and the palette), then the Punch button while it is off (it
/// stays in the command palette), and last the keyboard chip keeps only its icon (its
/// range in the help bar) while the name may shrink away. The name shortens with "…" all
/// along. Stop, Play, Record, Loop, the
/// metronome, tempo, metre, key and time always stay.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fit {
    centred: bool,
    /// Between the transport's parts.
    gap: f32,
    cpu: bool,
    /// All six panel buttons, else the first four.
    all_panels: bool,
    punch: bool,
    /// Last: the keyboard chip is its icon alone, and the name may shrink away.
    compact: bool,
}

/// Room the name keeps before it shortens further.
const NAME_MIN: f32 = 86.0;
/// The keyboard chip, when it shows.
const KEYS_CHIP: f32 = 120.0;
const KEYS_ICON: f32 = 30.0;
const CPU_METER: f32 = 56.0;
const PANEL_BUTTON: f32 = 30.0;
const PUNCH: f32 = 28.0;

impl Fit {
    /// Every step, from the roomiest.
    const STEPS: [Self; 7] = [
        Self {
            centred: true,
            gap: 10.0,
            cpu: true,
            all_panels: true,
            punch: true,
            compact: false,
        },
        Self {
            centred: false,
            gap: 10.0,
            cpu: true,
            all_panels: true,
            punch: true,
            compact: false,
        },
        Self {
            centred: false,
            gap: 6.0,
            cpu: true,
            all_panels: true,
            punch: true,
            compact: false,
        },
        Self {
            centred: false,
            gap: 6.0,
            cpu: false,
            all_panels: true,
            punch: true,
            compact: false,
        },
        Self {
            centred: false,
            gap: 6.0,
            cpu: false,
            all_panels: false,
            punch: true,
            compact: false,
        },
        Self {
            centred: false,
            gap: 6.0,
            cpu: false,
            all_panels: false,
            punch: false,
            compact: false,
        },
        Self {
            centred: false,
            gap: 6.0,
            cpu: false,
            all_panels: false,
            punch: false,
            compact: true,
        },
    ];

    /// The left section: the menu button, the name at its shortest, the keyboard chip.
    fn left(self, keys: bool) -> f32 {
        let (name, chip) = if self.compact {
            (0.0, KEYS_ICON)
        } else {
            (NAME_MIN, KEYS_CHIP)
        };
        30.0 + 10.0 + name + if keys { 10.0 + chip } else { 0.0 }
    }

    /// The panel buttons and the CPU meter.
    fn right(self) -> f32 {
        let buttons = if self.all_panels { 6.0 } else { 4.0 };
        buttons * PANEL_BUTTON + 6.0 + if self.cpu { 12.0 + CPU_METER } else { 0.0 }
    }

    /// The transport: six buttons, tempo, metre, key and the time, with
    /// nine gaps and its frame.
    fn transport(self, clock: f32) -> f32 {
        let buttons = 5.0 * 28.0 + 4.0 * 2.0 + if self.punch { PUNCH + 2.0 } else { 0.0 };
        buttons + 4.0 + 92.0 + 60.0 + 56.0 + clock + 8.0 + 9.0 * self.gap
    }

    fn needs(self, clock: f32, keys: bool) -> f32 {
        let (left, right) = (self.left(keys), self.right());
        let sides = if self.centred {
            2.0 * SIDE_WIDTH.max(left).max(right)
        } else {
            left + right
        };
        2.0 * f32::from(theme::PADDING) + sides + self.transport(clock) + 16.0
    }

    /// The roomiest step that fits `width`; the last one when none does.
    fn at(width: f32, clock: f32, keys: bool) -> Self {
        Self::STEPS
            .into_iter()
            .find(|fit| fit.needs(clock, keys) <= width)
            .unwrap_or(Self::STEPS[Self::STEPS.len() - 1])
    }
}

/// How wide the time display has to be for `letters` characters and its caption: the text,
/// the gap between the two and the room at the sides.
fn clock_width(window: &Window, letters: usize, caption: &'static str) -> gpui::Pixels {
    let measure = |text: String, font: gpui::Font, size: f32| {
        let run = gpui::TextRun {
            len: text.len(),
            font,
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.into(), px(size), &[run], None);
        line.width
    };
    // Every character of the mono font is as wide as a zero.
    let time = measure("0".repeat(letters), gpui::font(theme::mono_font()), 15.0);
    let caption = measure(caption.to_owned(), window.text_style().font(), 10.0);
    (time + caption + px(4.0 + 2.0 * 8.0 + 1.0)).ceil()
}

/// Props of the top bar region.
#[derive(Clone, PartialEq)]
pub(crate) struct TopBarProps {
    /// The project's name, with a dot while it has unsaved changes.
    pub name: SharedString,
    pub unsaved: bool,
    /// The computer keyboard's range and velocity while it plays notes ("C4 · 100").
    pub keyboard: Option<SharedString>,
    pub playing: bool,
    pub record_armed: bool,
    /// A punch range is set: recording keeps only that range.
    pub punch: bool,
    /// Whether playback loops the selection.
    pub looping: bool,
    /// Loop Recording: each pass of the loop is a take.
    pub loop_takes: bool,
    /// Whether the metronome clicks.
    pub metronome: bool,
    pub tempo: SharedString,
    /// Tap tempo is on: its dot over "bpm" is filled.
    pub tapping: bool,
    pub numerator: u8,
    pub denominator: u8,
    /// With tempo or signature changes: the bars (from 1) where the tempo and the signature
    /// shown, those at the playhead, begin.
    pub segments_from: Option<(u64, u64)>,
    /// The project's scale, highlighted in the piano roll.
    pub scale: Option<justice_core::scale::Scale>,
    /// Which part of the scale picker has its menu open.
    pub scale_menu: Option<crate::menu::MenuKind>,
    /// The value field being dragged, drawn active.
    pub active_field: Option<Field>,
    /// The settings menu is open: its button is lit.
    pub app_menu_open: bool,
    /// The value field being typed in, with its text so far.
    pub typing: Option<(Field, crate::text_input::Typed)>,
    /// Where the typed field is painted, so a click outside it ends the edit.
    pub field_bounds: crate::arrangement::BoundsCell,
    /// Whether each panel in [`PanelId::ALL`] is visible.
    pub visible: [bool; 6],
    /// CPU load in whole percent.
    pub cpu: Option<u32>,
    /// The time display, a region of its own: it changes on every frame during playback.
    pub clock: Entity<Region<ClockProps>>,
    /// How long its text is, and its caption: it is as wide as they need.
    pub clock_text: (usize, &'static str),
}

impl Props for TopBarProps {
    fn render(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        window: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        let (letters, caption) = self.clock_text;
        let clock = clock_width(window, letters, caption);
        let fit = Fit::at(
            f32::from(window.viewport_size().width),
            f32::from(clock),
            self.keyboard.is_some(),
        );
        div()
            .flex()
            .items_center()
            .justify_between()
            .size_full()
            .px(theme::PADDING)
            .bg(t.panel)
            .gap(px(8.0))
            .child(self.left_section(t, ws, fit))
            .child(self.transport_section(t, ws, clock, fit))
            .child(self.panel_section(t, ws, fit))
            .into_any_element()
    }
}

impl TopBarProps {
    /// Balances the panel section so the transport stays centred. The project's name and
    /// unsaved state are beside the settings; the command palette is Ctrl+P.
    ///
    /// While the computer keyboard plays notes, a chip says so, with its range and velocity.
    /// The scale, as small as it can be: its root and mode ("A min"), each opening its own
    /// menu; "Key" when there is none.
    fn scale_picker(&self, t: &Theme, ws: &WorkspaceHandle) -> Div {
        use crate::menu::MenuKind;
        let part = |id: &'static str, text: String, kind: MenuKind, quiet: bool| {
            let open = self.scale_menu == Some(kind);
            let hover = t.control;
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(22.0))
                .px(px(3.0))
                .rounded(theme::RADIUS_SMALL)
                .cursor_pointer()
                .text_size(crate::theme::FONT_TEXT)
                .font_family(theme::mono_font())
                .text_color(if open {
                    t.accent
                } else if quiet {
                    // "Key" is a working control, so muted, not the disabled grey.
                    t.text_muted
                } else {
                    t.text
                })
                .when(open, |part| part.bg(widgets::menu_open(t)))
                .when(!open, |part| part.hover(move |style| style.bg(hover)))
                .child(text)
                .help(tr("Key: the song's scale; the piano roll marks its notes"))
                .on_click(ws.listener(move |this, event: &ClickEvent, window, cx| {
                    this.toggle_menu(kind, event, window, cx);
                }))
        };
        let row = div().flex().items_center().px(px(4.0));
        match self.scale {
            None => row.child(part(
                "scale-mode",
                tr("Key").to_owned(),
                MenuKind::ScaleMode,
                true,
            )),
            Some(scale) => row
                .child(part(
                    "scale-root",
                    scale.note_name(scale.root).to_owned(),
                    MenuKind::ScaleRoot,
                    false,
                ))
                .child(part(
                    "scale-mode",
                    scale.mode.short().to_owned(),
                    MenuKind::ScaleMode,
                    false,
                )),
        }
    }

    fn left_section(&self, t: &Theme, ws: &WorkspaceHandle, fit: Fit) -> Div {
        let hover = t.control;
        let open = self.app_menu_open;
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .map(|left| {
                if fit.centred {
                    left.w(px(SIDE_WIDTH))
                } else {
                    // Takes what the others leave, its name shortening.
                    left.flex_1().min_w(px(0.0))
                }
            })
            .child(
                // Settings and the shortcuts table, in a menu.
                div()
                    .id("app-menu")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(theme::RADIUS)
                    .border_1()
                    .border_color(if open { t.accent } else { t.border })
                    .bg(if open {
                        widgets::menu_open(t)
                    } else {
                        t.canvas
                    })
                    .cursor_pointer()
                    .when(!open, |button| button.hover(move |style| style.bg(hover)))
                    .child(icons::icon(
                        Icon::Gear,
                        15.0,
                        if open { t.accent } else { t.text_muted },
                    ))
                    .hint(tr("Menu and settings"), None)
                    .on_click(ws.listener(|this, event: &ClickEvent, window, cx| {
                        this.toggle_menu(crate::menu::MenuKind::App, event, window, cx);
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(22.0))
                    .items_center()
                    .gap(px(8.0))
                    .text_size(crate::theme::FONT_TEXT)
                    .text_color(t.text)
                    // Justice's J, then the song's name; no room for both in a narrow window.
                    .when(!fit.compact || self.name.is_empty(), |row| {
                        row.child(crate::splash::mark(t, 22.0))
                    })
                    // The dot comes first, where a long name can't push it away.
                    .when(self.unsaved, |row| {
                        row.child(
                            div()
                                .id("unsaved")
                                .flex_none()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(t.accent)
                                .hint(tr("Unsaved changes"), Some(Command::Save)),
                        )
                    })
                    .child(widgets::line(self.name.clone())),
            )
            .children(self.keyboard.clone().map(|label| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(theme::RADIUS)
                    .bg(widgets::mix_over(t.canvas, t.accent, 0.18))
                    .border_1()
                    .border_color(t.accent)
                    .text_size(crate::theme::FONT_SMALL)
                    .flex_none()
                    .help(tr_format!(
                        "Computer keyboard: plays notes ({label})",
                        label = label
                    ))
                    .child(icons::icon(Icon::Keyboard, 13.0, t.accent))
                    .when(!fit.compact, |chip| {
                        chip.child(
                            div()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(t.accent)
                                .child(tr("KEYS")),
                        )
                        .child(
                            div()
                                .font_family(theme::mono_font())
                                .text_color(t.text)
                                .child(label),
                        )
                    })
            }))
    }

    fn transport_section(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        clock: gpui::Pixels,
        fit: Fit,
    ) -> Div {
        let divider = || div().w(px(1.0)).h(px(18.0)).bg(t.border);
        // `lit` is the colour of an engaged button: accent for play, record red for record.
        let transport_button =
            |id: &'static str,
             glyph: Icon,
             lit: Option<gpui::Rgba>,
             (tip, command): (&'static str, Command)| {
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(theme::RADIUS)
                    .bg(lit.map_or(t.canvas, |color| widgets::mix_over(t.canvas, color, 0.22)))
                    .hover(|style| style.bg(t.control))
                    .cursor_pointer()
                    .child(crate::icons::icon(glyph, 14.0, lit.unwrap_or(t.text_muted)))
                    .hint(tip, Some(command))
            };

        // One display unit, like a hardware transport: buttons, tempo, metre and position.
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(fit.gap))
            .h(px(34.0))
            .pl(px(3.0))
            .pr(px(3.0))
            .rounded(theme::RADIUS_LARGE)
            .bg(t.canvas)
            .border_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .gap(px(2.0))
                    .child(
                        transport_button(
                            "stop",
                            Icon::Stop,
                            None,
                            (
                                tr("Stop: a second click goes back to the start"),
                                Command::ReturnToStart,
                            ),
                        )
                        .on_click(ws.listener(|this, _, window, cx| {
                            let command = if this.transport.is_playing() {
                                Command::PlayStop
                            } else {
                                Command::ReturnToStart
                            };
                            this.run_command(command, window, cx);
                        })),
                    )
                    .child(
                        transport_button(
                            "play",
                            Icon::Play,
                            self.playing.then_some(t.accent),
                            (
                                tr("Play: from the start marker; again to stop"),
                                Command::PlayStop,
                            ),
                        )
                        .on_click(ws.listener(|this, _, window, cx| {
                            this.run_command(Command::PlayStop, window, cx);
                        })),
                    )
                    .child(
                        transport_button(
                            "record",
                            Icon::Record,
                            self.record_armed.then_some(t.recording),
                            (
                                tr("Record: onto the armed (●) tracks; again to stop"),
                                Command::ToggleRecord,
                            ),
                        )
                        .on_click(ws.listener(|this, _, window, cx| {
                            this.run_command(Command::ToggleRecord, window, cx);
                        })),
                    )
                    // On, it always shows: it limits what gets recorded.
                    .when(fit.punch || self.punch, |buttons| {
                        buttons.child(
                            transport_button(
                                "punch",
                                Icon::Punch,
                                self.punch.then_some(t.recording),
                                (
                                    tr("Punch: record only inside the loop range"),
                                    Command::TogglePunch,
                                ),
                            )
                            .on_click(ws.listener(
                                |this, _, window, cx| {
                                    this.run_command(Command::TogglePunch, window, cx);
                                },
                            )),
                        )
                    })
                    .child(
                        transport_button(
                            "loop",
                            Icon::Loop,
                            self.looping.then_some(t.accent),
                            (
                                if self.loop_takes {
                                    tr("Loop: the selected time or clips, else the whole song; \
                                     recording round it makes a take each pass [Right-click] \
                                     loop recording")
                                } else {
                                    tr("Loop: the selected time or clips, else the whole song; \
                                     recording plays straight on past it [Right-click] loop \
                                     recording")
                                },
                                Command::ToggleLoop,
                            ),
                        )
                        .relative()
                        // Loop Recording on: a small mark in its corner.
                        .when(self.loop_takes, |button| {
                            button.child(
                                div()
                                    .absolute()
                                    .right(px(4.0))
                                    .bottom(px(4.0))
                                    .size(px(4.0))
                                    .rounded_full()
                                    .bg(t.recording),
                            )
                        })
                        .on_click(ws.listener(|this, _, window, cx| {
                            this.run_command(Command::ToggleLoop, window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            ws.listener(|this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.open_menu_at(
                                    crate::menu::MenuKind::Loop,
                                    event.position,
                                    window,
                                    cx,
                                );
                            }),
                        ),
                    )
                    .child(
                        transport_button(
                            "metronome",
                            Icon::Metronome,
                            self.metronome.then_some(t.accent),
                            (
                                tr("Metronome: a click on every beat while playing"),
                                Command::ToggleMetronome,
                            ),
                        )
                        .on_click(ws.listener(|this, _, window, cx| {
                            this.run_command(Command::ToggleMetronome, window, cx);
                        })),
                    ),
            )
            .child(divider())
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(4.0))
                    .child(
                        self.value_field(t, Field::Tempo, self.tempo.clone(), ws)
                            .w(px(70.0)),
                    )
                    .child(div().relative().child(unit(t, tr("bpm"))).child(
                        tap_dot(t, self.tapping).on_click(ws.listener(
                            |this, event: &ClickEvent, _, cx| {
                                this.toggle_tap_panel(event.position(), cx);
                            },
                        )),
                    )),
            )
            .child(divider())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(self.value_field(
                        t,
                        Field::Numerator,
                        self.numerator.to_string().into(),
                        ws,
                    ))
                    .child(div().text_color(t.text_disabled).child("/"))
                    .child(self.value_field(
                        t,
                        Field::Denominator,
                        self.denominator.to_string().into(),
                        ws,
                    )),
            )
            .child(divider())
            .child(self.scale_picker(t, ws))
            .child(divider())
            .child(region::cached(
                &self.clock,
                // A cached region is sized by its parent, never by its content.
                StyleRefinement::default().flex_none().w(clock).h(px(28.0)),
            ))
    }

    fn panel_section(&self, t: &Theme, ws: &WorkspaceHandle, fit: Fit) -> Div {
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(12.0))
            .map(|right| {
                if fit.centred {
                    right.w(px(SIDE_WIDTH))
                } else {
                    right.flex_none()
                }
            })
            .child(
                // Segmented group, styled like the transport display.
                div()
                    .flex()
                    .gap(px(2.0))
                    .p(px(2.0))
                    .rounded(theme::RADIUS_LARGE)
                    .bg(t.canvas)
                    .border_1()
                    .border_color(t.border)
                    .children(
                        PanelId::ALL
                            .into_iter()
                            .zip(self.visible)
                            .filter(|(id, _)| {
                                fit.all_panels
                                    || !matches!(id, PanelId::Sequencer | PanelId::AudioClip)
                            })
                            .map(|(id, visible)| {
                                let icon = match id {
                                    PanelId::Browser => Icon::Browser,
                                    PanelId::Devices => Icon::Devices,
                                    PanelId::Mixer => Icon::Mixer,
                                    PanelId::PianoRoll => Icon::Piano,
                                    PanelId::Sequencer => Icon::Sequencer,
                                    PanelId::AudioClip => Icon::Wave,
                                };
                                panel_button(t, id, icon, visible).on_click(ws.listener(
                                    move |this, _, window, cx| {
                                        this.run_command(Command::TogglePanel(id), window, cx);
                                    },
                                ))
                            }),
                    ),
            )
            .when(fit.cpu, |right| right.child(cpu_meter(t, self.cpu)))
    }

    /// A field's help in a song with one tempo and signature.
    fn plain_field_help(&self, field: Field) -> &'static str {
        match field {
            Field::Tempo => tr(
                "Tempo: beats per minute [Drag] adjust [Shift] 0.01 steps [Scroll] step \
                 [Double-click] type",
            ),
            Field::Numerator => {
                tr("Time signature: beats in a bar [Drag] adjust [Scroll] step [Double-click] type")
            }
            Field::Denominator => tr(
                "Time signature: the note that is one beat [Drag] adjust [Scroll] step \
                 [Double-click] type",
            ),
        }
    }

    fn value_field(
        &self,
        t: &Theme,
        field: Field,
        text: SharedString,
        ws: &WorkspaceHandle,
    ) -> Stateful<Div> {
        let typing = self
            .typing
            .as_ref()
            .filter(|(typed, _)| *typed == field)
            .map(|(_, typed)| typed.clone());
        let active = self.active_field == Some(field) || typing.is_some();
        let cell = self.field_bounds.0.clone();
        let id = match field {
            Field::Tempo => "tempo",
            Field::Numerator => "numerator",
            Field::Denominator => "denominator",
        };
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(26.0))
            .min_w(px(26.0))
            .px(px(4.0))
            .rounded(theme::RADIUS)
            .bg(if active { t.control } else { t.canvas })
            .border_1()
            .border_color(if active { t.accent } else { t.canvas })
            .hover(|style| style.bg(t.control))
            .help(match (field, self.segments_from) {
                (Field::Tempo, Some((bar, _))) => tr_format!(
                    "Tempo at the playhead, from bar {bar}: beats per minute [Drag] adjust \
                     [Shift] 0.01 steps [Scroll] step [Double-click] type",
                    bar = bar
                ),
                (Field::Numerator | Field::Denominator, Some((_, bar))) => tr_format!(
                    "Time signature at the playhead, from bar {bar} [Drag] adjust [Scroll] step \
                     [Double-click] type",
                    bar = bar
                ),
                (field, None) => self.plain_field_help(field).to_owned(),
            })
            .cursor(CursorStyle::ResizeUpDown)
            .text_size(crate::theme::FONT_LARGE)
            .font_family(theme::mono_font())
            .text_color(t.text)
            .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
                // Double-click: type the value instead of dragging it.
                if event.click_count() >= 2 {
                    this.edit_field(field, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                ws.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if this
                        .text_edit
                        .as_ref()
                        .is_some_and(|edit| edit.target == TextTarget::Field(field))
                    {
                        cx.stop_propagation();
                        return;
                    }
                    this.drag = Some(Drag::Value {
                        field,
                        start_y: event.position.y,
                        start: this.field_value(field),
                        committed: false,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_scroll_wheel(
                ws.listener(move |this, event: &ScrollWheelEvent, window, cx| {
                    let delta = event.delta.pixel_delta(window.line_height());
                    let amount = f32::from(delta.y + delta.x);
                    if amount == 0.0 {
                        return;
                    }
                    let fine = event.modifiers.shift;
                    let step = amount.signum() as f64 * field_step(field, fine);
                    let coalesce = match this.last_wheel {
                        Some((last, at)) if last == field && at.elapsed() < WHEEL_GESTURE => {
                            Coalesce::WithPrevious
                        }
                        _ => Coalesce::No,
                    };
                    this.last_wheel = Some((field, Instant::now()));
                    let value = this.field_value(field) + step;
                    this.set_field(field, value, fine, coalesce, cx);
                    cx.stop_propagation();
                }),
            )
            .map(|cell_div| match typing {
                Some(typed) => cell_div
                    .cursor(CursorStyle::IBeam)
                    .child(widgets::edited_text(t, &typed, 15.0))
                    .child(
                        canvas(move |b, _, _| cell.set(Some(b)), |_, (), _, _| {})
                            .absolute()
                            .inset_0(),
                    ),
                None => cell_div.child(text),
            })
    }
}

/// Props of the time display.
#[derive(Clone, PartialEq)]
pub(crate) struct ClockProps {
    pub time: SharedString,
    pub caption: &'static str,
    pub playing: bool,
}

impl ClockProps {
    /// The display for a playhead position.
    pub(crate) fn at(position: f64, format: TimeFormat, map: &TempoMap, playing: bool) -> Self {
        let (time, caption) = match format {
            TimeFormat::Bars => (
                format::bar_beat_sixteenth(position.max(0.0) as u64, map),
                msg("bars"),
            ),
            TimeFormat::Clock => (
                format::clock(map.tick_to_seconds(position.max(0.0))),
                msg("time"),
            ),
        };
        Self {
            time: time.into(),
            caption,
            playing,
        }
    }
}

impl Props for ClockProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        div()
            .id("time-display")
            .help(tr(
                "Position: where playback is. Click to switch between bars and time",
            ))
            .flex()
            .items_center()
            .size_full()
            .px(px(8.0))
            .rounded(theme::RADIUS)
            .cursor_pointer()
            .hover(|style| style.bg(t.panel))
            .on_click(ws.listener(|this, _, window, cx| {
                this.run_command(Command::ToggleTimeFormat, window, cx);
            }))
            // As the tempo and its "bpm": the number, then its unit on the same baseline.
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(26.0))
                            .text_size(crate::theme::FONT_LARGE)
                            .font_family(theme::mono_font())
                            .text_color(if self.playing { t.accent } else { t.text })
                            .child(self.time.clone()),
                    )
                    .child(unit(t, tr(self.caption))),
            )
            .into_any_element()
    }
}

/// The tap-tempo dot over "bpm": a small ring, filled while the tap panel is open.
fn tap_dot(t: &Theme, tapping: bool) -> Stateful<Div> {
    let (ring, hover) = (t.text_muted, t.text);
    div()
        .id("tap-tempo")
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(-8.0))
        .h(px(9.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .size(px(6.0))
                .rounded_full()
                .border_1()
                .when(tapping, |dot| dot.border_color(t.accent).bg(t.accent))
                .when(!tapping, |dot| {
                    dot.border_color(ring)
                        .group_hover("tap-tempo", move |style| style.border_color(hover))
                }),
        )
        .help(tr(
            "Tap tempo: opens a pad; tap the beat on it, or on any key, to set the tempo",
        ))
        .group("tap-tempo")
}

fn unit(t: &Theme, text: &'static str) -> Div {
    div()
        .text_size(crate::theme::FONT_SMALL)
        .text_color(t.text_muted)
        .child(text)
}

impl Workspace {
    pub(crate) fn drag_value(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(Drag::Value {
            field,
            start_y,
            start,
            committed,
        }) = self.drag
        else {
            return;
        };
        let fine = event.modifiers.shift;
        let travel = f64::from(f32::from(start_y - event.position.y));
        let pixels_per_step = match field {
            Field::Tempo => 3.0,
            Field::Numerator => 10.0,
            Field::Denominator => 18.0,
        };
        let value = start + (travel / pixels_per_step).trunc() * field_step(field, fine);
        let coalesce = if committed {
            Coalesce::WithPrevious
        } else {
            Coalesce::No
        };
        if self.set_field(field, value, fine, coalesce, cx) {
            self.drag = Some(Drag::Value {
                field,
                start_y,
                start,
                committed: true,
            });
        }
    }

    /// The field's value as a number; denominators are positions in [`DENOMINATORS`].
    pub(crate) fn field_value(&self, field: Field) -> f64 {
        let (time, tempo, meter) = self.field_segments();
        let signature = time.signature_of(meter);
        match field {
            Field::Tempo => time.tempo_of(tempo).bpm(),
            Field::Numerator => f64::from(signature.numerator()),
            Field::Denominator => DENOMINATORS
                .iter()
                .position(|d| *d == signature.denominator())
                .unwrap_or(2) as f64,
        }
    }

    /// Applies a value typed into a field; one that does not fit says why.
    pub(crate) fn type_field(&mut self, field: Field, text: &str, cx: &mut Context<'_, Self>) {
        let text = text.replace(',', ".");
        let Ok(value) = text.parse::<f64>() else {
            if !text.is_empty() {
                self.notify_user(tr_format!("“{text}” is not a number", text = text), cx);
            }
            return;
        };
        let value = match field {
            Field::Tempo if !(Tempo::MIN..=Tempo::MAX).contains(&value) => {
                self.notify_user(
                    tr_format!(
                        "Tempo goes from {least} to {most} BPM",
                        least = Tempo::MIN,
                        most = Tempo::MAX
                    ),
                    cx,
                );
                return;
            }
            Field::Numerator if !(1.0..=32.0).contains(&value) || value.fract() != 0.0 => {
                self.notify_user(tr("Beats per bar go from 1 to 32"), cx);
                return;
            }
            Field::Denominator => {
                let Some(index) = DENOMINATORS.iter().position(|d| f64::from(*d) == value) else {
                    self.notify_user(tr("The beat note is 1, 2, 4, 8, 16 or 32"), cx);
                    return;
                };
                index as f64
            }
            Field::Tempo | Field::Numerator => value,
        };
        self.set_field(field, value, true, Coalesce::No, cx);
    }

    /// Commits a new value for a field. Returns true if the project changed.
    pub(crate) fn set_field(
        &mut self,
        field: Field,
        value: f64,
        fine: bool,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let (time, tempo_segment, meter) = self.field_segments();
        // A later segment: an edit of the song's time.
        let later = match field {
            Field::Tempo => tempo_segment.is_some(),
            Field::Numerator | Field::Denominator => meter.is_some(),
        };
        if later {
            return self.set_later_segment(
                field,
                value,
                fine,
                (time, tempo_segment, meter),
                coalesce,
                cx,
            );
        }
        let signature = self.project.time_signature;
        let edit = match field {
            Field::Tempo => {
                let rounded = if fine {
                    (value * 100.0).round() / 100.0
                } else {
                    value.round()
                };
                let bpm = rounded.clamp(Tempo::MIN, Tempo::MAX);
                let Ok(after) = Tempo::new(bpm) else {
                    return false;
                };
                if after == self.project.tempo {
                    return false;
                }
                // Once a gesture: audio that keeps its speed drifts off the beats.
                if coalesce == Coalesce::No {
                    let before = self.project.tempo.bpm();
                    self.tempo_before = Some(before);
                    let still = unstretched(&self.project.tracks);
                    let loops = crate::loops::unfollowing_loops(
                        &self.project.tracks,
                        &self.tempo_map(),
                        None,
                    )
                    .len();
                    if still > 0 {
                        self.notify_user(keeps_speed(still, loops), cx);
                    }
                }
                self.tempo_edit(after, coalesce)
            }
            Field::Numerator | Field::Denominator => {
                let (numerator, denominator) = if field == Field::Numerator {
                    (
                        value.round().clamp(1.0, 32.0) as u8,
                        signature.denominator(),
                    )
                } else {
                    let index = value.round().clamp(0.0, (DENOMINATORS.len() - 1) as f64);
                    (signature.numerator(), DENOMINATORS[index as usize])
                };
                let Ok(after) = TimeSignature::new(numerator, denominator) else {
                    return false;
                };
                if after == signature {
                    return false;
                }
                Edit::SetTimeSignature {
                    before: signature,
                    after,
                }
            }
        };
        self.commit(edit, coalesce, cx);
        true
    }
}

impl Workspace {
    /// The tick whose tempo and signature the top bar shows and edits: the playhead's, or
    /// where the gesture on them began, even when playback has crossed a change since.
    pub(crate) fn field_segment_tick(&self) -> u64 {
        let gesture = matches!(self.drag, Some(Drag::Value { .. }))
            || self
                .text_edit
                .as_ref()
                .is_some_and(|edit| matches!(edit.target, crate::text_input::TextTarget::Field(_)))
            || self.tap.is_open();
        let now = self.transport.position().max(0.0) as u64;
        if !gesture {
            self.field_tick.set(None);
            return now;
        }
        match self.field_tick.get() {
            Some(tick) => tick,
            None => {
                self.field_tick.set(Some(now));
                now
            }
        }
    }

    /// The song's time, and the tempo and signature segments the top bar edits.
    pub(crate) fn field_segments(&self) -> (justice_core::SongTime, Option<usize>, Option<usize>) {
        let time = justice_core::SongTime::of(&self.project);
        let tick = self.field_segment_tick();
        let bar = time.map().bar_beat(tick).bar;
        let (tempo, meter) = (time.tempo_segment_at(tick), time.signature_segment_at(bar));
        (time, tempo, meter)
    }

    /// A top-bar value for a later tempo or signature segment: one step of the gesture, from
    /// where it began.
    fn set_later_segment(
        &mut self,
        field: Field,
        value: f64,
        fine: bool,
        (time, tempo_segment, meter): (justice_core::SongTime, Option<usize>, Option<usize>),
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let (after, label) = match field {
            Field::Tempo => {
                let bpm = if fine {
                    (value * 100.0).round() / 100.0
                } else {
                    value.round()
                };
                let Ok(tempo) = Tempo::new(bpm.clamp(Tempo::MIN, Tempo::MAX)) else {
                    return false;
                };
                (
                    time.with_tempo(tempo_segment, tempo),
                    crate::tempo_lane::SET_TEMPO,
                )
            }
            Field::Numerator | Field::Denominator => {
                let signature = time.signature_of(meter);
                let (numerator, denominator) = if field == Field::Numerator {
                    (
                        value.round().clamp(1.0, 32.0) as u8,
                        signature.denominator(),
                    )
                } else {
                    let index = value.round().clamp(0.0, (DENOMINATORS.len() - 1) as f64);
                    (signature.numerator(), DENOMINATORS[index as usize])
                };
                let Ok(signature) = TimeSignature::new(numerator, denominator) else {
                    return false;
                };
                (
                    time.with_signature(meter, signature),
                    crate::tempo_lane::SET_SIGNATURE,
                )
            }
        };
        // A gesture's steps follow from where it began, so nothing is rounded twice.
        if coalesce == Coalesce::No || self.tempo_drag_base.is_none() {
            self.tempo_drag_base = Some((Arc::new(time), self.project.tracks.clone()));
        }
        let Some((base, tracks)) = self.tempo_drag_base.clone() else {
            return false;
        };
        self.commit_time(label, (&base, &tracks), after, coalesce, cx)
    }
}

/// Where a tempo gesture began, and the tracks its last step made: while those are still
/// the project's, its next step starts from the same place, so nothing is rounded twice.
pub(crate) struct TempoGesture {
    from: Tempo,
    base: Vec<Arc<justice_core::Track>>,
    to: Tempo,
    made: Vec<Arc<justice_core::Track>>,
}

impl Workspace {
    /// The edit to tempo `after`, with what it does to the audio clips.
    fn tempo_edit(&mut self, after: Tempo, coalesce: Coalesce) -> Edit {
        let same = |a: &[Arc<justice_core::Track>], b: &[Arc<justice_core::Track>]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
        };
        let (before, tracks) = (self.project.tempo, self.project.tracks.clone());
        let gesture = self.tempo_gesture.take().filter(|gesture| {
            coalesce == Coalesce::WithPrevious
                && gesture.to == before
                && same(&gesture.made, &tracks)
        });
        let (from, base) = gesture.map_or_else(
            || (before, tracks.clone()),
            |gesture| (gesture.from, gesture.base),
        );
        let made = arrange::follow_first_tempo(&base, &self.project, from, after);
        let clips = (!same(&tracks, &made)).then(|| {
            Box::new(Edit::SetTracks {
                label: msg("Set Tempo"),
                before: tracks,
                after: made.clone(),
            })
        });
        self.tempo_gesture = Some(TempoGesture {
            from,
            base,
            to: after,
            made,
        });
        Edit::SetTempo {
            before,
            after,
            clips,
        }
    }
}

/// The notice for `still` audio clips keeping their speed through a tempo change, `loops`
/// of them whole loops: one whole sentence per case, for translation.
fn keeps_speed(still: usize, loops: usize) -> String {
    if loops == 0 {
        tr_plural!(
            "{n} audio clip keeps its speed; Follow tempo is in the clip editor",
            "{n} audio clips keep their speed; Follow tempo is in the clip editor",
            still
        )
    } else if loops == still {
        tr_plural!(
            "{n} audio clip keeps its speed, but it is a loop: Loops Follow the Tempo \
             stretches it onto the bars",
            "{n} audio clips keep their speed, but they are loops: Loops Follow the Tempo \
             stretches them onto the bars",
            still
        )
    } else {
        tr_plural!(
            "{still} audio clips keep their speed; {n} of them is a loop: Loops Follow the \
             Tempo stretches it onto the bars",
            "{still} audio clips keep their speed; {n} of them are loops: Loops Follow the \
             Tempo stretches them onto the bars",
            loops,
            still = still
        )
    }
}

/// How many audio clips a tempo change leaves at their own speed.
fn unstretched(tracks: &[std::sync::Arc<justice_core::Track>]) -> usize {
    tracks
        .iter()
        .flat_map(|track| &track.clips)
        .filter(|clip| matches!(clip, justice_core::Clip::Audio(audio) if !audio.follow_tempo))
        .count()
}

/// One step of a field: whole BPM (0.01 with Shift), one beat, one denominator position.
fn field_step(field: Field, fine: bool) -> f64 {
    match (field, fine) {
        (Field::Tempo, false) => 1.0,
        (Field::Tempo, true) => 0.01,
        _ => 1.0,
    }
}

fn panel_button(t: &Theme, id: PanelId, icon: Icon, visible: bool) -> Stateful<Div> {
    let tint = widgets::mix_over(t.canvas, t.accent, 0.2);
    div()
        .id(SharedString::from(format!("panel-{}", id.title())))
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.0))
        .rounded(theme::RADIUS)
        .bg(if visible { tint } else { t.canvas })
        .cursor_pointer()
        .hover(move |style| style.bg(if visible { tint } else { t.control }))
        .child(icons::icon(
            icon,
            17.0,
            if visible { t.accent } else { t.text_muted },
        ))
        .hint(tr(id.title()), Some(Command::TogglePanel(id)))
}

fn cpu_meter(t: &Theme, percent: Option<u32>) -> Div {
    let load = percent.unwrap_or(0) as f32;
    let color = if load >= 85.0 {
        t.meter_clip
    } else if load >= 60.0 {
        t.meter_warn
    } else {
        t.meter_ok
    };
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .w(px(56.0))
        .help(tr(
            "CPU: how much of the computer Justice uses. Near 100% the sound may break up",
        ))
        .child(
            div()
                .flex()
                .justify_between()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(tr("CPU"))
                .child(
                    div()
                        .font_family(theme::mono_font())
                        .text_color(t.text)
                        .child(percent.map_or("--".to_owned(), |p| format!("{p}%"))),
                ),
        )
        .child(
            div()
                .h(px(4.0))
                .w_full()
                .rounded(px(2.0))
                .overflow_hidden()
                .bg(t.canvas)
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative((load / 100.0).clamp(0.0, 1.0)))
                        .bg(color),
                ),
        )
}

/// Samples this process's CPU time once a second.
///
/// Until the live engine reports DSP load (M3), this is the whole process's usage as a
/// percentage of one core, read from `/proc/self/stat` off the UI thread.
pub(crate) fn start_cpu_monitor(cx: &mut Context<'_, Workspace>) {
    cx.spawn(async move |this, cx| {
        let executor = cx.background_executor().clone();
        let mut previous: Option<(u64, Instant)> = None;
        loop {
            let sample = executor.spawn(async { process_cpu_ticks() }).await;
            let now = Instant::now();
            if let (Some(ticks), Some((last_ticks, last_time))) = (sample, previous) {
                let seconds = now.duration_since(last_time).as_secs_f64();
                // The kernel reports CPU time in clock ticks of 1/100 s on Linux.
                let percent = (ticks.saturating_sub(last_ticks) as f64 / 100.0) / seconds * 100.0;
                let updated = this.update(cx, |this, cx| {
                    let load = this.poll_audio(cx);
                    this.cpu_percent = Some(load.unwrap_or(percent as f32));
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
            previous = sample.map(|ticks| (ticks, now));
            executor.timer(Duration::from_millis(500)).await;
        }
    })
    .detach();
}

/// User plus system CPU time of this process, in clock ticks.
fn process_cpu_ticks() -> Option<u64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    parse_cpu_ticks(&stat)
}

fn parse_cpu_ticks(stat: &str) -> Option<u64> {
    // Fields after the parenthesised command name start at field 3 (state); utime and stime
    // are fields 14 and 15.
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace().skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    Some(user + system)
}

#[cfg(test)]
mod tests {
    use super::{Fit, parse_cpu_ticks};

    #[test]
    fn a_narrowing_window_gives_way_in_order() {
        // A usual time display, about 110 px.
        let clock = 110.0;
        let wide = Fit::at(3440.0, clock, true);
        assert_eq!(wide, Fit::STEPS[0]);
        // Each step needs less than the one before, so narrowing only ever takes away.
        for pair in Fit::STEPS.windows(2) {
            assert!(pair[1].needs(clock, false) < pair[0].needs(clock, false));
        }
        // At 800 px everything kept fits.
        let narrow = Fit::at(800.0, clock, false);
        assert!(narrow.needs(clock, false) <= 800.0, "{narrow:?}");
        assert!(!narrow.centred && !narrow.cpu);
        // With the keyboard chip too, at worst the last step.
        let keys = Fit::at(800.0, clock, true);
        assert!(keys.needs(clock, true) <= 800.0, "{keys:?}");
        // Wider windows never keep less.
        let step = |width: u32| {
            Fit::STEPS
                .iter()
                .position(|fit| *fit == Fit::at(width as f32, clock, false))
                .expect("a step")
        };
        for width in (600..2000).step_by(10) {
            assert!(step(width + 10) <= step(width), "at {width} px");
        }
    }

    #[test]
    fn parses_proc_stat_with_spaces_in_the_name() {
        let stat = "1234 (my (odd) app) S 1 2 3 4 5 6 7 8 9 10 250 50 0 0 20 0";
        assert_eq!(parse_cpu_ticks(stat), Some(300));
        assert_eq!(parse_cpu_ticks("garbage"), None);
    }
}
