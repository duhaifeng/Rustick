mod db;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rustick_core::{
    ApiErrorBody, Attachment, AuthRequest, AuthResponse, ConflictResponse, GroupRecord,
    HealthResponse, Note, PutNoteResponse, StoreError, SyncPullResponse,
};
use serde::Deserialize;
use tower_http::cors::CorsLayer;
use uuid::Uuid;

use db::ServerDb;

#[derive(Clone)]
pub struct AppState {
    db: Arc<ServerDb>,
}

pub fn open_db(data_dir: &Path) -> Result<Arc<ServerDb>, StoreError> {
    Ok(Arc::new(ServerDb::open(data_dir)?))
}

pub fn app(db: Arc<ServerDb>) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/auth/register", post(register))
        .route("/v1/auth/login", post(login))
        .route("/v1/sync", get(sync_pull))
        .route("/v1/notes/{id}", put(put_note))
        .route("/v1/groups", put(put_group))
        .route("/v1/attachments/{id}", put(put_attachment).get(get_attachment).delete(delete_attachment))
        .layer(CorsLayer::permissive())
        .with_state(AppState { db })
}

pub async fn run(bind: SocketAddr, data_dir: &Path) -> Result<(), StoreError> {
    let db = open_db(data_dir)?;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|e| StoreError::Io(e.to_string()))?;
    axum::serve(listener, app(db))
        .await
        .map_err(|e| StoreError::Io(e.to_string()))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { ok: true })
}

async fn register(
    State(state): State<AppState>,
    Json(body): Json<AuthRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    state.db.register(&body.username, &body.password)?;
    let token = state.db.login(&body.username, &body.password)?;
    Ok(Json(AuthResponse {
        token,
        username: body.username.trim().to_string(),
    }))
}

async fn login(
    State(state): State<AppState>,
    Json(body): Json<AuthRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let token = state.db.login(&body.username, &body.password)?;
    Ok(Json(AuthResponse {
        token,
        username: body.username.trim().to_string(),
    }))
}

#[derive(Deserialize)]
struct SyncQuery {
    #[serde(default)]
    since: i64,
}

async fn sync_pull(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SyncQuery>,
) -> Result<Json<SyncPullResponse>, ApiError> {
    let user_id = auth_user(&state, &headers)?;
    let data = state.db.pull(user_id, query.since)?;
    Ok(Json(SyncPullResponse {
        cursor: data.cursor,
        notes: data.notes,
        attachments: data.attachments,
        deleted_attachments: data.deleted_attachments,
        groups: data.groups,
    }))
}

async fn put_note(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<Uuid>,
    Json(note): Json<Note>,
) -> Result<Response, ApiError> {
    let user_id = auth_user(&state, &headers)?;
    if note.id != id {
        return Err(ApiError::bad_request("note id mismatch"));
    }
    let (stored, cursor, conflict) = state.db.put_note(user_id, &note)?;
    if conflict {
        return Ok((
            StatusCode::CONFLICT,
            Json(ConflictResponse {
                error: "conflict".into(),
                note: stored,
            }),
        )
            .into_response());
    }
    Ok(Json(PutNoteResponse {
        note: stored,
        cursor,
    })
    .into_response())
}

async fn put_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(group): Json<GroupRecord>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let user_id = auth_user(&state, &headers)?;
    let cursor = state.db.put_group(user_id, &group)?;
    Ok(Json(serde_json::json!({ "cursor": cursor })))
}

async fn put_attachment(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<Uuid>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    let user_id = auth_user(&state, &headers)?;
    let note_id = header_uuid(&headers, "x-note-id")?;
    let filename = header_str(&headers, "x-filename")
        .and_then(|raw| hex::decode(raw).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| "attachment".into());
    let mime = header_str(&headers, "x-mime").unwrap_or_else(|| "application/octet-stream".into());
    let sha256 = header_str(&headers, "x-sha256").unwrap_or_default();
    let created_at = header_str(&headers, "x-created-at")
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(chrono::Utc::now);
    let attachment = Attachment {
        id,
        note_id,
        filename,
        mime,
        sha256,
        relative_path: format!("attachments/{note_id}/{id}"),
        created_at,
    };
    let cursor = state.db.put_attachment(user_id, &attachment, &body)?;
    Ok(Json(serde_json::json!({ "cursor": cursor })))
}

async fn get_attachment(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<Uuid>,
) -> Result<Response, ApiError> {
    let user_id = auth_user(&state, &headers)?;
    let Some((att, bytes)) = state.db.get_attachment(user_id, id)? else {
        return Err(ApiError::not_found("attachment not found"));
    };
    Ok((
        [
            (header::CONTENT_TYPE, att.mime),
            (
                header::HeaderName::from_static("x-sha256"),
                att.sha256,
            ),
        ],
        bytes,
    )
        .into_response())
}

async fn delete_attachment(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let user_id = auth_user(&state, &headers)?;
    let cursor = state.db.delete_attachment(user_id, id)?;
    Ok(Json(serde_json::json!({ "cursor": cursor })))
}

fn auth_user(state: &AppState, headers: &HeaderMap) -> Result<Uuid, ApiError> {
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let token = value.strip_prefix("Bearer ").unwrap_or("");
    if token.is_empty() {
        return Err(ApiError::unauthorized());
    }
    state
        .db
        .user_id_for_token(token)
        .map_err(|_| ApiError::unauthorized())
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

fn header_uuid(headers: &HeaderMap, name: &str) -> Result<Uuid, ApiError> {
    let raw = header_str(headers, name).ok_or_else(|| ApiError::bad_request("missing note id"))?;
    Uuid::parse_str(&raw).map_err(|_| ApiError::bad_request("invalid note id"))
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn unauthorized() -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: "unauthorized".into(),
        }
    }

    fn bad_request(message: &str) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn not_found(message: &str) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }
}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        let message = err.to_string();
        let status = if message.contains("unauthorized") {
            StatusCode::UNAUTHORIZED
        } else if message.contains("invalid") || message.contains("already exists") {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        Self { status, message }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: self.message,
            }),
        )
            .into_response()
    }
}
