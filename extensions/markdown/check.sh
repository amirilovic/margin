#!/usr/bin/env bash
# Checks what the manifest names. --no-grammars is accepted for scripts/ci/extension.sh, and the
# modules (markdown.wasm, mermaid.wasm) are built by build.sh, which package-extensions.sh runs.
set -euo pipefail
cd "$(dirname "$0")"
jq -e '.type == "component" and .component.world == "margin:ext/blocks-editor@0.1.0"
  and .component.modules.mermaid.world == "margin:ext/figure@0.1.0"' margin-extension.json >/dev/null
