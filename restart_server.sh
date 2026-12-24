#!/usr/bin/env bash
# 在 macOS 和 Linux 上重新编译并在后台启动 rustick-server。
# 用法：
#   ./restart_server.sh                          调试构建并后台启动（默认 0.0.0.0:8787）
#   ./restart_server.sh --release                发布构建后再启动
#   ./restart_server.sh -- --bind 127.0.0.1:8787 其余参数原样传给程序
#   ./restart_server.sh -- --data /tmp/rustick-server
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

pidfile="$root/target/rustick-server.pid"
logfile="$root/target/rustick-server.log"

stop_running() {
  if ! command -v pgrep >/dev/null 2>&1; then
    return 0
  fi
  # 只结束本仓库编译出来的进程，避免误杀其他 rustick-server。
  pids=$(pgrep -f "$root/target/(debug|release)/rustick-server( |$)" || true)
  if [ -z "$pids" ]; then
    rm -f "$pidfile"
    return 0
  fi
  printf '停止已在运行的 rustick-server：%s\n' "$pids"
  # shellcheck disable=SC2086
  kill $pids 2>/dev/null || true
  sleep 0.4
  pids=$(pgrep -f "$root/target/(debug|release)/rustick-server( |$)" || true)
  if [ -n "$pids" ]; then
    # shellcheck disable=SC2086
    kill -9 $pids 2>/dev/null || true
  fi
  rm -f "$pidfile"
}

health_url() {
  bind=0.0.0.0:8787
  prev=
  for arg in "$@"; do
    if [ "$prev" = "--bind" ]; then
      bind=$arg
    fi
    prev=$arg
  done
  host=${bind%:*}
  port=${bind##*:}
  case "$host" in
    0.0.0.0|::|"[::]") host=127.0.0.1 ;;
  esac
  printf 'http://%s:%s/v1/health\n' "$host" "$port"
}

wait_until_ready() {
  url=$1
  pid=$2
  i=0
  while [ "$i" -lt 50 ]; do
    if ! kill -0 "$pid" 2>/dev/null; then
      printf 'rustick-server 启动失败，日志：%s\n' "$logfile" >&2
      tail -n 20 "$logfile" >&2 || true
      exit 1
    fi
    if command -v curl >/dev/null 2>&1; then
      if curl -fsS -m 1 "$url" >/dev/null 2>&1; then
        return 0
      fi
    elif kill -0 "$pid" 2>/dev/null; then
      sleep 0.2
      return 0
    fi
    i=$((i + 1))
    sleep 0.1
  done
  printf 'rustick-server 已启动但健康检查未通过：%s\n' "$url" >&2
  printf '日志：%s\n' "$logfile" >&2
  tail -n 20 "$logfile" >&2 || true
  exit 1
}

# 先停掉旧进程，否则 Linux 上正在运行的可执行文件无法被覆盖。
stop_running

printf '正在编译（%s）…\n' "$profile"
# shellcheck disable=SC2086
cargo build $cargo_args --locked -p rustick-server

bin="$root/target/$profile/rustick-server"
mkdir -p "$root/target"
printf '后台启动 %s\n' "$bin"
# 新会话 + nohup：脚本退出或终端 Ctrl+C 都不会带走服务进程。
if command -v setsid >/dev/null 2>&1; then
  setsid nohup "$bin" "$@" >>"$logfile" 2>&1 </dev/null &
else
  nohup "$bin" "$@" >>"$logfile" 2>&1 </dev/null &
fi
pid=$!
printf '%s\n' "$pid" >"$pidfile"
disown "$pid" 2>/dev/null || true

wait_until_ready "$(health_url "$@")" "$pid"
printf 'rustick-server 已在后台运行，pid %s\n' "$pid"
printf '日志：%s\n' "$logfile"
