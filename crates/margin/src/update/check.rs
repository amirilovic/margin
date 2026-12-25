//! The update state, the timers and the request.
//!
//! [`Updates`] is a GPUI global. It is installed once at start. A release build checks about 10
//! seconds after start and then every 24 hours, as long as "Update automatically" is on.
//! "Check for Updates…" calls [`Updates::check_now`], which checks whatever the setting says.
//! The request and every wait run on the background executor, never on the UI thread.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, BorrowAppContext as _, Global, Task};
use semver::Version;

use super::download::{self, Install, Refused, Staged};
use super::keys::{self, Key};
use super::manifest::{self, Manifest};
use crate::extensions::catalog::{Curl, read_url};
use crate::extensions::manifest::PLATFORM;

/// Where the manifest is, unless `MARGIN_UPDATE_URL` says otherwise.
pub const DEFAULT_URL: &str =
    "https://github.com/amirilovic/margin/releases/latest/download/margin-update.json"; // core-names: allow the release asset's file name

/// The wait after start before the first check.
pub const FIRST_CHECK: Duration = Duration::from_secs(10);
/// The wait between checks.
pub const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long reading the manifest may take.
const READ_SECS: u32 = 20;

/// Whether this build checks for updates at all: a release build (`MARGIN_RELEASE_BUILD=1` at
/// compile time) or any build given `MARGIN_UPDATE_URL`, and never a `capture` build.
pub fn enabled() -> bool {
    enabled_for(
        cfg!(feature = "capture"),
        option_env!("MARGIN_RELEASE_BUILD"),
        std::env::var("MARGIN_UPDATE_URL").ok().as_deref(),
    )
}

fn enabled_for(capture: bool, release_build: Option<&str>, url: Option<&str>) -> bool {
    !capture && (release_build == Some("1") || url.is_some_and(|u| !u.trim().is_empty()))
}

/// What a check needs to know. Tests and the capture build make their own.
#[derive(Clone, Debug)]
pub struct Config {
    pub url: String,
    pub first_check: Duration,
    pub interval: Duration,
    pub keys: Vec<Key>,
    pub running: Version,
    pub platform: &'static str,
    /// Where an update is installed; `None` where Margin only points to the download.
    pub install: Option<Install>,
}

impl Config {
    /// This build's: the running version, platform and keys, and the URL from the environment
    /// or the default.
    pub fn from_env() -> Self {
        let url = std::env::var("MARGIN_UPDATE_URL")
            .ok()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_URL.to_string());
        Self {
            url,
            first_check: FIRST_CHECK,
            interval: INTERVAL,
            keys: keys::trusted(),
            running: Version::parse(env!("CARGO_PKG_VERSION"))
                .unwrap_or_else(|_| Version::new(0, 0, 0)),
            platform: PLATFORM,
            install: super::install_here(&crate::session::support_dir()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// This build makes no update requests.
    Off,
    Idle,
    Checking,
    /// A newer version, to be downloaded by hand.
    Available {
        manifest: Manifest,
    },
    /// Margin is downloading and checking it.
    Downloading {
        manifest: Manifest,
    },
    /// Downloaded, checked and unpacked next to the app.
    Ready {
        manifest: Manifest,
        staged: Staged,
    },
    /// A newer version, but Margin cannot write to the folder it lives in.
    CantInstall {
        manifest: Manifest,
    },
    Failed(String),
}

impl State {
    /// The version an offer in this state is for.
    fn offered(&self) -> Option<&Manifest> {
        match self {
            State::Available { manifest }
            | State::Downloading { manifest }
            | State::Ready { manifest, .. }
            | State::CantInstall { manifest } => Some(manifest),
            _ => None,
        }
    }
}

/// Which banner to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerKind {
    /// A newer version: What's new, Download.
    Available,
    /// Ready to install: What's new, Restart to update.
    Ready,
    /// Margin can't update itself in its folder: What's new, Download.
    CantInstall,
}

/// What one check found.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// A newer version for this platform.
    Available(Manifest),
    /// The manifest is not newer, or has nothing for this platform.
    Newest,
    /// No answer, or one Margin does not trust.
    Failed(String),
    /// This build does not check.
    Off,
}

pub struct Updates {
    config: Option<Arc<Config>>,
    state: State,
    /// The person closed the banner. It stays closed until the next start, or a newer version.
    dismissed: bool,
    /// The version the last check offered, so the same one found again stays dismissed.
    offered: Option<String>,
}

impl Global for Updates {}

impl Updates {
    /// Installs the global for this build and starts the timer when updates are on.
    pub fn install(cx: &mut App) {
        Self::install_with(cx, enabled().then(Config::from_env));
    }

    /// [`Self::install`] with a given configuration; `None` is a build with updates off.
    pub fn install_with(cx: &mut App, config: Option<Config>) {
        let config = config.map(Arc::new);
        cx.set_global(Self {
            state: if config.is_some() {
                State::Idle
            } else {
                State::Off
            },
            config: config.clone(),
            dismissed: false,
            offered: None,
        });
        if let Some(config) = config {
            Self::start_timer(config, cx);
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Whether this build downloads and installs updates itself.
    pub fn installs(&self) -> bool {
        self.config.as_ref().is_some_and(|c| c.install.is_some())
    }

    pub fn running(&self) -> Option<&Version> {
        self.config.as_ref().map(|c| &c.running)
    }

    /// The release the banner offers, unless the person closed it.
    pub fn banner(&self) -> Option<&Manifest> {
        self.banner_kind().map(|(_, manifest)| manifest)
    }

    /// The release the banner offers and which banner it is.
    pub fn banner_kind(&self) -> Option<(BannerKind, &Manifest)> {
        if self.dismissed {
            return None;
        }
        match &self.state {
            State::Available { manifest } => Some((BannerKind::Available, manifest)),
            State::Ready { manifest, .. } => Some((BannerKind::Ready, manifest)),
            State::CantInstall { manifest } => Some((BannerKind::CantInstall, manifest)),
            _ => None,
        }
    }

    /// Whether an update is downloaded and waits to be installed.
    pub fn is_ready(&self) -> bool {
        matches!(self.state, State::Ready { .. })
    }

    /// Starts the helper that installs the ready update once this process quits, and opens the
    /// new version afterwards when `restart`. `Ok(false)` when nothing is ready. The version is
    /// checked again here: only one strictly newer than the running one is installed.
    pub fn start_install(restart: bool, cx: &mut App) -> anyhow::Result<bool> {
        let Some(this) = cx.try_global::<Self>() else {
            return Ok(false);
        };
        let (State::Ready { staged, .. }, Some(config)) = (&this.state, &this.config) else {
            return Ok(false);
        };
        let Some(install) = &config.install else {
            return Ok(false);
        };
        let newer = semver::Version::parse(&staged.version).is_ok_and(|v| v > config.running);
        if !newer || !staged.app.exists() {
            anyhow::bail!("the downloaded update is not usable");
        }
        let plan = super::apply::Plan::new(
            &install.bundle,
            &staged.app,
            &config.running.to_string(),
            &staged.version,
            restart,
            &install.support_dir,
        );
        install.tools.start_helper(&plan)?;
        Ok(true)
    }

    /// Hides the banner until the next start.
    pub fn dismiss(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.update_global(|this: &mut Self, _| this.dismissed = true);
        }
    }

    fn start_timer(config: Arc<Config>, cx: &mut App) {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(config.first_check).await;
            loop {
                let on = cx.update(|cx| crate::settings::get(cx).update_automatically);
                if on {
                    let check = cx.update(|cx| Self::check(false, cx));
                    // The outcome is in the state; a failure was logged.
                    check.await;
                }
                cx.background_executor().timer(config.interval).await;
            }
        })
        .detach();
    }

    /// Checks now, for "Check for Updates…": whatever the setting says. Without the global, or
    /// in a build with updates off, the answer is [`Outcome::Off`] and nothing is requested.
    pub fn check_now(cx: &mut App) -> Task<Outcome> {
        Self::check(true, cx)
    }

    fn check(manual: bool, cx: &mut App) -> Task<Outcome> {
        let Some(config) = cx.try_global::<Self>().and_then(|u| u.config.clone()) else {
            return Task::ready(Outcome::Off);
        };
        // A banner already on screen stays while the next check runs.
        cx.update_global(|this: &mut Self, _| {
            if this.state.offered().is_none() {
                this.state = State::Checking;
            }
        });
        cx.spawn(async move |cx| {
            let request = config.clone();
            let result = cx
                .background_executor()
                .spawn(async move { fetch(&request) })
                .await;
            let outcome = match result {
                Ok(manifest) => match manifest.offer(&config.running, config.platform) {
                    Some(_) => Outcome::Available(manifest),
                    None => Outcome::Newest,
                },
                Err(err) => {
                    let reason = format!("{err:#}");
                    log::warn!("update check failed: {reason}");
                    Outcome::Failed(reason)
                }
            };
            cx.update(|cx| {
                cx.update_global(|this: &mut Self, _| this.finish(&outcome, manual));
                Self::begin_install(&config, cx);
            });
            outcome
        })
    }

    /// Downloads the offered version in the background when this build installs updates.
    fn begin_install(config: &Arc<Config>, cx: &mut App) {
        let Some(install) = config.install.clone() else {
            return;
        };
        let manifest = match cx.global::<Self>().state() {
            State::Available { manifest } => manifest.clone(),
            _ => return,
        };
        let Some(asset) = manifest.offer(&config.running, config.platform).cloned() else {
            return;
        };
        cx.update_global(|this: &mut Self, _| {
            this.state = State::Downloading {
                manifest: manifest.clone(),
            };
        });
        let running = config.running.clone();
        cx.spawn(async move |cx| {
            let job = manifest.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let progress = crate::extensions::catalog::Progress::new(asset.size, None);
                    download::stage(&job, &asset, &running, &install, &progress)
                })
                .await;
            cx.update(|cx| {
                cx.update_global(|this: &mut Self, _| {
                    this.state = match result {
                        Ok(staged) => State::Ready { manifest, staged },
                        Err(Refused::NotWritable) => State::CantInstall { manifest },
                        Err(Refused::Failed(err)) => {
                            log::warn!("update {} was not installed: {err:#}", manifest.version);
                            State::Failed(format!("{err:#}"))
                        }
                    };
                });
            });
        })
        .detach();
    }

    fn finish(&mut self, outcome: &Outcome, manual: bool) {
        // A download under way, or one done, stays for the same version.
        if let (Outcome::Available(found), Some(have)) = (outcome, self.state.offered())
            && found.version == have.version
            && !matches!(self.state, State::Available { .. })
        {
            if manual {
                self.dismissed = false;
            }
            return;
        }
        if matches!(self.state, State::Downloading { .. }) {
            return;
        }
        self.state = match outcome {
            Outcome::Available(manifest) => {
                let changed = self.offered.as_deref() != Some(manifest.version.as_str());
                self.offered = Some(manifest.version.clone());
                // A person who asked sees it again; a new version after a background check too.
                if manual || changed {
                    self.dismissed = false;
                }
                State::Available {
                    manifest: manifest.clone(),
                }
            }
            Outcome::Newest => State::Idle,
            // A failed check does not withdraw an offer already made.
            Outcome::Failed(_) if self.state.offered().is_some() => self.state.clone(),
            // A background failure shows nothing; the state keeps the reason for the menu.
            Outcome::Failed(reason) => State::Failed(reason.clone()),
            Outcome::Off => State::Off,
        };
    }
}

/// What "Check for Updates…" says: a title and, when there is one, a detail line.
pub fn answer(outcome: &Outcome, cx: &App) -> (String, Option<String>) {
    let running = cx
        .try_global::<Updates>()
        .and_then(Updates::running)
        .map(ToString::to_string)
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    match outcome {
        Outcome::Available(manifest) => (
            format!("Margin {} is available.", manifest.version),
            Some(
                if cx.try_global::<Updates>().is_some_and(Updates::installs) {
                    format!(
                        "You have Margin {running}. Margin downloads it and tells you when it is ready."
                    )
                } else {
                    format!(
                        "You have Margin {running}. Use Download in the banner under the title bar."
                    )
                },
            ),
        ),
        Outcome::Newest => (format!("Margin {running} is the newest version."), None),
        Outcome::Failed(reason) => (
            "Margin couldn't check for updates.".to_string(),
            Some(sentence(reason)),
        ),
        Outcome::Off => (
            "Updates are off for this build.".to_string(),
            Some("Release builds check for updates.".to_string()),
        ),
    }
}

/// `text` as a sentence: first letter up, ends with a full stop.
fn sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Reads and verifies the manifest at the configured address.
fn fetch(config: &Config) -> anyhow::Result<Manifest> {
    let bytes = read_url(&Curl, &config.url, READ_SECS)?;
    manifest::verify(&bytes, &config.keys)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn updates_are_on_only_for_a_release_build_or_a_given_address() {
        assert!(enabled_for(false, Some("1"), None));
        assert!(enabled_for(false, None, Some("file:///x.json")));
        assert!(!enabled_for(false, None, None));
        assert!(!enabled_for(false, Some("0"), None));
        assert!(!enabled_for(false, None, Some("  ")));
    }

    #[test]
    fn a_capture_build_never_checks() {
        assert!(!enabled_for(true, Some("1"), Some("file:///x.json")));
    }
}
