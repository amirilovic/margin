#!/bin/bash
# Rebuilds vendor/pi-acp/pi-acp.mjs from the pi-acp version pinned in vendor/pi-acp/package.json
# and its lockfile. Needs npm and bun. Runs in bash 3.2.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=$ROOT/vendor/pi-acp
command -v npm >/dev/null || { echo "vendor-pi-acp: needs npm" >&2; exit 1; }
command -v bun >/dev/null || { echo "vendor-pi-acp: needs bun" >&2; exit 1; }
WORK=$(mktemp -d)
trap 'rm -rf -- "${WORK:?}"' EXIT
cp "$SRC/package.json" "$SRC/package-lock.json" "$WORK/"
(cd "$WORK" && npm ci --ignore-scripts >/dev/null)
(cd "$WORK" && bun build node_modules/pi-acp/dist/index.js --target=bun --outfile=pi-acp.mjs >/dev/null)
cp "$WORK/pi-acp.mjs" "$SRC/pi-acp.mjs"
echo "vendor-pi-acp: $SRC/pi-acp.mjs"
