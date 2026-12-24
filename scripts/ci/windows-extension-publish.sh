#!/usr/bin/env bash
# Builds and packs the windows-x64 archive of one surface extension for the catalog, on a hosted
# Windows runner (git bash): scripts/ci/windows-extension-publish.sh <name>. A release build, the
# same packager the Mac uses, and the same import check as the pull request job.
set -euo pipefail
NAME=${1:?usage: windows-extension-publish.sh <name>}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
[ -d "extensions/$NAME" ] || { echo "no extension $NAME" >&2; exit 2; }
export CARGO_TERM_COLOR=always
export CARGO_INCREMENTAL=0
scripts/package-extensions.sh "$NAME"
scripts/ci/windows-binary-check.sh "extensions/$NAME"/target/release/*.exe
