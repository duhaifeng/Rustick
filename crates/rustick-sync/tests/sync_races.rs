//! 同步过程中插入并发操作的回归测试：并发操作依次落在同步的每一个请求之前，结果都必须一致。

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustick_core::{Note, NoteStore};
use rustick_store::SqliteStore;
use rustick_sync::{register, sync_once, SyncConfig};
use uuid::Uuid;

type Hook = Box<dyn FnOnce() + Send>;
/// 还要放行几个请求，以及之后要执行的操作。
type Slot = Arc<Mutex<Option<(usize, Hook)>>>;

fn start_server() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move { rustick_server::run(addr, &data).await.unwrap() });
    });
    for _ in 0..100 {
        if TcpStream::connect(addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    (dir, addr.to_string())
}

fn open_store() -> (tempfile::TempDir, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("rustick.db")).unwrap();
    (dir, store)
}

fn registered(addr: &str, username: &str) -> SyncConfig {
    let mut config = SyncConfig {
        server_url: format!("http://{addr}"),
        username: username.into(),
        password: "secret1".into(),
        token: String::new(),
        device_id: Uuid::new_v4(),
    };
    config.token = register(&config).unwrap().token;
    config
}

/// 透传代理。客户端每个请求用一条新连接，所以按连接计数就是按请求计数。
fn start_proxy(upstream: String) -> (String, Slot) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let slot: Slot = Arc::new(Mutex::new(None));
    let shared = slot.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut client = conn.unwrap();
            let mut buf = vec![0u8; 65536];
            let n = client.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let due = {
                let mut slot = shared.lock().unwrap();
                match slot.take() {
                    Some((0, hook)) => Some(hook),
                    Some((left, hook)) => {
                        *slot = Some((left - 1, hook));
                        None
                    }
                    None => None,
                }
            };
            if let Some(hook) = due {
                hook();
            }
            let mut server = TcpStream::connect(&upstream).unwrap();
            server.write_all(&buf[..n]).unwrap();
            let mut client_read = client.try_clone().unwrap();
            let mut server_write = server.try_clone().unwrap();
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut client_read, &mut server_write);
                let _ = server_write.shutdown(Shutdown::Write);
            });
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut server, &mut client);
                let _ = client.shutdown(Shutdown::Both);
            });
        }
    });
    (addr, slot)
}

fn edit_body(db: &Path, id: Uuid, body: &str) {
    let store = SqliteStore::open(db).unwrap();
    let mut note = store.get_note(id).unwrap().unwrap();
    note.body = body.into();
    note.touch();
    store.upsert_note(&note).unwrap();
}

#[test]
fn local_edit_during_sync_is_kept_and_uploaded() {
    let (_server, addr) = start_server();
    let (proxy, slot) = start_proxy(addr.clone());
    let mut covered = 0;
    for step in 0.. {
        let direct = registered(&addr, &format!("local-{step}"));
        let mut proxied = direct.clone();
        proxied.server_url = format!("http://{proxy}");
        let (_dir, store) = open_store();
        let mut note = Note::new("n");
        note.body = "v1".into();
        store.upsert_note(&note).unwrap();

        let (db, id) = (store.db_path().to_path_buf(), note.id);
        *slot.lock().unwrap() = Some((step, Box::new(move || edit_body(&db, id, "v2"))));
        sync_once(&store, &proxied).unwrap();
        if slot.lock().unwrap().take().is_some() {
            break;
        }
        covered += 1;
        assert_eq!(store.get_note(id).unwrap().unwrap().body, "v2", "step {step}");

        sync_once(&store, &proxied).unwrap();
        let (_other_dir, other) = open_store();
        sync_once(&other, &direct).unwrap();
        let bodies: Vec<_> = other.list_notes().unwrap().into_iter().map(|n| n.body).collect();
        assert_eq!(bodies, vec!["v2".to_string()], "step {step}");
    }
    assert!(covered >= 3, "only {covered} requests covered");
}

#[test]
fn remote_changes_during_sync_are_not_lost() {
    let (_server, addr) = start_server();
    let (proxy, slot) = start_proxy(addr.clone());
    let mut covered = 0;
    for step in 0.. {
        let direct = registered(&addr, &format!("remote-{step}"));
        let mut proxied = direct.clone();
        proxied.server_url = format!("http://{proxy}");
        let (_a_dir, a) = open_store();
        let (_b_dir, b) = open_store();
        let seed = Note::new("seed");
        a.upsert_note(&seed).unwrap();
        sync_once(&a, &proxied).unwrap();
        sync_once(&b, &direct).unwrap();
        a.upsert_note(&Note::new("from-a")).unwrap();

        let mut pic = Note::new("pic");
        let pic_id = pic.id;
        let (b_db, b_config) = (b.db_path().to_path_buf(), direct.clone());
        let hook = move || {
            edit_body(&b_db, seed.id, "edited by b");
            let b = SqliteStore::open(&b_db).unwrap();
            b.upsert_note(&pic).unwrap();
            let att = b.add_attachment(pic.id, "a.png", "image/png", b"img").unwrap();
            pic.body = Note::attachment_markdown(att.id, "a.png");
            pic.touch();
            b.upsert_note(&pic).unwrap();
            sync_once(&b, &b_config).unwrap();
        };
        *slot.lock().unwrap() = Some((step, Box::new(hook)));
        sync_once(&a, &proxied).unwrap();
        if slot.lock().unwrap().take().is_some() {
            break;
        }
        covered += 1;

        sync_once(&a, &proxied).unwrap();
        sync_once(&b, &direct).unwrap();
        for (name, store) in [("a", &a), ("b", &b)] {
            let seed = store.get_note(seed.id).unwrap().unwrap();
            assert_eq!(seed.body, "edited by b", "device {name}, step {step}");
            let images = store.list_attachments(pic_id).unwrap().len();
            assert_eq!(images, 1, "device {name}, step {step}");
        }
    }
    assert!(covered >= 3, "only {covered} requests covered");
}

#[test]
fn deleted_attachment_is_removed_from_other_devices() {
    let (_server, addr) = start_server();
    let config = registered(&addr, "alice");
    let (_a_dir, a) = open_store();
    let (_b_dir, b) = open_store();
    let mut note = Note::new("pic");
    a.upsert_note(&note).unwrap();
    let att = a.add_attachment(note.id, "a.png", "image/png", b"img").unwrap();
    note.body = Note::attachment_markdown(att.id, "a.png");
    note.touch();
    a.upsert_note(&note).unwrap();
    sync_once(&a, &config).unwrap();
    sync_once(&b, &config).unwrap();
    assert_eq!(b.list_attachments(note.id).unwrap().len(), 1);

    edit_body(a.db_path(), note.id, "");
    a.remove_attachment(att.id).unwrap();
    // cursor 归零会重新拉到全部附件，已在本地删掉的不能再下载回来。
    let mut meta = a.get_sync_meta().unwrap();
    meta.cursor = 0;
    a.save_sync_meta(&meta).unwrap();
    sync_once(&a, &config).unwrap();
    sync_once(&b, &config).unwrap();
    assert!(a.list_attachments(note.id).unwrap().is_empty());
    assert!(b.list_attachments(note.id).unwrap().is_empty());
}

#[test]
fn purged_note_removes_attachments_from_other_devices() {
    let (_server, addr) = start_server();
    let config = registered(&addr, "alice");
    let (_a_dir, a) = open_store();
    let (_b_dir, b) = open_store();
    let mut note = Note::new("pic");
    a.upsert_note(&note).unwrap();
    let att = a.add_attachment(note.id, "a.png", "image/png", b"img").unwrap();
    note.body = Note::attachment_markdown(att.id, "a.png");
    a.upsert_note(&note).unwrap();
    sync_once(&a, &config).unwrap();
    sync_once(&b, &config).unwrap();

    a.soft_delete_note(note.id).unwrap();
    a.purge_note(note.id).unwrap();
    sync_once(&a, &config).unwrap();
    sync_once(&b, &config).unwrap();
    assert!(b.list_attachments(note.id).unwrap().is_empty());
    let (_c_dir, c) = open_store();
    sync_once(&c, &config).unwrap();
    assert!(c.list_all_attachments().unwrap().is_empty());
}

#[test]
fn switching_server_uploads_existing_notes() {
    let (_first_server, first) = start_server();
    let (_second_server, second) = start_server();
    let (_dir, store) = open_store();
    let note = Note::new("keep me");
    store.upsert_note(&note).unwrap();
    sync_once(&store, &registered(&first, "alice")).unwrap();

    let config = registered(&second, "alice");
    sync_once(&store, &config).unwrap();
    let (_other_dir, other) = open_store();
    sync_once(&other, &config).unwrap();
    assert!(other.get_note(note.id).unwrap().is_some());
}

#[test]
fn trashed_note_does_not_revive_deleted_group() {
    let (_server, addr) = start_server();
    let config = registered(&addr, "alice");
    let (_dir, store) = open_store();
    let mut note = Note::new("n");
    note.group_name = "工作".into();
    store.upsert_note(&note).unwrap();
    sync_once(&store, &config).unwrap();

    store.soft_delete_note(note.id).unwrap();
    store.delete_group("工作").unwrap();
    sync_once(&store, &config).unwrap();
    assert!(store.list_groups().unwrap().is_empty());
}
