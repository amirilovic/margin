#!/usr/bin/env bash
# Gates for one extension: scripts/ci/extension.sh <name>
set -euo pipefail
NAME=${1:?usage: extension.sh <name>}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
[ -d "extensions/$NAME" ] || { echo "no extension $NAME" >&2; exit 2; }
. scripts/ci/env.sh "ext-$NAME"

TYPE=$(jq -r '.type // "surface"' "extensions/$NAME/margin-extension.json")
case $TYPE in
  surface)
    # No --all: it would also format the vendored crates and margin-editor.
    (
      cd "extensions/$NAME"
      buildslot -- cargo fmt --check
      buildslot -- cargo clippy --locked --all-targets -- -D warnings
      buildslot -- cargo test --locked
    )
    ;;
  component)
    # The guest crate, if the extension has one: format, lint, test on this machine, then build
    # the wasm in build.sh, which package-extensions.sh runs. check.sh, if it has one, checks the
    # files the manifest names (the grammars and queries of its languages).
    if [ -f "extensions/$NAME/Cargo.toml" ]; then
      (
        cd "extensions/$NAME"
        buildslot -- cargo fmt --check
        buildslot -- cargo clippy --locked --all-targets -- -D warnings
        buildslot -- cargo test --locked
      )
    fi
    if [ -x "extensions/$NAME/check.sh" ]; then
      # The grammars are built by package-extensions.sh below, which checks that they exist.
      (cd "extensions/$NAME" && buildslot -- ./check.sh --no-grammars)
    fi
    ;;
  web)
    # A web extension has no build of its own. check.sh, if it has one, runs its checks.
    if [ -x "extensions/$NAME/check.sh" ]; then
      (cd "extensions/$NAME" && buildslot -- ./check.sh --no-grammars)
    fi
    ;;
  *)
    echo "extension $NAME has type $TYPE, which this script does not know" >&2
    exit 2
    ;;
esac
CATALOG_DIR=$(mktemp -d)
trap 'rm -rf "$CATALOG_DIR"' EXIT
PROFILE=debug CATALOG_DIR=$CATALOG_DIR buildslot -- scripts/package-extensions.sh "$NAME"

# The extension against the host, in the core's target folder (the jobs of one runner run one
# after the other, so the folder is not shared by two builds at once).
case $TYPE in
  component | web)
    (
      . scripts/ci/env.sh core
      MARGIN_EXTENSION_DIR="$ROOT/extensions/$NAME" buildslot -- cargo test --locked -p margin --test extension_contract
    )
    ;;
esac
