#!/usr/bin/env bash
# Window-level GUI smoke with wmctrl/xdotool.
# Requires X11 backend. On GNOME Wayland use:
#   WINIT_UNIX_BACKEND=x11 GDK_BACKEND=x11 WAYLAND_DISPLAY= ./scripts/gui-smoke-xdotool.sh
#
# Note: egui/winit on XWayland often ignores XTEST/ydotool click injection, so this
# script verifies window mapping / activate / move / always-on-top flags + DB seed.
# Widget clicks are covered by store smoke tests + manual check.
set -u

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
DATA="${RUSTICK_SMOKE_DATA:-/tmp/rustick-gui-xdo}"
DB="$DATA/rustick/rustick.db"
BIN="$root/target/release/rustick"

mkdir -p "$DATA/rustick" "$DATA/config"
pkill -f "$BIN" 2>/dev/null || true
sleep 0.4

test -x "$BIN" || (cd "$root" && cargo build -p rustick-app --release)
rm -f "$DB"
(cd "$root" && cargo run -q -p rustick-store --example seed_smoke -- "$DB")

export XDG_DATA_HOME="$DATA" XDG_CONFIG_HOME="$DATA/config"
export WINIT_UNIX_BACKEND=x11 GDK_BACKEND=x11
unset WAYLAND_DISPLAY

setsid "$BIN" </dev/null >"$DATA/app-run.log" 2>&1 &
disown || true
sleep 3
RPID=$(pgrep -n -f "$BIN" || true)
if [ -z "$RPID" ]; then
  echo "FAIL app start"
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

SHOP=$(wmctrl -lp | awk -v p="$RPID" 'index($0,"购物") && $3==p { print $1; exit }')
MEET=$(wmctrl -lp | awk -v p="$RPID" 'index($0,"会议") && $3==p { print $1; exit }')
MGR=$(wmctrl -lp | awk -v p="$RPID" '$3==p && $NF=="Rustick" { print $1; exit }')
echo "pid=$RPID SHOP=$SHOP MEET=$MEET MGR=$MGR"
check "sticky windows mapped" "[ -n \"$SHOP\" ] && [ -n \"$MEET\" ]"
check "manager/root mapped" "[ -n \"$MGR\" ]"

wmctrl -i -a "$SHOP"
sleep 0.3
FOC=$(xdotool getwindowfocus)
check "activate shopping sticky" "[ \"$FOC\" = \"$((SHOP))\" ]"

wmctrl -i -r "$SHOP" -e 0,120,140,560,480
sleep 0.3
eval "$(xdotool getwindowgeometry --shell "$((SHOP))")"
check "move shopping sticky" "[ \"$X\" -ge 100 ] && [ \"$Y\" -ge 100 ]"

# Seed pinned note should request always-on-top
STATE=$(xprop -id "$((SHOP))" _NET_WM_STATE 2>/dev/null || true)
check "pinned sticky above" "printf '%s' \"$STATE\" | grep -q _NET_WM_STATE_ABOVE"

OPEN=$(sqlite3 "$DB" "SELECT count(*) FROM window_state WHERE open=1;")
NOTES=$(sqlite3 "$DB" "SELECT count(*) FROM notes WHERE deleted_at IS NULL;")
check "db open windows >=2" "[ \"$OPEN\" -ge 2 ]"
check "db notes >=3" "[ \"$NOTES\" -ge 3 ]"

# Chinese title roundtrip in WM (font is app-side; WM name should still carry UTF-8)
NAME=$(xdotool getwindowname "$((SHOP))")
check "wm title has shopping" "printf '%s' \"$NAME\" | grep -q 购物"

echo "=== summary pass=$pass fail=$fail ==="
echo "App left running (pid=$RPID). Stop with: pkill -f $BIN"
exit "$fail"
