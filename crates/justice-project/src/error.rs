//! Errors produced by project persistence.

use justice_core::ValidationError;
use std::path::PathBuf;
use thiserror::Error;

/// Errors produced when creating, loading or saving a project.
#[derive(Debug, Error)]
pub enum ProjectError {
    /// The project folder does not exist.
    #[error("project folder does not exist: {0}")]
    FolderNotFound(PathBuf),
    /// No `.jstc` document was found in the folder.
    #[error("no .jstc document found in {0}")]
    DocumentNotFound(PathBuf),
    /// More than one `.jstc` document was found in the folder.
    #[error("multiple .jstc documents found in {0}")]
    MultipleDocuments(PathBuf),
    /// The target document already exists.
    #[error("project document already exists: {0}")]
    AlreadyExists(PathBuf),
    /// The `format` field is missing.
    #[error("missing project format field")]
    MissingFormat,
    /// The `schema_version` field is missing.
    #[error("missing schema_version field")]
    MissingSchemaVersion,
    /// The document format is not supported.
    #[error("invalid project format: expected {expected:?}, found {found:?}")]
    InvalidFormat {
        /// Format found in the document.
        found: String,
        /// Expected format.
        expected: &'static str,
    },
    /// The document schema is newer than this build supports.
    #[error("unsupported schema version {found}; this build supports up to {supported}")]
    UnsupportedSchema {
        /// Schema version found in the document.
        found: u32,
        /// Highest schema version supported by this build.
        supported: u32,
    },
    /// JSON parsing or serialization failed.
    #[error("invalid project JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// A filesystem operation failed.
    #[error("i/o error at {path}: {source}")]
    Io {
        /// Path involved in the operation.
        path: PathBuf,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The project failed validation.
    #[error("invalid project: {0}")]
    Validation(#[from] ValidationError),
    /// The project name cannot be used as a document file name.
    #[error("project name cannot be used as a file name: {0:?}")]
    InvalidProjectName(String),
    /// The requested backup does not exist.
    #[error("backup not found: {0}")]
    BackupNotFound(PathBuf),
}
