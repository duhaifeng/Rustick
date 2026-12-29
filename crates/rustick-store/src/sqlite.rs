use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use rustick_core::{
    AppSettings, Attachment, GroupRecord, Note, NoteColor, NoteStore, NoteSyncState, StoreError,
    SyncMeta, WindowState,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::paths::attachments_dir;
use crate::secrets;

pub struct SqliteStore {
    conn: Mutex<Connection>,
    data_dir: PathBuf,
    db_path: PathBuf,
}

impl SqliteStore {
    pub fn open(db_path: &Path) -> Result<Self, StoreError> {
        let data_dir = db_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&data_dir).map_err(|e| StoreError::Io(e.to_string()))?;
        fs::create_dir_all(attachments_dir(&data_dir))
            .map_err(|e| StoreError::Io(e.to_string()))?;

        let conn = Connection::open(db_path).map_err(|e| StoreError::Database(e.to_string()))?;
        // SQLite 打开时不读文件，库损坏要到第一次读取才会报错，所以这里顺带读一次表结构。
        conn.pragma_update(None, "journal_mode", "WAL")
            .and_then(|_| {
                conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .map_err(|e| match e.sqlite_error_code() {
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                    StoreError::Corrupt(e.to_string())
                }
                _ => StoreError::Database(e.to_string()),
            })?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))
            .map_err(|e| StoreError::Database(e.to_string()))?;

        let store = Self {
            conn: Mutex::new(conn),
            data_dir,
            db_path: db_path.to_path_buf(),
        };
        store.migrate()?;
        store.ensure_settings()?;
        Ok(store)
    }

    /// 只在应用启动时调用：库损坏就改名备份并新建，返回备份路径。
    /// 其他错误（权限、占用等）原样返回，不动原文件。
    pub fn open_or_recover(db_path: &Path) -> Result<(Self, Option<PathBuf>), StoreError> {
        match Self::open(db_path) {
            Err(StoreError::Corrupt(_)) => {}
            other => return other.map(|store| (store, None)),
        }
        let backup = db_path.with_extension(format!(
            "db.corrupt-{}",
            Utc::now().format("%Y%m%d%H%M%S")
        ));
        fs::rename(db_path, &backup).map_err(|e| StoreError::Io(e.to_string()))?;
        // WAL 里可能还有没合并的内容，要跟着备份走，也不能留给新库。
        for suffix in ["-wal", "-shm"] {
            let mut from = db_path.as_os_str().to_owned();
            from.push(suffix);
            let mut to = backup.as_os_str().to_owned();
            to.push(suffix);
            if Path::new(&from).exists() {
                fs::rename(&from, &to).map_err(|e| StoreError::Io(e.to_string()))?;
            }
        }
        Ok((Self::open(db_path)?, Some(backup)))
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn migrate(&self) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS notes (
                id TEXT PRIMARY KEY NOT NULL,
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
                group_name TEXT NOT NULL DEFAULT '',
                readonly INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                purged_at TEXT
            );

            CREATE TABLE IF NOT EXISTS attachments (
                id TEXT PRIMARY KEY NOT NULL,
                note_id TEXT NOT NULL,
                filename TEXT NOT NULL,
                mime TEXT NOT NULL,
                sha256 TEXT NOT NULL,
                relative_path TEXT NOT NULL,
                created_at TEXT NOT NULL,
                FOREIGN KEY(note_id) REFERENCES notes(id)
            );

            CREATE TABLE IF NOT EXISTS window_state (
                note_id TEXT PRIMARY KEY NOT NULL,
                pos_x REAL NOT NULL,
                pos_y REAL NOT NULL,
                width REAL NOT NULL,
                height REAL NOT NULL,
                open INTEGER NOT NULL,
                FOREIGN KEY(note_id) REFERENCES notes(id)
            );

            CREATE TABLE IF NOT EXISTS settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                device_id TEXT NOT NULL,
                server_url TEXT NOT NULL,
                username TEXT NOT NULL,
                password TEXT NOT NULL,
                font_family TEXT NOT NULL DEFAULT '',
                font_size REAL NOT NULL DEFAULT 15,
                line_height REAL NOT NULL DEFAULT 1.4,
                language TEXT NOT NULL DEFAULT '',
                theme TEXT NOT NULL DEFAULT 'light'
            );

            CREATE TABLE IF NOT EXISTS groups (
                name TEXT PRIMARY KEY NOT NULL,
                updated_at TEXT NOT NULL DEFAULT '',
                deleted INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS sync_meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                cursor INTEGER NOT NULL DEFAULT 0,
                last_sync_at TEXT,
                token TEXT NOT NULL DEFAULT '',
                username TEXT NOT NULL DEFAULT '',
                server_url TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS note_sync (
                note_id TEXT PRIMARY KEY NOT NULL,
                synced_revision INTEGER NOT NULL,
                synced_fingerprint TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS deleted_attachments (
                id TEXT PRIMARY KEY NOT NULL
            );
            "#,
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut info = conn
            .prepare("PRAGMA table_info(notes)")
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let names = info
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut has_group = false;
        let mut has_readonly = false;
        let mut has_sort_order = false;
        let mut has_purged_at = false;
        for name in names {
            match name.map_err(|e| StoreError::Database(e.to_string()))?.as_str() {
                "group_name" => has_group = true,
                "readonly" => has_readonly = true,
                "sort_order" => has_sort_order = true,
                "purged_at" => has_purged_at = true,
                _ => {}
            }
        }
        drop(info);
        if !has_group {
            conn.execute(
                "ALTER TABLE notes ADD COLUMN group_name TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_readonly {
            conn.execute(
                "ALTER TABLE notes ADD COLUMN readonly INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_sort_order {
            conn.execute(
                "ALTER TABLE notes ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
            // 旧列表按更新时间倒序，迁移后保持同一分组内的原顺序。
            conn.execute(
                "UPDATE notes SET sort_order = (
                    SELECT COUNT(*) FROM notes AS other
                    WHERE other.deleted_at IS NULL
                      AND other.group_name = notes.group_name
                      AND (
                        other.updated_at > notes.updated_at
                        OR (other.updated_at = notes.updated_at AND other.id > notes.id)
                      )
                 )
                 WHERE deleted_at IS NULL",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_purged_at {
            conn.execute("ALTER TABLE notes ADD COLUMN purged_at TEXT", [])
                .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        let mut group_info = conn
            .prepare("PRAGMA table_info(groups)")
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let group_cols = group_info
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut has_group_updated = false;
        let mut has_group_deleted = false;
        for col in group_cols {
            match col.map_err(|e| StoreError::Database(e.to_string()))?.as_str() {
                "updated_at" => has_group_updated = true,
                "deleted" => has_group_deleted = true,
                _ => {}
            }
        }
        drop(group_info);
        if !has_group_updated {
            conn.execute(
                "ALTER TABLE groups ADD COLUMN updated_at TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_group_deleted {
            conn.execute(
                "ALTER TABLE groups ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        conn.execute(
            "UPDATE groups SET updated_at = ?1 WHERE updated_at = ''",
            params![Utc::now().to_rfc3339()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut settings_info = conn
            .prepare("PRAGMA table_info(settings)")
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let setting_cols = settings_info
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut has_font_family = false;
        let mut has_font_size = false;
        let mut has_line_height = false;
        let mut has_language = false;
        let mut has_theme = false;
        for col in setting_cols {
            match col.map_err(|e| StoreError::Database(e.to_string()))?.as_str() {
                "font_family" => has_font_family = true,
                "font_size" => has_font_size = true,
                "line_height" => has_line_height = true,
                "language" => has_language = true,
                "theme" => has_theme = true,
                _ => {}
            }
        }
        drop(settings_info);
        if !has_font_family {
            conn.execute(
                "ALTER TABLE settings ADD COLUMN font_family TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_font_size {
            conn.execute(
                "ALTER TABLE settings ADD COLUMN font_size REAL NOT NULL DEFAULT 15",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_line_height {
            conn.execute(
                "ALTER TABLE settings ADD COLUMN line_height REAL NOT NULL DEFAULT 1.4",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_language {
            conn.execute(
                "ALTER TABLE settings ADD COLUMN language TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        if !has_theme {
            conn.execute(
                "ALTER TABLE settings ADD COLUMN theme TEXT NOT NULL DEFAULT 'light'",
                [],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        // 旧库里分组只写在便签上，启动时补进 groups。
        conn.execute(
            "INSERT OR IGNORE INTO groups (name, updated_at, deleted)
             SELECT DISTINCT group_name, ?1, 0 FROM notes
             WHERE deleted_at IS NULL AND purged_at IS NULL AND group_name <> ''",
            params![Utc::now().to_rfc3339()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT OR IGNORE INTO sync_meta (id, cursor, token, username, server_url)
             VALUES (1, 0, '', '', '')",
            [],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_groups(&self) -> Result<Vec<String>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT name FROM groups WHERE deleted = 0 ORDER BY name COLLATE NOCASE")
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn rename_group(&self, old: &str, new: &str) -> Result<(), StoreError> {
        if old == new || new.is_empty() {
            return Ok(());
        }
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO groups (name, updated_at, deleted) VALUES (?1, ?2, 0)
             ON CONFLICT(name) DO UPDATE SET updated_at = excluded.updated_at, deleted = 0",
            params![new, now],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        tx.execute(
            "UPDATE notes SET group_name = ?1, revision = revision + 1, updated_at = ?2
             WHERE group_name = ?3 AND purged_at IS NULL",
            params![new, now, old],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        tx.execute(
            "UPDATE groups SET deleted = 1, updated_at = ?1 WHERE name = ?2",
            params![now, old],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        tx.commit()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_group(&self, name: &str) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "UPDATE groups SET deleted = 1, updated_at = ?1 WHERE name = ?2",
            params![Utc::now().to_rfc3339(), name],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    /// 新便签或刚换组的便签放到该分组最前面。
    pub fn prepend_sort_order(&self, group: &str) -> Result<i64, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let min: Option<i64> = conn
            .query_row(
                "SELECT MIN(sort_order) FROM notes WHERE deleted_at IS NULL AND group_name = ?1",
                params![group],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(min.map(|value| value - 1).unwrap_or(0))
    }

    /// 把便签插到同组 `before` 前面；`before` 为空则放到组尾。
    pub fn reorder_note(&self, id: Uuid, before: Option<Uuid>) -> Result<(), StoreError> {
        let Some(note) = self.get_note(id)? else {
            return Err(StoreError::NotFound(id.to_string()));
        };
        if note.is_deleted() {
            return Ok(());
        }
        let mut ids: Vec<Uuid> = self
            .list_notes()?
            .into_iter()
            .filter(|item| item.group_name == note.group_name)
            .map(|item| item.id)
            .collect();
        ids.retain(|item| *item != id);
        let index = before
            .and_then(|target| ids.iter().position(|item| *item == target))
            .unwrap_or(ids.len());
        ids.insert(index, id);

        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let now = Utc::now().to_rfc3339();
        for (order, note_id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE notes SET sort_order = ?1, revision = revision + 1, updated_at = ?2 WHERE id = ?3",
                params![order as i64, now, note_id.to_string()],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_notes_for_sync(&self) -> Result<Vec<Note>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare(&format!("SELECT {NOTE_COLUMNS} FROM notes"))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_note)
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn list_groups_for_sync(&self) -> Result<Vec<GroupRecord>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT name, deleted, updated_at FROM groups")
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let deleted: i64 = row.get(1)?;
                let updated: String = row.get(2)?;
                Ok((row.get::<_, String>(0)?, deleted, updated))
            })
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            let (name, deleted, updated) = row.map_err(|e| StoreError::Database(e.to_string()))?;
            let updated_at = if updated.is_empty() {
                Utc::now()
            } else {
                parse_dt(&updated)?
            };
            out.push(GroupRecord {
                name,
                deleted: deleted != 0,
                updated_at,
            });
        }
        Ok(out)
    }

    pub fn apply_group_record(&self, group: &GroupRecord) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO groups (name, updated_at, deleted) VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET
               updated_at = excluded.updated_at,
               deleted = excluded.deleted",
            params![
                group.name,
                group.updated_at.to_rfc3339(),
                group.deleted as i64
            ],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_all_attachments(&self) -> Result<Vec<Attachment>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, note_id, filename, mime, sha256, relative_path, created_at FROM attachments",
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Attachment {
                    id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                    note_id: Uuid::parse_str(&row.get::<_, String>(1)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                    filename: row.get(2)?,
                    mime: row.get(3)?,
                    sha256: row.get(4)?,
                    relative_path: row.get(5)?,
                    created_at: parse_dt(&row.get::<_, String>(6)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                })
            })
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn get_attachment(&self, id: Uuid) -> Result<Option<Attachment>, StoreError> {
        Ok(self
            .list_all_attachments()?
            .into_iter()
            .find(|att| att.id == id))
    }

    pub fn read_attachment_bytes(&self, attachment: &Attachment) -> Result<Vec<u8>, StoreError> {
        fs::read(self.attachment_absolute_path(attachment)).map_err(|e| StoreError::Io(e.to_string()))
    }

    pub fn get_sync_meta(&self) -> Result<SyncMeta, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.query_row(
            "SELECT cursor, last_sync_at, token, username, server_url FROM sync_meta WHERE id = 1",
            [],
            |row| {
                let last: Option<String> = row.get(1)?;
                Ok(SyncMeta {
                    cursor: row.get(0)?,
                    last_sync_at: last.and_then(|s| parse_dt(&s).ok()),
                    token: row.get(2)?,
                    username: row.get(3)?,
                    server_url: row.get(4)?,
                })
            },
        )
        .map_err(|e| StoreError::Database(e.to_string()))
    }

    pub fn save_sync_meta(&self, meta: &SyncMeta) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO sync_meta (id, cursor, last_sync_at, token, username, server_url)
             VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               cursor = excluded.cursor,
               last_sync_at = excluded.last_sync_at,
               token = excluded.token,
               username = excluded.username,
               server_url = excluded.server_url",
            params![
                meta.cursor,
                meta.last_sync_at.map(|d| d.to_rfc3339()),
                meta.token,
                meta.username,
                meta.server_url,
            ],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn get_note_sync(&self, id: Uuid) -> Result<Option<NoteSyncState>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.query_row(
            "SELECT note_id, synced_revision, synced_fingerprint FROM note_sync WHERE note_id = ?1",
            params![id.to_string()],
            |row| {
                Ok(NoteSyncState {
                    note_id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                    synced_revision: row.get::<_, i64>(1)? as u64,
                    synced_fingerprint: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(|e| StoreError::Database(e.to_string()))
    }

    pub fn mark_note_synced(&self, note: &Note) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO note_sync (note_id, synced_revision, synced_fingerprint)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(note_id) DO UPDATE SET
               synced_revision = excluded.synced_revision,
               synced_fingerprint = excluded.synced_fingerprint",
            params![
                note.id.to_string(),
                note.revision as i64,
                note.sync_fingerprint()
            ],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn note_is_dirty(&self, note: &Note) -> Result<bool, StoreError> {
        match self.get_note_sync(note.id)? {
            Some(state) => Ok(state.synced_fingerprint != note.sync_fingerprint()),
            None => Ok(true),
        }
    }

    /// 换服务器或账号后，之前的同步记录不再有效，全部便签要重新比对上传。
    pub fn clear_note_sync(&self) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute("DELETE FROM note_sync", [])
            .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    /// 本机删掉、还没通知服务器的附件。
    pub fn list_deleted_attachments(&self) -> Result<Vec<Uuid>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare("SELECT id FROM deleted_attachments")
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            let id = row.map_err(|e| StoreError::Database(e.to_string()))?;
            out.push(Uuid::parse_str(&id).map_err(|e| StoreError::Invalid(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn clear_deleted_attachment(&self, id: Uuid) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "DELETE FROM deleted_attachments WHERE id = ?1",
            params![id.to_string()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    fn ensure_settings(&self) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM settings WHERE id = 1", [], |r| {
                r.get(0)
            })
            .map_err(|e| StoreError::Database(e.to_string()))?;
        if count == 0 {
            let s = AppSettings::default();
            conn.execute(
                "INSERT INTO settings (id, device_id, server_url, username, password) VALUES (1, ?1, ?2, ?3, ?4)",
                params![
                    s.device_id.to_string(),
                    s.server_url,
                    s.username,
                    s.password
                ],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        Ok(())
    }

    /// 按原附件 ID 写入文件和记录。ID 已存在时不覆盖。
    pub fn put_attachment(
        &self,
        attachment: &Attachment,
        bytes: &[u8],
    ) -> Result<bool, StoreError> {
        if self.get_note(attachment.note_id)?.is_none() {
            return Err(StoreError::NotFound(attachment.note_id.to_string()));
        }
        {
            let conn = self
                .conn
                .lock()
                .map_err(|e| StoreError::Database(e.to_string()))?;
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM attachments WHERE id = ?1",
                    params![attachment.id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| StoreError::Database(e.to_string()))?;
            if exists.is_some() {
                return Ok(false);
            }
        }

        let mime = if attachment.mime.is_empty() {
            guess_mime(&attachment.filename).to_string()
        } else {
            attachment.mime.clone()
        };
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let sha256 = hex::encode(hasher.finalize());
        let relative_path = format!("attachments/{}/{}", attachment.note_id, attachment.id);
        let abs = self.data_dir.join(&relative_path);
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        fs::write(&abs, bytes).map_err(|e| StoreError::Io(e.to_string()))?;

        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO attachments (id, note_id, filename, mime, sha256, relative_path, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                attachment.id.to_string(),
                attachment.note_id.to_string(),
                attachment.filename,
                mime,
                sha256,
                relative_path,
                attachment.created_at.to_rfc3339(),
            ],
        )
        .map_err(|e| {
            let _ = fs::remove_file(&abs);
            StoreError::Database(e.to_string())
        })?;
        Ok(true)
    }
}

fn parse_color(s: &str) -> Result<NoteColor, StoreError> {
    match s {
        "yellow" => Ok(NoteColor::Yellow),
        "blue" => Ok(NoteColor::Blue),
        "pink" => Ok(NoteColor::Pink),
        "green" => Ok(NoteColor::Green),
        "gray" => Ok(NoteColor::Gray),
        other => parse_hex_color(other)
            .ok_or_else(|| StoreError::Invalid(format!("unknown color: {other}"))),
    }
}

fn parse_hex_color(s: &str) -> Option<NoteColor> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(NoteColor::Custom(r, g, b))
}

fn color_str(c: NoteColor) -> String {
    match c {
        NoteColor::Yellow => "yellow".to_string(),
        NoteColor::Blue => "blue".to_string(),
        NoteColor::Pink => "pink".to_string(),
        NoteColor::Green => "green".to_string(),
        NoteColor::Gray => "gray".to_string(),
        NoteColor::Custom(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

fn parse_dt(s: &str) -> Result<DateTime<Utc>, StoreError> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| StoreError::Invalid(format!("bad datetime: {e}")))
}

fn row_to_note(row: &rusqlite::Row<'_>) -> Result<Note, rusqlite::Error> {
    let color_s: String = row.get(3)?;
    let color = parse_color(&color_s).map_err(|e| {
        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            e.to_string(),
        )))
    })?;
    let created: String = row.get(7)?;
    let updated: String = row.get(8)?;
    let deleted: Option<String> = row.get(10)?;
    Ok(Note {
        id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })?,
        title: row.get(1)?,
        body: row.get(2)?,
        color,
        opacity: row.get(4)?,
        pinned: row.get::<_, i64>(5)? != 0,
        collapsed: row.get::<_, i64>(6)? != 0,
        created_at: parse_dt(&created).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })?,
        updated_at: parse_dt(&updated).map_err(|e| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )))
        })?,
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
        group_name: row.get::<_, String>(11).unwrap_or_default(),
        readonly: row.get::<_, i64>(12).unwrap_or(0) != 0,
        sort_order: row.get::<_, i64>(13).unwrap_or(0),
        purged_at: match row.get::<_, Option<String>>(14).unwrap_or(None) {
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

const NOTE_COLUMNS: &str = "id, title, body, color, opacity, pinned, collapsed, created_at, updated_at, revision, deleted_at, group_name, readonly, sort_order, purged_at";

fn guess_mime(filename: &str) -> &'static str {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

impl NoteStore for SqliteStore {
    fn list_notes(&self) -> Result<Vec<Note>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {NOTE_COLUMNS} FROM notes WHERE deleted_at IS NULL AND purged_at IS NULL
                 ORDER BY sort_order ASC, updated_at DESC"
            ))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_note)
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    fn list_deleted_notes(&self) -> Result<Vec<Note>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {NOTE_COLUMNS} FROM notes WHERE deleted_at IS NOT NULL AND purged_at IS NULL
                 ORDER BY deleted_at DESC"
            ))
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], row_to_note)
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    fn get_note(&self, id: Uuid) -> Result<Option<Note>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.query_row(
            &format!("SELECT {NOTE_COLUMNS} FROM notes WHERE id = ?1"),
            params![id.to_string()],
            row_to_note,
        )
        .optional()
        .map_err(|e| StoreError::Database(e.to_string()))
    }

    fn upsert_note(&self, note: &Note) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        if note.deleted_at.is_none() && note.purged_at.is_none() && !note.group_name.is_empty() {
            conn.execute(
                "INSERT INTO groups (name, updated_at, deleted) VALUES (?1, ?2, 0)
                 ON CONFLICT(name) DO UPDATE SET deleted = 0",
                params![note.group_name, Utc::now().to_rfc3339()],
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        conn.execute(
            "INSERT INTO notes (id, title, body, color, opacity, pinned, collapsed, created_at, updated_at, revision, deleted_at, group_name, readonly, sort_order, purged_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
             ON CONFLICT(id) DO UPDATE SET
               title=excluded.title,
               body=excluded.body,
               color=excluded.color,
               opacity=excluded.opacity,
               pinned=excluded.pinned,
               collapsed=excluded.collapsed,
               updated_at=excluded.updated_at,
               revision=excluded.revision,
               deleted_at=excluded.deleted_at,
               group_name=excluded.group_name,
               readonly=excluded.readonly,
               sort_order=excluded.sort_order,
               purged_at=excluded.purged_at",
            params![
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
        Ok(())
    }

    fn soft_delete_note(&self, id: Uuid) -> Result<(), StoreError> {
        let mut note = self
            .get_note(id)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        note.soft_delete();
        self.upsert_note(&note)?;
        let mut ws = self
            .get_window_state(id)?
            .unwrap_or_else(|| WindowState::default_for(id));
        ws.open = false;
        self.upsert_window_state(&ws)?;
        Ok(())
    }

    fn restore_note(&self, id: Uuid) -> Result<(), StoreError> {
        let mut note = self
            .get_note(id)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        if !note.is_deleted() || note.is_purged() {
            return Err(StoreError::Invalid(id.to_string()));
        }
        note.restore();
        if !note.group_name.is_empty() {
            // rustick-store/src/sqlite.rs SqliteStore::list_groups
            let groups = self.list_groups()?;
            if !groups.iter().any(|name| name == &note.group_name) {
                note.group_name.clear();
            }
        }
        // rustick-core/src/store.rs NoteStore::upsert_note
        self.upsert_note(&note)
    }

    fn purge_note(&self, id: Uuid) -> Result<(), StoreError> {
        let mut note = self
            .get_note(id)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        if !note.is_deleted() {
            return Err(StoreError::Invalid(id.to_string()));
        }
        // rustick-core/src/store.rs NoteStore::list_attachments
        let attachments = self.list_attachments(id)?;
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT OR IGNORE INTO deleted_attachments (id) SELECT id FROM attachments WHERE note_id = ?1",
            params![id.to_string()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "DELETE FROM attachments WHERE note_id = ?1",
            params![id.to_string()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "DELETE FROM window_state WHERE note_id = ?1",
            params![id.to_string()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        drop(conn);
        for att in attachments {
            let abs = self.attachment_absolute_path(&att);
            let _ = fs::remove_file(abs);
        }
        let dir = attachments_dir(&self.data_dir).join(id.to_string());
        let _ = fs::remove_dir(dir);
        note.purge();
        self.upsert_note(&note)
    }

    fn list_attachments(&self, note_id: Uuid) -> Result<Vec<Attachment>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT id, note_id, filename, mime, sha256, relative_path, created_at
                 FROM attachments WHERE note_id = ?1 ORDER BY created_at ASC",
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map(params![note_id.to_string()], |row| {
                Ok(Attachment {
                    id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                    note_id: Uuid::parse_str(&row.get::<_, String>(1)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                    filename: row.get(2)?,
                    mime: row.get(3)?,
                    sha256: row.get(4)?,
                    relative_path: row.get(5)?,
                    created_at: parse_dt(&row.get::<_, String>(6)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                })
            })
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    fn add_attachment(
        &self,
        note_id: Uuid,
        filename: &str,
        mime: &str,
        bytes: &[u8],
    ) -> Result<Attachment, StoreError> {
        if self.get_note(note_id)?.is_none() {
            return Err(StoreError::NotFound(note_id.to_string()));
        }
        let id = Uuid::new_v4();
        let mime = if mime.is_empty() {
            guess_mime(filename)
        } else {
            mime
        };
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        let sha256 = hex::encode(hasher.finalize());
        let relative_path = format!("attachments/{note_id}/{id}");
        let abs = self.data_dir.join(&relative_path);
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        fs::write(&abs, bytes).map_err(|e| StoreError::Io(e.to_string()))?;

        let attachment = Attachment {
            id,
            note_id,
            filename: filename.to_string(),
            mime: mime.to_string(),
            sha256,
            relative_path,
            created_at: Utc::now(),
        };

        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO attachments (id, note_id, filename, mime, sha256, relative_path, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                attachment.id.to_string(),
                attachment.note_id.to_string(),
                attachment.filename,
                attachment.mime,
                attachment.sha256,
                attachment.relative_path,
                attachment.created_at.to_rfc3339(),
            ],
        )
        .map_err(|e| {
            let _ = fs::remove_file(&abs);
            StoreError::Database(e.to_string())
        })?;
        Ok(attachment)
    }

    fn remove_attachment(&self, id: Uuid) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let relative: Option<String> = conn
            .query_row(
                "SELECT relative_path FROM attachments WHERE id = ?1",
                params![id.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let Some(relative) = relative else {
            return Err(StoreError::NotFound(id.to_string()));
        };
        // 记下来等同步时通知服务器，不能靠“本地没有”推断是本机删的。
        conn.execute(
            "INSERT OR IGNORE INTO deleted_attachments (id) VALUES (?1)",
            params![id.to_string()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "DELETE FROM attachments WHERE id = ?1",
            params![id.to_string()],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        drop(conn);
        let abs = self.data_dir.join(relative);
        let _ = fs::remove_file(abs);
        Ok(())
    }

    fn attachment_absolute_path(&self, attachment: &Attachment) -> PathBuf {
        self.data_dir.join(&attachment.relative_path)
    }

    fn get_window_state(&self, note_id: Uuid) -> Result<Option<WindowState>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.query_row(
            "SELECT note_id, pos_x, pos_y, width, height, open FROM window_state WHERE note_id = ?1",
            params![note_id.to_string()],
            |row| {
                Ok(WindowState {
                    note_id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                    pos_x: row.get(1)?,
                    pos_y: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    open: row.get::<_, i64>(5)? != 0,
                })
            },
        )
        .optional()
        .map_err(|e| StoreError::Database(e.to_string()))
    }

    fn upsert_window_state(&self, state: &WindowState) -> Result<(), StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "INSERT INTO window_state (note_id, pos_x, pos_y, width, height, open)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(note_id) DO UPDATE SET
               pos_x=excluded.pos_x,
               pos_y=excluded.pos_y,
               width=excluded.width,
               height=excluded.height,
               open=excluded.open",
            params![
                state.note_id.to_string(),
                state.pos_x,
                state.pos_y,
                state.width,
                state.height,
                state.open as i64,
            ],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }

    fn list_open_windows(&self) -> Result<Vec<WindowState>, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT note_id, pos_x, pos_y, width, height, open FROM window_state WHERE open = 1",
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(WindowState {
                    note_id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            e.to_string(),
                        )))
                    })?,
                    pos_x: row.get(1)?,
                    pos_y: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    open: row.get::<_, i64>(5)? != 0,
                })
            })
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    fn get_settings(&self) -> Result<AppSettings, StoreError> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        let row = conn
            .query_row(
                "SELECT device_id, server_url, username, password, font_family, font_size, language, line_height, theme FROM settings WHERE id = 1",
                [],
                |row| {
                    let mut settings = AppSettings {
                        device_id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|e| {
                            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                e.to_string(),
                            )))
                        })?,
                        server_url: row.get(1)?,
                        username: row.get(2)?,
                        password: String::new(),
                        font_family: row.get(4)?,
                        font_size: row.get(5)?,
                        language: row.get(6)?,
                        line_height: row.get(7)?,
                        theme: row.get(8)?,
                    };
                    settings.clamp_font_size();
                    settings.clamp_line_height();
                    Ok((settings, row.get::<_, String>(3)?))
                },
            )
            .map_err(|e| StoreError::Database(e.to_string()))?;
        drop(conn);
        let (mut settings, sqlite_password) = row;
        settings.password = secrets::load_password(&self.data_dir, &sqlite_password)?;
        if !sqlite_password.is_empty() {
            secrets::store_password(&self.data_dir, &settings.password)?;
            let conn = self
                .conn
                .lock()
                .map_err(|e| StoreError::Database(e.to_string()))?;
            conn.execute("UPDATE settings SET password = '' WHERE id = 1", [])
                .map_err(|e| StoreError::Database(e.to_string()))?;
        }
        Ok(settings)
    }

    fn save_settings(&self, settings: &AppSettings) -> Result<(), StoreError> {
        let mut settings = settings.clone();
        settings.clamp_font_size();
        settings.clamp_line_height();
        secrets::store_password(&self.data_dir, &settings.password)?;
        let conn = self
            .conn
            .lock()
            .map_err(|e| StoreError::Database(e.to_string()))?;
        conn.execute(
            "UPDATE settings SET device_id=?1, server_url=?2, username=?3, password=?4, font_family=?5, font_size=?6, language=?7, line_height=?8, theme=?9 WHERE id=1",
            params![
                settings.device_id.to_string(),
                settings.server_url,
                settings.username,
                "",
                settings.font_family,
                settings.font_size,
                settings.language,
                settings.line_height,
                settings.theme,
            ],
        )
        .map_err(|e| StoreError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustick_core::NoteStore;

    fn temp_store() -> (tempfile::TempDir, SqliteStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(&dir.path().join("t.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn create_and_list_note() {
        let (_dir, store) = temp_store();
        let note = Note::new("hello");
        store.upsert_note(&note).unwrap();
        let list = store.list_notes().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "hello");
    }

    #[test]
    fn soft_delete_hides_from_list() {
        let (_dir, store) = temp_store();
        let note = Note::new("bye");
        store.upsert_note(&note).unwrap();
        store.soft_delete_note(note.id).unwrap();
        assert!(store.list_notes().unwrap().is_empty());
        assert!(store.get_note(note.id).unwrap().unwrap().is_deleted());
    }

    #[test]
    fn deleting_all_notes_keeps_group() {
        let (_dir, store) = temp_store();
        let mut first = Note::new("a");
        first.group_name = "工作".into();
        let mut second = Note::new("b");
        second.group_name = "工作".into();
        store.upsert_note(&first).unwrap();
        store.upsert_note(&second).unwrap();
        assert_eq!(store.list_groups().unwrap(), vec!["工作".to_string()]);

        store.soft_delete_note(first.id).unwrap();
        store.soft_delete_note(second.id).unwrap();
        assert!(store.list_notes().unwrap().is_empty());
        assert_eq!(store.list_groups().unwrap(), vec!["工作".to_string()]);

        store.rename_group("工作", "生活").unwrap();
        assert_eq!(store.list_groups().unwrap(), vec!["生活".to_string()]);

        store.delete_group("生活").unwrap();
        assert!(store.list_groups().unwrap().is_empty());
    }

    #[test]
    fn revision_persists() {
        let (_dir, store) = temp_store();
        let mut note = Note::new("r");
        note.touch();
        store.upsert_note(&note).unwrap();
        let loaded = store.get_note(note.id).unwrap().unwrap();
        assert_eq!(loaded.revision, note.revision);
    }

    #[test]
    fn attachment_roundtrip() {
        let (_dir, store) = temp_store();
        let note = Note::new("img");
        store.upsert_note(&note).unwrap();
        let att = store
            .add_attachment(note.id, "a.png", "image/png", b"\x89PNG")
            .unwrap();
        assert!(store.attachment_absolute_path(&att).exists());
        let list = store.list_attachments(note.id).unwrap();
        assert_eq!(list.len(), 1);
        store.remove_attachment(att.id).unwrap();
        assert!(store.list_attachments(note.id).unwrap().is_empty());
    }

    #[test]
    fn custom_color_roundtrip() {
        let (_dir, store) = temp_store();
        let mut note = Note::new("c");
        note.color = NoteColor::Custom(12, 34, 56);
        store.upsert_note(&note).unwrap();
        let loaded = store.get_note(note.id).unwrap().unwrap();
        assert_eq!(loaded.color, NoteColor::Custom(12, 34, 56));
    }

    #[test]
    fn window_state_roundtrip() {
        let (_dir, store) = temp_store();
        let note = Note::new("w");
        store.upsert_note(&note).unwrap();
        let mut ws = WindowState::default_for(note.id);
        ws.pos_x = 42.0;
        ws.open = true;
        store.upsert_window_state(&ws).unwrap();
        let open = store.list_open_windows().unwrap();
        assert_eq!(open.len(), 1);
        assert!((open[0].pos_x - 42.0).abs() < f32::EPSILON);
    }

    #[test]
    fn readonly_and_sort_order_roundtrip() {
        let (_dir, store) = temp_store();
        let mut first = Note::new("first");
        first.readonly = true;
        first.sort_order = 1;
        let mut second = Note::new("second");
        second.sort_order = 0;
        store.upsert_note(&first).unwrap();
        store.upsert_note(&second).unwrap();

        let loaded = store.get_note(first.id).unwrap().unwrap();
        assert!(loaded.readonly);
        assert_eq!(loaded.sort_order, 1);

        let list = store.list_notes().unwrap();
        assert_eq!(list[0].id, second.id);
        assert_eq!(list[1].id, first.id);
    }

    #[test]
    fn reorder_note_within_group() {
        let (_dir, store) = temp_store();
        let mut a = Note::new("a");
        a.sort_order = 0;
        let mut b = Note::new("b");
        b.sort_order = 1;
        let mut c = Note::new("c");
        c.sort_order = 2;
        store.upsert_note(&a).unwrap();
        store.upsert_note(&b).unwrap();
        store.upsert_note(&c).unwrap();

        store.reorder_note(c.id, Some(a.id)).unwrap();
        let ids: Vec<_> = store.list_notes().unwrap().into_iter().map(|n| n.id).collect();
        assert_eq!(ids, vec![c.id, a.id, b.id]);

        store.reorder_note(c.id, None).unwrap();
        let ids: Vec<_> = store.list_notes().unwrap().into_iter().map(|n| n.id).collect();
        assert_eq!(ids, vec![a.id, b.id, c.id]);
    }

    #[test]
    fn list_deleted_notes_returns_soft_deleted() {
        let (_dir, store) = temp_store();
        let keep = Note::new("keep");
        let gone = Note::new("gone");
        store.upsert_note(&keep).unwrap();
        store.upsert_note(&gone).unwrap();
        store.soft_delete_note(gone.id).unwrap();

        let deleted = store.list_deleted_notes().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].id, gone.id);
        assert!(deleted[0].is_deleted());
        assert_eq!(store.list_notes().unwrap().len(), 1);
    }

    #[test]
    fn restore_note_returns_to_live_list() {
        let (_dir, store) = temp_store();
        let mut note = Note::new("back");
        note.group_name = "工作".into();
        store.upsert_note(&note).unwrap();
        store.soft_delete_note(note.id).unwrap();

        store.restore_note(note.id).unwrap();
        let loaded = store.get_note(note.id).unwrap().unwrap();
        assert!(!loaded.is_deleted());
        assert_eq!(loaded.group_name, "工作");
        assert_eq!(store.list_notes().unwrap().len(), 1);
        assert!(store.list_deleted_notes().unwrap().is_empty());
    }

    #[test]
    fn restore_note_falls_back_when_group_gone() {
        let (_dir, store) = temp_store();
        let mut note = Note::new("orphan");
        note.group_name = "工作".into();
        store.upsert_note(&note).unwrap();
        store.soft_delete_note(note.id).unwrap();
        store.delete_group("工作").unwrap();

        store.restore_note(note.id).unwrap();
        let loaded = store.get_note(note.id).unwrap().unwrap();
        assert!(!loaded.is_deleted());
        assert_eq!(loaded.group_name, "");
    }

    #[test]
    fn purge_note_removes_row_attachments_and_window() {
        let (_dir, store) = temp_store();
        let note = Note::new("purge");
        store.upsert_note(&note).unwrap();
        let att = store
            .add_attachment(note.id, "a.png", "image/png", b"\x89PNG")
            .unwrap();
        let path = store.attachment_absolute_path(&att);
        let mut ws = WindowState::default_for(note.id);
        ws.open = false;
        store.upsert_window_state(&ws).unwrap();
        store.soft_delete_note(note.id).unwrap();

        store.purge_note(note.id).unwrap();
        let tombstone = store.get_note(note.id).unwrap().unwrap();
        assert!(tombstone.is_purged());
        assert!(store.list_attachments(note.id).unwrap().is_empty());
        assert!(store.get_window_state(note.id).unwrap().is_none());
        assert!(!path.exists());
        assert!(store.list_deleted_notes().unwrap().is_empty());
        assert!(store.list_notes().unwrap().is_empty());
    }

    #[test]
    fn corrupt_database_is_backed_up_and_recreated() {
        let dir = tempfile::tempdir().unwrap();
        // 一种是整个文件都不是数据库，一种是文件头正常但表结构页坏了。
        let garbage = dir.path().join("garbage.db");
        fs::write(&garbage, vec![0x5a; 8192]).unwrap();
        let broken = dir.path().join("broken.db");
        drop(SqliteStore::open(&broken).unwrap());
        let mut bytes = fs::read(&broken).unwrap();
        bytes[100..4096].fill(0xff);
        fs::write(&broken, &bytes).unwrap();

        for path in [garbage, broken] {
            let before = fs::read(&path).unwrap();
            // 同步线程也会调用 open，它只能报错，不能挪走界面正在用的库。
            assert!(SqliteStore::open(&path).is_err());
            assert_eq!(fs::read(&path).unwrap(), before);

            let (store, backup) = SqliteStore::open_or_recover(&path).unwrap();
            assert_eq!(fs::read(backup.unwrap()).unwrap(), before);
            store.upsert_note(&Note::new("new")).unwrap();
            drop(store);
            let (store, backup) = SqliteStore::open_or_recover(&path).unwrap();
            assert!(backup.is_none());
            assert_eq!(store.list_notes().unwrap().len(), 1);
        }
    }

    #[test]
    fn unopenable_path_is_not_treated_as_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        fs::create_dir(&path).unwrap();
        assert!(SqliteStore::open_or_recover(&path).is_err());
        assert!(path.is_dir(), "path was moved away");
    }
}
