//! 全局外观：字体、配色与控件样式。界面里的颜色都从这里取，避免各处写死后互相打架。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use egui::{Color32, CornerRadius, FontData, FontFamily, FontId, FontTweak, Stroke, TextStyle, Theme};
use rustick_core::AppSettings;

/// 侧栏与窗口底色：暖白。
pub const BG: Color32 = Color32::from_rgb(0xF5, 0xF2, 0xEB);
pub const SURFACE: Color32 = Color32::from_rgb(0xFF, 0xFE, 0xFB);
pub const HOVER: Color32 = Color32::from_rgb(0xEB, 0xE6, 0xDB);
pub const BORDER: Color32 = Color32::from_rgb(0xDD, 0xD7, 0xCA);
pub const INK: Color32 = Color32::from_rgb(0x33, 0x2F, 0x28);
pub const MUTED: Color32 = Color32::from_rgb(0x78, 0x71, 0x64);
pub const ACCENT: Color32 = Color32::from_rgb(0xF0, 0xB4, 0x4C);
/// 强调色用作文字、图标、描边时的深色版本，保证在浅底上看得清。
pub const ACCENT_DEEP: Color32 = Color32::from_rgb(0xB0, 0x74, 0x14);
pub const DANGER: Color32 = Color32::from_rgb(0xC2, 0x48, 0x42);

/// macOS 的内容铺到标题栏下面，顶部要给红绿灯按钮留出高度。
pub const TITLEBAR_H: f32 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };
/// 窗口内菜单条高度；macOS 用系统菜单栏，不显示它。
pub const MENU_BAR_H: f32 = 32.0;

#[derive(Clone, Copy)]
pub struct UiFont {
    pub id: &'static str,
    pub label: &'static str,
    path: &'static str,
    regular: u32,
    bold: u32,
    y_offset: f32,
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// 便签正文的字体样式，字号跟随设置。
pub fn note_text() -> TextStyle {
    TextStyle::Name("note".into())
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

fn catalog() -> &'static [UiFont] {
    &[
        #[cfg(target_os = "macos")]
        UiFont {
            id: "hiragino-sans-gb",
            label: "冬青黑体",
            path: "/System/Library/Fonts/Hiragino Sans GB.ttc",
            regular: 0,
            bold: 2,
            y_offset: 0.18,
        },
        #[cfg(target_os = "macos")]
        UiFont {
            id: "stheiti-medium",
            label: "黑体-简",
            path: "/System/Library/Fonts/STHeiti Medium.ttc",
            regular: 1,
            bold: 1,
            y_offset: 0.0,
        },
        #[cfg(target_os = "macos")]
        UiFont {
            id: "stheiti-light",
            label: "黑体-简 细体",
            path: "/System/Library/Fonts/STHeiti Light.ttc",
            regular: 1,
            bold: 1,
            y_offset: 0.0,
        },
        #[cfg(target_os = "macos")]
        UiFont {
            id: "songti-sc",
            label: "宋体-简",
            path: "/System/Library/Fonts/Supplemental/Songti.ttc",
            regular: 6,
            bold: 1,
            y_offset: 0.0,
        },
        #[cfg(target_os = "macos")]
        UiFont {
            id: "arial-unicode",
            label: "Arial Unicode MS",
            path: "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            regular: 0,
            bold: 0,
            y_offset: 0.0,
        },
        #[cfg(target_os = "linux")]
        UiFont {
            id: "noto-sans-cjk",
            label: "Noto Sans CJK",
            path: "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            regular: 0,
            bold: 0,
            y_offset: 0.0,
        },
        #[cfg(target_os = "linux")]
        UiFont {
            id: "droid-sans-fallback",
            label: "Droid Sans Fallback",
            path: "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            regular: 0,
            bold: 0,
            y_offset: 0.0,
        },
        #[cfg(target_os = "windows")]
        UiFont {
            id: "microsoft-yahei",
            label: "微软雅黑",
            path: "C:\\Windows\\Fonts\\msyh.ttc",
            regular: 0,
            bold: 0,
            y_offset: 0.0,
        },
        #[cfg(target_os = "windows")]
        UiFont {
            id: "simsun",
            label: "宋体",
            path: "C:\\Windows\\Fonts\\simsun.ttc",
            regular: 0,
            bold: 0,
            y_offset: 0.0,
        },
        #[cfg(target_os = "windows")]
        UiFont {
            id: "simhei",
            label: "黑体",
            path: "C:\\Windows\\Fonts\\simhei.ttf",
            regular: 0,
            bold: 0,
            y_offset: 0.0,
        },
    ]
}

fn cached_bytes(path: &'static str) -> Option<&'static [u8]> {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static [u8]>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().ok()?;
    if let Some(bytes) = map.get(path) {
        return Some(*bytes);
    }
    let bytes: &'static [u8] = Box::leak(std::fs::read(path).ok()?.into_boxed_slice());
    map.insert(path, bytes);
    Some(bytes)
}

/// 本机实际能加载的界面字体。
pub fn ui_fonts() -> Vec<UiFont> {
    catalog()
        .iter()
        .copied()
        .filter(|font| std::path::Path::new(font.path).is_file())
        .collect()
}

pub fn font_label(id: &str) -> &'static str {
    ui_fonts()
        .into_iter()
        .find(|font| font.id == id)
        .or_else(|| ui_fonts().into_iter().next())
        .map(|font| font.label)
        .unwrap_or("系统默认")
}

fn resolve_font(id: &str) -> Option<UiFont> {
    let fonts = ui_fonts();
    fonts
        .iter()
        .copied()
        .find(|font| font.id == id)
        .or_else(|| fonts.into_iter().next())
}

fn install_fonts(ctx: &egui::Context, font_family: &str) {
    let mut fonts = egui::FontDefinitions::default();
    let mut regular: Vec<String> = Vec::new();
    let mut strong: Vec<String> = Vec::new();

    // 西文和数字优先用系统 SF；它按行高缩放后偏小，放大到与中文字面匹配。
    #[cfg(target_os = "macos")]
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        let data = FontData::from_owned(bytes).tweak(FontTweak {
            scale: 1.12,
            ..Default::default()
        });
        fonts.font_data.insert("latin".into(), data.into());
        regular.push("latin".into());
    }

    if let Some(face) = resolve_font(font_family) {
        if let Some(bytes) = cached_bytes(face.path) {
            for (name, index, family) in [
                ("cjk", face.regular, &mut regular),
                ("cjk-bold", face.bold, &mut strong),
            ] {
                let mut data = FontData::from_static(bytes);
                data.index = index;
                data.tweak.y_offset_factor = face.y_offset;
                fonts.font_data.insert(name.into(), data.into());
                family.push(name.into());
            }
        }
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
    ctx.set_fonts(fonts);
}

fn install_visuals(ctx: &egui::Context) {
    // 便签本身是浅色纸张，界面固定用浅色，不跟随系统深色模式。
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.extreme_bg_color = SURFACE;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.45);
    visuals.selection.stroke = Stroke::new(1.5_f32, ACCENT_DEEP);
    visuals.hyperlink_color = ACCENT_DEEP;
    let widgets = &mut visuals.widgets;
    for (widget, fill, border) in [
        (&mut widgets.noninteractive, BG, BORDER),
        (&mut widgets.inactive, HOVER, BORDER),
        (&mut widgets.hovered, BORDER, MUTED),
        (&mut widgets.active, BORDER, ACCENT_DEEP),
        (&mut widgets.open, HOVER, BORDER),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, border);
        widget.fg_stroke = Stroke::new(1.2_f32, INK);
        widget.corner_radius = CornerRadius::same(8);
        widget.expansion = 0.0;
    }
    ctx.set_theme(Theme::Light);
    ctx.set_visuals_of(Theme::Light, visuals);
}

/// 按设置安装字体、配色和正文字号。
pub fn apply(ctx: &egui::Context, settings: &AppSettings) {
    let mut settings = settings.clone();
    settings.clamp_font_size();
    install_fonts(ctx, &settings.font_family);
    install_visuals(ctx);
    set_note_size(ctx, settings.font_size);
}

/// 只改正文字号，不重新加载字体，拖动滑块时可以每帧调用。
pub fn set_note_size(ctx: &egui::Context, size: f32) {
    ctx.all_styles_mut(|style| {
        style
            .text_styles
            .insert(note_text(), FontId::proportional(size));
    });
}

/// 测试用默认外观。
#[cfg(test)]
pub fn setup(ctx: &egui::Context) {
    apply(ctx, &AppSettings::default());
}

#[cfg(test)]
mod tests {
    use super::{bold, setup, ui_fonts};

    #[test]
    fn both_weights_can_render_chinese() {
        let ctx = egui::Context::default();
        setup(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        for font in [egui::FontId::proportional(14.0), bold(14.0)] {
            assert!(
                ctx.fonts(|fonts| fonts.has_glyphs(&font, "便签 Rustick 15:41 + × •")),
                "missing glyphs in {font:?}"
            );
        }
    }

    #[test]
    fn listed_ui_fonts_can_render_chinese() {
        let fonts = ui_fonts();
        assert!(!fonts.is_empty(), "expected at least one UI font");
        for face in fonts {
            let ctx = egui::Context::default();
            let mut settings = rustick_core::AppSettings::default();
            settings.font_family = face.id.into();
            super::apply(&ctx, &settings);
            let _ = ctx.run(egui::RawInput::default(), |_| {});
            assert!(
                ctx.fonts(|f| f.has_glyphs(&egui::FontId::proportional(14.0), "便签")),
                "{} cannot render Chinese",
                face.label
            );
        }
    }
}
