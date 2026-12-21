use std::sync::mpsc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    NewNote,
    ShowAll,
    HideAll,
    OpenManager,
    OpenSettings,
    Quit,
}

pub struct TrayHandle {
    _tray: TrayIcon,
    cmd_rx: mpsc::Receiver<TrayCommand>,
}

impl TrayHandle {
    pub fn try_create() -> Option<(Self, mpsc::Sender<TrayCommand>)> {
        // tray-icon/muda on Linux require GTK; failures must not take down the app.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(Self::try_create_inner)) {
            Ok(result) => result,
            Err(_) => {
                eprintln!("Rustick: tray creation panicked; continuing without tray.");
                None
            }
        }
    }

    fn try_create_inner() -> Option<(Self, mpsc::Sender<TrayCommand>)> {
        #[cfg(target_os = "linux")]
        {
            if gtk::init().is_err() {
                eprintln!("Rustick: gtk::init failed; tray disabled.");
                return None;
            }
        }

        let (tx, rx) = mpsc::channel();

        let new_item = MenuItem::new("新建便签", true, None);
        let show_item = MenuItem::new("全部显示", true, None);
        let hide_item = MenuItem::new("全部隐藏", true, None);
        let manager_item = MenuItem::new("打开管理器", true, None);
        let settings_item = MenuItem::new("设置", true, None);
        let quit_item = MenuItem::new("退出", true, None);

        let new_id = new_item.id().clone();
        let show_id = show_item.id().clone();
        let hide_id = hide_item.id().clone();
        let manager_id = manager_item.id().clone();
        let settings_id = settings_item.id().clone();
        let quit_id = quit_item.id().clone();

        let menu = Menu::new();
        let _ = menu.append_items(&[
            &new_item,
            &show_item,
            &hide_item,
            &PredefinedMenuItem::separator(),
            &manager_item,
            &settings_item,
            &PredefinedMenuItem::separator(),
            &quit_item,
        ]);

        let icon = match make_icon() {
            Some(icon) => icon,
            None => return None,
        };

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Rustick")
            .with_icon(icon)
            .build()
            .ok()?;

        // Forward menu events on a background thread.
        let tx_menu = tx.clone();
        let new_id_c = new_id.clone();
        let show_id_c = show_id.clone();
        let hide_id_c = hide_id.clone();
        let manager_id_c = manager_id.clone();
        let settings_id_c = settings_id.clone();
        let quit_id_c = quit_id.clone();
        std::thread::spawn(move || {
            let menu_rx = MenuEvent::receiver();
            while let Ok(event) = menu_rx.recv() {
                let cmd = if event.id == new_id_c {
                    Some(TrayCommand::NewNote)
                } else if event.id == show_id_c {
                    Some(TrayCommand::ShowAll)
                } else if event.id == hide_id_c {
                    Some(TrayCommand::HideAll)
                } else if event.id == manager_id_c {
                    Some(TrayCommand::OpenManager)
                } else if event.id == settings_id_c {
                    Some(TrayCommand::OpenSettings)
                } else if event.id == quit_id_c {
                    Some(TrayCommand::Quit)
                } else {
                    None
                };
                if let Some(cmd) = cmd {
                    let _ = tx_menu.send(cmd);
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

        let _ = (new_id, show_id, hide_id, manager_id, settings_id, quit_id);

        Some((
            Self {
                _tray: tray,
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
}

fn make_icon() -> Option<Icon> {
    let (rgba, width, height) = sticky_icon_rgba();
    Icon::from_rgba(rgba, width, height).ok()
}

/// 64×64 sticky-note icon with a transparent margin so it stays visible on a dark top bar.
pub fn sticky_icon_rgba() -> (Vec<u8>, u32, u32) {
    let n = 64i32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    let margin = 8i32;
    let radius = 10i32;
    let right = n - margin - 1;
    let bottom = n - margin - 1;
    let ear = 16i32;
    for y in 0..n {
        for x in 0..n {
            if !in_round_rect(x, y, margin, margin, right, bottom, radius) {
                continue;
            }
            let in_ear =
                x >= right - ear && y <= margin + ear && (x - (right - ear)) + (y - margin) >= ear;
            let edge = x <= margin + 1 || y <= margin + 1 || x >= right - 1 || y >= bottom - 1;
            let (r, g, b) = if in_ear {
                (196, 148, 36)
            } else if edge {
                (168, 112, 16)
            } else {
                (255, 208, 48)
            };
            let i = ((y * n + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    (rgba, n as u32, n as u32)
}

fn in_round_rect(
    x: i32,
    y: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    radius: i32,
) -> bool {
    if x < left || y < top || x > right || y > bottom {
        return false;
    }
    let (cx, cy) = if x < left + radius && y < top + radius {
        (left + radius, top + radius)
    } else if x > right - radius && y < top + radius {
        (right - radius, top + radius)
    } else if x < left + radius && y > bottom - radius {
        (left + radius, bottom - radius)
    } else if x > right - radius && y > bottom - radius {
        (right - radius, bottom - radius)
    } else {
        return true;
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= radius * radius
}
