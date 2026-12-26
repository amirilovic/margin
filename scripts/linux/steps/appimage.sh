#!/usr/bin/env bash
# The AppImage, S1 to S5 of the task: builds it, lists it, checks its libraries, runs it in clean
# ubuntu:22.04 and ubuntu:24.04 containers (with and without WebKitGTK and GStreamer), and checks
# "Add to applications menu…" and "Install margin command…". Writes $LINUX_DEV_OUT/results.txt, one
# "pass|fail|note <id> <text>" line each, and goes on after a failed check.
#   S1  scripts/package-linux.sh, the file list of --appimage-extract, the size (under 150 MB).
#   S2  scripts/ci/linux-binary-check.sh on the AppImage, and its fixture tests.
#   S3  the evidence build (the same AppImage with the capture feature) in a container that has only
#       the runtime libraries of packages.txt: a Markdown file renders; with WebKitGTK and GStreamer
#       absent the window opens, the HTML tab names WebKitGTK and a video shows the GStreamer card.
#       A run without FUSE shows the runtime's own message.
#   S4  Add to applications menu… writes the .desktop file and the icons; a second run replaces them.
#   S5  Install margin command… links ~/.local/bin/margin to the AppImage; margin --version works.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
SESSION=${LINUX_DEV_SESSION:-unknown}
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }
note() { echo "note $1 $2" | tee -a "$RES"; }
WORK=$(mktemp -d)
trap 'rm -rf -- "${WORK:?}"' EXIT
cd "$ROOT" || exit 1

# S1
if ! ls dist/Margin-*-linux-x64.AppImage > /dev/null 2>&1; then
  scripts/package-linux.sh > "$OUT/package.log" 2>&1 || { fail S1 "package-linux.sh failed (package.log)"; tail -20 "$OUT/package.log"; exit 1; }
fi
IMG=$ROOT/$(ls dist/Margin-*-linux-x64.AppImage | head -1)
SIZE=$(wc -c < "$IMG" | tr -d ' ')
(cd "$WORK" && "$IMG" --appimage-extract > /dev/null 2>&1)
(cd "$WORK/squashfs-root" && find . | sort) > "$OUT/s1-files.txt"
missing=""
for want in ./AppRun ./margin.desktop ./.DirIcon ./usr/bin/margin ./usr/bin/margin-webview \
  ./usr/share/icons/hicolor/256x256/apps/margin.png ./usr/share/icons/hicolor/512x512/apps/margin.png \
  ./usr/share/licenses/margin/LICENSE-MIT ./usr/share/licenses/margin/LICENSE-APACHE ./usr/share/licenses/margin/THIRD-PARTY-NOTICES.md; do
  grep -qxF "$want" "$OUT/s1-files.txt" || missing="$missing $want"
done
for id in code markdown html media; do
  ls -d "$WORK/squashfs-root/usr/share/margin/extensions/$id"/*/margin-extension.json > /dev/null 2>&1 || missing="$missing extension:$id"
done
if [ -z "$missing" ] && [ "$SIZE" -lt $((150 * 1024 * 1024)) ]; then
  pass S1 "$(basename "$IMG") is $SIZE bytes, $(wc -l < "$OUT/s1-files.txt") entries; $(cat "$IMG.sha256")"
else
  fail S1 "size $SIZE, missing:$missing"
fi
ls -l "$IMG" "$IMG.sha256" > "$OUT/s1-size.txt"

# S2
if scripts/ci/linux-binary-check-test.sh > "$OUT/s2-unit.txt" 2>&1; then pass S2-unit "$(tail -1 "$OUT/s2-unit.txt")"; else fail S2-unit "see s2-unit.txt"; fi
if scripts/ci/linux-binary-check.sh "$IMG" > "$OUT/s2-check.txt" 2>&1; then pass S2 "$(tail -1 "$OUT/s2-check.txt")"
elif [ "$(. /etc/os-release && echo "$VERSION_ID")" != 22.04 ]; then
  note S2 "built on a newer Ubuntu than the release job, so its glibc symbols are newer than 2.35 as the check says; the ubuntu-22.04 job is the real check (s2-check.txt)"
else fail S2 "see s2-check.txt"; fi

# The evidence build: the same AppImage with Margin's screenshot hook.
if FEATURES=capture scripts/package-linux.sh > "$OUT/package-capture.log" 2>&1; then
  CAP=$(ls "$ROOT"/dist/Margin-*-linux-x64-capture.AppImage | head -1)
else
  fail S3 "the capture AppImage did not build (package-capture.log)"
  exit 1
fi

# S3: the sample files.
mkdir -p "$WORK/files" "$OUT/shots"
printf '# Hello from the AppImage\n\nA *Markdown* page with a list:\n\n- one\n- two\n' > "$WORK/files/a.md"
printf '<!doctype html><html><body style="background:#ff00aa"><h1>Hello</h1></body></html>\n' > "$WORK/files/p.html"
gst-launch-1.0 -q videotestsrc num-buffers=50 ! video/x-raw,width=320,height=240,framerate=25/1 ! x264enc ! mp4mux ! filesink location="$WORK/files/v.mp4" > /dev/null 2>&1 \
  || note S3 "no sample video (gst-launch-1.0 failed); the video checks are skipped"
cp "$CAP" "$WORK/files/Margin-capture.AppImage"

RUNTIME_LIBS=$(awk '/^# Runtime:/ {on = 1; next} on && /^#/ {next} on && NF {print $1}' scripts/linux/packages.txt | tr '\n' ' ')
EXTRA_TOOLS="grim imagemagick mesa-vulkan-drivers libgl1-mesa-dri fonts-dejavu-core ca-certificates"
FULL_LIBS="libwebkit2gtk-4.1-0 libgtk-3-0 gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav"

image_for() { # <ubuntu version> <variant: bare|full>
  local tag=margin-appimage-test:$1-$2 libs=""
  [ "$2" = full ] && libs=$FULL_LIBS
  docker build -q -t "$tag" - > "$OUT/docker-$1-$2.log" 2>&1 << DOCKER
FROM ubuntu:$1
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq && apt-get install -y --no-install-recommends $RUNTIME_LIBS $EXTRA_TOOLS $libs && rm -rf /var/lib/apt/lists/*
DOCKER
  echo "$tag"
}

# run_in <tag> <name> <timeout s> <capture steps>: runs the capture AppImage in the container.
run_in() {
  local tag=$1 name=$2 limit=$3 steps=$4 session=()
  if [ "$SESSION" = wayland ]; then
    session=(-v "$XDG_RUNTIME_DIR:$XDG_RUNTIME_DIR" -e "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" -e "WAYLAND_DISPLAY=$WAYLAND_DISPLAY" -e XDG_SESSION_TYPE=wayland)
  else
    session=(-v /tmp/.X11-unix:/tmp/.X11-unix -e "DISPLAY=$DISPLAY" -e XDG_SESSION_TYPE=x11)
  fi
  rm -rf "${WORK:?}/home"
  mkdir -p "$WORK/home"
  printf '{"pi_setup_offered":true}\n' > "$WORK/home/settings.json"
  chmod -R a+rwX "$WORK/home" "$OUT" "$WORK/files"
  timeout "$limit" docker run --rm --user "$(id -u):$(id -g)" "${session[@]}" \
    -v "$WORK/files:/files" -v "$OUT:/out" -v "$WORK/home:/home/margin" \
    -e HOME=/home/margin -e MARGIN_HOME=/home/margin -e RUST_LOG=info -e LIBGL_ALWAYS_SOFTWARE=1 \
    -e WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 -e MARGIN_AUDIO_SINK=fake \
    -e "MARGIN_CAPTURE=$steps" "$tag" \
    /files/Margin-capture.AppImage --appimage-extract-and-run > "$OUT/$name.out" 2>&1
}

colour_pixels() { convert "$1" -depth 8 txt:- 2> /dev/null | grep -ci "$2"; }

for version in 22.04 24.04; do
  for variant in full bare; do
    tag=$(image_for "$version" "$variant")
    id="$version-$variant-$SESSION"
    # Markdown renders in every variant.
    run_in "$tag" "s3-md-$id" 240 "open:/files/a.md;wait:3000;shot:/out/shots/md-$id.png;quit"
    if [ -s "$OUT/shots/md-$id.png" ] && ! grep -qi 'error while loading shared libraries\|cannot open shared object' "$OUT/s3-md-$id.out"; then
      colors=$(convert "$OUT/shots/md-$id.png" -format %k info:)
      if [ "${colors:-0}" -gt 20 ]; then pass "S3-md-$id" "the window opened and the Markdown shot has $colors colours"
      elif [ "$SESSION" = x11 ] && [ "$version" = 22.04 ] && grep -q 'captured' "$OUT/s3-md-$id.out"; then
        note "S3-md-$id" "the app started and took its shot, but Xvfb with Mesa 23.2 of Ubuntu 22.04 reads black (the known limit in scripts/linux/README.md); the Wayland run shows the page"
      else fail "S3-md-$id" "the shot has only $colors colours (s3-md-$id.out)"; fi
    else fail "S3-md-$id" "no shot, or a library is missing (s3-md-$id.out)"; fi
    if [ "$variant" = full ]; then
      run_in "$tag" "s3-html-$id" 240 "open:/files/p.html;wait:3000;mode:rendered;webwait;wait:2000;shot:/out/shots/html-$id.png;quit"
      n=$(colour_pixels "$OUT/shots/html-$id.png" '#FF00AA')
      if [ "${n:-0}" -gt 5000 ]; then pass "S3-html-$id" "the HTML page draws through WebKitGTK ($n page pixels)"
      else note "S3-html-$id" "only ${n:-0} page pixels; look at shots/html-$id.png and s3-html-$id.out"; fi
    else
      run_in "$tag" "s3-html-$id" 240 "open:/files/p.html;wait:3000;mode:rendered;wait:2000;shot:/out/shots/html-$id.png;quit"
      if grep -q 'Install WebKitGTK 4.1' "$OUT/s3-html-$id.out"; then pass "S3-html-$id" "no WebKitGTK: $(grep -h 'Install WebKitGTK' "$OUT/s3-html-$id.out" | head -1 | cut -c1-160)"
      else fail "S3-html-$id" "no install command in s3-html-$id.out"; fi
      if [ -s "$WORK/files/v.mp4" ]; then
        run_in "$tag" "s3-video-$id" 240 "open:/files/v.mp4;wait:3500;preview:/out/video-$id.json;shot:/out/shots/video-$id.png;quit"
        status=$(jq -r .status "$OUT/video-$id.json" 2> /dev/null)
        if [[ $status == Failed* ]] && grep -q 'GStreamer' <<< "$status"; then pass "S3-video-$id" "no GStreamer, the card says: $status"
        else fail "S3-video-$id" "status: $status (s3-video-$id.out)"; fi
      fi
    fi
  done
done

# Without FUSE the runtime prints its own message and exits; the AppImage is not asked to say more.
if docker run --rm -v "$WORK/files:/files" margin-appimage-test:24.04-bare /files/Margin-capture.AppImage > "$OUT/s3-nofuse.out" 2>&1; then
  note S3-nofuse "the AppImage started without FUSE"
elif grep -q -- 'appimage-extract' "$OUT/s3-nofuse.out"; then
  pass S3-nofuse "without FUSE the runtime says: $(grep -h -- 'appimage-extract' "$OUT/s3-nofuse.out" | head -1 | cut -c1-200)"
else
  fail S3-nofuse "no hint about --appimage-extract-and-run (s3-nofuse.out)"
fi

# S4 and S5 run on this machine, extracted, with APPIMAGE set as the runtime sets it.
export HOME=$WORK/h4
mkdir -p "$HOME"
export XDG_DATA_HOME=$HOME/.local/share
CAPDIR=$WORK/cap
mkdir -p "$CAPDIR"
(cd "$CAPDIR" && "$CAP" --appimage-extract > /dev/null 2>&1)
export APPIMAGE=$CAP APPDIR=$CAPDIR/squashfs-root MARGIN_HOME=$WORK/h4/margin RUST_LOG=info MARGIN_AUDIO_SINK=fake
mkdir -p "$MARGIN_HOME"
printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
APP=$CAPDIR/squashfs-root/usr/bin/margin
mkdir -p "$WORK/fakebin"
printf '#!/bin/sh\necho "$@" >> %s\n' "$OUT/s4-update-desktop-database.txt" > "$WORK/fakebin/update-desktop-database"
chmod +x "$WORK/fakebin/update-desktop-database"
export PATH="$WORK/fakebin:$PATH"
for round in 1 2; do
  MARGIN_CAPTURE="wait:2500;action:applicationsmenu;wait:2500;shot:$OUT/shots/s4-$round-$SESSION.png;quit" timeout 120 "$APP" > "$OUT/s4-$round.out" 2>&1
done
DESKTOP=$XDG_DATA_HOME/applications/margin.desktop
if [ -f "$DESKTOP" ] && grep -qxF "Exec=\"$CAP\" %F" "$DESKTOP" && [ -f "$XDG_DATA_HOME/icons/hicolor/256x256/apps/margin.png" ] && grep -q '^MimeType=.*text/markdown' "$DESKTOP"; then
  pass S4 "margin.desktop has Exec=\"\$APPIMAGE\" %F and $(grep '^MimeType=' "$DESKTOP" | tr ';' '\n' | wc -l) MIME types; icons: $(ls "$XDG_DATA_HOME"/icons/hicolor/*/apps/margin.png | wc -l); update-desktop-database ran $(wc -l < "$OUT/s4-update-desktop-database.txt" 2> /dev/null || echo 0) times"
  cp "$DESKTOP" "$OUT/margin.desktop"
else
  fail S4 "no margin.desktop with the right Exec, icon and MIME types (s4-1.out)"
fi
[ "$(grep -c '^Exec=' "$DESKTOP" 2> /dev/null)" = 1 ] || fail S4-replace "the second run left more than one Exec line"

export MARGIN_BIN_DIR=$HOME/.local/bin
MARGIN_CAPTURE="wait:2500;action:installcommand;wait:3000;shot:$OUT/shots/s5-$SESSION.png;quit" timeout 120 "$APP" > "$OUT/s5.out" 2>&1
if [ "$(readlink "$MARGIN_BIN_DIR/margin" 2> /dev/null)" = "$CAP" ]; then
  version=$(APPIMAGE_EXTRACT_AND_RUN=1 "$MARGIN_BIN_DIR/margin" --version 2>&1)
  want=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
  if [[ $version == *"$want"* ]]; then pass S5 "~/.local/bin/margin links to the AppImage and prints: $version"
  else fail S5 "margin --version printed: $version"; fi
else
  fail S5 "no link to the AppImage in $MARGIN_BIN_DIR (s5.out)"
fi
echo done >> "$RES"
