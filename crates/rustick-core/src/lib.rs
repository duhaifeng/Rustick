//! Core models and storage traits for Rustick.

pub mod model;
#[cfg(feature = "sqlite")]
pub mod sqlite;
pub mod store;
pub mod sync;

pub use model::{
    AppSettings, Attachment, Note, NoteColor, WindowState, DEFAULT_FONT_SIZE, DEFAULT_LINE_HEIGHT,
    MAX_FONT_SIZE, MAX_LINE_HEIGHT, MAX_OPACITY, MIN_FONT_SIZE, MIN_LINE_HEIGHT, MIN_OPACITY,
};
pub use store::{NoteStore, StoreError};
pub use sync::{
    ApiErrorBody, AttachmentUploadMeta, AuthRequest, AuthResponse, ConflictResponse, GroupRecord,
    HealthResponse, NoteSyncState, PutNoteResponse, SyncMeta, SyncPullResponse,
};
