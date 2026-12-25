#!/usr/bin/env bash
# Notarizes a signed app, staples the ticket and writes the zip and its sha256 for the release.
#
# Usage: scripts/release/notarize.sh <path to Margin.app>
#
# Environment:
#   NOTARY_KEY_P8, NOTARY_KEY_ID, NOTARY_ISSUER_ID   the App Store Connect API key (see check-secrets.sh)
#   OUT_DIR   where Margin-<version>-macos-arm64.zip and its .sha256 go (default: the app's folder)
#
# When Apple answers anything but Accepted it prints the status and the issues from
# `notarytool log` (Apple's message and the path of each file) and exits 1. When it accepts with
# warnings it prints them. The zip is made again after stapling, because stapling changes the app.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib.sh
. "$HERE/lib.sh"
REMOVE_SECRET_DIR=0
secret_dir
work=$(mktemp -d)
cleanup() {
  rm -f -- "$SECRET_DIR"/notary-*
  rm -rf -- "${work:?}"
  if [ "$REMOVE_SECRET_DIR" = 1 ]; then rm -rf -- "${SECRET_DIR:?}"; fi
}
trap cleanup EXIT
umask 077
die() {
  echo "notarize: $*" >&2
  exit 1
}

APP=${1:?usage: notarize.sh <path to Margin.app>}
[ -d "$APP" ] || die "$APP is not an app folder"
# The runtime-check hook of the update tests exists only in builds with the update-test-key
# feature. Such a build must never be released.
if grep -aq MARGIN_UPDATE_TEST_ACTION "$APP/Contents/MacOS/margin" 2> /dev/null; then
  die "$APP was built with the update-test-key feature and cannot be released"
fi
: "${NOTARY_KEY_P8:?NOTARY_KEY_P8 is not set}"
: "${NOTARY_KEY_ID:?NOTARY_KEY_ID is not set}"
: "${NOTARY_ISSUER_ID:?NOTARY_ISSUER_ID is not set}"
OUT_DIR=${OUT_DIR:-$(dirname "$APP")}
mkdir -p "$OUT_DIR"
VERSION=$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist") || die "cannot read the version from Info.plist"
NAME=Margin-$VERSION-macos-arm64.zip

key=$SECRET_DIR/notary-key.p8
p8_decode "$NOTARY_KEY_P8" "$key" || die "NOTARY_KEY_P8 is neither a PEM private key nor the base64 of one"

echo "notarize: zipping $APP for upload"
ditto -c -k --keepParent "$APP" "$work/upload.zip"

echo "notarize: submitting and waiting up to 45 minutes"
submit_rc=0
xcrun notarytool submit "$work/upload.zip" --key "$key" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID" \
  --wait --timeout 45m --output-format json > "$work/submit.json" 2> "$work/submit.err" || submit_rc=$?
# notarytool can exit non-zero for an Invalid submission and still print its id, so read the id first.
id=$(jq -r '.id // empty' "$work/submit.json" 2>/dev/null || true)
status=$(jq -r '.status // empty' "$work/submit.json" 2>/dev/null || true)
if [ -z "$id" ]; then
  reason=$(jq -r '.message // empty' "$work/submit.json" 2>/dev/null || true)
  die "notarytool submit failed${reason:+: $reason}"
fi
if [ "$submit_rc" != 0 ] && [ "$status" = Accepted ]; then
  die "notarytool submit exited with code $submit_rc"
fi

# Always read the log: Apple's reasons are only there.
xcrun notarytool log "$id" --key "$key" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID" "$work/log.json" >/dev/null 2>&1 ||
  echo "notarize: could not fetch the log for submission $id" >&2

print_issues() { # severity filter: error|warning|all
  jq -r --arg sev "$1" '(.issues // [])[] | select($sev == "all" or (.severity // "error") == $sev)
    | "  " + (.severity // "error") + ": " + (.path // "?") + ": " + (.message // "no message")' "$work/log.json" 2>/dev/null || true
}

if [ "$status" != Accepted ]; then
  echo "notarize: Apple's status for submission $id is ${status:-unknown}, not Accepted" >&2
  print_issues all >&2
  exit 1
fi
warnings=$(print_issues warning)
if [ -n "$warnings" ]; then
  echo "notarize: accepted with warnings:"
  echo "$warnings"
fi

echo "notarize: stapling"
xcrun stapler staple "$APP" >/dev/null || die "stapler staple failed"
xcrun stapler validate "$APP" >/dev/null || die "stapler validate failed"
codesign --verify --strict --deep -vv "$APP" || die "the signature does not verify after stapling"
spctl -a -vvv -t exec "$APP" || die "Gatekeeper (spctl) rejects the app"

rm -f -- "${OUT_DIR:?}/$NAME" "${OUT_DIR:?}/$NAME.sha256"
ditto -c -k --keepParent "$APP" "$OUT_DIR/$NAME"
printf '%s  %s\n' "$(sha256 "$OUT_DIR/$NAME")" "$NAME" > "$OUT_DIR/$NAME.sha256"
echo "notarize: $OUT_DIR/$NAME"
cat "$OUT_DIR/$NAME.sha256"
