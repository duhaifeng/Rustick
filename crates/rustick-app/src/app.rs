use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::{self, ViewportCommand};
use parking_lot::Mutex;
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
    store: Arc<Mutex<SqliteStore>>,
    stickies: HashMap<Uuid, StickyUiState>,
    manager: ManagerState,
    tray: Option<TrayHandle>,
    first_frame: bool,
    quit: bool,
    status: Option<String>,
}

impl RustickApp {
    pub fn new(_cc: &eframe::CreationContext<'_>, store: SqliteStore) -> Self {
        let settings = store.get_settings().unwrap_or_default();
        let tray = TrayHandle::try_create().map(|(h, _)| h);
        if tray.is_none() {
            eprintln!("Rustick: system tray unavailable; use manager window controls.");
        }

        let mut app = Self {
            store: Arc::new(Mutex::new(store)),
            stickies: HashMap::new(),
            manager: ManagerState::new(settings),
            tray,
            first_frame: true,
            quit: false,
            status: None,
        };

        // If tray missing, show manager so the app is usable.
        if app.tray.is_none() {
            app.manager.visible = true;
        }

        app
    }

    fn restore_open_stickies(&mut self) {
        let open = self.store.lock().list_open_windows().unwrap_or_default();
        if open.is_empty() {
            // First run: create a blank sticky.
            let notes = self.store.lock().list_notes().unwrap_or_default();
            if notes.is_empty() {
                self.create_note(true);
                self.status = Some("Welcome! New sticky created. Use tray for more.".into());
            }
            return;
        }
        for ws in open {
            self.open_sticky(ws.note_id, false);
        }
    }

    fn create_note(&mut self, open: bool) -> Uuid {
        let note = Note::new("");
        let id = note.id;
        if let Err(e) = self.store.lock().upsert_note(&note) {
            self.status = Some(format!("Create failed: {e}"));
            return id;
        }
        let mut ws = WindowState::default_for(id);
        ws.open = open;
        let _ = self.store.lock().upsert_window_state(&ws);
        if open {
            self.stickies.insert(id, StickyUiState::from_note(note));
        }
        id
    }

    fn open_sticky(&mut self, id: Uuid, focus_manager_hide: bool) {
        if self.stickies.contains_key(&id) {
            return;
        }
        let Some(note) = self.store.lock().get_note(id).ok().flatten() else {
            return;
        };
        if note.is_deleted() {
            return;
        }
        let mut ws = self
            .store
            .lock()
            .get_window_state(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| WindowState::default_for(id));
        ws.open = true;
        let _ = self.store.lock().upsert_window_state(&ws);
        self.stickies.insert(id, StickyUiState::from_note(note));
        if focus_manager_hide {
            // keep manager as-is
        }
    }

    fn hide_sticky(&mut self, id: Uuid) {
        if let Some(mut state) = self.stickies.remove(&id) {
            if state.dirty {
                flush_note(&self.store, &mut state);
            }
        }
        if let Ok(Some(mut ws)) = self.store.lock().get_window_state(id) {
            ws.open = false;
            let _ = self.store.lock().upsert_window_state(&ws);
        } else {
            let mut ws = WindowState::default_for(id);
            ws.open = false;
            let _ = self.store.lock().upsert_window_state(&ws);
        }
    }

    fn delete_note(&mut self, id: Uuid) {
        self.hide_sticky(id);
        if let Err(e) = self.store.lock().soft_delete_note(id) {
            self.status = Some(format!("Delete failed: {e}"));
        }
    }

    fn show_all(&mut self) {
        let notes = self.store.lock().list_notes().unwrap_or_default();
        for n in notes {
            self.open_sticky(n.id, false);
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
                AppAction::OpenSticky(id) => self.open_sticky(id, false),
                AppAction::HideSticky(id) => self.hide_sticky(id),
                AppAction::DeleteNote(id) => self.delete_note(id),
                AppAction::ShowAll => self.show_all(),
                AppAction::HideAll => self.hide_all(),
                AppAction::OpenManager => {
                    self.manager.visible = true;
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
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
            if self.manager.visible {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            }
        }

        self.apply_tray(ctx);

        // Intercept close on root: hide manager instead of quitting (unless quit flagged).
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.manager.visible = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.flush_all();
        }

        let mut actions = Vec::new();

        // Root viewport = manager when visible.
        if self.manager.visible {
            egui::CentralPanel::default().show(ctx, |ui| {
                show_manager(ui, &self.store, &mut self.manager, &mut actions);
                if let Some(status) = &self.status {
                    ui.separator();
                    ui.label(status);
                }
                if self.tray.is_none() {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Quit").clicked() {
                            actions.push(AppAction::Quit);
                        }
                    });
                }
            });
        } else {
            // Keep a tiny root update so tray polling continues.
            egui::CentralPanel::default().show(ctx, |_ui| {});
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }

        // Sticky viewports.
        let ids: Vec<Uuid> = self.stickies.keys().copied().collect();
        let open_set: HashSet<Uuid> = ids.iter().copied().collect();
        let _ = open_set;
        for id in ids {
            if let Some(state) = self.stickies.get_mut(&id) {
                show_sticky_viewport(ctx, &self.store, state, &mut actions);
            }
        }

        self.handle_actions(actions, ctx);

        // Keep animating while stickies may need autosave timers.
        if self.stickies.values().any(|s| s.dirty) {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_all();
    }
}
