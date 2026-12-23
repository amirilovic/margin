#!/usr/bin/env bash
# Tests for publish-extensions.sh against a fake GitHub backend. Offline, no cargo.
# Run from anywhere: scripts/ci/publish-test.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SCRIPT=$ROOT/scripts/ci/publish-extensions.sh
TMP=$(mktemp -d)
trap 'rm -rf -- "${TMP:?}"' EXIT

fail=0
pass=0
check() { # name expected actual
  if [ "$2" = "$3" ]; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $1"
    diff <(echo "$2") <(echo "$3") || true
  fi
}

NAMES="code deckcraft figcraft gridcraft html markdown media pdfcraft wordcraft"

# The fake backend. State lives in $STATE: release.json, assets/<id>, requests.log.
cat > "$TMP/fake-http.sh" <<'FAKE'
#!/usr/bin/env bash
set -euo pipefail
method=$1 url=$2 out=$3 body=$4
S=$STATE
mkdir -p "$S/assets"
path=${url#https://api.github.com/repos/*/*/}
path=${path#https://uploads.github.com/repos/*/*/}
reply() { printf '%s' "$2" > "$out"; echo "$1"; }
case "$method $path" in
  "GET releases/tags/extensions")
    echo "GET $path" >> "$S/requests.log"
    if [ -f "$S/release.json" ]; then cp "$S/release.json" "$out"; echo 200; else reply 404 '{"message":"Not Found"}'; fi ;;
  "GET releases/assets/"*)
    echo "GET $path" >> "$S/requests.log"
    cp "$S/assets/${path##*/}" "$out"; echo 200 ;;
  "POST releases")
    echo "POST $path" >> "$S/requests.log"
    cp "$body" "$S/create.json"
    echo '{"id":7,"assets":[]}' > "$S/release.json"
    cp "$S/release.json" "$out"; echo 201 ;;
  "POST releases/7/assets?name="*)
    name=${path#*name=}
    echo "POST upload $name" >> "$S/requests.log"
    if jq -e --arg n "$name" '.assets[] | select(.name == $n)' "$S/release.json" >/dev/null; then
      reply 422 '{"message":"already_exists"}'; exit 0
    fi
    id=$(( $(cat "$S/next-id" 2>/dev/null || echo 100) + 1 ))
    echo "$id" > "$S/next-id"
    cp "$body" "$S/assets/$id"
    jq --arg n "$name" --argjson id "$id" --argjson size "$(wc -c < "$body" | tr -d ' ')" \
      '.assets += [{id: $id, name: $n, size: $size}]' "$S/release.json" > "$S/release.tmp"
    mv "$S/release.tmp" "$S/release.json"
    reply 201 "{\"id\":$id,\"name\":\"$name\"}" ;;
  "DELETE releases/assets/"*)
    id=${path##*/}
    echo "DELETE asset $(jq -r --argjson id "$id" '.assets[] | select(.id == $id) | .name' "$S/release.json")" >> "$S/requests.log"
    jq --argjson id "$id" '.assets |= map(select(.id != $id))' "$S/release.json" > "$S/release.tmp"
    mv "$S/release.tmp" "$S/release.json"
    reply 204 '' ;;
  "PATCH releases/assets/"*)
    id=${path##*/}
    newname=$(jq -r .name "$body")
    echo "PATCH asset $(jq -r --argjson id "$id" '.assets[] | select(.id == $id) | .name' "$S/release.json") -> $newname" >> "$S/requests.log"
    jq --argjson id "$id" --arg n "$newname" '.assets |= map(if .id == $id then .name = $n else . end)' "$S/release.json" > "$S/release.tmp"
    mv "$S/release.tmp" "$S/release.json"
    reply 200 '{}' ;;
  *) echo "unexpected request: $method $url" >&2; reply 500 '{}' ;;
esac
FAKE
chmod +x "$TMP/fake-http.sh"

# The stub packager: a small archive per extension, and its entry in $CATALOG_DIR/index.json.
cat > "$TMP/fake-package.sh" <<'PKG'
#!/usr/bin/env bash
set -euo pipefail
name=$1
m=extensions/$name/margin-extension.json
id=$(jq -r .id "$m")
version=$(jq -r .version "$m")
archive=$id-$version-macos-arm64.tar.gz
tar -czf "$CATALOG_DIR/$archive" -C "extensions/$name" margin-extension.json
sha=$(shasum -a 256 "$CATALOG_DIR/$archive" | cut -d' ' -f1)
size=$(wc -c < "$CATALOG_DIR/$archive" | tr -d ' ')
entry=$(jq -n --arg id "$id" --arg v "$version" --arg u "$archive" --arg sha "$sha" --argjson size "$size" \
  '{id: $id, name: $id, version: $v, platforms: {"macos-arm64": {url: $u, sha256: $sha, size: $size}}}')
jq --argjson e "$entry" '.extensions = ([.extensions[] | select(.id != $e.id)] + [$e] | sort_by(.id))' \
  "$CATALOG_DIR/index.json" > "$CATALOG_DIR/index.json.tmp"
mv "$CATALOG_DIR/index.json.tmp" "$CATALOG_DIR/index.json"
PKG
chmod +x "$TMP/fake-package.sh"

# new_fixture: a git repo with nine extensions at 1.0.0 and the CI env script, in $REPO.
new_fixture() {
  REPO=$TMP/repo-$1
  STATE=$TMP/state-$1
  rm -rf "$REPO" "$STATE"
  mkdir -p "$REPO/scripts/ci" "$STATE"
  cp "$ROOT/scripts/ci/env.sh" "$REPO/scripts/ci/"
  for n in $NAMES; do
    mkdir -p "$REPO/extensions/$n"
    case $n in
      code | html | markdown | media) printf '{"id":"%s","type":"component","version":"1.0.0"}\n' "$n" ;;
      *) printf '{"id":"%s","version":"1.0.0"}\n' "$n" ;;
    esac > "$REPO/extensions/$n/margin-extension.json"
    echo "code of $n" > "$REPO/extensions/$n/main.rs"
    echo "# $n" > "$REPO/extensions/$n/README.md"
  done
  git -C "$REPO" init -q
  git -C "$REPO" add -A
  commit "initial"
}
commit() {
  git -C "$REPO" -c user.name=t -c user.email=t@example.com commit -q -am "$1" 2>/dev/null \
    || { git -C "$REPO" add -A; git -C "$REPO" -c user.name=t -c user.email=t@example.com commit -q -m "$1"; }
}

# publish [args]: runs the script in $REPO, sets OUT, ERR and RC, and starts a new request log.
publish() {
  : > "$STATE/requests.log"
  RC=0
  (
    cd "$REPO"
    if [ -n "${WIN-}" ]; then export WINDOWS_DIR=$WIN; else unset WINDOWS_DIR; fi
    export STATE PUBLISH_HTTP=$TMP/fake-http.sh PACKAGE=$TMP/fake-package.sh BUILDSLOT="" \
      CI_ROOT=$TMP/ci GITHUB_TOKEN=secret-token GITHUB_SHA=abc123 GITHUB_REPOSITORY=o/r
    "$SCRIPT" "$@"
  ) > "$TMP/out" 2> "$TMP/err" || RC=$?
  OUT=$(cat "$TMP/out")
  ERR=$(cat "$TMP/err")
  LOG=$(cat "$STATE/requests.log")
}
published_index() {
  local id
  id=$(jq -r '[.assets[] | select(.name == "index.json") | .id][0]' "$STATE/release.json")
  cat "$STATE/assets/$id"
}
writes() { grep -v '^GET' <<< "$LOG" || true; }

# S1 and S7: no release yet.
new_fixture s1
publish
check "S1 exit status" 0 "$RC"
expected=$(printf 'GET releases/tags/extensions\nPOST releases\n'
  for n in $NAMES; do echo "POST upload $n-1.0.0-macos-arm64.tar.gz"; done
  printf 'POST upload index.json.new\nPATCH asset index.json.new -> index.json\n')
check "S1 request order" "$expected" "$LOG"
check "S7 create request" '{"tag_name":"extensions","target_commitish":"abc123","name":"Extensions","prerelease":true,"make_latest":"false"}' \
  "$(jq -c 'del(.body)' "$STATE/create.json")"
check "S1 index has nine entries" 9 "$(published_index | jq '.extensions | length')"
src=$(git -C "$REPO" ls-tree -r HEAD -- extensions/code | grep -v -E '\.md$' | shasum -a 256 | cut -d' ' -f1)
check "S1 code entry source" "$src" "$(published_index | jq -r '.extensions[] | select(.id == "code") | .source')"
asset=$(jq -r '[.assets[] | select(.name == "code-1.0.0-macos-arm64.tar.gz") | .id][0]' "$STATE/release.json")
check "S1 code sha256 and size" "$(shasum -a 256 "$STATE/assets/$asset" | cut -d' ' -f1) $(wc -c < "$STATE/assets/$asset" | tr -d ' ')" \
  "$(published_index | jq -r '.extensions[] | select(.id == "code") | .platforms["macos-arm64"] | "\(.sha256) \(.size)"')"
check "S1 every entry has a source" 9 "$(published_index | jq '[.extensions[] | select(.source | length == 64)] | length')"
check "token is never printed" 0 "$(cat "$TMP/out" "$TMP/err" | grep -c secret-token || true)"
index_before=$(published_index)

# S4: nothing changed.
publish
check "S4 exit status" 0 "$RC"
check "S4 no writes" "" "$(writes)"
check "S4 message" "nothing to publish" "$(grep nothing <<< "$OUT")"

# A Markdown change is not a change.
echo "more" >> "$REPO/extensions/code/README.md"
commit "docs"
publish
check "markdown change: exit status" 0 "$RC"
check "markdown change: no writes" "" "$(writes)"

# S2: one version bump.
printf '{"id":"gridcraft","version":"1.1.0"}\n' > "$REPO/extensions/gridcraft/margin-extension.json"
commit "bump gridcraft"
old_index_id=$(jq -r '[.assets[] | select(.name == "index.json") | .id][0]' "$STATE/release.json")
publish
check "S2 exit status" 0 "$RC"
check "S2 requests" "$(printf 'GET releases/tags/extensions\nGET releases/assets/%s\nPOST upload gridcraft-1.1.0-macos-arm64.tar.gz\nPOST upload index.json.new\nDELETE asset index.json\nPATCH asset index.json.new -> index.json' "$old_index_id")" "$LOG"
check "S2 one archive upload" 1 "$(grep -c '^POST upload .*tar.gz' <<< "$LOG")"
check "S2 index.json is last" "PATCH asset index.json.new -> index.json" "$(tail -n 1 <<< "$LOG")"
check "S2 old archive stays" 1 "$(jq '[.assets[] | select(.name == "gridcraft-1.0.0-macos-arm64.tar.gz")] | length' "$STATE/release.json")"
check "S2 no archive deleted" 0 "$(grep -c '^DELETE asset .*tar.gz' <<< "$LOG" || true)"
check "S2 other entries unchanged" "$(jq -c '[.extensions[] | select(.id != "gridcraft")]' <<< "$index_before")" \
  "$(published_index | jq -c '[.extensions[] | select(.id != "gridcraft")]')"
check "S2 gridcraft entry" 1.1.0 "$(published_index | jq -r '.extensions[] | select(.id == "gridcraft") | .version')"

# S3: files changed, version not.
echo "changed" >> "$REPO/extensions/html/main.rs"
commit "change html"
publish
check "S3 exit status" 1 "$RC"
check "S3 names the extension" "publish-extensions: html 1.0.0 changed since it was published; raise its version" "$ERR"
check "S3 no writes" "" "$(writes)"
# A version bump elsewhere in the same run does not hide the failure.
printf '{"id":"media","version":"1.0.1"}\n' > "$REPO/extensions/media/margin-extension.json"
commit "bump media"
publish
check "S3 still fails with a bump elsewhere" 1 "$RC"
check "S3 still no writes" "" "$(writes)"
# A version below the published one fails too.
git -C "$REPO" reset -q --hard HEAD~2
printf '{"id":"code","version":"0.9.0"}\n' > "$REPO/extensions/code/margin-extension.json"
commit "downgrade code"
publish
check "lower version fails" 1 "$RC"
check "lower version names it" "publish-extensions: code 0.9.0 is below the published 1.0.0; raise its version" "$ERR"

# S5: an archive already uploaded for a version that is not in index.json yet.
new_fixture s5
publish
printf '{"id":"pdfcraft","version":"2.0.0"}\n' > "$REPO/extensions/pdfcraft/margin-extension.json"
commit "bump pdfcraft"
echo "leftover archive" > "$TMP/leftover"
jq '.assets += [{id: 900, name: "pdfcraft-2.0.0-macos-arm64.tar.gz", size: 17}]' "$STATE/release.json" > "$STATE/release.tmp"
mv "$STATE/release.tmp" "$STATE/release.json"
cp "$TMP/leftover" "$STATE/assets/900"
publish
check "S5 exit status" 0 "$RC"
check "S5 no archive upload" 0 "$(grep -c '^POST upload .*tar.gz' <<< "$LOG" || true)"
check "S5 index.json uploaded" 1 "$(grep -c '^POST upload index.json.new' <<< "$LOG")"
check "S5 sha256 and size from the asset" "$(shasum -a 256 "$TMP/leftover" | cut -d' ' -f1) 17" \
  "$(published_index | jq -r '.extensions[] | select(.id == "pdfcraft") | .platforms["macos-arm64"] | "\(.sha256) \(.size)"')"

# A leftover index.json.new from a failed run is replaced.
new_fixture stale
publish
printf '{"id":"code","version":"1.0.1"}\n' > "$REPO/extensions/code/margin-extension.json"
commit "bump code"
jq '.assets += [{id: 901, name: "index.json.new", size: 3}]' "$STATE/release.json" > "$STATE/release.tmp"
mv "$STATE/release.tmp" "$STATE/release.json"
echo old > "$STATE/assets/901"
publish
check "stale index.json.new: exit status" 0 "$RC"
check "stale index.json.new: deleted first" "DELETE asset index.json.new" "$(grep '^DELETE asset index.json.new' <<< "$LOG")"

# --dry-run writes nothing, with or without a release.
new_fixture dry
publish --dry-run
check "dry run exit status" 0 "$RC"
check "dry run no writes" "" "$(writes)"
check "dry run says the release is missing" "release extensions is missing" "$(sed -n 1p <<< "$OUT")"
check "dry run lists all nine" "to publish: $NAMES" "$(sed -n 2p <<< "$OUT")"

# --- windows-x64: a version goes up with both platforms or not at all.
SURFACE="deckcraft figcraft gridcraft pdfcraft wordcraft"
# win_archives <dir> <version> <name>...: a stand-in for what the Windows job uploads.
win_archives() {
  local dir=$1 version=$2 n
  shift 2
  rm -rf "$dir"
  mkdir -p "$dir/publish-x"
  for n in "$@"; do echo "windows build of $n $version" > "$dir/publish-x/$n-$version-windows-x64.tar.gz"; done
}

# W1: first publish with a Windows folder. Surface extensions get both platforms, the others one.
new_fixture w1
win_archives "$TMP/win-w1" 1.0.0 $SURFACE
WIN=$TMP/win-w1 publish
check "W1 exit status" 0 "$RC"
check "W1 five windows uploads" 5 "$(grep -c '^POST upload .*-windows-x64.tar.gz' <<< "$LOG")"
check "W1 nine macOS uploads" 9 "$(grep -c '^POST upload .*-macos-arm64.tar.gz' <<< "$LOG")"
check "W1 index.json is last" "PATCH asset index.json.new -> index.json" "$(tail -n 1 <<< "$LOG")"
check "W1 surface entries list both" "deckcraft:macos-arm64,windows-x64 figcraft:macos-arm64,windows-x64 gridcraft:macos-arm64,windows-x64 pdfcraft:macos-arm64,windows-x64 wordcraft:macos-arm64,windows-x64" \
  "$(published_index | jq -r '[.extensions[] | select(.id | IN("deckcraft","figcraft","gridcraft","pdfcraft","wordcraft")) | "\(.id):\(.platforms | keys | join(","))"] | join(" ")')"
check "W1 the others stay one platform" "code:macos-arm64 html:macos-arm64 markdown:macos-arm64 media:macos-arm64" \
  "$(published_index | jq -r '[.extensions[] | select(.id | IN("code","html","markdown","media")) | "\(.id):\(.platforms | keys | join(","))"] | join(" ")')"
asset=$(jq -r '[.assets[] | select(.name == "gridcraft-1.0.0-windows-x64.tar.gz") | .id][0]' "$STATE/release.json")
check "W1 windows sha256 and size" "$(shasum -a 256 "$STATE/assets/$asset" | cut -d' ' -f1) $(wc -c < "$STATE/assets/$asset" | tr -d ' ')" \
  "$(published_index | jq -r '.extensions[] | select(.id == "gridcraft") | .platforms["windows-x64"] | "\(.sha256) \(.size)"')"

# W2: a new version without its Windows archive publishes nothing, even for the other extensions.
new_fixture w2
win_archives "$TMP/win-w2" 1.0.0 $SURFACE
WIN=$TMP/win-w2 publish
printf '{"id":"gridcraft","version":"1.1.0"}\n' > "$REPO/extensions/gridcraft/margin-extension.json"
printf '{"id":"code","type":"component","version":"1.0.1"}\n' > "$REPO/extensions/code/margin-extension.json"
commit "bump gridcraft and code"
win_archives "$TMP/win-w2b" 1.0.0 $SURFACE
WIN=$TMP/win-w2b publish
check "W2 exit status" 1 "$RC"
check "W2 names the extension" "publish-extensions: gridcraft 1.1.0 has no windows-x64 archive; a version is published with both platforms or not at all" "$ERR"
check "W2 no writes" "" "$(writes)"
# With the archive, both platforms go up and the old version's archives stay.
win_archives "$TMP/win-w2c" 1.1.0 gridcraft
WIN=$TMP/win-w2c publish
check "W2 with the archive: exit status" 0 "$RC"
check "W2 with the archive: both gridcraft uploads" "POST upload gridcraft-1.1.0-macos-arm64.tar.gz
POST upload gridcraft-1.1.0-windows-x64.tar.gz" "$(grep '^POST upload gridcraft' <<< "$LOG")"
check "W2 old windows archive stays" 1 "$(jq '[.assets[] | select(.name == "gridcraft-1.0.0-windows-x64.tar.gz")] | length' "$STATE/release.json")"

# W3: versions published without Windows get it added, and nothing already published is replaced.
new_fixture w3
publish
index_before=$(published_index)
win_archives "$TMP/win-w3" 1.0.0 $SURFACE
WIN=$TMP/win-w3 publish
check "W3 exit status" 0 "$RC"
check "W3 only the five windows archives go up" "$(for n in $SURFACE; do echo "POST upload $n-1.0.0-windows-x64.tar.gz"; done)" "$(grep '^POST upload .*tar.gz' <<< "$LOG")"
check "W3 no archive deleted" 0 "$(grep -c '^DELETE asset .*tar.gz' <<< "$LOG" || true)"
check "W3 index.json is last" "PATCH asset index.json.new -> index.json" "$(tail -n 1 <<< "$LOG")"
check "W3 macOS entries are unchanged" "$(jq -c '[.extensions[] | {id, version, source, mac: .platforms["macos-arm64"]}]' <<< "$index_before")" \
  "$(published_index | jq -c '[.extensions[] | {id, version, source, mac: .platforms["macos-arm64"]}]')"
check "W3 surface entries now list windows-x64" 5 "$(published_index | jq '[.extensions[] | select(.platforms["windows-x64"].url != null)] | length')"
# Run again: nothing left to add.
WIN=$TMP/win-w3 publish
check "W3 second run: nothing to publish" "nothing to publish" "$(grep nothing <<< "$OUT")"
check "W3 second run: no writes" "" "$(writes)"

# W4: a published version whose Windows archive is not ready is left alone, with a note.
new_fixture w4
publish
win_archives "$TMP/win-w4" 1.0.0 deckcraft figcraft gridcraft pdfcraft
WIN=$TMP/win-w4 publish
check "W4 exit status" 0 "$RC"
check "W4 wordcraft is reported" "publish-extensions: wordcraft 1.0.0 has no windows-x64 archive yet; not added" "$ERR"
check "W4 four windows uploads" 4 "$(grep -c '^POST upload .*-windows-x64.tar.gz' <<< "$LOG")"

# The job-level condition of publish-extensions needs a status function. Without one GitHub
# adds success(), which is false when an earlier build job was skipped.
WORKFLOW=${CI_WORKFLOW:-$ROOT/.github/workflows/ci.yml}
COND=$(awk '
  /^  publish-extensions:/ { injob = 1; next }
  injob && /^  [A-Za-z0-9_-]+:/ { exit }
  injob && /^    if:/ { print; exit }
' "$WORKFLOW")
has() { grep -qF -- "$1" <<< "$COND" && echo 1 || echo 0; }
check "workflow: publish-extensions has a job-level if" 1 "$([ -n "$COND" ] && echo 1 || echo 0)"
STATUS_FN='^    if: \$\{\{ !cancelled\(\) &&'
HAS_STATUS_FN=$(grep -qE "$STATUS_FN" <<< "$COND" && echo 1 || echo 0)
check "workflow: if is wrapped in \${{ }} and starts with !cancelled() &&" 1 "$HAS_STATUS_FN"
check "workflow: if checks the push event" 1 "$(has "github.event_name == 'push'")"
check "workflow: if checks the main ref" 1 "$(has "github.ref == 'refs/heads/main'")"
check "workflow: if checks the ci result" 1 "$(has "needs.ci.result == 'success'")"
if [ "$HAS_STATUS_FN" = 0 ]; then
  echo "publish-extensions: the job's if: needs a status function such as !cancelled()"
fi

echo "publish-test: $pass passed, $fail failed"
[ $fail = 0 ]
