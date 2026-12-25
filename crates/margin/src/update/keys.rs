//! The public keys Margin accepts for update manifests.

use anyhow::{Result, bail};
use base64::Engine as _;
use ed25519_dalek::VerifyingKey;

/// One trusted key and the id the manifest names it by.
#[derive(Clone, Debug)]
pub struct Key {
    pub id: String,
    pub key: VerifyingKey,
}

/// The key files, as (id, PEM). `2026-1` is the release key, whose private half is kept offline by
/// the maintainer. `test` is the committed test key, whose private half is in the tests' fixtures;
/// no release build accepts it.
fn pem_files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("2026-1", include_str!("../../update-keys/2026-1.pub")),
        #[cfg(any(test, feature = "update-test-key"))]
        ("test", include_str!("../../update-keys/test.pub")),
    ]
}

/// The keys this build trusts. A file that does not parse is logged and skipped, so one bad
/// entry cannot turn the others off.
pub fn trusted() -> Vec<Key> {
    pem_files()
        .into_iter()
        .filter_map(|(id, pem)| match parse_pem(pem) {
            Ok(key) => Some(Key {
                id: id.to_string(),
                key,
            }),
            Err(err) => {
                log::warn!("update key {id}: {err:#}");
                None
            }
        })
        .collect()
}

/// The start of an Ed25519 public key in SPKI DER: a sequence holding the algorithm 1.3.101.112
/// and a 32 byte bit string.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// A key from a `PUBLIC KEY` PEM block: the last 32 bytes of the DER, after checking the
/// Ed25519 prefix.
pub fn parse_pem(pem: &str) -> Result<VerifyingKey> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
    let der = base64::engine::general_purpose::STANDARD.decode(body.as_bytes())?;
    if der.len() != SPKI_PREFIX.len() + 32 || der[..SPKI_PREFIX.len()] != SPKI_PREFIX {
        bail!("not an Ed25519 public key");
    }
    let mut raw = [0u8; 32];
    raw.copy_from_slice(&der[SPKI_PREFIX.len()..]);
    Ok(VerifyingKey::from_bytes(&raw)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_release_key_and_the_test_key_parse() {
        let ids: Vec<String> = trusted().into_iter().map(|key| key.id).collect();
        assert_eq!(ids, ["2026-1", "test"]);
    }

    #[test]
    fn the_release_key_is_always_listed() {
        let ids: Vec<&str> = pem_files().into_iter().map(|(id, _)| id).collect();
        assert!(ids.contains(&"2026-1"));
    }

    #[test]
    fn a_pem_that_is_not_an_ed25519_key_is_refused() {
        assert!(parse_pem("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----").is_err());
        assert!(parse_pem("").is_err());
    }
}
