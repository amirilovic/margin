#!/bin/bash
# Builds the guests for wasm32-wasip2 into guests/out/*.wasm. The Markdown guest of the first
# spike run is gone: `extensions/markdown` is the real one.
# Needs `rustup target add wasm32-wasip2`.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p out
T=wasm32-wasip2/release
# CI sets CARGO_TARGET_DIR, so the wasm is not under media/target.
OUT=${CARGO_TARGET_DIR:-target}
(cd media && cargo build --release --target wasm32-wasip2 && cp "$OUT/$T/media_guest.wasm" ../out/media.wasm)
ls -l out
