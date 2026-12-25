//! Downloading an update and getting it ready: size and sha256 against the signed manifest,
//! unpacked next to the installed app, version and signature of the unpacked app checked.
//!
//! Nothing here runs on the UI thread. The system tools (unpacking, reading the version, the
//! signature check, starting the helper) are behind [`Tools`], so tests use fakes.

use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use semver::Version;

use super::apply::{self, Plan};
use super::manifest::{Asset, Manifest};
use crate::extensions::catalog::{Curl, Progress, download, sha256_file};

/// What an install needs from the system.
pub trait Tools: Send + Sync + Debug {
    /// Unpacks the zip `archive` into the existing folder `into`.
    fn unpack(&self, archive: &Path, into: &Path) -> Result<()>;
    /// The version of the app: its `CFBundleShortVersionString`, or what `margin.exe --version`
    /// prints.
    fn app_version(&self, app: &Path) -> Result<String>;
    /// Fails when the app's signature is broken. No requirement is checked, so builds signed
    /// ad hoc pass.
    fn verify_signature(&self, app: &Path) -> Result<()>;
    /// Starts the helper that installs the staged app after this process quits.
    fn start_helper(&self, plan: &Plan) -> Result<()>;
}

/// Where and how this build installs updates.
#[derive(Clone, Debug)]
pub struct Install {
    pub tools: Arc<dyn Tools>,
    pub support_dir: PathBuf,
    /// The installed app: `<x>.app`, or the `Margin` folder.
    pub bundle: PathBuf,
}

impl Install {
    pub fn parent(&self) -> &Path {
        self.bundle.parent().unwrap_or_else(|| Path::new("."))
    }
}

/// An update ready to install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    /// The new app, in its staging folder next to the installed one.
    pub app: PathBuf,
}

/// Why nothing was staged.
#[derive(Debug)]
pub enum Refused {
    /// Margin cannot write to the folder it lives in.
    NotWritable,
    /// The download or a check failed. The message is for the log and the menu.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Refused {
    fn from(err: anyhow::Error) -> Self {
        Self::Failed(err)
    }
}

/// Downloads `asset`, checks it and unpacks it. On any failure the download and the staging
/// folder are gone.
pub fn stage(
    manifest: &Manifest,
    asset: &Asset,
    running: &Version,
    install: &Install,
    progress: &Progress,
) -> Result<Staged, Refused> {
    let version = Version::parse(&manifest.version).map_err(anyhow::Error::from)?;
    if version <= *running {
        return Err(anyhow::anyhow!("version {version} is not newer than {running}").into());
    }
    if !apply::can_write(install.parent()) {
        return Err(Refused::NotWritable);
    }
    let downloads = install.support_dir.join("updates").join(&manifest.version);
    let staging = apply::staging_dir(install.parent(), &manifest.version);
    let result = stage_into(manifest, asset, install, progress, &downloads, &staging);
    // The archive is not needed once it is unpacked, and nothing of a failed try stays.
    let _ = std::fs::remove_dir_all(&downloads);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result.map_err(Refused::Failed)
}

fn stage_into(
    manifest: &Manifest,
    asset: &Asset,
    install: &Install,
    progress: &Progress,
    downloads: &Path,
    staging: &Path,
) -> Result<Staged> {
    let (Some(size), Some(sha256)) = (asset.size, asset.sha256.as_deref()) else {
        bail!("the update manifest gives no size and sha256 for the download");
    };
    // An earlier try or an older update.
    remove_staging_folders(install.parent());
    let _ = std::fs::remove_dir_all(downloads);
    std::fs::create_dir_all(downloads)
        .with_context(|| format!("creating {}", downloads.display()))?;
    let archive = downloads.join("Margin.zip");
    download(&Curl, &asset.url, &archive, progress)?;
    let got = std::fs::metadata(&archive)
        .with_context(|| format!("reading {}", archive.display()))?
        .len();
    if got != size {
        bail!("the download is {got} bytes, and the manifest says {size}");
    }
    let hash = sha256_file(&archive)?;
    if !hash.eq_ignore_ascii_case(sha256.trim()) {
        bail!("the download's sha256 is not the manifest's");
    }
    std::fs::create_dir_all(staging).with_context(|| format!("creating {}", staging.display()))?;
    install.tools.unpack(&archive, staging)?;
    let app = single_app(staging)?;
    let found = install.tools.app_version(&app)?;
    if found != manifest.version {
        bail!(
            "the unpacked app is version {found}, and the manifest says {}",
            manifest.version
        );
    }
    install
        .tools
        .verify_signature(&app)
        .context("the unpacked app's signature does not verify")?;
    Ok(Staged {
        version: manifest.version.clone(),
        app,
    })
}

/// The `Margin` folder of the zip in `dir`.
#[cfg(windows)]
fn single_app(dir: &Path) -> Result<PathBuf> {
    let app = dir.join(apply::APP_DIR);
    if app.is_dir() {
        Ok(app)
    } else {
        bail!("the update archive holds no {} folder", apply::APP_DIR)
    }
}

/// The one `*.app` in `dir`.
#[cfg(not(windows))]
fn single_app(dir: &Path) -> Result<PathBuf> {
    let mut apps = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "app"));
    match (apps.next(), apps.next()) {
        (Some(app), None) => Ok(app),
        _ => bail!("the update archive does not hold exactly one app"),
    }
}

fn remove_staging_folders(parent: &Path) {
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(".Margin-") && name.ends_with("-update") {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Fake system tools: the "archive" is unpacked as an app holding a version file.
    #[derive(Debug)]
    pub struct FakeTools {
        pub version_in_app: String,
        pub signature_ok: bool,
        pub helpers: Mutex<Vec<Plan>>,
    }

    impl FakeTools {
        pub fn new(version_in_app: &str) -> Arc<Self> {
            Arc::new(Self {
                version_in_app: version_in_app.into(),
                signature_ok: true,
                helpers: Mutex::default(),
            })
        }
    }

    impl Tools for FakeTools {
        fn unpack(&self, _: &Path, into: &Path) -> Result<()> {
            let app = into.join(apply::APP_DIR).join("Contents");
            std::fs::create_dir_all(&app)?;
            std::fs::write(app.join("version"), &self.version_in_app)?;
            Ok(())
        }
        fn app_version(&self, app: &Path) -> Result<String> {
            Ok(std::fs::read_to_string(app.join("Contents/version"))?)
        }
        fn verify_signature(&self, _: &Path) -> Result<()> {
            if self.signature_ok {
                Ok(())
            } else {
                bail!("broken")
            }
        }
        fn start_helper(&self, plan: &Plan) -> Result<()> {
            self.helpers.lock().unwrap().push(plan.clone());
            Ok(())
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        install: Install,
        manifest: Manifest,
        asset: Asset,
    }

    fn setup(tools: Arc<dyn Tools>, change: impl FnOnce(&mut Asset)) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let apps = root.join("apps");
        std::fs::create_dir_all(apps.join(apply::APP_DIR)).unwrap();
        let zip = root.join("Margin.zip");
        std::fs::write(&zip, b"pretend zip bytes").unwrap();
        let mut asset = Asset {
            url: crate::extensions::catalog::file_url(&zip),
            size: Some(17),
            sha256: Some(sha256_file(&zip).unwrap()),
        };
        change(&mut asset);
        let manifest = Manifest {
            version: "2.0.0".into(),
            notes: String::new(),
            release_url: "https://example.test/r".into(),
            platforms: Default::default(),
        };
        Setup {
            install: Install {
                tools,
                support_dir: root.join("support"),
                bundle: apps.join(apply::APP_DIR),
            },
            _dir: dir,
            manifest,
            asset,
        }
    }

    fn run(s: &Setup) -> Result<Staged, Refused> {
        stage(
            &s.manifest,
            &s.asset,
            &Version::parse("1.0.0").unwrap(),
            &s.install,
            &Progress::new(s.asset.size, None),
        )
    }

    fn nothing_left(s: &Setup) {
        let parent = s.install.parent();
        let names: Vec<_> = std::fs::read_dir(parent)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            [apply::APP_DIR],
            "nothing was unpacked next to the app"
        );
        assert!(
            !s.install.support_dir.join("updates/2.0.0").exists(),
            "the download is deleted"
        );
    }

    fn fails(s: &Setup, needle: &str) {
        let Err(Refused::Failed(err)) = run(s) else {
            unreachable!("expected a failure with {needle:?}");
        };
        assert!(format!("{err:#}").contains(needle), "{err:#}");
        nothing_left(s);
    }

    #[test]
    fn a_good_download_is_unpacked_next_to_the_app_and_the_archive_is_deleted() {
        let s = setup(FakeTools::new("2.0.0"), |_| {});
        let staged = run(&s).unwrap();
        assert_eq!(staged.version, "2.0.0");
        assert_eq!(
            staged.app,
            s.install
                .parent()
                .join(".Margin-2.0.0-update")
                .join(apply::APP_DIR)
        );
        assert!(!s.install.support_dir.join("updates/2.0.0").exists());
    }

    #[test]
    fn a_size_that_differs_from_the_manifest_is_refused() {
        let s = setup(FakeTools::new("2.0.0"), |a| a.size = Some(18));
        fails(&s, "17 bytes");
    }

    #[test]
    fn a_sha256_that_differs_from_the_manifest_is_refused() {
        let s = setup(FakeTools::new("2.0.0"), |a| a.sha256 = Some("0".repeat(64)));
        fails(&s, "sha256");
    }

    #[test]
    fn an_app_whose_version_is_not_the_manifests_is_refused() {
        let s = setup(FakeTools::new("2.0.1"), |_| {});
        fails(&s, "version 2.0.1");
    }

    #[test]
    fn an_app_whose_signature_does_not_verify_is_refused() {
        let tools = Arc::new(FakeTools {
            version_in_app: "2.0.0".into(),
            signature_ok: false,
            helpers: Mutex::default(),
        });
        let s = setup(tools, |_| {});
        fails(&s, "signature");
    }

    #[test]
    fn a_manifest_without_size_and_sha256_is_refused() {
        let s = setup(FakeTools::new("2.0.0"), |a| a.size = None);
        fails(&s, "no size and sha256");
    }

    #[test]
    fn a_version_that_is_not_newer_is_refused_before_anything_is_downloaded() {
        let s = setup(FakeTools::new("2.0.0"), |_| {});
        let r = stage(
            &s.manifest,
            &s.asset,
            &Version::parse("2.0.0").unwrap(),
            &s.install,
            &Progress::new(None, None),
        );
        assert!(matches!(r, Err(Refused::Failed(_))));
        nothing_left(&s);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_user_cannot_write_downloads_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let s = setup(FakeTools::new("2.0.0"), |_| {});
        let parent = s.install.parent().to_path_buf();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
        let r = run(&s);
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert!(matches!(r, Err(Refused::NotWritable)));
            assert!(!s.install.support_dir.join("updates").exists());
        }
    }
}
