#!/usr/bin/env bash
# The surface checks for: gridcraft deckcraft. See scripts/linux/surfaces-run.sh.
set -euo pipefail
SURFACES_EXTS="gridcraft deckcraft" exec "$(dirname "$0")/../surfaces-run.sh"
