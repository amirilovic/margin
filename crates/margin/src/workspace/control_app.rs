//! The window's side of `margin agents`, `models`, `extensions` and `settings`. Each handler reads
//! or changes what Settings reads or changes, through the same code: `AgentHub` for the agents,
//! `ExtensionHost` and `try_remove_extension` for the extensions, `crate::settings` for the
//! settings. An install runs on the background executor and the connection thread waits for it
//! (`WaitPlan::Job`), so the window is never blocked.

use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::future::{Either, select};
use gpui::{App, Context, Window};
use margin_control::commands::app::{
    AgentInfo, AgentsOutput, ExtensionInfo, ExtensionsAction, ExtensionsCall, ExtensionsOutput,
    ModelInfo, ModelsOutput, SettingKey, SettingValue, SettingsCall, SettingsOutput,
};
use margin_control::{ControlError, ErrorCode, Reply};
use serde_json::{Map, Value};

use super::control::{answer, to_value};
use super::{MarginWindow, TabEditor};
use crate::agents::AgentHub;
use crate::chat::control::{WaitPlan, Waiter};
use crate::extensions::ExtensionHost;
use crate::extensions::catalog::is_newer;
use crate::settings::{self, AccentChoice, ChatSide, Settings, ThemeChoice};
use crate::settings_view::{
    ExtensionRow, apply_default_agent, apply_default_model, extension_rows, opens_with_rows,
};

impl MarginWindow {
    pub(super) fn control_agents(&self, cx: &App) -> Result<Value, ControlError> {
        let s = settings::get(cx);
        let mut agents = Vec::new();
        if let Some(hub) = AgentHub::global(cx) {
            let default = hub.default_agent(&s);
            for agent in hub.detected() {
                agents.push(AgentInfo {
                    id: agent.spec.id.clone(),
                    name: agent.spec.name.clone(),
                    installed: agent.launch.is_some(),
                    hidden: s.is_hidden(&agent.spec.id),
                    default: default.as_deref() == Some(agent.spec.id.as_str()),
                    takes_images: hub.takes_images(&agent.spec.id),
                });
            }
        }
        to_value(AgentsOutput { agents })
    }

    pub(super) fn control_models(
        &self,
        agent: Option<String>,
        cx: &App,
    ) -> Result<Value, ControlError> {
        let s = settings::get(cx);
        let hub = AgentHub::global(cx);
        let default = hub.and_then(|h| h.default_agent(&s));
        let agent = match agent {
            Some(agent) => agent,
            None => default.clone().ok_or_else(|| {
                ControlError::new(ErrorCode::NoAgent, "No agent is installed.")
                    .with_hint("Run `margin agents` to see the agents.")
            })?,
        };
        let known_agent = hub.is_some_and(|h| h.detected().iter().any(|a| a.spec.id == agent));
        if !known_agent {
            return Err(ControlError::new(
                ErrorCode::UnknownAgent,
                format!("No agent has the id {agent:?}."),
            ));
        }
        // Nothing here starts the agent: the models are what its last session offered.
        let selector = hub.and_then(|h| h.models_for(&agent));
        let known = selector.is_some() || hub.is_some_and(|h| h.has_no_models(&agent));
        let models = selector
            .map(|sel| {
                sel.options
                    .iter()
                    .map(|o| ModelInfo {
                        id: o.id.clone(),
                        name: o.name.clone(),
                        description: o.description.clone().filter(|d| !d.is_empty()),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let default_model = if default.as_deref() == Some(agent.as_str()) {
            s.default_model.clone()
        } else {
            None
        };
        to_value(ModelsOutput {
            agent,
            known,
            models,
            current: selector.map(|sel| sel.current.clone()),
            default_model,
        })
    }

    // Extensions.

    pub(super) fn control_extensions(
        &mut self,
        call: ExtensionsCall,
        dry_run: bool,
        reply: Sender<Reply>,
        wait: Sender<Waiter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = call.id.clone().unwrap_or_default();
        let started = Instant::now();
        match call.action {
            ExtensionsAction::Remove => {
                answer(&reply, self.extensions_remove(&id, dry_run, window, cx))
            }
            ExtensionsAction::List | ExtensionsAction::Install => {
                // Both read the catalog again first, unless it was read a moment ago. When that
                // needs the network, the connection thread waits and the window carries on.
                let read = ExtensionHost::fresh_catalog(cx);
                let (job_tx, result) = mpsc::channel();
                let waiter = Waiter {
                    feed: mpsc::channel().1,
                    plan: WaitPlan::Job { result },
                };
                if read.clone().now_or_never().is_some() {
                    match extensions_step(&call, &id, dry_run, started, job_tx, cx) {
                        Some(done) => {
                            let _ = reply.send(done);
                        }
                        None => {
                            // The connection thread replaces this answer with the job's.
                            let _ = wait.send(waiter);
                            answer(&reply, Ok(Value::Null));
                        }
                    }
                    return;
                }
                let _ = wait.send(waiter);
                answer(&reply, Ok(Value::Null));
                cx.spawn(async move |this, cx| {
                    read.await;
                    let _ = this.update(cx, |_, cx| {
                        if let Some(done) =
                            extensions_step(&call, &id, dry_run, started, job_tx.clone(), cx)
                        {
                            let _ = job_tx.send(done);
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn extensions_remove(
        &mut self,
        id: &str,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, ControlError> {
        let rows = extension_rows(cx);
        let Some(row) = rows.iter().find(|r| r.id == id) else {
            return Err(unknown_extension(id, "has no extension"));
        };
        if !row.installed {
            return Err(ControlError::new(
                ErrorCode::UnknownExtension,
                format!("{id:?} is not installed."),
            ));
        }
        if row.dev {
            return Err(ControlError::new(
                ErrorCode::NotSupported,
                format!(
                    "{id} comes from the development folder (MARGIN_EXTENSIONS_DIR), so Margin can't remove it."
                ),
            ));
        }
        if row.included {
            return Err(ControlError::new(
                ErrorCode::NotSupported,
                format!(
                    "{id} is a default extension that ships with Margin, so it can't be removed."
                ),
            ));
        }
        let name = row.name.clone();
        let busy: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| match &tab.editor {
                TabEditor::Extension(view) => view.read(cx).editor().extension == id,
                _ => false,
            })
            .filter(|tab| {
                tab.is_dirty(cx) || !tab.pending_saves.is_empty() || tab.chat.read(cx).is_running()
            })
            .map(|tab| tab.name())
            .collect();
        if !busy.is_empty() {
            return Err(ControlError::new(
                ErrorCode::UnsavedChanges,
                format!(
                    "{} has unsaved changes or an agent turn running. Save it, or wait for the turn to end, and try again.",
                    busy.join(", ")
                ),
            ));
        }
        let tabs = self.tabs_using_extension(id, cx).len();
        if dry_run {
            return to_value(ExtensionsOutput {
                action: Some("remove".into()),
                id: Some(id.to_string()),
                changed: Some(false),
                dry_run,
                message: Some(format!(
                    "Would remove {name}. {tabs} open tab(s) would show the install card."
                )),
                ..empty_output(dry_run)
            });
        }
        self.try_remove_extension(id, window, cx)
            .map_err(|err| ControlError::internal(format!("{err:#}")))?;
        let after = extension_rows(cx)
            .into_iter()
            .find(|r| r.id == id && r.installed)
            .map(|r| info_of(&r));
        to_value(ExtensionsOutput {
            action: Some("remove".into()),
            id: Some(id.to_string()),
            extension: after,
            changed: Some(true),
            dry_run,
            message: Some(format!("Removed {name}.")),
            ..empty_output(dry_run)
        })
    }

    // Settings.

    pub(super) fn control_settings(
        &self,
        call: SettingsCall,
        dry_run: bool,
        cx: &mut Context<Self>,
    ) -> Result<Value, ControlError> {
        match call {
            SettingsCall::Get(key) => {
                let all = settings_map(cx);
                let settings = match key {
                    None => all,
                    Some(key) => {
                        let name = key.name();
                        let value = lookup(&all, &key, cx)?;
                        let mut one = Map::new();
                        one.insert(name, value);
                        one
                    }
                };
                to_value(SettingsOutput {
                    settings: Some(settings),
                    key: None,
                    value: None,
                    previous: None,
                    changed: None,
                    dry_run,
                    message: None,
                })
            }
            SettingsCall::Set(key, value) => {
                if settings::dir(cx).is_none() {
                    return Err(ControlError::internal("The settings are not loaded."));
                }
                let name = key.name();
                let previous = lookup(&settings_map(cx), &key, cx)?;
                let change = prepare_change(&key, &value, cx)?;
                let new_value = change.value.clone();
                if !dry_run {
                    change.apply(cx);
                }
                let after = if dry_run {
                    new_value
                } else {
                    lookup(&settings_map(cx), &key, cx)?
                };
                let changed = !dry_run && after != previous;
                let message = match (dry_run, after == previous) {
                    (true, true) => {
                        format!("{name} is {} already. Nothing would change.", show(&after))
                    }
                    (true, false) => {
                        format!(
                            "Would change {name} from {} to {}.",
                            show(&previous),
                            show(&after)
                        )
                    }
                    (false, true) => format!("{name} is {} already.", show(&after)),
                    (false, false) => {
                        format!(
                            "Changed {name} from {} to {}.",
                            show(&previous),
                            show(&after)
                        )
                    }
                };
                to_value(SettingsOutput {
                    settings: None,
                    key: Some(name),
                    value: Some(after),
                    previous: Some(previous),
                    changed: Some(changed),
                    dry_run,
                    message: Some(message),
                })
            }
        }
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "the agent's own".to_string(),
        other => other.to_string(),
    }
}

fn empty_output(dry_run: bool) -> ExtensionsOutput {
    ExtensionsOutput {
        extensions: None,
        catalog_loaded: None,
        catalog_error: None,
        catalog_age_seconds: None,
        action: None,
        id: None,
        extension: None,
        changed: None,
        dry_run,
        message: None,
    }
}

fn unknown_extension(id: &str, what: &str) -> ControlError {
    // The id came from outside: show it as data.
    ControlError::new(
        ErrorCode::UnknownExtension,
        format!("The catalog {what} {id:?}."),
    )
}

fn info_of(row: &ExtensionRow) -> ExtensionInfo {
    let version = (!row.version.is_empty()).then(|| row.version.clone());
    ExtensionInfo {
        id: row.id.clone(),
        name: row.name.clone(),
        installed: row.installed,
        installed_version: row.installed.then(|| version.clone()).flatten(),
        latest_version: row.update.clone().or(version),
        update_available: row.update.is_some(),
        file_types: row.types.clone(),
        included: row.included,
        error: row.error.clone(),
    }
}

/// What a `list` or `install` does once the catalog is as fresh as it will get. `None` means an
/// install started and will send its answer on `job_tx`.
fn extensions_step(
    call: &ExtensionsCall,
    id: &str,
    dry_run: bool,
    started: Instant,
    job_tx: mpsc::Sender<Reply>,
    cx: &mut Context<MarginWindow>,
) -> Option<Reply> {
    if matches!(call.action, ExtensionsAction::List) {
        return Some(extensions_list(cx).map_or_else(Reply::Err, Reply::Ok));
    }
    // A failed read leaves the list from the read before it, so a newer version may exist.
    let stale = ExtensionHost::stale_catalog_error(cx).map(|error| {
        format!(
            "Margin could not refresh the extension list ({error}), so a newer version may exist."
        )
    });
    match extensions_install_checks(id, dry_run, stale.as_deref(), cx) {
        Ok(Some(done)) => Some(Reply::Ok(done)),
        Ok(None) => {
            extensions_install_job(id, call.timeout, started, stale, job_tx, cx);
            None
        }
        Err(mut err) => {
            if let Some(stale) = &stale {
                err.message = format!("{} {stale}", err.message);
            }
            Some(Reply::Err(err))
        }
    }
}

fn extensions_list(cx: &App) -> Result<Value, ControlError> {
    let (_, catalog_error) = ExtensionHost::catalog_state(cx);
    to_value(ExtensionsOutput {
        extensions: Some(extension_rows(cx).iter().map(info_of).collect()),
        catalog_loaded: Some(ExtensionHost::catalog(cx).is_some()),
        catalog_error,
        catalog_age_seconds: ExtensionHost::catalog_age(cx).map(|age| age.as_secs()),
        ..empty_output(false)
    })
}

/// Everything an install can be refused for, before anything downloads. `Some` is an answer that
/// needs no install: a dry run, or an extension that is current already.
fn extensions_install_checks(
    id: &str,
    dry_run: bool,
    stale: Option<&str>,
    cx: &mut Context<MarginWindow>,
) -> Result<Option<Value>, ControlError> {
    let Some(catalog) = ExtensionHost::catalog(cx) else {
        let (_, error) = ExtensionHost::catalog_state(cx);
        return Err(ControlError::new(
            ErrorCode::InstallFailed,
            match error {
                Some(error) => format!("The extension catalog could not be read: {error}"),
                None => "The extension catalog has not been read yet.".to_string(),
            },
        )
        .with_hint("Wait a moment and run the command again."));
    };
    let Some(entry) = catalog.get(id) else {
        return Err(unknown_extension(id, "has no extension"));
    };
    if ExtensionHost::is_dev(id, cx) {
        return Err(ControlError::new(
            ErrorCode::NotSupported,
            format!(
                "{id} comes from the development folder (MARGIN_EXTENSIONS_DIR), so Margin can't install it."
            ),
        ));
    }
    if !entry.is_supported() || entry.archive().is_none() {
        return Err(ControlError::new(
            ErrorCode::InstallFailed,
            format!(
                "{} has no download for this version of Margin on this Mac.",
                entry.name
            ),
        ));
    }
    let installed = ExtensionHost::installed(cx)
        .into_iter()
        .find(|i| i.id == id);
    let current = installed
        .as_ref()
        .is_some_and(|i| !is_newer(&entry.version, &i.version));
    let (name, version) = (entry.name.clone(), entry.version.clone());
    let say = |message: String| {
        let message = match stale {
            Some(stale) => format!("{message} {stale}"),
            None => message,
        };
        to_value(ExtensionsOutput {
            action: Some("install".into()),
            id: Some(id.to_string()),
            extension: extension_rows(cx).iter().find(|r| r.id == id).map(info_of),
            changed: Some(false),
            dry_run,
            message: Some(message),
            ..empty_output(dry_run)
        })
    };
    if current {
        let have = installed.map(|i| i.version).unwrap_or_default();
        return say(format!("{name} {have} is installed already.")).map(Some);
    }
    if dry_run {
        let message = match installed {
            Some(old) => format!("Would update {name} from {} to {version}.", old.version),
            None => format!("Would install {name} {version}, which runs code the catalog serves."),
        };
        return say(message).map(Some);
    }
    Ok(None)
}

/// Starts the install the Install button starts and returns the channel its answer arrives on.
/// The install waits at most `timeout` seconds from `started`, when the command arrived, then it
/// is cancelled. Its answer goes to `tx`. `stale` is the sentence to add to the answer when the
/// catalog could not be refreshed.
fn extensions_install_job(
    id: &str,
    timeout: u64,
    started: Instant,
    stale: Option<String>,
    tx: mpsc::Sender<Reply>,
    cx: &mut Context<MarginWindow>,
) {
    ExtensionHost::clear_failure(id, cx);
    let task = ExtensionHost::install(id, cx);
    let id = id.to_string();
    cx.spawn(async move |_, cx| {
        let left = Duration::from_secs(timeout).saturating_sub(started.elapsed());
        let timer = cx.background_executor().timer(left);
        let outcome = select(task, timer).await;
        let reply = cx.update(|cx| match outcome {
            Either::Left((Ok(()), _)) => {
                let row = extension_rows(cx).into_iter().find(|r| r.id == id);
                let name = row.as_ref().map_or_else(|| id.clone(), |r| r.name.clone());
                let version = row.as_ref().map(|r| r.version.clone()).unwrap_or_default();
                to_value(ExtensionsOutput {
                    action: Some("install".into()),
                    id: Some(id.clone()),
                    extension: row.as_ref().map(info_of),
                    changed: Some(true),
                    message: Some(match &stale {
                        Some(stale) => format!("Installed {name} {version}. {stale}"),
                        None => format!("Installed {name} {version}."),
                    }),
                    ..empty_output(false)
                })
                .map_or_else(Reply::Err, Reply::Ok)
            }
            Either::Left((Err(message), _)) => Reply::Err(
                ControlError::new(
                    ErrorCode::InstallFailed,
                    match &stale {
                        Some(stale) => format!("{message} {stale}"),
                        None => message,
                    },
                )
                .with_hint("The download or its checksum failed, so run the command again."),
            ),
            Either::Right(_) => {
                ExtensionHost::cancel_install(&id, cx);
                Reply::Err(ControlError::new(
                    ErrorCode::Timeout,
                    format!("The install did not end within {timeout} s, so it was cancelled."),
                ))
            }
        });
        let _ = tx.send(reply);
    })
    .detach();
}

/// The settings Settings shows, by key.
fn settings_map(cx: &App) -> Map<String, Value> {
    let s: Settings = settings::get(cx);
    let saved = s.to_map();
    let mut map = Map::new();
    let mut put = |key: &str, value: Value| {
        map.insert(key.to_string(), value);
    };
    for key in ["theme", "chat_side", "accent"] {
        put(key, saved.get(key).cloned().unwrap_or(Value::Null));
    }
    put("text_size", Value::from(s.text_size().round() as u32));
    // The dialog shows the agent new files start with, which is the saved one only while it is
    // still installed and shown.
    let default_agent = AgentHub::global(cx).and_then(|h| h.default_agent(&s));
    put(
        "default_agent",
        default_agent.map_or(Value::Null, Value::from),
    );
    put(
        "default_model",
        s.default_model.clone().map_or(Value::Null, Value::from),
    );
    for row in opens_with_rows(cx) {
        put(&format!("opens_with.{}", row.ext), Value::from(row.current));
    }
    map
}

/// The value of `key`. A file type no second editor opens is not a setting.
fn lookup(all: &Map<String, Value>, key: &SettingKey, cx: &App) -> Result<Value, ControlError> {
    if let Some(value) = all.get(&key.name()) {
        return Ok(value.clone());
    }
    let SettingKey::OpensWith(ext) = key else {
        return Err(ControlError::internal(format!(
            "{} has no value.",
            key.name()
        )));
    };
    // The file type is not one a choice exists for, so only a saved choice has a value.
    Ok(settings::get(cx)
        .opens_with(ext)
        .map_or(Value::Null, Value::from))
}

/// A checked change, ready to apply.
struct Change {
    value: Value,
    apply: Box<dyn FnOnce(&mut App)>,
}

impl Change {
    fn apply(self, cx: &mut App) {
        (self.apply)(cx);
    }
}

fn bad(message: impl Into<String>) -> ControlError {
    ControlError::bad_input(message)
}

/// Checks `value` against Margin's state the way the dialog's choices do, and says what applying
/// it does. Nothing changes here.
fn prepare_change(
    key: &SettingKey,
    value: &SettingValue,
    cx: &App,
) -> Result<Change, ControlError> {
    let text = |value: &SettingValue| match value {
        SettingValue::Text(t) => Ok(t.clone()),
        _ => Err(bad(format!("{} takes a name.", key.name()))),
    };
    match key {
        SettingKey::Theme => {
            let theme: ThemeChoice = serde_json::from_value(Value::from(text(value)?))
                .map_err(|err| bad(err.to_string()))?;
            Ok(Change {
                value: Value::from(text(value)?),
                apply: Box::new(move |cx| settings::update(cx, |s| s.theme = theme)),
            })
        }
        SettingKey::ChatSide => {
            let side: ChatSide = serde_json::from_value(Value::from(text(value)?))
                .map_err(|err| bad(err.to_string()))?;
            Ok(Change {
                value: Value::from(text(value)?),
                apply: Box::new(move |cx| settings::update(cx, |s| s.chat_side = side)),
            })
        }
        SettingKey::Accent => {
            let accent: AccentChoice = serde_json::from_value(Value::from(text(value)?))
                .map_err(|err| bad(err.to_string()))?;
            Ok(Change {
                value: Value::from(text(value)?),
                apply: Box::new(move |cx| settings::update(cx, |s| s.accent = accent)),
            })
        }
        SettingKey::TextSize => {
            let SettingValue::Size(points) = value else {
                return Err(bad("text_size takes a number."));
            };
            let points = *points;
            let size = points as f32;
            Ok(Change {
                value: Value::from(points),
                apply: Box::new(move |cx| settings::update(cx, |s| s.text_size = size)),
            })
        }
        SettingKey::DefaultAgent => {
            let agent = text(value)?;
            let s = settings::get(cx);
            let hub = AgentHub::global(cx);
            let detected = hub.and_then(|h| h.detected().iter().find(|a| a.spec.id == agent));
            let Some(detected) = detected else {
                return Err(ControlError::new(
                    ErrorCode::UnknownAgent,
                    format!("No agent has the id {agent:?}."),
                ));
            };
            let usable = detected.launch.is_some() && !s.is_hidden(&agent);
            if !usable {
                return Err(ControlError::new(
                    ErrorCode::UnknownAgent,
                    format!(
                        "{} is {}, so it cannot be the default.",
                        detected.spec.name,
                        if detected.launch.is_none() {
                            "not installed"
                        } else {
                            "hidden"
                        }
                    ),
                ));
            }
            Ok(Change {
                value: Value::from(agent.clone()),
                apply: Box::new(move |cx| apply_default_agent(&agent, cx)),
            })
        }
        SettingKey::DefaultModel => {
            let s = settings::get(cx);
            let hub = AgentHub::global(cx);
            let agent = hub.and_then(|h| h.default_agent(&s));
            let model = match value {
                SettingValue::Unset => None,
                other => Some(text(other)?),
            };
            if let Some(model) = &model {
                let Some(agent) = &agent else {
                    return Err(ControlError::new(
                        ErrorCode::NoAgent,
                        "No agent is installed.",
                    ));
                };
                match hub.and_then(|h| h.models_for(agent)) {
                    Some(selector) if selector.options.iter().any(|o| &o.id == model) => {}
                    Some(_) => {
                        return Err(ControlError::new(
                            ErrorCode::UnknownModel,
                            format!("{agent} has no model {model:?}."),
                        ));
                    }
                    None => {
                        return Err(bad(format!(
                            "The models of {agent} are not known yet. They show once it has started in a chat."
                        )));
                    }
                }
            }
            Ok(Change {
                value: model.clone().map_or(Value::Null, Value::from),
                apply: Box::new(move |cx| apply_default_model(model, cx)),
            })
        }
        SettingKey::OpensWith(ext) => {
            let editor = text(value)?;
            let rows = opens_with_rows(cx);
            let Some(row) = rows.iter().find(|r| &r.ext == ext) else {
                return Err(bad(format!(
                    "No second editor opens .{ext} files, so there is nothing to choose."
                )));
            };
            let Some(choice) = row
                .choices
                .iter()
                .find(|c| crate::editors::same_editor(&c.editor, &editor))
            else {
                let known: Vec<&str> = row.choices.iter().map(|c| c.editor.as_str()).collect();
                return Err(bad(format!(
                    ".{ext} files open with one of {}.",
                    known.join(", ")
                )));
            };
            let (ext, chosen) = (ext.clone(), choice.editor.clone());
            Ok(Change {
                value: Value::from(chosen.clone()),
                apply: Box::new(move |cx| {
                    settings::update(cx, |s| {
                        s.opens_with.insert(ext, chosen);
                    })
                }),
            })
        }
    }
}
