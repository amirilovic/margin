#!/usr/bin/env bash
# The chat tests of the extension against the host (crates/margin, edit_filmcraft and export_filmcraft). Margin's tests
# look for filmcraft-margin in the folder of their own binary, so this copies the build there.
#
#   ./host-check.sh <filmcraft-margin binary> <core target folder>
#
# scripts/ci/extension.sh runs it after the package step, with the core's environment.
set -euo pipefail
bin=${1:?usage: host-check.sh <binary> <core target folder>}
core_target=${2:?usage: host-check.sh <binary> <core target folder>}
[ -x "$bin" ] || { echo "host-check: $bin is not built" >&2; exit 1; }
mkdir -p "$core_target/debug"
cp "$bin" "$core_target/debug/filmcraft-margin"
cd "$(dirname "$0")/../.."
# The tests print "skipped" and pass when they cannot find the binary, so check that they ran.
out=$(cargo test --locked -p margin --lib filmcraft -- --nocapture 2>&1) || { echo "$out"; exit 1; }
echo "$out"
if grep -q "skipped:" <<< "$out"; then
  echo "host-check: the chat tests skipped themselves" >&2
  exit 1
fi
grep -q "test result: ok. [1-9]" <<< "$out" || { echo "host-check: the chat tests did not run" >&2; exit 1; }
