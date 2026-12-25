//! The signed update manifest: checking the signature and deciding whether it offers anything.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use ed25519_dalek::Signature;
use semver::Version;
use serde::Deserialize;

use super::keys::Key;

/// The largest manifest Margin reads.
pub const MAX_BYTES: usize = 256 * 1024;

/// The only outer format there is.
const FORMAT: u64 = 1;

/// The outer file: the inner manifest as a string, and the signature over its bytes.
#[derive(Deserialize)]
struct Outer {
    key: String,
    signature: String,
    manifest: String,
}

/// What the release workflow wrote.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub version: String,
    /// What's new, as the release notes' text.
    #[serde(default)]
    pub notes: String,
    /// The release page.
    pub release_url: String,
    /// One entry per platform id, as in `extensions::manifest::PLATFORM`.
    #[serde(default)]
    pub platforms: BTreeMap<String, Asset>,
}

/// One platform's download.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub url: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// The manifest in `bytes`, when it is not too big, has format 1, names a key in `keys`, and
/// the signature over its inner string verifies. The error says which of these failed.
pub fn verify(bytes: &[u8], keys: &[Key]) -> Result<Manifest> {
    if bytes.len() > MAX_BYTES {
        bail!("the update manifest is larger than {} KB", MAX_BYTES / 1024);
    }
    let value: serde_json::Value =
        serde_json::from_slice(bytes).context("the update manifest is not valid JSON")?;
    match value.get("format").and_then(serde_json::Value::as_u64) {
        Some(FORMAT) => {}
        other => bail!(
            "the update manifest has format {}, and Margin reads format {FORMAT}",
            other.map_or_else(|| "none".to_string(), |f| f.to_string())
        ),
    }
    let outer: Outer =
        serde_json::from_value(value).context("the update manifest is missing a field")?;
    let key = keys.iter().find(|k| k.id == outer.key).with_context(|| {
        format!(
            "the update manifest is signed with an unknown key {:?}",
            outer.key
        )
    })?;
    let signature = base64::engine::general_purpose::STANDARD
        .decode(outer.signature.trim())
        .ok()
        .and_then(|raw| Signature::from_slice(&raw).ok())
        .context("the update manifest's signature is malformed")?;
    key.key
        .verify_strict(outer.manifest.as_bytes(), &signature)
        .map_err(|_| anyhow::anyhow!("the update manifest's signature is wrong"))?;
    let manifest: Manifest =
        serde_json::from_str(&outer.manifest).context("the signed update manifest is not valid")?;
    Version::parse(&manifest.version).context("the update manifest's version is not a version")?;
    if !manifest.release_url.starts_with("https://") {
        bail!("the update manifest's release page is not an https:// address");
    }
    Ok(manifest)
}

impl Manifest {
    /// The download for `platform`, when this manifest's version is strictly newer than
    /// `running` by semver precedence (so `1.0.0-rc.1` is not newer than `1.0.0`) and the
    /// manifest has an entry for the platform.
    pub fn offer(&self, running: &Version, platform: &str) -> Option<&Asset> {
        let version = Version::parse(&self.version).ok()?;
        if version <= *running {
            return None;
        }
        self.platforms.get(platform)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::update::keys;

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/update/margin-update.json");

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn fixture_with(change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let mut value: serde_json::Value = serde_json::from_slice(FIXTURE).unwrap();
        change(&mut value);
        serde_json::to_vec(&value).unwrap()
    }

    fn fails(bytes: &[u8], needle: &str) {
        let err = verify(bytes, &keys::trusted()).unwrap_err();
        assert!(format!("{err:#}").contains(needle), "{err:#}");
    }

    #[test]
    fn the_fixture_verifies_and_gives_the_inner_manifest() {
        let m = verify(FIXTURE, &keys::trusted()).unwrap();
        assert_eq!(m.version, "9.9.9");
        assert!(m.notes.contains("A test release."));
        assert_eq!(
            m.release_url,
            "https://github.com/amirilovic/margin/releases/tag/v9.9.9"
        );
        assert_eq!(m.platforms.len(), 2);
        assert_eq!(m.platforms["macos-arm64"].size, Some(123));
    }

    #[test]
    fn one_changed_byte_of_the_manifest_or_the_signature_fails() {
        let bad = fixture_with(|v| {
            let s = v["manifest"]
                .as_str()
                .unwrap()
                .replacen("9.9.9", "9.9.8", 1);
            v["manifest"] = s.into();
        });
        fails(&bad, "signature is wrong");
        let bad = fixture_with(|v| {
            let s = v["signature"].as_str().unwrap().to_string();
            let first = if s.starts_with('A') { "B" } else { "A" };
            v["signature"] = format!("{first}{}", &s[1..]).into();
        });
        fails(&bad, "signature");
    }

    #[test]
    fn an_unknown_key_id_fails() {
        let bad = fixture_with(|v| v["key"] = "other".into());
        fails(&bad, "unknown key");
    }

    #[test]
    fn a_format_other_than_1_fails() {
        fails(&fixture_with(|v| v["format"] = 2.into()), "format 2");
        fails(
            &fixture_with(|v| {
                v.as_object_mut().unwrap().remove("format");
            }),
            "format none",
        );
    }

    #[test]
    fn something_that_is_not_json_fails() {
        fails(b"<html>not found</html>", "not valid JSON");
        fails(b"", "not valid JSON");
    }

    #[test]
    fn a_manifest_over_256_kb_fails() {
        let mut big = FIXTURE.to_vec();
        big.resize(MAX_BYTES + 1, b' ');
        fails(&big, "larger than 256 KB");
    }

    #[test]
    fn a_manifest_without_trusted_keys_fails() {
        assert!(verify(FIXTURE, &[]).is_err());
    }

    fn manifest(version: &str, platforms: &[&str]) -> Manifest {
        Manifest {
            version: version.into(),
            notes: String::new(),
            release_url: "https://example.test/r".into(),
            platforms: platforms
                .iter()
                .map(|p| {
                    (
                        p.to_string(),
                        Asset {
                            url: "https://example.test/a.zip".into(),
                            size: None,
                            sha256: None,
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn only_a_strictly_newer_version_with_this_platform_is_offered() {
        let p = "macos-arm64";
        let run = v("1.2.0");
        assert!(manifest("1.3.0", &[p]).offer(&run, p).is_some());
        assert!(manifest("1.2.1", &[p]).offer(&run, p).is_some());
        assert!(manifest("2.0.0-rc.1", &[p]).offer(&run, p).is_some());
        assert!(manifest("1.2.0", &[p]).offer(&run, p).is_none(), "equal");
        assert!(manifest("1.1.9", &[p]).offer(&run, p).is_none(), "older");
        assert!(manifest("1.10.0", &[p]).offer(&v("1.9.0"), p).is_some());
        assert!(manifest("1.3.0", &["windows-x64"]).offer(&run, p).is_none());
        assert!(manifest("1.3.0", &[]).offer(&run, p).is_none());
        assert!(manifest("nonsense", &[p]).offer(&run, p).is_none());
    }

    #[test]
    fn a_pre_release_is_not_newer_than_its_release() {
        let p = "macos-arm64";
        assert!(manifest("1.0.0-rc.1", &[p]).offer(&v("1.0.0"), p).is_none());
        assert!(manifest("1.0.0", &[p]).offer(&v("1.0.0-rc.1"), p).is_some());
    }
}
