//! 点开图片后的全屏原图预览，以及后台图片解码。

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use egui::{
    Color32, CornerRadius, Frame, Id, Pos2, Rect, RichText, Sense, Stroke, Vec2, ViewportBuilder,
    ViewportCommand, ViewportId,
};
use rustick_core::NoteStore;
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::i18n::tr;

/// 后台解码的结果，`None` 表示图片打不开。
pub(crate) type ImageLoad = mpsc::Receiver<Option<egui::ColorImage>>;

/// 原图弹窗的加载与关闭状态。管理器预览和便签共用。
pub struct ImagePreview {
    pub image: Option<Uuid>,
    load: Option<ImageLoad>,
    texture: Option<egui::TextureHandle>,
    failed: bool,
    focused: bool,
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

fn preview_zoom_from_slider(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    clamp_preview_zoom(0.2 * (8.0_f32 / 0.2).powf(1.0 - t))
}

fn preview_slider_from_zoom(zoom: f32) -> f32 {
    let zoom = clamp_preview_zoom(zoom);
    1.0 - (zoom / 0.2).ln() / (8.0_f32 / 0.2).ln()
}

/// 在后台线程读取并解码，长边超过 `max_edge` 时缩小。
pub(crate) fn load_image(path: PathBuf, max_edge: u32) -> ImageLoad {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let decoded = std::fs::read(&path)
            .ok()
            .and_then(|bytes| decode_preview(&bytes, max_edge));
        let _ = tx.send(decoded);
    });
    rx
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
            preview.load = Some(load_image(path, u32::MAX));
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
        clamp_preview_zoom, decode_preview, preview_slider_from_zoom, preview_zoom_from_slider,
    };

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
