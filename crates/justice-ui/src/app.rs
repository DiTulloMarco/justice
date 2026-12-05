//! The GPUI application shell.
//!
//! This is the first vertical slice of the interface: a single window with a transport bar,
//! a track list and an arrangement overview. It is deliberately read-only for now; editing,
//! playback and device panels arrive in later milestones.

use crate::theme;
use gpui::{
    App, Application, Bounds, Context, Div, FontWeight, SharedString, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, relative, size,
};
use justice_core::{Clip, TICKS_PER_QUARTER, Track, TrackKind};

/// The root view of the Justice window.
pub struct JusticeApp {
    project: justice_core::Project,
}

impl JusticeApp {
    /// Creates the root view for a project.
    #[must_use]
    pub fn new(project: justice_core::Project) -> Self {
        Self { project }
    }

    fn ticks_per_bar(&self) -> u64 {
        let signature = self.project.time_signature;
        let ticks_per_beat = TICKS_PER_QUARTER * 4 / u64::from(signature.denominator());
        ticks_per_beat * u64::from(signature.numerator())
    }

    fn header(&self) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(theme::HEADER_HEIGHT)
            .px(theme::PADDING)
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme::accent())
                            .child("JUSTICE"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::text_muted())
                            .child(self.project.name.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(stat(
                        "TEMPO",
                        format!("{:.1} BPM", self.project.tempo.bpm()),
                    ))
                    .child(stat(
                        "RATE",
                        format!("{} Hz", self.project.sample_rate.get()),
                    ))
                    .child(stat(
                        "METER",
                        format!(
                            "{}/{}",
                            self.project.time_signature.numerator(),
                            self.project.time_signature.denominator()
                        ),
                    )),
            )
    }

    fn transport(&self) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(theme::TRANSPORT_HEIGHT)
            .px(theme::PADDING)
            .bg(theme::panel_alt())
            .border_b_1()
            .border_color(theme::border())
            .child(transport_button("■", theme::text()))
            .child(transport_button("▶", theme::accent()))
            .child(transport_button("●", theme::record()))
            .child(div().w(px(1.0)).h(px(24.0)).mx(px(8.0)).bg(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text())
                            .child("1.1.1"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("BAR · BEAT · TICK"),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(format!(
                        "{} tracks · {:.1} s arrangement",
                        self.project.tracks.len(),
                        self.project.duration_seconds()
                    )),
            )
    }

    fn workspace(&self) -> Div {
        let total_ticks = self.project.duration_ticks().max(self.ticks_per_bar());

        div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .child(self.track_column())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .bg(theme::background())
                    .child(self.ruler(total_ticks))
                    .children(
                        self.project
                            .tracks
                            .iter()
                            .enumerate()
                            .map(|(index, track)| arrangement_row(index, track, total_ticks)),
                    )
                    .child(div().flex_1()),
            )
    }

    fn track_column(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .w(theme::TRACK_HEADER_WIDTH)
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px(theme::PADDING)
                    .border_b_1()
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("TRACKS"),
            )
            .children(
                self.project
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(index, track)| track_header(index, track)),
            )
    }

    fn ruler(&self, total_ticks: u64) -> Div {
        let ticks_per_bar = self.ticks_per_bar().max(1);
        let bars = total_ticks.div_ceil(ticks_per_bar).max(4);

        div()
            .flex()
            .h(px(28.0))
            .w_full()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .children((0..bars).map(|bar| {
                div()
                    .flex_1()
                    .h_full()
                    .pl(px(6.0))
                    .border_l_1()
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(format!("{}", bar + 1))
            }))
    }

    fn footer(&self) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(28.0))
            .px(theme::PADDING)
            .bg(theme::panel())
            .border_t_1()
            .border_color(theme::border())
            .text_xs()
            .text_color(theme::text_muted())
            .child("Ready")
            .child("Justice · vertical slice")
    }
}

impl Render for JusticeApp {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .text_color(theme::text())
            .child(self.header())
            .child(self.transport())
            .child(self.workspace())
            .child(self.footer())
    }
}

fn stat(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .items_end()
        .child(div().text_xs().text_color(theme::text_muted()).child(label))
        .child(div().text_sm().text_color(theme::text()).child(value))
}

fn transport_button(glyph: &'static str, color: gpui::Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(36.0))
        .rounded_md()
        .bg(theme::panel())
        .border_1()
        .border_color(theme::border())
        .text_sm()
        .text_color(color)
        .child(glyph)
}

fn chip(label: &'static str, active: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded_sm()
        .text_xs()
        .bg(if active {
            theme::accent()
        } else {
            theme::panel_alt()
        })
        .text_color(if active {
            theme::background()
        } else {
            theme::text_muted()
        })
        .child(label)
}

fn kind_label(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Instrument => "Instrument",
        TrackKind::Audio => "Audio",
        TrackKind::Bus => "Bus",
    }
}

fn track_header(index: usize, track: &Track) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(theme::TRACK_ROW_HEIGHT)
        .px(theme::PADDING)
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .w(px(4.0))
                .h(px(36.0))
                .rounded_sm()
                .bg(theme::clip_color(index)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::text())
                        .child(track.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!(
                            "{} · {:.1} dB · pan {:.2}",
                            kind_label(track.kind),
                            track.volume_db,
                            track.pan
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .child(chip("M", track.mute))
                .child(chip("S", track.solo)),
        )
}

fn arrangement_row(index: usize, track: &Track, total_ticks: u64) -> Div {
    let total = total_ticks.max(1) as f32;

    div()
        .relative()
        .h(theme::TRACK_ROW_HEIGHT)
        .w_full()
        .border_b_1()
        .border_color(theme::border())
        .children(
            track
                .clips
                .iter()
                .map(move |clip| clip_block(index, clip, total)),
        )
}

fn clip_block(index: usize, clip: &Clip, total_ticks: f32) -> Div {
    let start = clip.start_tick() as f32 / total_ticks;
    let length = clip.length_ticks() as f32 / total_ticks;

    div()
        .absolute()
        .top(px(8.0))
        .h(px(48.0))
        .left(relative(start))
        .w(relative(length))
        .rounded_md()
        .bg(theme::clip_color(index))
        .px(px(8.0))
        .flex()
        .items_center()
        .overflow_hidden()
        .text_xs()
        .text_color(theme::background())
        .child(SharedString::from(clip.name().to_owned()))
}

/// Opens the Justice window for the given project.
pub fn run(project: justice_core::Project) {
    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1180.0), px(760.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| JusticeApp::new(project)),
        )
        .expect("failed to open the Justice window");
        cx.activate(true);
    });
}
