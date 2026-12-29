//! 全局外观：字体、配色与控件样式。界面里的颜色都从这里取，避免各处写死后互相打架。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use egui::{
    Color32, CornerRadius, FontData, FontFamily, FontId, Galley, Stroke, SystemTheme,
    TextStyle, Theme, Ui,
};
use rustick_core::{AppSettings, DEFAULT_LINE_HEIGHT};

use crate::i18n::tr;

/// 随主题变化的界面颜色，用 `palette()` 取当前主题的一套。
pub struct Palette {
    /// 侧栏与窗口底色。
    pub bg: Color32,
    pub surface: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub ink: Color32,
    pub muted: Color32,
    /// 强调色用作文字、图标、描边时的版本，保证在底色上看得清。
    pub accent_deep: Color32,
    pub danger: Color32,
    /// 系统标题栏按钮的外观，要和界面一致，否则失焦时看不见。
    pub window: SystemTheme,
}

static LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xF5, 0xF2, 0xEB),
    surface: Color32::from_rgb(0xFF, 0xFE, 0xFB),
    hover: Color32::from_rgb(0xEB, 0xE6, 0xDB),
    border: Color32::from_rgb(0xDD, 0xD7, 0xCA),
    ink: Color32::from_rgb(0x33, 0x2F, 0x28),
    muted: Color32::from_rgb(0x78, 0x71, 0x64),
    accent_deep: Color32::from_rgb(0xB0, 0x74, 0x14),
    danger: Color32::from_rgb(0xC2, 0x48, 0x42),
    window: SystemTheme::Light,
};

static DARK: Palette = Palette {
    bg: Color32::from_rgb(0x23, 0x21, 0x1D),
    surface: Color32::from_rgb(0x2D, 0x2A, 0x26),
    hover: Color32::from_rgb(0x38, 0x34, 0x2E),
    border: Color32::from_rgb(0x4A, 0x45, 0x3C),
    ink: Color32::from_rgb(0xEB, 0xE5, 0xD8),
    muted: Color32::from_rgb(0xA3, 0x9B, 0x8B),
    accent_deep: Color32::from_rgb(0xE8, 0xB0, 0x4E),
    danger: Color32::from_rgb(0xE5, 0x73, 0x6B),
    window: SystemTheme::Dark,
};

static IS_DARK: AtomicBool = AtomicBool::new(false);

pub fn palette() -> &'static Palette {
    if IS_DARK.load(Ordering::Relaxed) {
        &DARK
    } else {
        &LIGHT
    }
}

/// 强调色做底色，两种主题相同；上面的文字固定用深色。
pub const ACCENT: Color32 = Color32::from_rgb(0xF0, 0xB4, 0x4C);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x33, 0x2F, 0x28);

/// macOS 的内容铺到标题栏下面，顶部要给红绿灯按钮留出高度。
pub const TITLEBAR_H: f32 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };
/// 窗口内菜单条高度；macOS 用系统菜单栏，不显示它。
pub const MENU_BAR_H: f32 = 32.0;

/// 字体文件里的一个字面。
struct FontFace {
    path: PathBuf,
    index: u32,
    y_offset: f32,
}

/// 设置里可选的一款字体。
pub struct UiFont {
    /// 英文家族名，写入 `AppSettings::font_family`。
    pub id: String,
    zh_name: String,
    regular: FontFace,
    bold: FontFace,
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub(crate) const TODO_OPEN: &str = "\u{E45E}";
pub(crate) const TODO_DONE: &str = "\u{E186}";
/// 勾选框相对正文字号的大小。
const TODO_SCALE: f32 = 1.1;

/// 工具栏图标字体（Phosphor Regular，MIT 许可见 packaging/phosphor-LICENSE）。
pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// 待办勾选框。同一套图标，上下位置按正文字体调整，见 install_fonts。
pub fn todo_icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("todo-icons".into()))
}

/// 便签正文的字体样式，字号跟随设置。
pub fn note_text() -> TextStyle {
    TextStyle::Name("note".into())
}

fn note_line_scale() -> &'static Mutex<f32> {
    static SCALE: OnceLock<Mutex<f32>> = OnceLock::new();
    SCALE.get_or_init(|| Mutex::new(DEFAULT_LINE_HEIGHT))
}

fn current_line_scale() -> f32 {
    note_line_scale()
        .lock()
        .map(|scale| *scale)
        .unwrap_or(DEFAULT_LINE_HEIGHT)
}

/// 当前正文字号对应的行高，单位是点。
pub fn note_line_height(font_size: f32) -> f32 {
    font_size * current_line_scale()
}

/// 按设置中的行距倍数排版便签正文。`text` 是 Markdown 源，标记不会画出来。
#[cfg_attr(not(test), allow(dead_code))]
pub fn layout_note(ui: &Ui, text: &str, wrap_width: f32, color: Color32) -> Arc<Galley> {
    let view = crate::md::parse(text);
    layout_visible(ui, &view, wrap_width, color)
}

/// 按已经解析好的可见文字和样式排版。
pub fn layout_visible(
    ui: &Ui,
    view: &crate::md::MdView,
    wrap_width: f32,
    color: Color32,
) -> Arc<Galley> {
    let base = note_text().resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    job.break_on_newline = true;
    if view.chars.is_empty() {
        let mut format = egui::TextFormat::simple(base.clone(), color);
        format.line_height = Some(note_line_height(base.size));
        job.append("", 0.0, format);
    } else {
        let mut i = 0;
        let is_box = |k: usize| {
            view.chars[k].style.list_marker && matches!(view.chars[k].ch, '☐' | '☑')
        };
        while i < view.chars.len() {
            let style = view.chars[i].style;
            let mut j = i + 1;
            while j < view.chars.len() && view.chars[j].style == style && !is_box(i) && !is_box(j) {
                j += 1;
            }
            let mut run: String = view.chars[i..j].iter().map(|c| c.ch).collect();
            let size = heading_size(base.size, style.heading);
            let font_id = if style.bold || style.heading > 0 {
                bold(size)
            } else {
                FontId::proportional(size)
            };
            let run_color = style
                .color
                .map(|rgb| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
                .unwrap_or(color);
            let mut format = egui::TextFormat::simple(font_id, run_color);
            // 勾选框换成图标字体，两种状态同宽同高。字符数不变，光标位置不受影响。
            if is_box(i) {
                run = if view.chars[i].ch == '☑' { TODO_DONE } else { TODO_OPEN }.to_string();
                format.font_id = todo_icon(size * TODO_SCALE);
            }
            format.italics = style.italic;
            format.line_height = Some(note_line_height(size));
            if let Some(rgb) = style.background {
                format.background = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            }
            if style.strike {
                format.strikethrough = Stroke::new(1.2_f32, run_color);
            }
            job.append(&run, 0.0, format);
            i = j;
        }
    }
    ui.fonts(|fonts| fonts.layout_job(job))
}

fn heading_size(base: f32, level: u8) -> f32 {
    match level {
        1 => base * 1.55,
        2 => base * 1.38,
        3 => base * 1.24,
        4 => base * 1.14,
        5 => base * 1.06,
        6 => base,
        _ => base,
    }
}

/// 内容铺到标题栏下面后，系统不再处理那一条的拖动，由界面自己发起。
pub fn titlebar_drag(ui: &egui::Ui) {
    if TITLEBAR_H <= 0.0 {
        return;
    }
    let mut strip = ui.ctx().screen_rect();
    strip.max.y = strip.min.y + TITLEBAR_H;
    let resp = ui.interact(strip, egui::Id::new("titlebar-drag"), egui::Sense::drag());
    if resp.drag_started() {
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

/// 各平台自带的中文字体：路径、常规和粗体字面、垂直偏移。取第一个存在的作为默认字体。
const DEFAULT_FONTS: &[(&str, u32, u32, f32)] = &[
    #[cfg(target_os = "macos")]
    ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0, 2, 0.18),
    #[cfg(target_os = "macos")]
    ("/System/Library/Fonts/STHeiti Medium.ttc", 1, 1, 0.0),
    #[cfg(target_os = "linux")]
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0, 0, 0.0),
    #[cfg(target_os = "linux")]
    ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0, 0, 0.0),
    #[cfg(target_os = "windows")]
    ("C:\\Windows\\Fonts\\msyh.ttc", 0, 0, 0.0),
    #[cfg(target_os = "windows")]
    ("C:\\Windows\\Fonts\\simsun.ttc", 0, 0, 0.0),
];

/// 映射字体文件。一个中文字体常有几十 MB，映射后只有用到的部分才占内存。
fn font_bytes(path: &Path) -> Option<&'static [u8]> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, &'static [u8]>>> = OnceLock::new();
    let mut map = CACHE.get_or_init(Default::default).lock().ok()?;
    if let Some(bytes) = map.get(path) {
        return Some(*bytes);
    }
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: 只读映射系统字体文件，程序运行期间不解除映射。
    let bytes: &'static [u8] = Box::leak(Box::new(unsafe { memmap2::Mmap::map(&file) }.ok()?));
    map.insert(path.to_owned(), bytes);
    Some(bytes)
}

/// 系统里已安装、能显示中文的字体，按名称排序。首次调用要扫描磁盘，之后用缓存。
pub fn ui_fonts() -> &'static [UiFont] {
    static FONTS: OnceLock<Vec<UiFont>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let mut families: BTreeMap<&str, Vec<&fontdb::FaceInfo>> = BTreeMap::new();
        for face in db.faces() {
            // 点号开头的是系统内部字体。
            if face.style == fontdb::Style::Normal && !face.families[0].0.starts_with('.') {
                families.entry(&face.families[0].0).or_default().push(face);
            }
        }
        let load = |info: &fontdb::FaceInfo| {
            let path = match &info.source {
                fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path.clone(),
                fontdb::Source::Binary(_) => return None,
            };
            let y_offset = db.with_face_data(info.id, |data, index| {
                let face = ttf_parser::Face::parse(data, index).ok()?;
                // 只收录简体字有轮廓的字体；纯点阵或新格式的字体 egui 画不出来。
                face.glyph_bounding_box(face.glyph_index('签')?)?;
                let bounds = face.glyph_bounding_box(face.glyph_index('国')?)?;
                // 各家字体的行框差别很大，按汉字的实际位置把它移到行框正中。
                let ascent = f32::from(face.ascender());
                let height = ascent - f32::from(face.descender());
                let middle = (f32::from(bounds.y_min) + f32::from(bounds.y_max)) / 2.0;
                Some(((height + f32::from(face.line_gap())) / 2.0 - ascent + middle) / height)
            })??;
            Some(FontFace {
                path,
                index: info.index,
                y_offset,
            })
        };
        // 楷体、圆体等把粗体的字重也标成 400，以字面名称的后缀为准。
        let weight_of = |info: &fontdb::FaceInfo| {
            match info.post_script_name.rsplit('-').next().unwrap_or_default() {
                "Light" => 300,
                "Bold" => 700,
                "Black" => 900,
                "W3" => 300,
                "W5" => 500,
                "W6" => 600,
                "W7" => 700,
                _ => info.weight.0,
            }
        };
        let mut fonts = Vec::new();
        for (id, faces) in families {
            let nearest = |weight: u16| {
                faces
                    .iter()
                    .min_by_key(|face| weight_of(face).abs_diff(weight))
                    .and_then(|face| load(face))
            };
            let (Some(regular), Some(bold)) = (nearest(400), nearest(700)) else {
                continue;
            };
            let zh_name = faces[0]
                .families
                .iter()
                .find(|(_, lang)| *lang == fontdb::Language::Chinese_PeoplesRepublicOfChina)
                .map_or(id, |(name, _)| name);
            fonts.push(UiFont {
                id: id.to_owned(),
                zh_name: zh_name.to_owned(),
                regular,
                bold,
            });
        }
        fonts
    })
}

impl UiFont {
    pub fn label(&self) -> &str {
        if tr("zh", "en") == "zh" {
            &self.zh_name
        } else {
            &self.id
        }
    }
}

fn install_fonts(ctx: &egui::Context, font_family: &str) {
    let mut fonts = egui::FontDefinitions::default();
    let mut regular: Vec<String> = Vec::new();
    let mut strong: Vec<String> = Vec::new();
    let add = |fonts: &mut egui::FontDefinitions, name: &str, face: &FontFace, family: &mut Vec<String>| {
        if let Some(bytes) = font_bytes(&face.path) {
            let mut data = FontData::from_static(bytes);
            data.index = face.index;
            data.tweak.y_offset_factor = face.y_offset;
            fonts.font_data.insert(name.into(), data.into());
            family.push(name.into());
        }
    };

    // 选了字体时中西文都用它，缺字再用后面的默认字体补。
    if !font_family.is_empty() {
        if let Some(font) = ui_fonts().iter().find(|font| font.id == font_family) {
            add(&mut fonts, "custom", &font.regular, &mut regular);
            add(&mut fonts, "custom-bold", &font.bold, &mut strong);
        }
    }

    // 默认西文和数字用系统 SF；它按行高缩放后偏小，放大到与中文字面匹配。
    #[cfg(target_os = "macos")]
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        let data = FontData::from_owned(bytes).tweak(egui::FontTweak {
            scale: 1.12,
            ..Default::default()
        });
        fonts.font_data.insert("latin".into(), data.into());
        regular.push("latin".into());
    }

    let default_font = DEFAULT_FONTS.iter().find(|font| Path::new(font.0).is_file());
    if let Some(&(path, index, bold_index, y_offset)) = default_font {
        for (name, index, family) in [
            ("cjk", index, &mut regular),
            ("cjk-bold", bold_index, &mut strong),
        ] {
            let path = path.into();
            add(&mut fonts, name, &FontFace { path, index, y_offset }, family);
        }
    } else if let Some(font) = ui_fonts().first() {
        add(&mut fonts, "cjk", &font.regular, &mut regular);
        add(&mut fonts, "cjk-bold", &font.bold, &mut strong);
    }

    let defaults = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .extend(regular.iter().cloned());
    regular.extend(defaults.iter().cloned());
    strong.extend(defaults);
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), strong);
    fonts.font_data.insert(
        "icons".into(),
        FontData::from_static(include_bytes!("../../../packaging/phosphor.ttf")).into(),
    );
    fonts
        .families
        .insert(FontFamily::Name("icons".into()), vec!["icons".into()]);
    let mut todo_font = FontData::from_static(include_bytes!("../../../packaging/phosphor.ttf"));
    fonts
        .font_data
        .insert("todo-icons".into(), todo_font.clone().into());
    fonts.families.insert(
        FontFamily::Name("todo-icons".into()),
        vec!["todo-icons".into()],
    );
    // 各家中文字体的字面高低不同，按实际字体排一次，量出勾选框要移动多少才和汉字中线对齐。
    let size = 100.0;
    let mut job = egui::text::LayoutJob::default();
    for (text, font_id) in [
        (TODO_OPEN, todo_icon(size * TODO_SCALE)),
        ("国", FontId::proportional(size)),
    ] {
        let mut format = egui::TextFormat::simple(font_id, Color32::BLACK);
        format.line_height = Some(size * DEFAULT_LINE_HEIGHT);
        job.append(text, 0.0, format);
    }
    let galley = egui::epaint::Fonts::new(1.0, 2048, fonts.clone()).layout_job(job);
    let middle = |index: usize| {
        let glyph = &galley.rows[0].glyphs[index];
        glyph.pos.y + glyph.uv_rect.offset.y + glyph.uv_rect.size.y / 2.0
    };
    todo_font.tweak.y_offset_factor = (middle(1) - middle(0)) / (size * TODO_SCALE);
    fonts
        .font_data
        .insert("todo-icons".into(), todo_font.into());
    ctx.set_fonts(fonts);
}

/// 切换界面主题，`setting` 取自 `AppSettings::theme`，`dark` 以外都按浅色处理。
/// 两套样式都会装好：便签窗口始终是浅色纸张，固定取 `Theme::Light` 那套。
pub fn set_theme(ctx: &egui::Context, setting: &str) {
    let dark = setting == "dark";
    IS_DARK.store(dark, Ordering::Relaxed);
    for (theme, colors) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        let mut visuals = theme.default_visuals();
        visuals.panel_fill = colors.bg;
        visuals.window_fill = colors.surface;
        visuals.window_stroke = Stroke::new(1.0_f32, colors.border);
        visuals.extreme_bg_color = colors.surface;
        visuals.selection.bg_fill = ACCENT.gamma_multiply(0.45);
        visuals.selection.stroke = Stroke::new(1.5_f32, colors.accent_deep);
        visuals.hyperlink_color = colors.accent_deep;
        let widgets = &mut visuals.widgets;
        for (widget, fill, border) in [
            (&mut widgets.noninteractive, colors.bg, colors.border),
            (&mut widgets.inactive, colors.hover, colors.border),
            (&mut widgets.hovered, colors.border, colors.muted),
            (&mut widgets.active, colors.border, colors.accent_deep),
            (&mut widgets.open, colors.hover, colors.border),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0_f32, border);
            widget.fg_stroke = Stroke::new(1.2_f32, colors.ink);
            widget.corner_radius = CornerRadius::same(8);
            widget.expansion = 0.0;
        }
        ctx.set_visuals_of(theme, visuals);
    }
    ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
}

/// 按设置安装字体、配色、正文字号和行距。
pub fn apply(ctx: &egui::Context, settings: &AppSettings) {
    let mut settings = settings.clone();
    settings.clamp_font_size();
    settings.clamp_line_height();
    install_fonts(ctx, &settings.font_family);
    set_theme(ctx, &settings.theme);
    set_note_size(ctx, settings.font_size);
    set_note_line_height(settings.line_height);
}

/// 只改正文字号，不重新加载字体，拖动滑块时可以每帧调用。
pub fn set_note_size(ctx: &egui::Context, size: f32) {
    ctx.all_styles_mut(|style| {
        style
            .text_styles
            .insert(note_text(), FontId::proportional(size));
    });
}

/// 只改正文行距倍数，拖动滑块时可以每帧调用。
pub fn set_note_line_height(scale: f32) {
    if let Ok(mut current) = note_line_scale().lock() {
        *current = scale;
    }
}

/// 测试用默认外观。
#[cfg(test)]
pub fn setup(ctx: &egui::Context) {
    apply(ctx, &AppSettings::default());
}

#[cfg(test)]
mod tests {
    use super::{bold, icon, setup, ui_fonts};

    #[test]
    fn todo_box_does_not_move_when_checked() {
        let ctx = egui::Context::default();
        setup(&ctx);
        let mut boxes = Vec::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for source in ["- [ ] 买菜", "- [x] 买菜"] {
                    let view = crate::md::parse(source);
                    let galley = super::layout_visible(ui, &view, 300.0, super::ON_ACCENT);
                    let glyphs = &galley.rows[0].glyphs;
                    let ink = |i: usize| {
                        let glyph = &glyphs[i];
                        egui::Rect::from_min_size(
                            glyph.pos + glyph.uv_rect.offset,
                            glyph.uv_rect.size,
                        )
                    };
                    boxes.push((ink(0), ink(2), glyphs.len()));
                }
            });
        });
        let (open, open_text, open_len) = boxes[0];
        let (done, done_text, done_len) = boxes[1];
        for glyph in [super::TODO_OPEN, super::TODO_DONE] {
            assert!(ctx.fonts(|fonts| fonts.has_glyphs(&icon(16.0), glyph)));
        }
        assert_eq!((open_len, done_len), (4, 4));
        assert_eq!(open_text, done_text, "text moves when checked");
        assert!((open.min - done.min).length() <= 0.5, "{open:?} vs {done:?}");
        assert!((open.max - done.max).length() <= 0.5, "{open:?} vs {done:?}");
        let drop = open.center().y - open_text.center().y;
        assert!(drop.abs() <= 0.5, "box is {drop} off the text middle");
    }

    #[test]
    fn toolbar_icons_exist_and_sit_in_the_middle() {
        use crate::format_bar::{
            ICON_BOLD, ICON_BULLETS, ICON_ITALIC, ICON_NUMBERS, ICON_STRIKE, ICON_TODO,
        };
        let ctx = egui::Context::default();
        setup(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        for glyph in [
            ICON_BOLD,
            ICON_ITALIC,
            ICON_STRIKE,
            ICON_BULLETS,
            ICON_NUMBERS,
            ICON_TODO,
        ] {
            assert!(ctx.fonts(|fonts| fonts.has_glyphs(&icon(17.0), glyph)));
            let galley = ctx.fonts(|fonts| {
                fonts.layout_no_wrap(glyph.to_owned(), icon(17.0), super::ON_ACCENT)
            });
            let offset = galley.mesh_bounds.center() - galley.rect.center();
            assert!(offset.length() <= 1.0, "{glyph:?} is off center by {offset:?}");
        }
    }

    #[test]
    fn both_weights_can_render_chinese() {
        let ctx = egui::Context::default();
        setup(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        for font in [egui::FontId::proportional(14.0), bold(14.0)] {
            assert!(
                ctx.fonts(|fonts| fonts.has_glyphs(&font, "便签 Rustick 15:41 + × • ☐ ☑")),
                "missing glyphs in {font:?}"
            );
        }
    }

    #[test]
    fn larger_line_height_makes_note_taller() {
        let ctx = egui::Context::default();
        setup(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::set_note_line_height(1.0);
                let tight = super::layout_note(ui, "第一行\n第二行", 240.0, super::ON_ACCENT);
                super::set_note_line_height(2.0);
                let loose = super::layout_note(ui, "第一行\n第二行", 240.0, super::ON_ACCENT);
                assert!(
                    loose.size().y > tight.size().y + 1.0,
                    "loose {} tight {}",
                    loose.size().y,
                    tight.size().y
                );
            });
        });
    }

    #[test]
    fn theme_switch_keeps_light_style_for_stickies() {
        let ctx = egui::Context::default();
        for (setting, theme, colors) in [
            ("dark", egui::Theme::Dark, &super::DARK),
            ("light", egui::Theme::Light, &super::LIGHT),
        ] {
            super::set_theme(&ctx, setting);
            assert_eq!(ctx.theme(), theme);
            assert_eq!(ctx.style().visuals.panel_fill, colors.bg);
            assert_eq!(
                ctx.style_of(egui::Theme::Light).visuals.panel_fill,
                super::LIGHT.bg
            );
        }
    }

    #[test]
    fn listed_ui_fonts_can_render_chinese() {
        let fonts = ui_fonts();
        assert!(!fonts.is_empty(), "expected at least one UI font");
        for font in fonts {
            let ctx = egui::Context::default();
            let settings = rustick_core::AppSettings {
                font_family: font.id.clone(),
                ..Default::default()
            };
            super::apply(&ctx, &settings);
            let _ = ctx.run(egui::RawInput::default(), |_| {});
            for id in [egui::FontId::proportional(14.0), bold(14.0)] {
                assert!(
                    ctx.fonts(|f| f.has_glyphs(&id, "便签 Rustick 123")),
                    "{} cannot render Chinese",
                    font.id
                );
            }
        }
    }
}
