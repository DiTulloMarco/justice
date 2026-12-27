//! How tall the clip editors are in the bottom dock: the piano roll, the sequencer and the
//! audio clip editor.
//!
//! An editor first opens at [`OPENING_SHARE`] of the window; a height the user drags wins
//! from then on (it is kept with the project's view), and nothing changes it by itself.
//! **Fill** (Ctrl+Shift+F, or the button in the dock's title bar) is a state, not a height:
//! the editor covers the arrangement up to its ruler, and leaving it gives back the height
//! it had. Devices and the Mixer keep heights of their own and are never filled.

use crate::{app::Workspace, panels::PanelId, theme};
use gpui::Context;
use justice_i18n::tr;

/// The share of the window an editor opens with, the first time.
pub(crate) const OPENING_SHARE: f32 = 0.6;
/// The least room left above a docked panel: the top bar, the gaps, the arrangement's tools
/// row, overview and ruler, and one whole track row.
pub(crate) const MIN_ABOVE: f32 = 260.0;

/// The least room above the dock: [`MIN_ABOVE`], and the tempo lane's height while it is
/// shown, so a whole track row stays in view under it.
pub(crate) fn min_above(tempo_lane: bool) -> f32 {
    MIN_ABOVE
        + if tempo_lane {
            crate::tempo_lane::HEIGHT
        } else {
            0.0
        }
}

/// Whether a dock tab is a clip editor, which opens at its own height and can fill.
pub(crate) fn is_editor(tab: PanelId) -> bool {
    matches!(
        tab,
        PanelId::PianoRoll | PanelId::Sequencer | PanelId::AudioClip
    )
}

/// The height an editor opens at: the one it was given, else a share of the window, never
/// less than the dock's least nor more than leaves `above` ([`min_above`]) over it.
pub(crate) fn opening_height(saved: Option<f32>, window: f32, least: f32, above: f32) -> f32 {
    saved.unwrap_or_else(|| {
        (window * OPENING_SHARE)
            .round()
            .min(window - above)
            .max(least)
    })
}

/// A filled editor's height: everything under the arrangement's tools row, overview and whole
/// ruler, over the status bar, so the song's position and the transport stay in view.
pub(crate) fn filled_height(window: f32) -> f32 {
    window
        - f32::from(theme::TOP_BAR_HEIGHT)
        - f32::from(theme::STATUS_BAR_HEIGHT)
        // Above and below the arrangement, and under the dock.
        - 3.0 * f32::from(theme::REGION_GAP)
        - f32::from(theme::TOOLS_ROW_HEIGHT)
        - crate::minimap::HEIGHT
        - f32::from(theme::RULER_HEIGHT)
        - 1.0
}

/// A stored height as shown in a window this tall: never so tall it hides everything above.
/// Only shown so, never stored: the window may grow again.
pub(crate) fn shown_height(stored: f32, window: f32, least: f32, above: f32) -> f32 {
    stored.min(window - above).max(least)
}

impl Workspace {
    /// Gives the dock an editor's opening height when it has none yet.
    pub(crate) fn open_editor_height(&mut self, _tab: PanelId) {
        let least = f32::from(theme::DOCK_HEIGHT);
        let height = opening_height(
            self.dock_heights.get(&crate::app::DOCK_HEIGHT_KEY).copied(),
            self.viewport_height,
            least,
            min_above(self.tempo_lane),
        );
        self.dock_heights
            .insert(crate::app::DOCK_HEIGHT_KEY, height);
    }

    /// Whether the dock shows a filled editor now.
    pub(crate) fn editor_filled_now(&self) -> bool {
        self.editor_filled && self.panels.bottom_tab().is_some_and(is_editor)
    }

    /// Fill the arrangement with the docked editor, or give it back its height.
    pub(crate) fn toggle_editor_fill(&mut self, cx: &mut Context<'_, Self>) {
        if !self.editor_filled && !self.panels.bottom_tab().is_some_and(is_editor) {
            self.notify_user(
                tr("Open a clip's editor in the dock first: double-click a clip."),
                cx,
            );
            return;
        }
        self.editor_filled = !self.editor_filled;
        crate::widgets::drop_tip();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_editor_opens_at_sixty_percent_until_it_is_given_a_height() {
        let above = min_above(false);
        assert_eq!(opening_height(None, 1_000.0, 282.0, above), 600.0);
        // A height the user dragged wins, smaller or larger.
        assert_eq!(opening_height(Some(300.0), 1_000.0, 282.0, above), 300.0);
        assert_eq!(opening_height(Some(750.0), 1_000.0, 282.0, above), 750.0);
        // A small window keeps room above it, but never less than the dock's least.
        assert_eq!(opening_height(None, 700.0, 282.0, above), 420.0);
        assert_eq!(opening_height(None, 400.0, 282.0, above), 282.0);
        // With the tempo lane, more room stays above.
        let lane = min_above(true);
        assert_eq!(opening_height(None, 600.0, 200.0, lane), 600.0 - lane);
    }

    #[test]
    fn filling_leaves_the_ruler_and_the_transport() {
        let filled = filled_height(700.0);
        let gap = f32::from(theme::REGION_GAP);
        let above = 700.0 - f32::from(theme::STATUS_BAR_HEIGHT) - gap - filled;
        let ruler_foot = f32::from(theme::TOP_BAR_HEIGHT)
            + 2.0 * gap
            + f32::from(theme::TOOLS_ROW_HEIGHT)
            + crate::minimap::HEIGHT
            + f32::from(theme::RULER_HEIGHT);
        assert!(
            above >= ruler_foot,
            "{above} px above, the ruler ends at {ruler_foot}"
        );
        assert!(filled > 500.0);
    }

    #[test]
    fn a_stored_height_is_shown_within_the_window_but_kept() {
        let above = min_above(false);
        assert_eq!(shown_height(900.0, 700.0, 282.0, above), 700.0 - MIN_ABOVE);
        assert_eq!(shown_height(400.0, 1_400.0, 282.0, above), 400.0);
    }

    #[test]
    fn the_tempo_lane_keeps_a_whole_track_above_the_dock() {
        let lane = crate::tempo_lane::HEIGHT;
        assert_eq!(min_above(true), MIN_ABOVE + lane);
        // At 1440x880 with the dock at its tallest: the lane's height more stays above.
        let tallest = 880.0;
        assert_eq!(
            shown_height(tallest, 880.0, 282.0, min_above(true)),
            880.0 - MIN_ABOVE - lane
        );
        // Only shown smaller: the height kept is the caller's, so closing the lane gives it
        // back.
        assert_eq!(
            shown_height(tallest, 880.0, 282.0, min_above(false)),
            880.0 - MIN_ABOVE
        );
    }

    #[test]
    fn only_the_clip_editors_fill() {
        assert!(is_editor(PanelId::PianoRoll));
        assert!(is_editor(PanelId::Sequencer));
        assert!(is_editor(PanelId::AudioClip));
        assert!(!is_editor(PanelId::Devices));
        assert!(!is_editor(PanelId::Mixer));
    }
}
