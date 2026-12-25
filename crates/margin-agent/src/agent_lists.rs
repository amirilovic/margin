//! What each agent's last session offered: its models, its commands and skills, and whether it
//! takes images. Margin keeps them in `agent-lists.json`, so a new chat shows them at once after
//! a restart without starting the agent.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::data_dir::{DataDir, write_atomic};
use crate::events::{AgentCommand, ModelSelector};

/// The commands an agent reported, and the folder its session ran in. Skills can differ per
/// folder, so the folder says where the list came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedCommands {
    pub folder: String,
    pub list: Vec<AgentCommand>,
}

/// How the models of one agent are stored: a session that offered a choice, or one that did not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SavedModels {
    None,
    List(ModelSelector),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    models: Option<SavedModels>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commands: Option<SavedCommands>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    images: Option<bool>,
}

/// The saved lists of every agent, by registry id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLists {
    #[serde(default)]
    agents: BTreeMap<String, Entry>,
}

impl AgentLists {
    /// Reads the saved lists. A missing or unreadable file gives empty lists.
    pub fn load(data: &DataDir) -> Self {
        let path = data.agent_lists();
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                log::warn!("ignoring {}: {err}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Writes the lists.
    pub fn save(&self, data: &DataDir) -> std::io::Result<()> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        write_atomic(&data.agent_lists(), &bytes)
    }

    /// The models of `agent`'s last session. The outer `None` means it never ran, the inner one
    /// that it ran and offered no model choice.
    pub fn models(&self, agent: &str) -> Option<Option<&ModelSelector>> {
        match self.agents.get(agent)?.models.as_ref()? {
            SavedModels::None => Some(None),
            SavedModels::List(selector) => Some(Some(selector)),
        }
    }

    pub fn commands(&self, agent: &str) -> Option<&SavedCommands> {
        self.agents.get(agent)?.commands.as_ref()
    }

    pub fn images(&self, agent: &str) -> Option<bool> {
        self.agents.get(agent)?.images
    }

    /// Records `models`. An agent that offered none never replaces a list it showed before.
    /// Returns whether anything changed.
    pub fn set_models(&mut self, agent: &str, models: Option<ModelSelector>) -> bool {
        let entry = self.agents.entry(agent.to_string()).or_default();
        let new = match models {
            Some(selector) => SavedModels::List(selector),
            None if matches!(entry.models, Some(SavedModels::List(_))) => return false,
            None => SavedModels::None,
        };
        if entry.models.as_ref() == Some(&new) {
            return false;
        }
        entry.models = Some(new);
        true
    }

    /// Records the commands of a session that ran in `folder`. Returns whether anything changed.
    pub fn set_commands(&mut self, agent: &str, folder: &str, list: Vec<AgentCommand>) -> bool {
        let entry = self.agents.entry(agent.to_string()).or_default();
        let new = SavedCommands {
            folder: folder.to_string(),
            list,
        };
        if entry.commands.as_ref() == Some(&new) {
            return false;
        }
        entry.commands = Some(new);
        true
    }

    /// Returns whether anything changed.
    pub fn set_images(&mut self, agent: &str, images: bool) -> bool {
        let entry = self.agents.entry(agent.to_string()).or_default();
        if entry.images == Some(images) {
            return false;
        }
        entry.images = Some(images);
        true
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::events::ModelOption;

    fn selector(current: &str) -> ModelSelector {
        ModelSelector {
            config_id: "model".into(),
            current: current.into(),
            options: vec![ModelOption {
                id: current.into(),
                name: current.into(),
                description: None,
            }],
        }
    }

    fn command(name: &str) -> AgentCommand {
        AgentCommand {
            name: name.into(),
            description: String::new(),
            hint: None,
        }
    }

    #[test]
    fn lists_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        let mut lists = AgentLists::default();
        assert!(lists.set_models("a", Some(selector("m1"))));
        assert!(lists.set_models("b", None));
        assert!(lists.set_commands("a", "/x", vec![command("review")]));
        assert!(lists.set_images("a", true));
        lists.save(&data).unwrap();
        let back = AgentLists::load(&data);
        assert_eq!(back, lists);
        assert_eq!(back.models("a").unwrap().unwrap().current, "m1");
        assert_eq!(back.models("b"), Some(None));
        assert_eq!(back.models("c"), None);
        assert_eq!(back.commands("a").unwrap().list[0].name, "review");
        assert_eq!(back.images("a"), Some(true));
    }

    #[test]
    fn a_missing_or_corrupt_file_gives_empty_lists() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path());
        assert_eq!(AgentLists::load(&data), AgentLists::default());
        std::fs::write(data.agent_lists(), "{ not json").unwrap();
        assert_eq!(AgentLists::load(&data), AgentLists::default());
    }

    #[test]
    fn no_models_never_replaces_a_list_and_unchanged_values_report_no_change() {
        let mut lists = AgentLists::default();
        assert!(lists.set_models("a", Some(selector("m1"))));
        assert!(!lists.set_models("a", None));
        assert!(!lists.set_models("a", Some(selector("m1"))));
        assert!(lists.set_models("a", Some(selector("m2"))));
        assert_eq!(lists.models("a").unwrap().unwrap().current, "m2");
    }
}
