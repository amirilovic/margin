//! The chat without an agent, the Set up Pi dialog and its three ways in, in a test window.
//! Pi's own setup runs against stubs and a fake `pi` script, never the real download or a real
//! account.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use margin_agent::mcp::ShimCommand;

use super::{Fixture, NOTES, agent_bins, chat, click, init, open_window, wait_for};
use crate::agents::{AgentHub, Settings};
use crate::pi_dialog::{Origin, PiDialog, Provider, Step};
use crate::pi_setup::{KeyChoice, PiSetup, PiState, Secret};
use crate::settings_view::Section;
use crate::theme;
use crate::workspace::{self, MarginWindow};

struct NoAgent {
    dir: tempfile::TempDir,
    home: PathBuf,
    setup: Entity<PiSetup>,
    md: PathBuf,
}

fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A support folder where no agent can be used (every built-in one hidden), the Pi setup
/// service made by `make`, and a Markdown file.
fn no_agent(
    cx: &mut TestAppContext,
    unpacked: bool,
    make: impl FnOnce(&Path, &Path, ShimCommand) -> PiSetup,
) -> NoAgent {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    Settings {
        hidden_agents: margin_agent::registry::builtin_agents()
            .into_iter()
            .map(|a| a.id)
            .collect(),
        ..Settings::default()
    }
    .save(&home)
    .unwrap();
    let pi = margin_agent::pi::PiHome::new(&home);
    if unpacked {
        script(&pi.pi_binary(), "#!/bin/sh\nexit 0\n");
    }
    let (_, cli) = agent_bins();
    let shim = ShimCommand::new(cli.clone(), vec!["mcp-shim".into()]);
    cx.executor().allow_parking();
    let setup = cx.update(|cx| {
        gpui_component::init(cx);
        crate::settings::init(&home, cx);
        theme::apply(theme::Appearance::Light, cx);
        workspace::bind_keys(cx);
        let hub = AgentHub::new(&home, shim.clone()).unwrap();
        assert_eq!(hub.default_agent(&crate::settings::get(cx)), None);
        hub.install(cx);
        let setup = cx.new(|_| make(&home, dir.path(), shim));
        PiSetup::set_global(setup.clone(), cx);
        setup
    });
    let md = dir.path().join("notes.md");
    std::fs::write(&md, NOTES).unwrap();
    NoAgent {
        dir,
        home,
        setup,
        md,
    }
}

fn plain(cx: &mut TestAppContext, unpacked: bool) -> NoAgent {
    no_agent(cx, unpacked, |home, _, shim| {
        PiSetup::accepting_keys(home, shim)
    })
}

fn dialog(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Option<Entity<PiDialog>> {
    view.read_with(cx, |this, _| this.pi_dialog())
}

fn step(d: &Entity<PiDialog>, cx: &mut VisualTestContext) -> Step {
    d.read_with(cx, |d, cx| d.step(cx))
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

fn close(d: &Entity<PiDialog>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| d.update(cx, |d, cx| d.close(window, cx)));
    cx.run_until_parked();
}

fn force(setup: &Entity<PiSetup>, state: PiState, cx: &mut VisualTestContext) {
    setup.update(cx, |s, cx| s.force_state(state, cx));
    cx.run_until_parked();
}

fn open_from_chat(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Entity<PiDialog> {
    click(cx, "set-up-pi".into());
    dialog(view, cx).expect("the dialog opened")
}

#[gpui::test]
fn the_chat_without_an_agent_shows_the_setup_block_and_no_composer(cx: &mut TestAppContext) {
    let rig = plain(cx, false);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let chat = chat(&view, cx);
    assert!(chat.read_with(cx, |c, cx| c.needs_agent_setup(cx)));
    assert!(drawn(cx, "chat-agent-setup"));
    assert!(drawn(cx, "set-up-pi"));
    assert!(drawn(cx, "use-another-agent"));
    assert!(!drawn(cx, "composer-box"));
}

#[gpui::test]
fn earlier_messages_stay_above_the_setup_block(cx: &mut TestAppContext) {
    let rig = plain(cx, false);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let chat = chat(&view, cx);
    chat.update(cx, |c, cx| c.push_notice("An earlier message".into(), cx));
    cx.run_until_parked();
    assert!(drawn(cx, "chat-agent-setup"));
    assert!(!drawn(cx, "composer-box"));
    let transcript = cx.debug_bounds("chat-transcript").unwrap();
    let block = cx.debug_bounds("chat-agent-setup").unwrap();
    // The block is inside the transcript, after the message: below the top padding and the row.
    assert!(block.origin.y > transcript.origin.y + gpui::px(20.));
}

#[gpui::test]
fn set_up_pi_opens_the_dialog_at_the_step_pi_is_in_and_closing_leaves_the_chat_as_it_was(
    cx: &mut TestAppContext,
) {
    // Not installed: step 1.
    let rig = plain(cx, false);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let chat = chat(&view, cx);
    cx.update(|window, cx| chat.update(cx, |c, cx| c.set_draft("half a thought", window, cx)));
    let d = open_from_chat(&view, cx);
    assert_eq!(step(&d, cx), Step::Start);
    assert!(drawn(cx, "pi-install"));
    assert!(drawn(cx, "pi-not-now"));
    assert_eq!(d.read_with(cx, |d, _| d.origin()), Origin::Chat);
    click(cx, "pi-not-now".into());
    assert!(dialog(&view, cx).is_none());
    assert!(chat.read_with(cx, |c, cx| c.needs_agent_setup(cx)));
    assert!(drawn(cx, "set-up-pi"));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.composer.read(cx).value().to_string()),
        "half a thought"
    );

    // "Use another agent…" opens Settings at Chat.
    click(cx, "use-another-agent".into());
    let settings = view
        .read_with(cx, |this, _| this.settings_dialog())
        .unwrap();
    assert_eq!(settings.read_with(cx, |s, _| s.section()), Section::Chat);
}

#[gpui::test]
fn the_dialog_opens_at_the_choice_when_pi_is_installed_and_not_connected(cx: &mut TestAppContext) {
    let rig = plain(cx, true);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let d = open_from_chat(&view, cx);
    assert_eq!(step(&d, cx), Step::Choose);
    assert!(drawn(cx, "pi-chatgpt"));
    assert!(drawn(cx, "pi-api-key"));
}

#[gpui::test]
fn settings_chat_has_a_pi_row_that_opens_the_dialog_above_settings(cx: &mut TestAppContext) {
    let rig = plain(cx, false);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.open_settings(Section::Chat, window, cx))
    });
    cx.run_until_parked();
    assert!(drawn(cx, "settings-set-up-pi"));
    click(cx, "settings-set-up-pi".into());
    let d = dialog(&view, cx).expect("the dialog opened");
    assert_eq!(d.read_with(cx, |d, _| d.origin()), Origin::Settings);
    assert!(view.read_with(cx, |this, _| this.settings_dialog().is_some()));
    close(&d, cx);
    assert!(dialog(&view, cx).is_none());
    let settings = view
        .read_with(cx, |this, _| this.settings_dialog())
        .unwrap();
    assert_eq!(settings.read_with(cx, |s, _| s.section()), Section::Chat);
}

#[gpui::test]
fn the_dialog_opens_once_over_the_start_screen_at_first_launch(cx: &mut TestAppContext) {
    let rig = plain(cx, false);
    let (view, cx) = open_window(cx, &rig.home, vec![]);
    let d = dialog(&view, cx).expect("offered at first launch");
    assert_eq!(d.read_with(cx, |d, _| d.origin()), Origin::FirstLaunch);
    assert!(Settings::load(&rig.home).pi_setup_offered);
    // "Not now" closes it.
    click(cx, "pi-not-now".into());
    assert!(dialog(&view, cx).is_none());

    // The next launch does not offer it again.
    let (view, cx) = open_window(cx, &rig.home, vec![]);
    assert!(dialog(&view, cx).is_none());
}

#[gpui::test]
fn closing_the_first_launch_dialog_by_the_cross_also_ends_the_offer(cx: &mut TestAppContext) {
    let rig = plain(cx, false);
    let (view, cx) = open_window(cx, &rig.home, vec![]);
    assert!(dialog(&view, cx).is_some());
    click(cx, "pi-close-x".into());
    assert!(dialog(&view, cx).is_none());
    let (view, cx) = open_window(cx, &rig.home, vec![]);
    assert!(dialog(&view, cx).is_none());
}

#[gpui::test]
fn the_dialog_does_not_open_at_launch_when_an_agent_is_installed(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let shim = ShimCommand::new(agent_bins().1.clone(), vec!["mcp-shim".into()]);
    cx.update(|cx| {
        let setup = cx.new(|_| PiSetup::accepting_keys(&f.home, shim));
        PiSetup::set_global(setup, cx);
    });
    let (view, cx) = open_window(cx, &f.home, vec![]);
    assert!(dialog(&view, cx).is_none());
    assert!(!Settings::load(&f.home).pi_setup_offered);
}

#[gpui::test]
fn every_step_shows_its_buttons(cx: &mut TestAppContext) {
    let rig = plain(cx, false);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let d = open_from_chat(&view, cx);

    force(
        &rig.setup,
        PiState::Installing {
            done: 10,
            total: 50,
        },
        cx,
    );
    assert_eq!(step(&d, cx), Step::Installing);
    assert!(drawn(cx, "pi-progress"));
    assert!(drawn(cx, "pi-cancel"));

    force(
        &rig.setup,
        PiState::InstallFailed {
            reason: "The download stopped.".into(),
        },
        cx,
    );
    assert_eq!(step(&d, cx), Step::InstallFailed);
    assert!(drawn(cx, "pi-try-again"));
    assert!(drawn(cx, "pi-close"));

    force(&rig.setup, PiState::Installed, cx);
    assert_eq!(step(&d, cx), Step::Choose);

    force(&rig.setup, PiState::SigningIn { url: None }, cx);
    assert_eq!(step(&d, cx), Step::SigningIn);
    assert!(drawn(cx, "pi-open-page"));
    assert!(drawn(cx, "pi-back"));

    force(&rig.setup, PiState::Ready, cx);
    assert_eq!(step(&d, cx), Step::Done);
    click(cx, "pi-done".into());
    assert!(dialog(&view, cx).is_none());
}

#[gpui::test]
fn connect_waits_for_every_field_and_the_endpoint_is_locked_for_openai_and_anthropic(
    cx: &mut TestAppContext,
) {
    let rig = plain(cx, true);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let d = open_from_chat(&view, cx);
    click(cx, "pi-api-key".into());
    assert_eq!(step(&d, cx), Step::Key);
    assert_eq!(d.read_with(cx, |d, _| d.provider()), Provider::OpenAi);
    assert!(drawn(cx, "pi-endpoint-locked"));
    assert!(!d.read_with(cx, |d, cx| d.can_connect(cx)));

    // A key is enough for OpenAI and Anthropic.
    cx.update(|window, cx| d.update(cx, |d, cx| d.fill("", "", "sk-test", window, cx)));
    assert!(d.read_with(cx, |d, cx| d.can_connect(cx)));
    click(cx, "pi-provider-1".into());
    assert_eq!(d.read_with(cx, |d, _| d.provider()), Provider::Anthropic);
    assert!(drawn(cx, "pi-endpoint-locked"));
    assert!(d.read_with(cx, |d, cx| d.can_connect(cx)));

    // Custom needs the endpoint, the model and the key.
    click(cx, "pi-provider-2".into());
    assert_eq!(d.read_with(cx, |d, _| d.provider()), Provider::Custom);
    assert!(!drawn(cx, "pi-endpoint-locked"));
    assert!(drawn(cx, "pi-format-0"));
    assert!(!d.read_with(cx, |d, cx| d.can_connect(cx)));
    cx.update(|window, cx| {
        d.update(cx, |d, cx| {
            d.fill("https://llm.example.com/v1", "", "sk-test", window, cx)
        })
    });
    assert!(!d.read_with(cx, |d, cx| d.can_connect(cx)));
    cx.update(|window, cx| {
        d.update(cx, |d, cx| {
            d.fill(
                "https://llm.example.com/v1",
                "my-model",
                "sk-test",
                window,
                cx,
            )
        })
    });
    assert!(d.read_with(cx, |d, cx| d.can_connect(cx)));
    click(cx, "pi-format-1".into());
    assert!(d.read_with(cx, |d, cx| d.can_connect(cx)));
}

#[gpui::test]
fn a_key_that_is_not_accepted_shows_the_error_and_keeps_the_values(cx: &mut TestAppContext) {
    let rig = plain(cx, true);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let d = open_from_chat(&view, cx);
    click(cx, "pi-api-key".into());
    click(cx, "pi-provider-2".into());
    cx.update(|window, cx| {
        d.update(cx, |d, cx| {
            d.fill(
                "https://llm.example.com/v1",
                "my-model",
                "sk-test",
                window,
                cx,
            )
        })
    });
    force(
        &rig.setup,
        PiState::KeyNotAccepted {
            message: "This endpoint did not accept this key. Check it and try again.".into(),
        },
        cx,
    );
    assert_eq!(step(&d, cx), Step::Key);
    assert_eq!(d.read_with(cx, |d, _| d.provider()), Provider::Custom);
    assert_eq!(
        d.read_with(cx, |d, cx| d.endpoint_value(cx)),
        "https://llm.example.com/v1"
    );
    assert_eq!(d.read_with(cx, |d, cx| d.model_value(cx)), "my-model");
    assert!(!d.read_with(cx, |d, cx| d.key_is_empty(cx)));
    assert!(d.read_with(cx, |d, cx| d.can_connect(cx)));
}

#[gpui::test]
fn closing_the_dialog_cancels_the_download_and_removes_its_files(cx: &mut TestAppContext) {
    let rig = no_agent(cx, false, |home, _, shim| {
        PiSetup::with_blocking_download(home, shim)
    });
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let d = open_from_chat(&view, cx);
    click(cx, "pi-install".into());
    assert_eq!(step(&d, cx), Step::Installing);
    // The download has written its partial file.
    let pi = margin_agent::pi::PiHome::new(&rig.home);
    let pi_folder = pi.root().to_path_buf();
    wait_for(cx, "the download to start", |_| {
        walk(&pi_folder).iter().any(|p| p.is_file())
    });
    let before = rig.setup.read_with(cx, |s, _| s.cancel_requests());

    close(&d, cx);
    assert!(rig.setup.read_with(cx, |s, _| s.cancel_requests()) > before);
    wait_for(cx, "the download to stop", |cx| {
        rig.setup
            .read_with(cx, |s, _| *s.state() == PiState::NotInstalled)
    });
    assert!(!pi.has_pi());
    assert!(
        walk(&pi_folder).iter().all(|p| !p.is_file()),
        "files left behind: {:?}",
        walk(&pi_folder)
    );
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        found.push(path.clone());
        if path.is_dir() {
            found.extend(walk(&path));
        }
    }
    found
}

#[gpui::test]
fn cancel_while_downloading_goes_back_to_the_first_step(cx: &mut TestAppContext) {
    let rig = no_agent(cx, false, |home, _, shim| {
        PiSetup::with_blocking_download(home, shim)
    });
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let d = open_from_chat(&view, cx);
    click(cx, "pi-install".into());
    assert_eq!(step(&d, cx), Step::Installing);
    click(cx, "pi-cancel".into());
    wait_for(cx, "the download to stop", |cx| step(&d, cx) == Step::Start);
    assert!(dialog(&view, cx).is_some());
}

#[gpui::test]
fn chatgpt_sign_in_moves_the_dialog_to_done_by_itself(cx: &mut TestAppContext) {
    let rig = no_agent(cx, true, |home, scratch, shim| {
        let fake = scratch.join("fake-pi");
        script(
            &fake,
            "#!/bin/sh\n\
             case \"$1 $2 $3\" in\n\
             \"auth login openai\") echo 'Open this URL to sign in:'; \
             echo '  https://auth.example.test/authorize?a=1'; sleep 1; exit 0 ;;\n\
             \"auth check --provider\") echo ready; exit 0 ;;\n\
             esac\n",
        );
        PiSetup::with_fake_pi(home, shim, fake)
    });
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    let d = open_from_chat(&view, cx);
    click(cx, "pi-chatgpt".into());
    assert_eq!(step(&d, cx), Step::SigningIn);
    wait_for(cx, "the dialog to reach Done", |cx| {
        step(&d, cx) == Step::Done
    });
    assert!(drawn(cx, "pi-done"));
    drop(rig.dir);
}

#[gpui::test]
fn once_pi_is_ready_the_settings_row_goes_and_pi_is_in_the_agents_list(cx: &mut TestAppContext) {
    let rig = plain(cx, true);
    let (view, cx) = open_window(cx, &rig.home, vec![rig.md.clone()]);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.open_settings(Section::Chat, window, cx))
    });
    cx.run_until_parked();
    assert!(drawn(cx, "settings-set-up-pi"));
    rig.setup.update(cx, |s, cx| {
        s.connect_key(
            KeyChoice::OpenAi {
                key: Secret::new("sk-test-key"),
            },
            cx,
        )
    });
    wait_for(cx, "Pi to be connected", |cx| {
        rig.setup.read_with(cx, |s, _| *s.state() == PiState::Ready)
    });
    assert!(!drawn(cx, "settings-set-up-pi"));
    let in_list = cx.update(|_, cx| {
        AgentHub::global(cx).is_some_and(|hub| hub.installed().any(|a| a.spec.id == "pi"))
    });
    assert!(in_list);
    assert_eq!(crate::agents::badge_for("pi").glyph, "\u{3c0}");
}
