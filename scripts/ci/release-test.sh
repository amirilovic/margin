#!/usr/bin/env bash
# Tests for the release workflow and scripts/release/*, with stubs and fake values only. It never
# touches a real secret, the network or Apple.
# Run from anywhere: scripts/ci/release-test.sh
#
#   S1-S4   gate.sh, create.sh and notes.sh against a scratch git repo and a stub `gh`.
#   S3      .github/workflows/release.yml against its rules, each shown to fail on a scratch copy.
#   S4      check-secrets.sh with fake secrets made here; no value may appear in its output. The
#           keychain part runs on macOS only; on Linux the test says it skipped it.
#   S5      notarize.sh with a stub `xcrun` that answers with recorded JSON.
#
# Environment: RELEASE_TEST_OPENSSL names the openssl to put first on PATH (default: the one found).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
REL=$ROOT/scripts/release
WORKFLOW=${RELEASE_WORKFLOW:-$ROOT/.github/workflows/release.yml}
CI_WORKFLOW_FILE=$ROOT/.github/workflows/ci.yml
TMP=$(mktemp -d)
trap 'rm -rf -- "${TMP:?}"' EXIT
OS=$(uname -s)

pass=0
fail=0
ok() { pass=$((pass + 1)); }
no() {
  fail=$((fail + 1))
  echo "FAIL: $*"
}
check() { # name expected actual
  if [ "$2" = "$3" ]; then ok; else
    no "$1"
    diff <(echo "$2") <(echo "$3") || true
  fi
}
contains() { # name haystack needle
  if [[ $2 == *"$3"* ]]; then ok; else no "$1: output does not contain \"$3\""$'\n'"$2"; fi
}
lacks() { # name haystack needle
  if [[ $2 != *"$3"* ]]; then ok; else no "$1: output contains \"$3\""; fi
}

# ---------------------------------------------------------------------------------------------
# Stubs. Each logs its arguments to $STUB_LOG.
STUBS=$TMP/stubs
mkdir -p "$STUBS"
STUB_LOG=$TMP/stub.log
export STUB_LOG
cat > "$STUBS/gh" <<'STUB'
#!/usr/bin/env bash
# gh api: answer with check-runs.<n>.json, n counting the calls (the last file repeats). The ci
# workflow runs endpoint is answered the same way from ci-runs.<n>.json (empty when absent).
# gh release create: log the arguments and keep a copy of the notes file.
echo "gh $*" >> "$STUB_LOG"
case "$1 $2" in
  "api repos"*)
    kind=check-runs
    case "$2" in */actions/workflows/ci.yml/runs?head_sha=*) kind=ci-runs ;; esac
    n=$(($(cat "$FAKE/$kind-count" 2>/dev/null || echo 0) + 1))
    echo "$n" > "$FAKE/$kind-count"
    f=$FAKE/$kind.$n.json
    [ -f "$f" ] || f=$(ls "$FAKE"/$kind.*.json 2>/dev/null | sort -V | tail -1)
    if [ -z "$f" ]; then echo '{"workflow_runs":[]}'; else cat "$f"; fi ;;
  "release create")
    while [ $# -gt 0 ]; do
      [ "$1" != --notes-file ] || cp "$2" "$FAKE/notes.md"
      shift
    done ;;
  *) echo "stub gh: unexpected $*" >&2; exit 9 ;;
esac
STUB
chmod +x "$STUBS/gh"

# ---------------------------------------------------------------------------------------------
# S1 and S2: the gate and the release step.
GATE_REPO_DIR=$TMP/repo
mkdir -p "$GATE_REPO_DIR/src"
(
  cd "$GATE_REPO_DIR"
  git init -q -b main .
  git config user.email t@example.com
  git config user.name t
  printf '[package]\nname = "margin"\nversion = "0.1.0"\nedition = "2021"\n' > Cargo.toml
  : > src/lib.rs
  git add -A
  git commit -q -m one
  git update-ref refs/remotes/origin/main HEAD
  git checkout -q -b side
  echo x > side.txt
  git add -A
  git commit -q -m side
)
MAIN_SHA=$(git -C "$GATE_REPO_DIR" rev-parse main)
SIDE_SHA=$(git -C "$GATE_REPO_DIR" rev-parse side)
FAKE=$TMP/fake
export FAKE

runs() { # status conclusion [id]  -> a check-runs reply with one run named ci
  jq -n --arg s "$1" --arg c "$2" --argjson id "${3:-1}" \
    '{total_count: 1, check_runs: [{id: $id, name: "ci", status: $s, conclusion: (if $c == "" then null else $c end)}]}'
}
# gate <tag> <sha>: prints the output and leaves the exit status in $TMP/gate.rc (it often runs in $(...)).
gate() {
  local rc=0
  PATH=$STUBS:$PATH GATE_REPO=$GATE_REPO_DIR GITHUB_REF_NAME=$1 GITHUB_SHA=$2 GITHUB_REPOSITORY=amirilovic/margin \
    GATE_POLL_SECONDS=1 GATE_TIMEOUT_SECONDS=3 "$REL/gate.sh" 2>&1 || rc=$?
  echo "$rc" > "$TMP/gate.rc"
}
gate_rc() { GATE_RC=$(< "$TMP/gate.rc"); }
fresh() { rm -rf "$FAKE"; mkdir -p "$FAKE"; : > "$STUB_LOG"; }

fresh
runs completed success > "$FAKE/check-runs.1.json"
out=$(gate v0.1.0 "$MAIN_SHA")
gate_rc
check "S1 gate passes for the right tag, main and a passed ci" 0 "$GATE_RC"
contains "S1 gate says ok" "$out" "gate: ok, version 0.1.0"

# The release step: the exact gh call, for every platform in scripts/release/platforms.
DIST=$TMP/dist
mkdir -p "$DIST"
mkfiles() { # folder version  -> both zips and their .sha256 files
  local p
  for p in macos-arm64 windows-x64; do
    printf 'zip' > "$1/Margin-$2-$p.zip"
    printf '%s  Margin-%s-%s.zip\n' "hash-$p" "$2" "$p" > "$1/Margin-$2-$p.zip.sha256"
  done
  printf 'appimage' > "$1/Margin-$2-linux-x64.AppImage"
  printf '%s  Margin-%s-linux-x64.AppImage\n' "hash-linux-x64" "$2" > "$1/Margin-$2-linux-x64.AppImage.sha256"
}
mkfiles "$DIST" 0.1.0
create() { # folder tag  -> the exit status in $TMP/create.rc, the stderr in $TMP/create.err
  local rc=0
  : > "$STUB_LOG"
  PATH=$STUBS:$PATH GITHUB_REF_NAME=$2 GITHUB_REPOSITORY=amirilovic/margin "$REL/create.sh" "$1" > /dev/null 2> "$TMP/create.err" || rc=$?
  echo "$rc" > "$TMP/create.rc"
}
create "$DIST" v0.1.0
call=$(grep '^gh release' "$STUB_LOG" | sed "s|$TMP|TMP|g; s|--notes-file [^ ]*|--notes-file NOTES|")
check "S1 the exact gh release create call" \
  "gh release create v0.1.0 --repo amirilovic/margin --draft --verify-tag --title Margin 0.1.0 --notes-file NOTES --generate-notes TMP/dist/Margin-0.1.0-macos-arm64.zip TMP/dist/Margin-0.1.0-macos-arm64.zip.sha256 TMP/dist/Margin-0.1.0-windows-x64.zip TMP/dist/Margin-0.1.0-windows-x64.zip.sha256 TMP/dist/Margin-0.1.0-linux-x64.AppImage TMP/dist/Margin-0.1.0-linux-x64.AppImage.sha256" "$call"
lacks "S1 the release is a draft and never published" "$call" "--draft=false"
# gh run download --pattern leaves one folder per artifact.
NESTED=$TMP/nested
mkdir -p "$NESTED/margin-release-macos-arm64" "$NESTED/margin-release-windows-x64" "$NESTED/margin-release-linux-x64"
mv "$TMP"/dist/Margin-0.1.0-macos-arm64.zip* "$NESTED/margin-release-macos-arm64/"
mv "$TMP"/dist/Margin-0.1.0-windows-x64.zip* "$NESTED/margin-release-windows-x64/"
mv "$TMP"/dist/Margin-0.1.0-linux-x64.AppImage* "$NESTED/margin-release-linux-x64/"
create "$NESTED" v0.1.0
check "S1 files one level down are found" 0 "$(cat "$TMP/create.rc")"
contains "S1 in the order of the list" "$(grep '^gh release' "$STUB_LOG")" "nested/margin-release-macos-arm64/Margin-0.1.0-macos-arm64.zip /"
rm -rf "$NESTED"
mkfiles "$DIST" 0.2.0-rc.1
create "$DIST" v0.2.0-rc.1
contains "S1 a pre-release version is marked as one" "$(cat "$STUB_LOG")" "--prerelease"
mkfiles "$DIST" 0.1.0

# S2: a missing file or a file found twice stops the release before any gh call.
create_fails() { # name folder needle
  create "$2" v0.1.0
  check "S2 $1 exits 1" 1 "$(cat "$TMP/create.rc")"
  check "S2 $1 prints one line" 1 "$(wc -l < "$TMP/create.err" | tr -d ' ')"
  contains "S2 $1 names the file" "$(cat "$TMP/create.err")" "$3"
  check "S2 $1 makes no gh call" "" "$(grep '^gh release' "$STUB_LOG" || true)"
}
M=$TMP/missing
for f in Margin-0.1.0-windows-x64.zip Margin-0.1.0-windows-x64.zip.sha256 Margin-0.1.0-macos-arm64.zip.sha256 Margin-0.1.0-linux-x64.AppImage Margin-0.1.0-linux-x64.AppImage.sha256; do
  rm -rf "$M"
  mkdir -p "$M"
  cp "$DIST"/* "$M/"
  rm "$M/$f"
  create_fails "a missing $f" "$M" "$f is missing"
done
rm -rf "$M"
mkdir -p "$M/again"
cp "$DIST"/* "$M/"
cp "$DIST/Margin-0.1.0-windows-x64.zip" "$M/again/"
create_fails "a Windows zip found twice" "$M" "Margin-0.1.0-windows-x64.zip is in"
rm -f "$M/again/Margin-0.1.0-windows-x64.zip"
cp "$DIST/Margin-0.1.0-linux-x64.AppImage" "$M/again/"
create_fails "an AppImage found twice" "$M" "Margin-0.1.0-linux-x64.AppImage is in"
rm -rf "$M"

# S3: the notes.
notes=$("$REL/notes.sh" 0.1.0 "$DIST")
contains "S3 the header names every platform" "$notes" "Margin 0.1.0 for macOS on Apple silicon, Windows 11 on x64 and Linux (x86_64, AppImage)."
contains "S3 a macOS section" "$notes" $'## macOS on Apple silicon\n\n1. Download `Margin-0.1.0-macos-arm64.zip` and unzip it.'
contains "S3 the macOS install text" "$notes" "Move \`Margin.app\` to Applications"
contains "S3 a Windows section" "$notes" "## Windows 11 on x64"
contains "S3 the Windows zip is named" "$notes" "Download \`Margin-0.1.0-windows-x64.zip\`"
contains "S3 the Windows folder" "$notes" "folder in your own user folder"
contains "S3 the Windows start" "$notes" 'Start `Margin\margin.exe`'
contains "S3 SmartScreen" "$notes" '"Windows protected your PC" because the app is not signed. Choose More info, then Run anyway.'
contains "S3 the macOS sha256" "$notes" "sha256  hash-macos-arm64  Margin-0.1.0-macos-arm64.zip"
contains "S3 the Windows sha256" "$notes" "sha256  hash-windows-x64  Margin-0.1.0-windows-x64.zip"
contains "S3 a Linux section" "$notes" "## Linux (x86_64, AppImage)"
contains "S3 the Linux file is named" "$notes" "Download \`Margin-0.1.0-linux-x64.AppImage\` and \`Margin-0.1.0-linux-x64.AppImage.sha256\`"
contains "S3 the Linux checksum command" "$notes" "sha256sum -c Margin-0.1.0-linux-x64.AppImage.sha256"
contains "S3 the Linux FUSE fallback" "$notes" "--appimage-extract-and-run"
contains "S3 the Linux WebKitGTK package" "$notes" "sudo apt install libwebkit2gtk-4.1-0"
contains "S3 the Linux sandbox needs bubblewrap" "$notes" "bubblewrap"
contains "S3 the Ubuntu AppArmor step" "$notes" "sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict"
contains "S3 the Linux sha256" "$notes" "sha256  hash-linux-x64  Margin-0.1.0-linux-x64.AppImage"
check "S3 one sha256 line per platform" 3 "$(grep -c '^sha256  ' <<< "$notes")"
lacks "S3 no placeholder is left" "$notes" "{file}"
contains "S3 the notes end where GitHub's notes start" "$notes" "## What changed"

# S4: another platform is one line and one install text.
SCRATCH=$TMP/plat
mkdir -p "$SCRATCH"
cp "$REL/platforms" "$SCRATCH/platforms"
printf 'linux-arm64\tMargin-{version}-linux-arm64.tar.gz\tLinux on Arm\n' >> "$SCRATCH/platforms"
printf 'Unpack `{file}`.\n' > "$SCRATCH/install-linux-arm64.md"
cp "$REL"/install-macos-arm64.md "$REL"/install-windows-x64.md "$REL"/install-linux-x64.md "$SCRATCH/"
printf 'tar' > "$DIST/Margin-0.1.0-linux-arm64.tar.gz"
printf 'hash-linux-arm64  Margin-0.1.0-linux-arm64.tar.gz\n' > "$DIST/Margin-0.1.0-linux-arm64.tar.gz.sha256"
RELEASE_PLATFORMS=$SCRATCH/platforms create "$DIST" v0.1.0
call=$(grep '^gh release' "$STUB_LOG" | sed "s|$TMP|TMP|g")
contains "S4 the third platform is attached" "$call" "TMP/dist/Margin-0.1.0-linux-x64.AppImage.sha256 TMP/dist/Margin-0.1.0-linux-arm64.tar.gz TMP/dist/Margin-0.1.0-linux-arm64.tar.gz.sha256"
notes=$(RELEASE_PLATFORMS=$SCRATCH/platforms "$REL/notes.sh" 0.1.0 "$DIST")
contains "S4 the header lists three labels" "$notes" "macOS on Apple silicon, Windows 11 on x64, Linux (x86_64, AppImage) and Linux on Arm."
contains "S4 its install text" "$notes" $'## Linux on Arm\n\nUnpack `Margin-0.1.0-linux-arm64.tar.gz`.'
contains "S4 its sha256" "$notes" "sha256  hash-linux-arm64  Margin-0.1.0-linux-arm64.tar.gz"
rm -f "$DIST"/Margin-0.1.0-linux-arm64*
# A comment line and a blank line in the list are skipped.
printf '# comment\n\n' | cat - "$REL/platforms" > "$SCRATCH/commented"
contains "S4 comments are skipped" "$(RELEASE_PLATFORMS=$SCRATCH/commented "$REL/notes.sh" 0.1.0 "$DIST")" "## Windows 11 on x64"

gate_fails() { # name tag sha reason-needle
  local out
  out=$(gate "$2" "$3")
gate_rc
  check "$1 exits non-zero" 1 "$GATE_RC"
  contains "$1 names the reason" "$out" "$4"
  check "$1 prints one reason line" 1 "$(grep -v 'waiting' <<< "$out" | grep -c .)"
  lacks "$1 makes no release call" "$(cat "$STUB_LOG")" "gh release"
}
fresh
runs completed success > "$FAKE/check-runs.1.json"
gate_fails "S2 a tag that differs from Cargo.toml" v0.2.0 "$MAIN_SHA" "does not match version 0.1.0"
gate_fails "S2 the tag vfoo" vfoo "$MAIN_SHA" "is not v<version>"
gate_fails "S2 a commit that is not on main" v0.1.0 "$SIDE_SHA" "is not on main"
fresh
runs completed failure > "$FAKE/check-runs.1.json"
gate_fails "S2 a failed ci run" v0.1.0 "$MAIN_SHA" "ended with failure"
fresh
runs completed cancelled > "$FAKE/check-runs.1.json"
gate_fails "S2 a cancelled ci run" v0.1.0 "$MAIN_SHA" "ended with cancelled"
fresh
echo '{"total_count":0,"check_runs":[]}' > "$FAKE/check-runs.1.json"
gate_fails "S2 a missing ci run" v0.1.0 "$MAIN_SHA" "has no ci check run"
fresh
runs in_progress "" > "$FAKE/check-runs.1.json"
gate_fails "S2 a ci run that never finishes" v0.1.0 "$MAIN_SHA" "still in_progress"
fresh
runs in_progress "" 5 > "$FAKE/check-runs.1.json"
runs completed success 5 > "$FAKE/check-runs.2.json"
out=$(gate v0.1.0 "$MAIN_SHA")
gate_rc
check "S2 a ci run in progress is waited for" 0 "$GATE_RC"
contains "S2 it says it waits" "$out" "waiting"
fresh
jq -n '{check_runs: [{id: 9, name: "ci", status: "completed", conclusion: "success"}, {id: 3, name: "ci", status: "completed", conclusion: "failure"}]}' > "$FAKE/check-runs.1.json"
gate v0.1.0 "$MAIN_SHA" > /dev/null
gate_rc
check "S2 the newest ci run counts, not the first" 0 "$GATE_RC"
fresh
runs completed success > "$FAKE/check-runs.1.json"
GATE_RC=0
out=$(PATH=$STUBS:$PATH GATE_MODE=branch GITHUB_REF=refs/heads/other GATE_REPO=$GATE_REPO_DIR GITHUB_SHA=$MAIN_SHA GITHUB_REPOSITORY=amirilovic/margin "$REL/gate.sh" 2>&1) || GATE_RC=$?
check "S2 a dispatch from another branch fails" 1 "$GATE_RC"
contains "S2 it names the ref" "$out" "refs/heads/other"
GATE_RC=0
out=$(PATH=$STUBS:$PATH GATE_MODE=branch GITHUB_REF=refs/heads/main GATE_REPO=$GATE_REPO_DIR GITHUB_SHA=$SIDE_SHA GITHUB_REPOSITORY=amirilovic/margin "$REL/gate.sh" 2>&1) || GATE_RC=$?
check "S2 a dispatch of a commit that is not on main fails" 1 "$GATE_RC"
contains "S2 it says not on main" "$out" "is not on main"

# A dry run from main does not look at ci: the stub fails on any gh call.
fresh
mkdir -p "$TMP/stubs-fail"
cat > "$TMP/stubs-fail/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
exit 9
STUB
chmod +x "$TMP/stubs-fail/gh"
GATE_RC=0
GH_OUT=$TMP/dry-output
: > "$GH_OUT"
out=$(PATH=$TMP/stubs-fail:$PATH GATE_MODE=branch GITHUB_REF=refs/heads/main GATE_REPO=$GATE_REPO_DIR GITHUB_SHA=$MAIN_SHA GITHUB_REPOSITORY=amirilovic/margin GITHUB_OUTPUT=$GH_OUT "$REL/gate.sh" 2>&1) || GATE_RC=$?
check "S1 a dry run from main passes without ci" 0 "$GATE_RC"
contains "S1 it says ci is not checked" "$out" "gate: ok, version 0.1.0, dry run from main at $MAIN_SHA; ci is not checked for a dry run"
check "S1 it writes the version" "version=0.1.0" "$(cat "$GH_OUT")"
check "S1 it makes no gh call" "" "$(cat "$STUB_LOG")"

# S3: a tag on a commit whose ci workflow run is still going waits for its check run.
ci_run() { jq -n --arg s "$1" --argjson id "${2:-1}" '{workflow_runs: [{id: $id, status: $s}]}'; }
for st in queued waiting pending in_progress; do
  fresh
  echo '{"total_count":0,"check_runs":[]}' > "$FAKE/check-runs.1.json"
  ci_run "$st" > "$FAKE/ci-runs.1.json"
  runs completed success > "$FAKE/check-runs.2.json"
  out=$(gate v0.1.0 "$MAIN_SHA")
  gate_rc
  check "S3 a $st ci workflow run is waited for" 0 "$GATE_RC"
  contains "S3 $st says it waits" "$out" "gate: ci is $st on $MAIN_SHA, waiting 1s"
done
fresh
echo '{"total_count":0,"check_runs":[]}' > "$FAKE/check-runs.1.json"
ci_run in_progress > "$FAKE/ci-runs.1.json"
gate_fails "S3 a ci workflow run that never makes a check run" v0.1.0 "$MAIN_SHA" "still in_progress"
fresh
echo '{"total_count":0,"check_runs":[]}' > "$FAKE/check-runs.1.json"
gate_fails "S3 no ci workflow run" v0.1.0 "$MAIN_SHA" "has no ci check run; tag a commit whose ci ran"
fresh
echo '{"total_count":0,"check_runs":[]}' > "$FAKE/check-runs.1.json"
ci_run completed > "$FAKE/ci-runs.1.json"
gate_fails "S3 a completed ci workflow run without a check run" v0.1.0 "$MAIN_SHA" "has no ci check run; tag a commit whose ci ran"

# ---------------------------------------------------------------------------------------------
# S3: release.yml.
SECRETS="DEVELOPER_ID_P12_PASSWORD DEVELOPER_ID_P12 NOTARY_KEY_ID NOTARY_ISSUER_ID NOTARY_KEY_P8"

# lint <workflow> [ci workflow]: one line per broken rule; status 1 when there is any.
lint() {
  local file=$1 ci=${2:-$CI_WORKFLOW_FILE} bad=0 line
  complain() { echo "  $*"; bad=1; }
  # Triggers.
  if awk '/^on:/ { t = 1; next } /^[A-Za-z]/ { t = 0 } t && /^  pull_request(_target)?:/ { found = 1 } END { exit !found }' "$file"; then
    complain "has a pull_request or pull_request_target trigger"
  fi
  grep -q '^  push:' "$file" || complain "has no push trigger"
  # Top-level permissions.
  local top
  top=$(awk '/^permissions:/ { p = 1; next } /^[A-Za-z]/ { p = 0 } p && /^  [a-z-]+:/ { gsub(/^ +/, ""); print }' "$file")
  [ "$top" = "contents: read" ] || complain "top-level permissions are not exactly contents: read"
  # Per job facts: name, runs-on, if, permissions with write, needs.
  local facts
  facts=$(awk '
    /^[A-Za-z]/ { in_jobs = ($0 ~ /^jobs:/); next }
    !in_jobs { next }
    /^  [A-Za-z0-9_-]+:[ \t]*$/ { job = $1; sub(/:$/, "", job); perm = 0; print "job\t" job; next }
    /^    runs-on:/ { v = $0; sub(/^    runs-on:[ \t]*/, "", v); print "runs-on\t" job "\t" v; next }
    /^    if:/ { v = $0; sub(/^    if:[ \t]*/, "", v); print "if\t" job "\t" v; next }
    /^    needs:/ { v = $0; sub(/^    needs:[ \t]*/, "", v); print "needs\t" job "\t" v; next }
    /^    permissions:/ { perm = 1; next }
    /^    [a-z-]+:/ { perm = 0 }
    perm && /^      [a-z-]+: write/ { k = $1; sub(/:$/, "", k); print "write\t" job "\t" k }
  ' "$file")
  # The gate has exactly contents: read, checks: read and actions: read.
  local gateperm
  gateperm=$(awk '/^  gate:/ { g = 1; next } /^  [a-z-]+:/ { g = 0 } g && /^    permissions:/ { p = 1; next } g && /^    [a-z-]+:/ { p = 0 } g && p && /^      [a-z-]+:/ { gsub(/^ +/, ""); printf "%s;", $0 }' "$file")
  [ "$gateperm" = "contents: read;checks: read;actions: read;" ] || complain "gate: permissions are not exactly contents: read, checks: read, actions: read"
  local kind job a jobs=""
  while IFS=$'\t' read -r kind job a; do
    case $kind in
      job) jobs="$jobs $job" ;;
      runs-on)
        case $a in
          macos-[0-9]*) [[ $a =~ ^macos-[0-9]+$ ]] || complain "$job: $a is not macos-<number>" ;;
          ubuntu-*) [[ $a =~ ^ubuntu-[0-9]+\.[0-9]+$ ]] || complain "$job: $a is not ubuntu-<number>.<number>" ;;
          windows-*) [[ $a =~ ^windows-[0-9]+$ ]] || complain "$job: $a is not windows-<number>" ;;
          *) complain "$job: runs-on \"$a\" is neither macos-<number> nor ubuntu-<number>.<number>" ;;
        esac ;;
      if)
        [[ $a == *"github.ref == 'refs/heads/main'"* && $a == *workflow_dispatch* ]] ||
          complain "$job: its if: does not refuse a workflow_dispatch from a ref other than refs/heads/main"
        [ "$job" != release ] || [[ $a == *"github.event_name == 'push'"* ]] || complain "release: its if: does not require a tag push" ;;
      needs)
        if [ "$job" = release ]; then
          [[ $a == *gate* && $a == *build* && $a == *windows* && $a == *linux* ]] || complain "release: needs does not list gate, build, windows and linux"
        fi
        if [ "$job" = windows ]; then
          [[ $a == *gate* && $a == *build* ]] || complain "windows: needs does not list gate and build"
        fi
        if [ "$job" = linux ]; then
          [[ $a == *gate* ]] || complain "linux: needs does not list gate"
        fi ;;
      write)
        [ "$job" = release ] && [ "$a" = contents ] || complain "$job: has $a: write; only release has contents: write" ;;
    esac
  done <<< "$facts"
  for job in gate check-secrets update-key build windows linux release; do
    [[ " $jobs " == *" $job "* ]] || complain "there is no $job job"
  done
  awk '/^  release:/ { r = 1; next } /^  [a-z]/ { r = 0 } r && /^      contents: write/ { f = 1 } END { exit !f }' "$file" ||
    complain "release does not have contents: write"
  grep -qi 'self-hosted' "$file" && complain "mentions self-hosted"
  # The Windows job: windows-2025, no environment, no secret, no write permission, not for the
  # check-secrets mode, uploads the Windows artifact. The Mac build uploads the two it shares.
  local wjob
  wjob=$(awk '/^  windows:/ { w = 1; print; next } /^  [A-Za-z0-9_-]+:[ \t]*$/ { w = 0 } w' "$file")
  [ -n "$wjob" ] && {
    grep -q '^    runs-on: windows-2025$' <<< "$wjob" || complain "windows: does not run on windows-2025"
    ! grep -q '^    environment:' <<< "$wjob" || complain "windows: has an environment"
    ! grep -Eq 'secrets\.|secrets\[' <<< "$wjob" || complain "windows: reads a secret"
    ! grep -Eq '^      [a-z-]+: write' <<< "$wjob" || complain "windows: has a write permission"
    grep -q 'name: margin-release-windows-x64$' <<< "$wjob" || complain "windows: does not upload margin-release-windows-x64"
    grep -q "^    if: .*github.event_name != 'workflow_dispatch' || github.ref == 'refs/heads/main'" <<< "$wjob" || complain "windows: its if: does not run for a tag and the dry-run dispatch"
    ! grep -q "check-secrets" <<< "$wjob" || complain "windows: runs for check-secrets"
  }
  # The Linux job: ubuntu-22.04 (glibc 2.35), no environment, no secret, no write permission, not
  # for the check-secrets mode, builds with package-linux.sh, checks the binaries and uploads the
  # Linux artifact. It does not set MARGIN_RELEASE_BUILD: the Linux build makes no update request.
  local ljob
  ljob=$(awk '/^  linux:/ { w = 1; print; next } /^  [A-Za-z0-9_-]+:[ \t]*$/ { w = 0 } w' "$file")
  [ -n "$ljob" ] && {
    grep -q '^    runs-on: ubuntu-22.04$' <<< "$ljob" || complain "linux: does not run on ubuntu-22.04"
    ! grep -q '^    environment:' <<< "$ljob" || complain "linux: has an environment"
    ! grep -Eq 'secrets\.|secrets\[' <<< "$ljob" || complain "linux: reads a secret"
    ! grep -Eq '^      [a-z-]+: write' <<< "$ljob" || complain "linux: has a write permission"
    grep -q 'run: scripts/package-linux.sh$' <<< "$ljob" || complain "linux: does not run scripts/package-linux.sh"
    grep -q 'scripts/ci/linux-binary-check.sh' <<< "$ljob" || complain "linux: does not run scripts/ci/linux-binary-check.sh"
    grep -q 'name: margin-release-linux-x64$' <<< "$ljob" || complain "linux: does not upload margin-release-linux-x64"
    grep -q 'Margin-\*-linux-x64.AppImage.sha256' <<< "$ljob" || complain "linux: does not upload the AppImage .sha256"
    grep -q "^    if: .*github.event_name != 'workflow_dispatch' || github.ref == 'refs/heads/main'" <<< "$ljob" || complain "linux: its if: does not run for a tag and the dry-run dispatch"
    ! grep -q "check-secrets" <<< "$ljob" || complain "linux: runs for check-secrets"
    ! grep -q 'MARGIN_RELEASE_BUILD' <<< "$ljob" || complain "linux: sets MARGIN_RELEASE_BUILD, which turns the update check on"
  }
  local bjob
  bjob=$(awk '/^  build:/ { w = 1; print; next } /^  [A-Za-z0-9_-]+:[ \t]*$/ { w = 0 } w' "$file")
  grep -q 'name: margin-release-macos-arm64$' <<< "$bjob" || complain "build: does not upload margin-release-macos-arm64"
  grep -q 'name: margin-bundled-catalog$' <<< "$bjob" || complain "build: does not upload margin-bundled-catalog"
  # The update manifest: the key check job, the jobs that wait for it, the signing in release.
  local ujob rjob
  ujob=$(awk '/^  update-key:/ { w = 1; print; next } /^  [A-Za-z0-9_-]+:[ \t]*$/ { w = 0 } w' "$file")
  rjob=$(awk '/^  release:/ { w = 1; print; next } /^  [A-Za-z0-9_-]+:[ \t]*$/ { w = 0 } w' "$file")
  if [ -z "$ujob" ]; then complain "there is no update-key job"; else
    grep -q '^    runs-on: ubuntu-' <<< "$ujob" || complain "update-key: does not run on Linux"
    grep -q '^    environment: release$' <<< "$ujob" || complain "update-key: is not in the release environment"
    grep -q 'scripts/release/sign.sh check' <<< "$ujob" || complain "update-key: does not run sign.sh check"
    ! grep -q 'inputs.mode' <<< "$ujob" || complain "update-key: its if: skips a dispatch mode; it must run for both"
    ! grep -Eq '^      [a-z-]+: write' <<< "$ujob" || complain "update-key: has a write permission"
  fi
  local needer
  for needer in build windows linux; do
    awk -v job="$needer" '$0 == "  " job ":" { w = 1; next } /^  [A-Za-z0-9_-]+:[ \t]*$/ { w = 0 } w && /^    needs:.*update-key/ { f = 1 } END { exit !f }' "$file" ||
      complain "$needer: needs does not list update-key"
  done
  grep -q '^    environment: release$' <<< "$rjob" || complain "release: is not in the release environment"
  grep -q '^    needs:.*gate' <<< "$rjob" || complain "release: needs does not list gate"
  grep -q "^          MARGIN_RELEASE_BUILD: '1'$" <<< "$bjob" || complain "build: the Mac build does not set MARGIN_RELEASE_BUILD to '1'"
  grep -q "^          MARGIN_RELEASE_BUILD: '1'$" <<< "$wjob" || complain "windows: the product build does not set MARGIN_RELEASE_BUILD to '1'"
  # In release the manifest is signed after create.sh and uploaded as the last step.
  local create_line upload_line laststep
  create_line=$(grep -n 'scripts/release/create.sh' <<< "$rjob" | head -1 | cut -d: -f1)
  upload_line=$(grep -n 'gh release upload "$TAG" margin-update.json --repo "$REPO"' <<< "$rjob" | head -1 | cut -d: -f1)
  [ -n "$create_line" ] || complain "release: does not run create.sh"
  [ -n "$upload_line" ] || complain 'release: does not run gh release upload "$TAG" margin-update.json --repo "$REPO"'
  if [ -n "$create_line" ] && [ -n "$upload_line" ] && [ "$upload_line" -le "$create_line" ]; then complain "release: uploads the manifest before create.sh"; fi
  grep -q 'scripts/release/manifest.sh' <<< "$rjob" || complain "release: does not run manifest.sh"
  grep -q 'scripts/release/sign.sh sign' <<< "$rjob" || complain "release: does not run sign.sh sign"
  laststep=$(tail -n +"$(grep -n '^      - ' <<< "$rjob" | tail -1 | cut -d: -f1)" <<< "$rjob")
  grep -q 'gh release upload' <<< "$laststep" ||
    complain "release: the manifest upload is not the last step"
  ! grep -q 'update-test-key' "$file" || complain "mentions update-test-key; no job may build with it"
  # UPDATE_SIGNING_KEY: only in the step env of update-key and release, never in ci.yml.
  local misplaced_key
  misplaced_key=$(awk '
    /^  [A-Za-z0-9_-]+:[ \t]*$/ { job = $1; sub(/:$/, "", job); inenv = 0; next }
    /^[^ ]/ { job = "" }
    /^ *env:[ \t]*$/ { match($0, /^ */); inenv = (RLENGTH == 8); next }
    /^ *[A-Za-z-]+:/ && !/^          / { if (!/^ *env:/) inenv = 0 }
    /(^|[^A-Za-z0-9_])UPDATE_SIGNING_KEY([^A-Za-z0-9_]|$)/ {
      match($0, /^ */)
      if (!(job == "update-key" || job == "release") || inenv != 1 || RLENGTH != 10) print NR
    }' "$file")
  [ -z "$misplaced_key" ] || complain "UPDATE_SIGNING_KEY appears outside the step-level env of update-key and release (line $(head -1 <<< "$misplaced_key"))"
  if grep -Eq "(^|[^A-Za-z0-9_])UPDATE_SIGNING_KEY([^A-Za-z0-9_]|$)" "$ci"; then complain "ci.yml names UPDATE_SIGNING_KEY"; fi
  awk '/^  release:/ { r = 1; next } /^  [a-z]/ { r = 0 } r' "$file" | grep -q "margin-release-\*" || complain "release: does not download margin-release-*"
  # The five secret names: only on step-level env lines (10 spaces) of a macOS job.
  local name misplaced
  for name in $SECRETS; do
    misplaced=$(awk -v name="$name" '
      /^  [A-Za-z0-9_-]+:[ \t]*$/ { job = $1; sub(/:$/, "", job); inenv = 0; next }
      /^    runs-on:/ { os[job] = $2 }
      /^[^ ]/ { job = "" }
      /^ *env:[ \t]*$/ { match($0, /^ */); inenv = (RLENGTH == 8); next }
      /^ *[A-Za-z-]+:/ && !/^          / { if (!/^ *env:/) inenv = 0 }
      {
        line = $0
        if (match(line, "(^|[^A-Za-z0-9_])" name "([^A-Za-z0-9_]|$)")) {
          match($0, /^ */)
          lines[++n] = job SUBSEP inenv SUBSEP RLENGTH SUBSEP NR
        }
      }
      END {
        for (i = 1; i <= n; i++) {
          split(lines[i], f, SUBSEP)
          if (f[1] == "" || f[2] != 1 || f[3] != 10 || os[f[1]] !~ /^macos-/) print f[4]
        }
      }' "$file")
    [ -z "$misplaced" ] || complain "$name appears outside the step-level env of a macOS job (line $(head -1 <<< "$misplaced"))"
    # ci.yml publishes extensions signed with the certificate. It may name the two certificate secrets
    # (workflow-test.sh limits them to one job and to the env: of a step), never the notary secrets.
    case $name in
      DEVELOPER_ID_P12 | DEVELOPER_ID_P12_PASSWORD) ;;
      *) if grep -Eq "(^|[^A-Za-z0-9_])$name([^A-Za-z0-9_]|$)" "$ci"; then complain "ci.yml names $name"; fi ;;
    esac
  done
  # Pinned actions.
  while IFS= read -r line; do
    [[ $line =~ uses:\ [A-Za-z0-9._/-]+@[0-9a-f]{40}\ \#\ v[0-9]+\.[0-9]+\.[0-9]+$ ]] || complain "\"$line\" is not pinned to a 40-character SHA with a # vX.Y.Z comment"
  done < <(grep -E '^[ -]*(- )?uses:' "$file" | sed 's/^[ -]*//; s/^- //')
  return $bad
}

lint_fails() { # name copy needle
  local res rc=0
  res=$(lint "$2") || rc=$?
  check "$1 fails" 1 "$rc"
  contains "$1" "$res" "$3"
}

if res=$(lint "$WORKFLOW"); then ok; else no "$WORKFLOW breaks these rules:"$'\n'"$res"; fi

if [ -z "${RELEASE_WORKFLOW:-}" ]; then
  # copy <name> <old text> <new text>: a copy of the workflow with the first <old text> replaced.
  copy() {
    local out=$TMP/wf.$1.yml
    python3 -I -c 'import sys; src, old, new, out = sys.argv[1:]; text = open(src).read(); assert old in text, old; open(out, "w").write(text.replace(old, new, 1))' \
      "$WORKFLOW" "$2" "$3" "$out" || {
      echo "release-test: mutation $1 matched nothing" >&2
      exit 2
    }
    echo "$out"
  }
  CHECKOUT=actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
  lint_fails "S3 a pull_request trigger" "$(copy pr $'  push:\n' $'  pull_request:\n  push:\n')" "pull_request"
  lint_fails "S3 a pull_request_target trigger" "$(copy prt $'  push:\n' $'  pull_request_target:\n  push:\n')" "pull_request"
  lint_fails "S3 top-level contents: write" "$(copy topw $'permissions:\n  contents: read\n' $'permissions:\n  contents: write\n')" "top-level permissions"
  lint_fails "S3 an extra top-level permission" "$(copy topx $'permissions:\n  contents: read\n' $'permissions:\n  contents: read\n  actions: read\n')" "top-level permissions"
  lint_fails "S3 contents: write on the gate" "$(copy gatew $'      checks: read\n' $'      contents: write\n')" "gate: has contents: write"
  lint_fails "S4 the gate without actions: read" "$(copy gatenoa $'      actions: read\n    outputs:' $'    outputs:')" "gate: permissions are not exactly"
  lint_fails "S3 a dispatch job without the main condition" "$(copy nomain " && github.ref == 'refs/heads/main' && inputs.mode == 'check-secrets'" " && inputs.mode == 'check-secrets'")" "does not refuse a workflow_dispatch"
  lint_fails "S3 release that does not need the build" "$(copy needs 'needs: [gate, build, windows, linux]' 'needs: [gate, windows, linux]')" "release: needs"
  lint_fails "S3 release for any event" "$(copy relif "github.event_name == 'push' && (" "github.event_name != 'x' && (")" "does not require a tag push"
  lint_fails "S3 a secret at job level" "$(copy jobenv $'    environment: release\n    timeout-minutes' $'    environment: release\n    env:\n      NOTARY_KEY_ID: ${{ secrets.NOTARY_KEY_ID }}\n    timeout-minutes')" "NOTARY_KEY_ID appears outside"
  lint_fails "S3 a secret in a run line" "$(copy runline '        run: scripts/release/notarize.sh dist/Margin.app' '        run: echo ${{ secrets.NOTARY_KEY_P8 }}')" "NOTARY_KEY_P8 appears outside"
  lint_fails "S3 a secret in a Linux job" "$(copy linux $'          GATE_MODE:' $'          DEVELOPER_ID_P12: ${{ secrets.DEVELOPER_ID_P12 }}\n          GATE_MODE:')" "DEVELOPER_ID_P12 appears outside"
  lint_fails "S3 the P12 password at top level" "$(copy topenv $'  TEAM_ID: XL5W32NQ9P\n' $'  TEAM_ID: XL5W32NQ9P\n  DEVELOPER_ID_P12_PASSWORD: ${{ secrets.DEVELOPER_ID_P12_PASSWORD }}\n')" "DEVELOPER_ID_P12_PASSWORD appears outside"
  lint_fails "S3 a tag instead of a SHA" "$(copy tag "$CHECKOUT # v7.0.1" actions/checkout@v4)" "is not pinned"
  lint_fails "S3 a SHA without the version comment" "$(copy nocomment "$CHECKOUT # v7.0.1" "$CHECKOUT")" "is not pinned"
  lint_fails "S3 a Mac job on macos-latest" "$(copy latest 'runs-on: macos-26' 'runs-on: macos-latest')" "runs-on"
  lint_fails "S3 a Mac job on a large label" "$(copy xl 'runs-on: macos-26' 'runs-on: macos-26-xlarge')" "macos-<number>"
  lint_fails "S3 a Linux job on ubuntu-latest" "$(copy ul 'runs-on: ubuntu-24.04' 'runs-on: ubuntu-latest')" "ubuntu-<number>"
  lint_fails "S3 a self-hosted runner" "$(copy sh 'runs-on: macos-26' 'runs-on: [self-hosted, macOS]')" "self-hosted"
  lint_fails "S5 release that does not need windows" "$(copy needsw 'needs: [gate, build, windows, linux]' 'needs: [gate, build, linux]')" "release: needs"
  lint_fails "S5 windows on another runner" "$(copy winos 'runs-on: windows-2025' 'runs-on: windows-latest')" "windows"
  lint_fails "S5 windows with an environment" "$(copy winenv $'    runs-on: windows-2025\n' $'    runs-on: windows-2025\n    environment: release\n')" "windows: has an environment"
  lint_fails "S5 windows reading a secret" "$(copy winsec $'      - name: Build margin.exe\n' $'      - name: Build margin.exe\n        env:\n          X: ${{ secrets.NOTARY_KEY_ID }}\n')" "windows: reads a secret"
  lint_fails "S5 windows with a write permission" "$(copy winw $'    permissions:\n      contents: read\n      actions: read\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n      - uses: Swatinem' $'    permissions:\n      contents: write\n      actions: read\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n      - uses: Swatinem')" "windows: has contents: write"
  lint_fails "S5 windows for the check-secrets mode" "$(copy winif $'    needs: [gate, update-key, build]\n    if: ${{ github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\' }}\n    runs-on: windows' $'    needs: [gate, update-key, build]\n    if: ${{ github.event_name == \'workflow_dispatch\' }}\n    runs-on: windows')" "windows"
  lint_fails "S6 release that does not need linux" "$(copy needsl 'needs: [gate, build, windows, linux]' 'needs: [gate, build, windows]')" "release: needs"
  lint_fails "S3 linux on another runner" "$(copy linos 'runs-on: ubuntu-22.04' 'runs-on: ubuntu-24.04')" "linux: does not run on ubuntu-22.04"
  lint_fails "S3 linux with an environment" "$(copy linenv $'    runs-on: ubuntu-22.04\n' $'    runs-on: ubuntu-22.04\n    environment: release\n')" "linux: has an environment"
  lint_fails "S3 linux reading a secret" "$(copy linsec $'      - name: Build the AppImage\n' $'      - name: Build the AppImage\n        env:\n          X: ${{ secrets.NOTARY_KEY_ID }}\n')" "linux: reads a secret"
  lint_fails "S3 linux with a write permission" "$(copy linw $'      contents: read\n      actions: read\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n      - name: Install the build packages' $'      contents: write\n      actions: read\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n      - name: Install the build packages')" "linux: has contents: write"
  lint_fails "S3 linux without package-linux.sh" "$(copy linpkg 'run: scripts/package-linux.sh' 'run: true')" "linux: does not run scripts/package-linux.sh"
  lint_fails "S3 linux without the binary check" "$(copy linchk 'scripts/ci/linux-binary-check.sh' 'true')" "linux: does not run scripts/ci/linux-binary-check.sh"
  lint_fails "S3 linux without its artifact" "$(copy linart 'name: margin-release-linux-x64' 'name: margin-release-lin')" "margin-release-linux-x64"
  lint_fails "S3 linux that does not upload the .sha256" "$(copy linsum $'            dist/Margin-*-linux-x64.AppImage.sha256\n' '')" "linux: does not upload the AppImage .sha256"
  lint_fails "S3 linux for the check-secrets mode" "$(copy linif $'    needs: [gate, update-key]\n    if: ${{ github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\' }}\n    runs-on: ubuntu-22.04' $'    needs: [gate, update-key]\n    if: ${{ github.event_name == \'workflow_dispatch\' }}\n    runs-on: ubuntu-22.04')" "linux"
  lint_fails "S3 linux that does not need update-key" "$(copy lneeds $'needs: [gate, update-key]\n    if: ${{ github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\' }}\n    runs-on: ubuntu-22.04' $'needs: [gate]\n    if: ${{ github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\' }}\n    runs-on: ubuntu-22.04')" "linux: needs does not list update-key"
  lint_fails "S3 linux with the update check on" "$(copy linrb $'      - name: Build the AppImage\n        run:' $'      - name: Build the AppImage\n        env:\n          MARGIN_RELEASE_BUILD: \'1\'\n        run:')" "linux: sets MARGIN_RELEASE_BUILD"
  lint_fails "S5 windows without its artifact" "$(copy winart 'name: margin-release-windows-x64' 'name: margin-release-win')" "margin-release-windows-x64"
  lint_fails "S5 the Mac build without its artifact" "$(copy macart 'name: margin-release-macos-arm64' 'name: margin-release')" "margin-release-macos-arm64"
  lint_fails "S5 the Mac build without the catalog" "$(copy catart 'name: margin-bundled-catalog' 'name: margin-catalog')" "margin-bundled-catalog"
  lint_fails "S5 release downloading one artifact" "$(copy reldl "--pattern 'margin-release-*'" '--name margin-release-macos-arm64')" "margin-release-*"
  { cat "$CI_WORKFLOW_FILE"; echo "# NOTARY_KEY_P8 is not named here"; } > "$TMP/ci-named.yml"
  rc=0
  res=$(lint "$WORKFLOW" "$TMP/ci-named.yml") || rc=$?
  check "S3 ci.yml naming a secret fails" 1 "$rc"
  contains "S3 ci.yml naming a secret" "$res" "ci.yml names NOTARY_KEY_P8"
  lint_fails "S4 update-key missing" "$(copy nouk '  update-key:' '  update-keyx:')" "update-key"
  lint_fails "S4 update-key without the release environment" "$(copy ukenv $'  update-key:\n    if: ${{ github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\' }}\n    runs-on: ubuntu-24.04\n    environment: release\n' $'  update-key:\n    if: ${{ github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\' }}\n    runs-on: ubuntu-24.04\n')" "update-key: is not in the release environment"
  lint_fails "S4 update-key that skips a dispatch mode" "$(copy ukmode $'  update-key:\n    if: ${{ github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\' }}' $'  update-key:\n    if: ${{ (github.event_name != \'workflow_dispatch\' || github.ref == \'refs/heads/main\') && inputs.mode == \'dry-run\' }}')" "update-key: its if: skips a dispatch mode"
  lint_fails "S4 update-key that does not check" "$(copy ukrun 'scripts/release/sign.sh check' 'echo')" "update-key: does not run sign.sh check"
  lint_fails "S4 build that does not need update-key" "$(copy bneeds 'needs: [gate, update-key]' 'needs: [gate]')" "build: needs does not list update-key"
  lint_fails "S4 windows that does not need update-key" "$(copy wneeds 'needs: [gate, update-key, build]' 'needs: [gate, build]')" "windows: needs does not list update-key"
  lint_fails "S4 release without the environment" "$(copy relenv $'    environment: release\n    permissions:\n      contents: write' $'    permissions:\n      contents: write')" "release: is not in the release environment"
  lint_fails "S5 release that does not need the gate" "$(copy relgate 'needs: [gate, build, windows, linux]' 'needs: [build, windows, linux]')" "release: needs"
  lint_fails "S4 the Mac build without MARGIN_RELEASE_BUILD" "$(copy macrb $'          SIGN_KEYCHAIN: ${{ steps.keychain.outputs.keychain }}\n          MARGIN_RELEASE_BUILD: \'1\'\n' $'          SIGN_KEYCHAIN: ${{ steps.keychain.outputs.keychain }}\n')" "build: the Mac build does not set MARGIN_RELEASE_BUILD"
  lint_fails "S4 the Windows build without MARGIN_RELEASE_BUILD" "$(copy winrb $'        env:\n          MARGIN_RELEASE_BUILD: \'1\'\n        run: scripts/ci/windows-core.sh product' $'        run: scripts/ci/windows-core.sh product')" "windows: the product build does not set MARGIN_RELEASE_BUILD"
  lint_fails "S4 a build with update-test-key" "$(copy testkey 'scripts/package-extensions.sh code html markdown media' 'cargo build -p margin --features update-test-key')" "update-test-key"
  lint_fails "S4 the manifest uploaded before create.sh" "$(copy upfirst $'      - name: Create the draft release\n' $'      - name: Early\n        run: gh release upload "$TAG" margin-update.json --repo "$REPO"\n      - name: Create the draft release\n')" "release: uploads the manifest before create.sh"
  lint_fails "S4 a step after the upload" "$(copy after $'          gh release upload "$TAG" margin-update.json --repo "$REPO"\n' $'          gh release upload "$TAG" margin-update.json --repo "$REPO"\n      - name: Later\n        run: echo later\n')" "release: the manifest upload is not the last step"
  lint_fails "S4 the release job without the manifest upload" "$(copy noup 'gh release upload "$TAG" margin-update.json --repo "$REPO"' 'echo upload')" "release: does not run gh release upload"
  lint_fails "S4 the signing key at job level" "$(copy ukjob $'    environment: release\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n      - name: Check the update signing key' $'    environment: release\n    env:\n      UPDATE_SIGNING_KEY: ${{ secrets.UPDATE_SIGNING_KEY }}\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n      - name: Check the update signing key')" "UPDATE_SIGNING_KEY appears outside"
  lint_fails "S4 the signing key in the Mac build" "$(copy ukmac $'          MARGIN_RELEASE_BUILD: \'1\'\n        run: |\n          export PATH=$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:$PATH\n          scripts/bundle.sh' $'          MARGIN_RELEASE_BUILD: \'1\'\n          UPDATE_SIGNING_KEY: ${{ secrets.UPDATE_SIGNING_KEY }}\n        run: |\n          export PATH=$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:$PATH\n          scripts/bundle.sh')" "UPDATE_SIGNING_KEY appears outside"
  { cat "$CI_WORKFLOW_FILE"; echo "# UPDATE_SIGNING_KEY is not named here"; } > "$TMP/ci-named-key.yml"
  rc=0
  res=$(lint "$WORKFLOW" "$TMP/ci-named-key.yml") || rc=$?
  check "S4 ci.yml naming the signing key fails" 1 "$rc"
  contains "S4 ci.yml naming the signing key" "$res" "ci.yml names UPDATE_SIGNING_KEY"
fi

# ---------------------------------------------------------------------------------------------
# S4: check-secrets.sh with fake values.
FK=$TMP/fakes
mkdir -p "$FK"
(
  cd "$FK"
  export FAKE_PW=fakepass-7731
  make_cert() { # name CN OU [extra args for the p12]  -> $name.p12.b64 and $name.pem
    local name=$1 cn=$2 ou=$3
    openssl req -x509 -newkey rsa:2048 -nodes -keyout "$name.key" -out "$name.crt" -days 30 \
      -subj "/CN=$cn/OU=$ou/O=Fake Org" 2> /dev/null
  }
  pack() { # name [extra openssl pkcs12 -export args]
    local name=$1
    shift
    openssl pkcs12 -export -in "$name.crt" "$@" -passout env:FAKE_PW \
      -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 -out "$name.p12" 2> /dev/null
    openssl base64 -A -in "$name.p12" > "$name.b64"
  }
  make_cert good "Developer ID Application: Fake Person (XL5W32NQ9P)" XL5W32NQ9P
  pack good -inkey good.key
  cp good.crt nokey.crt
  pack nokey -nokeys
  make_cert notdev "Apple Development: Fake Person (XL5W32NQ9P)" XL5W32NQ9P
  pack notdev -inkey notdev.key
  make_cert otherteam "Developer ID Application: Fake Person (ZZZZZZZZZZ)" ZZZZZZZZZZ
  pack otherteam -inkey otherteam.key
  # An expired certificate, from a tiny CA database (openssl ca takes a start and end date).
  mkdir -p ca
  : > ca/index.txt
  echo 01 > ca/serial
  cat > ca/ca.cnf <<CNF
[ca]
default_ca = c
[c]
database = $FK/ca/index.txt
new_certs_dir = $FK/ca
serial = $FK/ca/serial
default_md = sha256
policy = p
unique_subject = no
[p]
commonName = supplied
organizationalUnitName = optional
organizationName = optional
CNF
  openssl req -new -newkey rsa:2048 -nodes -keyout expired.key -out expired.csr \
    -subj "/CN=Developer ID Application: Fake Person (XL5W32NQ9P)/OU=XL5W32NQ9P/O=Fake Org" 2> /dev/null
  openssl ca -batch -selfsign -config ca/ca.cnf -keyfile expired.key -in expired.csr -out expired.crt \
    -startdate 20190101000000Z -enddate 20200101000000Z -notext 2> /dev/null
  pack expired -inkey expired.key
  # An old-style p12 (RC2 and 3DES, the legacy provider in OpenSSL 3); skipped when this openssl cannot make one.
  if openssl pkcs12 -export -legacy -in good.crt -inkey good.key -passout env:FAKE_PW -out legacy.p12 2> /dev/null; then
    openssl base64 -A -in legacy.p12 > legacy.b64
  fi
  openssl ecparam -name prime256v1 -genkey -noout 2> /dev/null | openssl pkcs8 -topk8 -nocrypt -out p256.p8
  openssl ecparam -name secp384r1 -genkey -noout 2> /dev/null | openssl pkcs8 -topk8 -nocrypt -out p384.p8
  openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out rsa.p8 2> /dev/null
  openssl base64 -A -in p256.p8 > p256.b64
  printf 'garbage-not-a-p12' | openssl base64 -A > garbage.b64
)
GOOD_P12=$(cat "$FK/good.b64")
GOOD_P8=$(cat "$FK/p256.p8")
GOOD_ID=ABCDE12345
GOOD_ISSUER=69a6de70-03db-47e3-e053-5b8c7c11a4d1
GOOD_PW=fakepass-7731

# A stub xcrun for the Apple call: FAKE_NOTARY is ok, 401 or 403.
cat > "$STUBS/xcrun" <<'STUB'
#!/usr/bin/env bash
echo "xcrun $*" >> "$STUB_LOG"
case "$1 $2" in
  "notarytool history")
    case ${FAKE_NOTARY:-ok} in
      ok) echo '{"history":[]}' ;;
      401) echo 'Error: HTTP status code: 401. Invalid credentials.' >&2; exit 1 ;;
      403) echo 'Error: HTTP status code: 403. Forbidden.' >&2; exit 1 ;;
    esac ;;
  "notarytool submit")
    cat "$FAKE/submit.json"
    [ "${FAKE_SUBMIT_FAILS:-0}" = 0 ] || exit 1 ;;
  "notarytool log")
    shift 2
    for last; do :; done
    cp "$FAKE/log.json" "$last" ;;
  "stapler staple" | "stapler validate") ;;
  *) echo "stub xcrun: unexpected $*" >&2; exit 9 ;;
esac
STUB
chmod +x "$STUBS/xcrun"

secrets_run() { # name expected-status needle [VAR=value ...]   prints nothing; sets $OUT
  local name=$1 want=$2 needle=$3 rc=0
  shift 3
  local -a env_args=(DEVELOPER_ID_P12="$GOOD_P12" DEVELOPER_ID_P12_PASSWORD="$GOOD_PW" NOTARY_KEY_ID="$GOOD_ID" NOTARY_ISSUER_ID="$GOOD_ISSUER" NOTARY_KEY_P8="$GOOD_P8")
  local pair i
  for pair in "$@"; do
    for i in "${!env_args[@]}"; do
      [[ ${env_args[$i]} == "${pair%%=*}="* ]] && env_args[i]=$pair
    done
  done
  OUT=$(env "${env_args[@]}" PATH="$STUBS:$PATH" TEAM_ID=XL5W32NQ9P "$REL/check-secrets.sh" 2>&1) || rc=$?
  check "S4 $name exits $want" "$want" "$rc"
  [ -z "$needle" ] || contains "S4 $name" "$OUT" "$needle"
  # No value or decoded content of any secret in the output: the value, its base64, and for the
  # keys each of its lines.
  local pair2 value
  for pair2 in "${env_args[@]}"; do
    value=${pair2#*=}
    [ ${#value} -ge 8 ] || continue
    while IFS= read -r line; do
      [ ${#line} -ge 8 ] || continue
      lacks "S4 $name does not print a secret value" "$OUT" "$line"
    done <<< "$value"
    lacks "S4 $name does not print the base64 of a secret" "$OUT" "$(printf '%s' "$value" | openssl base64 -A)"
  done
}

secrets_run "good secrets" 0 "" NOTARY_ISSUER_ID=69a6de70-03db-47e3-e053-5b8c7c11a4d1
if [ "$OS" = Darwin ]; then
  contains "S4 on macOS the Apple call runs" "$(cat "$STUB_LOG")" "xcrun notarytool history"
else
  contains "S4 the keychain part is skipped on Linux and says so" "$OUT" "skipped the keychain and Apple checks"
fi
secrets_run "base64 of the key" 0 "" NOTARY_KEY_P8="$(cat "$FK/p256.b64")"
if [ -f "$FK/legacy.b64" ]; then secrets_run "an old-style p12" 0 "" DEVELOPER_ID_P12="$(cat "$FK/legacy.b64")"; fi
for var in DEVELOPER_ID_P12 DEVELOPER_ID_P12_PASSWORD NOTARY_KEY_ID NOTARY_ISSUER_ID NOTARY_KEY_P8; do
  secrets_run "empty $var" 1 "check-secrets: $var: is empty" "$var="
done
secrets_run "a p12 that is not base64" 1 "check-secrets: DEVELOPER_ID_P12: is not base64" DEVELOPER_ID_P12="not base64 !! fakevalue"
secrets_run "a p12 that is not PKCS#12" 1 "check-secrets: DEVELOPER_ID_P12: is base64, but not a PKCS#12" DEVELOPER_ID_P12="$(cat "$FK/garbage.b64")"
secrets_run "the wrong p12 password" 1 "check-secrets: DEVELOPER_ID_P12_PASSWORD: does not open" DEVELOPER_ID_P12_PASSWORD=wrong-password-123
secrets_run "a p12 without a private key" 1 "check-secrets: DEVELOPER_ID_P12: holds no private key" DEVELOPER_ID_P12="$(cat "$FK/nokey.b64")"
secrets_run "a certificate that is not Developer ID" 1 'is not a "Developer ID Application" certificate' DEVELOPER_ID_P12="$(cat "$FK/notdev.b64")"
secrets_run "a certificate of another team" 1 "belongs to a team other than XL5W32NQ9P" DEVELOPER_ID_P12="$(cat "$FK/otherteam.b64")"
secrets_run "an expired certificate" 1 "the certificate has expired" DEVELOPER_ID_P12="$(cat "$FK/expired.b64")"
secrets_run "a key id in lower case" 1 "check-secrets: NOTARY_KEY_ID: is not 10 upper-case letters or digits" NOTARY_KEY_ID=abcde-lower-case
secrets_run "a key id that is too short" 1 "check-secrets: NOTARY_KEY_ID: is not 10" NOTARY_KEY_ID=ABCDE123
secrets_run "an issuer id that is not a UUID" 1 "check-secrets: NOTARY_ISSUER_ID: is not a UUID" NOTARY_ISSUER_ID=not-a-uuid-at-all
secrets_run "a key that is neither PEM nor base64" 1 "check-secrets: NOTARY_KEY_P8: is neither a PEM private key nor the base64" NOTARY_KEY_P8="this is not a key !!"
secrets_run "a key that is base64 of something else" 1 "check-secrets: NOTARY_KEY_P8: is neither" NOTARY_KEY_P8="$(cat "$FK/garbage.b64")"
secrets_run "an RSA key" 1 "check-secrets: NOTARY_KEY_P8: is not an EC P-256 key" NOTARY_KEY_P8="$(cat "$FK/rsa.p8")"
secrets_run "an EC P-384 key" 1 "check-secrets: NOTARY_KEY_P8: is not an EC P-256 key" NOTARY_KEY_P8="$(cat "$FK/p384.p8")"
secrets_run "a key that lost its line breaks" 1 "check-secrets: NOTARY_KEY_P8: lost its line breaks" NOTARY_KEY_P8="$(tr '\n' ' ' < "$FK/p256.p8")"
secrets_run "two bad secrets in one run" 1 "check-secrets: NOTARY_KEY_ID:" NOTARY_KEY_ID=lower-key NOTARY_ISSUER_ID=not-a-uuid-at-all
contains "S4 both problems are reported" "$OUT" "check-secrets: NOTARY_ISSUER_ID:"
# --certificate-only: the publish job of the extensions has no notary secrets.
cert_only() { # name expected-status needle [VAR=value ...]   sets $OUT
  local rc=0 name=$1 want=$2 needle=$3
  shift 3
  OUT=$(env -u NOTARY_KEY_ID -u NOTARY_ISSUER_ID -u NOTARY_KEY_P8 DEVELOPER_ID_P12="$GOOD_P12" DEVELOPER_ID_P12_PASSWORD="$GOOD_PW" "$@" \
    PATH="$STUBS:$PATH" TEAM_ID=XL5W32NQ9P "$REL/check-secrets.sh" --certificate-only 2>&1) || rc=$?
  check "S7 $name exits $want" "$want" "$rc"
  [ -z "$needle" ] || contains "S7 $name" "$OUT" "$needle"
}
: > "$STUB_LOG"
cert_only "the certificate alone" 0 "the two certificate secrets look right"
lacks "S7 the certificate alone makes no Apple call" "$(cat "$STUB_LOG")" "notarytool"
cert_only "the certificate alone with a wrong password" 1 "check-secrets: DEVELOPER_ID_P12_PASSWORD: does not open" DEVELOPER_ID_P12_PASSWORD=wrong-password-123
cert_only "the certificate alone with an empty p12" 1 "check-secrets: DEVELOPER_ID_P12: is empty" DEVELOPER_ID_P12=
lacks "S7 the certificate alone never names a notary secret" "$OUT" "NOTARY"
OUT=$("$REL/check-secrets.sh" --bogus 2>&1) && rc=0 || rc=$?
check "S7 an unknown argument exits 2" 2 "$rc"

if [ "$OS" = Darwin ]; then
  before=$(security list-keychains -d user)
  : > "$STUB_LOG"
  FAKE_NOTARY=401 secrets_run "Apple answering 401" 1 "do not belong together" FAKE_NOTARY=401
  # The stub reads FAKE_NOTARY from the environment of secrets_run's env call, so set it there.
  OUT=$(env FAKE_NOTARY=401 DEVELOPER_ID_P12="$GOOD_P12" DEVELOPER_ID_P12_PASSWORD="$GOOD_PW" NOTARY_KEY_ID="$GOOD_ID" NOTARY_ISSUER_ID="$GOOD_ISSUER" NOTARY_KEY_P8="$GOOD_P8" PATH="$STUBS:$PATH" "$REL/check-secrets.sh" 2>&1) && rc=0 || rc=$?
  check "S4 Apple answering 401 exits 1" 1 "$rc"
  contains "S4 a 401 says the three do not belong together" "$OUT" "do not belong together"
  OUT=$(env FAKE_NOTARY=403 DEVELOPER_ID_P12="$GOOD_P12" DEVELOPER_ID_P12_PASSWORD="$GOOD_PW" NOTARY_KEY_ID="$GOOD_ID" NOTARY_ISSUER_ID="$GOOD_ISSUER" NOTARY_KEY_P8="$GOOD_P8" PATH="$STUBS:$PATH" "$REL/check-secrets.sh" 2>&1) && rc=0 || rc=$?
  check "S4 Apple answering 403 exits 1" 1 "$rc"
  contains "S4 a 403 says the role cannot notarize" "$OUT" "role cannot notarize"
  check "S4 the user's keychain search list is unchanged" "$before" "$(security list-keychains -d user)"
else
  echo "release-test: S4 keychain and Apple checks skipped (they need macOS)"
fi

# ---------------------------------------------------------------------------------------------
# S5: notarize.sh with a stub xcrun.
for tool in ditto spctl codesign; do
  cat > "$STUBS/$tool" <<'STUB'
#!/usr/bin/env bash
echo "$(basename "$0") $*" >> "$STUB_LOG"
if [ "$(basename "$0")" = ditto ]; then
  for last; do :; done
  echo "zip made after: $(grep -c 'stapler staple' "$STUB_LOG") staples" > "$last"
fi
STUB
  chmod +x "$STUBS/$tool"
done
cat > "$STUBS/plutil" <<'STUB'
#!/usr/bin/env bash
echo 0.1.0
STUB
chmod +x "$STUBS/plutil"
APPDIR=$TMP/app
mkdir -p "$APPDIR/Margin.app/Contents"

notarize() { # sets $OUT and $RC
  RC=0
  rm -rf "$TMP/out"
  : > "$STUB_LOG"
  OUT=$(PATH="$STUBS:$PATH" OUT_DIR=$TMP/out NOTARY_KEY_P8="$GOOD_P8" NOTARY_KEY_ID=$GOOD_ID NOTARY_ISSUER_ID=$GOOD_ISSUER \
    "$REL/notarize.sh" "$APPDIR/Margin.app" 2>&1) || RC=$?
}
fresh
cat > "$FAKE/submit.json" <<'JSON'
{"id":"2efe2717-52ef-43a5-96dc-0797e4ca1041","message":"Processing complete","path":"/tmp/upload.zip","status":"Invalid"}
JSON
cat > "$FAKE/log.json" <<'JSON'
{"jobId":"2efe2717-52ef-43a5-96dc-0797e4ca1041","status":"Invalid","statusSummary":"Archive contains critical validation errors","issues":[{"severity":"error","code":null,"path":"Margin.app/Contents/MacOS/margin","message":"The signature of the binary is invalid.","docUrl":null,"architecture":"arm64"},{"severity":"error","code":null,"path":"Margin.app/Contents/Resources/x.dylib","message":"The binary is not signed with a valid Developer ID certificate.","docUrl":null,"architecture":"arm64"}]}
JSON
notarize
check "S5 an Invalid submission exits 1" 1 "$RC"
contains "S5 it prints Apple's status" "$OUT" "is Invalid"
contains "S5 it prints the first message" "$OUT" "Margin.app/Contents/MacOS/margin: The signature of the binary is invalid."
contains "S5 it prints the second issue's path and message" "$OUT" "Margin.app/Contents/Resources/x.dylib: The binary is not signed with a valid Developer ID certificate."
lacks "S5 an Invalid submission is not stapled" "$(cat "$STUB_LOG")" "stapler"
if [ -e "$TMP/out/Margin-0.1.0-macos-arm64.zip" ]; then no "S5 an Invalid submission leaves a zip"; else ok; fi
contains "S5 the log was read" "$(cat "$STUB_LOG")" "notarytool log 2efe2717-52ef-43a5-96dc-0797e4ca1041"
contains "S5 submit waits 45 minutes for json" "$(cat "$STUB_LOG")" "--wait --timeout 45m --output-format json"
contains "S5 submit names the key id and issuer" "$(cat "$STUB_LOG")" "--key-id $GOOD_ID --issuer $GOOD_ISSUER"
lacks "S5 the key is not printed" "$OUT" "BEGIN PRIVATE KEY"

sed 's/"status":"Invalid"/"status":"Accepted"/' "$FAKE/submit.json" > "$FAKE/submit.new" && mv "$FAKE/submit.new" "$FAKE/submit.json"
cat > "$FAKE/log.json" <<'JSON'
{"jobId":"2efe2717-52ef-43a5-96dc-0797e4ca1041","status":"Accepted","statusSummary":"Ready for distribution","issues":[{"severity":"warning","code":null,"path":"Margin.app/Contents/MacOS/margin","message":"The binary uses an SDK older than the 10.9 SDK.","docUrl":null,"architecture":"arm64"}]}
JSON
notarize
check "S5 an Accepted submission exits 0" 0 "$RC"
contains "S5 it prints the warning" "$OUT" "Margin.app/Contents/MacOS/margin: The binary uses an SDK older than the 10.9 SDK."
calls=$(cat "$STUB_LOG")
contains "S5 it staples" "$calls" "xcrun stapler staple"
contains "S5 it validates the staple" "$calls" "xcrun stapler validate"
contains "S5 it asks Gatekeeper" "$calls" "spctl -a -vvv -t exec"
contains "S5 it verifies the signature again" "$calls" "codesign --verify --strict --deep -vv"
check "S5 the zip is made again after stapling" "zip made after: 1 staples" "$(cat "$TMP/out/Margin-0.1.0-macos-arm64.zip")"
want=$(cd "$TMP/out" && if command -v shasum > /dev/null; then shasum -a 256 Margin-0.1.0-macos-arm64.zip; else sha256sum Margin-0.1.0-macos-arm64.zip; fi | awk '{ print $1 "  " $2 }')
check "S5 the .sha256 file holds the zip's hash" "$want" "$(cat "$TMP/out/Margin-0.1.0-macos-arm64.zip.sha256")"
check "S5 the decoded key is removed" "" "$(ls "$TMPDIR"/notary-* 2> /dev/null || true)"

# notarytool may exit non-zero for an Invalid submission; the log must still be read.
cat > "$FAKE/submit.json" <<'JSON'
{"id":"2efe2717-52ef-43a5-96dc-0797e4ca1041","message":"Processing complete","status":"Invalid"}
JSON
cat > "$FAKE/log.json" <<'JSON'
{"status":"Invalid","issues":[{"severity":"error","path":"Margin.app/Contents/MacOS/margin","message":"The signature of the binary is invalid."}]}
JSON
FAKE_SUBMIT_FAILS=1 notarize
check "S5 an Invalid submission with a failing exit code exits 1" 1 "$RC"
contains "S5 it still prints Apple's reason" "$OUT" "Margin.app/Contents/MacOS/margin: The signature of the binary is invalid."

echo '{"message":"Invalid credentials"}' > "$FAKE/submit.json"
FAKE_SUBMIT_FAILS=1 notarize
check "S5 a failing submit exits 1" 1 "$RC"
contains "S5 a failing submit says why" "$OUT" "notarytool submit failed: Invalid credentials"

# A test-key build (the update tests' click stand-in) is refused, and the workflow never asks for it.
fresh
notarize
check "S5 an app without the update test hook is not refused for it" 1 "$RC"
lacks "S5 no test hook message for a normal app" "$OUT" "update-test-key"
mkdir -p "$APPDIR/Margin.app/Contents/MacOS"
echo "MARGIN_UPDATE_TEST_ACTION" > "$APPDIR/Margin.app/Contents/MacOS/margin"
notarize
check "S5 an app with the update test hook exits 1" 1 "$RC"
contains "S5 it says why" "$OUT" "update-test-key feature and cannot be released"
check "S5 it submits nothing" "" "$(cat "$STUB_LOG")"
rm -rf "$APPDIR/Margin.app/Contents/MacOS"
if grep -q "update-test-key" "$WORKFLOW"; then no "release.yml builds with the update-test-key feature"; else ok; fi

# The entitlements file is a valid plist (macOS only).
if [ "$OS" = Darwin ]; then
  if plutil -lint "$ROOT/crates/margin/macos/Margin.entitlements" > /dev/null; then ok; else no "Margin.entitlements is not a valid plist"; fi
else
  echo "release-test: plutil -lint of Margin.entitlements skipped (needs macOS)"
fi
if LC_ALL=C grep -q "[^[:print:][:space:]]" "$ROOT/crates/margin/macos/Margin.entitlements"; then no "Margin.entitlements is not ASCII"; else ok; fi

# ---------------------------------------------------------------------------------------------
# Update manifest: manifest.sh and sign.sh with the committed test key. The fixture is the one the
# Rust verifier's tests read, so the script and the verifier agree.
FIXT=$ROOT/crates/margin/tests/fixtures/update
MAN=$TMP/manifest
mkdir -p "$MAN"
for p in macos-arm64 windows-x64; do
  printf 'zip-%s' "$p" > "$MAN/Margin-0.2.0-$p.zip"
  printf '%s  Margin-0.2.0-%s.zip\n' "$(openssl dgst -sha256 -r "$MAN/Margin-0.2.0-$p.zip" | cut -d' ' -f1)" "$p" > "$MAN/Margin-0.2.0-$p.zip.sha256"
done
printf 'zip-linux-x64' > "$MAN/Margin-0.2.0-linux-x64.AppImage"
printf '%s  Margin-0.2.0-linux-x64.AppImage\n' "$(openssl dgst -sha256 -r "$MAN/Margin-0.2.0-linux-x64.AppImage" | cut -d' ' -f1)" > "$MAN/Margin-0.2.0-linux-x64.AppImage.sha256"
printf '## What changed\n- one\n' > "$TMP/notes.md"
manifest() { # folder version notes  -> stdout; sets $TMP/manifest.rc
  local rc=0
  GITHUB_REPOSITORY=amirilovic/margin "$REL/manifest.sh" "$1" "$2" "$3" 2> "$TMP/manifest.err" || rc=$?
  echo "$rc" > "$TMP/manifest.rc"
}
out=$(manifest "$MAN" 0.2.0 "$TMP/notes.md")
check "S1 manifest.sh exits 0" 0 "$(< "$TMP/manifest.rc")"
sum_mac=$(openssl dgst -sha256 -r "$MAN/Margin-0.2.0-macos-arm64.zip" | cut -d' ' -f1)
sum_win=$(openssl dgst -sha256 -r "$MAN/Margin-0.2.0-windows-x64.zip" | cut -d' ' -f1)
sum_lin=$(openssl dgst -sha256 -r "$MAN/Margin-0.2.0-linux-x64.AppImage" | cut -d' ' -f1)
want=$(jq -c -n -j --arg a "$sum_mac" --arg b "$sum_win" --arg c "$sum_lin" '{version: "0.2.0", notes: "## What changed\n- one", release_url: "https://github.com/amirilovic/margin/releases/tag/v0.2.0", platforms: {"macos-arm64": {url: "https://github.com/amirilovic/margin/releases/download/v0.2.0/Margin-0.2.0-macos-arm64.zip", size: 15, sha256: $a}, "windows-x64": {url: "https://github.com/amirilovic/margin/releases/download/v0.2.0/Margin-0.2.0-windows-x64.zip", size: 15, sha256: $b}, "linux-x64": {url: "https://github.com/amirilovic/margin/releases/download/v0.2.0/Margin-0.2.0-linux-x64.AppImage", size: 13, sha256: $c}}}')
check "S1 the inner manifest has the version, notes, release page and per platform url, size and sha256" "$want" "$out"
# The files may be one folder down, as gh run download leaves them.
mkdir -p "$TMP/manifest-nested/a" "$TMP/manifest-nested/b"
cp "$MAN"/Margin-0.2.0-macos-arm64.zip* "$TMP/manifest-nested/a/"
cp "$MAN"/Margin-0.2.0-windows-x64.zip* "$MAN"/Margin-0.2.0-linux-x64.AppImage* "$TMP/manifest-nested/b/"
check "S1 manifest.sh finds files one folder down" "$want" "$(manifest "$TMP/manifest-nested" 0.2.0 "$TMP/notes.md")"
# Notes are cut at 4000 characters (characters, not bytes), and a trailing newline is dropped.
python3 -I -c 'print("é" * 4500)' > "$TMP/long-notes.md"
len=$(manifest "$MAN" 0.2.0 "$TMP/long-notes.md" | jq -r '.notes | length')
check "S1 notes are cut at 4000 characters" 4000 "$len"
# A wrong .sha256 file, a missing file and a missing platform fail.
cp -R "$MAN" "$TMP/manifest-bad"
printf '%s  Margin-0.2.0-macos-arm64.zip\n' "$(printf 'x' | openssl dgst -sha256 -r | cut -d' ' -f1)" > "$TMP/manifest-bad/Margin-0.2.0-macos-arm64.zip.sha256"
manifest "$TMP/manifest-bad" 0.2.0 "$TMP/notes.md" > /dev/null
check "S1 a .sha256 that differs from the file fails" 1 "$(< "$TMP/manifest.rc")"
contains "S1 it says which file" "$(< "$TMP/manifest.err")" "manifest: Margin-0.2.0-macos-arm64.zip.sha256 says"
rm "$TMP/manifest-bad/Margin-0.2.0-windows-x64.zip"
manifest "$TMP/manifest-bad" 0.2.0 "$TMP/notes.md" > /dev/null
check "S1 a missing zip fails" 1 "$(< "$TMP/manifest.rc")"

# S2: the fixture, byte for byte, and openssl verifies it with test.pub.
sign_with() { # key file, args...  -> stdout; sets $TMP/sign.rc
  local rc=0 key=$1
  shift
  KEY_FILE=$key "$REL/sign.sh" "$@" 2> "$TMP/sign.err" || rc=$?
  echo "$rc" > "$TMP/sign.rc"
}
sign_with "$FIXT/test-key.pem" sign "$FIXT/manifest.json" test > "$TMP/signed.json"
check "S2 sign.sh exits 0 for the fixture" 0 "$(< "$TMP/sign.rc")"
if cmp -s "$TMP/signed.json" "$FIXT/margin-update.json"; then ok; else no "S2 sign.sh output differs from the committed margin-update.json"; fi
jq -j .manifest "$TMP/signed.json" > "$TMP/inner.json"
jq -r .signature "$TMP/signed.json" | openssl base64 -d -A -out "$TMP/sig.bin"
if openssl pkeyutl -verify -rawin -pubin -inkey "$ROOT/crates/margin/update-keys/test.pub" -in "$TMP/inner.json" -sigfile "$TMP/sig.bin" > /dev/null 2>&1; then ok; else no "S2 openssl does not verify the signature with test.pub"; fi

# S3: sign.sh check with bad and good keys made here. No key line may appear in the output.
KD=$TMP/update-keys
mkdir -p "$KD"
openssl genpkey -algorithm ed25519 -out "$TMP/good.pem" 2> /dev/null
openssl pkey -in "$TMP/good.pem" -pubout -out "$KD/good.pub"
openssl genpkey -algorithm ed25519 -out "$TMP/other.pem" 2> /dev/null
openssl genpkey -algorithm rsa -pkeyopt rsa_keygen_bits:2048 -out "$TMP/rsa.pem" 2> /dev/null
key_check() { # name expected-status needle value  (UPDATE_SIGNING_KEY=value)
  local name=$1 want=$2 needle=$3 value=$4 rc=0 line
  OUT=$(UPDATE_SIGNING_KEY=$value UPDATE_KEYS_DIR=$KD "$REL/sign.sh" check good 2>&1) || rc=$?
  check "S3 $name exits $want" "$want" "$rc"
  contains "S3 $name" "$OUT" "$needle"
  if [ "$want" = 1 ]; then check "S3 $name prints one line" 1 "$(printf '%s\n' "$OUT" | wc -l | tr -d ' ')"; fi
  while IFS= read -r line; do
    [ ${#line} -ge 8 ] || continue
    lacks "S3 $name does not print a line of the key" "$OUT" "$line"
  done <<< "$value"
  if [ -n "$value" ]; then lacks "S3 $name does not print the base64 of the key" "$OUT" "$(printf '%s' "$value" | openssl base64 -A)"; fi
}
key_check "an empty key" 1 "sign: UPDATE_SIGNING_KEY: is empty or not set" ""
key_check "text that is not a PEM" 1 "sign: UPDATE_SIGNING_KEY: is neither a PEM nor the base64 of one" "not a key at all, just words"
key_check "base64 of something that is not a PEM" 1 "sign: UPDATE_SIGNING_KEY: is neither a PEM nor the base64 of one" "$(printf 'plain text' | openssl base64 -A)"
key_check "a PEM that is not a key" 1 "sign: UPDATE_SIGNING_KEY: is not a private key" $'-----BEGIN PRIVATE KEY-----\nAAAAAAAAAAAAAAAAAAAAAAAA\n-----END PRIVATE KEY-----'
key_check "an RSA key" 1 "sign: UPDATE_SIGNING_KEY: is not an Ed25519 key" "$(< "$TMP/rsa.pem")"
key_check "another Ed25519 key" 1 "sign: UPDATE_SIGNING_KEY: does not match crates/margin/update-keys/good.pub" "$(< "$TMP/other.pem")"
key_check "the matching key as PEM" 0 "sign: ok" "$(< "$TMP/good.pem")"
key_check "the matching key as base64" 0 "sign: ok" "$(openssl base64 -A -in "$TMP/good.pem")"
rc=0
OUT=$(UPDATE_SIGNING_KEY=$(< "$TMP/good.pem") UPDATE_KEYS_DIR=$KD "$REL/sign.sh" check missing 2>&1) || rc=$?
check "S3 an id without a public key file exits 1" 1 "$rc"
contains "S3 it names the missing file" "$OUT" "has no public key file for the id missing"
# sign.sh sign refuses a wrong key before it signs, and leaves no decoded key behind.
rc=0
OUT=$(UPDATE_SIGNING_KEY=$(< "$TMP/other.pem") UPDATE_KEYS_DIR=$KD RUNNER_TEMP=$TMP/runner "$REL/sign.sh" sign "$FIXT/manifest.json" good 2>&1) || rc=$?
check "S3 sign with the wrong key exits 1" 1 "$rc"
check "S3 no decoded key is left in RUNNER_TEMP" "" "$(ls "$TMP/runner/margin-release-secrets" 2> /dev/null || true)"

echo "release-test: $pass passed, $fail failed"
[ "$fail" = 0 ]
