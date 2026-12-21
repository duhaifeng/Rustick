use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{self, Color32, RichText, Sense, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use parking_lot::Mutex;
use rustick_core::{Note, NoteColor, NoteStore, WindowState, MAX_OPACITY, MIN_OPACITY};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::app::AppAction;

pub struct StickyUiState {
    pub note: Note,
    pub dirty: bool,
    pub last_edit: Option<Instant>,
    pub error: Option<String>,
    pub textures: HashMap<Uuid, egui::TextureHandle>,
}

impl StickyUiState {
    pub fn from_note(note: Note) -> Self {
        Self {
            note,
            dirty: false,
            last_edit: None,
            error: None,
            textures: HashMap::new(),
        }
    }
}

pub fn color_to_egui(color: NoteColor, opacity: f32) -> Color32 {
    let (r, g, b) = match color {
        NoteColor::Yellow => (255, 244, 140),
        NoteColor::Blue => (170, 210, 255),
        NoteColor::Pink => (255, 190, 210),
        NoteColor::Green => (180, 230, 180),
        NoteColor::Gray => (210, 210, 210),
    };
    let a = (opacity.clamp(MIN_OPACITY, MAX_OPACITY) * 255.0) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub fn show_sticky_viewport(
    ctx: &egui::Context,
    store: &Arc<Mutex<SqliteStore>>,
    state: &mut StickyUiState,
    actions: &mut Vec<AppAction>,
) {
    let id = state.note.id;
    let viewport_id = ViewportId::from_hash_of(("sticky", id));
    let title = if state.note.title.trim().is_empty() {
        "Untitled".to_string()
    } else {
        state.note.title.clone()
    };

    let ws = store
        .lock()
        .get_window_state(id)
        .ok()
        .flatten()
        .unwrap_or_else(|| WindowState::default_for(id));
    let height = if state.note.collapsed {
        48.0
    } else {
        ws.height.max(120.0)
    };
    let mut builder = ViewportBuilder::default()
        .with_title(format!("Rustick — {title}"))
        .with_decorations(true)
        .with_resizable(true)
        .with_inner_size([ws.width.max(200.0), height])
        .with_position([ws.pos_x, ws.pos_y]);
    if state.note.pinned {
        builder = builder.with_always_on_top();
    }

    let mut close_requested = false;
    ctx.show_viewport_immediate(viewport_id, builder, |ctx, _class| {
        if ctx.input(|i| i.viewport().close_requested()) {
            close_requested = true;
        }

        let bg = color_to_egui(state.note.color, state.note.opacity);
        let mut frame = egui::Frame::central_panel(&ctx.style());
        frame.fill = bg;
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let title_edit = ui.add(
                    egui::TextEdit::singleline(&mut state.note.title)
                        .desired_width(120.0)
                        .hint_text("Title"),
                );
                if title_edit.changed() {
                    mark_dirty(state);
                }

                ui.menu_button("Color", |ui| {
                    for c in NoteColor::ALL {
                        if ui
                            .selectable_label(state.note.color == c, c.label())
                            .clicked()
                        {
                            state.note.color = c;
                            mark_dirty(state);
                            ui.close_menu();
                        }
                    }
                });

                if ui
                    .selectable_label(state.note.pinned, "Pin")
                    .on_hover_text("Always on top (best effort)")
                    .clicked()
                {
                    state.note.pinned = !state.note.pinned;
                    mark_dirty(state);
                    ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if state.note.pinned {
                        egui::WindowLevel::AlwaysOnTop
                    } else {
                        egui::WindowLevel::Normal
                    }));
                }

                if ui
                    .selectable_label(state.note.collapsed, "Fold")
                    .clicked()
                {
                    state.note.collapsed = !state.note.collapsed;
                    mark_dirty(state);
                    let h = if state.note.collapsed { 48.0 } else { 240.0 };
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(280.0, h)));
                }

                let before_opacity = state.note.opacity;
                let opacity_resp = ui.add(
                    egui::Slider::new(&mut state.note.opacity, MIN_OPACITY..=MAX_OPACITY)
                        .show_value(false)
                        .text("α"),
                );
                if opacity_resp.changed() || opacity_resp.drag_stopped() {
                    let o = state.note.opacity;
                    state.note.set_opacity(o);
                    if (state.note.opacity - before_opacity).abs() > f32::EPSILON {
                        mark_dirty(state);
                    }
                }

                if ui.button("Hide").clicked() {
                    close_requested = true;
                }

                ui.menu_button("⋯", |ui| {
                    if ui.button("Delete note").clicked() {
                        actions.push(AppAction::DeleteNote(id));
                        ui.close_menu();
                    }
                });
            });

            if let Some(err) = &state.error {
                ui.colored_label(Color32::DARK_RED, err);
            }

            if !state.note.collapsed {
                ui.horizontal(|ui| {
                    if ui.button("B").on_hover_text("Bold").clicked() {
                        wrap_selection_or_insert(&mut state.note.body, "**", "**");
                        mark_dirty(state);
                    }
                    if ui.button("List").clicked() {
                        state.note.body.push_str("\n- ");
                        mark_dirty(state);
                    }
                    if ui.button("Image").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Image", &["png", "jpg", "jpeg", "gif", "webp"])
                            .pick_file()
                        {
                            match attach_image(store, &mut state.note, &path) {
                                Ok(()) => {
                                    state.error = None;
                                    mark_dirty(state);
                                }
                                Err(e) => state.error = Some(e),
                            }
                        }
                    }
                    if ui.button("Save").clicked() {
                        flush_note(store, state);
                    }
                });

                let edit = ui.add_sized(
                    ui.available_size() - Vec2::new(0.0, 80.0),
                    egui::TextEdit::multiline(&mut state.note.body)
                        .desired_width(f32::INFINITY)
                        .code_editor(),
                );
                if edit.changed() {
                    mark_dirty(state);
                }

                // Handle file drop.
                let dropped: Vec<egui::DroppedFile> = ctx.input(|i| i.raw.dropped_files.clone());
                for file in dropped {
                    if let Some(path) = file.path {
                        match attach_image(store, &mut state.note, &path) {
                            Ok(()) => {
                                state.error = None;
                                mark_dirty(state);
                            }
                            Err(e) => state.error = Some(e),
                        }
                    }
                }

                show_attachments(ui, ctx, store, state);
            }
        });

        // Apply pin on first show / when toggled.
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if state.note.pinned {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }));
    });

    if close_requested {
        actions.push(AppAction::HideSticky(id));
    }

    // Debounced autosave.
    if state.dirty {
        let due = state
            .last_edit
            .map(|t| t.elapsed() >= Duration::from_millis(400))
            .unwrap_or(false);
        if due {
            flush_note(store, state);
        }
    }
}

fn mark_dirty(state: &mut StickyUiState) {
    state.dirty = true;
    state.last_edit = Some(Instant::now());
}

pub fn flush_note(store: &Arc<Mutex<SqliteStore>>, state: &mut StickyUiState) {
    state.note.touch();
    match store.lock().upsert_note(&state.note) {
        Ok(()) => {
            state.dirty = false;
            state.error = None;
            let ws = store
                .lock()
                .get_window_state(state.note.id)
                .ok()
                .flatten()
                .unwrap_or_else(|| WindowState::default_for(state.note.id));
            let mut ws = ws;
            ws.open = true;
            let _ = store.lock().upsert_window_state(&ws);
        }
        Err(e) => state.error = Some(format!("Save failed: {e}")),
    }
}

fn wrap_selection_or_insert(body: &mut String, left: &str, right: &str) {
    // egui TextEdit selection is not easily available here; append markers.
    body.push_str(left);
    body.push_str("text");
    body.push_str(right);
}

fn attach_image(
    store: &Arc<Mutex<SqliteStore>>,
    note: &mut Note,
    path: &PathBuf,
) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("image.bin")
        .to_string();
    let att = store
        .lock()
        .add_attachment(note.id, &filename, "", &bytes)
        .map_err(|e| e.to_string())?;
    let md = Note::attachment_markdown(att.id, &filename);
    if !note.body.is_empty() && !note.body.ends_with('\n') {
        note.body.push('\n');
    }
    note.body.push_str(&md);
    note.body.push('\n');
    Ok(())
}

fn show_attachments(
    ui: &mut Ui,
    ctx: &egui::Context,
    store: &Arc<Mutex<SqliteStore>>,
    state: &mut StickyUiState,
) {
    let attachments = match store.lock().list_attachments(state.note.id) {
        Ok(a) => a,
        Err(_) => return,
    };
    if attachments.is_empty() {
        return;
    }
    ui.separator();
    ui.label(RichText::new("Attachments").strong());
    ui.horizontal_wrapped(|ui| {
        for att in attachments {
            let tex = state.textures.entry(att.id).or_insert_with(|| {
                let path = store.lock().attachment_absolute_path(&att);
                load_texture(ctx, &path, att.id)
            });
            ui.add(egui::Image::new(egui::load::SizedTexture::from_handle(tex)).max_height(64.0));
            if ui
                .add(egui::Label::new("✕").sense(Sense::click()))
                .clicked()
            {
                let _ = store.lock().remove_attachment(att.id);
                state.textures.remove(&att.id);
                // Strip markdown reference best-effort.
                let needle = format!("attachment://{}", att.id);
                state.note.body = state
                    .note
                    .body
                    .lines()
                    .filter(|line| !line.contains(&needle))
                    .collect::<Vec<_>>()
                    .join("\n");
                mark_dirty(state);
            }
        }
    });
}

fn load_texture(ctx: &egui::Context, path: &PathBuf, id: Uuid) -> egui::TextureHandle {
    let fallback = ctx.load_texture(
        format!("att-fallback-{id}"),
        egui::ColorImage::new([2, 2], Color32::GRAY),
        Default::default(),
    );
    let Ok(bytes) = std::fs::read(path) else {
        return fallback;
    };
    let Ok(img) = image::load_from_memory(&bytes) else {
        return fallback;
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    ctx.load_texture(format!("att-{id}"), color, Default::default())
}
