#!/usr/bin/env bash
# Margin's alerts on Linux, against the capture build in this session. GPUI draws the alert in a
# box 288 px wide and does not wrap its detail line, so every alert that can carry a path or a
# command breaks its text by hand (crates/margin/src/alert.rs). This step shows that none is cut.
#   RULER   alerts with lines of 28 to 48 characters of path text, light and dark, written
#           exactly as given (no fitting). The longest line that is not cut at the right edge is
#           DETAIL_EM in alert.rs; the headline ruler gives MESSAGE_EM.
#   ALERTS  the real alerts with a long home folder: "Add to applications menu..." (done, and
#           failed), "Install margin command..." (done with the PATH note, replace question and
#           the folder alert), light and dark.
# Screenshots: $LINUX_DEV_OUT/shots/<name>-<light|dark>.png. Results: $LINUX_DEV_OUT/results.txt.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
SESSION=${LINUX_DEV_SESSION:?run this through dev.sh}
BIN=$ROOT/dist/capture/margin
if [ ! -x "$BIN" ]; then
  (cd "$ROOT" && scripts/ci/linux-core.sh build) || { echo "alerts: the capture build failed" >&2; exit 1; }
fi
mkdir -p "$OUT/shots"
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }

WORK=$(mktemp -d)
trap 'rm -rf -- "${WORK:?}"' EXIT
export RUST_LOG=info

# A home folder at the long end of real user names, so the paths are as long as they get.
LONGHOME=$WORK/home/averyveryverylongusername
mkdir -p "$LONGHOME/.local/bin" "$WORK/appdir/usr/share/icons/hicolor/256x256/apps" "$WORK/appdir/usr/share/icons/hicolor/512x512/apps"
cp "$ROOT/designs/icon/margin-256.png" "$WORK/appdir/usr/share/icons/hicolor/256x256/apps/margin.png"
cp "$ROOT/designs/icon/margin-512.png" "$WORK/appdir/usr/share/icons/hicolor/512x512/apps/margin.png"
IMAGE=$LONGHOME/Downloads/Margin-0.1.0-linux-x64.AppImage
mkdir -p "$(dirname "$IMAGE")"
printf 'image' > "$IMAGE"
FAKEBIN=$WORK/fakebin
mkdir -p "$FAKEBIN"
printf '#!/bin/sh\nexit 0\n' > "$FAKEBIN/update-desktop-database"
chmod +x "$FAKEBIN/update-desktop-database"

# run <name> <home> <steps...>: the capture build in a fresh data folder, until it quits.
run() {
  local name=$1 home=$2 steps
  shift 2
  steps=$(IFS=';'; echo "$*")
  export MARGIN_HOME=$WORK/margin-$name
  rm -rf "$MARGIN_HOME"; mkdir -p "$MARGIN_HOME"
  printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
  HOME=$home MARGIN_CAPTURE=$steps timeout 120 "$BIN" > "$OUT/$name.out" 2>&1
}

# RULER: one alert per theme. Each detail line is a prefix of the same path text, so the line that
# first runs off the edge shows in the screenshot. The detail is not fitted.
TEXT='~/.local/share/applications/margin.desktop and its icons under ~/.local/share/icons/hicolor'
ruler=""
for n in 28 30 32 34 36 38 40 42 44 46 48; do
  ruler+="${TEXT:0:$n}\\n"
done
HEAD='Installed the margin command at ~/.local/bin/margin and more words after it that go on'
hruler=""
for n in 22 24 26 28 30 32 34 36 38 40 42; do
  hruler+="${HEAD:0:$n}\\n"
done
for theme in light dark; do
  run "ruler-$theme" "$WORK/home" "set:theme=$theme" wait:1500 "alert:${hruler}|${ruler}" wait:1500 "shot:$OUT/shots/ruler-$theme.png" quit \
    && pass "RULER-$theme" "shots/ruler-$theme.png" || fail "RULER-$theme" "the capture run did not finish (ruler-$theme.out)"
done

# ALERTS
export APPIMAGE=$IMAGE APPDIR=$WORK/appdir PATH="$FAKEBIN:$PATH"
for theme in light dark; do
  # Done: the entry and its icons are written under the long home.
  rm -rf "$LONGHOME/.local/share"
  XDG_DATA_HOME=$LONGHOME/.local/share run "applications-menu-$theme" "$LONGHOME" "set:theme=$theme" wait:1500 action:applicationsmenu wait:2500 "shot:$OUT/shots/linux-alert-applications-menu-$theme.png" quit \
    && pass "ALERT-applications-menu-$theme" "shot written" || fail "ALERT-applications-menu-$theme" "the capture run did not finish"
  # The data folder cannot be written: a file stands where the folder should be.
  rm -rf "$LONGHOME/.local/share"; mkdir -p "$LONGHOME/.local"; printf 'x' > "$LONGHOME/.local/share"
  XDG_DATA_HOME=$LONGHOME/.local/share run "applications-menu-failed-$theme" "$LONGHOME" "set:theme=$theme" wait:1500 action:applicationsmenu wait:2500 "shot:$OUT/shots/linux-alert-applications-menu-failed-$theme.png" quit \
    && pass "ALERT-applications-menu-failed-$theme" "shot written" || fail "ALERT-applications-menu-failed-$theme" "the capture run did not finish"
  rm -f "$LONGHOME/.local/share"
  unset XDG_DATA_HOME
  # Done, with the PATH note (the command folder is not on the login shell's PATH).
  rm -rf "$LONGHOME/.local/bin"; mkdir -p "$LONGHOME/.local/bin"
  MARGIN_BIN_DIR=$LONGHOME/.local/bin run "install-command-$theme" "$LONGHOME" "set:theme=$theme" wait:1500 action:installcommand wait:4000 "shot:$OUT/shots/linux-alert-install-command-$theme.png" quit \
    && pass "ALERT-install-command-$theme" "shot written" || fail "ALERT-install-command-$theme" "the capture run did not finish"
  # Something else is at the link: the replace question.
  rm -rf "$LONGHOME/.local/bin"; mkdir -p "$LONGHOME/.local/bin"
  ln -s /opt/some/other/program/with/a/rather/long/path/to/it "$LONGHOME/.local/bin/margin"
  MARGIN_BIN_DIR=$LONGHOME/.local/bin run "install-command-replace-$theme" "$LONGHOME" "set:theme=$theme" wait:1500 action:installcommand wait:2500 "shot:$OUT/shots/linux-alert-install-command-replace-$theme.png" quit \
    && pass "ALERT-install-command-replace-$theme" "shot written" || fail "ALERT-install-command-replace-$theme" "the capture run did not finish"
  # A folder is at the link.
  rm -rf "$LONGHOME/.local/bin"; mkdir -p "$LONGHOME/.local/bin/margin"
  MARGIN_BIN_DIR=$LONGHOME/.local/bin run "install-command-folder-$theme" "$LONGHOME" "set:theme=$theme" wait:1500 action:installcommand wait:2500 "shot:$OUT/shots/linux-alert-install-command-folder-$theme.png" quit \
    && pass "ALERT-install-command-folder-$theme" "shot written" || fail "ALERT-install-command-folder-$theme" "the capture run did not finish"
done
# The long details of other alerts, through the path every alert takes: an open error, a save error,
# the replace question and an update failure, each with the long home folder.
L=$LONGHOME
other() { # <name> <message> <detail>
  for theme in light dark; do
    run "other-$1-$theme" "$LONGHOME" "set:theme=$theme" wait:1500 "alertfit:$2|$3" wait:800 "shot:$OUT/shots/linux-alert-$1-$theme.png" quit \
      && pass "ALERT-$1-$theme" "shot written" || fail "ALERT-$1-$theme" "the capture run did not finish"
  done
}
other open-error "Margin can't open notes.md." "No such file or directory (os error 2): $L/Documents/projects/quarterly-reports/notes.md"
other save-error "Margin couldn't save report.md." "Permission denied (os error 13) while writing $L/Documents/projects/quarterly-reports/report.md"
other update-error "Margin couldn't start the update." "cannot run /tmp/.mount_MarginAbCdEf/usr/bin/margin --apply-update $L/.local/share/margin/updates"
echo done >> "$RES"
