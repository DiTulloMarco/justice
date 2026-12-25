//! Panel management: which panels are open, and whether each is docked or floating.
//!
//! FL Studio's toolbar toggles every window from the top bar; Ableton keeps one fixed
//! workspace. Justice does both: each panel has an icon button that opens and closes it, and a
//! placement. Docked panels live in a fixed slot (browser on the left, the rest in the bottom
//! dock as tabs); floating panels hover over the workspace, inside the main window.
//! The arrangement is always docked and always visible.
//!
//! This module is plain data with no GPUI dependency beyond geometry, so it is unit-tested.

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use serde::{Deserialize, Serialize};

/// A panel that can be opened, closed, docked or floated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PanelId {
    /// Instruments, effects and project contents.
    Browser,
    /// The selected track's device chain.
    Devices,
    /// Channel strips and the master.
    Mixer,
    /// The notes of one MIDI clip.
    PianoRoll,
    /// The drum editor: the kit and steps of one drum clip.
    Sequencer,
    /// One audio clip's file, gain and volume line.
    AudioClip,
}

impl PanelId {
    /// Every panel, in toolbar order.
    pub const ALL: [Self; 6] = [
        Self::Browser,
        Self::Devices,
        Self::Mixer,
        Self::Sequencer,
        Self::PianoRoll,
        Self::AudioClip,
    ];

    /// Display name.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Browser => justice_i18n::msg("Browser"),
            Self::Devices => justice_i18n::msg("Devices"),
            Self::Mixer => justice_i18n::msg("Mixer"),
            Self::PianoRoll => justice_i18n::msg("Piano Roll"),
            Self::Sequencer => justice_i18n::msg("Drum Editor"),
            Self::AudioClip => justice_i18n::msg("Audio Clip"),
        }
    }

    /// The fixed slot the panel occupies when docked.
    #[must_use]
    pub fn dock_slot(self) -> DockSlot {
        match self {
            Self::Browser => DockSlot::Left,
            Self::Devices | Self::Mixer | Self::PianoRoll | Self::Sequencer | Self::AudioClip => {
                DockSlot::Bottom
            }
        }
    }

    /// Whether the panel can float. The device chain is always docked below the arrangement,
    /// as in Ableton: it follows the selected track and belongs next to it.
    #[must_use]
    pub fn can_float(self) -> bool {
        self != Self::Devices
    }

    /// Smallest size the panel can be resized to while floating. The mixer keeps room for
    /// its strips' fixed parts (title, name, value, mute and solo) and a usable fader.
    #[must_use]
    pub fn min_float_size(self) -> Size<Pixels> {
        match self {
            Self::Mixer => size(MIN_FLOAT_SIZE.width, px(190.0)),
            // Ruler, velocity lane and a few rows of notes.
            Self::PianoRoll => size(px(320.0), px(200.0)),
            // The ruler and a few pads.
            Self::Sequencer => size(px(560.0), px(260.0)),
            Self::AudioClip => size(px(420.0), px(160.0)),
            Self::Browser | Self::Devices => MIN_FLOAT_SIZE,
        }
    }

    fn default_float_size(self) -> Size<Pixels> {
        match self {
            Self::Browser => size(px(260.0), px(420.0)),
            Self::Devices => size(px(900.0), px(230.0)),
            Self::Mixer => size(px(560.0), px(260.0)),
            Self::PianoRoll => size(px(900.0), px(420.0)),
            Self::Sequencer => size(px(960.0), px(480.0)),
            Self::AudioClip => size(px(900.0), px(300.0)),
        }
    }
}

/// Where a docked panel lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSlot {
    /// Left of the arrangement.
    Left,
    /// Below the arrangement, shared as tabs.
    Bottom,
}

/// Fixed in a slot, or floating over the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Placement {
    /// In its dock slot.
    Docked,
    /// Over the workspace, movable and resizable.
    Floating,
}

/// State of one panel.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelState {
    /// Whether the panel is shown.
    pub open: bool,
    /// Docked or floating.
    pub placement: Placement,
    /// Position and size while floating, relative to the workspace area.
    pub float_bounds: Bounds<Pixels>,
    /// Stacking order among floating panels; higher is in front.
    pub z: u32,
}

/// Smallest size any floating panel can be resized to; see [`PanelId::min_float_size`].
pub const MIN_FLOAT_SIZE: Size<Pixels> = Size {
    width: px(220.0),
    height: px(140.0),
};

/// The layout of every panel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Panels {
    states: [PanelState; 6],
    /// Which bottom-docked panel is in front.
    bottom_tab: PanelId,
    /// The one in front before it, which comes back when it closes.
    #[serde(default)]
    previous_bottom: Option<PanelId>,
    next_z: u32,
}

impl Default for Panels {
    fn default() -> Self {
        let state = |id: PanelId, open: bool, offset: f32| PanelState {
            open,
            placement: Placement::Docked,
            float_bounds: Bounds::new(point(px(offset), px(offset)), id.default_float_size()),
            z: 0,
        };
        Self {
            states: [
                state(PanelId::Browser, true, 40.0),
                state(PanelId::Devices, true, 80.0),
                state(PanelId::Mixer, false, 120.0),
                state(PanelId::PianoRoll, false, 160.0),
                state(PanelId::Sequencer, false, 200.0),
                state(PanelId::AudioClip, false, 240.0),
            ],
            bottom_tab: PanelId::Devices,
            previous_bottom: None,
            next_z: 1,
        }
    }
}

impl Panels {
    fn index(id: PanelId) -> usize {
        match id {
            PanelId::Browser => 0,
            PanelId::Devices => 1,
            PanelId::Mixer => 2,
            PanelId::PianoRoll => 3,
            PanelId::Sequencer => 4,
            PanelId::AudioClip => 5,
        }
    }

    /// State of one panel.
    #[must_use]
    pub fn get(&self, id: PanelId) -> &PanelState {
        &self.states[Self::index(id)]
    }

    fn get_mut(&mut self, id: PanelId) -> &mut PanelState {
        &mut self.states[Self::index(id)]
    }

    /// Whether a panel can be seen right now: open, and if docked at the bottom, the front tab.
    #[must_use]
    pub fn is_visible(&self, id: PanelId) -> bool {
        let state = self.get(id);
        state.open
            && (state.placement == Placement::Floating
                || id.dock_slot() == DockSlot::Left
                || self.bottom_tab() == Some(id))
    }

    /// The toolbar button: open a closed panel, bring a hidden one to the front, close a
    /// visible one.
    pub fn toggle(&mut self, id: PanelId) {
        if self.is_visible(id) && self.is_frontmost(id) {
            self.get_mut(id).open = false;
        } else {
            self.show(id);
        }
    }

    /// Opens a panel and brings it to the front.
    pub fn show(&mut self, id: PanelId) {
        self.get_mut(id).open = true;
        match self.get(id).placement {
            Placement::Docked if id.dock_slot() == DockSlot::Bottom => {
                if self.bottom_tab != id {
                    self.previous_bottom = Some(self.bottom_tab);
                }
                self.bottom_tab = id;
            }
            Placement::Docked => {}
            Placement::Floating => self.raise(id),
        }
    }

    /// Closes a panel. The bottom tab in front before it comes back, if it is still open.
    pub fn close(&mut self, id: PanelId) {
        self.get_mut(id).open = false;
        if self.bottom_tab == id
            && let Some(previous) = self.previous_bottom.take()
            && self.bottom_tabs().contains(&previous)
        {
            self.bottom_tab = previous;
        }
    }

    /// Closes every panel docked at the bottom, the hidden tabs too.
    pub fn close_bottom(&mut self) {
        for id in self.bottom_tabs() {
            self.close(id);
        }
    }

    /// Switches a panel between docked and floating, keeping it open. Panels that cannot
    /// float stay docked.
    pub fn toggle_placement(&mut self, id: PanelId) {
        if !id.can_float() {
            self.show(id);
            return;
        }
        let state = self.get_mut(id);
        state.placement = match state.placement {
            Placement::Docked => Placement::Floating,
            Placement::Floating => Placement::Docked,
        };
        self.show(id);
    }

    /// Brings a floating panel in front of the others.
    pub fn raise(&mut self, id: PanelId) {
        let z = self.next_z;
        self.next_z += 1;
        self.get_mut(id).z = z;
    }

    fn is_frontmost(&self, id: PanelId) -> bool {
        let state = self.get(id);
        if state.placement == Placement::Docked {
            return true;
        }
        self.floating().last() == Some(&id)
    }

    /// Open bottom-docked panels, in toolbar order: the dock's tabs.
    #[must_use]
    pub fn bottom_tabs(&self) -> Vec<PanelId> {
        PanelId::ALL
            .into_iter()
            .filter(|id| {
                let state = self.get(*id);
                id.dock_slot() == DockSlot::Bottom
                    && state.open
                    && state.placement == Placement::Docked
            })
            .collect()
    }

    /// The bottom-docked panel in front, if any is open.
    #[must_use]
    pub fn bottom_tab(&self) -> Option<PanelId> {
        let tabs = self.bottom_tabs();
        if tabs.contains(&self.bottom_tab) {
            Some(self.bottom_tab)
        } else {
            tabs.first().copied()
        }
    }

    /// Open floating panels, back to front.
    #[must_use]
    pub fn floating(&self) -> Vec<PanelId> {
        let mut panels: Vec<PanelId> = PanelId::ALL
            .into_iter()
            .filter(|id| {
                let state = self.get(*id);
                state.open && state.placement == Placement::Floating
            })
            .collect();
        panels.sort_by_key(|id| self.get(*id).z);
        panels
    }

    /// Moves a floating panel so its origin is at `origin`, kept inside `area`.
    pub fn move_to(&mut self, id: PanelId, origin: Point<Pixels>, area: Size<Pixels>) {
        let state = self.get_mut(id);
        state.float_bounds.origin = origin;
        state.float_bounds = clamp_into(state.float_bounds, area);
    }

    /// Resizes a floating panel, respecting the minimum size and the area.
    pub fn resize_to(&mut self, id: PanelId, new_size: Size<Pixels>, area: Size<Pixels>) {
        let min = id.min_float_size();
        let state = self.get_mut(id);
        state.float_bounds.size = size(
            new_size.width.max(min.width),
            new_size.height.max(min.height),
        );
        state.float_bounds = clamp_into(state.float_bounds, area);
    }
}

/// Keeps a rectangle inside an area, shrinking it if the area is smaller.
#[must_use]
pub fn clamp_into(bounds: Bounds<Pixels>, area: Size<Pixels>) -> Bounds<Pixels> {
    let width = bounds.size.width.min(area.width).max(px(0.0));
    let height = bounds.size.height.min(area.height).max(px(0.0));
    let x = bounds.origin.x.max(px(0.0)).min(area.width - width);
    let y = bounds.origin.y.max(px(0.0)).min(area.height - height);
    Bounds::new(point(x, y), size(width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_a_bottom_tab_brings_back_the_one_before() {
        let mut panels = Panels::default();
        panels.show(PanelId::Mixer);
        panels.show(PanelId::PianoRoll);
        assert_eq!(panels.bottom_tab(), Some(PanelId::PianoRoll));
        panels.close(PanelId::PianoRoll);
        assert_eq!(panels.bottom_tab(), Some(PanelId::Mixer));
        // The one before was closed meanwhile: the first open one is shown.
        panels.show(PanelId::AudioClip);
        panels.close(PanelId::Mixer);
        panels.close(PanelId::AudioClip);
        assert_eq!(panels.bottom_tab(), Some(PanelId::Devices));
    }

    #[test]
    fn defaults_dock_browser_and_devices() {
        let panels = Panels::default();
        assert!(panels.is_visible(PanelId::Browser));
        assert!(panels.is_visible(PanelId::Devices));
        assert!(!panels.is_visible(PanelId::Mixer));
        assert_eq!(panels.bottom_tabs(), vec![PanelId::Devices]);
    }

    #[test]
    fn toggling_a_hidden_tab_brings_it_forward_before_closing() {
        let mut panels = Panels::default();
        panels.toggle(PanelId::Mixer);
        assert_eq!(panels.bottom_tab(), Some(PanelId::Mixer));
        assert!(!panels.is_visible(PanelId::Devices));
        assert_eq!(panels.bottom_tabs(), vec![PanelId::Devices, PanelId::Mixer]);

        // Devices is open but behind the mixer: the first click brings it forward.
        panels.toggle(PanelId::Devices);
        assert_eq!(panels.bottom_tab(), Some(PanelId::Devices));
        assert!(panels.get(PanelId::Devices).open);

        // Now it is in front: the next click closes it and the mixer shows.
        panels.toggle(PanelId::Devices);
        assert!(!panels.get(PanelId::Devices).open);
        assert_eq!(panels.bottom_tab(), Some(PanelId::Mixer));
    }

    #[test]
    fn closing_the_bottom_leaves_the_browser_and_floating_panels() {
        let mut panels = Panels::default();
        panels.show(PanelId::Browser);
        panels.show(PanelId::Mixer);
        panels.toggle_placement(PanelId::Mixer);
        panels.show(PanelId::Devices);
        panels.show(PanelId::Sequencer);
        panels.close_bottom();
        assert!(panels.bottom_tabs().is_empty());
        assert!(panels.is_visible(PanelId::Browser) && panels.is_visible(PanelId::Mixer));
    }

    #[test]
    fn floating_panels_stack_and_toggle() {
        let mut panels = Panels::default();
        panels.toggle_placement(PanelId::Browser);
        panels.toggle(PanelId::Mixer);
        panels.toggle_placement(PanelId::Mixer);
        assert_eq!(panels.floating(), vec![PanelId::Browser, PanelId::Mixer]);
        assert_eq!(panels.bottom_tabs(), vec![PanelId::Devices]);

        // The browser is behind the mixer: toggling raises it instead of closing.
        panels.toggle(PanelId::Browser);
        assert_eq!(panels.floating(), vec![PanelId::Mixer, PanelId::Browser]);
        panels.toggle(PanelId::Browser);
        assert_eq!(panels.floating(), vec![PanelId::Mixer]);
    }

    #[test]
    fn devices_never_float() {
        let mut panels = Panels::default();
        panels.toggle_placement(PanelId::Devices);
        assert_eq!(panels.get(PanelId::Devices).placement, Placement::Docked);
        assert!(panels.is_visible(PanelId::Devices));
    }

    #[test]
    fn docking_back_keeps_the_panel_open() {
        let mut panels = Panels::default();
        panels.toggle_placement(PanelId::Browser);
        assert_eq!(panels.get(PanelId::Browser).placement, Placement::Floating);
        panels.toggle_placement(PanelId::Browser);
        assert_eq!(panels.get(PanelId::Browser).placement, Placement::Docked);
        assert!(panels.is_visible(PanelId::Browser));
    }

    #[test]
    fn floating_panels_stay_inside_the_area() {
        let mut panels = Panels::default();
        let area = size(px(800.0), px(600.0));
        panels.move_to(PanelId::Mixer, point(px(-50.0), px(900.0)), area);
        let bounds = panels.get(PanelId::Mixer).float_bounds;
        assert_eq!(bounds.origin.x, px(0.0));
        assert_eq!(bounds.origin.y, area.height - bounds.size.height);

        panels.resize_to(PanelId::Mixer, size(px(10.0), px(10.0)), area);
        assert_eq!(
            panels.get(PanelId::Mixer).float_bounds.size,
            PanelId::Mixer.min_float_size()
        );
        panels.resize_to(PanelId::Browser, size(px(10.0), px(10.0)), area);
        assert_eq!(
            panels.get(PanelId::Browser).float_bounds.size,
            MIN_FLOAT_SIZE
        );
    }

    #[test]
    fn clamping_shrinks_oversized_panels() {
        let bounds = Bounds::new(point(px(10.0), px(10.0)), size(px(2_000.0), px(50.0)));
        let clamped = clamp_into(bounds, size(px(500.0), px(400.0)));
        assert_eq!(clamped.size.width, px(500.0));
        assert_eq!(clamped.origin.x, px(0.0));
    }
}
