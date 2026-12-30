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
// 图标字体里的字形，字体见 rustick-app/src/theme.rs icon
pub(crate) const ICON_BOLD: &str = "\u{E5BE}";
pub(crate) const ICON_ITALIC: &str = "\u{E5C0}";
pub(crate) const ICON_STRIKE: &str = "\u{E5C2}";
pub(crate) const ICON_BULLETS: &str = "\u{E2F2}";
pub(crate) const ICON_NUMBERS: &str = "\u{E2F6}";
pub(crate) const ICON_TODO: &str = "\u{EADC}";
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

/// 一段正文输入框的位置和外观。
#[derive(Clone, Copy)]
pub struct MdEditor<'a> {
    pub edit_id: Id,
    /// 在整篇正文里是第几段，图片前后各算一段。
    pub part_index: usize,
    pub ink: Color32,
    pub rows: usize,
    pub min_size: Option<Vec2>,
    pub hint: Option<&'a str>,
    pub interactive: bool,
    pub margin: Margin,
}

pub fn show_markdown_editor(ui: &mut Ui, source: &mut String, editor: MdEditor) -> MdEditorOut {
    let MdEditor {
        edit_id,
        part_index,
        ink,
        rows,
        min_size,
        hint,
        interactive,
        margin,
    } = editor;
    let mut changed = false;
    // 勾选框后面退格时，输入框只会删掉标记字符，列表样式还会把勾选框写回来。
    if interactive && ui.memory(|mem| mem.has_focus(edit_id)) {
        let cursor = egui::TextEdit::load_state(ui.ctx(), edit_id)
            .and_then(|state| state.cursor.char_range())
            .filter(|range| range.primary.index == range.secondary.index)
            .map(|range| range.primary.index);
        if let Some(cursor) = cursor {
            if ui.input(|i| i.key_pressed(egui::Key::Backspace)) {
                // rustick-app/src/md.rs backspace_todo_marker
                if let Some((next, new_cursor)) = md::backspace_todo_marker(source, cursor) {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace));
                    *source = next;
                    changed = true;
                    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(
                                egui::text::CCursor::new(new_cursor),
                            )));
                        egui::TextEdit::store_state(ui.ctx(), edit_id, state);
                    }
                }
            }
        }
    }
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
    // 组字中的拼音会被文本框标成选区，这里改成淡底色，看起来更像未上屏文字。
    let previous_selection = ui.visuals().selection;
    if crate::sticky::ime_composing(ui.ctx()) {
        let visuals = ui.visuals_mut();
        visuals.selection.bg_fill = ink.gamma_multiply(0.10);
        visuals.selection.stroke = egui::Stroke::new(1.0_f32, ink.gamma_multiply(0.45));
    }
    let mut output = edit.layouter(&mut layouter).show(ui);
    ui.visuals_mut().selection = previous_selection;
    if interactive && output.response.double_clicked() {
        // rustick-app/src/format_bar.rs clamp_double_click_selection_to_row
        if let Some(range) = clamp_double_click_selection_to_row(ui, edit_id, &output) {
            output.cursor_range = Some(range);
        }
    }
    if output.response.changed() && visible != parsed.visible {
        *source = md::replace_visible(source, &visible);
        changed = true;
    }
    if interactive {
        if let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) {
            let open = theme::TODO_OPEN.chars().next();
            let done = theme::TODO_DONE.chars().next();
            let over_box = output.galley.rows.iter().any(|row| {
                row.glyphs.iter().any(|glyph| {
                    (Some(glyph.chr) == open || Some(glyph.chr) == done)
                        && Rect::from_min_size(
                            output.galley_pos + glyph.pos.to_vec2() + glyph.uv_rect.offset,
                            glyph.uv_rect.size,
                        )
                        .contains(pointer)
                })
            });
            if over_box {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
            }
        }
    }
    if interactive && output.response.clicked() {
        if let Some(range) = output.cursor_range {
            if let Some(next) = md::toggle_todo_check(source, range.primary.ccursor.index) {
                *source = next;
                changed = true;
            }
        }
    }
    let composing = crate::sticky::ime_composing(ui.ctx());
    if interactive && output.response.has_focus() && !composing {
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
    if interactive && !composing {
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

/// egui 只把 ASCII 字母数字当成单词，汉字和换行会连成一片。双击后把选区收回到点击所在的那一行。
fn clamp_double_click_selection_to_row(
    ui: &Ui,
    edit_id: Id,
    output: &egui::text_edit::TextEditOutput,
) -> Option<egui::text::CursorRange> {
    let pointer = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()))?;
    let cursor = output.galley.cursor_from_pos(pointer - output.galley_pos);
    let mut row_start = 0usize;
    for (index, row) in output.galley.rows.iter().enumerate() {
        let row_end = row_start + row.char_count_excluding_newline();
        if index == cursor.rcursor.row {
            let range = output.cursor_range?;
            let sorted = range.as_sorted_char_range();
            let start = sorted.start.max(row_start);
            let end = sorted.end.min(row_end);
            if start == sorted.start && end == sorted.end {
                return None;
            }
            let clamped = egui::text::CCursorRange::two(
                egui::text::CCursor::new(start),
                egui::text::CCursor::new(end),
            );
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
                state.cursor.set_char_range(Some(clamped));
                egui::TextEdit::store_state(ui.ctx(), edit_id, state);
            }
            return Some(egui::text::CursorRange {
                primary: output.galley.from_ccursor(clamped.primary),
                secondary: output.galley.from_ccursor(clamped.secondary),
            });
        }
        row_start += row.char_count_including_newline();
    }
    None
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

/// 样式栏和它的菜单共用的文字色、底色。
#[derive(Clone, Copy)]
pub struct BarColors {
    pub ink: Color32,
    pub card: Color32,
}

pub fn show_format_bar(
    ui: &mut Ui,
    state: &mut FormatBarState,
    source: &mut String,
    colors: BarColors,
    live_selection: Option<SavedSelection>,
) -> bool {
    let ctx = &ui.ctx().clone();
    let BarColors { ink, card } = colors;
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
    let mut heading_x = egui::Rangef::NOTHING;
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
                        let bullets = style.list == md::ListKind::Bullet;
                        let numbers = matches!(style.list, md::ListKind::Number(_));
                        let todo = matches!(style.list, md::ListKind::Todo { .. });
                        if icon_button(ui, ICON_BOLD, ink, style.bold, tr("加粗", "Bold")).clicked()
                        {
                            *source = md::toggle_bold(source, saved.start, saved.end);
                            changed = true;
                        }
                        if icon_button(ui, ICON_ITALIC, ink, style.italic, tr("倾斜", "Italic"))
                            .clicked()
                        {
                            *source = md::toggle_italic(source, saved.start, saved.end);
                            changed = true;
                        }
                        if icon_button(
                            ui,
                            ICON_STRIKE,
                            ink,
                            style.strike,
                            tr("删除线", "Strikethrough"),
                        )
                        .clicked()
                        {
                            *source = md::toggle_strike(source, saved.start, saved.end);
                            changed = true;
                        }
                        if icon_button(
                            ui,
                            ICON_BULLETS,
                            ink,
                            bullets,
                            tr("无序列表", "Bulleted list"),
                        )
                        .clicked()
                        {
                            *source = md::toggle_unordered(source, saved.start, saved.end);
                            changed = true;
                        }
                        if icon_button(
                            ui,
                            ICON_NUMBERS,
                            ink,
                            numbers,
                            tr("有序列表", "Numbered list"),
                        )
                        .clicked()
                        {
                            *source = md::toggle_ordered(source, saved.start, saved.end);
                            changed = true;
                        }
                        if icon_button(ui, ICON_TODO, ink, todo, tr("待办列表", "Todo list"))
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
                        let heading = heading_button(ui, &heading_label, ink, style.heading > 0);
                        heading_x = heading.rect.x_range();
                        if heading.clicked() {
                            state.heading_open = !state.heading_open;
                            state.color_open = false;
                            state.bg_open = false;
                            state.menu_just_opened = state.heading_open;
                        }
                    });
                });
        });

    if state.color_open || state.bg_open {
        changed |= show_color_menu(ui, state, source, card, area.response.rect);
    }
    if state.heading_open {
        // 横向对齐标题按钮，纵向贴着样式栏底边。
        let anchor = Rect::from_x_y_ranges(heading_x, area.response.rect.y_range());
        changed |= show_heading_menu(ui, state, source, colors, anchor);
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
        edit.cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(saved.start),
                egui::text::CCursor::new(saved.end),
            )));
        egui::TextEdit::store_state(ctx, saved.edit_id, edit);
    }
    ctx.memory_mut(|mem| mem.request_focus(saved.edit_id));
}

fn icon_button(ui: &mut Ui, icon: &str, ink: Color32, active: bool, tip: &str) -> egui::Response {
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
        icon,
        theme::icon(17.0),
        ink,
    );
    resp.on_hover_text(tip)
}

fn color_button(ui: &mut Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(7),
            Color32::from_black_alpha(16),
        );
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "A",
        FontId::proportional(15.0),
        Color32::from_rgb(TEXT_COLOR_ICON[0], TEXT_COLOR_ICON[1], TEXT_COLOR_ICON[2]),
    );
    resp.on_hover_text(tr("字体颜色", "Font color"))
}

fn background_button(ui: &mut Ui, ink: Color32, color: Option<[u8; 3]>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(32.0, 28.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(7),
            Color32::from_black_alpha(16),
        );
    }
    let mark = Rect::from_center_size(rect.center(), Vec2::new(16.0, 16.0));
    let fill = color
        .map(|rgb| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
        .unwrap_or(Color32::from_rgb(
            PRESET_BACKGROUNDS[0][0],
            PRESET_BACKGROUNDS[0][1],
            PRESET_BACKGROUNDS[0][2],
        ));
    ui.painter().rect_filled(mark, CornerRadius::same(3), fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "A",
        FontId::proportional(14.0),
        ink,
    );
    resp.on_hover_text(tr("背景色", "Background"))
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

/// 字体颜色和背景色共用一个菜单，按 `bg_open` 区分。
fn show_color_menu(
    ui: &mut Ui,
    state: &mut FormatBarState,
    source: &mut String,
    card: Color32,
    bar: Rect,
) -> bool {
    let Some(saved) = state.saved.clone() else {
        return false;
    };
    let background = state.bg_open;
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
        .show(ui.ctx(), |ui| {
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
                                            Stroke::new(
                                                1.4_f32,
                                                Color32::from_rgb(0xC9, 0x3A, 0x2E),
                                            ),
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
    state: &mut FormatBarState,
    source: &mut String,
    colors: BarColors,
    bar: Rect,
) -> bool {
    let Some(saved) = state.saved.clone() else {
        return false;
    };
    let BarColors { ink, card } = colors;
    let mut changed = false;
    let area = egui::Area::new(Id::new(("format-heading", saved.edit_id)))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(bar.center_bottom() + Vec2::new(0.0, 4.0))
        .constrain(true)
        .show(ui.ctx(), |ui| {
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
    fn text_area_keeps_the_text_cursor_away_from_todo_boxes() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("test-todo-cursor");
        let mut source = "- [ ] 买菜".to_string();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0));
        let mut box_rect = egui::Rect::NOTHING;
        let mut text_pos = egui::Pos2::ZERO;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let parsed = crate::md::parse(&source);
                    let galley =
                        crate::theme::layout_visible(ui, &parsed, 360.0, egui::Color32::BLACK);
                    let origin = ui.cursor().min + egui::vec2(8.0, 8.0);
                    let glyph = &galley.rows[0].glyphs[0];
                    box_rect = egui::Rect::from_min_size(
                        origin + glyph.pos.to_vec2() + glyph.uv_rect.offset,
                        glyph.uv_rect.size,
                    );
                    let text = &galley.rows[0].glyphs[2];
                    text_pos =
                        origin + text.pos.to_vec2() + egui::vec2(text.advance_width * 0.5, -4.0);
                });
            },
        );

        let mut hover_and_cursor = |pos: egui::Pos2| {
            let mut icon = egui::CursorIcon::Default;
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events: vec![egui::Event::PointerMoved(pos)],
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            super::show_markdown_editor(
                                ui,
                                &mut source,
                                super::MdEditor {
                                    edit_id,
                                    part_index: 0,
                                    ink: egui::Color32::BLACK,
                                    rows: 4,
                                    min_size: Some(egui::vec2(360.0, 120.0)),
                                    hint: None,
                                    interactive: true,
                                    margin: egui::Margin::same(8),
                                },
                            );
                            icon = ui.ctx().output(|o| o.cursor_icon);
                        });
                    },
                );
            }
            icon
        };
        assert_eq!(hover_and_cursor(text_pos), egui::CursorIcon::Text);
        assert_eq!(
            hover_and_cursor(box_rect.center()),
            egui::CursorIcon::Default
        );
        // 正文中间任意一点都应保持文字光标，不能整片都变成箭头。
        assert_eq!(
            hover_and_cursor(egui::pos2(120.0, 28.0)),
            egui::CursorIcon::Text
        );
        let mut bad = Vec::new();
        for x in (20..200).step_by(8) {
            for y in (16..48).step_by(4) {
                let pos = egui::pos2(x as f32, y as f32);
                if box_rect.expand(1.0).contains(pos) {
                    continue;
                }
                let icon = hover_and_cursor(pos);
                if icon != egui::CursorIcon::Text {
                    bad.push((pos, icon));
                }
            }
        }
        assert!(bad.is_empty(), "text cursor lost at {bad:?}");
    }

    #[test]
    fn heading_menu_is_centered_under_its_button() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("test-heading-menu");
        let mut state = super::FormatBarState::new();
        state.saved = Some(super::SavedSelection {
            edit_id,
            part_index: 0,
            start: 0,
            end: 2,
            rect: egui::Rect::from_min_size(egui::pos2(380.0, 200.0), egui::vec2(40.0, 16.0)),
        });
        state.heading_open = true;
        let mut source = "标题".to_string();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    super::show_format_bar(
                        ui,
                        &mut state,
                        &mut source,
                        super::BarColors {
                            ink: egui::Color32::BLACK,
                            card: egui::Color32::WHITE,
                        },
                        None,
                    );
                });
            });
        }
        let area = |name: &str| {
            ctx.memory(|mem| mem.area_rect(egui::Id::new((name, edit_id))))
                .unwrap()
        };
        // 标题按钮排在最后：右侧是内边距 6、边框 1，按钮宽 44。
        let button_center = area("format-bar").right() - 6.0 - 1.0 - 22.0;
        let offset = area("format-heading").center().x - button_center;
        assert!(offset.abs() <= 1.5, "menu is {offset} off the button");
    }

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

    fn run_ime_editor(
        ctx: &egui::Context,
        edit_id: egui::Id,
        source: &mut String,
        events: Vec<egui::Event>,
    ) -> super::MdEditorOut {
        run_editor_frame(ctx, edit_id, source, None, events)
    }

    fn run_editor_frame(
        ctx: &egui::Context,
        edit_id: egui::Id,
        source: &mut String,
        time: Option<f64>,
        events: Vec<egui::Event>,
    ) -> super::MdEditorOut {
        let mut out = None;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                time,
                events,
                focused: true,
                ..Default::default()
            },
            |ctx| {
                crate::sticky::fix_ime_commit(ctx);
                egui::CentralPanel::default().show(ctx, |ui| {
                    out = Some(super::show_markdown_editor(
                        ui,
                        source,
                        super::MdEditor {
                            edit_id,
                            part_index: 0,
                            ink: egui::Color32::BLACK,
                            rows: 4,
                            min_size: Some(egui::vec2(360.0, 120.0)),
                            hint: None,
                            interactive: true,
                            margin: egui::Margin::same(8),
                        },
                    ));
                });
            },
        );
        out.expect("editor output")
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn double_click_editor(
        ctx: &egui::Context,
        edit_id: egui::Id,
        source: &mut String,
        pos: egui::Pos2,
    ) -> super::MdEditorOut {
        ctx.memory_mut(|mem| mem.request_focus(edit_id));
        run_editor_frame(ctx, edit_id, source, Some(0.0), vec![]);
        run_editor_frame(
            ctx,
            edit_id,
            source,
            Some(0.05),
            vec![egui::Event::PointerMoved(pos), pointer_button(pos, true)],
        );
        run_editor_frame(
            ctx,
            edit_id,
            source,
            Some(0.08),
            vec![pointer_button(pos, false)],
        );
        run_editor_frame(
            ctx,
            edit_id,
            source,
            Some(0.12),
            vec![pointer_button(pos, true)],
        );
        run_editor_frame(
            ctx,
            edit_id,
            source,
            Some(0.15),
            vec![pointer_button(pos, false)],
        )
    }

    fn selected_visible_text(source: &str, out: &super::MdEditorOut) -> String {
        let selection = out
            .selection
            .as_ref()
            .expect("double click should select text");
        crate::md::visible_text(source)
            .chars()
            .skip(selection.start)
            .take(selection.end.saturating_sub(selection.start))
            .collect()
    }

    #[test]
    fn ime_preedit_is_not_treated_as_a_text_selection() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("ime-preedit-selection");
        let mut source = String::new();
        ctx.memory_mut(|mem| mem.request_focus(edit_id));
        run_ime_editor(&ctx, edit_id, &mut source, vec![]);
        let out = run_ime_editor(
            &ctx,
            edit_id,
            &mut source,
            vec![
                egui::Event::Ime(egui::ImeEvent::Enabled),
                egui::Event::Ime(egui::ImeEvent::Preedit("nihao".into())),
            ],
        );
        assert_eq!(source, "nihao");
        assert!(
            out.selection.is_none(),
            "composing pinyin should not open the format bar"
        );
    }

    #[test]
    fn ime_cancel_clears_uncommitted_pinyin() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("ime-cancel-pinyin");
        let mut source = String::new();
        ctx.memory_mut(|mem| mem.request_focus(edit_id));
        run_ime_editor(&ctx, edit_id, &mut source, vec![]);
        run_ime_editor(
            &ctx,
            edit_id,
            &mut source,
            vec![
                egui::Event::Ime(egui::ImeEvent::Enabled),
                egui::Event::Ime(egui::ImeEvent::Preedit("nihao".into())),
            ],
        );
        assert_eq!(source, "nihao");
        // macOS 取消组字时，egui-winit 只送 Disabled，不送空 Preedit。
        run_ime_editor(
            &ctx,
            edit_id,
            &mut source,
            vec![egui::Event::Ime(egui::ImeEvent::Disabled)],
        );
        assert_eq!(source, "", "Esc should drop uncommitted pinyin");
    }

    #[test]
    fn mouse_selection_still_opens_format_target() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("ime-real-selection");
        let mut source = "hello".to_string();
        ctx.memory_mut(|mem| mem.request_focus(edit_id));
        run_ime_editor(&ctx, edit_id, &mut source, vec![]);
        if let Some(mut state) = egui::TextEdit::load_state(&ctx, edit_id) {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(5),
                )));
            egui::TextEdit::store_state(&ctx, edit_id, state);
        }
        let out = run_ime_editor(&ctx, edit_id, &mut source, vec![]);
        assert!(
            out.selection
                .as_ref()
                .is_some_and(|selection| selection.start == 0 && selection.end == 5),
            "{:?}",
            out.selection
        );
    }

    #[test]
    fn ime_commit_replaces_pinyin_with_hanzi() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("ime-commit-hanzi");
        let mut source = String::new();
        ctx.memory_mut(|mem| mem.request_focus(edit_id));
        run_ime_editor(&ctx, edit_id, &mut source, vec![]);
        run_ime_editor(
            &ctx,
            edit_id,
            &mut source,
            vec![
                egui::Event::Ime(egui::ImeEvent::Enabled),
                egui::Event::Ime(egui::ImeEvent::Preedit("nihao".into())),
            ],
        );
        run_ime_editor(
            &ctx,
            edit_id,
            &mut source,
            vec![
                egui::Event::Ime(egui::ImeEvent::Disabled),
                egui::Event::Ime(egui::ImeEvent::Commit("你好".into())),
                egui::Event::Ime(egui::ImeEvent::Disabled),
            ],
        );
        assert_eq!(source, "你好");
    }

    #[test]
    fn double_click_chinese_selection_stays_on_one_line() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("double-click-chinese-line");
        let mut source = "第一行中文内容\n第二行也是中文\n第三行继续写".to_string();
        // 点在第一行汉字上。CentralPanel 和输入框各有边距，这个位置落在正文开头附近。
        let out = double_click_editor(&ctx, edit_id, &mut source, egui::pos2(36.0, 28.0));
        let selected = selected_visible_text(&source, &out);
        assert!(
            !selected.contains('\n'),
            "chinese double-click spanned lines: {selected:?}"
        );
        assert!(
            !selected.contains('第') || selected.chars().filter(|ch| *ch == '第').count() == 1,
            "chinese double-click selected more than the current line: {selected:?}"
        );
        assert!(
            selected.contains('一') || selected.contains('行') || selected.contains('中'),
            "click missed the first chinese line: {selected:?}"
        );
        assert!(
            !selected.contains('二') && !selected.contains('三'),
            "chinese double-click leaked into later lines: {selected:?}"
        );
    }

    #[test]
    fn double_click_wrapped_chinese_selection_stays_on_one_row() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("double-click-chinese-wrap");
        let mut source =
            "这是一段没有换行但会在窄便签里自动折行的中文内容用来确认双击不会跨到下一行去"
                .to_string();
        let out = double_click_editor(&ctx, edit_id, &mut source, egui::pos2(36.0, 28.0));
        let selected = selected_visible_text(&source, &out);
        assert!(
            selected.chars().count() < source.chars().count(),
            "wrapped chinese double-click selected the whole paragraph: {selected:?}"
        );
        assert!(
            selected.contains('这') || selected.contains('是') || selected.contains('一'),
            "click missed the first wrapped chinese row: {selected:?}"
        );
        assert!(
            !selected.contains('去'),
            "wrapped chinese double-click reached the last row: {selected:?}"
        );
    }

    #[test]
    fn double_click_english_still_selects_the_word() {
        let ctx = egui::Context::default();
        crate::theme::setup(&ctx);
        let edit_id = egui::Id::new("double-click-english-word");
        let mut source = "hello world\nnext line".to_string();
        let out = double_click_editor(&ctx, edit_id, &mut source, egui::pos2(36.0, 28.0));
        let selected = selected_visible_text(&source, &out);
        assert_eq!(
            selected, "hello",
            "english double-click should still select the word"
        );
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
