use std::sync::mpsc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    NewNote,
    ShowAll,
    HideAll,
    OpenManager,
    OpenSettings,
    ImportNotes,
    ExportNotes,
    Quit,
}

pub struct TrayHandle {
    tray: TrayIcon,
    /// macOS 屏幕顶部的应用菜单，释放后菜单项会失效。
    #[cfg(target_os = "macos")]
    _app_menu: Menu,
    cmd_rx: mpsc::Receiver<TrayCommand>,
}

impl TrayHandle {
    pub fn try_create(ctx: &egui::Context) -> Option<(Self, mpsc::Sender<TrayCommand>)> {
        // tray-icon/muda on Linux require GTK; failures must not take down the app.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::try_create_inner(ctx)
        })) {
            Ok(result) => result,
            Err(_) => {
                eprintln!("Rustick: tray creation panicked; continuing without tray.");
                None
            }
        }
    }

    fn try_create_inner(ctx: &egui::Context) -> Option<(Self, mpsc::Sender<TrayCommand>)> {
        #[cfg(target_os = "linux")]
        {
            if gtk::init().is_err() {
                eprintln!("Rustick: gtk::init failed; tray disabled.");
                return None;
            }
        }

        let (tx, rx) = mpsc::channel();

        let icon = match make_icon() {
            Some(icon) => icon,
            None => return None,
        };

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(tray_menu()))
            .with_tooltip("Rustick")
            .with_icon(icon)
            .with_icon_as_template(true)
            .build()
            .ok()?;

        // Forward menu events on a background thread.
        let tx_menu = tx.clone();
        let menu_ctx = ctx.clone();
        std::thread::spawn(move || {
            let menu_rx = MenuEvent::receiver();
            while let Ok(event) = menu_rx.recv() {
                let cmd = match event.id.0.as_str() {
                    "new" => Some(TrayCommand::NewNote),
                    "show" => Some(TrayCommand::ShowAll),
                    "hide" => Some(TrayCommand::HideAll),
                    "manager" => Some(TrayCommand::OpenManager),
                    "settings" => Some(TrayCommand::OpenSettings),
                    "import" => Some(TrayCommand::ImportNotes),
                    "export" => Some(TrayCommand::ExportNotes),
                    "quit" => Some(TrayCommand::Quit),
                    _ => None,
                };
                if let Some(cmd) = cmd {
                    let _ = tx_menu.send(cmd);
                    // 界面空闲时每秒才刷新一次，主动唤醒才能立即响应菜单。
                    menu_ctx.request_repaint();
                }
            }
        });

        // Optional: left-click opens manager (platform dependent).
        let tx_click = tx.clone();
        std::thread::spawn(move || {
            let tray_rx = TrayIconEvent::receiver();
            while let Ok(event) = tray_rx.recv() {
                if let TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = tx_click.send(TrayCommand::OpenManager);
                }
            }
        });

        Some((
            Self {
                tray,
                #[cfg(target_os = "macos")]
                _app_menu: install_app_menu(),
                cmd_rx: rx,
            },
            tx,
        ))
    }

    pub fn poll(&self) -> Vec<TrayCommand> {
        let mut out = Vec::new();
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            out.push(cmd);
        }
        out
    }

    /// 切换语言后重建托盘菜单和系统菜单栏。
    pub fn reload_menus(&mut self) {
        self.tray.set_menu(Some(Box::new(tray_menu())));
        #[cfg(target_os = "macos")]
        {
            self._app_menu = install_app_menu();
        }
    }
}

/// 托盘菜单和系统菜单栏共用同一组 id，事件在 try_create_inner 里统一转换。
fn tray_menu() -> Menu {
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &MenuItem::with_id("new", tr("新建便签", "New Note"), true, None),
        &MenuItem::with_id("show", tr("全部显示", "Show All Notes"), true, None),
        &MenuItem::with_id("hide", tr("全部隐藏", "Hide All Notes"), true, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("manager", tr("打开管理器", "Open Manager"), true, None),
        &MenuItem::with_id("settings", tr("设置", "Settings"), true, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("quit", tr("退出", "Quit"), true, None),
    ]);
    menu
}

/// 替换 winit 的默认菜单，显示在屏幕顶部的系统菜单栏。
/// 不加「编辑」菜单：它的快捷键会先于 egui 拦截 ⌘C / ⌘V。
#[cfg(target_os = "macos")]
fn install_app_menu() -> Menu {
    use tray_icon::menu::accelerator::{Accelerator, Code, CMD_OR_CTRL};
    use tray_icon::menu::{AboutMetadata, Submenu};

    let key = |code| Some(Accelerator::new(Some(CMD_OR_CTRL), code));
    let (rgba, width, height) = app_icon_rgba();
    let about = AboutMetadata {
        name: Some("Rustick".into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        copyright: Some("MIT License".into()),
        icon: tray_icon::menu::Icon::from_rgba(rgba, width, height).ok(),
        ..Default::default()
    };
    let app = Submenu::new("Rustick", true);
    let _ = app.append_items(&[
        &PredefinedMenuItem::about(Some(tr("关于 Rustick", "About Rustick")), Some(about)),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("settings", tr("设置…", "Settings…"), true, key(Code::Comma)),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(Some(tr("隐藏 Rustick", "Hide Rustick"))),
        &PredefinedMenuItem::hide_others(Some(tr("隐藏其他", "Hide Others"))),
        &PredefinedMenuItem::show_all(Some(tr("全部显示", "Show All"))),
        &PredefinedMenuItem::separator(),
        // 不用系统自带的退出项，要先保存未写入的便签。
        &MenuItem::with_id("quit", tr("退出 Rustick", "Quit Rustick"), true, key(Code::KeyQ)),
    ]);
    let file = Submenu::new(tr("文件", "File"), true);
    let _ = file.append_items(&[
        &MenuItem::with_id("new", tr("新建便签", "New Note"), true, key(Code::KeyN)),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("import", tr("导入便签…", "Import Notes…"), true, None),
        &MenuItem::with_id("export", tr("导出便签…", "Export Notes…"), true, None),
    ]);
    let menu = Menu::new();
    let _ = menu.append_items(&[&app, &file]);
    menu.init_for_nsapp();
    menu
}

fn make_icon() -> Option<Icon> {
    // macOS 菜单栏用单色模板图；其他系统的托盘不支持模板，沿用彩色应用图标。
    let (rgba, width, height) = if cfg!(target_os = "macos") {
        let img = image::load_from_memory(include_bytes!("../../../packaging/tray.png")).ok()?;
        let img = img.to_rgba8();
        let (width, height) = img.dimensions();
        (img.into_raw(), width, height)
    } else {
        app_icon_rgba()
    };
    Icon::from_rgba(rgba, width, height).ok()
}

/// 应用图标，源文件是 packaging/icon.svg。
pub fn app_icon_rgba() -> (Vec<u8>, u32, u32) {
    let img = image::load_from_memory(include_bytes!("../../../packaging/icon.png"))
        .expect("packaging/icon.png is a valid PNG");
    // macOS 的 Dock 需要大图；其他系统的窗口和托盘图标用 128 像素足够。
    let img = if cfg!(target_os = "macos") {
        img
    } else {
        img.resize(128, 128, image::imageops::FilterType::Lanczos3)
    };
    let img = img.to_rgba8();
    let (width, height) = img.dimensions();
    (img.into_raw(), width, height)
}

#[cfg(test)]
mod tests {
    use super::{app_icon_rgba, make_icon};

    #[test]
    fn embedded_icons_decode_with_transparent_corners() {
        let (rgba, width, height) = app_icon_rgba();
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        assert_eq!(rgba[3], 0);
        assert!(make_icon().is_some());
    }
}
