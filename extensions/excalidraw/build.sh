#!/usr/bin/env bash
# Builds dist/ (the page's bundle, its stylesheet, Excalidraw's fonts and the licence texts) from
# package.json and package-lock.json. Needs node and npm. Skips the work when dist/ is current for
# the lock and the page's sources. Run by scripts/package-extensions.sh.
set -euo pipefail
cd "$(dirname "$0")"

for tool in node npm shasum; do
  command -v "$tool" >/dev/null || { echo "build.sh: needs $tool on the PATH" >&2; exit 1; }
done

STAMP=node_modules/.margin-build-stamp
want=$( (echo "hooks=${EXCALIDRAW_TEST_HOOKS:-0}"; cat package-lock.json package.json build.sh page/main.jsx page/model.js page/fit.js page/scan.js page/selection.js page/page.css) | shasum -a 256 | cut -d' ' -f1)
if [ -f "$STAMP" ] && [ -f dist/main.js ] && [ "$(cat "$STAMP")" = "$want" ]; then
  echo "build.sh: dist/ is current"
  exit 0
fi

npm ci --ignore-scripts --no-audit --no-fund

rm -rf dist
npx --no-install esbuild page/main.jsx \
  --bundle --format=esm --splitting --minify --conditions=production \
  --define:process.env.NODE_ENV='"production"' --define:__TEST_HOOKS__="$([ "${EXCALIDRAW_TEST_HOOKS:-0}" = 1 ] && echo true || echo false)" \
  --loader:.woff2=file --loader:.png=dataurl \
  --jsx=automatic --target=safari16 \
  --outdir=dist --entry-names=[name] --chunk-names=chunks/[name]-[hash] --asset-names=assets/[name]-[hash] \
  --log-level=warning

# Excalidraw loads its fonts from <asset path>/fonts at run time. Xiaolai (the Chinese and Japanese
# handwriting font, 12 MB) is left out.
PKG=node_modules/@excalidraw/excalidraw
mkdir -p dist/fonts
(cd "$PKG/dist/prod/fonts" && tar -cf - --exclude Xiaolai .) | tar -xf - -C dist/fonts

# Licences. The texts Excalidraw's package does not carry are committed in licenses/ (the MIT text
# of Excalidraw, the OFL or MIT text of each font). React's come from its packages. The archive
# holds the whole licenses/ folder.
cp node_modules/react/LICENSE licenses/React-MIT.txt
cp node_modules/react-dom/LICENSE licenses/ReactDOM-MIT.txt

echo "$want" > "$STAMP"
echo "build.sh: built dist/"
