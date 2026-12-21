mod app;
mod manager;
mod sticky;
mod tray;

use app::RustickApp;
use eframe::egui;
use rustick_store::{default_data_dir, default_db_path, SqliteStore};

fn main() -> eframe::Result {
    let data_dir = default_data_dir().expect("resolve data dir");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    let db_path = default_db_path().expect("resolve db path");
    let store = SqliteStore::open(&db_path).expect("open database");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rustick")
            .with_inner_size([420.0, 520.0])
            .with_visible(false),
        ..Default::default()
    };

    eframe::run_native(
        "Rustick",
        options,
        Box::new(|cc| Ok(Box::new(RustickApp::new(cc, store)))),
    )
}
