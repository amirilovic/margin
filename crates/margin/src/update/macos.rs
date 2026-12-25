//! Installing an update on macOS: the system tools, and the helper.

use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use super::apply::{self, Host, Plan};
use super::download::{Install, Tools};

/// `ditto`, `plutil`, `codesign` and this app's own binary.
#[derive(Debug)]
pub struct SystemTools;

fn run(command: &mut Command, what: &str) -> Result<String> {
    let out = command
        .output()
        .with_context(|| format!("running {what}"))?;
    if !out.status.success() {
        bail!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

impl Tools for SystemTools {
    fn unpack(&self, archive: &Path, into: &Path) -> Result<()> {
        run(
            Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(archive)
                .arg(into),
            "ditto",
        )?;
        Ok(())
    }

    fn app_version(&self, app: &Path) -> Result<String> {
        let out = run(
            Command::new("/usr/bin/plutil")
                .args(["-extract", "CFBundleShortVersionString", "raw", "-o", "-"])
                .arg(app.join("Contents/Info.plist")),
            "plutil",
        )?;
        Ok(out.trim().to_string())
    }

    fn verify_signature(&self, app: &Path) -> Result<()> {
        run(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(app),
            "codesign",
        )?;
        Ok(())
    }

    fn start_helper(&self, plan: &Plan) -> Result<()> {
        let exe = plan.staged.join("Contents/MacOS/margin");
        let mut command = Command::new(&exe);
        command
            .args(plan.to_args())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Its own process group, so quitting Margin does not end it.
            .process_group(0);
        command
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))?;
        Ok(())
    }
}

/// This build's install: the running app, when Margin runs from one.
pub fn install_here(support_dir: &Path) -> Option<Install> {
    let exe = std::env::current_exe().ok()?;
    let bundle = crate::command_install::bundle_of(&exe)?.to_path_buf();
    Some(Install {
        tools: std::sync::Arc::new(SystemTools),
        support_dir: support_dir.to_path_buf(),
        bundle,
    })
}

struct System {
    started: Instant,
}

/// The variables a test setup gives Margin, which `open` would not pass on.
const FORWARDED: [&str; 2] = ["MARGIN_HOME", "MARGIN_UPDATE_URL"];

impl Host for System {
    fn alive(&self, pid: u32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        let r = unsafe { libc::kill(pid as i32, 0) };
        r == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    fn sleep(&self, by: Duration) {
        std::thread::sleep(by);
    }

    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn open(&self, app: &Path) -> Result<()> {
        let mut open = Command::new("/usr/bin/open");
        for name in FORWARDED {
            if let Some(value) = std::env::var_os(name) {
                let mut pair = OsString::from(format!("{name}="));
                pair.push(value);
                open.arg("--env").arg(pair);
            }
        }
        let status = open.arg(app).status().context("running open")?;
        if !status.success() {
            bail!("open {} failed", app.display());
        }
        Ok(())
    }

    fn stop(&self, app: &Path) {
        // pkill -f matches a regex, so escape the path's own metacharacters.
        let path = app
            .join("Contents/MacOS/margin")
            .to_string_lossy()
            .into_owned();
        let mut pattern = String::from("^");
        for c in path.chars() {
            if !c.is_alphanumeric() && !matches!(c, '/' | '_' | '-' | ' ') {
                pattern.push('\\');
            }
            pattern.push(c);
        }
        pattern.push('$');
        let _ = Command::new("/usr/bin/pkill")
            .arg("-f")
            .arg(pattern)
            .status();
        std::thread::sleep(Duration::from_secs(1));
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }
}

/// `margin --apply-update ...`: the arguments after the flag. Logs to
/// `<support>/updates/apply.log`.
pub fn run_helper(args: &[OsString]) -> ExitCode {
    let plan = match Plan::parse(args) {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("margin {}: {err:#}", apply::APPLY_ARG);
            return ExitCode::from(2);
        }
    };
    let host = System {
        started: Instant::now(),
    };
    let result = apply::run(&plan, env!("CARGO_PKG_VERSION"), &host);
    let line = match &result {
        Ok(done) => format!("{} -> {}: {done:?}", plan.from, plan.version),
        Err(err) => format!("{} -> {}: failed: {err:#}", plan.from, plan.version),
    };
    let log = plan.support.join("updates/apply.log");
    let _ = std::fs::create_dir_all(plan.support.join("updates"));
    let _ = std::fs::write(log, format!("{line}\n"));
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
