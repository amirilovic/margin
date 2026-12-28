#!/usr/bin/env bash
# The FilmCraft tab in Margin's capture build on Linux (#109), in light and dark. It builds the
# capture Margin and FilmCraft, installs FilmCraft from a catalog it packs into a temporary
# MARGIN_HOME, and writes $LINUX_DEV_OUT/results.txt, one "pass|fail <id> <note>" line each.
#   S11-preview  small.mp4 opens in Margin's player and shows a picture
#   S11-edit     Edit opens FilmCraft in the same tab; the surface is drawn
#   S11-cut      a cut and Save write small.fcproj next to the clip; the clip's hash is unchanged
#   S11-nosound  the tab says the clip plays without sound when the runner has no sound device
#   S11-nolibav  with gstreamer1.0-libav removed (last, it changes the machine) the same clip
#                opens to the sentence that names the package to install
# Screenshots: $LINUX_DEV_OUT/shots/<name>-<light|dark>.png.
# sessions: wayland
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
BIN=$ROOT/dist/capture/margin
mkdir -p "$OUT/shots"
if [ ! -x "$BIN" ]; then
  (cd "$ROOT" && scripts/ci/linux-core.sh build) > "$OUT/build-margin.log" 2>&1 || {
    tail -n 60 "$OUT/build-margin.log" >&2
    echo "filmcraft-ui: the capture build failed" >&2
    exit 1
  }
fi
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }
# Reads the status line and the notices out of the pictures.
sudo apt-get install -y tesseract-ocr > "$OUT/install-ocr.log" 2>&1 || echo "note tesseract did not install" | tee -a "$RES"
WORK=$(mktemp -d)
trap 'kill $(jobs -p) 2> /dev/null; rm -rf -- "${WORK:?}"' EXIT
export MARGIN_HOME=$WORK/home RUST_LOG=info RUST_BACKTRACE=1

CATALOG=$WORK/catalog
if (cd "$ROOT" && PROFILE=debug CATALOG_DIR=$CATALOG scripts/package-extensions.sh filmcraft) > "$OUT/package.log" 2>&1; then
  pass PACKAGE "linux-x64 archive: $(cd "$CATALOG" && ls ./*.tar.gz | tr '\n' ' ')"
else
  tail -n 40 "$OUT/package.log" >&2
  fail PACKAGE "scripts/package-extensions.sh filmcraft failed (see package.log)"
  exit 1
fi
CATALOG_URL=file://$CATALOG/index.json
SRC=$ROOT/extensions/filmcraft/fixtures/small.mp4

fresh() {
  rm -rf "$MARGIN_HOME"
  mkdir -p "$MARGIN_HOME"
  printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
}
run() { # <name> <seconds> <steps...>
  local name=$1 limit=$2 steps
  shift 2
  steps=$(IFS=';'; echo "$*")
  MARGIN_CAPTURE=$steps timeout "$limit" "$BIN" > "$OUT/$name.out" 2>&1
}
shot() { echo "$OUT/shots/$1-$2.png"; }
json() { echo "$OUT/$1.json"; }
sum() { cksum < "$1"; }
# The text of a picture, for the status line and the notices, which are drawn and not logged.
ocr() { # <png>
  local big=$WORK/ocr-$RANDOM.png
  convert "$1" -resize 250% -colorspace Gray "$big" 2> /dev/null && tesseract "$big" - 2> /dev/null | tr '\n' ' '
}
crashed() { grep -Eq 'panicked at|SIGSEGV|SIGABRT|stack overflow' "$OUT/$1.out" 2> /dev/null; }

# The razor tool is key c, then a click on the timeline. The point is tried until the tab is dirty.
POINTS=(585,582 560,590 620,582 585,632)

for theme in light dark; do
  fresh
  clip=$WORK/small-$theme.mp4
  cp "$SRC" "$clip"
  fcproj=$WORK/small-$theme.fcproj
  before=$(sum "$clip")
  dirty=no
  for pt in "${POINTS[@]}"; do
    rm -f "$fcproj"
    cp "$SRC" "$clip"
    if ! run "ui-$theme" 420 "catalog:$CATALOG_URL" wait:1500 install:filmcraft iwait "set:theme=$theme" \
      "open:$clip" wait:4000 "preview:$(json "preview-$theme")" "vframe:$OUT/shots/preview-frame-$theme.png" "shot:$(shot 29-linux-filmcraft-preview "$theme")" \
      mode:edit bwait wait:5000 "state:$(json "state1-$theme")" "surface:$OUT/shots/surface-$theme.png" "shot:$(shot 30-linux-filmcraft-edit "$theme")" \
      key:c wait:500 "click:$pt" wait:1500 "state:$(json "state2-$theme")" \
      action:save wait:4000 "state:$(json "state3-$theme")" "shot:$(shot 31-linux-filmcraft-cut-and-saved "$theme")" quit; then
      fail "S11-run-$theme" "the capture run did not finish in 420 s (see ui-$theme.out)"
      break
    fi
    if [ "$(jq -r '.tabs[(.active // 0)].dirty // false' "$(json "state2-$theme")" 2> /dev/null)" = true ]; then
      dirty=yes
      echo "note razor click at $pt made the tab dirty ($theme)" >> "$RES"
      break
    fi
  done
  crashed "ui-$theme" && fail "S11-crash-$theme" "a panic or signal is in ui-$theme.out" || pass "S11-crash-$theme" "no panic or signal in the log"

  st=$(jq -r '.status // empty' "$(json "preview-$theme")" 2> /dev/null)
  if [ "$st" = Ready ] && [ -s "$OUT/shots/preview-frame-$theme.png" ]; then
    pass "S11-preview-$theme" "player status Ready, frame written ($(jq -c '.pixelSize' "$(json "preview-$theme")" 2> /dev/null))"
  else
    fail "S11-preview-$theme" "player status '$st' (see preview-$theme.json)"
  fi
  if [ -s "$OUT/shots/surface-$theme.png" ] && ! cmp -s "$OUT/shots/surface-$theme.png" "$OUT/shots/preview-frame-$theme.png"; then
    colours=$(identify -format '%k' "$OUT/shots/surface-$theme.png" 2> /dev/null || echo 0)
    if [ "${colours:-0}" -ge 16 ]; then pass "S11-edit-$theme" "the tab drew $colours colours in the same tab"; else fail "S11-edit-$theme" "surface has $colours colours"; fi
  else
    fail "S11-edit-$theme" "no surface picture"
  fi
  if [ "$dirty" = yes ] && [ -s "$fcproj" ] && [ "$(sum "$clip")" = "$before" ]; then
    pass "S11-cut-$theme" "small-$theme.fcproj written ($(wc -c < "$fcproj") bytes), clip checksum unchanged"
  else
    fail "S11-cut-$theme" "dirty=$dirty fcproj=$([ -s "$fcproj" ] && echo yes || echo no) clip-unchanged=$([ "$(sum "$clip")" = "$before" ] && echo yes || echo no)"
  fi
  text=$(ocr "$(shot 30-linux-filmcraft-edit "$theme")")
  echo "$text" > "$OUT/ocr-edit-$theme.txt"
  if grep -qi 'without sound' <<< "$text"; then
    pass "S11-nosound-$theme" "the status line reads: $(grep -oiE 'No audio output device found[^.]*without sound' <<< "$text" | head -n1)"
  else
    fail "S11-nosound-$theme" "no 'without sound' in the text read from the picture (ocr-edit-$theme.txt; look at the 30-linux-filmcraft-edit picture)"
  fi
  [ ! -f "$OUT/ui-$theme.out" ] || grep -h 'filmcraft' "$OUT/ui-$theme.out" | head -n 20 | sed "s/^/  log $theme: /" >> "$RES"
done

# The libav plugin set removed, and with it plugins-bad (OpenH264 and faad): H.264 and AAC then
# have no decoder. Removing libav alone leaves those two, and the clip still plays.
sudo apt-get remove -y gstreamer1.0-libav gstreamer1.0-plugins-bad > "$OUT/remove-libav.log" 2>&1
rm -rf "$HOME/.cache/gstreamer-1.0"
for e in avdec_h264 openh264dec avdec_aac faad; do
  ! gst-inspect-1.0 "$e" > /dev/null 2>&1 || echo "note $e is still there" | tee -a "$RES"
done
for theme in light dark; do
  fresh
  clip=$WORK/nolibav-$theme.mp4
  cp "$SRC" "$clip"
  run "nolibav-$theme" 300 "catalog:$CATALOG_URL" wait:1500 install:filmcraft iwait "set:theme=$theme" \
    "open:$clip" wait:3000 mode:edit bwait wait:4000 "state:$(json "nolibav-$theme")" "shot:$(shot 32-linux-filmcraft-no-libav "$theme")" quit || true
  text=$(ocr "$(shot 32-linux-filmcraft-no-libav "$theme")")
  echo "$text" > "$OUT/ocr-nolibav-$theme.txt"
  if grep -qi 'apt install' <<< "$text"; then
    pass "S11-nolibav-$theme" "the tab says: $(grep -oiE 'Install [^.]*apt install[^.]*' <<< "$text" | head -n1)"
  else
    fail "S11-nolibav-$theme" "no 'apt install' in the text read from the picture (ocr-nolibav-$theme.txt; look at the 32-linux-filmcraft-no-libav picture)"
  fi
  crashed "nolibav-$theme" && fail "S11-nolibav-crash-$theme" "a panic or signal in the log" || true
done
