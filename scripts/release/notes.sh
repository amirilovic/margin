#!/usr/bin/env bash
# Writes the release notes file: the install text and the sha256. `gh release create
# --generate-notes` appends GitHub's generated notes after it.
#
# Usage: scripts/release/notes.sh <version> <zip name> <sha256 file> > notes.md
set -euo pipefail
VERSION=${1:?usage: notes.sh <version> <zip name> <sha256 file>}
ZIP=${2:?zip name}
SUM=$(awk '{ print $1; exit }' "${3:?sha256 file}")
[ -n "$SUM" ] || {
  echo "notes: $3 holds no hash" >&2
  exit 1
}
cat <<NOTES
Margin $VERSION for macOS on Apple silicon.

## Install

1. Download \`$ZIP\` and unzip it.
2. Move \`Margin.app\` to Applications and open it.
3. macOS asks once whether to open an app downloaded from the internet. Choose Open.

The app is signed with a Developer ID certificate and notarized by Apple.

\`\`\`
sha256  $SUM  $ZIP
\`\`\`

## What changed

NOTES
