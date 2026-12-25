#!/bin/sh
# Regenerates PATCHES.md: the vendored crates against FigCraft at the pinned rev, from the cargo
# checkout. Run from this folder after `cargo fetch` in the extension workspace.
set -e
SRC=$(ls -d ~/.cargo/git/checkouts/figcraft-*/8484515 | head -1)

# The diff of one vendored crate $1 against $SRC/crates/$2, over the paths $3 (files or folders).
crate_diff() {
  (cd "$1" && for f in $(cd "$SRC/crates/$2" && find $3 -type f | sort); do
    diff -u --label "a/crates/$2/$f" --label "b/crates/$2/$f" "$SRC/crates/$2/$f" "$f" || true
  done
  for f in $(find $3 -type f | sort); do
    [ -e "$SRC/crates/$2/$f" ] || diff -u --label /dev/null --label "b/crates/$2/$f" /dev/null "$f" || true
  done)
}

{
  sed -n '1,/^## The diff/p' PATCHES.md
  echo
  echo '### figcraft-ui-egui'
  echo
  echo '```diff'
  crate_diff figcraft-ui-egui ui-egui "src build.rs"
  echo '```'
  echo
  echo '### figcraft-svg'
  echo
  echo '```diff'
  crate_diff figcraft-svg svg "src"
  echo '```'
} > PATCHES.md.new
mv PATCHES.md.new PATCHES.md
