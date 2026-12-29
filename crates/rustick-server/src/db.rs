use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use chrono::{DateTime, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use rustick_core::{Attachment, GroupRecord, Note, NoteColor, StoreError};
use uuid::Uuid;

pub struct ServerDb {
    conn: Mutex<Connection>,
    data_dir: PathBuf,
}

impl ServerDb {
    pub fn open(data_dir: &Path) -> Result<Self, StoreError> {
        fs::create_dir_all(data_dir).map_err(|e| StoreError::Io(e.to_string()))?;
        fs::create_dir_all(data_dir.join("attachments")).map_err(|e| StoreError::Io(e.to_string()))?;
        let conn = Connection::open(data_dir.join("server.db"))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| StoreError::Database(e.to_string()))?;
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
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, StoreError> {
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
            if e.to_string().contains("UNIQUE") {
                StoreError::Invalid("username already exists".into())
            } else {
                StoreError::Database(e.to_string())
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
            .optional()
            .map_err(|e| StoreError::Database(e.to_string()))?;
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
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(token)
    }

    pub fn user_id_for_token(&self, token: &str) -> Result<Uuid, StoreError> {
        let conn = self.lock()?;
        let user_id: Option<String> = conn
            .query_row(
                "SELECT user_id FROM tokens WHERE token = ?1",
                params![token],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let Some(user_id) = user_id else {
            return Err(StoreError::Invalid("unauthorized".into()));
        };
        Uuid::parse_str(&user_id).map_err(|e| StoreError::Invalid(e.to_string()))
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
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn current_cursor(&self, user_id: Uuid) -> Result<i64, StoreError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM changes WHERE user_id = ?1",
            params![user_id.to_string()],
            |r| r.get(0),
        )
        .map_err(|e| StoreError::Database(e.to_string()))
    }

    pub fn get_note(&self, user_id: Uuid, id: Uuid) -> Result<Option<Note>, StoreError> {
        let conn = self.lock()?;
        conn.query_row(
            &format!("SELECT {NOTE_COLUMNS} FROM notes WHERE user_id = ?1 AND id = ?2"),
            params![user_id.to_string(), id.to_string()],
            row_to_note,
        )
        .optional()
        .map_err(|e| StoreError::Database(e.to_string()))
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
                color_str(note.color),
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
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        // 回收站里的便签仍记着原分组，不能因此把已删除的分组重新激活。
        if !note.group_name.is_empty() && !note.is_deleted() && !note.is_purged() {
            conn.execute(
                "INSERT INTO groups (user_id, name, deleted, updated_at) VALUES (?1, ?2, 0, ?3)
                 ON CONFLICT(user_id, name) DO UPDATE SET deleted = 0, updated_at = excluded.updated_at",
                params![user_id.to_string(), note.group_name, Utc::now().to_rfc3339()],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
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
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(|e| StoreError::Database(e.to_string()))?
        {
            if deleted != 0 && group.deleted || deleted == 0 && !group.deleted {
                if let Ok(existing_at) = parse_dt(&existing) {
                    if group.updated_at <= existing_at {
                        drop(conn);
                        return self.current_cursor(user_id);
                    }
                }
            } else if let Ok(existing_at) = parse_dt(&existing) {
                if group.updated_at < existing_at {
                    drop(conn);
                    return self.current_cursor(user_id);
                }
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
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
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
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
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
                "SELECT id, note_id, filename, mime, sha256, created_at FROM attachments
                 WHERE user_id = ?1 AND id = ?2 AND deleted = 0",
                params![user_id.to_string(), id.to_string()],
                row_to_attachment,
            )
            .optional()
            .map_err(|e| StoreError::Database(e.to_string()))?;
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
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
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
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;

        let mut notes = Vec::new();
        let mut attachments = Vec::new();
        let mut deleted_attachments = Vec::new();
        let mut groups = Vec::new();

        if since <= 0 {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {NOTE_COLUMNS} FROM notes WHERE user_id = ?1"
                ))
                .map_err(|e| StoreError::Database(e.to_string()))?;
            let rows = stmt
                .query_map(params![user_id.to_string()], row_to_note)
                .map_err(|e| StoreError::Database(e.to_string()))?;
            for row in rows {
                notes.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
            }
            let mut stmt = conn
                .prepare(
                    "SELECT id, note_id, filename, mime, sha256, created_at FROM attachments
                     WHERE user_id = ?1 AND deleted = 0",
                )
                .map_err(|e| StoreError::Database(e.to_string()))?;
            let rows = stmt
                .query_map(params![user_id.to_string()], row_to_attachment)
                .map_err(|e| StoreError::Database(e.to_string()))?;
            for row in rows {
                attachments.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
            }
            let mut stmt = conn
                .prepare("SELECT name, deleted, updated_at FROM groups WHERE user_id = ?1")
                .map_err(|e| StoreError::Database(e.to_string()))?;
            let rows = stmt
                .query_map(params![user_id.to_string()], row_to_group)
                .map_err(|e| StoreError::Database(e.to_string()))?;
            for row in rows {
                groups.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
            }
            return Ok(PullData {
                cursor,
                notes,
                attachments,
                deleted_attachments,
                groups,
            });
        }

        let mut stmt = conn
            .prepare("SELECT kind, entity_id FROM changes WHERE user_id = ?1 AND seq > ?2 ORDER BY seq ASC")
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![user_id.to_string(), since], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut note_ids = Vec::new();
        let mut att_ids = Vec::new();
        let mut deleted_att_ids = Vec::new();
        let mut group_names = Vec::new();
        for row in rows {
            let (kind, entity_id) = row.map_err(|e| StoreError::Database(e.to_string()))?;
            match kind.as_str() {
                "note" => note_ids.push(entity_id),
                "attachment" => att_ids.push(entity_id),
                "attachment_deleted" => deleted_att_ids.push(entity_id),
                "group" => group_names.push(entity_id),
                _ => {}
            }
        }
        drop(stmt);
        note_ids.sort();
        note_ids.dedup();
        att_ids.sort();
        att_ids.dedup();
        deleted_att_ids.sort();
        deleted_att_ids.dedup();
        group_names.sort();
        group_names.dedup();

        for id in note_ids {
            if let Some(note) = conn
                .query_row(
                    &format!("SELECT {NOTE_COLUMNS} FROM notes WHERE user_id = ?1 AND id = ?2"),
                    params![user_id.to_string(), id],
                    row_to_note,
                )
                .optional()
                .map_err(|e| StoreError::Database(e.to_string()))?
            {
                notes.push(note);
            }
        }
        for id in att_ids {
            if let Some(att) = conn
                .query_row(
                    "SELECT id, note_id, filename, mime, sha256, created_at FROM attachments
                     WHERE user_id = ?1 AND id = ?2 AND deleted = 0",
                    params![user_id.to_string(), id],
                    row_to_attachment,
                )
                .optional()
                .map_err(|e| StoreError::Database(e.to_string()))?
            {
                attachments.push(att);
            }
        }
        for id in deleted_att_ids {
            if let Ok(uuid) = Uuid::parse_str(&id) {
                deleted_attachments.push(uuid);
            }
        }
        for name in group_names {
            if let Some(group) = conn
                .query_row(
                    "SELECT name, deleted, updated_at FROM groups WHERE user_id = ?1 AND name = ?2",
                    params![user_id.to_string(), name],
                    row_to_group,
                )
                .optional()
                .map_err(|e| StoreError::Database(e.to_string()))?
            {
                groups.push(group);
            }
        }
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

const NOTE_COLUMNS: &str = "id, title, body, color, opacity, pinned, collapsed, created_at, updated_at, revision, deleted_at, group_name, readonly, sort_order, purged_at";

fn parse_dt(s: &str) -> Result<DateTime<Utc>, StoreError> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| StoreError::Invalid(format!("bad datetime: {e}")))
}

fn parse_color(s: &str) -> Result<NoteColor, StoreError> {
    match s {
        "yellow" => Ok(NoteColor::Yellow),
        "blue" => Ok(NoteColor::Blue),
        "pink" => Ok(NoteColor::Pink),
        "green" => Ok(NoteColor::Green),
        "gray" => Ok(NoteColor::Gray),
        other => {
            let hex = other.strip_prefix('#').unwrap_or("");
            if hex.len() != 6 {
                return Err(StoreError::Invalid(format!("unknown color: {other}")));
            }
            let r = u8::from_str_radix(&hex[0..2], 16)
                .map_err(|e| StoreError::Invalid(e.to_string()))?;
            let g = u8::from_str_radix(&hex[2..4], 16)
                .map_err(|e| StoreError::Invalid(e.to_string()))?;
            let b = u8::from_str_radix(&hex[4..6], 16)
                .map_err(|e| StoreError::Invalid(e.to_string()))?;
            Ok(NoteColor::Custom(r, g, b))
        }
    }
}

fn color_str(c: NoteColor) -> String {
    match c {
        NoteColor::Yellow => "yellow".into(),
        NoteColor::Blue => "blue".into(),
        NoteColor::Pink => "pink".into(),
        NoteColor::Green => "green".into(),
        NoteColor::Gray => "gray".into(),
        NoteColor::Custom(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

fn row_to_note(row: &rusqlite::Row<'_>) -> Result<Note, rusqlite::Error> {
    let parse_uuid = |idx: usize| -> Result<Uuid, rusqlite::Error> {
        Uuid::parse_str(&row.get::<_, String>(idx)?).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })
    };
    let parse_time = |idx: usize| -> Result<DateTime<Utc>, rusqlite::Error> {
        parse_dt(&row.get::<_, String>(idx)?).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })
    };
    let deleted: Option<String> = row.get(10)?;
    let purged: Option<String> = row.get(14)?;
    Ok(Note {
        id: parse_uuid(0)?,
        title: row.get(1)?,
        body: row.get(2)?,
        color: parse_color(&row.get::<_, String>(3)?).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })?,
        opacity: row.get(4)?,
        pinned: row.get::<_, i64>(5)? != 0,
        collapsed: row.get::<_, i64>(6)? != 0,
        created_at: parse_time(7)?,
        updated_at: parse_time(8)?,
        revision: row.get::<_, i64>(9)? as u64,
        deleted_at: match deleted {
            Some(s) => Some(parse_dt(&s).map_err(|e| {
                rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    e.to_string(),
                )))
            })?),
            None => None,
        },
        group_name: row.get(11)?,
        readonly: row.get::<_, i64>(12)? != 0,
        sort_order: row.get(13)?,
        purged_at: match purged {
            Some(s) => Some(parse_dt(&s).map_err(|e| {
                rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    e.to_string(),
                )))
            })?),
            None => None,
        },
    })
}

fn row_to_attachment(row: &rusqlite::Row<'_>) -> Result<Attachment, rusqlite::Error> {
    let id = Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            e.to_string(),
        )))
    })?;
    let note_id = Uuid::parse_str(&row.get::<_, String>(1)?).map_err(|e| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            e.to_string(),
        )))
    })?;
    Ok(Attachment {
        id,
        note_id,
        filename: row.get(2)?,
        mime: row.get(3)?,
        sha256: row.get(4)?,
        relative_path: format!("attachments/{note_id}/{id}"),
        created_at: parse_dt(&row.get::<_, String>(5)?).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })?,
    })
}

fn row_to_group(row: &rusqlite::Row<'_>) -> Result<GroupRecord, rusqlite::Error> {
    Ok(GroupRecord {
        name: row.get(0)?,
        deleted: row.get::<_, i64>(1)? != 0,
        updated_at: parse_dt(&row.get::<_, String>(2)?).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })?,
    })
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
