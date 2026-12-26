#!/usr/bin/env bash
# The surface checks for: figcraft. See scripts/linux/surfaces-run.sh.
set -euo pipefail
SURFACES_EXTS="figcraft" exec "$(dirname "$0")/../surfaces-run.sh"
