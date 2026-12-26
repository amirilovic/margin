#!/usr/bin/env bash
# The surface checks for: wordcraft. See scripts/linux/surfaces-run.sh.
set -euo pipefail
SURFACES_EXTS="wordcraft" exec "$(dirname "$0")/../surfaces-run.sh"
