# Rustick

跨平台桌面便签（Ubuntu / macOS / Windows），原生 Rust + egui，本地 SQLite 存储。默认可离线使用；配置自建服务器后可在多台设备之间同步。

## 功能（Phase 1）

- 启动后打开便签列表管理器；关闭管理器即退出应用。托盘可继续新建、显示或隐藏便签
- 多便签窗口：颜色、置顶、折叠、透明度（平台能力不足时降级）
- Markdown 正文 + 图片附件（`attachment://`）
- 自动保存；重启恢复上次打开的便签
- 数据模型预留 `revision` / 软删除，便于二期同步
- 设置里可注册/连接自建服务器，同步便签、附件、分组和回收站

## 开发

使用稳定版 Rust。Debian / Ubuntu 开发机建议安装：

```bash
sudo apt-get install build-essential pkg-config libgtk-3-dev libayatana-appindicator3-dev libxdo-dev
```

桌面需可用的 OpenGL 驱动、中文字体（推荐 `fonts-noto-cjk`）以及系统文件选择器（`xdg-desktop-portal`）。macOS 需 Xcode Command Line Tools。

```bash
cargo test --workspace --locked
./restart.sh                 # 调试构建并启动
./restart_server.sh          # 后台启动自建同步服务（默认 0.0.0.0:8787，日志 target/rustick-server.log）
RUSTICK_DATA_DIR=/tmp/rustick-a ./target/debug/rustick   # 独立数据目录，便于本机多开
./restart.sh --release       # 发布构建并启动
./restart_server.sh --release
RUSTICK_X11=1 ./restart.sh --release   # 强制 X11（GNOME Wayland 下给 wmctrl 用）
```

若托盘不可用，应用会自动打开管理器窗口。

GUI 冒烟（无需鼠标注入）：

```bash
./scripts/gui-smoke-actions.sh    # 应用内 RUSTICK_SMOKE_ACTIONS
./scripts/gui-smoke-xdotool.sh    # 窗口映射/激活/移动
./scripts/ensure-ydotool.sh       # 配置/拉起 ydotoold（需 input 组）
```

## 数据目录

| 平台 | 路径 |
|------|------|
| Linux | `~/.local/share/rustick/` |
| macOS | `~/Library/Application Support/rustick/` |
| Windows | `%APPDATA%\rustick\` |

内含 `rustick.db` 与 `attachments/`。

## 打包

```bash
./package-deb.sh  # Linux amd64 的 .deb；其他系统需 Docker
./package-mac.sh  # macOS，生成本机架构的 app 和 zip
```

产物在 `dist/`。Debian 包名与命令均为 `rustick`。macOS 脚本仅使用本机临时签名，不包含公证。图标源文件是 `packaging/icon.svg`（应用）和 `packaging/tray.svg`（macOS 菜单栏），修改后需重新导出同目录的 PNG：`icon.png` 512、`icon@2x.png` 1024、`tray.png` 72 像素。

## 仓库结构

```
crates/rustick-core    # 模型与 NoteStore trait
crates/rustick-store   # SQLite + 附件文件
crates/rustick-sync    # 同步客户端
crates/rustick-server  # 自建同步服务（SQLite）
crates/rustick-app     # egui UI / 托盘 / 多窗口
packaging/            # 图标等打包资源
```

设计文档：[`docs/superpowers/specs/2026-12-21-rustick-design.md`](docs/superpowers/specs/2026-12-21-rustick-design.md)

## License

MIT
