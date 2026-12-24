use std::time::Duration;

use rustick_core::{Note, NoteStore};
use rustick_store::SqliteStore;
use rustick_sync::{listen_cursors, register, sync_once, SyncConfig};
use uuid::Uuid;

fn start_server() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            rustick_server::run(addr, &data).await.unwrap();
        });
    });
    for _ in 0..50 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    (dir, format!("http://{addr}"))
}

fn open_store() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("rustick.db")).unwrap();
    (dir, store)
}

fn config(url: &str, username: &str) -> SyncConfig {
    SyncConfig {
        server_url: url.to_string(),
        username: username.to_string(),
        password: "secret1".into(),
        token: String::new(),
        device_id: Uuid::new_v4(),
    }
}

#[test]
fn two_clients_sync_note_and_keep_conflict_copy() {
    let (_server_dir, url) = start_server();
    let (_a_dir, store_a) = open_store();
    let (_b_dir, store_b) = open_store();

    let mut cfg_a = config(&url, "alice");
    let auth = register(&cfg_a).unwrap();
    cfg_a.token = auth.token;

    let mut note = Note::new("会议");
    note.body = "初稿".into();
    store_a.upsert_note(&note).unwrap();
    sync_once(&store_a, &cfg_a).unwrap();

    let mut cfg_b = config(&url, "alice");
    cfg_b.password = "secret1".into();
    sync_once(&store_b, &cfg_b).unwrap();
    let loaded = store_b.get_note(note.id).unwrap().unwrap();
    assert_eq!(loaded.body, "初稿");

    let mut local_a = store_a.get_note(note.id).unwrap().unwrap();
    local_a.body = "A 改过".into();
    local_a.touch();
    store_a.upsert_note(&local_a).unwrap();

    let mut local_b = store_b.get_note(note.id).unwrap().unwrap();
    local_b.body = "B 改过".into();
    local_b.touch();
    store_b.upsert_note(&local_b).unwrap();

    sync_once(&store_a, &cfg_a).unwrap();
    let report_b = sync_once(&store_b, &cfg_b).unwrap();
    assert!(report_b.conflicts >= 1);

    let b_notes = store_b.list_notes().unwrap();
    assert!(b_notes.iter().any(|n| n.body == "A 改过"));
    assert!(b_notes.iter().any(|n| n.title.contains("冲突") && n.body == "B 改过"));
}

#[test]
fn accounts_are_isolated() {
    let (_server_dir, url) = start_server();
    let (_a_dir, store_a) = open_store();
    let (_b_dir, store_b) = open_store();

    let mut alice = config(&url, "alice2");
    alice.token = register(&alice).unwrap().token;
    let mut bob = config(&url, "bob2");
    bob.token = register(&bob).unwrap().token;

    let note = Note::new("alice-only");
    store_a.upsert_note(&note).unwrap();
    sync_once(&store_a, &alice).unwrap();
    sync_once(&store_b, &bob).unwrap();
    assert!(store_b.get_note(note.id).unwrap().is_none());
}

#[test]
fn concurrent_clients_do_not_skip_each_others_notes() {
    let (_server_dir, url) = start_server();
    let (_a_dir, store_a) = open_store();
    let (_b_dir, store_b) = open_store();

    let mut cfg = config(&url, "dana");
    cfg.token = register(&cfg).unwrap().token;
    sync_once(&store_a, &cfg).unwrap();
    sync_once(&store_b, &cfg).unwrap();

    let note_a = Note::new("from-a");
    let note_b = Note::new("from-b");
    store_a.upsert_note(&note_a).unwrap();
    store_b.upsert_note(&note_b).unwrap();

    let url_a = url.clone();
    let url_b = url.clone();
    let token = cfg.token.clone();
    let path_a = store_a.db_path().to_path_buf();
    let path_b = store_b.db_path().to_path_buf();
    let handle_a = std::thread::spawn(move || {
        let store = SqliteStore::open(&path_a).unwrap();
        let cfg = SyncConfig {
            server_url: url_a,
            username: "dana".into(),
            password: "secret1".into(),
            token: token.clone(),
            device_id: Uuid::new_v4(),
        };
        sync_once(&store, &cfg).unwrap();
    });
    let token = cfg.token.clone();
    let handle_b = std::thread::spawn(move || {
        let store = SqliteStore::open(&path_b).unwrap();
        let cfg = SyncConfig {
            server_url: url_b,
            username: "dana".into(),
            password: "secret1".into(),
            token,
            device_id: Uuid::new_v4(),
        };
        sync_once(&store, &cfg).unwrap();
    });
    handle_a.join().unwrap();
    handle_b.join().unwrap();

    sync_once(&store_a, &cfg).unwrap();
    sync_once(&store_b, &cfg).unwrap();
    let titles_a: Vec<_> = store_a.list_notes().unwrap().into_iter().map(|n| n.title).collect();
    let titles_b: Vec<_> = store_b.list_notes().unwrap().into_iter().map(|n| n.title).collect();
    assert!(titles_a.iter().any(|t| t == "from-a") && titles_a.iter().any(|t| t == "from-b"));
    assert!(titles_b.iter().any(|t| t == "from-a") && titles_b.iter().any(|t| t == "from-b"));
}

#[test]
fn attachments_sync_between_clients() {
    let (_server_dir, url) = start_server();
    let (_a_dir, store_a) = open_store();
    let (_b_dir, store_b) = open_store();

    let mut cfg = config(&url, "carol");
    cfg.token = register(&cfg).unwrap().token;

    let mut note = Note::new("带图");
    store_a.upsert_note(&note).unwrap();
    let att = store_a
        .add_attachment(note.id, "图.png", "image/png", b"\x89PNG-sync")
        .unwrap();
    note.body = format!("![图](attachment://{})", att.id);
    note.touch();
    store_a.upsert_note(&note).unwrap();
    sync_once(&store_a, &cfg).unwrap();

    sync_once(&store_b, &cfg).unwrap();
    let loaded = store_b.list_attachments(note.id).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(
        store_b.read_attachment_bytes(&loaded[0]).unwrap(),
        b"\x89PNG-sync"
    );
}

#[test]
fn large_attachments_sync_between_clients() {
    let (_server_dir, url) = start_server();
    let (_a_dir, store_a) = open_store();
    let (_b_dir, store_b) = open_store();

    let mut cfg = config(&url, "erin");
    cfg.token = register(&cfg).unwrap().token;

    let mut note = Note::new("大图");
    store_a.upsert_note(&note).unwrap();
    let bytes = vec![0x5a; 3 * 1024 * 1024];
    let att = store_a
        .add_attachment(note.id, "wallpaper.png", "image/png", &bytes)
        .unwrap();
    note.body = format!("![wallpaper](attachment://{})", att.id);
    note.touch();
    store_a.upsert_note(&note).unwrap();
    sync_once(&store_a, &cfg).unwrap();

    sync_once(&store_b, &cfg).unwrap();
    let loaded = store_b.list_attachments(note.id).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(store_b.read_attachment_bytes(&loaded[0]).unwrap(), bytes);
}

#[test]
fn second_sync_without_changes_does_not_advance_cursor() {
    let (_server_dir, url) = start_server();
    let (_dir, store) = open_store();
    let mut cfg = config(&url, "erin");
    cfg.token = register(&cfg).unwrap().token;

    let mut note = Note::new("带图");
    note.group_name = "工作".into();
    store.upsert_note(&note).unwrap();
    store
        .add_attachment(note.id, "图.png", "image/png", b"\x89PNG-sync")
        .unwrap();

    sync_once(&store, &cfg).unwrap();
    let first = store.get_sync_meta().unwrap().cursor;
    sync_once(&store, &cfg).unwrap();
    let second = store.get_sync_meta().unwrap().cursor;
    assert_eq!(
        first, second,
        "idle sync should not rewrite groups or attachments"
    );
}

#[test]
fn sse_rejects_missing_token() {
    let (_server_dir, url) = start_server();
    let cfg = config(&url, "alice");
    let err = listen_cursors(&cfg, |_| true, || true).unwrap_err();
    assert!(
        err.to_string().contains("unauthorized") || err.to_string().contains("401"),
        "{err}"
    );
}

#[test]
fn sse_notifies_when_another_client_writes() {
    let (_server_dir, url) = start_server();
    let (_a_dir, store_a) = open_store();
    let (_b_dir, store_b) = open_store();

    let mut cfg_a = config(&url, "alice");
    let auth = register(&cfg_a).unwrap();
    cfg_a.token = auth.token.clone();

    let mut cfg_b = config(&url, "alice");
    cfg_b.token = auth.token;
    sync_once(&store_b, &cfg_b).unwrap();
    let before = store_b.get_sync_meta().unwrap().cursor;

    let (tx, rx) = std::sync::mpsc::channel();
    let listen_cfg = cfg_b.clone();
    std::thread::spawn(move || {
        let _ = listen_cursors(
            &listen_cfg,
            |cursor| {
                let _ = tx.send(cursor);
                true
            },
            || true,
        );
    });

    let initial = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("SSE should send the current cursor on connect");
    assert_eq!(initial, before);

    let mut note = Note::new("推送");
    note.body = "来自另一台设备".into();
    store_a.upsert_note(&note).unwrap();
    sync_once(&store_a, &cfg_a).unwrap();

    let pushed = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("SSE should notify after another client writes");
    assert!(pushed > before, "cursor {pushed} should advance past {before}");
}
