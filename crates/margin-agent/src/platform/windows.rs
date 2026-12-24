//! Windows back end: `%APPDATA%\Margin`, PATHEXT lookup, and a named pipe that only the current
//! user can open.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::core::w;

use super::random_hex;

/// A connection the server accepted.
pub type Accepted = NamedPipeServer;
/// A connection a client opened.
pub type Connected = NamedPipeClient;

/// The default data folder when `MARGIN_DATA_DIR` is not set.
pub fn default_data_dir() -> anyhow::Result<PathBuf> {
    let appdata = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("APPDATA is not set"))?;
    Ok(PathBuf::from(appdata).join("Margin"))
}

/// Whether `command` names a path, as opposed to a program to look up on `PATH`.
pub fn is_path_like(command: &str) -> bool {
    command.contains(['/', '\\']) || Path::new(command).is_absolute()
}

/// Whether `path` is a file Windows would run: it exists and has an extension from PATHEXT.
pub fn is_executable(path: &Path) -> bool {
    path.is_file() && has_runnable_extension(path, &path_ext())
}

/// The files that `dir` may hold for the program `name`: the name as given when it already has
/// a PATHEXT extension, then the name with each PATHEXT extension added.
pub fn program_candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    program_candidates_with(dir, name, &path_ext())
}

pub(crate) fn program_candidates_with(dir: &Path, name: &str, exts: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let plain = dir.join(name);
    if has_runnable_extension(&plain, exts) {
        out.push(plain);
    }
    for ext in exts {
        out.push(dir.join(format!("{name}{ext}")));
    }
    out
}

fn has_runnable_extension(path: &Path, exts: &[String]) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|e| {
        exts.iter()
            .any(|x| x.eq_ignore_ascii_case(&format!(".{e}")))
    })
}

/// PATHEXT as a list of lower-case extensions with a dot. The default list when it is not set.
fn path_ext() -> Vec<String> {
    parse_path_ext(std::env::var_os("PATHEXT").as_deref())
}

pub(crate) fn parse_path_ext(value: Option<&OsStr>) -> Vec<String> {
    let text = value
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    text.split(';')
        .filter(|e| e.starts_with('.') && e.len() > 1)
        .map(|e| e.to_ascii_lowercase())
        .collect()
}

/// How to start `program`. An npm `.cmd` shim that names a `node` script is replaced by `node`
/// and that script, which skips `cmd.exe` and its quoting. Any other `.cmd` or `.bat` file stays
/// as it is, and std's `Command` escapes the arguments for it (and refuses ones it cannot).
pub fn launch_command(
    program: PathBuf,
    args: Vec<String>,
    path_var: Option<&OsStr>,
) -> (PathBuf, Vec<String>) {
    match node_script_of_shim(&program, path_var) {
        Some((node, script)) => {
            let mut all = vec![script.to_string_lossy().into_owned()];
            all.extend(args);
            (node, all)
        }
        None => (program, args),
    }
}

fn node_script_of_shim(program: &Path, path_var: Option<&OsStr>) -> Option<(PathBuf, PathBuf)> {
    let ext = program.extension()?.to_str()?.to_ascii_lowercase();
    if ext != "cmd" && ext != "bat" {
        return None;
    }
    let dir = program.parent()?;
    let text = std::fs::read_to_string(program).ok()?;
    let relative = crate::cmd_shim::script_of_shim(&text)?;
    let script = dir.join(relative);
    if !script.is_file() {
        return None;
    }
    // The shim prefers a node.exe beside it, then node on PATH.
    let local = dir.join("node.exe");
    let node = if local.is_file() {
        local
    } else {
        crate::registry::find_program("node", path_var)?
    };
    Some((node, script))
}

/// The pipe name and a flag for the instance the next client connects to.
pub struct Listener {
    name: PathBuf,
    next: Option<NamedPipeServer>,
}

/// A named pipe needs no clean up: Windows removes it with its last handle.
pub struct Cleanup;

impl Listener {
    /// Listen on a new pipe named `\\.\pipe\margin-mcp-<random>`, open to this user only.
    pub fn bind() -> anyhow::Result<Self> {
        let name = PathBuf::from(format!(r"\\.\pipe\margin-mcp-{}", random_hex(8)?));
        let first = create_instance(name.as_os_str(), true)?;
        Ok(Self {
            name,
            next: Some(first),
        })
    }

    /// Where clients connect.
    pub fn address(&self) -> &Path {
        &self.name
    }

    pub fn cleanup(&self) -> Cleanup {
        Cleanup
    }

    /// The next connection. The pipe's access list already limits it to this user, so every
    /// connection is accepted.
    pub async fn accept(&mut self) -> io::Result<Option<Accepted>> {
        let server = match self.next.take() {
            Some(server) => server,
            None => create_instance(self.name.as_os_str(), false)?,
        };
        server.connect().await?;
        self.next = Some(create_instance(self.name.as_os_str(), false)?);
        Ok(Some(server))
    }
}

/// Connect to a listener's address.
pub async fn connect(address: &Path) -> io::Result<Connected> {
    ClientOptions::new().open(address)
}

/// Create one instance of the pipe. `first` makes creation fail when the name is taken, so a
/// second listener cannot stand in for the first.
pub fn create_instance(name: &OsStr, first: bool) -> io::Result<NamedPipeServer> {
    let guard = OwnerOnly::new()?;
    let mut attrs = guard.attributes();
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true);
    // SAFETY: `attrs` points at a security descriptor that `guard` keeps alive for the call.
    unsafe {
        options.create_with_security_attributes_raw(
            name,
            (&mut attrs as *mut SECURITY_ATTRIBUTES).cast(),
        )
    }
}

/// A security descriptor that grants access to the owner of the object only.
pub struct OwnerOnly {
    descriptor: PSECURITY_DESCRIPTOR,
}

impl OwnerOnly {
    pub fn new() -> io::Result<Self> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // "D:P" is a protected DACL with one entry: all access for the owner (OW).
        // SAFETY: the string is a valid SDDL literal and `descriptor` is a valid out pointer.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;GA;;;OW)"),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Self { descriptor })
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for OwnerOnly {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from ConvertStringSecurityDescriptorToSecurityDescriptorW,
        // which allocates it with LocalAlloc.
        unsafe {
            LocalFree(Some(HLOCAL(self.descriptor.0)));
        }
    }
}

/// Windows has no mode bits to check. The pipe's access list is the privacy.
pub fn address_is_private(_address: &Path) -> bool {
    true
}

/// A folder under the person's profile is already closed to other users by the ACL it
/// inherits, so there is nothing to change.
pub fn restrict_to_owner(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// The person's home folder, `%USERPROFILE%`.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn pathext_is_lower_cased_and_has_a_default() {
        assert_eq!(parse_path_ext(None), [".com", ".exe", ".bat", ".cmd"]);
        assert_eq!(
            parse_path_ext(Some(OsStr::new(".EXE;.CMD;;.PS1;bad"))),
            [".exe", ".cmd", ".ps1"]
        );
    }

    #[test]
    fn a_bare_name_tries_every_extension_in_order() {
        let exts = parse_path_ext(None);
        let got = program_candidates_with(Path::new(r"C:\bin"), "claude", &exts);
        assert_eq!(got[0], Path::new(r"C:\bin\claude.com"));
        assert_eq!(got[3], Path::new(r"C:\bin\claude.cmd"));
        assert_eq!(got.len(), 4);
        // A name that already has a PATHEXT extension is tried as given first.
        let got = program_candidates_with(Path::new(r"C:\bin"), "tool.cmd", &exts);
        assert_eq!(got[0], Path::new(r"C:\bin\tool.cmd"));
    }

    #[test]
    fn an_npm_shim_becomes_node_and_its_script() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path();
        std::fs::create_dir_all(bin.join("pkg/bin")).unwrap();
        std::fs::write(bin.join("pkg/bin/cli.js"), "").unwrap();
        std::fs::write(bin.join("node.exe"), "").unwrap();
        let shim = bin.join("agent.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\pkg\\bin\\cli.js\" %*\r\n",
        )
        .unwrap();
        let (program, args) = launch_command(shim.clone(), vec!["--acp".into()], None);
        assert_eq!(program, bin.join("node.exe"));
        assert_eq!(args.len(), 2);
        assert!(args[0].ends_with("cli.js"));
        assert_eq!(args[1], "--acp");
        // A shim whose script is gone, or a plain batch file, stays a `.cmd` start.
        std::fs::remove_file(bin.join("pkg/bin/cli.js")).unwrap();
        assert_eq!(launch_command(shim.clone(), vec![], None).0, shim);
    }

    #[test]
    fn std_quotes_a_cmd_argument_or_refuses_it() {
        let tmp = tempfile::tempdir().unwrap();
        let cmd = tmp.path().join("echo-arg.cmd");
        std::fs::write(&cmd, "@echo off\r\necho [%~1]\r\n").unwrap();
        let result = std::process::Command::new(&cmd)
            .arg("say \"hi\" %PATH%")
            .output();
        match result {
            // std refuses a batch argument it cannot escape.
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::InvalidInput),
            // Otherwise `%PATH%` must come back as typed, not expanded.
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stdout);
                assert!(text.contains("%PATH%"), "expanded: {text}");
            }
        }
    }

    #[tokio::test]
    async fn a_second_listener_on_the_same_name_is_refused() {
        let listener = Listener::bind().unwrap();
        assert!(create_instance(listener.address().as_os_str(), true).is_err());
    }
}
