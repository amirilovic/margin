#!/usr/bin/env bash
# Linux gates for one surface extension on a hosted ubuntu-22.04 runner:
# scripts/ci/linux-extension.sh <name>. Lints and tests the extension for x86_64-unknown-linux-gnu,
# then packs it for linux-x64 into dist/catalog. rustfmt runs on the Mac only. The build packages
# come from `scripts/ci/linux-core.sh deps`, which the workflow runs first.
set -euo pipefail
NAME=${1:?usage: linux-extension.sh <name>}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
[ -d "extensions/$NAME" ] || { echo "no extension $NAME" >&2; exit 2; }
export CARGO_TERM_COLOR=always
export CARGO_INCREMENTAL=0

(
  cd "extensions/$NAME"
  cargo clippy --locked --all-targets -- -D warnings
  cargo test --locked
)
PROFILE=debug scripts/package-extensions.sh "$NAME"
# The extension's own checks on the binary the package step built, as extension.sh runs them.
if [ -x "extensions/$NAME/check.sh" ]; then
  (cd "extensions/$NAME" && PROFILE=debug ./check.sh)
fi
scripts/ci/linux-extension-binary-check.sh "extensions/$NAME"/target/debug/*-margin
