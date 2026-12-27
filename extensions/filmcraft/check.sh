#!/usr/bin/env bash
# The codec checks (#109) on the binary the package step just built: no software H.264, HEVC or AAC
# in the dependency graph or in the binary, and the system's codec functions imported.
#
#   ./check.sh [binary]
#
# The default binary is filmcraft-margin in $CARGO_TARGET_DIR/$PROFILE (debug, then release when
# PROFILE is unset), which has its symbols. The packaged copy is stripped, so it cannot show them.
set -euo pipefail
cd "$(dirname "$0")"
target=${CARGO_TARGET_DIR:-target}
bin=${1:-}
if [ -z "$bin" ]; then
  bin=$target/${PROFILE:-debug}/filmcraft-margin
fi
CARGO_FLAGS=${CARGO_FLAGS:---locked} exec scripts/check-codecs.sh all "$bin"
