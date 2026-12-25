#!/usr/bin/env bash
# The Linux core on this machine's session: the same build and checks as the pull request job
# (scripts/ci/linux-core.sh), then the capture build opens a window and takes screenshots in light
# and dark, with the zoom at 100 and 150 percent. Evidence goes to $LINUX_DEV_OUT.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
cd "$ROOT"

# The packages and the build run once, in the first session; the second session reuses the build.
if [ "${LINUX_DEV_SESSION:-}" = wayland ]; then
  scripts/ci/linux-core.sh product
  scripts/ci/linux-core.sh check-product | tee "$OUT/ldd.txt"
  scripts/ci/linux-core.sh build
  # Clippy, then every test in an X11 session that linux-core.sh starts inside this one.
  scripts/ci/linux-core.sh check
fi
BIN=dist/capture/margin
[ -x "$BIN" ] || { echo "core: $BIN is missing; the wayland session builds it" >&2; exit 1; }

HOME_DIR=$(mktemp -d)
trap 'rm -rf -- "${HOME_DIR:?}"' EXIT
mkdir -p "$HOME_DIR/docs"
printf '# Margin on Linux\n\nA paragraph with **bold** and `code`.\n\n```mermaid\ngraph TD\n  A[Open] --> B[Edit]\n```\n' > "$HOME_DIR/docs/note.md"
printf 'fn main() {\n    println!("hello");\n}\n' > "$HOME_DIR/docs/main.rs"

for appearance in light dark; do
  for zoom in 100 150; do
    shot="$OUT/${LINUX_DEV_SESSION:-session}-$appearance-$zoom.png"
    MARGIN_HOME="$HOME_DIR/home" MARGIN_APPEARANCE=$appearance \
      MARGIN_CAPTURE="wait:1500;zoom:$zoom;wait:500;shot:$shot;quit" \
      "$BIN" "$HOME_DIR/docs/note.md" > "$OUT/margin-$appearance-$zoom.log" 2>&1
    ls -l "$shot"
  done
done
