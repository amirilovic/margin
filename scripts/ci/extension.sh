#!/usr/bin/env bash
# Gates for one extension: scripts/ci/extension.sh <name>
set -euo pipefail
NAME=${1:?usage: extension.sh <name>}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
[ -d "extensions/$NAME" ] || { echo "no extension $NAME" >&2; exit 2; }
. scripts/ci/env.sh "ext-$NAME"

# No --all: it would also format the vendored crates and margin-editor.
(
  cd "extensions/$NAME"
  buildslot -- cargo fmt --check
  buildslot -- cargo clippy --locked --all-targets -- -D warnings
  buildslot -- cargo test --locked
)
CATALOG_DIR=$(mktemp -d)
trap 'rm -rf "$CATALOG_DIR"' EXIT
PROFILE=debug CATALOG_DIR=$CATALOG_DIR buildslot -- scripts/package-extensions.sh "$NAME"
