#!/usr/bin/env bash
# Prepare a GitHub-hosted macOS runner for the CI job scripts. Safe to run again.
#
# It installs what the image lacks (the stable Rust toolchain with clippy and rustfmt, the
# wasm32-wasip2 target, tree-sitter-cli 0.27.3 into $HOME/.local) and checks for cmake and jq.
# It prints disk and memory, and frees disk when less than 30 GB is left.
#
# Hosted runners only: it deletes Xcode versions and simulator runtimes, so it refuses to run
# anywhere else. A self-hosted runner is set up by install-runner.sh.
set -euo pipefail

if [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ]; then
  echo "setup-hosted: this is not a GitHub-hosted runner (RUNNER_ENVIRONMENT=${RUNNER_ENVIRONMENT:-unset}); not touching it" >&2
  exit 2
fi

TS_VERSION=0.27.3
MIN_FREE_GB=30

free_gb() {
  df -k / | awk 'NR == 2 { printf "%d", $4 / 1048576 }'
}

echo "== disk and memory"
df -h /
echo "memory: $(($(sysctl -n hw.memsize) / 1073741824)) GB"

if [ "$(free_gb)" -lt "$MIN_FREE_GB" ]; then
  echo "== less than $MIN_FREE_GB GB free, removing unused Xcode versions and simulator runtimes"
  selected=$(xcode-select -p | sed 's|/Contents/Developer$||')
  for app in /Applications/Xcode*.app; do
    [ -d "$app" ] || continue
    [ "$app" != "$selected" ] || continue
    echo "removing $app"
    sudo rm -rf "$app" || true
  done
  xcrun simctl runtime delete all >/dev/null 2>&1 || true
  sudo rm -rf /Library/Developer/CoreSimulator/Volumes /Library/Developer/CoreSimulator/Images 2>/dev/null || true
  df -h /
fi

echo "== Rust"
# rustup ships on the image. The proxies in ~/.cargo/bin pick the toolchain from RUSTUP_HOME.
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:$PATH
rustup toolchain install stable --profile minimal --component clippy --component rustfmt --target wasm32-wasip2 --no-self-update
rustup default stable
rustc --version
cargo --version

echo "== tools"
for tool in cmake jq; do
  if ! command -v "$tool" >/dev/null; then
    echo "setup-hosted: $tool is not on this image" >&2
    exit 1
  fi
done
have=$("$HOME/.local/bin/tree-sitter" --version 2>/dev/null || true)
if [[ $have != "tree-sitter $TS_VERSION"* ]]; then
  cargo install tree-sitter-cli --version "$TS_VERSION" --locked --root "$HOME/.local"
fi
"$HOME/.local/bin/tree-sitter" --version
