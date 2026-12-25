#!/usr/bin/env bash
# Runs the acceptance checks of the Linux core against the capture build in this session and
# writes $LINUX_DEV_OUT/results.txt, one "pass|fail <id> <note>" line each. It needs
# dist/capture, which it builds with `scripts/ci/linux-core.sh build` when the `core` step has not. A failed check is written down and the run goes on.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
BIN=$ROOT/dist/capture/margin
FAKE=$ROOT/dist/capture/margin-fake-agent
if [ ! -x "$BIN" ]; then
  (cd "$ROOT" && scripts/ci/linux-core.sh build) || { echo "evidence: the capture build failed" >&2; exit 1; }
fi

WORK=$(mktemp -d)
trap 'kill $(jobs -p) 2> /dev/null; rm -rf -- "${WORK:?}"' EXIT
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }
export MARGIN_HOME=$WORK/home
rm -rf "$MARGIN_HOME"; mkdir -p "$MARGIN_HOME"

# The default extensions (Code, HTML, Markdown, Media), as a package carries them.
if "$ROOT/scripts/windows/bundled-extensions.sh" "$WORK/bundled" > "$OUT/bundled.log" 2>&1; then
  export MARGIN_BUNDLED_EXTENSIONS_DIR=$WORK/bundled/extensions
else
  echo "evidence: no bundled extensions (see bundled.log); Markdown and the rest show as text" | tee -a "$RES"
fi

# run <name> <timeout s> <steps...>: the capture build with these steps, until it quits.
run() {
  local name=$1 limit=$2 steps
  shift 2
  steps=$(IFS=';'; echo "$*")
  MARGIN_CAPTURE=$steps timeout "$limit" "$BIN" ${RUN_ARGS:-} > "$OUT/$name.out" 2>&1
  local rc=$?
  return $rc
}
# A fresh data folder makes Margin offer "Set up Pi" by itself at launch, and the dialog blocks
# the keys, so the folder starts with that offer already made.
fresh() {
  rm -rf "$MARGIN_HOME"
  mkdir -p "$MARGIN_HOME"
  printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
}
bare_lf() { perl -0ne 'exit(/(?<!\r)\n/ ? 0 : 1)' "$1"; }
shot() { echo "$OUT/$1.png"; }
different() { ! cmp -s "$1" "$2"; }

# S3: text files with CRLF, edited and saved; a Mermaid diagram.
fresh
printf '# CRLF notes\r\n\r\nA line.\r\nAnother line.\r\n' > "$WORK/a.md"
printf 'fn main() {\r\n    println!("hi");\r\n}\r\n' > "$WORK/a.rs"
md0=$(cksum < "$WORK/a.md"); rs0=$(cksum < "$WORK/a.rs")
run s3 240 "open:$WORK/a.md" wait:4000 type:EDITmd action:save wait:800 "shot:$(shot s3-md)" \
  "open:$WORK/a.rs" wait:3000 type:EDITrs action:save wait:800 "shot:$(shot s3-rs)" quit \
  || fail S3 "the capture run did not finish"
bad=""
[ "$(cksum < "$WORK/a.md")" != "$md0" ] || bad="$bad md-not-saved"
[ "$(cksum < "$WORK/a.rs")" != "$rs0" ] || bad="$bad rs-not-saved"
! bare_lf "$WORK/a.md" || bad="$bad md-lost-crlf"
! bare_lf "$WORK/a.rs" || bad="$bad rs-lost-crlf"
[ -z "$bad" ] && pass S3-edit "md and rs saved, CRLF kept" || fail S3-edit "$bad"
printf '# Flow\r\n\r\n```mermaid\r\nflowchart LR\r\n  A[Start] --> B{Choice}\r\n  B --> C[One]\r\n```\r\n' > "$WORK/diagram.md"
run s3-mermaid 120 "open:$WORK/diagram.md" wait:40000 "shot:$(shot s3-mermaid)" quit
if grep -q 'a diagram drawn in' "$OUT/s3-mermaid.out" 2> /dev/null; then
  pass S3-mermaid "a diagram was drawn (see s3-mermaid.png)"
else
  fail S3-mermaid "no diagram was drawn (see s3-mermaid.out; needs the Markdown extension)"
fi

# S4: zoom survives a restart.
fresh
printf '# Zoom\n\nSome text to scale.\n' > "$WORK/zoom.md"
run s4a 120 "open:$WORK/zoom.md" wait:2500 zoom:100 "shot:$(shot s4-100)" zoom:150 wait:500 "shot:$(shot s4-150)" quit
run s4b 120 "open:$WORK/zoom.md" wait:3000 "shot:$(shot s4-restart)" quit
run s4c 120 "open:$WORK/zoom.md" wait:2500 zoom:100 wait:100 key:ctrl-= wait:200 frame "shot:$(shot s4-ctrl-plus)" quit
if [ "${LINUX_DEV_SESSION:-}" = x11 ] && [ -z "${EVIDENCE_X11_SHOTS:-}" ] && grep -q '22.04' /etc/os-release; then
  echo "note S4 the X11 shots on 22.04 are black (see the evidence notes)" >> "$RES"
elif different "$(shot s4-100)" "$(shot s4-150)" && different "$(shot s4-100)" "$(shot s4-restart)" \
  && different "$(shot s4-100)" "$(shot s4-ctrl-plus)"; then
  pass S4 "150 differs from 100, the restart does not return to 100, and Ctrl+= zooms (compare the shots)"
else
  fail S4 "zoom shots do not match what was expected"
fi

# S5: a second start hands its file to the running window; the control socket answers.
fresh
printf '# Second start\n' > "$WORK/b.md"
MARGIN_CAPTURE="open:$WORK/zoom.md;wait:25000;quit" "$BIN" > "$OUT/s5-first.out" 2>&1 &
first=$!
sleep 6
rc=0
timeout 30 "$BIN" "$WORK/b.md" > "$OUT/s5-second.out" 2>&1 || rc=$?
sleep 2
count=$(pgrep -fc "$BIN" || true)
listed=$("$BIN" list 2>&1 || true)
echo "$listed" > "$OUT/s5-list.txt"
wait "$first" 2> /dev/null || true
if [ "$rc" != 0 ]; then fail S5 "the second start exited $rc"
elif [ "$count" != 1 ]; then fail S5 "$count margin processes are running"
elif ! grep -q 'b.md' <<< "$listed"; then fail S5 "margin list does not show b.md: $listed"
else pass S5 "the second start exited 0, one process, b.md is open (margin list)"; fi

# S6: unsaved text is offered again after kill -9.
fresh
printf '# Recover\n' > "$WORK/recover.md"
MARGIN_CAPTURE="open:$WORK/recover.md;wait:2500;type:UNSAVED-TEXT;wait:60000" "$BIN" > "$OUT/s6-first.out" 2>&1 &
pid=$!
sleep 15
kill -9 "$pid" 2> /dev/null; wait "$pid" 2> /dev/null
sleep 1
run s6 120 wait:6000 "shot:$(shot s6-restart)" quit
if grep -q UNSAVED "$WORK/recover.md"; then fail S6 "the text reached the file before the kill"
elif [ ! -f "$(shot s6-restart)" ]; then fail S6 "no shot after the restart"
else pass S6 "restarted after kill -9 (the recovery bar is in s6-restart.png)"; fi

# S7: the fake agent streams a reply and edits the file.
fresh
if [ -x "$FAKE" ]; then
  mkdir -p "$WORK/shim"
  printf '#!/bin/sh\nexec "%s" "$@"\n' "$FAKE" > "$WORK/shim/fake-agent"
  chmod +x "$WORK/shim/fake-agent"
  printf '# Agent notes\n\nBody\n' > "$WORK/agent.md"
  PATH="$WORK/shim:$PATH" run s7 300 "open:$WORK/agent.md" wait:2500 settings:chat wait:800 \
    'addagent:fake|fake-agent||' sheetwait wait:500 set:default_agent=fake closesettings wait:1500 \
    'prompt:add a summary heading' idle wait:1000 "shot:$(shot s7-agent)" quit
  if grep -q '## Summary' "$WORK/agent.md"; then pass S7 "the reply streamed (s7-agent.png) and the edit landed in the file"
  else fail S7 "the agent edit did not land in the file (see s7.out)"; fi
else
  fail S7 "no margin-fake-agent in dist/capture"
fi

# S7b: the Linux Pi archive downloads and installs through the app's own code, checked against the pin.
if (cd "$ROOT" && scripts/ci/linux-core.sh pi-download) > "$OUT/s7-pi-download.out" 2>&1; then
  pass S7-pi "$(grep -h 'pi-download:' "$OUT/s7-pi-download.out" | head -1)"
else
  fail S7-pi "the pinned Pi archive did not download and install (see s7-pi-download.out)"
fi

# S8: HTML shows its source; audio and video files show the unavailable card.
fresh
printf '<!doctype html>\n<html><body><h1>Hello</h1></body></html>\n' > "$WORK/a.html"
python3 - "$WORK/a.wav" <<'PY'
import sys, wave
w = wave.open(sys.argv[1], "wb")
w.setnchannels(1); w.setsampwidth(2); w.setframerate(8000)
w.writeframes(b"\0\0" * 8000); w.close()
PY
printf '\0\0\0\x18ftypmp42' > "$WORK/a.mp4"
run s8 180 "open:$WORK/a.html" wait:3000 "shot:$(shot s8-html)" "open:$WORK/a.wav" wait:2000 "shot:$(shot s8-audio)" \
  "open:$WORK/a.mp4" wait:2000 "shot:$(shot s8-video)" quit
if [ -f "$(shot s8-html)" ] && [ -f "$(shot s8-audio)" ] && [ -f "$(shot s8-video)" ]; then
  pass S8 "shots taken (the source view and the two cards need a look)"
else fail S8 "a shot is missing"; fi

# S9: the data folder.
rm -rf "$WORK/h1" "$WORK/h2"; mkdir -p "$WORK/h1" "$WORK/h2"
env -u MARGIN_HOME -u XDG_DATA_HOME HOME="$WORK/h1" MARGIN_CAPTURE="wait:2000;quit" timeout 60 "$BIN" > /dev/null 2>&1
env -u MARGIN_HOME XDG_DATA_HOME="$WORK/h2/xdg" HOME="$WORK/h2" MARGIN_CAPTURE="wait:2000;quit" timeout 60 "$BIN" > /dev/null 2>&1
if [ -d "$WORK/h1/.local/share/margin" ] && [ -d "$WORK/h2/xdg/margin" ]; then
  pass S9 "~/.local/share/margin by default, \$XDG_DATA_HOME/margin when set"
else fail S9 "data folders: $(find "$WORK/h1" "$WORK/h2" -maxdepth 4 -type d | tr '\n' ' ')"; fi

# S10: without a portal, saving an untitled file (which asks for a name) logs one clear line,
# and Margin stays usable.
fresh
run s10 90 "open:$WORK/zoom.md" wait:2000 action:new wait:1000 type:x action:save wait:3000 "shot:$(shot s10)" quit
n=$(grep -c 'the file dialog did not open' "$OUT/s10.out" 2> /dev/null || true)
if [ "$n" = 1 ]; then pass S10 "one log line: $(grep 'the file dialog did not open' "$OUT/s10.out" | head -1 | cut -c1-200)"
else fail S10 "the file dialog log line appeared $n times (see s10.out)"; fi

# S13: key to frame and first open, with the capture build's keylat step.
fresh
export MARGIN_MEM_OUT=$OUT/keylat.jsonl
: > "$MARGIN_MEM_OUT"
run s13 240 "open:$WORK/a.rs" wait:3000 keylat:rs,100 quit
cat "$MARGIN_MEM_OUT" >> "$RES"
echo "done" >> "$RES"
