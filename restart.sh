#!/usr/bin/env bash
# 在 macOS 和 Linux 上重新编译并启动 Rustick。
# 用法：
#   ./restart.sh                 调试构建并启动
#   ./restart.sh --release       发布构建后再启动
#   ./restart.sh -- --help       其余参数原样传给程序
#   RUSTICK_X11=1 ./restart.sh   强制 X11 后端（GUI 自动化）
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$root"

os=$(uname -s)
case "$os" in
  Darwin|Linux) ;;
  *)
    printf '只支持 macOS 和 Linux，当前系统是 %s\n' "$os" >&2
    exit 1
    ;;
esac

if ! command -v cargo >/dev/null 2>&1; then
  printf '未找到 cargo。请先安装 Rust：https://rustup.rs\n' >&2
  exit 1
fi

profile=debug
cargo_args=
if [ "${1:-}" = "--release" ]; then
  profile=release
  cargo_args=--release
  shift
fi
# 允许用 -- 分隔脚本参数和程序参数。
if [ "${1:-}" = "--" ]; then
  shift
fi

stop_running() {
  if ! command -v pgrep >/dev/null 2>&1; then
    return 0
  fi
  # 只结束本仓库编译出来的进程，避免误杀已安装的 rustick。
  pids=$(pgrep -f "$root/target/(debug|release)/rustick( |$)" || true)
  if [ -z "$pids" ]; then
    return 0
  fi
  printf '停止已在运行的 Rustick：%s\n' "$pids"
  # shellcheck disable=SC2086
  kill $pids 2>/dev/null || true
  sleep 0.4
  pids=$(pgrep -f "$root/target/(debug|release)/rustick( |$)" || true)
  if [ -n "$pids" ]; then
    # shellcheck disable=SC2086
    kill -9 $pids 2>/dev/null || true
  fi
}

linux_build_hint() {
  if [ "$os" != "Linux" ]; then
    return 0
  fi
  if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists gtk+-3.0 2>/dev/null; then
    return 0
  fi
  cat >&2 <<'EOF'
Linux 上编译需要 GTK 等开发库（托盘 / 文件对话框）。Debian/Ubuntu 可以先安装：
  sudo apt-get install build-essential pkg-config libgtk-3-dev libayatana-appindicator3-dev libxdo-dev
EOF
}

# 先停掉旧进程，否则 Linux 上正在运行的可执行文件无法被覆盖。
stop_running
linux_build_hint

printf '正在编译（%s）…\n' "$profile"
# shellcheck disable=SC2086
cargo build $cargo_args --locked -p rustick-app

bin="$root/target/$profile/rustick"
printf '启动 %s\n' "$bin"
# RUSTICK_X11=1：强制 X11，便于 wmctrl/xdotool（GNOME Wayland 下常用）
if [ "${RUSTICK_X11:-}" = "1" ]; then
  printf '使用 X11 后端（RUSTICK_X11=1）\n'
  exec env -u WAYLAND_DISPLAY WINIT_UNIX_BACKEND=x11 GDK_BACKEND=x11 "$bin" "$@"
fi
exec "$bin" "$@"
