//! Errors produced by the engine.

use justice_core::ValidationError;
use justice_i18n::{tr, tr_format};
use thiserror::Error;

/// Errors produced by rendering and WAV export.
#[derive(Debug, Error)]
pub enum EngineError {
    /// The project is invalid.
    #[error("{}", tr_format!("invalid project: {error}", error = .0))]
    Validation(#[from] ValidationError),
    /// The output buffer could not be allocated.
    #[error("{}", tr("could not allocate the render buffer"))]
    AllocationFailed,
    /// WAV encoding failed.
    #[error("WAV error: {0}")]
    Wav(#[from] hound::Error),
    /// The sample rate cannot be represented in a WAV file.
    #[error("{}", tr_format!("sample rate {rate} Hz is invalid for WAV export", rate = .0))]
    InvalidWavSampleRate(u32),
    /// Writing an export failed.
    #[error("{}", tr_format!("export failed: {error}", error = .0))]
    Export(String),
}
