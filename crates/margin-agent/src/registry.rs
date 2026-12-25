//! The known ACP agents, how to start each one, and which are installed.
//!
//! Built-in agents (checked 2026-12-21):
//!
//! | Id | Command |
//! |---|---|
//! | `claude-code` | `claude-agent-acp`, or `npx -y @agentclientprotocol/claude-agent-acp` when `claude` is installed |
//! | `codex` | `codex-acp`, or `npx -y @agentclientprotocol/codex-acp` when `codex` is installed |
//! | `gemini` | `gemini --acp` |
//! | `opencode` | `opencode acp` |
//! | `goose` | `goose acp` |
//! | `pi` | Margin's launcher in `<support dir>/pi/`, added by the app (see [`crate::pi`]) |
//!
//! Codex and Claude Code run through `npx -y <package>` when their `codex-acp` or
//! `claude-agent-acp` adapter is not installed. The resolved launch then names the package, so
//! the pool allows the download five minutes and repairs a download that was broken off.
//!
//! Extra agents come from `agents.json` in the data folder: a JSON array of
//! `{ "id", "name", "command", "args"?, "env"?, "multi_session"? }`. An extra
//! agent with the id of a built-in one replaces it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One way to start an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    /// Program name (looked up on `PATH`) or absolute path.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Programs that must also be on `PATH` for this launch to count as
    /// installed, for example `claude` for the npx-run adapter.
    #[serde(default)]
    pub requires: Vec<String>,
}

/// A known agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpec {
    pub id: String,
    pub name: String,
    /// Launch options, in order of preference.
    pub launches: Vec<Launch>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Whether one process can serve several sessions. ACP allows it; set
    /// this to false for an agent that misbehaves with more than one.
    #[serde(default = "yes")]
    pub multi_session: bool,
    /// Whether the agent reads the session's MCP socket and token from its environment
    /// (`MARGIN_MCP_SOCKET`, `MARGIN_MCP_TOKEN`) instead of from `session/new`. Margin starts
    /// such an agent with them, one process per chat.
    #[serde(default)]
    pub mcp_env: bool,
}

fn yes() -> bool {
    true
}

/// A resolved launch: the absolute program and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// The npm package when the launch goes through `npx`, without a version. The pool gives
    /// such a start more time, because npx may have to download the package, and repairs a
    /// download that was broken off (see [`crate::npx`]).
    pub npx_package: Option<String>,
}

/// An agent and whether it is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedAgent {
    pub spec: AgentSpec,
    /// How it would start, or `None` when it is not installed.
    pub launch: Option<ResolvedLaunch>,
}

impl AgentSpec {
    fn builtin(id: &str, name: &str, launches: Vec<Launch>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            launches,
            env: BTreeMap::new(),
            multi_session: true,
            mcp_env: false,
        }
    }

    /// The first launch whose program and requirements are found on `path_var`.
    pub fn resolve_with(&self, path_var: Option<&std::ffi::OsStr>) -> Option<ResolvedLaunch> {
        self.launches.iter().find_map(|launch| {
            let program = find_program(&launch.command, path_var)?;
            let (program, args) =
                crate::platform::launch_command(program, launch.args.clone(), path_var);
            if launch
                .requires
                .iter()
                .any(|r| find_program(r, path_var).is_none())
            {
                return None;
            }
            // Decided from the chosen launch, not the resolved program: on Windows `npx.cmd`
            // becomes `node.exe <script>`.
            let npx_package = (launch.command == "npx")
                .then(|| crate::npx::package_of(&launch.args))
                .flatten();
            Some(ResolvedLaunch {
                program,
                args,
                env: self.env.clone(),
                npx_package,
            })
        })
    }

    /// [`Self::resolve_with`] using this process's `PATH`.
    pub fn resolve(&self) -> Option<ResolvedLaunch> {
        self.resolve_with(std::env::var_os("PATH").as_deref())
    }
}

fn launch(command: &str, args: &[&str], requires: &[&str]) -> Launch {
    Launch {
        command: command.into(),
        args: args.iter().map(|s| s.to_string()).collect(),
        requires: requires.iter().map(|s| s.to_string()).collect(),
    }
}

/// The built-in agents.
pub fn builtin_agents() -> Vec<AgentSpec> {
    vec![
        AgentSpec::builtin(
            "claude-code",
            "Claude Code",
            vec![
                launch("claude-agent-acp", &[], &[]),
                launch(
                    "npx",
                    &["-y", "@agentclientprotocol/claude-agent-acp"],
                    &["claude"],
                ),
            ],
        ),
        AgentSpec::builtin(
            "codex",
            "Codex",
            vec![
                launch("codex-acp", &[], &[]),
                launch("npx", &["-y", "@agentclientprotocol/codex-acp"], &["codex"]),
            ],
        ),
        AgentSpec::builtin(
            "gemini",
            "Gemini CLI",
            vec![launch("gemini", &["--acp"], &[])],
        ),
        AgentSpec::builtin(
            "opencode",
            "OpenCode",
            vec![launch("opencode", &["acp"], &[])],
        ),
        AgentSpec::builtin("goose", "Goose", vec![launch("goose", &["acp"], &[])]),
        AgentSpec::builtin(
            "copilot",
            "GitHub Copilot",
            vec![launch("copilot", &["--acp", "--stdio"], &[])],
        ),
        AgentSpec::builtin(
            "hermes",
            "Hermes",
            // `hermes acp` is the documented command; older installs lack the `hermes-acp` launcher.
            vec![
                launch("hermes", &["acp"], &[]),
                launch("hermes-acp", &[], &[]),
            ],
        ),
        // The bridge needs a running OpenClaw gateway, which `openclaw acp` connects to.
        AgentSpec::builtin(
            "openclaw",
            "OpenClaw",
            vec![launch("openclaw", &["acp"], &[])],
        ),
    ]
}

/// The agents Margin knows: built-ins plus extras.
#[derive(Debug, Clone)]
pub struct Registry {
    agents: Vec<AgentSpec>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            agents: builtin_agents(),
        }
    }
}

/// An entry in `agents.json`.
#[derive(Debug, Clone, Deserialize)]
struct ConfigAgent {
    id: String,
    name: Option<String>,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default = "yes")]
    multi_session: bool,
}

impl Registry {
    /// Built-ins plus the extras in `config` (a missing file is fine).
    pub fn load(config: &Path) -> anyhow::Result<Self> {
        Self::default().with_config(config)
    }

    /// This registry plus the extras in `config` (a missing file is fine). An extra replaces an
    /// agent with the same id.
    pub fn with_config(mut self, config: &Path) -> anyhow::Result<Self> {
        match std::fs::read(config) {
            Ok(bytes) => {
                let extras: Vec<ConfigAgent> = serde_json::from_slice(&bytes)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", config.display()))?;
                for extra in extras {
                    self.add(AgentSpec {
                        name: extra.name.unwrap_or_else(|| extra.id.clone()),
                        id: extra.id,
                        launches: vec![Launch {
                            command: extra.command,
                            args: extra.args,
                            requires: Vec::new(),
                        }],
                        env: extra.env,
                        multi_session: extra.multi_session,
                        mcp_env: false,
                    });
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(self)
    }

    /// Add an agent, replacing one with the same id.
    pub fn add(&mut self, spec: AgentSpec) {
        if let Some(existing) = self.agents.iter_mut().find(|a| a.id == spec.id) {
            *existing = spec;
        } else {
            self.agents.push(spec);
        }
    }

    pub fn get(&self, id: &str) -> Option<&AgentSpec> {
        self.agents.iter().find(|a| a.id == id)
    }

    pub fn agents(&self) -> &[AgentSpec] {
        &self.agents
    }

    /// Every agent with its install state.
    pub fn detect(&self) -> Vec<DetectedAgent> {
        self.agents
            .iter()
            .map(|spec| DetectedAgent {
                spec: spec.clone(),
                launch: spec.resolve(),
            })
            .collect()
    }
}

/// Find `command` on `path_var`, or accept it as is when it is a path to an executable file.
/// On Windows a name without an extension also matches each extension in PATHEXT.
pub fn find_program(command: &str, path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    use crate::platform::{is_executable, is_path_like, program_candidates};
    if is_path_like(command) {
        let dir = Path::new(command).parent().unwrap_or_else(|| Path::new(""));
        let name = Path::new(command).file_name()?.to_str()?;
        return program_candidates(dir, name)
            .into_iter()
            .find(|p| is_executable(p));
    }
    std::env::split_paths(path_var?)
        .flat_map(|dir| program_candidates(&dir, command))
        .find(|p| is_executable(p))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The file name of a program on this system: `.exe` on Windows.
    fn exe_name(name: &str) -> String {
        if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    }

    fn exe(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(exe_name(name));
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn detection_follows_path_and_requirements() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().as_os_str();
        let reg = Registry::default();
        let claude = reg.get("claude-code").unwrap();
        assert!(claude.resolve_with(Some(path)).is_none());
        // npx alone is not enough: the npx launch requires `claude`.
        exe(tmp.path(), "npx");
        assert!(claude.resolve_with(Some(path)).is_none());
        exe(tmp.path(), "claude");
        let l = claude.resolve_with(Some(path)).unwrap();
        assert_eq!(l.program, tmp.path().join(exe_name("npx")));
        assert_eq!(l.args, ["-y", "@agentclientprotocol/claude-agent-acp"]);
        assert_eq!(
            l.npx_package.as_deref(),
            Some("@agentclientprotocol/claude-agent-acp")
        );
        // A direct adapter install wins.
        exe(tmp.path(), "claude-agent-acp");
        let l = claude.resolve_with(Some(path)).unwrap();
        assert_eq!(l.program, tmp.path().join(exe_name("claude-agent-acp")));
        assert!(l.args.is_empty());
        assert_eq!(l.npx_package, None);
    }

    #[test]
    fn config_adds_and_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("agents.json");
        let echo = exe(tmp.path(), "echo");
        assert_eq!(Registry::load(&cfg).unwrap().agents().len(), 8);
        let command = serde_json::to_string(&echo.to_string_lossy()).unwrap();
        std::fs::write(
            &cfg,
            format!(
                r#"[{{"id": "mine", "command": {command}, "args": ["acp"]}},
                    {{"id": "gemini", "name": "Gemini dev", "command": {command}}}]"#
            ),
        )
        .unwrap();
        let reg = Registry::load(&cfg).unwrap();
        assert_eq!(reg.agents().len(), 9);
        assert_eq!(reg.get("gemini").unwrap().name, "Gemini dev");
        let mine = reg.get("mine").unwrap().resolve().unwrap();
        assert_eq!(mine.program, echo);
        assert_eq!(mine.args, ["acp"]);
    }
}
