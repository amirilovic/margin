//! How the pool starts an agent that runs through `npx`, against a fake `npx` shell script and
//! the fake agent. The script puts one line in a log for each run, so a test counts downloads.
//! Nothing here touches the real npm cache: every test has its own `npm_config_cache`.

// The fake npx is a shell script.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};
use std::time::Duration;

use margin_agent::client::{AgentConnection, AgentPool, StartErrorKind, start_sentence};
use margin_agent::policy::AutoPolicy;
use margin_agent::registry::{AgentSpec, Launch, Registry};

const PACKAGE: &str = "@scope/fake-acp";

/// Logs each run, waits `FAKE_NPX_SLEEP` seconds, and then either behaves like npx with a
/// half-installed package (`FAKE_NPX_REPAIR`), always fails (`FAKE_NPX_FAIL`) or runs the agent.
const FAKE_NPX: &str = r#"#!/bin/sh
echo "$$" >> "$FAKE_NPX_LOG"
if [ -n "$FAKE_NPX_SLEEP" ]; then sleep "$FAKE_NPX_SLEEP"; fi
if [ -n "$FAKE_NPX_REPAIR" ]; then
  for d in "$npm_config_cache"/_npx/*; do
    if [ -d "$d" ] && [ ! -f "$d/node_modules/.package-lock.json" ]; then
      echo "Error: Missing optional dependency @openai/codex-darwin-arm64. Reinstall Codex: npm install -g @openai/codex@latest" >&2
      exit 1
    fi
  done
  mkdir -p "$npm_config_cache/_npx/whole/node_modules"
  echo '{"_npx": {"packages": ["@scope/fake-acp"]}}' > "$npm_config_cache/_npx/whole/package.json"
  echo '{}' > "$npm_config_cache/_npx/whole/node_modules/.package-lock.json"
fi
if [ -n "$FAKE_NPX_FAIL" ]; then echo "npx failed" >&2; exit 1; fi
exec "$FAKE_AGENT"
"#;

/// Puts the fake `npx` first on this process's `PATH`, once.
fn fake_npx_on_path() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("margin-fake-npx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("npx");
        std::fs::write(&script, FAKE_NPX).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut paths = vec![dir];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        // Set before any test starts a process, and only once.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
    });
}

struct Setup {
    dir: tempfile::TempDir,
    pool: AgentPool,
}

impl Setup {
    /// A pool with `codex` (through the fake npx) and `plain` (the fake agent directly).
    fn new(extra: &[(&str, &str)]) -> Self {
        fake_npx_on_path();
        let dir = tempfile::tempdir().unwrap();
        let fake_agent = env!("CARGO_BIN_EXE_margin-fake-agent");
        let mut env: BTreeMap<String, String> = BTreeMap::new();
        env.insert(
            "npm_config_cache".into(),
            dir.path().join("cache").display().to_string(),
        );
        env.insert(
            "FAKE_NPX_LOG".into(),
            dir.path().join("npx.log").display().to_string(),
        );
        env.insert("FAKE_AGENT".into(), fake_agent.into());
        env.insert(
            "MARGIN_FAKE_AGENT_STATE".into(),
            dir.path().join("state").display().to_string(),
        );
        for (key, value) in extra {
            env.insert((*key).into(), (*value).into());
        }
        let mut registry = Registry::default();
        registry.add(AgentSpec {
            id: "codex".into(),
            name: "Codex".into(),
            launches: vec![Launch {
                command: "npx".into(),
                args: vec!["-y".into(), format!("{PACKAGE}@1")],
                requires: Vec::new(),
            }],
            env,
            multi_session: true,
            mcp_env: false,
        });
        registry.add(AgentSpec {
            id: "plain".into(),
            name: "Plain".into(),
            launches: vec![Launch {
                command: fake_agent.into(),
                args: Vec::new(),
                requires: Vec::new(),
            }],
            env: BTreeMap::new(),
            multi_session: true,
            mcp_env: false,
        });
        let pool = AgentPool::new(registry, Arc::new(AutoPolicy));
        Self { dir, pool }
    }

    fn cache(&self) -> PathBuf {
        self.dir.path().join("cache")
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.dir.path().join("npx.log"))
            .map(|log| log.lines().count())
            .unwrap_or(0)
    }

    /// An `_npx/<hash>` install of the package, with or without npm's closing lock file.
    fn install(&self, hash: &str, complete: bool) -> PathBuf {
        let dir = self.cache().join("_npx").join(hash);
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(
            dir.join("package.json"),
            format!(r#"{{"_npx": {{"packages": ["{PACKAGE}"]}}}}"#),
        )
        .unwrap();
        if complete {
            std::fs::write(dir.join("node_modules/.package-lock.json"), "{}").unwrap();
        }
        dir
    }
}

async fn works(conn: &AgentConnection, dir: &Path) {
    assert!(conn.is_alive());
    conn.new_session(dir, Vec::new()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_whose_caller_gave_up_goes_on_and_the_next_caller_joins_it() {
    let s = Setup::new(&[("FAKE_NPX_SLEEP", "1")]);
    let first = tokio::time::timeout(Duration::from_millis(200), s.pool.connect("codex")).await;
    assert!(first.is_err(), "the start was still running");
    let conn = s.pool.connect("codex").await.unwrap();
    works(&conn, s.dir.path()).await;
    assert_eq!(s.runs(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_nobody_waits_for_leaves_its_agent_in_the_pool() {
    let s = Setup::new(&[("FAKE_NPX_SLEEP", "1")]);
    let first = tokio::time::timeout(Duration::from_millis(100), s.pool.connect("codex")).await;
    assert!(first.is_err());
    // Releasing while the start runs leaves it alone.
    s.pool.release("codex").await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(s.pool.pooled().await, 1);
    let conn = s.pool.connect("codex").await.unwrap();
    works(&conn, s.dir.path()).await;
    assert_eq!(s.runs(), 1);
    // Nothing but the pool holds it now, so reaping drops it.
    drop(conn);
    assert_eq!(s.pool.reap(Duration::ZERO).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn three_callers_at_once_share_one_start() {
    let s = Setup::new(&[("FAKE_NPX_SLEEP", "1")]);
    let (a, b, c) = tokio::join!(
        s.pool.connect("codex"),
        s.pool.connect("codex"),
        s.pool.connect("codex")
    );
    let (a, b, c) = (a.unwrap(), b.unwrap(), c.unwrap());
    assert!(Arc::ptr_eq(&a, &b) && Arc::ptr_eq(&b, &c));
    works(&a, s.dir.path()).await;
    assert_eq!(s.runs(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_download_does_not_block_another_agent() {
    let s = Setup::new(&[("FAKE_NPX_SLEEP", "3")]);
    let slow = tokio::spawn({
        let pool = Arc::new(s.pool);
        let other = pool.clone();
        async move {
            let started = tokio::spawn(async move { pool.connect("codex").await });
            tokio::time::sleep(Duration::from_millis(300)).await;
            let begun = std::time::Instant::now();
            let plain = other.connect("plain").await.unwrap();
            (begun.elapsed(), plain, started)
        }
    });
    let (took, plain, started) = slow.await.unwrap();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(plain.is_alive());
    started.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_off_download_is_removed_and_the_start_runs_again() {
    let s = Setup::new(&[("FAKE_NPX_REPAIR", "1")]);
    let broken = s.install("broken", false);
    let conn = s.pool.connect("codex").await.unwrap();
    works(&conn, s.dir.path()).await;
    assert!(!broken.exists(), "the broken folder is gone");
    assert_eq!(s.runs(), 2);
    assert!(
        s.cache()
            .join("_npx/whole/node_modules/.package-lock.json")
            .is_file()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_failure_is_tried_once() {
    let s = Setup::new(&[("FAKE_NPX_FAIL", "1")]);
    let whole = s.install("whole", true);
    let err = s.pool.connect("codex").await.err().unwrap();
    assert_eq!(s.runs(), 1);
    assert!(whole.exists(), "a complete install stays");
    assert_eq!(start_sentence("Codex", &err), "Codex did not start.");
    let kind = err.downcast_ref::<margin_agent::client::StartError>();
    assert_eq!(kind.map(|e| e.kind.clone()), Some(StartErrorKind::Failed));
    assert!(err.to_string().contains("npx failed"), "{err:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_after_the_repair_is_tried_no_more_than_twice() {
    let s = Setup::new(&[("FAKE_NPX_REPAIR", "1"), ("FAKE_NPX_FAIL", "1")]);
    s.install("broken", false);
    assert!(s.pool.connect("codex").await.is_err());
    assert_eq!(s.runs(), 2);
}
