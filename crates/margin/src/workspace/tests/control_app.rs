//! `margin agents`, `models`, `extensions` and `settings` through the control connection's request
//! channel: the same results as Settings in the window.

#![allow(clippy::panic)]

use std::time::{Duration, Instant};

use margin_agent::events::{ModelOption, ModelSelector};
use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::settings_extensions::{catalog_of, packed};
use super::*;
use crate::agents::AgentHub;
use crate::chat::control::run_waiter;
use crate::control::ControlRequest;
use crate::extensions::catalog::{self, Catalog};
use crate::settings::{Settings, ThemeChoice};

/// Sends one request and returns the final answer: the window's own, or the connection thread's
/// when the window handed over a job. A request the server would refuse never reaches the window.
fn call(tx: &UnboundedSender<ControlRequest>, cx: &mut VisualTestContext, request: Value) -> Reply {
    let (answer, waiter) = match send(tx, request) {
        Ok(pair) => pair,
        Err(reply) => return reply,
    };
    cx.run_until_parked();
    finish(cx, answer, waiter)
}

/// Queues one request without running the window.
fn send(
    tx: &UnboundedSender<ControlRequest>,
    request: Value,
) -> Result<
    (
        std::sync::mpsc::Receiver<Reply>,
        std::sync::mpsc::Receiver<crate::chat::control::Waiter>,
    ),
    Reply,
> {
    let prepared = match prepare(&request.to_string()) {
        Ok(prepared) => prepared,
        Err(err) => return Err(Reply::Err(err)),
    };
    let (reply, answer) = std::sync::mpsc::channel();
    let (wait, waiter) = std::sync::mpsc::channel();
    tx.unbounded_send(ControlRequest {
        prepared,
        peer: Peer { uid: 0, pid: None },
        reply,
        wait,
    })
    .unwrap();
    Ok((answer, waiter))
}

/// The final answer: the window's own, or the connection thread's when the window handed over a
/// job.
fn finish(
    cx: &mut VisualTestContext,
    answer: std::sync::mpsc::Receiver<Reply>,
    waiter: std::sync::mpsc::Receiver<crate::chat::control::Waiter>,
) -> Reply {
    let answered = answer.recv_timeout(Duration::from_secs(5)).unwrap();
    let (Reply::Ok(_), Ok(waiter)) = (&answered, waiter.try_recv()) else {
        return answered;
    };
    let job = std::thread::spawn(move || run_waiter(waiter, &mut |_| true));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !job.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the install did not end within 30 s"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    job.join().unwrap()
}

fn command(name: &str, input: Value, dry_run: bool) -> Value {
    json!({"v": 1, "command": name, "input": input, "dry_run": dry_run})
}

fn ok(reply: Reply) -> Value {
    match reply {
        Reply::Ok(value) => value,
        Reply::Err(err) => panic!("{err}"),
    }
}

fn error(reply: Reply) -> margin_control::ControlError {
    match reply {
        Reply::Err(err) => err,
        Reply::Ok(value) => panic!("expected an error, got {value}"),
    }
}

fn attach(
    view: &Entity<MarginWindow>,
    cx: &mut VisualTestContext,
) -> UnboundedSender<ControlRequest> {
    let (tx, rx) = unbounded();
    cx.update(|window, cx| view.update(cx, |this, cx| this.attach_control(rx, window, cx)));
    tx
}

/// A support folder with two installed agents (this test binary stands in for the fake agent: it
/// is never started) and one whose program is missing.
fn setup_agents(cx: &mut TestAppContext, f: &Fixture) {
    init(cx);
    let exe = std::env::current_exe().unwrap();
    let agents = json!([
        {"id": "fake", "name": "Fake agent", "command": exe},
        {"id": "fake2", "name": "Second fake", "command": exe},
        {"id": "gone", "name": "Gone agent", "command": "/nonexistent/margin-gone-agent"},
    ]);
    std::fs::write(
        f.home.join("agents.json"),
        serde_json::to_vec(&agents).unwrap(),
    )
    .unwrap();
    Settings {
        default_agent: Some("fake".into()),
        ..Settings::default()
    }
    .save(&f.home)
    .unwrap();
    let home = f.home.clone();
    let none = f.dir.path().join("none");
    cx.update(|cx| {
        crate::settings::init(&home, cx);
        let shim = margin_agent::mcp::ShimCommand::new(none, Vec::new());
        AgentHub::new(&home, shim).unwrap().install(cx);
    });
}

fn offered(id: &str, current: &str, models: &[(&str, &str)]) -> (String, ModelSelector) {
    (
        id.to_string(),
        ModelSelector {
            config_id: "model".into(),
            current: current.into(),
            options: models
                .iter()
                .map(|(id, name)| ModelOption {
                    id: (*id).into(),
                    name: (*name).into(),
                    description: None,
                })
                .collect(),
        },
    )
}

fn window<'a>(
    cx: &'a mut TestAppContext,
    f: &Fixture,
) -> (
    UnboundedSender<ControlRequest>,
    &'a mut VisualTestContext,
    Entity<MarginWindow>,
) {
    let (view, cx, _paths) = open(cx, &f.home, Vec::new());
    let tx = attach(&view, cx);
    (tx, cx, view)
}

#[gpui::test]
fn agents_lists_each_agent_as_settings_does(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup_agents(cx, &f);
    cx.update(|cx| cx.global_mut::<AgentHub>().remember_images("fake", true));
    let (tx, cx, _view) = window(cx, &f);
    let result = ok(call(&tx, cx, command("agents", json!({}), false)));
    let agents = result["agents"].as_array().unwrap();
    let of = |id: &str| agents.iter().find(|a| a["id"] == id).unwrap().clone();
    assert_eq!(
        of("fake"),
        json!({"id": "fake", "name": "Fake agent", "installed": true, "hidden": false,
               "default": true, "takes_images": true})
    );
    // An agent that never had a session says nothing about images.
    assert_eq!(
        of("fake2"),
        json!({"id": "fake2", "name": "Second fake", "installed": true, "hidden": false,
               "default": false})
    );
    assert_eq!(
        of("gone"),
        json!({"id": "gone", "name": "Gone agent", "installed": false, "hidden": false,
               "default": false})
    );
    assert_eq!(agents.iter().filter(|a| a["default"] == true).count(), 1);
}

#[gpui::test]
fn models_lists_what_the_agent_offered_and_never_starts_it(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup_agents(cx, &f);
    let (id, selector) = offered("fake", "fast", &[("fast", "Fast"), ("deep", "Deep")]);
    cx.update(|cx| {
        cx.global_mut::<AgentHub>()
            .remember_models(&id, Some(selector));
    });
    let (tx, cx, _view) = window(cx, &f);
    let result = ok(call(
        &tx,
        cx,
        command("models", json!({"agent": "fake"}), false),
    ));
    assert_eq!(
        result,
        json!({"agent": "fake", "known": true, "current": "fast",
               "models": [{"id": "fast", "name": "Fast"}, {"id": "deep", "name": "Deep"}]})
    );
    // Without `agent` it is the agent new files start with.
    let result = ok(call(&tx, cx, command("models", json!({}), false)));
    assert_eq!(result["agent"], "fake");
    assert_eq!(result["known"], true);

    // An agent with no session yet: not known, and nothing started.
    let result = ok(call(
        &tx,
        cx,
        command("models", json!({"agent": "fake2"}), false),
    ));
    assert_eq!(
        result,
        json!({"agent": "fake2", "known": false, "models": []})
    );
    let result = ok(call(
        &tx,
        cx,
        command("models", json!({"agent": "gone"}), false),
    ));
    assert_eq!(result["known"], false);

    let err = error(call(
        &tx,
        cx,
        command("models", json!({"agent": "nobody"}), false),
    ));
    assert_eq!(err.code.as_str(), "unknown_agent");
}

#[gpui::test]
fn models_answers_from_the_saved_list_after_a_restart(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup_agents(cx, &f);
    let (id, selector) = offered("fake", "fast", &[("fast", "Fast"), ("deep", "Deep")]);
    cx.update(|cx| {
        cx.global_mut::<AgentHub>()
            .remember_models(&id, Some(selector));
    });
    // Margin restarts: a new hub on the same data folder. The agent program is this test
    // binary, which cannot run as an agent, so an answer proves nothing started.
    let home = f.home.clone();
    let none = f.dir.path().join("none");
    cx.update(|cx| {
        let shim = margin_agent::mcp::ShimCommand::new(none, Vec::new());
        AgentHub::new(&home, shim).unwrap().install(cx);
    });
    let (tx, cx, _view) = window(cx, &f);
    let result = ok(call(
        &tx,
        cx,
        command("models", json!({"agent": "fake"}), false),
    ));
    assert_eq!(
        result,
        json!({"agent": "fake", "known": true, "current": "fast",
               "models": [{"id": "fast", "name": "Fast"}, {"id": "deep", "name": "Deep"}]})
    );
    let result = ok(call(
        &tx,
        cx,
        command("models", json!({"agent": "fake2"}), false),
    ));
    assert_eq!(result["known"], false);
}

/// A catalog of two extensions, both packed under the fixture's folder.
fn two_extensions(f: &Fixture) -> Catalog {
    catalog_of(vec![
        packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]),
        packed(f.dir.path(), "wordcraft", "0.21.0", &["*.docx"]),
    ])
}

/// Every file under `dir` with its size, to compare a folder before and after.
fn snapshot(dir: &Path) -> Vec<(String, u64)> {
    fn walk(dir: &Path, out: &mut Vec<(String, u64)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let size = entry.metadata().map_or(0, |m| m.len());
            out.push((path.to_string_lossy().into_owned(), size));
            if path.is_dir() {
                walk(&path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

fn extension_setup(cx: &mut TestAppContext, f: &Fixture, installed: &[&str]) -> std::path::PathBuf {
    init(cx);
    let home = f.home.clone();
    cx.update(|cx| crate::settings::init(&home, cx));
    let installs = f.home.join("extensions");
    let catalog = two_extensions(f);
    for id in installed {
        let entry = catalog.get(id).unwrap().clone();
        catalog::install(&catalog, &entry, &installs).unwrap();
    }
    cx.update(|cx| ExtensionHost::init_installed_for_tests(catalog, installs.clone(), cx));
    installs
}

#[gpui::test]
fn extensions_lists_the_catalog_and_the_installed(cx: &mut TestAppContext) {
    let f = Fixture::new();
    extension_setup(cx, &f, &["gridcraft"]);
    let (tx, cx, _view) = window(cx, &f);
    let result = ok(call(&tx, cx, command("extensions", json!({}), false)));
    assert_eq!(result["catalog_loaded"], true);
    let list = result["extensions"].as_array().unwrap();
    let of = |id: &str| list.iter().find(|e| e["id"] == id).unwrap().clone();
    let grid = of("gridcraft");
    assert_eq!(grid["installed"], true);
    assert_eq!(grid["installed_version"], "0.21.0");
    assert_eq!(grid["latest_version"], "0.21.0");
    assert_eq!(grid["update_available"], false);
    assert_eq!(grid["file_types"], json!(["xlsx"]));
    let word = of("wordcraft");
    assert_eq!(word["installed"], false);
    assert!(word.get("installed_version").is_none());
    assert_eq!(word["latest_version"], "0.21.0");
    assert_eq!(word["file_types"], json!(["docx"]));
    assert!(word["name"].is_string());
    // Listed as Settings lists them, by name.
    let rows = cx.update(|_, cx| crate::settings_view::extension_rows(cx));
    let ids: Vec<&str> = list.iter().map(|e| e["id"].as_str().unwrap()).collect();
    let row_ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, row_ids);
}

#[gpui::test]
fn install_and_remove_do_what_the_buttons_do(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let installs = extension_setup(cx, &f, &[]);
    let (tx, cx, _view) = window(cx, &f);
    let input = json!({"action": "install", "id": "wordcraft"});
    let result = ok(call(&tx, cx, command("extensions", input, false)));
    assert_eq!(result["action"], "install");
    assert_eq!(result["changed"], true);
    assert_eq!(result["extension"]["installed_version"], "0.21.0");
    assert!(
        installs
            .join("wordcraft/0.21.0/margin-extension.json")
            .is_file()
    );
    assert!(cx.update(|_, cx| ExtensionHost::has_extension("wordcraft", cx)));

    // Installing what is current changes nothing.
    let input = json!({"action": "install", "id": "wordcraft"});
    let again = ok(call(&tx, cx, command("extensions", input, false)));
    assert_eq!(again["changed"], false);

    // Remove asks no question.
    let input = json!({"action": "remove", "id": "wordcraft"});
    let result = ok(call(&tx, cx, command("extensions", input, false)));
    assert_eq!(result["changed"], true);
    assert!(!installs.join("wordcraft").exists());
    assert!(!cx.update(|_, cx| ExtensionHost::has_extension("wordcraft", cx)));

    // Not installed any more, and unknown ids.
    let input = json!({"action": "remove", "id": "wordcraft"});
    let err = error(call(&tx, cx, command("extensions", input, false)));
    assert_eq!(err.code.as_str(), "unknown_extension");
    let input = json!({"action": "install", "id": "nothing"});
    let err = error(call(&tx, cx, command("extensions", input, false)));
    assert_eq!(err.code.as_str(), "unknown_extension");
}

#[gpui::test]
fn an_install_checks_the_checksum(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx);
    let home = f.home.clone();
    cx.update(|cx| crate::settings::init(&home, cx));
    let installs = f.home.join("extensions");
    let mut bad = packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]);
    for archive in bad.extensions[0].platforms.values_mut() {
        archive.sha256 = "0".repeat(64);
    }
    cx.update(|cx| ExtensionHost::init_installed_for_tests(bad, installs.clone(), cx));
    let (tx, cx, _view) = window(cx, &f);
    let input = json!({"action": "install", "id": "gridcraft"});
    let err = error(call(&tx, cx, command("extensions", input, false)));
    assert_eq!(err.code.as_str(), "install_failed");
    assert!(err.message.contains("checksum"), "{}", err.message);
    assert!(!installs.join("gridcraft").exists());
    assert!(cx.update(|_, cx| ExtensionHost::installed(cx)).is_empty());
}

#[gpui::test]
fn remove_refuses_a_tab_with_unsaved_changes(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let installs = extension_setup(cx, &f, &["gridcraft"]);
    let sheet = f.file("budget.xlsx", b"PK\x03\x04\0\0");
    let (view, cx, _paths) = open(cx, &f.home, vec![sheet]);
    let tx = attach(&view, cx);
    let ext_view = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    ext_view.update(cx, |v, cx| v.set_dirty_for_tests(true, cx));
    let input = json!({"action": "remove", "id": "gridcraft"});
    let err = error(call(&tx, cx, command("extensions", input.clone(), false)));
    assert_eq!(err.code.as_str(), "unsaved_changes");
    assert!(installs.join("gridcraft").exists());
    ext_view.update(cx, |v, cx| v.set_dirty_for_tests(false, cx));
    ok(call(&tx, cx, command("extensions", input, false)));
    assert!(!installs.join("gridcraft").exists());
}

#[gpui::test]
fn a_dry_run_leaves_the_folder_the_file_and_the_window_as_they_were(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let installs = extension_setup(cx, &f, &["gridcraft"]);
    std::fs::write(f.home.join("settings.json"), br#"{"theme":"light"}"#).unwrap();
    cx.update(crate::settings::reload);
    let (tx, cx, view) = window(cx, &f);
    let tabs = view.read_with(cx, |this, _| this.tabs.len());
    let folder = snapshot(&installs);
    let file = std::fs::read(f.home.join("settings.json")).unwrap();
    let dark = cx.update(|_, cx| crate::theme::tokens(cx).is_dark());

    let install = ok(call(
        &tx,
        cx,
        command(
            "extensions",
            json!({"action": "install", "id": "wordcraft"}),
            true,
        ),
    ));
    assert_eq!(install["dry_run"], true);
    assert_eq!(install["changed"], false);
    assert!(
        install["message"]
            .as_str()
            .unwrap()
            .starts_with("Would install")
    );
    let remove = ok(call(
        &tx,
        cx,
        command(
            "extensions",
            json!({"action": "remove", "id": "gridcraft"}),
            true,
        ),
    ));
    assert_eq!(remove["changed"], false);
    let set = ok(call(
        &tx,
        cx,
        command(
            "settings",
            json!({"action": "set", "key": "theme", "value": "dark"}),
            true,
        ),
    ));
    assert_eq!(set["dry_run"], true);
    assert_eq!(set["value"], "dark");
    assert_eq!(set["previous"], "light");
    assert_eq!(set["changed"], false);

    assert_eq!(snapshot(&installs), folder);
    assert_eq!(std::fs::read(f.home.join("settings.json")).unwrap(), file);
    assert_eq!(
        cx.update(|_, cx| crate::settings::get(cx).theme),
        ThemeChoice::Light
    );
    assert_eq!(cx.update(|_, cx| crate::theme::tokens(cx).is_dark()), dark);
    assert!(cx.update(|_, cx| ExtensionHost::has_extension("gridcraft", cx)));
    assert!(!cx.update(|_, cx| ExtensionHost::has_extension("wordcraft", cx)));
    assert_eq!(view.read_with(cx, |this, _| this.tabs.len()), tabs);
    // A dry run of an install that would be refused gives the same error as the real one.
    let err = error(call(
        &tx,
        cx,
        command(
            "extensions",
            json!({"action": "install", "id": "nothing"}),
            true,
        ),
    ));
    assert_eq!(err.code.as_str(), "unknown_extension");
}

fn get_all(tx: &UnboundedSender<ControlRequest>, cx: &mut VisualTestContext) -> Value {
    ok(call(
        tx,
        cx,
        command("settings", json!({"action": "get"}), false),
    ))["settings"]
        .clone()
}

fn set(
    tx: &UnboundedSender<ControlRequest>,
    cx: &mut VisualTestContext,
    key: &str,
    value: Value,
) -> Reply {
    call(
        tx,
        cx,
        command(
            "settings",
            json!({"action": "set", "key": key, "value": value}),
            false,
        ),
    )
}

#[gpui::test]
fn settings_get_returns_what_the_dialog_shows(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup_agents(cx, &f);
    let (tx, cx, _view) = window(cx, &f);
    let all = get_all(&tx, cx);
    assert_eq!(all["theme"], "system");
    assert_eq!(all["chat_side"], "left");
    assert_eq!(all["text_size"], 14);
    assert_eq!(all["accent"], "system");
    assert_eq!(all["default_agent"], "fake");
    assert_eq!(all["default_model"], Value::Null);
    let one = ok(call(
        &tx,
        cx,
        command(
            "settings",
            json!({"action": "get", "key": "text_size"}),
            false,
        ),
    ));
    assert_eq!(one["settings"], json!({"text_size": 14}));
    let err = error(call(
        &tx,
        cx,
        command("settings", json!({"action": "get", "key": "volume"}), false),
    ));
    assert_eq!(err.code.as_str(), "unknown_field");
}

#[gpui::test]
fn settings_set_repaints_the_window_and_saves_the_file(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup_agents(cx, &f);
    let (tx, cx, _view) = window(cx, &f);
    cx.update(|_, cx| crate::theme::apply(crate::theme::Appearance::Light, cx));
    let result = ok(set(&tx, cx, "theme", json!("dark")));
    assert_eq!(result["previous"], "system");
    assert_eq!(result["value"], "dark");
    assert_eq!(result["changed"], true);
    assert!(cx.update(|_, cx| crate::theme::tokens(cx).is_dark()));
    let saved = std::fs::read_to_string(f.home.join("settings.json")).unwrap();
    assert!(saved.contains(r#""theme": "dark""#), "{saved}");

    ok(set(&tx, cx, "chat_side", json!("right")));
    ok(set(&tx, cx, "text_size", json!(16)));
    ok(set(&tx, cx, "accent", json!("green")));
    let s = cx.update(|_, cx| crate::settings::get(cx));
    assert_eq!(s.chat_side, crate::settings::ChatSide::Right);
    assert_eq!(s.text_size, 16.);
    assert_eq!(s.accent, crate::settings::AccentChoice::Green);
    let all = get_all(&tx, cx);
    assert_eq!(all["chat_side"], "right");
    assert_eq!(all["text_size"], 16);
    assert_eq!(all["accent"], "green");

    // The same value again says so and changes nothing.
    let again = ok(set(&tx, cx, "theme", json!("dark")));
    assert_eq!(again["changed"], false);
}

#[gpui::test]
fn settings_set_refuses_what_the_dialog_could_not_choose(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup_agents(cx, &f);
    let (tx, cx, _view) = window(cx, &f);
    for (key, value, code) in [
        ("volume", json!(3), "unknown_field"),
        ("theme", json!("blue"), "bad_input"),
        ("chat_side", json!("up"), "bad_input"),
        ("text_size", json!(40), "bad_input"),
        ("text_size", json!("big"), "bad_input"),
        ("accent", json!("teal"), "bad_input"),
        ("default_agent", json!("nobody"), "unknown_agent"),
        ("default_agent", json!("gone"), "unknown_agent"),
        ("default_model", json!("deep"), "bad_input"),
        ("opens_with.zzz", json!("preview"), "bad_input"),
    ] {
        let err = error(set(&tx, cx, key, value.clone()));
        assert_eq!(err.code.as_str(), code, "{key} {value}");
    }
    // Nothing changed.
    assert_eq!(
        cx.update(|_, cx| crate::settings::get(cx)),
        Settings {
            default_agent: Some("fake".into()),
            ..Settings::default()
        }
    );
}

#[gpui::test]
fn the_default_agent_and_model_follow_the_dialogs_rules(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup_agents(cx, &f);
    let (id, selector) = offered("fake", "fast", &[("fast", "Fast"), ("deep", "Deep")]);
    cx.update(|cx| {
        cx.global_mut::<AgentHub>()
            .remember_models(&id, Some(selector));
    });
    let (tx, cx, _view) = window(cx, &f);
    ok(set(&tx, cx, "default_model", json!("deep")));
    assert_eq!(get_all(&tx, cx)["default_model"], "deep");
    let models = ok(call(&tx, cx, command("models", json!({}), false)));
    assert_eq!(models["default_model"], "deep");
    let err = error(set(&tx, cx, "default_model", json!("slow")));
    assert_eq!(err.code.as_str(), "unknown_model");
    // Empty is the agent's own.
    ok(set(&tx, cx, "default_model", json!("")));
    assert_eq!(get_all(&tx, cx)["default_model"], Value::Null);

    ok(set(&tx, cx, "default_model", json!("fast")));
    // Another agent starts with its own model, as in the dialog.
    ok(set(&tx, cx, "default_agent", json!("fake2")));
    let all = get_all(&tx, cx);
    assert_eq!(all["default_agent"], "fake2");
    assert_eq!(all["default_model"], Value::Null);
    let agents = ok(call(&tx, cx, command("agents", json!({}), false)));
    let default: Vec<&str> = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["default"] == true)
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(default, ["fake2"]);
}

#[gpui::test]
fn opens_with_chooses_an_editor_from_the_rows(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx);
    let home = f.home.clone();
    cx.update(|cx| crate::settings::init(&home, cx));
    let installs = f.home.join("extensions");
    let catalog = catalog_of(vec![
        packed(f.dir.path(), "wordcraft", "0.21.0", &["*.docx", "*.rtf"]),
        packed(f.dir.path(), "rtfpad", "1.0.0", &["*.rtf"]),
    ]);
    for id in ["wordcraft", "rtfpad"] {
        let entry = catalog.get(id).unwrap().clone();
        catalog::install(&catalog, &entry, &installs).unwrap();
    }
    cx.update(|cx| ExtensionHost::init_installed_for_tests(catalog, installs, cx));
    let (tx, cx, _view) = window(cx, &f);
    let before = get_all(&tx, cx);
    let current = before["opens_with.rtf"].as_str().unwrap().to_string();
    let other = if current == "wordcraft.sheet" {
        "rtfpad.sheet"
    } else {
        "wordcraft.sheet"
    };
    let result = ok(set(&tx, cx, "opens_with.rtf", json!(other)));
    assert_eq!(result["previous"], current.as_str());
    assert_eq!(get_all(&tx, cx)["opens_with.rtf"], other);
    let saved = std::fs::read_to_string(f.home.join("settings.json")).unwrap();
    assert!(
        saved.contains("opens_with") && saved.contains(other),
        "{saved}"
    );
    // An editor that cannot open the type is refused.
    let err = error(set(&tx, cx, "opens_with.rtf", json!("nothing.sheet")));
    assert_eq!(err.code.as_str(), "bad_input");
    // A type with one editor has no choice.
    let err = error(set(&tx, cx, "opens_with.docx", json!(other)));
    assert_eq!(err.code.as_str(), "bad_input");
}

// The catalog is read again before `extensions` lists or installs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::extensions::catalog::tests_hook;

/// The JSON of a catalog index listing the extensions of `parts`, as a server would send it.
fn index_bytes(parts: Vec<Catalog>) -> Vec<u8> {
    let catalog = catalog_of(parts);
    let extensions: Vec<Value> = catalog
        .extensions
        .iter()
        .map(|e| {
            let platforms: serde_json::Map<String, Value> = e
                .platforms
                .iter()
                .map(|(key, a)| {
                    (
                        key.clone(),
                        json!({"url": a.url, "sha256": a.sha256, "size": a.size}),
                    )
                })
                .collect();
            json!({
                "id": e.id, "name": e.name, "version": e.version, "selector": e.selector,
                "create": [{"label": "Document", "extension": "docx"}],
                "platforms": platforms,
            })
        })
        .collect();
    serde_json::to_vec(&json!({"extensions": extensions})).unwrap()
}

/// Both extensions at 0.21.0, with wordcraft at `word`.
fn live_index(f: &Fixture, word: &str) -> Vec<u8> {
    index_bytes(vec![
        packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]),
        packed(f.dir.path(), "wordcraft", word, &["*.docx"]),
    ])
}

fn extension<'a>(result: &'a Value, id: &str) -> &'a Value {
    result["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == id)
        .unwrap()
}

fn list(tx: &UnboundedSender<ControlRequest>, cx: &mut VisualTestContext) -> Value {
    ok(call(tx, cx, command("extensions", json!({}), false)))
}

/// Wordcraft 0.21.0 installed, and the catalog read from the file at `index`.
fn refresh_setup(cx: &mut TestAppContext, f: &Fixture, index: &Path) {
    extension_setup(cx, f, &["wordcraft"]);
    let url = catalog::file_url(index);
    cx.update(|cx| ExtensionHost::set_catalog_urls_for_tests(vec![url], cx));
}

#[gpui::test]
fn extensions_lists_what_the_catalog_has_now(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let index = f.dir.path().join("live/index.json");
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(&index, live_index(&f, "0.21.0")).unwrap();
    refresh_setup(cx, &f, &index);
    let (tx, cx, _view) = window(cx, &f);
    let result = list(&tx, cx);
    assert_eq!(extension(&result, "wordcraft")["update_available"], false);
    // 0.22.0 is published while Margin runs.
    std::fs::write(&index, live_index(&f, "0.22.0")).unwrap();
    let result = list(&tx, cx);
    let word = extension(&result, "wordcraft");
    assert_eq!(word["installed_version"], "0.21.0");
    assert_eq!(word["latest_version"], "0.22.0");
    assert_eq!(word["update_available"], true);
}

#[gpui::test]
fn install_takes_the_version_the_catalog_has_now(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let index = f.dir.path().join("live/index.json");
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(&index, live_index(&f, "0.21.0")).unwrap();
    refresh_setup(cx, &f, &index);
    let installs = f.home.join("extensions");
    let (tx, cx, _view) = window(cx, &f);
    list(&tx, cx);
    std::fs::write(&index, live_index(&f, "0.22.0")).unwrap();
    let input = json!({"action": "install", "id": "wordcraft"});
    let dry = ok(call(&tx, cx, command("extensions", input.clone(), true)));
    assert_eq!(dry["message"], "Would update Grid from 0.21.0 to 0.22.0.");
    assert!(!installs.join("wordcraft/0.22.0").exists());
    let done = ok(call(&tx, cx, command("extensions", input, false)));
    assert_eq!(done["extension"]["installed_version"], "0.22.0");
    assert_eq!(done["message"], "Installed Grid 0.22.0.");
    assert!(
        installs
            .join("wordcraft/0.22.0/margin-extension.json")
            .is_file()
    );
}

/// A server for `url` that answers with `index` until `fail` is set. `reads` counts the calls.
fn serve_index(url: &str, index: Vec<u8>, fail: Arc<AtomicBool>, reads: Arc<AtomicUsize>) {
    tests_hook::serve(url, move || {
        reads.fetch_add(1, Ordering::SeqCst);
        if fail.load(Ordering::SeqCst) {
            anyhow::bail!("the server is down");
        }
        Ok(index.clone())
    });
}

#[gpui::test]
fn a_failed_refresh_keeps_the_last_list_and_says_so(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://refresh-fails.test/index.json";
    let (fail, reads) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    serve_index(url, live_index(&f, "0.21.0"), fail.clone(), reads);
    extension_setup(cx, &f, &["wordcraft"]);
    cx.update(|cx| ExtensionHost::set_catalog_urls_for_tests(vec![url.to_string()], cx));
    let (tx, cx, _view) = window(cx, &f);
    let result = list(&tx, cx);
    assert_eq!(result["catalog_loaded"], true);
    assert!(result.get("catalog_error").is_none(), "{result}");
    assert!(result["catalog_age_seconds"].is_u64());

    fail.store(true, Ordering::SeqCst);
    cx.update(|_, cx| ExtensionHost::expire_catalog_for_tests(cx));
    let result = list(&tx, cx);
    assert_eq!(result["catalog_loaded"], true);
    assert!(result["catalog_error"].as_str().unwrap().contains("down"));
    assert!(result["catalog_age_seconds"].is_u64());
    assert_eq!(extension(&result, "wordcraft")["latest_version"], "0.21.0");

    cx.update(|_, cx| ExtensionHost::expire_catalog_for_tests(cx));
    let input = json!({"action": "install", "id": "wordcraft"});
    let dry = ok(call(&tx, cx, command("extensions", input, true)));
    let message = dry["message"].as_str().unwrap();
    assert!(
        message.starts_with("Grid 0.21.0 is installed already."),
        "{message}"
    );
    assert!(
        message.ends_with("the server is down), so a newer version may exist.")
            && message.contains("Margin could not refresh the extension list ("),
        "{message}"
    );
}

#[gpui::test]
fn commands_within_a_minute_share_one_read(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let url = "https://one-read.test/index.json";
    let reads = Arc::new(AtomicUsize::new(0));
    serve_index(
        url,
        live_index(&f, "0.22.0"),
        Arc::new(AtomicBool::new(false)),
        reads.clone(),
    );
    extension_setup(cx, &f, &["wordcraft"]);
    cx.update(|cx| ExtensionHost::set_catalog_urls_for_tests(vec![url.to_string()], cx));
    let (tx, cx, _view) = window(cx, &f);
    list(&tx, cx);
    list(&tx, cx);
    let input = json!({"action": "install", "id": "wordcraft"});
    let dry = ok(call(&tx, cx, command("extensions", input, true)));
    assert_eq!(dry["message"], "Would update Grid from 0.21.0 to 0.22.0.");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    // An older read is read again.
    cx.update(|_, cx| ExtensionHost::expire_catalog_for_tests(cx));
    list(&tx, cx);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}
