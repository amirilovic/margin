#!/bin/bash
# Renders designs/icon/margin.svg to every size of a macOS .iconset and packs it with iconutil into
# designs/icon/Margin.icns. Needs rsvg-convert (brew install librsvg).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=$ROOT/designs/icon/margin.svg
OUT=$ROOT/designs/icon/Margin.icns
command -v rsvg-convert >/dev/null || { echo "icon: needs rsvg-convert" >&2; exit 1; }
SET=$(mktemp -d)/Margin.iconset
trap 'rm -rf -- "$(dirname "${SET:?}")"' EXIT
mkdir -p "$SET"
for size in 16 32 128 256 512; do
  rsvg-convert -w $size -h $size "$SRC" -o "$SET/icon_${size}x${size}.png"
  rsvg-convert -w $((size * 2)) -h $((size * 2)) "$SRC" -o "$SET/icon_${size}x${size}@2x.png"
done
iconutil --convert icns --output "$OUT" "$SET"
echo "icon: $OUT"
