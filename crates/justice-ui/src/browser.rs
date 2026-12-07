//! The browser: what can be added to the project, and what the project contains.
//!
//! Categories follow Ableton's browser; items are dragged into the device chain or the
//! arrangement once editing lands. Categories that have nothing yet say which milestone fills
//! them instead of pretending to work.

use crate::{
    app::Workspace,
    theme::{self, Theme},
};
use gpui::{Context, Div, FontWeight, SharedString, div, prelude::*, px};

impl Workspace {
    pub(crate) fn browser(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(theme::BROWSER_WIDTH)
            .bg(t.panel)
            .border_r_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(theme::STRIP_HEIGHT)
                    .px(theme::PADDING)
                    .border_b_1()
                    .border_color(t.border)
                    .text_size(px(10.0))
                    .text_color(t.text_muted)
                    .child("BROWSER"),
            )
            .child(category(t, "Instruments"))
            .child(item(t, "Subtractive", "built-in"))
            .child(pending(t, "Drum Machine", "M1"))
            .child(pending(t, "Sampler", "M1"))
            .child(category(t, "Audio Effects"))
            .child(pending(t, "EQ, Compressor, Delay, Reverb", "M6"))
            .child(category(t, "Plug-ins"))
            .child(pending(t, "CLAP (not scanned)", "M8"))
            .child(category(t, "Current Project"))
            .children(
                self.project
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(index, track)| {
                        let selected = self.selected_track == Some(index);
                        div()
                            .id(("browser-track", index))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(22.0))
                            .px(theme::PADDING)
                            .bg(if selected { t.elevated } else { t.panel })
                            .hover(|style| style.bg(t.elevated))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.select_track(index, cx)),
                            )
                            .child(div().size(px(8.0)).rounded(px(2.0)).bg(t.clip_color(index)))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.text)
                                    .child(SharedString::from(track.name.clone())),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_family(theme::mono_font())
                                    .text_color(t.text_muted)
                                    .child(format!("{} clips", track.clips.len())),
                            )
                    }),
            )
    }
}

fn category(t: &Theme, label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(24.0))
        .mt(px(6.0))
        .px(theme::PADDING)
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(label)
}

fn item(t: &Theme, label: &'static str, badge: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(22.0))
        .px(theme::PADDING)
        .text_size(px(12.0))
        .text_color(t.text)
        .child(label)
        .child(
            div()
                .text_size(px(10.0))
                .text_color(t.text_muted)
                .child(badge),
        )
}

fn pending(t: &Theme, label: &'static str, milestone: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(22.0))
        .px(theme::PADDING)
        .text_size(px(12.0))
        .text_color(t.text_disabled)
        .child(label)
        .child(
            div()
                .text_size(px(10.0))
                .font_family(theme::mono_font())
                .child(milestone),
        )
}
