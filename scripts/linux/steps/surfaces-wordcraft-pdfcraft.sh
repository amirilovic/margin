#!/usr/bin/env bash
# The surface checks for: wordcraft pdfcraft. See scripts/linux/surfaces-run.sh.
set -euo pipefail
SURFACES_EXTS="wordcraft pdfcraft" exec "$(dirname "$0")/../surfaces-run.sh"
