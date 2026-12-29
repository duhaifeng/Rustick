use std::collections::HashMap;
use std::io::{BufRead, BufReader};

use chrono::Utc;
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::StatusCode;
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
    /// 登录已失效，需要重新登录。
    #[error("unauthorized")]
    Unauthorized,
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub server_url: String,
    pub username: String,
    pub password: String,
    pub token: String,
    pub device_id: Uuid,
}

#[derive(Debug, Clone, Default)]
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
    Ok(Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?)
}

/// 非成功状态转成错误，优先用服务端返回的说明。
fn check(response: Response) -> Result<Response, SyncError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status == StatusCode::UNAUTHORIZED {
        return Err(SyncError::Unauthorized);
    }
    let body = response.text().unwrap_or_default();
    Err(SyncError::Message(
        match serde_json::from_str::<ApiErrorBody>(&body) {
            Ok(parsed) => parsed.error,
            Err(_) if body.is_empty() => format!("http {status}"),
            Err(_) => body,
        },
    ))
}

/// 带上登录凭证发送。
fn send(config: &SyncConfig, request: RequestBuilder) -> Result<Response, SyncError> {
    Ok(request.bearer_auth(&config.token).send()?)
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
        .send()?;
    Ok(check(response)?.json()?)
}

/// 订阅服务端 cursor 推送。连上后先收到当前 cursor，之后每次写入再收到新值。
/// `on_cursor` 返回 `false` 时结束订阅。
pub fn listen_cursors(
    config: &SyncConfig,
    mut on_cursor: impl FnMut(i64) -> bool,
    should_continue: impl Fn() -> bool,
) -> Result<(), SyncError> {
    if config.token.trim().is_empty() {
        return Err(SyncError::Unauthorized);
    }
    let client = Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .build()?;
    let url = format!("{}/v1/sync/events", normalize_url(&config.server_url));
    let request = client.get(url).header(ACCEPT, "text/event-stream");
    let response = check(send(config, request)?)?;
    let mut reader = BufReader::new(response);
    let mut line = String::new();
    let mut data = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| SyncError::Message(e.to_string()))?;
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
    let response = client()?.get(url).send()?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(SyncError::Message(format!("http {}", response.status())))
    }
}

pub fn sync_once(store: &SqliteStore, config: &SyncConfig) -> Result<SyncReport, SyncError> {
    let mut config = config.clone();
    config.server_url = normalize_url(&config.server_url);
    if config.token.is_empty() {
        config.token = login(&config)?.token;
    }
    let mut meta = store.get_sync_meta()?;
    if meta.server_url != config.server_url || meta.username != config.username {
        // rustick-store/src/sqlite.rs SqliteStore::clear_note_sync
        store.clear_note_sync()?;
        meta.cursor = 0;
    }
    meta.server_url = config.server_url.clone();
    meta.username = config.username.clone();
    meta.token = config.token.clone();
    store.save_sync_meta(&meta)?;

    let pull = match pull_changes(&config, meta.cursor) {
        Err(SyncError::Unauthorized) => {
            config.token = login(&config)?.token;
            meta.token = config.token.clone();
            store.save_sync_meta(&meta)?;
            pull_changes(&config, meta.cursor)?
        }
        result => result?,
    };
    let mut report = SyncReport::default();
    apply_pull(store, &config, &pull, &mut report)?;

    for group in store.list_groups_for_sync()? {
        put_group(&config, &group)?;
        report.pushed += 1;
    }

    for note in store.list_notes_for_sync()? {
        if !store.note_is_dirty(&note)? {
            continue;
        }
        match put_note(&config, &note)? {
            PutResult::Accepted(saved) => {
                // 只记同步状态，不写回便签：上传期间本地可能又改过。
                store.mark_note_synced(&saved)?;
                report.pushed += 1;
            }
            PutResult::Conflict(remote) => {
                // 上传期间本地可能又改过，副本要用库里最新的内容。
                let local = store.get_note(note.id)?.unwrap_or(note);
                make_conflict_copy(store, &local)?;
                store.upsert_note(&remote)?;
                store.mark_note_synced(&remote)?;
                report.conflicts += 1;
            }
        }
    }

    // Incremental pull only lists attachments changed since the cursor; decide uploads
    // against the full remote snapshot so idle syncs do not rewrite existing files.
    let snapshot = pull_changes(&config, 0)?;
    let remote_attachments: HashMap<Uuid, &Attachment> =
        snapshot.attachments.iter().map(|att| (att.id, att)).collect();
    let local_attachments = store.list_all_attachments()?;
    for att in &local_attachments {
        let Some(note) = store.get_note(att.note_id)? else {
            continue;
        };
        // 服务器上的正文引用了图片才上传，否则别的设备会把它当成无用附件清理掉。
        if note.is_purged()
            || store.note_is_dirty(&note)?
            || !note.body.contains(&att.id.to_string())
        {
            continue;
        }
        let remote = remote_attachments.get(&att.id);
        let needs_upload = match remote {
            Some(existing) => existing.sha256 != att.sha256,
            None => true,
        };
        if needs_upload {
            let bytes = store.read_attachment_bytes(att)?;
            upload_attachment(&config, att, &bytes)?;
            report.pushed += 1;
        }
    }

    // rustick-store/src/sqlite.rs SqliteStore::list_deleted_attachments
    for id in store.list_deleted_attachments()? {
        delete_attachment(&config, id)?;
        store.clear_deleted_attachment(id)?;
        report.pushed += 1;
    }

    // Apply anything that arrived while we were pushing, then advance the cursor.
    let after_pull = pull_changes(&config, pull.cursor)?;
    apply_pull(store, &config, &after_pull, &mut report)?;

    // 只能推进到已经应用过的位置，否则期间到达的修改会被永久跳过。
    meta.cursor = after_pull.cursor;
    meta.last_sync_at = Some(Utc::now());
    store.save_sync_meta(&meta)?;

    report.token = config.token;
    Ok(report)
}

enum ApplyResult {
    Pulled,
    Conflict,
    Unchanged,
}

fn apply_pull(
    store: &SqliteStore,
    config: &SyncConfig,
    pull: &SyncPullResponse,
    report: &mut SyncReport,
) -> Result<(), SyncError> {
    for group in &pull.groups {
        apply_remote_group(store, group)?;
        report.pulled += 1;
    }
    for remote in &pull.notes {
        match apply_remote_note(store, remote)? {
            ApplyResult::Pulled => report.pulled += 1,
            ApplyResult::Conflict => {
                report.pulled += 1;
                report.conflicts += 1;
            }
            ApplyResult::Unchanged => {}
        }
    }
    for att_id in &pull.deleted_attachments {
        if store.get_attachment(*att_id)?.is_some() {
            let _ = store.remove_attachment(*att_id);
            // 服务器已经删了，不用再通知一次。
            store.clear_deleted_attachment(*att_id)?;
        }
    }
    let deleted = store.list_deleted_attachments()?;
    for att in &pull.attachments {
        if deleted.contains(&att.id) || store.get_note(att.note_id)?.is_none() {
            continue;
        }
        let local = store.get_attachment(att.id)?;
        let needs_download = match local {
            Some(existing) => existing.sha256 != att.sha256,
            None => true,
        };
        if needs_download {
            let bytes = download_attachment(config, att.id)?;
            store.put_attachment(att, &bytes)?;
            report.pulled += 1;
        }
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
    let mut result = ApplyResult::Pulled;
    if let Some(local) = store.get_note(remote.id)? {
        if local.sync_fingerprint() == remote.sync_fingerprint() {
            store.mark_note_synced(&local)?;
            return Ok(ApplyResult::Unchanged);
        }
        if store.note_is_dirty(&local)? {
            let synced = store.get_note_sync(local.id)?;
            if synced.is_some_and(|state| state.synced_fingerprint == remote.sync_fingerprint()) {
                // 只有本地改过，稍后上传。
                return Ok(ApplyResult::Unchanged);
            }
            make_conflict_copy(store, &local)?;
            result = ApplyResult::Conflict;
        }
    }
    store.upsert_note(remote)?;
    store.mark_note_synced(remote)?;
    if remote.is_purged() {
        for att in store.list_attachments(remote.id)? {
            store.remove_attachment(att.id)?;
        }
    }
    Ok(result)
}

/// 把本地版本另存为一张“（冲突）”便签，附件一并复制。
pub fn make_conflict_copy(store: &SqliteStore, local: &Note) -> Result<Note, SyncError> {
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

fn pull_changes(config: &SyncConfig, since: i64) -> Result<SyncPullResponse, SyncError> {
    let url = format!(
        "{}/v1/sync?since={since}",
        normalize_url(&config.server_url)
    );
    Ok(check(send(config, client()?.get(url))?)?.json()?)
}

enum PutResult {
    Accepted(Note),
    Conflict(Note),
}

fn put_note(config: &SyncConfig, note: &Note) -> Result<PutResult, SyncError> {
    let url = format!(
        "{}/v1/notes/{}",
        normalize_url(&config.server_url),
        note.id
    );
    let response = send(config, client()?.put(url).json(note))?;
    if response.status() == StatusCode::CONFLICT {
        return Ok(PutResult::Conflict(response.json::<ConflictResponse>()?.note));
    }
    let saved: PutNoteResponse = check(response)?.json()?;
    Ok(PutResult::Accepted(saved.note))
}

fn put_group(config: &SyncConfig, group: &GroupRecord) -> Result<(), SyncError> {
    let url = format!("{}/v1/groups", normalize_url(&config.server_url));
    check(send(config, client()?.put(url).json(group))?)?;
    Ok(())
}

fn upload_attachment(config: &SyncConfig, att: &Attachment, bytes: &[u8]) -> Result<(), SyncError> {
    let url = format!(
        "{}/v1/attachments/{}",
        normalize_url(&config.server_url),
        att.id
    );
    let request = client()?
        .put(url)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header("x-note-id", att.note_id.to_string())
        .header("x-filename", hex::encode(att.filename.as_bytes()))
        .header("x-mime", att.mime.clone())
        .header("x-sha256", att.sha256.clone())
        .header("x-created-at", att.created_at.to_rfc3339())
        .body(bytes.to_vec());
    check(send(config, request)?)?;
    Ok(())
}

fn download_attachment(config: &SyncConfig, id: Uuid) -> Result<Vec<u8>, SyncError> {
    let url = format!(
        "{}/v1/attachments/{id}",
        normalize_url(&config.server_url)
    );
    Ok(check(send(config, client()?.get(url))?)?.bytes()?.to_vec())
}

fn delete_attachment(config: &SyncConfig, id: Uuid) -> Result<(), SyncError> {
    let url = format!(
        "{}/v1/attachments/{id}",
        normalize_url(&config.server_url)
    );
    let response = send(config, client()?.delete(url))?;
    // 服务器上本来就没有，也算删除成功。
    if response.status() != StatusCode::NOT_FOUND {
        check(response)?;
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
