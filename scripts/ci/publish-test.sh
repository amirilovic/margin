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

# What a surface manifest names: an executable for each of the three platforms.
EXE='"contributes":{"fileEditors":[{"executable":{"macos-arm64":"bin/x","windows-x64":"bin/x.exe","linux-x64":"bin/x"}}]}'
NAMES="code deckcraft figcraft gridcraft html markdown media pdfcraft wordcraft"

# The fake backend. State lives in $STATE: release.json, assets/<id>, requests.log.
#   FAKE_CUT_AFTER, FAKE_CUT_COUNT  after the n-th request with this log line, $STATE/cut exists and
#                                   every request answers 500 and logs "CUT <line>" (a cancelled run).
#   FAKE_PATCH_FAILS                the first n renames to index.json answer 500.
# After every rename to index.json the fake checks that each url in the new index names an
# uploaded asset, and writes $STATE/bad-index when one does not. It writes $STATE/bad-archive when a
# request deletes an uploaded archive or uploads over the name of one.
cat > "$TMP/fake-http.sh" <<'FAKE'
#!/usr/bin/env bash
set -euo pipefail
method=$1 url=$2 out=$3 body=$4
S=$STATE
mkdir -p "$S/assets"
path=${url#https://api.github.com/repos/*/*/}
path=${path#https://uploads.github.com/repos/*/*/}
reply() { printf '%s' "$2" > "$out"; echo "$1"; }
asset_name() { jq -r --argjson id "$1" '.assets[] | select(.id == $id) | .name' "$S/release.json"; }
case "$method $path" in
  "GET releases/tags/extensions") line="GET $path" ;;
  "GET releases/assets/"*) line="GET $path" ;;
  "POST releases") line="POST $path" ;;
  "POST releases/7/assets?name="*) line="POST upload ${path#*name=}" ;;
  "DELETE releases/assets/"*) line="DELETE asset $(asset_name "${path##*/}")" ;;
  "PATCH releases/assets/"*) line="PATCH asset $(asset_name "${path##*/}") -> $(jq -r .name "$body")" ;;
  *) line="unexpected request: $method $url" ;;
esac
if [ -f "$S/cut" ]; then
  echo "CUT $line" >> "$S/requests.log"
  reply 500 '{}'; exit 0
fi
echo "$line" >> "$S/requests.log"
handle() {
  case "$method $path" in
    "GET releases/tags/extensions")
      if [ -f "$S/release.json" ]; then cp "$S/release.json" "$out"; echo 200; else reply 404 '{"message":"Not Found"}'; fi ;;
    "GET releases/assets/"*)
      cp "$S/assets/${path##*/}" "$out"; echo 200 ;;
    "POST releases")
      cp "$body" "$S/create.json"
      echo '{"id":7,"assets":[]}' > "$S/release.json"
      cp "$S/release.json" "$out"; echo 201 ;;
    "POST releases/7/assets?name="*)
      name=${path#*name=}
      if jq -e --arg n "$name" '.assets[] | select(.name == $n and .state == "uploaded")' "$S/release.json" >/dev/null && [[ $name == *.tar.gz ]]; then
        echo "upload over the uploaded archive $name" >> "$S/bad-archive"
      fi
      if jq -e --arg n "$name" '.assets[] | select(.name == $n)' "$S/release.json" >/dev/null; then
        reply 422 '{"message":"already_exists"}'; return 0
      fi
      id=$(( $(cat "$S/next-id" 2>/dev/null || echo 100) + 1 ))
      echo "$id" > "$S/next-id"
      cp "$body" "$S/assets/$id"
      jq --arg n "$name" --argjson id "$id" --argjson size "$(wc -c < "$body" | tr -d ' ')" \
        '.assets += [{id: $id, name: $n, size: $size, state: "uploaded"}]' "$S/release.json" > "$S/release.tmp"
      mv "$S/release.tmp" "$S/release.json"
      reply 201 "{\"id\":$id,\"name\":\"$name\"}" ;;
    "DELETE releases/assets/"*)
      id=${path##*/}
      if jq -e --argjson id "$id" '.assets[] | select(.id == $id and .state == "uploaded" and (.name | endswith(".tar.gz")))' "$S/release.json" >/dev/null; then
        echo "delete of the uploaded archive $(asset_name "$id")" >> "$S/bad-archive"
      fi
      jq --argjson id "$id" '.assets |= map(select(.id != $id))' "$S/release.json" > "$S/release.tmp"
      mv "$S/release.tmp" "$S/release.json"
      reply 204 '' ;;
    "PATCH releases/assets/"*)
      id=${path##*/}
      newname=$(jq -r .name "$body")
      if [ "$newname" = index.json ]; then
        fails=$(cat "$S/patch-fails" 2>/dev/null || echo 0)
        if [ "$fails" -lt "${FAKE_PATCH_FAILS:-0}" ]; then
          echo $((fails + 1)) > "$S/patch-fails"
          reply 500 '{}'; return 0
        fi
      fi
      jq --argjson id "$id" --arg n "$newname" '.assets |= map(if .id == $id then .name = $n else . end)' "$S/release.json" > "$S/release.tmp"
      mv "$S/release.tmp" "$S/release.json"
      if [ "$newname" = index.json ]; then
        while IFS= read -r u; do
          jq -e --arg n "$u" '.assets[] | select(.name == $n and .state == "uploaded")' "$S/release.json" >/dev/null \
            || echo "index.json names $u, which is not an uploaded asset" >> "$S/bad-index"
        done < <(jq -r '.extensions[].platforms[].url' "$S/assets/$id")
      fi
      reply 200 '{}' ;;
    *) echo "unexpected request: $method $url" >&2; reply 500 '{}' ;;
  esac
}
handle
if [ "${FAKE_CUT_AFTER:-}" = "$line" ]; then
  n=$(( $(cat "$S/cut-count" 2>/dev/null || echo 0) + 1 ))
  echo "$n" > "$S/cut-count"
  if [ "$n" -ge "${FAKE_CUT_COUNT:-1}" ]; then touch "$S/cut"; fi
fi
FAKE
chmod +x "$TMP/fake-http.sh"

# The stub packager: a small archive per extension, and its entry in $CATALOG_DIR/index.json.
cat > "$TMP/fake-package.sh" <<'PKG'
#!/usr/bin/env bash
set -euo pipefail
name=$1
echo "$name" >> "$STATE/package.log"
echo "$name identity=${SIGN_IDENTITY-unset} keychain=${SIGN_KEYCHAIN-unset}" >> "$STATE/sign.log"
for f in ${FAKE_FAIL_BUILD:-}; do
  if [ "$f" = "$name" ]; then echo "stub packager: $name fails" >&2; exit 1; fi
done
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
      *) printf '{"id":"%s","version":"1.0.0",%s}\n' "$n" "$EXE" ;;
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
  : > "$STATE/package.log"
  RC=0
  (
    cd "$REPO"
    if [ -n "${WIN-}" ]; then export WINDOWS_DIR=$WIN; else unset WINDOWS_DIR; fi
    if [ -n "${LIN-}" ]; then export LINUX_DIR=$LIN; else unset LINUX_DIR; fi
    export STATE FAKE_CUT_AFTER FAKE_CUT_COUNT FAKE_PATCH_FAILS FAKE_FAIL_BUILD PUBLISH_RETRY_SLEEP=0 PUBLISH_HTTP=$TMP/fake-http.sh PACKAGE=$TMP/fake-package.sh BUILDSLOT="" \
      CI_ROOT=$TMP/ci GITHUB_TOKEN=secret-token GITHUB_SHA=abc123 GITHUB_REPOSITORY=o/r
    "$SCRIPT" "$@"
  ) > "$TMP/out" 2> "$TMP/err" || RC=$?
  OUT=$(cat "$TMP/out")
  ERR=$(cat "$TMP/err")
  LOG=$(cat "$STATE/requests.log")
  RUNS=$((RUNS + 1))
  # S4: at every rename the fake checked that the index names only uploaded assets.
  check "run $RUNS: index.json never names a missing asset" "" "$(cat "$STATE/bad-index" 2>/dev/null || true)"
  # S5: no run deletes an uploaded archive or uploads over one.
  check "run $RUNS: no uploaded archive is deleted or replaced" "" "$(cat "$STATE/bad-archive" 2>/dev/null || true)"
  # A delete of index.json is followed directly by its replacement.
  check "run $RUNS: delete of index.json is followed by its rename" 0 "$(awk '
    prev == "DELETE asset index.json" && $0 !~ /^(CUT )?PATCH asset index.json.new -> index.json$/ { bad++ }
    { prev = $0 }
    END { if (prev == "DELETE asset index.json") bad++; print bad + 0 }' <<< "$LOG")"
}
RUNS=0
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
  first=1
  for n in $NAMES; do
    echo "POST upload $n-1.0.0-macos-arm64.tar.gz"
    echo "POST upload index.json.new"
    [ $first = 1 ] || echo "DELETE asset index.json"
    echo "PATCH asset index.json.new -> index.json"
    first=0
  done)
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
check "S1 no extension failed" "" "$ERR"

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
printf '{"id":"gridcraft","version":"1.1.0",%s}\n' "$EXE" > "$REPO/extensions/gridcraft/margin-extension.json"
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

# S3: files changed, version not. The failed one writes nothing, and a run with nothing else to
# publish writes nothing at all.
echo "changed" >> "$REPO/extensions/html/main.rs"
commit "change html"
publish
check "S3 exit status" 1 "$RC"
check "S3 names the extension" 1 "$(grep -c '^publish-extensions: html 1.0.0 changed since it was published; raise its version$' <<< "$ERR")"
check "S3 summary line" "publish-extensions: needs a new version: html" "$(tail -n 1 <<< "$ERR")"
check "S3 no writes" "" "$(writes)"
check "S3 the packager was never called" "" "$(cat "$STATE/package.log" 2>/dev/null || true)"
# S1: the dry run names it too, exits 1 and writes nothing.
publish --dry-run
check "S1 dry run exit status" 1 "$RC"
check "S1 dry run names the extension" 1 "$(grep -c '^publish-extensions: html 1.0.0 changed since it was published; raise its version$' <<< "$ERR")"
check "S1 dry run writes nothing" "" "$(writes)"
# A version bump elsewhere in the same run is published, and the failure stays red.
printf '{"id":"media","type":"component","version":"1.0.1"}\n' > "$REPO/extensions/media/margin-extension.json"
commit "bump media"
index_before=$(published_index)
publish
check "S3 with a bump elsewhere: exit status" 1 "$RC"
check "S3 with a bump elsewhere: names html" 1 "$(grep -c '^publish-extensions: html 1.0.0 changed since it was published; raise its version$' <<< "$ERR")"
check "S3 media is built, html is not" "media" "$(cat "$STATE/package.log")"
check "S3 media archive is uploaded" "POST upload media-1.0.1-macos-arm64.tar.gz" "$(grep '^POST upload .*tar.gz' <<< "$LOG")"
check "S3 media is in the index" 1.0.1 "$(published_index | jq -r '.extensions[] | select(.id == "media") | .version')"
check "S3 the html entry is byte for byte the old one" "$(jq -c '.extensions[] | select(.id == "html")' <<< "$index_before")" \
  "$(published_index | jq -c '.extensions[] | select(.id == "html")')"
check "S3 the other entries are unchanged" "$(jq -c '[.extensions[] | select(.id != "media")]' <<< "$index_before")" \
  "$(published_index | jq -c '[.extensions[] | select(.id != "media")]')"

# S4: a version below the published one. The others still go out.
new_fixture s4
publish
printf '{"id":"code","type":"component","version":"0.9.0"}\n' > "$REPO/extensions/code/margin-extension.json"
printf '{"id":"media","type":"component","version":"1.0.1"}\n' > "$REPO/extensions/media/margin-extension.json"
commit "downgrade code, bump media"
publish
check "S4 lower version: exit status" 1 "$RC"
check "S4 lower version names it" 1 "$(grep -c '^publish-extensions: code 0.9.0 is below the published 1.0.0; raise its version$' <<< "$ERR")"
check "S4 summary line" "publish-extensions: needs a new version: code" "$(tail -n 1 <<< "$ERR")"
check "S4 media goes out" "POST upload media-1.0.1-macos-arm64.tar.gz" "$(grep '^POST upload .*tar.gz' <<< "$LOG")"
check "S4 code is not built" "media" "$(cat "$STATE/package.log")"
check "S4 code stays at 1.0.0" 1.0.0 "$(published_index | jq -r '.extensions[] | select(.id == "code") | .version')"

# S5: an archive already uploaded for a version that is not in index.json yet.
new_fixture s5
publish
printf '{"id":"pdfcraft","version":"2.0.0",%s}\n' "$EXE" > "$REPO/extensions/pdfcraft/margin-extension.json"
commit "bump pdfcraft"
echo "leftover archive" > "$TMP/leftover"
jq '.assets += [{id: 900, name: "pdfcraft-2.0.0-macos-arm64.tar.gz", size: 17, state: "uploaded"}]' "$STATE/release.json" > "$STATE/release.tmp"
mv "$STATE/release.tmp" "$STATE/release.json"
cp "$TMP/leftover" "$STATE/assets/900"
publish
check "S5 exit status" 0 "$RC"
check "S5 no archive upload" 0 "$(grep -c '^POST upload .*tar.gz' <<< "$LOG" || true)"
check "S5 index.json uploaded" 1 "$(grep -c '^POST upload index.json.new' <<< "$LOG")"
check "S5 sha256 and size from the asset" "$(shasum -a 256 "$TMP/leftover" | cut -d' ' -f1) 17" \
  "$(published_index | jq -r '.extensions[] | select(.id == "pdfcraft") | .platforms["macos-arm64"] | "\(.sha256) \(.size)"')"

# inject <name> <id> <state> <content>: an asset the fake release already holds.
inject() {
  jq --arg n "$1" --argjson id "$2" --arg st "$3" '.assets += [{id: $id, name: $n, size: 5, state: $st}]' "$STATE/release.json" > "$STATE/release.tmp"
  mv "$STATE/release.tmp" "$STATE/release.json"
  mkdir -p "$STATE/assets"
  printf '%s' "$4" > "$STATE/assets/$2"
}
index_names() { published_index | jq -r '[.extensions[].id] | join(" ")'; }
asset_names() { jq -r '[.assets[].name] | sort | join(" ")' "$STATE/release.json"; }
ARCH=-1.0.0-macos-arm64.tar.gz

# S6: one extension fails to build. The others are published and the run ends red.
new_fixture s6
FAKE_FAIL_BUILD=html publish
check "S6 exit status" 1 "$RC"
check "S6 names the extension" 1 "$(grep -c '^publish-extensions: html failed to build$' <<< "$ERR")"
check "S6 the other eight are in the index" "code deckcraft figcraft gridcraft markdown media pdfcraft wordcraft" "$(index_names)"
check "S6 no html archive" 0 "$(grep -c '^POST upload html' <<< "$LOG" || true)"
check "S6 every other extension was built" 9 "$(wc -l < "$STATE/package.log" | tr -d ' ')"
check "S6 published line leaves html out" "published: code deckcraft figcraft gridcraft markdown media pdfcraft wordcraft" "$(grep '^published:' <<< "$OUT")"
publish
check "S6 rerun exit status" 0 "$RC"
check "S6 rerun uploads only html" "POST upload html$ARCH" "$(grep '^POST upload .*tar.gz' <<< "$LOG")"
check "S6 rerun has one index swap" 1 "$(grep -c '^POST upload index.json.new' <<< "$LOG")"
check "S6 rerun has nine entries" 9 "$(published_index | jq '.extensions | length')"

# S7: two extensions fail to build.
new_fixture s7
FAKE_FAIL_BUILD="figcraft media" publish
check "S7 exit status" 1 "$RC"
check "S7 names figcraft" 1 "$(grep -c '^publish-extensions: figcraft failed to build$' <<< "$ERR")"
check "S7 names media" 1 "$(grep -c '^publish-extensions: media failed to build$' <<< "$ERR")"
check "S7 the other seven are published" "code deckcraft gridcraft html markdown pdfcraft wordcraft" "$(index_names)"

# S7b: one extension needs a new version and another fails to build. The rest are published and both are named.
new_fixture s7b
publish
echo "changed" >> "$REPO/extensions/html/main.rs"
printf '{"id":"code","type":"component","version":"1.0.1"}\n' > "$REPO/extensions/code/margin-extension.json"
printf '{"id":"media","type":"component","version":"1.0.1"}\n' > "$REPO/extensions/media/margin-extension.json"
commit "change html, bump code and media"
FAKE_FAIL_BUILD=media publish
check "S7b exit status" 1 "$RC"
check "S7b names the extension that needs a version" 1 "$(grep -c '^publish-extensions: html 1.0.0 changed since it was published; raise its version$' <<< "$ERR")"
check "S7b names the build failure" 1 "$(grep -c '^publish-extensions: media failed to build$' <<< "$ERR")"
check "S7b code is published" 1.0.1 "$(published_index | jq -r '.extensions[] | select(.id == "code") | .version')"

# S8: a cancel after an archive, before its index.
new_fixture s8
FAKE_CUT_AFTER="POST upload figcraft$ARCH" publish || true
check "S8 exit status" 1 "$RC"
check "S8 index lists code and deckcraft" "code deckcraft" "$(index_names)"
rm -f "$STATE/cut"
publish
check "S8 rerun exit status" 0 "$RC"
check "S8 rerun uploads no earlier archive" 0 "$(grep -c -E '^POST upload (code|deckcraft|figcraft)-' <<< "$LOG" || true)"
check "S8 rerun deletes no archive" 0 "$(grep -c '^DELETE asset .*tar.gz' <<< "$LOG" || true)"
asset=$(jq -r --arg n "figcraft$ARCH" '[.assets[] | select(.name == $n) | .id][0]' "$STATE/release.json")
check "S8 figcraft sha256 and size from the uploaded asset" "$(shasum -a 256 "$STATE/assets/$asset" | cut -d' ' -f1) $(wc -c < "$STATE/assets/$asset" | tr -d ' ')" \
  "$(published_index | jq -r '.extensions[] | select(.id == "figcraft") | .platforms["macos-arm64"] | "\(.sha256) \(.size)"')"
check "S8 rerun has nine entries" 9 "$(published_index | jq '.extensions | length')"

# S9: a cancel between the delete and the rename.
new_fixture s9
FAKE_CUT_AFTER="DELETE asset index.json" FAKE_CUT_COUNT=2 publish || true
check "S9 exit status" 1 "$RC"
check "S9 no index.json" 0 "$(jq '[.assets[] | select(.name == "index.json")] | length' "$STATE/release.json")"
check "S9 index.json.new is uploaded" uploaded "$(jq -r '.assets[] | select(.name == "index.json.new") | .state' "$STATE/release.json")"
rm -f "$STATE/cut"
publish
check "S9 rerun exit status" 0 "$RC"
check "S9 rerun first write is the rename" "PATCH asset index.json.new -> index.json" "$(writes | sed -n 1p)"
check "S9 rerun uploads no archive twice" 0 "$(grep -c -E '^POST upload (code|deckcraft|figcraft)-' <<< "$LOG" || true)"
check "S9 rerun has nine entries" 9 "$(published_index | jq '.extensions | length')"

# S10: the state S9 leaves, and an extension changed without a bump.
new_fixture s10
FAKE_CUT_AFTER="DELETE asset index.json" FAKE_CUT_COUNT=2 publish || true
rm -f "$STATE/cut"
publish --dry-run
check "S10 dry run exit status" 0 "$RC"
check "S10 dry run writes nothing" "" "$(writes)"
check "S10 dry run lists the rest from index.json.new" "to publish: gridcraft html markdown media pdfcraft wordcraft" "$(grep '^to publish' <<< "$OUT")"
echo "changed" >> "$REPO/extensions/code/main.rs"
commit "change code"
publish --dry-run
check "S10 dry run with a failed check exits 1" 1 "$RC"
check "S10 dry run with a failed check writes nothing" "" "$(writes)"
publish
check "S10 exit status" 1 "$RC"
check "S10 names the extension" 1 "$(grep -c '^publish-extensions: code 1.0.0 changed since it was published; raise its version$' <<< "$ERR")"
check "S10 first write is the rename" "PATCH asset index.json.new -> index.json" "$(writes | sed -n 1p)"
check "S10 the other extensions are published too" "deckcraft figcraft gridcraft html markdown media pdfcraft wordcraft" "$(index_names | tr ' ' '\n' | grep -v '^code$' | tr '\n' ' ' | sed 's/ $//')"
check "S10 code is not built" 0 "$(grep -c '^code$' "$STATE/package.log" || true)"
check "S10 index.json is back" 1 "$(jq '[.assets[] | select(.name == "index.json")] | length' "$STATE/release.json")"

# S11: a cancel after index.json.new, before the delete.
new_fixture s11
FAKE_CUT_AFTER="POST upload index.json.new" FAKE_CUT_COUNT=3 publish || true
check "S11 exit status" 1 "$RC"
rm -f "$STATE/cut"
publish
check "S11 rerun exit status" 0 "$RC"
check "S11 rerun deletes the leftover first" "DELETE asset index.json.new" "$(writes | sed -n 1p)"
check "S11 rerun does not upload figcraft again" 0 "$(grep -c "^POST upload figcraft-" <<< "$LOG" || true)"
check "S11 rerun has nine entries" 9 "$(published_index | jq '.extensions | length')"

# S12: unfinished uploads.
new_fixture s12
publish
printf '{"id":"pdfcraft","version":"2.0.0",%s}\n' "$EXE" > "$REPO/extensions/pdfcraft/margin-extension.json"
commit "bump pdfcraft"
inject "pdfcraft-2.0.0-macos-arm64.tar.gz" 900 open "half"
publish
check "S12 exit status" 0 "$RC"
check "S12 deletes the unfinished archive" "DELETE asset pdfcraft-2.0.0-macos-arm64.tar.gz" "$(grep '^DELETE asset .*tar.gz' <<< "$LOG")"
check "S12 uploads it again" 1 "$(grep -c '^POST upload pdfcraft-2.0.0-macos-arm64.tar.gz' <<< "$LOG")"
asset=$(jq -r '[.assets[] | select(.name == "pdfcraft-2.0.0-macos-arm64.tar.gz") | .id][0]' "$STATE/release.json")
check "S12 sha256 and size match the new upload" "$(shasum -a 256 "$STATE/assets/$asset" | cut -d' ' -f1) $(wc -c < "$STATE/assets/$asset" | tr -d ' ')" \
  "$(published_index | jq -r '.extensions[] | select(.id == "pdfcraft") | .platforms["macos-arm64"] | "\(.sha256) \(.size)"')"
new_fixture s12b
echo '{"id":7,"assets":[]}' > "$STATE/release.json"
inject "index.json.new" 901 open "{"
publish
check "S12 open index.json.new, no index.json: exit status" 0 "$RC"
check "S12 deletes it first" "DELETE asset index.json.new" "$(writes | sed -n 1p)"
check "S12 starts from an empty index" 9 "$(published_index | jq '.extensions | length')"

# S13: the rename fails twice and then works, or never works.
new_fixture s13
FAKE_PATCH_FAILS=2 publish
check "S13 exit status" 0 "$RC"
check "S13 three rename tries for the first swap" 3 "$(grep -c '^PATCH asset index.json.new -> index.json' <<< "$(head -n 7 <<< "$LOG")")"
check "S13 index is in place" 9 "$(published_index | jq '.extensions | length')"
new_fixture s13b
FAKE_PATCH_FAILS=99 publish
check "S13 exit status when it never works" 1 "$RC"
check "S13 gives up after 3 tries" 3 "$(grep -c '^PATCH asset index.json.new -> index.json' <<< "$LOG")"

# A leftover index.json.new from a failed run is replaced.
new_fixture stale
publish
printf '{"id":"code","version":"1.0.1",%s}\n' "$EXE" > "$REPO/extensions/code/margin-extension.json"
commit "bump code"
jq '.assets += [{id: 901, name: "index.json.new", size: 3, state: "uploaded"}]' "$STATE/release.json" > "$STATE/release.tmp"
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

# --- windows-x64: a surface extension version goes up with every platform whose folder is set, or not at all.
SURFACE="deckcraft figcraft gridcraft pdfcraft wordcraft"
# win_archives <dir> <version> <name>...: a stand-in for what the Windows job uploads.
win_archives() {
  local dir=$1 version=$2 n
  shift 2
  rm -rf "$dir"
  mkdir -p "$dir/publish-x"
  for n in "$@"; do echo "windows build of $n $version" > "$dir/publish-x/$n-$version-windows-x64.tar.gz"; done
}
platforms_of() { # ids: "id:platform,platform" of the listed ids, from the published index
  published_index | jq -r --argjson ids "$(printf '%s\n' "$@" | jq -R . | jq -s .)" \
    '[.extensions[] | select(.id | IN($ids[])) | "\(.id):\(.platforms | keys | join(","))"] | join(" ")'
}

# W1: first publish with a Windows folder. Surface extensions get both platforms, the others one.
new_fixture w1
win_archives "$TMP/win-w1" 1.0.0 $SURFACE
WIN=$TMP/win-w1 publish
check "W1 exit status" 0 "$RC"
check "W1 five windows uploads" 5 "$(grep -c '^POST upload .*-windows-x64.tar.gz' <<< "$LOG")"
check "W1 nine macOS uploads" 9 "$(grep -c '^POST upload .*-macos-arm64.tar.gz' <<< "$LOG")"
check "W1 surface entries list both" "deckcraft:macos-arm64,windows-x64 figcraft:macos-arm64,windows-x64 gridcraft:macos-arm64,windows-x64 pdfcraft:macos-arm64,windows-x64 wordcraft:macos-arm64,windows-x64" \
  "$(platforms_of $SURFACE)"
check "W1 the others stay one platform" "code:macos-arm64 html:macos-arm64 markdown:macos-arm64 media:macos-arm64" \
  "$(platforms_of code html markdown media)"
asset=$(jq -r '[.assets[] | select(.name == "gridcraft-1.0.0-windows-x64.tar.gz") | .id][0]' "$STATE/release.json")
check "W1 windows sha256 and size" "$(shasum -a 256 "$STATE/assets/$asset" | cut -d' ' -f1) $(wc -c < "$STATE/assets/$asset" | tr -d ' ')" \
  "$(published_index | jq -r '.extensions[] | select(.id == "gridcraft") | .platforms["windows-x64"] | "\(.sha256) \(.size)"')"

# W2: a new version without its Windows archive is not published at all. The others still go out.
new_fixture w2
win_archives "$TMP/win-w2" 1.0.0 $SURFACE
WIN=$TMP/win-w2 publish
printf '{"id":"gridcraft","version":"1.1.0",%s}\n' "$EXE" > "$REPO/extensions/gridcraft/margin-extension.json"
printf '{"id":"code","type":"component","version":"1.0.1"}\n' > "$REPO/extensions/code/margin-extension.json"
commit "bump gridcraft and code"
win_archives "$TMP/win-w2b" 1.0.0 $SURFACE
WIN=$TMP/win-w2b publish
check "W2 exit status" 1 "$RC"
check "W2 names the extension" "publish-extensions: gridcraft 1.1.0 has no windows-x64 archive; a version is published with all platforms or not at all" "$(grep 'has no windows-x64' <<< "$ERR")"
check "W2 nothing of gridcraft 1.1.0 goes up" 0 "$(grep -c '^POST upload gridcraft-1.1.0' <<< "$LOG" || true)"
check "W2 code still goes up" 1 "$(grep -c '^POST upload code-1.0.1-macos-arm64.tar.gz' <<< "$LOG")"
check "W2 index still has gridcraft 1.0.0" 1.0.0 "$(published_index | jq -r '.extensions[] | select(.id == "gridcraft") | .version')"
# With the archive, both platforms go up and the old version's archives stay.
win_archives "$TMP/win-w2c" 1.1.0 gridcraft
WIN=$TMP/win-w2c publish
check "W2 with the archive: exit status" 0 "$RC"
check "W2 with the archive: both gridcraft uploads" "POST upload gridcraft-1.1.0-macos-arm64.tar.gz
POST upload gridcraft-1.1.0-windows-x64.tar.gz" "$(grep '^POST upload gridcraft' <<< "$LOG")"
check "W2 old windows archive stays" 1 "$(jq '[.assets[] | select(.name == "gridcraft-1.0.0-windows-x64.tar.gz")] | length' "$STATE/release.json")"
check "W2 the entry lists both" "gridcraft:macos-arm64,windows-x64" "$(platforms_of gridcraft)"

# W3: versions published without Windows get it added, and nothing already published is replaced.
new_fixture w3
publish
index_before=$(published_index)
win_archives "$TMP/win-w3" 1.0.0 $SURFACE
WIN=$TMP/win-w3 publish
check "W3 exit status" 0 "$RC"
check "W3 only the five windows archives go up" "$(for n in $SURFACE; do echo "POST upload $n-1.0.0-windows-x64.tar.gz"; done)" "$(grep '^POST upload .*tar.gz' <<< "$LOG")"
check "W3 no archive deleted" 0 "$(grep -c '^DELETE asset .*tar.gz' <<< "$LOG" || true)"
check "W3 macOS entries are unchanged" "$(jq -c '[.extensions[] | {id, version, source, mac: .platforms["macos-arm64"]}]' <<< "$index_before")" \
  "$(published_index | jq -c '[.extensions[] | {id, version, source, mac: .platforms["macos-arm64"]}]')"
check "W3 surface entries now list windows-x64" 5 "$(published_index | jq '[.extensions[] | select(.platforms["windows-x64"].url != null)] | length')"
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

# --- linux-x64 next to windows-x64: a version goes up with all three platforms or not at all.
# arch_files <dir> <platform> <version> <name>...: a stand-in for what a platform's job uploads.
arch_files() {
  local dir=$1 platform=$2 version=$3 n
  shift 3
  mkdir -p "$dir/publish-x"
  for n in "$@"; do echo "$platform build of $n $version" > "$dir/publish-x/$n-$version-$platform.tar.gz"; done
}
# publish3 <windows dir> <linux dir> [args]: publish with both folders set.
publish3() {
  local w=$1 l=$2
  shift 2
  LIN=$l WIN=$w publish "$@"
}
# L1: first publish with both folders. Surface entries list all three platforms.
new_fixture l1
rm -rf "$TMP/l1w" "$TMP/l1l"
arch_files "$TMP/l1w" windows-x64 1.0.0 $SURFACE
arch_files "$TMP/l1l" linux-x64 1.0.0 $SURFACE
publish3 "$TMP/l1w" "$TMP/l1l"
check "L1 exit status" 0 "$RC"
check "L1 five linux uploads" 5 "$(grep -c '^POST upload .*-linux-x64.tar.gz' <<< "$LOG")"
check "L1 surface entries list all three" "deckcraft:linux-x64,macos-arm64,windows-x64 figcraft:linux-x64,macos-arm64,windows-x64 gridcraft:linux-x64,macos-arm64,windows-x64 pdfcraft:linux-x64,macos-arm64,windows-x64 wordcraft:linux-x64,macos-arm64,windows-x64" \
  "$(platforms_of $SURFACE)"
check "L1 the others stay one platform" "code:macos-arm64 html:macos-arm64 markdown:macos-arm64 media:macos-arm64" "$(platforms_of code html markdown media)"
asset=$(jq -r '[.assets[] | select(.name == "gridcraft-1.0.0-linux-x64.tar.gz") | .id][0]' "$STATE/release.json")
check "L1 linux sha256 and size" "$(shasum -a 256 "$STATE/assets/$asset" | cut -d' ' -f1) $(wc -c < "$STATE/assets/$asset" | tr -d ' ')" \
  "$(published_index | jq -r '.extensions[] | select(.id == "gridcraft") | .platforms["linux-x64"] | "\(.sha256) \(.size)"')"

# L2: a new version with Windows but without Linux is not published. With both it is.
arch_files "$TMP/l1w" windows-x64 1.1.0 gridcraft
printf '{"id":"gridcraft","version":"1.1.0",%s}\n' "$EXE" > "$REPO/extensions/gridcraft/margin-extension.json"
commit "bump gridcraft"
publish3 "$TMP/l1w" "$TMP/l1l"
check "L2 exit status" 1 "$RC"
check "L2 names the missing platform" "publish-extensions: gridcraft 1.1.0 has no linux-x64 archive; a version is published with all platforms or not at all" "$(grep 'has no linux-x64' <<< "$ERR")"
check "L2 nothing of gridcraft 1.1.0 goes up" 0 "$(grep -c '^POST upload gridcraft-1.1.0' <<< "$LOG" || true)"
arch_files "$TMP/l1l" linux-x64 1.1.0 gridcraft
publish3 "$TMP/l1w" "$TMP/l1l"
check "L2 with all three: exit status" 0 "$RC"
check "L2 with all three: three uploads" "POST upload gridcraft-1.1.0-linux-x64.tar.gz
POST upload gridcraft-1.1.0-macos-arm64.tar.gz
POST upload gridcraft-1.1.0-windows-x64.tar.gz" "$(grep '^POST upload gridcraft' <<< "$LOG" | LC_ALL=C sort)"
check "L2 old linux archive stays" 1 "$(jq '[.assets[] | select(.name == "gridcraft-1.0.0-linux-x64.tar.gz")] | length' "$STATE/release.json")"

# L3: backfill. Versions published with macOS and Windows get linux-x64 added, nothing is replaced.
new_fixture l3
rm -rf "$TMP/l3w" "$TMP/l3l"
arch_files "$TMP/l3w" windows-x64 1.0.0 $SURFACE
WIN=$TMP/l3w publish
index_before=$(published_index)
arch_files "$TMP/l3l" linux-x64 1.0.0 $SURFACE
publish3 "$TMP/l3w" "$TMP/l3l" --dry-run
check "L3 dry run says what it adds" "to add linux-x64: $SURFACE" "$(grep '^to add' <<< "$OUT")"
check "L3 dry run writes nothing" "" "$(writes)"
publish3 "$TMP/l3w" "$TMP/l3l"
check "L3 exit status" 0 "$RC"
check "L3 only the five linux archives go up" "$(for n in $SURFACE; do echo "POST upload $n-1.0.0-linux-x64.tar.gz"; done)" "$(grep '^POST upload .*tar.gz' <<< "$LOG")"
check "L3 no archive deleted" 0 "$(grep -c '^DELETE asset .*tar.gz' <<< "$LOG" || true)"
check "L3 other platforms unchanged" "$(jq -c '[.extensions[] | {id, version, source, mac: .platforms["macos-arm64"], win: .platforms["windows-x64"]}]' <<< "$index_before")" \
  "$(published_index | jq -c '[.extensions[] | {id, version, source, mac: .platforms["macos-arm64"], win: .platforms["windows-x64"]}]')"
check "L3 surface entries list linux-x64" 5 "$(published_index | jq '[.extensions[] | select(.platforms["linux-x64"].url != null)] | length')"
publish3 "$TMP/l3w" "$TMP/l3l"
check "L3 second run: nothing to publish" "nothing to publish" "$(grep nothing <<< "$OUT")"

# L4: a published version whose linux archive is not ready is left alone, with a note.
new_fixture l4
rm -rf "$TMP/l4l"
publish
arch_files "$TMP/l4l" linux-x64 1.0.0 deckcraft figcraft gridcraft pdfcraft
LIN=$TMP/l4l publish
check "L4 exit status" 0 "$RC"
check "L4 wordcraft is reported" "publish-extensions: wordcraft 1.0.0 has no linux-x64 archive yet; not added" "$ERR"
check "L4 four linux uploads" 4 "$(grep -c '^POST upload .*-linux-x64.tar.gz' <<< "$LOG")"

# L5: a surface extension whose manifest names only a macos-arm64 executable is published with that
# platform alone and needs no Windows or Linux archive. The others still need all three.
new_fixture l5
rm -rf "$TMP/l5w" "$TMP/l5l"
printf '{"id":"wordcraft","version":"1.0.0","contributes":{"fileEditors":[{"executable":{"macos-arm64":"bin/x"}}]}}\n' > "$REPO/extensions/wordcraft/margin-extension.json"
commit "wordcraft is macOS only"
arch_files "$TMP/l5w" windows-x64 1.0.0 deckcraft figcraft gridcraft pdfcraft
arch_files "$TMP/l5l" linux-x64 1.0.0 deckcraft figcraft gridcraft pdfcraft
publish3 "$TMP/l5w" "$TMP/l5l"
check "L5 exit status" 0 "$RC"
check "L5 the macOS-only extension lists one platform" "wordcraft:macos-arm64" "$(platforms_of wordcraft)"
check "L5 the others list all three" "deckcraft:linux-x64,macos-arm64,windows-x64 figcraft:linux-x64,macos-arm64,windows-x64 gridcraft:linux-x64,macos-arm64,windows-x64 pdfcraft:linux-x64,macos-arm64,windows-x64" \
  "$(platforms_of deckcraft figcraft gridcraft pdfcraft)"

# Signing: the packager gets SIGN_IDENTITY and SIGN_KEYCHAIN as the job sets them, and without them
# they stay unset, so the packager signs ad hoc.
new_fixture sg
: > "$STATE/sign.log"
SIGN_IDENTITY=0123ABCD SIGN_KEYCHAIN=/tmp/margin-test.keychain-db publish
check "SG exit status" 0 "$RC"
check "SG the packager of every surface extension got the identity and the keychain" \
  "deckcraft identity=0123ABCD keychain=/tmp/margin-test.keychain-db
figcraft identity=0123ABCD keychain=/tmp/margin-test.keychain-db
gridcraft identity=0123ABCD keychain=/tmp/margin-test.keychain-db
pdfcraft identity=0123ABCD keychain=/tmp/margin-test.keychain-db
wordcraft identity=0123ABCD keychain=/tmp/margin-test.keychain-db" \
  "$(grep -E '^(deck|fig|grid|pdf|word)craft ' "$STATE/sign.log")"
new_fixture sg2
: > "$STATE/sign.log"
publish
check "SG without the variables the packager sees none" "deckcraft identity=unset keychain=unset" "$(grep '^deckcraft ' "$STATE/sign.log")"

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
