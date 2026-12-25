#!/usr/bin/env bash
# Creates the draft GitHub release for the tag that started the run. It never publishes: the
# release stays a draft until a person publishes it.
#
# Usage: scripts/release/create.sh <folder with the zip and its .sha256>
#
# Environment: GITHUB_REF_NAME (the tag), GITHUB_REPOSITORY, GH_TOKEN (contents: write).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
DIR=${1:?usage: create.sh <folder>}
TAG=${GITHUB_REF_NAME:?GITHUB_REF_NAME is not set}
REPO=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
VERSION=${TAG#v}
ZIP=Margin-$VERSION-macos-arm64.zip
[ -f "$DIR/$ZIP" ] || {
  echo "release: $DIR/$ZIP is missing" >&2
  exit 1
}
[ -f "$DIR/$ZIP.sha256" ] || {
  echo "release: $DIR/$ZIP.sha256 is missing" >&2
  exit 1
}
notes=$(mktemp)
trap 'rm -f -- "$notes"' EXIT
"$HERE/notes.sh" "$VERSION" "$ZIP" "$DIR/$ZIP.sha256" > "$notes"
extra=()
if [[ $VERSION == *-* ]]; then extra+=(--prerelease); fi
gh release create "$TAG" --repo "$REPO" --draft --verify-tag --title "Margin $VERSION" \
  --notes-file "$notes" --generate-notes ${extra[@]+"${extra[@]}"} \
  "$DIR/$ZIP" "$DIR/$ZIP.sha256"
