use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::Duration;

use egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Layout, Margin, Pos2, Rect, RichText,
    Sense, Shape, Stroke, StrokeKind, UiBuilder, Vec2, ViewportBuilder, ViewportCommand,
    ViewportId,
};
use rustick_core::{AppSettings, Note, NoteStore};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::app::AppAction;
use crate::sticky::{
    decode_preview, ink_on, paper_rgb, parse_body_parts, parts_to_body, remove_image_markdown,
    thumbnail_max_size, BodyPart, ImagePreview,
};

const ACCENT: Color32 = Color32::from_rgb(0xE0, 0xA1, 0x1B);
const DANGER: Color32 = Color32::from_rgb(0xD6, 0x45, 0x45);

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
            new_group_for: None,
            new_group_name: String::new(),
            textures: HashMap::new(),
            image_loads: HashMap::new(),
            image_failed: HashSet::new(),
            preview: ImagePreview::new(),
        }
    }

    pub fn open_settings(&mut self) {
        self.settings_open = true;
        self.settings_raise = true;
    }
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

    // 仅作用于管理器界面的样式：更大的间距与圆角。
    {
        let style = ui.style_mut();
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        let radius = CornerRadius::same(8);
        style.visuals.widgets.inactive.corner_radius = radius;
        style.visuals.widgets.hovered.corner_radius = radius;
        style.visuals.widgets.active.corner_radius = radius;
    }

    let selected_id = state
        .selected
        .filter(|id| notes.iter().any(|n| n.id == *id))
        .or_else(|| notes.first().map(|n| n.id));
    let dragging = state.dragging.is_some();

    // 左侧栏：搜索 / 新建 / 更多 + 分组便签列表 + 底部拖拽新建分组区。
    let sidebar = egui::SidePanel::left("manager-sidebar")
        .exact_width(264.0)
        .resizable(false)
        .frame(
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .inner_margin(Margin::same(10)),
        )
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let new_btn = egui::Button::new(
                        RichText::new("＋")
                            .size(18.0)
                            .strong()
                            .color(Color32::BLACK),
                    )
                    .fill(ACCENT)
                    .min_size(Vec2::splat(34.0));
                    if ui.add(new_btn).on_hover_text("新建便签").clicked() {
                        actions.push(AppAction::NewNote);
                    }
                    ui.menu_button(RichText::new("···").size(16.0), |ui| {
                        if ui
                            .button("导入便签…")
                            .on_hover_text("从 zip 导入，已有便签 ID 会跳过")
                            .clicked()
                        {
                            actions.push(AppAction::ImportNotes);
                            ui.close_menu();
                        }
                        if ui
                            .button("导出便签…")
                            .on_hover_text("将全部便签导出为 zip")
                            .clicked()
                        {
                            actions.push(AppAction::ExportNotes);
                            ui.close_menu();
                        }
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut state.search)
                            .hint_text("🔍 搜索")
                            .margin(Margin::symmetric(10, 7))
                            .desired_width(ui.available_width()),
                    );
                });
            });
            ui.label(
                RichText::new(format!("{} 张便签", notes.len()))
                    .weak()
                    .small(),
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
                            ui.label(RichText::new("还没有便签").size(17.0).weak());
                            ui.label(RichText::new("点右上角「＋」开始").weak().small());
                        });
                        return;
                    }
                    let mut any = false;
                    for name in std::iter::once(String::new()).chain(names.iter().cloned()) {
                        let matched: Vec<&Note> = notes
                            .iter()
                            .filter(|n| n.group_name == name)
                            .filter(|n| {
                                q.is_empty()
                                    || format!("{} {}", n.title, n.body)
                                        .to_lowercase()
                                        .contains(&q)
                            })
                            .collect();
                        if matched.is_empty() && !q.is_empty() {
                            continue;
                        }
                        any = true;
                        show_group(ui, &name, &matched, selected_id, state, actions);
                    }
                    if !any {
                        ui.add_space(24.0);
                        ui.label(RichText::new("没有匹配的便签").weak());
                    }
                });

            // 底部：拖到此处新建分组
            let (zone, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::hover());
            let zone_color = if dragging {
                ACCENT
            } else {
                ui.visuals().weak_text_color()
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
                Stroke::new(1.5_f32, zone_color),
                6.0,
                4.0,
            ));
            ui.painter().text(
                zone.center(),
                Align2::CENTER_CENTER,
                if dragging {
                    "松开鼠标，新建分组"
                } else {
                    "拖动便签到这里，新建分组"
                },
                egui::FontId::proportional(13.5),
                zone_color,
            );
            state.drop_targets.push((zone, DropTarget::NewGroup));
            scroll.inner_rect
        });
    let viewport = sidebar.inner;

    // 右侧：选中便签的预览，底色跟随便签颜色。
    let selected = selected_id.and_then(|id| notes.iter().find(|n| n.id == id));
    let pane_fill = selected.map_or(ui.visuals().panel_fill, |n| {
        let (r, g, b) = paper_rgb(n.color);
        Color32::from_rgb(r, g, b)
    });
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(pane_fill)
                .inner_margin(Margin::symmetric(28, 20)),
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
                        ui.label(RichText::new(note_title(note)).strong());
                    });
                });
        }
        if let Some((rect, target)) = hit {
            let clip = if matches!(target, DropTarget::NewGroup) {
                ui.clip_rect()
            } else {
                viewport
            };
            let painter = ui.painter().with_clip_rect(clip);
            painter.rect_filled(*rect, 10.0, ACCENT.gamma_multiply(0.14));
            painter.rect_stroke(
                *rect,
                10.0,
                Stroke::new(2.0_f32, ACCENT),
                StrokeKind::Inside,
            );
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            match (hit.map(|(_, t)| t), note) {
                (Some(DropTarget::Group(name)), Some(note)) if note.group_name != *name => {
                    actions.push(AppAction::SetGroup(id, name.clone()));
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
                .rect_filled(rect, 0.0, Color32::from_black_alpha(120));
            resp
        });

    let visuals = ctx.style().visuals.clone();
    let card = egui::Area::new(egui::Id::new("new-group-card"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(visuals.window_fill)
                .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(28)))
                .corner_radius(CornerRadius::same(16))
                .shadow(egui::Shadow {
                    offset: [0, 12],
                    blur: 28,
                    spread: 0,
                    color: Color32::from_black_alpha(90),
                })
                .inner_margin(Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(300.0);
                    ui.label(RichText::new("新建分组").size(18.0).strong());
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("把「{note_title}」放进这个分组"))
                            .weak()
                            .size(13.0),
                    );
                    ui.add_space(12.0);
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut state.new_group_name)
                            .hint_text("分组名称，例如：工作")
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
                            egui::Button::new(RichText::new("创建").strong().color(Color32::BLACK))
                                .fill(ACCENT)
                                .min_size(Vec2::new(76.0, 34.0));
                        if ui
                            .add_enabled(!state.new_group_name.trim().is_empty(), create)
                            .clicked()
                        {
                            *confirm = true;
                        }
                        if ui
                            .add(egui::Button::new("取消").min_size(Vec2::new(76.0, 34.0)))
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
        "未命名便签".into()
    } else {
        note.title.clone()
    }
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
        let text_color = ui.visuals().text_color();
        let c = Pos2::new(rect.left() + 8.0, rect.center().y);
        let tri = if collapsed {
            vec![
                Pos2::new(c.x - 3.0, c.y - 5.0),
                Pos2::new(c.x - 3.0, c.y + 5.0),
                Pos2::new(c.x + 4.0, c.y),
            ]
        } else {
            vec![
                Pos2::new(c.x - 5.0, c.y - 3.0),
                Pos2::new(c.x + 5.0, c.y - 3.0),
                Pos2::new(c.x, c.y + 4.0),
            ]
        };
        ui.painter()
            .add(Shape::convex_polygon(tri, text_color, Stroke::NONE));
        let right_pad = if show_disband { 30.0 } else { 4.0 };
        ui.painter().text(
            Pos2::new(rect.right() - right_pad, rect.center().y),
            Align2::RIGHT_CENTER,
            notes.len().to_string(),
            egui::FontId::proportional(13.0),
            ui.visuals().weak_text_color(),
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
                "默认分组",
                egui::FontId::proportional(15.0),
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
                            .font(egui::FontId::proportional(15.0))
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
                .on_hover_text("解散分组，便签回到默认分组");
            disband_hovered = disband.hovered();
            let icon_color = if disband_hovered {
                DANGER
            } else {
                text_color.gamma_multiply(0.75)
            };
            if disband_hovered {
                ui.painter()
                    .rect_filled(btn_rect, 6.0, DANGER.gamma_multiply(0.18));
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
                ui.label(RichText::new("拖动便签到这里").weak().small());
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
    let mut painter = ui.painter().clone();
    if state.dragging == Some(note.id) {
        painter.set_opacity(0.4);
    }
    let (title_color, sub_color) = if selected {
        let ink = ink_on(note.color);
        (ink, ink.gamma_multiply(0.7))
    } else {
        (
            ui.visuals().strong_text_color(),
            ui.visuals().weak_text_color(),
        )
    };
    let row = rect.shrink2(Vec2::new(0.0, 1.0));
    if selected {
        painter.rect_filled(row, 10.0, paper);
    } else {
        if resp.hovered() {
            painter.rect_filled(row, 10.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let pill = Rect::from_min_max(
            Pos2::new(row.left() + 2.0, row.top() + 6.0),
            Pos2::new(row.left() + 10.0, row.bottom() - 6.0),
        );
        painter.rect_filled(pill, 4.0, paper);
        painter.hline(
            (row.left() + 18.0)..=row.right(),
            rect.bottom(),
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
    }

    let on_row = ui.rect_contains_pointer(rect) && state.dragging.is_none();
    let text_right = if on_row {
        row.right() - 66.0
    } else {
        row.right() - 8.0
    };
    let text_area = Rect::from_min_max(
        Pos2::new(row.left() + 18.0, row.top()),
        Pos2::new(text_right, row.bottom()),
    );
    let clipped = painter.with_clip_rect(text_area);
    let title = if note.pinned {
        format!("📌 {}", note_title(note))
    } else {
        note_title(note)
    };
    clipped.text(
        text_area.left_top() + Vec2::new(0.0, 9.0),
        Align2::LEFT_TOP,
        title,
        egui::FontId::proportional(14.5),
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
        "图片"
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
            Pos2::new(row.right() - 48.0, row.center().y),
            Vec2::splat(26.0),
        );
        let pop = ui
            .interact(
                pop_rect,
                egui::Id::new(("note-popout", note.id)),
                Sense::click(),
            )
            .on_hover_text("弹出为屏幕便签");
        let pop_hovered = pop.hovered();
        action_hovered |= pop_hovered;
        if pop_hovered {
            ui.painter()
                .rect_filled(pop_rect, 6.0, ACCENT.gamma_multiply(0.18));
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let pop_color = if pop_hovered {
            ACCENT
        } else {
            title_color.gamma_multiply(0.75)
        };
        // 「在新窗口打开」图标：缺角圆角方框 + 右上角斜箭头，按 24 格坐标缩放绘制。
        let pop_stroke = Stroke::new(1.5_f32, pop_color);
        let scale = 14.0 / 24.0;
        let at = |x: f32, y: f32| pop_rect.center() + (Vec2::new(x, y) - Vec2::splat(12.0)) * scale;
        let painter = ui.painter();
        painter.add(Shape::line(
            [
                (18.0, 13.0),
                (18.0, 19.0),
                (17.4, 20.4),
                (16.0, 21.0),
                (5.0, 21.0),
                (3.6, 20.4),
                (3.0, 19.0),
                (3.0, 8.0),
                (3.6, 6.6),
                (5.0, 6.0),
                (11.0, 6.0),
            ]
            .map(|(x, y)| at(x, y))
            .to_vec(),
            pop_stroke,
        ));
        painter.add(Shape::line(
            [(15.0, 3.0), (21.0, 3.0), (21.0, 9.0)]
                .map(|(x, y)| at(x, y))
                .to_vec(),
            pop_stroke,
        ));
        painter.line_segment([at(10.0, 14.0), at(21.0, 3.0)], pop_stroke);
        if pop.clicked() {
            actions.push(AppAction::OpenSticky(note.id));
        }

        let btn_rect = Rect::from_center_size(
            Pos2::new(row.right() - 18.0, row.center().y),
            Vec2::splat(26.0),
        );
        let del = ui
            .interact(
                btn_rect,
                egui::Id::new(("note-delete", note.id)),
                Sense::click(),
            )
            .on_hover_text("删除便签");
        let delete_hovered = del.hovered();
        action_hovered |= delete_hovered;
        if delete_hovered {
            ui.painter()
                .rect_filled(btn_rect, 6.0, DANGER.gamma_multiply(0.18));
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        ui.painter().text(
            btn_rect.center(),
            Align2::CENTER_CENTER,
            "🗑",
            egui::FontId::proportional(14.0),
            if delete_hovered {
                DANGER
            } else {
                title_color.gamma_multiply(0.75)
            },
        );
        if del.clicked() {
            actions.push(AppAction::DeleteNote(note.id));
        }
    }

    if resp.hovered() && state.dragging.is_none() && !action_hovered {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    if !action_hovered {
        if resp.clicked() || resp.drag_started() {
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
            ui.label(RichText::new("没有可预览的便签").size(16.0).weak());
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
    let ink = ink_on(note.color);
    let weak = ink.gamma_multiply(0.55);
    let mut changed = false;
    let mut focused = false;
    ui.spacing_mut().item_spacing.y = 2.0;
    let title = ui.add(
        egui::TextEdit::singleline(&mut state.edit_title)
            .hint_text(RichText::new("标题").color(weak))
            .font(egui::FontId::proportional(22.0))
            .text_color(ink)
            .frame(false)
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
    } else if (title.lost_focus() || title_enter) && state.edit_title != note.title {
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
                            .font(egui::FontId::proportional(15.5))
                            .desired_width(f32::INFINITY)
                            .desired_rows(rows)
                            .margin(Margin::symmetric(0, 4));
                        if only_text {
                            edit = edit
                                .hint_text(RichText::new("写点什么").color(weak))
                                .min_size(Vec2::new(ui.available_width(), edit_h));
                        }
                        let resp = ui.add(edit);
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
                            if index > 0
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
                                    .on_hover_text("单击查看原图");
                                if image.clicked() {
                                    state.preview.open(id);
                                }
                            } else if state.image_failed.contains(&id) {
                                ui.label(
                                    RichText::new("无法显示这张图片")
                                        .color(Color32::from_rgb(160, 30, 30))
                                        .size(13.0),
                                );
                            } else {
                                ui.label(RichText::new("正在载入图片").color(ink).size(13.0));
                            }
                            if ui
                                .add_sized(
                                    Vec2::splat(28.0),
                                    egui::Button::new(RichText::new("✕").color(ink)).frame(false),
                                )
                                .on_hover_text("删除图片")
                                .clicked()
                            {
                                delete_id = Some(id);
                            }
                        });
                    }
                }
            }
        });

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

pub fn show_settings_viewport(ctx: &egui::Context, store: &SqliteStore, state: &mut ManagerState) {
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of("rustick-settings"),
        ViewportBuilder::default()
            .with_title("Rustick 设置")
            .with_inner_size([440.0, 280.0])
            .with_min_inner_size([360.0, 240.0]),
        |ctx, _| {
            crate::sticky::fix_ime_commit(ctx);
            if ctx.input(|i| i.viewport().close_requested()) {
                state.settings_open = false;
            }
            if state.settings_raise {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                state.settings_raise = false;
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("同步设置").size(18.0).strong());
                ui.label(
                    RichText::new("自建服务器账号 — 当前版本不会联网。")
                        .weak()
                        .small(),
                );
                ui.add_space(12.0);

                let mut changed = false;
                egui::Grid::new("settings_grid")
                    .num_columns(2)
                    .spacing([12.0, 10.0])
                    .show(ui, |ui| {
                        ui.label("服务器地址");
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut state.settings.server_url)
                                    .hint_text("https://sync.example.com")
                                    .desired_width(f32::INFINITY),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("用户名");
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut state.settings.username)
                                    .desired_width(f32::INFINITY),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("密码");
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut state.settings.password)
                                    .password(true)
                                    .desired_width(f32::INFINITY),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("设备 ID");
                        ui.label(
                            RichText::new(state.settings.device_id.to_string())
                                .weak()
                                .small(),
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
                            egui::Button::new("保存设置").min_size(Vec2::new(88.0, 28.0)),
                        )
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
                    if let Some(status) = &state.status {
                        ui.label(RichText::new(status).weak());
                    }
                });
            });
        },
    );
}
