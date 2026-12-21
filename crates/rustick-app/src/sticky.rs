use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{
    self, Color32, CornerRadius, FontId, Frame, Margin, RichText, Sense, Shadow, Stroke, Ui, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId,
};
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
    pub cached_win: WindowState,
}

impl StickyUiState {
    pub fn from_note(note: Note) -> Self {
        let id = note.id;
        Self {
            note,
            dirty: false,
            last_edit: None,
            error: None,
            textures: HashMap::new(),
            cached_win: WindowState::default_for(id),
        }
    }
}

pub fn paper_rgb(color: NoteColor) -> (u8, u8, u8) {
    match color {
        NoteColor::Yellow => (255, 241, 118),
        NoteColor::Blue => (129, 212, 250),
        NoteColor::Pink => (244, 143, 177),
        NoteColor::Green => (174, 213, 129),
        NoteColor::Gray => (224, 224, 224),
    }
}

pub fn color_to_egui(color: NoteColor, opacity: f32) -> Color32 {
    let (r, g, b) = paper_rgb(color);
    let a = (opacity.clamp(MIN_OPACITY, MAX_OPACITY) * 255.0) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn ink_on(color: NoteColor) -> Color32 {
    match color {
        NoteColor::Yellow | NoteColor::Green | NoteColor::Gray => Color32::from_rgb(45, 42, 36),
        NoteColor::Blue => Color32::from_rgb(20, 50, 80),
        NoteColor::Pink => Color32::from_rgb(70, 20, 40),
    }
}

fn bar_tint(color: NoteColor) -> Color32 {
    let (r, g, b) = paper_rgb(color);
    Color32::from_rgba_unmultiplied(
        r.saturating_sub(28),
        g.saturating_sub(28),
        b.saturating_sub(28),
        255,
    )
}

pub fn show_sticky_viewport(
    ctx: &egui::Context,
    store: &SqliteStore,
    state: &mut StickyUiState,
    actions: &mut Vec<AppAction>,
) {
    let id = state.note.id;
    let viewport_id = ViewportId::from_hash_of(("sticky", id));
    let title = if state.note.title.trim().is_empty() {
        "便签".to_string()
    } else {
        state.note.title.clone()
    };

    let height = if state.note.collapsed {
        40.0
    } else {
        state.cached_win.height.max(160.0)
    };
    let mut builder = ViewportBuilder::default()
        .with_title(format!("Rustick — {title}"))
        .with_app_id("dev.rustick.notes")
        .with_decorations(false)
        .with_resizable(true)
        .with_transparent(true)
        .with_taskbar(false)
        .with_inner_size([state.cached_win.width.max(220.0), height])
        .with_min_inner_size([180.0, 40.0]);
    if state.note.pinned {
        builder = builder.with_always_on_top();
    }

    let mut close_requested = false;
    let ink = ink_on(state.note.color);
    let paper = color_to_egui(state.note.color, state.note.opacity);
    let bar = bar_tint(state.note.color);

    ctx.show_viewport_immediate(viewport_id, builder, |ctx, _class| {
        if ctx.input(|i| i.viewport().close_requested()) {
            close_requested = true;
        }

        let frame = Frame::new()
            .fill(paper)
            .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(30)))
            .corner_radius(CornerRadius::same(10))
            .shadow(Shadow {
                offset: [0, 6],
                blur: 18,
                spread: 0,
                color: Color32::from_black_alpha(40),
            })
            .inner_margin(Margin::ZERO);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            // Title bar (drag area)
            let bar_h = 36.0;
            let (bar_rect, bar_resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::click_and_drag());
            ui.painter().rect_filled(
                bar_rect,
                CornerRadius {
                    nw: 10,
                    ne: 10,
                    sw: 0,
                    se: 0,
                },
                bar,
            );
            if bar_resp.dragged() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if bar_resp.double_clicked() {
                state.note.collapsed = !state.note.collapsed;
                mark_dirty(state);
                let h = if state.note.collapsed { 40.0 } else { 240.0 };
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                    state.cached_win.width.max(220.0),
                    h,
                )));
            }

            ui.scope_builder(egui::UiBuilder::new().max_rect(bar_rect), |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(8.0);
                    // Color dots
                    for c in NoteColor::ALL {
                        let (cr, cg, cb) = paper_rgb(c);
                        let selected = state.note.color == c;
                        let size = if selected { 14.0 } else { 12.0 };
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::splat(size), Sense::click());
                        ui.painter().circle_filled(
                            rect.center(),
                            size * 0.45,
                            Color32::from_rgb(cr, cg, cb),
                        );
                        if selected {
                            ui.painter().circle_stroke(
                                rect.center(),
                                size * 0.45,
                                Stroke::new(1.5_f32, ink),
                            );
                        }
                        if resp.clicked() {
                            state.note.color = c;
                            mark_dirty(state);
                        }
                        resp.on_hover_text(c.label());
                    }

                    ui.add_space(6.0);
                    let title_w = (ui.available_width() - 110.0).max(60.0);
                    let title_edit = egui::TextEdit::singleline(&mut state.note.title)
                        .desired_width(title_w)
                        .frame(false)
                        .text_color(ink)
                        .hint_text("标题");
                    if ui.add(title_edit).changed() {
                        mark_dirty(state);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(6.0);
                        if icon_btn(ui, "×", ink, "关闭窗口（不删除）").clicked() {
                            close_requested = true;
                        }
                        if icon_btn(
                            ui,
                            if state.note.collapsed { "▢" } else { "–" },
                            ink,
                            "折叠 / 展开",
                        )
                        .clicked()
                        {
                            state.note.collapsed = !state.note.collapsed;
                            mark_dirty(state);
                            let h = if state.note.collapsed { 40.0 } else { 240.0 };
                            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                                state.cached_win.width.max(220.0),
                                h,
                            )));
                        }
                        let pin_label = if state.note.pinned { "📌" } else { "📍" };
                        if icon_btn(ui, pin_label, ink, "置顶").clicked() {
                            state.note.pinned = !state.note.pinned;
                            mark_dirty(state);
                            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(
                                if state.note.pinned {
                                    egui::WindowLevel::AlwaysOnTop
                                } else {
                                    egui::WindowLevel::Normal
                                },
                            ));
                        }
                        ui.menu_button(RichText::new("⋯").color(ink), |ui| {
                            ui.set_min_width(120.0);
                            if ui.button("插入图片").clicked() {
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
                                ui.close_menu();
                            }
                            if ui.button("加粗标记").clicked() {
                                wrap_selection_or_insert(&mut state.note.body, "**", "**");
                                mark_dirty(state);
                                ui.close_menu();
                            }
                            if ui.button("列表标记").clicked() {
                                state.note.body.push_str("\n- ");
                                mark_dirty(state);
                                ui.close_menu();
                            }
                            ui.separator();
                            ui.label("透明度");
                            let before = state.note.opacity;
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut state.note.opacity,
                                        MIN_OPACITY..=MAX_OPACITY,
                                    )
                                    .show_value(false),
                                )
                                .changed()
                            {
                                let o = state.note.opacity;
                                state.note.set_opacity(o);
                                if (state.note.opacity - before).abs() > f32::EPSILON {
                                    mark_dirty(state);
                                }
                            }
                            ui.separator();
                            if ui.button("删除便签").clicked() {
                                actions.push(AppAction::DeleteNote(id));
                                ui.close_menu();
                            }
                        });
                    });
                });
            });

            if let Some(err) = &state.error {
                ui.colored_label(Color32::from_rgb(160, 30, 30), err);
            }

            if !state.note.collapsed {
                ui.add_space(4.0);
                let edit_h = (ui.available_height() - 8.0).max(80.0);
                let edit = ui.add_sized(
                    Vec2::new(ui.available_width() - 8.0, edit_h),
                    egui::TextEdit::multiline(&mut state.note.body)
                        .frame(false)
                        .text_color(ink)
                        .font(FontId::proportional(15.0))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 6)),
                );
                if edit.changed() {
                    mark_dirty(state);
                }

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

                show_attachments(ui, ctx, store, state, ink);
            }
        });

    });

    if close_requested {
        actions.push(AppAction::HideSticky(id));
    }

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

fn icon_btn(ui: &mut Ui, label: &str, color: Color32, tip: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(color).size(14.0))
            .frame(false)
            .min_size(Vec2::splat(22.0)),
    )
    .on_hover_text(tip)
}

fn mark_dirty(state: &mut StickyUiState) {
    state.dirty = true;
    state.last_edit = Some(Instant::now());
}

pub fn flush_note(store: &SqliteStore, state: &mut StickyUiState) {
    state.note.touch();
    match store.upsert_note(&state.note) {
        Ok(()) => {
            state.dirty = false;
            state.error = None;
            let mut ws = store
                .get_window_state(state.note.id)
                .ok()
                .flatten()
                .unwrap_or_else(|| WindowState::default_for(state.note.id));
            ws.open = true;
            state.cached_win = ws.clone();
            let _ = store.upsert_window_state(&ws);
        }
        Err(e) => state.error = Some(format!("保存失败: {e}")),
    }
}

fn wrap_selection_or_insert(body: &mut String, left: &str, right: &str) {
    body.push_str(left);
    body.push_str("文本");
    body.push_str(right);
}

fn attach_image(
    store: &SqliteStore,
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
    store: &SqliteStore,
    state: &mut StickyUiState,
    ink: Color32,
) {
    let attachments = store.list_attachments(state.note.id).unwrap_or_default();
    if attachments.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new("附件").color(ink).small());
    ui.horizontal_wrapped(|ui| {
        for att in attachments {
            let path = store.attachment_absolute_path(&att);
            let tex = state
                .textures
                .entry(att.id)
                .or_insert_with(|| load_texture(ctx, &path, att.id));
            ui.add(egui::Image::new(egui::load::SizedTexture::from_handle(tex)).max_height(56.0));
            if ui
                .add(egui::Label::new(RichText::new("✕").color(ink)).sense(Sense::click()))
                .clicked()
            {
                let _ = store.remove_attachment(att.id);
                state.textures.remove(&att.id);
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
