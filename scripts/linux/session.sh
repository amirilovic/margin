#!/usr/bin/env bash
# Runs a command inside a headless graphical session, then tears the session down.
#   scripts/linux/session.sh wayland -- <command...>   sway, headless backend, pixman renderer
#   scripts/linux/session.sh x11 -- <command...>       Xvfb
# The command sees WAYLAND_DISPLAY (or DISPLAY), XDG_SESSION_TYPE, a private XDG_RUNTIME_DIR
# (mode 0700) and a D-Bus session bus. The script exits with the command's exit code.
# Compositor logs go to $SESSION_LOG_DIR (default: the runtime directory, deleted at the end).
set -euo pipefail

usage() { echo "usage: session.sh wayland|x11 -- <command...>" >&2; exit 64; }
[ $# -ge 3 ] || usage
KIND=$1
[ "$2" = "--" ] || usage
shift 2
case $KIND in wayland | x11) ;; *) usage ;; esac

RUNTIME=$(mktemp -d "${TMPDIR:-/tmp}/margin-session.XXXXXX")
chmod 0700 "$RUNTIME"
export XDG_RUNTIME_DIR=$RUNTIME
LOGS=${SESSION_LOG_DIR:-$RUNTIME}
mkdir -p "$LOGS"

COMPOSITOR_PID=""
DBUS_PID=""
cleanup() {
  # A failed cleanup step must not change the exit code, which is the command's.
  set +e
  if [ -n "$COMPOSITOR_PID" ]; then
    kill "$COMPOSITOR_PID" 2> /dev/null || true
    # Give it five seconds to exit, then kill it. A compositor that is still starting up can
    # ignore the first signal, and an unbounded wait would hang the whole step.
    for _ in $(seq 1 50); do
      kill -0 "$COMPOSITOR_PID" 2> /dev/null || break
      sleep 0.1
    done
    kill -KILL "$COMPOSITOR_PID" 2> /dev/null || true
    wait "$COMPOSITOR_PID" 2> /dev/null || true
  fi
  if [ -n "$DBUS_PID" ]; then
    kill "$DBUS_PID" 2> /dev/null || true
  fi
  # xdg-document-portal can leave a FUSE mount at $RUNTIME/doc; unmount it, or rm cannot remove it.
  if [ -d "$RUNTIME/doc" ]; then
    fusermount -u -z "$RUNTIME/doc" 2> /dev/null || fusermount3 -u -z "$RUNTIME/doc" 2> /dev/null || umount -l "$RUNTIME/doc" 2> /dev/null
  fi
  rm -rf -- "${RUNTIME:?}" 2> /dev/null
  return 0
}
trap cleanup EXIT
trap 'exit 143' INT TERM

# D-Bus session bus, because the portal and GTK expect one.
dbus_env=$(dbus-launch --sh-syntax) || { echo "session: dbus-launch failed" >&2; exit 70; }
eval "$dbus_env"
DBUS_PID=${DBUS_SESSION_BUS_PID:-}
export DBUS_SESSION_BUS_ADDRESS

# Mesa's software drivers: lavapipe for Vulkan, llvmpipe for GL.
export LIBGL_ALWAYS_SOFTWARE=1
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK

wait_for() { # <description> <test command...>
  local what=$1
  shift
  for _ in $(seq 1 100); do
    if "$@"; then return 0; fi
    if ! kill -0 "$COMPOSITOR_PID" 2> /dev/null; then
      echo "session: $what died before it was ready; its log:" >&2
      cat "$LOGS/$KIND.log" >&2 || true
      exit 70
    fi
    sleep 0.1
  done
  echo "session: timed out waiting for $what; its log:" >&2
  cat "$LOGS/$KIND.log" >&2 || true
  exit 70
}

if [ "$KIND" = wayland ]; then
  cat > "$RUNTIME/sway.conf" <<'CONF'
output HEADLESS-1 resolution 1280x800 position 0 0
CONF
  export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
  sway --config "$RUNTIME/sway.conf" > "$LOGS/wayland.log" 2>&1 &
  COMPOSITOR_PID=$!
  find_socket() { # prints the wayland socket name, if sway made one
    local f
    for f in "$RUNTIME"/wayland-*; do
      case $f in *.lock) ;; *) [ ! -S "$f" ] || { basename "$f"; return 0; } ;; esac
    done
    return 1
  }
  have_socket() { find_socket > /dev/null; }
  wait_for "sway" have_socket
  WAYLAND_DISPLAY=$(find_socket)
  export WAYLAND_DISPLAY
  export XDG_SESSION_TYPE=wayland
  # sway's IPC socket, for swaymsg.
  for f in "$RUNTIME"/sway-ipc.*.sock; do
    [ ! -S "$f" ] || export SWAYSOCK=$f
  done
else
  DISPLAY_FILE=$RUNTIME/display
  Xvfb -displayfd 5 -screen 0 1280x800x24 -nolisten tcp 5> "$DISPLAY_FILE" > "$LOGS/x11.log" 2>&1 &
  COMPOSITOR_PID=$!
  have_display() { [ -s "$DISPLAY_FILE" ]; }
  wait_for "Xvfb" have_display
  DISPLAY=":$(head -n1 "$DISPLAY_FILE")"
  export DISPLAY
  export XDG_SESSION_TYPE=x11
fi

rc=0
"$@" || rc=$?
exit "$rc"
