# Shared CI environment. Source it: `. scripts/ci/env.sh <part>`.
# <part> names the target folder: core, ext-<name>. margin-editor uses ext-figcraft.
# Never point this at ~/.cargo or the checkout's target/: CI keeps its own Cargo home and targets.

CI_ROOT=${CI_ROOT:-$HOME/ci/margin}
export CI_ROOT
export CARGO_HOME=$CI_ROOT/cargo-home
export CARGO_TARGET_DIR=$CI_ROOT/target/${1:-core}
export CARGO_INCREMENTAL=0
export CARGO_TERM_COLOR=always
unset CARGO_BUILD_BUILD_DIR
# rustup proxies live in ~/.cargo/bin; rustup itself stays in ~/.rustup.
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:$PATH
mkdir -p "$CARGO_HOME" "$CARGO_TARGET_DIR"
