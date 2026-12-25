//! Putting a staged update in place: the swap with its rollback, the leftovers, and the helper
//! that does both after Margin quits.
//!
//! The helper is the new app's own binary, started as `<staged app>/Contents/MacOS/margin
//! --apply-update <args>` on macOS, and as a copy of the staged `margin.exe` on Windows
//! ([`Plan`]). It waits for the old process to exit, swaps the apps, and
//! for a restart opens the new one and waits for its started marker. Everything here takes its
//! file operations and its clock from a [`Host`], so the tests run on temp folders with
//! injected failures.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use semver::Version;

/// The first argument of the helper.
pub const APPLY_ARG: &str = "--apply-update";

/// How long the helper waits for the old process to exit, and then for the new version's window.
pub const WAIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(250);
/// How long a rename that hits a busy file is retried: a surface extension process still ending,
/// or an antivirus scan.
const RENAME_RETRY: Duration = Duration::from_secs(30);
const RENAME_POLL: Duration = Duration::from_millis(500);

/// The installed app: the `Margin.app` bundle on macOS, the `Margin` folder of the zip on Windows.
pub const APP_DIR: &str = if cfg!(windows) {
    "Margin"
} else {
    "Margin.app"
};
/// The end of the name of the hidden copy the old app waits in.
const PREVIOUS_END: &str = if cfg!(windows) {
    "-previous"
} else {
    "-previous.app"
};

/// Everything the helper needs, as command line arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The process to wait for.
    pub pid: u32,
    /// The installed app.
    pub target: PathBuf,
    /// The new app, in the staging folder next to the target.
    pub staged: PathBuf,
    /// Where the installed app waits until the new one has started.
    pub previous: PathBuf,
    /// The running version, which the update must be newer than.
    pub from: String,
    /// The version being installed.
    pub version: String,
    /// Open the new app afterwards.
    pub restart: bool,
    /// Margin's support folder, which holds the started marker.
    pub support: PathBuf,
}

impl Plan {
    pub fn new(
        target: &Path,
        staged: &Path,
        from: &str,
        version: &str,
        restart: bool,
        support: &Path,
    ) -> Self {
        Self {
            pid: std::process::id(),
            target: target.to_path_buf(),
            staged: staged.to_path_buf(),
            previous: previous_path(target, from),
            from: from.to_string(),
            version: version.to_string(),
            restart,
            support: support.to_path_buf(),
        }
    }

    pub fn to_args(&self) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![APPLY_ARG.into()];
        let mut pair = |name: &str, value: OsString| {
            args.push(name.into());
            args.push(value);
        };
        pair("--pid", self.pid.to_string().into());
        pair("--target", self.target.clone().into());
        pair("--staged", self.staged.clone().into());
        pair("--previous", self.previous.clone().into());
        pair("--from", self.from.clone().into());
        pair("--version", self.version.clone().into());
        pair("--support", self.support.clone().into());
        if self.restart {
            args.push("--restart".into());
        }
        args
    }

    /// The plan in `args`, which come after [`APPLY_ARG`].
    pub fn parse(args: &[OsString]) -> Result<Self> {
        let mut values = std::collections::HashMap::<String, OsString>::new();
        let mut restart = false;
        let mut it = args.iter();
        while let Some(name) = it.next() {
            let name = name.to_string_lossy().to_string();
            if name == "--restart" {
                restart = true;
                continue;
            }
            let value = it.next().with_context(|| format!("{name} has no value"))?;
            values.insert(name, value.clone());
        }
        let mut take = |name: &str| {
            values
                .remove(name)
                .with_context(|| format!("{name} is missing"))
        };
        let text = |v: OsString| v.to_string_lossy().to_string();
        Ok(Self {
            pid: text(take("--pid")?)
                .parse()
                .context("--pid is not a number")?,
            target: take("--target")?.into(),
            staged: take("--staged")?.into(),
            previous: take("--previous")?.into(),
            from: text(take("--from")?),
            version: text(take("--version")?),
            restart,
            support: take("--support")?.into(),
        })
    }

    /// The file the new version writes after its first window opens.
    pub fn marker(&self) -> PathBuf {
        marker_path(&self.support, &self.version)
    }
}

/// Where the installed app waits: next to it, hidden, named by the version it holds.
pub fn previous_path(target: &Path, version: &str) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(".Margin-{version}{PREVIOUS_END}"))
}

/// The folder next to the app where version `version` is unpacked.
pub fn staging_dir(parent: &Path, version: &str) -> PathBuf {
    parent.join(format!(".Margin-{version}-update"))
}

/// The file version `version` writes once its first window is open.
pub fn marker_path(support: &Path, version: &str) -> PathBuf {
    support.join("updates").join(format!("started-{version}"))
}

/// Whether Margin can swap apps in `parent`: a file can be made there and removed again.
pub fn can_write(parent: &Path) -> bool {
    tempfile::Builder::new()
        .prefix(".Margin-write-test")
        .tempfile_in(parent)
        .is_ok()
}

/// Moves `staged` into `target`, keeping the old app at `previous`. When the second step fails,
/// the first is undone, so `target` is the old app again.
pub fn swap(
    target: &Path,
    staged: &Path,
    previous: &Path,
    rename: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<()> {
    if previous.exists() {
        std::fs::remove_dir_all(previous)
            .with_context(|| format!("removing {}", previous.display()))?;
    }
    rename(target, previous).with_context(|| format!("moving {} aside", target.display()))?;
    if let Err(err) = rename(staged, target) {
        // The old app goes back; if even that fails, say where it is.
        return match rename(previous, target) {
            Ok(()) => Err(err).context("moving the new app into place"),
            Err(back) => Err(err).context(format!(
                "moving the new app into place, and putting the old one back failed ({back}); it is at {}",
                previous.display()
            )),
        };
    }
    Ok(())
}

/// Removes what an update leaves behind in `parent` (staging folders, old copies) and in the
/// support folder (downloads, started markers other than `keep_marker_for`'s).
pub fn cleanup_leftovers(parent: &Path, support: &Path, keep_marker_for: &str) {
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let ours = name.starts_with(".Margin-")
                && (name.ends_with("-update") || name.ends_with(PREVIOUS_END));
            if ours {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let updates = support.join("updates");
    let keep = format!("started-{keep_marker_for}");
    if let Ok(entries) = std::fs::read_dir(&updates) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == keep || name == "apply.log" {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// What the helper needs from the system.
pub trait Host {
    fn alive(&self, pid: u32) -> bool;
    fn sleep(&self, by: Duration);
    /// Time since some fixed point.
    fn now(&self) -> Duration;
    fn open(&self, app: &Path) -> Result<()>;
    /// Ends the processes started from `app`.
    fn stop(&self, app: &Path);
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
}

/// What the helper did.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    /// The new app is in place and was not started.
    Installed,
    /// The new app is in place, started, and its window opened.
    Restarted,
    /// The new app did not open a window in time and the old one is back and open.
    RolledBack,
}

fn wait_for(host: &dyn Host, what: &mut dyn FnMut() -> bool) -> bool {
    let start = host.now();
    loop {
        if what() {
            return true;
        }
        if host.now().saturating_sub(start) >= WAIT {
            return false;
        }
        host.sleep(POLL);
    }
}

/// Whether `err` says a file is in use, which can pass: `ERROR_SHARING_VIOLATION` and
/// `ERROR_ACCESS_DENIED` on Windows (a folder with an open file cannot be renamed), `EBUSY`
/// elsewhere.
fn is_busy(err: &io::Error) -> bool {
    if cfg!(windows) {
        matches!(err.raw_os_error(), Some(5 | 32))
    } else {
        err.kind() == io::ErrorKind::ResourceBusy
    }
}

/// `host.rename`, tried again for up to [`RENAME_RETRY`] while the file is busy.
fn rename_retrying(host: &dyn Host, from: &Path, to: &Path) -> io::Result<()> {
    let start = host.now();
    loop {
        match host.rename(from, to) {
            Err(err) if is_busy(&err) && host.now().saturating_sub(start) < RENAME_RETRY => {
                host.sleep(RENAME_POLL);
            }
            result => return result,
        }
    }
}

/// `margin --apply-update ...` on any system: runs the plan in `args` (which follow the flag)
/// against `host`. Logs to `<support>/updates/apply.log`.
pub fn run_helper(args: &[OsString], host: &dyn Host) -> std::process::ExitCode {
    let plan = match Plan::parse(args) {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("margin {APPLY_ARG}: {err:#}");
            return std::process::ExitCode::from(2);
        }
    };
    let result = run(&plan, env!("CARGO_PKG_VERSION"), host);
    let line = match &result {
        Ok(done) => format!("{} -> {}: {done:?}", plan.from, plan.version),
        Err(err) => format!("{} -> {}: failed: {err:#}", plan.from, plan.version),
    };
    let log = plan.support.join("updates/apply.log");
    let _ = std::fs::create_dir_all(plan.support.join("updates"));
    let _ = std::fs::write(log, format!("{line}\n"));
    if result.is_ok() {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

/// The helper: `this_version` is the version of the binary running it.
pub fn run(plan: &Plan, this_version: &str, host: &dyn Host) -> Result<Done> {
    let from = Version::parse(&plan.from).context("the running version is not a version")?;
    let to = Version::parse(&plan.version).context("the new version is not a version")?;
    if to <= from {
        bail!("version {to} is not newer than {from}");
    }
    if this_version != plan.version {
        bail!(
            "the staged app is version {this_version}, not {}",
            plan.version
        );
    }
    if !wait_for(host, &mut || !host.alive(plan.pid)) {
        bail!("Margin did not quit within {} seconds", WAIT.as_secs());
    }
    let _ = std::fs::remove_file(plan.marker());
    let swapped = swap(&plan.target, &plan.staged, &plan.previous, &mut |a, b| {
        rename_retrying(host, a, b)
    });
    if let Err(err) = swapped {
        if plan.restart {
            let _ = host.open(&plan.target);
        }
        return Err(err);
    }
    if !plan.restart {
        return Ok(Done::Installed);
    }
    host.open(&plan.target)?;
    let marker = plan.marker();
    if wait_for(host, &mut || marker.exists()) {
        let _ = std::fs::remove_dir_all(&plan.previous);
        if let Some(dir) = plan.staged.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
        return Ok(Done::Restarted);
    }
    // The new version never showed a window: put the old one back.
    host.stop(&plan.target);
    rename_retrying(host, &plan.target, &plan.staged).context("moving the new app aside")?;
    rename_retrying(host, &plan.previous, &plan.target).context("putting the old app back")?;
    host.open(&plan.target)?;
    if let Some(dir) = plan.staged.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
    Ok(Done::RolledBack)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn app(path: &Path, label: &str) {
        std::fs::create_dir_all(path.join("Contents")).unwrap();
        std::fs::write(path.join("Contents/label"), label).unwrap();
    }

    fn label(path: &Path) -> String {
        std::fs::read_to_string(path.join("Contents/label")).unwrap_or_default()
    }

    struct Layout {
        _dir: tempfile::TempDir,
        target: PathBuf,
        staged: PathBuf,
        previous: PathBuf,
        support: PathBuf,
    }

    fn layout() -> Layout {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let target = root.join(APP_DIR);
        let staged = staging_dir(&root, "2.0.0").join("Margin.app");
        let previous = previous_path(&target, "1.0.0");
        app(&target, "old");
        app(&staged, "new");
        let support = root.join("support");
        std::fs::create_dir_all(support.join("updates")).unwrap();
        Layout {
            _dir: dir,
            target,
            staged,
            previous,
            support,
        }
    }

    fn plan(l: &Layout, restart: bool) -> Plan {
        Plan {
            pid: 4242,
            target: l.target.clone(),
            staged: l.staged.clone(),
            previous: l.previous.clone(),
            from: "1.0.0".into(),
            version: "2.0.0".into(),
            restart,
            support: l.support.clone(),
        }
    }

    #[test]
    fn a_swap_puts_the_new_app_in_place_and_keeps_the_old_one() {
        let l = layout();
        swap(&l.target, &l.staged, &l.previous, &mut |a, b| {
            std::fs::rename(a, b)
        })
        .unwrap();
        assert_eq!(label(&l.target), "new");
        assert_eq!(label(&l.previous), "old");
        assert!(!l.staged.exists());
    }

    #[test]
    fn a_swap_that_fails_after_the_first_rename_puts_the_old_app_back() {
        let l = layout();
        let calls = Cell::new(0);
        let err = swap(&l.target, &l.staged, &l.previous, &mut |a, b| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                return Err(io::Error::other("injected"));
            }
            std::fs::rename(a, b)
        })
        .unwrap_err();
        assert!(format!("{err:#}").contains("injected"));
        assert_eq!(label(&l.target), "old", "the old app still opens");
        assert_eq!(label(&l.staged), "new");
        assert!(!l.previous.exists());
    }

    #[test]
    fn leftovers_are_removed_and_other_files_stay() {
        let l = layout();
        let parent = l.target.parent().unwrap();
        app(&l.previous, "old");
        std::fs::write(parent.join("notes.txt"), "keep").unwrap();
        std::fs::write(marker_path(&l.support, "1.0.0"), "").unwrap();
        std::fs::write(marker_path(&l.support, "2.0.0"), "").unwrap();
        std::fs::create_dir_all(l.support.join("updates/2.0.0")).unwrap();
        cleanup_leftovers(parent, &l.support, "2.0.0");
        assert!(!l.previous.exists());
        assert!(!staging_dir(parent, "2.0.0").exists());
        assert!(l.target.exists());
        assert!(parent.join("notes.txt").exists());
        assert!(!marker_path(&l.support, "1.0.0").exists());
        assert!(marker_path(&l.support, "2.0.0").exists());
        assert!(!l.support.join("updates/2.0.0").exists());
    }

    #[test]
    fn a_folder_that_does_not_take_a_new_file_is_not_writable() {
        let dir = tempfile::tempdir().unwrap();
        assert!(can_write(dir.path()));
        assert!(!can_write(&dir.path().join("missing")));
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "no test file stays"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_user_cannot_write_is_not_writable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        assert!(can_write(dir.path()));
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let writable = can_write(dir.path());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        // Root writes anywhere, so the decision can only be checked for other users.
        if unsafe { libc::geteuid() } != 0 {
            assert!(!writable);
        }
    }

    #[test]
    fn the_plan_survives_its_arguments() {
        let l = layout();
        for restart in [true, false] {
            let p = plan(&l, restart);
            assert_eq!(Plan::parse(&p.to_args()[1..]).unwrap(), p);
        }
        assert!(Plan::parse(&["--pid".into()]).is_err());
        assert!(Plan::parse(&[]).is_err());
    }

    /// A clock that only moves when the helper sleeps, and processes that exit on a schedule.
    struct Fake {
        now: Cell<Duration>,
        /// The old process exits at this time; `None` never.
        exits_at: Option<Duration>,
        /// Time at which the new version writes its marker; `None` never.
        marker_at: Option<(Duration, PathBuf)>,
        fail_rename: Cell<Option<usize>>,
        /// Renames from this path hit a busy file this many more times.
        busy: RefCell<Option<(PathBuf, usize)>>,
        renames: Cell<usize>,
        log: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(exits_at: Option<u64>, marker_at: Option<(u64, PathBuf)>) -> Self {
            Self {
                now: Cell::new(Duration::ZERO),
                exits_at: exits_at.map(Duration::from_secs),
                marker_at: marker_at.map(|(s, p)| (Duration::from_secs(s), p)),
                fail_rename: Cell::new(None),
                busy: RefCell::new(None),
                renames: Cell::new(0),
                log: RefCell::default(),
            }
        }
    }

    impl Host for Fake {
        fn alive(&self, _: u32) -> bool {
            self.exits_at.is_none_or(|at| self.now.get() < at)
        }
        fn sleep(&self, by: Duration) {
            self.now.set(self.now.get() + by);
            if let Some((at, path)) = &self.marker_at
                && self.now.get() >= *at
                && self.log.borrow().iter().any(|l| l.starts_with("open"))
            {
                std::fs::write(path, "").unwrap();
            }
        }
        fn now(&self) -> Duration {
            self.now.get()
        }
        fn open(&self, app: &Path) -> Result<()> {
            self.log.borrow_mut().push(format!("open {}", label(app)));
            Ok(())
        }
        fn stop(&self, app: &Path) {
            self.log.borrow_mut().push(format!("stop {}", label(app)));
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.renames.set(self.renames.get() + 1);
            if self.fail_rename.get() == Some(self.renames.get()) {
                return Err(io::Error::other("injected"));
            }
            if let Some((path, times)) = &mut *self.busy.borrow_mut()
                && path == from
                && *times > 0
            {
                *times -= 1;
                return Err(busy_error());
            }
            std::fs::rename(from, to)
        }
    }

    fn busy_error() -> io::Error {
        if cfg!(windows) {
            io::Error::from_raw_os_error(32)
        } else {
            io::Error::from(io::ErrorKind::ResourceBusy)
        }
    }

    #[test]
    fn a_restart_waits_for_the_old_process_then_for_the_marker_and_removes_the_old_copy() {
        let l = layout();
        let p = plan(&l, true);
        let host = Fake::new(Some(3), Some((10, p.marker())));
        assert_eq!(run(&p, "2.0.0", &host).unwrap(), Done::Restarted);
        assert_eq!(label(&l.target), "new");
        assert!(!l.previous.exists());
        assert_eq!(*host.log.borrow(), ["open new"]);
    }

    #[test]
    fn a_quit_installs_without_opening_and_keeps_the_old_copy_for_the_new_start() {
        let l = layout();
        let host = Fake::new(Some(1), None);
        assert_eq!(
            run(&plan(&l, false), "2.0.0", &host).unwrap(),
            Done::Installed
        );
        assert_eq!(label(&l.target), "new");
        assert_eq!(label(&l.previous), "old");
        assert!(host.log.borrow().is_empty());
    }

    #[test]
    fn a_new_version_without_a_window_after_sixty_seconds_is_replaced_by_the_old_one() {
        let l = layout();
        let host = Fake::new(Some(0), None);
        assert_eq!(
            run(&plan(&l, true), "2.0.0", &host).unwrap(),
            Done::RolledBack
        );
        assert_eq!(label(&l.target), "old");
        assert!(!l.previous.exists());
        assert_eq!(*host.log.borrow(), ["open new", "stop new", "open old"]);
        assert!(host.now.get() >= WAIT && host.now.get() < WAIT * 2);
    }

    #[test]
    fn an_old_process_that_does_not_exit_leaves_everything_as_it_was() {
        let l = layout();
        let host = Fake::new(None, None);
        let err = run(&plan(&l, true), "2.0.0", &host).unwrap_err();
        assert!(format!("{err:#}").contains("did not quit"));
        assert_eq!(label(&l.target), "old");
        assert_eq!(label(&l.staged), "new");
        assert!(host.log.borrow().is_empty());
    }

    #[test]
    fn a_failed_swap_reopens_the_old_app_on_a_restart() {
        let l = layout();
        let host = Fake::new(Some(0), None);
        host.fail_rename.set(Some(2));
        assert!(run(&plan(&l, true), "2.0.0", &host).is_err());
        assert_eq!(label(&l.target), "old");
        assert_eq!(*host.log.borrow(), ["open old"]);
    }

    #[test]
    fn a_version_that_is_not_newer_or_not_the_staged_one_is_never_installed() {
        let l = layout();
        let host = Fake::new(Some(0), None);
        let mut p = plan(&l, true);
        p.from = "2.0.0".into();
        assert!(run(&p, "2.0.0", &host).is_err());
        assert!(run(&plan(&l, true), "1.5.0", &host).is_err());
        assert_eq!(label(&l.target), "old");
    }

    #[test]
    fn a_busy_folder_is_renamed_once_it_is_free() {
        let l = layout();
        let host = Fake::new(Some(0), None);
        *host.busy.borrow_mut() = Some((l.target.clone(), 5));
        assert_eq!(
            run(&plan(&l, false), "2.0.0", &host).unwrap(),
            Done::Installed
        );
        assert_eq!(label(&l.target), "new");
        assert_eq!(label(&l.previous), "old");
    }

    #[test]
    fn a_folder_that_stays_busy_for_thirty_seconds_leaves_the_old_app_and_reopens_it() {
        let l = layout();
        let host = Fake::new(Some(0), None);
        *host.busy.borrow_mut() = Some((l.target.clone(), usize::MAX));
        let err = run(&plan(&l, true), "2.0.0", &host).unwrap_err();
        assert!(format!("{err:#}").contains(" aside"));
        assert_eq!(label(&l.target), "old");
        assert_eq!(label(&l.staged), "new");
        assert!(!l.previous.exists());
        assert!(host.now.get() >= RENAME_RETRY && host.now.get() < RENAME_RETRY * 2);
        assert_eq!(*host.log.borrow(), ["open old"]);
    }

    #[test]
    fn a_busy_new_app_rolls_the_old_folder_back() {
        let l = layout();
        let host = Fake::new(Some(0), None);
        *host.busy.borrow_mut() = Some((l.staged.clone(), usize::MAX));
        let err = run(&plan(&l, false), "2.0.0", &host).unwrap_err();
        assert!(format!("{err:#}").contains("moving the new app into place"));
        assert_eq!(label(&l.target), "old", "the old version still opens");
        assert_eq!(label(&l.staged), "new");
        assert!(!l.previous.exists());
    }
}
