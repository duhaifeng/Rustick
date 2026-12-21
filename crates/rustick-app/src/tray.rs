use std::sync::mpsc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    NewNote,
    ShowAll,
    HideAll,
    OpenManager,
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

        let new_item = MenuItem::new("New note", true, None);
        let show_item = MenuItem::new("Show all", true, None);
        let hide_item = MenuItem::new("Hide all", true, None);
        let manager_item = MenuItem::new("Open manager", true, None);
        let quit_item = MenuItem::new("Quit", true, None);

        let new_id = new_item.id().clone();
        let show_id = show_item.id().clone();
        let hide_id = hide_item.id().clone();
        let manager_id = manager_item.id().clone();
        let quit_id = quit_item.id().clone();

        let menu = Menu::new();
        let _ = menu.append_items(&[
            &new_item,
            &show_item,
            &hide_item,
            &PredefinedMenuItem::separator(),
            &manager_item,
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

        let _ = (new_id, show_id, hide_id, manager_id, quit_id);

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
    // Simple 32x32 yellow sticky icon.
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            let border = x == 0 || y == 0 || x == size - 1 || y == size - 1;
            if border {
                rgba[i] = 180;
                rgba[i + 1] = 140;
                rgba[i + 2] = 20;
                rgba[i + 3] = 255;
            } else {
                rgba[i] = 255;
                rgba[i + 1] = 224;
                rgba[i + 2] = 80;
                rgba[i + 3] = 255;
            }
        }
    }
    Icon::from_rgba(rgba, size, size).ok()
}
