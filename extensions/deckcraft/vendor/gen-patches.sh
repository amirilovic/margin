#!/bin/sh
# Prints the diff of the vendored deckcraft-ui-egui against DeckCraft v0.20.0 (rev 99f845c6),
# for the end of PATCHES.md. Takes a checkout of DeckCraft at that rev, for example
#   git clone --depth 1 --branch v0.20.0 https://github.com/storytold/deckcraft.git /tmp/deckcraft
#   vendor/gen-patches.sh /tmp/deckcraft
set -eu
upstream=${1:?usage: gen-patches.sh <deckcraft checkout at v0.20.0>}
here=$(cd "$(dirname "$0")/deckcraft-ui-egui" && pwd)
cd "$upstream/crates/ui-egui"
for f in build.rs $(cd "$here" && find src -name '*.rs' | sort); do
  if [ -f "$f" ]; then
    diff -u --label "a/crates/ui-egui/$f" --label "b/crates/ui-egui/$f" "$f" "$here/$f" || true
  else
    diff -u --label /dev/null --label "b/crates/ui-egui/$f" /dev/null "$here/$f" || true
  fi
done
