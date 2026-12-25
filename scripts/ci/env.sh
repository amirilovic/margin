# shellcheck shell=bash
# Shared CI environment. Source it: `. scripts/ci/env.sh <part>`.
# <part> names the target folder: core, ext-<name>. margin-editor uses ext-figcraft.
# Never point this at ~/.cargo or the checkout's target/: CI keeps its own Cargo home and targets.

CI_ROOT=${CI_ROOT:-$HOME/ci/margin}
export CI_ROOT
export CARGO_HOME=$CI_ROOT/cargo-home
export CARGO_TARGET_DIR=$CI_ROOT/target/${1:-core}
export CARGO_INCREMENTAL=0
export CARGO_TERM_COLOR=always
# The workflow sets these as job env, empty where they do not apply. An empty value counts as unset:
# Cargo rejects an empty debug setting, and the tests skip the window checks only for a non-empty one.
for var in MARGIN_CI_NO_GUI CARGO_PROFILE_DEV_DEBUG CARGO_PROFILE_TEST_DEBUG; do
  [ -n "${!var:-}" ] || unset "$var"
done
unset CARGO_BUILD_BUILD_DIR
# rustup proxies live in ~/.cargo/bin; rustup itself stays in ~/.rustup.
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:$PATH
mkdir -p "$CARGO_HOME" "$CARGO_TARGET_DIR"

# ci_run <command...> runs a heavy command through buildslot when this machine has it (the
# self-hosted runner does, hosted runners and other machines do not), and directly otherwise.
# It prints `ci_run: <command>` to stderr first, so a job log shows which commands ran.
ci_run() {
  echo "ci_run: $*" >&2
  if command -v buildslot >/dev/null 2>&1; then
    buildslot -- "$@"
  else
    "$@"
  fi
}
