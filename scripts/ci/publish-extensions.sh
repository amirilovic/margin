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
#   WINDOWS_DIR         a folder (searched recursively) with the windows-x64 archives built from the same
#                       commit, named <id>-<version>-windows-x64.tar.gz. When it is set, a new version
#                       is published with macos-arm64 and windows-x64 or not at all, and a published
#                       version that lacks windows-x64 gets that archive added. Unset: macos-arm64 only.
#   PUBLISH_HTTP        replaces curl (used by the tests). Called as
#                       `$PUBLISH_HTTP <method> <url> <out> <body-file|-> <content-type|-> <accept|->`,
#                       it writes the response body to <out> and prints the HTTP status.
#
# Rules are in scripts/ci/README.md. Everything is decided before anything is built or uploaded,
# so a failed check writes nothing. New archives go up first and index.json last. An archive that
# is already published is never replaced or deleted; only a platform it lacks is added.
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

# The windows-x64 archive of <id> <version> in $WINDOWS_DIR, or nothing.
windows_archive() {
  [ -n "${WINDOWS_DIR:-}" ] || return 0
  find "$WINDOWS_DIR" -type f -name "$1-$2-windows-x64.tar.gz" 2>/dev/null | LC_ALL=C sort | head -n 1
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
to_add=()
failures=()
while IFS= read -r path; do
  name=$(basename "$(dirname "$path")")
  manifest=$(git show "HEAD:$path")
  id=$(jq -r .id <<< "$manifest")
  version=$(jq -r .version <<< "$manifest")
  source=$(fingerprint "$name")
  # Only a surface extension (no "type") is a program with a build per platform.
  surface=$(jq -r 'if has("type") and .type != null then 0 else 1 end' <<< "$manifest")
  need_windows=0
  [ -z "${WINDOWS_DIR:-}" ] || [ "$surface" = 0 ] || need_windows=1
  published=$(jq -c --arg id "$id" '[.extensions[] | select(.id == $id)][0] // empty' "$index")
  if [ -z "$published" ]; then
    to_publish+=("$name")
    [ $need_windows = 0 ] || [ -n "$(windows_archive "$id" "$version")" ] \
      || failures+=("$id $version has no windows-x64 archive; a version is published with both platforms or not at all")
    continue
  fi
  pub_version=$(jq -r .version <<< "$published")
  pub_source=$(jq -r '.source // ""' <<< "$published")
  case $(jq -nr --arg a "$version" --arg b "$pub_version" "$compare") in
    gt)
      to_publish+=("$name")
      [ $need_windows = 0 ] || [ -n "$(windows_archive "$id" "$version")" ] \
        || failures+=("$id $version has no windows-x64 archive; a version is published with both platforms or not at all")
      ;;
    lt) failures+=("$id $version is below the published $pub_version; raise its version") ;;
    eq)
      if [ "$pub_source" != "$source" ]; then
        failures+=("$id $version changed since it was published; raise its version")
      elif [ $need_windows = 1 ] && [ "$(jq -r '.platforms["windows-x64"].url // empty' <<< "$published")" = "" ]; then
        # Same version, same source, and the archive of the second platform is missing: add it.
        if [ -n "$(windows_archive "$id" "$version")" ]; then
          to_add+=("$name")
        else
          echo "publish-extensions: $id $version has no windows-x64 archive yet; not added" >&2
        fi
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
if [ ${#to_publish[@]} -eq 0 ] && [ ${#to_add[@]} -eq 0 ]; then
  echo "nothing to publish"
  exit 0
fi
[ ${#to_publish[@]} -eq 0 ] || echo "to publish: ${to_publish[*]}"
[ ${#to_add[@]} -eq 0 ] || echo "to add windows-x64: ${to_add[*]}"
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
for name in ${to_publish[@]+"${to_publish[@]}"}; do
  (
    # shellcheck disable=SC1091
    . scripts/ci/env.sh "ext-$name"
    export CATALOG_DIR=$catalog
    # shellcheck disable=SC2086
    $BUILDSLOT "$PACKAGE" "$name"
  )
done

# --- Upload the new archives, then fix up each entry.
# upload_platforms <entry> <platform>...: uploads the archive of each platform (an archive that is
# already in the release is kept, never replaced), fills in its sha256 and size, and leaves the
# entry in ENTRY.
ENTRY=""
upload_platforms() {
  local entry=$1 platform archive existing file reply sha size
  shift
  for platform in "$@"; do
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
  done
  ENTRY=$entry
}
put_entry() {
  jq --argjson e "$1" '.extensions = ([.extensions[] | select(.id != $e.id)] + [$e] | sort_by(.id))' \
    "$catalog/index.json" > "$catalog/index.json.tmp"
  mv "$catalog/index.json.tmp" "$catalog/index.json"
}

for name in ${to_publish[@]+"${to_publish[@]}"}; do
  id=$(git show "HEAD:extensions/$name/margin-extension.json" | jq -r .id)
  source=$(fingerprint "$name")
  entry=$(jq -c --arg id "$id" '[.extensions[] | select(.id == $id)][0]' "$catalog/index.json")
  win=""
  [ "$(git show "HEAD:extensions/$name/margin-extension.json" | jq -r '.type // "surface"')" != surface ] \
    || win=$(windows_archive "$id" "$(jq -r .version <<< "$entry")")
  if [ -n "$win" ]; then
    cp "$win" "$catalog/$(basename "$win")"
    entry=$(jq -c --arg u "$(basename "$win")" '.platforms["windows-x64"] = {url: $u, sha256: "", size: 0}' <<< "$entry")
  fi
  platforms=()
  while IFS= read -r platform; do platforms+=("$platform"); done < <(jq -r '.platforms | keys[]' <<< "$entry")
  upload_platforms "$entry" "${platforms[@]}"
  put_entry "$(jq -c --arg s "$source" '.source = $s' <<< "$ENTRY")"
done

# A published version that lacks windows-x64: only that archive goes up, and its entry keeps the
# other platforms as they are.
for name in ${to_add[@]+"${to_add[@]}"}; do
  id=$(git show "HEAD:extensions/$name/margin-extension.json" | jq -r .id)
  entry=$(jq -c --arg id "$id" '[.extensions[] | select(.id == $id)][0]' "$catalog/index.json")
  win=$(windows_archive "$id" "$(jq -r .version <<< "$entry")")
  cp "$win" "$catalog/$(basename "$win")"
  entry=$(jq -c --arg u "$(basename "$win")" '.platforms["windows-x64"] = {url: $u, sha256: "", size: 0}' <<< "$entry")
  upload_platforms "$entry" windows-x64
  put_entry "$ENTRY"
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
echo "published: ${to_publish[*]-} ${to_add[*]+added windows-x64: ${to_add[*]}}"
