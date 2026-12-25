//! The npx cache of an agent that runs through `npx -y <package>`.
//!
//! npx installs the package into `<cache>/_npx/<hash>/` and runs it from there. Npm writes
//! `node_modules/.package-lock.json` last, so a folder without that file is an install that
//! was broken off, for example by quitting Margin during the download. npx then runs the
//! half-installed package and fails, and it does so on every later start. Margin removes such a
//! folder after a failed start, and npx downloads the package again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The package an `npx` argument list runs: the first argument that is not a flag, without a
/// version (`@scope/name@2` is `@scope/name`).
pub fn package_of(args: &[String]) -> Option<String> {
    args.iter()
        .find(|a| !a.starts_with('-'))
        .map(|a| package_name(a).to_string())
}

/// `spec` without a version suffix.
pub fn package_name(spec: &str) -> &str {
    match spec.get(1..).and_then(|rest| rest.find('@')) {
        Some(at) => &spec[..at + 1],
        None => spec,
    }
}

/// The npm cache folder: `npm_config_cache` or `NPM_CONFIG_CACHE` from `env` (a launch's
/// variables), else from this process, else npm's default.
pub fn cache_dir(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    for key in ["npm_config_cache", "NPM_CONFIG_CACHE"] {
        if let Some(value) = env.get(key).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(value));
        }
    }
    for key in ["npm_config_cache", "NPM_CONFIG_CACHE"] {
        if let Some(value) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(value));
        }
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("npm-cache"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|dir| PathBuf::from(dir).join(".npm"))
    }
}

/// The `_npx` folders of `cache` that installed `package`.
pub fn folders_for(cache: &Path, package: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(cache.join("_npx")) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|dir| installs(dir, package))
        .collect();
    folders.sort();
    folders
}

/// Whether the install in `dir` names `package` in its `package.json`.
fn installs(dir: &Path, package: &str) -> bool {
    // core-names: allow npm's own file name
    let Ok(raw) = std::fs::read(dir.join("package.json")) else {
        return false;
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return false;
    };
    let in_packages = json["_npx"]["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .any(|p| package_name(p) == package);
    in_packages
        || json["dependencies"]
            .as_object()
            .is_some_and(|deps| deps.contains_key(package))
}

/// Whether the install in `dir` was broken off: npm writes the lock file last.
pub fn is_incomplete(dir: &Path) -> bool {
    !dir.join("node_modules")
        // core-names: allow npm's own file name
        .join(".package-lock.json")
        .is_file()
}

/// The folders of `package` in `cache` whose install is incomplete.
pub fn incomplete_folders(cache: &Path, package: &str) -> Vec<PathBuf> {
    folders_for(cache, package)
        .into_iter()
        .filter(|dir| is_incomplete(dir))
        .collect()
}

/// Removes `folders`. Returns how many are gone.
pub fn remove(folders: &[PathBuf]) -> usize {
    folders
        .iter()
        .filter(|dir| match std::fs::remove_dir_all(dir) {
            Ok(()) => true,
            Err(err) => {
                log::warn!("cannot remove {}: {err}", dir.display());
                false
            }
        })
        .count()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn install(cache: &Path, hash: &str, package: &str, complete: bool) -> PathBuf {
        let dir = cache.join("_npx").join(hash);
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(
            dir.join("package.json"),
            format!(r#"{{"_npx": {{"packages": ["{package}"]}}}}"#),
        )
        .unwrap();
        if complete {
            std::fs::write(dir.join("node_modules/.package-lock.json"), "{}").unwrap();
        }
        dir
    }

    #[test]
    fn the_package_is_the_first_argument_without_a_version() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            package_of(&args(&["-y", "@agentclientprotocol/codex-acp"])).as_deref(),
            Some("@agentclientprotocol/codex-acp")
        );
        assert_eq!(
            package_of(&args(&["-y", "@scope/name@2.1.0", "--flag"])).as_deref(),
            Some("@scope/name")
        );
        assert_eq!(
            package_of(&args(&["--yes", "plain@latest"])).as_deref(),
            Some("plain")
        );
        assert_eq!(package_of(&args(&["-y"])), None);
    }

    #[test]
    fn folders_are_found_by_package_and_checked_for_the_lock_file() {
        let cache = tempfile::tempdir().unwrap();
        let broken = install(cache.path(), "aaa", "@scope/codex", false);
        let whole = install(cache.path(), "bbb", "@scope/codex", true);
        install(cache.path(), "ccc", "@scope/other", false);
        let dependencies = cache.path().join("_npx/ddd");
        std::fs::create_dir_all(&dependencies).unwrap();
        std::fs::write(
            dependencies.join("package.json"),
            r#"{"dependencies": {"@scope/codex": "^1"}}"#,
        )
        .unwrap();

        assert_eq!(
            folders_for(cache.path(), "@scope/codex"),
            [broken.clone(), whole.clone(), dependencies.clone()]
        );
        assert_eq!(
            incomplete_folders(cache.path(), "@scope/codex"),
            [broken.clone(), dependencies]
        );
        assert_eq!(remove(std::slice::from_ref(&broken)), 1);
        assert!(!broken.exists());
        assert!(whole.exists());
        assert!(folders_for(Path::new("/nonexistent/cache"), "@scope/codex").is_empty());
    }

    #[test]
    fn the_cache_comes_from_the_launch_env_first() {
        let mut env = BTreeMap::new();
        env.insert(
            "npm_config_cache".to_string(),
            "/tmp/launch-cache".to_string(),
        );
        assert_eq!(cache_dir(&env), Some(PathBuf::from("/tmp/launch-cache")));
    }
}
