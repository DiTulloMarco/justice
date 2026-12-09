//! GPUI interface for Justice.

pub mod app;
mod arrangement;
pub mod audio;
mod audio_sheet;
mod browser;
mod clips;
mod computer_keys;
mod controls;
mod dock;
pub mod format;
mod icons;
mod meters;
mod palette;
pub mod panels;
mod piano_roll;
mod region;
pub mod theme;
pub mod timeline;
mod topbar;
mod widgets;

pub use app::run;
