#!/usr/bin/env bash
# Ensure ydotoold is reachable for the current user (even if login session
# has not picked up the `input` group yet).
set -eu

INPUT_GID=$(getent group input | cut -d: -f3)
if [ -z "$INPUT_GID" ]; then
  printf '缺少 input 组，请先: sudo groupadd -f input && sudo usermod -aG input "$USER"\n' >&2
  exit 1
fi

if ! id -nG | tr ' ' '\n' | grep -qx input; then
  # Membership exists in /etc/group but not this session — still usable via setpriv.
  if ! getent group input | grep -q "\b$(id -un)\b" && ! getent group input | grep -q ":$(id -un)"; then
    printf '当前用户不在 input 组。正在添加…\n' >&2
    sudo usermod -aG input "$(id -un)"
  fi
fi

if [ ! -e /dev/uinput ]; then
  printf '/dev/uinput 不存在\n' >&2
  exit 1
fi

# Best-effort permissions (udev rule should persist across reboot).
if [ "$(stat -c '%G' /dev/uinput 2>/dev/null || true)" != "input" ] || [ "$(stat -c '%a' /dev/uinput)" != "660" ]; then
  sudo chgrp input /dev/uinput 2>/dev/null || true
  sudo chmod 660 /dev/uinput 2>/dev/null || true
fi

SOCK="${YDOTOOL_SOCKET:-/run/user/$(id -u)/ydotool.socket}"
export YDOTOOL_SOCKET="$SOCK"

run_with_input() {
  local cur
  cur=$(id -G | tr ' ' ',')
  sudo setpriv --reuid="$(id -u)" --regid="$(id -g)" --groups="${cur},${INPUT_GID}" -- "$@"
}

if ! pgrep -u "$(id -u)" -x ydotoold >/dev/null 2>&1; then
  rm -f "$SOCK"
  run_with_input env HOME="$HOME" XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}" \
    ydotoold -p "$SOCK" -P 0660 >/tmp/ydotoold-rustick.log 2>&1 &
  sleep 0.6
fi

if [ ! -S "$SOCK" ]; then
  printf 'ydotoold 未就绪: %s\n' "$SOCK" >&2
  cat /tmp/ydotoold-rustick.log 2>/dev/null || true
  exit 1
fi

# Smoke the client.
run_with_input env YDOTOOL_SOCKET="$SOCK" ydotool help >/dev/null
printf 'ydotool ok socket=%s\n' "$SOCK"
