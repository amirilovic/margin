#!/bin/bash
# Regenerates the "Diff" section of PATCHES.md: the change from VectorCraft v0.27.0's egui front end
# (the commit that vendored it unchanged) to the vendored crate as it is now. Run from anywhere.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
P=extensions/vectorcraft/vendor/PATCHES.md
BASE=$(git log --format=%H -1 --grep="^Vendor VectorCraft v0.27.0's egui front end, unchanged")
head=$(sed -n '1,/^```diff$/p' "$P")
{
  printf '%s\n' "$head"
  git diff "$BASE" -- extensions/vectorcraft/vendor/vectorcraft/crates/ui-egui | sed 's#extensions/vectorcraft/vendor/vectorcraft/##g'
  echo '```'
} > "$P.new"
mv "$P.new" "$P"
