#!/usr/bin/env bash
# Whether WebKitGTK 4.1 is part of each distribution's default desktop, read from package
# metadata in containers. It checks packages, not a booted desktop.
# sessions: x11
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
exec "$ROOT/spikes/linux-webview/run-availability.sh"
