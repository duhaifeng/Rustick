//! Live multi-client sync against a running rustick-server.
//! Usage: cargo run -p rustick-sync --example live_cluster -- http://127.0.0.1:8787 /tmp/rustick-live

use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use rustick_core::{Note, NoteColor, NoteStore, WindowState};
use rustick_store::SqliteStore;
use rustick_sync::{health, login, register, sync_once, SyncConfig};
use uuid::Uuid;

struct Client {
    name: &'static str,
    store: SqliteStore,
    config: SyncConfig,
}

fn fail(msg: impl AsRef<str>) -> ! {
    eprintln!("FAIL: {}", msg.as_ref());
    std::process::exit(1);
}

fn check(cond: bool, msg: impl AsRef<str>) {
    if !cond {
        fail(msg);
    }
}

fn open_client(root: &Path, name: &'static str, url: &str, username: &str, password: &str) -> Client {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("client dir");
    let store = SqliteStore::open(&dir.join("rustick.db")).expect("open store");
    let mut settings = store.get_settings().expect("settings");
    settings.server_url = url.to_string();
    settings.username = username.to_string();
    settings.password = password.to_string();
    store.save_settings(&settings).expect("save settings");
    Client {
        name,
        store,
        config: SyncConfig {
            server_url: url.to_string(),
            username: username.to_string(),
            password: password.to_string(),
            token: String::new(),
            device_id: settings.device_id,
        },
    }
}

fn sync(client: &mut Client) -> rustick_sync::SyncReport {
    match sync_once(&client.store, &client.config) {
        Ok(report) => {
            client.config.token = report.token.clone();
            println!(
                "  sync {} pulled={} pushed={} conflicts={}",
                client.name, report.pulled, report.pushed, report.conflicts
            );
            report
        }
        Err(err) => fail(format!("{} sync failed: {err}", client.name)),
    }
}

fn titles(store: &SqliteStore) -> Vec<String> {
    let mut titles: Vec<_> = store
        .list_notes()
        .unwrap()
        .into_iter()
        .map(|n| n.title)
        .collect();
    titles.sort();
    titles
}

fn find_note(store: &SqliteStore, title: &str) -> Note {
    store
        .list_notes()
        .unwrap()
        .into_iter()
        .find(|n| n.title == title)
        .unwrap_or_else(|| fail(format!("missing note {title}")))
}

fn main() {
    let url = env::args()
        .nth(1)
        .unwrap_or_else(|| "http://127.0.0.1:8787".into());
    let root = env::args()
        .nth(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/rustick-live"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    println!("== health ==");
    health(&url).unwrap_or_else(|e| fail(format!("health: {e}")));

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let alice = format!("alice{stamp}");
    let bob = format!("bob{stamp}");
    let password = "secret1";

    println!("== auth ==");
    let mut a = open_client(&root, "client-a", &url, &alice, password);
    let mut b = open_client(&root, "client-b", &url, &alice, password);
    let mut c = open_client(&root, "client-c", &url, &alice, password);
    let mut other = open_client(&root, "client-bob", &url, &bob, password);

    let auth = register(&a.config).unwrap_or_else(|e| fail(format!("register alice: {e}")));
    a.config.token = auth.token;
    check(
        register(&a.config).is_err(),
        "duplicate register should fail",
    );
    let mut bad = a.config.clone();
    bad.password = "wrong-password".into();
    bad.token.clear();
    check(login(&bad).is_err(), "wrong password should fail");
    b.config.token = login(&b.config)
        .unwrap_or_else(|e| fail(format!("login b: {e}")))
        .token;
    c.config.token = login(&c.config)
        .unwrap_or_else(|e| fail(format!("login c: {e}")))
        .token;
    other.config.token = register(&other.config)
        .unwrap_or_else(|e| fail(format!("register bob: {e}")))
        .token;

    println!("== create / fan-out ==");
    let mut meeting = Note::new("会议纪要");
    meeting.body = "初稿".into();
    meeting.color = NoteColor::Blue;
    meeting.group_name = "工作".into();
    meeting.readonly = true;
    a.store.upsert_note(&meeting).unwrap();
    let att = a
        .store
        .add_attachment(meeting.id, "图.png", "image/png", b"\x89PNG-live")
        .unwrap();
    meeting.body = format!("初稿\n{}", Note::attachment_markdown(att.id, "图.png"));
    meeting.touch();
    a.store.upsert_note(&meeting).unwrap();

    let mut shop = Note::new("购物清单");
    shop.body = "牛奶".into();
    shop.group_name = "生活".into();
    shop.sort_order = 1;
    a.store.upsert_note(&shop).unwrap();
    let mut ws = WindowState::default_for(meeting.id);
    ws.open = true;
    ws.pos_x = 42.0;
    a.store.upsert_window_state(&ws).unwrap();

    sync(&mut a);
    sync(&mut b);
    sync(&mut c);

    check(titles(&b.store) == vec!["会议纪要".to_string(), "购物清单".to_string()], "B missing notes");
    check(titles(&c.store) == vec!["会议纪要".to_string(), "购物清单".to_string()], "C missing notes");
    let b_meeting = find_note(&b.store, "会议纪要");
    check(b_meeting.body.contains("初稿"), "B body");
    check(b_meeting.group_name == "工作", "B group");
    check(b_meeting.readonly, "B readonly");
    check(b_meeting.color == NoteColor::Blue, "B color");
    let b_atts = b.store.list_attachments(meeting.id).unwrap();
    check(b_atts.len() == 1, "B attachment missing");
    check(
        b.store.read_attachment_bytes(&b_atts[0]).unwrap() == b"\x89PNG-live",
        "B attachment bytes",
    );
    check(
        b.store.get_window_state(meeting.id).unwrap().is_none(),
        "window state must stay local",
    );
    check(
        a.store.get_window_state(meeting.id).unwrap().unwrap().open,
        "A window state kept",
    );
    check(b.store.list_groups().unwrap() == vec!["工作".to_string(), "生活".to_string()]
        || b.store.list_groups().unwrap() == vec!["生活".to_string(), "工作".to_string()],
        "groups not synced",
    );

    println!("== isolation ==");
    sync(&mut other);
    check(other.store.list_notes().unwrap().is_empty(), "bob saw alice notes");

    println!("== edit on B, see on C ==");
    let mut shop_b = find_note(&b.store, "购物清单");
    shop_b.body = "牛奶\n面包".into();
    shop_b.touch();
    b.store.upsert_note(&shop_b).unwrap();
    sync(&mut b);
    sync(&mut c);
    check(
        find_note(&c.store, "购物清单").body.contains("面包"),
        "C did not receive B edit",
    );

    println!("== conflict keep both ==");
    let mut a_meeting = find_note(&a.store, "会议纪要");
    a_meeting.body = "A 改过".into();
    a_meeting.readonly = false;
    a_meeting.touch();
    a.store.upsert_note(&a_meeting).unwrap();
    let mut c_meeting = find_note(&c.store, "会议纪要");
    c_meeting.body = "C 改过".into();
    c_meeting.readonly = false;
    c_meeting.touch();
    c.store.upsert_note(&c_meeting).unwrap();
    sync(&mut a);
    let report_c = sync(&mut c);
    check(report_c.conflicts >= 1, "expected conflict on C");
    let c_notes = c.store.list_notes().unwrap();
    check(
        c_notes.iter().any(|n| n.body == "A 改过"),
        "C missing winner body",
    );
    check(
        c_notes
            .iter()
            .any(|n| n.title.contains("冲突") && n.body == "C 改过"),
        "C missing conflict copy",
    );
    sync(&mut b);
    check(
        b.store
            .list_notes()
            .unwrap()
            .iter()
            .any(|n| n.title.contains("冲突")),
        "B missing conflict copy",
    );

    println!("== trash / restore / purge ==");
    a.store.soft_delete_note(shop.id).unwrap();
    sync(&mut a);
    sync(&mut b);
    check(
        b.store.list_notes().unwrap().iter().all(|n| n.id != shop.id),
        "B still lists deleted note",
    );
    check(
        b.store
            .list_deleted_notes()
            .unwrap()
            .iter()
            .any(|n| n.id == shop.id),
        "B trash missing deleted note",
    );
    b.store.restore_note(shop.id).unwrap();
    sync(&mut b);
    sync(&mut a);
    check(
        a.store.list_notes().unwrap().iter().any(|n| n.id == shop.id),
        "A did not restore from B",
    );
    a.store.soft_delete_note(shop.id).unwrap();
    a.store.purge_note(shop.id).unwrap();
    sync(&mut a);
    sync(&mut c);
    check(
        c.store.get_note(shop.id).unwrap().unwrap().is_purged(),
        "C missing purge tombstone",
    );
    check(
        c.store.list_deleted_notes().unwrap().iter().all(|n| n.id != shop.id),
        "purged note still in C trash",
    );

    println!("== group rename / delete ==");
    a.store.rename_group("工作", "项目").unwrap();
    sync(&mut a);
    sync(&mut b);
    check(
        b.store.list_groups().unwrap().iter().any(|g| g == "项目"),
        "B missing renamed group",
    );
    check(
        find_note(&b.store, "会议纪要").group_name == "项目"
            || b.store
                .list_notes()
                .unwrap()
                .iter()
                .any(|n| n.group_name == "项目"),
        "B notes not moved with rename",
    );
    b.store.delete_group("生活").unwrap();
    sync(&mut b);
    sync(&mut a);
    check(
        a.store.list_groups().unwrap().iter().all(|g| g != "生活"),
        "deleted group still on A",
    );

    println!("== concurrent sync ==");
    let barrier = Arc::new(Barrier::new(3));
    let url_cloned = url.clone();
    let root_cloned = root.clone();
    let alice_cloned = alice.clone();
    let handles: Vec<_> = ["client-a", "client-b", "client-c"]
        .into_iter()
        .map(|name| {
            let barrier = barrier.clone();
            let url = url_cloned.clone();
            let root = root_cloned.clone();
            let username = alice_cloned.clone();
            thread::spawn(move || {
                let store = SqliteStore::open(&root.join(name).join("rustick.db")).unwrap();
                let settings = store.get_settings().unwrap();
                let meta = store.get_sync_meta().unwrap();
                let mut note = Note::new(format!("并发-{name}"));
                note.body = name.into();
                store.upsert_note(&note).unwrap();
                barrier.wait();
                let config = SyncConfig {
                    server_url: url,
                    username,
                    password: "secret1".into(),
                    token: meta.token,
                    device_id: settings.device_id,
                };
                sync_once(&store, &config).unwrap();
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    // Re-open stores because concurrent threads used separate connections.
    a.store = SqliteStore::open(&root.join("client-a").join("rustick.db")).unwrap();
    b.store = SqliteStore::open(&root.join("client-b").join("rustick.db")).unwrap();
    c.store = SqliteStore::open(&root.join("client-c").join("rustick.db")).unwrap();
    a.config.token = a.store.get_sync_meta().unwrap().token;
    b.config.token = b.store.get_sync_meta().unwrap().token;
    c.config.token = c.store.get_sync_meta().unwrap().token;
    sync(&mut a);
    sync(&mut b);
    sync(&mut c);
    for client in [&a, &b, &c] {
        let titles = titles(&client.store);
        check(
            titles.iter().any(|t| t == "并发-client-a")
                && titles.iter().any(|t| t == "并发-client-b")
                && titles.iter().any(|t| t == "并发-client-c"),
            format!("{} missing concurrent notes: {titles:?}", client.name),
        );
    }

    println!("== attachment delete ==");
    a.store.remove_attachment(att.id).unwrap();
    let mut meeting_a = a.store.get_note(meeting.id).unwrap().unwrap();
    meeting_a.body = "A 改过".into();
    meeting_a.touch();
    a.store.upsert_note(&meeting_a).unwrap();
    sync(&mut a);
    sync(&mut b);
    check(
        b.store.list_attachments(meeting.id).unwrap().is_empty(),
        "B still has deleted attachment",
    );

    println!("PASS live cluster");
    println!("alice={alice} bob={bob} root={}", root.display());
    let _ = Uuid::nil();
}
