#!/usr/bin/env bash
# Checks what the manifest names. --no-grammars is accepted for scripts/ci/extension.sh, and the
# modules (markdown.wasm, mermaid.wasm, export.wasm) are built by build.sh, which package-extensions.sh runs.
set -euo pipefail
cd "$(dirname "$0")"
jq -e '.type == "component" and .component.world == "margin:ext/blocks-editor@0.1.0"
  and .component.modules.mermaid.world == "margin:ext/figure@0.1.0"
  and .exporter.module == "export.wasm" and .exporter.world == "margin:ext/exporter@0.1.0"
  and (.permissions | index("files.read-sibling"))
  and ([.contributes.fileEditors[0].exports[].id] == ["html", "pdf"])
  and (.contributes.fileEditors[1] | .id == "mermaid" and .text == true and .figure == "mermaid"
       and (.selector | index("*.mmd")) and (.selector | index("*.mermaid")))
  and (.component.modules[.contributes.fileEditors[1].figure].world == "margin:ext/figure@0.1.0")' margin-extension.json >/dev/null
