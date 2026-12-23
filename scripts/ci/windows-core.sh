#!/usr/bin/env bash
# Windows core gates on a hosted Windows runner (git bash): build, lint and test the root
# workspace for x86_64-pc-windows-msvc. Run from anywhere:
#
#   scripts/ci/windows-core.sh build   margin.exe (with the capture feature) and the fake agent
#   scripts/ci/windows-core.sh check   clippy, then every test (a failure does not stop the rest)
#
# The workflow runs "build", uploads the binaries, then runs "check", so the binaries are
# available early and a failing check still turns the job red. The three spikes use macOS
# frameworks, so they are excluded. rustfmt runs on the Mac only.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
export CARGO_TERM_COLOR=always
export CARGO_INCREMENTAL=0

SKIP=(--exclude component-spike --exclude surface --exclude webview-spike)

case ${1:-} in
  build)
    # With capture: the build the Windows VM checks run (it adds the screenshot hook). The agent
    # tests start the fake agent and margin-agent-cli, so they are built here too.
    cargo build --locked -p margin --bin margin --features capture
    cargo build --locked -p margin-agent-cli
    ;;
  check)
    status=0
    cargo clippy --locked --workspace "${SKIP[@]}" --all-targets -- -D warnings || status=$?
    cargo test --locked --no-fail-fast --workspace "${SKIP[@]}" || status=$?
    exit "$status"
    ;;
  *)
    echo "usage: windows-core.sh build|check" >&2
    exit 2
    ;;
esac
