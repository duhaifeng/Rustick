#!/usr/bin/env bash
# 在 macOS 上把 Rustick 打成 .app，并压缩成 zip。
# 图标使用 packaging/icon@2x.png。
# 用法：./package-mac.sh
# 产物：dist/Rustick.app
#       dist/Rustick_<版本>_macos_<架构>.zip
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$root"

if [ "$(uname -s)" != "Darwin" ]; then
  printf 'package-mac.sh 只能在 macOS 上运行。\n' >&2
  exit 1
fi

for cmd in cargo sips iconutil ditto; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    printf '缺少工具：%s\n' "$cmd" >&2
    exit 1
  fi
done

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

arch=$(uname -m)
icon="$root/packaging/icon@2x.png"
if [ ! -f "$icon" ]; then
  printf '找不到图标：%s\n' "$icon" >&2
  exit 1
fi

# 清空 dist 里的全部内容，但保留目录本身。
clean_dist() {
  mkdir -p "$root/dist"
  find "$root/dist" -mindepth 1 -delete
}

clean_dist
printf '正在编译发布版本…\n'
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --locked -p rustick-app
bin="$root/target/release/rustick"
if [ ! -f "$bin" ]; then
  printf '没有找到编译产物：%s\n' "$bin" >&2
  exit 1
fi
if command -v otool >/dev/null 2>&1 && otool -L "$bin" | grep -q WebKit.framework; then
  printf '拒绝打包依赖 WebKit 的程序：%s\n' "$bin" >&2
  exit 1
fi

app="$root/dist/Rustick.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 0755 "$bin" "$app/Contents/MacOS/rustick"
strip -x "$app/Contents/MacOS/rustick" 2>/dev/null || true

icon_tmp=$(mktemp -d)
trap 'rm -rf "$icon_tmp"' EXIT
iconset="$icon_tmp/AppIcon.iconset"
mkdir -p "$iconset"
# 名称和像素尺寸是 iconutil 要求的对应关系。
render_size() {
  name=$1
  size=$2
  sips -z "$size" "$size" "$icon" --out "$iconset/$name" >/dev/null
}
render_size icon_16x16.png 16
render_size icon_16x16@2x.png 32
render_size icon_32x32.png 32
render_size icon_32x32@2x.png 64
render_size icon_128x128.png 128
render_size icon_128x128@2x.png 256
render_size icon_256x256.png 256
render_size icon_256x256@2x.png 512
render_size icon_512x512.png 512
render_size icon_512x512@2x.png 1024
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleDisplayName</key>
  <string>Rustick</string>
  <key>CFBundleExecutable</key>
  <string>rustick</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>dev.rustick.notes</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleLocalizations</key>
  <array>
    <string>zh-Hans</string>
    <string>en</string>
  </array>
  <key>CFBundleName</key>
  <string>Rustick</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.productivity</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF
printf 'APPL????' > "$app/Contents/PkgInfo"

if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$app"
fi

zip="$root/dist/Rustick_${version}_macos_${arch}.zip"
ditto -c -k --keepParent "$app" "$zip"
printf '已生成 %s\n' "$app"
printf '已生成 %s\n' "$zip"
