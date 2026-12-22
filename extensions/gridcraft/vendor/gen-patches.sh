#!/bin/sh
# Regenerates the diff in PATCHES.md: the vendored crate against GridCraft at the pinned rev, from
# the cargo checkout. Run from this folder after `cargo fetch` in the extension workspace.
set -e
SRC=$(ls -d ~/.cargo/git/checkouts/gridcraft-*/fc9fd45 | head -1)
{
  sed -n '1,/^## The diff/p' PATCHES.md
  echo
  echo '```diff'
  (cd gridcraft-ui-egui && for f in $(cd "$SRC/crates/ui-egui" && find src build.rs -type f | sort); do
    diff -u --label "a/crates/ui-egui/$f" --label "b/crates/ui-egui/$f" "$SRC/crates/ui-egui/$f" "$f" || true
  done
  for f in $(find src -type f | sort); do
    [ -e "$SRC/crates/ui-egui/$f" ] || diff -u --label /dev/null --label "b/crates/ui-egui/$f" /dev/null "$f" || true
  done)
  echo '```'
} > PATCHES.md.new
mv PATCHES.md.new PATCHES.md
