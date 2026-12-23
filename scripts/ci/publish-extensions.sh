#!/usr/bin/env bash
# Publish the extensions whose version is not in the `extensions` release yet.
#
# Usage: scripts/ci/publish-extensions.sh [--dry-run]
#
# Environment:
#   GITHUB_TOKEN        token with contents: write (never printed).
#   GITHUB_REPOSITORY   owner/name (default amirilovic/margin).
#   GITHUB_SHA          commit the release tag is created at (default: HEAD).
#   PACKAGE             packager, called as `$PACKAGE <name>` with CATALOG_DIR set (default:
#                       scripts/package-extensions.sh).
#   BUILDSLOT           command prefix for the packager (default: "buildslot --" when buildslot is on PATH, else
#                       empty; an empty value in the environment is kept, as the tests use it).
#   PUBLISH_HTTP        replaces curl (used by the tests). Called as
#                       `$PUBLISH_HTTP <method> <url> <out> <body-file|-> <content-type|-> <accept|->`,
#                       it writes the response body to <out> and prints the HTTP status.
#   PUBLISH_RETRY_SLEEP seconds between the tries of the index rename (default 2; used by the tests).
#
# Rules are in scripts/ci/README.md. Every version check is decided before anything is built or
# uploaded, so a failed check writes nothing. Each extension is then published on its own: build
# it, upload its archives, and replace index.json with one that lists it. A cut run keeps what it
# published, and the next run continues with the rest. An extension that fails to build is named,
# the others still go out, and the run exits 1. An archive that is already published is never
# replaced or deleted, and index.json never names an archive that is not uploaded.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
ROOT=$PWD

TAG=extensions
REPO=${GITHUB_REPOSITORY:-amirilovic/margin}
SHA=${GITHUB_SHA:-$(git rev-parse HEAD)}
PACKAGE=${PACKAGE:-$ROOT/scripts/package-extensions.sh}
if command -v buildslot >/dev/null 2>&1; then
  BUILDSLOT=${BUILDSLOT-buildslot --}
else
  BUILDSLOT=${BUILDSLOT-}
fi
API=https://api.github.com/repos/$REPO
UPLOADS=https://uploads.github.com/repos/$REPO
NOTES="Extension archives and the catalog Margin reads. Published by CI from main."

dry=0
case ${1-} in
  --dry-run) dry=1 ;;
  "") ;;
  *) echo "usage: publish-extensions.sh [--dry-run]" >&2; exit 2 ;;
esac

die() {
  echo "publish-extensions: $*" >&2
  exit 1
}
[ -n "${GITHUB_TOKEN:-}" ] || [ -n "${PUBLISH_HTTP:-}" ] || die "GITHUB_TOKEN is not set"

WORK=$(mktemp -d)
trap 'rm -rf -- "${WORK:?}"' EXIT

# http <method> <url> <out> [body-file] [content-type] [accept]
# Writes the response body to <out>, sets HTTP_STATUS, and returns 1 for a status of 400 or more.
HTTP_STATUS=""
http() {
  local method=$1 url=$2 out=$3 body=${4:--} ctype=${5:--} accept=${6:--}
  if [ -n "${PUBLISH_HTTP:-}" ]; then
    HTTP_STATUS=$("$PUBLISH_HTTP" "$method" "$url" "$out" "$body" "$ctype" "$accept")
  else
    local args=(--fail-with-body --silent --show-error --location --request "$method"
      --header "Authorization: Bearer $GITHUB_TOKEN"
      --header "X-GitHub-Api-Version: 2022-11-28"
      --header "Accept: ${accept/#-/application/vnd.github+json}"
      --output "$out" --write-out '%{http_code}')
    [ "$body" = - ] || args+=(--data-binary "@$body")
    [ "$ctype" = - ] || args+=(--header "Content-Type: $ctype")
    HTTP_STATUS=$(/usr/bin/curl "${args[@]}" "$url") || true
    [ -n "$HTTP_STATUS" ] || HTTP_STATUS=000
  fi
  [ "$HTTP_STATUS" -lt 400 ]
}

# call <what> <method> <url> <out> [body] [ctype] [accept]: http, or die with the status.
call() {
  local what=$1
  shift
  http "$@" || die "$what failed (HTTP $HTTP_STATUS): $(head -c 300 "$3" 2>/dev/null | tr '\n' ' ')"
}

# A fresh file name. It is called inside $(...), so a counter would not survive the subshell.
tmp() {
  mktemp "$WORK/f.XXXXXX"
}

# Hash of the tracked files of one extension at HEAD (modes, blob ids, paths), without Markdown files.
fingerprint() {
  git ls-tree -r HEAD -- "extensions/$1" | grep -v -E '\.md$' | shasum -a 256 | cut -d' ' -f1
}

# --- Read the release and the published index.
release=$WORK/release.json
release_exists=0
if http GET "$API/releases/tags/$TAG" "$release"; then
  release_exists=1
elif [ "$HTTP_STATUS" != 404 ]; then
  die "reading the release failed (HTTP $HTTP_STATUS)"
fi

# The published index is index.json. A run cut between deleting it and renaming index.json.new
# leaves only index.json.new, and if that upload finished (state uploaded) it is the published
# index and gets renamed first. Any other index.json.new is a leftover and gets deleted.
index=$WORK/index.json
echo '{"catalogVersion":1,"extensions":[]}' > "$index"
cur_index_id=""
repair_id=""
stale_new_id=""
if [ $release_exists = 1 ]; then
  cur_index_id=$(jq -r '[.assets[] | select(.name == "index.json") | .id][0] // empty' "$release")
  new_id=$(jq -r '[.assets[] | select(.name == "index.json.new") | .id][0] // empty' "$release")
  new_state=$(jq -r '[.assets[] | select(.name == "index.json.new") | .state][0] // empty' "$release")
  from=$cur_index_id
  if [ -n "$cur_index_id" ]; then
    stale_new_id=$new_id
  elif [ -n "$new_id" ] && [ "$new_state" = uploaded ]; then
    repair_id=$new_id
    from=$new_id
  else
    stale_new_id=$new_id
  fi
  if [ -n "$from" ]; then
    call "downloading the published index" GET "$API/releases/assets/$from" "$index" - - application/octet-stream
    jq -e '.extensions | type == "array"' "$index" >/dev/null || die "the published index.json is not a catalog"
  fi
fi

# --- Decide.
# version_key makes versions comparable: numbers padded to four, then 1 for a release and 0 for a
# pre-release (1.0.0-beta is below 1.0.0), then the pre-release text.
# shellcheck disable=SC2016
compare='
  def key: split("-") as $p
    | [($p[0] | split(".") | map(tonumber? // 0)) as $n | $n + ([0,0,0,0][$n | length:]), (if ($p | length) > 1 then 0 else 1 end), ($p[1:] | join("-"))];
  if ($a | key) == ($b | key) then "eq" elif ($a | key) < ($b | key) then "lt" else "gt" end'

to_publish=()
failures=()
while IFS= read -r path; do
  name=$(basename "$(dirname "$path")")
  manifest=$(git show "HEAD:$path")
  id=$(jq -r .id <<< "$manifest")
  version=$(jq -r .version <<< "$manifest")
  source=$(fingerprint "$name")
  published=$(jq -c --arg id "$id" '[.extensions[] | select(.id == $id)][0] // empty' "$index")
  if [ -z "$published" ]; then
    to_publish+=("$name")
    continue
  fi
  pub_version=$(jq -r .version <<< "$published")
  pub_source=$(jq -r '.source // ""' <<< "$published")
  case $(jq -nr --arg a "$version" --arg b "$pub_version" "$compare") in
    gt) to_publish+=("$name") ;;
    lt) failures+=("$id $version is below the published $pub_version; raise its version") ;;
    eq)
      if [ "$pub_source" != "$source" ]; then
        failures+=("$id $version changed since it was published; raise its version")
      fi
      ;;
  esac
done < <(git ls-tree -r --name-only HEAD -- extensions | grep -E '^extensions/[^/]+/margin-extension\.json$' | LC_ALL=C sort)

# --- Writes. Only rename_index and swap_index touch index.json.
RETRY_SLEEP=${PUBLISH_RETRY_SLEEP:-2}
rename_body=$WORK/rename.json
echo '{"name":"index.json"}' > "$rename_body"
rename_out=$WORK/rename.out

# rename_index <asset id>: renames the asset to index.json, up to 3 tries.
rename_index() {
  local try=1
  while ! http PATCH "$API/releases/assets/$1" "$rename_out" "$rename_body" application/json; do
    [ $try -lt 3 ] || die "renaming index.json.new failed (HTTP $HTTP_STATUS)"
    try=$((try + 1))
    sleep "$RETRY_SLEEP"
  done
}

# A cut between delete and rename leaves no index.json. Put it back before anything else, also when a check failed.
if [ -n "$repair_id" ] && [ $dry = 0 ]; then
  rename_index "$repair_id"
  echo "restored index.json from index.json.new"
  cur_index_id=$repair_id
  repair_id=""
fi

if [ ${#failures[@]} -gt 0 ]; then
  for f in "${failures[@]}"; do echo "publish-extensions: $f" >&2; done
  exit 1
fi

if [ $release_exists = 1 ]; then
  echo "release $TAG exists"
else
  echo "release $TAG is missing"
fi
if [ ${#to_publish[@]} -eq 0 ]; then
  echo "nothing to publish"
  exit 0
fi
echo "to publish: ${to_publish[*]}"
if [ $dry = 1 ]; then
  echo "dry run: nothing written"
  exit 0
fi

# --- Create the release, and clear what an earlier cut run left.
if [ $release_exists = 0 ]; then
  body=$(tmp)
  jq -n --arg sha "$SHA" --arg notes "$NOTES" \
    '{tag_name: "extensions", target_commitish: $sha, name: "Extensions", body: $notes, prerelease: true, make_latest: "false"}' > "$body"
  call "creating the release" POST "$API/releases" "$release" "$body" application/json
fi
release_id=$(jq -r .id "$release")
[ -n "$release_id" ] && [ "$release_id" != null ] || die "the release has no id"
if [ -n "$stale_new_id" ]; then
  call "deleting the stale index.json.new" DELETE "$API/releases/assets/$stale_new_id" "$(tmp)"
fi

# swap_index <index file>: upload it as index.json.new, delete the current index.json, rename.
# Nothing runs between the delete and the rename, so index.json is missing for two requests.
swap_index() {
  local reply new_id
  jq -e . "$1" >/dev/null || die "the new index.json is not valid"
  reply=$(tmp)
  call "uploading index.json.new" POST "$UPLOADS/releases/$release_id/assets?name=index.json.new" "$reply" "$1" application/json
  new_id=$(jq -r .id "$reply")
  if [ -n "$cur_index_id" ]; then
    call "deleting the old index.json" DELETE "$API/releases/assets/$cur_index_id" "$rename_out"
  fi
  rename_index "$new_id"
  cur_index_id=$new_id
}

# --- Publish each extension: build, upload its archives, swap in an index that lists it.
running=$WORK/running.json
cp "$index" "$running"
published_names=()
failed_names=()
for name in "${to_publish[@]}"; do
  catalog=$WORK/catalog-$name
  mkdir -p "$catalog"
  echo '{"catalogVersion":1,"extensions":[]}' > "$catalog/index.json"
  id=$(git show "HEAD:extensions/$name/margin-extension.json" | jq -r .id)
  if ! (
    # shellcheck disable=SC1091
    . scripts/ci/env.sh "ext-$name" || exit 1
    export CATALOG_DIR=$catalog
    # shellcheck disable=SC2086
    $BUILDSLOT "$PACKAGE" "$name"
  ); then
    echo "publish-extensions: $name failed to build" >&2
    failed_names+=("$name")
    continue
  fi
  entry=$(jq -c --arg id "$id" '[.extensions[] | select(.id == $id)][0] // empty' "$catalog/index.json")
  if [ -z "$entry" ]; then
    echo "publish-extensions: $name failed to build" >&2
    failed_names+=("$name")
    continue
  fi
  source=$(fingerprint "$name")
  while IFS= read -r platform; do
    archive=$(jq -r --arg p "$platform" '.platforms[$p].url' <<< "$entry")
    existing=$(jq -r --arg n "$archive" '[.assets[] | select(.name == $n and .state == "uploaded") | .id][0] // empty' "$release")
    if [ -n "$existing" ]; then
      # An earlier run uploaded it and was cut before its index. Keep that file, never replace it.
      echo "$archive is already uploaded; using it"
      file=$(tmp)
      call "downloading $archive" GET "$API/releases/assets/$existing" "$file" - - application/octet-stream
    else
      # An upload that was cut off is not an archive. Remove it so the name is free.
      unfinished=$(jq -r --arg n "$archive" '[.assets[] | select(.name == $n and .state != "uploaded") | .id][0] // empty' "$release")
      if [ -n "$unfinished" ]; then
        call "deleting the unfinished $archive" DELETE "$API/releases/assets/$unfinished" "$(tmp)"
      fi
      file=$catalog/$archive
      [ -f "$file" ] || die "$archive was not built"
      reply=$(tmp)
      call "uploading $archive" POST "$UPLOADS/releases/$release_id/assets?name=${archive//+/%2B}" "$reply" "$file" application/gzip
      echo "uploaded $archive"
    fi
    sha=$(shasum -a 256 "$file" | cut -d' ' -f1)
    size=$(wc -c < "$file" | tr -d ' ')
    entry=$(jq -c --arg p "$platform" --arg sha "$sha" --argjson size "$size" \
      '.platforms[$p].sha256 = $sha | .platforms[$p].size = $size' <<< "$entry")
  done < <(jq -r '.platforms | keys[]' <<< "$entry")
  entry=$(jq -c --arg s "$source" '.source = $s' <<< "$entry")
  jq --argjson e "$entry" '.extensions = ([.extensions[] | select(.id != $e.id)] + [$e] | sort_by(.id))' \
    "$running" > "$running.tmp"
  mv "$running.tmp" "$running"
  swap_index "$running"
  published_names+=("$name")
done

if [ ${#published_names[@]} -gt 0 ]; then
  echo "published: ${published_names[*]}"
fi
if [ ${#failed_names[@]} -gt 0 ]; then
  echo "publish-extensions: failed to build: ${failed_names[*]}" >&2
  exit 1
fi
