#!/usr/bin/env bash
# Tests for affected.sh and verdict.sh. Run from anywhere: scripts/ci/affected-test.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
AFFECTED=$ROOT/scripts/ci/affected.sh
VERDICT=$ROOT/scripts/ci/verdict.sh
cd "$ROOT"
unset GITHUB_OUTPUT

fail=0
pass=0
ALL='["code","deckcraft","drawio","excalidraw","figcraft","filmcraft","gridcraft","html","markdown","media","pdfcraft","photocraft","vectorcraft","wordcraft"]'

check() { # name expected actual
  if [ "$2" = "$3" ]; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $1"
    diff <(echo "$2") <(echo "$3") || true
  fi
}

# paths_case <name> <expected json> <path>...
paths_case() {
  local name=$1 expected=$2
  shift 2
  check "$name" "$expected" "$(printf '%s\n' "$@" | "$AFFECTED" --paths)"
}

NONE='{"core":false,"editor":false,"extensions":[]}'
EVERYTHING="{\"core\":true,\"editor\":true,\"extensions\":$ALL}"

# S1: one extension only.
paths_case "S1 figcraft only" '{"core":false,"editor":false,"extensions":["figcraft"]}' extensions/figcraft/app/src/main.rs
paths_case "two extensions, sorted" '{"core":false,"editor":false,"extensions":["figcraft","wordcraft"]}' extensions/wordcraft/Cargo.toml extensions/figcraft/Cargo.lock
paths_case "extension vendor crate" '{"core":false,"editor":false,"extensions":["pdfcraft"]}' extensions/pdfcraft/vendor/x/src/lib.rs
# A web extension is one folder like the others: its own change runs its own checks only.
paths_case "html only" '{"core":false,"editor":false,"extensions":["html"]}' extensions/html/page.js
paths_case "html page and script together" '{"core":true,"editor":false,"extensions":["html"]}' extensions/html/model.js extensions/html/margin-extension.json
paths_case "html with figcraft" '{"core":false,"editor":false,"extensions":["figcraft","html"]}' extensions/html/inspector.js extensions/figcraft/tools.json
paths_case "code only" '{"core":false,"editor":false,"extensions":["code"]}' extensions/code/grammars.lock
paths_case "code queries" '{"core":false,"editor":false,"extensions":["code"]}' extensions/code/queries/rust/highlights.scm
paths_case "code with html" '{"core":true,"editor":false,"extensions":["code","html"]}' extensions/code/margin-extension.json extensions/html/build.sh
paths_case "S4 a manifest affects the core" '{"core":true,"editor":false,"extensions":["figcraft"]}' extensions/figcraft/margin-extension.json
paths_case "media only" '{"core":false,"editor":false,"extensions":["media"]}' extensions/media/src/lib.rs
# A manifest also feeds scripts/ci/core-names.sh, so it affects the core.
paths_case "media manifest" '{"core":true,"editor":false,"extensions":["media"]}' extensions/media/margin-extension.json
paths_case "media with code" '{"core":false,"editor":false,"extensions":["code","media"]}' extensions/media/Cargo.lock extensions/code/build.sh
paths_case "html only" '{"core":false,"editor":false,"extensions":["html"]}' extensions/html/page.js extensions/html/queries/css/highlights.scm
# The Markdown extension is one folder like the others: its own change runs its own checks only.
paths_case "markdown only" '{"core":true,"editor":false,"extensions":["markdown"]}' extensions/markdown/src/session.rs extensions/markdown/margin-extension.json
paths_case "markdown with media" '{"core":false,"editor":false,"extensions":["markdown","media"]}' extensions/markdown/Cargo.lock extensions/media/src/lib.rs
# The block model is shared by path: the core and the Markdown extension both build it.
paths_case "margin-blocks" '{"core":true,"editor":false,"extensions":["markdown"]}' crates/margin-blocks/src/lib.rs
paths_case "html readme is ignored" "$NONE" extensions/html/README.md
paths_case "extension markdown is ignored" "$NONE" extensions/figcraft/README.md
# S2: core only.
CORE='{"core":true,"editor":false,"extensions":[]}'
paths_case "S2 crates/margin" "$CORE" crates/margin/src/main.rs
paths_case "crates/margin-agent" "$CORE" crates/margin-agent/src/lib.rs
paths_case "crates/margin-agent-cli" "$CORE" crates/margin-agent-cli/src/main.rs
paths_case "S1 margin-control source" "$CORE" crates/margin-control/src/cli.rs
paths_case "S1 margin-control manifest" "$CORE" crates/margin-control/Cargo.toml
paths_case "S2 bundle.sh" "$CORE" scripts/bundle.sh
paths_case "S4 margin-control markdown is ignored" "$NONE" crates/margin-control/SKILL.md
paths_case "S6 margin-control plus extension" '{"core":true,"editor":false,"extensions":["gridcraft"]}' crates/margin-control/src/cli.rs extensions/gridcraft/tools.json
paths_case "spikes" "$CORE" spikes/foo/src/main.rs
paths_case "vendor" "$CORE" vendor/foo/src/lib.rs
paths_case "root Cargo.toml" "$CORE" Cargo.toml
paths_case "root Cargo.lock" "$CORE" Cargo.lock
# S3: margin-editor.
paths_case "S3 margin-editor" "{\"core\":false,\"editor\":true,\"extensions\":$ALL}" editors/margin-editor/src/lib.rs
# S4: protocol crate.
paths_case "S4 protocol crate" "$EVERYTHING" crates/margin-editor-protocol/src/lib.rs
# S5: docs only.
paths_case "S5 designs" "$NONE" designs/PLAN.md designs/mock.png
paths_case "S5 markdown anywhere" "$NONE" README.md crates/margin/HELP.md scripts/ci/README.md
paths_case "no paths" "$NONE"
# Packaging script.
paths_case "package-extensions.sh" "{\"core\":false,\"editor\":false,\"extensions\":$ALL}" scripts/package-extensions.sh
# Everything.
paths_case ".github" "$EVERYTHING" .github/workflows/ci.yml
paths_case "scripts/ci" "$EVERYTHING" scripts/ci/core.sh
paths_case "sweep-build.sh" "$EVERYTHING" scripts/sweep-build.sh
paths_case "other script" "$EVERYTHING" scripts/icon.sh
paths_case ".gitignore" "$EVERYTHING" .gitignore
paths_case "new top-level folder" "$EVERYTHING" newdir/file.rs
paths_case "new crate" "$EVERYTHING" crates/other/src/lib.rs
paths_case "docs plus one extension" '{"core":false,"editor":false,"extensions":["gridcraft"]}' designs/PLAN.md extensions/gridcraft/tools.json
paths_case "core plus extension" '{"core":true,"editor":false,"extensions":["gridcraft"]}' crates/margin/src/a.rs extensions/gridcraft/tools.json
# A changed extension folder that does not exist at head is dropped.
paths_case "removed extension folder" "$NONE" extensions/gone/src/main.rs

# Git cases in a throwaway repo.
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
(
  cd "$TMP"
  git init -q .
  git config user.email t@example.com
  git config user.name t
  git config commit.gpgsign false
  mkdir -p extensions/figcraft extensions/wordcraft crates/margin designs
  echo '{"contributes":{"fileEditors":[{"executable":{"macos-arm64":"bin/f","windows-x64":"bin/f.exe","linux-x64":"bin/f"}}]}}' > extensions/figcraft/margin-extension.json
  echo '{}' > extensions/wordcraft/margin-extension.json
  echo a > crates/margin/a.rs
  echo a > designs/a.md
  echo a > extensions/figcraft/a.rs
  echo a > extensions/wordcraft/a.rs
  git add -A && git commit -qm base
  git rev-parse HEAD > base.sha
)
G=(git -C "$TMP")
git_affected() { (cd "$TMP" && "$AFFECTED" "$@"); }
BASE=$(cat "$TMP/base.sha")
rm "$TMP/base.sha"

echo b > "$TMP/extensions/figcraft/a.rs" && "${G[@]}" commit -qam c1
echo b > "$TMP/crates/margin/a.rs" && "${G[@]}" commit -qam c2
echo b > "$TMP/designs/a.md" && "${G[@]}" commit -qam c3
AFTER=$("${G[@]}" rev-parse HEAD)

# S7: three commits, the range covers all of them.
want='{"core":true,"editor":false,"extensions":["figcraft"]}'
check "S7 push range" "$want" "$(git_affected --before "$BASE" --after "$AFTER")"
check "range mode" "$want" "$(git_affected --base "$BASE" --head "$AFTER")"
check "last commit alone is only designs" "$NONE" "$(git_affected --before "$("${G[@]}" rev-parse HEAD~1)" --after "$AFTER")"
EVERY_TMP='{"core":true,"editor":true,"extensions":["figcraft","wordcraft"]}'
check "zero before" "$EVERY_TMP" "$(git_affected --before 0000000000000000000000000000000000000000 --after "$AFTER")"
check "empty before" "$EVERY_TMP" "$(git_affected --before "" --after "$AFTER")"
check "unknown before" "$EVERY_TMP" "$(git_affected --before 1111111111111111111111111111111111111111 --after "$AFTER")"

# Not an ancestor: a sibling commit on another branch.
"${G[@]}" checkout -q -b other "$BASE"
echo c > "$TMP/designs/b.md" && "${G[@]}" add -A && "${G[@]}" commit -qm side
SIDE=$("${G[@]}" rev-parse HEAD)
check "S7 not an ancestor" "$EVERY_TMP" "$(git_affected --before "$SIDE" --after "$AFTER")"

# push-base.sh: the base of a push run is the newest successful main run, not github.event.before.
PUSH_BASE=$ROOT/scripts/ci/push-base.sh
git_base() { (cd "$TMP" && "$PUSH_BASE" "$@" 2>/dev/null); }
runs_json() { # sha... ; a runs list, newest first, all successful
  local sha out="" ; for sha in "$@"; do out="$out,{\"head_sha\":\"$sha\",\"conclusion\":\"success\",\"event\":\"push\"}"; done
  echo "{\"workflow_runs\":[${out#,}]}"
}
"${G[@]}" checkout -q -B pb "$BASE"
echo b > "$TMP/extensions/figcraft/a.rs" && "${G[@]}" commit -qam pb-b
PB_B=$("${G[@]}" rev-parse HEAD)
mkdir -p "$TMP/extensions/pdfcraft" && echo '{}' > "$TMP/extensions/pdfcraft/margin-extension.json"
echo c > "$TMP/extensions/pdfcraft/a.rs" && "${G[@]}" add -A && "${G[@]}" commit -qm pb-c
PB_C=$("${G[@]}" rev-parse HEAD)
export PUSH_BASE_RUNS="cat $TMP/runs.json"
runs_json "$BASE" > "$TMP/runs.json"
check "S1 base is A, B's run is absent" "$BASE" "$(git_base --after "$PB_C")"
check "S1 extensions tested from the base" '{"core":true,"editor":false,"extensions":["figcraft","pdfcraft"]}' \
  "$(git_affected --before "$(git_base --after "$PB_C")" --after "$PB_C")"
check "S1 github.event.before would miss figcraft" '{"core":true,"editor":false,"extensions":["pdfcraft"]}' \
  "$(git_affected --before "$PB_B" --after "$PB_C")"
# S2: fallbacks print nothing and exit 0, and affected.sh then runs everything.
EVERY_PB='{"core":true,"editor":true,"extensions":["figcraft","pdfcraft","wordcraft"]}'
base_case() { # name runs-json
  printf '%s\n' "$2" > "$TMP/runs.json"
  local out rc=0
  out=$(git_base --after "$PB_C") || rc=$?
  check "S2 $1 prints nothing" "" "$out"
  check "S2 $1 exits 0" 0 "$rc"
  check "S2 $1 runs everything" "$EVERY_PB" "$(git_affected --before "$out" --after "$PB_C")"
}
base_case "empty list" '{"workflow_runs":[]}'
base_case "not JSON" 'oops'
base_case "head not in the clone" "$(runs_json 1111111111111111111111111111111111111111)"
base_case "head on a side branch" "$(runs_json "$SIDE")"
base_case "only C itself" "$(runs_json "$PB_C")"
base_case "a failed run only" "{\"workflow_runs\":[{\"head_sha\":\"$BASE\",\"conclusion\":\"failure\"}]}"
PUSH_BASE_RUNS=false
out=$(git_base --after "$PB_C") && rc=0 || rc=$?
check "S2 API failure prints nothing" "" "$out"
check "S2 API failure exits 0" 0 "$rc"
PUSH_BASE_RUNS="cat $TMP/runs.json"
runs_json "$PB_C" "$BASE" > "$TMP/runs.json"
check "S2 a re-run of C: the older head" "$BASE" "$(git_base --after "$PB_C")"
unset PUSH_BASE_RUNS

# Deleted extension: dropped from the list. Its manifest goes too, so the core is affected.
"${G[@]}" checkout -q -b del "$BASE"
"${G[@]}" rm -rq extensions/wordcraft && "${G[@]}" commit -qm del
check "deleted extension dropped" '{"core":true,"editor":false,"extensions":[]}' "$(git_affected --base "$BASE" --head "$("${G[@]}" rev-parse HEAD)")"
# A rename counts both sides.
"${G[@]}" checkout -q -b ren "$BASE"
"${G[@]}" mv crates/margin/a.rs designs/moved.rs && "${G[@]}" commit -qm ren
check "rename counts both sides" '{"core":true,"editor":false,"extensions":[]}' "$(git_affected --base "$BASE" --head "$("${G[@]}" rev-parse HEAD)")"

# GITHUB_OUTPUT lines.
out=$TMP/gh-output
GITHUB_OUTPUT=$out git_affected --before "$BASE" --after "$AFTER" > /dev/null
check "GITHUB_OUTPUT" $'core=true\neditor=false\nextensions=["figcraft"]\ncore_extensions=[]\nsurface_extensions=["figcraft"]\nwindows_extensions=["figcraft"]\nlinux_extensions=["figcraft"]\nany=true' "$(cat "$out")"
: > "$out"
printf 'designs/a.md\n' | GITHUB_OUTPUT=$out "$AFFECTED" --paths > /dev/null
check "GITHUB_OUTPUT none" $'core=false\neditor=false\nextensions=[]\ncore_extensions=[]\nsurface_extensions=[]\nwindows_extensions=[]\nlinux_extensions=[]\nany=false' "$(cat "$out")"

# The lists that split the extensions by job (S1, S2, S5 of part 3). Run in the real repo.
gh_lines() { # path... ; prints the core_extensions= and surface_extensions= lines
  : > "$out"
  printf '%s\n' "$@" | GITHUB_OUTPUT=$out "$AFFECTED" --paths > /dev/null
  grep -E '^(core|core_extensions|surface_extensions)=' "$out"
}
ALL_SURFACE='["deckcraft","figcraft","filmcraft","gridcraft","pdfcraft","photocraft","vectorcraft","wordcraft"]'
check "S1 a full round is core plus seven extension jobs" \
  $'core=true\ncore_extensions=["code","drawio","excalidraw","html","markdown","media"]\nsurface_extensions='"$ALL_SURFACE" \
  "$(gh_lines .github/workflows/ci.yml)"
for pair in code:extensions/code/queries/rust/highlights.scm markdown:extensions/markdown/src/session.rs \
  html:extensions/html/page.js media:extensions/media/src/lib.rs; do
  check "S2 only ${pair%%:*}" $'core=false\ncore_extensions=["'"${pair%%:*}"$'"]\nsurface_extensions=[]' \
    "$(gh_lines "${pair#*:}")"
done
check "S5 the editor library runs the figcraft job" \
  $'core=false\ncore_extensions=["code","drawio","excalidraw","html","markdown","media"]\nsurface_extensions='"$ALL_SURFACE" \
  "$(gh_lines editors/margin-editor/src/lib.rs)"
check "S5 the editor output" "true" "$(grep -x 'editor=true' "$out" | head -1 | sed 's/editor=//')"

# S6: the editor checks run in the figcraft job, so the editor with no figcraft is an error.
"${G[@]}" rm -rq extensions/figcraft && "${G[@]}" commit -qm nofig
mkdir -p "$TMP/editors/margin-editor"
echo x > "$TMP/editors/margin-editor/x.rs" && "${G[@]}" add -A && "${G[@]}" commit -qm editor
err=$(git_affected --base "$BASE" --head "$("${G[@]}" rev-parse HEAD)" 2>&1 >/dev/null) && rc=0 || rc=$?
check "S6 editor without figcraft exits non-zero" 1 "$rc"
case $err in
  *"editor checks have no job"*) pass=$((pass + 1)) ;;
  *) fail=$((fail + 1)); echo "FAIL: S6 message: $err" ;;
esac

# S9: the Windows jobs. Only surface extensions (no "type" in the manifest) have a Windows build.
win_case() { # name expected path...
  local name=$1 expected=$2
  shift 2
  check "$name" "$expected" "$(printf '%s\n' "$@" | "$AFFECTED" --windows --paths)"
}
win_case "S9 core change runs the Windows core job" '{"core":true,"extensions":[]}' crates/margin/src/main.rs
win_case "S9 a surface extension runs its Windows job" '{"core":false,"extensions":["figcraft"]}' extensions/figcraft/app/src/main.rs
win_case "S9 a component extension has no Windows job" '{"core":true,"extensions":[]}' extensions/code/margin-extension.json
win_case "S9 a web extension has no Windows job" '{"core":false,"extensions":[]}' extensions/html/page.js
win_case "S9 the editor library runs every surface extension" '{"core":false,"extensions":["deckcraft","figcraft","filmcraft","gridcraft","pdfcraft","photocraft","vectorcraft","wordcraft"]}' editors/margin-editor/src/lib.rs
win_case "S9 docs change runs nothing" '{"core":false,"extensions":[]}' designs/PLAN.md
# S12: FilmCraft has macos-arm64 and windows-x64 executables, so it has an extension job on the Mac and on
# Windows, and none on Linux.
win_case "S12 filmcraft has a Windows job" '{"core":false,"extensions":["filmcraft"]}' extensions/filmcraft/app/src/main.rs
win_case "S12 filmcraft and figcraft together run both on Windows" '{"core":false,"extensions":["figcraft","filmcraft"]}' extensions/filmcraft/app/src/main.rs extensions/figcraft/app/src/main.rs
lin_case() { # name expected path...
  local name=$1 expected=$2
  shift 2
  check "$name" "$expected" "$(printf '%s\n' "$@" | "$AFFECTED" --linux --paths)"
}
lin_case "S12 filmcraft has a Linux job" '{"core":false,"extensions":["filmcraft"]}' extensions/filmcraft/app/src/main.rs
lin_case "S12 a surface extension with a linux-x64 executable runs its Linux job" '{"core":false,"extensions":["figcraft"]}' extensions/figcraft/app/src/main.rs
lin_case "S12 the editor library runs every Linux extension" '{"core":false,"extensions":["deckcraft","figcraft","filmcraft","gridcraft","pdfcraft","photocraft","vectorcraft","wordcraft"]}' editors/margin-editor/src/lib.rs
paths_case "S12 filmcraft only" '{"core":false,"editor":false,"extensions":["filmcraft"]}' extensions/filmcraft/app/src/main.rs
paths_case "S12 filmcraft vendored crate" '{"core":false,"editor":false,"extensions":["filmcraft"]}' extensions/filmcraft/vendor/filmcraft/crates/export/src/run.rs
# linux-core runs when core is true, so it uses the same rule as the Windows core job.
win_case "linux-core runs for the vendored Linux platform layer" '{"core":true,"extensions":[]}' vendor/gpui_platform_linux/src/linux/zoom.rs
win_case "linux-core runs for the Linux core script change" '{"core":true,"extensions":["deckcraft","figcraft","filmcraft","gridcraft","pdfcraft","photocraft","vectorcraft","wordcraft"]}' scripts/ci/linux-core.sh
win_case "linux-appimage runs for the AppImage script" '{"core":true,"extensions":[]}' scripts/package-linux.sh
win_case "a Linux dev environment change runs everything" '{"core":true,"extensions":["deckcraft","figcraft","filmcraft","gridcraft","pdfcraft","photocraft","vectorcraft","wordcraft"]}' scripts/linux/dev.sh
win_case "S9 the workflow runs everything" '{"core":true,"extensions":["deckcraft","figcraft","filmcraft","gridcraft","pdfcraft","photocraft","vectorcraft","wordcraft"]}' .github/workflows/ci.yml

# Verdict.
verdict() { echo "$1" | "$VERDICT" > /dev/null 2>&1 && echo 0 || echo 1; }
# needs changes=success core=skipped: the JSON of `toJSON(needs)`. Building it inline in nested quotes breaks in the bash 3.2 of macOS.
needs() {
  local out="" pair
  for pair in "$@"; do out="$out,\"${pair%%=*}\":{\"result\":\"${pair#*=}\"}"; done
  echo "{${out#,}}"
}
check "S5 verdict all skipped" 0 "$(verdict "$(needs changes=success core=skipped margin-editor=skipped extension=skipped)")"
check "verdict all success" 0 "$(verdict "$(needs changes=success core=success)")"
check "S6 verdict failure" 1 "$(verdict "$(needs changes=success core=failure)")"
check "S6 verdict cancelled" 1 "$(verdict "$(needs changes=success extension=cancelled)")"
check "S9 verdict with Windows jobs skipped" 0 "$(verdict "$(needs changes=success core=success windows-core=skipped windows-extension=skipped)")"
check "S9 verdict Windows failure" 1 "$(verdict "$(needs changes=success windows-core=failure)")"
check "linux-core skipped on a push passes" 0 "$(verdict "$(needs changes=success core=success linux-core=skipped windows-core=skipped)")"
check "linux-extension skipped on a push passes" 0 "$(verdict "$(needs changes=success linux-core=skipped linux-extension=skipped windows-extension=skipped)")"
check "linux-extension failure fails the verdict" 1 "$(verdict "$(needs changes=success linux-extension=failure)")"
check "linux-extension cancelled fails the verdict" 1 "$(verdict "$(needs changes=success linux-extension=cancelled)")"
check "linux-core success passes" 0 "$(verdict "$(needs changes=success core=success linux-core=success)")"
check "linux-appimage skipped on a push passes" 0 "$(verdict "$(needs changes=success core=success linux-core=skipped linux-appimage=skipped)")"
check "linux-appimage failure blocks" 1 "$(verdict "$(needs changes=success core=success linux-appimage=failure)")"
check "linux-core failure blocks" 1 "$(verdict "$(needs changes=success core=success linux-core=failure)")"
check "linux-core cancelled blocks" 1 "$(verdict "$(needs changes=success core=success linux-core=cancelled)")"
check "verdict failed changes" 1 "$(verdict "$(needs changes=failure core=skipped)")"

echo "affected-test: $pass passed, $fail failed"
[ "$fail" = 0 ]
