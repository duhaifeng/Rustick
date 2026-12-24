//! Push one note from an existing client database.
//! Usage: cargo run -p rustick-sync --example push_note -- /tmp/rustick-live/client-a/rustick.db "标题"

use std::env;
use std::path::PathBuf;

use rustick_core::{Note, NoteStore};
use rustick_store::SqliteStore;
use rustick_sync::{sync_once, SyncConfig};

fn main() {
    let db = env::args().nth(1).map(PathBuf::from).expect("db path");
    let title = env::args().nth(2).unwrap_or_else(|| "GUI联调".into());
    let store = SqliteStore::open(&db).expect("open");
    let settings = store.get_settings().expect("settings");
    let meta = store.get_sync_meta().expect("meta");
    let mut note = Note::new(title);
    note.body = "三个客户端都应看到这张便签".into();
    store.upsert_note(&note).expect("insert");
    let config = SyncConfig {
        server_url: settings.server_url,
        username: settings.username,
        password: settings.password,
        token: meta.token,
        device_id: settings.device_id,
    };
    let report = sync_once(&store, &config).expect("sync");
    println!(
        "pushed title={} pulled={} pushed={} conflicts={}",
        note.title, report.pulled, report.pushed, report.conflicts
    );
}
