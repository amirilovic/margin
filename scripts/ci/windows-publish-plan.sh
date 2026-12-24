#!/usr/bin/env bash
# Decides whether the publish run on main has to build the windows-x64 archive of one surface
# extension: scripts/ci/windows-publish-plan.sh <name>. It builds unless the published index.json
# already lists this version with a windows-x64 archive. With GITHUB_OUTPUT set it writes
# build=true or build=false. Needs curl and jq only. The release is public, so no token is used.
set -euo pipefail
NAME=${1:?usage: windows-publish-plan.sh <name>}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
REPO=${GITHUB_REPOSITORY:-amirilovic/margin}
URL=${CATALOG_URL:-https://github.com/$REPO/releases/download/extensions/index.json}

manifest=$ROOT/extensions/$NAME/margin-extension.json
[ -f "$manifest" ] || { echo "no extension $NAME" >&2; exit 2; }
id=$(jq -r .id "$manifest")
version=$(jq -r .version "$manifest")

build=true
if index=$(curl -fsSL "$URL" 2>/dev/null); then
  have=$(jq -r --arg id "$id" --arg v "$version" \
    '[.extensions[] | select(.id == $id and .version == $v and (.platforms["windows-x64"].url // "") != "")] | length' <<< "$index")
  [ "$have" = 0 ] || build=false
fi
echo "windows-publish-plan: $id $version build=$build"
[ -z "${GITHUB_OUTPUT:-}" ] || echo "build=$build" >> "$GITHUB_OUTPUT"
