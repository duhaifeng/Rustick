use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};

use chrono::Utc;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use rustick_core::{
    ApiErrorBody, Attachment, AuthRequest, AuthResponse, ConflictResponse, GroupRecord, Note,
    NoteStore, PutNoteResponse, StoreError, SyncPullResponse,
};
use rustick_store::SqliteStore;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl SyncError {
    fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub server_url: String,
    pub username: String,
    pub password: String,
    pub token: String,
    pub device_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct SyncReport {
    pub pulled: usize,
    pub pushed: usize,
    pub conflicts: usize,
    pub token: String,
}

pub fn normalize_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

fn client() -> Result<Client, SyncError> {
    Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| SyncError::msg(e.to_string()))
}

fn api_error(status: reqwest::StatusCode, body: &str) -> SyncError {
    if let Ok(parsed) = serde_json::from_str::<ApiErrorBody>(body) {
        SyncError::msg(parsed.error)
    } else if body.is_empty() {
        SyncError::msg(format!("http {status}"))
    } else {
        SyncError::msg(body.to_string())
    }
}

pub fn register(config: &SyncConfig) -> Result<AuthResponse, SyncError> {
    auth_request(config, "/v1/auth/register")
}

pub fn login(config: &SyncConfig) -> Result<AuthResponse, SyncError> {
    auth_request(config, "/v1/auth/login")
}

fn auth_request(config: &SyncConfig, path: &str) -> Result<AuthResponse, SyncError> {
    let url = format!("{}{path}", normalize_url(&config.server_url));
    let response = client()?
        .post(url)
        .json(&AuthRequest {
            username: config.username.clone(),
            password: config.password.clone(),
            device_id: Some(config.device_id),
        })
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    let status = response.status();
    let body = response.text().map_err(|e| SyncError::msg(e.to_string()))?;
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    serde_json::from_str(&body).map_err(|e| SyncError::msg(e.to_string()))
}

/// 订阅服务端 cursor 推送。连上后先收到当前 cursor，之后每次写入再收到新值。
/// `on_cursor` 返回 `false` 时结束订阅。
pub fn listen_cursors(
    config: &SyncConfig,
    mut on_cursor: impl FnMut(i64) -> bool,
    should_continue: impl Fn() -> bool,
) -> Result<(), SyncError> {
    if config.token.trim().is_empty() {
        return Err(SyncError::msg("unauthorized"));
    }
    let client = Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    let url = format!("{}/v1/sync/events", normalize_url(&config.server_url));
    let response = client
        .get(url)
        .header(AUTHORIZATION, format!("Bearer {}", config.token))
        .header(ACCEPT, "text/event-stream")
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    let status = response.status();
    if status.as_u16() == 401 {
        return Err(SyncError::msg("unauthorized"));
    }
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(api_error(status, &body));
    }
    let mut reader = BufReader::new(response);
    let mut line = String::new();
    let mut data = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| SyncError::msg(e.to_string()))?;
        if read == 0 {
            return Ok(());
        }
        if !should_continue() {
            return Ok(());
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if let Ok(cursor) = data.trim().parse::<i64>() {
                if !on_cursor(cursor) {
                    return Ok(());
                }
            }
            data.clear();
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.trim_start());
        }
    }
}

pub fn health(server_url: &str) -> Result<(), SyncError> {
    let url = format!("{}/v1/health", normalize_url(server_url));
    let response = client()?
        .get(url)
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(SyncError::msg(format!("http {}", response.status())))
    }
}

pub fn sync_once(store: &SqliteStore, config: &SyncConfig) -> Result<SyncReport, SyncError> {
    let mut token = config.token.clone();
    if token.is_empty() {
        token = login(config)?.token;
    }
    let mut meta = store.get_sync_meta()?;
    if meta.server_url != normalize_url(&config.server_url) || meta.username != config.username {
        meta.cursor = 0;
    }
    meta.server_url = normalize_url(&config.server_url);
    meta.username = config.username.clone();
    meta.token = token.clone();
    store.save_sync_meta(&meta)?;

    let pull = match pull_changes(config, &token, meta.cursor) {
        Ok(pull) => pull,
        Err(err) if err.to_string().contains("unauthorized") => {
            token = login(config)?.token;
            meta.token = token.clone();
            store.save_sync_meta(&meta)?;
            pull_changes(config, &token, meta.cursor)?
        }
        Err(err) => return Err(err),
    };
    let mut pulled = 0;
    let mut conflicts = 0;
    let mut remote_attachments = HashMap::new();
    apply_pull(
        store,
        config,
        &token,
        &pull,
        &mut pulled,
        &mut conflicts,
        &mut remote_attachments,
    )?;

    let mut pushed = 0;
    for group in store.list_groups_for_sync()? {
        put_group(config, &token, &group)?;
        pushed += 1;
    }

    for note in store.list_notes_for_sync()? {
        if !store.note_is_dirty(&note)? {
            continue;
        }
        match put_note(config, &token, &note)? {
            PutResult::Accepted(saved) => {
                store.upsert_note(&saved)?;
                store.mark_note_synced(&saved)?;
                pushed += 1;
            }
            PutResult::Conflict(remote) => {
                make_conflict_copy(store, &note)?;
                store.upsert_note(&remote)?;
                store.mark_note_synced(&remote)?;
                conflicts += 1;
            }
        }
    }

    // Incremental pull only lists attachments changed since the cursor; decide uploads
    // against the full remote snapshot so idle syncs do not rewrite existing files.
    let snapshot = pull_changes(config, &token, 0)?;
    for att in &snapshot.attachments {
        remote_attachments.insert(att.id, att.clone());
    }
    let local_attachments = store.list_all_attachments()?;
    for att in &local_attachments {
        let Some(note) = store.get_note(att.note_id)? else {
            continue;
        };
        if note.is_purged() {
            continue;
        }
        let remote = remote_attachments.get(&att.id);
        let needs_upload = match remote {
            Some(existing) => existing.sha256 != att.sha256,
            None => true,
        };
        if needs_upload {
            let bytes = store.read_attachment_bytes(att)?;
            upload_attachment(config, &token, att, &bytes)?;
            pushed += 1;
        }
    }

    // Apply anything that arrived while we were pushing, then advance the cursor.
    let after_pull = pull_changes(config, &token, pull.cursor)?;
    apply_pull(
        store,
        config,
        &token,
        &after_pull,
        &mut pulled,
        &mut conflicts,
        &mut remote_attachments,
    )?;

    // Local deletions: attachments missing locally should disappear on the server too.
    let snapshot = pull_changes(config, &token, 0)?;
    let local_ids: HashSet<Uuid> = store
        .list_all_attachments()?
        .into_iter()
        .map(|att| att.id)
        .collect();
    for remote in snapshot.attachments {
        if !local_ids.contains(&remote.id) {
            if let Some(note) = store.get_note(remote.note_id)? {
                if note.is_purged() || store.get_attachment(remote.id)?.is_none() {
                    delete_attachment(config, &token, remote.id)?;
                    pushed += 1;
                }
            } else {
                delete_attachment(config, &token, remote.id)?;
                pushed += 1;
            }
        }
    }

    let latest = pull_changes(config, &token, 0)?;
    meta.cursor = latest.cursor.max(after_pull.cursor).max(pull.cursor);
    meta.last_sync_at = Some(Utc::now());
    meta.token = token.clone();
    store.save_sync_meta(&meta)?;

    Ok(SyncReport {
        pulled,
        pushed,
        conflicts,
        token,
    })
}

enum ApplyResult {
    Pulled,
    Conflict,
    Unchanged,
}

fn apply_pull(
    store: &SqliteStore,
    config: &SyncConfig,
    token: &str,
    pull: &SyncPullResponse,
    pulled: &mut usize,
    conflicts: &mut usize,
    remote_attachments: &mut HashMap<Uuid, Attachment>,
) -> Result<(), SyncError> {
    for group in &pull.groups {
        apply_remote_group(store, group)?;
        *pulled += 1;
    }
    for remote in &pull.notes {
        match apply_remote_note(store, remote)? {
            ApplyResult::Pulled => *pulled += 1,
            ApplyResult::Conflict => {
                *pulled += 1;
                *conflicts += 1;
            }
            ApplyResult::Unchanged => {}
        }
    }
    for att_id in &pull.deleted_attachments {
        if store.get_attachment(*att_id)?.is_some() {
            let _ = store.remove_attachment(*att_id);
        }
        remote_attachments.remove(att_id);
    }
    for att in &pull.attachments {
        if store.get_note(att.note_id)?.is_none() {
            continue;
        }
        let local = store.get_attachment(att.id)?;
        let needs_download = match local {
            Some(existing) => existing.sha256 != att.sha256,
            None => true,
        };
        if needs_download {
            let bytes = download_attachment(config, token, att.id)?;
            store.put_attachment(att, &bytes)?;
            *pulled += 1;
        }
        remote_attachments.insert(att.id, att.clone());
    }
    Ok(())
}

fn apply_remote_group(store: &SqliteStore, remote: &GroupRecord) -> Result<(), SyncError> {
    let local = store
        .list_groups_for_sync()?
        .into_iter()
        .find(|g| g.name == remote.name);
    if let Some(local) = local {
        if local.updated_at > remote.updated_at {
            return Ok(());
        }
    }
    store.apply_group_record(remote)?;
    Ok(())
}

fn apply_remote_note(store: &SqliteStore, remote: &Note) -> Result<ApplyResult, SyncError> {
    let Some(local) = store.get_note(remote.id)? else {
        store.upsert_note(remote)?;
        store.mark_note_synced(remote)?;
        if remote.is_purged() {
            clear_note_attachments(store, remote.id)?;
        }
        return Ok(ApplyResult::Pulled);
    };
    if local.sync_fingerprint() == remote.sync_fingerprint() {
        store.mark_note_synced(&local)?;
        return Ok(ApplyResult::Unchanged);
    }
    let dirty = store.note_is_dirty(&local)?;
    if !dirty {
        store.upsert_note(remote)?;
        store.mark_note_synced(remote)?;
        if remote.is_purged() {
            clear_note_attachments(store, remote.id)?;
        }
        return Ok(ApplyResult::Pulled);
    }
    let remote_changed = match store.get_note_sync(local.id)? {
        Some(state) => state.synced_fingerprint != remote.sync_fingerprint(),
        None => true,
    };
    if remote_changed {
        make_conflict_copy(store, &local)?;
        store.upsert_note(remote)?;
        store.mark_note_synced(remote)?;
        if remote.is_purged() {
            clear_note_attachments(store, remote.id)?;
        }
        return Ok(ApplyResult::Conflict);
    }
    Ok(ApplyResult::Unchanged)
}

fn clear_note_attachments(store: &SqliteStore, note_id: Uuid) -> Result<(), SyncError> {
    for att in store.list_attachments(note_id)? {
        store.remove_attachment(att.id)?;
    }
    Ok(())
}

fn make_conflict_copy(store: &SqliteStore, local: &Note) -> Result<Note, SyncError> {
    let mut copy = local.clone();
    copy.id = Uuid::new_v4();
    copy.title = if local.title.trim().is_empty() {
        "（冲突）".into()
    } else {
        format!("{}（冲突）", local.title)
    };
    copy.created_at = Utc::now();
    copy.updated_at = Utc::now();
    copy.revision = 1;
    copy.deleted_at = None;
    copy.purged_at = None;
    store.upsert_note(&copy)?;

    let attachments = store.list_attachments(local.id)?;
    let mut body = copy.body.clone();
    for att in attachments {
        let bytes = store.read_attachment_bytes(&att)?;
        let new_att = store.add_attachment(copy.id, &att.filename, &att.mime, &bytes)?;
        body = body.replace(
            &format!("attachment://{}", att.id),
            &format!("attachment://{}", new_att.id),
        );
    }
    if body != copy.body {
        copy.body = body;
        store.upsert_note(&copy)?;
    }
    Ok(copy)
}

fn pull_changes(config: &SyncConfig, token: &str, since: i64) -> Result<SyncPullResponse, SyncError> {
    let url = format!(
        "{}/v1/sync?since={since}",
        normalize_url(&config.server_url)
    );
    let response = client()?
        .get(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    let status = response.status();
    let body = response.text().map_err(|e| SyncError::msg(e.to_string()))?;
    if status.as_u16() == 401 {
        return Err(SyncError::msg("unauthorized"));
    }
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    serde_json::from_str(&body).map_err(|e| SyncError::msg(e.to_string()))
}

enum PutResult {
    Accepted(Note),
    Conflict(Note),
}

fn put_note(config: &SyncConfig, token: &str, note: &Note) -> Result<PutResult, SyncError> {
    let url = format!(
        "{}/v1/notes/{}",
        normalize_url(&config.server_url),
        note.id
    );
    let response = client()?
        .put(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(note)
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    let status = response.status();
    let body = response.text().map_err(|e| SyncError::msg(e.to_string()))?;
    if status.as_u16() == 409 {
        let conflict: ConflictResponse =
            serde_json::from_str(&body).map_err(|e| SyncError::msg(e.to_string()))?;
        return Ok(PutResult::Conflict(conflict.note));
    }
    if !status.is_success() {
        return Err(api_error(status, &body));
    }
    let saved: PutNoteResponse =
        serde_json::from_str(&body).map_err(|e| SyncError::msg(e.to_string()))?;
    Ok(PutResult::Accepted(saved.note))
}

fn put_group(config: &SyncConfig, token: &str, group: &GroupRecord) -> Result<(), SyncError> {
    let url = format!("{}/v1/groups", normalize_url(&config.server_url));
    let response = client()?
        .put(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(group)
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(api_error(status, &body));
    }
    Ok(())
}

fn upload_attachment(
    config: &SyncConfig,
    token: &str,
    att: &Attachment,
    bytes: &[u8],
) -> Result<(), SyncError> {
    let url = format!(
        "{}/v1/attachments/{}",
        normalize_url(&config.server_url),
        att.id
    );
    let response = client()?
        .put(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(CONTENT_TYPE, "application/octet-stream")
        .header("x-note-id", att.note_id.to_string())
        .header("x-filename", hex::encode(att.filename.as_bytes()))
        .header("x-mime", att.mime.clone())
        .header("x-sha256", att.sha256.clone())
        .header("x-created-at", att.created_at.to_rfc3339())
        .body(bytes.to_vec())
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(api_error(status, &body));
    }
    Ok(())
}

fn download_attachment(config: &SyncConfig, token: &str, id: Uuid) -> Result<Vec<u8>, SyncError> {
    let url = format!(
        "{}/v1/attachments/{id}",
        normalize_url(&config.server_url)
    );
    let response = client()?
        .get(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(api_error(status, &body));
    }
    response
        .bytes()
        .map(|b| b.to_vec())
        .map_err(|e| SyncError::msg(e.to_string()))
}

fn delete_attachment(config: &SyncConfig, token: &str, id: Uuid) -> Result<(), SyncError> {
    let url = format!(
        "{}/v1/attachments/{id}",
        normalize_url(&config.server_url)
    );
    let response = client()?
        .delete(url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .map_err(|e| SyncError::msg(e.to_string()))?;
    if !response.status().is_success() && response.status().as_u16() != 404 {
        let status = response.status();
        let body = response.text().unwrap_or_default();
        return Err(api_error(status, &body));
    }
    Ok(())
}

pub fn disconnect(store: &SqliteStore) -> Result<(), SyncError> {
    let mut meta = store.get_sync_meta()?;
    meta.token.clear();
    meta.cursor = 0;
    store.save_sync_meta(&meta)?;
    Ok(())
}
