#!/usr/bin/env bash
# The surface checks for: pdfcraft. See scripts/linux/surfaces-run.sh.
set -euo pipefail
SURFACES_EXTS="pdfcraft" exec "$(dirname "$0")/../surfaces-run.sh"
