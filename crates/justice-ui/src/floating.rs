//! The frame of a small panel that floats over an editor while one setting is tried out
//! (Roll, Fill Steps): a card with a title that moves it, and its buttons.

use crate::theme::{self, Theme};
use gpui::{
    BoxShadow, Div, ElementId, MouseButton, Pixels, Point, SharedString, Size, Stateful, div, hsla,
    point, prelude::*, px,
};

/// How much of a panel's top must stay in the window: its title.
const TITLE_REACH: f32 = 40.0;

/// `at`, moved as little as needed for a panel `width` wide there to have its title
/// within reach.
pub(crate) fn kept_inside(at: Point<Pixels>, window: Size<Pixels>, width: f32) -> Point<Pixels> {
    let most = |room: Pixels, needed: f32| (room - px(needed)).max(px(0.0));
    point(
        at.x.max(px(0.0)).min(most(window.width, width)),
        at.y.max(px(0.0)).min(most(window.height, TITLE_REACH)),
    )
}

/// The card, `width` wide with its corner at `corner`; clicks on it stay on it.
pub(crate) fn card(
    t: &Theme,
    id: impl Into<ElementId>,
    corner: Point<Pixels>,
    width: f32,
) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .left(corner.x)
        .top(corner.y)
        .w(px(width))
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .bg(t.elevated)
        .border_1()
        .border_color(t.border)
        .rounded(theme::RADIUS_LARGE)
        .shadow(vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, 0.35),
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(18.0),
            spread_radius: px(0.0),
        }])
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The title, which moves the panel (the caller starts the drag on mouse down), with the
/// Esc key that gives the change up.
pub(crate) fn title(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor(gpui::CursorStyle::OpenHand)
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(crate::theme::FONT_TEXT)
                .text_color(t.text)
                .child(label.into()),
        )
        .child(crate::palette::keycap(t, "Esc"))
}

/// A button of the panel's foot; the primary one (Done) is lit.
pub(crate) fn button(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(if primary { t.accent } else { t.border })
        .bg(t.control)
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if primary { t.accent } else { t.text })
        .cursor_pointer()
        .child(label.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_panel_stays_within_reach() {
        let window = gpui::size(px(1000.0), px(600.0));
        let at = |x, y| kept_inside(point(px(x), px(y)), window, 216.0);
        assert_eq!(at(300.0, 200.0), point(px(300.0), px(200.0)));
        assert_eq!(at(-50.0, -9.0), point(px(0.0), px(0.0)));
        assert_eq!(at(5000.0, 5000.0), point(px(1000.0 - 216.0), px(560.0)));
    }
}
