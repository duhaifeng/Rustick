use std::collections::HashSet;

use egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Layout, Margin, Pos2, Rect, RichText,
    Sense, Shape, Stroke, StrokeKind, UiBuilder, Vec2,
};
use rustick_core::{AppSettings, Note, NoteColor, NoteStore};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::app::AppAction;
use crate::format_bar::BarColors;
use crate::i18n::tr;
use crate::note_body::{show_note_body, NoteBodyState, NoteBodyView};
use crate::settings::SettingsTab;
use crate::sticky::{ink_on, menu_card, paper_rgb};
use crate::theme::{self, palette, ACCENT, MENU_BAR_H, ON_ACCENT, TITLEBAR_H};


enum DropTarget {
    /// 空字符串表示默认分组。
    Group(String),
    NewGroup,
    Trash,
}

pub struct ManagerState {
    pub visible: bool,
    pub search: String,
    pub settings: AppSettings,
    pub settings_dirty: bool,
    pub status: Option<String>,
    pub sync_busy: bool,
    pub sync_connected: bool,
    pub sync_live: bool,
    pub sync_spin_until: Option<std::time::Instant>,
    pub sync_flash_until: Option<std::time::Instant>,
    pub last_sync_at: Option<chrono::DateTime<chrono::Utc>>,
    pub settings_open: bool,
    pub(crate) settings_tab: SettingsTab,
    pub(crate) about_icon: Option<egui::TextureHandle>,
    selected: Option<Uuid>,
    pub(crate) edit_note: Option<Uuid>,
    edit_title: String,
    edit_body: String,
    /// 编辑框内容对应的便签版本，用来发现后台同步带来的修改。
    edit_updated_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 标题获得焦点时的原文，Esc 用它放弃修改。
    title_origin: String,
    rename_from: Option<String>,
    rename_text: String,
    pub(crate) settings_raise: bool,
    collapsed: HashSet<String>,
    dragging: Option<Uuid>,
    drop_targets: Vec<(Rect, DropTarget)>,
    /// 当前帧里每条便签行的位置，用来做同组排序落点。
    note_rows: Vec<(Rect, Uuid, String)>,
    new_group_for: Option<Uuid>,
    new_group_name: String,
    trash_open: bool,
    purge_confirm: Option<Uuid>,
    pub body_ui: NoteBodyState,
}

impl ManagerState {
    pub fn new(settings: AppSettings) -> Self {
        Self {
            visible: false,
            search: String::new(),
            settings,
            settings_dirty: false,
            status: None,
            sync_busy: false,
            sync_connected: false,
            sync_live: false,
            sync_spin_until: None,
            sync_flash_until: None,
            last_sync_at: None,
            settings_open: false,
            settings_tab: SettingsTab::General,
            about_icon: None,
            selected: None,
            edit_note: None,
            edit_title: String::new(),
            edit_body: String::new(),
            edit_updated_at: None,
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
            trash_open: false,
            purge_confirm: None,
            body_ui: NoteBodyState::new(),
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

/// 「回收站」图标按钮：空的时候是空桶，有已删便签时桶口露出纸团。
fn trash_button(ui: &mut egui::Ui, count: usize) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let mut color = palette().muted;
    if resp.hovered() {
        let fill = if resp.is_pointer_button_down_on() {
            palette().border
        } else {
            palette().hover
        };
        ui.painter().rect_filled(rect, 8.0, fill);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        color = palette().accent_deep;
    }
    // 敞口的立体桶，按 24 格坐标绘制：桶身 → 桶口 → 纸团（有已删便签时）→ 桶口前沿。
    let stroke = Stroke::new(1.3_f32, color);
    let at = |x: f32, y: f32| rect.center() + Vec2::new(x - 12.0, y - 12.0);
    // 椭圆上从 `from` 到 `to`（单位：半圈）的一段弧，0 在右侧，0.5 在最下方。
    let arc = |cy: f32, rx: f32, ry: f32, from: f32, to: f32| -> Vec<Pos2> {
        (0..=24)
            .map(|step| {
                let angle = (from + (to - from) * step as f32 / 24.0) * std::f32::consts::PI;
                at(12.0 + rx * angle.cos(), cy + ry * angle.sin())
            })
            .collect()
    };
    let (rim_y, rim_rx, rim_ry) = (8.5, 7.6, 2.3);
    let painter = ui.painter();
    let mut body = vec![at(12.0 - rim_rx, rim_y), at(12.0 + rim_rx, rim_y)];
    body.extend(arc(20.6, 5.7, 1.7, 0.0, 1.0));
    painter.add(Shape::convex_polygon(
        body,
        palette().bg.lerp_to_gamma(color, 0.2),
        stroke,
    ));
    for (top, bottom) in [(8.6, 9.2), (12.0, 12.0), (15.4, 14.8)] {
        painter.line_segment(
            [at(top, 13.0), at(bottom, 19.4)],
            Stroke::new(1.0_f32, color.gamma_multiply(0.6)),
        );
    }
    let mut rim = arc(rim_y, rim_rx, rim_ry, 0.0, 2.0);
    rim.pop();
    painter.add(Shape::convex_polygon(
        rim,
        palette().bg.lerp_to_gamma(color, 0.45),
        stroke,
    ));
    if count > 0 {
        // 纸是浅色的，两种主题都用固定的深色描边。
        let edge = Stroke::new(0.9_f32, Color32::from_rgb(0x78, 0x71, 0x64));
        let white = Color32::from_rgb(0xFF, 0xFE, 0xFB);
        let (r, g, b) = paper_rgb(NoteColor::Yellow);
        let sheets: [(&[(f32, f32)], Color32); 3] = [
            (&[(9.2, 3.4), (11.8, 1.6), (14.4, 2.9), (14.8, 8.0), (9.4, 8.0)], white),
            (
                &[(5.9, 5.6), (8.4, 3.9), (11.2, 5.2), (11.6, 9.6), (8.2, 9.6), (6.0, 8.2)],
                white,
            ),
            (
                &[(12.2, 4.6), (15.6, 3.0), (18.2, 5.4), (17.8, 8.6), (15.4, 9.8), (12.4, 9.8)],
                Color32::from_rgb(r, g, b),
            ),
        ];
        for (points, fill) in sheets {
            let points = points.iter().map(|&(x, y)| at(x, y)).collect();
            painter.add(Shape::convex_polygon(points, fill, edge));
        }
        // 纸团上的折痕。
        for crease in [
            [(8.4, 3.9), (8.8, 6.5), (6.0, 8.2)],
            [(15.6, 3.0), (14.9, 6.3), (18.2, 5.4)],
        ] {
            painter.add(Shape::line(crease.map(|(x, y)| at(x, y)).to_vec(), edge));
        }
        painter.add(Shape::line(arc(rim_y, rim_rx, rim_ry, 0.0, 1.0), stroke));
    }
    resp.on_hover_text(format!("{} ({count})", tr("回收站", "Trash")))
}

/// 「同步」图标：两个相对的半圆箭头。同步中旋转，拉到新数据时闪烁。
fn sync_button(ui: &mut egui::Ui, state: &ManagerState) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let now = std::time::Instant::now();
    let spinning = state.sync_busy || state.sync_spin_until.is_some_and(|until| until > now);
    let flashing = state.sync_flash_until.is_some_and(|until| until > now);
    if spinning || flashing {
        ui.ctx().request_repaint();
    }
    let mut color = palette().muted;
    if resp.hovered() {
        let fill = if resp.is_pointer_button_down_on() {
            palette().border
        } else {
            palette().hover
        };
        ui.painter().rect_filled(rect, 8.0, fill);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        color = palette().accent_deep;
    }
    if flashing {
        let phase = (ui.input(|i| i.time) * 10.0).sin() as f32;
        color = if phase > 0.0 {
            palette().accent_deep
        } else {
            palette().muted.gamma_multiply(0.35)
        };
        ui.ctx().request_repaint();
    }
    let angle = if spinning {
        (ui.input(|i| i.time) as f32) * 4.0
    } else {
        0.0
    };
    // Phosphor arrows-clockwise，字体见 rustick-app/src/theme.rs icon
    let galley = ui
        .painter()
        .layout_no_wrap("\u{E094}".into(), theme::icon(18.0), color);
    let size = galley.size();
    let (s, c) = angle.sin_cos();
    let half = size / 2.0;
    let rotated_half = Vec2::new(half.x * c - half.y * s, half.x * s + half.y * c);
    ui.painter().add(egui::epaint::TextShape {
        angle,
        override_text_color: Some(color),
        ..egui::epaint::TextShape::new(rect.center() - rotated_half, galley, color)
    });
    let hint = if spinning {
        tr("正在同步…", "Syncing…")
    } else {
        tr("立即同步", "Sync now")
    };
    resp.on_hover_text(hint)
}

pub fn show_manager(
    ui: &mut egui::Ui,
    notes: &[Note],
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

    // rustick-core/src/store.rs NoteStore::list_deleted_notes
    let deleted = store.list_deleted_notes().unwrap_or_default();
    let viewing: &[Note] = if state.trash_open { &deleted } else { notes };
    let selected_id = state
        .selected
        .filter(|id| viewing.iter().any(|n| n.id == *id))
        .or_else(|| viewing.first().map(|n| n.id));
    let dragging = state.dragging.is_some() && !state.trash_open;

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
                    if !state.trash_open && new_note_button(ui).clicked() {
                        actions.push(AppAction::NewNote);
                    }
                    if state.trash_open
                        && ui
                            .button(tr("返回", "Back"))
                            .on_hover_text(tr("返回便签列表", "Back to notes"))
                            .clicked()
                    {
                        state.trash_open = false;
                        state.selected = notes.first().map(|n| n.id);
                        state.purge_confirm = None;
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut state.search)
                            .id(egui::Id::new("manager-search"))
                            .hint_text(tr("🔍 搜索", "🔍 Search"))
                            .margin(Margin::symmetric(10, 7))
                            .desired_width(ui.available_width()),
                    );
                });
            });
            let count = viewing.len();
            ui.label(
                RichText::new(if state.trash_open {
                    format!(
                        "{} {}",
                        count,
                        tr("张已删除", if count == 1 { "deleted note" } else { "deleted notes" })
                    )
                } else {
                    format!(
                        "{} {}",
                        count,
                        tr("张便签", if count == 1 { "note" } else { "notes" })
                    )
                })
                .color(palette().muted)
                .size(12.0),
            );

            let q = state.search.to_lowercase();
            let extra_h = if state.trash_open { 8.0 } else { 62.0 };
            let list_h = (ui.available_height() - extra_h).max(100.0);
            let scroll = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height(list_h)
                .show(ui, |ui| {
                    if state.trash_open {
                        let mut matched: Vec<&Note> = deleted
                            .iter()
                            .filter(|n| {
                                q.is_empty()
                                    || format!("{} {}", n.title, n.body)
                                        .to_lowercase()
                                        .contains(&q)
                            })
                            .collect();
                        if deleted.is_empty() {
                            ui.add_space(48.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(tr("回收站是空的", "Trash is empty"))
                                        .font(theme::bold(16.0)),
                                );
                            });
                            return;
                        }
                        if matched.is_empty() {
                            ui.add_space(24.0);
                            ui.label(
                                RichText::new(tr("没有匹配的便签", "No matching notes"))
                                    .color(palette().muted),
                            );
                            return;
                        }
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for note in matched.drain(..) {
                            note_card(ui, note, selected_id == Some(note.id), state, actions);
                        }
                        return;
                    }

                    // 分组列表：默认分组在前，其余按名称排序。空分组来自 groups 表，不随便签删光而消失。
                    // rustick-store/src/sqlite.rs SqliteStore::list_groups
                    let mut names = store.list_groups().unwrap_or_default();
                    for note in notes {
                        if !note.group_name.is_empty()
                            && !names.iter().any(|name| name == &note.group_name)
                        {
                            names.push(note.group_name.clone());
                        }
                    }
                    names.sort_by_key(|n| n.to_lowercase());
                    names.dedup();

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
                        show_group(ui, (&name, &matched), selected_id, state, actions);
                    }
                    if !any {
                        ui.add_space(24.0);
                        ui.label(RichText::new(tr("没有匹配的便签", "No matching notes")).color(palette().muted));
                    }
                });

            if !state.trash_open {
                // 底部一行：左边拖到此处新建分组，右边回收站图标
                let zone = ui
                    .horizontal(|ui| {
                        let icons = if state.sync_connected { 2.0 } else { 1.0 };
                        let zone_w = ui.available_width()
                            - 32.0 * icons
                            - ui.spacing().item_spacing.x * icons;
                        let (zone, _) =
                            ui.allocate_exact_size(Vec2::new(zone_w, 46.0), Sense::hover());
                        if state.sync_connected
                            && sync_button(ui, state).clicked()
                            && !state.sync_busy
                        {
                            actions.push(AppAction::SyncNow);
                        }
                        let trash = trash_button(ui, deleted.len());
                        if trash.clicked() {
                            state.trash_open = true;
                            state.dragging = None;
                            state.selected = deleted.first().map(|n| n.id);
                            state.edit_note = None;
                        }
                        state.drop_targets.push((trash.rect, DropTarget::Trash));
                        zone
                    })
                    .inner;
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
                        tr("拖动便签到这里，新建分组", "Drag here to create a group")
                    },
                    egui::FontId::proportional(12.5),
                    zone_text,
                );
                state.drop_targets.push((zone, DropTarget::NewGroup));
            }
            scroll.inner_rect
        });
    let viewport = sidebar.inner;

    // 右侧：选中便签的预览，底色跟随便签颜色。
    let selected = selected_id.and_then(|id| viewing.iter().find(|n| n.id == id));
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
    if !state.trash_open {
    if let Some(id) = state.dragging {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let pos = ctx.input(|i| i.pointer.latest_pos());
        let note = notes.iter().find(|n| n.id == id);
        let hit = pos.and_then(|p| {
            state.drop_targets.iter().rev().find(|(rect, target)| {
                rect.contains(p)
                    && (matches!(target, DropTarget::NewGroup | DropTarget::Trash)
                        || viewport.contains(p))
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
                let clip = if matches!(target, DropTarget::NewGroup | DropTarget::Trash) {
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
                (Some(DropTarget::Trash), Some(_)) => {
                    actions.push(AppAction::DeleteNote(id));
                }
                _ => {}
            }
            state.dragging = None;
        }
    }
    }

    // 彻底删除确认框
    if let Some(id) = state.purge_confirm {
        let title = deleted
            .iter()
            .chain(notes.iter())
            .find(|n| n.id == id)
            .map(note_title)
            .unwrap_or_default();
        let (mut confirm, mut cancel) = (false, false);
        show_purge_dialog(&ctx, &title, &mut confirm, &mut cancel);
        cancel |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if confirm {
            actions.push(AppAction::PurgeNote(id));
            state.purge_confirm = None;
            if state.selected == Some(id) {
                state.selected = None;
            }
        } else if cancel {
            state.purge_confirm = None;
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

fn show_purge_dialog(
    ctx: &egui::Context,
    note_title: &str,
    confirm: &mut bool,
    cancel: &mut bool,
) {
    let screen = ctx.screen_rect();
    let _dim = egui::Area::new(egui::Id::new("purge-note-dim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(70));
            resp
        });

    let visuals = ctx.style().visuals.clone();
    egui::Area::new(egui::Id::new("purge-note-card"))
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
                    ui.label(RichText::new(tr("彻底删除", "Delete permanently")).font(theme::bold(17.0)));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            tr("「{}」删除后无法恢复。", "“{}” cannot be restored after this.")
                                .replace("{}", note_title),
                        )
                        .color(palette().muted)
                        .size(13.0),
                    );
                    ui.add_space(14.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let purge = egui::Button::new(
                            RichText::new(tr("彻底删除", "Delete permanently")).color(ON_ACCENT),
                        )
                        .fill(palette().danger)
                        .stroke(Stroke::NONE)
                        .min_size(Vec2::new(96.0, 34.0));
                        if ui.add(purge).clicked() {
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
    (name, notes): (&str, &[&Note]),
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
                    let esc = edit.has_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Escape))
                        && !crate::sticky::ime_composing(ui.ctx());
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
    let sense = if state.trash_open {
        Sense::click()
    } else {
        Sense::click_and_drag()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), sense);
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
    if on_row && !state.trash_open {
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
        if state.trash_open {
            if ui.button(tr("恢复", "Restore")).clicked() {
                actions.push(AppAction::RestoreNote(note.id));
                ui.close_menu();
            }
            if ui
                .button(RichText::new(tr("彻底删除", "Delete permanently")).color(palette().danger))
                .clicked()
            {
                state.purge_confirm = Some(note.id);
                ui.close_menu();
            }
            return;
        }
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
        ui.ctx().set_cursor_icon(if state.trash_open {
            CursorIcon::PointingHand
        } else {
            CursorIcon::Grab
        });
    }
    if !action_hovered {
        if resp.clicked() || resp.secondary_clicked() || resp.drag_started() {
            state.selected = Some(note.id);
        }
        if !state.trash_open && resp.drag_started() {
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
            let empty = if state.trash_open {
                tr("回收站是空的", "Trash is empty")
            } else {
                tr("没有可预览的便签", "No note to preview")
            };
            ui.label(RichText::new(empty).size(15.0).color(palette().muted));
        });
        return;
    };
    let locked = note.readonly || state.trash_open;
    if state.edit_note != Some(note.id) {
        state.edit_note = Some(note.id);
        state.edit_title.clone_from(&note.title);
        state.edit_body.clone_from(&note.body);
        state.edit_updated_at = Some(note.updated_at);
        state.title_origin.clone_from(&note.title);
        state.body_ui.preview.close();
        state.body_ui.format_bar.saved = None;
    }
    if state.body_ui.preview.image.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.body_ui.preview.close();
    }
    // 深色主题下编辑区是深底，不能再用纸张上的墨色。
    let ink = if ui.visuals().dark_mode {
        palette().ink
    } else {
        ink_on(note.color)
    };
    let weak = ink.gamma_multiply(0.62);
    ui.spacing_mut().item_spacing.y = 2.0;
    let title = ui.add(
        egui::TextEdit::singleline(&mut state.edit_title)
            .hint_text(RichText::new(tr("标题", "Title")).color(weak))
            .font(theme::bold(22.0))
            .margin(Margin::symmetric(0, 2))
            .text_color(ink)
            .frame(false)
            .interactive(!locked)
            .desired_width(ui.available_width()),
    );
    if title.gained_focus() {
        state.title_origin.clone_from(&state.edit_title);
    }
    // 本地输入当帧就会提交，所以版本变了而内容不同，就是同步带来的修改，焦点在编辑框里也要换上。
    if state.edit_updated_at != Some(note.updated_at) {
        state.edit_updated_at = Some(note.updated_at);
        state.edit_body.clone_from(&note.body);
        if !title.has_focus() && !title.lost_focus() {
            state.edit_title.clone_from(&note.title);
        }
    }
    let title_esc = title.has_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Escape))
        && !crate::sticky::ime_composing(ui.ctx());
    let title_enter = title.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if title_esc {
        state.edit_title.clone_from(&state.title_origin);
        title.surrender_focus();
    } else if !locked && (title.lost_focus() || title_enter) && state.edit_title != note.title {
        actions.push(AppAction::SetNoteText(
            note.id,
            state.edit_title.clone(),
            state.edit_body.clone(),
        ));
    }
    if title_enter && !title_esc {
        title.surrender_focus();
    }
    let title_focused = title.has_focus() && !title_esc;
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
        if state.trash_open {
            if let Some(deleted_at) = note.deleted_at {
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        tr("删除于", "Deleted"),
                        deleted_at
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                    ))
                    .size(12.0)
                    .color(weak),
                );
            }
            if ui.button(tr("恢复", "Restore")).clicked() {
                actions.push(AppAction::RestoreNote(note.id));
            }
            if ui
                .button(RichText::new(tr("彻底删除", "Delete permanently")).color(palette().danger))
                .clicked()
            {
                state.purge_confirm = Some(note.id);
            }
        }
    });
    ui.add_space(8.0);

    let search_focused = ui.memory(|mem| mem.has_focus(egui::Id::new("manager-search")));
    let view = NoteBodyView {
        note_id: note.id,
        scope: "manager",
        colors: BarColors {
            ink,
            card: if ui.visuals().dark_mode {
                palette().surface
            } else {
                menu_card(note.color)
            },
        },
        danger: palette().danger,
        margin: Margin::symmetric(0, 4),
        hint: Some(tr("写点什么", "Write something")),
        locked,
        history_shortcuts: !title.has_focus() && !search_focused,
    };
    // rustick-app/src/note_body.rs show_note_body
    let body = show_note_body(ui, store, &mut state.body_ui, &view, &mut state.edit_body);
    if body.changed {
        actions.push(AppAction::SetNoteText(
            note.id,
            state.edit_title.clone(),
            state.edit_body.clone(),
        ));
    } else if !body.focused && !title_focused {
        if state.edit_title != note.title {
            state.edit_title.clone_from(&note.title);
        }
        if state.edit_body != note.body {
            state.edit_body.clone_from(&note.body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_change_replaces_text_in_a_focused_editor() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(&dir.path().join("t.db")).unwrap();
        let ctx = egui::Context::default();
        theme::setup(&ctx);
        let mut state = ManagerState::new(AppSettings::default());
        let mut actions = Vec::new();
        let mut note = Note::new("会议");
        note.body = "初稿".into();
        let edit_id = egui::Id::new(("manager", "text", note.id, 0usize));
        for round in 0..4 {
            if round == 2 {
                assert!(ctx.memory(|mem| mem.has_focus(edit_id)));
                note.title = "会议纪要".into();
                note.body = "远端修改".into();
                note.touch();
            }
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show_preview(ui, Some(&note), &store, &mut state, &mut actions);
                });
                ctx.memory_mut(|mem| mem.request_focus(edit_id));
            });
        }
        assert_eq!(state.edit_body, "远端修改");
        assert_eq!(state.edit_title, "会议纪要");
        assert!(actions.is_empty(), "{actions:?}");
    }
}
