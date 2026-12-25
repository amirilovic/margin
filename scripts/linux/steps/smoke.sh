#!/usr/bin/env bash
# Prints the machine and session, shows the graphics stack, takes a screenshot of a small client,
# and builds and runs a ten-line Rust program.
set -euo pipefail
HERE=$(cd "$(dirname "$0")/.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}

uname -a
echo "session type: ${XDG_SESSION_TYPE:-unset} (DISPLAY=${DISPLAY:-} WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-})"
"$HERE/vulkan-info.sh" | tee "$OUT/vulkan-info.txt"

if [ "${XDG_SESSION_TYPE:-}" = wayland ]; then
  foot sleep 3 &
  client=$!
  sleep 2
  grim "$OUT/screenshot.png"
else
  xeyes &
  client=$!
  sleep 2
  import -window root "$OUT/screenshot.png"
fi
kill "$client" 2> /dev/null || true
wait "$client" 2> /dev/null || true
ls -l "$OUT/screenshot.png"

work=$(mktemp -d)
trap 'rm -rf -- "${work:?}"' EXIT
mkdir -p "$work/src"
cat > "$work/Cargo.toml" <<'TOML'
[package]
name = "smoke"
version = "0.0.0"
edition = "2021"
TOML
cat > "$work/src/main.rs" <<'RS'
fn main() {
    let words = ["linux", "dev", "environment"];
    let total: usize = words.iter().map(|w| w.len()).sum();
    for w in words {
        println!("{w}");
    }
    println!("{total} letters");
}
RS
cargo run --quiet --manifest-path "$work/Cargo.toml" --target-dir "$work/target"
