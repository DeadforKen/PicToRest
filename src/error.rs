//! Unified error type for the whole application.
//!
//! No public routine in this crate panics on bad input: every fallible path
//! returns [`Result`] and the caller decides how to degrade.

use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Every recoverable failure in PicToRest.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("cannot decode image: {0}")]
    Decode(String),

    #[error(
        "image is {width}x{height}; the limit is {max_side}px on a side and {max_pixels} pixels total"
    )]
    ImageTooLarge {
        width: u32,
        height: u32,
        max_side: u32,
        max_pixels: u64,
    },

    #[error("image is empty or has zero width or height")]
    EmptyImage,

    #[error("unsupported image format: {0}")]
    UnsupportedFormat(String),

    #[error("EXIF error: {0}")]
    Exif(String),

    #[error("renderer error: {0}")]
    Renderer(String),

    #[error("graphics surface error: {0}")]
    Surface(String),

    #[error("no compatible graphics adapter was found")]
    NoAdapter,

    #[error("invalid input: {0}")]
    Invalid(String),

    #[error("worker stopped unexpectedly: {0}")]
    Worker(String),

    #[error("{0}")]
    Other(String),
}

/// Crate-wide result alias.
pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    /// Build an I/O error that keeps the offending path for diagnostics.
    pub fn io(path: impl AsRef<Path>, source: io::Error) -> Self {
        Self::Io {
            path: path.as_ref().to_path_buf(),
            source,
        }
    }

    /// Wrap a free-form message.
    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }

    /// Short user-facing message, safe for the HUD.
    pub fn user_message(&self) -> String {
        match self {
            Self::Io { path, source } => format!("{}: {source}", path.display()),
            other => other.to_string(),
        }
    }
}

impl From<image::ImageError> for AppError {
    fn from(err: image::ImageError) -> Self {
        match err {
            image::ImageError::Unsupported(u) => Self::UnsupportedFormat(u.to_string()),
            other => Self::Decode(other.to_string()),
        }
    }
}

impl From<exif::Error> for AppError {
    fn from(err: exif::Error) -> Self {
        Self::Exif(err.to_string())
    }
}

/// Add context to any error that is not an [`AppError`] yet.
pub trait Context<T> {
    fn context(self, message: &str) -> Result<T>;
}

impl<T, E: std::fmt::Display> Context<T> for std::result::Result<T, E> {
    fn context(self, message: &str) -> Result<T> {
        self.map_err(|e| AppError::Other(format!("{message}: {e}")))
    }
}
