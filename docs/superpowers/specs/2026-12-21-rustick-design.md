# Rustick Design Spec

**Date:** 2026-12-21  
**Status:** Approved for Phase 1 implementation  
**License:** MIT

## Goal

Build a cross-platform sticky-notes desktop app (Ubuntu, macOS, Windows) in native Rust: low memory, easy to package. Phase 1 is local-only. Phase 2 adds sync to a user-configured self-hosted server (URL + username + password).

## Phase 1 Scope

**In:**

- Native Rust UI with **egui** (multi-viewport)
- Desktop-first stickies + optional manager window + system tray
- Markdown body with limited formatting shortcuts; images as attachments
- Sticky behaviors: color, always-on-top, collapse/expand, opacity (graceful degrade per OS)
- Local SQLite + attachment files on disk
- Data model ready for sync (`id`, `revision`, soft delete)

**Out:**

- Sync protocol / conflict resolution / server implementation
- Full WYSIWYG rich-text engine
- End-to-end UI automation frameworks

## Architecture

```
Rustick/
├── Cargo.toml                 # workspace
├── crates/
│   ├── rustick-core/          # models, commands, storage traits
│   ├── rustick-store/         # SQLite + filesystem attachments
│   └── rustick-app/           # egui UI, tray, window lifecycle
└── (Phase 2) rustick-sync/    # HTTP client for self-hosted sync
```

**Data flow (Phase 1):** UI event → core command → store persist → refresh open viewports. No network.

### Crate responsibilities

| Crate | Responsibility |
|---|---|
| `rustick-core` | `Note`, `Attachment`, `WindowState`, `Settings` types; `NoteStore` trait; pure helpers (revision bump, soft delete) |
| `rustick-store` | SQLite schema/migrations; implement `NoteStore`; attachment file I/O under app data dir |
| `rustick-app` | egui app loop; tray; sticky viewports; manager window; debounced autosave |

## Data Model

### Note

| Field | Type | Notes |
|---|---|---|
| `id` | UUID | Stable across machines |
| `title` | string | Shown when collapsed |
| `body` | string | Markdown |
| `color` | enum | Yellow, Blue, Pink, Green, Gray (extensible) |
| `opacity` | f32 | Clamped 0.3–1.0 |
| `pinned` | bool | Always-on-top intent |
| `collapsed` | bool | Title bar only |
| `created_at` / `updated_at` | UTC datetime | |
| `revision` | u64 | Monotonic; increments on content/meta change |
| `deleted_at` | optional UTC | Soft delete / tombstone |

### Attachment

| Field | Type | Notes |
|---|---|---|
| `id` | UUID | |
| `note_id` | UUID | FK |
| `filename` | string | Original name |
| `mime` | string | e.g. `image/png` |
| `sha256` | string | Content hash |
| `relative_path` | string | Under attachments root |

Body references use `![alt](attachment://{id})`. Files live at `{data_dir}/attachments/{note_id}/{id}`.

### Window state (device-local, not synced)

Per note (when opened on desktop): position, size, whether currently open. Stored in SQLite `window_state` table or equivalent. Phase 2 sync must **exclude** this table.

### Settings (Phase 1 placeholders)

- `server_url`, `username`, `password` (password stored via OS keyring if available, else encrypted-at-rest local secret — Phase 1 may only persist empty placeholders in settings table)
- `device_id` UUID generated once

### Paths

Use platform data dirs (e.g. `directories` crate):

- Linux: `~/.local/share/rustick/`
- macOS: `~/Library/Application Support/rustick/`
- Windows: `%APPDATA%\rustick\`

Files: `rustick.db`, `attachments/`.

## UI / Interaction

### Startup (desktop-first)

1. Start tray icon.
2. Restore stickies that were open last session (geometry + pin/collapse/opacity/color).
3. Do **not** open manager by default.
4. First run: create one blank sticky + brief tray hint.

### Tray menu

- New note
- Show all / Hide all
- Open manager
- Quit (flush saves)

### Sticky window

- Title bar: drag, collapse, color, pin, opacity, close
- **Close** hides the window (keeps note); **Delete** removes via manager or sticky menu
- Body: Markdown editor; toolbar inserts bold/list shortcuts; images via insert/drag-drop → attachment
- Collapsed: title bar only

### Manager window

- List, search, create/delete, show/hide on desktop
- Open selected on desktop
- Settings placeholder for sync fields (Phase 2)

### Platform capabilities

Abstract pin/opacity/borderless behind a small adapter. If unsupported, disable control and keep app running.

## Persistence & Errors

- Autosave with debounce (~300–500ms) after edits; force flush on quit
- Store failure: show short UI error; keep in-memory content; allow retry
- Corrupt DB on startup: rename/backup broken file, create fresh DB
- Attachment write failure: no dangling `attachment://` reference

## Testing

- Unit tests in `rustick-core` / `rustick-store`: CRUD, soft delete, revision bump, attachment link/cleanup
- Manual checklist for app: new, restore, collapse, pin, opacity degrade, tray, restart
- Release build smoke on Ubuntu first; macOS/Windows later

## Phase 2 Preview (not implemented now)

- Crate `rustick-sync`: HTTP client; user configures server URL, username, password
- Sync notes + attachments using `id` / `revision` / soft-delete tombstones
- Window geometry remains local-only

## Success Criteria (Phase 1)

1. Single (or few) native binaries; no embedded browser engine required
2. Create/edit/hide/delete notes with Markdown + image attachments locally
3. Multiple sticky windows + tray + optional manager
4. Color, pin, collapse, opacity (or documented degrade)
5. Restart restores open stickies
6. Schema includes sync-oriented fields without implementing sync
