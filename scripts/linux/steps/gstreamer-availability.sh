#!/usr/bin/env bash
# Which GStreamer packages each desktop installs by default, read from package metadata in
# containers, and which media formats play with them. It checks packages, not a booted desktop.
# sessions: x11
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
exec "$ROOT/scripts/linux/gstreamer-availability.sh"
