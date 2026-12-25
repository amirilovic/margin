#!/usr/bin/env bash
# Runs one step of the Linux dev environment, inside each headless session the step asks for.
#   scripts/linux/dev.sh <step>
# A step is scripts/linux/steps/<step>.sh. The step `all` runs every step in name order. A step
# file may carry the line `# sessions: wayland x11` (the default) to pick its sessions.
# Inside a step: $LINUX_DEV_SESSION is wayland or x11, and $LINUX_DEV_OUT is a folder under
# dist/linux-dev that the workflow uploads.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
STEP=${1:-all}

if ! [[ $STEP =~ ^[a-z0-9][a-z0-9-]*$ ]]; then
  echo "dev: bad step name: $STEP" >&2
  exit 64
fi

"$HERE/setup.sh"
# shellcheck disable=SC1091
[ ! -f "$HOME/.cargo/env" ] || . "$HOME/.cargo/env"

cd "$ROOT"
mkdir -p dist/linux-dev

run_step() { # <step name>
  local step=$1 file="$HERE/steps/$1.sh" sessions session rc
  if [ ! -f "$file" ]; then
    echo "dev: no such step: $step (steps: $(cd "$HERE/steps" && ls | sed 's/\.sh$//' | tr '\n' ' '))" >&2
    return 64
  fi
  sessions=$(sed -n 's/^# sessions: //p' "$file" | head -n1)
  for session in ${sessions:-wayland x11}; do
    export LINUX_DEV_SESSION=$session
    export LINUX_DEV_OUT=$ROOT/dist/linux-dev/$step-$session
    mkdir -p "$LINUX_DEV_OUT"
    echo "::group::step $step in $session"
    rc=0
    SESSION_LOG_DIR=$LINUX_DEV_OUT "$HERE/session.sh" "$session" -- bash "$file" || rc=$?
    echo "::endgroup::"
    [ "$rc" = 0 ] || return "$rc"
  done
}

# The smoke step also proves session.sh: it passes the command's exit code through and leaves no
# compositor or runtime folder behind. This runs outside any session, so a leftover process is ours.
check_session_teardown() {
  local session rc left
  for session in wayland x11; do
    rc=0
    timeout 60 "$HERE/session.sh" "$session" -- bash -c 'exit 7' || rc=$?
    if [ "$rc" != 7 ]; then
      echo "dev: session.sh $session returned $rc for a command that exits 7" >&2
      return 1
    fi
    left=$(pgrep -x 'sway|Xvfb' || true)
    if [ -n "$left" ]; then
      echo "dev: session.sh $session left a compositor running (pids: $left)" >&2
      return 1
    fi
    left=$(find "${TMPDIR:-/tmp}" -maxdepth 1 -name 'margin-session.*' 2> /dev/null)
    if [ -n "$left" ]; then
      echo "dev: session.sh $session left its runtime folder: $left" >&2
      return 1
    fi
    echo "session teardown ok: $session returns the command's exit code (7), no compositor or folder left"
  done
}

case $STEP in smoke | all) check_session_teardown ;; esac

if [ "$STEP" = all ]; then
  for f in "$HERE"/steps/*.sh; do
    run_step "$(basename "$f" .sh)"
  done
else
  run_step "$STEP"
fi
