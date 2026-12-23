#!/usr/bin/env bash
# Core gates: format, lint, test and build the root workspace. Run from anywhere.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. scripts/ci/env.sh core

buildslot -- cargo fmt --check
buildslot -- cargo clippy --locked --workspace --all-targets -- -D warnings
# One wasmtime in the binary. `cargo tree` fails with "ambiguous" if tree-sitter's wasmtime-c-api-impl and the
# component runtime pin different versions again.
buildslot -- cargo tree --locked -i wasmtime -e normal >/dev/null
buildslot -- cargo test --locked --workspace
# The real bundled extensions against the host: build each one's files, then run the contract
# target on it. The core's own tests never read extensions/.
for manifest in extensions/*/margin-extension.json; do
  dir=$(dirname "$manifest")
  [ "$(jq -r '.bundled // false' "$manifest")" = true ] || continue
  [ -x "$dir/build.sh" ] && "$dir/build.sh"
  MARGIN_EXTENSION_DIR="$ROOT/$dir" buildslot -- cargo test --locked -p margin --test extension_contract
done
buildslot -- cargo build --locked -p margin --bin margin
