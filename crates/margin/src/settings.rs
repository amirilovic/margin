//! Margin's settings, kept in `settings.json` in the data folder.
//!
//! [`SettingsStore`] is a GPUI global with the settings as last read or written. Views read it
//! with [`get`] and change it with [`update`], which saves at once. The file is read at start and
//! again when it changes on disk. Keys Margin does not know are kept when it writes the file, so
//! a newer or older Margin, or a person editing it, loses nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The file name inside the data folder.
// core-names: allow the core's own data file names
pub const FILE_NAME: &str = "settings.json";
// core-names: end

/// Text size steps, in points. 14 is the default: the chat's size.
pub const TEXT_SIZE_MIN: f32 = 12.;
pub const TEXT_SIZE_MAX: f32 = 20.;
pub const TEXT_SIZE_DEFAULT: f32 = 14.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatSide {
    #[default]
    Left,
    Right,
}

/// The macOS accent colours. `System` follows the one set in System Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentChoice {
    #[default]
    System,
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Graphite,
}

impl AccentChoice {
    pub const ALL: [AccentChoice; 9] = [
        AccentChoice::System,
        AccentChoice::Blue,
        AccentChoice::Purple,
        AccentChoice::Pink,
        AccentChoice::Red,
        AccentChoice::Orange,
        AccentChoice::Yellow,
        AccentChoice::Green,
        AccentChoice::Graphite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AccentChoice::System => "System",
            AccentChoice::Blue => "Blue",
            AccentChoice::Purple => "Purple",
            AccentChoice::Pink => "Pink",
            AccentChoice::Red => "Red",
            AccentChoice::Orange => "Orange",
            AccentChoice::Yellow => "Yellow",
            AccentChoice::Green => "Green",
            AccentChoice::Graphite => "Graphite",
        }
    }
}

/// Everything in `settings.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Registry id of the agent new files start with.
    pub default_agent: Option<String>,
    /// The model new files start with, for [`Self::default_agent`]. Unset is the agent's own.
    pub default_model: Option<String>,
    /// Where the extension catalog's `index.json` is: a `file://` or `https://` URL. Margin reads
    /// only this address. Unset means [`crate::extensions::catalog::default_urls`]: GitHub, then
    /// the folder next to the app.
    pub catalog_url: Option<String>,
    pub theme: ThemeChoice,
    pub chat_side: ChatSide,
    /// Reading text size in points, [`TEXT_SIZE_MIN`] to [`TEXT_SIZE_MAX`].
    pub text_size: f32,
    pub accent: AccentChoice,
    /// Registry agents the person hid: they leave the composer's menu and the default choice.
    pub hidden_agents: Vec<String>,
    /// The editor that opens a file type when more than one can: file extension (lowercase,
    /// no dot) to editor id (`preview`, `wordcraft.document`).
    pub opens_with: BTreeMap<String, String>,
    /// Margin has opened the Set up Pi dialog by itself at launch once. It never does again.
    pub pi_setup_offered: bool,
    /// Margin checks for a newer version by itself, shortly after start and once a day. Off
    /// leaves only "Check for Updates…".
    pub update_automatically: bool,
    /// Keys this Margin does not know, kept as they were.
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default_agent: None,
            default_model: None,
            catalog_url: None,
            theme: ThemeChoice::default(),
            chat_side: ChatSide::default(),
            text_size: TEXT_SIZE_DEFAULT,
            accent: AccentChoice::default(),
            hidden_agents: Vec::new(),
            opens_with: BTreeMap::new(),
            pi_setup_offered: false,
            update_automatically: true,
            extra: Map::new(),
        }
    }
}

/// The keys [`Settings`] owns. Any other key in the file goes to [`Settings::extra`].
const KNOWN: [&str; 11] = [
    "default_agent",
    "default_model",
    "catalog_url",
    "theme",
    "chat_side",
    "text_size",
    "accent",
    "hidden_agents",
    "opens_with",
    "pi_setup_offered",
    "update_automatically",
];

/// One field from the file, or `None` when it is missing or has the wrong shape. A bad value
/// costs only its own field.
fn field<T: serde::de::DeserializeOwned>(map: &Map<String, Value>, key: &str) -> Option<T> {
    let value = map.get(key)?;
    serde_json::from_value(value.clone())
        .inspect_err(|err| log::warn!("settings.json: ignoring {key}: {err}"))
        .ok()
}

impl Settings {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(FILE_NAME)
    }

    /// The catalog addresses to read, in order: the setting alone when it is set, with no
    /// fallback, else the defaults.
    pub fn catalog_urls(&self) -> Vec<String> {
        self.catalog_urls_or(crate::extensions::catalog::default_urls)
    }

    fn catalog_urls_or(&self, defaults: impl FnOnce() -> Vec<String>) -> Vec<String> {
        match self.catalog_url.as_deref().map(str::trim) {
            Some(url) if !url.is_empty() => vec![url.to_string()],
            _ => defaults(),
        }
    }

    /// The text size, clamped to the steps and rounded to a whole point.
    pub fn text_size(&self) -> f32 {
        if self.text_size.is_finite() {
            self.text_size.round().clamp(TEXT_SIZE_MIN, TEXT_SIZE_MAX)
        } else {
            TEXT_SIZE_DEFAULT
        }
    }

    /// How much the reading text grows: 1 at the default size.
    pub fn text_scale(&self) -> f32 {
        self.text_size() / TEXT_SIZE_DEFAULT
    }

    /// The editor chosen for files with extension `ext`, if the person chose one.
    pub fn opens_with(&self, ext: &str) -> Option<&str> {
        self.opens_with
            .get(&ext.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn is_hidden(&self, agent: &str) -> bool {
        self.hidden_agents.iter().any(|a| a == agent)
    }

    pub fn from_map(map: Map<String, Value>) -> Self {
        let defaults = Self::default();
        let non_empty = |s: Option<String>| s.filter(|s| !s.is_empty());
        Self {
            default_agent: non_empty(field(&map, "default_agent")),
            default_model: non_empty(field(&map, "default_model")),
            catalog_url: field(&map, "catalog_url"),
            theme: field(&map, "theme").unwrap_or(defaults.theme),
            chat_side: field(&map, "chat_side").unwrap_or(defaults.chat_side),
            text_size: field(&map, "text_size").unwrap_or(defaults.text_size),
            accent: field(&map, "accent").unwrap_or(defaults.accent),
            hidden_agents: field(&map, "hidden_agents").unwrap_or_default(),
            opens_with: field::<BTreeMap<String, String>>(&map, "opens_with")
                .unwrap_or_default()
                .into_iter()
                .map(|(ext, editor)| (ext.trim_start_matches('.').to_ascii_lowercase(), editor))
                .collect(),
            pi_setup_offered: field(&map, "pi_setup_offered").unwrap_or(false),
            update_automatically: field(&map, "update_automatically")
                .unwrap_or(defaults.update_automatically),
            extra: map
                .into_iter()
                .filter(|(key, _)| !KNOWN.contains(&key.as_str()))
                .collect(),
        }
    }

    /// The settings as the JSON object Margin writes: known keys (unset ones left out) and the
    /// kept unknown ones.
    pub fn to_map(&self) -> Map<String, Value> {
        let mut map = self.extra.clone();
        let mut put = |key: &str, value: Value| {
            map.insert(key.to_string(), value);
        };
        if let Some(agent) = &self.default_agent {
            put("default_agent", Value::from(agent.clone()));
        }
        if let Some(model) = &self.default_model {
            put("default_model", Value::from(model.clone()));
        }
        if let Some(url) = &self.catalog_url {
            put("catalog_url", Value::from(url.clone()));
        }
        put("theme", json(&self.theme));
        put("chat_side", json(&self.chat_side));
        put("text_size", Value::from(f64::from(self.text_size())));
        put("accent", json(&self.accent));
        if !self.hidden_agents.is_empty() {
            put("hidden_agents", json(&self.hidden_agents));
        }
        if !self.opens_with.is_empty() {
            put("opens_with", json(&self.opens_with));
        }
        if self.pi_setup_offered {
            put("pi_setup_offered", Value::Bool(true));
        }
        if !self.update_automatically {
            put("update_automatically", Value::Bool(false));
        }
        map
    }

    /// Reads the settings. A missing or unreadable file gives the defaults.
    pub fn load(dir: &Path) -> Self {
        Self::read(dir).unwrap_or_else(|err| {
            log::warn!("ignoring {}: {err:#}", Self::path(dir).display());
            Self::default()
        })
    }

    /// Reads the settings. A missing file gives the defaults; a file that is not a JSON object
    /// is an error, so a half-written or mistyped file does not reset anything.
    pub fn read(dir: &Path) -> Result<Self> {
        let path = Self::path(dir);
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Self::from_map(
                serde_json::from_slice::<Map<String, Value>>(&bytes)?,
            )),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err.into()),
        }
    }

    /// Writes the settings. Keys another program added to the file since it was read are kept
    /// too.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = Self::path(dir);
        let mut map = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Map<String, Value>>(&bytes) {
                Ok(map) => map,
                Err(_) => {
                    // Keep what the person wrote before replacing a file Margin cannot read.
                    let backup = path.with_extension("json.bak");
                    std::fs::copy(&path, &backup)
                        .with_context(|| format!("backing up {}", path.display()))?;
                    log::warn!(
                        "{} was not valid JSON; kept it as {}",
                        path.display(),
                        backup.display()
                    );
                    Map::new()
                }
            },
            Err(_) => Map::new(),
        };
        for key in KNOWN {
            map.remove(key);
        }
        map.extend(self.to_map());
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut bytes = serde_json::to_vec_pretty(&Value::Object(map))?;
        bytes.push(b'\n');
        margin_agent::data_dir::write_atomic(&path, &bytes)
            .with_context(|| format!("writing {}", path.display()))
    }
}

/// A small value as JSON. Enums and string lists always serialize.
fn json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// The settings every view reads. A GPUI global.
pub struct SettingsStore {
    dir: PathBuf,
    settings: Settings,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl Global for SettingsStore {}

impl SettingsStore {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }
}

/// Reads `settings.json` in `dir`, installs the store and watches the file.
pub fn init(dir: &Path, cx: &mut App) {
    let settings = Settings::load(dir);
    let watcher = if cfg!(test) {
        // gpui's test scheduler rejects wakeups from foreign threads; tests call `reload`.
        None
    } else {
        watch(dir, cx)
    };
    cx.set_global(SettingsStore {
        dir: dir.to_path_buf(),
        settings,
        _watcher: watcher,
    });
}

fn watch(dir: &Path, cx: &mut App) -> Option<notify::RecommendedWatcher> {
    use notify::{EventKind, RecursiveMode, Watcher};
    if let Err(err) = std::fs::create_dir_all(dir) {
        log::warn!("settings are not watched: {err}");
        return None;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        if event
            .paths
            .iter()
            .any(|p| p.file_name().is_some_and(|n| n == FILE_NAME))
        {
            let _ = tx.unbounded_send(());
        }
    })
    .inspect_err(|err| log::warn!("settings are not watched: {err}"))
    .ok()?;
    if let Err(err) = watcher.watch(dir, RecursiveMode::NonRecursive) {
        log::warn!("settings are not watched: {err}");
        return None;
    }
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        while rx.next().await.is_some() {
            // Coalesce a burst of events from one save.
            while rx.try_recv().is_ok() {}
            cx.update(reload);
        }
    })
    .detach();
    Some(watcher)
}

/// Reads the file again and, when it differs from what Margin holds, replaces the settings so
/// observers of the store apply them.
pub fn reload(cx: &mut App) {
    let Some(store) = cx.try_global::<SettingsStore>() else {
        return;
    };
    // A file that does not parse (mid-write, or a typo) changes nothing.
    let Ok(fresh) = Settings::read(&store.dir) else {
        return;
    };
    if fresh != store.settings {
        cx.global_mut::<SettingsStore>().settings = fresh;
    }
}

/// The current settings, or the defaults before [`init`].
pub fn get(cx: &App) -> Settings {
    cx.try_global::<SettingsStore>()
        .map(|s| s.settings.clone())
        .unwrap_or_default()
}

/// Changes the settings and saves them at once. Observers of [`SettingsStore`] run after.
pub fn update(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    if !cx.has_global::<SettingsStore>() {
        return;
    }
    let store = cx.global_mut::<SettingsStore>();
    // Start from the file when it reads, so an edit the watcher has not delivered yet survives.
    let base = Settings::read(&store.dir).unwrap_or_else(|_| store.settings.clone());
    let mut next = base.clone();
    change(&mut next);
    if next == store.settings && next == base {
        return;
    }
    if let Err(err) = next.save(&store.dir) {
        log::warn!("cannot save the settings: {err:#}");
    }
    store.settings = next;
}

/// The data folder the settings live in, when the store is installed.
pub fn dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<SettingsStore>().map(|s| s.dir.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pi_offer_flag_defaults_to_false_and_round_trips() {
        assert!(!Settings::default().pi_setup_offered);
        assert!(
            !Settings::default()
                .to_map()
                .contains_key("pi_setup_offered")
        );
        let mut map = Map::new();
        map.insert("pi_setup_offered".into(), Value::Bool(true));
        map.insert("other".into(), Value::from(1));
        let settings = Settings::from_map(map);
        assert!(settings.pi_setup_offered);
        let back = settings.to_map();
        assert_eq!(back.get("pi_setup_offered"), Some(&Value::Bool(true)));
        assert_eq!(back.get("other"), Some(&Value::from(1)));
    }

    #[test]
    fn update_automatically_defaults_to_true_and_round_trips() {
        assert!(Settings::default().update_automatically);
        assert!(
            !Settings::default()
                .to_map()
                .contains_key("update_automatically")
        );
        let mut map = Map::new();
        map.insert("update_automatically".into(), Value::Bool(false));
        let settings = Settings::from_map(map);
        assert!(!settings.update_automatically);
        assert_eq!(
            settings.to_map().get("update_automatically"),
            Some(&Value::Bool(false))
        );
    }

    #[test]
    fn a_bad_update_automatically_value_costs_only_that_field() {
        let mut map = Map::new();
        map.insert("update_automatically".into(), Value::from("no"));
        map.insert("theme".into(), Value::from("dark"));
        let settings = Settings::from_map(map);
        assert!(settings.update_automatically);
        assert_eq!(settings.theme, ThemeChoice::Dark);
    }

    #[test]
    fn a_catalog_url_in_the_settings_is_the_only_address() {
        let defaults = || vec!["https://default.test/index.json".to_string()];
        let mut settings = Settings::default();
        assert_eq!(settings.catalog_urls_or(defaults), defaults());
        settings.catalog_url = Some("  ".into());
        assert_eq!(settings.catalog_urls_or(defaults), defaults());
        settings.catalog_url = Some(" file:///my/index.json ".into());
        assert_eq!(
            settings.catalog_urls_or(|| vec!["the defaults are not read".to_string()]),
            vec!["file:///my/index.json".to_string()]
        );
    }

    #[test]
    fn round_trips_and_keeps_unknown_keys() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(Settings::load(dir.path()), Settings::default());
        std::fs::write(
            Settings::path(dir.path()),
            br#"{ "zoom": 1.25, "default_agent": "codex", "future": { "a": [1, 2] } }"#,
        )?;
        let mut settings = Settings::load(dir.path());
        assert_eq!(settings.default_agent.as_deref(), Some("codex"));
        settings.theme = ThemeChoice::Dark;
        settings.text_size = 18.;
        settings.accent = AccentChoice::Purple;
        settings.chat_side = ChatSide::Left;
        settings.save(dir.path())?;
        let raw: Value = serde_json::from_slice(&std::fs::read(Settings::path(dir.path()))?)?;
        assert_eq!(raw["zoom"], Value::from(1.25));
        assert_eq!(raw["future"]["a"][1], Value::from(2));
        assert_eq!(raw["theme"], Value::from("dark"));
        assert_eq!(raw["chat_side"], Value::from("left"));
        assert_eq!(raw["accent"], Value::from("purple"));
        assert_eq!(Settings::load(dir.path()), settings);
        Ok(())
    }

    #[test]
    fn keys_added_on_disk_after_reading_survive_a_save() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let settings = Settings::load(dir.path());
        std::fs::write(Settings::path(dir.path()), br#"{ "zoom": 1.5 }"#)?;
        settings.save(dir.path())?;
        let raw: Value = serde_json::from_slice(&std::fs::read(Settings::path(dir.path()))?)?;
        assert_eq!(raw["zoom"], Value::from(1.5));
        Ok(())
    }

    #[test]
    fn a_file_that_does_not_parse_is_backed_up_before_a_save() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(Settings::path(dir.path()), b"{ \"zoom\": 1.5, oops")?;
        assert!(Settings::read(dir.path()).is_err());
        Settings::default().save(dir.path())?;
        let backup = std::fs::read(dir.path().join("settings.json.bak"))?;
        assert_eq!(backup, b"{ \"zoom\": 1.5, oops");
        assert!(Settings::read(dir.path()).is_ok());
        Ok(())
    }

    #[test]
    fn a_bad_value_costs_only_its_own_field() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            Settings::path(dir.path()),
            br#"{ "theme": "blue", "default_agent": "codex", "text_size": 99 }"#,
        )?;
        let settings = Settings::load(dir.path());
        assert_eq!(settings.theme, ThemeChoice::System);
        assert_eq!(settings.default_agent.as_deref(), Some("codex"));
        assert_eq!(settings.text_size(), TEXT_SIZE_MAX);
        std::fs::write(Settings::path(dir.path()), b"{")?;
        assert_eq!(Settings::load(dir.path()), Settings::default());
        Ok(())
    }
}
