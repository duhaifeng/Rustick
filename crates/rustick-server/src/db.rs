use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use chrono::{DateTime, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use rustick_core::sqlite::{
    parse_column, row_to_attachment, row_to_group, row_to_note, ATTACHMENT_COLUMNS, GROUP_COLUMNS,
    NOTE_COLUMNS,
};
use rustick_core::{Attachment, GroupRecord, Note, StoreError};
use uuid::Uuid;

pub struct ServerDb {
    conn: Mutex<Connection>,
    data_dir: PathBuf,
}

impl ServerDb {
    pub fn open(data_dir: &Path) -> Result<Self, StoreError> {
        fs::create_dir_all(data_dir).map_err(|e| StoreError::Io(e.to_string()))?;
        fs::create_dir_all(data_dir.join("attachments")).map_err(|e| StoreError::Io(e.to_string()))?;
        let conn = Connection::open(data_dir.join("server.db"))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let db = Self {
            conn: Mutex::new(conn),
            data_dir: data_dir.to_path_buf(),
        };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        let conn = self.lock()?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY NOT NULL,
                username TEXT NOT NULL UNIQUE,
                password_hash TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS tokens (
                token TEXT PRIMARY KEY NOT NULL,
                user_id TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS notes (
                user_id TEXT NOT NULL,
                id TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                color TEXT NOT NULL,
                opacity REAL NOT NULL,
                pinned INTEGER NOT NULL,
                collapsed INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                revision INTEGER NOT NULL,
                deleted_at TEXT,
                group_name TEXT NOT NULL,
                readonly INTEGER NOT NULL,
                sort_order INTEGER NOT NULL,
                purged_at TEXT,
                PRIMARY KEY (user_id, id)
            );
            CREATE TABLE IF NOT EXISTS attachments (
                user_id TEXT NOT NULL,
                id TEXT NOT NULL,
                note_id TEXT NOT NULL,
                filename TEXT NOT NULL,
                mime TEXT NOT NULL,
                sha256 TEXT NOT NULL,
                created_at TEXT NOT NULL,
                deleted INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (user_id, id)
            );
            CREATE TABLE IF NOT EXISTS groups (
                user_id TEXT NOT NULL,
                name TEXT NOT NULL,
                deleted INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (user_id, name)
            );
            CREATE TABLE IF NOT EXISTS changes (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                entity_id TEXT NOT NULL
            );
            "#,
        )?;
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))
    }

    pub fn register(&self, username: &str, password: &str) -> Result<Uuid, StoreError> {
        let username = username.trim();
        if username.is_empty() || password.len() < 6 {
            return Err(StoreError::Invalid(
                "username required and password must be at least 6 characters".into(),
            ));
        }
        let salt = SaltString::generate(&mut OsRng);
        let hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| StoreError::Invalid(e.to_string()))?
            .to_string();
        let id = Uuid::new_v4();
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO users (id, username, password_hash, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![id.to_string(), username, hash, Utc::now().to_rfc3339()],
        )
        .map_err(|e| {
            if e.sqlite_error_code() == Some(ErrorCode::ConstraintViolation) {
                StoreError::Invalid("username already exists".into())
            } else {
                StoreError::from(e)
            }
        })?;
        Ok(id)
    }

    pub fn login(&self, username: &str, password: &str) -> Result<String, StoreError> {
        let conn = self.lock()?;
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT id, password_hash FROM users WHERE username = ?1",
                params![username.trim()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        // 校验密码很慢，先放开锁，别的请求才不用等。
        drop(conn);
        let Some((user_id, hash)) = row else {
            return Err(StoreError::Invalid("invalid username or password".into()));
        };
        let parsed = PasswordHash::new(&hash).map_err(|e| StoreError::Invalid(e.to_string()))?;
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .map_err(|_| StoreError::Invalid("invalid username or password".into()))?;
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO tokens (token, user_id, created_at) VALUES (?1, ?2, ?3)",
            params![token, user_id, Utc::now().to_rfc3339()],
        )?;
        Ok(token)
    }

    pub fn user_id_for_token(&self, token: &str) -> Result<Uuid, StoreError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT user_id FROM tokens WHERE token = ?1",
            params![token],
            |row| parse_column(row, 0),
        )
        .optional()?
        .ok_or(StoreError::Unauthorized)
    }

    fn append_change(
        conn: &Connection,
        user_id: Uuid,
        kind: &str,
        entity_id: &str,
    ) -> Result<i64, StoreError> {
        conn.execute(
            "INSERT INTO changes (user_id, kind, entity_id) VALUES (?1, ?2, ?3)",
            params![user_id.to_string(), kind, entity_id],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn current_cursor(&self, user_id: Uuid) -> Result<i64, StoreError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM changes WHERE user_id = ?1",
            params![user_id.to_string()],
            |r| r.get(0),
        )
        .map_err(StoreError::from)
    }

    pub fn get_note(&self, user_id: Uuid, id: Uuid) -> Result<Option<Note>, StoreError> {
        let conn = self.lock()?;
        conn.query_row(
            &format!("SELECT {NOTE_COLUMNS} FROM notes WHERE user_id = ?1 AND id = ?2"),
            params![user_id.to_string(), id.to_string()],
            row_to_note,
        )
        .optional()
        .map_err(StoreError::from)
    }

    pub fn put_note(&self, user_id: Uuid, note: &Note) -> Result<(Note, i64, bool), StoreError> {
        if let Some(existing) = self.get_note(user_id, note.id)? {
            if existing.sync_fingerprint() == note.sync_fingerprint() {
                return Ok((existing, self.current_cursor(user_id)?, false));
            }
            if note.updated_at < existing.updated_at {
                return Ok((existing, self.current_cursor(user_id)?, true));
            }
        }
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO notes (user_id, id, title, body, color, opacity, pinned, collapsed, created_at, updated_at, revision, deleted_at, group_name, readonly, sort_order, purged_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
             ON CONFLICT(user_id, id) DO UPDATE SET
               title=excluded.title, body=excluded.body, color=excluded.color, opacity=excluded.opacity,
               pinned=excluded.pinned, collapsed=excluded.collapsed, created_at=excluded.created_at,
               updated_at=excluded.updated_at, revision=excluded.revision, deleted_at=excluded.deleted_at,
               group_name=excluded.group_name, readonly=excluded.readonly, sort_order=excluded.sort_order,
               purged_at=excluded.purged_at",
            params![
                user_id.to_string(),
                note.id.to_string(),
                note.title,
                note.body,
                note.color.to_string(),
                note.opacity,
                note.pinned as i64,
                note.collapsed as i64,
                note.created_at.to_rfc3339(),
                note.updated_at.to_rfc3339(),
                note.revision as i64,
                note.deleted_at.map(|d| d.to_rfc3339()),
                note.group_name,
                note.readonly as i64,
                note.sort_order,
                note.purged_at.map(|d| d.to_rfc3339()),
            ],
        )?;
        // 回收站里的便签仍记着原分组，不能因此把已删除的分组重新激活。
        if !note.group_name.is_empty() && !note.is_deleted() && !note.is_purged() {
            conn.execute(
                "INSERT INTO groups (user_id, name, deleted, updated_at) VALUES (?1, ?2, 0, ?3)
                 ON CONFLICT(user_id, name) DO UPDATE SET deleted = 0, updated_at = excluded.updated_at",
                params![user_id.to_string(), note.group_name, Utc::now().to_rfc3339()],
            )?;
            Self::append_change(&conn, user_id, "group", &note.group_name)?;
        }
        let cursor = Self::append_change(&conn, user_id, "note", &note.id.to_string())?;
        Ok((note.clone(), cursor, false))
    }

    pub fn put_group(&self, user_id: Uuid, group: &GroupRecord) -> Result<i64, StoreError> {
        let conn = self.lock()?;
        if let Some((existing, deleted)) = conn
            .query_row(
                "SELECT updated_at, deleted FROM groups WHERE user_id = ?1 AND name = ?2",
                params![user_id.to_string(), group.name],
                |r| Ok((parse_column::<DateTime<Utc>>(r, 0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?
        {
            // 删除状态相同，同一时间的记录不用重写；状态不同则以后到的为准。
            let stale = if deleted == group.deleted {
                group.updated_at <= existing
            } else {
                group.updated_at < existing
            };
            if stale {
                drop(conn);
                return self.current_cursor(user_id);
            }
        }
        conn.execute(
            "INSERT INTO groups (user_id, name, deleted, updated_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(user_id, name) DO UPDATE SET deleted = excluded.deleted, updated_at = excluded.updated_at",
            params![
                user_id.to_string(),
                group.name,
                group.deleted as i64,
                group.updated_at.to_rfc3339()
            ],
        )?;
        Self::append_change(&conn, user_id, "group", &group.name)
    }

    fn attachment_path(&self, user_id: Uuid, id: Uuid) -> PathBuf {
        self.data_dir
            .join("attachments")
            .join(user_id.to_string())
            .join(id.to_string())
    }

    pub fn put_attachment(
        &self,
        user_id: Uuid,
        attachment: &Attachment,
        bytes: &[u8],
    ) -> Result<i64, StoreError> {
        let path = self.attachment_path(user_id, attachment.id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        fs::write(&path, bytes).map_err(|e| StoreError::Io(e.to_string()))?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO attachments (user_id, id, note_id, filename, mime, sha256, created_at, deleted)
             VALUES (?1,?2,?3,?4,?5,?6,?7,0)
             ON CONFLICT(user_id, id) DO UPDATE SET
               note_id=excluded.note_id, filename=excluded.filename, mime=excluded.mime,
               sha256=excluded.sha256, created_at=excluded.created_at, deleted=0",
            params![
                user_id.to_string(),
                attachment.id.to_string(),
                attachment.note_id.to_string(),
                attachment.filename,
                attachment.mime,
                attachment.sha256,
                attachment.created_at.to_rfc3339()
            ],
        )?;
        Self::append_change(&conn, user_id, "attachment", &attachment.id.to_string())
    }

    pub fn get_attachment(
        &self,
        user_id: Uuid,
        id: Uuid,
    ) -> Result<Option<(Attachment, Vec<u8>)>, StoreError> {
        let conn = self.lock()?;
        let att = conn
            .query_row(
                &format!(
                    "SELECT {ATTACHMENT_COLUMNS} FROM attachments
                     WHERE user_id = ?1 AND id = ?2 AND deleted = 0"
                ),
                params![user_id.to_string(), id.to_string()],
                row_to_attachment,
            )
            .optional()?;
        drop(conn);
        let Some(att) = att else {
            return Ok(None);
        };
        let bytes = fs::read(self.attachment_path(user_id, id)).map_err(|e| StoreError::Io(e.to_string()))?;
        Ok(Some((att, bytes)))
    }

    pub fn delete_attachment(&self, user_id: Uuid, id: Uuid) -> Result<i64, StoreError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE attachments SET deleted = 1 WHERE user_id = ?1 AND id = ?2",
            params![user_id.to_string(), id.to_string()],
        )?;
        drop(conn);
        let _ = fs::remove_file(self.attachment_path(user_id, id));
        let conn = self.lock()?;
        Self::append_change(&conn, user_id, "attachment_deleted", &id.to_string())
    }

    pub fn pull(&self, user_id: Uuid, since: i64) -> Result<PullData, StoreError> {
        let conn = self.lock()?;
        let cursor: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM changes WHERE user_id = ?1",
                params![user_id.to_string()],
                |r| r.get(0),
            )?;

        // since 为 0 时取全部，否则只取之后变更过的。
        let args = params![user_id.to_string(), since];
        let changed = |kind: &str| {
            format!("SELECT entity_id FROM changes WHERE user_id = ?1 AND seq > ?2 AND kind = '{kind}'")
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT {NOTE_COLUMNS} FROM notes WHERE user_id = ?1 AND (?2 <= 0 OR id IN ({}))",
            changed("note")
        ))?;
        let notes = stmt.query_map(args, row_to_note)?.collect::<Result<_, _>>()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ATTACHMENT_COLUMNS} FROM attachments
             WHERE user_id = ?1 AND deleted = 0 AND (?2 <= 0 OR id IN ({}))",
            changed("attachment")
        ))?;
        let attachments = stmt.query_map(args, row_to_attachment)?.collect::<Result<_, _>>()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {GROUP_COLUMNS} FROM groups WHERE user_id = ?1 AND (?2 <= 0 OR name IN ({}))",
            changed("group")
        ))?;
        let groups = stmt.query_map(args, row_to_group)?.collect::<Result<_, _>>()?;
        // 全量拉取时客户端没有旧数据，不需要删除记录。
        let mut stmt = conn.prepare(&format!(
            "SELECT DISTINCT entity_id FROM ({}) WHERE ?2 > 0",
            changed("attachment_deleted")
        ))?;
        let deleted_attachments = stmt
            .query_map(args, |row| parse_column(row, 0))?
            .collect::<Result<_, _>>()?;
        Ok(PullData {
            cursor,
            notes,
            attachments,
            deleted_attachments,
            groups,
        })
    }
}

pub struct PullData {
    pub cursor: i64,
    pub notes: Vec<Note>,
    pub attachments: Vec<Attachment>,
    pub deleted_attachments: Vec<Uuid>,
    pub groups: Vec<GroupRecord>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn password_check_does_not_block_other_requests() {
        let dir = tempfile::tempdir().unwrap();
        let db = ServerDb::open(dir.path()).unwrap();
        let user = db.register("alice", "secret1").unwrap();
        let mut slowest = Duration::ZERO;
        let login = std::thread::scope(|scope| {
            let login = scope.spawn(|| {
                let started = Instant::now();
                db.login("alice", "secret1").unwrap();
                started.elapsed()
            });
            while !login.is_finished() {
                let started = Instant::now();
                db.current_cursor(user).unwrap();
                slowest = slowest.max(started.elapsed());
                std::thread::sleep(Duration::from_millis(1));
            }
            login.join().unwrap()
        });
        assert!(slowest < login / 2, "waited {slowest:?} during a {login:?} login");
    }
}
