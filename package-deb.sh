#!/usr/bin/env bash
# 把 Rustick 打成 linux/amd64 的 .deb。
# 在 Linux x86_64 上直接编译；在 macOS 或其他架构上通过 Docker 编译。
# 用法：./package-deb.sh
# 产物：dist/rustick_<版本>_amd64.deb
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$root"

version=$(awk '
  $0 == "[workspace.package]" { in_sec=1; next }
  /^\[/ { in_sec=0 }
  in_sec && /^version *=/ {
    if (match($0, /"[^"]+"/)) { print substr($0, RSTART+1, RLENGTH-2); exit }
  }
' "$root/Cargo.toml")
if [ -z "$version" ]; then
  printf '无法从 Cargo.toml 的 [workspace.package] 读取版本号\n' >&2
  exit 1
fi

if [ -z "${DEB_MAINTAINER:-}" ]; then
  name=$(git -C "$root" config user.name 2>/dev/null || true)
  email=$(git -C "$root" config user.email 2>/dev/null || true)
  if [ -n "$name" ] && [ -n "$email" ]; then
    DEB_MAINTAINER="$name <$email>"
  else
    DEB_MAINTAINER="Rustick <rustick@localhost>"
  fi
fi

build_deps='build-essential ca-certificates pkg-config libgtk-3-dev libayatana-appindicator3-dev libxdo-dev dpkg-dev file binutils'

install_build_deps() {
  if [ "$(id -u)" -ne 0 ]; then
    printf '缺少编译依赖。请用 root 安装：\n  sudo apt-get install %s\n' "$build_deps" >&2
    exit 1
  fi
  export DEBIAN_FRONTEND=noninteractive
  apt-get update
  # shellcheck disable=SC2086
  apt-get install -y --no-install-recommends $build_deps
}

ensure_native_tools() {
  missing=
  for cmd in cargo dpkg-deb pkg-config file; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
      missing="$missing $cmd"
    fi
  done
  if [ -n "$missing" ]; then
    printf '缺少工具：%s\nDebian/Ubuntu 可安装：\n  sudo apt-get install %s\n并安装 Rust：https://rustup.rs\n' "$missing" "$build_deps" >&2
    exit 1
  fi
  if ! pkg-config --exists gtk+-3.0 2>/dev/null; then
    printf '缺少 GTK 开发库。请安装：\n  sudo apt-get install %s\n' "$build_deps" >&2
    exit 1
  fi
}

# 清空 dist 里的全部内容，但保留目录本身（Docker 挂载点不能删掉）。
clean_dist() {
  mkdir -p "$root/dist"
  find "$root/dist" -mindepth 1 -delete
}

pack_deb() {
  clean_dist
  if [ -z "${CARGO_TARGET_DIR:-}" ]; then
    export CARGO_TARGET_DIR="$root/target"
  fi
  printf '正在为 x86_64-unknown-linux-gnu 编译发布版本…\n'
  cargo build --release --locked --target x86_64-unknown-linux-gnu -p rustick-app

  bin="$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/rustick"
  if [ ! -f "$bin" ]; then
    # 本机默认目标时产物也可能在 release/ 下。
    if [ -f "$CARGO_TARGET_DIR/release/rustick" ]; then
      bin="$CARGO_TARGET_DIR/release/rustick"
    else
      printf '没有找到编译产物：%s\n' "$bin" >&2
      exit 1
    fi
  fi
  if command -v file >/dev/null 2>&1 && ! file "$bin" | grep -q 'x86-64'; then
    printf '产物不是 amd64 可执行文件：%s\n' "$(file "$bin")" >&2
    exit 1
  fi
  if command -v readelf >/dev/null 2>&1 && readelf -d "$bin" | grep -q libwebkit; then
    printf '拒绝打包依赖 WebKit 的程序：%s\n' "$bin" >&2
    exit 1
  fi

  stage=$(mktemp -d)
  shlib_work=$(mktemp -d)
  trap 'rm -rf "$stage" "$shlib_work"' EXIT
  install -d -m 0755 \
    "$stage/DEBIAN" \
    "$stage/usr/bin" \
    "$stage/usr/share/applications" \
    "$stage/usr/share/icons/hicolor/512x512/apps"
  install -m 0755 "$bin" "$stage/usr/bin/rustick"
  install -m 0644 "$root/packaging/icon.png" \
    "$stage/usr/share/icons/hicolor/512x512/apps/rustick.png"

  # 文件名和 StartupWMClass 必须与窗口 app_id / WM_CLASS 一致（main.rs with_app_id），
  # 否则 GNOME 无法把运行中的窗口关联到桌面入口，Ubuntu 程序坞就不显示图标。
  cat > "$stage/usr/share/applications/dev.rustick.notes.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Rustick
Comment=Desktop sticky notes
Comment[zh_CN]=桌面便签
Exec=rustick
Icon=rustick
Terminal=false
Categories=Utility;TextTools;Office;
StartupWMClass=dev.rustick.notes
EOF

  shlibs=
  if command -v dpkg-shlibdeps >/dev/null 2>&1; then
    # dpkg-shlibdeps 会读取当前目录的 debian/control，不能放进打包目录。
    mkdir -p "$shlib_work/debian"
    printf 'Source: rustick\n\nPackage: rustick\nArchitecture: amd64\n' > "$shlib_work/debian/control"
    set +e
    shlibs_out=$(
      cd "$shlib_work"
      dpkg-shlibdeps --ignore-missing-info -O "$stage/usr/bin/rustick" 2>"$shlib_work/shlibdeps.err"
    )
    shlibs_status=$?
    set -e
    if [ "$shlibs_status" -ne 0 ] && [ -s "$shlib_work/shlibdeps.err" ]; then
      printf 'dpkg-shlibdeps 提示：\n' >&2
      cat "$shlib_work/shlibdeps.err" >&2
    fi
    shlibs=$(printf '%s\n' "$shlibs_out" | sed -n 's/^shlibs:Depends=//p')
  fi
  runtime='libegl1, libgl1, libwayland-client0, libwayland-cursor0, libwayland-egl1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libdbus-1-3, libgtk-3-0, xdg-desktop-portal'
  recommends='libayatana-appindicator3-1 | libappindicator3-1, xdg-desktop-portal-gtk | xdg-desktop-portal-backend, fonts-noto-cjk'
  if [ -n "$shlibs" ]; then
    depends="$shlibs, $runtime"
  else
    depends="libc6, $runtime"
  fi

  installed_size=$(du -sk "$stage/usr" | awk '{print $1}')
  cat > "$stage/DEBIAN/control" <<EOF
Package: rustick
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Maintainer: $DEB_MAINTAINER
Installed-Size: $installed_size
Depends: $depends
Recommends: $recommends
Description: Rustick desktop sticky notes
 原生界面的跨平台桌面便签。
EOF

  chmod 755 "$stage"
  out="$root/dist/rustick_${version}_amd64.deb"
  deb_args=
  if dpkg-deb --help 2>&1 | grep -q root-owner-group; then
    deb_args=--root-owner-group
  fi
  # shellcheck disable=SC2086
  dpkg-deb $deb_args --build "$stage" "$out"
  if [ -n "${HOST_UID:-}" ] && [ -n "${HOST_GID:-}" ]; then
    chown "$HOST_UID:$HOST_GID" "$out" "$root/dist" 2>/dev/null || true
  fi
  printf '已生成 %s\n' "$out"
}

run_in_docker() {
  if ! command -v docker >/dev/null 2>&1; then
    printf '当前系统不是 Linux amd64，需要 Docker 才能打 amd64 deb。\n' >&2
    exit 1
  fi
  if ! docker info >/dev/null 2>&1; then
    printf 'Docker 没有在运行。请先启动 Docker 后再执行 ./package-deb.sh\n' >&2
    exit 1
  fi
  printf '使用 Docker（linux/amd64）打包…\n'
  mkdir -p "$root/dist"
  # 只挂载源码和产物目录，避免把本机 target 送进容器。
  docker run --rm --platform linux/amd64 \
    -e IN_DOCKER=1 \
    -e DEB_MAINTAINER="$DEB_MAINTAINER" \
    -e HOST_UID="$(id -u)" \
    -e HOST_GID="$(id -g)" \
    -e CARGO_TARGET_DIR=/tmp/rustick-target \
    -v "$root/Cargo.toml:/work/Cargo.toml:ro" \
    -v "$root/Cargo.lock:/work/Cargo.lock:ro" \
    -v "$root/crates:/work/crates:ro" \
    -v "$root/packaging:/work/packaging:ro" \
    -v "$root/package-deb.sh:/work/package-deb.sh:ro" \
    -v "$root/dist:/work/dist" \
    -v rustick-cargo-registry:/usr/local/cargo/registry \
    -v rustick-cargo-git:/usr/local/cargo/git \
    -w /work \
    rust:1-bookworm \
    bash /work/package-deb.sh --inside
}

if [ "${1:-}" = "--inside" ] || [ "${IN_DOCKER:-}" = "1" ]; then
  if [ "$(uname -s)" != "Linux" ] || [ "$(uname -m)" != "x86_64" ]; then
    printf '打包步骤必须在 Linux x86_64 环境中运行。\n' >&2
    exit 1
  fi
  if [ "${IN_DOCKER:-}" = "1" ]; then
    install_build_deps
  else
    ensure_native_tools
  fi
  if command -v rustup >/dev/null 2>&1; then
    rustup target add x86_64-unknown-linux-gnu
  fi
  pack_deb
  exit 0
fi

if [ "$(uname -s)" = "Linux" ] && [ "$(uname -m)" = "x86_64" ]; then
  ensure_native_tools
  if command -v rustup >/dev/null 2>&1; then
    rustup target add x86_64-unknown-linux-gnu
  fi
  pack_deb
else
  run_in_docker
fi
