#!/usr/bin/env bash
# Checks what the manifest names. --no-grammars is accepted for scripts/ci/extension.sh, and the
# module (media.wasm) is built by build.sh, which package-extensions.sh runs.
set -euo pipefail
cd "$(dirname "$0")"
jq -e '.type == "component" and .component.world == "margin:ext/media-view@0.1.0"' margin-extension.json >/dev/null
# That the selector lists every type the core decodes is a core test (editors::media).
