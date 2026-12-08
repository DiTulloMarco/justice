//! The browser: what can be added to the project, and what the project contains.
//!
//! Categories follow Ableton's browser. Only what exists is listed: effect and plug-in
//! categories appear when those devices do (M6, M8).

use crate::{
    region::{ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
};
use gpui::{
    AnyElement, App, Div, FontWeight, SharedString, Window, div, prelude::*, px, uniform_list,
};
use justice_core::model::Track;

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
            .child(self.tracks(ws))
            .into_any_element()
    }
}

impl BrowserProps {
    /// The project's tracks, virtualised: a project with hundreds of tracks builds and paints
    /// only the rows in view (`docs/gpui.md` rule 6).
    fn tracks(&self, ws: &WorkspaceHandle) -> impl IntoElement {
        let project = self.project.clone();
        let selected = self.selected;
        let ws = ws.clone();
        uniform_list(
            "browser-tracks",
            project.tracks.len(),
            move |rows, _, cx| {
                let t = cx.global::<Theme>();
                project.tracks[rows.clone()]
                    .iter()
                    .zip(rows)
                    .map(|(track, index)| track_row(t, &ws, index, track, selected == Some(index)))
                    .collect()
            },
        )
        .flex_1()
        .min_h(px(0.0))
    }
}

fn track_row(
    t: &Theme,
    ws: &WorkspaceHandle,
    index: usize,
    track: &Track,
    selected: bool,
) -> impl IntoElement + use<> {
    div()
        .id(("browser-track", index))
        // A uniform_list item sizes to its content unless told otherwise.
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(22.0))
        .px(theme::PADDING)
        .bg(if selected { t.elevated } else { t.panel })
        .hover(|style| style.bg(t.elevated))
        .cursor_pointer()
        .on_click(ws.listener(move |this, _, _, cx| this.select_track(index, cx)))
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
