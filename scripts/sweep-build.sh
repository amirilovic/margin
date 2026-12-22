#!/usr/bin/env bash
# Delete old compilation units from a Cargo build directory.
#
# Cargo keeps one folder per unit under <build-dir>/debug/build/<package>/<hash> and never
# deletes the old ones. A hash changes when a package's features or dependencies change:
# `cargo build` and `cargo test` enable different gpui features, and every merge that adds a
# dependency gives gpui and everything above it new hashes. This keeps the newest KEEP hash
# folders per package (by modification time) and deletes the rest. A deleted unit that is
# still needed is rebuilt on the next build. Final binaries (debug/margin and the like) are
# not under build/ and are never touched.
#
# Usage: scripts/sweep-build.sh [--dry-run] [build-dir]
#   build-dir defaults to the shared one, the repo's target folder. KEEP defaults to 6.
set -euo pipefail

dry=0
if [ "${1:-}" = "--dry-run" ]; then dry=1; shift; fi
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DIR=${1:-$ROOT/target}
KEEP=${KEEP:-6}
BUILD=$DIR/debug/build
[ -d "$BUILD" ] || { echo "no $BUILD" >&2; exit 1; }

before=$(df -k / | awk 'NR==2 {print $4}')
removed=0
for pkg in "$BUILD"/*/; do
  # Newest first; everything after the first KEEP goes.
  old=$(ls -1t "$pkg" 2>/dev/null | tail -n +$((KEEP + 1)))
  for h in $old; do
    removed=$((removed + 1))
    if [ $dry = 1 ]; then echo "would remove ${pkg}${h}"; else rm -rf "${pkg:?}${h:?}"; fi
  done
done
after=$(df -k / | awk 'NR==2 {print $4}')
echo "removed $removed unit folders from $BUILD; free disk went from $((before / 1048576)) to $((after / 1048576)) GB"
