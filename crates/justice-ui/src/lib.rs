//! GPUI interface for Justice.

pub mod app;
mod arrangement;
pub mod audio;
mod audio_sheet;
mod audio_tracks;
mod browser;
mod clips;
mod computer_keys;
mod controls;
mod dock;
mod drag;
mod effects;
pub mod format;
mod grid;
mod hosted;
mod icons;
mod menu;
mod meters;
mod midi;
mod palette;
pub mod panels;
mod piano_roll;
mod places;
mod projects;
mod recovery;
mod region;
mod sample_files;
mod samples;
mod step_grid;
mod text_input;
pub mod theme;
pub mod timeline;
mod topbar;
mod waveform;
mod widgets;

pub use app::run;
