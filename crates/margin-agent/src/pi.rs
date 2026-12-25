//! Pi, the coding agent Margin installs into its own folder.
//!
//! Everything lives under `<support dir>/pi/`, so Margin never reads or writes `~/.pi/agent/`:
//!
//! ```text
//! pi/
//!   pi/pi            the unpacked Pi release (a bun executable)
//!   pi-acp.mjs       the vendored ACP adapter, run as `BUN_BE_BUN=1 pi pi-acp.mjs`
//!   pi-wrapper.sh    starts Pi without `BUN_BE_BUN`, which pi-acp would otherwise leak into it
//!   launch.sh        what Margin starts: pi-acp with Pi's agent dir and wrapper set
//!   agent/           Pi's agent dir (`PI_CODING_AGENT_DIR`): mcp.json, APPEND_SYSTEM.md, auth
//! ```
//!
//! pi-acp ignores the `mcpServers` of `session/new`, so Margin's MCP server reaches Pi through
//! `agent/mcp.json`. Its `margin` entry runs the shim without a socket argument and copies
//! `MARGIN_MCP_SOCKET` and `MARGIN_MCP_TOKEN` from Pi's environment. Margin starts one Pi process
//! per chat with those two variables set ([`crate::registry::AgentSpec::mcp_env`]), so the socket
//! and token are per chat and never appear on a command line.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde_json::{Value, json};

use crate::data_dir::write_atomic;
use crate::mcp::{SERVER_NAME, SOCKET_ENV, ShimCommand, TOKEN_ENV};
use crate::registry::{AgentSpec, Launch};

/// The pinned Pi release.
pub const PI_VERSION: &str = "1.12.0";

/// Where the pinned release is downloaded from.
pub const PI_RELEASE_URL: &str = "https://github.com/earendil-works/pi/releases/download/v1.12.0";

/// One archive of the pinned release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PiArchive {
    pub file: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

impl PiArchive {
    pub fn url(&self) -> String {
        format!("{PI_RELEASE_URL}/{}", self.file)
    }
}

/// The Apple silicon archive. Margin targets Apple silicon.
pub const PI_ARCHIVE_ARM64: PiArchive = PiArchive {
    file: "pi-darwin-arm64.tar.gz",
    bytes: 48_242_670,
    sha256: "fbf4a8baf545d3f020c75f69bc4a4222ccad5c30a526c17d54716d7c7069f208",
};

/// The Intel archive. Pinned, not run.
pub const PI_ARCHIVE_X64: PiArchive = PiArchive {
    file: "pi-darwin-x64.tar.gz",
    bytes: 50_749_610,
    sha256: "9f80ba641a765dbc97279397f41b635e0a2888094fca70031c132852756e6bcb",
};

/// The Linux x86_64 archive. Margin's Linux build targets x86_64 only.
pub const PI_ARCHIVE_LINUX_X64: PiArchive = PiArchive {
    file: "pi-linux-x64.tar.gz",
    bytes: 59_087_655,
    sha256: "993e539ef8b49a0b90e6ea2bf343521af1f340917e4bbeef66c30b71711a0966",
};

/// The archive for the system and CPU this build runs on.
pub fn pi_archive() -> PiArchive {
    if cfg!(target_os = "linux") {
        PI_ARCHIVE_LINUX_X64
    } else if cfg!(target_arch = "aarch64") {
        PI_ARCHIVE_ARM64
    } else {
        PI_ARCHIVE_X64
    }
}

/// The vendored pi-acp adapter, built by `scripts/vendor-pi-acp.sh`.
// core-names: allow the agent launcher's own file names
const PI_ACP: &str = include_str!("../../../vendor/pi-acp/pi-acp.mjs");
// core-names: end

/// What Pi is told about the open document.
const APPEND_SYSTEM: &str = "\
You are running inside Margin, an editor. The person has one file open and is chatting with you \
about it. The `mcp__margin__*` tools read and edit that open document inside the editor.

- To read or change the open document, use the `mcp__margin__*` tools. Do not use `read`, `edit`, \
`write` or `bash` on that file: the editor would not see the change as one step the person can undo.
- Make the smallest edit that does the job.
";

/// Margin's Pi folder and the paths in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiHome {
    root: PathBuf,
}

impl PiHome {
    /// The Pi folder of the support dir `support`.
    pub fn new(support: &Path) -> Self {
        Self {
            root: support.join("pi"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder the Pi archive unpacks to, which holds `pi`, its docs and its native libraries.
    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("pi")
    }

    /// The Pi executable.
    pub fn pi_binary(&self) -> PathBuf {
        self.runtime_dir().join("pi")
    }

    pub fn pi_acp(&self) -> PathBuf {
        // core-names: allow the agent launcher's own file names
        self.root.join("pi-acp.mjs")
        // core-names: end
    }

    pub fn wrapper(&self) -> PathBuf {
        // core-names: allow the agent launcher's own file names
        self.root.join("pi-wrapper.sh")
        // core-names: end
    }

    /// The script Margin starts. It exists only once Pi is installed and connected.
    pub fn launcher(&self) -> PathBuf {
        // core-names: allow the agent launcher's own file names
        self.root.join("launch.sh")
        // core-names: end
    }

    /// Pi's agent dir, `PI_CODING_AGENT_DIR`.
    pub fn agent_dir(&self) -> PathBuf {
        self.root.join("agent")
    }

    pub fn mcp_config(&self) -> PathBuf {
        // core-names: allow the agent launcher's own file names
        self.agent_dir().join("mcp.json")
        // core-names: end
    }

    /// Whether the Pi executable is unpacked.
    pub fn has_pi(&self) -> bool {
        is_executable(&self.pi_binary())
    }

    /// The agent entry for the registry: one launch of the launcher, one process per chat, and
    /// the chat's MCP socket and token in its environment.
    pub fn spec(&self) -> AgentSpec {
        AgentSpec {
            id: "pi".into(),
            name: "Pi".into(),
            launches: vec![Launch {
                command: self.launcher().to_string_lossy().into_owned(),
                args: Vec::new(),
                // Detection needs Pi itself as well as the launcher.
                requires: vec![self.pi_binary().to_string_lossy().into_owned()],
            }],
            env: Default::default(),
            multi_session: false,
            mcp_env: true,
        }
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Windows has no execute bit. Pi is not offered there, so the check is only that the file exists.
#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Mark `path` executable (mode 0755). Windows has no such bit.
#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// `value` as one word of a POSIX shell script.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// The text of the wrapper pi-acp starts instead of `pi`. pi-acp passes its own environment on,
/// including the `BUN_BE_BUN=1` that makes the Pi executable run pi-acp, so the wrapper clears it.
pub fn wrapper_script(home: &PiHome) -> String {
    format!(
        "#!/bin/sh\nunset BUN_BE_BUN\nexec {} \"$@\"\n",
        sh_quote(&home.pi_binary().to_string_lossy())
    )
}

/// The text of the launcher. It holds paths and no secret: the MCP token is in the environment
/// Margin gives the process. `PI_SKIP_VERSION_CHECK` is set because Margin pins its own Pi, so
/// pi-acp's npm check and its `npm i -g` advice do not apply.
pub fn launcher_script(home: &PiHome) -> String {
    format!(
        "#!/bin/sh\n\
         export BUN_BE_BUN=1\n\
         export PI_ACP_PI_COMMAND={}\n\
         export PI_CODING_AGENT_DIR={}\n\
         export PI_SKIP_VERSION_CHECK=1\n\
         exec {} {}\n",
        sh_quote(&home.wrapper().to_string_lossy()),
        sh_quote(&home.agent_dir().to_string_lossy()),
        sh_quote(&home.pi_binary().to_string_lossy()),
        sh_quote(&home.pi_acp().to_string_lossy()),
    )
}

/// The `margin` entry of `mcp.json`. The shim gets no socket argument, so it reads
/// `MARGIN_MCP_SOCKET`. Pi expands `${VAR}` in `env` values from its own environment.
fn mcp_entry(shim: &ShimCommand) -> Value {
    json!({
        "command": shim.program.to_string_lossy(),
        "args": shim.args,
        "env": {
            TOKEN_ENV: format!("${{{TOKEN_ENV}}}"),
            SOCKET_ENV: format!("${{{SOCKET_ENV}}}"),
        },
        // Only direct tools make Pi's first prompt wait for the server to connect.
        "exposure": "direct",
    })
}

/// `existing` (the text of `mcp.json`, or empty) with the `margin` server set and every other
/// entry kept.
fn merged_mcp_config(existing: &str, shim: &ShimCommand) -> anyhow::Result<String> {
    let mut config: Value = if existing.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(existing).context("mcp.json is not valid JSON")?
    };
    let root = config
        .as_object_mut()
        .context("mcp.json is not a JSON object")?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("mcpServers in mcp.json is not an object")?;
    servers.insert(SERVER_NAME.into(), mcp_entry(shim));
    let mut text = serde_json::to_string_pretty(&config)?;
    text.push('\n');
    Ok(text)
}

/// Write `bytes` to `path` unless it holds them already. `executable` sets mode 0755.
fn write_if_changed(path: &Path, bytes: &[u8], executable: bool) -> anyhow::Result<()> {
    let current = std::fs::read(path).ok();
    if current.as_deref() != Some(bytes) {
        write_atomic(path, bytes).with_context(|| format!("writing {}", path.display()))?;
    }
    if executable {
        make_executable(path).with_context(|| format!("making {} executable", path.display()))?;
    }
    Ok(())
}

/// Write the files Margin owns in the Pi folder: pi-acp, the wrapper, `agent/mcp.json` and
/// `agent/APPEND_SYSTEM.md`. Safe to call on every start. Only the `margin` entry of `mcp.json`
/// is Margin's. The launcher is rewritten only when it exists, so an older setup picks up new
/// exports. It is never created here: it marks Pi as set up.
pub fn write_runtime_files(home: &PiHome, shim: &ShimCommand) -> anyhow::Result<()> {
    write_if_changed(&home.pi_acp(), PI_ACP.as_bytes(), false)?;
    write_if_changed(&home.wrapper(), wrapper_script(home).as_bytes(), true)?;
    let existing = match std::fs::read_to_string(home.mcp_config()) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(e).with_context(|| format!("reading {}", home.mcp_config().display()));
        }
    };
    let merged = merged_mcp_config(&existing, shim)?;
    write_if_changed(&home.mcp_config(), merged.as_bytes(), false)?;
    write_if_changed(
        // core-names: allow the agent launcher's own file names
        &home.agent_dir().join("APPEND_SYSTEM.md"),
        // core-names: end
        APPEND_SYSTEM.as_bytes(),
        false,
    )?;
    if home.launcher().exists() {
        write_if_changed(&home.launcher(), launcher_script(home).as_bytes(), true)?;
    }
    Ok(())
}

/// Write the launcher, which makes Pi an installed agent.
pub fn write_launcher(home: &PiHome) -> anyhow::Result<()> {
    write_if_changed(&home.launcher(), launcher_script(home).as_bytes(), true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn shim() -> ShimCommand {
        ShimCommand::new(
            "/Applications/Margin.app/Contents/MacOS/margin",
            vec!["mcp-shim".into()],
        )
    }

    // Pi is not offered on Windows: its launcher is a shell script.
    #[cfg(unix)]
    #[test]
    fn launcher_sets_the_environment_and_holds_no_secret() {
        let home = PiHome::new(Path::new("/Users/a b/Library/Application Support/Margin"));
        let text = launcher_script(&home);
        assert!(text.contains("export BUN_BE_BUN=1\n"));
        assert!(text.contains(
            "export PI_ACP_PI_COMMAND='/Users/a b/Library/Application Support/Margin/pi/pi-wrapper.sh'\n"
        ));
        assert!(text.contains(
            "export PI_CODING_AGENT_DIR='/Users/a b/Library/Application Support/Margin/pi/agent'\n"
        ));
        assert!(text.contains("export PI_SKIP_VERSION_CHECK=1\n"));
        assert!(text.contains("exec '/Users/a b/Library/Application Support/Margin/pi/pi/pi' '"));
        assert!(!text.contains(TOKEN_ENV));
        assert!(!text.to_lowercase().contains("key"));
        // The wrapper clears the variable that would turn Pi into bun.
        assert!(wrapper_script(&home).contains("unset BUN_BE_BUN\n"));
    }

    #[test]
    fn shell_quoting_survives_a_single_quote() {
        assert_eq!(sh_quote("a'b"), r"'a'\''b'");
    }

    #[test]
    fn mcp_entry_passes_socket_and_token_by_environment() {
        let text = merged_mcp_config("", &shim()).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let entry = &v["mcpServers"]["margin"];
        assert_eq!(
            entry["command"],
            "/Applications/Margin.app/Contents/MacOS/margin"
        );
        assert_eq!(entry["args"], json!(["mcp-shim"]));
        assert_eq!(entry["env"]["MARGIN_MCP_TOKEN"], "${MARGIN_MCP_TOKEN}");
        assert_eq!(entry["env"]["MARGIN_MCP_SOCKET"], "${MARGIN_MCP_SOCKET}");
        assert_eq!(entry["exposure"], "direct");
    }

    #[test]
    fn mcp_config_keeps_other_servers_and_fields() {
        let existing = r#"{"autoEnableCodemode": false, "mcpServers": {"mine": {"url": "https://x"}, "margin": {"command": "old"}}}"#;
        let text = merged_mcp_config(existing, &shim()).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["autoEnableCodemode"], false);
        assert_eq!(v["mcpServers"]["mine"]["url"], "https://x");
        assert_eq!(v["mcpServers"]["margin"]["args"], json!(["mcp-shim"]));
        assert!(merged_mcp_config("[1]", &shim()).is_err());
        assert!(merged_mcp_config("{nope", &shim()).is_err());
    }

    #[test]
    fn runtime_files_are_written_once_and_the_launcher_is_not_among_them() {
        let tmp = tempfile::tempdir().unwrap();
        let home = PiHome::new(tmp.path());
        write_runtime_files(&home, &shim()).unwrap();
        write_runtime_files(&home, &shim()).unwrap();
        assert!(home.pi_acp().is_file());
        assert!(
            std::fs::read_to_string(home.pi_acp())
                .unwrap()
                .contains("pi ACP adapter")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(home.wrapper())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o755
            );
        }
        assert!(home.mcp_config().is_file());
        assert!(home.agent_dir().join("APPEND_SYSTEM.md").is_file());
        assert!(!home.launcher().exists());
        write_launcher(&home).unwrap();
        assert!(is_executable(&home.launcher()));
    }

    // Pi is not offered on Windows: its launcher is a shell script.
    #[cfg(unix)]
    #[test]
    fn spec_asks_for_one_process_per_chat_with_the_endpoint_in_its_environment() {
        let spec = PiHome::new(Path::new("/s")).spec();
        assert_eq!(spec.id, "pi");
        assert_eq!(spec.name, "Pi");
        assert!(!spec.multi_session);
        assert!(spec.mcp_env);
        assert_eq!(spec.launches.len(), 1);
        assert_eq!(spec.launches[0].command, "/s/pi/launch.sh");
        assert!(spec.env.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn an_older_launcher_is_rewritten_with_the_version_check_off() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = PiHome::new(dir.path());
        std::fs::create_dir_all(home.launcher().parent().unwrap()).unwrap();
        std::fs::write(home.launcher(), "#!/bin/sh\nexec true\n").unwrap();
        write_runtime_files(&home, &shim()).unwrap();
        let text = std::fs::read_to_string(home.launcher()).unwrap();
        assert!(text.contains("export PI_SKIP_VERSION_CHECK=1\n"));
        let mode = std::fs::metadata(home.launcher())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }

    #[cfg(unix)]
    #[test]
    fn the_launcher_gives_pi_the_version_check_switch() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = PiHome::new(dir.path());
        std::fs::create_dir_all(home.pi_binary().parent().unwrap()).unwrap();
        std::fs::write(
            home.pi_binary(),
            "#!/bin/sh\nprintf %s \"$PI_SKIP_VERSION_CHECK\"\n",
        )
        .unwrap();
        std::fs::set_permissions(home.pi_binary(), std::fs::Permissions::from_mode(0o755)).unwrap();
        write_launcher(&home).unwrap();
        let out = std::process::Command::new(home.launcher())
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "1");
    }

    #[test]
    fn pinned_archive_urls_name_the_release() {
        assert_eq!(
            PI_ARCHIVE_ARM64.url(),
            "https://github.com/earendil-works/pi/releases/download/v1.12.0/pi-darwin-arm64.tar.gz"
        );
        assert_eq!(
            PI_ARCHIVE_LINUX_X64.url(),
            "https://github.com/earendil-works/pi/releases/download/v1.12.0/pi-linux-x64.tar.gz"
        );
        assert!(PI_RELEASE_URL.ends_with(&format!("v{PI_VERSION}")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_takes_the_linux_x64_archive() {
        assert_eq!(pi_archive(), PI_ARCHIVE_LINUX_X64);
    }
}
