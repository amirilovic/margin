#!/usr/bin/env bash
# Keep a CI cache folder under a size limit: scripts/ci/trim-cache.sh <dir> <limit-GB>
# Over the limit, sweep old build units. Still over, delete the folder.
set -euo pipefail
DIR=${1:?usage: trim-cache.sh <dir> <limit-GB>}
LIMIT=${2:?usage: trim-cache.sh <dir> <limit-GB>}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
[ -d "$DIR" ] || exit 0

size_gb() { du -sk "$1" | awk '{printf "%d", $1 / 1048576}'; }
# A failed size check, sweep or delete must not fail the job it follows.
size=$(size_gb "$DIR") || exit 0
echo "trim-cache: $DIR is ${size} GB, limit $LIMIT GB"
[ "$size" -ge "$LIMIT" ] || exit 0
if [ -d "$DIR/debug/build" ]; then
  "$ROOT/scripts/sweep-build.sh" "$DIR" || true
  size=$(size_gb "$DIR") || size=$LIMIT
  echo "trim-cache: ${size} GB after sweep"
  [ "$size" -ge "$LIMIT" ] || exit 0
fi
echo "trim-cache: still over the limit, deleting $DIR"
rm -rf "$DIR" || true
