#!/usr/bin/env bash
# Fetches the open source editor from github.com/jgraph/drawio at the tag in drawio.lock, checks
# the archive against the hash in that file, and copies the files the page needs into drawio/
# (not committed). The archive stays in target/, which packaging leaves out. A rerun with the
# same lock line and this script does nothing. Needs curl and tar.
set -euo pipefail
cd "$(dirname "$0")"
read -r TAG SHA < drawio.lock
URL=https://codeload.github.com/jgraph/drawio/tar.gz/refs/tags/$TAG
STAMP=drawio/.stamp
WANT="$TAG $SHA $(cksum < build.sh)"
if [ -f "$STAMP" ] && [ "$(cat "$STAMP")" = "$WANT" ] && [ -f drawio/index.html ]; then
  cp page/index.html drawio/index.html
  exit 0
fi
sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}
mkdir -p target
ARCHIVE=target/$TAG.tar.gz
if [ ! -f "$ARCHIVE" ] || [ "$(sha256 "$ARCHIVE")" != "$SHA" ]; then
  echo "build.sh: downloading $URL" >&2
  curl -fsSL --retry 3 -o "$ARCHIVE.part" "$URL"
  mv "$ARCHIVE.part" "$ARCHIVE"
fi
GOT=$(sha256 "$ARCHIVE")
if [ "$GOT" != "$SHA" ]; then
  echo "build.sh: $ARCHIVE has sha256 $GOT, drawio.lock says $SHA" >&2
  exit 1
fi
rm -rf drawio licenses target/unpack
mkdir -p drawio licenses/drawio target/unpack
W=drawio-${TAG#v}/src/main/webapp
tar -xzf "$ARCHIVE" -C target/unpack "drawio-${TAG#v}/LICENSE" \
  "$W/js/bootstrap.js" "$W/js/PreConfig.js" "$W/js/PostConfig.js" "$W/js/app.min.js" \
  "$W/js/extensions.min.js" "$W/js/stencils.min.js" "$W/js/shapes-14-6-5.min.js" \
  "$W/styles" "$W/mxgraph/css" "$W/mxgraph/images" "$W/resources/dia.txt" "$W/images" "$W/img"
SRC=target/unpack/$W
mkdir -p drawio/js drawio/mxgraph drawio/resources
cp "$SRC"/js/*.js drawio/js/
cp -R "$SRC/styles" drawio/styles
cp -R "$SRC/mxgraph/css" drawio/mxgraph/css
cp -R "$SRC/mxgraph/images" drawio/mxgraph/images
cp "$SRC/resources/dia.txt" drawio/resources/dia.txt
cp -R "$SRC/images" drawio/images
# The README of the upstream project asks not to use its logos: the page shows none, so none ships.
rm -f drawio/images/drawlogo* drawio/images/logo-flat* drawio/images/logo.png drawio/images/logo-small.gif drawio/images/logo-white.png
cp -R "$SRC/img" drawio/img
cp "target/unpack/drawio-${TAG#v}/LICENSE" licenses/drawio/LICENSE
# The entry page is Margin's own. It has to sit here because the editor loads js/ and styles/
# relative to the page.
cp page/index.html drawio/index.html
rm -rf target/unpack
echo "$WANT" > "$STAMP"
