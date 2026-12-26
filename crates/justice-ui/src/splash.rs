//! Justice's logo, large over the window while it starts: the first moments, when a project's
//! plug-ins and samples load. It takes nothing: clicks reach what is under it, and the first
//! press or key ends it.

use crate::app::Workspace;
use crate::icons;
use crate::region::WorkspaceHandle;
use crate::theme::Theme;
use gpui::{Div, MouseButton, Rgba, Window, div, prelude::*, px, svg};
use std::cell::Cell;
use std::time::{Duration, Instant};

/// How long the logo stands, and then takes to go.
const SHOWN: Duration = Duration::from_millis(1000);
const FADE: Duration = Duration::from_millis(250);
/// The logo's size: its drawing is 521 by 256.
const WIDTH: f32 = 420.0;
const HEIGHT: f32 = WIDTH * 256.0 / 521.0;
/// The red of the logo's diamond.
const RED: u32 = 0xe5_1f2b;

/// The logo at the start. Its time runs from the first frame drawn, not from the launch.
#[derive(Debug, Default)]
pub(crate) struct Splash {
    since: Cell<Option<Instant>>,
    over: Cell<bool>,
}

impl Splash {
    pub(crate) fn end(&self) {
        self.over.set(true);
    }

    /// How much of the logo shows at `now`; `None` once it is over.
    fn opacity(&self, now: Instant) -> Option<f32> {
        if self.over.get() {
            return None;
        }
        let since = self.since.get().unwrap_or(now);
        self.since.set(Some(since));
        let fading = now
            .saturating_duration_since(since)
            .saturating_sub(SHOWN)
            .as_secs_f32();
        let left = 1.0 - fading / FADE.as_secs_f32();
        if left <= 0.0 {
            self.end();
            return None;
        }
        Some(left)
    }
}

impl Workspace {
    pub(crate) fn splash_view(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        window: &Window,
    ) -> Option<Div> {
        let opacity = self.splash.opacity(Instant::now())?;
        window.request_animation_frame();
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(t.canvas)
                .opacity(opacity)
                .on_mouse_down(
                    MouseButton::Left,
                    ws.listener(|this, _, _, cx| {
                        this.splash.end();
                        cx.notify();
                    }),
                )
                .child(two_colours(
                    (icons::LOGO, icons::LOGO_DIAMOND),
                    (WIDTH, HEIGHT),
                    (t.text, gpui::rgb(RED)),
                )),
        )
    }
}

/// The logo's J, `size` pixels tall, its diamond red as in the whole logo: in the accent it
/// would be taken for the dot of unsaved changes beside it. Its drawing is 104 by 228.
pub(crate) fn mark(t: &Theme, size: f32) -> Div {
    two_colours(
        (icons::MARK, icons::MARK_DIAMOND),
        (size * 104.0 / 228.0, size),
        (t.text, gpui::rgb(RED)),
    )
}

/// Letters and diamond, a picture each, as an SVG is drawn in one colour.
fn two_colours(
    (letters, diamond): (&'static str, &'static str),
    (width, height): (f32, f32),
    (ink, colour): (Rgba, Rgba),
) -> Div {
    let part = |path: &'static str, colour| {
        svg()
            .path(path)
            .absolute()
            .top_0()
            .left_0()
            .w(px(width))
            .h(px(height))
            .text_color(colour)
    };
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .child(part(letters, ink))
        .child(part(diamond, colour))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_stands_then_fades_and_never_returns() {
        let splash = Splash::default();
        let start = Instant::now();
        assert_eq!(splash.opacity(start), Some(1.0));
        assert_eq!(splash.opacity(start + SHOWN), Some(1.0));
        let half = splash.opacity(start + SHOWN + FADE / 2).unwrap();
        assert!((half - 0.5).abs() < 0.01, "{half}");
        assert_eq!(splash.opacity(start + SHOWN + FADE), None);
        assert_eq!(splash.opacity(start), None);
    }

    #[test]
    fn a_press_ends_it_at_once() {
        let splash = Splash::default();
        splash.opacity(Instant::now());
        splash.end();
        assert_eq!(splash.opacity(Instant::now()), None);
    }
}
