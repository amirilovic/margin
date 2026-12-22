#!/bin/bash
# Regenerates the "Diff" section of PATCHES.md: the change from WordCraft v0.21.0's egui front end
# (the commit that vendored it unchanged) to the vendored crate as it is now. Run from anywhere.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
P=extensions/wordcraft/vendor/PATCHES.md
BASE=$(git log --format=%H -1 --grep="^Vendor WordCraft v0.21.0's egui front end, unchanged")
head=$(sed -n '1,/^```diff$/p' "$P")
{
  printf '%s\n' "$head"
  git diff "$BASE" -- extensions/wordcraft/vendor/wordcraft/crates/ui-egui | sed 's#extensions/wordcraft/vendor/wordcraft/##g'
  echo '```'
} > "$P.new"
mv "$P.new" "$P"
