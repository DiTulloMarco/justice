//! Panels and their frames: the docked browser, the bottom dock, and floating panels.
//!
//! Every panel can be docked in its slot or float over the workspace. The frame
//! (title, dock/float, close) is the same in both places; only the content differs.
//!
//! The device chain: instrument, then audio effects, left to right in signal
//! order. The mixer shows one strip per track with the master pinned on the right.

use crate::effects::DeviceKey;
use crate::help::Help as _;
use crate::{
    app::{Drag, Workspace},
    controls, format,
    icons::{self, Icon},
    meters::{self, MeterSlots},
    palette::Command,
    panels::{PanelId, Placement},
    region::{self, ProjectRef, Props, WorkspaceHandle},
    theme::{self, Theme},
    widgets,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, ScrollHandle, SharedString, Stateful, StyleRefinement, Window, canvas, div,
    prelude::*, px,
};
use justice_core::{Coalesce, Edit, Instrument, Param, Project, SynthParam, Track, TrackId};
use justice_i18n::{tr, tr_format, tr_plural};

impl Workspace {
    /// A panel's content, independent of where it is shown.
    ///
    /// Contents are cached regions: moving or resizing a floating panel lays out its content
    /// again, but nothing else in the window.
    fn panel_content(&self, id: PanelId, t: &Theme, cx: &Context<'_, Self>) -> AnyElement {
        let view = cx.entity_id();
        let style = || StyleRefinement::default().flex_1().size_full();
        let regions = self.regions();
        match id {
            PanelId::Browser => match self.left_tab {
                crate::channel::LeftTab::Browser => region::cached(&regions.browser, style()),
                // The spectrum moves every frame: painted over the cached channel.
                crate::channel::LeftTab::Channel => div()
                    .relative()
                    .flex()
                    .flex_1()
                    .size_full()
                    .min_h(px(0.0))
                    .child(region::cached(&regions.channel, style()))
                    .child(self.spectrum_overlay(t, &self.eq_curve))
                    .child(
                        meters::overlay(t, &self.channel_meter, &self.levels)
                            .absolute()
                            .inset_0(),
                    )
                    .into_any_element(),
            },
            // The sampler's playhead moves every frame: painted over the cached devices.
            PanelId::Devices => div()
                .relative()
                .flex()
                .flex_1()
                .size_full()
                .child(region::cached(&regions.devices, style()))
                .children(
                    self.sample_playhead()
                        .map(|span| playhead_overlay(t, &self.sample_wave, span)),
                )
                .when(self.eq_in_dock(), |panel| {
                    panel.child(self.spectrum_overlay(t, &self.eq_large))
                })
                .into_any_element(),
            // Meters change every frame: painted over the cached mixer, not inside it.
            PanelId::Sequencer => {
                let position = self.transport.position();
                let overlay = crate::step_grid::overlay(
                    t,
                    position,
                    self.step_clip()
                        .map(|(_, clip, _)| (clip.start_tick, clip.length_ticks)),
                    self.transport.is_playing(),
                    &self.sequencer,
                );
                let steps = div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .child(region::cached(&regions.sequencer, style()))
                    .child(overlay.absolute().inset_0());
                div()
                    .flex()
                    .flex_1()
                    .size_full()
                    .child(steps)
                    .children(self.side_view(id, t, cx))
                    .into_any_element()
            }
            PanelId::AudioClip => {
                let position = self.transport.position();
                let (clip, frames, fpt) = self.audio_editor_playhead();
                let overlay = crate::audio_editor::overlay(
                    t,
                    position,
                    clip,
                    frames,
                    fpt,
                    &self.audio_editor.bounds,
                    self.audio_editor_shown(frames.unwrap_or(1)),
                );
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .size_full()
                    .child(region::cached(&regions.audio_clip, style()))
                    .child(overlay.absolute().inset_0())
                    .into_any_element()
            }
            PanelId::PianoRoll => {
                let position = self.transport.position();
                let clip_start = self.piano_clip().map(|(_, clip)| clip.start_tick);
                let overlay = crate::piano_roll::overlay(
                    t,
                    self.piano.view,
                    position,
                    clip_start,
                    &self.piano.bounds,
                );
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .size_full()
                    // The tools and the grid, beside the editor (no overview strip: scroll,
                    // Shift+scroll, Ctrl+scroll or scroll over the ruler, and a middle-drag,
                    // move and zoom the view).
                    .child(self.piano_tools_row(t, &self.handle))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h_full()
                                    .on_mouse_down(
                                        MouseButton::Middle,
                                        self.handle.listener(
                                            |this, event: &MouseDownEvent, _, _| {
                                                this.piano_pan = Some(event.position);
                                            },
                                        ),
                                    )
                                    .on_mouse_up(
                                        MouseButton::Middle,
                                        self.handle.listener(
                                            |this, _: &gpui::MouseUpEvent, _, _| {
                                                this.piano_pan = None;
                                            },
                                        ),
                                    )
                                    .on_mouse_move(self.handle.listener(
                                        |this, event: &MouseMoveEvent, _, cx| {
                                            this.pan_piano(event, cx);
                                        },
                                    ))
                                    .child(region::cached(&regions.piano, style()))
                                    .child(overlay.absolute().inset_0())
                                    .when(self.piano_clip().is_some(), |roll| {
                                        roll.child(
                                            crate::tools::overlay(
                                                self.piano.tool,
                                                view,
                                                &self.piano.bounds,
                                                (
                                                    px(crate::piano_roll::RULER_HEIGHT),
                                                    px(crate::piano_roll::KEYS_WIDTH),
                                                    px(crate::piano_roll::VELOCITY_HEIGHT),
                                                ),
                                                self.piano_cut(),
                                                t,
                                            )
                                            .absolute()
                                            .inset_0(),
                                        )
                                    }),
                            )
                            .children(self.side_view(id, t, cx)),
                    )
                    .into_any_element()
            }
            PanelId::Mixer => div()
                .relative()
                .flex()
                .flex_1()
                .size_full()
                // Not cached itself: a cached view that draws again draws everything in it
                // again, and here each strip is cached.
                .child(regions.mixer.clone())
                .child(
                    meters::overlay(t, &self.meter_slots, &self.levels)
                        .absolute()
                        .inset_0(),
                )
                .into_any_element(),
        }
    }

    /// Dock/float and close buttons shared by every panel frame.
    fn panel_controls(&self, id: PanelId, t: &Theme, cx: &Context<'_, Self>) -> Div {
        let floating = self.panels.get(id).placement == Placement::Floating;
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .when(id.can_float(), |controls| {
                controls.child(
                    frame_button(
                        t,
                        SharedString::from(format!("place-{}", id.title())),
                        if floating { Icon::Dock } else { Icon::Float },
                        if floating {
                            tr("Dock")
                        } else {
                            tr("Float over the window")
                        },
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_command(Command::TogglePlacement(id), window, cx);
                    })),
                )
            })
            .child(
                frame_button(
                    t,
                    SharedString::from(format!("close-{}", id.title())),
                    Icon::Close,
                    tr("Close"),
                )
                .on_click(cx.listener(
                    move |this, event: &ClickEvent, window, cx| {
                        // Shift: the whole bottom dock at once.
                        if event.modifiers().shift
                            && !floating
                            && id.dock_slot() == crate::panels::DockSlot::Bottom
                        {
                            this.panels.close_bottom();
                            cx.notify();
                        } else {
                            this.run_command(Command::TogglePanel(id), window, cx);
                        }
                    },
                )),
            )
    }

    pub(crate) fn docked_browser(&self, t: &Theme, cx: &Context<'_, Self>) -> Div {
        div()
            .capture_any_mouse_down(
                self.pane_listener(crate::app::Pane::Panel(PanelId::Browser), cx),
            )
            .flex()
            .flex_col()
            .flex_none()
            .relative()
            .w(theme::BROWSER_WIDTH + theme::REGION_GAP)
            .bg(t.panel)
            // The gap to the regions around it (the arrangement brings the one between them).
            .border_t(theme::REGION_GAP)
            .border_b(theme::REGION_GAP)
            .border_l(theme::REGION_GAP)
            .border_color(t.canvas)
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(theme::STRIP_HEIGHT)
                    .pl(theme::PADDING)
                    .pr(px(4.0))
                    .child(self.left_tabs(t, cx))
                    .child(self.panel_controls(PanelId::Browser, t, cx)),
            )
            .child(self.panel_content(PanelId::Browser, t, cx))
            .child(region::corners(t))
    }

    /// The bottom dock: every open, docked bottom panel as a tab.
    pub(crate) fn bottom_dock(&self, t: &Theme, cx: &Context<'_, Self>) -> Option<Div> {
        let active = self.panels.bottom_tab()?;
        let tabs = self.panels.bottom_tabs();

        let tab_strip = div().flex().h_full().children(tabs.into_iter().map(|id| {
            let current = id == active;
            div()
                .id(SharedString::from(format!("tab-{}", id.title())))
                .help(tr_format!(
                    "{panel}: click to show it here",
                    panel = tr(id.title())
                ))
                .flex()
                .items_center()
                .h_full()
                .px(theme::PADDING)
                .text_size(crate::theme::FONT_TEXT)
                .text_color(if current { t.text } else { t.text_muted })
                .border_b_2()
                .border_color(if current { t.accent } else { t.panel })
                .cursor_pointer()
                .hover(|style| style.text_color(t.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panels.show(id);
                    cx.notify();
                }))
                .child(tr(id.title()))
        }));

        Some(
            div()
                .capture_any_mouse_down(self.pane_listener(crate::app::Pane::Panel(active), cx))
                .flex()
                .flex_col()
                .flex_none()
                .relative()
                .h(px(self.dock_height()) + theme::REGION_GAP)
                .bg(t.panel)
                // The gap above belongs to the regions there.
                .border_l(theme::REGION_GAP)
                .border_r(theme::REGION_GAP)
                .border_b(theme::REGION_GAP)
                .border_color(t.canvas)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(theme::STRIP_HEIGHT)
                        .pr(px(4.0))
                        .child(tab_strip)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(self.panel_tools(active, t))
                                .children(crate::editor_height::is_editor(active).then(|| {
                                    let filled = self.editor_filled;
                                    frame_button(
                                        t,
                                        "editor-fill".into(),
                                        if filled { Icon::Unfill } else { Icon::Fill },
                                        if filled {
                                            tr("Back to its height (Ctrl+Shift+F)")
                                        } else {
                                            tr("Fill: the editor over the whole arrangement \
                                                (Ctrl+Shift+F)")
                                        },
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.run_command(Command::FillEditor, window, cx);
                                        },
                                    ))
                                }))
                                .child(self.panel_controls(active, t, cx)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_hidden()
                        .child(self.panel_content(active, t, cx)),
                )
                .child(region::corners(t))
                // The gap above resizes the dock: a thin strip with the row-resize cursor.
                .map(|dock| {
                    dock.child(
                        div()
                            .id("dock-resize")
                            .absolute()
                            .top(-theme::REGION_GAP)
                            .left_0()
                            .right_0()
                            .h(theme::REGION_GAP + px(2.0))
                            .cursor(gpui::CursorStyle::ResizeRow)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    // Dragging a filled editor gives it that height.
                                    let start_height = this.dock_height();
                                    this.editor_filled = false;
                                    this.drag = Some(Drag::ResizeDock {
                                        start_y: event.position.y,
                                        start_height,
                                    });
                                }),
                            ),
                    )
                }),
        )
    }

    /// Floating panels, back to front, positioned inside the workspace area.
    pub(crate) fn floating_panels(&self, t: &Theme, cx: &Context<'_, Self>) -> Vec<Stateful<Div>> {
        self.panels
            .floating()
            .into_iter()
            .map(|id| self.floating_panel(id, t, cx))
            .collect()
    }

    /// Where a floating panel is: its own place, inside the window even when that is smaller
    /// than the one it was put in.
    fn float_bounds(&self, id: PanelId) -> gpui::Bounds<gpui::Pixels> {
        crate::panels::clamp_into(self.panels.get(id).float_bounds, self.floating_room)
    }

    /// A panel's header tools, docked or floating: the piano roll's Notes and Grid menus, and
    /// the track the panel shows (the edited clip's, in the piano roll and the sequencer).
    fn panel_tools(&self, id: PanelId, t: &Theme) -> Div {
        let track = match id {
            PanelId::PianoRoll => self.piano_clip().map(|(index, _)| index),
            PanelId::Sequencer => self.step_clip().map(|(index, _, _)| index),
            PanelId::AudioClip => self.audio_editor.target.and_then(|target| {
                self.project
                    .tracks
                    .iter()
                    .position(|track| track.id == target.track)
            }),
            _ => self.selected_track,
        }
        .and_then(|index| self.project.tracks.get(index));
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            // Buttons here must not start a floating panel's title-bar drag.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(track.map(|track| track_badge(t, track)))
            .when(
                id == PanelId::Devices && self.effects_owner() == Some(TrackId::MASTER),
                |tools| {
                    tools.child(
                        div()
                            .text_size(crate::theme::FONT_TEXT)
                            .text_color(t.text_muted)
                            .child(tr(
                                "Master: effects run before the master's volume and limiter",
                            )),
                    )
                },
            )
    }

    /// The piano roll's tools, Notes menu and grid, in a row at the editor's top-left, over
    /// its keyboard and ruler.
    fn piano_tools_row(&self, t: &Theme, ws: &crate::region::WorkspaceHandle) -> Div {
        let (beat, bar) = (self.ticks_per_beat(), self.ticks_per_bar());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(32.0))
            .px(px(8.0))
            .when(self.piano_clip().is_some(), |row| {
                row.child(crate::tools::picker(
                    t,
                    ws,
                    "piano-tools",
                    self.piano.tool,
                    Self::set_piano_tool,
                ))
                .child(notes_button(
                    t,
                    ws,
                    self.piano.selection.len(),
                    self.menu
                        .is_some_and(|menu| menu.kind == crate::menu::MenuKind::Notes),
                ))
                .child(self.piano_mode_buttons(t, ws))
            })
            .child(crate::arrangement::grid_button(
                t,
                ws,
                "piano-grid",
                crate::grid::label(self.piano_grid, &self.piano.view, beat, bar, 14.0),
                self.piano_grid,
                self.snap,
                crate::menu::MenuKind::PianoGrid,
                self.menu
                    .is_some_and(|menu| menu.kind == crate::menu::MenuKind::PianoGrid),
            ))
    }

    /// A middle-drag over the piano roll: the view follows the pointer, in time and pitch.
    fn pan_piano(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(from) = self.piano_pan else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Middle) {
            self.piano_pan = None;
            return;
        }
        let (dx, dy) = (
            f32::from(from.x - event.position.x),
            f32::from(from.y - event.position.y),
        );
        self.piano.view.scroll_by(dx);
        if let Some((_, g)) = self.piano_geometry() {
            self.piano.scroll_y = (self.piano.scroll_y + dy).clamp(0.0, g.max_scroll_y());
        }
        self.piano_pan = Some(event.position);
        cx.notify();
    }

    fn floating_panel(&self, id: PanelId, t: &Theme, cx: &Context<'_, Self>) -> Stateful<Div> {
        let bounds = self.float_bounds(id);
        let front = self.panels.floating().last() == Some(&id);

        div()
            .id(SharedString::from(format!("float-{}", id.title())))
            .occlude()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .flex()
            .flex_col()
            .rounded(theme::RADIUS_LARGE)
            .overflow_hidden()
            .bg(t.panel)
            .border_1()
            .border_color(if front { t.text_disabled } else { t.border })
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.35),
                offset: gpui::point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
            }])
            .capture_any_mouse_down(self.pane_listener(crate::app::Pane::Panel(id), cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.panels.raise(id);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("float-title-{}", id.title())))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(26.0))
                    .pl(theme::PADDING)
                    .pr(px(4.0))
                    .bg(t.control)
                    .border_b_1()
                    .border_color(t.border)
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.panels.raise(id);
                            this.drag = Some(Drag::MovePanel {
                                id,
                                start_mouse: event.position,
                                start_origin: this.float_bounds(id).origin,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(if id == PanelId::Browser {
                        self.left_tabs(t, cx)
                    } else {
                        div()
                            .text_size(crate::theme::FONT_TEXT)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if front { t.text } else { t.text_muted })
                            .child(tr(id.title()))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(self.panel_tools(id, t))
                            .child(self.panel_controls(id, t, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(self.panel_content(id, t, cx)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("float-grip-{}", id.title())))
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(14.0))
                    .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.panels.raise(id);
                            this.drag = Some(Drag::ResizePanel {
                                id,
                                start_mouse: event.position,
                                start_size: this.float_bounds(id).size,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .absolute()
                            .right(px(3.0))
                            .bottom(px(3.0))
                            .size(px(6.0))
                            .border_r_2()
                            .border_b_2()
                            .border_color(t.text_disabled),
                    ),
            )
    }
}

/// Mute and solo chips for a track, wired to undoable edits.
pub(crate) fn mute_solo(index: usize, track: &Track, t: &Theme, ws: &WorkspaceHandle) -> Div {
    let id = track.id;
    let (mute, solo) = (track.mute, track.solo);
    div()
        .flex()
        .gap(px(3.0))
        .child(
            widgets::chip(("mute", index), t, "M", mute, t.meter_warn)
                .help(tr(
                    "Mute: silences the track. With several tracks selected, all of them",
                ))
                .cursor_pointer()
                .on_click(ws.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.set_flag_on_selection(id, false, !mute, cx) {
                        this.commit(
                            Edit::SetTrackMute {
                                track: id,
                                before: mute,
                                after: !mute,
                            },
                            Coalesce::No,
                            cx,
                        );
                    }
                })),
        )
        .child(
            widgets::chip(("solo", index), t, "S", solo, t.accent)
                .help(tr(
                    "Solo: only soloed tracks are heard. With several tracks selected, all of them",
                ))
                .cursor_pointer()
                .on_click(ws.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.set_flag_on_selection(id, true, !solo, cx) {
                        this.commit(
                            Edit::SetTrackSolo {
                                track: id,
                                before: solo,
                                after: !solo,
                            },
                            Coalesce::No,
                            cx,
                        );
                    }
                })),
        )
}

/// Props of the mixer region.
#[derive(Clone)]
pub(crate) struct MixerProps {
    pub project: ProjectRef,
    pub selected: Option<usize>,
    pub master_selected: bool,
    /// Tracks Shift-selected along with `selected`.
    pub also_selected: std::sync::Arc<std::collections::BTreeSet<justice_core::TrackId>>,
    pub meters: MeterSlots,
    /// Scroll position of the track strips. Scrolling re-renders the region by itself.
    pub scroll: ScrollHandle,
    /// Room each strip had for its effect rows at the last layout.
    pub room: StripRoom,
    pub sends_scroll: crate::sends::SendsScroll,
    pub strips: Strips,
}

impl MixerProps {
    fn strip(&self, index: usize) -> StripProps {
        let track = self.project.tracks[index].id;
        StripProps {
            project: self.project.clone(),
            index,
            selected: self.selected == Some(index) || self.also_selected.contains(&track),
            meters: self.meters.clone(),
            room: self.room.clone(),
            sends_scroll: self.sends_scroll.clone(),
        }
    }

    fn master(&self) -> MasterProps {
        MasterProps {
            project: self.project.clone(),
            selected: self.master_selected,
            meters: self.meters.clone(),
            sends_scroll: self.sends_scroll.clone(),
            area: self.strips.area.clone(),
        }
    }

    /// Hands the strips in view their props. Before the frame, as for any region: a strip
    /// told while the mixer is being drawn would show it a frame late.
    pub(crate) fn sync_strips(&self, cx: &mut App) {
        let mut strips = self.strips.tracks.borrow_mut();
        let mut there = std::collections::HashSet::new();
        for (index, track) in self.project.tracks.iter().enumerate() {
            if let Some(strip) = strips.get(&track.id) {
                there.insert(track.id);
                region::update_region(strip, self.strip(index), cx);
            }
        }
        strips.retain(|id, _| there.contains(id));
        if let Some(master) = self.strips.master.borrow().as_ref() {
            region::update_region(master, self.master(), cx);
        }
    }
}

/// The strips in view, each a cached region of its own, so the pointer moving over one draws
/// only that one again. The mixer makes one as it comes into view and drops it after.
#[derive(Clone, Default)]
pub(crate) struct Strips {
    tracks: std::rc::Rc<std::cell::RefCell<StripRegions>>,
    master: std::rc::Rc<std::cell::RefCell<Option<gpui::Entity<region::Region<MasterProps>>>>>,
    area: EffectsArea,
}

type StripRegions = std::collections::HashMap<TrackId, gpui::Entity<region::Region<StripProps>>>;

impl PartialEq for StripProps {
    /// Whether the strip looks the same. An edit of another track changes the project but
    /// not this strip: a fader being dragged draws its own alone.
    fn eq(&self, other: &Self) -> bool {
        let same_place = self.index == other.index
            && self.selected == other.selected
            && self.meters == other.meters
            && self.room == other.room
            && self.sends_scroll == other.sends_scroll;
        same_place && (self.project == other.project || self.same_track(other))
    }
}

impl StripProps {
    /// Whether all that the strip shows of the project is the same: its track, whether
    /// others silence it, the returns its sends go to, the room effects get on every strip
    /// and which controls are bound to a MIDI controller.
    fn same_track(&self, other: &Self) -> bool {
        let (project, before) = (&*self.project, &*other.project);
        let (Some(track), Some(old)) = (
            project.tracks.get(self.index),
            before.tracks.get(other.index),
        ) else {
            return false;
        };
        let output = |project: &Project, track: &Track| {
            justice_core::groups::group_of(project, track).map(|group| group.name.clone())
        };
        std::sync::Arc::ptr_eq(track, old)
            && output(project, track) == output(before, old)
            && group_line(project, Some(track)) == group_line(before, Some(old))
            && crate::arrangement::silenced(project, track)
                == crate::arrangement::silenced(before, old)
            && effect_limits(project) == effect_limits(before)
            && project.midi_map == before.midi_map
            && crate::sends::returns(project)
                .map(|(letter, bus)| (letter, bus.id, &bus.name))
                .eq(crate::sends::returns(before).map(|(letter, bus)| (letter, bus.id, &bus.name)))
    }
}

/// Props of a track's strip in the mixer.
pub(crate) struct StripProps {
    project: ProjectRef,
    index: usize,
    selected: bool,
    meters: MeterSlots,
    room: StripRoom,
    sends_scroll: crate::sends::SendsScroll,
}

impl Props for StripProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let index = self.index;
        let Some(track) = self.project.tracks.get(index) else {
            return div().into_any_element();
        };
        channel_strip(
            t,
            ws,
            &self.project,
            index,
            track,
            self.selected,
            &self.meters,
            &self.room,
            &self.sends_scroll,
        )
        .on_click(ws.listener(move |this, event: &ClickEvent, _, cx| {
            if event.click_count() >= 2 {
                this.open_track_devices(index, cx);
            } else if event.modifiers().shift {
                this.toggle_track_selection(index, cx);
            } else {
                this.select_track(index, cx);
            }
        }))
        .into_any_element()
    }
}

/// By track, the height a strip's effect list had and how far its fader was over its
/// least height, at the last layout: together, the room effect rows can take. Shared with
/// the layout, the same cell for the life of the workspace.
#[derive(Clone, Default)]
pub(crate) struct StripRoom(
    pub std::rc::Rc<std::cell::RefCell<std::collections::HashMap<TrackId, (f32, f32)>>>,
);

impl StripRoom {
    fn room(&self, track: TrackId) -> Option<f32> {
        self.0
            .borrow()
            .get(&track)
            .map(|(list, fader)| list + fader.max(0.0))
    }
}

/// Height of a strip's effect row, and the gap after it.
const EFFECT_ROW: f32 = 16.0;
const EFFECT_GAP: f32 = 2.0;
/// Height of the "+N more" line, with its gap.
const MORE_LINE: f32 = 14.0;
/// The height a strip's fader keeps while its sends and effect rows can give way: the
/// effect list shows only where the fader is this long without it.
const FADER_LEAST: f32 = 200.0;
/// The least it shrinks to on a very short strip.
const FADER_SHORTEST: f32 = 64.0;
/// How much more readily the sends and effects shrink than the fader.
pub(crate) const GIVES_WAY: f32 = 1_000.0;

/// `part`, holding a strip's fader, takes the height that is left; it shrinks below
/// [`FADER_LEAST`] only once the sends and effects have given all they can. `line`: it holds
/// the effects' line too, so that what is measured does not change with the line.
fn fader_height(mut part: Div, line: bool) -> Div {
    let style = part.style();
    style.flex_grow = Some(1.0);
    style.flex_shrink = Some(1.0);
    let line = if line { EFFECT_ROW + EFFECT_GAP } else { 0.0 };
    part.flex_basis(px(FADER_LEAST))
        .min_h(px(FADER_SHORTEST + line))
}

/// `part`, holding a strip's effects, gives way before the fader.
fn gives_way(mut part: Div) -> Div {
    part.style().flex_shrink = Some(GIVES_WAY);
    part.min_h(px(0.0))
}

/// How many of `count` effects fit whole in `room` px (at most `cap`); `None` (not
/// measured yet) shows `cap`.
fn effect_rows(room: Option<f32>, count: usize, cap: usize) -> usize {
    let most = cap.min(count);
    let Some(room) = room else {
        return most;
    };
    (0..=most)
        .rev()
        .find(|&rows| {
            let list = if rows == 0 {
                0.0
            } else {
                rows as f32 * (EFFECT_ROW + EFFECT_GAP) - EFFECT_GAP
            };
            let more = if rows > 0 && rows < count {
                MORE_LINE
            } else {
                0.0
            };
            list + more <= room + 0.5
        })
        .unwrap_or(0)
}

/// Height kept for the effect rows on every strip: what the longest list of them, `most`
/// effects, needs. The same on all, so equal volumes line up.
fn effects_area(room: Option<f32>, most: usize, cap: usize) -> f32 {
    let rows = effect_rows(room, most, cap);
    if rows > 0 {
        let more = if rows < most { MORE_LINE } else { 0.0 };
        rows as f32 * (EFFECT_ROW + EFFECT_GAP) - EFFECT_GAP + more
    } else {
        0.0
    }
}

/// What the strips give their effects, the same on every strip: their rows with the "+"
/// under them, or, where the mixer is too short for that, one line over the fader that is
/// always there ([`effects_line`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct StripArea {
    /// The rows' height ([`effects_area`]).
    rows: f32,
    line: bool,
}

impl StripArea {
    fn new(room: Option<f32>, most: usize, cap: usize) -> Self {
        let add = if most > 0 { EFFECT_GAP } else { 0.0 } + EFFECT_ROW;
        let rows = effects_area(room.map(|room| room - add), most, cap);
        let line = room.is_some_and(|room| room + 0.5 < add) || (most > 0 && rows == 0.0);
        Self { rows, line }
    }

    /// The height of the rows and the "+"; the line is the fader's to make room for.
    fn height(self) -> f32 {
        let gap = if self.rows > 0.0 { EFFECT_GAP } else { 0.0 };
        if self.line {
            0.0
        } else {
            self.rows + gap + EFFECT_ROW
        }
    }
}

/// How many effect rows a strip shows at most, and the most effects a track or the master
/// has.
fn effect_limits(project: &Project) -> (usize, usize) {
    let cap = if crate::sends::returns(project).next().is_some() {
        STRIP_EFFECTS - 1
    } else {
        STRIP_EFFECTS
    };
    let most = project.tracks.iter().map(|track| track.effects.len()).max();
    (cap, most.unwrap_or(0).max(project.master.effects.len()))
}

impl PartialEq for MixerProps {
    fn eq(&self, other: &Self) -> bool {
        // The scroll handle is the workspace's, always the same one.
        self.project == other.project
            && self.selected == other.selected
            && self.master_selected == other.master_selected
            && self.also_selected == other.also_selected
            && self.meters == other.meters
            && self.room == other.room
            && self.sends_scroll == other.sends_scroll
    }
}

impl PartialEq for StripRoom {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Width of a channel strip, border included.
const STRIP_WIDTH: f32 = 96.0;
/// The master strip is wider: its loudness readout sits beside the fader.
const MASTER_WIDTH: f32 = 150.0;

/// Props of the master's strip.
#[derive(PartialEq)]
pub(crate) struct MasterProps {
    project: ProjectRef,
    selected: bool,
    meters: MeterSlots,
    sends_scroll: crate::sends::SendsScroll,
    area: EffectsArea,
}

/// The height the strips give their effects, which the master leaves too so that its fader
/// lines up; the mixer sets it as it is drawn.
#[derive(Clone, Default)]
pub(crate) struct EffectsArea(std::rc::Rc<std::cell::Cell<StripArea>>);

impl EffectsArea {
    fn get(&self) -> StripArea {
        self.0.get()
    }
}

impl PartialEq for EffectsArea {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Props for MasterProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        let master = &self.project.master;
        let limiter = master.limiter_enabled;
        let tracks = justice_core::arrange::first_return(&self.project.tracks);
        let effects = &master.effects;
        let (cap, _) = effect_limits(&self.project);
        let area = self.area.get();
        let rows = effect_rows(Some(area.rows), effects.len(), cap);
        let fill = strip_control(t, self.selected);
        strip_frame(t, self.selected)
                    .id("strip-master")
                    .cursor_pointer()
                    .on_click(ws.listener(|this, event: &ClickEvent, _, cx| {
                        this.select_master(cx);
                        if event.click_count() >= 2 {
                            this.panels.show(PanelId::Devices);
                        }
                    }))
                    .w(px(MASTER_WIDTH))
                    .child(colour_cap(t.text_muted).w(px(MASTER_WIDTH - 2.0 * CARD_GAP - 20.0)))
                    .child(strip_name(
                        t,
                        tr("Master"),
                        group_line(&self.project, None),
                        div()
                            .h(px(widgets::PAN_KNOB_SIZE))
                            .flex()
                            .items_center()
                            .child(tr("Out")),
                        None,
                    ))
                    // The room the strips give their sends and effects, so that its fader
                    // lines up with theirs.
                    .children(self.project.tracks.get(tracks).and_then(|track| {
                        crate::sends::strip_sends(t, ws, &self.project, track, &self.sends_scroll)
                            .map(|sends| sends.w(px(STRIP_WIDTH)))
                    }))
                    .child(
                        gives_way(div())
                            .flex()
                            .flex_col()
                            .gap(px(EFFECT_GAP))
                            .h(px(area.height()))
                            .w_full()
                            .overflow_hidden()
                            .when(rows > 0, |list| {
                                list.child(strip_effects(t, ws, TrackId::MASTER, effects, rows, fill))
                            })
                            .when(!area.line, |list| {
                                list.child(strip_add(t, ws, TrackId::MASTER, fill))
                            }),
                    )
                    // The loudness readout sits beside the fader, at its foot.
                    .child(
                        fader_height(div(), area.line)
                            .flex()
                            .flex_col()
                            .gap(px(EFFECT_GAP))
                            .w_full()
                            .when(area.line, |part| {
                                part.child(effects_line(t, ws, TrackId::MASTER, effects, fill))
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h(px(0.0))
                                    .w_full()
                                    .child(strip_fader(
                                        t,
                                        ws,
                                        &self.project,
                                        Param::MasterVolume,
                                        meters::slot(&self.meters, meters::MASTER),
                                    ))
                                    .child(meters::loudness_slot(&self.meters)),
                            ),
                    )
                    .child(
                        div().flex().gap(px(3.0)).child(
                            widgets::chip("limiter", t, "L", master.limiter_enabled, t.accent)
.hint(tr("Limiter: keeps the song's peaks under its ceiling, so that it never distorts"), None)
                                .cursor_pointer()
                                .on_click(ws.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let before = f64::from(u8::from(limiter));
                                    this.commit(
                                        Edit::SetParam {
                                            param: Param::MasterLimiter,
                                            before,
                                            after: 1.0 - before,
                                        },
                                        Coalesce::No,
                                        cx,
                                    );
                                })),
                        ),
                    )
                    .child(div().flex_none().h(px(OUTPUT_CHIP)))
        .into_any_element()
    }
}

impl Props for MixerProps {
    fn render(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        // Only the strips in view are built; spacers stand in for the rest, so a cached replay
        // of the region costs the same with 20 tracks or 2000. The width is known once the
        // strips have been laid out: until then build none, and render again next frame.
        // The returns come last in the project: they stay beside the master while the tracks
        // scroll, unless they would take too much of the window; then they scroll as well.
        let tracks = justice_core::arrange::first_return(&self.project.tracks);
        let returns = self.project.tracks.len() - tracks;
        let window_width = f32::from(window.viewport_size().width);
        let pinned = returns as f32 * STRIP_WIDTH <= window_width / 3.0;
        let count = if pinned {
            tracks
        } else {
            self.project.tracks.len()
        };
        // A strip's place in the row, and its track's among the project's.
        let order = justice_core::groups::mixer_order(&self.project.tracks);
        let view = self.scroll.bounds().size.width;
        let visible = if view > px(0.0) {
            let left = f32::from(-self.scroll.offset().x).max(0.0);
            let first = ((left / STRIP_WIDTH).floor() as usize).min(count);
            let last =
                (((left + f32::from(view)) / STRIP_WIDTH).ceil() as usize).clamp(first, count);
            first..last
        } else {
            window.request_animation_frame();
            0..0
        };
        let spacer = |strips: usize| div().flex_none().w(px(strips as f32 * STRIP_WIDTH));
        // Strips out of view are dropped, and their meters' places with them.
        let in_view: Vec<usize> = visible
            .clone()
            .chain(count..tracks + returns)
            .map(|place| order[place])
            .collect();
        let shown = |index: usize| in_view.contains(&index);
        self.meters.keep(shown);
        let mut kept = self.strips.tracks.borrow_mut();
        let ids: std::collections::HashSet<TrackId> = in_view
            .iter()
            .map(|&index| self.project.tracks[index].id)
            .collect();
        kept.retain(|id, _| ids.contains(id));
        let master = {
            let (cap, most) = effect_limits(&self.project);
            // From a strip in view: one scrolled away kept the room it had when it was last
            // laid out.
            let room = in_view
                .iter()
                .filter_map(|&index| self.project.tracks.get(index))
                .find_map(|track| self.room.room(track.id));
            let area = StripArea::new(room, most, cap);
            let changed = self.strips.area.0.replace(area) != area;
            let mut master = self.strips.master.borrow_mut();
            let is_new = master.is_none();
            let master = master.get_or_insert_with(|| region::new_region(self.master(), ws, cx));
            if changed && !is_new {
                // Told while drawing: it takes it on the next frame.
                master.update(cx, |_, cx| cx.notify());
                window.request_animation_frame();
            }
            master.clone()
        };
        let mut strip = |place: usize| {
            let index = order[place];
            let region = kept
                .entry(self.project.tracks[index].id)
                .or_insert_with(|| region::new_region(self.strip(index), ws, cx));
            region::cached(
                region,
                gpui::StyleRefinement::default()
                    .flex_none()
                    .w(px(STRIP_WIDTH))
                    .h_full(),
            )
        };
        let strips: Vec<AnyElement> = visible.clone().map(&mut strip).collect();
        let pinned_returns: Vec<AnyElement> = (count..tracks + returns).map(&mut strip).collect();
        // Track strips scroll; the master stays pinned on the right, as in Ableton and FL.
        div()
            .flex()
            .flex_1()
            .w_full()
            .h_full()
            .min_h(px(0.0))
            .child(
                div()
                    .id("mixer-strips")
                    .flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_x_scroll()
                    .on_scroll_wheel(ws.listener(|this, _, _, _| this.note_panel_scroll()))
                    .track_scroll(&self.scroll)
                    // Culling used last layout's width: if the strips area is now another
                    // width (the panel was resized), render again with the new one.
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                if bounds.size.width != view {
                                    window.request_animation_frame();
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(spacer(visible.start))
                    .children(strips)
                    .child(spacer(count - visible.end)),
            )
            .when(pinned && returns > 0, |row| {
                row.child(
                    div()
                        .id("mixer-returns")
                        .flex()
                        .flex_none()
                        .h_full()
                        .border_l_1()
                        .border_color(t.border)
                        .children(pinned_returns),
                )
            })
            .child(region::cached(
                &master,
                gpui::StyleRefinement::default()
                    .flex_none()
                    .w(px(MASTER_WIDTH))
                    .h_full(),
            ))
            .into_any_element()
    }
}

fn frame_button(t: &Theme, id: SharedString, icon: Icon, tip: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(|style| style.bg(t.elevated))
        .child(icons::icon(icon, 12.0, t.text_muted))
        .hint(tip, None)
}

fn track_badge(t: &Theme, track: &Track) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(crate::theme::FONT_TEXT)
        .text_color(t.text_muted)
        .child(
            div()
                .size(px(8.0))
                .rounded(px(2.0))
                .bg(t.track_color(track)),
        )
        .child(SharedString::from(track.name.clone()))
}

fn empty_hint(t: &Theme, text: &'static str) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .text_color(t.text_muted)
        .child(text)
}

fn signal_arrow(t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .h_full()
        .text_color(t.text_disabled)
        .child("›")
}

/// A small square button in a device's title bar.
fn title_button(
    t: &Theme,
    id: (&'static str, u64),
    icon: Icon,
    color: gpui::Rgba,
    tip: &'static str,
) -> Stateful<Div> {
    let hover = t.border;
    div()
        .id(gpui::ElementId::NamedInteger(id.0.into(), id.1))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(icon, 11.0, color))
        .hint(tip, None)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A number for a device's element ids: unique per track and device.
pub(crate) fn device_number(key: DeviceKey) -> u64 {
    key.0.get().wrapping_mul(1 << 20) ^ key.1.map_or(0, |id| id.get())
}

/// The power button of an effect: lit when on; a click switches it (one undo step).
fn power_button(t: &Theme, ws: &WorkspaceHandle, project: &Project, key: DeviceKey) -> AnyElement {
    let Some(effect) = key.1 else {
        // An instrument is always on.
        return div()
            .flex_none()
            .size(px(8.0))
            .mx(px(4.0))
            .rounded_full()
            .bg(t.accent)
            .into_any_element();
    };
    let param = Param::Effect(key.0, effect, justice_core::EffectParam::Enabled);
    let on = param.get(project).unwrap_or(1.0) >= 0.5;
    title_button(
        t,
        ("device-power", device_number(key)),
        Icon::Power,
        if on { t.accent } else { t.text_disabled },
        if on { tr("Turn off") } else { tr("Turn on") },
    )
    .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
        cx.stop_propagation();
        let on = param.get(&this.project).unwrap_or(1.0) >= 0.5;
        this.set_param(param, if on { 0.0 } else { 1.0 }, Coalesce::No, cx);
    }))
    .into_any_element()
}

/// The common frame of every device: a title bar (fold, power, name; an effect's move and
/// remove buttons), then the body.
#[allow(clippy::too_many_arguments)]
fn device_card(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    key: DeviceKey,
    title: impl Into<SharedString>,
    kind: &'static str,
    preset: Option<AnyElement>,
) -> Div {
    let title: SharedString = title.into();
    let number = device_number(key);
    let enabled = key.1.is_none_or(|effect| {
        Param::Effect(key.0, effect, justice_core::EffectParam::Enabled)
            .get(project)
            .unwrap_or(1.0)
            >= 0.5
    });
    // The header carries its track's colour, so a card says whose it is.
    let track_color = project
        .tracks
        .iter()
        .find(|track| track.id == key.0)
        .map_or(t.accent, |track| t.track_color(track));
    let hue = if key.1.is_some() {
        theme::Hue::Effect
    } else {
        theme::Hue::Instrument
    };
    let mut bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(px(22.0))
        .px(px(4.0))
        .bg(gpui::linear_gradient(
            90.0,
            gpui::linear_color_stop(widgets::mix_over(t.control, track_color, 0.28), 0.0),
            gpui::linear_color_stop(t.control, 0.6),
        ))
        .child(
            title_button(
                t,
                ("device-fold", number),
                Icon::ChevronDown,
                t.text_muted,
                tr("Fold"),
            )
            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_folded(key, cx);
            })),
        )
        .child(power_button(t, ws, project, key))
        .child(
            div()
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if enabled { t.text } else { t.text_muted })
                .child(title),
        )
        .children(preset)
        .child(div().flex_1().min_w(px(8.0)))
        // Effects say so; an instrument is plainly the first card.
        .when(key.1.is_some(), |bar| {
            bar.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(14.0))
                    .px(px(5.0))
                    .rounded(px(3.0))
                    .bg(widgets::mix_over(t.control, t.hue(hue), 0.3))
                    .text_size(crate::theme::FONT_SMALL)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.hue_ink(hue))
                    .child(kind),
            )
        });
    if let Some(effect) = key.1 {
        let track = key.0;
        bar = bar
            .child(
                title_button(
                    t,
                    ("effect-left", number),
                    Icon::ArrowLeft,
                    t.text_muted,
                    tr("Move earlier"),
                )
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.move_effect(track, effect, -1, cx);
                })),
            )
            .child(
                title_button(
                    t,
                    ("effect-right", number),
                    Icon::ArrowRight,
                    t.text_muted,
                    tr("Move later"),
                )
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.move_effect(track, effect, 1, cx);
                })),
            )
            .child(
                title_button(
                    t,
                    ("effect-remove", number),
                    Icon::Close,
                    t.text_muted,
                    tr("Remove"),
                )
                .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.remove_effect(track, effect, cx);
                })),
            );
    } else {
        let track = key.0;
        bar = bar.child(
            title_button(
                t,
                ("instrument-remove", number),
                Icon::Close,
                t.text_muted,
                tr(
                    "Remove instrument: the track keeps its clips and effects, and is silent until \
                 you load another",
                ),
            )
            .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.remove_instrument(track, cx);
            })),
        );
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h_full()
        .min_h(px(CARD_LEAST))
        .rounded(theme::RADIUS)
        .overflow_hidden()
        .bg(t.elevated)
        .when(!enabled, |card| card.opacity(0.6))
        .child(bar)
}

/// The least height of a device card: a title bar, and a knob under a section's name. Every
/// card is as tall as the dock.
const CARD_LEAST: f32 = 160.0;
/// Width of a folded device card.
const FOLDED_WIDTH: f32 = 26.0;
/// How much of its height its name may take.
const FOLDED_NAME: f32 = 108.0;

/// A folded device: a narrow strip with its name up it; a click unfolds it.
fn folded_card(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    key: DeviceKey,
    title: impl Into<SharedString>,
) -> AnyElement {
    let hover = t.control;
    div()
        .id(("device-folded", device_number(key)))
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .py(px(6.0))
        .w(px(FOLDED_WIDTH))
        .h_full()
        .min_h(px(CARD_LEAST))
        .rounded(theme::RADIUS)
        .bg(t.elevated)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(Icon::ChevronRight, 11.0, t.text_muted))
        .child(power_button(t, ws, project, key))
        .child(div().flex_1())
        .child(widgets::sideways(title.into(), FOLDED_NAME, t.text))
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            this.toggle_folded(key, cx);
        }))
        .into_any_element()
}

pub(crate) fn section(t: &Theme, label: &'static str, controls: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .px(px(6.0))
        .py(px(4.0))
        .border_r_1()
        .border_color(t.border)
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_muted)
                .child(label),
        )
        // In the middle of what a tall dock leaves under the name.
        .child(
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap(px(2.0))
                .children(controls),
        )
}

/// A small latched text chip ("Slice", "Hits").
fn text_chip(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
) -> gpui::Stateful<Div> {
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    div()
        .id(id)
        .flex_none()
        .h(px(18.0))
        .px(px(7.0))
        .flex()
        .items_center()
        .rounded(theme::RADIUS_SMALL)
        .text_size(crate::theme::FONT_SMALL)
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .bg(if active { t.accent } else { t.control })
        .text_color(if active { t.on_accent } else { t.text_muted })
        .when(!active, move |chip| {
            chip.hover(move |style| style.bg(hover))
        })
        .child(label)
}

/// The device's preset, as a dropdown: the preset its settings match, or "Custom" once a
/// knob has moved. While a new one is being named, its field.
fn preset_button(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: TrackId,
    open: bool,
    presets: &crate::user_presets::PresetSlot,
) -> AnyElement {
    if let Some((_, typed)) = presets.naming.as_ref().filter(|(id, _)| *id == track) {
        return div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .ml(px(8.0))
            .child(div().w(px(130.0)).child(crate::arrangement::rename_field(
                t,
                typed,
                &presets.field,
                crate::arrangement::RENAME_HEIGHT,
            )))
            .child(
                div()
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .child(tr("Name, then Enter")),
            )
            .into_any_element();
    }
    let settings = project
        .tracks
        .iter()
        .find(|candidate| candidate.id == track)
        .and_then(|track| match &track.instrument {
            Some(justice_core::Instrument::Subtractive(settings)) => Some(settings),
            _ => None,
        });
    let name = settings
        .and_then(|settings| presets.own.name_of(settings))
        .unwrap_or_else(|| tr("Custom").into());
    let hover = t.border;
    div()
        .id("preset-button")
        .help(tr(
            "Preset: a sound to load, or this one saved as your own [Click] choose",
        ))
        .flex()
        .items_center()
        .gap(px(5.0))
        .h(px(16.0))
        .ml(px(4.0))
        .px(px(6.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(if open {
            widgets::menu_open(t)
        } else {
            t.elevated
        })
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(crate::theme::FONT_SMALL)
        .text_color(t.text)
        .child(name)
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child("▼"),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(|this, event: &ClickEvent, window, cx| {
            this.toggle_menu(crate::menu::MenuKind::Presets, event, window, cx);
        }))
        .into_any_element()
}

fn subtractive_card(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: TrackId,
    presets_open: bool,
    presets: &crate::user_presets::PresetSlot,
) -> Div {
    let settings = project
        .tracks
        .iter()
        .find(|one| one.id == track)
        .and_then(|one| match &one.instrument {
            Some(Instrument::Subtractive(settings)) => Some(settings),
            _ => None,
        });
    let p = |param| Param::Synth(track, param);
    let knob = |param, label, format: fn(f64) -> String| {
        controls::knob(t, ws, project, p(param), label, format)
    };
    let pulse = settings
        .is_some_and(|settings| settings.oscillator.waveform == justice_core::Waveform::Square);

    device_card(
        t,
        ws,
        project,
        (track, None),
        tr("Subtractive"),
        tr("INSTRUMENT"),
        Some(preset_button(t, ws, project, track, presets_open, presets)),
    )
    .child(
        div()
            .flex()
            .flex_1()
            .child(section(
                t,
                tr("OSC"),
                vec![
                    controls::wave_picker(
                        t,
                        ws,
                        project,
                        p(SynthParam::Waveform),
                        settings.map_or(0.5, |settings| settings.oscillator.pulse_width),
                    ),
                    knob(SynthParam::Octave, tr("Octave"), |v| format!("{v:+.0}")),
                    knob(SynthParam::Detune, tr("Detune"), |v| format!("{v:+.0} ct")),
                    // Only the square wave has a pulse; its width can still be set before.
                    div()
                        .when(!pulse, |knob| knob.opacity(0.45))
                        .child(knob(SynthParam::PulseWidth, tr("PW"), |v| {
                            format!("{:.0}%", v * 100.0)
                        }))
                        .into_any_element(),
                ],
            ))
            .children(settings.map(|settings| {
                let wrap = || {
                    div()
                        .flex()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .py(px(4.0))
                        .border_r_1()
                        .border_color(t.border)
                };
                let envelope = |which, shape| {
                    wrap().child(crate::synth_graphs::envelope(
                        t, ws, project, track, which, shape,
                    ))
                };
                div()
                    .flex()
                    .child(wrap().child(crate::synth_graphs::filter(
                        t,
                        ws,
                        project,
                        track,
                        &settings.filter,
                    )))
                    .child(envelope(
                        crate::synth_graphs::Envelope::Amp,
                        &settings.amp_envelope,
                    ))
                    .child(envelope(
                        crate::synth_graphs::Envelope::Filter,
                        &settings.filter_envelope,
                    ))
            }))
            .child(
                section(
                    t,
                    tr("OUT"),
                    vec![
                        knob(SynthParam::Gain, tr("Gain"), |v| format::decibels(v as f32)),
                        knob(SynthParam::Voices, tr("Voices"), |v| format!("{v:.0}")),
                    ],
                )
                .border_r_0(),
            ),
    )
}

/// The sampler: the sample's waveform (drop another sample on it to change it) and its
/// knobs.
#[allow(clippy::too_many_arguments)]
fn sampler_card(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    index: usize,
    track: TrackId,
    sampler: &justice_core::SamplerSettings,
    waveforms: &crate::waveform::Waveforms,
    slot: &WaveSlot,
) -> Div {
    let p = |param| Param::Sampler(track, param);
    let knob = |param, label, format: fn(f64) -> String| {
        controls::knob(t, ws, project, p(param), label, format)
    };
    let name = std::path::Path::new(&sampler.sample)
        .file_name()
        .map_or_else(
            || sampler.sample.clone(),
            |n| n.to_string_lossy().into_owned(),
        );
    let peaks = waveforms.0.get(&sampler.sample).cloned().flatten();
    let (accent, canvas_bg) = (t.accent, t.canvas);
    let wave_colors = crate::waveform::WaveColors::on(t, t.accent);
    let missing = peaks.is_none();
    let (start, end) = (sampler.start, sampler.end);
    // Slice mode: the markers, drawn and grabbed on the waveform.
    let slicing = sampler.slice;
    let marks = std::sync::Arc::new(sampler.slices.clone());
    let painted_marks = marks.clone();
    let band = gpui::Rgba { a: 0.07, ..t.text };
    let shade = gpui::Rgba {
        a: 0.62,
        ..t.canvas
    };
    // Where the waveform was painted: a press there picks the nearer point and drags it.
    let wave_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>> =
        std::rc::Rc::default();
    let painted = wave_bounds.clone();
    let slot = slot.0.clone();
    let wave = div()
        .id("sampler-wave")
        .relative()
        .flex_1()
        .min_h(px(96.0))
        .w(px(300.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(canvas_bg)
        .border_1()
        .border_color(t.border)
        .overflow_hidden()
        .drag_over::<crate::drag::Dragged>(move |style, dragged, _, _| match dragged {
            crate::drag::Dragged::Sample(_) => style.border_color(accent),
            crate::drag::Dragged::Plugin(_)
            | crate::drag::Dragged::Hosted(_)
            | crate::drag::Dragged::Midi(_) => style,
        })
        .on_drop(
            ws.listener(move |this, dragged: &crate::drag::Dragged, _, cx| {
                if let crate::drag::Dragged::Sample(sample) = dragged {
                    this.set_sampler_sample(index, sample, cx);
                }
            }),
        )
        .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.border_color(accent))
        .on_drop(
            ws.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                if let Some(sample) = this.first_dropped_sample(paths.paths(), cx) {
                    this.set_sampler_sample(index, &sample, cx);
                }
            }),
        )
        .cursor(gpui::CursorStyle::ResizeLeftRight)
        .on_mouse_down(
            MouseButton::Left,
            ws.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                let Some(bounds) = wave_bounds.get() else {
                    return;
                };
                cx.stop_propagation();
                let width = bounds.size.width;
                let at = f32::from(event.position.x - bounds.left()) / f32::from(width).max(1.0);
                if slicing {
                    // Drag a marker; a double-click adds one, or removes the one there.
                    let grab = crate::slicing::GRAB_PX / f32::from(width).max(1.0);
                    if event.click_count >= 2 {
                        this.toggle_slice_marker(index, at, grab, cx);
                    } else if let Some(marker) = crate::slicing::marker_near(&marks, at, grab) {
                        this.drag = Some(crate::app::Drag::SliceMarker {
                            index,
                            marker,
                            left: bounds.left(),
                            width,
                            committed: false,
                        });
                        cx.notify();
                    }
                    return;
                }
                // A double-click gives the whole sample back.
                if event.click_count >= 2 {
                    this.set_param(
                        Param::Sampler(track, justice_core::SamplerParam::Start),
                        0.0,
                        justice_core::Coalesce::No,
                        cx,
                    );
                    this.set_param(
                        Param::Sampler(track, justice_core::SamplerParam::End),
                        1.0,
                        justice_core::Coalesce::WithPrevious,
                        cx,
                    );
                    return;
                }
                let param = if (at - start).abs() <= (at - end).abs() {
                    justice_core::SamplerParam::Start
                } else {
                    justice_core::SamplerParam::End
                };
                let param = Param::Sampler(track, param);
                let changed = this.set_param(
                    param,
                    f64::from(at.clamp(0.0, 1.0)),
                    justice_core::Coalesce::No,
                    cx,
                );
                this.drag = Some(crate::app::Drag::SampleEdge {
                    param,
                    left: bounds.left(),
                    width,
                    committed: changed,
                });
                cx.notify();
            }),
        )
        .child(
            gpui::canvas(
                move |bounds, window, _| {
                    painted.set(Some(bounds));
                    slot.set(Some((bounds, window.content_mask().bounds)));
                },
                move |bounds, (), window, _| {
                    let Some(peaks) = &peaks else {
                        return;
                    };
                    let frames_per_px = peaks.frames as f64 / f64::from(bounds.size.width).max(1.0);
                    crate::waveform::paint(window, bounds, peaks, 0.0, frames_per_px, wave_colors);
                    // What is left out, shaded; each point a line with a tab to grab.
                    let width = f32::from(bounds.size.width);
                    let x_at = |fraction: f32| bounds.left() + px(fraction * width);
                    let span = |from: gpui::Pixels, to: gpui::Pixels| {
                        gpui::Bounds::from_corners(
                            gpui::point(from, bounds.top()),
                            gpui::point(to, bounds.bottom()),
                        )
                    };
                    window.paint_quad(gpui::fill(span(bounds.left(), x_at(start)), shade));
                    window.paint_quad(gpui::fill(span(x_at(end), bounds.right()), shade));
                    if slicing {
                        // Every other slice banded; each marker a line with a tab.
                        for (slice, &marker) in painted_marks.iter().enumerate() {
                            let x = x_at(marker);
                            if slice % 2 == 1 {
                                let next = painted_marks.get(slice + 1).copied().unwrap_or(end);
                                window.paint_quad(gpui::fill(span(x, x_at(next)), band));
                            }
                            window.paint_quad(gpui::fill(
                                gpui::Bounds::new(
                                    gpui::point(x, bounds.top()),
                                    gpui::size(px(1.0), bounds.size.height),
                                ),
                                accent,
                            ));
                            window.paint_quad(
                                gpui::fill(
                                    gpui::Bounds::new(
                                        gpui::point(x, bounds.bottom() - px(7.0)),
                                        gpui::size(px(7.0), px(7.0)),
                                    ),
                                    accent,
                                )
                                .corner_radii(px(2.0)),
                            );
                        }
                        return;
                    }
                    for (fraction, top) in [(start, true), (end, false)] {
                        let x = x_at(fraction).min(bounds.right() - px(2.0));
                        window.paint_quad(gpui::fill(
                            gpui::Bounds::new(
                                gpui::point(x, bounds.top()),
                                gpui::size(px(2.0), bounds.size.height),
                            ),
                            accent,
                        ));
                        // The tab sits on the inner side: start's at the top, end's at the
                        // bottom.
                        let tab_x = if top { x } else { x - px(8.0) };
                        let tab_y = if top {
                            bounds.top()
                        } else {
                            bounds.bottom() - px(10.0)
                        };
                        window.paint_quad(
                            gpui::fill(
                                gpui::Bounds::new(
                                    gpui::point(tab_x, tab_y),
                                    gpui::size(px(10.0), px(10.0)),
                                ),
                                accent,
                            )
                            .corner_radii(px(2.0)),
                        );
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        // Each slice's key, where there is room for it.
        .when(slicing && !missing, |wave| {
            let marks = &sampler.slices;
            wave.children(marks.iter().enumerate().filter_map(|(slice, &marker)| {
                let next = marks.get(slice + 1).copied().unwrap_or(end);
                ((next - marker) * 300.0 >= 22.0).then(|| {
                    div()
                        .absolute()
                        .top(px(2.0))
                        .left(px(marker * 300.0 + 3.0))
                        .text_size(crate::theme::FONT_SMALL)
                        .text_color(t.text_muted)
                        .child(crate::slicing::slice_key(sampler.first_slice_key(), slice))
                })
            }))
        })
        .when(missing, |wave| {
            wave.flex()
                .items_center()
                .justify_center()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(if sampler.sample.is_empty() {
                    tr("Drop a sample here")
                } else {
                    tr("File not found: drop a sample here")
                })
        });
    device_card(
        t,
        ws,
        project,
        (track, None),
        tr("Sampler"),
        tr("INSTRUMENT"),
        None,
    )
    .child(
        div()
            .flex()
            .flex_1()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .border_r_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .w(px(300.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(crate::theme::FONT_SMALL)
                                    .text_color(t.text)
                                    .child(name),
                            )
                            .child(
                                text_chip(t, ("sampler-slice", index), tr("Slice"), slicing)
                                    .on_click(ws.listener(move |this, _, _, cx| {
                                        this.toggle_slicing(index, cx);
                                    })),
                            ),
                    )
                    .child(wave),
            )
            .child(section(
                t,
                tr("REGION"),
                vec![
                    knob(justice_core::SamplerParam::Start, tr("Start"), percent),
                    knob(justice_core::SamplerParam::End, "End", percent),
                ],
            ))
            .when(slicing, |card| {
                let by = sampler.slice_by;
                let pick = |label, value: justice_core::SliceBy| {
                    text_chip(t, ("slice-by", value as usize), label, by == value).on_click(
                        ws.listener(move |this, _, _, cx| this.set_slice_by(index, value, cx)),
                    )
                };
                let amount = match by {
                    justice_core::SliceBy::Transients => {
                        knob(justice_core::SamplerParam::Sensitivity, "Sens.", percent)
                    }
                    justice_core::SliceBy::Equal => {
                        knob(justice_core::SamplerParam::Slices, tr("Slices"), |v| {
                            format!("{}", v.round())
                        })
                    }
                };
                card.child(section(
                    t,
                    tr("SLICE"),
                    vec![
                        div()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(4.0))
                            .child(pick(tr("Hits"), justice_core::SliceBy::Transients))
                            .child(pick(tr("Equal"), justice_core::SliceBy::Equal))
                            .into_any_element(),
                        amount,
                        div()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .child(
                                text_chip(t, ("slices-to-clip", index), tr("Make clip"), false)
                                    .help(tr("Make clip: a clip that plays the slices in order"))
                                    .on_click(ws.listener(move |this, _, _, cx| {
                                        this.clip_from_slices(index, cx);
                                    })),
                            )
                            .into_any_element(),
                    ],
                ))
            })
            .child(section(
                t,
                tr("PLAY"),
                (!slicing)
                    .then(|| {
                        knob(justice_core::SamplerParam::Root, tr("Root"), |v| {
                            crate::computer_keys::pitch_name(v.round() as u8)
                        })
                    })
                    .into_iter()
                    .chain([
                        knob(justice_core::SamplerParam::Tune, tr("Tune"), |v| {
                            format!("{v:+.2} st")
                        }),
                        knob(justice_core::SamplerParam::Gain, tr("Gain"), |v| {
                            format::decibels(v as f32)
                        }),
                    ])
                    .collect(),
            ))
            .when(!slicing, |card| {
                let key = |v: f64| crate::computer_keys::pitch_name(v.round() as u8);
                card.child(section(
                    t,
                    tr("KEYS"),
                    vec![
                        knob(justice_core::SamplerParam::LowKey, tr("Low"), key),
                        knob(justice_core::SamplerParam::HighKey, tr("High"), key),
                    ],
                ))
            })
            .child(
                section(
                    t,
                    tr("ENVELOPE"),
                    vec![
                        knob(justice_core::SamplerParam::Attack, tr("Attack"), millis),
                        knob(justice_core::SamplerParam::Release, tr("Release"), millis),
                    ],
                )
                .border_r_0(),
            ),
    )
}

/// The drum machine: how many pads it has, and a button that opens the drum editor, where
/// its sounds are set beside their steps.
fn drums_card(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    index: usize,
    track: TrackId,
    drums: &justice_core::DrumSettings,
) -> Div {
    let hover = widgets::mix_over(t.control, t.text, 0.08);
    device_card(
        t,
        ws,
        project,
        (track, None),
        tr("Drums"),
        tr("INSTRUMENT"),
        None,
    )
    .child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .px(px(20.0))
            .text_size(crate::theme::FONT_TEXT)
            .text_color(t.text_muted)
            .child(tr_plural!("{n} pad", "{n} pads", drums.pads.len()))
            .child(
                div()
                    .id("edit-drums")
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(theme::RADIUS_SMALL)
                    .bg(t.control)
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .child(tr("Open Drum Editor"))
                    .help(tr(
                        "Drum Editor: the pads' sounds and the pattern's steps in one place (F8)",
                    ))
                    .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
                        this.edit_drum_track(index, cx);
                    })),
            ),
    )
}

fn millis(value: f64) -> String {
    format::millis(value as f32)
}

fn percent(value: f64) -> String {
    format!("{:.0}%", value * 100.0)
}

/// The end of the chain: a click lists the effects to add.
fn effects_slot(
    t: &Theme,
    ws: &WorkspaceHandle,
    master: bool,
    open: bool,
    bounds: crate::arrangement::BoundsCell,
) -> Stateful<Div> {
    let hover = t.control;
    let ink = if open { t.accent } else { t.text_muted };
    div()
        .id("add-effect")
        .relative()
        .help(if master {
            tr("Add effect: on the whole mix, before the master's volume and limiter")
        } else {
            tr("Add effect: at the end of this track's chain")
        })
        .child(crate::effect_picker::report_bounds(bounds))
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .w(px(64.0))
        .h_full()
        .min_h(px(CARD_LEAST))
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(if open { t.accent } else { t.border })
        .when(open, |slot| slot.bg(widgets::menu_open(t)))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(Icon::Plus, 16.0, ink))
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(ink)
                .child(tr("Effect")),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(|this, event: &ClickEvent, window, cx| {
            let from = crate::effect_picker::AddButton::Devices;
            this.toggle_effect_picker(from, event.position(), window, cx);
        }))
}

fn empty_slot(t: &Theme, title: &'static str, detail: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .w(px(200.0))
        .h_full()
        .min_h(px(CARD_LEAST))
        .px(px(12.0))
        .text_center()
        .rounded(theme::RADIUS)
        .border_1()
        .border_color(t.border)
        .text_color(t.text_muted)
        .child(div().text_sm().child(title))
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_disabled)
                .child(detail),
        )
}

/// A strip is a card on the dock: a rounded surface a shade above the panel, the selected
/// one tinted with the accent. The gap between cards is a border in the panel's colour, so a
/// strip keeps its width ([`STRIP_WIDTH`]) and the culling of strips out of view its sums.
fn strip_frame(t: &Theme, selected: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .w(px(STRIP_WIDTH))
        .h_full()
        .pb(px(6.0))
        .border(px(CARD_GAP))
        .border_color(t.panel)
        .rounded(theme::RADIUS_LARGE + px(CARD_GAP))
        .bg(if selected {
            widgets::mix_over(t.elevated, t.accent, SELECTED_TINT)
        } else {
            t.elevated
        })
}

/// What a strip's own controls stand on: as far from a selected card as from a plain one.
fn strip_control(t: &Theme, selected: bool) -> gpui::Rgba {
    if selected {
        widgets::mix_over(t.control, t.accent, SELECTED_TINT)
    } else {
        t.control
    }
}

/// How much of the accent a selected strip takes.
const SELECTED_TINT: f32 = 0.12;

/// Half the room between two strip cards.
const CARD_GAP: f32 = 3.0;

/// A strip card's colour cap: a short rounded bar inset from the card's edges.
fn colour_cap(color: gpui::Rgba) -> Div {
    div()
        .flex_none()
        .mt(px(4.0))
        .h(px(3.0))
        .w(px(STRIP_WIDTH - 2.0 * CARD_GAP - 20.0))
        .rounded(px(1.5))
        .bg(color)
}

/// The strip of `dragged` is moved among the others by its name.
fn strip_name(
    t: &Theme,
    name: impl Into<SharedString>,
    line: Option<SharedString>,
    pan: Div,
    dragged: Option<justice_core::TrackId>,
) -> Div {
    let (name, theme): (SharedString, _) = (name.into(), t.clone());
    let label = name.clone();
    div()
        .flex()
        .flex_col()
        .items_center()
        .w_full()
        .px(px(4.0))
        .child(
            div()
                .id("strip-name")
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .w_full()
                .text_center()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(name)
                .when_some(dragged, |field, track| {
                    field.on_drag(crate::drag::DraggedTrack(track), move |_, _, _, cx| {
                        crate::drag::track_ghost(&label, &theme, cx)
                    })
                }),
        )
        .children(line.map(|line| {
            div()
                .h(px(13.0))
                .text_size(crate::theme::FONT_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.accent)
                .child(line)
        }))
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(t.text_muted)
                .child(pan),
        )
}

pub(crate) fn strip_fader(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    param: Param,
    meter: impl IntoElement,
) -> Div {
    // The fader takes whatever height the strip has left, so it grows with the mixer.
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(FADER_SHORTEST))
        .items_center()
        .gap(px(4.0))
        // The level in dB over the fader, where the eye starts; it drags and types too.
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .font_family(theme::mono_font())
                .text_color(t.text)
                .child(controls::value_text(ws, project, param, |v| {
                    format::decibels(v as f32)
                })),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h(px(0.0))
                .child(controls::fader(t, ws, project, param))
                .child(meter),
        )
}

#[allow(clippy::too_many_arguments)]
fn channel_strip(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    index: usize,
    track: &Track,
    selected: bool,
    meters: &MeterSlots,
    room: &StripRoom,
    sends_scroll: &crate::sends::SendsScroll,
) -> gpui::Stateful<Div> {
    let (cap, most) = effect_limits(project);
    let count = track.effects.len();
    let area = StripArea::new(room.room(track.id), most, cap);
    let rows = effect_rows(Some(area.rows), count, cap);
    let is_return = track.kind == justice_core::TrackKind::Bus;
    let is_group = track.kind == justice_core::TrackKind::Group;
    // Measures, after layout, the room the effect rows had; renders again when that
    // fits another number of rows.
    let measure = |part: usize| {
        let room = room.clone();
        let id = track.id;
        canvas(
            move |bounds, window, _| {
                let height = f32::from(bounds.size.height);
                let mut cells = room.0.borrow_mut();
                let entry = cells.entry(id).or_insert((0.0, 0.0));
                if part == 0 {
                    entry.0 = height;
                } else {
                    entry.1 = height - FADER_LEAST;
                }
                let now = entry.0 + entry.1.max(0.0);
                drop(cells);
                if StripArea::new(Some(now), most, cap) != area {
                    window.request_animation_frame();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    };
    let drop_tint = widgets::menu_open(t);
    let fill = strip_control(t, selected);
    // The buttons shared with the track headers take their fill from the theme.
    let on_card = Theme {
        control: fill,
        ..t.clone()
    };
    strip_frame(t, selected)
        // A group's card has a touch of its colour.
        .when(is_group && !selected, |strip| {
            strip.bg(widgets::mix_over(t.elevated, t.track_color(track), 0.08))
        })
        .id(("strip", index))
        .cursor_pointer()
        .drag_over::<crate::drag::DraggedTrack>(move |style, _, _, _| style.bg(drop_tint))
        .on_drop(
            ws.listener(move |this, dragged: &crate::drag::DraggedTrack, _, cx| {
                this.drop_track(dragged.0, Some(index), cx);
            }),
        )
        .child(colour_cap({
            // Out of the mix (muted, or silenced by another track's solo): the colour fades.
            let color = t.track_color(track);
            if crate::arrangement::silenced(project, track) {
                widgets::mix_over(t.panel, color, 0.35)
            } else {
                color
            }
        }))
        .child(strip_name(
            t,
            // A return shows the letter its send knobs carry.
            match crate::sends::letter(project, track.id) {
                Some(letter) => SharedString::from(format!("{letter} · {}", track.name)),
                None => SharedString::from(track.name.clone()),
            },
            group_line(project, Some(track)),
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                // As wide as the value on the other side: the knob is in the middle.
                .child(div().w(px(26.0)))
                .child(controls::pan_knob(
                    t,
                    ws,
                    project,
                    Param::TrackPan(track.id),
                ))
                .child(div().w(px(26.0)).child(controls::value_text(
                    ws,
                    project,
                    Param::TrackPan(track.id),
                    |v| format::pan(v as f32),
                ))),
            Some(track.id),
        ))
        // Sends are a mixer job: their one-line row stays. The effect list gives way
        // first when the mixer is short (clipped), so the fader keeps its travel and the
        // M/S buttons stay on the strip.
        .children(crate::sends::strip_sends(
            t,
            ws,
            project,
            track,
            sends_scroll,
        ))
        // Only whole rows: as many as the measured room fits (none on a short strip).
        .child(
            gives_way(div())
                .relative()
                .flex()
                .flex_col()
                .gap(px(EFFECT_GAP))
                .h(px(area.height()))
                .overflow_hidden()
                .w_full()
                .child(measure(0))
                .when(rows > 0, |extras| {
                    extras.child(strip_effects(t, ws, track.id, &track.effects, rows, fill))
                })
                .when(!area.line, |extras| {
                    extras.child(strip_add(t, ws, track.id, fill))
                }),
        )
        .child(
            fader_height(div(), area.line)
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(EFFECT_GAP))
                .w_full()
                .when(area.line, |part| {
                    part.child(effects_line(t, ws, track.id, &track.effects, fill))
                })
                .child(strip_fader(
                    t,
                    ws,
                    project,
                    Param::TrackVolume(track.id),
                    meters::slot(meters, index),
                ))
                .child(measure(1)),
        )
        // M S ●: a track that records has its arm button here too.
        .child(
            mute_solo(index, track, &on_card, ws).when(!is_return && !is_group, |row| {
                row.child(crate::monitoring::arm_chip(
                    ("strip-arm", index),
                    track,
                    &on_card,
                    ws,
                ))
            }),
        )
        // A return always plays into the master: it keeps the chip's room only.
        .child(if is_return {
            div().flex_none().h(px(OUTPUT_CHIP)).into_any_element()
        } else {
            output_chip(t, ws, project, track, fill).into_any_element()
        })
}

/// Effects shown on a strip, at most this many; the rest are counted.
const STRIP_EFFECTS: usize = 3;

/// The "+" under a strip's effects: lists the effects to add to `owner`.
fn strip_add(t: &Theme, ws: &WorkspaceHandle, owner: TrackId, fill: gpui::Rgba) -> Stateful<Div> {
    let hover = widgets::mix_over(fill, t.text, 0.08);
    div()
        .id(("strip-add", owner.get()))
        .flex()
        .flex_none()
        .items_center()
        .h(px(EFFECT_ROW))
        .mx(px(6.0))
        .px(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(fill)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(crate::icons::icon(Icon::Plus, 9.0, t.text_muted))
        .hint(tr("Add an effect here"), None)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            match this.project.tracks.iter().position(|t| t.id == owner) {
                Some(index) => this.select_track(index, cx),
                None => this.select_master(cx),
            }
            let from = crate::effect_picker::AddButton::Strip(owner);
            this.toggle_effect_picker(from, event.position(), window, cx);
        }))
}

/// Height of the chip that says where a strip plays.
const OUTPUT_CHIP: f32 = 18.0;

/// "→ Drums ▾" at a strip's foot: where it plays; a click chooses another group or the master.
fn output_chip(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    track: &Track,
    fill: gpui::Rgba,
) -> Stateful<Div> {
    let name = justice_core::groups::group_of(project, track).map_or_else(
        || tr("Master").into(),
        |group| SharedString::from(group.name.clone()),
    );
    let kind = crate::menu::MenuKind::Output(track.id);
    let hover = widgets::mix_over(fill, t.text, 0.08);
    div()
        .id(("strip-output", track.id.get()))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(3.0))
        .h(px(OUTPUT_CHIP))
        .max_w(px(STRIP_WIDTH - 2.0 * CARD_GAP - 8.0))
        .px(px(8.0))
        .rounded_full()
        .bg(fill)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_size(crate::theme::FONT_SMALL)
        .text_color(t.text)
        .child(
            div()
                .min_w(px(0.0))
                .truncate()
                .child(SharedString::from(format!("→ {name}"))),
        )
        .child(crate::icons::icon(Icon::ChevronDown, 9.0, t.text_muted))
        .hint(
            tr("Output: the group this track plays through, or the master"),
            None,
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, event: &ClickEvent, window, cx| {
            cx.stop_propagation();
            this.toggle_menu(kind, event, window, cx);
        }))
}

/// What is under a strip's name in a song with groups, so that every strip has the line and
/// the faders line up: a group's says how many tracks it has. None in a song without.
fn group_line(project: &Project, track: Option<&Track>) -> Option<SharedString> {
    let is_group = |track: &Track| track.kind == justice_core::TrackKind::Group;
    if !project.tracks.iter().any(|track| is_group(track)) {
        return None;
    }
    Some(match track.filter(|track| is_group(track)) {
        Some(group) => {
            let count = project
                .tracks
                .iter()
                .filter(|track| track.output == Some(group.id))
                .count();
            tr_format!("GROUP · {count}", count = count).into()
        }
        None => SharedString::default(),
    })
}

/// The one line for effects on a short strip: the effect's name, a click on which switches it
/// on or off, or how many there are, and the "+".
fn effects_line(
    t: &Theme,
    ws: &WorkspaceHandle,
    owner: TrackId,
    effects: &[justice_core::Effect],
    fill: gpui::Rgba,
) -> Div {
    let what = match effects {
        [effect] => effect_row(t, ws, owner, effect, fill).into_any_element(),
        _ => div()
            .id(("strip-effects", owner.get()))
            .flex()
            .items_center()
            .h(px(EFFECT_ROW))
            .px(px(4.0))
            .rounded(theme::RADIUS_SMALL)
            .bg(fill)
            .text_size(crate::theme::FONT_SMALL)
            .text_color(t.text)
            .when(!effects.is_empty(), |line| {
                let count = effects.len();
                line.child(widgets::line(tr_plural!(
                    "{n} effect",
                    "{n} effects",
                    count
                )))
                .help(tr_plural!(
                    "{n} effect on this track: the Devices panel shows it",
                    "{n} effects on this track: the Devices panel shows them",
                    count
                ))
            })
            .into_any_element(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .w_full()
        .px(px(6.0))
        .child(div().flex_1().min_w(px(0.0)).child(what))
        .child(strip_add(t, ws, owner, fill).mx(px(0.0)))
}

/// One effect on a strip: its name, and a dot lit while it is on; a click switches it.
fn effect_row(
    t: &Theme,
    ws: &WorkspaceHandle,
    owner: TrackId,
    effect: &justice_core::Effect,
    fill: gpui::Rgba,
) -> Stateful<Div> {
    let hover = widgets::mix_over(fill, t.text, 0.08);
    let param = Param::Effect(owner, effect.id, justice_core::EffectParam::Enabled);
    let on = effect.enabled;
    div()
        .id(("strip-effect", device_number((owner, Some(effect.id)))))
        .flex()
        .items_center()
        .gap(px(4.0))
        .h(px(16.0))
        .px(px(4.0))
        .rounded(theme::RADIUS_SMALL)
        .bg(fill)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(div().flex_none().size(px(6.0)).rounded_full().bg(if on {
            t.accent
        } else {
            t.text_disabled
        }))
        .child(
            div()
                .text_size(crate::theme::FONT_SMALL)
                .text_color(if on { t.text } else { t.text_muted })
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(SharedString::from(crate::names::effect_name(&effect.kind))),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(ws.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.set_param(param, if on { 0.0 } else { 1.0 }, Coalesce::No, cx);
        }))
}

/// The effects on `owner`'s strip, in order: a click on one switches it on or off.
fn strip_effects(
    t: &Theme,
    ws: &WorkspaceHandle,
    owner: TrackId,
    effects: &[justice_core::Effect],
    shown: usize,
    fill: gpui::Rgba,
) -> Div {
    let rows = effects
        .iter()
        .take(shown)
        .map(|effect| effect_row(t, ws, owner, effect, fill));
    let more = effects.len().saturating_sub(shown);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(2.0))
        .w_full()
        .px(px(6.0))
        .children(rows)
        .when(more > 0, |list| {
            list.child(
                div()
                    .text_size(crate::theme::FONT_SMALL)
                    .text_color(t.text_muted)
                    .text_center()
                    .child(tr_format!("+{more} more", more = more)),
            )
        })
}

/// The device just added: its card is scrolled into view and outlined for a moment.
#[derive(Clone, Default)]
pub(crate) struct NewDevice {
    pub id: Option<justice_core::EffectId>,
    /// The device strip's scrolling, and whether the card is still to be brought into view.
    scroll: gpui::ScrollHandle,
    pending: std::rc::Rc<std::cell::Cell<bool>>,
}

impl PartialEq for NewDevice {
    fn eq(&self, other: &Self) -> bool {
        // The rest is the workspace's, always the same.
        self.id == other.id
    }
}

/// How long a new device's card stays outlined.
const NEW_DEVICE: std::time::Duration = std::time::Duration::from_millis(1_600);

impl Workspace {
    /// Shows where the effect just added is in the device strip.
    pub(crate) fn show_new_device(
        &mut self,
        id: justice_core::EffectId,
        cx: &mut Context<'_, Self>,
    ) {
        self.new_device.id = Some(id);
        self.new_device.pending.set(true);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NEW_DEVICE).await;
            this.update(cx, |this, cx| {
                if this.new_device.id == Some(id) {
                    this.new_device.id = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/// `card` with the outline of a new device; laid out, it scrolls the strip to itself once.
fn new_card(t: &Theme, new: &NewDevice, card: AnyElement) -> AnyElement {
    let (scroll, pending) = (new.scroll.clone(), new.pending.clone());
    div()
        .relative()
        .flex_none()
        .h_full()
        .child(card)
        .child(
            canvas(
                move |bounds, window, _| {
                    let view = scroll.bounds();
                    if !pending.get() || view.size.width <= px(0.0) {
                        return;
                    }
                    pending.set(false);
                    let mut offset = scroll.offset();
                    let margin = px(8.0);
                    if bounds.right() + margin > view.right() {
                        offset.x -= bounds.right() + margin - view.right();
                    }
                    // A card wider than the strip shows its start.
                    let left = bounds.left() + offset.x - scroll.offset().x;
                    if left < view.left() + margin {
                        offset.x += view.left() + margin - left;
                    }
                    if offset != scroll.offset() {
                        scroll.set_offset(offset);
                        window.request_animation_frame();
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(theme::RADIUS)
                .border_2()
                .border_color(t.accent),
        )
        .into_any_element()
}

/// Props of the device chain region: the selected track's devices.
#[derive(Clone, PartialEq)]
pub(crate) struct DevicesProps {
    pub project: ProjectRef,
    pub selected: Option<usize>,
    /// The master is selected: its effects show.
    pub master: bool,
    pub waveforms: crate::waveform::Waveforms,
    pub folded: crate::effects::Folded,
    /// Cards of the selected track's plugins.
    pub plugins: std::sync::Arc<std::collections::HashMap<DeviceKey, crate::hosted::PluginView>>,
    /// The menu open, so the button that opened it is lit.
    pub open_menu: Option<crate::menu::MenuKind>,
    /// The "Add effect" list is open.
    pub adding: bool,
    pub new: NewDevice,
    /// Where its button is painted.
    pub add_button: crate::arrangement::BoundsCell,
    pub sample_wave: WaveSlot,
    pub presets: crate::user_presets::PresetSlot,
    pub eq: crate::eq::EqSlot,
}

/// Where the sampler's waveform was painted, and the part of it in view: for
/// [`playhead_overlay`]. Always equal as props: the same cell for the workspace's life.
#[derive(Clone, Default)]
pub(crate) struct WaveSlot(std::rc::Rc<std::cell::Cell<Option<(Area, Area)>>>);

type Area = gpui::Bounds<gpui::Pixels>;

impl PartialEq for WaveSlot {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

/// What the sounding note has played of the sample, `from` to `at` (fractions of it),
/// darker, with a line where it is.
fn playhead_overlay(t: &Theme, slot: &WaveSlot, (from, at): (f32, f32)) -> impl IntoElement {
    let slot = slot.0.clone();
    let (played, line) = (gpui::Rgba { a: 0.5, ..t.canvas }, t.text);
    gpui::canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let Some((wave, view)) = slot.get() else {
                return;
            };
            window.with_content_mask(Some(gpui::ContentMask { bounds: view }), |window| {
                let x_at = |fraction: f32| wave.left() + wave.size.width * fraction;
                window.paint_quad(gpui::fill(
                    gpui::Bounds::from_corners(
                        gpui::point(x_at(from), wave.top()),
                        gpui::point(x_at(at), wave.bottom()),
                    ),
                    played,
                ));
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(
                        gpui::point(x_at(at), wave.top()),
                        gpui::size(px(1.0), wave.size.height),
                    ),
                    line,
                ));
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Workspace {
    /// While the selected track's sampler sounds and its card is open: where the part of
    /// the sample its newest note plays starts (the slice, when slicing), and where it is.
    pub(crate) fn sample_playhead(&self) -> Option<(f32, f32)> {
        if !self.panels.is_visible(PanelId::Devices) {
            return None;
        }
        let index = self.selected_track?;
        let track = self.project.tracks.get(index)?;
        let Some(Instrument::Sampler(sampler)) = &track.instrument else {
            return None;
        };
        if self.folded_devices.contains(&(track.id, None)) {
            return None;
        }
        let at = self
            .transport
            .audio()?
            .engine
            .meters()
            .sample_playhead(index)?;
        Some((played_from(sampler, at), at))
    }
}

/// Where the part of the sample being played at `at` starts.
fn played_from(sampler: &justice_core::SamplerSettings, at: f32) -> f32 {
    let from = if sampler.slice {
        sampler
            .slices
            .iter()
            .copied()
            .take_while(|marker| *marker <= at)
            .last()
            .unwrap_or(at)
    } else {
        sampler.start
    };
    from.min(at)
}

impl Props for DevicesProps {
    fn render(&self, t: &Theme, ws: &WorkspaceHandle, _: &mut Window, _: &mut App) -> AnyElement {
        div()
            .id("devices-scroll")
            .flex()
            .size_full()
            .overflow_x_scroll()
            .on_scroll_wheel(ws.listener(|this, _, _, _| this.note_panel_scroll()))
            .track_scroll(&self.new.scroll)
            .child(device_chain(
                t,
                ws,
                &self.project,
                self.selected,
                self.master,
                &self.waveforms,
                &self.folded,
                &self.plugins,
                self.open_menu,
                self.adding,
                &self.add_button,
                &self.new,
                &self.sample_wave,
                &self.presets,
                &self.eq,
            ))
            .into_any_element()
    }
}

/// The first card of a track's chain: its instrument, or what it plays without one.
#[allow(clippy::too_many_arguments)]
fn instrument_card(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    index: usize,
    track: &Track,
    waveforms: &crate::waveform::Waveforms,
    folded: &crate::effects::Folded,
    plugins: &std::collections::HashMap<DeviceKey, crate::hosted::PluginView>,
    open_menu: Option<crate::menu::MenuKind>,
    sample_wave: &WaveSlot,
    presets: &crate::user_presets::PresetSlot,
) -> AnyElement {
    let instrument_key = (track.id, None);
    let instrument_title: SharedString = match &track.instrument {
        Some(Instrument::Subtractive(_)) => tr("Subtractive").into(),
        Some(Instrument::Drums(_)) => tr("Drums").into(),
        Some(Instrument::Sampler(_)) => tr("Sampler").into(),
        Some(Instrument::Piano(_)) => tr("Piano").into(),
        Some(Instrument::Plugin(device)) => device.name.clone().into(),
        None => "".into(),
    };
    if track.instrument.is_some() && folded.contains(&instrument_key) {
        folded_card(t, ws, project, instrument_key, instrument_title)
    } else {
        match &track.instrument {
            Some(Instrument::Subtractive(_)) => subtractive_card(
                t,
                ws,
                project,
                track.id,
                open_menu == Some(crate::menu::MenuKind::Presets),
                presets,
            ),
            Some(Instrument::Drums(drums)) => drums_card(t, ws, project, index, track.id, drums),
            Some(Instrument::Sampler(sampler)) => sampler_card(
                t,
                ws,
                project,
                index,
                track.id,
                sampler,
                waveforms,
                sample_wave,
            ),
            Some(Instrument::Piano(_)) => device_card(
                t,
                ws,
                project,
                instrument_key,
                tr("Piano"),
                tr("INSTRUMENT"),
                None,
            )
            .child(crate::effects::piano_body(t, ws, project, track.id)),
            Some(Instrument::Plugin(device)) => device_card(
                t,
                ws,
                project,
                instrument_key,
                instrument_title.clone(),
                device.format.label(),
                None,
            )
            .child(crate::hosted::plugin_body(
                t,
                ws,
                project,
                instrument_key,
                device,
                plugins.get(&instrument_key),
            )),
            None if track.kind == justice_core::TrackKind::Audio => {
                empty_slot(t, tr("Audio track"), tr("Plays its audio clips"))
            }
            None if track.kind == justice_core::TrackKind::Group => empty_slot(
                t,
                tr("Group"),
                tr("Plays its tracks together, through these effects"),
            ),
            None if track.kind == justice_core::TrackKind::Bus => empty_slot(
                t,
                tr("Return track"),
                tr("Plays what tracks send it, through these effects"),
            ),
            None => empty_slot(
                t,
                tr("No instrument"),
                tr("Instruments come from the browser"),
            ),
        }
        .into_any_element()
    }
}

/// The master's limiter, last in its chain: it stays there, with its ceiling to set.
fn limiter_card(t: &Theme, ws: &WorkspaceHandle, project: &Project) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h_full()
        .min_h(px(CARD_LEAST))
        .rounded(theme::RADIUS)
        .overflow_hidden()
        .bg(t.elevated)
        .when(!project.master.limiter_enabled, |card| card.opacity(0.6))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(22.0))
                .px(px(8.0))
                .bg(t.control)
                .text_size(crate::theme::FONT_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_muted)
                .child(tr("Limiter (fixed)")),
        )
        .child(
            div().flex().flex_1().child(
                section(
                    t,
                    tr("OUT"),
                    vec![controls::knob(
                        t,
                        ws,
                        project,
                        Param::MasterCeiling,
                        tr("Ceiling"),
                        |v| format::decibels(v as f32),
                    )],
                )
                .border_r_0(),
            ),
        )
}

#[allow(clippy::too_many_arguments)]
fn device_chain(
    t: &Theme,
    ws: &WorkspaceHandle,
    project: &Project,
    selected: Option<usize>,
    master: bool,
    waveforms: &crate::waveform::Waveforms,
    folded: &crate::effects::Folded,
    plugins: &std::collections::HashMap<DeviceKey, crate::hosted::PluginView>,
    open_menu: Option<crate::menu::MenuKind>,
    adding: bool,
    add_button: &crate::arrangement::BoundsCell,
    new: &NewDevice,
    sample_wave: &WaveSlot,
    presets: &crate::user_presets::PresetSlot,
    eq_slot: &crate::eq::EqSlot,
) -> Stateful<Div> {
    let track = selected.and_then(|index| Some((index, project.tracks.get(index)?)));
    let (owner, effects) = match track {
        Some((_, track)) => (track.id, &track.effects),
        None if master => (TrackId::MASTER, &project.master.effects),
        None => {
            return div()
                .id("device-chain")
                .size_full()
                .child(empty_hint(t, tr("Select a track to see its devices.")));
        }
    };
    let instrument = track.map(|(index, track)| {
        instrument_card(
            t,
            ws,
            project,
            index,
            track,
            waveforms,
            folded,
            plugins,
            open_menu,
            sample_wave,
            presets,
        )
    });
    // An arrow between two cards, none before the first.
    let mut started = instrument.is_some();

    let mut chain = div()
        .id("device-chain")
        .flex()
        .items_start()
        .gap(px(6.0))
        .p(px(8.0))
        .h_full()
        .children(instrument);
    for effect in effects {
        let key = (owner, Some(effect.id));
        let name = SharedString::from(crate::names::effect_name(&effect.kind));
        let card = if folded.contains(&key) {
            folded_card(t, ws, project, key, name)
        } else if let justice_core::EffectKind::Plugin(device) = &effect.kind {
            device_card(t, ws, project, key, name, device.format.label(), None)
                .child(crate::hosted::plugin_body(
                    t,
                    ws,
                    project,
                    key,
                    device,
                    plugins.get(&key),
                ))
                .into_any_element()
        } else if let justice_core::EffectKind::Eq(eq) = &effect.kind {
            device_card(t, ws, project, key, name, tr("EFFECT"), None)
                .child(crate::eq::editor(
                    t, ws, project, owner, effect, eq, eq_slot, true,
                ))
                .into_any_element()
        } else {
            device_card(t, ws, project, key, name, tr("EFFECT"), None)
                .child(crate::effects::effect_body(
                    t, ws, project, owner, effect, false,
                ))
                .into_any_element()
        };
        let card = if new.id == Some(effect.id) {
            new_card(t, new, card)
        } else {
            card
        };
        chain = chain
            .when(started, |chain| chain.child(signal_arrow(t)))
            .child(card);
        started = true;
    }
    // Effects dragged from the browser land at the end of this chain.
    chain
        .when(started, |chain| chain.child(signal_arrow(t)))
        .child(effects_slot(
            t,
            ws,
            track.is_none(),
            adding,
            add_button.clone(),
        ))
        .children(track.and_then(|(_, track)| crate::sends::sends_card(t, ws, project, track)))
        .when(track.is_none(), |chain| {
            chain
                .child(signal_arrow(t))
                .child(limiter_card(t, ws, project))
        })
        .drag_over::<crate::drag::Dragged>(|style, _, _, _| style)
        .on_drop(ws.listener(
            move |this, dragged: &crate::drag::Dragged, _, cx| match dragged {
                crate::drag::Dragged::Plugin(kind) => match kind.effect() {
                    Some(effect) => this.add_effect_to(owner, effect, cx),
                    None => match selected {
                        Some(index) => this.load_plugin_on(*kind, index, cx),
                        None => this.add_plugin_track_last(*kind, cx),
                    },
                },
                crate::drag::Dragged::Hosted(info) => this.load_hosted(info, selected, cx),
                crate::drag::Dragged::Sample(_) | crate::drag::Dragged::Midi(_) => {}
            },
        ))
}

/// The piano roll's Notes menu button; it says how many notes are selected.
fn notes_button(
    t: &Theme,
    ws: &WorkspaceHandle,
    selected: usize,
    open: bool,
) -> gpui::Stateful<Div> {
    let hover = t.control;
    div()
        .id("piano-notes")
        .flex()
        .items_center()
        .gap(px(4.0))
        .h(px(20.0))
        .px(px(5.0))
        .rounded(theme::RADIUS_SMALL)
        .cursor_pointer()
        .when(open, |button| button.bg(widgets::menu_open(t)))
        .when(!open, |button| button.hover(move |style| style.bg(hover)))
        .text_size(crate::theme::FONT_TEXT)
        .text_color(if open { t.accent } else { t.text_muted })
        .child(crate::icons::icon(
            crate::icons::Icon::Wrench,
            14.0,
            if open { t.accent } else { t.text },
        ))
        // How many notes the commands act on, when not all of them.
        .when(selected > 0, |button| button.child(selected.to_string()))
        .hint(tr("Edit the notes: quantize, legato, roll…"), None)
        .on_click(
            ws.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                this.toggle_menu(crate::menu::MenuKind::Notes, event, window, cx);
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::{StripArea, effect_rows, effects_area, played_from};

    #[test]
    fn every_strip_keeps_the_same_room_for_effects() {
        for room in [
            None,
            Some(0.0),
            Some(13.0),
            Some(20.0),
            Some(33.0),
            Some(60.0),
        ] {
            for most in 0..6 {
                let area = effects_area(room, most, 3);
                assert!(
                    room.is_none_or(|room| area <= room + 0.5),
                    "{room:?} {most}"
                );
                // The strip with the most effects shows what it did alone.
                assert_eq!(
                    effect_rows(Some(area), most, 3),
                    effect_rows(room, most, 3),
                    "{room:?} {most}"
                );
            }
        }
    }

    #[test]
    fn only_the_slice_playing_is_dark() {
        let mut sampler = justice_core::SamplerSettings::new("x.wav");
        sampler.start = 0.1;
        sampler.slices = vec![0.1, 0.4, 0.7];
        assert_eq!(played_from(&sampler, 0.5), 0.1);
        sampler.slice = true;
        assert_eq!(played_from(&sampler, 0.5), 0.4);
        assert_eq!(played_from(&sampler, 0.4), 0.4);
        assert_eq!(played_from(&sampler, 0.9), 0.7);
    }

    #[test]
    fn a_strip_shows_only_effect_rows_that_fit_whole() {
        // Not measured yet: as many as allowed.
        assert_eq!(effect_rows(None, 3, 2), 2);
        // A few pixels: none, not a sliver of one.
        assert_eq!(effect_rows(Some(4.0), 3, 2), 0);
        // One row and its "+2 more" line need 16 + 14.
        assert_eq!(effect_rows(Some(29.0), 3, 2), 0);
        assert_eq!(effect_rows(Some(30.0), 3, 2), 1);
        // Every effect shown needs no "+N more" line.
        assert_eq!(effect_rows(Some(34.0), 2, 3), 2);
        assert_eq!(effect_rows(Some(500.0), 5, 3), 3);
        assert_eq!(effect_rows(Some(500.0), 0, 3), 0);
    }

    #[test]
    fn every_strip_shows_its_effects_and_the_plus_whatever_its_height() {
        // Not measured yet, or tall: the rows with the "+" under them.
        assert!(!StripArea::new(None, 2, 3).line);
        let tall = StripArea::new(Some(52.0), 2, 3);
        assert_eq!((tall.rows, tall.line, tall.height()), (34.0, false, 52.0));
        // Less room: fewer rows, so that the "+" still fits.
        let less = StripArea::new(Some(51.0), 2, 3);
        assert_eq!((less.rows, less.line), (30.0, false));
        // None for a row and the "+": the one line, which the fader makes room for.
        let short = StripArea::new(Some(20.0), 2, 3);
        assert_eq!((short.rows, short.line, short.height()), (0.0, true, 0.0));
        // No effects anywhere: the "+" alone, or the line.
        assert!(!StripArea::new(Some(16.0), 0, 3).line);
        assert!(StripArea::new(Some(0.0), 0, 3).line);
    }

    #[test]
    fn a_strip_is_drawn_again_only_for_what_it_shows() {
        use super::*;
        use justice_core::{SampleRate, Tempo, TrackKind};
        let mut project = Project::new(
            "Mix",
            SampleRate::new(48_000).expect("rate"),
            Tempo::new(120.0).expect("tempo"),
        );
        for (id, kind) in [
            (1, TrackKind::Audio),
            (2, TrackKind::Audio),
            (3, TrackKind::Bus),
        ] {
            let track = Track::new(TrackId::new(id), format!("T{id}"), kind);
            project.tracks.push(std::sync::Arc::new(track));
        }
        let shared = (MeterSlots::default(), StripRoom::default());
        let strip = |project: &Project, revision| StripProps {
            project: ProjectRef {
                project: std::sync::Arc::new(project.clone()),
                revision,
            },
            index: 0,
            selected: false,
            meters: shared.0.clone(),
            room: shared.1.clone(),
            sends_scroll: crate::sends::SendsScroll::default(),
        };
        let before = strip(&project, 1);
        let edited = |index: usize, change: &dyn Fn(&mut Track)| {
            let mut project = project.clone();
            change(std::sync::Arc::make_mut(&mut project.tracks[index]));
            strip(&project, 2)
        };
        assert!(before == edited(1, &|track| track.volume_db = -6.0));
        assert!(before != edited(0, &|track| track.volume_db = -6.0));
        assert!(before != edited(1, &|track| track.solo = true), "silenced");
        assert!(before != edited(2, &|track| track.name = "Hall".into()));
    }
}
