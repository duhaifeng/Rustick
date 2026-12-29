use std::path::PathBuf;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

use egui::ecolor::Hsva;
use egui::viewport::ResizeDirection;
use egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Margin, Pos2, Rect,
    RichText, Sense, Shadow, Stroke, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use rustick_core::{Note, NoteColor, NoteStore, WindowState, MAX_OPACITY, MIN_OPACITY};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::app::AppAction;
use crate::format_bar::BarColors;
use crate::i18n::tr;
use crate::note_body::{insert_image_markdown, show_note_body, NoteBodyState, NoteBodyView};

pub struct StickyUiState {
    pub note: Note,
    pub dirty: bool,
    pub geom_dirty: bool,
    pub last_edit: Option<Instant>,
    pub error: Option<String>,
    /// 选图在后台线程进行，避免文件对话框堵住界面线程。
    image_pick_rx: Option<mpsc::Receiver<Option<PathBuf>>>,
    /// 正文里的光标位置，按字符计。点菜单时输入框会失焦，插入图片仍用这个位置。
    body_cursor: usize,
    pub body_ui: NoteBodyState,
    pub cached_win: WindowState,
    /// First frame applies saved size and position; later frames follow the real window.
    placed: bool,
    opacity_open: bool,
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
            image_pick_rx: None,
            body_cursor,
            body_ui: NoteBodyState::new(),
            cached_win: WindowState::default_for(id),
            placed: false,
            opacity_open: false,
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

fn ime_composing_key(ctx: &egui::Context) -> Id {
    Id::new(("ime-composing", ctx.viewport_id()))
}

/// 当前窗口是否正在用输入法组字（拼音尚未上屏）。
pub fn ime_composing(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(ime_composing_key(ctx)))
        .unwrap_or(false)
}

/// 部分输入法（如 fcitx5 的 windinput/qingjian）只发 Commit，不发 Enabled/Preedit。
/// egui 文本框收不到预编辑就会丢弃这类 Commit，所以这里把它转成普通文本输入。
/// macOS 取消组字时 egui-winit 只送 Disabled，文本框要靠空 Preedit 才能清掉拼音。
/// 每个窗口（viewport）每帧开头调用一次。
pub fn fix_ime_commit(ctx: &egui::Context) {
    #[cfg(target_os = "macos")]
    // rustick-app/src/macos.rs apply_direct_ime_commits
    crate::macos::apply_direct_ime_commits(ctx);
    let key = ime_composing_key(ctx);
    let mut composing = ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    ctx.input_mut(|i| {
        let mut events = Vec::with_capacity(i.events.len() + 1);
        for event in i.events.drain(..) {
            match event {
                egui::Event::Ime(egui::ImeEvent::Preedit(text)) => {
                    composing = !text.is_empty();
                    events.push(egui::Event::Ime(egui::ImeEvent::Preedit(text)));
                }
                egui::Event::Ime(egui::ImeEvent::Commit(mut text)) => {
                    if !composing && !text.is_empty() {
                        events.push(egui::Event::Text(std::mem::take(&mut text)));
                    } else {
                        events.push(egui::Event::Ime(egui::ImeEvent::Commit(text)));
                    }
                    composing = false;
                }
                egui::Event::Ime(egui::ImeEvent::Disabled) => {
                    if composing {
                        events.push(egui::Event::Ime(egui::ImeEvent::Preedit(String::new())));
                    }
                    composing = false;
                    events.push(egui::Event::Ime(egui::ImeEvent::Disabled));
                }
                other => events.push(other),
            }
        }
        i.events = events;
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
        collapsed_window_height(state, bar_h)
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
        .with_min_inner_size([
            260.0,
            if state.note.collapsed {
                collapsed_window_height(state, bar_h)
            } else {
                180.0
            },
        ]);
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
    let mut opacity_anchor: Option<Rect> = None;
    let mut color_anchor: Option<Rect> = None;

    ctx.show_viewport_immediate(viewport_id, builder, |ctx, _class| {
        fix_ime_commit(ctx);
        poll_picked_image(ctx, store, state);
        if state.body_ui.preview.image.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.body_ui.preview.close();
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
                state.opacity_open = false;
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
                    let opacity_resp =
                        tool_button(ui, ToolIcon::Opacity, ink, tr("透明度", "Opacity"));
                    if opacity_resp.clicked() {
                        state.opacity_open = !state.opacity_open;
                        if state.opacity_open {
                            state.color_open = false;
                        }
                    }
                    opacity_anchor = Some(opacity_resp.rect);
                    if !state.note.readonly
                        && !state.note.collapsed
                        && tool_button(ui, ToolIcon::Image, ink, tr("插入图片", "Insert Image"))
                            .clicked()
                    {
                        state.opacity_open = false;
                        state.color_open = false;
                        start_image_pick(ctx, state);
                    }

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
                                state.opacity_open = false;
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
            if let Some(anchor) = opacity_anchor {
                show_opacity_popup(ui, ctx, state, ink, anchor);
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

                let view = NoteBodyView {
                    note_id: id,
                    scope: "sticky",
                    colors: BarColors { ink, card: menu_card(state.note.color) },
                    danger: Color32::from_rgb(160, 30, 30),
                    margin: Margin::symmetric(16, 8),
                    hint: None,
                    locked: state.note.readonly,
                    history_shortcuts: !state.title_editing,
                };
                // rustick-app/src/note_body.rs show_note_body
                let body = show_note_body(ui, store, &mut state.body_ui, &view, &mut state.note.body);
                if let Some(cursor) = body.cursor {
                    state.body_cursor = cursor;
                }
                if body.changed {
                    mark_dirty(state);
                }
            }

            show_resize_handles(ui, ctx, id, state.note.collapsed, ink);
        });

        if realize {
            state.placed = true;
        } else {
            if state.note.collapsed {
                fit_collapsed_opacity_window(ctx, state, bar_h);
            }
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
    Image,
    Opacity,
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
            paint_pin(painter, center, ink, matches!(icon, ToolIcon::PinOn));
        }
        ToolIcon::Image => {
            let frame = Rect::from_center_size(center, Vec2::new(14.0, 12.0));
            painter.rect_stroke(
                frame,
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.circle_filled(frame.left_top() + Vec2::new(4.0, 3.5), 1.4, ink);
            painter.line_segment(
                [
                    frame.left_bottom() + Vec2::new(2.0, -2.5),
                    frame.center() + Vec2::new(-0.5, 1.0),
                ],
                Stroke::new(1.3_f32, ink),
            );
            painter.line_segment(
                [
                    frame.center() + Vec2::new(-0.5, 1.0),
                    frame.right_bottom() + Vec2::new(-2.0, -3.5),
                ],
                Stroke::new(1.3_f32, ink),
            );
        }
        ToolIcon::Opacity => {
            painter.circle_stroke(center, 6.2, stroke);
            painter.circle_filled(center, 3.2, ink.gamma_multiply(0.45));
        }
    }
    resp.on_hover_text(tip)
}

fn paint_pin(painter: &egui::Painter, center: Pos2, ink: Color32, pinned: bool) {
    // 右半边轮廓的 (x, y, 圆角)，从参考图描下来：针朝 +y，宽沿在 y=0，左半边镜像。
    const HALF: [(f32, f32, f32); 4] = [
        (4.5, -12.9, 1.3),
        (4.1, -5.2, 2.2),
        (6.7, -1.6, 1.0),
        (6.7, 0.0, 0.8),
    ];
    const SCALE: f32 = 0.65;
    // 整体顺时针转 45°，针尖朝左下。
    let map = |p: Vec2| {
        let (x, y) = (p.x * SCALE, (p.y + 1.2) * SCALE);
        center + Vec2::new(x - y, x + y) * std::f32::consts::FRAC_1_SQRT_2
    };
    let corners: Vec<(Vec2, f32)> = HALF
        .iter()
        .map(|&(x, y, r)| (Vec2::new(x, y), r))
        .chain(HALF.iter().rev().map(|&(x, y, r)| (Vec2::new(-x, y), r)))
        .collect();
    let n = corners.len();
    let mut outline = Vec::with_capacity(n * 7);
    for (i, &(corner, radius)) in corners.iter().enumerate() {
        let toward = |other: Vec2| {
            let edge = other - corner;
            corner + edge * (radius / edge.length()).min(0.5)
        };
        let start = toward(corners[(i + n - 1) % n].0);
        let end = toward(corners[(i + 1) % n].0);
        for step in 0..=6 {
            let t = step as f32 / 6.0;
            let u = 1.0 - t;
            outline.push(map(start * (u * u) + corner * (2.0 * u * t) + end * (t * t)));
        }
    }
    let stroke = Stroke::new(1.3_f32, ink);
    if pinned {
        // 轮廓有内凹，convex_polygon 填不对，从内部一点铺三角形；边缘由下面的描边抗锯齿。
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(map(Vec2::new(0.0, -4.0)), ink);
        let count = outline.len() as u32;
        for (i, &pos) in outline.iter().enumerate() {
            mesh.colored_vertex(pos, ink);
            let i = i as u32;
            mesh.add_triangle(0, i + 1, (i + 1) % count + 1);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    painter.add(egui::Shape::closed_line(outline, stroke));
    let tip = map(Vec2::new(0.0, 10.6));
    painter.line_segment([map(Vec2::ZERO), tip], stroke);
    painter.circle_filled(tip, stroke.width * 0.5, ink);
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
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ime_composing(ui.ctx());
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

fn collapsed_window_height(state: &StickyUiState, bar_h: f32) -> f32 {
    if state.opacity_open {
        bar_h + 150.0
    } else {
        bar_h
    }
}

fn fit_collapsed_opacity_window(ctx: &egui::Context, state: &StickyUiState, bar_h: f32) {
    let want_h = collapsed_window_height(state, bar_h);
    let size = ctx.screen_rect().size();
    if (size.y - want_h).abs() <= 1.5 {
        return;
    }
    ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(260.0, want_h)));
    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
        size.x.max(260.0),
        want_h,
    )));
}

fn toggle_collapsed(ctx: &egui::Context, state: &mut StickyUiState, bar_h: f32) {
    if !state.note.collapsed {
        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
            if rect.height() > 80.0 {
                state.cached_win.width = rect.width().max(260.0);
                state.cached_win.height = rect.height().max(180.0);
            }
        }
        state.opacity_open = false;
        state.color_open = false;
        state.title_editing = false;
        state.title_focus_seen = false;
    }
    state.note.collapsed = !state.note.collapsed;
    mark_dirty(state);
    let width = state.cached_win.width.max(260.0);
    let height = if state.note.collapsed {
        collapsed_window_height(state, bar_h)
    } else {
        state.cached_win.height.max(180.0)
    };
    let min_h = if state.note.collapsed {
        collapsed_window_height(state, bar_h)
    } else {
        180.0
    };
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
pub(crate) fn custom_color_picker(ui: &mut Ui, hsva: &mut Hsva) -> bool {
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

fn show_opacity_popup(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut StickyUiState,
    ink: Color32,
    anchor: Rect,
) {
    if !state.opacity_open {
        return;
    }
    let card = menu_card(state.note.color);
    let area = egui::Area::new(Id::new(("sticky-opacity", state.note.id)))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(anchor.center_bottom() + Vec2::new(0.0, 4.0))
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
                .inner_margin(Margin::symmetric(8, 10))
                .show(ui, |ui| {
                    if opacity_slider(ui, &mut state.note.opacity, ink) {
                        let o = state.note.opacity;
                        state.note.set_opacity(o);
                        mark_dirty(state);
                    }
                });
        });

    let (escape, pointer) =
        ui.input(|i| (i.key_pressed(egui::Key::Escape), i.pointer.latest_pos()));
    let on_button = pointer.is_some_and(|pos| anchor.contains(pos));
    if escape || (area.response.clicked_elsewhere() && !on_button) {
        state.opacity_open = false;
    }
}

pub(crate) fn menu_card(color: NoteColor) -> Color32 {
    let (r, g, b) = paper_rgb(color);
    Color32::from_rgb(
        ((r as u16 + 255) / 2) as u8,
        ((g as u16 + 255) / 2) as u8,
        ((b as u16 + 250) / 2) as u8,
    )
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 112.0), Sense::click_and_drag());
    let track = Rect::from_center_size(
        rect.center(),
        Vec2::new(4.0, (rect.height() - 20.0).max(40.0)),
    );
    ui.painter()
        .rect_filled(track, CornerRadius::same(2), Color32::from_black_alpha(36));
    let t = ((*opacity - MIN_OPACITY) / (MAX_OPACITY - MIN_OPACITY)).clamp(0.0, 1.0);
    let knob_y = egui::lerp(track.bottom()..=track.top(), t);
    let filled = Rect::from_min_max(Pos2::new(track.left(), knob_y), track.max);
    ui.painter().rect_filled(filled, CornerRadius::same(2), ink);
    let knob = Pos2::new(track.center().x, knob_y);
    ui.painter().circle_filled(knob, 7.0, Color32::WHITE);
    ui.painter()
        .circle_stroke(knob, 7.0, Stroke::new(1.5_f32, ink));
    if !(resp.dragged() || resp.clicked()) {
        return false;
    }
    let Some(pointer) = resp.interact_pointer_pos() else {
        return false;
    };
    let next_t = ((track.bottom() - pointer.y) / track.height()).clamp(0.0, 1.0);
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
            let collapsed_h = collapsed_window_height(state, bar_h);
            if size.y <= collapsed_h + 8.0 && (size.x - state.cached_win.width).abs() > 1.5 {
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
    // 库里的版本变了，说明后台同步写入了别的设备的修改：本地内容另存为冲突副本，不直接覆盖。
    if let Ok(Some(saved)) = store.get_note(state.note.id) {
        if saved.updated_at != state.note.updated_at {
            // rustick-sync/src/lib.rs make_conflict_copy
            match rustick_sync::make_conflict_copy(store, &state.note) {
                Ok(_) => {
                    state.note = saved;
                    state.dirty = false;
                    state.error = None;
                }
                Err(e) => state.error = Some(format!("{}: {e}", tr("保存失败", "Save failed"))),
            }
            return;
        }
    }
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

fn start_image_pick(ctx: &egui::Context, state: &mut StickyUiState) {
    if state.image_pick_rx.is_some() {
        return;
    }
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

#[cfg(test)]
mod tests {
    use rustick_core::{Note, NoteStore};
    use rustick_store::SqliteStore;
    use uuid::Uuid;

    #[test]
    fn sticky_text_area_uses_the_text_cursor() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 240.0));
        let mut source = "买菜".to_string();
        let edit_id = egui::Id::new("sticky-cursor-test");
        let note_id = Uuid::nil();
        let hover = egui::pos2(160.0, 120.0);
        let mut icon = egui::CursorIcon::Default;
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(hover)],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        crate::format_bar::show_markdown_editor(
                            ui,
                            &mut source,
                            crate::format_bar::MdEditor {
                                edit_id,
                                part_index: 0,
                                ink: egui::Color32::BLACK,
                                rows: 8,
                                min_size: Some(egui::vec2(ui.available_width(), 160.0)),
                                hint: None,
                                interactive: true,
                                margin: egui::Margin::symmetric(16, 8),
                            },
                        );
                        // sticky 在正文之后登记缩放热区，这里按同样顺序检查光标。
                        super::show_resize_handles(ui, ctx, note_id, false, egui::Color32::BLACK);
                        icon = ui.ctx().output(|o| o.cursor_icon);
                    });
                },
            );
        }
        assert_eq!(icon, egui::CursorIcon::Text);

        let sticky_view = egui::ViewportId::from_hash_of("sticky-cursor-viewport");
        let mut viewport_icon = egui::CursorIcon::Default;
        for _ in 0..3 {
            let mut viewports = egui::ViewportIdMap::default();
            viewports.insert(
                sticky_view,
                egui::ViewportInfo {
                    parent: Some(egui::ViewportId::ROOT),
                    ..Default::default()
                },
            );
            let _ = ctx.run(
                egui::RawInput {
                    viewport_id: sticky_view,
                    viewports,
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(hover)],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        source = "买菜".to_string();
                        crate::format_bar::show_markdown_editor(
                            ui,
                            &mut source,
                            crate::format_bar::MdEditor {
                                edit_id,
                                part_index: 0,
                                ink: egui::Color32::BLACK,
                                rows: 8,
                                min_size: Some(egui::vec2(ui.available_width(), 160.0)),
                                hint: None,
                                interactive: true,
                                margin: egui::Margin::symmetric(16, 8),
                            },
                        );
                        super::show_resize_handles(ui, ctx, note_id, false, egui::Color32::BLACK);
                        viewport_icon = ui.ctx().output(|o| o.cursor_icon);
                    });
                },
            );
        }
        assert_eq!(viewport_icon, egui::CursorIcon::Text);

        let mut layout_icon = egui::CursorIcon::Default;
        let text_hover = egui::pos2(160.0, 140.0);
        for _ in 0..4 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(text_hover)],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
                        source = "买菜".to_string();
                        egui::ScrollArea::vertical()
                            .id_salt("sticky-cursor-body")
                            .auto_shrink([false, false])
                            .max_height(ui.available_height().max(72.0))
                            .show(ui, |ui| {
                                crate::format_bar::show_markdown_editor(
                                    ui,
                                    &mut source,
                                    crate::format_bar::MdEditor {
                                        edit_id,
                                        part_index: 0,
                                        ink: egui::Color32::BLACK,
                                        rows: 8,
                                        min_size: Some(egui::vec2(ui.available_width(), 160.0)),
                                        hint: None,
                                        interactive: true,
                                        margin: egui::Margin::symmetric(16, 8),
                                    },
                                );
                            });
                        super::show_resize_handles(ui, ctx, note_id, false, egui::Color32::BLACK);
                        layout_icon = ui.ctx().output(|o| o.cursor_icon);
                    });
                },
            );
        }
        assert_eq!(layout_icon, egui::CursorIcon::Text);

        source = "- [ ] 买菜".to_string();
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(hover)],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        crate::format_bar::show_markdown_editor(
                            ui,
                            &mut source,
                            crate::format_bar::MdEditor {
                                edit_id,
                                part_index: 0,
                                ink: egui::Color32::BLACK,
                                rows: 8,
                                min_size: Some(egui::vec2(ui.available_width(), 160.0)),
                                hint: None,
                                interactive: true,
                                margin: egui::Margin::symmetric(16, 8),
                            },
                        );
                        super::show_resize_handles(ui, ctx, note_id, false, egui::Color32::BLACK);
                        icon = ui.ctx().output(|o| o.cursor_icon);
                    });
                },
            );
        }
        assert_eq!(icon, egui::CursorIcon::Text);
    }

    #[test]
    fn saving_over_a_synced_change_keeps_both_versions() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(&dir.path().join("t.db")).unwrap();
        let mut note = Note::new("会议");
        note.body = "初稿".into();
        store.upsert_note(&note).unwrap();
        let mut state = super::StickyUiState::from_note(note.clone());

        // 便签开着时，后台同步把别的设备的修改写进了库。
        note.body = "远端修改".into();
        note.touch();
        store.upsert_note(&note).unwrap();
        state.note.body = "本地修改".into();
        state.dirty = true;
        super::flush_note(&store, &mut state);

        assert!(!state.dirty);
        assert_eq!(state.note.body, "远端修改");
        let bodies: Vec<_> = store.list_notes().unwrap().into_iter().map(|n| n.body).collect();
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        assert!(bodies.contains(&"远端修改".to_string()), "{bodies:?}");
        assert!(bodies.contains(&"本地修改".to_string()), "{bodies:?}");

        state.note.body = "继续编辑".into();
        super::flush_note(&store, &mut state);
        assert_eq!(store.get_note(note.id).unwrap().unwrap().body, "继续编辑");
        assert_eq!(store.list_notes().unwrap().len(), 2);
    }
}
