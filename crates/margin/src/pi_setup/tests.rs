//! The setup service against a stub transport, a stub key checker, a fake `pi` script and a fake
//! endpoint on 127.0.0.1.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use gpui::{Entity, TestAppContext};

use super::*;
use crate::extensions::catalog::CANCELLED;

const KEY: &str = "sk-test-9f8e7d6c5b4a";

fn shim() -> ShimCommand {
    ShimCommand::new("/bin/margin", vec!["mcp-shim".into()])
}

fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A tar.gz holding `pi/pi`, like Pi's own archive, and its sha256.
fn fixture_archive(dir: &Path) -> (Vec<u8>, String) {
    let pkg = dir.join("pkg");
    script(&pkg.join("pi/pi"), "#!/bin/sh\nexit 0\n");
    std::fs::create_dir_all(pkg.join("pi/docs")).unwrap();
    std::fs::write(pkg.join("pi/docs/index.md"), "docs").unwrap();
    let out = dir.join("pi.tar.gz");
    let status = Command::new("/usr/bin/tar")
        .arg("-czf")
        .arg(&out)
        .arg("-C")
        .arg(&pkg)
        .arg("pi")
        .status()
        .unwrap();
    assert!(status.success());
    (std::fs::read(&out).unwrap(), sha256_file(&out).unwrap())
}

/// Serves `bytes`. The first `fail_first` downloads drop the connection half way. With `block`,
/// a download writes a few bytes and waits until it is cancelled.
struct Stub {
    bytes: Vec<u8>,
    fail_first: AtomicUsize,
    block: bool,
    started: AtomicBool,
    calls: AtomicUsize,
}

impl Stub {
    fn new(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            bytes,
            fail_first: AtomicUsize::new(0),
            block: false,
            started: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
        })
    }
}

impl Transport for Stub {
    fn read(&self, _url: &str, _max_secs: u32) -> Result<Vec<u8>> {
        bail!("not used")
    }

    fn download(&self, _url: &str, to: &Path, progress: &Progress) -> Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.block {
            std::fs::write(to, b"partial")?;
            self.started.store(true, Ordering::SeqCst);
            loop {
                if progress.is_cancelled() {
                    bail!(CANCELLED);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if self
            .fail_first
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            std::fs::write(to, &self.bytes[..self.bytes.len() / 2])?;
            bail!("connection reset by peer");
        }
        std::fs::write(to, &self.bytes)?;
        progress
            .done
            .store(self.bytes.len() as u64, Ordering::SeqCst);
        Ok(())
    }
}

/// Answers every key with one verdict and remembers what it was asked.
struct StubChecker {
    verdict: Verdict,
    asked: Mutex<Vec<(String, KeyFormat, String)>>,
}

impl StubChecker {
    fn new(verdict: Verdict) -> Arc<Self> {
        Arc::new(Self {
            verdict,
            asked: Mutex::new(Vec::new()),
        })
    }
}

impl KeyChecker for StubChecker {
    fn check(&self, base_url: &str, format: KeyFormat, key: &str) -> Verdict {
        self.asked
            .lock()
            .unwrap()
            .push((base_url.into(), format, key.into()));
        self.verdict.clone()
    }
}

struct Rig {
    dir: tempfile::TempDir,
    support: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let support = dir.path().join("support");
        std::fs::create_dir_all(&support).unwrap();
        Self { dir, support }
    }

    fn home(&self) -> PiHome {
        PiHome::new(&self.support)
    }

    /// Pi unpacked, as after an install.
    fn unpack_pi(&self) {
        script(&self.home().pi_binary(), "#!/bin/sh\nexit 0\n");
    }

    fn services(
        &self,
        transport: Arc<dyn Transport + Send + Sync>,
        checker: Arc<dyn KeyChecker>,
        archive: Archive,
    ) -> Services {
        Services {
            archive,
            transport,
            checker,
            opener: Arc::new(|_| {}),
            pi_program: None,
            extra_env: vec![(
                "HOME".into(),
                self.dir.path().join("home").to_string_lossy().into_owned(),
            )],
        }
    }

    fn setup(&self, cx: &mut TestAppContext, services: Services) -> Entity<PiSetup> {
        cx.executor().allow_parking();
        let support = self.support.clone();
        cx.new(|_| PiSetup::with_services(&support, shim(), services))
    }
}

/// The sha256 of exactly the bytes `stub` serves. Building the archive again would give other
/// bytes whenever the two builds fall in different seconds, because tar stores file mtimes.
fn sha256_of(rig: &Rig, bytes: &[u8]) -> String {
    let path = rig.dir.path().join("served.tar.gz");
    std::fs::write(&path, bytes).unwrap();
    sha256_file(&path).unwrap()
}

fn fixture_services(rig: &Rig, stub: Arc<Stub>) -> Services {
    let sha = sha256_of(rig, &stub.bytes);
    let bytes = stub.bytes.len() as u64;
    rig.services(
        stub,
        StubChecker::new(Verdict::Accepted),
        Archive {
            url: "https://example.test/pi.tar.gz".into(),
            bytes: Some(bytes),
            sha256: sha,
        },
    )
}

fn state(setup: &Entity<PiSetup>, cx: &mut TestAppContext) -> PiState {
    setup.read_with(cx, |s, _| s.state().clone())
}

fn wait_state(
    setup: &Entity<PiSetup>,
    cx: &mut TestAppContext,
    what: &str,
    done: impl Fn(&PiState) -> bool,
) -> PiState {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        let now = state(setup, cx);
        if done(&now) {
            return now;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; the state is {now:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn is_settled(state: &PiState) -> bool {
    !matches!(
        state,
        PiState::Installing { .. } | PiState::Connecting | PiState::SigningIn { .. }
    )
}

fn files_in(dir: &Path) -> Vec<String> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

// ----- install: S1 to S5 -----

fn fixture_stub(rig: &Rig) -> Arc<Stub> {
    let (bytes, _) = fixture_archive(&rig.dir.path().join("fx"));
    Stub::new(bytes)
}

#[gpui::test]
fn install_checks_the_archive_unpacks_it_and_writes_the_runtime_files(cx: &mut TestAppContext) {
    let rig = Rig::new();
    let setup = rig.setup(cx, fixture_services(&rig, fixture_stub(&rig)));
    assert_eq!(state(&setup, cx), PiState::NotInstalled);
    setup.update(cx, |s, cx| s.install(cx));
    assert!(matches!(
        state(&setup, cx),
        PiState::Installing { total, .. } if total > 0
    ));
    let end = wait_state(&setup, cx, "the install", is_settled);
    assert_eq!(end, PiState::Installed);

    let home = rig.home();
    assert!(home.has_pi());
    assert!(home.runtime_dir().join("docs/index.md").is_file());
    assert!(home.pi_acp().is_file());
    assert!(home.wrapper().is_file());
    assert!(home.mcp_config().is_file());
    assert!(!home.launcher().exists());
    let mut left = files_in(home.root());
    left.sort();
    assert_eq!(left, ["agent", "pi", "pi-acp.mjs", "pi-wrapper.sh"]);
}

#[gpui::test]
fn a_wrong_checksum_runs_and_unpacks_nothing(cx: &mut TestAppContext) {
    let rig = Rig::new();
    let mut services = fixture_services(&rig, fixture_stub(&rig));
    services.archive.sha256 = "0".repeat(64);
    let setup = rig.setup(cx, services);
    setup.update(cx, |s, cx| s.install(cx));
    let end = wait_state(&setup, cx, "the install", is_settled);
    assert_eq!(
        end,
        PiState::InstallFailed {
            reason: "The download was damaged. Try again.".into()
        }
    );
    assert!(files_in(rig.home().root()).is_empty());
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn the_archive_description_matches_the_served_bytes_across_a_second_boundary() {
    let rig = Rig::new();
    let stub = fixture_stub(&rig);
    // tar stores file mtimes with one second resolution, so a rebuild in a later second differs.
    let started = unix_seconds();
    while unix_seconds() == started {
        std::thread::sleep(Duration::from_millis(10));
    }
    let services = fixture_services(&rig, stub.clone());
    assert_eq!(services.archive.bytes, Some(stub.bytes.len() as u64));
    assert_eq!(services.archive.sha256, sha256_of(&rig, &stub.bytes));
}

#[gpui::test]
fn a_dropped_connection_fails_the_install_and_the_next_one_works(cx: &mut TestAppContext) {
    let rig = Rig::new();
    let stub = fixture_stub(&rig);
    stub.fail_first.store(1, Ordering::SeqCst);
    let setup = rig.setup(cx, fixture_services(&rig, stub.clone()));
    setup.update(cx, |s, cx| s.install(cx));
    let end = wait_state(&setup, cx, "the install", is_settled);
    assert_eq!(
        end,
        PiState::InstallFailed {
            reason: "The download stopped. Check your internet connection and try again.".into()
        }
    );
    assert!(files_in(rig.home().root()).is_empty());

    setup.update(cx, |s, cx| s.install(cx));
    let end = wait_state(&setup, cx, "the second install", is_settled);
    assert_eq!(end, PiState::Installed);
    assert_eq!(stub.calls.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn cancelling_an_install_leaves_no_partial_files(cx: &mut TestAppContext) {
    let rig = Rig::new();
    let (bytes, _) = fixture_archive(&rig.dir.path().join("fx"));
    let stub = Arc::new(Stub {
        bytes,
        fail_first: AtomicUsize::new(0),
        block: true,
        started: AtomicBool::new(false),
        calls: AtomicUsize::new(0),
    });
    let setup = rig.setup(cx, fixture_services(&rig, stub.clone()));
    setup.update(cx, |s, cx| s.install(cx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !stub.started.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "the download never started");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(rig.home().root().join("download.part").is_file());

    setup.update(cx, |s, cx| s.cancel(cx));
    let end = wait_state(&setup, cx, "the cancel", is_settled);
    assert_eq!(end, PiState::NotInstalled);
    assert!(files_in(rig.home().root()).is_empty());
}

#[gpui::test]
fn the_state_is_read_from_disk_at_start(cx: &mut TestAppContext) {
    let rig = Rig::new();
    let setup = rig.setup(cx, fixture_services(&rig, fixture_stub(&rig)));
    setup.update(cx, |s, cx| s.install(cx));
    wait_state(&setup, cx, "the install", is_settled);

    // Margin starts again.
    let again = rig.setup(cx, fixture_services(&rig, fixture_stub(&rig)));
    assert_eq!(state(&again, cx), PiState::Installed);

    pi::write_launcher(&rig.home()).unwrap();
    let again = rig.setup(cx, fixture_services(&rig, fixture_stub(&rig)));
    assert_eq!(state(&again, cx), PiState::Ready);
}

// ----- connect with a key: S6 to S9, S12 -----

fn key_rig(cx: &mut TestAppContext, verdict: Verdict) -> (Rig, Entity<PiSetup>, Arc<StubChecker>) {
    let rig = Rig::new();
    rig.unpack_pi();
    let checker = StubChecker::new(verdict);
    let services = rig.services(
        fixture_stub(&rig),
        checker.clone(),
        Archive {
            url: "https://example.test/pi.tar.gz".into(),
            bytes: None,
            sha256: String::new(),
        },
    );
    let setup = rig.setup(cx, services);
    assert_eq!(state(&setup, cx), PiState::Installed);
    (rig, setup, checker)
}

fn connect(setup: &Entity<PiSetup>, cx: &mut TestAppContext, choice: KeyChoice) -> PiState {
    setup.update(cx, |s, cx| s.connect_key(choice, cx));
    wait_state(setup, cx, "the connection", is_settled)
}

#[gpui::test]
fn an_accepted_openai_key_is_saved_and_pi_becomes_ready(cx: &mut TestAppContext) {
    for (choice, provider, base) in [
        (
            KeyChoice::OpenAi {
                key: Secret::new(format!(" {KEY}\n")),
            },
            "openai",
            "https://api.openai.com/v1",
        ),
        (
            KeyChoice::Anthropic {
                key: Secret::new(KEY),
            },
            "anthropic",
            "https://api.anthropic.com",
        ),
    ] {
        let (rig, setup, checker) = key_rig(cx, Verdict::Accepted);
        assert_eq!(connect(&setup, cx, choice), PiState::Ready);
        let asked = checker.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, base);
        assert_eq!(asked[0].2, KEY, "the checker gets the trimmed key");

        let agent = rig.home().agent_dir();
        let mode = std::fs::metadata(agent.join("auth.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let auth = read_json(&agent.join("auth.json"));
        assert_eq!(auth[provider], json!({"type": "api_key", "key": KEY}));
        assert_eq!(
            read_json(&agent.join("settings.json"))["defaultProvider"],
            provider
        );
        assert!(!agent.join("models.json").exists());
        assert!(rig.home().launcher().is_file());
    }
}

#[gpui::test]
fn a_custom_endpoint_gets_a_provider_a_model_and_a_key(cx: &mut TestAppContext) {
    let (rig, setup, checker) = key_rig(cx, Verdict::Accepted);
    let end = connect(
        &setup,
        cx,
        KeyChoice::Custom {
            endpoint: "https://llm.example.test/v1/".into(),
            format: KeyFormat::Anthropic,
            model: "big-model".into(),
            key: Secret::new(KEY),
        },
    );
    assert_eq!(end, PiState::Ready);
    assert_eq!(
        checker.asked.lock().unwrap()[0],
        (
            "https://llm.example.test/v1".to_string(),
            KeyFormat::Anthropic,
            KEY.to_string()
        )
    );
    let agent = rig.home().agent_dir();
    let models = read_json(&agent.join("models.json"));
    assert_eq!(
        models["providers"]["margin-custom"],
        json!({
            "name": "Custom endpoint",
            "baseUrl": "https://llm.example.test/v1",
            "api": "anthropic-messages",
            "models": [{"id": "big-model"}],
        })
    );
    assert_eq!(
        read_json(&agent.join("auth.json"))["margin-custom"]["key"],
        KEY
    );
    let settings = read_json(&agent.join("settings.json"));
    assert_eq!(settings["defaultProvider"], "margin-custom");
    assert_eq!(settings["defaultModel"], "big-model");
}

#[gpui::test]
fn a_custom_endpoint_must_be_https_or_this_mac(cx: &mut TestAppContext) {
    let (rig, setup, checker) = key_rig(cx, Verdict::Accepted);
    for endpoint in [
        "http://llm.example.test/v1",
        "ftp://x",
        "https://",
        "llm.example",
    ] {
        let end = connect(
            &setup,
            cx,
            KeyChoice::Custom {
                endpoint: endpoint.into(),
                format: KeyFormat::OpenAi,
                model: "m".into(),
                key: Secret::new(KEY),
            },
        );
        assert!(matches!(end, PiState::ConnectFailed { .. }), "{endpoint}");
    }
    assert!(checker.asked.lock().unwrap().is_empty());
    assert!(
        files_in(&rig.home().agent_dir())
            .iter()
            .all(|f| f != "auth.json")
    );
    for ok in [
        "http://127.0.0.1:8080/v1",
        "http://localhost/v1",
        "https://a.example",
    ] {
        assert!(allowed_endpoint(ok), "{ok}");
    }
    assert!(!allowed_endpoint("http://127.0.0.1.example.test/v1"));
    for bad in [
        "http://localhost:80@evil.test/",
        "http://127.0.0.1:x/v1",
        "https://user@evil.test/v1",
        "https://a.example\nheader = \"x\"",
        "https://",
    ] {
        assert!(!allowed_endpoint(bad), "{bad:?}");
    }
}

#[gpui::test]
fn a_rejected_key_writes_nothing_and_says_which_provider(cx: &mut TestAppContext) {
    let (rig, setup, _) = key_rig(cx, Verdict::Rejected);
    let end = connect(
        &setup,
        cx,
        KeyChoice::OpenAi {
            key: Secret::new(KEY),
        },
    );
    assert_eq!(
        end,
        PiState::KeyNotAccepted {
            message: "OpenAI did not accept this key. Check it and try again.".into()
        }
    );
    let end = connect(
        &setup,
        cx,
        KeyChoice::Anthropic {
            key: Secret::new(KEY),
        },
    );
    assert_eq!(
        end,
        PiState::KeyNotAccepted {
            message: "Anthropic did not accept this key. Check it and try again.".into()
        }
    );
    let end = connect(
        &setup,
        cx,
        KeyChoice::Custom {
            endpoint: "https://llm.example.test".into(),
            format: KeyFormat::OpenAi,
            model: "m".into(),
            key: Secret::new(KEY),
        },
    );
    assert_eq!(
        end,
        PiState::KeyNotAccepted {
            message: "This endpoint did not accept this key. Check it and try again.".into()
        }
    );
    let agent = rig.home().agent_dir();
    for name in ["auth.json", "models.json", "settings.json"] {
        assert!(!agent.join(name).exists(), "{name}");
    }
    assert!(!rig.home().launcher().exists());

    // Back returns to the form's start.
    setup.update(cx, |s, cx| s.back(cx));
    assert_eq!(state(&setup, cx), PiState::Installed);
}

#[gpui::test]
fn an_unreachable_provider_is_not_a_rejected_key(cx: &mut TestAppContext) {
    let (_rig, setup, _) = key_rig(cx, Verdict::Unreachable);
    let end = connect(
        &setup,
        cx,
        KeyChoice::OpenAi {
            key: Secret::new(KEY),
        },
    );
    assert_eq!(
        end,
        PiState::ConnectFailed {
            message: "OpenAI could not be reached. Check your internet connection and try again."
                .into()
        }
    );
}

#[gpui::test]
fn connecting_keeps_other_entries_and_never_touches_the_users_pi_files(cx: &mut TestAppContext) {
    let (rig, setup, _) = key_rig(cx, Verdict::Accepted);
    let agent = rig.home().agent_dir();
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(
        agent.join("auth.json"),
        r#"{"google": {"type": "api_key", "key": "other"}}"#,
    )
    .unwrap();
    std::fs::write(
        agent.join("models.json"),
        r#"{"providers": {"ollama": {"baseUrl": "http://localhost:11434/v1"}}}"#,
    )
    .unwrap();
    std::fs::write(
        agent.join("settings.json"),
        r#"{"quietStartup": true, "defaultProvider": "google", "defaultModel": "g1"}"#,
    )
    .unwrap();
    std::fs::write(
        agent.join("mcp.json"),
        r#"{"mcpServers": {"mine": {"url": "https://x.example"}}}"#,
    )
    .unwrap();
    let users = rig.dir.path().join("home/.pi/agent");
    std::fs::create_dir_all(&users).unwrap();
    let theirs = [
        (
            "auth.json",
            r#"{"openai": {"type": "api_key", "key": "theirs"}}"#,
        ),
        ("models.json", r#"{"providers": {}}"#),
        ("settings.json", r#"{"theme": "dark"}"#),
        (
            "mcp.json",
            r#"{"mcpServers": {"theirs": {"command": "x"}}}"#,
        ),
    ];
    for (name, text) in theirs {
        std::fs::write(users.join(name), text).unwrap();
    }

    let end = connect(
        &setup,
        cx,
        KeyChoice::Custom {
            endpoint: "https://llm.example.test".into(),
            format: KeyFormat::OpenAi,
            model: "m1".into(),
            key: Secret::new(KEY),
        },
    );
    assert_eq!(end, PiState::Ready);
    let auth = read_json(&agent.join("auth.json"));
    assert_eq!(auth["google"]["key"], "other");
    assert_eq!(auth["margin-custom"]["key"], KEY);
    let models = read_json(&agent.join("models.json"));
    assert!(models["providers"]["ollama"].is_object());
    assert!(models["providers"]["margin-custom"].is_object());
    let settings = read_json(&agent.join("settings.json"));
    assert_eq!(settings["quietStartup"], true);
    assert_eq!(settings["defaultProvider"], "margin-custom");
    let mcp = read_json(&agent.join("mcp.json"));
    assert!(mcp["mcpServers"]["mine"].is_object());
    assert!(mcp["mcpServers"]["margin"].is_object());
    for (name, text) in theirs {
        assert_eq!(std::fs::read_to_string(users.join(name)).unwrap(), text);
    }
    assert_eq!(files_in(&users).len(), theirs.len());

    // Switching to a hosted provider drops the custom model ID, which means nothing to it.
    let setup2 = rig.setup(
        cx,
        rig.services(
            fixture_stub(&rig),
            StubChecker::new(Verdict::Accepted),
            Archive {
                url: String::new(),
                bytes: None,
                sha256: String::new(),
            },
        ),
    );
    assert_eq!(state(&setup2, cx), PiState::Ready);
    setup2.update(cx, |s, cx| s.back(cx));
    let end = connect(
        &setup2,
        cx,
        KeyChoice::OpenAi {
            key: Secret::new(KEY),
        },
    );
    assert_eq!(end, PiState::Ready);
    let settings = read_json(&agent.join("settings.json"));
    assert_eq!(settings["defaultProvider"], "openai");
    assert!(settings.get("defaultModel").is_none());
    assert_eq!(settings["quietStartup"], true);
}

#[gpui::test]
fn a_settings_file_that_cannot_be_read_stops_the_save_before_anything_changes(
    cx: &mut TestAppContext,
) {
    let (rig, setup, _) = key_rig(cx, Verdict::Accepted);
    let agent = rig.home().agent_dir();
    std::fs::create_dir_all(&agent).unwrap();
    std::fs::write(agent.join("settings.json"), "{nope").unwrap();
    let end = connect(
        &setup,
        cx,
        KeyChoice::OpenAi {
            key: Secret::new(KEY),
        },
    );
    assert!(matches!(end, PiState::ConnectFailed { .. }), "{end:?}");
    assert!(!agent.join("auth.json").exists());
    assert!(!rig.home().launcher().exists());
    assert_eq!(
        std::fs::read_to_string(agent.join("settings.json")).unwrap(),
        "{nope"
    );
}

/// Keeps every log line, so a test can look for a key in them.
struct Capture(Mutex<String>);

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        // The WebAssembly compiler other tests start logs a line for every instruction at
        // trace level, and formatting some of them logs again. Neither holds a key.
        let target = record.target();
        if ["cranelift", "regalloc", "wasmtime", "wasmparser"]
            .iter()
            .any(|noisy| target.starts_with(noisy))
        {
            return;
        }
        // Format before taking the lock: an argument that logs while it is formatted would
        // otherwise wait for a lock its own thread holds.
        let line = format!("{}\n", record.args());
        self.0.lock().unwrap().push_str(&line);
    }
    fn flush(&self) {}
}

fn capture() -> &'static Capture {
    static CAPTURE: OnceLock<&'static Capture> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let capture: &'static Capture = Box::leak(Box::new(Capture(Mutex::new(String::new()))));
        let _ = log::set_logger(capture);
        log::set_max_level(log::LevelFilter::Trace);
        capture
    })
}

#[gpui::test]
fn no_log_line_and_no_debug_text_holds_the_key(cx: &mut TestAppContext) {
    let capture = capture();
    let secret = "sk-never-in-a-log-77aa88bb";
    let choice = KeyChoice::OpenAi {
        key: Secret::new(secret),
    };
    assert!(!format!("{choice:?}").contains(secret));

    for verdict in [
        Verdict::Accepted,
        Verdict::Rejected,
        Verdict::Status(500),
        Verdict::Unreachable,
    ] {
        let (rig, setup, _) = key_rig(cx, verdict);
        // One run that fails while saving, which logs.
        if rig.home().agent_dir().exists() {
            std::fs::remove_dir_all(rig.home().agent_dir()).unwrap();
        }
        connect(
            &setup,
            cx,
            KeyChoice::OpenAi {
                key: Secret::new(secret),
            },
        );
    }
    let rig = Rig::new();
    rig.unpack_pi();
    std::fs::create_dir_all(rig.home().agent_dir()).unwrap();
    std::fs::write(rig.home().agent_dir().join("settings.json"), "{bad").unwrap();
    let setup = rig.setup(
        cx,
        rig.services(
            fixture_stub(&rig),
            StubChecker::new(Verdict::Accepted),
            Archive {
                url: String::new(),
                bytes: None,
                sha256: String::new(),
            },
        ),
    );
    let end = connect(
        &setup,
        cx,
        KeyChoice::OpenAi {
            key: Secret::new(secret),
        },
    );
    if let PiState::ConnectFailed { message } = &end {
        assert!(!message.contains(secret));
    }
    assert!(!capture.0.lock().unwrap().contains(secret));
}

// ----- the curl check against a fake endpoint -----

/// A server on 127.0.0.1 that answers `GET /…models` by the key in the request, and keeps each
/// request's headers.
struct FakeEndpoint {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeEndpoint {
    fn start(good_key: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                let status = if head.starts_with("GET /boom") {
                    "500 Internal Server Error"
                } else if head.contains(good_key) {
                    "200 OK"
                } else {
                    "401 Unauthorized"
                };
                seen.lock().unwrap().push(head);
                let body = "{}";
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .ok();
                let mut rest = Vec::new();
                reader.read_to_end(&mut rest).ok();
            }
        });
        Self { port, requests }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

#[test]
fn the_curl_check_reads_the_model_list_with_the_key_in_a_header() {
    let server = FakeEndpoint::start(KEY);
    let curl = CurlChecker;
    assert_eq!(
        curl.check(&server.url("/v1"), KeyFormat::OpenAi, KEY),
        Verdict::Accepted
    );
    assert_eq!(
        curl.check(&server.url("/v1"), KeyFormat::OpenAi, "wrong-key"),
        Verdict::Rejected
    );
    assert_eq!(
        curl.check(&server.url(""), KeyFormat::Anthropic, KEY),
        Verdict::Accepted
    );
    assert_eq!(
        curl.check(&server.url("/boom"), KeyFormat::OpenAi, KEY),
        Verdict::Status(500)
    );
    // A key that cannot be a header value is rejected without a request.
    assert_eq!(
        curl.check(&server.url("/v1"), KeyFormat::OpenAi, "a\nb"),
        Verdict::Rejected
    );
    // A key with a quote or a backslash reaches the server unchanged.
    assert_eq!(
        curl.check(&server.url("/v1"), KeyFormat::OpenAi, r#"k"\q"#),
        Verdict::Rejected
    );

    let requests = server.requests.lock().unwrap().clone();
    assert!(
        requests[0].starts_with("GET /v1/models "),
        "{}",
        requests[0]
    );
    assert!(
        requests[0]
            .to_lowercase()
            .contains(&format!("authorization: bearer {KEY}").to_lowercase())
    );
    assert!(
        requests[2].starts_with("GET /v1/models "),
        "{}",
        requests[2]
    );
    assert!(requests[2].contains(&format!("x-api-key: {KEY}")));
    assert!(requests[2].contains("anthropic-version: 2023-06-01"));
    assert!(requests[4].contains(r#"Bearer k"\q"#), "{}", requests[4]);

    // Nothing listens on the port any more.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    assert_eq!(
        curl.check(
            &format!("http://127.0.0.1:{closed}/v1"),
            KeyFormat::OpenAi,
            KEY
        ),
        Verdict::Unreachable
    );
}

#[test]
fn the_models_url_follows_the_format() {
    let url = |base, format| CurlChecker::models_url(base, format);
    assert_eq!(
        url("https://api.openai.com/v1", KeyFormat::OpenAi),
        "https://api.openai.com/v1/models"
    );
    assert_eq!(
        url("https://api.anthropic.com", KeyFormat::Anthropic),
        "https://api.anthropic.com/v1/models"
    );
    assert_eq!(
        url("https://h.example/v1", KeyFormat::Anthropic),
        "https://h.example/v1/models"
    );
}

// ----- ChatGPT sign-in: S10 -----

fn sign_in_rig(
    cx: &mut TestAppContext,
    login_body: &str,
    check_body: &str,
) -> (Rig, Entity<PiSetup>, Arc<Mutex<Vec<String>>>) {
    let rig = Rig::new();
    rig.unpack_pi();
    let fake = rig.dir.path().join("fake-pi");
    let marker = rig.dir.path().join("marker");
    script(
        &fake,
        &format!(
            "#!/bin/sh\n\
             case \"$1 $2 $3\" in\n\
             \"auth login openai\") echo \"$PI_CODING_AGENT_DIR\" > '{marker}'; echo $$ > '{pid}'; {login_body} ;;\n\
             \"auth check --provider\") {check_body} ;;\n\
             esac\n",
            marker = marker.display(),
            pid = rig.dir.path().join("pid").display(),
        ),
    );
    let opened = Arc::new(Mutex::new(Vec::new()));
    let log = opened.clone();
    let mut services = rig.services(
        fixture_stub(&rig),
        StubChecker::new(Verdict::Accepted),
        Archive {
            url: String::new(),
            bytes: None,
            sha256: String::new(),
        },
    );
    services.pi_program = Some(fake);
    services.opener = Arc::new(move |url| log.lock().unwrap().push(url.to_string()));
    let setup = rig.setup(cx, services);
    (rig, setup, opened)
}

const URL_LINE: &str =
    "echo 'Open this URL to sign in:'; echo '  https://auth.example.test/authorize?a=1&b=2'";

#[gpui::test]
fn chatgpt_sign_in_shows_the_url_then_becomes_ready_by_itself(cx: &mut TestAppContext) {
    let (rig, setup, opened) = sign_in_rig(
        cx,
        &format!("{URL_LINE}; sleep 1; exit 0"),
        "echo ready; exit 0",
    );
    setup.update(cx, |s, cx| s.sign_in_chatgpt(cx));
    assert_eq!(state(&setup, cx), PiState::SigningIn { url: None });
    let waiting = wait_state(&setup, cx, "the sign-in URL", |s| {
        matches!(s, PiState::SigningIn { url: Some(_) }) || is_settled(s)
    });
    let url = "https://auth.example.test/authorize?a=1&b=2";
    assert_eq!(
        waiting,
        PiState::SigningIn {
            url: Some(url.into())
        }
    );

    // "Open the page again" opens the same URL.
    setup.update(cx, |s, _| s.open_sign_in_page());
    let deadline = Instant::now() + Duration::from_secs(10);
    while opened.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*opened.lock().unwrap(), [url]);

    let end = wait_state(&setup, cx, "the sign-in to finish", is_settled);
    assert_eq!(end, PiState::Ready);
    assert!(rig.home().launcher().is_file());
    // Pi ran with Margin's agent dir.
    let marker = std::fs::read_to_string(rig.dir.path().join("marker")).unwrap();
    assert_eq!(
        marker.trim(),
        rig.home().agent_dir().to_string_lossy().as_ref()
    );
    // The fake HOME stayed empty.
    assert!(!rig.dir.path().join("home/.pi").exists());
}

#[gpui::test]
fn going_back_kills_the_sign_in(cx: &mut TestAppContext) {
    let (rig, setup, _) = sign_in_rig(cx, &format!("{URL_LINE}; sleep 60"), "echo ready");
    setup.update(cx, |s, cx| s.sign_in_chatgpt(cx));
    wait_state(&setup, cx, "the sign-in URL", |s| {
        matches!(s, PiState::SigningIn { url: Some(_) })
    });
    let pid: i32 = std::fs::read_to_string(rig.dir.path().join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only asks whether the process exists.
    let alive = |pid: i32| unsafe { libc::kill(pid, 0) == 0 };
    assert!(alive(pid));

    setup.update(cx, |s, cx| s.back(cx));
    assert_eq!(state(&setup, cx), PiState::Installed);
    let deadline = Instant::now() + Duration::from_secs(10);
    // A killed child stays a zombie until the worker reaps it.
    while alive(pid) {
        assert!(Instant::now() < deadline, "the login process still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.run_until_parked();
    assert_eq!(state(&setup, cx), PiState::Installed);
    assert!(!rig.home().launcher().exists());

    // A new sign-in works after that.
    setup.update(cx, |s, cx| s.sign_in_chatgpt(cx));
    wait_state(&setup, cx, "the second sign-in URL", |s| {
        matches!(s, PiState::SigningIn { url: Some(_) })
    });
    setup.update(cx, |s, cx| s.cancel(cx));
    assert_eq!(state(&setup, cx), PiState::Installed);
}

#[gpui::test]
fn a_sign_in_that_fails_or_is_not_ready_does_not_connect(cx: &mut TestAppContext) {
    let (rig, setup, _) = sign_in_rig(cx, "exit 1", "echo ready");
    setup.update(cx, |s, cx| s.sign_in_chatgpt(cx));
    let end = wait_state(&setup, cx, "the sign-in", is_settled);
    assert!(matches!(end, PiState::ConnectFailed { .. }), "{end:?}");
    assert!(!rig.home().launcher().exists());

    let (rig, setup, _) = sign_in_rig(cx, &format!("{URL_LINE}; exit 0"), "echo not_ready; exit 1");
    setup.update(cx, |s, cx| s.sign_in_chatgpt(cx));
    let end = wait_state(&setup, cx, "the sign-in", is_settled);
    assert!(matches!(end, PiState::ConnectFailed { .. }), "{end:?}");
    assert!(!rig.home().launcher().exists());
}

#[test]
fn the_sign_in_url_is_found_through_terminal_codes() {
    assert_eq!(find_url("Open this URL\r\n  https://a.test/x?y=1"), None);
    assert_eq!(
        find_url("Open\r\n  \x1b[1mhttps://a.test/x?y=1&z=2\x1b[0m\r\nmore"),
        Some("https://a.test/x?y=1&z=2".into())
    );
}

/// Downloads the pinned Pi archive for this platform from the real release, through the app's own
/// install code: the production transport, the size and sha256 checks, the unpack and the runtime
/// files. It needs the network, so it is ignored in a normal run. `scripts/ci/linux-core.sh
/// pi-download` runs it on a hosted runner.
#[test]
#[ignore = "downloads about 60 MB from the Pi release"]
fn the_pinned_archive_downloads_checks_and_installs_for_real() {
    let dir = tempfile::tempdir().unwrap();
    let home = PiHome::new(dir.path());
    let services = Services::production();
    let progress = Progress::new(services.archive.bytes, None);
    let part = home.root().join("download.part");
    let partial = home.root().join("partial");
    let result = run_install(&home, &shim(), &services, &progress, &part, &partial);
    assert!(
        result.is_ok(),
        "the install of {} failed: {:?}",
        services.archive.url,
        result.err().map(|e| match e {
            InstallError::Cancelled => "cancelled".to_string(),
            InstallError::Network => "network".to_string(),
            InstallError::Damaged => "damaged (size or sha256 differ from the pin)".to_string(),
            InstallError::Other(cause) => cause,
        })
    );
    assert!(
        home.has_pi(),
        "Pi is not in {}",
        home.runtime_dir().display()
    );
    println!(
        "pi-download: {} installed, {} bytes, sha256 {}",
        services.archive.url,
        progress.done(),
        services.archive.sha256
    );
}
