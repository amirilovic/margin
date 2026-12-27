#!/bin/bash
# Regenerates the "Diff" section of PATCHES.md: the change from PhotoCraft v0.24.6's egui front end
# (the commit that vendored it unchanged) to the vendored crate as it is now. Run from anywhere.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
P=extensions/photocraft/vendor/PATCHES.md
BASE=$(git log --format=%H -1 --grep="^Vendor PhotoCraft v0.24.6's egui front end, unchanged")
head=$(sed -n '1,/^```diff$/p' "$P")
{
  printf '%s\n' "$head"
  git diff "$BASE" -- extensions/photocraft/vendor/photocraft/crates/ui-egui | sed 's#extensions/photocraft/vendor/photocraft/##g'
  echo '```'
} > "$P.new"
mv "$P.new" "$P"
