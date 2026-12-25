#!/usr/bin/env bash
# The surface trial of spikes/linux-surface: S1 to S6 of its brief, in the session dev.sh started.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
exec "$ROOT/spikes/linux-surface/run.sh" --inside "${LINUX_DEV_SESSION:?run this through dev.sh}" "${LINUX_DEV_OUT:?run this through dev.sh}"
