//! The GPUI application shell: window, workspace state, actions and the top and status bars.
//!
//! Layout (see `DESIGN.md`):
//!
//! ```text
//! ┌──────────────────────── top bar: transport ─────────────────────────┐
//! │ browser │ track headers │ arrangement timeline                      │
//! ├─────────┴───────────────┴───────────────────────────────────────────┤
//! │ dock: device chain | mixer                                          │
//! ├─────────────────────────────── status ──────────────────────────────┤
//! ```
//!
//! The view state here (selection, zoom, scroll, playhead) is not part of the project and is
//! not undoable. Project edits arrive with the command/undo model (ADR-0011).

use crate::{
    format,
    theme::{self, Theme},
    timeline::Timeline,
    widgets,
};
use gpui::{
    App, Application, Bounds, Context, Div, FocusHandle, Focusable, FontWeight, KeyBinding, Pixels,
    SharedString, Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};
use justice_core::{Project, TICKS_PER_QUARTER};
use std::{cell::Cell, rc::Rc, sync::Arc, time::Instant};

actions!(
    justice,
    [
        /// Start playback from the start marker, or stop.
        TogglePlayback,
        /// Resume playback from where it stopped.
        ContinuePlayback,
        /// Move the start marker to the beginning of the arrangement.
        ReturnToStart,
        /// Show or hide the browser.
        ToggleBrowser,
        /// Switch the dock between the device chain and the mixer.
        ToggleDockView,
        /// Show or hide the dock.
        ToggleDock,
        /// Zoom the arrangement in.
        ZoomIn,
        /// Zoom the arrangement out.
        ZoomOut,
        /// Fit the whole arrangement in view.
        ZoomToFit,
        /// Select the track above.
        SelectPreviousTrack,
        /// Select the track below.
        SelectNextTrack,
        /// Quit Justice.
        Quit,
    ]
);

const CONTEXT: &str = "Workspace";

/// Key bindings. Ableton conventions where they exist, FL Studio's where Ableton has none.
fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("space", TogglePlayback, Some(CONTEXT)),
        KeyBinding::new("shift-space", ContinuePlayback, Some(CONTEXT)),
        KeyBinding::new("home", ReturnToStart, Some(CONTEXT)),
        KeyBinding::new("ctrl-alt-b", ToggleBrowser, Some(CONTEXT)),
        KeyBinding::new("shift-tab", ToggleDockView, Some(CONTEXT)),
        KeyBinding::new("ctrl-alt-l", ToggleDock, Some(CONTEXT)),
        KeyBinding::new("ctrl-=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("ctrl-+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("ctrl--", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("ctrl-0", ZoomToFit, Some(CONTEXT)),
        KeyBinding::new("up", SelectPreviousTrack, Some(CONTEXT)),
        KeyBinding::new("down", SelectNextTrack, Some(CONTEXT)),
        KeyBinding::new("ctrl-q", Quit, None),
    ]
}

/// What the bottom dock shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockView {
    /// Ableton-style left-to-right device chain of the selected track.
    Devices,
    /// Channel strips for every track plus the master.
    Mixer,
}

/// UI-side transport. Until the live engine exists (M3) playback is silent and the playhead is
/// driven by the UI clock.
#[derive(Clone, Copy, Debug)]
pub struct Transport {
    playing: bool,
    started: Option<Instant>,
    origin_tick: f64,
    /// Where Space starts playback from (FL and Ableton both return here on stop).
    pub marker_tick: f64,
    stopped_tick: f64,
}

impl Transport {
    fn new() -> Self {
        Self {
            playing: false,
            started: None,
            origin_tick: 0.0,
            marker_tick: 0.0,
            stopped_tick: 0.0,
        }
    }

    /// Whether the playhead is moving.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Current playhead position in ticks.
    #[must_use]
    pub fn position(&self, ticks_per_second: f64) -> f64 {
        match (self.playing, self.started) {
            (true, Some(started)) => {
                self.origin_tick + started.elapsed().as_secs_f64() * ticks_per_second
            }
            _ => self.marker_tick,
        }
    }

    fn play_from(&mut self, tick: f64) {
        self.playing = true;
        self.started = Some(Instant::now());
        self.origin_tick = tick;
    }

    fn stop(&mut self, ticks_per_second: f64) {
        self.stopped_tick = self.position(ticks_per_second);
        self.playing = false;
        self.started = None;
    }

    fn locate(&mut self, tick: f64) {
        self.marker_tick = tick.max(0.0);
        if self.playing {
            self.play_from(self.marker_tick);
        }
    }
}

/// The root view of the Justice window.
pub struct Workspace {
    pub(crate) project: Arc<Project>,
    pub(crate) timeline: Timeline,
    pub(crate) transport: Transport,
    pub(crate) selected_track: Option<usize>,
    pub(crate) browser_open: bool,
    pub(crate) dock_open: bool,
    pub(crate) dock: DockView,
    /// Bounds of the timeline canvas from the last paint, used for hit-testing.
    pub(crate) timeline_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Last pointer x while middle-dragging the timeline.
    pub(crate) pan_anchor: Option<Pixels>,
    /// While true, the arrangement re-fits whenever the view width changes.
    pub(crate) auto_fit: bool,
    fit_width: Option<f32>,
    focus: FocusHandle,
}

impl Workspace {
    /// Creates the root view for a project.
    pub fn new(project: Project, cx: &mut Context<'_, Self>) -> Self {
        let selected_track = (!project.tracks.is_empty()).then_some(0);
        Self {
            project: Arc::new(project),
            timeline: Timeline::new(32.0, TICKS_PER_QUARTER),
            transport: Transport::new(),
            selected_track,
            browser_open: true,
            dock_open: true,
            dock: DockView::Devices,
            timeline_bounds: Rc::new(Cell::new(None)),
            pan_anchor: None,
            auto_fit: true,
            fit_width: None,
            focus: cx.focus_handle(),
        }
    }

    pub(crate) fn ticks_per_second(&self) -> f64 {
        self.project.tempo.bpm() / 60.0 * TICKS_PER_QUARTER as f64
    }

    pub(crate) fn ticks_per_beat(&self) -> u64 {
        self.project.ticks_per_beat()
    }

    pub(crate) fn ticks_per_bar(&self) -> u64 {
        self.project.ticks_per_bar()
    }

    /// Length shown when fitting: the arrangement plus one bar, at least four bars.
    pub(crate) fn content_ticks(&self) -> u64 {
        let bar = self.ticks_per_bar().max(1);
        (self.project.duration_ticks() + bar).max(bar * 4)
    }

    pub(crate) fn select_track(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index < self.project.tracks.len() {
            self.selected_track = Some(index);
            cx.notify();
        }
    }

    pub(crate) fn locate(&mut self, tick: f64, cx: &mut Context<'_, Self>) {
        self.transport.locate(tick);
        cx.notify();
    }

    fn zoom_to_fit(&mut self, width: f32) {
        let ticks = self.content_ticks() as f32;
        if width > 0.0 && ticks > 0.0 {
            let current = self.timeline.px_per_tick;
            let anchor = 0.0;
            self.timeline.scroll_tick = 0.0;
            self.timeline
                .zoom_at(width / ticks / current, anchor, TICKS_PER_QUARTER);
            self.timeline.scroll_tick = 0.0;
        }
    }

    fn timeline_width(&self) -> Option<f32> {
        self.timeline_bounds
            .get()
            .map(|bounds| f32::from(bounds.size.width))
    }

    fn toggle_playback(&mut self, _: &TogglePlayback, _: &mut Window, cx: &mut Context<'_, Self>) {
        let tps = self.ticks_per_second();
        if self.transport.is_playing() {
            self.transport.stop(tps);
        } else {
            self.transport.play_from(self.transport.marker_tick);
        }
        cx.notify();
    }

    fn continue_playback(
        &mut self,
        _: &ContinuePlayback,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.transport.is_playing() {
            self.transport.play_from(self.transport.stopped_tick);
            cx.notify();
        }
    }

    fn return_to_start(&mut self, _: &ReturnToStart, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.transport.locate(0.0);
        self.timeline.scroll_tick = 0.0;
        cx.notify();
    }

    fn toggle_browser(&mut self, _: &ToggleBrowser, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.browser_open = !self.browser_open;
        cx.notify();
    }

    fn toggle_dock_view(&mut self, _: &ToggleDockView, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.dock_open = true;
        self.dock = match self.dock {
            DockView::Devices => DockView::Mixer,
            DockView::Mixer => DockView::Devices,
        };
        cx.notify();
    }

    fn toggle_dock(&mut self, _: &ToggleDock, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.dock_open = !self.dock_open;
        cx.notify();
    }

    fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<'_, Self>) {
        let anchor = self.timeline_width().unwrap_or(0.0) / 2.0;
        self.auto_fit = false;
        self.timeline.zoom_at(1.5, anchor, TICKS_PER_QUARTER);
        cx.notify();
    }

    fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<'_, Self>) {
        let anchor = self.timeline_width().unwrap_or(0.0) / 2.0;
        self.auto_fit = false;
        self.timeline.zoom_at(1.0 / 1.5, anchor, TICKS_PER_QUARTER);
        cx.notify();
    }

    fn zoom_fit(&mut self, _: &ZoomToFit, _: &mut Window, cx: &mut Context<'_, Self>) {
        self.auto_fit = true;
        self.fit_width = None;
        cx.notify();
    }

    fn select_previous(
        &mut self,
        _: &SelectPreviousTrack,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let index = self
            .selected_track
            .map_or(0, |index| index.saturating_sub(1));
        self.select_track(index, cx);
    }

    fn select_next(&mut self, _: &SelectNextTrack, _: &mut Window, cx: &mut Context<'_, Self>) {
        let last = self.project.tracks.len().saturating_sub(1);
        let index = self.selected_track.map_or(0, |index| (index + 1).min(last));
        self.select_track(index, cx);
    }

    fn top_bar(&self, t: &Theme, position: f64, cx: &Context<'_, Self>) -> Div {
        let project = &self.project;
        let playing = self.transport.is_playing();
        let tick = position.max(0.0) as u64;
        let seconds = position.max(0.0) / self.ticks_per_second();

        let left = div()
            .flex()
            .items_center()
            .gap(theme::GAP)
            .w(theme::BROWSER_WIDTH)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.record)
                    .child("JUSTICE"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(t.text_muted)
                    .overflow_hidden()
                    .child(SharedString::from(project.name.clone())),
            );

        let transport = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                widgets::tool_button("stop", t, "■", t.text, false).on_click(cx.listener(
                    |this, _, window, cx| {
                        if this.transport.is_playing() {
                            this.toggle_playback(&TogglePlayback, window, cx);
                        } else {
                            this.return_to_start(&ReturnToStart, window, cx);
                        }
                    },
                )),
            )
            .child(
                widgets::tool_button("play", t, "▶", t.accent, playing).on_click(cx.listener(
                    |this, _, window, cx| this.toggle_playback(&TogglePlayback, window, cx),
                )),
            )
            .child(widgets::disabled_button(t, "●"))
            .child(widgets::disabled_button(t, "LOOP"));

        let readouts = div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(widgets::readout(
                t,
                "TEMPO",
                format!("{:.2}", project.tempo.bpm()),
            ))
            .child(widgets::readout(
                t,
                "SIG",
                format!(
                    "{}/{}",
                    project.time_signature.numerator(),
                    project.time_signature.denominator()
                ),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .w(px(96.0))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(theme::RADIUS)
                    .bg(t.canvas)
                    .border_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_family(theme::mono_font())
                            .text_color(if playing { t.text } else { t.text_muted })
                            .child(format::bar_beat_sixteenth(tick, project.time_signature)),
                    ),
            )
            .child(widgets::readout(t, "TIME", format::clock(seconds)));

        let right = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(theme::GAP)
            .w(theme::BROWSER_WIDTH)
            .child(
                div()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(2.0))
                    .border_1()
                    .border_color(t.border)
                    .text_xs()
                    .font_family(theme::mono_font())
                    .text_color(t.text_muted)
                    .child(format!(
                        "{} · no device",
                        format::sample_rate(project.sample_rate.get())
                    )),
            )
            .child(widgets::readout(t, "CPU", "--"));

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(theme::TOP_BAR_HEIGHT)
            .px(theme::PADDING)
            .bg(t.panel)
            .border_b_1()
            .border_color(t.border)
            .child(left)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.0))
                    .child(transport)
                    .child(readouts),
            )
            .child(right)
    }

    fn status_bar(&self, t: &Theme) -> Div {
        let grid = self
            .timeline
            .grid_step(self.ticks_per_beat(), self.ticks_per_bar(), 12.0);
        let state = if self.transport.is_playing() {
            "Playing (silent until M3)"
        } else {
            "Stopped"
        };

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(theme::GAP)
            .h(theme::STATUS_BAR_HEIGHT)
            .px(theme::PADDING)
            .bg(t.panel)
            .border_t_1()
            .border_color(t.border)
            .text_xs()
            .text_color(t.text_muted)
            .child(div().flex_none().child(state))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(t.text_disabled)
                    .child(
                        "Space play · Shift+Space continue · Ctrl+Scroll zoom · Ctrl+0 fit · \
                         Shift+Tab devices/mixer · Ctrl+Alt+B browser",
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(12.0))
                    .child(div().font_family(theme::mono_font()).child(format!(
                        "grid {}",
                        format::grid_step(grid, self.ticks_per_bar())
                    )))
                    .child(t.label()),
            )
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = theme::active(cx).clone();
        let t = &theme;

        // The canvas reports its size after it is painted. Until the user zooms or scrolls, keep
        // the whole arrangement in view, including when the tiling compositor resizes us.
        if self.auto_fit {
            match self.timeline_width() {
                Some(width) if self.fit_width != Some(width) => {
                    self.zoom_to_fit(width);
                    self.fit_width = Some(width);
                }
                Some(_) => {}
                None => window.request_animation_frame(),
            }
        }

        let position = self.transport.position(self.ticks_per_second());
        if self.transport.is_playing() {
            if let Some(width) = self.timeline_width() {
                self.timeline.follow(position, width);
            }
            window.request_animation_frame();
        }

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::toggle_playback))
            .on_action(cx.listener(Self::continue_playback))
            .on_action(cx.listener(Self::return_to_start))
            .on_action(cx.listener(Self::toggle_browser))
            .on_action(cx.listener(Self::toggle_dock_view))
            .on_action(cx.listener(Self::toggle_dock))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::zoom_fit))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .flex()
            .flex_col()
            .size_full()
            .bg(t.canvas)
            .text_color(t.text)
            .text_sm()
            .child(self.top_bar(t, position, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .when(self.browser_open, |row| row.child(self.browser(t, cx)))
                    .child(self.arrangement(t, position, cx)),
            )
            .when(self.dock_open, |column| column.child(self.dock(t, cx)))
            .child(self.status_bar(t))
    }
}

/// Opens the Justice window for the given project.
pub fn run(project: Project) {
    Application::new().run(move |cx: &mut App| {
        theme::init(cx);
        cx.bind_keys(key_bindings());
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    app_id: Some("justice".to_owned()),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| Workspace::new(project, cx)),
            )
            .expect("failed to open the Justice window");

        window
            .update(cx, |workspace, window, cx| {
                window.focus(&workspace.focus_handle(cx));
            })
            .ok();
        cx.activate(true);
    });
}
