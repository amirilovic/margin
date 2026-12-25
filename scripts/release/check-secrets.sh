#!/usr/bin/env bash
# Usage: scripts/release/check-secrets.sh [--certificate-only]
#
#   --certificate-only   check DEVELOPER_ID_P12 and DEVELOPER_ID_P12_PASSWORD and leave out the
#                        three notary secrets, which may then be unset. The extension publish job
#                        signs but never notarizes, so it never receives them.
#
# Checks the five release secrets and names every bad one, so a wrong secret fails the run in a
# minute and not after a 40 minute build. Prints `check-secrets: <SECRET>: <reason>` per problem
# and exits 1 if there is any. It never prints a value or decoded content.
#
# Environment (all five are required, only the first two with --certificate-only):
#   DEVELOPER_ID_P12           base64 of the Developer ID Application certificate and key (.p12)
#   DEVELOPER_ID_P12_PASSWORD  the password of that file
#   NOTARY_KEY_ID              the App Store Connect API key id (10 upper-case letters or digits)
#   NOTARY_ISSUER_ID           the issuer id (a UUID)
#   NOTARY_KEY_P8              the API key, as the PEM text or the base64 of it (an EC P-256 key)
#   TEAM_ID                    the team the certificate must belong to (default XL5W32NQ9P)
#   CHECK_SECRETS_PLATFORM     Darwin to run the keychain and Apple checks (default: uname -s)
#
# Decoded files live in $RUNNER_TEMP (or a mktemp -d) with mode 0600 and are removed on exit.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib.sh
. "$HERE/lib.sh"
REMOVE_SECRET_DIR=0
secret_dir
cleanup() {
  rm -f -- "$SECRET_DIR"/check-*
  if [ "$REMOVE_SECRET_DIR" = 1 ]; then rm -rf -- "${SECRET_DIR:?}"; fi
}
trap cleanup EXIT
umask 077

CERT_ONLY=0
case ${1:-} in
  --certificate-only) CERT_ONLY=1 ;;
  "") ;;
  *) echo "usage: check-secrets.sh [--certificate-only]" >&2; exit 2 ;;
esac

bad=0
problem() { # secret reason
  echo "check-secrets: $1: $2" >&2
  bad=1
}

# macOS ships bash 3.2, so no associative arrays here.
empty=" "
names="DEVELOPER_ID_P12 DEVELOPER_ID_P12_PASSWORD NOTARY_KEY_ID NOTARY_ISSUER_ID NOTARY_KEY_P8"
if [ "$CERT_ONLY" = 1 ]; then names="DEVELOPER_ID_P12 DEVELOPER_ID_P12_PASSWORD"; fi
for name in $names; do
  if [ -z "${!name:-}" ]; then
    problem "$name" "is empty or not set"
    empty="$empty$name "
  fi
done
isempty() { [[ $empty == *" $1 "* ]]; }

# The certificate and key.
p12=$SECRET_DIR/check-p12
cert=$SECRET_DIR/check-cert.pem
p12_ok=0
if ! isempty DEVELOPER_ID_P12; then
  if ! b64_decode "$DEVELOPER_ID_P12" "$p12"; then
    problem DEVELOPER_ID_P12 "is not base64"
  elif ! openssl asn1parse -inform DER -in "$p12" >/dev/null 2>&1; then
    problem DEVELOPER_ID_P12 "is base64, but not a PKCS#12 file after decoding"
  elif isempty DEVELOPER_ID_P12_PASSWORD; then
    :
  elif ! pkcs12 -in "$p12" -noout; then
    problem DEVELOPER_ID_P12_PASSWORD "does not open DEVELOPER_ID_P12"
  else
    p12_ok=1
  fi
fi
if [ "$p12_ok" = 1 ]; then
  keys=$(pkcs12 -in "$p12" -nocerts -nodes | grep -c -- 'PRIVATE KEY' || true)
  [ "$keys" -gt 0 ] || problem DEVELOPER_ID_P12 "holds no private key"
  pkcs12 -in "$p12" -clcerts -nokeys > "$cert" || true
  if ! openssl x509 -in "$cert" -noout 2>/dev/null; then
    problem DEVELOPER_ID_P12 "holds no certificate"
  else
    cn=$(cert_field "$cert" commonName)
    ou=$(cert_field "$cert" organizationalUnitName)
    case $cn in
      "Developer ID Application:"*) ;;
      *) problem DEVELOPER_ID_P12 "the certificate is not a \"Developer ID Application\" certificate" ;;
    esac
    if [ "$ou" != "$TEAM_ID" ]; then
      problem DEVELOPER_ID_P12 "the certificate belongs to a team other than $TEAM_ID"
    fi
    if ! openssl x509 -in "$cert" -noout -checkend 0 >/dev/null 2>&1; then
      problem DEVELOPER_ID_P12 "the certificate has expired"
    fi
  fi
fi

# The notarization API key.
if [ "$CERT_ONLY" = 1 ]; then
  # The notary secrets are not checked, and p8_ok stays 0, so the Apple call below is skipped.
  empty="$empty NOTARY_KEY_ID NOTARY_ISSUER_ID NOTARY_KEY_P8 "
fi
if ! isempty NOTARY_KEY_ID && [[ ! ${NOTARY_KEY_ID} =~ ^[A-Z0-9]{10}$ ]]; then
  problem NOTARY_KEY_ID "is not 10 upper-case letters or digits"
fi
if ! isempty NOTARY_ISSUER_ID && [[ ! ${NOTARY_ISSUER_ID} =~ ^[0-9A-Fa-f]{8}-([0-9A-Fa-f]{4}-){3}[0-9A-Fa-f]{12}$ ]]; then
  problem NOTARY_ISSUER_ID "is not a UUID"
fi
p8=$SECRET_DIR/check-p8.pem
p8_ok=0
if ! isempty NOTARY_KEY_P8; then
  if ! p8_decode "$NOTARY_KEY_P8" "$p8"; then
    problem NOTARY_KEY_P8 "is neither a PEM private key nor the base64 of one"
  elif [ "$(grep -c . "$p8")" -lt 3 ]; then
    problem NOTARY_KEY_P8 "lost its line breaks; paste the .p8 file with its lines, or store its base64"
  elif ! openssl pkey -in "$p8" -noout >/dev/null 2>&1; then
    problem NOTARY_KEY_P8 "is not a readable PEM private key"
  elif ! openssl pkey -in "$p8" -noout -text 2>/dev/null | grep -e 'prime256v1' -e 'P-256' >/dev/null; then
    problem NOTARY_KEY_P8 "is not an EC P-256 key"
  else
    p8_ok=1
  fi
fi

# macOS only: the keychain accepts the identity, and Apple accepts the API key.
platform=${CHECK_SECRETS_PLATFORM:-$(uname -s)}
if [ "$platform" = Darwin ]; then
  # The Apple call comes first: keychain.sh cleanup also removes the decoded secrets folder.
  if [ "$p8_ok" = 1 ] && ! isempty NOTARY_KEY_ID && ! isempty NOTARY_ISSUER_ID && [ "$bad" = 0 ]; then
    reply=$SECRET_DIR/check-notary.out
    if xcrun notarytool history --key "$p8" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID" \
      --output-format json > "$reply" 2>&1; then
      :
    elif grep -q -i -e '401' -e 'unauthorized' "$reply"; then
      problem NOTARY_KEY_ID "Apple answered 401: NOTARY_KEY_ID, NOTARY_ISSUER_ID and NOTARY_KEY_P8 do not belong together (Apple does not say which one is wrong)"
    elif grep -q -i -e '403' -e 'forbidden' "$reply"; then
      problem NOTARY_KEY_ID "Apple answered 403: the key's role cannot notarize"
    else
      problem NOTARY_KEY_ID "notarytool history failed; Apple's answer is not shown here"
    fi
  fi
  if [ "$p12_ok" = 1 ] && [ "$bad" = 0 ]; then
    kc_dir=$SECRET_DIR/check-keychain
    if GITHUB_OUTPUT='' KEYCHAIN_DIR=$kc_dir "$HERE/keychain.sh" setup >/dev/null; then
      :
    else
      problem DEVELOPER_ID_P12 "the keychain refused the identity (see keychain: above)"
    fi
    KEYCHAIN_DIR=$kc_dir "$HERE/keychain.sh" cleanup >/dev/null 2>&1 || true
  fi
else
  echo "check-secrets: skipped the keychain and Apple checks (they need macOS)"
fi

if [ "$bad" = 1 ]; then exit 1; fi
if [ "$CERT_ONLY" = 1 ]; then
  echo "check-secrets: the two certificate secrets look right"
else
  echo "check-secrets: all five secrets look right"
fi
