#!/usr/bin/env bash
# Unpacks the default extensions (Code, HTML, Markdown, Media) for a Windows install.
#
#   scripts/windows/bundled-extensions.sh <dest>
#
# <dest>/extensions/<id>/<version>/ is the layout the app reads from the folder next to margin.exe.
# The archives come from the public extensions release and are checked against the sha256 in its
# index.json. Needs curl, jq and tar.
set -euo pipefail

DEST=${1:?usage: bundled-extensions.sh <dest>}
BASE=${MARGIN_CATALOG_URL:-https://github.com/amirilovic/margin/releases/download/extensions}
TMP=$(mktemp -d)
trap 'rm -rf -- "${TMP:?}"' EXIT

curl -fsSL "$BASE/index.json" -o "$TMP/index.json"
jq -r '.extensions[] | select(.bundled == true) | .platforms.any as $a | select($a != null) | [.id, .version, $a.url, $a.sha256] | @tsv' "$TMP/index.json" |
  while IFS=$'\t' read -r id version url sha; do
    curl -fsSL "$BASE/$url" -o "$TMP/$url"
    got=$(shasum -a 256 "$TMP/$url" | cut -d' ' -f1)
    [ "$got" = "$sha" ] || { echo "bundled-extensions: $url has the wrong sha256" >&2; exit 1; }
    mkdir -p "$DEST/extensions/$id/$version"
    tar -xzf "$TMP/$url" -C "$DEST/extensions/$id/$version"
    [ -f "$DEST/extensions/$id/$version/margin-extension.json" ] || { echo "bundled-extensions: $url holds no margin-extension.json" >&2; exit 1; }
    echo "bundled-extensions: $id $version"
  done
