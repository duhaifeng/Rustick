//! 选中正文后出现的悬浮字体样式栏，以及 Markdown 所见即所得输入框。

use egui::ecolor::Hsva;
use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Id, Margin, Pos2, Rect, Sense, Shadow, Stroke,
    Ui, Vec2,
};

use crate::i18n::tr;
use crate::md;
use crate::sticky::custom_color_picker;
use crate::theme;

const PRESET_COLORS: [[u8; 3]; 6] = [
    [0x2D, 0x2A, 0x24],
    [0xC9, 0x3A, 0x2E],
    [0xD0, 0x7A, 0x1A],
    [0x2F, 0x8A, 0x4E],
    [0x2B, 0x6C, 0xB0],
    [0x7A, 0x4E, 0xA3],
];
const TEXT_COLOR_ICON: [u8; 3] = [0xC9, 0x3A, 0x2E];
const PRESET_BACKGROUNDS: [[u8; 3]; 7] = [
    [0xF6, 0xE3, 0x8A],
    [0xF3, 0xC9, 0x8A],
    [0xF0, 0xC2, 0xBE],
    [0xC9, 0xE4, 0xC5],
    [0xC5, 0xDC, 0xF0],
    [0xDD, 0xD0, 0xEE],
    [0xE8, 0xE2, 0xD6],
];
const HEADING_MENU_WIDTH: f32 = 104.0;
const COLOR_MENU_WIDTH: f32 = 226.0;
const BACKGROUND_MENU_WIDTH: f32 = 256.0;

fn background_shortcuts() -> [Option<[u8; 3]>; 8] {
    let mut shortcuts = [None; 8];
    for (index, rgb) in PRESET_BACKGROUNDS.iter().enumerate() {
        shortcuts[index + 1] = Some(*rgb);
    }
    shortcuts
}

#[derive(Clone, Debug)]
pub struct SavedSelection {
    pub edit_id: Id,
    pub part_index: usize,
    pub start: usize,
    pub end: usize,
    pub rect: Rect,
}

pub struct FormatBarState {
    pub saved: Option<SavedSelection>,
    color_open: bool,
    bg_open: bool,
    heading_open: bool,
    /// 刚打开菜单的这一帧，点击还落在按钮上，不能当成点到菜单外面。
    menu_just_opened: bool,
    picker_hsva: Hsva,
}

impl FormatBarState {
    pub fn new() -> Self {
        Self {
            saved: None,
            color_open: false,
            bg_open: false,
            heading_open: false,
            menu_just_opened: false,
            picker_hsva: Hsva::from_srgb([0xC2, 0x48, 0x42]),
        }
    }
}

pub struct MdEditorOut {
    pub changed: bool,
    pub focused: bool,
    pub visible_cursor: usize,
    pub selection: Option<SavedSelection>,
}

pub fn show_markdown_editor(
    ui: &mut Ui,
    edit_id: Id,
    part_index: usize,
    source: &mut String,
    ink: Color32,
    rows: usize,
    min_size: Option<Vec2>,
    hint: Option<&str>,
    interactive: bool,
    margin: Margin,
) -> MdEditorOut {
    let parsed = md::parse(source);
    let mut visible = parsed.visible.clone();
    let source_snapshot = source.clone();
    let mut edit = egui::TextEdit::multiline(&mut visible)
        .id(edit_id)
        .frame(false)
        .text_color(ink)
        .font(theme::note_text())
        .desired_width(f32::INFINITY)
        .desired_rows(rows)
        .interactive(interactive)
        .margin(margin);
    if let Some(size) = min_size {
        edit = edit.min_size(size);
    }
    if let Some(hint) = hint {
        edit = edit.hint_text(hint);
    }
    let mut layouter = |ui: &egui::Ui, text: &str, wrap_width: f32| {
        let view = if text == parsed.visible {
            parsed.clone()
        } else {
            md::parse(&md::replace_visible(&source_snapshot, text))
        };
        theme::layout_visible(ui, &view, wrap_width, ink)
    };
    let output = edit.layouter(&mut layouter).show(ui);
    let mut changed = false;
    if output.response.changed() && visible != parsed.visible {
        *source = md::replace_visible(source, &visible);
        changed = true;
    }
    if interactive && output.response.clicked() {
        if let Some(range) = output.cursor_range {
            if let Some(next) = md::toggle_todo_check(source, range.primary.ccursor.index) {
                *source = next;
                changed = true;
            }
        }
    }
    if interactive && output.response.has_focus() {
        let before = source.clone();
        apply_shortcuts(ui, source, 0, &output);
        if *source != before {
            changed = true;
        }
    }
    let visible_cursor = output
        .cursor_range
        .map(|range| range.primary.ccursor.index)
        .or_else(|| {
            egui::TextEdit::load_state(ui.ctx(), edit_id)
                .and_then(|state| state.cursor.char_range())
                .map(|range| range.primary.index)
        })
        .unwrap_or(visible.chars().count());
    let mut selection = None;
    if interactive {
        if let Some(range) = output.cursor_range {
            let sorted = range.as_sorted_char_range();
            if sorted.start != sorted.end {
                let a = output.galley.pos_from_cursor(&range.primary);
                let b = output.galley.pos_from_cursor(&range.secondary);
                selection = Some(SavedSelection {
                    edit_id,
                    part_index,
                    start: sorted.start,
                    end: sorted.end,
                    rect: a.union(b).translate(output.galley_pos.to_vec2()),
                });
            }
        }
    }
    MdEditorOut {
        changed,
        focused: output.response.has_focus(),
        visible_cursor,
        selection,
    }
}

fn apply_shortcuts(
    ui: &Ui,
    source: &mut String,
    _cursor: usize,
    output: &egui::text_edit::TextEditOutput,
) {
    let Some(range) = output.cursor_range else {
        return;
    };
    let sorted = range.as_sorted_char_range();
    if sorted.start == sorted.end {
        return;
    }
    let (cmd, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    if !cmd {
        return;
    }
    if ui.input(|i| i.key_pressed(egui::Key::B)) {
        *source = md::toggle_bold(source, sorted.start, sorted.end);
    } else if ui.input(|i| i.key_pressed(egui::Key::I)) {
        *source = md::toggle_italic(source, sorted.start, sorted.end);
    } else if shift && ui.input(|i| i.key_pressed(egui::Key::X)) {
        *source = md::toggle_strike(source, sorted.start, sorted.end);
    }
}

pub fn show_format_bar(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut FormatBarState,
    source: &mut String,
    ink: Color32,
    card: Color32,
    live_selection: Option<SavedSelection>,
) -> bool {
    if let Some(selection) = live_selection.clone() {
        state.saved = Some(selection);
    }
    let Some(saved) = state.saved.clone() else {
        return false;
    };
    if saved.start == saved.end {
        state.saved = None;
        return false;
    }
    // 拖选过程中先收起，避免挡住文字。单击按钮时指针只是按下，不能收起。
    if live_selection.is_some() && ui.input(|i| i.pointer.is_decidedly_dragging()) {
        return false;
    }

    let style = md::selection_style(source, saved.start, saved.end);
    let mut changed = false;
    let bar_pos = Pos2::new(saved.rect.center().x, saved.rect.top() - 8.0);
    let area = egui::Area::new(Id::new(("format-bar", saved.edit_id)))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_BOTTOM)
        .fixed_pos(bar_pos)
        .constrain(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(card)
                .corner_radius(CornerRadius::same(10))
                .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(28)))
                .shadow(Shadow {
                    offset: [0, 8],
                    blur: 20,
                    spread: 0,
                    color: Color32::from_black_alpha(48),
                })
                .inner_margin(Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if color_button(ui).clicked() {
                            state.color_open = !state.color_open;
                            state.bg_open = false;
                            state.heading_open = false;
                            state.menu_just_opened = state.color_open;
                            if let Some(rgb) = style.color {
                                state.picker_hsva = Hsva::from_srgb(rgb);
                            }
                        }
                        if background_button(ui, ink, style.background).clicked() {
                            state.bg_open = !state.bg_open;
                            state.color_open = false;
                            state.heading_open = false;
                            state.menu_just_opened = state.bg_open;
                            if let Some(rgb) = style.background {
                                state.picker_hsva = Hsva::from_srgb(rgb);
                            } else {
                                state.picker_hsva = Hsva::from_srgb(PRESET_BACKGROUNDS[0]);
                            }
                        }
                        if format_button(ui, "B", ink, style.bold, true, false, tr("加粗", "Bold"))
                            .clicked()
                        {
                            *source = md::toggle_bold(source, saved.start, saved.end);
                            changed = true;
                        }
                        if format_button(ui, "I", ink, style.italic, false, true, tr("倾斜", "Italic"))
                            .clicked()
                        {
                            *source = md::toggle_italic(source, saved.start, saved.end);
                            changed = true;
                        }
                        if format_button(
                            ui,
                            "S",
                            ink,
                            style.strike,
                            false,
                            false,
                            tr("删除线", "Strikethrough"),
                        )
                        .clicked()
                        {
                            *source = md::toggle_strike(source, saved.start, saved.end);
                            changed = true;
                        }
                        if list_button(ui, ink, false, style.list == md::ListKind::Bullet).clicked()
                        {
                            *source = md::toggle_unordered(source, saved.start, saved.end);
                            changed = true;
                        }
                        if list_button(
                            ui,
                            ink,
                            true,
                            matches!(style.list, md::ListKind::Number(_)),
                        )
                        .clicked()
                        {
                            *source = md::toggle_ordered(source, saved.start, saved.end);
                            changed = true;
                        }
                        if todo_button(ui, ink, matches!(style.list, md::ListKind::Todo { .. }))
                            .clicked()
                        {
                            *source = md::toggle_todo(source, saved.start, saved.end);
                            changed = true;
                        }
                        let heading_label = if style.heading == 0 {
                            tr("文本", "Text").to_string()
                        } else {
                            format!("H{}", style.heading)
                        };
                        if heading_button(ui, &heading_label, ink, style.heading > 0).clicked() {
                            state.heading_open = !state.heading_open;
                            state.color_open = false;
                            state.bg_open = false;
                            state.menu_just_opened = state.heading_open;
                        }
                    });
                });
        });

    if state.color_open {
        changed |= show_color_menu(
            ui,
            ctx,
            state,
            source,
            &saved,
            ink,
            card,
            area.response.rect,
            false,
        );
    }
    if state.bg_open {
        changed |= show_color_menu(
            ui,
            ctx,
            state,
            source,
            &saved,
            ink,
            card,
            area.response.rect,
            true,
        );
    }
    if state.heading_open {
        changed |= show_heading_menu(ui, ctx, state, source, &saved, ink, card, area.response.rect);
    }

    if changed {
        restore_selection(ctx, &saved);
        state.saved = Some(saved);
    } else if live_selection.is_none()
        && !state.color_open
        && !state.bg_open
        && !state.heading_open
        && ui.input(|i| i.pointer.primary_clicked())
        && !area.response.contains_pointer()
    {
        state.saved = None;
    }
    changed
}

fn restore_selection(ctx: &egui::Context, saved: &SavedSelection) {
    if let Some(mut edit) = egui::TextEdit::load_state(ctx, saved.edit_id) {
        edit.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(saved.start),
            egui::text::CCursor::new(saved.end),
        )));
        egui::TextEdit::store_state(ctx, saved.edit_id, edit);
    }
    ctx.memory_mut(|mem| mem.request_focus(saved.edit_id));
}

fn format_button(
    ui: &mut Ui,
    label: &str,
    ink: Color32,
    active: bool,
    bold: bool,
    _italic: bool,
    tip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    if active || resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(7),
            Color32::from_black_alpha(if active { 28 } else { 16 }),
        );
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        if bold {
            theme::bold(14.0)
        } else {
            FontId::proportional(14.0)
        },
        ink,
    );
    resp.on_hover_text(tip)
}

fn color_button(ui: &mut Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect.shrink(1.0), CornerRadius::same(7), Color32::from_black_alpha(16));
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "A",
        theme::bold(14.0),
        Color32::from_rgb(TEXT_COLOR_ICON[0], TEXT_COLOR_ICON[1], TEXT_COLOR_ICON[2]),
    );
    resp.on_hover_text(tr("字体颜色", "Font color"))
}

fn background_button(ui: &mut Ui, ink: Color32, color: Option<[u8; 3]>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect.shrink(1.0), CornerRadius::same(7), Color32::from_black_alpha(16));
    }
    let mark = Rect::from_center_size(rect.center(), Vec2::new(16.0, 16.0));
    let fill = color
        .map(|rgb| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
        .unwrap_or(Color32::from_rgb(
            PRESET_BACKGROUNDS[0][0],
            PRESET_BACKGROUNDS[0][1],
            PRESET_BACKGROUNDS[0][2],
        ));
    ui.painter()
        .rect_filled(mark, CornerRadius::same(3), fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "A",
        theme::bold(14.0),
        ink,
    );
    resp.on_hover_text(tr("背景色", "Background"))
}

fn list_button(ui: &mut Ui, ink: Color32, ordered: bool, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    if active || resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(7),
            Color32::from_black_alpha(if active { 28 } else { 16 }),
        );
    }
    let stroke = Stroke::new(1.4_f32, ink);
    let left = rect.left() + 7.0;
    for (i, y) in [9.0, 14.0, 19.0].into_iter().enumerate() {
        let cy = rect.top() + y;
        if ordered {
            ui.painter().text(
                Pos2::new(left + 1.0, cy),
                Align2::CENTER_CENTER,
                format!("{}", i + 1),
                FontId::proportional(8.0),
                ink,
            );
        } else {
            ui.painter().circle_filled(Pos2::new(left + 1.0, cy), 1.5, ink);
        }
        ui.painter()
            .line_segment([Pos2::new(left + 6.0, cy), Pos2::new(rect.right() - 7.0, cy)], stroke);
    }
    resp.on_hover_text(if ordered {
        tr("有序列表", "Numbered list")
    } else {
        tr("无序列表", "Bulleted list")
    })
}

fn todo_button(ui: &mut Ui, ink: Color32, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    if active || resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(7),
            Color32::from_black_alpha(if active { 28 } else { 16 }),
        );
    }
    let stroke = Stroke::new(1.4_f32, ink);
    let left = rect.left() + 6.5;
    for y in [9.0, 14.0, 19.0] {
        let cy = rect.top() + y;
        let box_rect = Rect::from_center_size(Pos2::new(left + 1.5, cy), Vec2::splat(5.0));
        ui.painter().rect_stroke(
            box_rect,
            CornerRadius::same(1),
            stroke,
            egui::StrokeKind::Inside,
        );
        ui.painter()
            .line_segment([Pos2::new(left + 7.0, cy), Pos2::new(rect.right() - 6.5, cy)], stroke);
    }
    resp.on_hover_text(tr("待办列表", "Todo list"))
}

fn heading_button(ui: &mut Ui, label: &str, ink: Color32, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(44.0, 28.0), Sense::click());
    if active || resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(7),
            Color32::from_black_alpha(if active { 28 } else { 16 }),
        );
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        ink,
    );
    resp.on_hover_text(tr("标题", "Heading"))
}

fn show_color_menu(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut FormatBarState,
    source: &mut String,
    saved: &SavedSelection,
    ink: Color32,
    card: Color32,
    bar: Rect,
    background: bool,
) -> bool {
    let mut changed = false;
    let area_id = if background {
        "format-background"
    } else {
        "format-color"
    };
    let menu_width = if background {
        BACKGROUND_MENU_WIDTH
    } else {
        COLOR_MENU_WIDTH
    };
    let area = egui::Area::new(Id::new((area_id, saved.edit_id)))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(bar.center_bottom() + Vec2::new(0.0, 4.0))
        .constrain(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(card)
                .corner_radius(CornerRadius::same(12))
                .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(28)))
                .shadow(Shadow {
                    offset: [0, 10],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(48),
                })
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_min_width(menu_width);
                    ui.set_max_width(menu_width);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if background {
                            for shortcut in background_shortcuts() {
                                let (rect, resp) =
                                    ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                                let resp = match shortcut {
                                    None => {
                                        ui.painter().circle_filled(
                                            rect.center(),
                                            8.0,
                                            Color32::WHITE,
                                        );
                                        ui.painter().circle_stroke(
                                            rect.center(),
                                            8.0,
                                            Stroke::new(1.2_f32, Color32::from_black_alpha(70)),
                                        );
                                        ui.painter().line_segment(
                                            [
                                                rect.center() + Vec2::new(-5.0, 5.0),
                                                rect.center() + Vec2::new(5.0, -5.0),
                                            ],
                                            Stroke::new(1.4_f32, Color32::from_rgb(0xC9, 0x3A, 0x2E)),
                                        );
                                        resp.on_hover_text(tr("无背景色", "No background"))
                                    }
                                    Some(rgb) => {
                                        ui.painter().circle_filled(
                                            rect.center(),
                                            8.0,
                                            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                        );
                                        resp
                                    }
                                };
                                if resp.clicked() {
                                    *source = md::set_background(
                                        source,
                                        saved.start,
                                        saved.end,
                                        shortcut,
                                    );
                                    changed = true;
                                    state.color_open = false;
                                    state.bg_open = false;
                                }
                            }
                        } else {
                            for rgb in PRESET_COLORS {
                                let (rect, resp) =
                                    ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                                ui.painter().circle_filled(
                                    rect.center(),
                                    8.0,
                                    Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                );
                                if resp.clicked() {
                                    *source =
                                        md::set_color(source, saved.start, saved.end, Some(rgb));
                                    changed = true;
                                    state.color_open = false;
                                    state.bg_open = false;
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    let clear_label = if background {
                        tr("清除背景色", "Clear background")
                    } else {
                        tr("清除颜色", "Clear color")
                    };
                    if ui
                        .add(egui::Button::new(clear_label).frame(false))
                        .clicked()
                    {
                        *source = if background {
                            md::set_background(source, saved.start, saved.end, None)
                        } else {
                            md::set_color(source, saved.start, saved.end, None)
                        };
                        changed = true;
                        state.color_open = false;
                        state.bg_open = false;
                    }
                    ui.add_space(6.0);
                    if custom_color_picker(ui, &mut state.picker_hsva) {
                        let rgb = state.picker_hsva.to_srgb();
                        *source = if background {
                            md::set_background(source, saved.start, saved.end, Some(rgb))
                        } else {
                            md::set_color(source, saved.start, saved.end, Some(rgb))
                        };
                        changed = true;
                    }
                    let _ = ink;
                });
        });
    if state.menu_just_opened {
        state.menu_just_opened = false;
    } else if ui.input(|i| i.key_pressed(egui::Key::Escape))
        || (area.response.clicked_elsewhere() && !ui.input(|i| i.pointer.primary_down()))
    {
        if !changed {
            state.color_open = false;
            state.bg_open = false;
        }
    }
    changed
}

fn show_heading_menu(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut FormatBarState,
    source: &mut String,
    saved: &SavedSelection,
    ink: Color32,
    card: Color32,
    bar: Rect,
) -> bool {
    let mut changed = false;
    let area = egui::Area::new(Id::new(("format-heading", saved.edit_id)))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(bar.center_bottom() + Vec2::new(0.0, 4.0))
        .constrain(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(card)
                .corner_radius(CornerRadius::same(12))
                .stroke(Stroke::new(1.0_f32, Color32::from_black_alpha(28)))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_min_width(HEADING_MENU_WIDTH);
                    ui.set_max_width(HEADING_MENU_WIDTH);
                    let current = md::selection_style(source, saved.start, saved.end).heading;
                    if heading_row(ui, tr("文本", "Text"), ink, current == 0).clicked() {
                        *source = md::set_heading(source, saved.start, saved.end, 0);
                        changed = true;
                        state.heading_open = false;
                    }
                    for level in 1..=6 {
                        let label = format!("{} {level}", tr("标题", "Heading"));
                        if heading_row(ui, &label, ink, current == level).clicked() {
                            *source = md::set_heading(source, saved.start, saved.end, level);
                            changed = true;
                            state.heading_open = false;
                        }
                    }
                });
        });
    if state.menu_just_opened {
        state.menu_just_opened = false;
    } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) || area.response.clicked_elsewhere() {
        if !changed {
            state.heading_open = false;
        }
    }
    changed
}

fn heading_row(ui: &mut Ui, label: &str, ink: Color32, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(HEADING_MENU_WIDTH, 28.0), Sense::click());
    if active || resp.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(7),
            Color32::from_black_alpha(if active { 28 } else { 16 }),
        );
    }
    ui.painter().text(
        rect.left_center() + Vec2::new(8.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        ink,
    );
    resp
}

/// 按 Markdown 源记录撤销。样式变化不一定改可见文字，不能只靠输入框自己的撤销栈。
#[derive(Clone, Default)]
struct SourceHistory {
    undo: Vec<String>,
    redo: Vec<String>,
    last: Option<String>,
}

impl SourceHistory {
    fn observe(&mut self, source: &str) {
        let Some(last) = self.last.as_ref() else {
            self.last = Some(source.to_string());
            return;
        };
        if last == source {
            return;
        }
        self.undo.push(last.clone());
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last = Some(source.to_string());
    }

    fn undo(&mut self, source: &mut String) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        self.redo.push(source.clone());
        *source = prev.clone();
        self.last = Some(prev);
        true
    }

    fn redo(&mut self, source: &mut String) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(source.clone());
        *source = next.clone();
        self.last = Some(next);
        true
    }
}

fn history_id(edit_id: Id) -> Id {
    edit_id.with("md-history")
}

fn with_history<R>(ctx: &egui::Context, edit_id: Id, f: impl FnOnce(&mut SourceHistory) -> R) -> R {
    ctx.data_mut(|data| {
        let history = data.get_temp_mut_or_default::<SourceHistory>(history_id(edit_id));
        f(history)
    })
}

fn apply_history_shortcuts(ui: &mut Ui, edit_id: Id, source: &mut String) -> bool {
    let redo = ui.input_mut(|input| {
        input.consume_shortcut(&egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Z,
        )) || input.consume_shortcut(&egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND,
            egui::Key::Y,
        ))
    });
    let undo = !redo
        && ui.input_mut(|input| {
            input.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::Z,
            ))
        });
    if !undo && !redo {
        return false;
    }
    if undo {
        undo_note_body(ui.ctx(), edit_id, source)
    } else {
        redo_note_body(ui.ctx(), edit_id, source)
    }
}

/// 按整篇 Markdown 记录撤销。图片不属于某一段可见文字，删图后输入框也可能失焦。
pub(crate) fn observe_note_body(ctx: &egui::Context, history_key: Id, body: &str) {
    with_history(ctx, history_key, |history| history.observe(body));
}

pub(crate) fn undo_note_body(ctx: &egui::Context, history_key: Id, body: &mut String) -> bool {
    with_history(ctx, history_key, |history| history.undo(body))
}

pub(crate) fn redo_note_body(ctx: &egui::Context, history_key: Id, body: &mut String) -> bool {
    with_history(ctx, history_key, |history| history.redo(body))
}

pub(crate) fn apply_note_body_history_shortcuts(
    ui: &mut Ui,
    history_key: Id,
    body: &mut String,
) -> bool {
    apply_history_shortcuts(ui, history_key, body)
}

pub(crate) fn note_body_history_texts(ctx: &egui::Context, history_key: Id) -> Vec<String> {
    with_history(ctx, history_key, |history| {
        let mut texts = history.undo.clone();
        texts.extend(history.redo.iter().cloned());
        if let Some(last) = &history.last {
            texts.push(last.clone());
        }
        texts
    })
}

#[cfg(test)]
mod tests {
    use super::{
        background_shortcuts, observe_note_body, redo_note_body, undo_note_body, SourceHistory,
        PRESET_BACKGROUNDS, PRESET_COLORS,
    };

    #[test]
    fn background_shortcuts_start_with_no_background() {
        let shortcuts = background_shortcuts();
        assert_eq!(shortcuts[0], None);
        assert_eq!(shortcuts[1], Some(PRESET_BACKGROUNDS[0]));
        assert_eq!(shortcuts.len(), PRESET_BACKGROUNDS.len() + 1);
    }

    #[test]
    fn preset_text_colors_start_with_black_and_drop_brick_red() {
        assert_eq!(PRESET_COLORS[0], [0x2D, 0x2A, 0x24]);
        assert_eq!(PRESET_COLORS[1], [0xC9, 0x3A, 0x2E]);
        assert!(!PRESET_COLORS.contains(&[0xC2, 0x48, 0x42]));
        assert!(!PRESET_COLORS.contains(&[0xFF, 0x00, 0x00]));
    }

    #[test]
    fn undo_restores_source_after_format_only_change() {
        let mut history = SourceHistory::default();
        history.observe("标题");
        history.observe("# 标题");
        let mut source = "# 标题".to_string();
        assert!(history.undo(&mut source));
        assert_eq!(source, "标题");
        assert!(history.redo(&mut source));
        assert_eq!(source, "# 标题");
    }

    #[test]
    fn undo_walks_back_through_typing() {
        let mut history = SourceHistory::default();
        history.observe("");
        history.observe("a");
        history.observe("ab");
        let mut source = "ab".to_string();
        assert!(history.undo(&mut source));
        assert_eq!(source, "a");
        assert!(history.undo(&mut source));
        assert_eq!(source, "");
        assert!(!history.undo(&mut source));
    }

    #[test]
    fn undo_restores_note_body_after_image_markdown_removed() {
        let ctx = egui::Context::default();
        let history_id = egui::Id::new("test-note-body");
        let with_image =
            "上文\n![a.png](attachment://00000000-0000-0000-0000-000000000000)\n下文".to_string();
        observe_note_body(&ctx, history_id, &with_image);
        let mut body = "上文\n下文".to_string();
        observe_note_body(&ctx, history_id, &body);
        assert!(undo_note_body(&ctx, history_id, &mut body));
        assert_eq!(body, with_image);
        assert!(redo_note_body(&ctx, history_id, &mut body));
        assert_eq!(body, "上文\n下文");
    }
}
