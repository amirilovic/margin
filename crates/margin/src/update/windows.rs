//! Installing an update on Windows: the system tools, and the helper.
//!
//! A running `margin.exe` cannot be overwritten, and its folder cannot be renamed while it runs.
//! So the helper is a copy of the staged `margin.exe`, kept in the support folder, which waits
//! for the old process to exit and then swaps the `Margin` folders.

use std::ffi::OsString;
use std::io;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS, OpenProcess, PROCESS_SYNCHRONIZE,
    WaitForSingleObject,
};

use super::apply::{self, Host, Plan};
use super::download::{Install, Tools};

/// `tar.exe` from `System32`, and the staged app's own `margin.exe`.
#[derive(Debug)]
pub struct SystemTools;

/// The program in an app folder.
fn exe_in(app: &Path) -> PathBuf {
    app.join("margin.exe")
}

/// A program in `System32`.
fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&root).join("System32").join(name)
}

/// The last word of the first line `margin --version` prints: `margin 1.2.3` is `1.2.3`.
fn parse_version(output: &str) -> Result<String> {
    output
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().last())
        .map(str::to_string)
        .with_context(|| format!("margin --version printed {output:?}"))
}

impl Tools for SystemTools {
    fn unpack(&self, archive: &Path, into: &Path) -> Result<()> {
        let out = Command::new(crate::extensions::layout::tar())
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(into)
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .context("running tar")?;
        if !out.status.success() {
            bail!(
                "tar failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    fn app_version(&self, app: &Path) -> Result<String> {
        let out = Command::new(exe_in(app))
            .arg("--version")
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .context("running the unpacked margin.exe --version")?;
        if !out.status.success() {
            bail!("the unpacked margin.exe --version failed");
        }
        parse_version(&String::from_utf8_lossy(&out.stdout))
    }

    /// Windows builds are not signed; the sha256 against the signed manifest is the check. This
    /// only makes sure the program is there.
    fn verify_signature(&self, app: &Path) -> Result<()> {
        if exe_in(app).is_file() {
            Ok(())
        } else {
            bail!("the unpacked app has no margin.exe")
        }
    }

    fn start_helper(&self, plan: &Plan) -> Result<()> {
        let updates = plan.support.join("updates");
        std::fs::create_dir_all(&updates)
            .with_context(|| format!("creating {}", updates.display()))?;
        let copy = updates.join(format!("apply-{}.exe", plan.version));
        std::fs::copy(exe_in(&plan.staged), &copy)
            .with_context(|| format!("copying the staged margin.exe to {}", copy.display()))?;
        Command::new(&copy)
            .args(plan.to_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // No console, and its own process group, so quitting Margin does not end it.
            .creation_flags((DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).0)
            .spawn()
            .with_context(|| format!("starting {}", copy.display()))?;
        Ok(())
    }
}

/// This build's install: the `Margin` folder it runs from. A `margin.exe` anywhere else (a
/// development build) is never replaced.
pub fn install_here(support_dir: &Path) -> Option<Install> {
    let exe = std::env::current_exe().ok()?;
    let folder = exe.parent()?;
    folder
        .file_name()?
        .eq_ignore_ascii_case(apply::APP_DIR)
        .then(|| Install {
            tools: std::sync::Arc::new(SystemTools),
            support_dir: support_dir.to_path_buf(),
            bundle: folder.to_path_buf(),
        })
}

struct System {
    started: Instant,
    /// The process of the new version this helper started.
    opened: Mutex<Option<u32>>,
}

impl Host for System {
    fn alive(&self, pid: u32) -> bool {
        // SAFETY: the handle is opened, waited on without blocking, and closed here.
        unsafe {
            // A process that cannot be opened is gone.
            let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
                return false;
            };
            let running = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
            let _ = CloseHandle(handle);
            running
        }
    }

    fn sleep(&self, by: Duration) {
        std::thread::sleep(by);
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn open(&self, app: &Path) -> Result<()> {
        // The environment (MARGIN_HOME and the rest) comes down from the old process.
        let child = Command::new(exe_in(app))
            .current_dir(app.parent().unwrap_or(app))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags((DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).0)
            .spawn()
            .with_context(|| format!("starting {}", exe_in(app).display()))?;
        if let Ok(mut opened) = self.opened.lock() {
            *opened = Some(child.id());
        }
        Ok(())
    }

    fn stop(&self, _app: &Path) {
        let pid = self.opened.lock().ok().and_then(|mut p| p.take());
        if let Some(pid) = pid {
            let _ = Command::new(system32("taskkill.exe"))
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW.0)
                .status();
            self.sleep(Duration::from_secs(1));
        }
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
}

/// `margin.exe --apply-update ...`: the arguments after the flag.
pub fn run_helper(args: &[OsString]) -> ExitCode {
    let host = System {
        started: Instant::now(),
        opened: Mutex::new(None),
    };
    apply::run_helper(args, &host)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_the_last_word_of_the_first_line() {
        assert_eq!(parse_version("margin 1.2.3\n").unwrap(), "1.2.3");
        assert!(parse_version("").is_err());
    }
}
