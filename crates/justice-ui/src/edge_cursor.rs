//! Justice's own resize cursor over the ends of clips, notes and the time selection.
//!
//! The system's column-resize cursor is a heavy bar between two arrows. Over a resizable end
//! the system cursor is hidden and this one is drawn at the pointer instead: a slim bar with
//! a small arrow either side, light with a dark outline so it reads on any colour.
//!
//! Canvases `claim` their edge hitboxes; one `overlay`, over everything, draws the cursor
//! while one of them is hovered or an end is being dragged. Claimed hitboxes stay claimed
//! while a cached region reuses its last paint (the hitboxes keep their ids).

use gpui::{
    Bounds, Canvas, CursorStyle, DispatchPhase, EntityId, Hitbox, Hsla, MouseMoveEvent, Pixels,
    Point, Window, canvas, fill, point, px, size,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

/// The resizable ends the pointer may be over, by the canvas that drew them.
#[derive(Clone, Default)]
pub(crate) struct EdgeCursor(Rc<RefCell<HashMap<&'static str, Vec<Hitbox>>>>);

impl PartialEq for EdgeCursor {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl EdgeCursor {
    /// Hides the system cursor over `edges`, and remembers them as `source`'s.
    pub(crate) fn claim(&self, source: &'static str, edges: &[Hitbox], window: &mut Window) {
        for edge in edges {
            window.set_cursor_style(CursorStyle::None, edge);
        }
        self.0.borrow_mut().insert(source, edges.to_vec());
    }

    fn hovered(&self, window: &Window) -> bool {
        self.0
            .borrow()
            .values()
            .flatten()
            .any(|edge| edge.is_hovered(window))
    }
}

/// Draws the cursor while an end is hovered, or while one is dragged (`resizing`), and
/// has `view` (the one painting this) drawn again as the pointer moves over the ends.
pub(crate) fn overlay(
    cursor: EdgeCursor,
    view: EntityId,
    resizing: bool,
    light: Hsla,
    dark: Hsla,
) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            if resizing {
                window.set_window_cursor_style(CursorStyle::None);
            }
            let shown = resizing || cursor.hovered(window);
            if shown {
                paint(window, window.mouse_position(), light, dark);
            }
            let cursor = cursor.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && (shown || cursor.hovered(window)) {
                    cx.notify(view);
                }
            });
        },
    )
}

/// The cursor's rectangles around the hot spot, as (x, y, width, height).
const SHAPE: [(f32, f32, f32, f32); 11] = [
    // The bar.
    (-1.0, -9.0, 2.0, 18.0),
    // The left arrow: shaft, then the head from its base to its tip.
    (-7.0, -1.0, 4.0, 2.0),
    (-8.0, -3.0, 1.0, 6.0),
    (-9.0, -2.0, 1.0, 4.0),
    (-10.0, -1.0, 1.0, 2.0),
    (-11.0, -0.5, 1.0, 1.0),
    // The right arrow.
    (3.0, -1.0, 4.0, 2.0),
    (7.0, -3.0, 1.0, 6.0),
    (8.0, -2.0, 1.0, 4.0),
    (9.0, -1.0, 1.0, 2.0),
    (10.0, -0.5, 1.0, 1.0),
];

fn paint(window: &mut Window, at: Point<Pixels>, light: Hsla, dark: Hsla) {
    let origin = point(px(f32::from(at.x).round()), px(f32::from(at.y).round()));
    let rect = |(x, y, w, h): (f32, f32, f32, f32), grow: f32| -> Bounds<Pixels> {
        Bounds::new(
            point(origin.x + px(x - grow), origin.y + px(y - grow)),
            size(px(w + 2.0 * grow), px(h + 2.0 * grow)),
        )
    };
    for part in SHAPE {
        window.paint_quad(fill(rect(part, 1.0), dark));
    }
    for part in SHAPE {
        window.paint_quad(fill(rect(part, 0.0), light));
    }
}
