#!/usr/bin/env bash
# The surface checks for: wordcraft pdfcraft gridcraft. See scripts/linux/surfaces-run.sh.
set -euo pipefail
SURFACES_EXTS="wordcraft pdfcraft gridcraft" exec "$(dirname "$0")/../surfaces-run.sh"
