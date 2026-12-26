//! Justice's logo while it starts: alone on the desktop, in a small window with nothing
//! behind it, for a moment and as long as the song takes to load. Then Justice's own window
//! opens in its place. Without frame, blur and shadow in Hyprland by the rules in
//! `packaging/hyprland`; elsewhere as the desktop draws a window that has no frame.

use crate::icons;
use crate::theme::{self, Theme};
use gpui::{
    App, Bounds, Context, Div, Rgba, Window, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, div, prelude::*, px, size, svg,
};
use std::time::Duration;

/// How long the logo stands before Justice's window is made.
const SHOWN: Duration = Duration::from_millis(1000);
/// The logo's size: its drawing is 521 by 256.
const WIDTH: f32 = 420.0;
const HEIGHT: f32 = WIDTH * 256.0 / 521.0;
/// The red of the logo's diamond.
const RED: u32 = 0xe5_1f2b;

struct Logo;

impl Render for Logo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(two_colours(
                (icons::LOGO, icons::LOGO_DIAMOND),
                (WIDTH, HEIGHT),
                (theme::active(cx).text, gpui::rgb(RED)),
            ))
    }
}

/// Shows the logo, then calls `open`, which opens Justice's window, and takes the logo away.
pub(crate) fn start(cx: &mut App, open: impl FnOnce(&mut App) + 'static) {
    let room = size(px(WIDTH), px(HEIGHT));
    let logo = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, room, cx))),
            titlebar: None,
            is_resizable: false,
            window_min_size: Some(room),
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("justice-splash".to_owned()),
            ..Default::default()
        },
        |_, cx| cx.new(|_| Logo),
    );
    let Ok(logo) = logo else {
        open(cx);
        return;
    };
    cx.spawn(async move |cx| {
        cx.background_executor().timer(SHOWN).await;
        cx.update(|cx| {
            // The logo stays up while the song loads in here.
            open(cx);
            logo.update(cx, |_, window, _| window.remove_window()).ok();
        })
        .ok();
    })
    .detach();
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
