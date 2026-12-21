use egui::{self, Color32, RichText, Stroke, Vec2};
use rustick_core::{AppSettings, NoteStore};
use rustick_store::SqliteStore;

use crate::app::AppAction;
use crate::sticky::paper_rgb;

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
    store: &SqliteStore,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.heading(RichText::new("Rustick").size(26.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("新建便签").clicked() {
                actions.push(AppAction::NewNote);
            }
        });
    });
    ui.label(RichText::new("桌面便签 · 本地存储").weak());
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        if ui.button("全部显示").clicked() {
            actions.push(AppAction::ShowAll);
        }
        if ui.button("全部隐藏").clicked() {
            actions.push(AppAction::HideAll);
        }
        ui.add(
            egui::TextEdit::singleline(&mut state.search)
                .hint_text("搜索标题或正文…")
                .desired_width(200.0),
        );
    });

    ui.add_space(8.0);
    ui.separator();

    let notes = store.list_notes().unwrap_or_default();
    let q = state.search.to_ascii_lowercase();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(ui.available_height() - 160.0)
        .show(ui, |ui| {
            if notes.is_empty() {
                ui.add_space(24.0);
                ui.label(RichText::new("还没有便签，点右上角「新建便签」开始。").weak());
                return;
            }
            for note in notes {
                if !q.is_empty() {
                    let hay = format!("{} {}", note.title, note.body).to_ascii_lowercase();
                    if !hay.contains(&q) {
                        continue;
                    }
                }
                let (r, g, b) = paper_rgb(note.color);
                let bg = Color32::from_rgb(r, g, b);
                egui::Frame::group(ui.style())
                    .fill(bg.gamma_multiply(0.55))
                    .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(20)))
                    .inner_margin(10.0)
                    .corner_radius(8.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                            ui.painter()
                                .circle_filled(rect.center(), 6.0, Color32::from_rgb(r, g, b));
                            let title = if note.title.trim().is_empty() {
                                "未命名便签"
                            } else {
                                note.title.as_str()
                            };
                            ui.label(RichText::new(title).strong());
                            if note.pinned {
                                ui.label("📌");
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("删除").clicked() {
                                    actions.push(AppAction::DeleteNote(note.id));
                                }
                                if ui.small_button("打开").clicked() {
                                    actions.push(AppAction::OpenSticky(note.id));
                                }
                            });
                        });
                        let preview: String = note
                            .body
                            .chars()
                            .take(80)
                            .collect::<String>()
                            .lines()
                            .take(2)
                            .collect::<Vec<_>>()
                            .join(" · ");
                        if !preview.is_empty() {
                            ui.label(RichText::new(preview).weak().small());
                        }
                    });
                ui.add_space(6.0);
            }
        });

    ui.separator();
    ui.collapsing("同步设置（二期占位）", |ui| {
        ui.label(RichText::new("自建服务器账号 — 第一版不会联网。").weak());
        if ui
            .add(egui::TextEdit::singleline(&mut state.settings.server_url).hint_text("服务器地址"))
            .changed()
        {
            state.settings_dirty = true;
        }
        if ui
            .add(egui::TextEdit::singleline(&mut state.settings.username).hint_text("用户名"))
            .changed()
        {
            state.settings_dirty = true;
        }
        if ui
            .add(
                egui::TextEdit::singleline(&mut state.settings.password)
                    .password(true)
                    .hint_text("密码"),
            )
            .changed()
        {
            state.settings_dirty = true;
        }
        ui.label(format!("设备 ID: {}", state.settings.device_id));
        if ui
            .add_enabled(state.settings_dirty, egui::Button::new("保存设置"))
            .clicked()
        {
            match store.save_settings(&state.settings) {
                Ok(()) => {
                    state.settings_dirty = false;
                    state.status = Some("设置已保存".into());
                }
                Err(e) => state.status = Some(format!("保存失败: {e}")),
            }
        }
    });

    if let Some(status) = &state.status {
        ui.label(status);
    }
}
