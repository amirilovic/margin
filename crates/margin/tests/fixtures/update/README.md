# Update manifest test fixture

`margin-update.json` is a signed update manifest for the tests. It is signed with the test key
`test-key.pem`, whose public half is `crates/margin/update-keys/test.pub`. The private key is
committed on purpose. Margin accepts the key id `test` only under `cfg(test)` or the
`update-test-key` feature, and no release build enables that feature.

`manifest.json` is the inner JSON, with no trailing newline. These commands make the fixture from it
(OpenSSL 3, run in this folder):

```sh
openssl pkeyutl -sign -rawin -inkey test-key.pem -in manifest.json -out signature.bin
jq -c -n --arg signature "$(base64 < signature.bin | tr -d '\n')" --rawfile manifest manifest.json \
  '{format: 1, key: "test", signature: $signature, manifest: $manifest}' > margin-update.json
rm signature.bin
```

Ed25519 signatures are deterministic, so the same inputs always give the same file. The release
script `sign.sh` must reproduce `margin-update.json` byte for byte, so build the outer JSON with
`jq -c -n` exactly as above. `jq -c` ends the file with a newline.

To make the fixture's public key again: `openssl pkey -in test-key.pem -pubout -out ../../../update-keys/test.pub`.
