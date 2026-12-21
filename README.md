# Rustick

跨平台桌面便签（Ubuntu / macOS / Windows），原生 Rust + egui，本地 SQLite 存储。第一版离线可用；二期计划支持自建服务器同步。

## 功能（Phase 1）

- 桌面优先：托盘常驻，按需打开管理器
- 多便签窗口：颜色、置顶、折叠、透明度（平台能力不足时降级）
- Markdown 正文 + 图片附件（`attachment://`）
- 自动保存；重启恢复上次打开的便签
- 数据模型预留 `revision` / 软删除，便于二期同步

## 构建与运行

```bash
cargo run -p rustick-app
# 或
cargo build -p rustick-app --release
./target/release/rustick
```

依赖：Rust 1.70+。Linux 托盘通常需要 StatusNotifier / AppIndicator 相关库；若托盘不可用，应用会自动打开管理器窗口。

## 数据目录

| 平台 | 路径 |
|------|------|
| Linux | `~/.local/share/rustick/` |
| macOS | `~/Library/Application Support/rustick/` |
| Windows | `%APPDATA%\rustick\` |

内含 `rustick.db` 与 `attachments/`。

## 仓库结构

```
crates/rustick-core   # 模型与 NoteStore trait
crates/rustick-store  # SQLite + 附件文件
crates/rustick-app    # egui UI / 托盘 / 多窗口
```

设计文档：[`docs/superpowers/specs/2026-12-21-rustick-design.md`](docs/superpowers/specs/2026-12-21-rustick-design.md)

## License

MIT
