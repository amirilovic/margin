#!/usr/bin/env bash
# Runs the WebKitGTK trial scenarios S1 to S6 and the S9 limit probes inside the current session (started by
# scripts/linux/session.sh) and writes screenshots and numbers to $LINUX_DEV_OUT.
# Called by scripts/linux/steps/webkitgtk-trial.sh.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through scripts/linux/dev.sh webkitgtk-trial}
SESSION=${LINUX_DEV_SESSION:-${XDG_SESSION_TYPE:-unknown}}
mkdir -p "$OUT"

# GTK and GIO start xdg-desktop-portal, which mounts $XDG_RUNTIME_DIR/doc. session.sh cannot delete
# a mounted folder, so unmount it when this script ends.
cleanup() {
  pkill -f linux-webview-helper 2> /dev/null || true
  pkill -x xdg-desktop-portal 2> /dev/null || true
  pkill -x xdg-document-portal 2> /dev/null || true
  pkill -x xdg-permission-store 2> /dev/null || true
  sleep 0.5
  if [ -n "${XDG_RUNTIME_DIR:-}" ] && mountpoint -q "$XDG_RUNTIME_DIR/doc" 2> /dev/null; then
    fusermount3 -uz "$XDG_RUNTIME_DIR/doc" 2> /dev/null || fusermount -uz "$XDG_RUNTIME_DIR/doc" 2> /dev/null || true
  fi
}
trap cleanup EXIT

# The runner has no user namespaces for WebKit's sandbox on some images, and the trial does not test it.
export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
export G_MESSAGES_DEBUG=
export RUST_BACKTRACE=1

echo "== versions" | tee "$OUT/versions.txt"
{
  . /etc/os-release && echo "os: $PRETTY_NAME"
  echo "cpus: $(nproc)"
  dpkg-query -W -f='${Package} ${Version}\n' libwebkit2gtk-4.1-0 libgtk-3-0 libgl1-mesa-dri mesa-vulkan-drivers sway xvfb 2> /dev/null || true
  "$ROOT/scripts/linux/vulkan-info.sh" 2>&1 || true
} | tee -a "$OUT/versions.txt"

echo "== build"
cargo build --release --manifest-path "$HERE/Cargo.toml"
BIN=$HERE/target/release
HOST=$BIN/linux-webview-host

if [ "$SESSION" = wayland ]; then
  export SPIKE_SHOT_CMD="grim"
  # sway tiles every window to the output; a floating window can change size.
  swaymsg 'for_window [shell="xdg_shell"] floating enable' > /dev/null || true
  export SPIKE_RESIZE_CMD="swaymsg '[title=\"Margin WebKit spike\"] resize set width 900 px height 600 px'"
else
  export SPIKE_SHOT_CMD="import -window root"
fi

# One host run: <name> <scenarios> <env assignments...>
run() {
  local name=$1 scenarios=$2
  shift 2
  mkdir -p "$OUT/$name"
  echo "== run $name ($scenarios) $*"
  rc=0
  env SPIKE_OUT="$OUT/$name" SPIKE_SCENARIO="$scenarios" "$@" \
    timeout 150 "$HOST" 2>&1 | tee "$OUT/$name/host.log" || rc=$?
  pkill -f linux-webview-helper 2> /dev/null || true
  sleep 1
  echo "run $name exit code: $rc"
}

# S1, S2, S4, S5 with the page filling the window; S3 at a fixed 1280x800 page, the size the brief names.
run never-fit "s1,s2,s5,s4" SPIKE_HW=never
run never-1280x800 "s3" SPIKE_HW=never SPIKE_PAGE_SIZE=1280x800
# What WebKit does with its default acceleration policy, for the record.
run default-fit "s1" SPIKE_HW=default
run default-1280x800 "s3" SPIKE_HW=default SPIKE_PAGE_SIZE=1280x800
run always-fit "s1" SPIKE_HW=always
# Popups and dialogs, one run each because a dialog can block the page.
for limit in s9select s9menu s9file s9alert; do
  run "limit-$limit" "$limit" SPIKE_HW=never
done

echo "== summary"
grep -h '^S[0-9] \|^first frame\|^helper ready' "$OUT"/*/host.log | tee "$OUT/summary.txt"
