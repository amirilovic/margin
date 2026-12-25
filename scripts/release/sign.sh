#!/usr/bin/env bash
# Signs the update manifest with the Ed25519 key in UPDATE_SIGNING_KEY.
#
# Usage:
#   scripts/release/sign.sh check <key id>
#       Checks the secret and prints one ok line, or one line `sign: UPDATE_SIGNING_KEY: <reason>`
#       and exits 1. It never prints the key or any part of it.
#   scripts/release/sign.sh sign <inner manifest file> <key id>
#       Runs the same check, then prints the outer JSON (margin-update.json) to stdout.
#
# Environment:
#   UPDATE_SIGNING_KEY   the private key as PEM text or the base64 of a PEM file
#   KEY_FILE             a PEM file to use instead of UPDATE_SIGNING_KEY (the tests use it)
#
# The key id names a public key file, crates/margin/update-keys/<id>.pub. The private key must
# match it, so a wrong secret fails before anything is built. The decoded key lives in
# $RUNNER_TEMP (or a mktemp -d) with mode 0600 and is removed on exit. Nothing here turns on `set -x`.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=scripts/release/lib.sh
. "$HERE/lib.sh"
KEYS_DIR=${UPDATE_KEYS_DIR:-$HERE/../../crates/margin/update-keys}
REMOVE_SECRET_DIR=0
secret_dir
cleanup() {
  rm -f -- "$SECRET_DIR"/sign-*
  if [ "$REMOVE_SECRET_DIR" = 1 ]; then rm -rf -- "${SECRET_DIR:?}"; fi
}
trap cleanup EXIT
umask 077

bad() {
  echo "sign: UPDATE_SIGNING_KEY: $*" >&2
  exit 1
}

# The start of an Ed25519 public key in SPKI DER, as base64.
SPKI_B64=MCowBQYDK2VwAyEA

# check_key <key id>: leaves the decoded key in $KEY and exits through bad() when it is wrong.
check_key() {
  local id=$1 pub want have
  [[ $id =~ ^[A-Za-z0-9._-]+$ ]] || bad "the key id \"$id\" is not letters, digits, dots, dashes and underscores"
  KEY=$SECRET_DIR/sign-key.pem
  if [ -n "${KEY_FILE:-}" ]; then
    [ -s "$KEY_FILE" ] || bad "KEY_FILE is empty or missing"
    cp "$KEY_FILE" "$KEY"
  else
    [ -n "${UPDATE_SIGNING_KEY:-}" ] || bad "is empty or not set"
    p8_decode "$UPDATE_SIGNING_KEY" "$KEY" || bad "is neither a PEM nor the base64 of one"
  fi
  have=$(openssl pkey -in "$KEY" -pubout -outform DER 2> /dev/null | openssl base64 -A 2> /dev/null) ||
    bad "is not a private key"
  [ -n "$have" ] || bad "is not a private key"
  [[ $have == "$SPKI_B64"* ]] || bad "is not an Ed25519 key"
  pub=$KEYS_DIR/$id.pub
  [ -f "$pub" ] || bad "has no public key file for the id $id (crates/margin/update-keys/$id.pub)"
  want=$(openssl pkey -pubin -in "$pub" -outform DER 2> /dev/null | openssl base64 -A 2> /dev/null) || want=
  [ -n "$want" ] || bad "the public key file for the id $id does not parse"
  [ "$want" = "$have" ] || bad "does not match crates/margin/update-keys/$id.pub"
}

case ${1:-} in
  check)
    ID=${2:?usage: sign.sh check <key id>}
    check_key "$ID"
    echo "sign: ok, UPDATE_SIGNING_KEY is an Ed25519 key that matches update-keys/$ID.pub"
    ;;
  sign)
    INNER=${2:?usage: sign.sh sign <inner manifest file> <key id>}
    ID=${3:?usage: sign.sh sign <inner manifest file> <key id>}
    [ -f "$INNER" ] || { echo "sign: $INNER is missing" >&2; exit 1; }
    check_key "$ID"
    sig=$SECRET_DIR/sign-signature.bin
    openssl pkeyutl -sign -rawin -inkey "$KEY" -in "$INNER" -out "$sig" 2> /dev/null ||
      { echo "sign: openssl could not sign (it needs OpenSSL 3)" >&2; exit 1; }
    jq -c -n --arg key "$ID" --arg signature "$(openssl base64 -A -in "$sig")" --rawfile manifest "$INNER" \
      '{format: 1, key: $key, signature: $signature, manifest: $manifest}'
    ;;
  *)
    echo "usage: sign.sh check <key id> | sign <inner manifest file> <key id>" >&2
    exit 2
    ;;
esac
