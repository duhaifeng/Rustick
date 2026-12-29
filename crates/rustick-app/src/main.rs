mod app;
mod format_bar;
mod i18n;
mod image_preview;
#[cfg(target_os = "macos")]
mod macos;
mod manager;
mod md;
mod note_body;
mod settings;
mod sticky;
mod sync;
mod theme;
mod tray;

use app::RustickApp;
use eframe::egui;
use rustick_store::{default_data_dir, default_db_path, SqliteStore};

fn main() -> eframe::Result {
    let data_dir = default_data_dir().expect("resolve data dir");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    let db_path = default_db_path().expect("resolve db path");
    // rustick-store/src/sqlite.rs SqliteStore::open_or_recover
    let (store, db_backup) = SqliteStore::open_or_recover(&db_path).expect("open database");

    // GNOME Wayland 不向 fcitx5 提供 input-method 协议，原生 Wayland 窗口无法用 fcitx5 输入中文。
    // 检测到 fcitx 时改走 XWayland（XIM）；设置 RUSTICK_WAYLAND=1 可强制使用原生 Wayland。
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("RUSTICK_WAYLAND").is_none()
        && std::env::var("XMODIFIERS").is_ok_and(|v| v.contains("fcitx"))
    {
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::set_var("WINIT_UNIX_BACKEND", "x11");
    }

    // Root viewport is the manager. Closing it quits the app (see rustick-app/src/app.rs update).
    let (rgba, width, height) = tray::app_icon_rgba();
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
            .with_visible(true)
            // 子窗口的透明通道取决于首个 GL 配置；根窗口不透明时便签圆角外会变成黑边。
            .with_transparent(true)
            // macOS：内容铺满到标题栏下面，否则透明窗口的标题栏会直接透出桌面。
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        // Wayland: eglSwapBuffers with vsync blocks the whole UI thread waiting for a
        // frame callback on minimized/occluded surfaces (root manager is minimized in
        // tray mode), freezing every sticky window. Stack trace confirmed this.
        vsync: false,
        ..Default::default()
    };

    eframe::run_native(
        "Rustick",
        options,
        Box::new(|cc| Ok(Box::new(RustickApp::new(cc, store, db_backup)))),
    )
}
