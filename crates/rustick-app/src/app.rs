use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::{self, ViewportCommand};
use rustick_core::{Note, NoteStore, WindowState};
use rustick_store::SqliteStore;
use uuid::Uuid;

use crate::i18n::tr;
use crate::manager::{show_manager, show_settings_viewport, ManagerState};
use crate::sticky::{flush_geometry, flush_note, show_sticky_viewport, StickyUiState};
use crate::tray::{TrayCommand, TrayHandle};

#[derive(Debug, Clone)]
pub enum AppAction {
    NewNote,
    OpenSticky(Uuid),
    HideSticky(Uuid),
    DeleteNote(Uuid),
    RestoreNote(Uuid),
    PurgeNote(Uuid),
    ShowAll,
    HideAll,
    OpenManager,
    OpenSettings,
    /// 设置里切换了语言，菜单栏和托盘菜单要重建。
    LanguageChanged,
    SetGroup(Uuid, String),
    DeleteGroup(String),
    RenameGroup(String, String),
    /// 管理器预览里改标题或正文。
    SetNoteText(Uuid, String, String),
    SetReadonly(Uuid, bool),
    /// 同分组内把便签插到 `before` 前面；`before` 为空则放到组尾。
    ReorderNote(Uuid, Option<Uuid>),
    ExportNotes,
    ImportNotes,
    RegisterSync,
    ConnectSync,
    DisconnectSync,
    SyncNow,
    Quit,
}

pub struct RustickApp {
    /// UI is single-threaded; do not wrap in Mutex (nested lock() deadlocks easily).
    store: SqliteStore,
    stickies: HashMap<Uuid, StickyUiState>,
    manager: ManagerState,
    tray: Option<TrayHandle>,
    first_frame: bool,
    quit: bool,
    status: Option<String>,
    smoke_actions: Vec<String>,
    smoke_done: bool,
    sync_worker: Option<crate::sync::SyncWorker>,
    live_watch: Option<crate::sync::LiveWatch>,
    last_local_change: Option<std::time::Instant>,
    last_sync_attempt: Option<std::time::Instant>,
    pending_remote_sync: bool,
    last_live_cursor: i64,
    startup_sync_done: bool,
}

impl RustickApp {
    /// `db_backup`：启动时发现数据库损坏，旧库备份到的位置。
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        store: SqliteStore,
        db_backup: Option<PathBuf>,
    ) -> Self {
        let settings = store.get_settings().unwrap_or_default();
        // rustick-app/src/i18n.rs set_language，要早于托盘和菜单的创建
        crate::i18n::set_language(&settings.language);
        // rustick-app/src/theme.rs apply
        crate::theme::apply(&cc.egui_ctx, &settings);
        // rustick-app/src/theme.rs ui_fonts，提前在后台扫描，打开设置时不用等
        std::thread::spawn(crate::theme::ui_fonts);
        let tray = TrayHandle::try_create(&cc.egui_ctx).map(|(h, _)| h);
        if tray.is_none() {
            eprintln!("Rustick: system tray unavailable; use manager window controls.");
        }

        let smoke_actions = std::env::var("RUSTICK_SMOKE_ACTIONS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();

        let mut manager = ManagerState::new(settings);
        if let Ok(meta) = store.get_sync_meta() {
            manager.sync_connected = !meta.token.is_empty();
            manager.last_sync_at = meta.last_sync_at;
        }

        let mut app = Self {
            store,
            stickies: HashMap::new(),
            manager,
            tray,
            first_frame: true,
            quit: false,
            status: db_backup.map(|path| {
                tr(
                    "数据库已损坏，已新建空库。旧文件备份在：{}",
                    "The database was corrupted, so a new one was created. Old file: {}",
                )
                .replace("{}", &path.display().to_string())
            }),
            smoke_actions,
            smoke_done: false,
            sync_worker: None,
            live_watch: None,
            last_local_change: None,
            last_sync_attempt: None,
            pending_remote_sync: false,
            last_live_cursor: 0,
            startup_sync_done: false,
        };

        // 每次启动都直接进入管理器。
        app.manager.visible = true;

        app
    }

    fn smoke_target_id(&self) -> Option<Uuid> {
        self.stickies
            .iter()
            .find(|(_, s)| s.note.title == "购物清单")
            .map(|(id, _)| *id)
            .or_else(|| self.stickies.keys().next().copied())
    }

    fn run_smoke_actions(&mut self) {
        if self.smoke_done || self.smoke_actions.is_empty() {
            return;
        }
        self.smoke_done = true;
        let actions = self.smoke_actions.clone();
        eprintln!("Rustick smoke actions: {actions:?}");
        for action in actions {
            eprintln!("Rustick smoke apply: {action}");
            if let Some(text) = action.strip_prefix("type:") {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        if !state.note.body.is_empty() && !state.note.body.ends_with('\n') {
                            state.note.body.push('\n');
                        }
                        state.note.body.push_str(text);
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "pin" {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        state.note.pinned = !state.note.pinned;
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "fold" {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        state.note.collapsed = !state.note.collapsed;
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "color:blue" {
                if let Some(id) = self.smoke_target_id() {
                    if let Some(state) = self.stickies.get_mut(&id) {
                        state.note.color = rustick_core::NoteColor::Blue;
                        flush_note(&self.store, state);
                    }
                }
            } else if action == "new" {
                self.create_note(true);
            } else if action == "open_manager" {
                self.manager.visible = true;
            } else if action == "quit" {
                self.flush_all();
                self.quit = true;
            } else {
                eprintln!("Rustick: unknown smoke action '{action}'");
            }
            eprintln!("Rustick smoke done: {action}");
        }
        self.status = Some(format!(
            "Smoke actions applied: {}",
            self.smoke_actions.join(",")
        ));
    }

    fn restore_open_stickies(&mut self) {
        let open = self.store.list_open_windows().unwrap_or_default();
        if open.is_empty() {
            let notes = self.store.list_notes().unwrap_or_default();
            if notes.is_empty() {
                self.create_note(true);
                // 库损坏后也会走到这里，不能盖掉备份位置的提示。
                if self.status.is_none() {
                    self.status = Some(tr("已创建一张新便签，可从托盘继续新建。", "Created a new note. Use the tray icon to add more.").into());
                }
            }
            return;
        }
        for ws in open {
            self.open_sticky(ws.note_id);
        }
    }

    fn create_note(&mut self, open: bool) -> Uuid {
        let mut note = Note::new("");
        // rustick-store/src/sqlite.rs SqliteStore::prepend_sort_order
        note.sort_order = self.store.prepend_sort_order("").unwrap_or(0);
        let id = note.id;
        if let Err(e) = self.store.upsert_note(&note) {
            self.status = Some(format!("{}: {e}", tr("创建失败", "Create failed")));
            return id;
        }
        let mut ws = WindowState::default_for(id);
        ws.open = open;
        let _ = self.store.upsert_window_state(&ws);
        if open {
            let mut sticky = StickyUiState::from_note(note);
            sticky.cached_win = ws;
            self.stickies.insert(id, sticky);
        }
        self.last_local_change = Some(std::time::Instant::now());
        id
    }

    fn open_sticky(&mut self, id: Uuid) {
        if self.stickies.contains_key(&id) {
            return;
        }
        let Some(note) = self.store.get_note(id).ok().flatten() else {
            return;
        };
        if note.is_deleted() {
            return;
        }
        let mut ws = self
            .store
            .get_window_state(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| WindowState::default_for(id));
        ws.open = true;
        let _ = self.store.upsert_window_state(&ws);
        let mut sticky = StickyUiState::from_note(note);
        sticky.cached_win = ws;
        self.stickies.insert(id, sticky);
    }

    fn hide_sticky(&mut self, id: Uuid) {
        if let Some(mut state) = self.stickies.remove(&id) {
            if state.dirty {
                flush_note(&self.store, &mut state);
                self.last_local_change = Some(std::time::Instant::now());
            } else if state.geom_dirty {
                flush_geometry(&self.store, &mut state);
            }
        }
        let mut ws = self
            .store
            .get_window_state(id)
            .ok()
            .flatten()
            .unwrap_or_else(|| WindowState::default_for(id));
        ws.open = false;
        let _ = self.store.upsert_window_state(&ws);
    }

    fn delete_note(&mut self, id: Uuid) {
        self.hide_sticky(id);
        // rustick-core/src/store.rs NoteStore::soft_delete_note
        if let Err(e) = self.store.soft_delete_note(id) {
            self.status = Some(format!("{}: {e}", tr("删除失败", "Delete failed")));
        }
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn restore_note(&mut self, id: Uuid) {
        // rustick-core/src/store.rs NoteStore::restore_note
        if let Err(e) = self.store.restore_note(id) {
            self.status = Some(format!("{}: {e}", tr("恢复失败", "Restore failed")));
        }
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn purge_note(&mut self, id: Uuid) {
        self.hide_sticky(id);
        // rustick-core/src/store.rs NoteStore::purge_note
        if let Err(e) = self.store.purge_note(id) {
            self.status = Some(format!("{}: {e}", tr("彻底删除失败", "Permanent delete failed")));
        }
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn show_all(&mut self) {
        let notes = self.store.list_notes().unwrap_or_default();
        for n in notes {
            self.open_sticky(n.id);
        }
    }

    fn rename_group(&mut self, old: String, new: String) {
        let new = new.trim().to_string();
        if new.is_empty() || new == old {
            return;
        }
        self.flush_all();
        // rustick-store/src/sqlite.rs SqliteStore::rename_group
        if let Err(e) = self.store.rename_group(&old, &new) {
            self.status = Some(format!("{}: {e}", tr("分组保存失败", "Saving group failed")));
        }
        self.reload_stickies();
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn set_group(&mut self, id: Uuid, group: String) {
        // rustick-store/src/sqlite.rs SqliteStore::prepend_sort_order
        let sort_order = self.store.prepend_sort_order(&group).unwrap_or(0);
        if let Some(state) = self.stickies.get_mut(&id) {
            state.note.group_name = group;
            state.note.sort_order = sort_order;
            flush_note(&self.store, state);
            self.last_local_change = Some(std::time::Instant::now());
            return;
        }
        let Ok(Some(mut note)) = self.store.get_note(id) else {
            return;
        };
        note.group_name = group;
        note.sort_order = sort_order;
        note.touch();
        if let Err(e) = self.store.upsert_note(&note) {
            self.status = Some(format!("{}: {e}", tr("分组保存失败", "Saving group failed")));
        }
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn set_note_text(&mut self, id: Uuid, title: String, body: String) {
        if let Some(state) = self.stickies.get_mut(&id) {
            if state.note.readonly {
                return;
            }
            if state.note.title == title && state.note.body == body {
                return;
            }
            state.note.title = title;
            state.note.body = body;
            state.dirty = true;
            state.last_edit = Some(std::time::Instant::now());
            return;
        }
        // rustick-store/src/sqlite.rs NoteStore::get_note / upsert_note
        let Ok(Some(mut note)) = self.store.get_note(id) else {
            return;
        };
        if note.readonly {
            return;
        }
        if note.title == title && note.body == body {
            return;
        }
        note.title = title;
        note.body = body;
        note.touch();
        if let Err(err) = self.store.upsert_note(&note) {
            self.status = Some(format!("{}: {err}", tr("保存失败", "Save failed")));
        }
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn set_readonly(&mut self, id: Uuid, readonly: bool) {
        if let Some(state) = self.stickies.get_mut(&id) {
            if state.note.readonly == readonly {
                return;
            }
            state.note.readonly = readonly;
            // rustick-app/src/sticky.rs flush_note
            flush_note(&self.store, state);
            self.last_local_change = Some(std::time::Instant::now());
            return;
        }
        let Ok(Some(mut note)) = self.store.get_note(id) else {
            return;
        };
        if note.readonly == readonly {
            return;
        }
        note.readonly = readonly;
        note.touch();
        if let Err(e) = self.store.upsert_note(&note) {
            self.status = Some(format!("{}: {e}", tr("保存失败", "Save failed")));
        }
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn reorder_note(&mut self, id: Uuid, before: Option<Uuid>) {
        self.flush_all();
        // rustick-store/src/sqlite.rs SqliteStore::reorder_note
        if let Err(e) = self.store.reorder_note(id, before) {
            self.status = Some(format!("{}: {e}", tr("排序保存失败", "Saving order failed")));
            return;
        }
        self.reload_stickies();
        self.last_local_change = Some(std::time::Instant::now());
    }

    fn export_notes(&mut self) {
        self.flush_all();
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr("导出便签", "Export Notes"))
            .add_filter("Zip", &["zip"])
            .set_file_name("rustick-notes.zip")
            .save_file()
        else {
            return;
        };
        let path = if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            path
        } else {
            path.with_extension("zip")
        };
        // rustick-store/src/transfer.rs SqliteStore::export_notes_zip
        match self.store.export_notes_zip(&path) {
            Ok(count) => {
                self.status = Some(
                    tr("已导出 {} 张便签", "Notes exported: {}").replace("{}", &count.to_string()),
                );
            }
            Err(err) => self.status = Some(format!("{}: {err}", tr("导出失败", "Export failed"))),
        }
    }

    fn import_notes(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title(tr("导入便签", "Import Notes"))
            .add_filter("Zip", &["zip"])
            .pick_file()
        else {
            return;
        };
        // rustick-store/src/transfer.rs SqliteStore::import_notes_zip
        match self.store.import_notes_zip(&path) {
            Ok(report) => {
                self.last_local_change = Some(std::time::Instant::now());
                self.status = Some(
                    tr(
                        "已导入 {n} 张，跳过 {s} 张（便签 ID 已存在）",
                        "Notes imported: {n}, skipped: {s} (ID already exists)",
                    )
                    .replace("{n}", &report.imported.to_string())
                    .replace("{s}", &report.skipped.to_string()),
                );
            }
            Err(err) => self.status = Some(format!("{}: {err}", tr("导入失败", "Import failed"))),
        }
    }

    fn hide_all(&mut self) {
        let ids: Vec<Uuid> = self.stickies.keys().copied().collect();
        for id in ids {
            self.hide_sticky(id);
        }
    }

    fn handle_actions(&mut self, actions: Vec<AppAction>, ctx: &egui::Context) {
        for action in actions {
            match action {
                AppAction::NewNote => {
                    self.create_note(true);
                }
                AppAction::OpenSticky(id) => {
                    if self.stickies.contains_key(&id) {
                        ctx.send_viewport_cmd_to(
                            egui::ViewportId::from_hash_of(("sticky", id)),
                            ViewportCommand::Focus,
                        );
                    } else {
                        self.open_sticky(id);
                    }
                }
                AppAction::HideSticky(id) => self.hide_sticky(id),
                AppAction::DeleteNote(id) => self.delete_note(id),
                AppAction::RestoreNote(id) => self.restore_note(id),
                AppAction::PurgeNote(id) => self.purge_note(id),
                AppAction::ShowAll => self.show_all(),
                AppAction::HideAll => self.hide_all(),
                AppAction::OpenManager => {
                    self.manager.visible = true;
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                AppAction::OpenSettings => self.manager.open_settings(),
                AppAction::LanguageChanged => {
                    // rustick-app/src/i18n.rs set_language
                    crate::i18n::set_language(&self.manager.settings.language);
                    if let Some(tray) = &mut self.tray {
                        // rustick-app/src/tray.rs reload_menus
                        tray.reload_menus();
                    }
                    ctx.request_repaint();
                }
                AppAction::SetGroup(id, group) => self.set_group(id, group),
                AppAction::RenameGroup(old, new) => self.rename_group(old, new),
                AppAction::DeleteGroup(group) => {
                    // 分组下的便签回到默认分组（group_name 为空）。
                    let ids: Vec<Uuid> = self
                        .store
                        .list_notes()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|n| n.group_name == group)
                        .map(|n| n.id)
                        .collect();
                    for id in ids {
                        self.set_group(id, String::new());
                    }
                    // rustick-store/src/sqlite.rs SqliteStore::delete_group
                    if let Err(e) = self.store.delete_group(&group) {
                        self.status = Some(format!("{}: {e}", tr("分组保存失败", "Saving group failed")));
                    }
                    self.last_local_change = Some(std::time::Instant::now());
                }
                AppAction::SetNoteText(id, title, body) => self.set_note_text(id, title, body),
                AppAction::SetReadonly(id, readonly) => self.set_readonly(id, readonly),
                AppAction::ReorderNote(id, before) => self.reorder_note(id, before),
                AppAction::ExportNotes => self.export_notes(),
                AppAction::ImportNotes => self.import_notes(),
                AppAction::RegisterSync => self.start_sync(crate::sync::SyncCommand::Register),
                AppAction::ConnectSync => self.start_sync(crate::sync::SyncCommand::Connect),
                AppAction::DisconnectSync => self.start_sync(crate::sync::SyncCommand::Disconnect),
                AppAction::SyncNow => self.start_sync(crate::sync::SyncCommand::SyncNow),
                AppAction::Quit => {
                    self.flush_all();
                    self.quit = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn flush_all(&mut self) {
        for state in self.stickies.values_mut() {
            if state.dirty {
                flush_note(&self.store, state);
                self.last_local_change = Some(std::time::Instant::now());
            } else if state.geom_dirty {
                flush_geometry(&self.store, state);
            }
        }
    }

    fn start_sync(&mut self, command: crate::sync::SyncCommand) {
        if self.sync_worker.is_some() {
            return;
        }
        self.flush_all();
        if let Err(e) = self.store.save_settings(&self.manager.settings) {
            self.manager.status = Some(format!("{}: {e}", tr("保存失败", "Save failed")));
            return;
        }
        self.manager.sync_busy = true;
        self.manager.sync_spin_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
        self.last_sync_attempt = Some(std::time::Instant::now());
        self.manager.status = Some(tr("正在同步…", "Syncing…").into());
        self.sync_worker = Some(crate::sync::SyncWorker::start(
            self.store.db_path().to_path_buf(),
            self.manager.settings.clone(),
            command,
        ));
    }

    fn poll_sync(&mut self) {
        let Some(worker) = &self.sync_worker else {
            return;
        };
        let Some(event) = worker.poll() else {
            return;
        };
        self.sync_worker = None;
        self.manager.sync_busy = false;
        match event {
            crate::sync::SyncEvent::Connected {
                message,
                pulled,
                conflicts,
            } => {
                self.manager.sync_connected = true;
                self.manager.status = Some(format!("{} ({message})", tr("已连接", "Connected")));
                self.flash_if_remote_changes(pulled, conflicts);
                self.reload_after_sync();
            }
            crate::sync::SyncEvent::Disconnected => {
                self.manager.sync_connected = false;
                self.manager.sync_live = false;
                self.manager.status = Some(tr("已断开", "Disconnected").into());
            }
            crate::sync::SyncEvent::Synced {
                message,
                pulled,
                conflicts,
            } => {
                self.manager.sync_connected = true;
                self.manager.status = Some(format!("{} ({message})", tr("同步完成", "Sync complete")));
                self.flash_if_remote_changes(pulled, conflicts);
                self.reload_after_sync();
            }
            crate::sync::SyncEvent::Failed { message } => {
                self.manager.status = Some(format!("{}: {message}", tr("同步失败", "Sync failed")));
            }
        }
        if let Ok(meta) = self.store.get_sync_meta() {
            self.manager.last_sync_at = meta.last_sync_at;
            self.manager.sync_connected = !meta.token.is_empty();
            self.pending_remote_sync = self.last_live_cursor > meta.cursor;
        }
    }

    fn reload_after_sync(&mut self) {
        if let Ok(settings) = self.store.get_settings() {
            let password = self.manager.settings.password.clone();
            self.manager.settings = settings;
            if self.manager.settings.password.is_empty() {
                self.manager.settings.password = password;
            }
        }
        self.reload_stickies();
        // 同步期间的修改和冲突副本还没上传，排到下一次自动同步。
        if self.has_unsynced_notes() {
            self.last_local_change = Some(std::time::Instant::now());
        }
    }

    /// 库里的便签被批量改过后，让打开的便签窗口跟上；未保存的编辑保留。
    fn reload_stickies(&mut self) {
        let ids: Vec<Uuid> = self.stickies.keys().copied().collect();
        for id in ids {
            let Some(note) = self.store.get_note(id).ok().flatten() else {
                self.hide_sticky(id);
                continue;
            };
            if note.is_deleted() || note.is_purged() {
                self.hide_sticky(id);
                continue;
            }
            if let Some(state) = self.stickies.get_mut(&id) {
                if !state.dirty {
                    state.note = note;
                }
            }
        }
    }

    fn flash_if_remote_changes(&mut self, pulled: usize, conflicts: usize) {
        if pulled > 0 || conflicts > 0 {
            self.manager.sync_flash_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1200));
        }
    }

    fn ensure_live_watch(&mut self) {
        let Ok(meta) = self.store.get_sync_meta() else {
            return;
        };
        if meta.token.is_empty() {
            if self.live_watch.take().is_some() {
                self.manager.sync_live = false;
                self.last_live_cursor = 0;
                self.pending_remote_sync = false;
            }
            return;
        }
        let key = format!("{}:{}", self.manager.settings.server_url, meta.token);
        if self.live_watch.as_ref().is_some_and(|watch| watch.key() == key) {
            return;
        }
        self.live_watch = None;
        let config = rustick_sync::SyncConfig {
            server_url: self.manager.settings.server_url.clone(),
            username: self.manager.settings.username.clone(),
            password: self.manager.settings.password.clone(),
            token: meta.token,
            device_id: self.manager.settings.device_id,
        };
        // rustick-app/src/sync.rs LiveWatch::start
        self.live_watch = Some(crate::sync::LiveWatch::start(config));
        self.manager.sync_live = false;
    }

    fn poll_live(&mut self) {
        loop {
            let Some(watch) = &self.live_watch else {
                return;
            };
            let Some(event) = watch.poll() else {
                return;
            };
            match event {
                crate::sync::LiveEvent::Online => self.manager.sync_live = true,
                crate::sync::LiveEvent::Reconnecting => self.manager.sync_live = false,
                crate::sync::LiveEvent::Cursor(cursor) => {
                    self.manager.sync_live = true;
                    self.last_live_cursor = self.last_live_cursor.max(cursor);
                    let local = self
                        .store
                        .get_sync_meta()
                        .map(|meta| meta.cursor)
                        .unwrap_or(0);
                    if !self.manager.sync_busy && cursor > local {
                        self.pending_remote_sync = true;
                    }
                }
            }
        }
    }

    fn has_unsynced_notes(&self) -> bool {
        let Ok(notes) = self.store.list_notes_for_sync() else {
            return false;
        };
        notes
            .iter()
            .any(|note| self.store.note_is_dirty(note).unwrap_or(false))
    }

    fn maybe_auto_sync(&mut self) {
        if self.sync_worker.is_some() || self.manager.sync_busy {
            return;
        }
        let Ok(meta) = self.store.get_sync_meta() else {
            return;
        };
        if meta.token.is_empty() {
            return;
        }
        if !self.startup_sync_done {
            self.startup_sync_done = true;
            self.start_sync(crate::sync::SyncCommand::SyncNow);
            return;
        }
        if self.pending_remote_sync {
            self.pending_remote_sync = false;
            self.start_sync(crate::sync::SyncCommand::SyncNow);
            return;
        }
        if let Some(changed) = self.last_local_change {
            if changed.elapsed() >= std::time::Duration::from_secs(3) {
                self.last_local_change = None;
                self.start_sync(crate::sync::SyncCommand::SyncNow);
                return;
            }
        }
        if self
            .last_sync_attempt
            .is_some_and(|at| at.elapsed() >= std::time::Duration::from_secs(300))
        {
            self.start_sync(crate::sync::SyncCommand::SyncNow);
        }
    }

    fn apply_tray(&mut self, ctx: &egui::Context) {
        let cmds = if let Some(tray) = &self.tray {
            tray.poll()
        } else {
            Vec::new()
        };
        let actions: Vec<AppAction> = cmds
            .into_iter()
            .map(|c| match c {
                TrayCommand::NewNote => AppAction::NewNote,
                TrayCommand::ShowAll => AppAction::ShowAll,
                TrayCommand::HideAll => AppAction::HideAll,
                TrayCommand::OpenManager => AppAction::OpenManager,
                TrayCommand::OpenSettings => AppAction::OpenSettings,
                TrayCommand::ImportNotes => AppAction::ImportNotes,
                TrayCommand::ExportNotes => AppAction::ExportNotes,
                TrayCommand::Quit => AppAction::Quit,
            })
            .collect();
        self.handle_actions(actions, ctx);
    }
}

impl eframe::App for RustickApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.first_frame {
            self.first_frame = false;
            self.restore_open_stickies();
            // 窗口按钮的外观跟随界面主题，不跟随系统，否则两者不一致时失焦看不见。
            ctx.send_viewport_cmd(ViewportCommand::SetTheme(crate::theme::palette().window));
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            self.manager.visible = true;
            self.run_smoke_actions();
            if self.quit {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }

        self.apply_tray(ctx);
        self.poll_sync();
        self.ensure_live_watch();
        self.poll_live();
        self.maybe_auto_sync();
        crate::sticky::fix_ime_commit(ctx);
        #[cfg(target_os = "macos")]
        crate::macos::sync(ctx);

        if ctx.input(|i| i.viewport().close_requested()) && !self.quit {
            // 关掉管理器等于退出整个应用，便签窗口一并结束。
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.flush_all();
            self.quit = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }

        let mut actions = Vec::new();

        // 底部栏：状态提示 / 无托盘时的设置与退出入口（单独占位，不挤压列表高度计算）。
        if self.status.is_some() || self.tray.is_none() {
            egui::TopBottomPanel::bottom("manager-footer").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(status) = &self.status {
                        ui.label(status);
                    }
                    if self.tray.is_none() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(tr("退出", "Quit")).clicked() {
                                actions.push(AppAction::Quit);
                            }
                            if ui.button(tr("设置", "Settings")).clicked() {
                                actions.push(AppAction::OpenSettings);
                            }
                        });
                    }
                });
            });
        }

        let panel = egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin::ZERO);
        egui::CentralPanel::default().frame(panel).show(ctx, |ui| {
            let mut notes = self.store.list_notes().unwrap_or_default();
            for note in &mut notes {
                if let Some(sticky) = self.stickies.get(&note.id) {
                    note.title.clone_from(&sticky.note.title);
                    note.body.clone_from(&sticky.note.body);
                    note.group_name.clone_from(&sticky.note.group_name);
                    note.readonly = sticky.note.readonly;
                    note.sort_order = sticky.note.sort_order;
                    note.updated_at = sticky.note.updated_at;
                }
            }
            // rustick-store/src/sqlite.rs SqliteStore::list_groups
            let groups = self.store.list_groups().unwrap_or_default();
            show_manager(
                ui,
                &notes,
                &groups,
                &self.store,
                &mut self.manager,
                &mut actions,
            );
        });

        if self.manager.settings_open {
            show_settings_viewport(ctx, &self.store, &mut self.manager, &mut actions);
        }

        let ids: Vec<Uuid> = self.stickies.keys().copied().collect();
        for id in ids {
            if let Some(state) = self.stickies.get_mut(&id) {
                let content_dirty = state.dirty;
                show_sticky_viewport(ctx, &self.store, state, &mut actions);
                // 便签窗口自动保存只写本地库，这里补上 3 秒后的自动上传计时。
                if content_dirty && !state.dirty {
                    self.last_local_change = Some(std::time::Instant::now());
                }
            }
        }

        let preview_note = self
            .stickies
            .iter()
            .find(|(_, state)| state.preview.image.is_some())
            .map(|(id, _)| *id);
        if let Some(note_id) = preview_note {
            if let Some(state) = self.stickies.get_mut(&note_id) {
                crate::sticky::show_image_preview(
                    ctx,
                    &self.store,
                    note_id,
                    &mut state.preview,
                );
            }
        } else if let Some(note_id) = self.manager.edit_note {
            if self.manager.preview.image.is_some() {
                crate::sticky::show_image_preview(
                    ctx,
                    &self.store,
                    note_id,
                    &mut self.manager.preview,
                );
            }
        }

        self.handle_actions(actions, ctx);

        let now = std::time::Instant::now();
        let spinning = self.manager.sync_busy
            || self
                .manager
                .sync_spin_until
                .is_some_and(|until| until > now);
        let flashing = self
            .manager
            .sync_flash_until
            .is_some_and(|until| until > now);
        // Poll tray + autosave timers; keep this slow to stay light on CPU.
        if spinning || flashing {
            ctx.request_repaint();
        } else if self.sync_worker.is_some()
            || self.live_watch.is_some()
            || self.last_local_change.is_some()
            || self.pending_remote_sync
            || self.stickies.values().any(|s| s.dirty || s.geom_dirty)
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush_all();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // 便签圆角外侧依赖透明清屏；默认深灰在不透明窗口上会显示成黑框。
        [0.0, 0.0, 0.0, 0.0]
    }
}
