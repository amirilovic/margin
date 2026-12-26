#!/usr/bin/env bash
# The gates for this extension: the page's tests under node, and the manifest has the one file
# editor and the file type it promises. Run by scripts/ci/extension.sh.
set -euo pipefail
cd "$(dirname "$0")"
node --test page/*.test.js
command -v jq >/dev/null || { echo "check.sh: needs jq" >&2; exit 1; }
jq -e '.type == "web" and .web.entry == "drawio/index.html"
  and (.contributes.fileEditors | length == 1)
  and .contributes.fileEditors[0].text == true
  and .contributes.fileEditors[0].selector == ["*.drawio"]
  and (.contributes.fileTypes | length == 1)
  and .contributes.fileTypes[0].selector == ["*.drawio"]
  and (has("permissions") | not)' margin-extension.json >/dev/null \
  || { echo "check.sh: the manifest needs a web entry, one text file editor for *.drawio, the file type and no permissions" >&2; exit 1; }
# The trademark rule: the name and description say what this is and that it is not draw.io's.
jq -e '(.name | test("draw\\.io"; "i") | not) and (.description | test("not made by or affiliated with draw\\.io"; "i"))' margin-extension.json >/dev/null \
  || { echo "check.sh: the name must not use draw.io, and the description must say the extension is not affiliated" >&2; exit 1; }
echo "check.sh: manifest ok"
