#!/usr/bin/env bash
# Windows gates for one surface extension on a hosted Windows runner (git bash):
# scripts/ci/windows-extension.sh <name>. Lints and tests the extension for x86_64-pc-windows-msvc,
# then packs it for windows-x64 into dist/catalog. rustfmt runs on the Mac only.
set -euo pipefail
NAME=${1:?usage: windows-extension.sh <name>}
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
# The executables must run on a stock Windows 11: no Visual C++ runtime, only system DLLs.
scripts/ci/windows-binary-check.sh "extensions/$NAME"/target/debug/*.exe
