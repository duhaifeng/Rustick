//! rustick-store 和 rustick-server 共用的 SQLite 错误与行转换，需要开启 `sqlite` 特性。

use std::str::FromStr;

use rusqlite::types::Type;
use rusqlite::{ErrorCode, Row};

use crate::model::{Attachment, Note};
use crate::store::StoreError;
use crate::sync::GroupRecord;

pub const NOTE_COLUMNS: &str = "id, title, body, color, opacity, pinned, collapsed, created_at, updated_at, revision, deleted_at, group_name, readonly, sort_order, purged_at";
pub const ATTACHMENT_COLUMNS: &str = "id, note_id, filename, mime, sha256, created_at";
pub const GROUP_COLUMNS: &str = "name, deleted, updated_at";

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        match err.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                Self::Corrupt(err.to_string())
            }
            _ => Self::Database(err.to_string()),
        }
    }
}

/// 读取以文本保存的列：ID、时间、颜色。
pub fn parse_column<T>(row: &Row<'_>, index: usize) -> rusqlite::Result<T>
where
    T: FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    row.get::<_, String>(index)?
        .parse()
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(e)))
}

fn parse_optional_column<T>(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<T>>
where
    T: FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    match row.get::<_, Option<String>>(index)? {
        Some(_) => parse_column(row, index).map(Some),
        None => Ok(None),
    }
}

/// 列顺序见 `NOTE_COLUMNS`。
pub fn row_to_note(row: &Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: parse_column(row, 0)?,
        title: row.get(1)?,
        body: row.get(2)?,
        color: parse_column(row, 3)?,
        opacity: row.get(4)?,
        pinned: row.get(5)?,
        collapsed: row.get(6)?,
        created_at: parse_column(row, 7)?,
        updated_at: parse_column(row, 8)?,
        revision: row.get::<_, i64>(9)? as u64,
        deleted_at: parse_optional_column(row, 10)?,
        group_name: row.get(11)?,
        readonly: row.get(12)?,
        sort_order: row.get(13)?,
        purged_at: parse_optional_column(row, 14)?,
    })
}

/// 列顺序见 `ATTACHMENT_COLUMNS`，`relative_path` 按统一规则生成。
pub fn row_to_attachment(row: &Row<'_>) -> rusqlite::Result<Attachment> {
    let id = parse_column(row, 0)?;
    let note_id = parse_column(row, 1)?;
    Ok(Attachment {
        id,
        note_id,
        filename: row.get(2)?,
        mime: row.get(3)?,
        sha256: row.get(4)?,
        relative_path: format!("attachments/{note_id}/{id}"),
        created_at: parse_column(row, 5)?,
    })
}

/// 列顺序见 `GROUP_COLUMNS`。
pub fn row_to_group(row: &Row<'_>) -> rusqlite::Result<GroupRecord> {
    Ok(GroupRecord {
        name: row.get(0)?,
        deleted: row.get(1)?,
        updated_at: parse_column(row, 2)?,
    })
}
