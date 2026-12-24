use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::{Attachment, Note};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub device_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    pub token: String,
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupRecord {
    pub name: String,
    #[serde(default)]
    pub deleted: bool,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPullResponse {
    pub cursor: i64,
    pub notes: Vec<Note>,
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub deleted_attachments: Vec<Uuid>,
    #[serde(default)]
    pub groups: Vec<GroupRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutNoteResponse {
    pub note: Note,
    pub cursor: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictResponse {
    pub error: String,
    pub note: Note,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentUploadMeta {
    pub id: Uuid,
    pub note_id: Uuid,
    pub filename: String,
    pub mime: String,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct SyncMeta {
    pub cursor: i64,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub token: String,
    pub username: String,
    pub server_url: String,
}

impl Default for SyncMeta {
    fn default() -> Self {
        Self {
            cursor: 0,
            last_sync_at: None,
            token: String::new(),
            username: String::new(),
            server_url: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NoteSyncState {
    pub note_id: Uuid,
    pub synced_revision: u64,
    pub synced_fingerprint: String,
}
