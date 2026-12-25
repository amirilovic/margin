#!/usr/bin/env bash
# Creates the draft GitHub release for the tag that started the run. It never publishes: the
# release stays a draft until a person publishes it.
#
# Usage: scripts/release/create.sh <folder with the zips and their .sha256 files>
#
# Every platform in scripts/release/platforms needs its zip and its .sha256. The files may be in
# the folder or one level down, where `gh run download --pattern` puts them.
#
# Environment: GITHUB_REF_NAME (the tag), GITHUB_REPOSITORY, GH_TOKEN (contents: write),
# RELEASE_PLATFORMS (another platforms file, for tests).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=scripts/release/lib.sh
. "$HERE/lib.sh"
DIR=${1:?usage: create.sh <folder>}
TAG=${GITHUB_REF_NAME:?GITHUB_REF_NAME is not set}
REPO=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
VERSION=${TAG#v}

# find_one <file name>: prints the path of the one file with that name.
find_one() {
  local found
  found=$(find "$DIR" -maxdepth 2 -type f -name "$1")
  if [ -z "$found" ]; then
    echo "release: $1 is missing in $DIR" >&2
    return 1
  fi
  if [ "$(printf '%s\n' "$found" | wc -l)" -ne 1 ]; then
    echo "release: $1 is in $DIR more than once" >&2
    return 1
  fi
  printf '%s\n' "$found"
}

rows=$(platform_rows)
files=()
while IFS=$'\t' read -r _ asset _; do
  name=$(platform_asset "$asset" "$VERSION")
  zip=$(find_one "$name")
  sum=$(find_one "$name.sha256")
  files+=("$zip" "$sum")
done <<< "$rows"
[ ${#files[@]} -gt 0 ] || { echo "release: $(platforms_file) lists no platform" >&2; exit 1; }

notes=$(mktemp)
trap 'rm -f -- "$notes"' EXIT
"$HERE/notes.sh" "$VERSION" "$DIR" > "$notes"
extra=()
if [[ $VERSION == *-* ]]; then extra+=(--prerelease); fi
gh release create "$TAG" --repo "$REPO" --draft --verify-tag --title "Margin $VERSION" \
  --notes-file "$notes" --generate-notes ${extra[@]+"${extra[@]}"} \
  "${files[@]}"
