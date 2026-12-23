//! Core models and storage traits for Rustick.

pub mod model;
pub mod store;

pub use model::{
    AppSettings, Attachment, Note, NoteColor, WindowState, DEFAULT_FONT_SIZE, MAX_FONT_SIZE,
    MAX_OPACITY, MIN_FONT_SIZE, MIN_OPACITY,
};
pub use store::{NoteStore, StoreError};
