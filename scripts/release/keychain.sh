#!/usr/bin/env bash
# A temporary keychain that holds the Developer ID identity, for codesign.
#
# Usage: scripts/release/keychain.sh setup | cleanup
#
#   setup    decodes DEVELOPER_ID_P12 (with DEVELOPER_ID_P12_PASSWORD), imports it into a new
#            keychain with a random password, lets codesign use the key without a prompt, and adds the
#            keychain to the user's search list. It prints only the identity's SHA-1 hash and
#            "Developer ID Application, team <id>, valid until <date>". In CI it also writes
#            identity=<hash> and keychain=<path> to $GITHUB_OUTPUT.
#   cleanup  restores the search list and deletes the keychain, every file setup wrote and the
#            decoded secrets in $RUNNER_TEMP/margin-release-secrets.
#            It succeeds when there is nothing to clean up.
#
# Environment:
#   KEYCHAIN_DIR   where it keeps its files (default: $RUNNER_TEMP/margin-release-keychain, or
#                  $TMPDIR/margin-release-keychain). Mode 0700.
#
# It does not depend on the app, so the extension signing can use it too. The random password and
# the re-encoded p12 are throwaway values that exist only for this keychain.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib.sh
. "$HERE/lib.sh"
umask 077
DIR=${KEYCHAIN_DIR:-${RUNNER_TEMP:-${TMPDIR:-/tmp}}/margin-release-keychain}
KEYCHAIN=$DIR/margin-release.keychain-db
die() {
  echo "keychain: $*" >&2
  exit 1
}

setup() {
  [ "$(uname -s)" = Darwin ] || die "needs macOS"
  : "${DEVELOPER_ID_P12:?DEVELOPER_ID_P12 is not set}"
  : "${DEVELOPER_ID_P12_PASSWORD:?DEVELOPER_ID_P12_PASSWORD is not set}"
  mkdir -p "$DIR"
  chmod 700 "$DIR"
  trap 'rm -f -- "$DIR/original.p12" "$DIR/identity.pem" "$DIR/import.p12"' EXIT
  b64_decode "$DEVELOPER_ID_P12" "$DIR/original.p12" || die "DEVELOPER_ID_P12 is not base64"
  # Re-encode with a throwaway password and algorithms `security import` reads, so the real
  # password never goes on a command line.
  KC_PASSWORD=$(openssl rand -hex 24)
  export KC_PASSWORD
  pkcs12 -in "$DIR/original.p12" -nodes > "$DIR/identity.pem" || die "DEVELOPER_ID_P12_PASSWORD does not open DEVELOPER_ID_P12"
  pkcs12 -in "$DIR/original.p12" -clcerts -nokeys > "$DIR/cert.pem" || die "the p12 holds no certificate"
  openssl pkcs12 -export -in "$DIR/identity.pem" -out "$DIR/import.p12" -passout env:KC_PASSWORD \
    -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 2>/dev/null || die "cannot re-encode the p12"
  security list-keychains -d user | tr -d '"' | sed 's/^ *//' > "$DIR/search-list"
  security create-keychain -p "$KC_PASSWORD" "$KEYCHAIN"
  security set-keychain-settings -lut 21600 "$KEYCHAIN"
  security unlock-keychain -p "$KC_PASSWORD" "$KEYCHAIN"
  security import "$DIR/import.p12" -k "$KEYCHAIN" -P "$KC_PASSWORD" -T /usr/bin/codesign -T /usr/bin/security >/dev/null ||
    die "the keychain refused the p12"
  security set-key-partition-list -S apple-tool:,apple: -s -k "$KC_PASSWORD" "$KEYCHAIN" >/dev/null 2>&1 ||
    die "cannot let codesign use the key"
  # shellcheck disable=SC2046
  security list-keychains -d user -s "$KEYCHAIN" $(cat "$DIR/search-list")
  hash=$(openssl x509 -in "$DIR/cert.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')
  security find-identity "$KEYCHAIN" | grep "$hash" >/dev/null || die "the keychain holds no signing identity for the certificate"
  expiry=$(openssl x509 -in "$DIR/cert.pem" -noout -enddate | sed 's/notAfter=//')
  cn=$(cert_field "$DIR/cert.pem" commonName)
  kind=${cn%%:*}
  team=$(cert_field "$DIR/cert.pem" organizationalUnitName)
  rm -f "$DIR/original.p12" "$DIR/identity.pem" "$DIR/import.p12"
  echo "identity $hash"
  echo "$kind, team $team, valid until $expiry"
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    {
      echo "identity=$hash"
      echo "keychain=$KEYCHAIN"
    } >> "$GITHUB_OUTPUT"
  fi
}

cleanup() {
  # The decoded secrets of the other release scripts, when they were not removed.
  if [ -n "${RUNNER_TEMP:-}" ]; then rm -rf -- "${RUNNER_TEMP:?}/margin-release-secrets"; fi
  [ -d "$DIR" ] || exit 0
  if [ "$(uname -s)" = Darwin ]; then
    if [ -f "$DIR/search-list" ]; then
      # shellcheck disable=SC2046
      security list-keychains -d user -s $(cat "$DIR/search-list") 2>/dev/null || true
    fi
    security delete-keychain "$KEYCHAIN" 2>/dev/null || true
  fi
  rm -rf -- "${DIR:?}"
}

case ${1:-} in
  setup) setup ;;
  cleanup) cleanup ;;
  *) die "usage: keychain.sh setup | cleanup" ;;
esac
