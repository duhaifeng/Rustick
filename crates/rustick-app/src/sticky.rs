use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

use egui::ecolor::Hsva;
use egui::viewport::ResizeDirection;
use egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Margin, Pos2, Rect,
    RichText, Sense, Shadow, Stroke, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use rustick_core::{Attachment, Note, NoteColor, NoteStore, WindowState, MAX_OPACITY, MIN_OPACITY};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::app::AppAction;

pub struct StickyUiState {
    pub note: Note,
    pub dirty: bool,
    pub geom_dirty: bool,
    pub last_edit: Option<Instant>,
    pub error: Option<String>,
    pub textures: HashMap<Uuid, egui::TextureHandle>,
    /// 选图在后台线程进行，避免文件对话框堵住界面线程。
    image_pick_rx: Option<mpsc::Receiver<Option<PathBuf>>>,
    image_loads: HashMap<Uuid, mpsc::Receiver<Option<egui::ColorImage>>>,
    image_failed: HashSet<Uuid>,
    pub cached_win: WindowState,
    /// First frame applies saved size and position; later frames follow the real window.
    placed: bool,
    tools_open: bool,
    color_open: bool,
    /// 自绘调色盘的 HSV 状态，单独保存以免灰色/黑色时丢失色相。
    picker_hsva: Hsva,
    title_editing: bool,
    /// 在标题栏按下的位置；移动超过阈值后发一次 StartDrag。
    drag_origin: Option<Pos2>,
    /// 开始编辑标题时的原文，Esc 放弃修改时恢复。
    title_before: String,
    /// 标题输入框真正拿到过焦点后，失焦才算退出，避免刚双击就被关掉。
    title_focus_seen: bool,
}

impl StickyUiState {
    pub fn from_note(note: Note) -> Self {
        let id = note.id;
        let note_color = note.color;
        Self {
            note,
            dirty: false,
            last_edit: None,
            error: None,
            textures: HashMap::new(),
            image_pick_rx: None,
            image_loads: HashMap::new(),
            image_failed: HashSet::new(),
            cached_win: WindowState::default_for(id),
            placed: false,
            tools_open: false,
            color_open: false,
            picker_hsva: Hsva::from_srgb({
                let (r, g, b) = paper_rgb(note_color);
                [r, g, b]
            }),
            title_editing: false,
            drag_origin: None,
            title_before: String::new(),
            title_focus_seen: false,
            geom_dirty: false,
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
        NoteColor::Custom(r, g, b) => (r, g, b),
    }
}

pub fn color_to_egui(color: NoteColor, opacity: f32) -> Color32 {
    let (r, g, b) = paper_rgb(color);
    let a = (opacity.clamp(MIN_OPACITY, MAX_OPACITY) * 255.0) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub fn ink_on(color: NoteColor) -> Color32 {
    match color {
        NoteColor::Yellow | NoteColor::Green | NoteColor::Gray => Color32::from_rgb(45, 42, 36),
        NoteColor::Blue => Color32::from_rgb(20, 50, 80),
        NoteColor::Pink => Color32::from_rgb(70, 20, 40),
        NoteColor::Custom(r, g, b) => {
            let y = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
            if y > 160.0 {
                Color32::from_rgb(45, 42, 36)
            } else {
                Color32::from_rgb(248, 246, 240)
            }
        }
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

/// 部分输入法（如 fcitx5 的 windinput/qingjian）只发 Commit，不发 Enabled/Preedit。
/// egui 文本框收不到预编辑就会丢弃这类 Commit，所以这里把它转成普通文本输入。
/// 每个窗口（viewport）每帧开头调用一次。
pub fn fix_ime_commit(ctx: &egui::Context) {
    let key = Id::new(("ime-composing", ctx.viewport_id()));
    let mut composing = ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    ctx.input_mut(|i| {
        for event in i.events.iter_mut() {
            match event {
                egui::Event::Ime(egui::ImeEvent::Preedit(text)) if !text.is_empty() => {
                    composing = true;
                }
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    if !composing && !text.is_empty() {
                        *event = egui::Event::Text(std::mem::take(text));
                    }
                    composing = false;
                }
                egui::Event::Ime(egui::ImeEvent::Disabled) => composing = false,
                _ => {}
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(key, composing));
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

    let bar_h = 42.0;
    let width = state.cached_win.width.max(260.0);
    let height = if state.note.collapsed {
        bar_h
    } else {
        state.cached_win.height.max(180.0)
    };
    let realize = !state.placed;
    let mut builder = ViewportBuilder::default()
        .with_title(format!("Rustick — {title}"))
        .with_app_id("dev.rustick.notes")
        .with_decorations(false)
        .with_resizable(true)
        .with_transparent(true)
        .with_taskbar(false)
        .with_icon(shared_icon())
        .with_min_inner_size([260.0, if state.note.collapsed { bar_h } else { 180.0 }]);
    // Re-applying inner size every frame snaps the window back and makes resize look broken.
    if realize {
        let pos_y = if state.cached_win.pos_y < 8.0 {
            72.0
        } else {
            state.cached_win.pos_y
        };
        builder = builder
            .with_inner_size([width, height])
            .with_position([state.cached_win.pos_x.max(16.0), pos_y]);
    }
    if state.note.pinned {
        builder = builder.with_always_on_top();
    }

    let mut close_requested = false;
    let ink = ink_on(state.note.color);
    let paper = color_to_egui(state.note.color, state.note.opacity);
    let bar = bar_tint(state.note.color);
    let mut menu_anchor: Option<Rect> = None;
    let mut color_anchor: Option<Rect> = None;

    ctx.show_viewport_immediate(viewport_id, builder, |ctx, _class| {
        fix_ime_commit(ctx);
        poll_picked_image(ctx, store, state);
        if ctx.input(|i| i.viewport().close_requested()) {
            close_requested = true;
        }

        let frame = Frame::new()
            .fill(paper)
            .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(36)))
            .corner_radius(CornerRadius::same(12))
            .shadow(Shadow {
                offset: [0, 8],
                blur: 22,
                spread: 0,
                color: Color32::from_black_alpha(48),
            })
            .inner_margin(Margin::ZERO);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let (bar_rect, bar_resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::click());
            ui.painter().rect_filled(
                bar_rect,
                CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 0,
                    se: 0,
                },
                bar,
            );
            // Wayland 下窗口进入系统拖动后收不到鼠标松开事件，egui 会一直认为标题栏
            // 处于拖动中并反复触发 StartDrag，导致后续点击都变成拖窗口。
            // 所以这里不用 egui 的 drag 状态，只在按下后移动超过阈值时发一次。
            let (pressed, down, pos) = ctx.input(|i| {
                (
                    i.pointer.primary_pressed(),
                    i.pointer.primary_down(),
                    i.pointer.latest_pos(),
                )
            });
            if pressed && bar_resp.contains_pointer() && !state.title_editing {
                state.drag_origin = pos;
            }
            if !down {
                state.drag_origin = None;
            }
            if let (Some(origin), Some(pos)) = (state.drag_origin, pos) {
                if origin.distance(pos) > 4.0 {
                    state.drag_origin = None;
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
            }
            if bar_resp.double_clicked() {
                if !state.title_editing {
                    state.title_before.clone_from(&state.note.title);
                }
                state.title_editing = true;
                state.tools_open = false;
                state.color_open = false;
            }

            ui.scope_builder(egui::UiBuilder::new().max_rect(bar_rect), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    if tool_button(ui, ToolIcon::Close, ink, "关闭窗口（不删除）").clicked()
                    {
                        close_requested = true;
                    }
                    let fold_icon = if state.note.collapsed {
                        ToolIcon::Expand
                    } else {
                        ToolIcon::Collapse
                    };
                    if tool_button(ui, fold_icon, ink, "折叠 / 展开").clicked() {
                        toggle_collapsed(ctx, state, bar_h);
                    }
                    let pin_icon = if state.note.pinned {
                        ToolIcon::PinOn
                    } else {
                        ToolIcon::PinOff
                    };
                    if tool_button(ui, pin_icon, ink, "置顶").clicked() {
                        state.note.pinned = !state.note.pinned;
                        mark_dirty(state);
                        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if state.note.pinned {
                            egui::WindowLevel::AlwaysOnTop
                        } else {
                            egui::WindowLevel::Normal
                        }));
                    }
                    let menu_resp = tool_button(ui, ToolIcon::More, ink, "插入、透明度、删除");
                    if menu_resp.clicked() {
                        state.tools_open = !state.tools_open;
                        if state.tools_open {
                            state.color_open = false;
                        }
                    }
                    menu_anchor = Some(menu_resp.rect);

                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(8.0);
                        let (swatch, swatch_resp) =
                            ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                        let (pr, pg, pb) = paper_rgb(state.note.color);
                        ui.painter().circle_filled(
                            swatch.center(),
                            7.5,
                            Color32::from_rgb(pr, pg, pb),
                        );
                        ui.painter().circle_stroke(
                            swatch.center(),
                            7.5,
                            Stroke::new(if state.color_open { 1.8_f32 } else { 1.2_f32 }, ink),
                        );
                        if swatch_resp.clicked() {
                            state.color_open = !state.color_open;
                            if state.color_open {
                                state.tools_open = false;
                                let (r, g, b) = paper_rgb(state.note.color);
                                state.picker_hsva = Hsva::from_srgb([r, g, b]);
                            }
                        }
                        swatch_resp.on_hover_text("颜色");
                        color_anchor = Some(swatch);
                        ui.add_space(4.0);
                        show_title(ui, state, ink);
                    });
                });
            });

            if let Some(anchor) = color_anchor {
                show_color_popup(ui, ctx, state, ink, anchor);
            }
            if let Some(anchor) = menu_anchor {
                show_tools_popup(ui, ctx, state, actions, id, ink, anchor);
            }

            if let Some(err) = &state.error {
                ui.colored_label(Color32::from_rgb(160, 30, 30), err);
            }

            if !state.note.collapsed {
                ui.add_space(2.0);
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

                let attachments = store.list_attachments(state.note.id).unwrap_or_default();
                let (edit_h, preview_h) =
                    split_body_heights(ui.available_height(), !attachments.is_empty());
                let edit = ui.add_sized(
                    Vec2::new(ui.available_width() - 4.0, edit_h),
                    egui::TextEdit::multiline(&mut state.note.body)
                        .frame(false)
                        .text_color(ink)
                        .font(FontId::proportional(15.5))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(12, 6)),
                );
                if edit.changed() {
                    mark_dirty(state);
                }
                if preview_h > 0.0 {
                    show_attachments(ui, ctx, store, state, ink, &attachments, preview_h);
                }
            }

            show_resize_handles(ui, ctx, id, state.note.collapsed, ink);
        });

        if realize {
            state.placed = true;
        } else {
            sync_geometry(ctx, state, bar_h);
        }
    });

    if close_requested {
        actions.push(AppAction::HideSticky(id));
    }

    if state.dirty || state.geom_dirty {
        let due = state
            .last_edit
            .map(|t| t.elapsed() >= Duration::from_millis(400))
            .unwrap_or(false);
        if due {
            if state.dirty {
                flush_note(store, state);
            } else if state.geom_dirty {
                flush_geometry(store, state);
            }
        }
    }
}

enum ToolIcon {
    Close,
    Collapse,
    Expand,
    PinOn,
    PinOff,
    More,
}

fn tool_button(ui: &mut Ui, icon: ToolIcon, ink: Color32, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(8),
            Color32::from_black_alpha(32),
        );
    }
    let center = rect.center();
    let painter = ui.painter();
    let stroke = Stroke::new(1.7_f32, ink);
    match icon {
        ToolIcon::Close => {
            let d = 5.0;
            painter.line_segment(
                [center + Vec2::new(-d, -d), center + Vec2::new(d, d)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(d, -d), center + Vec2::new(-d, d)],
                stroke,
            );
        }
        ToolIcon::Collapse => {
            painter.line_segment(
                [center + Vec2::new(-6.0, 0.0), center + Vec2::new(6.0, 0.0)],
                stroke,
            );
        }
        ToolIcon::Expand => {
            painter.rect_stroke(
                Rect::from_center_size(center, Vec2::splat(11.0)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        ToolIcon::PinOff | ToolIcon::PinOn => {
            let head = center + Vec2::new(0.0, -3.0);
            if matches!(icon, ToolIcon::PinOn) {
                painter.circle_filled(head, 3.4, ink);
            } else {
                painter.circle_stroke(head, 3.4, stroke);
            }
            painter.line_segment(
                [head + Vec2::new(0.0, 3.4), center + Vec2::new(0.0, 7.0)],
                stroke,
            );
        }
        ToolIcon::More => {
            for dx in [-5.5, 0.0, 5.5] {
                painter.circle_filled(center + Vec2::new(dx, 0.0), 1.7, ink);
            }
        }
    }
    resp.on_hover_text(tip)
}

fn show_title(ui: &mut Ui, state: &mut StickyUiState, ink: Color32) {
    let rect = ui.available_rect_before_wrap();
    if !state.title_editing {
        let empty = state.note.title.trim().is_empty();
        let text = if empty {
            "标题"
        } else {
            state.note.title.as_str()
        };
        let color = if empty { ink.gamma_multiply(0.45) } else { ink };
        ui.painter().with_clip_rect(rect).text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(14.5),
            color,
        );
        return;
    }

    let width = (rect.width() - 8.0).max(40.0);
    let edit_rect = Rect::from_center_size(rect.center(), Vec2::new(width, 28.0));
    ui.painter().rect_filled(
        edit_rect,
        CornerRadius::same(6),
        Color32::from_black_alpha(36),
    );
    let mut done = false;
    let mut save = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(edit_rect), |ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut state.note.title)
                .desired_width(width)
                .frame(false)
                .font(FontId::proportional(14.5))
                .horizontal_align(egui::Align::Center)
                .text_color(ink)
                .hint_text("标题"),
        );
        if resp.has_focus() {
            state.title_focus_seen = true;
        }
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if esc {
            state.note.title.clone_from(&state.title_before);
            done = true;
            save = false;
        } else if state.title_focus_seen && (enter || resp.lost_focus()) {
            done = true;
            save = state.note.title != state.title_before;
        } else if !resp.has_focus() {
            resp.request_focus();
        }
    });
    if done {
        state.title_editing = false;
        state.title_focus_seen = false;
        if save {
            mark_dirty(state);
        }
    }
}

fn toggle_collapsed(ctx: &egui::Context, state: &mut StickyUiState, bar_h: f32) {
    if !state.note.collapsed {
        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
            if rect.height() > 80.0 {
                state.cached_win.width = rect.width().max(260.0);
                state.cached_win.height = rect.height().max(180.0);
            }
        }
        state.tools_open = false;
        state.color_open = false;
        state.title_editing = false;
        state.title_focus_seen = false;
    }
    state.note.collapsed = !state.note.collapsed;
    mark_dirty(state);
    let width = state.cached_win.width.max(260.0);
    let height = if state.note.collapsed {
        bar_h
    } else {
        state.cached_win.height.max(180.0)
    };
    let min_h = if state.note.collapsed { bar_h } else { 180.0 };
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(260.0, min_h)));
    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(width, height)));
}

fn show_color_popup(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut StickyUiState,
    ink: Color32,
    anchor: Rect,
) {
    if !state.color_open {
        return;
    }
    let card = menu_card(state.note.color);
    let area = egui::Area::new(Id::new(("sticky-color", state.note.id)))
        .order(egui::Order::Foreground)
        .pivot(Align2::LEFT_TOP)
        .fixed_pos(anchor.left_bottom() + Vec2::new(0.0, 4.0))
        .constrain(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(card)
                .corner_radius(CornerRadius::same(12))
                .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(28)))
                .shadow(Shadow {
                    offset: [0, 10],
                    blur: 28,
                    spread: 0,
                    color: Color32::from_black_alpha(56),
                })
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_min_width(196.0);
                    ui.set_max_width(196.0);
                    ui.style_mut().visuals = egui::Visuals::light();
                    ui.style_mut().visuals.override_text_color = Some(ink);
                    ui.spacing_mut().slider_width = 168.0;
                    ui.label(RichText::new("颜色").color(ink).size(13.0));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        for c in NoteColor::ALL {
                            let (cr, cg, cb) = paper_rgb(c);
                            let selected = state.note.color == c;
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                            let center = rect.center();
                            ui.painter()
                                .circle_filled(center, 10.0, Color32::from_rgb(cr, cg, cb));
                            ui.painter().circle_stroke(
                                center,
                                10.0,
                                Stroke::new(1.0_f32, Color32::from_black_alpha(36)),
                            );
                            if selected {
                                ui.painter()
                                    .circle_stroke(center, 12.5, Stroke::new(1.6_f32, ink));
                            } else if resp.hovered() {
                                ui.painter().circle_stroke(
                                    center,
                                    12.5,
                                    Stroke::new(1.2_f32, Color32::from_black_alpha(60)),
                                );
                            }
                            if resp.clicked() {
                                state.note.color = c;
                                state.picker_hsva = Hsva::from_srgb([cr, cg, cb]);
                                mark_dirty(state);
                            }
                            resp.on_hover_text(color_label(c));
                        }
                    });
                    menu_rule(ui);
                    // 自绘调色盘：见同文件 custom_color_picker
                    if custom_color_picker(ui, &mut state.picker_hsva) {
                        let rgb = state.picker_hsva.to_srgb();
                        let next =
                            note_color_from_picker(Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                        if next != state.note.color {
                            state.note.color = next;
                            mark_dirty(state);
                        }
                    }
                });
        });

    let (escape, pointer) =
        ui.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.latest_pos()));
    let on_button = pointer.is_some_and(|pos| anchor.contains(pos));
    if escape || (area.response.clicked_elsewhere() && !on_button) {
        state.color_open = false;
    }
}

/// 自绘紧凑调色盘：饱和度/明度方块 + 胶囊色相条。返回值表示颜色是否被用户修改。
fn custom_color_picker(ui: &mut Ui, hsva: &mut Hsva) -> bool {
    let mut changed = false;
    let width = ui.available_width();

    // 饱和度 / 明度方块
    let (sv, sv_resp) = ui.allocate_exact_size(Vec2::new(width, 92.0), Sense::click_and_drag());
    if let Some(pos) = sv_resp.interact_pointer_pos() {
        hsva.s = ((pos.x - sv.left()) / sv.width()).clamp(0.0, 1.0);
        hsva.v = 1.0 - ((pos.y - sv.top()) / sv.height()).clamp(0.0, 1.0);
        changed = true;
    }
    let hue_color: Color32 = Hsva::new(hsva.h, 1.0, 1.0, 1.0).into();
    ui.painter()
        .rect_filled(sv, CornerRadius::same(3), hue_color);
    for (tl, tr, br, bl) in [
        (
            Color32::WHITE,
            Color32::TRANSPARENT,
            Color32::TRANSPARENT,
            Color32::WHITE,
        ),
        (
            Color32::TRANSPARENT,
            Color32::TRANSPARENT,
            Color32::BLACK,
            Color32::BLACK,
        ),
    ] {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(sv.left_top(), tl);
        mesh.colored_vertex(sv.right_top(), tr);
        mesh.colored_vertex(sv.right_bottom(), br);
        mesh.colored_vertex(sv.left_bottom(), bl);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
    }
    ui.painter().rect_stroke(
        sv,
        CornerRadius::same(3),
        Stroke::new(1.0_f32, Color32::from_black_alpha(40)),
        egui::StrokeKind::Inside,
    );
    let current: Color32 = Hsva::new(hsva.h, hsva.s, hsva.v, 1.0).into();
    let knob = Pos2::new(
        sv.left() + hsva.s * sv.width(),
        sv.top() + (1.0 - hsva.v) * sv.height(),
    );
    ui.painter().circle_filled(knob, 6.0, current);
    ui.painter()
        .circle_stroke(knob, 6.0, Stroke::new(2.0_f32, Color32::WHITE));
    ui.painter().circle_stroke(
        knob,
        7.5,
        Stroke::new(1.0_f32, Color32::from_black_alpha(70)),
    );

    ui.add_space(8.0);

    // 胶囊色相条：两端用圆，中间用渐变网格
    let (bar, bar_resp) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::click_and_drag());
    let r = bar.height() / 2.0;
    let (x0, x1) = (bar.left() + r, bar.right() - r);
    if let Some(pos) = bar_resp.interact_pointer_pos() {
        hsva.h = ((pos.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        changed = true;
    }
    let red: Color32 = Hsva::new(0.0, 1.0, 1.0, 1.0).into();
    ui.painter()
        .circle_filled(Pos2::new(x0, bar.center().y), r, red);
    ui.painter()
        .circle_filled(Pos2::new(x1, bar.center().y), r, red);
    let mut mesh = egui::Mesh::default();
    const STEPS: u32 = 12;
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        let c: Color32 = Hsva::new(t, 1.0, 1.0, 1.0).into();
        let x = x0 + t * (x1 - x0);
        mesh.colored_vertex(Pos2::new(x, bar.top()), c);
        mesh.colored_vertex(Pos2::new(x, bar.bottom()), c);
        if i > 0 {
            let k = i * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    let hue_knob = Pos2::new(x0 + hsva.h * (x1 - x0), bar.center().y);
    let hue_now: Color32 = Hsva::new(hsva.h, 1.0, 1.0, 1.0).into();
    ui.painter().circle_filled(hue_knob, r - 1.0, hue_now);
    ui.painter()
        .circle_stroke(hue_knob, r - 1.0, Stroke::new(2.0_f32, Color32::WHITE));
    ui.painter().circle_stroke(
        hue_knob,
        r + 0.5,
        Stroke::new(1.0_f32, Color32::from_black_alpha(70)),
    );

    changed
}

fn note_color_from_picker(color: Color32) -> NoteColor {
    let rgb = (color.r(), color.g(), color.b());
    for preset in NoteColor::ALL {
        if paper_rgb(preset) == rgb {
            return preset;
        }
    }
    NoteColor::Custom(rgb.0, rgb.1, rgb.2)
}

fn show_tools_popup(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut StickyUiState,
    actions: &mut Vec<AppAction>,
    id: Uuid,
    ink: Color32,
    anchor: Rect,
) {
    if !state.tools_open {
        return;
    }
    let card = menu_card(state.note.color);
    let area = egui::Area::new(Id::new(("sticky-tools", id)))
        .order(egui::Order::Foreground)
        .pivot(Align2::RIGHT_TOP)
        .fixed_pos(anchor.right_bottom() + Vec2::new(0.0, 4.0))
        .constrain(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(card)
                .corner_radius(CornerRadius::same(12))
                .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(28)))
                .shadow(Shadow {
                    offset: [0, 10],
                    blur: 28,
                    spread: 0,
                    color: Color32::from_black_alpha(56),
                })
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(200.0);
                    ui.set_max_width(220.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if menu_row(ui, "插入图片", ink, false).clicked() {
                        state.tools_open = false;
                        if state.image_pick_rx.is_none() {
                            let (tx, rx) = mpsc::channel();
                            state.image_pick_rx = Some(rx);
                            // 对话框会堵住调用线程。放在后台，Wayland 事件循环才能继续转。
                            std::thread::spawn(move || {
                                let path = rfd::FileDialog::new()
                                    .set_title("插入图片")
                                    .add_filter("图片", &["png", "jpg", "jpeg", "gif", "webp"])
                                    .pick_file();
                                let _ = tx.send(path);
                            });
                            ctx.request_repaint_after(Duration::from_millis(50));
                        }
                    }
                    if menu_row(ui, "加粗", ink, false).clicked() {
                        wrap_selection_or_insert(&mut state.note.body, "**", "**");
                        mark_dirty(state);
                        state.tools_open = false;
                    }
                    if menu_row(ui, "列表", ink, false).clicked() {
                        state.note.body.push_str("\n- ");
                        mark_dirty(state);
                        state.tools_open = false;
                    }
                    menu_rule(ui);
                    ui.add_space(2.0);
                    ui.label(RichText::new("透明度").color(ink).size(13.0));
                    if opacity_slider(ui, &mut state.note.opacity, ink) {
                        let o = state.note.opacity;
                        state.note.set_opacity(o);
                        mark_dirty(state);
                    }
                    menu_rule(ui);
                    if menu_row(ui, "删除便签", Color32::from_rgb(176, 42, 42), true).clicked()
                    {
                        actions.push(AppAction::DeleteNote(id));
                        state.tools_open = false;
                    }
                });
        });

    let (escape, pointer) =
        ui.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.latest_pos()));
    let on_button = pointer.is_some_and(|pos| anchor.contains(pos));
    if escape || (area.response.clicked_elsewhere() && !on_button) {
        state.tools_open = false;
    }
}

fn menu_card(color: NoteColor) -> Color32 {
    let (r, g, b) = paper_rgb(color);
    Color32::from_rgb(
        ((r as u16 + 255) / 2) as u8,
        ((g as u16 + 255) / 2) as u8,
        ((b as u16 + 250) / 2) as u8,
    )
}

fn menu_row(ui: &mut Ui, label: &str, color: Color32, danger: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    if resp.hovered() {
        let fill = if danger {
            Color32::from_rgba_unmultiplied(176, 42, 42, 28)
        } else {
            Color32::from_black_alpha(18)
        };
        ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    }
    ui.painter().text(
        rect.left_center() + Vec2::new(10.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        color,
    );
    resp
}

fn menu_rule(ui: &mut Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 9.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(6.0),
        rect.center().y,
        Stroke::new(1.0_f32, Color32::from_black_alpha(28)),
    );
}

fn opacity_slider(ui: &mut Ui, opacity: &mut f32, ink: Color32) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click_and_drag());
    let track = Rect::from_center_size(
        rect.center() + Vec2::new(0.0, 1.0),
        Vec2::new((rect.width() - 20.0).max(40.0), 4.0),
    );
    ui.painter()
        .rect_filled(track, CornerRadius::same(2), Color32::from_black_alpha(36));
    let t = ((*opacity - MIN_OPACITY) / (MAX_OPACITY - MIN_OPACITY)).clamp(0.0, 1.0);
    let knob_x = egui::lerp(track.left()..=track.right(), t);
    let filled = Rect::from_min_max(track.min, Pos2::new(knob_x, track.bottom()));
    ui.painter().rect_filled(filled, CornerRadius::same(2), ink);
    let knob = Pos2::new(knob_x, track.center().y);
    ui.painter().circle_filled(knob, 7.0, Color32::WHITE);
    ui.painter()
        .circle_stroke(knob, 7.0, Stroke::new(1.5_f32, ink));
    if !(resp.dragged() || resp.clicked()) {
        return false;
    }
    let Some(pointer) = resp.interact_pointer_pos() else {
        return false;
    };
    let next_t = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0);
    let next = MIN_OPACITY + next_t * (MAX_OPACITY - MIN_OPACITY);
    if (next - *opacity).abs() < 0.001 {
        return false;
    }
    *opacity = next;
    true
}

fn show_resize_handles(ui: &Ui, ctx: &egui::Context, note_id: Uuid, collapsed: bool, ink: Color32) {
    let rect = ctx.screen_rect();
    let edge = 6.0;
    let corner = 18.0;
    let mut zones: Vec<(&str, ResizeDirection, CursorIcon, Rect)> = Vec::new();
    if collapsed {
        zones.push((
            "w",
            ResizeDirection::West,
            CursorIcon::ResizeWest,
            Rect::from_min_max(rect.min, Pos2::new(rect.left() + edge, rect.bottom())),
        ));
        zones.push((
            "e",
            ResizeDirection::East,
            CursorIcon::ResizeEast,
            Rect::from_min_max(Pos2::new(rect.right() - edge, rect.top()), rect.max),
        ));
    } else {
        zones.push((
            "w",
            ResizeDirection::West,
            CursorIcon::ResizeWest,
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.top() + 8.0),
                Pos2::new(rect.left() + edge, rect.bottom() - corner),
            ),
        ));
        zones.push((
            "e",
            ResizeDirection::East,
            CursorIcon::ResizeEast,
            Rect::from_min_max(
                Pos2::new(rect.right() - edge, rect.top() + 8.0),
                Pos2::new(rect.right(), rect.bottom() - corner),
            ),
        ));
        zones.push((
            "n",
            ResizeDirection::North,
            CursorIcon::ResizeNorth,
            Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + 5.0)),
        ));
        zones.push((
            "s",
            ResizeDirection::South,
            CursorIcon::ResizeSouth,
            Rect::from_min_max(
                Pos2::new(rect.left() + corner, rect.bottom() - edge),
                Pos2::new(rect.right() - corner, rect.bottom()),
            ),
        ));
        zones.push((
            "sw",
            ResizeDirection::SouthWest,
            CursorIcon::ResizeSouthWest,
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.bottom() - corner),
                Pos2::new(rect.left() + corner, rect.bottom()),
            ),
        ));
        zones.push((
            "se",
            ResizeDirection::SouthEast,
            CursorIcon::ResizeSouthEast,
            Rect::from_min_max(
                Pos2::new(rect.right() - corner, rect.bottom() - corner),
                rect.max,
            ),
        ));
    }

    for (key, dir, cursor, zone) in zones {
        let resp = ui.interact(
            zone,
            Id::new(("rustick-resize", note_id, key)),
            Sense::drag(),
        );
        if resp.hovered() || resp.dragged() {
            ctx.set_cursor_icon(cursor);
        }
        if resp.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }

    if !collapsed {
        let grip = ink.gamma_multiply(0.45);
        let origin = rect.right_bottom() + Vec2::new(-8.0, -8.0);
        for i in 0..3 {
            let offset = i as f32 * 3.5;
            ui.painter().line_segment(
                [
                    origin + Vec2::new(-9.0 + offset, 1.0),
                    origin + Vec2::new(1.0, -9.0 + offset),
                ],
                Stroke::new(1.4_f32, grip),
            );
        }
    }
}

fn sync_geometry(ctx: &egui::Context, state: &mut StickyUiState, bar_h: f32) {
    // Wayland 不提供窗口坐标，inner_rect 一直是空的，必须用当前画面尺寸。
    let size = ctx.screen_rect().size();
    let mut changed = false;
    if size.x.is_finite() && size.y.is_finite() && size.x >= 40.0 && size.y >= 20.0 {
        if state.note.collapsed {
            if size.y <= bar_h + 8.0 && (size.x - state.cached_win.width).abs() > 1.5 {
                state.cached_win.width = size.x.max(260.0);
                changed = true;
            }
        } else if size.y >= 120.0
            && ((size.x - state.cached_win.width).abs() > 1.5
                || (size.y - state.cached_win.height).abs() > 1.5)
        {
            state.cached_win.width = size.x.max(260.0);
            state.cached_win.height = size.y.max(180.0);
            changed = true;
        }
    }
    let outer = ctx.input(|i| i.viewport().outer_rect);
    if let Some(outer) = outer {
        let pos = outer.min;
        if pos.x.is_finite()
            && pos.y.is_finite()
            && outer.width() > 80.0
            && ((pos.x - state.cached_win.pos_x).abs() > 1.5
                || (pos.y - state.cached_win.pos_y).abs() > 1.5)
        {
            state.cached_win.pos_x = pos.x;
            state.cached_win.pos_y = pos.y;
            changed = true;
        }
    }
    if changed {
        state.geom_dirty = true;
        state.last_edit = Some(Instant::now());
    }
}

fn color_label(color: NoteColor) -> &'static str {
    match color {
        NoteColor::Yellow => "黄色",
        NoteColor::Blue => "蓝色",
        NoteColor::Pink => "粉色",
        NoteColor::Green => "绿色",
        NoteColor::Gray => "灰色",
        NoteColor::Custom(_, _, _) => "自定义",
    }
}

fn shared_icon() -> Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        let (rgba, width, height) = crate::tray::sticky_icon_rgba();
        Arc::new(egui::IconData {
            rgba,
            width,
            height,
        })
    })
    .clone()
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
            flush_geometry(store, state);
        }
        Err(e) => state.error = Some(format!("保存失败: {e}")),
    }
}

pub fn flush_geometry(store: &SqliteStore, state: &mut StickyUiState) {
    state.cached_win.note_id = state.note.id;
    state.cached_win.open = true;
    if store.upsert_window_state(&state.cached_win).is_ok() {
        state.geom_dirty = false;
    }
}

fn wrap_selection_or_insert(body: &mut String, left: &str, right: &str) {
    body.push_str(left);
    body.push_str("文本");
    body.push_str(right);
}

fn attach_image(store: &SqliteStore, note: &mut Note, path: &PathBuf) -> Result<(), String> {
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

fn poll_picked_image(ctx: &egui::Context, store: &SqliteStore, state: &mut StickyUiState) {
    let Some(rx) = state.image_pick_rx.as_ref() else {
        return;
    };
    let path = match rx.try_recv() {
        Ok(path) => path,
        Err(mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        Err(mpsc::TryRecvError::Disconnected) => None,
    };
    state.image_pick_rx = None;
    let Some(path) = path else {
        return;
    };
    match attach_image(store, &mut state.note, &path) {
        Ok(()) => {
            state.error = None;
            mark_dirty(state);
        }
        Err(e) => state.error = Some(e),
    }
}

/// 正文和图片预览都要落在便签可见高度里。预览以前排在正文后面，会被窗口裁掉。
fn split_body_heights(available: f32, has_preview: bool) -> (f32, f32) {
    if !has_preview || available <= 1.0 {
        return (available.max(0.0), 0.0);
    }
    let gap = 6.0;
    let usable = (available - gap).max(0.0);
    let mut preview = (usable * 0.46).clamp(100.0, 220.0);
    if preview > usable * 0.62 {
        preview = usable * 0.62;
    }
    if preview < 72.0 {
        preview = usable * 0.5;
    }
    ((usable - preview).max(0.0), preview)
}

fn decode_preview(bytes: &[u8], max_edge: u32) -> Option<egui::ColorImage> {
    if max_edge == 0 || bytes.is_empty() {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > max_edge {
        img.thumbnail(max_edge, max_edge)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    if size[0] == 0 || size[1] == 0 {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

fn show_attachments(
    ui: &mut Ui,
    ctx: &egui::Context,
    store: &SqliteStore,
    state: &mut StickyUiState,
    ink: Color32,
    attachments: &[Attachment],
    preview_h: f32,
) {
    if attachments.is_empty() {
        return;
    }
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
                let handle = ctx.load_texture(format!("att-{id}"), image, Default::default());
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

    let max_image_h = (preview_h - 12.0).clamp(64.0, 200.0);
    egui::ScrollArea::vertical()
        .id_salt(("sticky-atts", state.note.id))
        .max_height(preview_h)
        .show(ui, |ui| {
            for att in attachments {
                if !state.textures.contains_key(&att.id)
                    && !state.image_loads.contains_key(&att.id)
                    && !state.image_failed.contains(&att.id)
                {
                    let path = store.attachment_absolute_path(att);
                    let (tx, rx) = mpsc::channel();
                    state.image_loads.insert(att.id, rx);
                    std::thread::spawn(move || {
                        let decoded = std::fs::read(&path)
                            .ok()
                            .and_then(|bytes| decode_preview(&bytes, 960));
                        let _ = tx.send(decoded);
                    });
                    ctx.request_repaint_after(Duration::from_millis(50));
                }

                ui.horizontal(|ui| {
                    if let Some(tex) = state.textures.get(&att.id).cloned() {
                        ui.add(
                            egui::Image::new(egui::load::SizedTexture::from_handle(&tex))
                                .max_width((ui.available_width() - 36.0).max(40.0))
                                .max_height(max_image_h)
                                .corner_radius(CornerRadius::same(8)),
                        )
                        .on_hover_text(&att.filename);
                    } else if state.image_failed.contains(&att.id) {
                        ui.label(
                            RichText::new(format!("无法预览 {}", att.filename))
                                .color(Color32::from_rgb(160, 30, 30))
                                .size(13.0),
                        );
                    } else {
                        ui.label(
                            RichText::new(format!("正在载入 {}", att.filename))
                                .color(ink)
                                .size(13.0),
                        );
                    }
                    if ui
                        .add(egui::Label::new(RichText::new("✕").color(ink)).sense(Sense::click()))
                        .clicked()
                    {
                        let _ = store.remove_attachment(att.id);
                        state.textures.remove(&att.id);
                        state.image_loads.remove(&att.id);
                        state.image_failed.remove(&att.id);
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
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::{decode_preview, split_body_heights};

    #[test]
    fn image_preview_keeps_space_inside_the_note() {
        let (edit, preview) = split_body_heights(360.0, true);
        assert!(preview >= 100.0, "preview {preview}");
        assert!(edit >= 72.0, "edit {edit}");
        assert!(edit + preview <= 360.0, "edit {edit} preview {preview}");
    }

    #[test]
    fn note_without_image_gives_the_editor_all_space() {
        let (edit, preview) = split_body_heights(360.0, false);
        assert_eq!(preview, 0.0);
        assert!((edit - 360.0).abs() < 0.1);
    }

    #[test]
    fn preview_image_is_downscaled() {
        let img = image::RgbaImage::from_pixel(1200, 800, image::Rgba([12, 34, 56, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let preview = decode_preview(&bytes, 320).expect("decode");
        assert!(preview.size[0] <= 320 && preview.size[1] <= 320);
        assert!(preview.size[0] >= 200);
        assert_eq!(preview.pixels.len(), preview.size[0] * preview.size[1]);
    }
}
