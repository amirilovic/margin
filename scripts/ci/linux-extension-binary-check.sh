#!/usr/bin/env bash
# The executables of a Linux extension link no GTK, WebKitGTK or GStreamer, and nothing newer than
# the glibc of ubuntu-22.04 (2.35): scripts/ci/linux-extension-binary-check.sh <executable>...
set -euo pipefail
[ $# -gt 0 ] || { echo "usage: linux-extension-binary-check.sh <executable>..." >&2; exit 2; }
FORBIDDEN='libgtk|libgdk|libwebkit|libjavascriptcore|libsoup|libgstreamer|libgst[a-z]'
MAX_GLIBC=2.35
status=0
for bin in "$@"; do
  [ -x "$bin" ] || { echo "linux-extension-binary-check: $bin is not built" >&2; status=1; continue; }
  if bad=$(ldd "$bin" | grep -E "$FORBIDDEN"); then
    echo "linux-extension-binary-check: $bin links libraries an extension must not use:" >&2
    echo "$bad" >&2
    status=1
  fi
  newest=$(objdump -T "$bin" 2>/dev/null | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -n 1)
  if [ -n "$newest" ] && [ "$(printf '%s\n%s\n' "$newest" "$MAX_GLIBC" | sort -V | tail -n 1)" != "$MAX_GLIBC" ]; then
    echo "linux-extension-binary-check: $bin needs glibc $newest, newer than $MAX_GLIBC" >&2
    status=1
  fi
  echo "linux-extension-binary-check: $bin ok (glibc ${newest:-none})"
done
exit "$status"
