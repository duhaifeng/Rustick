#!/usr/bin/env bash
# Run ydotool with input-group privileges for this project.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
"$root/ensure-ydotool.sh" >/dev/null
INPUT_GID=$(getent group input | cut -d: -f3)
cur=$(id -G | tr ' ' ',')
SOCK="${YDOTOOL_SOCKET:-/run/user/$(id -u)/ydotool.socket}"
exec sudo setpriv --reuid="$(id -u)" --regid="$(id -g)" --groups="${cur},${INPUT_GID}" \
  -- env YDOTOOL_SOCKET="$SOCK" ydotool "$@"