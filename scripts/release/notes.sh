#!/usr/bin/env bash
# Writes the release notes file: one install section per platform, then the sha256 of every file.
# `gh release create --generate-notes` appends GitHub's generated notes after it.
#
# Usage: scripts/release/notes.sh <version> <folder with the .sha256 files> > notes.md
#
# The platforms come from scripts/release/platforms (RELEASE_PLATFORMS names another list). The
# install text of a platform is install-<id>.md next to that list, with {file} replaced by the
# zip name.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=scripts/release/lib.sh
. "$HERE/lib.sh"
VERSION=${1:?usage: notes.sh <version> <folder>}
DIR=${2:?folder}
LIST_DIR=$(dirname "$(platforms_file)")

rows=$(platform_rows)
labels=()
body=""
sums=""
while IFS=$'\t' read -r id asset label; do
  name=$(platform_asset "$asset" "$VERSION")
  install=$LIST_DIR/install-$id.md
  [ -f "$install" ] || { echo "notes: $install is missing" >&2; exit 1; }
  sumfile=$(find "$DIR" -maxdepth 2 -type f -name "$name.sha256" | head -1)
  sum=
  [ -z "$sumfile" ] || sum=$(awk '{ print $1; exit }' "$sumfile")
  [ -n "$sum" ] || { echo "notes: no hash for $name in $DIR" >&2; exit 1; }
  text=$(cat "$install")
  labels+=("$label")
  body+=$'## '"$label"$'\n\n'"${text//\{file\}/$name}"$'\n\n'
  sums+="sha256  $sum  $name"$'\n'
done <<< "$rows"
[ ${#labels[@]} -gt 0 ] || { echo "notes: no platform in $(platforms_file)" >&2; exit 1; }

joined=${labels[0]}
for ((i = 1; i < ${#labels[@]}; i++)); do
  if [ "$i" -eq $((${#labels[@]} - 1)) ]; then joined+=" and ${labels[$i]}"; else joined+=", ${labels[$i]}"; fi
done
printf 'Margin %s for %s.\n\n' "$VERSION" "$joined"
printf '%s' "$body"
printf '## Checksums\n\n```\n%s```\n\n## What changed\n\n' "$sums"
