#!/usr/bin/env bash
# Core gates. Run from anywhere.
#
# Environment:
#   CI_CORE              true (default) to format, lint, test and build the root workspace.
#   CI_CORE_EXTENSIONS   JSON list of the non-surface extensions (a "type" in the manifest) to check
#                        with extension.sh. Default: every one of them.
#
# The extension_contract target then runs once for each bundled extension (when CI_CORE is true)
# and for each extension in CI_CORE_EXTENSIONS.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. scripts/ci/env.sh core

CI_CORE=${CI_CORE:-true}
if [ -z "${CI_CORE_EXTENSIONS:-}" ]; then
  CI_CORE_EXTENSIONS=$(for m in extensions/*/margin-extension.json; do
    if jq -e 'has("type")' "$m" > /dev/null; then basename "$(dirname "$m")"; fi
  done | jq -Rnc '[inputs]')
fi
ext_names=$(jq -r '.[]' <<< "$CI_CORE_EXTENSIONS")

if [ "$CI_CORE" = true ]; then
  # No format-specific parts in the core: runs first because it takes under a second.
  scripts/ci/core-names.sh
  ci_run cargo fmt --check
  ci_run cargo clippy --locked --workspace --all-targets -- -D warnings
  # One wasmtime in the binary. `cargo tree` fails with "ambiguous" if tree-sitter's wasmtime-c-api-impl and the
  # component runtime pin different versions again.
  ci_run cargo tree --locked -i wasmtime -e normal >/dev/null
  ci_run cargo test --locked --workspace
fi

# The extensions' own checks and packaging. A child process: extension.sh sources env.sh with its
# own target folder, which must not leak into this shell.
for name in $ext_names; do
  CI_SKIP_CONTRACT=1 scripts/ci/extension.sh "$name"
done

# The real extensions against the host: the contract target on each. The core's own tests never
# read extensions/. extension.sh has just built the files of the ones it checked (its package
# step runs build.sh); the others get their build.sh here.
contract=""
if [ "$CI_CORE" = true ]; then
  for manifest in extensions/*/margin-extension.json; do
    [ "$(jq -r '.bundled // false' "$manifest")" = true ] && contract+="$(basename "$(dirname "$manifest")")"$'\n'
  done
fi
contract+="$ext_names"$'\n'
for name in $(printf '%s' "$contract" | grep . | LC_ALL=C sort -u); do
  dir=extensions/$name
  if ! grep -Fxq "$name" <<< "$ext_names"; then
    [ -x "$dir/build.sh" ] && "$dir/build.sh"
  fi
  MARGIN_EXTENSION_DIR="$ROOT/$dir" ci_run cargo test --locked -p margin --test extension_contract
done

if [ "$CI_CORE" = true ]; then
  ci_run cargo build --locked -p margin --bin margin
fi
df -h /
