//! Toolbar icons, painted from simple geometry so they are crisp at any scale, follow the
//! theme colour and need no icon font or asset files.

use crate::widgets::stroke_arc;
use gpui::{Bounds, Pixels, Rgba, Window, canvas, fill, outline, point, prelude::*, px, size};
use std::f32::consts::PI;

/// The icons Justice draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// Sidebar: the browser.
    Browser,
    /// Chained blocks: the device chain.
    Devices,
    /// Faders: the mixer.
    Mixer,
    /// Magnifier: the command center.
    Search,
    /// Window with a docked bottom bar: dock this panel.
    Dock,
    /// Window lifted off a base: float this panel.
    Float,
    /// Cross: close.
    Close,
    /// Triangle: play.
    Play,
    /// Square: stop.
    Stop,
}

/// An icon of `size` pixels in `color`.
pub fn icon(icon: Icon, size_px: f32, color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| paint(window, icon, bounds, color),
    )
    .size(px(size_px))
}

fn paint(window: &mut Window, icon: Icon, bounds: Bounds<Pixels>, color: Rgba) {
    let o = bounds.origin;
    let s = f32::from(bounds.size.width.min(bounds.size.height));
    let at = |x: f32, y: f32, w: f32, h: f32| {
        Bounds::new(
            point(o.x + px(x * s), o.y + px(y * s)),
            size(px(w * s), px(h * s)),
        )
    };
    let line = |window: &mut Window, from: (f32, f32), to: (f32, f32), width: f32| {
        let mut path = gpui::PathBuilder::stroke(px(width));
        path.move_to(point(o.x + px(from.0 * s), o.y + px(from.1 * s)));
        path.line_to(point(o.x + px(to.0 * s), o.y + px(to.1 * s)));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };

    match icon {
        Icon::Play => {
            let mut path = gpui::PathBuilder::fill();
            path.move_to(point(o.x + px(0.24 * s), o.y + px(0.14 * s)));
            path.line_to(point(o.x + px(0.86 * s), o.y + px(0.5 * s)));
            path.line_to(point(o.x + px(0.24 * s), o.y + px(0.86 * s)));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
        Icon::Stop => {
            window.paint_quad(gpui::quad(
                at(0.2, 0.2, 0.6, 0.6),
                px(1.5),
                color,
                px(0.0),
                gpui::transparent_black(),
                Default::default(),
            ));
        }
        Icon::Browser => {
            window.paint_quad(outline(at(0.1, 0.15, 0.8, 0.7), color, Default::default()));
            window.paint_quad(fill(at(0.1, 0.15, 0.28, 0.7), color));
        }
        Icon::Devices => {
            for x in [0.06, 0.38, 0.7] {
                window.paint_quad(outline(at(x, 0.3, 0.24, 0.4), color, Default::default()));
            }
            window.paint_quad(fill(at(0.3, 0.49, 0.08, 0.04), color));
            window.paint_quad(fill(at(0.62, 0.49, 0.08, 0.04), color));
        }
        Icon::Mixer => {
            for (x, knob) in [(0.2, 0.55), (0.5, 0.25), (0.8, 0.45)] {
                window.paint_quad(fill(at(x - 0.02, 0.12, 0.05, 0.76), color));
                window.paint_quad(fill(at(x - 0.12, knob, 0.24, 0.12), color));
            }
        }
        Icon::Search => {
            let center = point(o.x + px(0.42 * s), o.y + px(0.42 * s));
            stroke_arc(window, center, 0.27 * s, 0.0, 2.0 * PI, 1.6, color);
            line(window, (0.62, 0.62), (0.88, 0.88), 1.8);
        }
        Icon::Dock => {
            window.paint_quad(outline(
                at(0.12, 0.15, 0.76, 0.7),
                color,
                Default::default(),
            ));
            window.paint_quad(fill(at(0.12, 0.6, 0.76, 0.25), color));
        }
        Icon::Float => {
            window.paint_quad(outline(at(0.28, 0.12, 0.6, 0.5), color, Default::default()));
            window.paint_quad(fill(at(0.12, 0.78, 0.76, 0.08), color));
            line(window, (0.2, 0.7), (0.2, 0.4), 1.2);
        }
        Icon::Close => {
            line(window, (0.25, 0.25), (0.75, 0.75), 1.4);
            line(window, (0.75, 0.25), (0.25, 0.75), 1.4);
        }
    }
}
