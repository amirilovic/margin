#!/usr/bin/env bash
# Builds media.wasm, the component the manifest names. The file is not committed. Needs the
# wasm32-wasip2 Rust target, which this script adds with rustup when rustup is there.
set -euo pipefail
EXT=$(cd "$(dirname "$0")" && pwd)
cd "$EXT"
if command -v rustup >/dev/null 2>&1; then
  rustup target add wasm32-wasip2 >/dev/null
fi
TARGET_DIR=${CARGO_TARGET_DIR:-$EXT/target}
# The crate is an rlib so that its tests run on this machine. The component is the cdylib.
cargo rustc --lib --release --locked --target wasm32-wasip2 --target-dir "$TARGET_DIR" --crate-type cdylib
cp "$TARGET_DIR/wasm32-wasip2/release/media_guest.wasm" "$EXT/media.wasm"
echo "media.wasm: $(stat -f%z "$EXT/media.wasm") bytes"
