# Rustick Phase 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship a local-only native Rust sticky-notes app (egui) with Markdown + image attachments, tray, multi-window stickies, and sync-ready SQLite schema.

**Architecture:** Cargo workspace with `rustick-core` (models + `NoteStore` trait), `rustick-store` (SQLite + files), `rustick-app` (egui/eframe UI, tray, viewports).

**Tech Stack:** Rust 2021, egui/eframe, rusqlite, uuid, chrono, serde, directories, image, tray-icon, arboard (optional paste)

## Global Constraints

- Native Rust only — no WebView/Tauri for Phase 1
- Phase 1 is offline; sync fields exist but sync crate is deferred
- Window geometry is device-local and must not be treated as syncable content
- Soft delete via `deleted_at`; never hard-delete rows needed for future sync tombstones until Phase 2 policy says otherwise (Phase 1 may vacuum attachments for deleted notes)
- Opacity clamped to 0.3–1.0; colors: Yellow, Blue, Pink, Green, Gray
- Autosave debounce 300–500ms; flush on quit
- Respond / docs in project may be Chinese; code identifiers in English

---

## File Structure

```
Cargo.toml                          # workspace
crates/rustick-core/Cargo.toml
crates/rustick-core/src/lib.rs
crates/rustick-core/src/model.rs    # Note, Attachment, Color, WindowState, Settings
crates/rustick-core/src/store.rs    # NoteStore trait + errors
crates/rustick-store/Cargo.toml
crates/rustick-store/src/lib.rs
crates/rustick-store/src/sqlite.rs  # schema + NoteStore impl
crates/rustick-store/src/paths.rs   # data dir helpers
crates/rustick-app/Cargo.toml
crates/rustick-app/src/main.rs
crates/rustick-app/src/app.rs       # App state, viewport routing
crates/rustick-app/src/sticky.rs    # sticky viewport UI
crates/rustick-app/src/manager.rs   # manager window UI
crates/rustick-app/src/tray.rs      # system tray
README.md                           # build/run notes
```

---

### Task 1: Workspace + core models + NoteStore trait

**Files:**
- Create: `Cargo.toml`, `crates/rustick-core/Cargo.toml`, `crates/rustick-core/src/lib.rs`, `crates/rustick-core/src/model.rs`, `crates/rustick-core/src/store.rs`
- Test: `crates/rustick-core/src/model.rs` (inline `#[cfg(test)]`)

**Interfaces:**
- Produces: `Note`, `NoteColor`, `Attachment`, `WindowState`, `AppSettings`, `NoteStore` trait, `StoreError`

- [ ] **Step 1: Scaffold workspace and core crate**

Root `Cargo.toml`:

```toml
[workspace]
resolver = "2"
members = [
    "crates/rustick-core",
    "crates/rustick-store",
    "crates/rustick-app",
]
```

`rustick-core` depends on: `uuid` (v4 + serde), `chrono` (serde), `serde`, `thiserror`.

- [ ] **Step 2: Write failing tests for revision bump and opacity clamp**

```rust
#[test]
fn bump_revision_increments() {
    let mut n = Note::new("t");
    let r = n.revision;
    n.touch();
    assert_eq!(n.revision, r + 1);
}

#[test]
fn opacity_clamped() {
    let mut n = Note::new("t");
    n.set_opacity(0.1);
    assert!((n.opacity - 0.3).abs() < f32::EPSILON);
    n.set_opacity(2.0);
    assert!((n.opacity - 1.0).abs() < f32::EPSILON);
}
```

- [ ] **Step 3: Implement models + trait**

`Note::new`, `touch()` (updates `updated_at` + `revision`), `set_opacity`, `soft_delete`.  
`NoteStore` methods: `list_notes`, `get_note`, `upsert_note`, `soft_delete_note`, `list_attachments`, `add_attachment`, `remove_attachment`, `get_window_state`, `upsert_window_state`, `list_open_windows`, `get_settings`, `save_settings`.

- [ ] **Step 4: Run tests**

Run: `cargo test -p rustick-core`  
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/rustick-core
git commit -m "feat(core): add note models and NoteStore trait"
```

---

### Task 2: SQLite store + attachments on disk

**Files:**
- Create: `crates/rustick-store/Cargo.toml`, `crates/rustick-store/src/lib.rs`, `crates/rustick-store/src/paths.rs`, `crates/rustick-store/src/sqlite.rs`
- Test: `crates/rustick-store/src/sqlite.rs` tests using tempdir

**Interfaces:**
- Consumes: `NoteStore`, models from `rustick-core`
- Produces: `SqliteStore::open(path: &Path) -> Result<Self, StoreError>`

- [ ] **Step 1: Write integration-style unit test (temp DB)**

```rust
#[test]
fn create_and_list_note() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("t.db")).unwrap();
    let note = Note::new("hello");
    store.upsert_note(&note).unwrap();
    let list = store.list_notes().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "hello");
}
```

Cover: soft delete hides from default list, revision persists, attachment file written + markdown ref helper, window_state roundtrip, corrupt reopen creates backup (optional if timeboxed).

- [ ] **Step 2: Implement schema + SqliteStore**

Tables: `notes`, `attachments`, `window_state`, `settings`.  
Attachments directory sibling to DB: `{data_parent}/attachments/`.

- [ ] **Step 3: `cargo test -p rustick-store`** — Expected: PASS

- [ ] **Step 4: Commit**

```bash
git commit -m "feat(store): SQLite NoteStore with attachments"
```

---

### Task 3: egui app shell — tray, manager, single sticky

**Files:**
- Create: `crates/rustick-app/Cargo.toml`, `main.rs`, `app.rs`, `sticky.rs`, `manager.rs`, `tray.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: `SqliteStore` via `Arc<Mutex<...>>` or interior pattern suited to egui
- Produces: runnable `rustick` binary

- [ ] **Step 1: Minimal eframe window that opens DB in data dir and shows manager list**

- [ ] **Step 2: Add sticky viewport for one note (edit title/body, autosave debounce)**

- [ ] **Step 3: Tray: New / Open manager / Quit**

- [ ] **Step 4: Manual smoke on Linux; `cargo build -p rustick-app --release`**

- [ ] **Step 5: Commit**

```bash
git commit -m "feat(app): tray, manager, and sticky viewport shell"
```

---

### Task 4: Sticky behaviors + restore + attachments UI

**Files:**
- Modify: `sticky.rs`, `app.rs`, `manager.rs`

- [ ] **Step 1: Color / collapse / pin / opacity controls; persist window_state; restore open stickies on launch**

- [ ] **Step 2: Image attach (file dialog or drop) → store attachment → insert `attachment://` markdown; render images in preview or inline area**

- [ ] **Step 3: Hide vs delete semantics; show all / hide all from tray**

- [ ] **Step 4: Settings placeholder fields in manager (URL/user/password unused)**

- [ ] **Step 5: Commit**

```bash
git commit -m "feat(app): sticky behaviors, restore, and image attachments"
```

---

### Task 5: Polish README + Phase 1 verification

**Files:**
- Modify: `README.md`

- [ ] **Step 1: Document build/run, data dir, feature list, Phase 2 deferred**

- [ ] **Step 2: Run `cargo test --workspace` and `cargo build -p rustick-app --release`**

- [ ] **Step 3: Commit**

```bash
git commit -m "docs: Phase 1 usage and verification notes"
```

---

## Spec Coverage Check

| Spec item | Task |
|---|---|
| egui native multi-window | 3–4 |
| Desktop-first + tray + manager | 3–4 |
| Markdown + attachments | 2, 4 |
| Color/pin/collapse/opacity | 4 |
| SQLite + sync fields | 1–2 |
| Autosave / error handling | 3–4 |
| Unit tests core/store | 1–2 |
| Settings placeholders | 4 |

## Execution

User authorized end-to-end implementation in this session: execute tasks inline sequentially with commits after each task.
