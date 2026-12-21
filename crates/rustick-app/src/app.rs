use std::collections::HashMap;

use eframe::egui::{self, ViewportCommand};
use rustick_core::{Note, NoteStore, WindowState};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::manager::{show_manager, ManagerState};
use crate::sticky::{flush_note, show_sticky_viewport, StickyUiState};
use crate::tray::{TrayCommand, TrayHandle};

#[derive(Debug, Clone, Copy)]
pub enum AppAction {
    NewNote,
    OpenSticky(Uuid),
    HideSticky(Uuid),
    DeleteNote(Uuid),
    ShowAll,
    HideAll,
    OpenManager,
    Quit,
}

pub struct RustickApp {
    /// UI is single-threaded; do not wrap in Mutex (nested lock() deadlocks easily).
    store: SqliteStore,
    stickies: HashMap<Uuid, StickyUiState>,
    manager: ManagerState,
    tray: Option<TrayHandle>,
    first_frame: bool,
    quit: bool,
    status: Option<String>,
    smoke_actions: Vec<String>,
    smoke_done: bool,
}

impl RustickApp {
    pub fn new(cc: &eframe::CreationContext<'_>, store: SqliteStore) -> Self {
        configure_cjk_fonts(&cc.egui_ctx);

        let settings = store.get_settings().unwrap_or_default();
        let tray = TrayHandle::try_create().map(|(h, _)| h);
        if tray.is_none() {
            eprintln!("Rustick: system tray unavailable; use manager window controls.");
        }

        let smoke_actions = std::env::var("RUSTICK_SMOKE_ACTIONS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();

        let mut app = Self {
            store,
            stickies: HashMap::new(),
            manager: ManagerState::new(settings),
            tray,
            first_frame: true,
            quit: false,
            status: None,
            smoke_actions,
            smoke_done: false,
        };

        if app.tray.is_none() {
            app.manager.visible = true;
        }

        app
    }

    fn smoke_target_id(&self) -> Option<Uuid> {
        self.stickies
            .iter()
            .find(|(_, s)| s.note.title == "购物清单")
            .map(|(id, _)| *id)
            .or_else(|| self.stickies.keys().next().copied())
    }

    fn run_smoke_actions(&mut self) {
        if self.smoke_done || self.smoke_actions.is_empty() {
            return;
        }
        self.smoke_done = true;
        let actions = self.smoke_actions.clone();
        eprintln!("Rustick smoke actions: {actions:?}");
        for action in actions {
            eprintln!("Rustick smoke apply: {action}");
            if let Some(text) = action.strip_prefix("type:") {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        if !state.note.body.is_empty() && !state.note.body.ends_with('\n') {
                            state.note.body.push('\n');
                        }
                        state.note.body.push_str(text);
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "pin" {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        state.note.pinned = !state.note.pinned;
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "fold" {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        state.note.collapsed = !state.note.collapsed;
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "color:blue" {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        state.note.color = rustick_core::NoteColor::Blue;
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "new" {
                self.create_note(true);
            } else if action == "open_manager" {
                self.manager.visible = true;
            } else if action == "quit" {
                self.flush_all();
                self.quit = true;
            } else {
                eprintln!("Rustick: unknown smoke action '{action}'");
            }
            eprintln!("Rustick smoke done: {action}");
        }
        self.status = Some(format!("Smoke actions applied: {}", self.smoke_actions.join(",")));
    }

    fn restore_open_stickies(&mut self) {
        let open = self.store.list_open_windows().unwrap_or_default();
        if open.is_empty() {
            let notes = self.store.list_notes().unwrap_or_default();
            if notes.is_empty() {
                self.create_note(true);
                self.status = Some("已创建一张新便签，可从托盘继续新建。".into());
            }
            return;
        }
        for ws in open {
            self.open_sticky(ws.note_id);
        }
    }

    fn create_note(&mut self, open: bool) -> Uuid {
        let note = Note::new("");
        let id = note.id;
        if let Err(e) = self.store.upsert_note(&note) {
            self.status = Some(format!("创建失败: {e}"));
            return id;
        }
        let mut ws = WindowState::default_for(id);
        ws.open = open;
        let _ = self.store.upsert_window_state(&ws);
        if open {
            let mut sticky = StickyUiState::from_note(note);
            sticky.cached_win = ws;
            self.stickies.insert(id, sticky);
        }
        id
    }

    fn open_sticky(&mut self, id: Uuid) {
        if self.stickies.contains_key(&id) {
            return;
        }
        let Some(note) = self.store.get_note(id).ok().flatten() else {
            return;
        };
        if note.is_deleted() {
            return;
        }
        let mut ws = self
            .store
            .get_window_state(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| WindowState::default_for(id));
        ws.open = true;
        let _ = self.store.upsert_window_state(&ws);
        let mut sticky = StickyUiState::from_note(note);
        sticky.cached_win = ws;
        self.stickies.insert(id, sticky);
    }

    fn hide_sticky(&mut self, id: Uuid) {
        if let Some(mut state) = self.stickies.remove(&id) {
            if state.dirty {
                flush_note(&self.store, &mut state);
            }
        }
        let mut ws = self
            .store
            .get_window_state(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| WindowState::default_for(id));
        ws.open = false;
        let _ = self.store.upsert_window_state(&ws);
    }

    fn delete_note(&mut self, id: Uuid) {
        self.hide_sticky(id);
        if let Err(e) = self.store.soft_delete_note(id) {
            self.status = Some(format!("删除失败: {e}"));
        }
    }

    fn show_all(&mut self) {
        let notes = self.store.list_notes().unwrap_or_default();
        for n in notes {
            self.open_sticky(n.id);
        }
    }

    fn hide_all(&mut self) {
        let ids: Vec<Uuid> = self.stickies.keys().copied().collect();
        for id in ids {
            self.hide_sticky(id);
        }
    }

    fn handle_actions(&mut self, actions: Vec<AppAction>, ctx: &egui::Context) {
        for action in actions {
            match action {
                AppAction::NewNote => {
                    self.create_note(true);
                }
                AppAction::OpenSticky(id) => self.open_sticky(id),
                AppAction::HideSticky(id) => self.hide_sticky(id),
                AppAction::DeleteNote(id) => self.delete_note(id),
                AppAction::ShowAll => self.show_all(),
                AppAction::HideAll => self.hide_all(),
                AppAction::OpenManager => {
                    self.manager.visible = true;
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                AppAction::Quit => {
                    self.flush_all();
                    self.quit = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn flush_all(&mut self) {
        for state in self.stickies.values_mut() {
            if state.dirty {
                flush_note(&self.store, state);
            }
        }
    }

    fn apply_tray(&mut self, ctx: &egui::Context) {
        let cmds = if let Some(tray) = &self.tray {
            tray.poll()
        } else {
            Vec::new()
        };
        let actions: Vec<AppAction> = cmds
            .into_iter()
            .map(|c| match c {
                TrayCommand::NewNote => AppAction::NewNote,
                TrayCommand::ShowAll => AppAction::ShowAll,
                TrayCommand::HideAll => AppAction::HideAll,
                TrayCommand::OpenManager => AppAction::OpenManager,
                TrayCommand::Quit => AppAction::Quit,
            })
            .collect();
        self.handle_actions(actions, ctx);
    }
}

impl eframe::App for RustickApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.first_frame {
            self.first_frame = false;
            self.restore_open_stickies();
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            if self.manager.visible {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            } else if self.tray.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            } else {
                self.manager.visible = true;
            }
            self.run_smoke_actions();
            if self.quit {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else if self.manager.visible {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            }
        }

        self.apply_tray(ctx);

        if ctx.input(|i| i.viewport().close_requested()) && !self.quit {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.flush_all();
            if self.tray.is_some() {
                self.manager.visible = false;
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            } else {
                self.quit = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }

        let mut actions = Vec::new();

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.manager.visible {
                show_manager(ui, &self.store, &mut self.manager, &mut actions);
                if let Some(status) = &self.status {
                    ui.separator();
                    ui.label(status);
                }
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label("Rustick 正在托盘运行");
                    ui.add_space(8.0);
                    if ui.button("打开管理器").clicked() {
                        actions.push(AppAction::OpenManager);
                    }
                });
            }
            if self.tray.is_none() {
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("退出").clicked() {
                        actions.push(AppAction::Quit);
                    }
                });
            }
        });

        let ids: Vec<Uuid> = self.stickies.keys().copied().collect();
        for id in ids {
            if let Some(state) = self.stickies.get_mut(&id) {
                show_sticky_viewport(ctx, &self.store, state, &mut actions);
            }
        }

        self.handle_actions(actions, ctx);

        // Poll tray + autosave timers; keep this slow to stay light on CPU.
        if self.stickies.values().any(|s| s.dirty) {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_all();
    }
}

fn configure_cjk_fonts(ctx: &egui::Context) {
    let candidates = [
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    let mut fonts = egui::FontDefinitions::default();
    for path in candidates {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        fonts.font_data.insert(
            "rustick_cjk".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "rustick_cjk".to_owned());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push("rustick_cjk".to_owned());
        ctx.set_fonts(fonts);
        return;
    }
}
