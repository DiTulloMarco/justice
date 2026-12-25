//! Errors produced by project persistence.

use justice_core::ValidationError;
use justice_i18n::{tr, tr_format};
use std::path::PathBuf;
use thiserror::Error;

/// Errors produced when creating, loading or saving a project.
#[derive(Debug, Error)]
pub enum ProjectError {
    /// The project folder does not exist.
    #[error("{}", tr_format!("project folder does not exist: {folder}", folder = .0.display()))]
    FolderNotFound(PathBuf),
    /// No `.jstc` document was found in the folder.
    #[error("{}", tr_format!("no .jstc document found in {folder}", folder = .0.display()))]
    DocumentNotFound(PathBuf),
    /// More than one `.jstc` document was found in the folder.
    #[error("{}", tr_format!("multiple .jstc documents found in {folder}", folder = .0.display()))]
    MultipleDocuments(PathBuf),
    /// The target document already exists.
    #[error("{}", tr_format!("project document already exists: {file}", file = .0.display()))]
    AlreadyExists(PathBuf),
    /// The `format` field is missing.
    #[error("{}", tr("missing project format field"))]
    MissingFormat,
    /// The `schema_version` field is missing.
    #[error("{}", tr("missing schema_version field"))]
    MissingSchemaVersion,
    /// The document format is not supported.
    #[error("{}", tr_format!("invalid project format: expected {expected}, found {found}", expected = format!("{expected:?}"), found = format!("{found:?}")))]
    InvalidFormat {
        /// Format found in the document.
        found: String,
        /// Expected format.
        expected: &'static str,
    },
    /// The document schema is newer than this build supports.
    #[error("{}", tr_format!("unsupported schema version {found}; this build supports up to {supported}", found = found, supported = supported))]
    UnsupportedSchema {
        /// Schema version found in the document.
        found: u32,
        /// Highest schema version supported by this build.
        supported: u32,
    },
    /// JSON parsing or serialization failed.
    #[error("{}", tr_format!("invalid project JSON: {error}", error = .0))]
    Json(#[from] serde_json::Error),
    /// A filesystem operation failed.
    #[error("{}", tr_format!("i/o error at {path}: {error}", path = path.display(), error = source))]
    Io {
        /// Path involved in the operation.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The project failed validation.
    #[error("{}", tr_format!("invalid project: {error}", error = .0))]
    Validation(#[from] ValidationError),
    /// The project name cannot be used as a document file name.
    #[error("{}", tr_format!("project name cannot be used as a file name: {name}", name = format!("{:?}", .0)))]
    InvalidProjectName(String),
    /// The requested backup does not exist.
    #[error("{}", tr_format!("backup not found: {folder}", folder = .0.display()))]
    BackupNotFound(PathBuf),
}
