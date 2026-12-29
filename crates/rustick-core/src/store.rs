use std::path::PathBuf;

use uuid::Uuid;

use crate::model::{AppSettings, Attachment, Note, WindowState};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(String),
    #[error("database is corrupted: {0}")]
    Corrupt(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid data: {0}")]
    Invalid(String),
    #[error("unauthorized")]
    Unauthorized,
}

pub trait NoteStore: Send + Sync {
    fn list_notes(&self) -> Result<Vec<Note>, StoreError>;
    fn list_deleted_notes(&self) -> Result<Vec<Note>, StoreError>;
    fn get_note(&self, id: Uuid) -> Result<Option<Note>, StoreError>;
    fn upsert_note(&self, note: &Note) -> Result<(), StoreError>;
    fn soft_delete_note(&self, id: Uuid) -> Result<(), StoreError>;
    fn restore_note(&self, id: Uuid) -> Result<(), StoreError>;
    fn purge_note(&self, id: Uuid) -> Result<(), StoreError>;

    fn list_attachments(&self, note_id: Uuid) -> Result<Vec<Attachment>, StoreError>;
    fn add_attachment(
        &self,
        note_id: Uuid,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<Attachment, StoreError>;
    fn remove_attachment(&self, id: Uuid) -> Result<(), StoreError>;
    fn attachment_absolute_path(&self, attachment: &Attachment) -> PathBuf;

    fn get_window_state(&self, note_id: Uuid) -> Result<Option<WindowState>, StoreError>;
    fn upsert_window_state(&self, state: &WindowState) -> Result<(), StoreError>;
    fn list_open_windows(&self) -> Result<Vec<WindowState>, StoreError>;

    fn get_settings(&self) -> Result<AppSettings, StoreError>;
    fn save_settings(&self, settings: &AppSettings) -> Result<(), StoreError>;
}
