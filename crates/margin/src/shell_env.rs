//! The person's login-shell environment, for a Margin started from Finder.
//!
//! An app started from Finder or the Dock gets launchd's short `PATH` (`/usr/bin:/bin:...`), so
//! agents installed with Homebrew, npm or cargo are not found. As Zed does, Margin runs the login
//! shell once at start, interactive so that `.zshrc` runs too, prints its environment, and takes
//! it over.

use std::ffi::OsString;
use std::io::Read as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

const MARKER: &str = "_MARGIN_SHELL_ENV_";

/// Variables the shell sets about itself, which say nothing about Margin's environment.
const SKIP: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_"];

/// How long the shell may take before Margin starts without it.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Whether Margin was started from a terminal, which already gave it the shell's environment.
pub fn started_from_terminal() -> bool {
    // SAFETY: isatty only reads the descriptor's state.
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 }
}

/// Reads the login shell's environment and sets it on this process.
///
/// Call it first thing in `main`, before any other thread starts: setting environment
/// variables while another thread reads them is undefined behaviour.
pub fn import_login_shell_env() {
    let started = Instant::now();
    match login_shell_env() {
        Ok(vars) => {
            let count = vars.len();
            for (key, value) in vars {
                // SAFETY: main calls this before it starts any thread.
                unsafe { std::env::set_var(&key, &value) };
            }
            log::info!(
                "took {count} variables from the login shell in {} ms; PATH is {}",
                started.elapsed().as_millis(),
                std::env::var("PATH").unwrap_or_default()
            );
        }
        Err(err) => log::warn!("keeping the environment Margin started with: {err:#}"),
    }
}

/// The variables the login shell exports, minus [`SKIP`].
fn login_shell_env() -> Result<Vec<(OsString, OsString)>> {
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .or_else(passwd_shell)
        .unwrap_or_else(|| "/bin/zsh".into());
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/".into());
    let script = format!("cd ~; printf '%s' '{MARKER}'; /usr/bin/env -0");
    let mut child = Command::new(&shell)
        .args(["-l", "-i", "-c", &script])
        .current_dir(&home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", shell.to_string_lossy()))?;
    let mut stdout = child.stdout.take().context("no stdout from the shell")?;
    // Read on another thread, so a shell that hangs can be stopped after the timeout. The
    // environment is set only after this thread ends.
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            bail!(
                "{} took more than {} s",
                shell.to_string_lossy(),
                TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = reader
        .join()
        .map_err(|_| anyhow::anyhow!("reading the shell's output failed"))?;
    parse(&out)
}

/// The `NUL`-separated `KEY=value` pairs after the marker.
fn parse(out: &[u8]) -> Result<Vec<(OsString, OsString)>> {
    use std::os::unix::ffi::OsStrExt as _;
    let marker = MARKER.as_bytes();
    let start = out
        .windows(marker.len())
        .rposition(|w| w == marker)
        .context("the shell printed no environment")?
        + marker.len();
    let vars: Vec<(OsString, OsString)> = out[start..]
        .split(|b| *b == 0)
        .filter_map(|pair| {
            let eq = pair.iter().position(|b| *b == b'=')?;
            let key = &pair[..eq];
            if key.is_empty() || SKIP.iter().any(|s| s.as_bytes() == key) {
                return None;
            }
            Some((
                std::ffi::OsStr::from_bytes(key).to_os_string(),
                std::ffi::OsStr::from_bytes(&pair[eq + 1..]).to_os_string(),
            ))
        })
        .collect();
    if !vars.iter().any(|(k, _)| k == "PATH") {
        bail!("the shell's environment has no PATH");
    }
    Ok(vars)
}

/// The person's shell from the user database, when `SHELL` is not set.
fn passwd_shell() -> Option<OsString> {
    use std::os::unix::ffi::OsStrExt as _;
    // SAFETY: getpwuid returns a pointer into static storage or null; it is read at once,
    // before anything else could call it.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() || (*pw).pw_shell.is_null() {
            return None;
        }
        let shell = std::ffi::CStr::from_ptr((*pw).pw_shell);
        Some(std::ffi::OsStr::from_bytes(shell.to_bytes()).to_os_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_variables_after_the_marker() {
        let out = format!(
            "Welcome to zsh {MARKER} garbage\n{MARKER}PATH=/opt/homebrew/bin:/usr/bin\0PWD=/x\0\
             A=b=c\0SHLVL=2\0MULTI=line1\nline2\0"
        );
        let vars = parse(out.as_bytes()).unwrap();
        let get = |k: &str| {
            vars.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.to_string_lossy().into_owned())
        };
        assert_eq!(get("PATH").as_deref(), Some("/opt/homebrew/bin:/usr/bin"));
        assert_eq!(get("A").as_deref(), Some("b=c"));
        assert_eq!(get("MULTI").as_deref(), Some("line1\nline2"));
        assert_eq!(get("PWD"), None);
        assert_eq!(get("SHLVL"), None);
    }

    #[test]
    fn no_marker_or_no_path_is_an_error() {
        assert!(parse(b"PATH=/bin\0").is_err());
        assert!(parse(format!("{MARKER}HOME=/x\0").as_bytes()).is_err());
    }
}
