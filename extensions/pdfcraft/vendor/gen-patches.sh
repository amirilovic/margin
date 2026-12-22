#!/bin/bash
# Regenerates the "Diff" section of PATCHES.md: the change from PdfCraft v0.23.2's egui front end
# and agent tools (the commit that vendored them unchanged) to the vendored crates as they are now.
# Run from anywhere.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
P=extensions/pdfcraft/vendor/PATCHES.md
BASE=$(git log --format=%H -1 --grep="^Vendor PdfCraft v0.23.2's egui front end and agent tools, unchanged")
head=$(sed -n '1,/^```diff$/p' "$P")
{
  printf '%s\n' "$head"
  git diff "$BASE" -- extensions/pdfcraft/vendor/pdfcraft/crates | sed 's#extensions/pdfcraft/vendor/pdfcraft/##g'
  echo '```'
} > "$P.new"
mv "$P.new" "$P"
