//! PicToRest library crate: modules shared by the binary and the tests.

pub mod app;
pub mod cache;
pub mod decoder;
pub mod edit;
pub mod error;
pub mod model;
pub mod renderer;
pub mod scanner;
pub mod scene;
pub mod text;
pub mod trash;
pub mod util;

pub use error::{AppError, Context, Result};
