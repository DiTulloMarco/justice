//! The browser: what can be added to the project, and what the project contains.
//!
//! Categories follow Ableton's browser. Only what exists is listed: effect and plug-in
//! categories appear when those devices do (M6, M8).

use crate::{
    region::{Props, WorkspaceHandle},
    theme::{self, Theme},
};
use gpui::{AnyElement, App, Div, FontWeight, Window, div, prelude::*, px};

/// Props of the browser region. It shows what can be added to a project, not the project
/// itself: the tracks are already in the arrangement.
#[derive(Clone, PartialEq)]
pub(crate) struct BrowserProps;

impl Props for BrowserProps {
    fn render(&self, t: &Theme, _: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .child(category(t, "Instruments"))
            .child(item(t, "Subtractive", "synth"))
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
