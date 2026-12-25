#!/usr/bin/env bash
# The WebKitGTK trial (spikes/linux-webview): a helper process draws a page offscreen and a GPUI
# window shows it. Runs scenarios S1 to S6 and the S9 limit probes in each session. See spikes/linux-webview/README.md.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
exec "$ROOT/spikes/linux-webview/run.sh"
