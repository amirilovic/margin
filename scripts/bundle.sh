#!/bin/bash
# Builds dist/Margin.app: the margin binary, Info.plist with the document types of every built-in
# format and every format an extension in the catalog opens (only for the real bundle id, see
# BUNDLE_ID below), and the icon. Signed ad hoc, or with a Developer ID identity and the hardened
# runtime when SIGN_IDENTITY is set.
#
# Usage: scripts/bundle.sh
#
# Environment:
#   CARGO_TARGET_DIR   where margin is built (default: target/ in this repo).
#   PROFILE            debug or release (default: debug).
#   FEATURES           cargo features for margin, for example `capture` for evidence builds.
#   DIST               output folder (default: dist).
#   BUNDLE_ID, APP_NAME  default dev.margin.Margin and Margin; an evidence build uses others. Evidence
#                      builds declare no document types, so Launch Services never makes them the
#                      default app for a file type or offers them in place of the real app.
#   SIGN_IDENTITY      codesign identity (default -, ad hoc). A Developer ID identity (its SHA-1 hash
#                      or its name) turns on the hardened runtime and a secure timestamp.
#   HARDENED_RUNTIME   1 signs with --options runtime and crates/margin/macos/Margin.entitlements
#                      (default 0, or 1 when SIGN_IDENTITY is not -). With - the signature stays
#                      ad hoc and takes no timestamp, so the run needs no network.
#   SIGN_KEYCHAIN      keychain that holds the identity (optional; default is the search list).
#
# The licences (LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-NOTICES.md and licenses/) are copied into
# Contents/Resources, and each default extension's archive carries its own.
#
# The default extensions (the catalog entries marked "bundled") are unpacked into
# Contents/Resources/extensions/<id>/<version>, so a fresh Margin opens its files with no network.
# They come from dist/catalog, so run scripts/package-extensions.sh first.
#
# The catalog's file types come from dist/catalog/index.json (scripts/package-extensions.sh);
# without one, from the manifests in extensions/*.
set -euo pipefail
shopt -s nullglob

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
PROFILE=${PROFILE:-debug}
FEATURES=${FEATURES:-}
DIST=${DIST:-$ROOT/dist}
BUNDLE_ID=${BUNDLE_ID:-dev.margin.Margin}
APP_NAME=${APP_NAME:-Margin}
ICON=$ROOT/designs/icon/Margin.icns
CATALOG=$ROOT/dist/catalog/index.json

die() {
  echo "bundle: $*" >&2
  exit 1
}
command -v jq >/dev/null || die "needs jq"
[ -f "$ICON" ] || die "$ICON is missing; run scripts/icon.sh"

case $PROFILE in
  debug) flags=() ;;
  release) flags=(--release) ;;
  *) die "PROFILE is debug or release" ;;
esac
if [ -n "$FEATURES" ]; then flags+=(--features "$FEATURES"); fi
cargo build --manifest-path "$ROOT/Cargo.toml" --target-dir "$TARGET" -p margin --bin margin ${flags[@]+"${flags[@]}"}
BIN=$TARGET/$PROFILE/margin
[ -x "$BIN" ] || die "$BIN is not built"

VERSION=$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "margin") | .version')

APP=$DIST/$APP_NAME.app
rm -rf -- "${APP:?}"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/margin"
cp "$ICON" "$APP/Contents/Resources/Margin.icns"
cp "$ROOT/crates/margin/HELP.md" "$APP/Contents/Resources/Margin Help.md"
cp "$ROOT/crates/margin-control/SKILL.md" "$APP/Contents/Resources/SKILL.md"
# The licences: Margin's own, the third-party notices and the full texts they point to.
for file in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md; do
  [ -f "$ROOT/$file" ] || die "$ROOT/$file is missing"
  cp "$ROOT/$file" "$APP/Contents/Resources/$file"
done
cp -R "$ROOT/licenses" "$APP/Contents/Resources/licenses"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# The default extensions: each bundled catalog entry's archive, unpacked.
if [ -f "$CATALOG" ]; then
  while IFS=$'\t' read -r id version archive; do
    [ -n "$id" ] || continue
    dest=$APP/Contents/Resources/extensions/$id/$version
    mkdir -p "$dest"
    tar -xzf "$ROOT/dist/catalog/$archive" -C "$dest"
    [ -f "$dest/margin-extension.json" ] || die "$archive holds no margin-extension.json"
    echo "bundle: default extension $id $version"
  done < <(jq -r '.extensions[] | select(.bundled == true) | [.id, .version, (.platforms.any // .platforms["macos-arm64"]).url] | @tsv' "$CATALOG")
fi

# Text for the plist, with &, < and > escaped.
xml() {
  printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
}

# One document type: name, then its file extensions.
doc_type() {
  local name
  name=$(xml "$1")
  shift
  printf '    <dict>\n      <key>CFBundleTypeName</key><string>%s</string>\n' "$name"
  printf '      <key>CFBundleTypeRole</key><string>Editor</string>\n'
  printf '      <key>LSHandlerRank</key><string>Alternate</string>\n'
  printf '      <key>CFBundleTypeExtensions</key>\n      <array>\n'
  local ext
  for ext in "$@"; do printf '        <string>%s</string>\n' "$(xml "$ext")"; done
  printf '      </array>\n    </dict>\n'
}

# name<TAB>extensions, one extension per catalog or manifest entry.
extension_types() {
  if [ -f "$CATALOG" ]; then
    jq -e '.extensions | type == "array"' "$CATALOG" >/dev/null || die "$CATALOG has no extensions list"
    jq -r '.extensions[] | [.name, ([.selector[] | select(startswith("*.")) | ltrimstr("*.")] | join(" "))] | @tsv' "$CATALOG"
  else
    for manifest in "$ROOT"/extensions/*/margin-extension.json; do
      jq -r '[.name, ([.contributes.fileEditors[].selector[] | select(startswith("*.")) | ltrimstr("*.")] | unique | join(" "))] | @tsv' "$manifest"
    done
  fi
}

extension_types > /dev/null || die "cannot read the extensions' file types"
types=$(
  doc_type "Markdown" md markdown
  doc_type "Plain text" txt text
  doc_type "Rust" rs
  doc_type "TOML" toml
  doc_type "JSON" json jsonc
  doc_type "JavaScript" js mjs cjs jsx
  doc_type "TypeScript" ts mts cts tsx
  doc_type "Python" py pyi
  doc_type "Shell script" sh bash zsh
  while IFS=$'\t' read -r name exts; do
    [ -n "$exts" ] || continue
    # shellcheck disable=SC2086
    doc_type "$name document" $exts
  done < <(extension_types)
)

document_types=
if [ "$BUNDLE_ID" = dev.margin.Margin ]; then
  document_types="  <key>CFBundleDocumentTypes</key>
  <array>
$types
  </array>
"
fi

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleName</key><string>$APP_NAME</string>
  <key>CFBundleDisplayName</key><string>$APP_NAME</string>
  <key>CFBundleExecutable</key><string>margin</string>
  <key>CFBundleIconFile</key><string>Margin</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
$document_types</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null

SIGN_IDENTITY=${SIGN_IDENTITY:--}
if [ "$SIGN_IDENTITY" = - ]; then HARDENED_RUNTIME=${HARDENED_RUNTIME:-0}; else HARDENED_RUNTIME=${HARDENED_RUNTIME:-1}; fi
SIGN_KEYCHAIN=${SIGN_KEYCHAIN:-}
if [ "$SIGN_IDENTITY" = - ] && [ "$HARDENED_RUNTIME" = 0 ]; then
  codesign --force --sign - "$APP" 2>/dev/null
  codesign --verify "$APP"
else
  ENTITLEMENTS=$ROOT/crates/margin/macos/Margin.entitlements
  [ -f "$ENTITLEMENTS" ] || die "$ENTITLEMENTS is missing"
  # Signing writes into the bundle, so any quarantine or resource-fork attribute goes first.
  xattr -cr "$APP"
  sign_args=(--force --sign "$SIGN_IDENTITY")
  if [ -n "$SIGN_KEYCHAIN" ]; then sign_args+=(--keychain "$SIGN_KEYCHAIN"); fi
  runtime_args=()
  if [ "$HARDENED_RUNTIME" = 1 ]; then runtime_args+=(--options runtime); fi
  if [ "$SIGN_IDENTITY" != - ]; then runtime_args+=(--timestamp); fi
  # Inside out: every other Mach-O first (the bundled extensions hold none today), then the main
  # executable with its entitlements, then the app. Anything changed after this breaks the seal.
  while IFS= read -r -d '' file; do
    [ "$file" != "$APP/Contents/MacOS/margin" ] || continue
    kind=$(file -b "$file")
    if [[ $kind == *Mach-O* ]]; then
      echo "bundle: signing $file"
      codesign "${sign_args[@]}" ${runtime_args[@]+"${runtime_args[@]}"} "$file" || die "codesign failed for $file"
    fi
  done < <(find "$APP" -type f -print0)
  entitlement_args=()
  if [ "$HARDENED_RUNTIME" = 1 ]; then entitlement_args+=(--entitlements "$ENTITLEMENTS"); fi
  codesign "${sign_args[@]}" ${runtime_args[@]+"${runtime_args[@]}"} ${entitlement_args[@]+"${entitlement_args[@]}"} \
    "$APP/Contents/MacOS/margin" || die "codesign failed for the main executable"
  codesign "${sign_args[@]}" ${runtime_args[@]+"${runtime_args[@]}"} ${entitlement_args[@]+"${entitlement_args[@]}"} \
    "$APP" || die "codesign failed for the app"
  codesign --verify --strict --deep -vv "$APP" || die "the signature does not verify"
fi
echo "bundle: $APP ($VERSION, $PROFILE${FEATURES:+, features $FEATURES})"
if listing=$(plutil -extract CFBundleDocumentTypes json -o - "$APP/Contents/Info.plist" 2>/dev/null); then
  printf '%s\n' "$listing" |
    jq -r '.[] | "  \(.CFBundleTypeName): \(.CFBundleTypeExtensions | join(" "))"'
else
  echo "bundle: no document types"
fi
