//! 便签正文编辑区：文字分段、图片、样式栏和撤销。屏幕便签和管理器共用。

use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::Duration;

use egui::{Color32, CornerRadius, Id, Margin, RichText, Sense, Ui, Vec2};
use rustick_core::{Note, NoteStore};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::format_bar::{
    apply_note_body_history_shortcuts, note_body_history_texts, observe_note_body, show_format_bar,
    show_markdown_editor, BarColors, FormatBarState, MdEditor,
};
use crate::i18n::tr;
use crate::image_preview::{load_image, ImageLoad, ImagePreview};
use crate::sticky::ime_composing;

pub struct NoteBodyState {
    /// 单击后要按原始大小查看的附件。
    pub preview: ImagePreview,
    pub format_bar: FormatBarState,
    textures: HashMap<Uuid, egui::TextureHandle>,
    image_loads: HashMap<Uuid, ImageLoad>,
    image_failed: HashSet<Uuid>,
}

impl NoteBodyState {
    pub fn new() -> Self {
        Self {
            preview: ImagePreview::new(),
            format_bar: FormatBarState::new(),
            textures: HashMap::new(),
            image_loads: HashMap::new(),
            image_failed: HashSet::new(),
        }
    }
}

/// 两处界面不同的部分。
pub struct NoteBodyView {
    pub note_id: Uuid,
    /// 区分同一张便签在不同界面里的输入框和撤销记录。
    pub scope: &'static str,
    pub colors: BarColors,
    pub danger: Color32,
    pub margin: Margin,
    pub hint: Option<&'static str>,
    pub locked: bool,
    /// 焦点在标题、搜索框时为 false，撤销快捷键留给它们。
    pub history_shortcuts: bool,
}

pub struct NoteBodyOut {
    pub changed: bool,
    /// 正在编辑正文，或样式栏还开着。
    pub focused: bool,
    /// 光标在整篇正文里的位置，按字符计。
    pub cursor: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
enum BodyPart {
    Text(String),
    Image { id: Uuid, markdown: String },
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
        let end_rel = body[id_start..].find(')')?;
        let id_text = &body[id_start..id_start + end_rel];
        if let Ok(id) = Uuid::parse_str(id_text) {
            return Some((start, id_start + end_rel + 1, id));
        }
        search = start + 2;
    }
    None
}

fn parse_body_parts(body: &str) -> Vec<BodyPart> {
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

fn parts_to_body(parts: &[BodyPart]) -> String {
    let mut body = String::new();
    for part in parts {
        match part {
            BodyPart::Text(text) => body.push_str(text),
            BodyPart::Image { markdown, .. } => body.push_str(markdown),
        }
    }
    body
}

pub(crate) fn insert_image_markdown(body: &mut String, cursor: usize, id: Uuid, filename: &str) {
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

fn remove_image_markdown(body: &mut String, id: Uuid) {
    let mut from = 0;
    while let Some((start, end, found)) = next_attachment_markdown(body, from) {
        if found == id {
            body.replace_range(start..end, "");
            return;
        }
        from = end;
    }
}

/// 正文和撤销记录都不再引用的附件才删掉，这样 Cmd+Z 还能把图片找回来。
fn remove_forgotten_attachments(
    store: &SqliteStore,
    note_id: Uuid,
    body: &str,
    history_bodies: &[String],
) {
    let mut keep = HashSet::new();
    let mut sources = Vec::with_capacity(history_bodies.len() + 1);
    sources.push(body);
    sources.extend(history_bodies.iter().map(String::as_str));
    for source in sources {
        let mut from = 0;
        while let Some((_, end, id)) = next_attachment_markdown(source, from) {
            keep.insert(id);
            from = end;
        }
    }
    let mut forgotten = store.list_attachments(note_id).unwrap_or_default();
    forgotten.retain(|att| !keep.contains(&att.id));
    if forgotten.is_empty() {
        return;
    }
    // 后台同步先写库，界面上的正文可能还是旧的，库里仍引用的图片不能删。
    let Ok(Some(saved)) = store.get_note(note_id) else {
        return;
    };
    for att in forgotten {
        if !saved.body.contains(&att.id.to_string()) {
            // rustick-core/src/store.rs NoteStore::remove_attachment
            let _ = store.remove_attachment(att.id);
        }
    }
}

fn note_body_history_key(note_id: Uuid, scope: &'static str) -> Id {
    Id::new(("note-body-history", scope, note_id))
}

/// 缩略图在便签和管理器里用同一套上限，避免弹出前后大小不一致。
fn thumbnail_max_size(available_width: f32) -> Vec2 {
    Vec2::new(available_width.clamp(40.0, 420.0), 220.0)
}

pub fn show_note_body(
    ui: &mut Ui,
    store: &SqliteStore,
    state: &mut NoteBodyState,
    view: &NoteBodyView,
    body: &mut String,
) -> NoteBodyOut {
    let ctx = ui.ctx().clone();
    let mut out = NoteBodyOut {
        changed: false,
        focused: false,
        cursor: None,
    };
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
        if let Some(image) = image {
            let handle = ctx.load_texture(format!("att-{id}"), image, Default::default());
            state.textures.insert(id, handle);
        } else {
            state.image_failed.insert(id);
        }
    }

    let history_key = note_body_history_key(view.note_id, view.scope);
    // rustick-app/src/format_bar.rs observe_note_body
    observe_note_body(&ctx, history_key, body);
    // rustick-app/src/format_bar.rs apply_note_body_history_shortcuts
    if !view.locked
        && view.history_shortcuts
        && apply_note_body_history_shortcuts(ui, history_key, body)
    {
        out.changed = true;
        out.focused = true;
    }

    let attachments = store.list_attachments(view.note_id).unwrap_or_default();
    let mut parts = parse_body_parts(body);
    let mut text_changed = false;
    let mut delete_id = None;
    let only_text = parts.len() == 1;
    let body_h = ui.available_height().max(72.0);
    let mut live_selection = None;
    egui::ScrollArea::vertical()
        .id_salt((view.scope, "body", view.note_id))
        .auto_shrink([false, false])
        .max_height(body_h)
        .show(ui, |ui| {
            for index in 0..parts.len() {
                let id = match &mut parts[index] {
                    BodyPart::Image { id, .. } => *id,
                    BodyPart::Text(text) => {
                        let visible_lines = crate::md::visible_text(text).lines().count().max(1);
                        let editor = MdEditor {
                            edit_id: Id::new((view.scope, "text", view.note_id, index)),
                            part_index: index,
                            ink: view.colors.ink,
                            rows: if only_text { 8 } else { visible_lines },
                            min_size: only_text.then(|| Vec2::new(ui.available_width(), body_h)),
                            hint: view.hint.filter(|_| only_text),
                            interactive: !view.locked,
                            margin: view.margin,
                        };
                        // rustick-app/src/format_bar.rs show_markdown_editor
                        let edit = show_markdown_editor(ui, text, editor);
                        text_changed |= edit.changed;
                        live_selection = edit.selection.or(live_selection.take());
                        if edit.focused {
                            out.focused = true;
                            let local = crate::md::visible_to_source_char(text, edit.visible_cursor);
                            let before = parts_to_body(&parts[..index]).chars().count();
                            out.cursor = Some(before + local);
                            if index > 0
                                && edit.visible_cursor == 0
                                && ui.input(|input| input.key_pressed(egui::Key::Backspace))
                            {
                                if let BodyPart::Image { id, .. } = parts[index - 1] {
                                    delete_id = Some(id);
                                }
                            }
                        }
                        continue;
                    }
                };
                if !state.textures.contains_key(&id)
                    && !state.image_loads.contains_key(&id)
                    && !state.image_failed.contains(&id)
                {
                    if let Some(att) = attachments.iter().find(|att| att.id == id) {
                        // rustick-app/src/image_preview.rs load_image
                        let load = load_image(store.attachment_absolute_path(att), 960);
                        state.image_loads.insert(id, load);
                    } else {
                        state.image_failed.insert(id);
                    }
                }
                ui.horizontal(|ui| {
                    // 图片和文字左边对齐。
                    let indent = f32::from(view.margin.left);
                    ui.add_space(indent);
                    if let Some(texture) = state.textures.get(&id) {
                        let max = thumbnail_max_size(ui.available_width() - indent);
                        let image = ui
                            .add(
                                egui::Image::new(egui::load::SizedTexture::from_handle(texture))
                                    .max_width(max.x)
                                    .max_height(max.y)
                                    .corner_radius(CornerRadius::same(8))
                                    .sense(Sense::click()),
                            )
                            .on_hover_text(tr("单击查看原图", "Click to view full size"));
                        if image.clicked() {
                            state.preview.open(id);
                        }
                    } else {
                        let (text, color) = if state.image_failed.contains(&id) {
                            (tr("无法显示这张图片", "Can't display this image"), view.danger)
                        } else {
                            (tr("正在载入图片", "Loading image"), view.colors.ink)
                        };
                        ui.label(RichText::new(text).color(color).size(13.0));
                    }
                });
            }
        });
    if !state.image_loads.is_empty() {
        ctx.request_repaint_after(Duration::from_millis(50));
    }
    if view.locked {
        return NoteBodyOut {
            changed: false,
            ..out
        };
    }

    if ime_composing(&ctx) {
        state.format_bar.saved = None;
    } else if let Some(selection) = live_selection.as_ref().or(state.format_bar.saved.as_ref()) {
        if let Some(BodyPart::Text(text)) = parts.get_mut(selection.part_index) {
            // rustick-app/src/format_bar.rs show_format_bar
            text_changed |=
                show_format_bar(ui, &mut state.format_bar, text, view.colors, live_selection);
            out.focused |= state.format_bar.saved.is_some();
        }
    }
    if text_changed {
        *body = parts_to_body(&parts);
        out.changed = true;
    }
    if let Some(id) = delete_id {
        state.image_loads.remove(&id);
        state.image_failed.remove(&id);
        if state.preview.image == Some(id) {
            state.preview.close();
        }
        remove_image_markdown(body, id);
        out.changed = true;
    }
    // rustick-app/src/format_bar.rs observe_note_body
    observe_note_body(&ctx, history_key, body);
    // rustick-app/src/format_bar.rs note_body_history_texts
    let history_bodies = note_body_history_texts(&ctx, history_key);
    remove_forgotten_attachments(store, view.note_id, body, &history_bodies);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn synced_image_survives_while_an_old_body_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(&dir.path().join("t.db")).unwrap();
        let mut note = Note::new("图");
        store.upsert_note(&note).unwrap();
        let att = store.add_attachment(note.id, "a.png", "image/png", b"img").unwrap();
        note.body = Note::attachment_markdown(att.id, "a.png");
        store.upsert_note(&note).unwrap();

        remove_forgotten_attachments(&store, note.id, "旧正文", &[]);
        assert_eq!(store.list_attachments(note.id).unwrap().len(), 1);

        note.body.clear();
        store.upsert_note(&note).unwrap();
        remove_forgotten_attachments(&store, note.id, "", &[]);
        assert!(store.list_attachments(note.id).unwrap().is_empty());
    }
}
