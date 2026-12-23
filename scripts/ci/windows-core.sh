#!/usr/bin/env bash
# Windows core gates on a hosted Windows runner (git bash): lint, test and build the root
# workspace for x86_64-pc-windows-msvc. Run from anywhere.
#
# The three spikes use macOS frameworks, so they are excluded. rustfmt runs on the Mac only.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
export CARGO_TERM_COLOR=always
export CARGO_INCREMENTAL=0

SKIP=(--exclude component-spike --exclude surface --exclude webview-spike)

cargo clippy --locked --workspace "${SKIP[@]}" --all-targets -- -D warnings
# The agent tests start the fake agent and margin-agent-cli, so build them first.
cargo build --locked -p margin-agent-cli
cargo test --locked --no-fail-fast --workspace "${SKIP[@]}"
# With capture: the build the Windows VM checks run (it adds the screenshot hook).
cargo build --locked -p margin --bin margin --features capture
