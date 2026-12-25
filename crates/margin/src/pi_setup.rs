//! Installing Pi and connecting it, as a service a dialog can drive.
//!
//! [`PiSetup`] is a GPUI entity (also reachable as a global through [`PiSetup::global`]). Its
//! [`PiState`] is what a view renders. Every method starts work on a background thread and
//! returns at once; the thread reports back and the entity notifies its observers.
//!
//! - Install: download the pinned archive with the catalog's [`Transport`], check its size and
//!   sha256, unpack it with `/usr/bin/tar`, write Margin's runtime files. A cancel or a failure
//!   removes the partial download and the partial unpack.
//! - Connect with a key: ask the provider's model list whether it accepts the key (the key goes
//!   to curl on stdin), then merge the key and the default provider into Margin's own agent
//!   dir and write the launcher.
//! - Connect with ChatGPT: run `pi auth login openai` under a pseudo-terminal, hand the sign-in
//!   URL to the view, wait for Pi to finish, and require `pi auth check` to say `ready`.
//!
//! Margin never reads or writes `~/.pi/agent/`: Pi runs with `PI_CODING_AGENT_DIR` set to the
//! agent dir inside Margin's support folder. Margin keeps no copy of a key. It is a [`Secret`]
//! that is never printed, never on a command line, and overwritten once saved.

use std::io::{Read as _, Write as _};
#[cfg(unix)]
use std::os::fd::{FromRawFd as _, OwnedFd};
#[cfg(unix)]
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use futures::StreamExt as _;
use gpui::{App, AppContext as _, Context, Entity, Global};
use margin_agent::mcp::ShimCommand;
use margin_agent::pi::{self, PiHome};
use serde_json::{Value, json};

use crate::agents::AgentHub;
use crate::extensions::catalog::{Curl, Progress, Transport, is_cancelled, sha256_file};

/// The provider id Margin uses for a custom endpoint in `models.json` and `auth.json`.
pub const CUSTOM_PROVIDER: &str = "margin-custom";

/// The longest ChatGPT sign-in Margin waits for.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(600);

/// Where the person is in setting Pi up. A view renders it directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PiState {
    NotInstalled,
    Installing {
        done: u64,
        total: u64,
    },
    InstallFailed {
        reason: String,
    },
    /// Pi is unpacked, but not connected to anything.
    Installed,
    /// Waiting for the browser. `url` is the sign-in page once Pi has printed it.
    SigningIn {
        url: Option<String>,
    },
    /// Checking a key, or saving the connection.
    Connecting,
    KeyNotAccepted {
        message: String,
    },
    ConnectFailed {
        message: String,
    },
    /// Connected: the launcher exists and Pi is an installed agent.
    Ready,
}

/// A key or token. It never prints and is overwritten when dropped.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    fn as_str(&self) -> &str {
        self.0.trim()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// The wire format of a custom endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFormat {
    OpenAi,
    Anthropic,
}

impl KeyFormat {
    /// Pi's name for the API, in `models.json`.
    fn pi_api(self) -> &'static str {
        match self {
            Self::OpenAi => "openai-completions",
            Self::Anthropic => "anthropic-messages",
        }
    }
}

/// What the person entered to connect with a key.
#[derive(Debug, Clone)]
pub enum KeyChoice {
    OpenAi {
        key: Secret,
    },
    Anthropic {
        key: Secret,
    },
    Custom {
        endpoint: String,
        format: KeyFormat,
        model: String,
        key: Secret,
    },
}

/// A provider as Margin connects it.
struct Target {
    /// The key in `auth.json` and Pi's provider id.
    provider: &'static str,
    /// "OpenAI", "Anthropic" or "This endpoint", for messages.
    name: &'static str,
    base_url: String,
    format: KeyFormat,
    /// The model of a custom endpoint.
    model: Option<String>,
}

impl Target {
    fn custom(&self) -> bool {
        self.model.is_some()
    }
}

impl KeyChoice {
    fn split(self) -> Result<(Target, Secret), String> {
        Ok(match self {
            Self::OpenAi { key } => (
                Target {
                    provider: "openai",
                    name: "OpenAI",
                    base_url: "https://api.openai.com/v1".into(),
                    format: KeyFormat::OpenAi,
                    model: None,
                },
                key,
            ),
            Self::Anthropic { key } => (
                Target {
                    provider: "anthropic",
                    name: "Anthropic",
                    base_url: "https://api.anthropic.com".into(),
                    format: KeyFormat::Anthropic,
                    model: None,
                },
                key,
            ),
            Self::Custom {
                endpoint,
                format,
                model,
                key,
            } => {
                let base_url = endpoint.trim().trim_end_matches('/').to_string();
                if !allowed_endpoint(&base_url) {
                    return Err("The address must start with https://.".into());
                }
                let model = model.trim().to_string();
                if model.is_empty() {
                    return Err("Enter a model ID.".into());
                }
                (
                    Target {
                        provider: CUSTOM_PROVIDER,
                        name: "This endpoint",
                        base_url,
                        format,
                        model: Some(model),
                    },
                    key,
                )
            }
        })
    }
}

/// `https://`, or `http://` to this Mac only. No user info, spaces or control characters.
fn allowed_endpoint(url: &str) -> bool {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let authority_ok = |rest: &str| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        !authority.is_empty() && !authority.contains('@')
    };
    if let Some(rest) = url.strip_prefix("https://") {
        return authority_ok(rest);
    }
    ["http://127.0.0.1", "http://localhost"].iter().any(|host| {
        url.strip_prefix(host).is_some_and(|rest| {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            let port_ok = authority.is_empty()
                || authority
                    .strip_prefix(':')
                    .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
            port_ok && !rest.contains('@')
        })
    })
}

/// What a provider said about a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    Accepted,
    /// 401 or 403.
    Rejected,
    /// Any other HTTP status.
    Status(u16),
    /// No answer: the connection failed.
    Unreachable,
}

/// Asks a provider whether it accepts a key. Production uses [`CurlChecker`].
pub(crate) trait KeyChecker: Send + Sync {
    fn check(&self, base_url: &str, format: KeyFormat, key: &str) -> Verdict;
}

/// The model list of a provider, read with `/usr/bin/curl`. The key reaches curl on stdin as
/// part of a config, so no process list shows it.
pub(crate) struct CurlChecker;

impl CurlChecker {
    fn models_url(base_url: &str, format: KeyFormat) -> String {
        let base = base_url.trim_end_matches('/');
        match format {
            KeyFormat::Anthropic if !base.ends_with("/v1") => format!("{base}/v1/models"),
            _ => format!("{base}/models"),
        }
    }

    /// `value` as a quoted string of a curl config file.
    fn quote(value: &str) -> String {
        let mut out = String::from("\"");
        for c in value.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    }
}

impl KeyChecker for CurlChecker {
    fn check(&self, base_url: &str, format: KeyFormat, key: &str) -> Verdict {
        // A key with a control character cannot be an HTTP header value. No provider accepts it.
        if key.is_empty() || key.chars().any(char::is_control) {
            return Verdict::Rejected;
        }
        let url = Self::models_url(base_url, format);
        let mut config = format!("url = {}\n", Self::quote(&url));
        match format {
            KeyFormat::OpenAi => {
                config += &format!(
                    "header = {}\n",
                    Self::quote(&format!("Authorization: Bearer {key}"))
                );
            }
            KeyFormat::Anthropic => {
                config += &format!("header = {}\n", Self::quote(&format!("x-api-key: {key}")));
                config += "header = \"anthropic-version: 2023-06-01\"\n";
            }
        }
        let protocols = if url.starts_with("https://") {
            "=https"
        } else {
            "=http"
        };
        // No `--location`: a redirect would send the key header to another host.
        let spawned = Command::new("/usr/bin/curl")
            .args(["-q", "--silent", "--show-error", "--proto", protocols])
            .args(["--max-time", "20", "--connect-timeout", "10"])
            .args(["--output", "/dev/null", "--write-out", "%{http_code}"])
            .args(["--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = spawned else {
            return Verdict::Unreachable;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let written = stdin.write_all(config.as_bytes());
            drop(stdin);
            if written.is_err() {
                child.kill().ok();
            }
        }
        let mut bytes = std::mem::take(&mut config).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
        let Ok(out) = child.wait_with_output() else {
            return Verdict::Unreachable;
        };
        if !out.status.success() {
            return Verdict::Unreachable;
        }
        let code: u16 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0);
        match code {
            200..=299 => Verdict::Accepted,
            401 | 403 => Verdict::Rejected,
            0 => Verdict::Unreachable,
            other => Verdict::Status(other),
        }
    }
}

/// The archive to download, from the pin in `margin_agent::pi`.
#[derive(Debug, Clone)]
struct Archive {
    url: String,
    bytes: Option<u64>,
    sha256: String,
}

impl Archive {
    fn pinned() -> Self {
        let archive = pi::pi_archive();
        Self {
            url: archive.url(),
            bytes: Some(archive.bytes),
            sha256: archive.sha256.to_string(),
        }
    }
}

/// How the service reaches the outside. Production uses the real ones; tests swap them in.
struct Services {
    archive: Archive,
    transport: Arc<dyn Transport + Send + Sync>,
    checker: Arc<dyn KeyChecker>,
    /// Opens a URL in the browser.
    opener: Arc<dyn Fn(&str) + Send + Sync>,
    /// The Pi executable to run for sign-in, when not the installed one.
    pi_program: Option<PathBuf>,
    /// Added to the environment of every Pi command.
    extra_env: Vec<(String, String)>,
}

impl Services {
    fn production() -> Self {
        Self {
            archive: Archive::pinned(),
            transport: Arc::new(Curl),
            checker: Arc::new(CurlChecker),
            opener: Arc::new(open_in_browser),
            pi_program: None,
            extra_env: Vec::new(),
        }
    }
}

fn open_in_browser(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let program = if cfg!(target_os = "linux") {
        "xdg-open"
    } else {
        "/usr/bin/open"
    };
    if let Err(err) = Command::new(program).arg("--").arg(url).status() {
        log::warn!("could not open the browser: {err}");
    }
}

/// What a worker thread reports.
enum Event {
    Progress(u64),
    Url(String),
    Connecting,
    Finished(PiState),
}

/// The running background job.
struct Job {
    id: u64,
    cancel: Arc<Progress>,
    /// The process group of a sign-in, 0 when none runs.
    pgid: Arc<AtomicI32>,
}

impl Job {
    fn stop(&self) {
        self.cancel.cancel();
        let pgid = self.pgid.load(Ordering::SeqCst);
        kill_group(pgid);
    }
}

/// Kills the sign-in child's process group, if one runs. A negative pid is the group, which the
/// child leads because it called `setsid`.
#[cfg(unix)]
fn kill_group(pgid: i32) {
    if pgid > 0 {
        // SAFETY: `kill` takes plain integers.
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

/// Windows has no pseudo-terminal sign-in here (see `spawn_in_pty`), so no group ever runs.
#[cfg(not(unix))]
fn kill_group(_pgid: i32) {}

/// The Pi setup service.
pub struct PiSetup {
    home: PiHome,
    shim: ShimCommand,
    services: Arc<Services>,
    state: PiState,
    job: Option<Job>,
    next_job: u64,
    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    cancel_requests: u32,
}

struct PiSetupGlobal(Entity<PiSetup>);

impl Global for PiSetupGlobal {}

impl PiSetup {
    /// Creates the service for `support` and makes it the global.
    pub fn init(support: &Path, shim: ShimCommand, cx: &mut App) {
        let setup = cx.new(|_| Self::new(support, shim));
        cx.set_global(PiSetupGlobal(setup));
    }

    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<PiSetupGlobal>().map(|g| g.0.clone())
    }

    /// Makes `setup` the global, for tests and captures that build their own service.
    #[cfg(any(test, feature = "capture"))]
    pub fn set_global(setup: Entity<Self>, cx: &mut App) {
        cx.set_global(PiSetupGlobal(setup));
    }

    /// Puts the service in `state` without running anything, so a view can be drawn or tested
    /// at a step that is hard to reach.
    #[cfg(any(test, feature = "capture"))]
    pub fn force_state(&mut self, state: PiState, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }

    /// The size of the download in bytes, when known.
    pub fn download_bytes(&self) -> Option<u64> {
        self.services.archive.bytes
    }

    pub fn new(support: &Path, shim: ShimCommand) -> Self {
        Self::with_services(support, shim, Services::production())
    }

    fn with_services(support: &Path, shim: ShimCommand, services: Services) -> Self {
        let home = PiHome::new(support);
        let state = disk_state(&home);
        Self {
            home,
            shim,
            services: Arc::new(services),
            state,
            job: None,
            next_job: 1,
            #[cfg(test)]
            cancel_requests: 0,
        }
    }

    /// A service whose key check accepts every key, for tests of the views that follow it.
    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn accepting_keys(support: &Path, shim: ShimCommand) -> Self {
        struct AcceptAll;
        impl KeyChecker for AcceptAll {
            fn check(&self, _: &str, _: KeyFormat, _: &str) -> Verdict {
                Verdict::Accepted
            }
        }
        Self::with_services(
            support,
            shim,
            Services {
                checker: Arc::new(AcceptAll),
                ..Services::production()
            },
        )
    }

    /// A service whose sign-in runs `program` in place of Pi, for the dialog's tests.
    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn with_fake_pi(support: &Path, shim: ShimCommand, program: PathBuf) -> Self {
        let mut services = Self::accepting_services();
        services.pi_program = Some(program);
        Self::with_services(support, shim, services)
    }

    /// A service whose download writes a few bytes and then waits to be cancelled.
    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn with_blocking_download(support: &Path, shim: ShimCommand) -> Self {
        struct Blocking;
        impl Transport for Blocking {
            fn read(&self, _: &str, _: u32) -> Result<Vec<u8>> {
                bail!("not used")
            }
            fn download(&self, _: &str, to: &Path, progress: &Progress) -> Result<()> {
                std::fs::write(to, b"partial")?;
                loop {
                    if progress.is_cancelled() {
                        bail!(crate::extensions::catalog::CANCELLED);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        let mut services = Self::accepting_services();
        services.transport = Arc::new(Blocking);
        Self::with_services(support, shim, services)
    }

    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    fn accepting_services() -> Services {
        struct AcceptAll;
        impl KeyChecker for AcceptAll {
            fn check(&self, _: &str, _: KeyFormat, _: &str) -> Verdict {
                Verdict::Accepted
            }
        }
        Services {
            checker: Arc::new(AcceptAll),
            opener: Arc::new(|_| {}),
            ..Services::production()
        }
    }

    /// How many times [`Self::cancel`] was called.
    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn cancel_requests(&self) -> u32 {
        self.cancel_requests
    }

    pub fn state(&self) -> &PiState {
        &self.state
    }

    /// Whether a background job runs.
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    /// Downloads, checks and unpacks Pi. Does nothing while a job runs or Pi is unpacked.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        if self.job.is_some()
            || self.home.has_pi()
            || matches!(self.state, PiState::Installed | PiState::Ready)
        {
            return;
        }
        let total = self.services.archive.bytes.unwrap_or(0);
        self.state = PiState::Installing { done: 0, total };
        let home = self.home.clone();
        let shim = self.shim.clone();
        let services = self.services.clone();
        self.start(cx, move |job, tx| {
            install_worker(&home, &shim, &services, &job.cancel, &tx)
        });
        cx.notify();
    }

    /// Stops a running install or sign-in. An install removes its partial files, then the state
    /// goes back to "not installed".
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            self.cancel_requests += 1;
        }
        if matches!(self.state, PiState::Installing { .. }) {
            if let Some(job) = &self.job {
                job.stop();
            }
            return;
        }
        self.back(cx);
    }

    /// Leaves a sign-in, a key form or an error: stops the running sign-in and returns to
    /// "installed".
    pub fn back(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, PiState::Installing { .. }) {
            return;
        }
        if let Some(job) = self.job.take() {
            job.stop();
        }
        self.state = disk_state(&self.home);
        cx.notify();
    }

    /// Runs Pi's ChatGPT sign-in.
    pub fn sign_in_chatgpt(&mut self, cx: &mut Context<Self>) {
        if self.job.is_some() || !self.home.has_pi() && self.services.pi_program.is_none() {
            return;
        }
        self.state = PiState::SigningIn { url: None };
        let home = self.home.clone();
        let services = self.services.clone();
        self.start(cx, move |job, tx| {
            sign_in_worker(&home, &services, &job, &tx)
        });
        cx.notify();
    }

    /// Opens the sign-in page again.
    pub fn open_sign_in_page(&self) {
        if let PiState::SigningIn { url: Some(url) } = &self.state {
            let url = url.clone();
            let opener = self.services.opener.clone();
            std::thread::spawn(move || opener(&url));
        }
    }

    /// Checks the key with the provider and, when accepted, saves the connection.
    pub fn connect_key(&mut self, choice: KeyChoice, cx: &mut Context<Self>) {
        if self.job.is_some() || !self.home.has_pi() && self.services.pi_program.is_none() {
            return;
        }
        let (target, key) = match choice.split() {
            Ok(parts) => parts,
            Err(message) => {
                self.state = PiState::ConnectFailed { message };
                cx.notify();
                return;
            }
        };
        self.state = PiState::Connecting;
        let home = self.home.clone();
        let shim = self.shim.clone();
        let services = self.services.clone();
        self.start(cx, move |job, tx| {
            let state = connect_worker(&home, &shim, &services, &job.cancel, &target, &key);
            tx.unbounded_send(Event::Finished(state)).ok();
            drop(key);
        });
        cx.notify();
    }

    /// Runs `work` on a thread and applies what it reports, on the main thread, while this job
    /// is the current one.
    fn start<F>(&mut self, cx: &mut Context<Self>, work: F)
    where
        F: FnOnce(Arc<JobHandle>, futures::channel::mpsc::UnboundedSender<Event>) + Send + 'static,
    {
        let id = self.next_job;
        self.next_job += 1;
        let cancel = Progress::new(self.services.archive.bytes, None);
        let pgid = Arc::new(AtomicI32::new(0));
        self.job = Some(Job {
            id,
            cancel: cancel.clone(),
            pgid: pgid.clone(),
        });
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Event>();
        let handle = Arc::new(JobHandle { cancel, pgid });
        std::thread::spawn(move || work(handle, tx));
        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                let finished = matches!(event, Event::Finished(_));
                let alive = this.update(cx, |this, cx| this.apply(id, event, cx));
                if finished || alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn apply(&mut self, id: u64, event: Event, cx: &mut Context<Self>) {
        if self.job.as_ref().map(|j| j.id) != Some(id) {
            return;
        }
        match event {
            Event::Progress(done) => {
                if let PiState::Installing { total, .. } = self.state {
                    self.state = PiState::Installing { done, total };
                }
            }
            Event::Url(url) => self.state = PiState::SigningIn { url: Some(url) },
            Event::Connecting => self.state = PiState::Connecting,
            Event::Finished(state) => {
                self.job = None;
                let ready = state == PiState::Ready;
                self.state = state;
                if ready && cx.has_global::<AgentHub>() {
                    // Open chats without an agent observe the hub and switch to Pi.
                    cx.global_mut::<AgentHub>().refresh();
                }
            }
        }
        cx.notify();
    }
}

/// What a worker thread needs to know about its job.
struct JobHandle {
    cancel: Arc<Progress>,
    pgid: Arc<AtomicI32>,
}

/// The state the disk shows: a launcher means connected, an unpacked Pi means installed.
fn disk_state(home: &PiHome) -> PiState {
    if home.launcher().is_file() && home.has_pi() {
        PiState::Ready
    } else if home.has_pi() {
        PiState::Installed
    } else {
        PiState::NotInstalled
    }
}

// ----- install -----

const NETWORK_REASON: &str = "The download stopped. Check your internet connection and try again.";
const DAMAGED_REASON: &str = "The download was damaged. Try again.";

enum InstallError {
    Cancelled,
    Network,
    Damaged,
    Other(String),
}

fn install_worker(
    home: &PiHome,
    shim: &ShimCommand,
    services: &Services,
    progress: &Arc<Progress>,
    tx: &futures::channel::mpsc::UnboundedSender<Event>,
) {
    let part = home.root().join("download.part");
    let partial = home.root().join(format!("{}.partial", pi::PI_VERSION));
    let done = Arc::new(AtomicBool::new(false));
    let ticker = {
        let (progress, done, tx) = (progress.clone(), done.clone(), tx.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                tx.unbounded_send(Event::Progress(progress.done())).ok();
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let result = run_install(home, shim, services, progress, &part, &partial);
    done.store(true, Ordering::SeqCst);
    ticker.join().ok();
    // Success moved the unpacked folder away. Failure and cancel leave nothing behind.
    std::fs::remove_file(&part).ok();
    std::fs::remove_dir_all(&partial).ok();
    let state = match result {
        Ok(()) => PiState::Installed,
        Err(InstallError::Cancelled) => PiState::NotInstalled,
        Err(InstallError::Network) => PiState::InstallFailed {
            reason: NETWORK_REASON.into(),
        },
        Err(InstallError::Damaged) => PiState::InstallFailed {
            reason: DAMAGED_REASON.into(),
        },
        Err(InstallError::Other(cause)) => PiState::InstallFailed {
            reason: format!("Pi could not be set up: {cause}"),
        },
    };
    tx.unbounded_send(Event::Finished(state)).ok();
}

fn other(context: &str, err: impl std::fmt::Display) -> InstallError {
    InstallError::Other(format!("{context} ({err})"))
}

fn run_install(
    home: &PiHome,
    shim: &ShimCommand,
    services: &Services,
    progress: &Arc<Progress>,
    part: &Path,
    partial: &Path,
) -> Result<(), InstallError> {
    let archive = &services.archive;
    std::fs::create_dir_all(home.root()).map_err(|e| other("creating Pi's folder", e))?;
    // Leftovers of a run that was killed.
    std::fs::remove_file(part).ok();
    std::fs::remove_dir_all(partial).ok();
    if archive.url.starts_with("http://") {
        return Err(InstallError::Other(
            "the download address is not https".into(),
        ));
    }

    if let Err(err) = services.transport.download(&archive.url, part, progress) {
        if progress.is_cancelled() || is_cancelled(&err) {
            return Err(InstallError::Cancelled);
        }
        log::warn!("Pi download failed: {err:#}");
        return Err(InstallError::Network);
    }
    if progress.is_cancelled() {
        return Err(InstallError::Cancelled);
    }

    // Nothing runs, and nothing unpacks, before both checks pass.
    let size = std::fs::metadata(part)
        .map_err(|e| other("reading the download", e))?
        .len();
    if archive.bytes.is_some_and(|expected| expected != size) {
        return Err(InstallError::Damaged);
    }
    let actual = sha256_file(part).map_err(|e| other("checking the download", e))?;
    if !actual.eq_ignore_ascii_case(archive.sha256.trim()) {
        return Err(InstallError::Damaged);
    }
    if progress.is_cancelled() {
        return Err(InstallError::Cancelled);
    }

    std::fs::create_dir(partial).map_err(|e| other("creating a folder", e))?;
    // bsdtar refuses absolute paths and `..` in an archive unless told otherwise.
    let out = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(part)
        .arg("-C")
        .arg(partial)
        .output()
        .map_err(|e| other("running tar", e))?;
    if !out.status.success() {
        return Err(InstallError::Other(format!(
            "the archive could not be unpacked ({})",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let unpacked = partial.join("pi");
    if !unpacked.join("pi").is_file() {
        return Err(InstallError::Other("the archive does not hold Pi".into()));
    }
    if progress.is_cancelled() {
        return Err(InstallError::Cancelled);
    }

    let runtime = home.runtime_dir();
    if runtime.exists() {
        std::fs::remove_dir_all(&runtime).map_err(|e| other("replacing the old Pi", e))?;
    }
    std::fs::rename(&unpacked, &runtime).map_err(|e| other("moving Pi into place", e))?;
    if let Err(err) = pi::write_runtime_files(home, shim) {
        // Do not leave Pi half installed.
        let _ = std::fs::remove_dir_all(&runtime);
        return Err(other("writing Pi's files", err));
    }
    Ok(())
}

// ----- connect with a key -----

fn connect_worker(
    home: &PiHome,
    shim: &ShimCommand,
    services: &Services,
    cancel: &Progress,
    target: &Target,
    key: &Secret,
) -> PiState {
    let verdict = services
        .checker
        .check(&target.base_url, target.format, key.as_str());
    if cancel.is_cancelled() {
        return disk_state(home);
    }
    match verdict {
        Verdict::Accepted => {}
        Verdict::Rejected => {
            return PiState::KeyNotAccepted {
                message: format!(
                    "{} did not accept this key. Check it and try again.",
                    target.name
                ),
            };
        }
        Verdict::Status(code) => {
            return PiState::ConnectFailed {
                message: format!(
                    "{} answered with an error (HTTP {code}). Check the address and try again.",
                    target.name
                ),
            };
        }
        Verdict::Unreachable => {
            return PiState::ConnectFailed {
                message: if target.custom() {
                    "This endpoint could not be reached. Check the address and your internet \
                     connection, then try again."
                        .into()
                } else {
                    format!(
                        "{} could not be reached. Check your internet connection and try again.",
                        target.name
                    )
                },
            };
        }
    }
    match save_connection(home, shim, target, key.as_str()) {
        Ok(()) => PiState::Ready,
        Err(err) => {
            log::warn!("could not save the Pi connection: {err:#}");
            PiState::ConnectFailed {
                message: format!("Pi's settings could not be saved: {err:#}"),
            }
        }
    }
}

fn read_json_object(path: &Path) -> Result<serde_json::Map<String, Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(Default::default());
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => bail!("{} is not a JSON object", path.display()),
        Err(_) => bail!("{} is not valid JSON", path.display()),
    }
}

fn object_entry<'a>(
    map: &'a mut serde_json::Map<String, Value>,
    key: &str,
    file: &str,
) -> Result<&'a mut serde_json::Map<String, Value>> {
    map.entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("`{key}` in {file} is not an object"))
}

fn json_text(map: serde_json::Map<String, Value>) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(&Value::Object(map))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Writes `bytes` to `path` with mode 0600 from the first byte, replacing the file at once.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("a file with no folder")?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    // On Windows the file keeps the permissions of the user's profile folder.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    tmp.write_all(bytes)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Merges the connection into Pi's agent dir and writes the launcher. Reads every file first,
/// so a file that cannot be read stops the save before anything changes.
fn save_connection(home: &PiHome, shim: &ShimCommand, target: &Target, key: &str) -> Result<()> {
    let agent = home.agent_dir();
    // core-names: allow the core's own data file names
    let auth_path = agent.join("auth.json");
    let models_path = agent.join("models.json");
    let settings_path = agent.join("settings.json");
    // core-names: end

    let mut auth = read_json_object(&auth_path)?;
    auth.insert(
        target.provider.into(),
        json!({ "type": "api_key", "key": key }),
    );

    let models = match &target.model {
        Some(model) => {
            let mut models = read_json_object(&models_path)?;
            // core-names: allow the core's own data file names
            let providers = object_entry(&mut models, "providers", "models.json")?;
            // core-names: end
            providers.insert(
                CUSTOM_PROVIDER.into(),
                json!({
                    "name": "Custom endpoint",
                    "baseUrl": target.base_url,
                    "api": target.format.pi_api(),
                    "models": [{ "id": model }],
                }),
            );
            Some(models)
        }
        None => None,
    };

    let mut settings = read_json_object(&settings_path)?;
    let was_custom =
        settings.get("defaultProvider").and_then(Value::as_str) == Some(CUSTOM_PROVIDER);
    settings.insert("defaultProvider".into(), target.provider.into());
    match &target.model {
        Some(model) => {
            settings.insert("defaultModel".into(), model.clone().into());
        }
        None if was_custom => {
            // The custom model ID means nothing to another provider.
            settings.remove("defaultModel");
        }
        None => {}
    }

    let auth = json_text(auth)?;
    let models = models.map(json_text).transpose()?;
    let settings = json_text(settings)?;
    std::fs::create_dir_all(&agent)?;
    write_private(&auth_path, &auth)?;
    if let Some(models) = models {
        margin_agent::data_dir::write_atomic(&models_path, &models)
            .with_context(|| format!("writing {}", models_path.display()))?;
    }
    margin_agent::data_dir::write_atomic(&settings_path, &settings)
        .with_context(|| format!("writing {}", settings_path.display()))?;
    pi::write_runtime_files(home, shim)?;
    pi::write_launcher(home)?;
    Ok(())
}

// ----- ChatGPT sign-in -----

/// `text` without terminal escape sequences.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        } else {
            chars.next();
        }
    }
    out
}

/// The first complete `https://` URL in `output`: one that is followed by a line break or space.
fn find_url(output: &str) -> Option<String> {
    let text = strip_ansi(output);
    let start = text.find("https://")?;
    let rest = &text[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c.is_control())?;
    Some(rest[..end].to_string())
}

/// Pi's browser sign-in needs a pseudo-terminal, which Windows does not give a child process
/// the way `openpty` does. Margin does not offer Pi setup on Windows (issue #3 leaves it out), so
/// this only says so.
#[cfg(not(unix))]
fn spawn_in_pty(
    _program: &Path,
    _args: &[&str],
    _envs: &[(String, String)],
) -> Result<(std::process::Child, std::fs::File)> {
    bail!("signing in with a browser is not available on Windows")
}

/// Runs `program args` with a pseudo-terminal as its terminal, in its own process group.
#[cfg(unix)]
fn spawn_in_pty(
    program: &Path,
    args: &[&str],
    envs: &[(String, String)],
) -> Result<(std::process::Child, std::fs::File)> {
    let mut master = -1;
    let mut slave = -1;
    #[allow(unused_mut)]
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 240,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `openpty` fills the two descriptors; the null pointers mean no name and no
    // termios. On success both are open and owned by nobody else, so they go into `OwnedFd`.
    let (master, slave) = unsafe {
        if libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            #[cfg(target_os = "linux")]
            &size,
            #[cfg(not(target_os = "linux"))]
            &mut size,
        ) != 0
        {
            return Err(std::io::Error::last_os_error()).context("opening a terminal");
        }
        (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave.try_clone()?));
    for (key, value) in envs {
        command.env(key, value);
    }
    // SAFETY: the closure runs between fork and exec and calls only `setsid` and `ioctl`, which
    // are async-signal-safe. It makes the child lead a new session whose terminal is the pty.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            Ok(())
        });
    }
    let child = command
        .spawn()
        .with_context(|| format!("running {}", program.display()))?;
    // The child holds the other end now. Without this, reading never sees the child exit.
    drop(slave);
    Ok((child, std::fs::File::from(master)))
}

fn pi_env(home: &PiHome, services: &Services) -> Vec<(String, String)> {
    let mut env = vec![(
        "PI_CODING_AGENT_DIR".to_string(),
        home.agent_dir().to_string_lossy().into_owned(),
    )];
    env.extend(services.extra_env.iter().cloned());
    env
}

fn sign_in_failed(message: &str) -> PiState {
    PiState::ConnectFailed {
        message: message.into(),
    }
}

fn sign_in_worker(
    home: &PiHome,
    services: &Services,
    job: &JobHandle,
    tx: &futures::channel::mpsc::UnboundedSender<Event>,
) {
    let state = run_sign_in(home, services, job, tx);
    if job.cancel.is_cancelled() {
        // The person left. Nobody listens to this job any more.
        return;
    }
    tx.unbounded_send(Event::Finished(state)).ok();
}

fn run_sign_in(
    home: &PiHome,
    services: &Services,
    job: &JobHandle,
    tx: &futures::channel::mpsc::UnboundedSender<Event>,
) -> PiState {
    let program = services
        .pi_program
        .clone()
        .unwrap_or_else(|| home.pi_binary());
    let env = pi_env(home, services);
    let (mut child, mut master) = match spawn_in_pty(&program, &["auth", "login", "openai"], &env) {
        Ok(spawned) => spawned,
        Err(err) => {
            log::warn!("could not start Pi's sign-in: {err:#}");
            return sign_in_failed("Pi could not start the sign-in. Try again.");
        }
    };
    job.pgid.store(child.id() as i32, Ordering::SeqCst);
    // A cancel that arrived before the process group was known.
    if job.cancel.is_cancelled() {
        child.kill().ok();
    }

    // Wake the blocking read when the time is up.
    let started = Instant::now();
    let timeout_pgid = job.pgid.clone();
    let finished = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let finished = finished.clone();
        std::thread::spawn(move || {
            while !finished.load(Ordering::SeqCst) {
                if started.elapsed() > SIGN_IN_LIMIT {
                    let pgid = timeout_pgid.load(Ordering::SeqCst);
                    kill_group(pgid);
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        })
    };

    let mut output = String::new();
    let mut sent_url = false;
    let mut buf = [0u8; 4096];
    loop {
        match master.read(&mut buf) {
            // The child closed the terminal: it exited. macOS reports that as EIO.
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if !sent_url {
                    output.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(url) = find_url(&output) {
                        sent_url = true;
                        output.clear();
                        tx.unbounded_send(Event::Url(url)).ok();
                    } else if output.len() > 64 * 1024 {
                        output.clear();
                    }
                }
            }
        }
    }
    let status = child.wait();
    job.pgid.store(0, Ordering::SeqCst);
    finished.store(true, Ordering::SeqCst);
    watchdog.join().ok();
    drop(master);
    if job.cancel.is_cancelled() {
        return PiState::Installed;
    }
    if started.elapsed() > SIGN_IN_LIMIT {
        return sign_in_failed("The sign-in took too long. Try again.");
    }
    if !status.map(|s| s.success()).unwrap_or(false) {
        return sign_in_failed("The sign-in did not finish. Try again.");
    }

    tx.unbounded_send(Event::Connecting).ok();
    let check = Command::new(&program)
        .args(["auth", "check", "--provider", "openai"])
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let ready = check
        .map(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.trim() == "ready")
        })
        .unwrap_or(false);
    if !ready {
        return sign_in_failed("Pi did not keep the sign-in. Try again.");
    }
    if job.cancel.is_cancelled() {
        return PiState::Installed;
    }
    match pi::write_launcher(home) {
        Ok(()) => PiState::Ready,
        Err(err) => {
            log::warn!("could not write the Pi launcher: {err:#}");
            sign_in_failed("Pi's settings could not be saved.")
        }
    }
}

#[cfg(test)]
// The tests run Pi stand-ins written as shell scripts and use Unix modes and signals.
#[cfg(unix)]
mod tests;
