#!/usr/bin/env bash
# Acceptance checks of the surface extensions on Linux, in this session. The steps
# surfaces-<name>.sh call it with the extensions to check in $SURFACES_EXTS (words of figcraft,
# wordcraft, gridcraft, deckcraft, pdfcraft). It builds the capture Margin and those extensions,
# installs them into a temporary MARGIN_HOME through a catalog it packs itself, and writes
# $LINUX_DEV_OUT/results.txt, one "pass|fail <id> <note>" line each. A failed check is written
# down and the run goes on. Scenarios, as in the brief of feat/2-linux-surfaces:
#   S1  each extension draws, takes a key and a click, redraws after a resize, and saves
#   S2  the log names the surface mode; WGPU_BACKEND=gl and SURFACE_SIM_NO_DMABUF=1 use the memfd
#   S3  20 resizes leave the descriptors of Margin and the editor as they were
#   S4  text copied in Margin pastes in WordCraft, and text copied in WordCraft pastes in the chat
#   S5  key to frame (keylat) per extension
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
SESSION=${LINUX_DEV_SESSION:-x11}
BIN=$ROOT/dist/capture/margin
if [ ! -x "$BIN" ]; then
  (cd "$ROOT" && scripts/ci/linux-core.sh build) > "$OUT/build-margin.log" 2>&1 || {
    echo "surfaces: the capture build failed (see build-margin.log)" >&2
    tail -n 60 "$OUT/build-margin.log" >&2
    exit 1
  }
fi

WORK=$(mktemp -d)
trap 'kill $(jobs -p) 2> /dev/null; rm -rf -- "${WORK:?}"' EXIT
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }
export MARGIN_HOME=$WORK/home

# The five extensions, packed for linux-x64 into a catalog the capture build installs from.
CATALOG=$WORK/catalog
read -r -a EXTS <<< "${SURFACES_EXTS:-figcraft wordcraft gridcraft deckcraft pdfcraft}"
has() { [[ " ${EXTS[*]} " == *" $1 "* ]]; }
if (cd "$ROOT" && CATALOG_DIR=$CATALOG scripts/package-extensions.sh "${EXTS[@]}") > "$OUT/package.log" 2>&1; then
  pass PACKAGE "linux-x64 archives: $(cd "$CATALOG" && ls ./*.tar.gz | tr '\n' ' ')"
else
  tail -n 40 "$OUT/package.log" >&2
  fail PACKAGE "scripts/package-extensions.sh failed (see package.log)"
  exit 1
fi
CATALOG_URL=file://$CATALOG/index.json

fresh() {
  rm -rf "$MARGIN_HOME"
  mkdir -p "$MARGIN_HOME"
  printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
}
# run <name> <timeout s> <steps...>: the capture build with these steps, until it quits. The
# extra environment of the call is in $RUN_ENV (words of KEY=value).
run() {
  local name=$1 limit=$2 steps
  shift 2
  steps=$(IFS=';'; echo "$*")
  # shellcheck disable=SC2086
  env ${RUN_ENV:-} RUST_BACKTRACE=1 MARGIN_CAPTURE="$steps" timeout "$limit" "$BIN" > "$OUT/$name.out" 2>&1
}
png() { echo "$OUT/$1.png"; }
sum() { cksum < "$1"; }

# The sample of each extension: its template, or a one-page PDF for PdfCraft.
sample() { # <id> <dest dir>
  local id=$1 dir=$2 template
  case $id in
    pdfcraft)
      python3 - "$dir/sample.pdf" << 'PY'
import sys
objs = [
  "<< /Type /Catalog /Pages 2 0 R >>",
  "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
  "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
  None,
  "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
]
stream = "BT /F1 24 Tf 72 700 Td (Margin PDF sample) Tj ET"
objs[3] = "<< /Length %d >>\nstream\n%s\nendstream" % (len(stream), stream)
out = "%PDF-1.4\n"
offsets = []
for n, o in enumerate(objs):
    offsets.append(len(out))
    out += "%d 0 obj\n%s\nendobj\n" % (n + 1, o)
xref = len(out)
out += "xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)
for o in offsets:
    out += "%010d 00000 n \n" % o
out += "trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, xref)
open(sys.argv[1], "w", encoding="ascii").write(out)
PY
      echo "$dir/sample.pdf"
      ;;
    *)
      template=$(ls "$ROOT/extensions/$id/templates/"* 2> /dev/null | head -n1)
      [ -n "$template" ] || return 1
      cp "$template" "$dir/$(basename "$template")"
      echo "$dir/$(basename "$template")"
      ;;
  esac
}

# What a person does in each editor: a click where the content is, then a key. A deck gets a new
# slide from its ribbon (a capture key has no text), a PDF is read, so the click zooms the page.
edit_steps() { # <id>
  case $1 in
    deckcraft) echo "click:187,95;wait:800" ;;
    pdfcraft) echo "wait:2000;click:849,571;wait:700;click:849,571;wait:700" ;;
    gridcraft) echo "click:700,300;commit:hello;wait:400;key:enter;wait:600" ;;
    figcraft) echo "click:700,300;key:t;click:700,300;commit:hello;key:escape" ;;
    *) echo "click:700,300;commit:hello" ;;
  esac
}

# --- S1: every extension, in this session
for id in "${EXTS[@]}"; do
  fresh
  dir=$WORK/s1-$id
  mkdir -p "$dir"
  file=$(sample "$id" "$dir") || { fail "S1-$id" "no sample file"; continue; }
  before=$(sum "$file")
  IFS=';' read -r -a edit <<< "$(edit_steps "$id")"
  if ! run "s1-$id" 420 "catalog:$CATALOG_URL" wait:1500 "install:$id" iwait "open:$file" bwait wait:1500 \
    "surface:$(png "s1-$id-1")" "shot:$(png "s1-$id-window")" "${edit[@]}" wait:1500 "surface:$(png "s1-$id-2")" \
    resize:1100,700 wait:2000 frame "surface:$(png "s1-$id-3")" action:save wait:3000 quit; then
    fail "S1-$id" "the capture run did not finish in 420 s (see s1-$id.out)"
    continue
  fi
  problems=""
  for n in 1 2 3; do [ -s "$(png "s1-$id-$n")" ] || problems="$problems missing-surface-$n"; done
  if [ -z "$problems" ]; then
    [ "$(sum "$(png "s1-$id-1")")" != "$(sum "$(png "s1-$id-2")")" ] || problems="$problems key-and-click-changed-nothing"
    [ "$(sum "$(png "s1-$id-2")")" != "$(sum "$(png "s1-$id-3")")" ] || problems="$problems resize-changed-nothing"
    colours=$(python3 - "$(png "s1-$id-1")" << 'PY' 2> /dev/null || echo 0
import sys, zlib, struct
d = open(sys.argv[1], "rb").read()
# Count the distinct bytes of the decompressed image data: a blank picture has very few.
pos, raw = 8, b""
while pos < len(d):
    n, t = struct.unpack(">I4s", d[pos:pos + 8])
    if t == b"IDAT":
        raw += d[pos + 8:pos + 8 + n]
    pos += 12 + n
print(len(set(zlib.decompress(raw))))
PY
)
    [ "${colours:-0}" -ge 6 ] || problems="$problems first-draw-is-blank"
  fi
  if [ "$id" = pdfcraft ]; then
    [ "$(head -c 5 "$file")" = "%PDF-" ] || problems="$problems saved-file-is-no-longer-a-pdf"
  else
    [ "$(sum "$file")" != "$before" ] || problems="$problems file-not-saved-with-a-change"
  fi
  if [ -z "$problems" ]; then pass "S1-$id" "$SESSION: drew, took a key and a click, redrew after a resize, saved"
  else fail "S1-$id" "$SESSION:$problems"; fi
done

# --- S2: the mode in the log, and the fallback (checked with FigCraft)
if has figcraft; then
fig_sample=$(sample figcraft "$WORK" 2> /dev/null)
mode_line() { grep -h 'shared surfaces:' "$OUT/$1.out" 2> /dev/null | head -n1 | cut -c1-240; }
s2() { # <name> <env words> <what the log must contain>
  local name=$1 want=$3
  fresh
  cp "$fig_sample" "$WORK/s2.figcraft"
  local before
  before=$(sum "$WORK/s2.figcraft")
  RUN_ENV=$2 run "$name" 300 "catalog:$CATALOG_URL" wait:1500 install:figcraft iwait "open:$WORK/s2.figcraft" bwait wait:1500 \
    "surface:$(png "$name-1")" click:700,300 key:t click:700,300 commit:hello key:escape wait:1500 "surface:$(png "$name-2")" "shot:$(png "$name-window")" action:save wait:3000 quit
  local line
  line=$(mode_line "$name")
  if ! grep -q -- "$want" <<< "$line"; then fail "S2-$name" "the log has: ${line:-no mode line} (wanted $want)"
  elif [ "$(sum "$(png "$name-1")")" = "$(sum "$(png "$name-2")")" ]; then fail "S2-$name" "$line, but a key and click changed nothing"
  elif [ "$(sum "$WORK/s2.figcraft")" = "$before" ]; then fail "S2-$name" "$line, but the file was not saved"
  else pass "S2-$name" "$line"; fi
}
s2 s2-default "" "shared surfaces: \(dma-buf\|memfd\) mode"
s2 s2-sim-no-dmabuf "SURFACE_SIM_NO_DMABUF=1" "memfd mode (fallback"
if [ "$SESSION" = x11 ]; then
  s2 s2-gl "WGPU_BACKEND=gl" "memfd mode (fallback"
else
  echo "note S2-gl on Wayland, GPUI cannot make a GL surface (the dma-buf trial found the same), so only the simulation switch is used" >> "$RES"
fi
# The stand-in for a real dma-buf: lavapipe cannot export one, an opaque descriptor takes its place.
s2 s2-opaque-fd "SURFACE_ALLOW_OPAQUE_FD=1" "dma-buf mode (opaque-fd"

fi

# --- S3: 20 resizes keep the descriptor counts
if has figcraft; then
fresh
cp "$fig_sample" "$WORK/s3.figcraft"
resizes=()
for _ in $(seq 1 10); do resizes+=("resize:1000,700" wait:350 "resize:1200,800" wait:350); done
RUN_ENV="" run s3 300 "catalog:$CATALOG_URL" wait:1500 install:figcraft iwait "open:$WORK/s3.figcraft" bwait wait:2000 \
  "write:$WORK/s3-before=go" wait:5000 "${resizes[@]}" wait:2000 "write:$WORK/s3-after=go" wait:7000 quit &
s3pid=$!
fds() { ls "/proc/$1/fd" 2> /dev/null | wc -l; }
editor_pid() { pgrep -f -- '--margin-editor' | head -n1; }
for _ in $(seq 1 200); do [ -f "$WORK/s3-before" ] && break; sleep 0.5; done
host1=$(fds "$s3pid"); ed=$(editor_pid); ed1=$(fds "${ed:-0}")
for _ in $(seq 1 200); do [ -f "$WORK/s3-after" ] && break; sleep 0.5; done
sleep 2
host2=$(fds "$s3pid"); ed2=$(fds "${ed:-0}")
wait "$s3pid" 2> /dev/null
if [ -z "$ed" ]; then fail S3 "no editor process was found"
elif [ "$host2" -le "$host1" ] && [ "$ed2" -le "$ed1" ]; then
  pass S3 "descriptors before and after 20 resizes: host $host1 -> $host2, editor $ed1 -> $ed2"
else fail S3 "descriptors grew: host $host1 -> $host2, editor $ed1 -> $ed2"; fi

fi

# --- S4: the clipboard between Margin and WordCraft
if has wordcraft; then
# Wayland lets a client own the clipboard only after a key or button press event with a serial, and the
# capture's own input is synthetic. So a virtual keyboard (wtype) presses Shift now and then, which gives
# the Margin window real key serials, as a person typing would.
SHIFTPID=
if [ "$SESSION" = wayland ]; then
  command -v wtype > /dev/null 2>&1 || sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends wtype > "$OUT/wtype.log" 2>&1 || true
  if command -v wtype > /dev/null 2>&1; then
    (while :; do wtype -M shift -m shift 2> /dev/null || true; sleep 0.3; done) &
    SHIFTPID=$!
  else echo "S4: wtype is not available, so the Wayland clipboard checks cannot get a key serial" >> "$RES"; fi
fi
fresh
word=$(sample wordcraft "$WORK")
printf 'Margin clipboard text\n' > "$WORK/chat-source.txt"
run s4a 300 "catalog:$CATALOG_URL" wait:1500 install:wordcraft iwait "open:$word" bwait wait:1500 \
  "clipset:from-margin-to-wordcraft" click:700,300 key:ctrl-v wait:1500 "surface:$(png s4-pasted)" action:save wait:3000 quit
if grep -q 'from-margin-to-wordcraft' <<< "$(unzip -p "$word" word/document.xml 2> /dev/null)" && grep -q 'clipboard: the editor read' "$OUT/s4a.out"; then
  pass S4-into-wordcraft "Ctrl+V in WordCraft pasted text copied in Margin, which the editor read through Margin (the text is in word/document.xml)"
else fail S4-into-wordcraft "the pasted text is not in the saved document (see s4a.out, s4-pasted.png)"; fi
fresh
word=$(sample wordcraft "$WORK")
run s4b 300 "catalog:$CATALOG_URL" wait:1500 install:wordcraft iwait "open:$word" bwait wait:1500 \
  click:700,300 commit:copied-in-wordcraft key:ctrl-a key:ctrl-c wait:1000 "clipout:$WORK/s4-clip.txt" \
  "draft:" action:paste wait:500 "composerout:$WORK/s4-composer.txt" quit
if grep -q 'copied-in-wordcraft' "$WORK/s4-clip.txt" 2> /dev/null && grep -q 'clipboard: the editor wrote' "$OUT/s4b.out"; then
  pass S4-from-wordcraft "text copied in WordCraft reached Margin's clipboard through the editor's write (composer after a paste: '$(head -c 40 "$WORK/s4-composer.txt" 2> /dev/null)')"
else fail S4-from-wordcraft "clipboard: '$(head -c 80 "$WORK/s4-clip.txt" 2> /dev/null)' composer: '$(head -c 80 "$WORK/s4-composer.txt" 2> /dev/null)' (see s4b.out)"; fi
[ -z "$SHIFTPID" ] || kill "$SHIFTPID" 2> /dev/null || true
grep -h 'clipboard:' "$OUT/s4a.out" "$OUT/s4b.out" >> "$RES" 2> /dev/null || true

fi

# --- S5: key to frame, reported, not treated as proof
export MARGIN_MEM_OUT=$OUT/keylat.jsonl
: > "$MARGIN_MEM_OUT"
for id in "${EXTS[@]}"; do
  fresh
  dir=$WORK/s5-$id
  mkdir -p "$dir"
  file=$(sample "$id" "$dir") || continue
  run "s5-$id" 300 "catalog:$CATALOG_URL" wait:1500 "install:$id" iwait "open:$file" bwait wait:2000 click:700,300 wait:300 "keylat:$id,100,right" quit \
    || echo "note S5-$id the capture run did not finish" >> "$RES"
done
cat "$MARGIN_MEM_OUT" >> "$RES"
echo "done" >> "$RES"
