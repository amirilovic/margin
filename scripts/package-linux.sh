#!/usr/bin/env bash
# Builds dist/Margin-<version>-linux-x64.AppImage and its .sha256 on Linux x86_64 (the CI job runs it
# on ubuntu-22.04, so the binary needs no glibc newer than 2.35).
#
#   AppDir/AppRun, margin.desktop, margin.png, .DirIcon
#   AppDir/usr/bin/margin, margin-webview
#   AppDir/usr/share/margin/extensions/<id>/<version>/...   the default extensions, unpacked
#   AppDir/usr/share/icons/hicolor/{256x256,512x512}/apps/margin.png
#   AppDir/usr/share/licenses/margin/                        the licences and THIRD-PARTY-NOTICES.md
#
# It builds margin and margin-webview in release, packs the default extensions (the catalog entries
# marked "bundled") with scripts/package-extensions.sh when dist/catalog lacks them, and lets a
# pinned appimagetool write the AppImage. The tool is downloaded into a temporary folder and its
# sha256 is checked; it is never committed. Its type 2 runtime is static and goes into the file, so
# THIRD-PARTY-NOTICES.md names it.
#
# Usage: scripts/package-linux.sh
#
# Environment:
#   CARGO_TARGET_DIR   where margin is built (default: target/ in this repo).
#   FEATURES           cargo features for margin, for example `capture` for the evidence build of
#                      scripts/linux/steps/appimage.sh. The file is then named
#                      Margin-<version>-linux-x64-<features>.AppImage and is never released.
#   SKIP_BUILD         1 uses the binaries already in $CARGO_TARGET_DIR/release.
#   CATALOG_DIR        the packed catalog (default: dist/catalog).
#   DIST               output folder (default: dist).
#   APPIMAGETOOL       a copy of appimagetool-x86_64.AppImage to use instead of downloading. Its
#                      sha256 is checked all the same.
set -euo pipefail

APPIMAGETOOL_VERSION=1.9.1
APPIMAGETOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
APPIMAGETOOL_URL=https://github.com/AppImage/appimagetool/releases/download/$APPIMAGETOOL_VERSION/appimagetool-x86_64.AppImage

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
CATALOG_DIR=${CATALOG_DIR:-$ROOT/dist/catalog}
DIST=${DIST:-$ROOT/dist}

die() {
  echo "package-linux: $*" >&2
  exit 1
}
[ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] || die "this builds for Linux x86_64 only"
for tool in jq tar sha256sum curl; do command -v "$tool" > /dev/null || die "needs $tool"; done

for file in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md designs/icon/margin-256.png designs/icon/margin-512.png crates/margin/HELP.md; do
  [ -f "$ROOT/$file" ] || die "$ROOT/$file is missing"
done

if [ "${SKIP_BUILD:-0}" != 1 ]; then
  features=()
  if [ -n "${FEATURES:-}" ]; then features=(--features "$FEATURES"); fi
  cargo build --manifest-path "$ROOT/Cargo.toml" --locked --release --target-dir "$TARGET" -p margin --bin margin ${features[@]+"${features[@]}"}
  cargo build --manifest-path "$ROOT/Cargo.toml" --locked --release --target-dir "$TARGET" -p margin-webview
fi
for bin in margin margin-webview; do
  [ -x "$TARGET/release/$bin" ] || die "$TARGET/release/$bin is not built"
done

VERSION=$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "margin") | .version')
[ -n "$VERSION" ] || die "cannot read the version of margin"

# The default extensions: the ids of the manifests marked bundled, packed unless the catalog has them.
bundled_ids=()
for manifest in "$ROOT"/extensions/*/margin-extension.json; do
  if jq -e '.bundled == true' "$manifest" > /dev/null; then
    bundled_ids+=("$(basename "$(dirname "$manifest")")")
  fi
done
[ ${#bundled_ids[@]} -gt 0 ] || die "no bundled extension in $ROOT/extensions"
catalog_has_all() {
  [ -f "$CATALOG_DIR/index.json" ] || return 1
  local manifest id version archive
  for name in "${bundled_ids[@]}"; do
    manifest=$ROOT/extensions/$name/margin-extension.json
    id=$(jq -r .id "$manifest")
    version=$(jq -r .version "$manifest")
    archive=$(jq -r --arg id "$id" --arg v "$version" '.extensions[] | select(.id == $id and .version == $v) | (.platforms.any // .platforms["linux-x64"]).url // empty' "$CATALOG_DIR/index.json")
    [ -n "$archive" ] && [ -f "$CATALOG_DIR/$archive" ] || return 1
  done
}
if ! catalog_has_all; then
  # The code extension's build.sh needs the tree-sitter CLI at the version it names.
  export PATH="$HOME/.local/bin:$PATH"
  if ! command -v tree-sitter > /dev/null; then
    cargo install tree-sitter-cli --version 0.27.3 --locked --root "$HOME/.local"
  fi
  CATALOG_DIR=$CATALOG_DIR "$ROOT/scripts/package-extensions.sh" "${bundled_ids[@]}"
fi
catalog_has_all || die "$CATALOG_DIR does not hold every default extension (${bundled_ids[*]})"

STAGE=$(mktemp -d)
trap 'rm -rf -- "${STAGE:?}"' EXIT
APPDIR=$STAGE/AppDir
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/margin/extensions" "$APPDIR/usr/share/licenses/margin"
for bin in margin margin-webview; do
  install -m 0755 "$TARGET/release/$bin" "$APPDIR/usr/bin/$bin"
  strip --strip-unneeded "$APPDIR/usr/bin/$bin" || true
done
cp "$ROOT/crates/margin/HELP.md" "$APPDIR/usr/share/margin/Margin Help.md"
for file in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md; do
  cp "$ROOT/$file" "$APPDIR/usr/share/licenses/margin/$file"
done
cp -R "$ROOT/licenses" "$APPDIR/usr/share/licenses/margin/licenses"

for size in 256 512; do
  mkdir -p "$APPDIR/usr/share/icons/hicolor/${size}x${size}/apps"
  cp "$ROOT/designs/icon/margin-$size.png" "$APPDIR/usr/share/icons/hicolor/${size}x${size}/apps/margin.png"
done
cp "$ROOT/designs/icon/margin-256.png" "$APPDIR/margin.png"
ln -s margin.png "$APPDIR/.DirIcon"

while IFS=$'\t' read -r id version archive; do
  [ -n "$id" ] || continue
  dest=$APPDIR/usr/share/margin/extensions/$id/$version
  mkdir -p "$dest"
  tar -xzf "$CATALOG_DIR/$archive" -C "$dest"
  [ -f "$dest/margin-extension.json" ] || die "$archive holds no margin-extension.json"
  echo "package-linux: default extension $id $version"
done < <(jq -r '.extensions[] | select(.bundled == true) | [.id, .version, (.platforms.any // .platforms["linux-x64"]).url] | @tsv' "$CATALOG_DIR/index.json")

# AppRun changes nothing about the window system: GPUI picks Wayland or X11 as it does outside the image.
cat > "$APPDIR/AppRun" << 'APPRUN'
#!/bin/sh
HERE=$(dirname "$(readlink -f "$0")")
exec "$HERE/usr/bin/margin" "$@"
APPRUN
chmod 0755 "$APPDIR/AppRun"

cat > "$APPDIR/margin.desktop" << 'DESKTOP'
[Desktop Entry]
Type=Application
Version=1.0
Name=Margin
Comment=An editor for any file, with a coding agent for each
Exec=margin %F
Icon=margin
Terminal=false
Categories=Utility;TextEditor;
StartupWMClass=margin
DESKTOP
mkdir -p "$APPDIR/usr/share/applications"
cp "$APPDIR/margin.desktop" "$APPDIR/usr/share/applications/margin.desktop"

# The pinned appimagetool.
TOOL=$STAGE/appimagetool
if [ -n "${APPIMAGETOOL:-}" ]; then
  cp "$APPIMAGETOOL" "$TOOL"
else
  curl --fail --silent --show-error --location --retry 3 --output "$TOOL" "$APPIMAGETOOL_URL"
fi
echo "$APPIMAGETOOL_SHA256  $TOOL" | sha256sum --check --quiet - || die "appimagetool $APPIMAGETOOL_VERSION does not match its pinned sha256"
chmod 0755 "$TOOL"

mkdir -p "$DIST"
OUT=$DIST/Margin-$VERSION-linux-x64${FEATURES:+-${FEATURES//[^A-Za-z0-9]/-}}.AppImage
rm -f -- "$OUT" "$OUT.sha256"
# --appimage-extract-and-run: the build machine may have no FUSE.
ARCH=x86_64 "$TOOL" --appimage-extract-and-run --no-appstream "$APPDIR" "$OUT"
[ -f "$OUT" ] || die "appimagetool wrote no $OUT"
chmod 0755 "$OUT"
(cd "$DIST" && sha256sum "$(basename "$OUT")" > "$(basename "$OUT").sha256")
echo "package-linux: $OUT ($(wc -c < "$OUT" | tr -d ' ') bytes)"
cat "$OUT.sha256"
