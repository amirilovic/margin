#!/usr/bin/env bash
# Runs scenarios S1 to S6 of the Linux surface trial and writes logs, screenshots and numbers.
#   spikes/linux-surface/run.sh                        both sessions, into dist/linux-dev/dmabuf-trial/
#   spikes/linux-surface/run.sh --inside <session> <out dir>    inside a session that already runs
# The second form is what scripts/linux/dev.sh dmabuf-trial uses.
# A scenario that fails is recorded in summary.txt. Only a build failure makes the script fail,
# because "this machine cannot share a dma-buf" is a result of the trial, not an error.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)

if [ "${1:-}" != "--inside" ]; then
  rc=0
  for session in wayland x11; do
    out=$ROOT/dist/linux-dev/dmabuf-trial/$session
    mkdir -p "$out"
    "$ROOT/scripts/linux/session.sh" "$session" -- "$HERE/run.sh" --inside "$session" "$out" || rc=$?
  done
  exit "$rc"
fi

SESSION=$2
OUT=$3
mkdir -p "$OUT"
SUMMARY=$OUT/summary.txt
: > "$SUMMARY"
say() { echo "$*" | tee -a "$SUMMARY"; }

. "$HOME/.cargo/env" 2> /dev/null || true
echo "== build"
(cd "$HERE" && cargo build --release 2>&1 | tail -n 40) | tee "$OUT/build.log"
BIN=$HERE/target/release
if [ ! -x "$BIN/surface-host" ] || [ ! -x "$BIN/surface-child" ]; then
  echo "run.sh: the build failed" >&2
  exit 1
fi

say "session: $SESSION"
say "uname: $(uname -sr)"
say "os: $(. /etc/os-release && echo "$PRETTY_NAME")"
"$ROOT/scripts/linux/vulkan-info.sh" > "$OUT/vulkan-info.txt" 2>&1 || true
say "mesa: $(dpkg-query -W -f='${Version}' libgl1-mesa-dri 2> /dev/null)"
say "mesa-vulkan-drivers: $(dpkg-query -W -f='${Version}' mesa-vulkan-drivers 2> /dev/null)"
say "vulkan loader: $(dpkg-query -W -f='${Version}' libvulkan1 2> /dev/null)"
grep -E 'driverName|driverInfo|apiVersion|VK_' "$OUT/vulkan-info.txt" | sed 's/^/vulkan-info: /' | tee -a "$SUMMARY" > /dev/null
vulkaninfo 2> /dev/null | grep -E 'VK_(KHR|EXT)_(external_memory|image_drm|external_semaphore_fd|external_fence_fd)' | sort -u > "$OUT/vulkan-extensions.txt" || true

screenshot() { # <file>
  if [ "$SESSION" = wayland ]; then grim "$1"; else import -window root "$1"; fi
}

# Starts the host with the given arguments in the background; $1 is a tag for the log names.
HOST_PID=""
start_host() {
  local tag=$1
  shift
  ( "$BIN/surface-host" "$@" > "$OUT/$tag.log" 2>&1 ) &
  HOST_PID=$!
}

wait_for_log() { # <log> <pattern> <seconds>
  local i
  for ((i = 0; i < $3 * 10; i++)); do
    if grep -q -- "$2" "$1" 2> /dev/null; then return 0; fi
    if ! kill -0 "$HOST_PID" 2> /dev/null; then return 1; fi
    sleep 0.1
  done
  return 1
}

stop_host() {
  kill "$HOST_PID" 2> /dev/null || true
  wait "$HOST_PID" 2> /dev/null || true
  pkill -x surface-child 2> /dev/null || true
  HOST_PID=""
}

# Checks the screenshot: a magenta rectangle below the label, about 20% by 30% of the window.
check_picture() { # <png> <tag>
  local png=$1 tag=$2 size w h box label bw bh bx by lh
  size=$(convert "$png" -format '%w %h' info:)
  w=${size% *}
  h=${size#* }
  box=$(convert "$png" -fuzz 12% -fill '#00ff00' -opaque '#ff00ff' -fuzz 0 -fill black +opaque '#00ff00' -format '%@' info: 2> /dev/null)
  label=$(convert "$png" -fuzz 6% -fill '#00ff00' -opaque '#204060' -fuzz 0 -fill black +opaque '#00ff00' -format '%@' info: 2> /dev/null)
  say "$tag: screenshot ${w}x${h}, rectangle box $box, label box $label"
  bw=${box%%x*}; bh=${box#*x}; bh=${bh%%+*}
  bx=${box#*+}; by=${bx#*+}; bx=${bx%%+*}
  lh=${label#*x}; lh=${lh%%+*}
  local ly=${label#*+}; ly=${ly#*+}
  if ! [[ $bw =~ ^[0-9]+$ ]] || [ "$bw" -le 1 ] || ! [[ $lh =~ ^[0-9]+$ ]]; then
    say "$tag: FAIL no magenta rectangle or no label in the screenshot"
    return 1
  fi
  # The rectangle is 20% of the surface wide and 30% tall, and must start below the label.
  if [ $((bw * 100 / w)) -ge 12 ] && [ $((bw * 100 / w)) -le 28 ] && [ "$by" -ge $((ly + lh)) ] && [ $((bh * 100 / h)) -ge 15 ]; then
    say "$tag: PASS the child's rectangle is inside the window, below the GPUI label"
  else
    say "$tag: FAIL the rectangle is not where the child draws it"
    return 1
  fi
}

picture_run() { # <tag> <host args...>   S2 and S3: screenshot of the window
  local tag=$1
  shift
  start_host "$tag" "$@"
  if wait_for_log "$OUT/$tag.log" "READY presented=30" 240; then
    local attempt wid
    for attempt in 1 2 3; do
      sleep 2
      if [ "$SESSION" = x11 ] && [ "$attempt" = 2 ]; then
        # Second try: capture the host's window itself instead of the root window.
        wid=$(xwininfo -root -tree | awk '/1280x800/ {print $1; exit}')
        import -window "${wid:-root}" "$OUT/$tag.png" || say "$tag: the window capture failed"
      else
        screenshot "$OUT/$tag.png" || say "$tag: the screenshot tool failed"
      fi
      if check_picture "$OUT/$tag.png" "$tag (attempt $attempt)"; then break; fi
      if [ "$SESSION" = x11 ]; then
        { xwininfo -root -tree; xdpyinfo | grep -iE 'present|shm|dri3|glx|depth|visual'; } > "$OUT/$tag.xwininfo.txt" 2>&1 || true
      fi
    done
  else
    say "$tag: FAIL the host never presented 30 frames; log tail:"
    tail -n 15 "$OUT/$tag.log" | tee -a "$SUMMARY"
  fi
  stop_host
}

echo "== S1, S2: dma-buf, picture (what auto picks on this machine)"
picture_run s2-dmabuf --mode dmabuf
echo "== S1, S2 again with the opaque descriptor stand-in"
SURFACE_ALLOW_OPAQUE_FD=1 picture_run s2-opaque --mode dmabuf
grep -E "host: mode|child: (device|surface|adapter)|child ready" "$OUT/s2-opaque.log" | sed 's/^/s1-opaque: /' | tee -a "$SUMMARY"
grep -E "host: mode|child: (device|surface|adapter)|child ready" "$OUT/s2-dmabuf.log" | sed 's/^/s1: /' | tee -a "$SUMMARY"

echo "== S3: memfd, picture"
picture_run s3-memfd --mode memfd
grep -E "host: mode|child: (device|surface|adapter)|child ready" "$OUT/s3-memfd.log" | sed 's/^/s3: /' | tee -a "$SUMMARY"

bench() { # <tag> <host args...> ; runs in the background and waits for the RESULT line
  local tag=$1
  shift
  start_host "$tag" "$@"
  local i
  for ((i = 0; i < 1000; i++)); do
    kill -0 "$HOST_PID" 2> /dev/null || break
    sleep 0.2
  done
  stop_host
  grep -E "^RESULT" "$OUT/$tag.log" | sed "s/^/$tag: /" | tee -a "$SUMMARY"
}

echo "== S4: 300 frames, 1600x1000, each mode"
bench s4-dmabuf --mode dmabuf --size 1600x1000 --bench 300
bench s4-memfd --mode memfd --size 1600x1000 --bench 300
SURFACE_ALLOW_OPAQUE_FD=1 bench s4-opaque --mode dmabuf --size 1600x1000 --bench 300

echo "== S5: fallback rules"
SURFACE_SIM_NO_DMABUF=1 bench s5-no-extension --size 1600x1000 --bench 60
WGPU_BACKEND=gl bench s5-gl --size 1600x1000 --bench 60
SURFACE_ALLOW_OPAQUE_FD=1 SURFACE_SIM_CHILD_IMPORT_FAIL=1 bench s5-child-import-fails --mode dmabuf --size 1600x1000 --bench 60
grep -E "host: (mode|dma-buf surface|child says)|child: surface" "$OUT"/s5-*.log | sed 's/^/s5: /' | tee -a "$SUMMARY"

echo "== S6: 20 resizes, descriptor counts"
bench s6-dmabuf --mode dmabuf --size 1600x1000 --resize-test 20
bench s6-memfd --mode memfd --size 1600x1000 --resize-test 20
SURFACE_ALLOW_OPAQUE_FD=1 bench s6-opaque --mode dmabuf --size 1600x1000 --resize-test 20

say "done: $OUT"
exit 0
