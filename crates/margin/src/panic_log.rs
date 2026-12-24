//! A log of every panic, so a crash report can be read after the process has aborted.
//!
// core-names: allow the C ABI
//! Margin's `extern "C"` callbacks cannot unwind, so a panic inside one aborts the process and
// core-names: end
//! leaves only a stack without the message. The hook installed here appends the message, the
//! location, the thread and a backtrace to `<support>/logs/panic.log` before the abort.

use std::backtrace::Backtrace;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A log larger than this is moved to `panic.log.1` when Margin starts.
const MAX_LOG_BYTES: u64 = 1024 * 1024;
/// The most bytes of a panic message that one entry keeps.
const MAX_MESSAGE_BYTES: usize = 1000;

/// The log file under `support`.
pub fn log_path(support: &Path) -> PathBuf {
    support.join("logs").join("panic.log")
}

/// Rotates an oversized log, then sets a panic hook that appends every panic to it and calls
/// the hook that was set before.
pub fn install(support: &Path) {
    let path = log_path(support);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    rotate(&path);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The process may be about to abort: take no Margin locks, call nothing from gpui, ignore errors.
        append(&path, &entry(info));
        previous(info);
    }));
}

/// Moves a log over `MAX_LOG_BYTES` to `<name>.1`, replacing an older one.
fn rotate(path: &Path) {
    let big = fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
    if big {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        let _ = fs::rename(path, old);
    }
}

fn append(path: &Path, text: &str) {
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = file.write_all(text.as_bytes());
    let _ = file.sync_all();
}

fn entry(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)");
    let location = info.location().map_or_else(
        || "unknown".to_string(),
        |l| format!("{}:{}", l.file(), l.line()),
    );
    let thread = std::thread::current();
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_entry(
        seconds,
        thread.name().unwrap_or("<unnamed>"),
        &location,
        message,
        &Backtrace::force_capture().to_string(),
    )
}

fn format_entry(
    seconds: u64,
    thread: &str,
    location: &str,
    message: &str,
    backtrace: &str,
) -> String {
    format!(
        "--- panic at unix time {seconds}\nthread: {thread}\nlocation: {location}\nmessage: {}\nbacktrace:\n{backtrace}\n",
        truncate(message)
    )
}

/// The first `MAX_MESSAGE_BYTES` bytes of `message`, cut on a char boundary.
fn truncate(message: &str) -> &str {
    let mut end = message.len().min(MAX_MESSAGE_BYTES);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    &message[..end]
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_keeps_its_first_1000_bytes_cut_on_a_char_boundary() {
        let long = "a".repeat(2000);
        assert_eq!(truncate(&long).len(), 1000);
        // A 2-byte char straddles byte 1000, so the cut moves back to 999.
        let straddle = format!("{}é{}", "a".repeat(999), "b".repeat(50));
        assert_eq!(truncate(&straddle).len(), 999);
        assert_eq!(truncate("short"), "short");
        let entry = format_entry(1, "main", "a.rs:2", &long, "bt");
        assert!(entry.contains(&"a".repeat(1000)));
        assert!(!entry.contains(&"a".repeat(1001)));
    }

    #[test]
    fn a_log_over_1_mib_is_renamed_and_replaces_the_older_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("panic.log");
        let old = dir.path().join("panic.log.1");
        fs::write(&old, "older").expect("write");
        fs::write(&log, vec![b'x'; MAX_LOG_BYTES as usize + 1]).expect("write");
        rotate(&log);
        assert!(!log.exists());
        assert_eq!(
            fs::metadata(&old).expect("rotated").len(),
            MAX_LOG_BYTES + 1
        );
        // A log at the limit stays.
        fs::write(&log, vec![b'x'; MAX_LOG_BYTES as usize]).expect("write");
        rotate(&log);
        assert!(log.exists());
    }
}
