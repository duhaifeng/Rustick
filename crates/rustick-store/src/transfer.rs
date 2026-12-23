use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use rustick_core::{Attachment, Note, NoteStore, StoreError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::SqliteStore;

const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    pub skipped: usize,
}

#[derive(Serialize, Deserialize)]
struct Bundle {
    version: u32,
    notes: Vec<Note>,
    attachments: Vec<Attachment>,
}

fn zip_options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

fn io_err(err: impl ToString) -> StoreError {
    StoreError::Io(err.to_string())
}

impl SqliteStore {
    /// 导出未删除便签及其图片到 zip。返回便签张数。
    pub fn export_notes_zip(&self, path: &Path) -> Result<usize, StoreError> {
        // rustick-core/src/store.rs NoteStore::list_notes
        let notes = self.list_notes()?;
        let mut attachments = Vec::new();
        let mut files = Vec::new();
        for note in &notes {
            // rustick-core/src/store.rs NoteStore::list_attachments
            for att in self.list_attachments(note.id)? {
                let abs = self.attachment_absolute_path(&att);
                let Ok(bytes) = std::fs::read(&abs) else {
                    continue;
                };
                files.push((format!("attachments/{}/{}", note.id, att.id), bytes));
                attachments.push(att);
            }
        }
        let json = serde_json::to_vec_pretty(&Bundle {
            version: FORMAT_VERSION,
            notes: notes.clone(),
            attachments,
        })
        .map_err(|e| StoreError::Invalid(e.to_string()))?;

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(io_err)?;
            }
        }
        let file = File::create(path).map_err(io_err)?;
        let mut zip = ZipWriter::new(file);
        zip.start_file("manifest.json", zip_options())
            .map_err(io_err)?;
        zip.write_all(&json).map_err(io_err)?;
        for (name, bytes) in &files {
            zip.start_file(name.as_str(), zip_options())
                .map_err(io_err)?;
            zip.write_all(bytes).map_err(io_err)?;
        }
        zip.finish().map_err(io_err)?;
        Ok(notes.len())
    }

    /// 从 zip 导入便签。本地已有相同便签 ID（含已删除）时跳过，不覆盖。
    pub fn import_notes_zip(&self, path: &Path) -> Result<ImportReport, StoreError> {
        let file = File::open(path).map_err(io_err)?;
        let mut archive = ZipArchive::new(file).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let bundle: Bundle = {
            let bytes = read_entry(&mut archive, "manifest.json")?;
            serde_json::from_slice(&bytes).map_err(|e| StoreError::Invalid(e.to_string()))?
        };
        if bundle.version != FORMAT_VERSION {
            return Err(StoreError::Invalid(format!(
                "unsupported export version: {}",
                bundle.version
            )));
        }

        let mut imported_ids = HashSet::<Uuid>::new();
        let mut imported = 0;
        let mut skipped = 0;
        for note in bundle.notes {
            // rustick-core/src/store.rs NoteStore::get_note
            if self.get_note(note.id)?.is_some() {
                skipped += 1;
                continue;
            }
            // rustick-core/src/store.rs NoteStore::upsert_note
            self.upsert_note(&note)?;
            imported_ids.insert(note.id);
            imported += 1;
        }

        for att in bundle.attachments {
            if !imported_ids.contains(&att.note_id) {
                continue;
            }
            let name = format!("attachments/{}/{}", att.note_id, att.id);
            let Some(bytes) = read_entry_optional(&mut archive, &name)? else {
                continue;
            };
            // rustick-store/src/sqlite.rs SqliteStore::put_attachment
            self.put_attachment(&att, &bytes)?;
        }

        Ok(ImportReport { imported, skipped })
    }
}

fn read_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>, StoreError> {
    match read_entry_optional(archive, name)? {
        Some(bytes) => Ok(bytes),
        None => Err(StoreError::Invalid(format!("missing {name} in archive"))),
    }
}

fn read_entry_optional(
    archive: &mut ZipArchive<File>,
    name: &str,
) -> Result<Option<Vec<u8>>, StoreError> {
    let mut entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(err) => return Err(StoreError::Invalid(err.to_string())),
    };
    let mut buf = Vec::new();
    entry.read_to_end(&mut buf).map_err(io_err)?;
    Ok(Some(buf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustick_core::{NoteColor, NoteStore};

    fn temp_store() -> (tempfile::TempDir, SqliteStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(&dir.path().join("t.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn export_import_dedup_by_note_id() {
        let (dir, src) = temp_store();
        let mut first = Note::new("甲");
        first.body = "正文甲".into();
        first.group_name = "工作".into();
        first.color = NoteColor::Blue;
        src.upsert_note(&first).unwrap();
        let att = src
            .add_attachment(first.id, "a.png", "image/png", b"\x89PNG-data")
            .unwrap();
        first.body = Note::attachment_markdown(att.id, "a.png");
        src.upsert_note(&first).unwrap();

        let mut second = Note::new("乙");
        second.body = "正文乙".into();
        src.upsert_note(&second).unwrap();

        let zip_path = dir.path().join("notes.zip");
        assert_eq!(src.export_notes_zip(&zip_path).unwrap(), 2);

        let (_dst_dir, dst) = temp_store();
        let report = dst.import_notes_zip(&zip_path).unwrap();
        assert_eq!(report.imported, 2);
        assert_eq!(report.skipped, 0);

        let loaded = dst.get_note(first.id).unwrap().unwrap();
        assert_eq!(loaded.title, "甲");
        assert_eq!(loaded.group_name, "工作");
        assert_eq!(loaded.color, NoteColor::Blue);
        assert!(loaded.body.contains(&att.id.to_string()));
        let atts = dst.list_attachments(first.id).unwrap();
        assert_eq!(atts.len(), 1);
        assert_eq!(atts[0].id, att.id);
        let bytes = std::fs::read(dst.attachment_absolute_path(&atts[0])).unwrap();
        assert_eq!(bytes, b"\x89PNG-data");
        assert_eq!(dst.get_note(second.id).unwrap().unwrap().body, "正文乙");

        let again = dst.import_notes_zip(&zip_path).unwrap();
        assert_eq!(again.imported, 0);
        assert_eq!(again.skipped, 2);
        assert_eq!(dst.list_notes().unwrap().len(), 2);
        assert_eq!(dst.list_attachments(first.id).unwrap().len(), 1);

        let mut changed = dst.get_note(second.id).unwrap().unwrap();
        changed.title = "已改".into();
        dst.upsert_note(&changed).unwrap();
        let third = dst.import_notes_zip(&zip_path).unwrap();
        assert_eq!(third.imported, 0);
        assert_eq!(third.skipped, 2);
        assert_eq!(dst.get_note(second.id).unwrap().unwrap().title, "已改");

        let (_partial_dir, partial) = temp_store();
        partial.upsert_note(&second).unwrap();
        let partial_report = partial.import_notes_zip(&zip_path).unwrap();
        assert_eq!(partial_report.imported, 1);
        assert_eq!(partial_report.skipped, 1);
        assert_eq!(partial.get_note(second.id).unwrap().unwrap().title, "乙");
        assert!(partial.get_note(first.id).unwrap().is_some());
    }

    #[test]
    fn import_skips_soft_deleted_note_id() {
        let (dir, src) = temp_store();
        let note = Note::new("删过");
        src.upsert_note(&note).unwrap();
        let zip_path = dir.path().join("n.zip");
        src.export_notes_zip(&zip_path).unwrap();

        let (_dir, dst) = temp_store();
        dst.upsert_note(&note).unwrap();
        dst.soft_delete_note(note.id).unwrap();
        let report = dst.import_notes_zip(&zip_path).unwrap();
        assert_eq!(report.imported, 0);
        assert_eq!(report.skipped, 1);
        assert!(dst.list_notes().unwrap().is_empty());
        assert!(dst.get_note(note.id).unwrap().unwrap().is_deleted());
    }
}
