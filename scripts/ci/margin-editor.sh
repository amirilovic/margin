#!/usr/bin/env bash
# margin-editor gates. The crate has no lockfile and is not a workspace member, so it is checked
# through the FigCraft workspace, which depends on it by path.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. scripts/ci/env.sh ext-figcraft

cd extensions/figcraft
buildslot -- rustfmt --check --edition 2024 ../../editors/margin-editor/src/lib.rs
# clippy-driver as the compiler lints the path dependency, which plain `cargo clippy` does not.
clippy_driver=$(rustup which clippy-driver)
RUSTC_WORKSPACE_WRAPPER= RUSTC_WRAPPER=$clippy_driver \
  CLIPPY_ARGS="-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__" \
  buildslot -- cargo check --locked -p margin-editor --all-targets
buildslot -- cargo test --locked -p margin-editor
