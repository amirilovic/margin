#!/usr/bin/env bash
# Gates for one extension: scripts/ci/extension.sh <name>
# With CI_SKIP_CONTRACT=1 the final extension_contract run is skipped; core.sh runs it itself.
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
      ci_run cargo fmt --check
      ci_run cargo clippy --locked --all-targets -- -D warnings
      ci_run cargo test --locked
    )
    ;;
  component)
    # The guest crate, if the extension has one: format, lint, test on this machine, then build
    # the wasm in build.sh, which package-extensions.sh runs. check.sh, if it has one, checks the
    # files the manifest names (the grammars and queries of its languages).
    if [ -f "extensions/$NAME/Cargo.toml" ]; then
      (
        cd "extensions/$NAME"
        ci_run cargo fmt --check
        ci_run cargo clippy --locked --all-targets -- -D warnings
        ci_run cargo test --locked
      )
    fi
    if [ -x "extensions/$NAME/check.sh" ]; then
      # The grammars are built by package-extensions.sh below, which checks that they exist.
      (cd "extensions/$NAME" && ci_run ./check.sh --no-grammars)
    fi
    ;;
  web)
    # A web extension has no editor build. If it has a guest crate (the exporter), that crate gets
    # the same gates as a component's. check.sh, if it has one, runs its checks.
    if [ -f "extensions/$NAME/Cargo.toml" ]; then
      (
        cd "extensions/$NAME"
        ci_run cargo fmt --check
        ci_run cargo clippy --locked --all-targets -- -D warnings
        ci_run cargo test --locked
      )
    fi
    if [ -x "extensions/$NAME/check.sh" ]; then
      (cd "extensions/$NAME" && ci_run ./check.sh --no-grammars)
    fi
    ;;
  *)
    echo "extension $NAME has type $TYPE, which this script does not know" >&2
    exit 2
    ;;
esac
CATALOG_DIR=$(mktemp -d)
trap 'rm -rf "$CATALOG_DIR"' EXIT
PROFILE=debug CATALOG_DIR=$CATALOG_DIR ci_run scripts/package-extensions.sh "$NAME"

# A surface extension's own checks on what the package step built, and its test against the host
# (check.sh and host-check.sh, for the extensions that have them).
if [ "$TYPE" = surface ]; then
  EXT_TARGET=$CARGO_TARGET_DIR
  if [ -x "extensions/$NAME/check.sh" ]; then
    (cd "extensions/$NAME" && PROFILE=debug ci_run ./check.sh)
  fi
  if [ -x "extensions/$NAME/host-check.sh" ]; then
    bin=$(jq -r '[.contributes.fileEditors[].executable["macos-arm64"] // empty] | .[0] | split("/") | last' "extensions/$NAME/margin-extension.json")
    (
      . scripts/ci/env.sh core
      ci_run "extensions/$NAME/host-check.sh" "$EXT_TARGET/debug/$bin" "$CARGO_TARGET_DIR"
    )
  fi
fi

# The extension against the host, in the core's target folder (the jobs of one runner run one
# after the other, so the folder is not shared by two builds at once).
case $TYPE in
  component | web)
    [ "${CI_SKIP_CONTRACT:-}" = 1 ] || (
      . scripts/ci/env.sh core
      MARGIN_EXTENSION_DIR="$ROOT/extensions/$NAME" ci_run cargo test --locked -p margin --test extension_contract
    )
    ;;
esac
