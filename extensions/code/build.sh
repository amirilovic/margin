#!/usr/bin/env bash
# Builds grammars/<id>.wasm for every line of grammars.lock, then export.wasm (the exporter for
# File > Export, built from this folder's crate; it needs the wasm32-wasip2 Rust target, which this
# script adds with rustup when rustup is there). Needs the tree-sitter CLI 0.27.3
# (override the command with TREE_SITTER). The CLI fetches wasi-sdk on first use, so
# it needs no emscripten and no docker. Reruns skip a grammar whose output exists and whose lock line is unchanged.
set -euo pipefail

EXT=$(cd "$(dirname "$0")" && pwd)
TS=${TREE_SITTER:-tree-sitter}
WANT=0.27.3

if ! command -v "$TS" >/dev/null 2>&1; then
  echo "build.sh: the tree-sitter CLI $WANT is not installed. Install it with:" >&2
  echo "  cargo install tree-sitter-cli --version $WANT --locked --root \"\$HOME/.local\"" >&2
  echo "and put \$HOME/.local/bin on PATH, or point TREE_SITTER at the binary." >&2
  exit 1
fi
HAVE=$("$TS" --version 2>&1 | awk '{print $2}')
if [ "$HAVE" != "$WANT" ]; then
  echo "build.sh: found tree-sitter CLI $HAVE, need $WANT. Install it with:" >&2
  echo "  cargo install tree-sitter-cli --version $WANT --locked --root \"\$HOME/.local\"" >&2
  exit 1
fi
command -v curl >/dev/null || { echo "build.sh: needs curl" >&2; exit 1; }

mkdir -p "$EXT/grammars"
TMP=
cleanup() {
  [ -z "$TMP" ] || rm -rf -- "$TMP"
}
trap cleanup EXIT

# The lock lines as "crate version sha256 subfolder output", without comments and blanks.
LINES=$(grep -Ev '^[[:space:]]*(#|$)' "$EXT/grammars.lock")

# The stamp holds the lock line and the CLI version, so either one changing rebuilds.
stamp_of() { echo "$1 cli-$HAVE"; }
is_fresh() {
  local out=$EXT/grammars/$2.wasm stamp=$EXT/grammars/.stamp-$2
  [ -f "$out" ] && [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$(stamp_of "$1")" ]
}

# Each distinct crate, in order of first appearance.
CRATES=$(echo "$LINES" | awk '{print $1 " " $2 " " $3}' | awk '!seen[$0]++')

while read -r crate version sha; do
  [ -n "$crate" ] || continue
  # Does any grammar of this crate need a build?
  need=0
  while read -r c v s sub id; do
    if [ "$c $v $s" = "$crate $version $sha" ] && ! is_fresh "$c $v $s $sub $id" "$id"; then
      need=1
    fi
  done <<<"$LINES"
  if [ $need = 0 ]; then
    echo "up to date: $crate $version"
    continue
  fi

  TMP=$(mktemp -d)
  archive=$TMP/$crate-$version.crate
  echo "download: $crate $version"
  curl -fsSL --proto '=https' --tlsv1.2 -o "$archive" \
    "https://static.crates.io/crates/$crate/$crate-$version.crate"
  got=$(shasum -a 256 "$archive" | awk '{print $1}')
  if [ "$got" != "$sha" ]; then
    echo "build.sh: sha256 mismatch for $crate $version: expected $sha, got $got" >&2
    exit 1
  fi
  tar -xzf "$archive" -C "$TMP"
  root=$TMP/$crate-$version
  [ -d "$root" ] || { echo "build.sh: $crate-$version.crate has no $crate-$version folder" >&2; exit 1; }

  while read -r c v s sub id; do
    [ "$c $v $s" = "$crate $version $sha" ] || continue
    is_fresh "$c $v $s $sub $id" "$id" && continue
    src=$root
    [ "$sub" = . ] || src=$root/$sub
    [ -d "$src" ] || { echo "build.sh: $crate has no folder $sub" >&2; exit 1; }
    out=$EXT/grammars/$id.wasm
    rm -f "$out" "$EXT/grammars/.stamp-$id"
    echo "build: $id"
    # Run from the extension folder, not from the downloaded files.
    (cd "$EXT" && "$TS" build --wasm --output "$out" "$src")
    [ -s "$out" ] || { echo "build.sh: no output for $id" >&2; exit 1; }
    stamp_of "$c $v $s $sub $id" > "$EXT/grammars/.stamp-$id"
  done <<<"$LINES"

  rm -rf -- "$TMP"
  TMP=
done <<<"$CRATES"
echo "grammars: done"

if command -v rustup >/dev/null 2>&1; then
  rustup target add wasm32-wasip2 >/dev/null
fi
TARGET_DIR=${CARGO_TARGET_DIR:-$EXT/target}
# The crate is an rlib so that its tests run on this machine. The component is a cdylib.
(cd "$EXT" && cargo rustc --lib --release --locked --target wasm32-wasip2 --target-dir "$TARGET_DIR" --crate-type cdylib)
cp "$TARGET_DIR/wasm32-wasip2/release/code_guest.wasm" "$EXT/export.wasm"
echo "export.wasm: $(stat -f%z "$EXT/export.wasm") bytes"
