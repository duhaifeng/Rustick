//! Seed / mutate a Rustick DB for manual GUI smoke checks.
//! Usage: cargo run -p rustick-store --example seed_smoke -- /path/to/rustick.db

use std::env;
use std::path::PathBuf;

use rustick_core::{Note, NoteColor, NoteStore, WindowState};
use rustick_store::SqliteStore;

fn main() {
    let db = env::args()
        .nth(1)
        .map(PathBuf::from)
        .expect("usage: seed_smoke <rustick.db>");
    let store = SqliteStore::open(&db).expect("open db");

    // Clean soft-deleted leftovers from prior runs are kept; add fresh notes.
    let mut shopping = Note::new("购物清单");
    shopping.body = "- 牛奶\n- 面包\n**别忘了**".into();
    shopping.color = NoteColor::Pink;
    shopping.set_opacity(0.85);
    shopping.pinned = true;
    store.upsert_note(&shopping).unwrap();
    let mut ws = WindowState::default_for(shopping.id);
    ws.open = true;
    ws.pos_x = 80.0;
    ws.pos_y = 80.0;
    store.upsert_window_state(&ws).unwrap();

    let mut meeting = Note::new("会议纪要");
    meeting.body = "周四同步进度".into();
    meeting.color = NoteColor::Blue;
    store.upsert_note(&meeting).unwrap();
    let mut ws2 = WindowState::default_for(meeting.id);
    ws2.open = true;
    ws2.pos_x = 400.0;
    ws2.pos_y = 120.0;
    store.upsert_window_state(&ws2).unwrap();

    let png = include_bytes!("../../../packaging/icon.png");
    let att = store
        .add_attachment(meeting.id, "icon.png", "image/png", png)
        .unwrap();
    meeting.body.push('\n');
    meeting
        .body
        .push_str(&Note::attachment_markdown(att.id, "icon.png"));
    meeting.touch();
    store.upsert_note(&meeting).unwrap();

    let mut settings = store.get_settings().unwrap();
    settings.server_url = "https://sync.example.local".into();
    settings.username = "tester".into();
    settings.password = "not-used-yet".into();
    store.save_settings(&settings).unwrap();

    // One hidden note (exists but window closed)
    let mut hidden = Note::new("已隐藏");
    hidden.body = "只在管理器里看到".into();
    hidden.color = NoteColor::Gray;
    store.upsert_note(&hidden).unwrap();
    let mut ws3 = WindowState::default_for(hidden.id);
    ws3.open = false;
    store.upsert_window_state(&ws3).unwrap();

    let notes = store.list_notes().unwrap();
    let open = store.list_open_windows().unwrap();
    println!(
        "seeded notes={}, open_windows={}, settings_url={}",
        notes.len(),
        open.len(),
        settings.server_url
    );
    for n in notes {
        println!(
            "  - {} color={:?} pinned={} rev={}",
            if n.title.is_empty() {
                "(untitled)"
            } else {
                &n.title
            },
            n.color,
            n.pinned,
            n.revision
        );
    }
}
