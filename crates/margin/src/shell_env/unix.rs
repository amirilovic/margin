//! The person's login-shell environment, for a Margin started from Finder.
//!
//! An app started from Finder or the Dock gets launchd's short `PATH` (`/usr/bin:/bin:...`), so
//! agents installed with Homebrew, npm or cargo are not found. As Zed does, Margin runs the login
//! shell once at start, interactive so that `.zshrc` runs too, prints its environment, and takes
//! it over.

use std::ffi::OsString;
use std::io::Read as _;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

const MARKER: &str = "_MARGIN_SHELL_ENV_";

/// Variables the shell sets about itself, which say nothing about Margin's environment.
const SKIP: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_"];

/// Margin's own variables keep the values Margin started with, so a `.zshrc` that exports
/// `MARGIN_EXTENSIONS_DIR` for development does not change an app started from Finder.
const KEEP_PREFIX: &str = "MARGIN_";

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
/// variables while another thread reads them is undefined behaviour. The only other thread this
/// may leave behind reads a pipe and never touches the environment.
pub fn import_login_shell_env() {
    let started = Instant::now();
    match login_shell_env() {
        Ok(vars) => {
            let count = vars.len();
            for (key, value) in vars {
                // SAFETY: main calls this before it starts any thread. A reader thread left behind
                // by a shell whose background job holds the pipe only reads that pipe.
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
    shell_env(&login_shell(), TIMEOUT)
}

/// The shell when neither `$SHELL` nor the passwd entry names one: zsh on macOS, bash on Linux.
fn default_shell() -> &'static str {
    if cfg!(target_os = "linux") {
        "/bin/bash"
    } else {
        "/bin/zsh"
    }
}

/// The person's shell: `$SHELL`, else the passwd entry, else zsh (bash on Linux).
pub fn login_shell() -> OsString {
    std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .or_else(passwd_shell)
        .unwrap_or_else(|| default_shell().into())
}

/// The `PATH` a new terminal window gets, read from the login shell as the start-up import does
/// and with the same time limit. It blocks for up to that long, so call it off the UI thread.
/// `None` when the shell fails, times out or prints no `PATH`.
pub fn login_shell_path() -> Option<String> {
    let vars = login_shell_env().ok()?;
    let (_, path) = vars.into_iter().find(|(key, _)| key == "PATH")?;
    path.into_string().ok()
}

/// The environment `shell` prints as a login shell, given at most `timeout`.
fn shell_env(shell: &std::ffi::OsStr, timeout: Duration) -> Result<Vec<(OsString, OsString)>> {
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/".into());
    let script = format!("cd ~; printf '%s' '{MARKER}'; /usr/bin/env -0");
    // Its own process group, so a timeout can stop the shell and everything it started.
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", &script])
        .current_dir(&home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| format!("starting {}", shell.to_string_lossy()))?;
    let mut stdout = child.stdout.take().context("no stdout from the shell")?;
    // Read on another thread and pass the output on in chunks. A job the rc files start in the
    // background can keep the pipe open after the shell exits, so the end of the output is the
    // shell's exit, not the pipe's end.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut exited_at: Option<Instant> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(chunk) => out.extend_from_slice(&chunk),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if exited_at.is_none() && child.try_wait()?.is_some() {
            exited_at = Some(Instant::now());
        }
        // The shell is gone and has written everything; whatever holds the pipe is not it.
        if exited_at.is_some_and(|at| at.elapsed() > Duration::from_millis(200)) {
            break;
        }
        if Instant::now() > deadline {
            let pid = child.id() as libc::pid_t;
            // SAFETY: killpg only sends a signal to the group the shell leads.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
            let _ = child.wait();
            bail!(
                "{} took more than {} ms",
                shell.to_string_lossy(),
                timeout.as_millis()
            );
        }
    }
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
            if key.is_empty()
                || SKIP.iter().any(|s| s.as_bytes() == key)
                || key.starts_with(KEEP_PREFIX.as_bytes())
            {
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
             A=b=c\0SHLVL=2\0MULTI=line1\nline2\0MARGIN_EXTENSIONS_DIR=/dev\0"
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
        assert_eq!(get("MARGIN_EXTENSIONS_DIR"), None);
    }

    /// A fake shell: a script that ignores the shell's arguments and runs `body`.
    fn fake_shell(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("fake-shell");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Kills the background job a fake shell started, even when an assertion fails first.
    struct KillJob(libc::pid_t);

    impl Drop for KillJob {
        fn drop(&mut self) {
            // A pid of 0 or below would signal a whole process group, not one job.
            if self.0 > 0 {
                // SAFETY: kill only sends a signal to the pid the fake shell printed for its job.
                unsafe { libc::kill(self.0, libc::SIGKILL) };
            }
        }
    }

    // There is no time bound here on purpose. The job outlives the 20 s timeout, so a
    // `shell_env` that waits for the pipe to end returns Err, and a slow machine cannot fail
    // the test by itself.
    #[test]
    fn a_background_job_holding_the_output_does_not_hang_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("job.pid");
        // As a .zshrc that starts an agent daemon without redirecting its output. The pid file
        // is written before the marker, so it exists when `shell_env` returns.
        let shell = fake_shell(
            dir.path(),
            &format!(
                "sleep 60 &\necho $! > '{}'\nprintf '%s' '{MARKER}'; PATH=/from/shell /usr/bin/env -0",
                pid_file.display()
            ),
        );
        let result = shell_env(shell.as_os_str(), Duration::from_secs(20));
        let pid = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse::<libc::pid_t>()
            .unwrap();
        let _guard = KillJob(pid);
        assert!(pid > 0, "bad job pid {pid}");
        let vars = result.unwrap();
        assert!(vars.iter().any(|(k, v)| k == "PATH" && v == "/from/shell"));
        // SAFETY: signal 0 only checks that the process exists.
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "the job is gone");
    }

    #[test]
    fn a_shell_that_never_ends_is_stopped_at_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let shell = fake_shell(dir.path(), "sleep 30");
        let started = Instant::now();
        assert!(shell_env(shell.as_os_str(), Duration::from_millis(300)).is_err());
        // The shell sleeps 30 s, so returning under 10 s proves the timeout stopped it.
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn no_marker_or_no_path_is_an_error() {
        assert!(parse(b"PATH=/bin\0").is_err());
        assert!(parse(format!("{MARKER}HOME=/x\0").as_bytes()).is_err());
    }
}
