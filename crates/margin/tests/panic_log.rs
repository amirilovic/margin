#![allow(clippy::panic, clippy::unwrap_used, clippy::expect_used)]
//! The panic hook is process-wide, so this file's tests share one process. Only the first test
//! installs the hook here; the abort test installs it in a child process.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

const CHILD_ENV: &str = "MARGIN_PANIC_LOG_CHILD";

static PREVIOUS_RAN: AtomicBool = AtomicBool::new(false);

#[test]
fn a_caught_panic_is_logged_and_the_previous_hook_still_runs() {
    let dir = tempfile::tempdir().unwrap();
    std::panic::set_hook(Box::new(|_| PREVIOUS_RAN.store(true, Ordering::SeqCst)));
    margin::panic_log::install(dir.path());

    let line = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let seen = line.clone();
    let worker = std::thread::Builder::new().name("worker-7".into());
    let result = worker
        .spawn(move || {
            seen.store(line!() + 1, Ordering::SeqCst);
            panic!("the message of the panic")
        })
        .unwrap()
        .join();
    assert!(result.is_err());
    let line = line.load(Ordering::SeqCst);

    let log = std::fs::read_to_string(margin::panic_log::log_path(dir.path())).unwrap();
    assert_eq!(log.matches("--- panic").count(), 1, "{log}");
    assert!(log.contains("message: the message of the panic"), "{log}");
    assert!(log.contains("thread: worker-7"), "{log}");
    assert!(log.contains(&format!("panic_log.rs:{line}")), "{log}");
    assert!(log.contains("backtrace:"), "{log}");
    assert!(PREVIOUS_RAN.load(Ordering::SeqCst));
}

extern "C" fn cannot_unwind() {
    panic!("first panic inside extern C");
}

/// Runs only as the child of `a_panic_inside_extern_c_aborts_but_is_logged`.
#[test]
fn child_that_panics_inside_extern_c() {
    let Some(dir) = std::env::var_os(CHILD_ENV) else {
        return;
    };
    margin::panic_log::install(Path::new(&dir));
    cannot_unwind();
}

#[test]
fn a_panic_inside_extern_c_aborts_but_is_logged() {
    let dir = tempfile::tempdir().unwrap();
    // A log over 1 MiB from an earlier run, which install must rotate away.
    let logs = dir.path().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("panic.log"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "child_that_panics_inside_extern_c",
            "--exact",
            "--nocapture",
        ])
        .env(CHILD_ENV, dir.path())
        .env("RUST_BACKTRACE", "0")
        .status()
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(6), "the child dies by SIGABRT");
    }
    // abort() on Windows ends the process with STATUS_STACK_BUFFER_OVERRUN.
    #[cfg(windows)]
    assert_eq!(
        status.code(),
        Some(0xC000_0409_u32 as i32),
        "the child aborts"
    );
    let log = std::fs::read_to_string(margin::panic_log::log_path(dir.path())).unwrap();
    assert!(
        log.contains("message: first panic inside extern C"),
        "{log}"
    );
    assert!(log.contains("panic_log.rs:"), "{log}");
    // The first entry is the first panic, not the abort's own "cannot unwind" panic.
    let first = log.lines().find(|l| l.starts_with("message:")).unwrap();
    assert_eq!(first, "message: first panic inside extern C", "{log}");
    // Rotation happened at install, and the new log starts fresh.
    assert_eq!(
        std::fs::metadata(logs.join("panic.log.1")).unwrap().len(),
        1024 * 1024 + 1
    );
    assert!(!log.contains("xxxx"));
}
