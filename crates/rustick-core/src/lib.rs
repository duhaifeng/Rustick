//! Core models and storage traits for Rustick.

pub mod model;
pub mod store;

pub use model::{
    AppSettings, Attachment, Note, NoteColor, WindowState, MAX_OPACITY, MIN_OPACITY,
};
pub use store::{NoteStore, StoreError};
