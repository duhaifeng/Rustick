#!/usr/bin/env bash
# End-to-end GUI smoke using in-app RUSTICK_SMOKE_ACTIONS (no click injection).
# Also verifies wmctrl can see windows under X11.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
DATA="${RUSTICK_SMOKE_DATA:-/tmp/rustick-gui-actions}"
DB="$DATA/rustick/rustick.db"
BIN="$root/target/release/rustick"

mkdir -p "$DATA/rustick" "$DATA/config"
pkill -f "$BIN" 2>/dev/null || true
sleep 0.4

test -x "$BIN" || (cd "$root" && cargo build -p rustick-app --release)
rm -f "$DB"
(cd "$root" && cargo run -q -p rustick-store --example seed_smoke -- "$DB")

export XDG_DATA_HOME="$DATA" XDG_CONFIG_HOME="$DATA/config"
export RUSTICK_SMOKE_ACTIONS='type:SMOKE_ACTION_OK,pin,fold,color:blue,open_manager'

setsid env -u WAYLAND_DISPLAY \
  WINIT_UNIX_BACKEND=x11 GDK_BACKEND=x11 \
  XDG_DATA_HOME="$DATA" XDG_CONFIG_HOME="$DATA/config" \
  RUSTICK_SMOKE_ACTIONS="$RUSTICK_SMOKE_ACTIONS" \
  "$BIN" </dev/null >"$DATA/app-run.log" 2>&1 &
disown || true
sleep 3

RPID=$(pgrep -n -f "$BIN" || true)
if [ -z "$RPID" ]; then
  echo "FAIL app exited"
  cat "$DATA/app-run.log"
  exit 1
fi

pass=0
fail=0
check() {
  if eval "$2"; then
    echo "PASS $1"
    pass=$((pass + 1))
  else
    echo "FAIL $1"
    fail=$((fail + 1))
  fi
}

BODY=$(sqlite3 "$DB" "SELECT body FROM notes WHERE title='购物清单';")
PIN=$(sqlite3 "$DB" "SELECT pinned FROM notes WHERE title='购物清单';")
COL=$(sqlite3 "$DB" "SELECT collapsed FROM notes WHERE title='购物清单';")
COLOR=$(sqlite3 "$DB" "SELECT color FROM notes WHERE title='购物清单';")
echo "body=$BODY"
echo "pinned=$PIN collapsed=$COL color=$COLOR"

check "type action" "printf '%s' \"$BODY\" | grep -q SMOKE_ACTION_OK"
check "pin toggled off" "[ \"$PIN\" = \"0\" ]"   # seed was pinned=1
check "fold toggled on" "[ \"$COL\" = \"1\" ]"
check "color blue" "[ \"$COLOR\" = \"blue\" ]"

SHOP=$(wmctrl -lp | awk -v p="$RPID" 'index($0,"购物") && $3==p { print $1; exit }')
MGR=$(wmctrl -lp | awk -v p="$RPID" '$3==p && $NF=="Rustick" { print $1; exit }')
check "x11 windows visible" "[ -n \"$SHOP\" ] && [ -n \"$MGR\" ]"

echo "=== summary pass=$pass fail=$fail ==="
pkill -f "$BIN" 2>/dev/null || true
exit "$fail"
