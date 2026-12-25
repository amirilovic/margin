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
        platform: crate::extensions::manifest::PLATFORM,
    }
}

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
