//! The browser: what can be added to the project, and what the project contains.
//!
//! Categories follow Ableton's browser. Only what exists is listed: effect and plug-in
//! categories appear when those devices do (M6, M8).

use crate::{
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
};
use gpui::{AnyElement, App, Div, FontWeight, SharedString, Window, div, prelude::*, px};

/// Props of the browser region.
#[derive(Clone, PartialEq)]
pub(crate) struct BrowserProps {
    pub project: ProjectRef,
    pub selected: Option<usize>,
}

impl Props for BrowserProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .child(category(t, "Instruments"))
            .child(item(t, "Subtractive", "synth"))
            .child(category(t, "Current Project"))
            .children(
                self.project
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(index, track)| {
                        let selected = self.selected == Some(index);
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
                                ws.listener(move |this, _, _, cx| this.select_track(index, cx)),
                            )
                            .child(div().size(px(8.0)).rounded(px(2.0)).bg(t.clip_color(index)))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.text)
                                    .child(SharedString::from(track.name.clone())),
                            )
                            .child(div().flex_1())
                            .child(div().text_size(px(11.0)).text_color(t.text_disabled).child(
                                match track.clips.len() {
                                    1 => "1 clip".to_owned(),
                                    count => format!("{count} clips"),
                                },
                            ))
                    }),
            )
            .into_any_element()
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
