#!/usr/bin/env bash
set -u

launcher_root=$(cd "$(dirname "$0")/.." && pwd) || exit 1
cd "$launcher_root" || exit 1
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$launcher_root/target}"

if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
  echo "no parent display (DISPLAY or WAYLAND_DISPLAY); Wayland smoke not run" >&2
  exit 1
fi

parent_runtime=${XDG_RUNTIME_DIR:-}
parent_socket=${WAYLAND_DISPLAY:-}
case "$parent_socket" in
  /*) ;;
  "") ;;
  *) [ -n "$parent_runtime" ] && parent_socket="$parent_runtime/$parent_socket" ;;
esac
if [ -n "$parent_socket" ] && [ ! -S "$parent_socket" ]; then
  echo "parent Wayland socket does not exist: $parent_socket" >&2
  exit 1
fi

compositor_repo=${ALBOX_COMPOSITOR_REPO:-/home/kiewn/Projects/albox-compositor}
compositor_bin=${ALBOX_COMPOSITOR_BIN:-}
cargo build --locked || exit 1
launcher_bin="$CARGO_TARGET_DIR/debug/albox-launcher"
if [ -z "$compositor_bin" ]; then
  (cd "$compositor_repo" && cargo build -q -p albox-compositor --features host) || exit 1
  compositor_bin="$compositor_repo/target/debug/albox-compositor"
fi
[ -x "$launcher_bin" ] || { echo "launcher binary missing" >&2; exit 1; }
[ -x "$compositor_bin" ] || { echo "compositor binary missing: $compositor_bin" >&2; exit 1; }

runtime=$(mktemp -d "${TMPDIR:-/tmp}/albox-launcher-wayland.XXXXXX") || exit 1
chmod 700 "$runtime" || exit 1
fifo="$runtime/key.fifo"
mkfifo "$fifo" || exit 1
exec 9<>"$fifo" || exit 1
launcher_log="$runtime/launcher.log"
compositor_pid=""

cleanup() {
  if [ -n "$compositor_pid" ]; then
    kill -TERM "$compositor_pid" 2>/dev/null
    for _ in $(seq 1 100); do kill -0 "$compositor_pid" 2>/dev/null || break; sleep 0.05; done
    kill -KILL "$compositor_pid" 2>/dev/null
    wait "$compositor_pid" 2>/dev/null
  fi
  exec 9>&-
  if [ "${ALBOX_SMOKE_KEEP_RUNTIME:-}" = 1 ]; then
    echo "SMOKE_RUNTIME=$runtime" >&2
  else
    rm -rf "$runtime"
  fi
}
trap cleanup EXIT

send_key() {
  printf "\\$(printf '%03o' "$1")\\$(printf '%03o' "$2")" >&9
}

wait_for_marker() {
  local log="$1" marker="$2" tries="$3" re="$4"
  local i=0
  while [ "$i" -lt "$tries" ]; do
    if [ "$re" = yes ]; then
      grep -Eq "$marker" "$log" 2>/dev/null && return 0
    else
      grep -q "$marker" "$log" 2>/dev/null && return 0
    fi
    i=$((i + 1))
    sleep 0.05
  done
  return 1
}

# Succeeds when the trusted host presented a nonblank launcher pixel and the
# compositor logged the same pixel in COMPOSITOR_FRAME_RENDERED.
frame_ok() {
  python3 - "$launcher_log" <<'PY'
import re, sys
from pathlib import Path
text = Path(sys.argv[1]).read_text(errors="replace")
presented = set(re.findall(r"HOST_LAUNCHER_PRESENTED pixel=([0-9a-f]{8})", text))
rendered = set(re.findall(r"COMPOSITOR_FRAME_RENDERED pixel=([0-9a-f]{8})", text))
for v in presented & rendered:
    r, g, b, a = (int(v[i:i + 2], 16) for i in (0, 2, 4, 6))
    if (r, g, b) != (0, 0, 0) and a != 0:
        sys.exit(0)
sys.exit(1)
PY
}

mkdir -p "$runtime/data" "$runtime/log" "$runtime/run"
wrapper="$runtime/launcher.sh"
cat >"$wrapper" <<EOF
#!/bin/sh
export ALBOX_WAYLAND_SMOKE=1 SLINT_BACKEND=winit-software ALBOX_SOFTWARE_REASON="host shm smoke"
export ALBOX_DATA_ROOT="$runtime/data" ALBOX_LOG_DIR="$runtime/log" ALBOX_PID_DIR="$runtime/run"
exec "$launcher_bin"
EOF
chmod 700 "$wrapper"
unset WAYLAND_SOCKET
if [ -n "${DISPLAY:-}" ]; then
  compositor_env=(env -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$runtime" ALBOX_HOST_KEY_FD=9 ALBOX_LAUNCHER="$wrapper")
else
  compositor_env=(env XDG_RUNTIME_DIR="$runtime" WAYLAND_DISPLAY="$parent_socket" ALBOX_HOST_KEY_FD=9 ALBOX_LAUNCHER="$wrapper")
fi
"${compositor_env[@]}" "$compositor_bin" >"$launcher_log" 2>&1 &
compositor_pid=$!

socket="$runtime/albox-compositor-0"
for _ in $(seq 1 200); do
  [ -S "$socket" ] && break
  kill -0 "$compositor_pid" 2>/dev/null || break
  sleep 0.05
done
[ -S "$socket" ] || { echo "compositor socket never appeared" >&2; cat "$launcher_log" >&2; exit 1; }

for _ in $(seq 1 300); do
  if frame_ok; then
    break
  fi
  kill -0 "$compositor_pid" 2>/dev/null || break
  sleep 0.05
done
frame_ok || {
  echo "no nonblank composited launcher frame" >&2
  cat "$launcher_log" >&2
  exit 1
}

grep -Eq 'LAUNCHER_SPAWNED pid=[0-9]+' "$launcher_log" || { echo "no LAUNCHER_SPAWNED" >&2; cat "$launcher_log" >&2; exit 1; }
grep -q 'LAUNCHER_RENDERER_REQUEST software reason=host shm smoke' "$launcher_log" || { echo "client did not start" >&2; cat "$launcher_log" >&2; exit 1; }
kill -0 "$compositor_pid" 2>/dev/null || { echo "compositor died" >&2; cat "$launcher_log" >&2; exit 1; }

# Brokerless smoke checks rendering only; fake-broker tests check navigation.
kill -TERM "$compositor_pid"
for _ in $(seq 1 100); do kill -0 "$compositor_pid" 2>/dev/null || break; sleep 0.05; done
if kill -0 "$compositor_pid" 2>/dev/null; then echo "compositor did not exit" >&2; exit 1; fi
wait_for_marker "$launcher_log" 'LAUNCHER_REAPED' 40 no || { echo "launcher not reaped" >&2; cat "$launcher_log" >&2; exit 1; }
compositor_pid=""

echo LAUNCHER_WAYLAND_OK
