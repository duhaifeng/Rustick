//! End-to-end smoke of basic note/store behaviors used by the app.
use std::fs;

use rustick_core::{AppSettings, Note, NoteColor, NoteStore, WindowState};
use rustick_store::SqliteStore;

fn open_tmp() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SqliteStore::open(&dir.path().join("rustick.db")).expect("open");
    (dir, store)
}

#[test]
fn smoke_create_edit_search_fields() {
    let (_dir, store) = open_tmp();
    let mut a = Note::new("购物");
    a.body = "牛奶\n- 鸡蛋".into();
    a.color = NoteColor::Pink;
    a.set_opacity(0.55);
    a.pinned = true;
    a.collapsed = true;
    store.upsert_note(&a).unwrap();

    let mut b = Note::new("会议");
    b.body = "周四同步".into();
    b.color = NoteColor::Blue;
    store.upsert_note(&b).unwrap();

    let list = store.list_notes().unwrap();
    assert_eq!(list.len(), 2);

    let loaded = store.get_note(a.id).unwrap().unwrap();
    assert_eq!(loaded.title, "购物");
    assert!(loaded.body.contains("鸡蛋"));
    assert_eq!(loaded.color, NoteColor::Pink);
    assert!((loaded.opacity - 0.55).abs() < f32::EPSILON);
    assert!(loaded.pinned && loaded.collapsed);

    // Search-like filter the manager uses
    let q = "周四";
    let hits: Vec<_> = list
        .into_iter()
        .filter(|n| format!("{} {}", n.title, n.body).contains(q))
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, b.id);
}

#[test]
fn smoke_hide_delete_and_open_windows() {
    let (_dir, store) = open_tmp();
    let note = Note::new("临时");
    store.upsert_note(&note).unwrap();

    let mut ws = WindowState::default_for(note.id);
    ws.open = true;
    ws.pos_x = 200.0;
    ws.pos_y = 100.0;
    store.upsert_window_state(&ws).unwrap();
    assert_eq!(store.list_open_windows().unwrap().len(), 1);

    // Hide (close sticky without delete)
    ws.open = false;
    store.upsert_window_state(&ws).unwrap();
    assert!(store.list_open_windows().unwrap().is_empty());
    assert_eq!(store.list_notes().unwrap().len(), 1);

    // Soft delete
    store.soft_delete_note(note.id).unwrap();
    assert!(store.list_notes().unwrap().is_empty());
    let deleted = store.get_note(note.id).unwrap().unwrap();
    assert!(deleted.is_deleted());
    assert!(deleted.revision >= 2);
}

#[test]
fn smoke_attachment_markdown_and_file() {
    let (dir, store) = open_tmp();
    let mut note = Note::new("带图");
    store.upsert_note(&note).unwrap();

    // Minimal PNG header-ish bytes are fine for storage path
    let png = b"\x89PNG\r\n\x1a\nsmoke";
    let att = store
        .add_attachment(note.id, "shot.png", "image/png", png)
        .unwrap();
    let abs = store.attachment_absolute_path(&att);
    assert!(abs.starts_with(dir.path()));
    assert_eq!(fs::read(&abs).unwrap(), png);

    let md = Note::attachment_markdown(att.id, "shot.png");
    note.body.push_str(&md);
    note.touch();
    store.upsert_note(&note).unwrap();

    let loaded = store.get_note(note.id).unwrap().unwrap();
    assert!(loaded.body.contains(&format!("attachment://{}", att.id)));
    assert_eq!(store.list_attachments(note.id).unwrap().len(), 1);

    store.remove_attachment(att.id).unwrap();
    assert!(!abs.exists());
    assert!(store.list_attachments(note.id).unwrap().is_empty());
}

#[test]
fn smoke_settings_placeholder_roundtrip() {
    let (_dir, store) = open_tmp();
    let mut s = store.get_settings().unwrap();
    assert!(!s.device_id.is_nil());
    assert!((s.line_height - 1.4).abs() < f32::EPSILON);
    s.server_url = "https://sync.example.com".into();
    s.username = "alice".into();
    s.password = "secret".into();
    s.font_family = "songti-sc".into();
    s.font_size = 17.0;
    s.language = "en".into();
    s.line_height = 1.8;
    assert_eq!(s.theme, "light");
    s.theme = "dark".into();
    store.save_settings(&s).unwrap();

    let loaded = store.get_settings().unwrap();
    assert_eq!(loaded.server_url, "https://sync.example.com");
    assert_eq!(loaded.username, "alice");
    assert_eq!(loaded.password, "secret");
    assert_eq!(loaded.device_id, s.device_id);
    assert_eq!(loaded.font_family, "songti-sc");
    assert_eq!(loaded.language, "en");
    assert_eq!(loaded.theme, "dark");
    assert!((loaded.font_size - 17.0).abs() < f32::EPSILON);
    assert!((loaded.line_height - 1.8).abs() < f32::EPSILON);

    // Keep AppSettings constructible for manager UI
    let _ = AppSettings::default();
}

#[test]
fn smoke_old_settings_table_gets_light_theme() {
    let (dir, store) = open_tmp();
    let device_id = store.get_settings().unwrap().device_id;
    drop(store);
    let path = dir.path().join("rustick.db");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("ALTER TABLE settings DROP COLUMN theme", [])
        .unwrap();

    let loaded = SqliteStore::open(&path).unwrap().get_settings().unwrap();
    assert_eq!(loaded.theme, "light");
    assert_eq!(loaded.device_id, device_id);
}

#[test]
fn smoke_autosave_revision_monotonic() {
    let (_dir, store) = open_tmp();
    let mut note = Note::new("草稿");
    store.upsert_note(&note).unwrap();
    let r1 = store.get_note(note.id).unwrap().unwrap().revision;

    note.body = "第一次保存".into();
    note.touch();
    store.upsert_note(&note).unwrap();
    let r2 = store.get_note(note.id).unwrap().unwrap().revision;
    assert!(r2 > r1);

    note.body = "第二次保存".into();
    note.touch();
    store.upsert_note(&note).unwrap();
    let r3 = store.get_note(note.id).unwrap().unwrap().revision;
    assert!(r3 > r2);
}

#[test]
fn smoke_readonly_and_group_order() {
    let (_dir, store) = open_tmp();
    let mut first = Note::new("先");
    first.sort_order = 0;
    first.readonly = true;
    let mut second = Note::new("后");
    second.sort_order = 1;
    store.upsert_note(&first).unwrap();
    store.upsert_note(&second).unwrap();

    let loaded = store.get_note(first.id).unwrap().unwrap();
    assert!(loaded.readonly);

    store.reorder_note(second.id, Some(first.id)).unwrap();
    let list = store.list_notes().unwrap();
    assert_eq!(list[0].id, second.id);
    assert_eq!(list[1].id, first.id);
}
