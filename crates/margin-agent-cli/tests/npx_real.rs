//! The real `npx` with an empty cache, for Codex's adapter. Ignored by default: it needs the
//! network and `codex` on `PATH`, and it downloads the package.
//!
//! ```text
//! cargo test -p margin-agent-cli --test npx_real -- --ignored --nocapture
//! ```
//!
//! The cache is a temporary folder, never `~/.npm`.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use margin_agent::bare_session::BareSession;
use margin_agent::client::AgentPool;
use margin_agent::policy::AutoPolicy;
use margin_agent::registry::Registry;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the network, npx and codex on PATH"]
async fn codex_starts_through_npx_with_an_empty_cache_and_downloads_once() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("npm-cache");
    // The adapter must go through npx even when `codex-acp` is installed on this Mac.
    let mut registry = Registry::default();
    let mut codex = registry.get("codex").unwrap().clone();
    codex.launches.retain(|l| l.command == "npx");
    codex
        .env
        .insert("npm_config_cache".into(), cache.display().to_string());
    registry.add(codex);
    let pool = Arc::new(AgentPool::new(registry, Arc::new(AutoPolicy)));
    let folder = dir.path().join("agent-start");

    // Three places want Codex at once: one download, one process.
    let (a, b, c) = tokio::join!(
        pool.connect("codex"),
        pool.connect("codex"),
        pool.connect("codex"),
    );
    let (a, b, c) = (a.unwrap(), b.unwrap(), c.unwrap());
    assert!(Arc::ptr_eq(&a, &b) && Arc::ptr_eq(&b, &c));
    assert_eq!(pool.pooled().await, 1);

    // Settings' own start. The models need Codex to be signed in, which a CI Mac is not.
    match BareSession::open(&pool, "codex", &folder).await {
        Ok(session) => {
            let models = session.models().map(|m| m.options.len());
            println!("models: {models:?}");
            assert!(models.is_some_and(|n| n > 0), "Codex offered no models");
        }
        Err(err) => {
            let text = format!("{err:#}");
            println!("session: {text}");
            assert!(text.contains("Authentication required"), "{text}");
        }
    }

    let installs: Vec<_> = std::fs::read_dir(cache.join("_npx"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            std::fs::read_to_string(p.join("package.json"))
                .is_ok_and(|t| t.contains("@agentclientprotocol/codex-acp"))
        })
        .collect();
    println!("npx folders: {installs:?}");
    assert_eq!(installs.len(), 1, "{installs:?}");
}
