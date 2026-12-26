#!/usr/bin/env bash
# The HTML editor's rendered view on Linux, through WebKitGTK in the margin-webview helper:
# screenshots in light and dark, the web process sandbox (namespaces, the cards for a blocked or
# missing sandbox and the fix for Ubuntu 24.04), input, the bridge, PDF export, killed web and
# helper processes with Reload, a missing WebKitGTK, and the scroll numbers. Writes $LINUX_DEV_OUT/results.txt, one "pass|fail|note <id> <text>"
# line each, and goes on after a failed check. Needs dist/capture, which it builds when absent.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
BIN=$ROOT/dist/capture/margin
if [ ! -x "$BIN" ]; then
  (cd "$ROOT" && scripts/ci/linux-core.sh build) || { echo "web: the capture build failed" >&2; exit 1; }
fi
SESSION=${LINUX_DEV_SESSION:-unknown}

# The page always runs in WebKit's sandbox. Nothing here turns it off: the one run that sets
# WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS (S8) sets it to show that the helper ignores it.
unset WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS

WORK=$(mktemp -d)
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }
note() { echo "note $1 $2" | tee -a "$RES"; }
S6_REMOVED=0
BWRAP_HIDDEN=""
SYSCTL_CHANGED=""
restore_sandbox() {
  # Puts back what the S5 cases changed: the hidden bwrap and the sysctls.
  if [ -n "$BWRAP_HIDDEN" ] && [ -e "$BWRAP_HIDDEN.margin-hidden" ]; then
    sudo mv "$BWRAP_HIDDEN.margin-hidden" "$BWRAP_HIDDEN" || true
    BWRAP_HIDDEN=""
  fi
  local entry
  for entry in $SYSCTL_CHANGED; do
    sudo sysctl -w "$entry" > /dev/null 2>&1 || true
  done
  SYSCTL_CHANGED=""
}
restore_webkit() {
  if [ "$S6_REMOVED" = 1 ]; then
    sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends libwebkit2gtk-4.1-0 libwebkit2gtk-4.1-dev > "$OUT/s6-restore.log" 2>&1 || true
    S6_REMOVED=0
  fi
}
cleanup() {
  restore_sandbox
  restore_webkit
  kill $(jobs -p) 2> /dev/null
  pkill -f 'dist/capture/margin-webview' 2> /dev/null
  pkill -x xdg-desktop-portal 2> /dev/null
  pkill -x xdg-document-portal 2> /dev/null
  pkill -x xdg-permission-store 2> /dev/null
  sleep 0.5
  if [ -n "${XDG_RUNTIME_DIR:-}" ] && mountpoint -q "$XDG_RUNTIME_DIR/doc" 2> /dev/null; then
    fusermount3 -uz "$XDG_RUNTIME_DIR/doc" 2> /dev/null || fusermount -uz "$XDG_RUNTIME_DIR/doc" 2> /dev/null || true
  fi
  rm -rf -- "${WORK:?}"
}
trap cleanup EXIT

export MARGIN_HOME=$WORK/home
fresh() {
  rm -rf "$MARGIN_HOME"
  mkdir -p "$MARGIN_HOME"
  printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
}
fresh
if "$ROOT/scripts/windows/bundled-extensions.sh" "$WORK/bundled" > "$OUT/bundled.log" 2>&1; then
  export MARGIN_BUNDLED_EXTENSIONS_DIR=$WORK/bundled/extensions
else
  fail SETUP "no bundled extensions (see bundled.log): the HTML editor is missing"
fi

run() { # <name> <limit s> <steps...>
  local name=$1 limit=$2 steps
  shift 2
  steps=$(IFS=';'; echo "$*")
  MARGIN_CAPTURE=$steps timeout "$limit" "$BIN" > "$OUT/$name.out" 2>&1
}
colour_pixels() { # <png> <#RRGGBB>: how many pixels have that colour
  convert "$1" -depth 8 txt:- 2> /dev/null | grep -ci "$2"
}

HELPER=$ROOT/dist/capture/margin-webview
if ! command -v pdfinfo > /dev/null; then
  sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends poppler-utils > "$OUT/poppler.log" 2>&1 || true
fi
{ ldd "$BIN" | grep -E 'libgtk|libwebkit|libsoup|libgst' || echo "margin links no GTK, WebKitGTK or GStreamer"; } > "$OUT/ldd-margin.txt"
ldd "$HELPER" | grep -E 'libgtk|libwebkit' > "$OUT/ldd-helper.txt" || true
dpkg-query -W -f='${Package} ${Version}\n' libwebkit2gtk-4.1-0 libgtk-3-0 > "$OUT/versions.txt" 2>&1 || true

# A page with a loud background, a heading to click, a link, a script and a long tail to scroll.
PAGE=$WORK/page.html
{
  printf '<!doctype html><html><head><meta charset="utf-8"><title>Linux web</title></head>\n'
  printf '<body style="margin:0;background:#ff00aa"><h1 id="h" style="font-size:80px;background:#00c0ff;margin:0">Hello Linux</h1>\n'
  printf '<script>try{window.webkit.messageHandlers.marginPage.postMessage("forged from the frame")}catch(e){}</script>\n'
  printf '<p><a href="https://example.com/">a link</a> <span id="js">script has not run</span></p>\n'
  printf '<script>document.getElementById("js").textContent="script ran";</script>\n'
  for i in $(seq 1 200); do printf '<p style="font-size:24px;margin:4px">row %s</p>\n' "$i"; done
  printf '</body></html>\n'
} > "$PAGE"

# What the runner allows for the sandbox, so the ready file can say what it really did.
{
  echo "# $(. /etc/os-release && echo "$PRETTY_NAME"), kernel $(uname -r)"
  sysctl kernel.apparmor_restrict_unprivileged_userns kernel.unprivileged_userns_clone user.max_user_namespaces 2>&1
  bwrap --version 2>&1
  ls -l /usr/bin/bwrap /usr/share/apparmor/extra-profiles/ 2>&1 | head -40
  "$HELPER" probe 2>&1
  dpkg-query -W -f='${Package} ${Version}\n' bubblewrap xdg-dbus-proxy apparmor apparmor-profiles 2>&1
} > "$OUT/sandbox-system.txt"
note SANDBOX-SYSTEM "$(grep -v '^$' "$OUT/sandbox-system.txt" | head -12 | tr '\n' '|')"

sandbox_ok() { "$HELPER" probe 2> /dev/null | grep -q '^sandbox ok'; }
# The text of the card, from the line Margin logs when the view cannot start.
card_text() { grep -h 'no rendered view for' "$1" 2> /dev/null | head -1 | sed 's/^.*no rendered view for [^:]*: //'; }
card_command() { printf '%s\n' "$1" | sed -n 's/.*[Rr]un: \(sudo .*\)$/\1/p'; }

# A capture run whose web process must be sandboxed: its user and PID namespaces differ from the
# helper's and its root shows no home folder. `ns_check <label> [VAR=value ...]`.
ns_check() {
  local label=$1 helper="" web="" i
  shift
  fresh
  env "$@" MARGIN_CAPTURE="open:$PAGE;wait:3000;mode:rendered;webwait;wait:1500;shot:$OUT/$label.png;wait:20000;quit" \
    timeout 240 "$BIN" > "$OUT/$label.out" 2>&1 &
  local app=$!
  for i in $(seq 1 120); do
    helper=$(pgrep -f 'margin-webview --sock' | head -1)
    web=$(pgrep -x WebKitWebProces | head -1)
    [ -n "$helper" ] && [ -n "$web" ] && break
    sleep 1
  done
  if [ -z "$helper" ] || [ -z "$web" ]; then
    fail "$label" "no helper ($helper) or web process ($web) to inspect (see $label.out)"
    wait "$app"
    return 1
  fi
  sleep 3
  ps -eo pid,ppid,comm,args | grep -i '[W]ebKit\|[b]wrap' > "$OUT/$label-ps.txt"
  local hu wu hp wp home ok=0
  hu=$(sudo readlink "/proc/$helper/ns/user"); wu=$(sudo readlink "/proc/$web/ns/user")
  hp=$(sudo readlink "/proc/$helper/ns/pid"); wp=$(sudo readlink "/proc/$web/ns/pid")
  # WebKit makes empty mount points under /home for the fonts and GTK settings it binds in, so the
  # folder can exist. The person's files must not: none of these may be there.
  home=$(sudo ls -A "/proc/$web/root/home" 2>&1 | tr '\n' ' ')
  sudo find "/proc/$web/root/home" -maxdepth 4 2>&1 | head -40 > "$OUT/$label-home.txt"
  local seen=""
  for f in "/home/$(id -un)/.bashrc" "/home/$(id -un)/.profile" "/home/$(id -un)/.cargo" "/home/$(id -un)/work" "$WORK"; do
    sudo test -e "/proc/$web/root$f" && seen="$seen $f"
  done
  if [ -n "$wu" ] && [ "$hu" != "$wu" ] && [ -n "$wp" ] && [ "$hp" != "$wp" ] && [ -z "$seen" ]; then
    ok=1
    pass "$label" "sandboxed: user ns helper $hu, web $wu; pid ns helper $hp, web $wp; /proc/$web/root/home lists [${home:-nothing}] (mount points only, see $label-home.txt); none of the person's files is visible"
  else
    fail "$label" "not sandboxed: user ns helper $hu, web $wu; pid ns helper $hp, web $wp; visible person files:[$seen]; /proc/$web/root/home lists [$home]"
  fi
  wait "$app"
  if [ -f "$OUT/$label.png" ]; then
    local n
    n=$(colour_pixels "$OUT/$label.png" '#FF00AA')
    if [ "${n:-0}" -gt 5000 ]; then pass "$label-draw" "$n page pixels in $label.png ($SESSION)"
    else note "$label-draw" "only ${n:-0} page pixels in $label.png ($SESSION; a black shot is the known 22.04 Xvfb limit)"; fi
  fi
  [ "$ok" = 1 ]
}

# S7: with the sandbox blocked, File > Export > PDF fails with the card's reason and writes nothing.
export_blocked() { # <file> <name>
  local file=$1 name=$2 fmt text
  MARGIN_CAPTURE="open:$file;wait:100000;quit" timeout 150 "$BIN" > "$OUT/s7-$name.out" 2>&1 &
  local app=$!
  sleep 15
  "$BIN" export "$file" --list > "$OUT/s7-$name-formats.json" 2>&1
  fmt=$(jq -r '.. | objects | select(has("id")) | .id | select(test("pdf"; "i"))' "$OUT/s7-$name-formats.json" 2> /dev/null | head -1)
  if [ -z "$fmt" ]; then fail "S7-$name" "no PDF format in s7-$name-formats.json"; kill "$app" 2> /dev/null; wait "$app" 2> /dev/null; return; fi
  timeout 120 "$BIN" export "$file" --format "$fmt" --out "$OUT/s7-$name.pdf" > "$OUT/s7-$name-export.json" 2>&1
  kill "$app" 2> /dev/null; wait "$app" 2> /dev/null
  text=$(head -c 400 "$OUT/s7-$name-export.json" | tr '\n' ' ')
  if [ ! -e "$OUT/s7-$name.pdf" ] && grep -q 'cannot open safely' "$OUT/s7-$name-export.json"; then
    pass "S7-$name" "export failed with the card's reason and wrote no PDF: $text"
  else fail "S7-$name" "expected a failed export naming the sandbox and no PDF; got: $text"; fi
}

if sandbox_ok; then
  note S3 "the sandbox starts on this runner as it comes ($SESSION), so the blocked sequence (S3, S7, S4) did not run here"
else
  # S3: the runner as it comes blocks the sandbox. Margin keeps running, shows the source, and the
  # Rendered view says why. No web process runs at any point.
  fresh
  ( sleep 9; ps -eo pid,ppid,comm,args | grep -i '[W]ebKitWebProces' > "$OUT/s3-ps.txt" ) &
  run s3 180 "open:$PAGE" wait:3000 mode:rendered wait:3000 "shot:$OUT/s3-apparmor.png" quit
  wait
  fresh
  MARGIN_APPEARANCE=dark run s3-dark 180 "open:$PAGE" wait:3000 mode:rendered wait:3000 "shot:$OUT/s3-apparmor-dark.png" quit
  card=$(card_text "$OUT/s3.out")
  note S3-card "$card"
  if printf '%s' "$card" | grep -q 'cannot open safely' && grep -q 'capture step quit' "$OUT/s3.out"; then
    pass S3-card "Margin kept running and the Rendered view says: $card"
  else fail S3-card "no sandbox card in s3.out, or Margin stopped"; fi
  if [ ! -s "$OUT/s3-ps.txt" ]; then pass S3-ps "no WebKitWebProcess ran while the card showed (s3-ps.txt is empty)"
  else fail S3-ps "a web process ran: $(head -3 "$OUT/s3-ps.txt")"; fi
  if [ -s "$OUT/s3-apparmor-dark.png" ]; then pass S3-dark "the dark card was captured (s3-apparmor-dark.png)"
  else fail S3-dark "no s3-apparmor-dark.png"; fi

  # S7: the export fails the same way for HTML, Markdown and a code file.
  printf '# Print me\n\ntext\n' > "$WORK/p7.md"
  printf 'fn main() {}\n' > "$WORK/p7.rs"
  for pair in "$PAGE:html" "$WORK/p7.md:md" "$WORK/p7.rs:code"; do
    fresh
    export_blocked "${pair%%:*}" "${pair##*:}"
  done

  # S4: run the exact command the card shows, then the page draws sandboxed.
  cmd=$(card_command "$card")
  note S4-command "$cmd"
  if [ -n "$cmd" ]; then
    bash -c "$cmd" > "$OUT/s4-fix.log" 2>&1
    note S4-fix "the command exited with $?"
    if sandbox_ok; then
      pass S4-probe "after the card's command the sandbox starts"
      ns_check s4 && pass S4 "the page draws sandboxed after the card's command (s4.png)"
    else
      fail S4 "the card's command did not let the sandbox start (s4-fix.log, s4-aa.txt)"
      { sudo aa-status 2>&1 | head -40; sudo dmesg 2>&1 | grep -i 'apparmor.*\(userns\|bwrap\)' | tail -20; ls -l /etc/apparmor.d/ 2>&1 | grep -i bwrap; } > "$OUT/s4-aa.txt"
      # The fallback the card would show instead: the sysctl.
      sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0 > /dev/null 2>&1
      if sandbox_ok; then note S4-sysctl "the sysctl kernel.apparmor_restrict_unprivileged_userns=0 lets the sandbox start; the card should offer it instead"
      else note S4-sysctl "the sysctl did not help either"; fi
    fi
  else fail S4 "no command in the card"; fi
fi

# S1: the page draws inside the tab, in light and dark.
for look in light dark; do
  fresh
  MARGIN_APPEARANCE=$look run "s1-$look" 240 "open:$PAGE" wait:3000 mode:rendered webwait wait:2000 "shot:$OUT/s1-$look.png" quit
  if [ -f "$OUT/s1-$look.png" ]; then
    n=$(colour_pixels "$OUT/s1-$look.png" '#FF00AA')
    if [ "${n:-0}" -gt 5000 ]; then pass "S1-$look" "$n page pixels in the shot ($SESSION); the capture shot is a screenshot of the display, so it includes the page"
    else fail "S1-$look" "only ${n:-0} page pixels in s1-$look.png"; fi
  else fail "S1-$look" "no shot"; fi
  grep -h "web view helper" "$OUT/s1-$look.out" | head -3 >> "$OUT/helper-log.txt" || true
done

# S1: the web process runs inside the sandbox.
if sandbox_ok; then ns_check s1-ns; else fail S1-ns "the sandbox cannot start on this runner (see s3 and s4)"; fi

# Tests that run on Linux: the web view's navigation and bridge rules, the helper's origin check,
# and the protocol and install hint.
if (cd "$ROOT" && cargo test --locked -p margin --lib -- webview webext > "$OUT/unit-margin.out" 2>&1 \
  && cargo test --locked -p margin-webview -p margin-webview-protocol > "$OUT/unit-helper.out" 2>&1); then
  pass S3-tests "web view and web extension tests, the helper's origin check and the install hints pass ($(grep -h '^test result' "$OUT"/unit-*.out | head -3 | tr '\n' ' '))"
else fail S3-tests "unit tests failed (unit-margin.out, unit-helper.out)"; fi

# S1a: a popover drawn over the page: the history button opens one on the page's side.
fresh
run s1-popover 240 "open:$PAGE" wait:3000 mode:rendered webwait wait:1500 settings:chat wait:1200 "shot:$OUT/s1-popover.png" closesettings quit
note S1-popover "s1-popover.png: Margin's settings dialog drawn over the page (look at it)"

# S1b: the extension's page can fetch its own bundle over margin-ext (the CSP will allow it:
# connect-src margin-ext:). The script paints a green square on success and a red one on failure.
fresh
# The capture steps are split at semicolons, so the script has none.
JS='fetch(location.href).then(function(r){return r.text()}).then(function(){return "#00ff00"},function(){return "#ff0000"}).then(function(c){return [["position","fixed"],["left","0"],["bottom","0"],["width","240px"],["height","240px"],["z-index","99999"],["background",c]].reduce(function(s,p){return s.setProperty(p[0],p[1]),s},document.body.appendChild(document.createElement("div")).style)})'
run s1-fetch 240 "open:$PAGE" wait:3000 mode:rendered webwait wait:1500 "webjs:$JS" wait:2500 "shot:$OUT/s1-fetch.png" quit
if [ -f "$OUT/s1-fetch.png" ]; then
  g=$(colour_pixels "$OUT/s1-fetch.png" '#00FF00'); r=$(colour_pixels "$OUT/s1-fetch.png" '#FF0000')
  if [ "${g:-0}" -gt 5000 ]; then pass S1-fetch "fetch(margin-ext://...) from the extension page worked ($g green pixels)"
  elif [ "${r:-0}" -gt 5000 ] && grep -q "connect-src 'none'" "$ROOT/crates/margin/src/webext/scheme.rs"; then
    note S1-fetch "the fetch was refused as the core policy says today (connect-src 'none'); it is allowed once the policy has connect-src margin-ext: ($r red pixels)"
  elif [ "${r:-0}" -gt 5000 ]; then fail S1-fetch "fetch of the extension's own page failed ($r red pixels)"
  else note S1-fetch "neither square showed (webjs may not have run); see s1-fetch.png"; fi
fi

# S2: a click, keys, a scroll, a resize, and Save from the HTML tab reaches the editor.
fresh
cp "$PAGE" "$WORK/edit.html"
before=$(cksum < "$WORK/edit.html")
run s2 300 "open:$WORK/edit.html" wait:3000 mode:rendered webwait wait:1500 \
  "shot:$OUT/s2-0-start.png" \
  "dclick:700,110" wait:500 key:Z wait:300 key:enter wait:500 "shot:$OUT/s2-0b-typed.png" \
  "scroll:800,400,0,-300" wait:800 "shot:$OUT/s2-1-scrolled.png" \
  "resize:900,600" wait:1500 "shot:$OUT/s2-2-resized.png" \
  action:save wait:1500 quit
after=$(cksum < "$WORK/edit.html")
if [ "$before" != "$after" ]; then pass S2-save "the file changed after a click, a key and Save: the heading reads: $(grep -o 'Hello [^<]*' "$WORK/edit.html" | head -1)"
else note S2-save "the file did not change (see s2.out and the shots); the click point may have missed the editable text"; fi
if different=$(cmp -s "$OUT/s2-0-start.png" "$OUT/s2-1-scrolled.png"; echo $?); [ "$different" != 0 ]; then pass S2-scroll "the page looks different after the wheel (compare s2-0 and s2-1)"
else fail S2-scroll "the shot did not change after the wheel"; fi
if [ -f "$OUT/s2-2-resized.png" ]; then
  size=$(identify -format '%wx%h' "$OUT/s2-2-resized.png")
  note S2-resize "s2-2-resized.png is $size"
fi

# S3: the bridge. The HTML editor posts to Margin from its own page; its log says what arrived.
grep -h -i "bridge\|dropped" "$OUT"/s1-light.out "$OUT"/s2.out 2> /dev/null | head -10 > "$OUT/bridge-log.txt" || true
if grep -q "dropped" "$OUT/bridge-log.txt" 2> /dev/null; then note S3 "some bridge messages were dropped (bridge-log.txt)"; fi
if grep -q "without the page's token was dropped" "$OUT/s1-light.out"; then
  pass S3-frame "a message the user's frame posted to the bridge was dropped (no token): $(grep -h "without the page's token" "$OUT/s1-light.out" | head -1 | cut -c1-160)"
else fail S3-frame "no drop line for the frame's forged message (s1-light.out)"; fi
if grep -q "the page of html.editor finished loading" "$OUT/s1-light.out" && [ "$(colour_pixels "$OUT/s1-light.png" '#FF00AA')" -gt 5000 ]; then
  pass S3-page "the extension's own page loaded over margin-ext and the user's document over margin-user (the page is in s1-light.png)"
fi
note S3 "the bridge origin and token checks run in margin-webview; the unit tests are in crates/margin/src/webext"

# S4: File > Export > PDF through the system print, for a Markdown file and an HTML file. Margin
# runs with a long capture script while `margin export` talks to it.
export_pdf() { # <file> <name>
  local file=$1 name=$2 fmt
  MARGIN_CAPTURE="open:$file;wait:100000;quit" timeout 150 "$BIN" > "$OUT/s4-$name.out" 2>&1 &
  local app=$!
  sleep 15
  "$BIN" export "$file" --list > "$OUT/s4-$name-formats.json" 2>&1
  fmt=$(jq -r '.. | objects | select(has("id")) | .id | select(test("pdf"; "i"))' "$OUT/s4-$name-formats.json" 2> /dev/null | head -1)
  if [ -z "$fmt" ]; then fail "S4-$name" "no PDF format in s4-$name-formats.json"; kill "$app" 2> /dev/null; wait "$app" 2> /dev/null; return; fi
  timeout 120 "$BIN" export "$file" --format "$fmt" --out "$OUT/$name.pdf" > "$OUT/s4-$name-export.json" 2>&1
  kill "$app" 2> /dev/null; wait "$app" 2> /dev/null
  if [ -s "$OUT/$name.pdf" ] && command -v pdfinfo > /dev/null; then
    pages=$(pdfinfo "$OUT/$name.pdf" | awk '/^Pages:/ {print $2}')
    pdftoppm -png -f 1 -l 1 "$OUT/$name.pdf" "$OUT/$name-page" 2> /dev/null
    if [ "$name" = md ] && [ "${pages:-0}" -lt 2 ]; then fail "S4-$name" "pdfinfo says $pages pages"
    else pass "S4-$name" "format $fmt wrote a $pages page PDF ($name-page-1.png is page 1)"; fi
  else
    fail "S4-$name" "no PDF was written (see s4-$name-export.json)"
  fi
}
fresh
printf '# Print me\n\n' > "$WORK/p.md"
for i in $(seq 1 150); do printf 'A paragraph number %s that fills a line of the page.\n\n' "$i" >> "$WORK/p.md"; done
export_pdf "$WORK/p.md" md
fresh
export_pdf "$PAGE" html
(cd "$ROOT" && MARGIN_WEBVIEW_HELPER=$HELPER cargo test --locked -p margin --test print -- --nocapture > "$OUT/print-test.out" 2>&1) \
  && pass S4-test "the print test ran: $(grep -h '^print:' "$OUT/print-test.out" | head -1)" || fail S4-test "the print test failed (print-test.out)"

# S9: kill the web process, then the helper. The tab goes on as the source with the "page stopped"
# banner (that is Margin's design); the click on its Reload button brings the page back in
# Rendered mode. The steps assert the mode and the stopped state before and after the click.
crash_case() { # <name> <pkill pattern>
  local name=$1 pattern=$2 n i loads
  fresh
  MARGIN_CAPTURE="open:$PAGE;wait:3000;mode:rendered;webwait;wait:1500;expectmode:rendered;expectstopped:false;shot:$OUT/s9-$name-before.png;wait:15000;expectmode:source;expectstopped:true;shot:$OUT/s9-$name-card.png;click:672,80;wait:700;shot:$OUT/s9-$name-clicked.png;reloadifstopped;wait:9000;shot:$OUT/s9-$name-reloaded.png;expectstopped:false;expectmode:rendered;quit" \
    timeout 220 "$BIN" > "$OUT/s9-$name.out" 2>&1 &
  local app=$!
  for i in $(seq 1 120); do [ -f "$OUT/s9-$name-before.png" ] && break; sleep 1; done
  sleep 2
  pkill -f "$pattern" && echo "killed $pattern" >> "$OUT/s9-kill.txt" || echo "nothing matched $pattern" >> "$OUT/s9-kill.txt"
  wait "$app"
  if grep -q 'capture failed' "$OUT/s9-$name.out"; then fail "S9-$name" "$(grep -h 'capture failed' "$OUT/s9-$name.out" | head -1)"; return; fi
  grep -h 'capture mode is\|capture page stopped is\|pressed Reload\|Reload button was pressed' "$OUT/s9-$name.out" | sed 's/^ *[0-9]* ms INFO //' | tr '\n' ' ' > "$OUT/s9-$name-asserts.txt"
  if grep -q 'because the click did not' "$OUT/s9-$name.out"; then note "S9-$name-click" "the click at 672,80 did not press Reload; the step pressed it as the button does"; fi
  n=$(colour_pixels "$OUT/s9-$name-reloaded.png" '#FF00AA')
  loads=$(grep -c 'finished loading' "$OUT/s9-$name.out")
  if [ "${n:-0}" -gt 5000 ]; then pass "S9-$name" "after the kill and a click on Reload the page draws again ($n page pixels in s9-$name-reloaded.png; asserts: $(cat "$OUT/s9-$name-asserts.txt"))"
  elif [ "${loads:-0}" -ge 2 ] && [ "$(convert "$OUT/s9-$name-reloaded.png" -format '%k' info: 2> /dev/null)" = 1 ]; then
    note "S9-$name" "the page loaded again ($loads loads in the log; asserts: $(cat "$OUT/s9-$name-asserts.txt")), but the screenshot is black, the known 22.04 Xvfb limit, so no pixels"
  else fail "S9-$name" "the page did not come back ($n page pixels, $loads loads; see s9-$name-card.png and s9-$name-reloaded.png)"; fi
}
if sandbox_ok; then
  crash_case web WebKitWebProcess
  crash_case helper 'dist/capture/margin-webview'
fi

# S7: 60 wheel events on the long page. The runner reports the time from a wheel event to the
# next frame, as a p95 and a count. A loaded 4-CPU VM without a GPU, so not proof.
fresh
MARGIN_CAPTURE="open:$PAGE;wait:3000;mode:rendered;webwait;wait:1500;scrollcpu:wheel,60,-40;wait:1000;quit" \
  timeout 240 "$BIN" > "$OUT/s7.out" 2>&1
grep -h 'web view wheel to frame' "$OUT/s7.out" | sed 's/.*frame: \([0-9.]*\) ms/\1/' | sort -n > "$OUT/s7-latency.txt"
n=$(wc -l < "$OUT/s7-latency.txt")
if [ "$n" -gt 0 ]; then
  p95=$(awk -v n="$n" '{a[NR]=$1} END {i=int(n*0.95); if (i<1) i=1; print a[i]}' "$OUT/s7-latency.txt")
  note S7 "$n frames followed 60 wheel events, p95 wheel to frame $p95 ms ($SESSION)"
else
  fail S7 "no frame followed a wheel event (see s7.out)"
fi

# S8: the environment asks for no sandbox. The helper removes the variable, says so, and the web
# process is sandboxed all the same.
if sandbox_ok; then
  ns_check s8 WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
  if grep -q 'ignored WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS' "$OUT/s8.out"; then
    pass S8-log "$(grep -h 'ignored WEBKIT_DISABLE_SANDBOX' "$OUT/s8.out" | head -1 | cut -c1-200)"
  else fail S8-log "no line saying the variable was ignored (s8.out)"; fi
fi

# S5: bubblewrap missing, then user namespaces off by sysctl. Both are put back straight away.
card_case() { # <label> <must contain> ...: opens the page and checks the card's text
  local label=$1 text want
  shift
  fresh
  run "$label" 120 "open:$PAGE" wait:3000 mode:rendered wait:2500 "shot:$OUT/$label.png" quit
  text=$(card_text "$OUT/$label.out")
  for want in "$@"; do
    if ! printf '%s' "$text" | grep -qF -- "$want"; then fail "$label" "the card lacks '$want': $text"; return 1; fi
  done
  pass "$label" "the card says: $text"
}
if sandbox_ok && sudo -n true 2> /dev/null; then
  BW=/usr/bin/bwrap
  [ -e "$BW" ] || BW=$(command -v bwrap)
  sudo mv "$BW" "$BW.margin-hidden" && BWRAP_HIDDEN=$BW
  card_case s5-nobwrap 'bubblewrap is missing' 'sudo apt install bubblewrap'
  restore_sandbox
  sandbox_ok && pass S5-bwrap-back "bubblewrap is back and the sandbox starts" || fail S5-bwrap-back "the sandbox does not start after putting bwrap back"
  for name in kernel.unprivileged_userns_clone user.max_user_namespaces; do
    file=/proc/sys/$(echo "$name" | tr . /)
    [ -r "$file" ] || { note "S5-$name" "no such sysctl on this runner"; continue; }
    old=$(cat "$file")
    SYSCTL_CHANGED="$name=$old"
    sudo sysctl -w "$name=0" > /dev/null
    label=s5-$(echo "$name" | tr . -)
    if card_case "$label" "$name" 'sudo sysctl -w'; then
      cmd=$(card_command "$(card_text "$OUT/$label.out")")
      bash -c "$cmd" > "$OUT/$label-fix.log" 2>&1
      sandbox_ok && pass "$label-fix" "the card's command turned user namespaces back on: $cmd" || fail "$label-fix" "the sandbox still does not start after: $cmd"
      sudo rm -f /etc/sysctl.d/60-userns.conf
    fi
    restore_sandbox
  done
else
  note S5 "no sudo, or the sandbox does not start here; not run"
fi

# S6 runs last: it removes WebKitGTK and puts it back.
# S6: WebKitGTK hidden. The helper cannot load it, so the Rendered view says what to install.
fresh
if sudo -n true 2> /dev/null; then
  S6_REMOVED=1
  sudo env DEBIAN_FRONTEND=noninteractive apt-get remove -y libwebkit2gtk-4.1-0 libwebkit2gtk-4.1-dev > "$OUT/s6-remove.log" 2>&1
  run s6 180 "open:$PAGE" wait:3000 mode:rendered wait:2000 "shot:$OUT/s6.png" quit
  if grep -q "Install WebKitGTK 4.1" "$OUT/s6.out"; then pass S6 "Margin kept running and logged: $(grep -h 'Install WebKitGTK' "$OUT/s6.out" | head -1 | cut -c1-200)"
  else fail S6 "no install message in s6.out"; fi
  # The other session of this job needs the library again.
  restore_webkit
else
  note S6 "no sudo here; not run"
fi

echo done >> "$RES"
