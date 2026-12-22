#!/usr/bin/env bash
# Core gates: format, lint, test and build the root workspace. Run from anywhere.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. scripts/ci/env.sh core

buildslot -- cargo fmt --check
buildslot -- cargo clippy --locked --workspace --all-targets -- -D warnings
buildslot -- cargo test --locked --workspace
buildslot -- cargo build --locked -p margin --bin margin
