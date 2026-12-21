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

    // Root viewport must stay mapped on Wayland/X11; hiding it can exit the event loop.
    // Desktop-first UX minimizes the manager when the tray is available (see app update).
    let (rgba, width, height) = tray::sticky_icon_rgba();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rustick")
            .with_app_id("dev.rustick.notes")
            .with_inner_size([800.0, 560.0])
            .with_min_inner_size([620.0, 420.0])
            .with_icon(egui::IconData {
                rgba,
                width,
                height,
            })
            .with_visible(true),
        // Wayland: eglSwapBuffers with vsync blocks the whole UI thread waiting for a
        // frame callback on minimized/occluded surfaces (root manager is minimized in
        // tray mode), freezing every sticky window. Stack trace confirmed this.
        vsync: false,
        ..Default::default()
    };

    eframe::run_native(
        "Rustick",
        options,
        Box::new(|cc| Ok(Box::new(RustickApp::new(cc, store)))),
    )
}
