//! The browser: what can be added to the project, and what the project contains.
//!
//! Categories follow Ableton's browser. Only what exists is listed: effect and plug-in
//! categories appear when those devices do (M6, M8).

use crate::{
    region::{Props, WorkspaceHandle},
    theme::{self, Theme},
};
use gpui::{AnyElement, App, Div, FontWeight, SharedString, Window, div, prelude::*, px};
use justice_core::presets;

/// Props of the browser region. It shows what can be added to a project, not the project
/// itself: the tracks are already in the arrangement.
#[derive(Clone, PartialEq)]
pub(crate) struct BrowserProps {
    /// The track a preset loads onto, if one is selected.
    pub target: Option<SharedString>,
}

impl Props for BrowserProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let hint = match &self.target {
            Some(track) => format!("Click: load on {track}.  +: on a new track."),
            None => "Click to add a track playing it.".to_owned(),
        };
        div()
            .id("browser")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .child(category(t, "Subtractive"))
            .children(
                presets::presets()
                    .into_iter()
                    .enumerate()
                    .map(|(index, preset)| {
                        item(t, preset.name, preset.kind)
                            .id(("preset", index))
                            .on_click(ws.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                                this.load_preset(index, false, cx);
                            }))
                            .child(add_button(t, ws, index))
                    }),
            )
            .child(
                div()
                    .px(theme::PADDING)
                    .pt(px(8.0))
                    .text_size(px(10.0))
                    .text_color(t.text_disabled)
                    .child(hint),
            )
            .into_any_element()
    }
}

/// The "+" at a preset's right: adds a track playing it. Shown on hover of the row.
fn add_button(t: &Theme, ws: &WorkspaceHandle, index: usize) -> impl IntoElement {
    let hover = t.border;
    div()
        .id(("add-preset", index))
        .flex()
        .items_center()
        .justify_center()
        .size(px(18.0))
        .ml(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .invisible()
        .group_hover("preset", |style| style.visible())
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(
            crate::icons::Icon::Plus,
            12.0,
            t.text_muted,
        ))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            cx.stop_propagation();
            this.load_preset(index, true, cx);
        }))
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
    let hover = t.control;
    div()
        .group("preset")
        .flex()
        .items_center()
        .h(px(24.0))
        .mx(px(4.0))
        .px(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(px(12.0))
        .text_color(t.text)
        .child(div().flex_1().child(label))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(t.text_muted)
                .child(badge),
        )
}
