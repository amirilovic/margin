//! Margin started through the `margin` link that Margin › Install margin command… makes.
//!
//! `current_exe()` returns the path the shell ran, so through the link Margin would look for its
//! bundle (`Contents/Resources`, the bundled extensions, the help page) next to
//! `~/.local/bin/margin` and find nothing. [`resolve_link`] runs first in `main` and hands the
//! work to the real binary instead. Run directly, as the app or `target/debug/margin`, it does
//! nothing.

use std::ffi::OsString;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::agents::SHIM_ARG;
use crate::command_install::bundle_of;

/// What a process started as `link` should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Not started through a link: carry on.
    Stay,
    /// A command, the MCP shim or an option: run the real binary with the same arguments.
    Exec,
    /// Open files, or just start the app. A running Margin gets the paths; otherwise the bundle
    /// starts as an app, or the real binary runs when it is not in one.
    Open {
        paths: Vec<PathBuf>,
        bundle: Option<PathBuf>,
    },
}

/// Decides from the path Margin was started as, its real path and the arguments after the name.
pub fn decide(link: &Path, real: &Path, args: &[OsString], cwd: &Path) -> Plan {
    if link == real {
        return Plan::Stay;
    }
    let passes_through = args.first().is_some_and(|first| {
        margin_control::cli::is_command(first)
            || first == SHIM_ARG
            || first.to_string_lossy().starts_with('-')
    });
    if passes_through {
        return Plan::Exec;
    }
    Plan::Open {
        paths: args.iter().map(|arg| cwd.join(arg)).collect(),
        bundle: bundle_of(real).map(Path::to_path_buf),
    }
}

/// Call first thing in `main`. Returns the exit code when it handled the start; `None` when the
/// caller should carry on. `exec` replaces the process and does not return.
pub fn resolve_link() -> Option<ExitCode> {
    let link = std::env::current_exe().ok()?;
    let real = std::fs::canonicalize(&link).ok()?;
    // A folder above the binary may be a link (`/tmp`), which is not the command link.
    let is_link = std::fs::symlink_metadata(&link).is_ok_and(|meta| meta.file_type().is_symlink());
    let link = if is_link { link } else { real.clone() };
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    match decide(&link, &real, &args, &cwd) {
        Plan::Stay => None,
        Plan::Exec => Some(exec(&real, &args)),
        Plan::Open { paths, bundle } => {
            let support_dir = crate::session::support_dir();
            if let Ok(true) = crate::ipc::send_to_running(&support_dir, &paths) {
                return Some(ExitCode::SUCCESS);
            }
            let Some(bundle) = bundle else {
                return Some(exec(&real, &args));
            };
            let mut open = Command::new("open");
            if let Some(home) = std::env::var_os("MARGIN_HOME") {
                let mut var = OsString::from("MARGIN_HOME=");
                var.push(home);
                open.arg("--env").arg(var);
            }
            open.arg("-a").arg(bundle);
            if !paths.is_empty() {
                open.arg("--args").args(&paths);
            }
            match open.status() {
                Ok(status) => Some(ExitCode::from(
                    status.code().unwrap_or(1).clamp(0, 255) as u8
                )),
                Err(err) => {
                    eprintln!("margin: cannot start Margin: {err}");
                    Some(ExitCode::FAILURE)
                }
            }
        }
    }
}

fn exec(real: &Path, args: &[OsString]) -> ExitCode {
    let err = Command::new(real).args(args).exec();
    eprintln!("margin: cannot run {}: {err}", real.display());
    ExitCode::FAILURE
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const LINK: &str = "/home/me/.local/bin/margin";
    const REAL: &str = "/Applications/Margin.app/Contents/MacOS/margin";

    fn plan(link: &str, real: &str, args: &[&str]) -> Plan {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        decide(Path::new(link), Path::new(real), &args, Path::new("/work"))
    }

    #[test]
    fn the_binary_run_directly_changes_nothing() {
        assert_eq!(plan(REAL, REAL, &["list"]), Plan::Stay);
        assert_eq!(plan(REAL, REAL, &[]), Plan::Stay);
    }

    #[test]
    fn commands_the_shim_and_options_run_the_real_binary() {
        assert_eq!(plan(LINK, REAL, &["list", "--json"]), Plan::Exec);
        assert_eq!(plan(LINK, REAL, &["mcp-shim", "/tmp/s"]), Plan::Exec);
        assert_eq!(plan(LINK, REAL, &["--background"]), Plan::Exec);
        assert_eq!(plan(LINK, REAL, &["--help"]), Plan::Exec);
    }

    #[test]
    fn files_open_in_the_app_with_absolute_paths() {
        assert_eq!(
            plan(LINK, REAL, &["notes.md", "/abs/b.txt"]),
            Plan::Open {
                paths: vec!["/work/notes.md".into(), "/abs/b.txt".into()],
                bundle: Some("/Applications/Margin.app".into()),
            }
        );
        assert_eq!(
            plan(LINK, REAL, &[]),
            Plan::Open {
                paths: vec![],
                bundle: Some("/Applications/Margin.app".into()),
            }
        );
    }

    #[test]
    fn outside_a_bundle_there_is_no_app_to_start() {
        assert_eq!(
            plan(
                "/usr/local/bin/margin",
                "/repo/target/debug/margin",
                &["a.md"]
            ),
            Plan::Open {
                paths: vec!["/work/a.md".into()],
                bundle: None
            }
        );
    }
}
