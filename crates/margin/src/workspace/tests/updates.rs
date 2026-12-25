//! Update checks with a window: the timers, the banner, and the answers of "Check for Updates…".

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::extensions::catalog::tests_hook;
use crate::update::{Config, State, Updates, keys};

const FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/update/margin-update.json");

fn config(url: &str, running: &str) -> Config {
    Config {
        url: url.to_string(),
        first_check: crate::update::check::FIRST_CHECK,
        interval: crate::update::check::INTERVAL,
        keys: keys::trusted(),
        running: semver::Version::parse(running).unwrap(),
        platform: FIXTURE_PLATFORM,
        install: None,
    }
}

/// The platform the signed fixture has an entry for. Linux has no update entry in it (Linux has no
/// download yet), so its tests ask as a Mac would.
#[cfg(target_os = "linux")]
const FIXTURE_PLATFORM: &str = "macos-arm64";
#[cfg(not(target_os = "linux"))]
const FIXTURE_PLATFORM: &str = crate::extensions::manifest::PLATFORM;

/// Serves `bytes` (or a failure) at `url`; the count says how many requests came.
fn serve(url: &str, bytes: Option<Vec<u8>>) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    tests_hook::serve(url, move || {
        seen.fetch_add(1, Ordering::SeqCst);
        bytes
            .clone()
            .ok_or_else(|| anyhow::anyhow!("the network is down"))
    });
    count
}

fn setup(cx: &mut TestAppContext, f: &Fixture, config: Option<Config>) {
    init(cx);
    let home = f.home.clone();
    cx.update(|cx| {
        crate::settings::init(&home, cx);
        Updates::install_with(cx, config);
    });
}

fn state(cx: &mut VisualTestContext) -> State {
    cx.update(|_, cx| cx.global::<Updates>().state().clone())
}

fn banner_version(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| cx.global::<Updates>().banner().map(|m| m.version.clone()))
}

fn wait(cx: &mut VisualTestContext, by: Duration) {
    cx.executor().advance_clock(by);
    cx.run_until_parked();
}

fn prompt(cx: &mut VisualTestContext) -> (String, String) {
    cx.run_until_parked();
    cx.pending_prompt().expect("an answer")
}

#[gpui::test]
fn a_newer_version_shows_the_banner_ten_seconds_after_start_and_not_before(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    let url = "https://update-s1.test/margin-update.json";
    let count = serve(url, Some(FIXTURE.to_vec()));
    setup(cx, &f, Some(config(url, "0.1.0")));
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    wait(cx, Duration::from_secs(9));
    assert_eq!(count.load(Ordering::SeqCst), 0, "the window opened first");
    assert_eq!(banner_version(cx), None);
    wait(cx, Duration::from_secs(2));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(banner_version(cx).as_deref(), Some("9.9.9"));

    view.update_in(cx, |this, window, cx| this.show_whats_new(window, cx));
    let (message, detail) = prompt(cx);
    assert_eq!(message, "What's new in Margin 9.9.9");
    assert!(detail.contains("A test release."), "{detail}");
}

#[gpui::test]
fn later_hides_the_banner_until_the_next_start(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://update-later.test/margin-update.json";
    serve(url, Some(FIXTURE.to_vec()));
    setup(cx, &f, Some(config(url, "0.1.0")));
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    wait(cx, Duration::from_secs(11));
    assert!(banner_version(cx).is_some());
    cx.update(|_, cx| Updates::dismiss(cx));
    assert_eq!(banner_version(cx), None);
    // The daily check finds the same version and leaves the banner closed.
    wait(cx, crate::update::check::INTERVAL);
    assert_eq!(banner_version(cx), None);
}

#[gpui::test]
fn a_manifest_that_does_not_verify_offers_nothing_and_the_menu_says_why(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://update-s2.test/margin-update.json";
    let mut bad: serde_json::Value = serde_json::from_slice(FIXTURE).unwrap();
    bad["key"] = "unknown".into();
    let count = serve(url, Some(serde_json::to_vec(&bad).unwrap()));
    setup(cx, &f, Some(config(url, "0.1.0")));
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    wait(cx, Duration::from_secs(11));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(banner_version(cx), None);
    assert!(
        !cx.has_pending_prompt(),
        "a background check shows no error"
    );

    dispatch(crate::menus::CheckForUpdates, cx);
    let (message, detail) = prompt(cx);
    assert_eq!(message, "Margin couldn't check for updates.");
    assert!(detail.contains("unknown key"), "{detail}");
}

#[gpui::test]
fn without_a_network_the_start_is_not_delayed_and_the_menu_says_the_check_failed(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    let url = "https://update-s3.test/margin-update.json";
    let count = serve(url, None);
    setup(cx, &f, Some(config(url, "0.1.0")));
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    assert!(view.read_with(cx, |this, _| this.tab_count() == 0));
    wait(cx, Duration::from_secs(11));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(!cx.has_pending_prompt());
    assert!(matches!(state(cx), State::Failed(_)));
    dispatch(crate::menus::CheckForUpdates, cx);
    let (message, detail) = prompt(cx);
    assert_eq!(message, "Margin couldn't check for updates.");
    assert!(detail.contains("network is down"), "{detail}");
}

#[gpui::test]
fn with_automatic_updates_off_no_request_is_made_until_the_menu_asks(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://update-s4.test/margin-update.json";
    let count = serve(url, Some(FIXTURE.to_vec()));
    setup(cx, &f, Some(config(url, "0.1.0")));
    cx.update(|cx| crate::settings::update(cx, |s| s.update_automatically = false));
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    wait(cx, Duration::from_secs(11));
    wait(cx, crate::update::check::INTERVAL);
    wait(cx, crate::update::check::INTERVAL);
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert_eq!(banner_version(cx), None);

    dispatch(crate::menus::CheckForUpdates, cx);
    let (message, _) = prompt(cx);
    assert_eq!(message, "Margin 9.9.9 is available.");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(banner_version(cx).as_deref(), Some("9.9.9"));
}

#[gpui::test]
fn the_daily_check_runs_again_while_the_setting_is_on(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://update-daily.test/margin-update.json";
    let count = serve(url, Some(FIXTURE.to_vec()));
    setup(cx, &f, Some(config(url, "0.1.0")));
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    wait(cx, Duration::from_secs(11));
    wait(cx, crate::update::check::INTERVAL);
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn a_version_that_is_not_newer_or_has_no_entry_for_this_platform_says_so(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://update-s5.test/margin-update.json";
    serve(url, Some(FIXTURE.to_vec()));
    setup(cx, &f, Some(config(url, "9.9.9")));
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    dispatch(crate::menus::CheckForUpdates, cx);
    let (message, _) = prompt(cx);
    assert_eq!(message, "Margin 9.9.9 is the newest version.");
    assert_eq!(banner_version(cx), None);
}

#[gpui::test]
fn a_manifest_without_this_platform_is_not_offered(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://update-platform.test/margin-update.json";
    serve(url, Some(FIXTURE.to_vec()));
    let mut other = config(url, "0.1.0");
    other.platform = "linux-x64";
    setup(cx, &f, Some(other));
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    dispatch(crate::menus::CheckForUpdates, cx);
    let (message, _) = prompt(cx);
    assert_eq!(message, "Margin 0.1.0 is the newest version.");
    assert_eq!(banner_version(cx), None);
}

#[gpui::test]
fn a_build_without_updates_says_so_and_asks_for_nothing(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup(cx, &f, None);
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    wait(cx, Duration::from_secs(11));
    assert_eq!(state(cx), State::Off);
    dispatch(crate::menus::CheckForUpdates, cx);
    let (message, _) = prompt(cx);
    assert_eq!(message, "Updates are off for this build.");
}

#[gpui::test]
fn the_updates_section_toggles_the_setting_and_checks(cx: &mut TestAppContext) {
    use crate::settings_view::Section;
    let f = Fixture::new();
    let url = "https://update-section.test/margin-update.json";
    let count = serve(url, Some(FIXTURE.to_vec()));
    setup(cx, &f, Some(config(url, "0.1.0")));
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    view.update_in(cx, |this, window, cx| {
        this.open_settings(Section::Updates, window, cx)
    });
    cx.run_until_parked();
    let dialog = view
        .read_with(cx, |this, _| this.settings_dialog())
        .unwrap();
    assert_eq!(dialog.read_with(cx, |d, _| d.section()), Section::Updates);
    assert!(cx.update(|_, cx| crate::settings::get(cx).update_automatically));
    dialog.update(cx, |d, cx| d.check_for_updates(cx));
    cx.run_until_parked();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(banner_version(cx).as_deref(), Some("9.9.9"));
}

// Installing: the download, the banner and the two ways out.

mod install {
    use super::*;
    use crate::update::apply::Plan;
    use crate::update::download::tests::FakeTools;
    use crate::update::{BannerKind, Install};
    use sha2::{Digest as _, Sha256};

    struct Release {
        tools: Arc<FakeTools>,
        url: String,
        install: Install,
        _dir: tempfile::TempDir,
    }

    /// A manifest for 9.9.9 signed with the test key, pointing at a zip on disk. `change` edits
    /// the asset before signing.
    fn release(
        f: &Fixture,
        name: &str,
        app_version: &str,
        change: impl FnOnce(&mut serde_json::Value),
    ) -> Release {
        use ed25519_dalek::Signer as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let apps = root.join("apps");
        std::fs::create_dir_all(apps.join(crate::update::apply::APP_DIR)).unwrap();
        let zip = root.join("Margin.zip");
        std::fs::write(&zip, b"pretend zip bytes").unwrap();
        let mut asset = serde_json::json!({
            "url": crate::extensions::catalog::file_url(&zip),
            "size": 17,
            "sha256": Sha256::digest(b"pretend zip bytes").iter().map(|b| format!("{b:02x}")).collect::<String>(),
        });
        change(&mut asset);
        let inner = serde_json::json!({
            "version": "9.9.9",
            "notes": "A test release.",
            "release_url": "https://github.com/amirilovic/margin/releases/tag/v9.9.9",
            "platforms": { FIXTURE_PLATFORM: asset },
        })
        .to_string();
        let pem = include_str!("../../../tests/fixtures/update/test-key.pem");
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).unwrap();
        let seed: [u8; 32] = der[der.len() - 32..].try_into().unwrap();
        let signature = ed25519_dalek::SigningKey::from_bytes(&seed).sign(inner.as_bytes());
        let outer = serde_json::json!({
            "format": 1,
            "key": "test",
            "signature": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, signature.to_bytes()),
            "manifest": inner,
        });
        let url = format!("https://update-install-{name}.test/margin-update.json");
        serve(&url, Some(serde_json::to_vec(&outer).unwrap()));
        let tools = FakeTools::new(app_version);
        let install = Install {
            tools: tools.clone(),
            support_dir: f.home.clone(),
            bundle: apps.join(crate::update::apply::APP_DIR),
        };
        Release {
            tools,
            url,
            install,
            _dir: dir,
        }
    }

    fn start<'a>(
        cx: &'a mut TestAppContext,
        f: &Fixture,
        r: &Release,
        files: Vec<std::path::PathBuf>,
    ) -> (Entity<MarginWindow>, &'a mut VisualTestContext) {
        let mut c = config(&r.url, "0.1.0");
        c.install = Some(r.install.clone());
        setup(cx, f, Some(c));
        let (view, cx, _tx) = open(cx, &f.home, files);
        wait(cx, Duration::from_secs(11));
        (view, cx)
    }

    fn helpers(r: &Release) -> Vec<Plan> {
        r.tools.helpers.lock().unwrap().clone()
    }

    fn kind(cx: &mut VisualTestContext) -> Option<BannerKind> {
        cx.update(|_, cx| cx.global::<Updates>().banner_kind().map(|(k, _)| k))
    }

    #[gpui::test]
    fn a_newer_version_is_downloaded_in_the_background_and_the_banner_says_it_is_ready(
        cx: &mut TestAppContext,
    ) {
        let f = Fixture::new();
        let r = release(&f, "s1", "9.9.9", |_| {});
        let (_view, cx) = start(cx, &f, &r, vec![]);
        assert_eq!(kind(cx), Some(BannerKind::Ready));
        assert!(matches!(state(cx), State::Ready { .. }));
        assert!(helpers(&r).is_empty(), "nothing restarts without a click");
        // The daily check finds the same version and keeps the download.
        wait(cx, crate::update::check::INTERVAL);
        assert!(matches!(state(cx), State::Ready { .. }));
    }

    #[gpui::test]
    fn a_download_that_does_not_match_the_manifest_offers_no_restart(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let r = release(&f, "s4", "9.9.9", |a| a["sha256"] = "0".repeat(64).into());
        let (_view, cx) = start(cx, &f, &r, vec![]);
        assert!(matches!(state(cx), State::Failed(_)), "{:?}", state(cx));
        assert_eq!(kind(cx), None);
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_folder_the_user_cannot_write_downloads_nothing_and_points_to_the_release_page(
        cx: &mut TestAppContext,
    ) {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let r = release(&f, "s7", "9.9.9", |_| {});
        let parent = r.install.parent().to_path_buf();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (_view, cx) = start(cx, &f, &r, vec![]);
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(kind(cx), Some(BannerKind::CantInstall));
            assert!(!f.home.join("updates").exists());
        }
    }

    #[gpui::test]
    fn cancel_in_the_save_prompt_keeps_the_edits_the_app_and_the_ready_update(
        cx: &mut TestAppContext,
    ) {
        init_with_text_editors(cx);
        let f = Fixture::new();
        let notes = f.file("notes.md", b"saved\n");
        let r = release(&f, "s3", "9.9.9", |_| {});
        let (view, cx) = start(cx, &f, &r, vec![notes.clone()]);
        type_text(&view, "typed ", cx);
        view.update_in(cx, |this, window, cx| this.restart_to_update(window, cx));
        let (message, _) = prompt(cx);
        assert_eq!(message, "You have unsaved changes in 1 file.");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(helpers(&r).is_empty());
        assert!(matches!(state(cx), State::Ready { .. }));
        assert_eq!(view.read_with(cx, |this, _| this.tab_count()), 1);
        assert!(!view.read_with(cx, |this, _| this.quit_confirmed));
        assert_eq!(std::fs::read_to_string(&notes).unwrap(), "saved\n");

        // Save all saves, then hands over to the helper with the restart flag.
        view.update_in(cx, |this, window, cx| this.restart_to_update(window, cx));
        cx.run_until_parked();
        cx.simulate_prompt_answer("Save all");
        cx.run_until_parked();
        assert!(std::fs::read_to_string(&notes).unwrap().contains("typed"));
        let plans = helpers(&r);
        assert_eq!(plans.len(), 1);
        assert!(plans[0].restart);
        assert_eq!(plans[0].version, "9.9.9");
        assert_eq!(plans[0].from, "0.1.0");
        assert!(view.read_with(cx, |this, _| this.quit_confirmed));
    }

    #[gpui::test]
    fn a_normal_quit_with_a_ready_update_installs_it_without_restarting(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let r = release(&f, "s6", "9.9.9", |_| {});
        let (view, cx) = start(cx, &f, &r, vec![]);
        view.update_in(cx, |this, window, cx| this.quit(window, cx));
        cx.run_until_parked();
        let plans = helpers(&r);
        assert_eq!(plans.len(), 1);
        assert!(!plans[0].restart);
    }

    #[gpui::test]
    fn a_quit_without_a_ready_update_starts_no_helper(cx: &mut TestAppContext) {
        let f = Fixture::new();
        let r = release(&f, "none", "9.9.9", |a| a["size"] = 1.into());
        let (view, cx) = start(cx, &f, &r, vec![]);
        view.update_in(cx, |this, window, cx| this.quit(window, cx));
        cx.run_until_parked();
        assert!(helpers(&r).is_empty());
    }
}
