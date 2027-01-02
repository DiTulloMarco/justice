//! The place beside an editor for a small panel that tries one change out on its notes
//! (Roll, Fill Steps): a column at the editor's right, so the notes stay in sight and in
//! reach. One panel is open at a time. ×, Done and Enter keep the change; Esc undoes it.

use crate::help::Help as _;
use crate::{
    app::Workspace,
    fill_panel::FillPanel,
    icons::{self, Icon},
    panels::PanelId,
    roll::RollPanel,
    text_input::TextTarget,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, Context, ElementId, MouseButton, SharedString, Stateful, div, prelude::*, px,
};
use justice_i18n::tr;

/// The room a panel's body has.
pub(crate) const BODY_WIDTH: f32 = 200.0;
const PAD: f32 = 12.0;
/// Around the card.
const MARGIN: f32 = 8.0;
/// The card: its body, the room at its sides and its border.
const WIDTH: f32 = BODY_WIDTH + 2.0 * PAD + 2.0;

/// The panel open beside an editor.
#[derive(Clone)]
pub(crate) enum SidePanel {
    Roll(RollPanel),
    FillSteps(FillPanel),
    Quantize(crate::quantize_panel::QuantizePanel),
    Strum(crate::strum_panel::StrumPanel),
}

impl SidePanel {
    /// The editor it stands in.
    fn editor(&self) -> PanelId {
        match self {
            Self::Roll(_) | Self::Quantize(_) | Self::Strum(_) => PanelId::PianoRoll,
            Self::FillSteps(_) => PanelId::Sequencer,
        }
    }
}

impl Workspace {
    /// Opens `panel` beside its editor, which comes to the front; one already open closes,
    /// keeping its change.
    pub(crate) fn open_side(&mut self, panel: SidePanel, cx: &mut Context<'_, Self>) {
        self.close_side(true, cx);
        self.panels.show(panel.editor());
        self.side = Some(panel);
        cx.notify();
    }

    /// ×, Done and Enter keep the change; Esc does not. Going back inside the panel's own
    /// undo step leaves no step behind.
    pub(crate) fn close_side(&mut self, keep: bool, cx: &mut Context<'_, Self>) {
        if !keep {
            self.reset_side(cx);
        }
        if self.side.take().is_some() {
            self.finish_side_typing();
        }
        cx.notify();
    }

    /// Reset: the notes as they were when the panel opened, the panel staying open.
    pub(crate) fn reset_side(&mut self, cx: &mut Context<'_, Self>) {
        self.end_stale_side();
        match &self.side {
            Some(SidePanel::Roll(_)) => self.reset_roll(cx),
            Some(SidePanel::FillSteps(_)) => self.reset_fill(cx),
            Some(SidePanel::Quantize(_)) => self.reset_quantize(cx),
            Some(SidePanel::Strum(_)) => self.reset_strum(cx),
            None => {}
        }
    }

    /// Closes the panel, keeping its change, once its editor is out of sight or its notes
    /// were changed by anything else (an undo, a note drawn): it would put them back to how
    /// they were when it opened.
    pub(crate) fn end_stale_side(&mut self) {
        let Some(side) = &self.side else {
            return;
        };
        let stale = !self.panels.is_visible(side.editor())
            || match side {
                SidePanel::Roll(panel) => self.roll_is_stale(panel),
                SidePanel::FillSteps(panel) => self.fill_is_stale(panel),
                SidePanel::Quantize(panel) => self.quantize_is_stale(panel),
                SidePanel::Strum(panel) => self.strum_is_stale(panel),
            };
        if stale {
            self.side = None;
            self.finish_side_typing();
        }
    }

    /// Drops what is being typed into a panel that closes or comes to other notes.
    pub(crate) fn finish_side_typing(&mut self) {
        if self
            .text_edit
            .as_ref()
            .is_some_and(|edit| matches!(edit.target, TextTarget::FillValue(_)))
        {
            self.text_edit = None;
        }
    }

    /// The panel open in `editor`, as the column to put at its right.
    pub(crate) fn side_view(
        &self,
        editor: PanelId,
        t: &Theme,
        cx: &Context<'_, Self>,
    ) -> Option<AnyElement> {
        let side = self.side.as_ref().filter(|side| side.editor() == editor)?;
        let ((title, detail), body) = match side {
            SidePanel::Roll(panel) => (self.roll_title(panel), self.roll_body(panel, t, cx)),
            SidePanel::FillSteps(panel) => (self.fill_title(panel), self.fill_body(panel, t, cx)),
            SidePanel::Quantize(panel) => {
                (self.quantize_title(panel), self.quantize_body(panel, t, cx))
            }
            SidePanel::Strum(panel) => (self.strum_title(panel), self.strum_body(panel, t, cx)),
        };
        // The second line is in the colour of the track the notes are on.
        let track = match editor {
            PanelId::Sequencer => self.step_clip().map(|(index, _, _)| index),
            _ => self.piano_clip().map(|(index, _)| index),
        };
        let detail_color = track
            .and_then(|index| self.project.tracks.get(index))
            .map_or(t.text, |track| t.track_color(track));
        let card =
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(px(8.0))
                .p(px(PAD))
                .bg(t.elevated)
                .border_1()
                .border_color(t.border)
                .rounded(theme::RADIUS_LARGE)
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(4.0))
                                .text_size(theme::FONT_TEXT)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .child(title)
                                .children(detail.map(|text| {
                                    div().truncate().text_color(detail_color).child(text)
                                })),
                        )
                        .child(
                            div()
                                .id("side-close")
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(20.0))
                                .rounded(theme::RADIUS_SMALL)
                                .cursor_pointer()
                                .hover(|style| style.bg(t.control))
                                .child(icons::icon(Icon::Close, 12.0, t.text_muted))
                                .help(tr("Close: keeps the change [Esc] undoes it"))
                                .on_click(cx.listener(|this, _, _, cx| this.close_side(true, cx))),
                        ),
                )
                .child(body)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(
                            button(t, "side-reset", tr("Reset"), false)
                                .help(tr("Reset: puts the notes back as they were"))
                                .on_click(cx.listener(|this, _, _, cx| this.reset_side(cx))),
                        )
                        .child(
                            button(t, "side-done", tr("Done"), true)
                                .help(tr("Done: keeps the change and closes [Enter]"))
                                .on_click(cx.listener(|this, _, _, cx| this.close_side(true, cx))),
                        ),
                );
        Some(
            div()
                .id("side-panel")
                .flex()
                .flex_none()
                .flex_col()
                .w(px(WIDTH + 2.0 * MARGIN))
                .h_full()
                .p(px(MARGIN))
                // A low dock: the panel scrolls.
                .overflow_y_scroll()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(card)
                .into_any_element(),
        )
    }
}

/// A button at the panel's foot; the primary one (Done) is filled.
fn button(
    t: &Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(14.0))
        .py(px(4.0))
        .rounded(theme::RADIUS)
        .bg(if primary { t.accent } else { t.control })
        .text_size(theme::FONT_TEXT)
        .text_color(if primary { t.on_accent } else { t.text })
        .when(primary, |button| {
            button.font_weight(gpui::FontWeight::SEMIBOLD)
        })
        .cursor_pointer()
        .child(label.into())
}
