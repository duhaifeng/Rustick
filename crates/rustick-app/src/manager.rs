use std::sync::Arc;

use egui::{self, RichText};
use parking_lot::Mutex;
use rustick_core::{AppSettings, NoteStore};
use rustick_store::SqliteStore;
use crate::app::AppAction;

pub struct ManagerState {
    pub visible: bool,
    pub search: String,
    pub settings: AppSettings,
    pub settings_dirty: bool,
    pub status: Option<String>,
}

impl ManagerState {
    pub fn new(settings: AppSettings) -> Self {
        Self {
            visible: false,
            search: String::new(),
            settings,
            settings_dirty: false,
            status: None,
        }
    }
}

pub fn show_manager(
    ui: &mut egui::Ui,
    store: &Arc<Mutex<SqliteStore>>,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    ui.heading("Rustick");
    ui.label(RichText::new("Local sticky notes").weak());
    ui.separator();

    ui.horizontal(|ui| {
        if ui.button("New note").clicked() {
            actions.push(AppAction::NewNote);
        }
        if ui.button("Show all").clicked() {
            actions.push(AppAction::ShowAll);
        }
        if ui.button("Hide all").clicked() {
            actions.push(AppAction::HideAll);
        }
        ui.add(
            egui::TextEdit::singleline(&mut state.search)
                .hint_text("Search…")
                .desired_width(160.0),
        );
    });

    ui.separator();
    egui::ScrollArea::vertical()
        .max_height(280.0)
        .show(ui, |ui| {
            let notes = store.lock().list_notes().unwrap_or_default();
            let q = state.search.to_ascii_lowercase();
            for note in notes {
                if !q.is_empty() {
                    let hay = format!("{} {}", note.title, note.body).to_ascii_lowercase();
                    if !hay.contains(&q) {
                        continue;
                    }
                }
                ui.horizontal(|ui| {
                    ui.label(if note.title.trim().is_empty() {
                        "Untitled"
                    } else {
                        note.title.as_str()
                    });
                    ui.weak(format!("r{}", note.revision));
                    if ui.button("Open").clicked() {
                        actions.push(AppAction::OpenSticky(note.id));
                    }
                    if ui.button("Delete").clicked() {
                        actions.push(AppAction::DeleteNote(note.id));
                    }
                });
            }
        });

    ui.separator();
    ui.collapsing("Sync settings (Phase 2 placeholder)", |ui| {
        ui.label("Self-hosted server credentials — unused in Phase 1.");
        if ui
            .add(egui::TextEdit::singleline(&mut state.settings.server_url).hint_text("Server URL"))
            .changed()
        {
            state.settings_dirty = true;
        }
        if ui
            .add(egui::TextEdit::singleline(&mut state.settings.username).hint_text("Username"))
            .changed()
        {
            state.settings_dirty = true;
        }
        if ui
            .add(
                egui::TextEdit::singleline(&mut state.settings.password)
                    .password(true)
                    .hint_text("Password"),
            )
            .changed()
        {
            state.settings_dirty = true;
        }
        ui.label(format!("Device ID: {}", state.settings.device_id));
        if ui
            .add_enabled(state.settings_dirty, egui::Button::new("Save settings"))
            .clicked()
        {
            match store.lock().save_settings(&state.settings) {
                Ok(()) => {
                    state.settings_dirty = false;
                    state.status = Some("Settings saved.".into());
                }
                Err(e) => state.status = Some(format!("Settings save failed: {e}")),
            }
        }
    });

    if let Some(status) = &state.status {
        ui.label(status);
    }
}
