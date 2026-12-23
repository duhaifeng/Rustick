use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::Duration;

use egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Layout, Margin, Pos2, Rect, RichText,
    Sense, Shape, Stroke, StrokeKind, UiBuilder, Vec2, ViewportBuilder, ViewportCommand,
    ViewportId,
};
use rustick_core::{
    AppSettings, Note, NoteStore, MAX_FONT_SIZE, MAX_LINE_HEIGHT, MIN_FONT_SIZE, MIN_LINE_HEIGHT,
};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::app::AppAction;
use crate::i18n::tr;
use crate::sticky::{
    decode_preview, ink_on, paper_rgb, parse_body_parts, parts_to_body, remove_image_markdown,
    thumbnail_max_size, BodyPart, ImagePreview,
};
use crate::theme::{self, palette, ACCENT, MENU_BAR_H, ON_ACCENT, TITLEBAR_H};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Sync,
    About,
}


enum DropTarget {
    /// 空字符串表示默认分组。
    Group(String),
    NewGroup,
}

pub struct ManagerState {
    pub visible: bool,
    pub search: String,
    pub settings: AppSettings,
    pub settings_dirty: bool,
    pub status: Option<String>,
    pub settings_open: bool,
    settings_tab: SettingsTab,
    about_icon: Option<egui::TextureHandle>,
    selected: Option<Uuid>,
    pub(crate) edit_note: Option<Uuid>,
    edit_title: String,
    edit_body: String,
    /// 标题获得焦点时的原文，Esc 用它放弃修改。
    title_origin: String,
    rename_from: Option<String>,
    rename_text: String,
    settings_raise: bool,
    collapsed: HashSet<String>,
    dragging: Option<Uuid>,
    drop_targets: Vec<(Rect, DropTarget)>,
    /// 当前帧里每条便签行的位置，用来做同组排序落点。
    note_rows: Vec<(Rect, Uuid, String)>,
    new_group_for: Option<Uuid>,
    new_group_name: String,
    textures: HashMap<Uuid, egui::TextureHandle>,
    image_loads: HashMap<Uuid, mpsc::Receiver<Option<egui::ColorImage>>>,
    image_failed: HashSet<Uuid>,
    pub preview: ImagePreview,
}

impl ManagerState {
    pub fn new(settings: AppSettings) -> Self {
        Self {
            visible: false,
            search: String::new(),
            settings,
            settings_dirty: false,
            status: None,
            settings_open: false,
            settings_tab: SettingsTab::General,
            about_icon: None,
            selected: None,
            edit_note: None,
            edit_title: String::new(),
            edit_body: String::new(),
            title_origin: String::new(),
            rename_from: None,
            rename_text: String::new(),
            settings_raise: false,
            collapsed: HashSet::new(),
            dragging: None,
            drop_targets: Vec::new(),
            note_rows: Vec::new(),
            new_group_for: None,
            new_group_name: String::new(),
            textures: HashMap::new(),
            image_loads: HashMap::new(),
            image_failed: HashSet::new(),
            preview: ImagePreview::new(),
        }
    }

    pub fn open_settings(&mut self) {
        self.settings_tab = SettingsTab::General;
        self.settings_open = true;
        self.settings_raise = true;
    }
}

/// 「写便签」图标按钮：平时只有线条，悬停时才出现底色。
fn new_note_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    if resp.hovered() {
        let fill = if resp.is_pointer_button_down_on() {
            palette().border
        } else {
            palette().hover
        };
        ui.painter().rect_filled(rect, 8.0, fill);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    // 缺角方框 + 斜放的笔，按 24 格坐标缩放绘制。
    let stroke = Stroke::new(1.6_f32, palette().accent_deep);
    let at =
        |x: f32, y: f32| rect.center() + (Vec2::new(x, y) - Vec2::splat(12.0)) * (19.0 / 24.0);
    let painter = ui.painter();
    painter.add(Shape::line(
        [
            (12.0, 4.0),
            (6.0, 4.0),
            (4.6, 4.6),
            (4.0, 6.0),
            (4.0, 18.0),
            (4.6, 19.4),
            (6.0, 20.0),
            (18.0, 20.0),
            (19.4, 19.4),
            (20.0, 18.0),
            (20.0, 12.0),
        ]
        .map(|(x, y)| at(x, y))
        .to_vec(),
        stroke,
    ));
    painter.add(Shape::closed_line(
        [(18.5, 2.5), (21.5, 5.5), (12.5, 14.5), (8.8, 15.2), (9.5, 11.5)]
            .map(|(x, y)| at(x, y))
            .to_vec(),
        stroke,
    ));
    resp.on_hover_text(tr("新建便签", "New Note"))
}

pub fn show_manager(
    ui: &mut egui::Ui,
    notes: &[Note],
    groups: &[String],
    store: &SqliteStore,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    let ctx = ui.ctx().clone();
    state.drop_targets.clear();
    state.note_rows.clear();

    // 仅作用于管理器界面的样式：更大的间距与圆角。
    {
        let style = ui.style_mut();
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
    }

    // rustick-app/src/theme.rs titlebar_drag
    theme::titlebar_drag(ui);

    // macOS 的菜单在屏幕顶部，见 rustick-app/src/tray.rs install_app_menu。
    if !cfg!(target_os = "macos") {
        egui::TopBottomPanel::top("manager-menu")
            .exact_height(MENU_BAR_H)
            .frame(
                egui::Frame::new()
                    .fill(palette().bg)
                    .inner_margin(Margin {
                        left: 12,
                        right: 12,
                        top: 4,
                        bottom: 0,
                    })
                    .stroke(Stroke::new(1.0_f32, palette().border)),
            )
            .show_inside(ui, |ui| {
                egui::menu::bar(ui, |ui| {
                    ui.menu_button(tr("文件", "File"), |ui| {
                        if ui
                            .button(tr("导入便签…", "Import Notes…"))
                            .on_hover_text(tr("从 zip 导入，已有便签 ID 会跳过", "Import from a zip; notes that already exist are skipped"))
                            .clicked()
                        {
                            actions.push(AppAction::ImportNotes);
                            ui.close_menu();
                        }
                        if ui
                            .button(tr("导出便签…", "Export Notes…"))
                            .on_hover_text(tr("将全部便签导出为 zip", "Export all notes to a zip"))
                            .clicked()
                        {
                            actions.push(AppAction::ExportNotes);
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(tr("设置", "Settings"), |ui| {
                        if ui.button(tr("偏好设置…", "Preferences…")).clicked() {
                            actions.push(AppAction::OpenSettings);
                            ui.close_menu();
                        }
                        if ui.button(tr("关于 Rustick", "About Rustick")).clicked() {
                            state.settings_tab = SettingsTab::About;
                            state.settings_open = true;
                            state.settings_raise = true;
                            ui.close_menu();
                        }
                    });
                });
            });
    }

    let selected_id = state
        .selected
        .filter(|id| notes.iter().any(|n| n.id == *id))
        .or_else(|| notes.first().map(|n| n.id));
    let dragging = state.dragging.is_some();

    // 左侧栏：搜索 / 新建 + 分组便签列表 + 底部拖拽新建分组区。
    let sidebar = egui::SidePanel::left("manager-sidebar")
        .exact_width(264.0)
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(Margin {
                    left: 12,
                    right: 12,
                    top: 10 + TITLEBAR_H as i8,
                    bottom: 12,
                }),
        )
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if new_note_button(ui).clicked() {
                        actions.push(AppAction::NewNote);
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut state.search)
                            .hint_text(tr("🔍 搜索", "🔍 Search"))
                            .margin(Margin::symmetric(10, 7))
                            .desired_width(ui.available_width()),
                    );
                });
            });
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    notes.len(),
                    tr("张便签", if notes.len() == 1 { "note" } else { "notes" })
                ))
                    .color(palette().muted)
                    .size(12.0),
            );

            // 分组列表：默认分组在前，其余按名称排序。空分组来自 groups 表，不随便签删光而消失。
            let mut names = groups.to_vec();
            for note in notes {
                if !note.group_name.is_empty() && !names.iter().any(|name| name == &note.group_name)
                {
                    names.push(note.group_name.clone());
                }
            }
            names.sort_by_key(|n| n.to_lowercase());
            names.dedup();
            let q = state.search.to_lowercase();

            let list_h = (ui.available_height() - 62.0).max(100.0);
            let scroll = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(list_h)
                .show(ui, |ui| {
                    if notes.is_empty() && names.is_empty() {
                        ui.add_space(48.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(tr("还没有便签", "No notes yet")).font(theme::bold(16.0)));
                            ui.label(RichText::new(tr("点搜索框右侧的按钮新建", "Use the button next to search")).color(palette().muted).size(12.5));
                        });
                        return;
                    }
                    let mut any = false;
                    for name in std::iter::once(String::new()).chain(names.iter().cloned()) {
                        let mut matched: Vec<&Note> = notes
                            .iter()
                            .filter(|n| n.group_name == name)
                            .filter(|n| {
                                q.is_empty()
                                    || format!("{} {}", n.title, n.body)
                                        .to_lowercase()
                                        .contains(&q)
                            })
                            .collect();
                        matched.sort_by_key(|n| n.sort_order);
                        if matched.is_empty() && !q.is_empty() {
                            continue;
                        }
                        any = true;
                        show_group(ui, &name, &matched, selected_id, state, actions);
                    }
                    if !any {
                        ui.add_space(24.0);
                        ui.label(RichText::new(tr("没有匹配的便签", "No matching notes")).color(palette().muted));
                    }
                });

            // 底部：拖到此处新建分组
            let (zone, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::hover());
            let (zone_line, zone_text) = if dragging {
                (palette().accent_deep, palette().accent_deep)
            } else {
                (palette().border, palette().muted)
            };
            let corners = [
                zone.left_top(),
                zone.right_top(),
                zone.right_bottom(),
                zone.left_bottom(),
                zone.left_top(),
            ];
            ui.painter().extend(Shape::dashed_line(
                &corners,
                Stroke::new(1.2_f32, zone_line),
                6.0,
                4.0,
            ));
            ui.painter().text(
                zone.center(),
                Align2::CENTER_CENTER,
                if dragging {
                    tr("松开鼠标，新建分组", "Release to create a group")
                } else {
                    tr("拖动便签到这里，新建分组", "Drag a note here to create a group")
                },
                egui::FontId::proportional(12.5),
                zone_text,
            );
            state.drop_targets.push((zone, DropTarget::NewGroup));
            scroll.inner_rect
        });
    let viewport = sidebar.inner;

    // 右侧：选中便签的预览，底色跟随便签颜色。
    let selected = selected_id.and_then(|id| notes.iter().find(|n| n.id == id));
    let pane_fill = selected.map_or(ui.visuals().panel_fill, |n| {
        // 编辑区只带一点便签色，大面积铺满会和侧栏冲突。
        let (r, g, b) = paper_rgb(n.color);
        let tint = if ui.visuals().dark_mode { 0.1 } else { 0.32 };
        palette().surface.lerp_to_gamma(Color32::from_rgb(r, g, b), tint)
    });
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(pane_fill)
                .inner_margin(Margin {
                    left: 32,
                    right: 28,
                    top: 16 + TITLEBAR_H as i8,
                    bottom: 20,
                }),
        )
        .show_inside(ui, |ui| show_preview(ui, selected, store, state, actions));

    // 拖动：跟随指针的提示 + 目标高亮 + 松开后落位
    if let Some(id) = state.dragging {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let pos = ctx.input(|i| i.pointer.latest_pos());
        let note = notes.iter().find(|n| n.id == id);
        let hit = pos.and_then(|p| {
            state.drop_targets.iter().rev().find(|(rect, target)| {
                rect.contains(p) && (matches!(target, DropTarget::NewGroup) || viewport.contains(p))
            })
        });
        if let (Some(pos), Some(note)) = (pos, note) {
            egui::Area::new(egui::Id::new("manager-drag-ghost"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos + Vec2::new(14.0, 14.0))
                .interactable(false)
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(RichText::new(note_title(note)).font(theme::bold(13.5)));
                    });
                });
        }
        let row_hit = pos.and_then(|p| {
            state
                .note_rows
                .iter()
                .rev()
                .find(|(rect, _, _)| rect.contains(p) && viewport.contains(p))
        });
        let same_group_reorder = note.is_some_and(|note| {
            state.search.is_empty()
                && row_hit.is_some_and(|(_, target_id, group)| {
                    *group == note.group_name && *target_id != note.id
                })
        });
        if let Some((rect, target)) = hit {
            if !same_group_reorder {
                let clip = if matches!(target, DropTarget::NewGroup) {
                    ui.clip_rect()
                } else {
                    viewport
                };
                let painter = ui.painter().with_clip_rect(clip);
                painter.rect_filled(*rect, 10.0, ACCENT.gamma_multiply(0.18));
                painter.rect_stroke(
                    *rect,
                    10.0,
                    Stroke::new(1.5_f32, palette().accent_deep),
                    StrokeKind::Inside,
                );
            }
        }
        if let (Some(pos), Some(note), Some((rect, target_id, group))) = (pos, note, row_hit) {
            if state.search.is_empty() && note.group_name == *group && *target_id != note.id {
                let y = if pos.y < rect.center().y {
                    rect.top()
                } else {
                    rect.bottom()
                };
                let painter = ui.painter().with_clip_rect(viewport);
                painter.hline(
                    rect.left() + 8.0..=rect.right() - 8.0,
                    y,
                    Stroke::new(2.0_f32, palette().accent_deep),
                );
            }
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            match (hit.map(|(_, t)| t), note) {
                (Some(DropTarget::Group(name)), Some(note)) if note.group_name != *name => {
                    actions.push(AppAction::SetGroup(id, name.clone()));
                }
                (Some(DropTarget::Group(_)), Some(note))
                    if state.search.is_empty()
                        && row_hit.is_some_and(|(_, target_id, group)| {
                            *group == note.group_name && *target_id != note.id
                        }) =>
                {
                    if let (Some(pos), Some((rect, target_id, _))) = (pos, row_hit) {
                        let before = if pos.y < rect.center().y {
                            Some(*target_id)
                        } else {
                            next_note_id(&state.note_rows, &note.group_name, *target_id)
                                .filter(|next| *next != note.id)
                        };
                        actions.push(AppAction::ReorderNote(id, before));
                    }
                }
                (Some(DropTarget::NewGroup), Some(_)) => {
                    state.new_group_for = Some(id);
                    state.new_group_name.clear();
                }
                _ => {}
            }
            state.dragging = None;
        }
    }

    // 新建分组对话框（拖到底部区域松手后弹出）
    if let Some(id) = state.new_group_for {
        let title = notes
            .iter()
            .find(|n| n.id == id)
            .map(note_title)
            .unwrap_or_default();
        let (mut confirm, mut cancel) = (false, false);
        show_new_group_dialog(&ctx, state, &title, &mut confirm, &mut cancel);
        cancel |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let name = state.new_group_name.trim().to_string();
        if confirm && !name.is_empty() {
            actions.push(AppAction::SetGroup(id, name));
            state.new_group_for = None;
        } else if cancel {
            state.new_group_for = None;
        }
    }
}

fn show_new_group_dialog(
    ctx: &egui::Context,
    state: &mut ManagerState,
    note_title: &str,
    confirm: &mut bool,
    cancel: &mut bool,
) {
    let screen = ctx.screen_rect();
    let dim = egui::Area::new(egui::Id::new("new-group-dim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(70));
            resp
        });

    let visuals = ctx.style().visuals.clone();
    let card = egui::Area::new(egui::Id::new("new-group-card"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(visuals.window_fill)
                .stroke(Stroke::new(1.0_f32, palette().border))
                .corner_radius(CornerRadius::same(16))
                .shadow(egui::Shadow {
                    offset: [0, 12],
                    blur: 28,
                    spread: 0,
                    color: Color32::from_black_alpha(48),
                })
                .inner_margin(Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.label(RichText::new(tr("新建分组", "New Group")).font(theme::bold(17.0)));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            tr("把「{}」放进这个分组", "Move “{}” into this group")
                                .replace("{}", note_title),
                        )
                            .color(palette().muted)
                            .size(13.0),
                    );
                    ui.add_space(12.0);
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut state.new_group_name)
                            .hint_text(tr("分组名称，例如：工作", "Group name, e.g. Work"))
                            .desired_width(300.0)
                            .margin(Margin::symmetric(12, 10)),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        *confirm = true;
                    } else if !edit.has_focus() {
                        edit.request_focus();
                    }
                    ui.add_space(14.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let create =
                            egui::Button::new(RichText::new(tr("创建", "Create")).color(ON_ACCENT))
                                .fill(ACCENT)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(76.0, 34.0));
                        if ui
                            .add_enabled(!state.new_group_name.trim().is_empty(), create)
                            .clicked()
                        {
                            *confirm = true;
                        }
                        if ui
                            .add(egui::Button::new(tr("取消", "Cancel")).min_size(Vec2::new(76.0, 34.0)))
                            .clicked()
                        {
                            *cancel = true;
                        }
                    });
                });
        });
    if dim.inner.clicked() {
        let on_card = dim
            .inner
            .interact_pointer_pos()
            .is_some_and(|p| card.response.rect.contains(p));
        if !on_card {
            *cancel = true;
        }
    }
}

fn note_title(note: &Note) -> String {
    if note.title.trim().is_empty() {
        tr("未命名便签", "Untitled").into()
    } else {
        note.title.clone()
    }
}

fn next_note_id(rows: &[(Rect, Uuid, String)], group: &str, current: Uuid) -> Option<Uuid> {
    let mut seen = false;
    for (_, id, name) in rows {
        if name != group {
            continue;
        }
        if seen {
            return Some(*id);
        }
        if *id == current {
            seen = true;
        }
    }
    None
}

fn show_group(
    ui: &mut egui::Ui,
    name: &str,
    notes: &[&Note],
    selected: Option<Uuid>,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    let collapsed = state.collapsed.contains(name);
    let section = ui.vertical(|ui| {
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
        let on_row = ui.rect_contains_pointer(rect) && state.dragging.is_none();
        let show_disband = on_row && !name.is_empty();
        let text_color = palette().muted;
        let c = Pos2::new(rect.left() + 8.0, rect.center().y);
        let tri = if collapsed {
            vec![
                Pos2::new(c.x - 2.0, c.y - 4.0),
                Pos2::new(c.x - 2.0, c.y + 4.0),
                Pos2::new(c.x + 3.0, c.y),
            ]
        } else {
            vec![
                Pos2::new(c.x - 4.0, c.y - 2.0),
                Pos2::new(c.x + 4.0, c.y - 2.0),
                Pos2::new(c.x, c.y + 3.0),
            ]
        };
        ui.painter()
            .add(Shape::convex_polygon(tri, text_color, Stroke::NONE));
        let right_pad = if show_disband { 30.0 } else { 4.0 };
        ui.painter().text(
            Pos2::new(rect.right() - right_pad, rect.center().y),
            Align2::RIGHT_CENTER,
            notes.len().to_string(),
            egui::FontId::proportional(12.0),
            palette().muted,
        );
        let name_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 18.0, rect.top()),
            Pos2::new(rect.right() - right_pad - 28.0, rect.bottom()),
        );
        let mut name_clicked = false;
        if name.is_empty() {
            ui.painter().text(
                name_rect.left_center(),
                Align2::LEFT_CENTER,
                tr("默认分组", "Default"),
                theme::bold(12.5),
                text_color,
            );
        } else {
            let editing = state.rename_from.as_deref() == Some(name);
            let mut text = if editing {
                state.rename_text.clone()
            } else {
                name.to_string()
            };
            ui.scope_builder(UiBuilder::new().max_rect(name_rect), |ui| {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .id_salt(("group-name", name))
                            .frame(false)
                            .font(theme::bold(12.5))
                            .text_color(text_color)
                            .margin(Margin::symmetric(2, 0))
                            .desired_width(ui.available_width()),
                    );
                    name_clicked = edit.clicked();
                    if edit.gained_focus() {
                        state.rename_from = Some(name.to_string());
                        state.rename_text = name.to_string();
                    } else if state.rename_from.as_deref() == Some(name) {
                        state.rename_text.clone_from(&text);
                    }
                    let esc = edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
                    let enter = edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let on_disband = show_disband
                        && ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| {
                            Rect::from_center_size(
                                Pos2::new(rect.right() - 14.0, rect.center().y),
                                Vec2::splat(22.0),
                            )
                            .contains(p)
                        });
                    if esc {
                        state.rename_from = None;
                        edit.surrender_focus();
                    } else if !on_disband
                        && state.rename_from.as_deref() == Some(name)
                        && (edit.lost_focus() || enter)
                    {
                        let new_name = text.trim().to_string();
                        if !new_name.is_empty() && new_name != name {
                            if state.collapsed.remove(name) {
                                state.collapsed.insert(new_name.clone());
                            }
                            actions.push(AppAction::RenameGroup(name.to_string(), new_name));
                        }
                        state.rename_from = None;
                        if enter {
                            edit.surrender_focus();
                        }
                    }
                });
            });
        }
        let mut disband_hovered = false;
        if show_disband {
            let btn_rect = Rect::from_center_size(
                Pos2::new(rect.right() - 14.0, rect.center().y),
                Vec2::splat(22.0),
            );
            let disband = ui
                .interact(
                    btn_rect,
                    egui::Id::new(("group-disband", name)),
                    Sense::click(),
                )
                .on_hover_text(tr("解散分组，便签回到默认分组", "Ungroup; notes move back to Default"));
            disband_hovered = disband.hovered();
            let icon_color = if disband_hovered {
                palette().danger
            } else {
                text_color.gamma_multiply(0.75)
            };
            if disband_hovered {
                ui.painter()
                    .rect_filled(btn_rect, 6.0, palette().danger.gamma_multiply(0.18));
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let stroke = Stroke::new(1.3_f32, icon_color);
            let left = Rect::from_center_size(
                btn_rect.center() + Vec2::new(-3.2, 0.7),
                Vec2::new(6.5, 8.0),
            );
            let right = Rect::from_center_size(
                btn_rect.center() + Vec2::new(3.4, -0.7),
                Vec2::new(6.5, 8.0),
            );
            ui.painter()
                .rect_stroke(left, 1.2, stroke, StrokeKind::Inside);
            ui.painter()
                .rect_stroke(right, 1.2, stroke, StrokeKind::Inside);
            if disband.clicked() {
                actions.push(AppAction::DeleteGroup(name.to_string()));
            }
        }
        let on_name = ui
            .input(|i| i.pointer.latest_pos())
            .is_some_and(|p| name_rect.contains(p));
        if resp.hovered() && !on_name && !disband_hovered {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() && !name_clicked && !disband_hovered && !state.collapsed.remove(name) {
            state.collapsed.insert(name.to_string());
        }
        if !collapsed {
            if notes.is_empty() {
                ui.label(RichText::new(tr("拖动便签到这里", "Drag notes here")).color(palette().muted).size(12.0));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            for note in notes {
                note_card(ui, note, selected == Some(note.id), state, actions);
            }
        }
    });
    let mut rect = section.response.rect;
    rect.max.x = ui.max_rect().right();
    state.drop_targets.push((
        rect.expand2(Vec2::new(0.0, 2.0)),
        DropTarget::Group(name.to_string()),
    ));
    ui.add_space(6.0);
}

/// 列表行：左侧色条 + 标题 + 时间/摘要；选中时整行铺便签颜色。
fn note_card(
    ui: &mut egui::Ui,
    note: &Note,
    selected: bool,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    let (r, g, b) = paper_rgb(note.color);
    let paper = Color32::from_rgb(r, g, b);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 54.0),
        Sense::click_and_drag(),
    );
    state
        .note_rows
        .push((rect, note.id, note.group_name.clone()));
    let mut painter = ui.painter().clone();
    if state.dragging == Some(note.id) {
        painter.set_opacity(0.4);
    }
    let (title_color, sub_color) = if selected {
        let ink = ink_on(note.color);
        (ink, ink.gamma_multiply(0.7))
    } else {
        (palette().ink, palette().muted)
    };
    let row = rect.shrink2(Vec2::new(0.0, 1.0));
    if selected {
        painter.rect_filled(row, 10.0, paper);
    } else {
        if resp.hovered() {
            painter.rect_filled(row, 10.0, palette().hover);
        }
        let pill = Rect::from_min_max(
            Pos2::new(row.left() + 4.0, row.top() + 12.0),
            Pos2::new(row.left() + 9.0, row.bottom() - 12.0),
        );
        painter.rect_filled(pill, 2.5, paper);
        // 纸色很浅，压一道同色深边才能在暖白侧栏上看出颜色。
        painter.rect_stroke(
            pill,
            2.5,
            Stroke::new(1.0_f32, paper.lerp_to_gamma(palette().ink, 0.22)),
            StrokeKind::Inside,
        );
    }

    let on_row = ui.rect_contains_pointer(rect) && state.dragging.is_none();
    let text_right = if on_row {
        row.right() - 36.0
    } else {
        row.right() - 8.0
    };
    let text_area = Rect::from_min_max(
        Pos2::new(row.left() + 18.0, row.top()),
        Pos2::new(text_right, row.bottom()),
    );
    let clipped = painter.with_clip_rect(text_area);
    let mut title = note_title(note);
    if note.pinned {
        title = format!("📌 {title}");
    }
    if note.readonly {
        title = format!("🔒 {title}");
    }
    clipped.text(
        text_area.left_top() + Vec2::new(0.0, 9.0),
        Align2::LEFT_TOP,
        title,
        theme::bold(13.5),
        title_color,
    );
    let local = note.updated_at.with_timezone(&chrono::Local);
    let time = if local.date_naive() == chrono::Local::now().date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%Y-%m-%d").to_string()
    };
    let first_line = note
        .body
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default();
    let first_line = if first_line.contains("attachment://") {
        tr("图片", "Image")
    } else {
        first_line
    };
    clipped.text(
        text_area.left_top() + Vec2::new(0.0, 31.0),
        Align2::LEFT_TOP,
        format!("{time}  {first_line}"),
        egui::FontId::proportional(12.0),
        sub_color,
    );

    let mut action_hovered = false;
    if on_row {
        let pop_rect = Rect::from_center_size(
            Pos2::new(row.right() - 18.0, row.center().y),
            Vec2::splat(26.0),
        );
        let pop = ui
            .interact(
                pop_rect,
                egui::Id::new(("note-popout", note.id)),
                Sense::click(),
            )
            .on_hover_text(tr("弹出为屏幕便签", "Open as a sticky note"));
        let pop_hovered = pop.hovered();
        action_hovered |= pop_hovered;
        if pop_hovered {
            ui.painter()
                .rect_filled(pop_rect, 6.0, ACCENT.gamma_multiply(0.18));
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        // 用不透明色，线条重叠处才不会变深。
        let pop_color = if pop_hovered {
            palette().accent_deep
        } else {
            title_color.lerp_to_gamma(if selected { paper } else { palette().hover }, 0.3)
        };
        // 「在新窗口打开」图标，占 12×12：原点对齐像素，直线才清晰；圆角按圆弧取点。
        let pop_stroke = Stroke::new(1.3_f32, pop_color);
        let painter = ui.painter();
        let origin = Pos2::new(
            painter.round_to_pixel_center(pop_rect.center().x - 6.0),
            painter.round_to_pixel_center(pop_rect.center().y - 6.0),
        );
        let at = |x: f32, y: f32| origin + Vec2::new(x, y);
        let mut frame = vec![at(10.0, 7.0)];
        for (corner, (x, y)) in [(7.5, 9.5), (2.5, 9.5), (2.5, 4.5)].into_iter().enumerate() {
            frame.extend((0..=8).map(|step| {
                let angle = (corner as f32 + step as f32 / 8.0) * std::f32::consts::FRAC_PI_2;
                at(x, y) + Vec2::angled(angle) * 2.5
            }));
        }
        frame.push(at(5.0, 2.0));
        painter.add(Shape::line(frame, pop_stroke));
        painter.add(Shape::line(
            vec![at(7.5, 0.0), at(12.0, 0.0), at(12.0, 4.5)],
            pop_stroke,
        ));
        painter.line_segment([at(5.5, 6.5), at(12.0, 0.0)], pop_stroke);
        // 线端补成圆头。
        for (x, y) in [(10.0, 7.0), (5.0, 2.0), (7.5, 0.0), (12.0, 4.5), (5.5, 6.5)] {
            painter.circle_filled(at(x, y), 0.65, pop_color);
        }
        if pop.clicked() {
            actions.push(AppAction::OpenSticky(note.id));
        }
    }

    resp.context_menu(|ui| {
        // 菜单默认按上次宽度折行，文案变长时会断成两行。
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        state.selected = Some(note.id);
        let readonly_label = if note.readonly {
            tr("取消只读", "Allow editing")
        } else {
            tr("只读", "Read only")
        };
        if ui.button(readonly_label).clicked() {
            actions.push(AppAction::SetReadonly(note.id, !note.readonly));
            ui.close_menu();
        }
        if ui
            .button(RichText::new(tr("删除便签", "Delete note")).color(palette().danger))
            .clicked()
        {
            actions.push(AppAction::DeleteNote(note.id));
            ui.close_menu();
        }
    });

    if resp.hovered() && state.dragging.is_none() && !action_hovered {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    if !action_hovered {
        if resp.clicked() || resp.secondary_clicked() || resp.drag_started() {
            state.selected = Some(note.id);
        }
        if resp.drag_started() {
            state.dragging = Some(note.id);
        }
    }
}

/// 右侧编辑区：标题和正文可直接修改。
fn show_preview(
    ui: &mut egui::Ui,
    note: Option<&Note>,
    store: &SqliteStore,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    let Some(note) = note else {
        state.edit_note = None;
        ui.add_space(80.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(tr("没有可预览的便签", "No note to preview")).size(15.0).color(palette().muted));
        });
        return;
    };
    if state.edit_note != Some(note.id) {
        state.edit_note = Some(note.id);
        state.edit_title.clone_from(&note.title);
        state.edit_body.clone_from(&note.body);
        state.title_origin.clone_from(&note.title);
        state.preview.close();
    }
    if state.preview.image.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.preview.close();
    }
    // 深色主题下编辑区是深底，不能再用纸张上的墨色。
    let ink = if ui.visuals().dark_mode {
        palette().ink
    } else {
        ink_on(note.color)
    };
    let weak = ink.gamma_multiply(0.62);
    let mut changed = false;
    let mut focused = false;
    ui.spacing_mut().item_spacing.y = 2.0;
    let title = ui.add(
        egui::TextEdit::singleline(&mut state.edit_title)
            .hint_text(RichText::new(tr("标题", "Title")).color(weak))
            .font(theme::bold(22.0))
            .margin(Margin::symmetric(0, 2))
            .text_color(ink)
            .frame(false)
            .interactive(!note.readonly)
            .desired_width(ui.available_width()),
    );
    if title.gained_focus() {
        state.title_origin.clone_from(&state.edit_title);
    }
    let title_esc = title.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
    let title_enter = title.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if title_esc {
        state.edit_title.clone_from(&state.title_origin);
        title.surrender_focus();
    } else if !note.readonly && (title.lost_focus() || title_enter) && state.edit_title != note.title {
        actions.push(AppAction::SetNoteText(
            note.id,
            state.edit_title.clone(),
            state.edit_body.clone(),
        ));
    }
    if title_enter && !title_esc {
        title.surrender_focus();
    }
    focused |= title.has_focus() && !title_esc;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(
                note.updated_at
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
            )
            .size(12.0)
            .color(weak),
        );
        if note.readonly {
            ui.label(
                RichText::new(tr("只读", "Read only"))
                    .size(12.0)
                    .color(weak),
            );
        }
    });
    ui.add_space(8.0);

    let ctx = ui.ctx().clone();
    let mut ready = Vec::new();
    for (id, rx) in &state.image_loads {
        match rx.try_recv() {
            Ok(image) => ready.push((*id, image)),
            Err(mpsc::TryRecvError::Disconnected) => ready.push((*id, None)),
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    for (id, image) in ready {
        state.image_loads.remove(&id);
        match image {
            Some(image) => {
                let handle = ctx.load_texture(format!("mgr-att-{id}"), image, Default::default());
                state.textures.insert(id, handle);
                state.image_failed.remove(&id);
            }
            None => {
                state.image_failed.insert(id);
            }
        }
    }
    if !state.image_loads.is_empty() {
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    let attachments = store.list_attachments(note.id).unwrap_or_default();
    let mut parts = parse_body_parts(&state.edit_body);
    let only_text = parts.len() == 1;
    let mut delete_id = None;
    let edit_h = ui.available_height().max(80.0);
    egui::ScrollArea::vertical()
        .id_salt(("manager-body", note.id))
        .auto_shrink([false, false])
        .max_height(edit_h)
        .show(ui, |ui| {
            for index in 0..parts.len() {
                match &parts[index] {
                    BodyPart::Text(_) => {
                        let mut text = match &parts[index] {
                            BodyPart::Text(text) => text.clone(),
                            BodyPart::Image { .. } => String::new(),
                        };
                        let rows = if only_text {
                            8
                        } else {
                            text.lines().count().max(1)
                        };
                        let mut edit = egui::TextEdit::multiline(&mut text)
                            .id(egui::Id::new(("manager-text", note.id, index)))
                            .frame(false)
                            .text_color(ink)
                            .font(theme::note_text())
                            .desired_width(f32::INFINITY)
                            .desired_rows(rows)
                            .interactive(!note.readonly)
                            .margin(Margin::symmetric(0, 4));
                        if only_text {
                            edit = edit
                                .hint_text(RichText::new(tr("写点什么", "Write something")).color(weak))
                                .min_size(Vec2::new(ui.available_width(), edit_h));
                        }
                        // rustick-app/src/theme.rs layout_note
                        let mut layouter = |ui: &egui::Ui, text: &str, wrap_width: f32| {
                            theme::layout_note(ui, text, wrap_width, ink)
                        };
                        let resp = ui.add(edit.layouter(&mut layouter));
                        if resp.changed() {
                            parts[index] = BodyPart::Text(text.clone());
                            changed = true;
                        }
                        if resp.has_focus() {
                            focused = true;
                            let local = egui::TextEdit::load_state(ui.ctx(), resp.id)
                                .and_then(|edit_state| edit_state.cursor.char_range())
                                .map(|range| range.primary.index)
                                .unwrap_or(text.chars().count());
                            if !note.readonly
                                && index > 0
                                && local == 0
                                && ui.input(|input| input.key_pressed(egui::Key::Backspace))
                            {
                                if let BodyPart::Image { id, .. } = parts[index - 1] {
                                    delete_id = Some(id);
                                }
                            }
                        }
                    }
                    BodyPart::Image { id, .. } => {
                        let id = *id;
                        if !state.textures.contains_key(&id)
                            && !state.image_loads.contains_key(&id)
                            && !state.image_failed.contains(&id)
                        {
                            if let Some(att) = attachments.iter().find(|att| att.id == id) {
                                let path = store.attachment_absolute_path(att);
                                let (tx, rx) = mpsc::channel();
                                state.image_loads.insert(id, rx);
                                std::thread::spawn(move || {
                                    let decoded = std::fs::read(&path)
                                        .ok()
                                        .and_then(|bytes| decode_preview(&bytes, 960));
                                    let _ = tx.send(decoded);
                                });
                                ctx.request_repaint_after(Duration::from_millis(50));
                            } else {
                                state.image_failed.insert(id);
                            }
                        }
                        ui.horizontal(|ui| {
                            if let Some(tex) = state.textures.get(&id).cloned() {
                                let image = ui
                                    .add(
                                        egui::Image::new(egui::load::SizedTexture::from_handle(
                                            &tex,
                                        ))
                                        .max_width(thumbnail_max_size(ui.available_width() - 36.0).x)
                                        .max_height(thumbnail_max_size(ui.available_width() - 36.0).y)
                                        .corner_radius(CornerRadius::same(8))
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_text(tr("单击查看原图", "Click to view full size"));
                                if image.clicked() {
                                    state.preview.open(id);
                                }
                            } else if state.image_failed.contains(&id) {
                                ui.label(
                                    RichText::new(tr("无法显示这张图片", "Can't display this image"))
                                        .color(palette().danger)
                                        .size(13.0),
                                );
                            } else {
                                ui.label(RichText::new(tr("正在载入图片", "Loading image")).color(ink).size(13.0));
                            }
                            if !note.readonly
                                && ui
                                    .add_sized(
                                        Vec2::splat(28.0),
                                        egui::Button::new(RichText::new("×").size(18.0).color(ink))
                                            .frame(false),
                                    )
                                    .on_hover_text(tr("删除图片", "Remove image"))
                                    .clicked()
                            {
                                delete_id = Some(id);
                            }
                        });
                    }
                }
            }
        });

    if note.readonly {
        delete_id = None;
        changed = false;
    }
    if let Some(id) = delete_id {
        let _ = store.remove_attachment(id);
        state.textures.remove(&id);
        state.image_loads.remove(&id);
        state.image_failed.remove(&id);
        if state.preview.image == Some(id) {
            state.preview.close();
        }
        remove_image_markdown(&mut state.edit_body, id);
        changed = true;
    } else if changed {
        state.edit_body = parts_to_body(&parts);
    }
    if changed {
        actions.push(AppAction::SetNoteText(
            note.id,
            state.edit_title.clone(),
            state.edit_body.clone(),
        ));
    } else if !focused {
        if state.edit_title != note.title {
            state.edit_title.clone_from(&note.title);
        }
        if state.edit_body != note.body {
            state.edit_body.clone_from(&note.body);
        }
    }
}

pub fn show_settings_viewport(
    ctx: &egui::Context,
    store: &SqliteStore,
    state: &mut ManagerState,
    actions: &mut Vec<AppAction>,
) {
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of("rustick-settings"),
        ViewportBuilder::default()
            .with_title(tr("Rustick 设置", "Rustick Settings"))
            .with_inner_size([440.0, 430.0])
            .with_min_inner_size([420.0, 420.0]),
        |ctx, _| {
            crate::sticky::fix_ime_commit(ctx);
            if ctx.input(|i| i.viewport().close_requested()) {
                state.settings_open = false;
            }
            if state.settings_raise {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.send_viewport_cmd(ViewportCommand::SetTheme(palette().window));
                state.settings_raise = false;
            }
            let frame = egui::Frame::new().fill(palette().bg).inner_margin(20);
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                // 居中的分段切换，各段等宽，选中时文字不会跳动。
                let tabs = [
                    (SettingsTab::General, tr("通用", "General")),
                    (SettingsTab::Sync, tr("同步", "Sync")),
                    (SettingsTab::About, tr("关于", "About")),
                ];
                let seg = Vec2::new(76.0, 26.0);
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
                let rail = Rect::from_center_size(
                    row.center(),
                    Vec2::new(seg.x * tabs.len() as f32 + 4.0, 30.0),
                );
                ui.painter().rect_filled(rail, 8.0, palette().hover);
                for (index, (tab, label)) in tabs.into_iter().enumerate() {
                    let rect = Rect::from_min_size(
                        rail.min + Vec2::new(2.0 + seg.x * index as f32, 2.0),
                        seg,
                    );
                    let resp = ui.interact(rect, ui.id().with(label), Sense::click());
                    let selected = state.settings_tab == tab;
                    if selected {
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(6),
                            palette().surface,
                            Stroke::new(1.0_f32, palette().border),
                            StrokeKind::Inside,
                        );
                    }
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(13.0),
                        if selected { palette().ink } else { palette().muted },
                    );
                    if resp.clicked() && !selected {
                        state.settings_tab = tab;
                        state.status = None;
                    }
                }
                ui.add_space(20.0);

                match state.settings_tab {
                    SettingsTab::General => {
                        let mut font_changed = false;
                        let mut language_changed = false;
                        let mut theme_changed = false;
                        let mut size_done = false;
                        let mut line_done = false;
                        ui.spacing_mut().interact_size.y = 28.0;
                        egui::Grid::new("appearance_grid")
                            .num_columns(2)
                            .spacing([16.0, 14.0])
                            .show(ui, |ui| {
                                ui.label(tr("语言", "Language"));
                                let languages =
                                    [("", tr("跟随系统", "System")), ("zh", "中文"), ("en", "English")];
                                let current = languages
                                    .iter()
                                    .find(|(id, _)| *id == state.settings.language)
                                    .unwrap_or(&languages[0]);
                                egui::ComboBox::from_id_salt("settings-language")
                                    .selected_text(current.1)
                                    .width(260.0)
                                    .show_ui(ui, |ui| {
                                        for (id, label) in languages {
                                            language_changed |= ui
                                                .selectable_value(
                                                    &mut state.settings.language,
                                                    id.to_string(),
                                                    label,
                                                )
                                                .changed();
                                        }
                                    });
                                ui.end_row();

                                ui.label(tr("主题", "Theme"));
                                ui.horizontal(|ui| {
                                    for (id, label) in
                                        [("light", tr("浅色", "Light")), ("dark", tr("深色", "Dark"))]
                                    {
                                        theme_changed |= ui
                                            .selectable_value(
                                                &mut state.settings.theme,
                                                id.to_string(),
                                                label,
                                            )
                                            .changed();
                                    }
                                });
                                ui.end_row();

                                ui.label(tr("界面字体", "Font"));
                                let default_label = tr("系统默认", "System Default");
                                // rustick-app/src/theme.rs ui_fonts
                                let fonts = theme::ui_fonts();
                                let current = fonts
                                    .iter()
                                    .find(|font| font.id == state.settings.font_family)
                                    .map_or(default_label, |font| font.label());
                                egui::ComboBox::from_id_salt("settings-font-family")
                                    .selected_text(current)
                                    .width(260.0)
                                    .height(190.0)
                                    .show_ui(ui, |ui| {
                                        let options = fonts.iter().map(|f| (f.id.as_str(), f.label()));
                                        for (id, label) in
                                            std::iter::once(("", default_label)).chain(options)
                                        {
                                            font_changed |= ui
                                                .selectable_value(
                                                    &mut state.settings.font_family,
                                                    id.to_string(),
                                                    label,
                                                )
                                                .changed();
                                        }
                                    });
                                ui.end_row();

                                ui.label(tr("正文字号", "Note text size"));
                                ui.spacing_mut().slider_width = 200.0;
                                ui.visuals_mut().widgets.inactive.bg_fill = palette().border;
                                let size = ui.add(
                                    egui::Slider::new(
                                        &mut state.settings.font_size,
                                        MIN_FONT_SIZE..=MAX_FONT_SIZE,
                                    )
                                    .step_by(1.0)
                                    .fixed_decimals(0)
                                    .trailing_fill(true),
                                );
                                if size.changed() {
                                    // rustick-app/src/theme.rs set_note_size
                                    theme::set_note_size(ui.ctx(), state.settings.font_size);
                                }
                                // 拖动过程只预览，松手后再写库。
                                size_done =
                                    size.drag_stopped() || (size.changed() && !size.dragged());
                                ui.end_row();

                                ui.label(tr("行间距", "Line spacing"));
                                ui.spacing_mut().slider_width = 200.0;
                                ui.visuals_mut().widgets.inactive.bg_fill = palette().border;
                                let line = ui.add(
                                    egui::Slider::new(
                                        &mut state.settings.line_height,
                                        MIN_LINE_HEIGHT..=MAX_LINE_HEIGHT,
                                    )
                                    .step_by(0.1)
                                    .fixed_decimals(1)
                                    .trailing_fill(true),
                                );
                                if line.changed() {
                                    // rustick-app/src/theme.rs set_note_line_height
                                    theme::set_note_line_height(state.settings.line_height);
                                }
                                line_done =
                                    line.drag_stopped() || (line.changed() && !line.dragged());
                                ui.end_row();
                            });
                        ui.add_space(14.0);
                        ui.label(
                            RichText::new(tr(
                                "便签正文预览：今天要做的事\nRustick 行间距 123",
                                "Preview: things to do today\nRustick line spacing 123",
                            ))
                            .text_style(theme::note_text())
                            .line_height(Some(theme::note_line_height(state.settings.font_size))),
                        );
                        if font_changed {
                            // rustick-app/src/theme.rs apply
                            theme::apply(ui.ctx(), &state.settings);
                        }
                        if theme_changed {
                            // rustick-app/src/theme.rs set_theme
                            theme::set_theme(ui.ctx(), &state.settings.theme);
                            // 设置窗口和管理器窗口的标题栏按钮一起切换。
                            for id in [ui.ctx().viewport_id(), ViewportId::ROOT] {
                                ui.ctx().send_viewport_cmd_to(
                                    id,
                                    ViewportCommand::SetTheme(palette().window),
                                );
                            }
                        }
                        if language_changed {
                            // rustick-app/src/app.rs handle_actions
                            actions.push(AppAction::LanguageChanged);
                        }
                        if font_changed || size_done || line_done || language_changed || theme_changed {
                            // rustick-store/src/sqlite.rs NoteStore::save_settings
                            state.status = store
                                .save_settings(&state.settings)
                                .err()
                                .map(|e| format!("{}: {e}", tr("保存失败", "Save failed")));
                        }
                        if let Some(status) = &state.status {
                            ui.label(RichText::new(status).color(palette().danger));
                        }
                    }
                    SettingsTab::Sync => {
                        ui.label(
                            RichText::new(tr("自建服务器账号 — 当前版本不会联网。", "Self-hosted server account. This version never goes online."))
                                .color(palette().muted)
                                .size(12.5),
                        );
                        ui.add_space(12.0);

                        let mut changed = false;
                        egui::Grid::new("settings_grid")
                            .num_columns(2)
                            .spacing([12.0, 10.0])
                            .show(ui, |ui| {
                                ui.label(tr("服务器地址", "Server"));
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut state.settings.server_url)
                                            .hint_text("https://sync.example.com")
                                            .margin(Margin::symmetric(10, 6))
                                            .desired_width(f32::INFINITY),
                                    )
                                    .changed();
                                ui.end_row();

                                ui.label(tr("用户名", "Username"));
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut state.settings.username)
                                            .margin(Margin::symmetric(10, 6))
                                            .desired_width(f32::INFINITY),
                                    )
                                    .changed();
                                ui.end_row();

                                ui.label(tr("密码", "Password"));
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut state.settings.password)
                                            .password(true)
                                            .margin(Margin::symmetric(10, 6))
                                            .desired_width(f32::INFINITY),
                                    )
                                    .changed();
                                ui.end_row();

                                ui.label(tr("设备 ID", "Device ID"));
                                ui.label(
                                    RichText::new(state.settings.device_id.to_string())
                                        .color(palette().muted)
                                        .size(12.0),
                                );
                                ui.end_row();
                            });
                        if changed {
                            state.settings_dirty = true;
                            state.status = None;
                        }

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    state.settings_dirty,
                                    egui::Button::new(tr("保存设置", "Save")).min_size(Vec2::new(88.0, 28.0)),
                                )
                                .clicked()
                            {
                                match store.save_settings(&state.settings) {
                                    Ok(()) => {
                                        state.settings_dirty = false;
                                        state.status = Some(tr("设置已保存", "Settings saved").into());
                                    }
                                    Err(e) => state.status = Some(format!("{}: {e}", tr("保存失败", "Save failed"))),
                                }
                            }
                            if let Some(status) = &state.status {
                                ui.label(RichText::new(status).color(palette().muted));
                            }
                        });
                    }
                    SettingsTab::About => {
                        let icon = state.about_icon.get_or_insert_with(|| {
                            // rustick-app/src/tray.rs app_icon_rgba
                            let (rgba, width, height) = crate::tray::app_icon_rgba();
                            let size = [width as usize, height as usize];
                            ui.ctx().load_texture(
                                "about-icon",
                                egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                                // 原图远大于显示尺寸，不用 mipmap 缩小后边缘会有锯齿。
                                egui::TextureOptions {
                                    mipmap_mode: Some(egui::TextureFilter::Linear),
                                    ..egui::TextureOptions::LINEAR
                                },
                            )
                        });
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            ui.add_space(8.0);
                            ui.image((icon.id(), Vec2::splat(96.0)));
                            ui.add_space(4.0);
                            ui.label(RichText::new("Rustick").font(theme::bold(20.0)));
                            ui.label(
                                RichText::new(format!(
                                    "{} {}",
                                    tr("版本", "Version"),
                                    env!("CARGO_PKG_VERSION")
                                ))
                                .color(palette().muted)
                                .size(12.5),
                            );
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(tr(
                                    "本地保存的桌面便签，支持 Markdown 与图片",
                                    "Local-first desktop notes with Markdown and images",
                                ))
                                .size(13.0),
                            );
                            ui.label(
                                RichText::new(tr("MIT 许可证", "MIT License"))
                                    .color(palette().muted)
                                    .size(12.0),
                            );
                        });
                    }
                }
            });
        },
    );
}
