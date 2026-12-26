#!/usr/bin/env bash
# The surface checks for: wordcraft gridcraft. See scripts/linux/surfaces-run.sh.
set -euo pipefail
SURFACES_EXTS="wordcraft gridcraft" exec "$(dirname "$0")/../surfaces-run.sh"
