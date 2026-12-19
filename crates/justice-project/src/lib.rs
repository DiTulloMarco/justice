//! Project persistence: the `.jstc` document, project folders, backups and migrations.

pub mod compress;
pub mod error;
pub mod file;
pub mod library;
pub mod repair;
pub mod store;
pub mod unsaved;

pub use error::ProjectError;
pub use file::{FORMAT, ProjectFile, SCHEMA_VERSION};
pub use library::{projects_folder, sample_library};
pub use store::{MAX_AUTOSAVES, MAX_BACKUPS, ProjectStore};
