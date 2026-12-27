//! Song markers on the arrangement's ruler: their flags, what the pointer does on them, their
//! menu, and the commands Add Marker, Next Marker and Previous Marker
//! (`justice_core::markers` holds the rules).

use crate::{
    app::{Drag, Workspace},
    menu::{MenuAction, MenuItem},
    text_input::{TextEdit, TextTarget, Typed},
    theme::{self, Theme},
    timeline::Timeline,
};
use gpui::{
    AnyElement, Bounds, ContentMask, Context, Font, Hitbox, HitboxBehavior, MouseMoveEvent, Pixels,
    Rgba, ShapedLine, SharedString, TextRun, Window, div, fill, point, prelude::*, px, size,
};
use justice_core::{Coalesce, Edit, Marker, MarkerId, Project, markers};
use justice_i18n::tr;
use std::{cell::RefCell, rc::Rc, sync::Arc};

/// A flag's height, at the ruler's top.
pub(crate) const FLAG_HEIGHT: f32 = 14.0;
/// The narrowest a flag gets when the next marker is close: a pole to grab.
const POLE: f32 = 4.0;
/// Room either side of the name.
const PAD: f32 = 4.0;
/// How far the pointer travels before a press on a flag becomes a drag.
const DRAG_START: f32 = 3.0;
/// The name's size.
const TEXT_SIZE: f32 = 10.0;

/// What the marker menu's items do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkerAction {
    Rename(MarkerId),
    SelectSection(MarkerId),
    LoopSection(MarkerId),
    /// One of the track colours, or none.
    Color(MarkerId, Option<u8>),
    Delete(MarkerId),
    /// The ruler's menu: a new marker at this tick.
    AddAt(u64),
}

/// Where a flag was painted, in the timeline's own x.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Flag {
    pub id: MarkerId,
    pub x0: f32,
    pub x1: f32,
}

/// The flags as last laid out, for the pointer. Always equal as props: the same cell for the
/// life of the workspace.
#[derive(Clone, Default)]
pub(crate) struct Flags(pub Rc<RefCell<Vec<Flag>>>);

impl PartialEq for Flags {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Lays flags out from each marker's x and the width its name wants, in tick order: each is
/// cut where the next one starts, but never narrower than a pole.
pub(crate) fn lay_out(places: &[(MarkerId, f32, f32)]) -> Vec<Flag> {
    places
        .iter()
        .enumerate()
        .map(|(index, &(id, x, wants))| {
            let mut x1 = x + wants;
            if let Some(&(_, next, _)) = places.get(index + 1) {
                x1 = x1.min(next);
            }
            Flag {
                id,
                x0: x,
                x1: x1.max(x + POLE),
            }
        })
        .collect()
}

/// The marker whose flag is under `x`; where poles overlap, the later one, painted on top.
pub(crate) fn hit(flags: &[Flag], x: f32) -> Option<MarkerId> {
    flags
        .iter()
        .rev()
        .find(|flag| x >= flag.x0 && x < flag.x1)
        .map(|flag| flag.id)
}

/// Whether the pointer went far enough from the press to drag the marker.
pub(crate) fn drag_started(press_x: f32, x: f32) -> bool {
    (x - press_x).abs() > DRAG_START
}

/// A new marker's name: "Marker 1", "Marker 2"… one past the highest so numbered. Saved in
/// the song, so English.
pub(crate) fn next_name(markers: &[Marker]) -> String {
    let highest = markers
        .iter()
        .filter_map(|marker| marker.name.strip_prefix("Marker ")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("Marker {}", highest + 1)
}

/// The list with a new marker `id` at `tick`, or the marker already there, to rename instead.
pub(crate) fn plan_add(
    markers: &[Marker],
    tick: u64,
    id: MarkerId,
) -> Result<Vec<Marker>, MarkerId> {
    if let Some(there) = markers.iter().find(|marker| marker.tick == tick) {
        return Err(there.id);
    }
    let marker = Marker {
        id,
        tick,
        name: next_name(markers),
        color: None,
    };
    markers::add(markers, marker).ok_or(id)
}

/// A flag measured for painting.
pub(crate) struct Painted {
    flag: Flag,
    name: Option<ShapedLine>,
    fill: Rgba,
    line: Rgba,
}

/// A flag's colour (the marker's, or a neutral raised one) and its name's.
fn colors(t: &Theme, marker: &Marker) -> (Rgba, Rgba) {
    let fill = marker
        .color
        .map_or(t.elevated, |color| t.clip_color(usize::from(color)));
    (fill, t.ink_on(fill))
}

/// Measures the flags in view and keeps where they are in `flags` for the pointer. Returns
/// them for [`paint`] and their hitboxes for the help bar.
pub(crate) fn prepaint(
    project: &Project,
    timeline: &Timeline,
    t: &Theme,
    flags: &Flags,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> (Vec<Painted>, Vec<Hitbox>) {
    let width = f32::from(bounds.size.width);
    let font: Font = window.text_style().font();
    let xs: Vec<f32> = project
        .markers
        .iter()
        .map(|marker| timeline.tick_to_x(marker.tick as f64))
        .collect();
    let mut names = Vec::with_capacity(xs.len());
    let places: Vec<(MarkerId, f32, f32)> = project
        .markers
        .iter()
        .enumerate()
        .map(|(index, marker)| {
            let next = xs.get(index + 1).copied().unwrap_or(f32::INFINITY);
            let ink = colors(t, marker).1;
            // Only the names that can show are shaped.
            let name = (xs[index] < width && next > 0.0).then(|| {
                let text = SharedString::from(marker.name.clone());
                let run = TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: ink.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window
                    .text_system()
                    .shape_line(text, px(TEXT_SIZE), &[run], None)
            });
            let wants = name
                .as_ref()
                .map_or(POLE, |line| f32::from(line.width) + 2.0 * PAD);
            names.push(name);
            (marker.id, xs[index], wants)
        })
        .collect();
    let laid = lay_out(&places);
    *flags.0.borrow_mut() = laid.clone();
    let mut hitboxes = Vec::new();
    let painted = laid
        .into_iter()
        .zip(names)
        .zip(&project.markers)
        .filter(|((flag, _), _)| flag.x1 > 0.0 && flag.x0 < width)
        .map(|((flag, name), marker)| {
            hitboxes.push(window.insert_hitbox(
                Bounds::new(
                    point(bounds.origin.x + px(flag.x0), bounds.origin.y),
                    size(px(flag.x1 - flag.x0), px(FLAG_HEIGHT)),
                ),
                HitboxBehavior::Normal,
            ));
            Painted {
                flag,
                name,
                fill: colors(t, marker).0,
                line: marker
                    .color
                    .map_or(t.text_muted, |color| t.clip_color(usize::from(color))),
            }
        })
        .collect();
    (painted, hitboxes)
}

/// The flags, their lines down the ruler, and faint ones over the lanes. Quads and text only.
pub(crate) fn paint(
    painted: Vec<Painted>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let origin = bounds.origin;
    let ruler = theme::RULER_HEIGHT;
    for Painted {
        flag,
        name,
        fill: color,
        line,
    } in painted
    {
        let left = origin.x + px(flag.x0.floor());
        window.paint_quad(fill(
            Bounds::new(
                point(left, origin.y + ruler),
                size(px(1.0), bounds.size.height - ruler),
            ),
            Rgba { a: 0.3, ..line },
        ));
        window.paint_quad(fill(
            Bounds::new(
                point(left, origin.y + px(FLAG_HEIGHT)),
                size(px(1.0), ruler - px(FLAG_HEIGHT)),
            ),
            line,
        ));
        let tag = Bounds::new(
            point(left, origin.y),
            size(px(flag.x1 - flag.x0.floor()), px(FLAG_HEIGHT)),
        );
        window.paint_quad(fill(tag, color));
        if let Some(name) = name {
            window.with_content_mask(Some(ContentMask { bounds: tag }), |window| {
                let _ = name.paint(point(left + px(PAD), origin.y), px(FLAG_HEIGHT), window, cx);
            });
        }
    }
}

/// The name field over a marker's flag while it is being named.
pub(crate) fn rename_field(
    t: &Theme,
    project: &Project,
    timeline: &Timeline,
    renaming: Option<&(MarkerId, Typed)>,
    field_bounds: &crate::arrangement::BoundsCell,
) -> Option<AnyElement> {
    let (id, typed) = renaming?;
    let marker = project.markers.iter().find(|marker| marker.id == *id)?;
    let x = timeline.tick_to_x(marker.tick as f64);
    Some(
        div()
            .absolute()
            .left(px(x + 4.0))
            .top_0()
            // As wide as the name, like the label it stands in for, up to a limit.
            .min_w(px(48.0))
            .max_w(px(140.0))
            .child(crate::arrangement::rename_field(
                t,
                typed,
                field_bounds,
                crate::ruler::MARKER_LANE,
            ))
            .into_any_element(),
    )
}

impl Workspace {
    fn commit_markers(
        &mut self,
        label: &'static str,
        after: Vec<Marker>,
        coalesce: Coalesce,
        cx: &mut Context<'_, Self>,
    ) {
        let before = Arc::new(self.project.markers.clone());
        self.commit(
            Edit::SetMarkers {
                label,
                before,
                after: Arc::new(after),
            },
            coalesce,
            cx,
        );
        cx.notify();
    }

    /// Where the song is now: the playhead while playing, else the start marker.
    fn now_tick(&self) -> f64 {
        if self.transport.is_playing() {
            self.transport.position()
        } else {
            self.transport.marker_tick
        }
        .max(0.0)
    }

    /// Add Marker: at the start marker, or at the playhead on the grid while playing. With
    /// one already there, that one is renamed.
    pub(crate) fn add_marker(&mut self, cx: &mut Context<'_, Self>) {
        let tick = if self.transport.is_playing() {
            self.snap_tick(self.now_tick(), false)
        } else {
            self.now_tick()
        };
        self.add_marker_at(tick.round() as u64, cx);
    }

    /// A new marker at `tick`, named "Marker N" and open for typing.
    pub(crate) fn add_marker_at(&mut self, tick: u64, cx: &mut Context<'_, Self>) {
        // The "+" that was clicked would stay over the new flag until the pointer moves.
        self.marker_plus = None;
        let id = MarkerId::new(self.project.next_id);
        match plan_add(&self.project.markers, tick, id) {
            Err(there) => self.rename_marker(there, cx),
            Ok(after) => {
                Arc::make_mut(&mut self.project).next_id += 1;
                self.commit_markers(markers::ADD, after, Coalesce::No, cx);
                self.rename_marker(id, cx);
            }
        }
    }

    /// Opens marker `id`'s name for typing, all selected.
    pub(crate) fn rename_marker(&mut self, id: MarkerId, cx: &mut Context<'_, Self>) {
        let Some(marker) = self.project.markers.iter().find(|marker| marker.id == id) else {
            return;
        };
        let (tick, name) = (marker.tick as f64, marker.name.clone());
        self.finish_text(true, cx);
        if let Some(bounds) = self.timeline_bounds.0.get() {
            self.timeline
                .reveal(tick, tick + 1.0, f32::from(bounds.size.width) - 160.0);
        }
        self.text_edit = Some(TextEdit::new(TextTarget::MarkerName(id), name, true));
        cx.notify();
    }

    /// The end of typing a marker's name: kept, one undo step.
    pub(crate) fn finish_marker_name(
        &mut self,
        id: MarkerId,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let unchanged = self
            .project
            .markers
            .iter()
            .any(|marker| marker.id == id && marker.name == text.trim());
        if !unchanged && let Some(after) = markers::rename(&self.project.markers, id, text) {
            self.commit_markers(markers::RENAME, after, Coalesce::No, cx);
        }
    }

    /// Next Marker and Previous Marker: the start marker (or the playhead) jumps there.
    pub(crate) fn jump_to_marker(&mut self, forward: bool, cx: &mut Context<'_, Self>) {
        let now = self.now_tick();
        let found = if forward {
            markers::next(&self.project.markers, now.floor() as u64)
        } else {
            // While playing, a press just after a marker goes on to the one before it.
            let grace = if self.transport.is_playing() {
                self.transport.map().beat_length_at(now.max(0.0) as u64) as f64
            } else {
                0.0
            };
            markers::previous(&self.project.markers, (now - grace).max(0.0).ceil() as u64)
        };
        let Some(tick) = found.map(|marker| marker.tick as f64) else {
            self.notify_user(
                if forward {
                    tr("No marker after this point.")
                } else {
                    tr("No marker before this point.")
                },
                cx,
            );
            return;
        };
        self.locate(tick, cx);
        if let Some(bounds) = self.timeline_bounds.0.get() {
            self.timeline
                .reveal(tick, tick + 1.0, f32::from(bounds.size.width));
        }
    }

    /// Selects the time from marker `id` to the next one (or the song's end), as the range
    /// Ctrl+L, Ctrl+D, Delete and Export's loop range act on. False when it has none.
    fn select_section(&mut self, id: MarkerId, cx: &mut Context<'_, Self>) -> bool {
        let Some(marker) = self.project.markers.iter().find(|marker| marker.id == id) else {
            return false;
        };
        let end = self.project.duration_ticks();
        let Some((from, to)) = markers::section_at(&self.project.markers, marker.tick, end) else {
            self.notify_user(
                tr("This marker is at the song's end: it has no section to select."),
                cx,
            );
            return false;
        };
        self.clips.selection = Arc::default();
        self.set_selection(Some((from as f64, to as f64)));
        cx.notify();
        true
    }

    /// What the marker menu and the ruler's "Add Marker Here" do.
    pub(crate) fn run_marker_action(&mut self, action: MarkerAction, cx: &mut Context<'_, Self>) {
        match action {
            MarkerAction::Rename(id) => self.rename_marker(id, cx),
            MarkerAction::SelectSection(id) => {
                self.select_section(id, cx);
            }
            MarkerAction::LoopSection(id) => {
                // A loop already on follows the new selection.
                if self.select_section(id, cx) && !self.looping {
                    self.toggle_loop(cx);
                }
            }
            MarkerAction::Color(id, color) => {
                if let Some(after) = markers::set_color(&self.project.markers, id, color)
                    && after != self.project.markers
                {
                    self.commit_markers(markers::SET_COLOR, after, Coalesce::No, cx);
                }
            }
            MarkerAction::Delete(id) => {
                if let Some(after) = markers::remove(&self.project.markers, id) {
                    self.commit_markers(markers::DELETE, after, Coalesce::No, cx);
                }
            }
            MarkerAction::AddAt(tick) => self.add_marker_at(tick, cx),
        }
    }

    /// A left press on the ruler, `x` and `y` in the timeline: on a flag, the marker's (the
    /// start marker goes to it and a drag moves it; a double-click selects its section).
    /// False elsewhere, which the ruler handles as before.
    pub(crate) fn press_marker(
        &mut self,
        x: f32,
        y: f32,
        clicks: usize,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if !(0.0..FLAG_HEIGHT).contains(&y) {
            return false;
        }
        let Some(id) = hit(&self.marker_flags.0.borrow(), x) else {
            return false;
        };
        let Some(tick) = self
            .project
            .markers
            .iter()
            .find(|marker| marker.id == id)
            .map(|marker| marker.tick)
        else {
            return false;
        };
        if clicks >= 2 {
            self.drag = None;
            self.select_section(id, cx);
        } else {
            self.locate(tick as f64, cx);
            self.drag = Some(Drag::Marker {
                id,
                press_x: x,
                moved: false,
            });
        }
        cx.notify();
        true
    }

    /// Dragging a flag: the marker moves on the grid (Alt: off it), one undo step, and stays
    /// put over a tick another marker has.
    pub(crate) fn drag_marker(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(Drag::Marker { id, press_x, moved }) = self.drag else {
            return;
        };
        let Some(bounds) = self.timeline_bounds.0.get() else {
            return;
        };
        let x = f32::from(event.position.x - bounds.origin.x);
        if !moved && !drag_started(press_x, x) {
            return;
        }
        let tick = self.tick_at(x, event.modifiers.alt).round() as u64;
        let here = self
            .project
            .markers
            .iter()
            .any(|m| m.id == id && m.tick == tick);
        if here {
            return;
        }
        if let Some(after) = markers::move_to(&self.project.markers, id, tick) {
            let coalesce = if moved {
                Coalesce::WithPrevious
            } else {
                Coalesce::No
            };
            self.commit_markers(markers::MOVE, after, coalesce, cx);
            self.drag = Some(Drag::Marker {
                id,
                press_x,
                moved: true,
            });
        }
    }

    /// A right press on the ruler: a flag's menu, or the Time menu, which can add a marker at
    /// the snapped tick pressed. Returns the menu to open.
    pub(crate) fn ruler_menu(&mut self, x: f32, y: f32) -> crate::menu::MenuKind {
        if (0.0..FLAG_HEIGHT).contains(&y)
            && let Some(id) = hit(&self.marker_flags.0.borrow(), x)
        {
            return crate::menu::MenuKind::Marker(id);
        }
        self.marker_menu_tick = self.snap_tick(self.timeline.x_to_tick(x).max(0.0), false) as u64;
        crate::menu::MenuKind::Time
    }

    /// The Time menu's first item.
    pub(crate) fn add_marker_here_item(&self) -> MenuItem {
        MenuItem {
            swatch: None,
            label: tr("Add Marker Here").into(),
            hint: None,
            checked: false,
            separated: false,
            enabled: true,
            command: true,
            action: MenuAction::Marker(MarkerAction::AddAt(self.marker_menu_tick)),
        }
    }

    /// A flag's menu.
    pub(crate) fn marker_menu(&self, id: MarkerId) -> Vec<MenuItem> {
        let color = self
            .project
            .markers
            .iter()
            .find(|marker| marker.id == id)
            .and_then(|marker| marker.color);
        let item = |label: &'static str, separated: bool, action| MenuItem {
            swatch: None,
            label: label.into(),
            hint: None,
            checked: false,
            separated,
            enabled: true,
            command: true,
            action: MenuAction::Marker(action),
        };
        let mut items = vec![
            item(tr("Rename"), false, MarkerAction::Rename(id)),
            item(tr("Select Section"), false, MarkerAction::SelectSection(id)),
            item(tr("Loop Section"), false, MarkerAction::LoopSection(id)),
        ];
        items.extend((0..justice_core::TRACK_COLORS).map(|slot| MenuItem {
            swatch: None,
            // Named when drawn, from the theme's colour.
            label: tr("Colour").into(),
            hint: None,
            checked: color == Some(slot),
            separated: slot == 0,
            enabled: true,
            command: true,
            action: MenuAction::Marker(MarkerAction::Color(id, Some(slot))),
        }));
        items.push(MenuItem {
            swatch: None,
            checked: color.is_none(),
            ..item(tr("No colour"), false, MarkerAction::Color(id, None))
        });
        items.push(item(tr("Delete Marker"), true, MarkerAction::Delete(id)));
        items
    }
}

/// The help bar's text over a flag.
pub(crate) fn help_text() -> &'static str {
    tr(
        "Marker: a named place in the song [Drag] move it [Alt] off the grid [Double-click] select its section [Right-click] rename, colour or delete",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> MarkerId {
        MarkerId::new(n)
    }

    fn marker(n: u64, tick: u64, name: &str) -> Marker {
        Marker {
            id: id(n),
            tick,
            name: name.to_owned(),
            color: None,
        }
    }

    #[test]
    fn flags_are_cut_at_the_next_marker_but_keep_a_pole() {
        let flags = lay_out(&[(id(1), 0.0, 50.0), (id(2), 30.0, 50.0), (id(3), 31.0, 50.0)]);
        assert_eq!((flags[0].x0, flags[0].x1), (0.0, 30.0));
        // One pixel to the next: still a pole wide, over the next one's start.
        assert_eq!((flags[1].x0, flags[1].x1), (30.0, 34.0));
        assert_eq!((flags[2].x0, flags[2].x1), (31.0, 81.0));
        // Where they overlap, the later one (painted on top) is hit.
        assert_eq!(hit(&flags, 32.0), Some(id(3)));
        assert_eq!(hit(&flags, 30.5), Some(id(2)));
        assert_eq!(hit(&flags, 10.0), Some(id(1)));
        assert_eq!(hit(&flags, 90.0), None);
        assert_eq!(hit(&flags, -1.0), None);
    }

    #[test]
    fn a_scrolled_view_hits_flags_that_start_off_screen() {
        // The first marker is left of the view; its flag reaches in.
        let flags = lay_out(&[(id(1), -20.0, 60.0), (id(2), 100.0, 40.0)]);
        assert_eq!(hit(&flags, 5.0), Some(id(1)));
        assert_eq!(hit(&flags, 50.0), None);
    }

    #[test]
    fn a_drag_starts_past_a_few_pixels_and_stops_at_taken_ticks() {
        assert!(!drag_started(100.0, 102.0));
        assert!(drag_started(100.0, 104.0));
        assert!(drag_started(100.0, 96.0));
        let list = vec![marker(1, 0, "A"), marker(2, 960, "B")];
        assert_eq!(markers::move_to(&list, id(1), 960), None);
        let moved = markers::move_to(&list, id(1), 1_920).expect("free");
        assert_eq!(moved[1].id, id(1));
    }

    #[test]
    fn new_markers_are_numbered_past_the_highest() {
        assert_eq!(next_name(&[]), "Marker 1");
        let list = vec![
            marker(1, 0, "Marker 1"),
            marker(2, 10, "Drop"),
            marker(3, 20, "Marker 4"),
        ];
        assert_eq!(next_name(&list), "Marker 5");
    }

    #[test]
    fn adding_where_one_is_renames_that_one() {
        let list = vec![marker(1, 960, "Verse")];
        assert_eq!(plan_add(&list, 960, id(9)), Err(id(1)));
        let added = plan_add(&list, 0, id(9)).expect("added");
        assert_eq!(added.len(), 2);
        assert_eq!((added[0].id, added[0].name.as_str()), (id(9), "Marker 1"));
    }
}
