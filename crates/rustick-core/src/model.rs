use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::StoreError;

pub const MIN_OPACITY: f32 = 0.3;
pub const MAX_OPACITY: f32 = 1.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteColor {
    #[default]
    Yellow,
    Blue,
    Pink,
    Green,
    Gray,
    /// User-picked paper color, stored as `#rrggbb`.
    Custom(u8, u8, u8),
}

impl NoteColor {
    pub const ALL: [NoteColor; 5] = [
        NoteColor::Yellow,
        NoteColor::Blue,
        NoteColor::Pink,
        NoteColor::Green,
        NoteColor::Gray,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NoteColor::Yellow => "Yellow",
            NoteColor::Blue => "Blue",
            NoteColor::Pink => "Pink",
            NoteColor::Green => "Green",
            NoteColor::Gray => "Gray",
            NoteColor::Custom(_, _, _) => "Custom",
        }
    }
}

/// 数据库和同步指纹里的写法，改动会影响已有数据。
impl fmt::Display for NoteColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NoteColor::Yellow => f.write_str("yellow"),
            NoteColor::Blue => f.write_str("blue"),
            NoteColor::Pink => f.write_str("pink"),
            NoteColor::Green => f.write_str("green"),
            NoteColor::Gray => f.write_str("gray"),
            NoteColor::Custom(r, g, b) => write!(f, "#{r:02x}{g:02x}{b:02x}"),
        }
    }
}

impl FromStr for NoteColor {
    type Err = StoreError;

    fn from_str(s: &str) -> Result<Self, StoreError> {
        if let Some(preset) = Self::ALL.into_iter().find(|color| color.to_string() == s) {
            return Ok(preset);
        }
        s.strip_prefix('#')
            .filter(|hex| hex.len() == 6)
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map(|rgb| Self::Custom((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
            .ok_or_else(|| StoreError::Invalid(format!("unknown color: {s}")))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: Uuid,
    pub title: String,
    pub body: String,
    pub color: NoteColor,
    pub opacity: f32,
    pub pinned: bool,
    pub collapsed: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub revision: u64,
    pub deleted_at: Option<DateTime<Utc>>,
    /// Empty means the note is not in a group.
    pub group_name: String,
    /// Locked notes can be viewed, moved, and deleted, but not edited.
    #[serde(default)]
    pub readonly: bool,
    /// Position inside `group_name`. Smaller values appear first.
    #[serde(default)]
    pub sort_order: i64,
    /// Permanent delete tombstone. Hidden from trash after sync can observe it.
    #[serde(default)]
    pub purged_at: Option<DateTime<Utc>>,
}

impl Note {
    pub fn new(title: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            body: String::new(),
            color: NoteColor::default(),
            opacity: MAX_OPACITY,
            pinned: false,
            collapsed: false,
            created_at: now,
            updated_at: now,
            revision: 1,
            deleted_at: None,
            group_name: String::new(),
            readonly: false,
            sort_order: 0,
            purged_at: None,
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
        self.revision = self.revision.saturating_add(1);
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = opacity.clamp(MIN_OPACITY, MAX_OPACITY);
    }

    pub fn soft_delete(&mut self) {
        self.deleted_at = Some(Utc::now());
        self.touch();
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }

    pub fn is_purged(&self) -> bool {
        self.purged_at.is_some()
    }

    pub fn restore(&mut self) {
        self.deleted_at = None;
        self.purged_at = None;
        self.touch();
    }

    pub fn purge(&mut self) {
        let now = Utc::now();
        if self.deleted_at.is_none() {
            self.deleted_at = Some(now);
        }
        self.purged_at = Some(now);
        self.touch();
    }

    /// Stable payload used to detect local edits since the last successful sync.
    pub fn sync_fingerprint(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.title,
            self.body,
            self.color,
            self.opacity,
            self.pinned,
            self.collapsed,
            self.revision,
            self.deleted_at.map(|d| d.to_rfc3339()).unwrap_or_default(),
            self.purged_at.map(|d| d.to_rfc3339()).unwrap_or_default(),
            self.group_name,
            self.readonly,
            self.sort_order,
            self.updated_at.to_rfc3339(),
        )
    }

    pub fn attachment_markdown(attachment_id: Uuid, alt: &str) -> String {
        format!("![{alt}](attachment://{attachment_id})")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub id: Uuid,
    pub note_id: Uuid,
    pub filename: String,
    pub mime: String,
    pub sha256: String,
    pub relative_path: String,
    pub created_at: DateTime<Utc>,
}

impl Attachment {
    pub fn new(
        note_id: Uuid,
        filename: impl Into<String>,
        mime: impl Into<String>,
        sha256: impl Into<String>,
        relative_path: impl Into<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            note_id,
            filename: filename.into(),
            mime: mime.into(),
            sha256: sha256.into(),
            relative_path: relative_path.into(),
            created_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowState {
    pub note_id: Uuid,
    pub pos_x: f32,
    pub pos_y: f32,
    pub width: f32,
    pub height: f32,
    pub open: bool,
}

impl WindowState {
    pub fn default_for(note_id: Uuid) -> Self {
        Self {
            note_id,
            pos_x: 120.0,
            pos_y: 120.0,
            width: 560.0,
            height: 480.0,
            open: true,
        }
    }
}

pub const DEFAULT_FONT_SIZE: f32 = 15.0;
pub const MIN_FONT_SIZE: f32 = 12.0;
pub const MAX_FONT_SIZE: f32 = 20.0;
pub const DEFAULT_LINE_HEIGHT: f32 = 1.4;
pub const MIN_LINE_HEIGHT: f32 = 1.0;
pub const MAX_LINE_HEIGHT: f32 = 2.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub device_id: Uuid,
    pub server_url: String,
    pub username: String,
    /// In-memory only after load; persisted via OS keyring or encrypted local fallback.
    pub password: String,
    /// Empty means the platform default UI font.
    pub font_family: String,
    pub font_size: f32,
    /// Note body line height as a multiple of `font_size`.
    pub line_height: f32,
    /// `zh` / `en`; empty means follow the system language.
    pub language: String,
    /// `light` / `dark`.
    pub theme: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            device_id: Uuid::new_v4(),
            server_url: String::new(),
            username: String::new(),
            password: String::new(),
            font_family: String::new(),
            font_size: DEFAULT_FONT_SIZE,
            line_height: DEFAULT_LINE_HEIGHT,
            language: String::new(),
            theme: "light".into(),
        }
    }
}

impl AppSettings {
    pub fn clamp_font_size(&mut self) {
        if !self.font_size.is_finite() {
            self.font_size = DEFAULT_FONT_SIZE;
        }
        self.font_size = self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    }

    pub fn clamp_line_height(&mut self) {
        if !self.line_height.is_finite() {
            self.line_height = DEFAULT_LINE_HEIGHT;
        }
        self.line_height = self.line_height.clamp(MIN_LINE_HEIGHT, MAX_LINE_HEIGHT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bump_revision_increments() {
        let mut n = Note::new("t");
        let r = n.revision;
        n.touch();
        assert_eq!(n.revision, r + 1);
    }

    #[test]
    fn color_text_roundtrip() {
        for color in NoteColor::ALL.into_iter().chain([NoteColor::Custom(1, 171, 255)]) {
            assert_eq!(color.to_string().parse::<NoteColor>().unwrap(), color);
        }
        for bad in ["", "purple", "#12345", "#1234567", "#zzzzzz", "123456"] {
            assert!(bad.parse::<NoteColor>().is_err(), "{bad}");
        }
    }

    #[test]
    fn opacity_clamped() {
        let mut n = Note::new("t");
        n.set_opacity(0.1);
        assert!((n.opacity - MIN_OPACITY).abs() < f32::EPSILON);
        n.set_opacity(2.0);
        assert!((n.opacity - MAX_OPACITY).abs() < f32::EPSILON);
    }

    #[test]
    fn soft_delete_marks_deleted() {
        let mut n = Note::new("t");
        assert!(!n.is_deleted());
        n.soft_delete();
        assert!(n.is_deleted());
        assert!(n.revision >= 2);
        n.restore();
        assert!(!n.is_deleted());
        assert!(n.revision >= 3);
        n.purge();
        assert!(n.is_deleted());
        assert!(n.is_purged());
    }

    #[test]
    fn default_line_height_is_1_4() {
        let settings = AppSettings::default();
        assert!((settings.line_height - DEFAULT_LINE_HEIGHT).abs() < f32::EPSILON);
        assert!((DEFAULT_LINE_HEIGHT - 1.4).abs() < f32::EPSILON);
    }

    #[test]
    fn line_height_clamped() {
        let mut settings = AppSettings::default();
        settings.line_height = 0.2;
        settings.clamp_line_height();
        assert!((settings.line_height - MIN_LINE_HEIGHT).abs() < f32::EPSILON);

        settings.line_height = 3.5;
        settings.clamp_line_height();
        assert!((settings.line_height - MAX_LINE_HEIGHT).abs() < f32::EPSILON);

        settings.line_height = f32::NAN;
        settings.clamp_line_height();
        assert!((settings.line_height - DEFAULT_LINE_HEIGHT).abs() < f32::EPSILON);
    }

    #[test]
    fn sync_fingerprint_format_is_stable() {
        // 指纹存在各设备的库里，格式一变，所有便签都会被当成本地改过。
        let mut n = Note::new("标题");
        n.body = "正文".into();
        n.color = NoteColor::Custom(1, 171, 255);
        n.group_name = "工作".into();
        n.updated_at = "2026-01-02T03:04:05Z".parse().unwrap();
        n.deleted_at = Some(n.updated_at);
        assert_eq!(
            n.sync_fingerprint(),
            "标题|正文|#01abff|1|false|false|1|2026-01-02T03:04:05+00:00||工作|false|0|2026-01-02T03:04:05+00:00"
        );
        n.color = NoteColor::Gray;
        assert!(n.sync_fingerprint().starts_with("标题|正文|gray|"));
    }
}
