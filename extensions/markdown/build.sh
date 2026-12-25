#!/usr/bin/env bash
# Builds markdown.wasm (the editor), mermaid.wasm (the diagram renderer, a separate module the
# core loads when a diagram needs drawing) and export.wasm (the exporter for File > Export). The files are not committed. Needs the wasm32-wasip2
# Rust target, which this script adds with rustup when rustup is there.
set -euo pipefail
EXT=$(cd "$(dirname "$0")" && pwd)
cd "$EXT"
if command -v rustup >/dev/null 2>&1; then
  rustup target add wasm32-wasip2 >/dev/null
fi
TARGET_DIR=${CARGO_TARGET_DIR:-$EXT/target}
# The crate is an rlib so that its tests run on this machine. The components are cdylibs.
cargo rustc --lib --release --locked --target wasm32-wasip2 --target-dir "$TARGET_DIR" --crate-type cdylib
cp "$TARGET_DIR/wasm32-wasip2/release/markdown_guest.wasm" "$EXT/markdown.wasm"
cargo rustc --lib --release --locked --target wasm32-wasip2 --target-dir "$TARGET_DIR/mermaid" --crate-type cdylib --features mermaid
cp "$TARGET_DIR/mermaid/wasm32-wasip2/release/markdown_guest.wasm" "$EXT/mermaid.wasm"
cargo rustc --lib --release --locked --target wasm32-wasip2 --target-dir "$TARGET_DIR/export" --crate-type cdylib --features export
cp "$TARGET_DIR/export/wasm32-wasip2/release/markdown_guest.wasm" "$EXT/export.wasm"
echo "markdown.wasm: $(stat -f%z "$EXT/markdown.wasm") bytes, mermaid.wasm: $(stat -f%z "$EXT/mermaid.wasm") bytes, export.wasm: $(stat -f%z "$EXT/export.wasm") bytes"
