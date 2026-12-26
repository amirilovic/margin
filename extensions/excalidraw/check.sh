#!/usr/bin/env bash
# The gates for this extension: the page's model under node, and the manifest's shape. Run by
# scripts/ci/extension.sh. It needs node and jq, not npm: the bundle is built by build.sh.
set -euo pipefail
cd "$(dirname "$0")"
command -v node >/dev/null || { echo "check.sh: needs node" >&2; exit 1; }
command -v jq >/dev/null || { echo "check.sh: needs jq" >&2; exit 1; }
node --test ./page/*.test.js
jq -e '.type == "web" and (.bundled // false) == false
  and (.contributes.fileEditors | length) == 1
  and .contributes.fileEditors[0].text == true
  and (.contributes.fileEditors[0].preview // false) == false
  and .contributes.fileEditors[0].selector == ["*.excalidraw"]
  and (.contributes.fileTypes | length) == 1
  and .contributes.fileTypes[0].selector == ["*.excalidraw"]
  and (.permissions // [] | length) == 0' margin-extension.json >/dev/null \
  || { echo "check.sh: the manifest needs one text editor for *.excalidraw with no preview flag, one file type and no permissions" >&2; exit 1; }
echo "check.sh: ok"
