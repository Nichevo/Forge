//! Forge's file readers: the parts that turn bytes into text with no model
//! and no network. `forge-core`'s reading, OCR and transcription modules
//! decide what to read and with which model, and call into this crate.

pub mod audio;
pub mod formats;
pub mod html;
pub mod ocr;
pub mod pdf;

/// The image crate, for callers that pass pictures in and out.
pub use image;
