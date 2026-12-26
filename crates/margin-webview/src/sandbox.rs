//! WebKit's web process sandbox: what it needs, and a check that it can start.
//!
//! WebKitGTK runs every web process inside bubblewrap (`webkit_web_context_set_sandbox_enabled`).
//! The launcher (`BubblewrapLauncher.cpp`) starts `BWRAP_EXECUTABLE`, a path fixed when the
//! distribution built WebKit, with `--unshare-uts --unshare-pid --unshare-ipc`, a read-only `/etc`,
//! `/usr` and `/lib`, a new `/dev`, `/proc` and `/tmp`, and no home folder. `bwrap` makes the user
//! namespace for those itself when it is not setuid, so a system that blocks unprivileged user
//! namespaces cannot start the web process. The probe runs `bwrap` with the same kind of flags.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Stdio};

use margin_webview_protocol::hint::{SandboxReason, Sysctls, UsernsCause, userns_cause};

/// Where WebKit looks for bubblewrap when it cannot be read from the library.
const DEFAULT_BWRAP: &str = "/usr/bin/bwrap";

/// The path of `bwrap` baked into the loaded WebKitGTK library, or the usual one.
pub fn bwrap_path() -> String {
    baked_in_path().unwrap_or_else(|| DEFAULT_BWRAP.to_string())
}

/// The string `.../bwrap` in `libwebkit2gtk-4.1`, which `BWRAP_EXECUTABLE` compiles to.
fn baked_in_path() -> Option<String> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    let library = maps
        .lines()
        .filter_map(|line| line.split_whitespace().nth(5))
        .find(|path| path.contains("libwebkit2gtk-4.1.so"))?;
    let bytes = std::fs::read(library).ok()?;
    let needle = b"/bwrap\0";
    let mut from = 0;
    while from < bytes.len() {
        // SAFETY: both pointers and lengths describe live byte slices.
        let hit = unsafe {
            libc::memmem(
                bytes[from..].as_ptr().cast(),
                bytes.len() - from,
                needle.as_ptr().cast(),
                needle.len(),
            )
        };
        if hit.is_null() {
            return None;
        }
        let end = hit as usize - bytes.as_ptr() as usize + needle.len() - 1;
        let start = bytes[..end]
            .iter()
            .rposition(|b| !(b.is_ascii_alphanumeric() || b"/_.-+".contains(b)))
            .map_or(0, |i| i + 1);
        if bytes.get(start) == Some(&b'/') && end - start > "/bwrap".len() {
            return String::from_utf8(bytes[start..end].to_vec()).ok();
        }
        from = end;
    }
    None
}

/// Whether the sandbox can start here: `bwrap` at WebKit's path runs a program with the
/// namespaces WebKit asks for.
pub fn check() -> Result<(), SandboxReason> {
    let path = bwrap_path();
    if !Path::new(&path).exists() {
        return Err(SandboxReason::BubblewrapMissing { path });
    }
    let program = ["/usr/bin/true", "/bin/true"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .unwrap_or("/usr/bin/true");
    let output = Command::new(&path)
        .args([
            "--die-with-parent",
            "--unshare-uts",
            "--unshare-pid",
            "--unshare-ipc",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
        ])
        .arg(OsStr::new(program))
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            eprintln!(
                "margin-webview: bwrap failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
            Err(SandboxReason::UserNamespaces(
                userns_cause(&Sysctls::read()),
            ))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(SandboxReason::BubblewrapMissing { path })
        }
        Err(err) => {
            eprintln!("margin-webview: cannot run {path}: {err}");
            Err(SandboxReason::UserNamespaces(UsernsCause::Unknown))
        }
    }
}
