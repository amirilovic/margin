# shellcheck shell=bash
# shellcheck disable=SC2034
# Shared helpers for the release scripts. Source it; it never prints a secret.
# Nothing here turns on `set -x`, and no secret goes on a command line: openssl reads passwords
# from the environment (-passin env:NAME) and the scripts write decoded values to files made
# with umask 077.

TEAM_ID=${TEAM_ID:-XL5W32NQ9P}

# secret_dir: the private folder for decoded secrets. $RUNNER_TEMP in CI, a mktemp -d locally.
# It sets SECRET_DIR and, when it made the folder itself, REMOVE_SECRET_DIR=1.
secret_dir() {
  [ -z "${SECRET_DIR:-}" ] || return 0
  umask 077
  if [ -n "${RUNNER_TEMP:-}" ]; then
    SECRET_DIR=$RUNNER_TEMP/margin-release-secrets
    mkdir -p "$SECRET_DIR"
    chmod 700 "$SECRET_DIR"
  else
    SECRET_DIR=$(mktemp -d)
    REMOVE_SECRET_DIR=1
  fi
}

# b64_decode <value> <out file>: decodes base64 (with or without line breaks). Returns 1 when the
# value is not base64.
b64_decode() {
  local clean
  clean=$(printf '%s' "$1" | tr -d '[:space:]')
  [ -n "$clean" ] || return 1
  [[ $clean =~ ^[A-Za-z0-9+/]+=*$ ]] || return 1
  printf '%s' "$clean" | openssl base64 -d -A -out "$2" 2>/dev/null
}

# pkcs12 <args...>: openssl pkcs12 with the password from $DEVELOPER_ID_P12_PASSWORD, trying the
# legacy algorithms when the default provider refuses an old file. Output goes to stdout, errors
# are dropped, and the status says whether either attempt worked.
pkcs12() {
  openssl pkcs12 "$@" -passin env:DEVELOPER_ID_P12_PASSWORD 2>/dev/null ||
    openssl pkcs12 -legacy "$@" -passin env:DEVELOPER_ID_P12_PASSWORD 2>/dev/null
}

# p8_decode <value> <out file>: writes the PEM private key from a value that is a PEM or the base64
# of one. Returns 1 when it is neither.
p8_decode() {
  local value=$1 out=$2 tmp
  if [[ $value == *"-----BEGIN"* ]]; then
    printf '%s\n' "$value" > "$out"
    return 0
  fi
  tmp=$out.raw
  b64_decode "$value" "$tmp" || { rm -f "$tmp"; return 1; }
  if grep -q -- '-----BEGIN' "$tmp"; then
    mv "$tmp" "$out"
    return 0
  fi
  rm -f "$tmp"
  return 1
}

# cert_field <cert pem> <openssl subject field name>: for example commonName.
cert_field() {
  openssl x509 -in "$1" -noout -subject -nameopt multiline,utf8 2>/dev/null |
    awk -v key="$2" '$1 == key { sub(/^[^=]*= /, ""); print; exit }'
}

# sha256 <file>: the hash only.
sha256() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{ print $1 }'
  else
    sha256sum "$1" | awk '{ print $1 }'
  fi
}
