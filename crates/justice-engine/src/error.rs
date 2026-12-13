//! Errors produced by the engine.

use justice_core::ValidationError;
use thiserror::Error;

/// Errors produced by rendering and WAV export.
#[derive(Debug, Error)]
pub enum EngineError {
    /// The project is invalid.
    #[error("invalid project: {0}")]
    Validation(#[from] ValidationError),
    /// The output buffer could not be allocated.
    #[error("could not allocate the render buffer")]
    AllocationFailed,
    /// WAV encoding failed.
    #[error("WAV error: {0}")]
    Wav(#[from] hound::Error),
    /// The sample rate cannot be represented in a WAV file.
    #[error("sample rate {0} Hz is invalid for WAV export")]
    InvalidWavSampleRate(u32),
    /// Writing an export failed.
    #[error("export failed: {0}")]
    Export(String),
}
