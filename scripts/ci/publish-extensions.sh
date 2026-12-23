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
#
# Rules are in scripts/ci/README.md. Everything is decided before anything is built or uploaded,
# so a failed check writes nothing. New archives go up first and index.json last. An archive that
# is already published is never replaced or deleted.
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

index=$WORK/index.json
echo '{"catalogVersion":1,"extensions":[]}' > "$index"
old_index_id=""
if [ $release_exists = 1 ]; then
  old_index_id=$(jq -r '[.assets[] | select(.name == "index.json") | .id][0] // empty' "$release")
  if [ -n "$old_index_id" ]; then
    call "downloading index.json" GET "$API/releases/assets/$old_index_id" "$index" - - application/octet-stream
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

# --- Create the release.
if [ $release_exists = 0 ]; then
  body=$(tmp)
  jq -n --arg sha "$SHA" --arg notes "$NOTES" \
    '{tag_name: "extensions", target_commitish: $sha, name: "Extensions", body: $notes, prerelease: true, make_latest: "false"}' > "$body"
  call "creating the release" POST "$API/releases" "$release" "$body" application/json
fi
release_id=$(jq -r .id "$release")
[ -n "$release_id" ] && [ "$release_id" != null ] || die "the release has no id"

# --- Package into a folder that starts with the published index.json.
catalog=$WORK/catalog
mkdir -p "$catalog"
cp "$index" "$catalog/index.json"
for name in "${to_publish[@]}"; do
  (
    # shellcheck disable=SC1091
    . scripts/ci/env.sh "ext-$name"
    export CATALOG_DIR=$catalog
    # shellcheck disable=SC2086
    $BUILDSLOT "$PACKAGE" "$name"
  )
done

# --- Upload the new archives, then fix up each entry.
for name in "${to_publish[@]}"; do
  id=$(git show "HEAD:extensions/$name/margin-extension.json" | jq -r .id)
  source=$(fingerprint "$name")
  entry=$(jq -c --arg id "$id" '[.extensions[] | select(.id == $id)][0]' "$catalog/index.json")
  while IFS= read -r platform; do
    archive=$(jq -r --arg p "$platform" '.platforms[$p].url' <<< "$entry")
    existing=$(jq -r --arg n "$archive" '[.assets[] | select(.name == $n) | .id][0] // empty' "$release")
    if [ -n "$existing" ]; then
      # An earlier run uploaded it and failed before index.json. Keep that file, never replace it.
      echo "$archive is already uploaded; using it"
      file=$(tmp)
      call "downloading $archive" GET "$API/releases/assets/$existing" "$file" - - application/octet-stream
    else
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
    "$catalog/index.json" > "$catalog/index.json.tmp"
  mv "$catalog/index.json.tmp" "$catalog/index.json"
done

# --- index.json last: upload as index.json.new, delete the old one, rename.
jq -e . "$catalog/index.json" >/dev/null || die "the new index.json is not valid"
# A leftover from an earlier failed run would answer 422.
stale=$(jq -r '[.assets[] | select(.name == "index.json.new") | .id][0] // empty' "$release")
if [ -n "$stale" ]; then
  call "deleting the stale index.json.new" DELETE "$API/releases/assets/$stale" "$(tmp)"
fi
reply=$(tmp)
call "uploading index.json.new" POST "$UPLOADS/releases/$release_id/assets?name=index.json.new" "$reply" "$catalog/index.json" application/json
new_id=$(jq -r .id "$reply")
if [ -n "$old_index_id" ]; then
  call "deleting the old index.json" DELETE "$API/releases/assets/$old_index_id" "$(tmp)"
fi
body=$(tmp)
echo '{"name":"index.json"}' > "$body"
call "renaming index.json.new" PATCH "$API/releases/assets/$new_id" "$(tmp)" "$body" application/json
echo "published: ${to_publish[*]}"
