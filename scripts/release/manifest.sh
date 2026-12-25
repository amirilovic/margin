#!/usr/bin/env bash
# Writes the inner update manifest for a release to stdout, as compact JSON with the keys in a
# fixed order and no trailing newline. sign.sh signs it.
#
# Usage: scripts/release/manifest.sh <folder with the zips and their .sha256 files> <version> <notes file>
#
# Every platform in scripts/release/platforms needs its zip and its .sha256 file, in the folder or
# one level down. The size and hash come from the zip itself, and the hash must equal the one in
# the .sha256 file. The notes are cut at 4000 characters.
#
# Environment: GITHUB_REPOSITORY (owner/name), RELEASE_PLATFORMS (another platforms file, for tests).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=scripts/release/lib.sh
. "$HERE/lib.sh"
DIR=${1:?usage: manifest.sh <folder> <version> <notes file>}
VERSION=${2:?usage: manifest.sh <folder> <version> <notes file>}
NOTES=${3:?usage: manifest.sh <folder> <version> <notes file>}
REPO=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
die() {
  echo "manifest: $*" >&2
  exit 1
}
[ -f "$NOTES" ] || die "$NOTES is missing"
BASE=https://github.com/$REPO/releases

find_one() { # file name
  local found
  found=$(find "$DIR" -maxdepth 2 -type f -name "$1")
  [ -n "$found" ] || die "$1 is missing in $DIR"
  [ "$(printf '%s\n' "$found" | wc -l)" -eq 1 ] || die "$1 is in $DIR more than once"
  printf '%s\n' "$found"
}

rows=$(platform_rows)
[ -n "$rows" ] || die "$(platforms_file) lists no platform"
platforms='{}'
while IFS=$'\t' read -r id asset _; do
  name=$(platform_asset "$asset" "$VERSION")
  zip=$(find_one "$name")
  sumfile=$(find_one "$name.sha256")
  want=$(awk '{ print $1; exit }' "$sumfile")
  have=$(sha256 "$zip")
  [ "$want" = "$have" ] || die "$name.sha256 says $want, but the file hashes to $have"
  size=$(wc -c < "$zip" | tr -d '[:space:]')
  platforms=$(jq -c --arg id "$id" --arg url "$BASE/download/v$VERSION/$name" --argjson size "$size" --arg sha "$have" \
    '. + {($id): {url: $url, size: $size, sha256: $sha}}' <<< "$platforms")
done <<< "$rows"

# jq slices a string by characters. Trailing newlines of the file are dropped.
jq -j -c -n --arg version "$VERSION" --rawfile notes "$NOTES" --arg release_url "$BASE/tag/v$VERSION" --argjson platforms "$platforms" \
  '{version: $version, notes: ($notes | rtrimstr("\n") | .[:4000]), release_url: $release_url, platforms: $platforms}'
