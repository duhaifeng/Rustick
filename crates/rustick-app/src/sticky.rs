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
use rustick_core::{Note, NoteColor, NoteStore, WindowState, MAX_OPACITY, MIN_OPACITY};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::app::AppAction;
use crate::i18n::tr;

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
    /// 正文里的光标位置，按字符计。点菜单时输入框会失焦，插入图片仍用这个位置。
    body_cursor: usize,
    /// 双击后要按原始大小查看的附件。
    pub preview: ImagePreview,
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
        let body_cursor = note.body.chars().count();
        Self {
            note,
            dirty: false,
            last_edit: None,
            error: None,
            textures: HashMap::new(),
            image_pick_rx: None,
            image_loads: HashMap::new(),
            image_failed: HashSet::new(),
            body_cursor,
            preview: ImagePreview::new(),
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
        NoteColor::Yellow => (253, 236, 170),
        NoteColor::Blue => (200, 224, 243),
        NoteColor::Pink => (247, 209, 214),
        NoteColor::Green => (209, 229, 190),
        NoteColor::Gray => (232, 229, 222),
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
    // 按比例压暗，浅色纸张也能保持原来的色相。
    Color32::from_rgb(r, g, b).lerp_to_gamma(ink_on(color), 0.07)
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
        tr("便签", "Note").to_string()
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
        if state.preview.image.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.preview.close();
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            close_requested = true;
        }

        // 阴影画在窗口外侧，会被裁成一圈黑边，所以这里只铺圆角色纸。
        let frame = Frame::new()
            .fill(paper)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::ZERO);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            // 便签始终是纸色，光标、选区、滚动条固定用浅色样式，不随界面主题变。
            ui.set_style(ctx.style_of(egui::Theme::Light));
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
            if bar_resp.double_clicked() && !state.note.readonly {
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
                    if tool_button(ui, ToolIcon::Close, ink, tr("关闭窗口（不删除）", "Close window (keeps the note)")).clicked()
                    {
                        close_requested = true;
                    }
                    let fold_icon = if state.note.collapsed {
                        ToolIcon::Expand
                    } else {
                        ToolIcon::Collapse
                    };
                    if tool_button(ui, fold_icon, ink, tr("折叠 / 展开", "Collapse / Expand")).clicked() {
                        toggle_collapsed(ctx, state, bar_h);
                    }
                    let pin_icon = if state.note.pinned {
                        ToolIcon::PinOn
                    } else {
                        ToolIcon::PinOff
                    };
                    if tool_button(ui, pin_icon, ink, tr("置顶", "Always on top")).clicked() {
                        state.note.pinned = !state.note.pinned;
                        mark_dirty(state);
                        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if state.note.pinned {
                            egui::WindowLevel::AlwaysOnTop
                        } else {
                            egui::WindowLevel::Normal
                        }));
                    }
                    let menu_resp = tool_button(ui, ToolIcon::More, ink, tr("插入、透明度、删除", "Insert, opacity, delete"));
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
                        swatch_resp.on_hover_text(tr("颜色", "Color"));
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
                if !state.note.readonly {
                    let dropped: Vec<egui::DroppedFile> = ctx.input(|i| i.raw.dropped_files.clone());
                    for file in dropped {
                        if let Some(path) = file.path {
                            match attach_image(store, &mut state.note, &path, state.body_cursor) {
                                Ok(()) => {
                                    state.error = None;
                                    mark_dirty(state);
                                }
                                Err(e) => state.error = Some(e),
                            }
                        }
                    }
                }

                show_note_body(ui, ctx, store, state, ink);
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
            Color32::from_black_alpha(18),
        );
    }
    let center = rect.center();
    let painter = ui.painter();
    let stroke = Stroke::new(1.4_f32, ink);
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
                painter.circle_filled(center + Vec2::new(dx, 0.0), 1.4, ink);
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
            tr("标题", "Title")
        } else {
            state.note.title.as_str()
        };
        let color = if empty { ink.gamma_multiply(0.45) } else { ink };
        ui.painter().with_clip_rect(rect).text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            crate::theme::bold(13.5),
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
                .font(crate::theme::bold(13.5))
                .horizontal_align(egui::Align::Center)
                .text_color(ink)
                .hint_text(tr("标题", "Title")),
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
                    ui.label(RichText::new(tr("颜色", "Color")).color(ink).size(13.0));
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
                    if !state.note.readonly {
                        if menu_row(ui, tr("插入图片", "Insert Image"), ink, false).clicked() {
                            state.tools_open = false;
                            if state.image_pick_rx.is_none() {
                                let (tx, rx) = mpsc::channel();
                                state.image_pick_rx = Some(rx);
                                // 对话框会堵住调用线程。放在后台，Wayland 事件循环才能继续转。
                                std::thread::spawn(move || {
                                    let path = rfd::FileDialog::new()
                                        .set_title(tr("插入图片", "Insert Image"))
                                        .add_filter(tr("图片", "Images"), &["png", "jpg", "jpeg", "gif", "webp"])
                                        .pick_file();
                                    let _ = tx.send(path);
                                });
                                ctx.request_repaint_after(Duration::from_millis(50));
                            }
                        }
                        if menu_row(ui, tr("加粗", "Bold"), ink, false).clicked() {
                            wrap_selection_or_insert(&mut state.note.body, "**", "**");
                            mark_dirty(state);
                            state.tools_open = false;
                        }
                        if menu_row(ui, tr("列表", "List"), ink, false).clicked() {
                            state.note.body.push_str("\n- ");
                            mark_dirty(state);
                            state.tools_open = false;
                        }
                        menu_rule(ui);
                        ui.add_space(2.0);
                    }
                    ui.label(RichText::new(tr("透明度", "Opacity")).color(ink).size(13.0));
                    if opacity_slider(ui, &mut state.note.opacity, ink) {
                        let o = state.note.opacity;
                        state.note.set_opacity(o);
                        mark_dirty(state);
                    }
                    menu_rule(ui);
                    if menu_row(ui, tr("删除便签", "Delete Note"), Color32::from_rgb(176, 42, 42), true).clicked()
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
        NoteColor::Yellow => tr("黄色", "Yellow"),
        NoteColor::Blue => tr("蓝色", "Blue"),
        NoteColor::Pink => tr("粉色", "Pink"),
        NoteColor::Green => tr("绿色", "Green"),
        NoteColor::Gray => tr("灰色", "Gray"),
        NoteColor::Custom(_, _, _) => tr("自定义", "Custom"),
    }
}

fn shared_icon() -> Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        let (rgba, width, height) = crate::tray::app_icon_rgba();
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
        Err(e) => state.error = Some(format!("{}: {e}", tr("保存失败", "Save failed"))),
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
    body.push_str(tr("文本", "text"));
    body.push_str(right);
}

fn attach_image(
    store: &SqliteStore,
    note: &mut Note,
    path: &PathBuf,
    cursor: usize,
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
    insert_image_markdown(&mut note.body, cursor, att.id, &filename);
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BodyPart {
    Text(String),
    Image { id: Uuid, markdown: String },
}

/// 原图弹窗的加载与关闭状态。管理器预览和便签共用。
pub struct ImagePreview {
    pub image: Option<Uuid>,
    pub(crate) load: Option<mpsc::Receiver<Option<egui::ColorImage>>>,
    pub(crate) texture: Option<egui::TextureHandle>,
    pub(crate) failed: bool,
    pub(crate) focused: bool,
    zoom: f32,
    pan: Vec2,
    /// 打开预览的那一次点击还没松开时，不能当成“点空白关闭”。
    ignore_click_close: bool,
}

impl ImagePreview {
    pub fn new() -> Self {
        Self {
            image: None,
            load: None,
            texture: None,
            failed: false,
            focused: false,
            zoom: 1.0,
            pan: Vec2::ZERO,
            ignore_click_close: false,
        }
    }

    pub fn open(&mut self, id: Uuid) {
        self.image = Some(id);
        self.load = None;
        self.texture = None;
        self.failed = false;
        self.focused = false;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.ignore_click_close = true;
    }

    pub fn close(&mut self) {
        self.image = None;
        self.load = None;
        self.texture = None;
        self.failed = false;
        self.focused = false;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.ignore_click_close = false;
    }
}

fn clamp_preview_zoom(zoom: f32) -> f32 {
    zoom.clamp(0.2, 8.0)
}

/// 缩略图在便签和管理器里用同一套上限，避免弹出前后大小不一致。
pub(crate) fn thumbnail_max_size(available_width: f32) -> Vec2 {
    Vec2::new(available_width.max(40.0).min(420.0), 220.0)
}

fn preview_zoom_from_slider(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    clamp_preview_zoom(0.2 * (8.0_f32 / 0.2).powf(1.0 - t))
}

fn preview_slider_from_zoom(zoom: f32) -> f32 {
    let zoom = clamp_preview_zoom(zoom);
    1.0 - (zoom / 0.2).ln() / (8.0_f32 / 0.2).ln()
}

fn next_attachment_markdown(body: &str, from: usize) -> Option<(usize, usize, Uuid)> {
    let mut search = from;
    while let Some(rel) = body[search..].find("![") {
        let start = search + rel;
        let after = &body[start + 2..];
        let Some(mid) = after.find("](attachment://") else {
            search = start + 2;
            continue;
        };
        let id_start = start + 2 + mid + "](attachment://".len();
        let Some(end_rel) = body[id_start..].find(')') else {
            return None;
        };
        let id_text = &body[id_start..id_start + end_rel];
        if let Ok(id) = Uuid::parse_str(id_text) {
            return Some((start, id_start + end_rel + 1, id));
        }
        search = start + 2;
    }
    None
}

pub(crate) fn parse_body_parts(body: &str) -> Vec<BodyPart> {
    let mut parts = Vec::new();
    let mut cursor = 0;
    while let Some((start, end, id)) = next_attachment_markdown(body, cursor) {
        parts.push(BodyPart::Text(body[cursor..start].to_string()));
        parts.push(BodyPart::Image {
            id,
            markdown: body[start..end].to_string(),
        });
        cursor = end;
    }
    parts.push(BodyPart::Text(body[cursor..].to_string()));
    parts
}

pub(crate) fn parts_to_body(parts: &[BodyPart]) -> String {
    let mut body = String::new();
    for part in parts {
        match part {
            BodyPart::Text(text) => body.push_str(text),
            BodyPart::Image { markdown, .. } => body.push_str(markdown),
        }
    }
    body
}

fn insert_image_markdown(body: &mut String, cursor: usize, id: Uuid, filename: &str) {
    let markdown = Note::attachment_markdown(id, filename);
    let cursor = cursor.min(body.chars().count());
    let byte = body
        .char_indices()
        .nth(cursor)
        .map(|(index, _)| index)
        .unwrap_or(body.len());
    let mut insert = String::new();
    if byte > 0 && !body[..byte].ends_with('\n') {
        insert.push('\n');
    }
    insert.push_str(&markdown);
    if byte == body.len() || !body[byte..].starts_with('\n') {
        insert.push('\n');
    }
    body.insert_str(byte, &insert);
}

pub(crate) fn remove_image_markdown(body: &mut String, id: Uuid) {
    let mut from = 0;
    while let Some((start, end, found)) = next_attachment_markdown(body, from) {
        if found == id {
            body.replace_range(start..end, "");
            return;
        }
        from = end;
    }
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
    if state.note.readonly {
        return;
    }
    match attach_image(store, &mut state.note, &path, state.body_cursor) {
        Ok(()) => {
            state.error = None;
            mark_dirty(state);
        }
        Err(e) => state.error = Some(e),
    }
}

pub(crate) fn decode_preview(bytes: &[u8], max_edge: u32) -> Option<egui::ColorImage> {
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

fn show_note_body(
    ui: &mut Ui,
    ctx: &egui::Context,
    store: &SqliteStore,
    state: &mut StickyUiState,
    ink: Color32,
) {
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

    let attachments = store.list_attachments(state.note.id).unwrap_or_default();
    let mut parts = parse_body_parts(&state.note.body);
    let mut body_changed = false;
    let mut delete_id = None;
    let only_text = parts.len() == 1;
    let body_h = ui.available_height().max(72.0);

    egui::ScrollArea::vertical()
        .id_salt(("sticky-body", state.note.id))
        .auto_shrink([false, false])
        .max_height(body_h)
        .show(ui, |ui| {
            for index in 0..parts.len() {
                match &parts[index] {
                    BodyPart::Text(_) => {
                        let mut text = match &parts[index] {
                            BodyPart::Text(text) => text.clone(),
                            BodyPart::Image { .. } => String::new(),
                        };
                        let edit_id = Id::new(("sticky-text", state.note.id, index));
                        let rows = if only_text {
                            8
                        } else {
                            text.lines().count().max(1)
                        };
                        let mut edit = egui::TextEdit::multiline(&mut text)
                            .id(edit_id)
                            .frame(false)
                            .text_color(ink)
                            .font(crate::theme::note_text())
                            .desired_width(f32::INFINITY)
                            .desired_rows(rows)
                            .interactive(!state.note.readonly)
                            .margin(Margin::symmetric(16, 8));
                        if only_text {
                            edit = edit.min_size(Vec2::new(ui.available_width(), body_h));
                        }
                        // rustick-app/src/theme.rs layout_note
                        let mut layouter = |ui: &egui::Ui, text: &str, wrap_width: f32| {
                            crate::theme::layout_note(ui, text, wrap_width, ink)
                        };
                        let resp = ui.add(edit.layouter(&mut layouter));
                        if resp.changed() {
                            parts[index] = BodyPart::Text(text.clone());
                            body_changed = true;
                        }
                        if resp.has_focus() {
                            let local = egui::TextEdit::load_state(ctx, resp.id)
                                .and_then(|edit_state| edit_state.cursor.char_range())
                                .map(|range| range.primary.index)
                                .unwrap_or(text.chars().count());
                            let mut cursor = 0;
                            for part in parts.iter().take(index) {
                                cursor += match part {
                                    BodyPart::Text(part_text) => part_text.chars().count(),
                                    BodyPart::Image { markdown, .. } => markdown.chars().count(),
                                };
                            }
                            state.body_cursor = cursor + local;
                            if !state.note.readonly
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
                            ui.add_space(16.0);
                            if let Some(tex) = state.textures.get(&id).cloned() {
                                let image = ui
                                    .add(
                                        egui::Image::new(egui::load::SizedTexture::from_handle(
                                            &tex,
                                        ))
                                        .max_width(thumbnail_max_size(ui.available_width() - 44.0).x)
                                        .max_height(thumbnail_max_size(ui.available_width() - 44.0).y)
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
                                        .color(Color32::from_rgb(160, 30, 30))
                                        .size(13.0),
                                );
                            } else {
                                ui.label(RichText::new(tr("正在载入图片", "Loading image")).color(ink).size(13.0));
                            }
                            if !state.note.readonly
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

    if state.note.readonly {
        body_changed = false;
        delete_id = None;
    }
    if body_changed {
        state.note.body = parts_to_body(&parts);
        mark_dirty(state);
    }
    if let Some(id) = delete_id {
        let _ = store.remove_attachment(id);
        state.textures.remove(&id);
        state.image_loads.remove(&id);
        state.image_failed.remove(&id);
        if state.preview.image == Some(id) {
            state.preview.close();
        }
        remove_image_markdown(&mut state.note.body, id);
        mark_dirty(state);
    }
}

pub fn show_image_preview(
    ctx: &egui::Context,
    store: &SqliteStore,
    note_id: Uuid,
    preview: &mut ImagePreview,
) {
    let Some(att_id) = preview.image else {
        return;
    };
    if preview.texture.is_none() && preview.load.is_none() && !preview.failed {
        let path = store
            .list_attachments(note_id)
            .unwrap_or_default()
            .into_iter()
            .find(|att| att.id == att_id)
            .map(|att| store.attachment_absolute_path(&att));
        if let Some(path) = path {
            let (tx, rx) = mpsc::channel();
            preview.load = Some(rx);
            std::thread::spawn(move || {
                let decoded = std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| decode_preview(&bytes, u32::MAX));
                let _ = tx.send(decoded);
            });
        } else {
            preview.failed = true;
        }
    }
    if let Some(rx) = preview.load.as_ref() {
        match rx.try_recv() {
            Ok(Some(image)) => {
                preview.texture = Some(ctx.load_texture(
                    format!("att-original-{att_id}"),
                    image,
                    Default::default(),
                ));
                preview.load = None;
            }
            Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                preview.failed = true;
                preview.load = None;
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    let monitor = ctx
        .input(|i| i.viewport().monitor_size)
        .unwrap_or(Vec2::new(1280.0, 800.0));
    let mut close = false;
    let raise = !preview.focused;
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of("rustick-image-preview"),
        ViewportBuilder::default()
            .with_title(tr("图片预览", "Image Preview"))
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_fullscreen(true)
            .with_inner_size([monitor.x, monitor.y]),
        |ctx, _| {
            if raise {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            if ctx.input(|i| i.viewport().focused) == Some(true) {
                preview.focused = true;
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.viewport().close_requested()) {
                close = true;
            }
            let frame = Frame::new().fill(Color32::from_black_alpha(80));
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                let mut image_rect = None;
                if let Some(tex) = preview.texture.clone() {
                    let pixels = tex.size_vec2();
                    let native = pixels / ctx.pixels_per_point().max(0.1);
                    let zoom_delta = ui.input(|i| i.zoom_delta());
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    let mut factor = zoom_delta;
                    if (factor - 1.0).abs() < f32::EPSILON && scroll != 0.0 {
                        factor = (scroll * 0.0018).exp();
                    }
                    if (factor - 1.0).abs() > f32::EPSILON {
                        preview.zoom = clamp_preview_zoom(preview.zoom * factor);
                    }
                    let draw = native * preview.zoom;
                    let view = ui.max_rect();
                    let limit = (draw + view.size()) * 0.5;
                    preview.pan.x = preview.pan.x.clamp(-limit.x, limit.x);
                    preview.pan.y = preview.pan.y.clamp(-limit.y, limit.y);
                    let image_pos = view.center() - draw * 0.5 + preview.pan;
                    let rect = Rect::from_min_size(image_pos, draw);
                    let resp = ui.put(
                        rect,
                        egui::Image::new(egui::load::SizedTexture::from_handle(&tex))
                            .fit_to_exact_size(draw)
                            .corner_radius(CornerRadius::same(8))
                            .sense(Sense::click_and_drag()),
                    );
                    if resp.dragged() {
                        preview.pan += resp.drag_delta();
                    }
                    image_rect = Some(resp.rect);
                } else if preview.failed {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new(tr("无法显示原图", "Can't display the image"))
                                .color(Color32::WHITE)
                                .size(16.0),
                        );
                    });
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new(tr("正在载入原图", "Loading image"))
                                .color(Color32::WHITE)
                                .size(16.0),
                        );
                    });
                }

                let close_size = 56.0;
                let close_margin = 24.0;
                let close_btn = Rect::from_min_size(
                    Pos2::new(
                        ui.max_rect().right() - close_margin - close_size,
                        ui.max_rect().top() + close_margin,
                    ),
                    Vec2::splat(close_size),
                );
                let close_resp = ui.interact(
                    close_btn,
                    Id::new("rustick-preview-close"),
                    Sense::click(),
                );
                let close_fill = if close_resp.hovered() {
                    Color32::from_white_alpha(235)
                } else {
                    Color32::from_white_alpha(205)
                };
                ui.painter()
                    .circle_filled(close_btn.center(), close_size * 0.5, close_fill);
                let arm = 12.0;
                let stroke = Stroke::new(3.0_f32, Color32::from_rgb(28, 28, 28));
                let c = close_btn.center();
                ui.painter().line_segment(
                    [c + Vec2::new(-arm, -arm), c + Vec2::new(arm, arm)],
                    stroke,
                );
                ui.painter().line_segment(
                    [c + Vec2::new(arm, -arm), c + Vec2::new(-arm, arm)],
                    stroke,
                );
                if close_resp.clicked() {
                    close = true;
                }

                let slider_h = 200.0;
                let slider_w = 18.0;
                let slider = Rect::from_min_size(
                    Pos2::new(
                        ui.max_rect().right() - 28.0 - slider_w,
                        ui.max_rect().center().y - slider_h * 0.5,
                    ),
                    Vec2::new(slider_w, slider_h),
                );
                let slider_resp = ui.interact(
                    slider.expand(8.0),
                    Id::new("rustick-preview-zoom"),
                    Sense::click_and_drag(),
                );
                if slider_resp.dragged() || slider_resp.clicked() {
                    if let Some(pos) = slider_resp.interact_pointer_pos() {
                        let t = ((pos.y - slider.top()) / slider_h).clamp(0.0, 1.0);
                        preview.zoom = preview_zoom_from_slider(t);
                    }
                }
                let track = Rect::from_center_size(slider.center(), Vec2::new(6.0, slider_h));
                ui.painter().rect_filled(
                    track,
                    CornerRadius::same(3),
                    Color32::from_white_alpha(90),
                );
                let handle_t = preview_slider_from_zoom(preview.zoom);
                let handle_y = slider.top() + handle_t * slider_h;
                ui.painter().circle_filled(
                    Pos2::new(slider.center().x, handle_y),
                    9.0,
                    Color32::from_white_alpha(230),
                );

                let pointer_busy = ui.input(|i| i.pointer.any_down() || i.pointer.primary_clicked());
                if preview.ignore_click_close {
                    if !pointer_busy {
                        preview.ignore_click_close = false;
                    }
                } else {
                    let clicked = ui.input(|i| i.pointer.primary_clicked());
                    let dragged =
                        ui.input(|i| i.pointer.any_down() && i.pointer.is_decidedly_dragging());
                    let pos = ui.input(|i| i.pointer.interact_pos());
                    if clicked && !dragged {
                        let on_image = image_rect
                            .zip(pos)
                            .is_some_and(|(rect, pos)| rect.contains(pos));
                        let on_close = pos.is_some_and(|pos| close_btn.contains(pos));
                        let on_slider = pos.is_some_and(|pos| slider.expand(8.0).contains(pos));
                        if !on_image && !on_close && !on_slider {
                            close = true;
                        }
                    }
                }
            });
        },
    );

    if close {
        preview.close();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        clamp_preview_zoom, decode_preview, insert_image_markdown, parse_body_parts,
        preview_slider_from_zoom, preview_zoom_from_slider, remove_image_markdown, BodyPart,
    };
    use uuid::Uuid;

    #[test]
    fn image_markdown_is_inserted_at_the_cursor() {
        let mut body = "上文\n下文".to_string();
        let cursor = "上文\n".chars().count();
        let id = Uuid::nil();
        insert_image_markdown(&mut body, cursor, id, "a.png");
        let parts = parse_body_parts(&body);
        assert!(
            matches!(&parts[0], BodyPart::Text(text) if text.contains("上文")),
            "{parts:?}"
        );
        assert!(
            matches!(&parts[1], BodyPart::Image { id: got, .. } if *got == id),
            "{parts:?}"
        );
        assert!(
            matches!(parts.last(), Some(BodyPart::Text(text)) if text.contains("下文")),
            "{parts:?}"
        );
    }

    #[test]
    fn removing_image_keeps_surrounding_text() {
        let mut body = "上文\n下文".to_string();
        let id = Uuid::nil();
        insert_image_markdown(&mut body, "上文\n".chars().count(), id, "a.png");
        remove_image_markdown(&mut body, id);
        assert!(!body.contains("attachment://"), "{body}");
        assert!(body.contains("上文"), "{body}");
        assert!(body.contains("下文"), "{body}");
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

    #[test]
    fn preview_zoom_stays_within_range() {
        assert_eq!(clamp_preview_zoom(1.0), 1.0);
        assert_eq!(clamp_preview_zoom(0.01), 0.2);
        assert_eq!(clamp_preview_zoom(20.0), 8.0);
    }

    #[test]
    fn preview_slider_maps_top_to_zoom_in_and_bottom_to_zoom_out() {
        assert!((preview_zoom_from_slider(0.0) - 8.0).abs() < 0.001);
        assert!((preview_zoom_from_slider(1.0) - 0.2).abs() < 0.001);
        let zoom = 1.0;
        let restored = preview_zoom_from_slider(preview_slider_from_zoom(zoom));
        assert!((restored - zoom).abs() < 0.001, "{restored}");
    }
}
