//! Seconds since the Unix epoch as a calendar date in the system's time zone.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

/// `[year, month (1 to 12), day, hour, minute]` for `secs` since the Unix epoch, in local time.
pub fn local_parts(secs: u64) -> Option<[i64; 5]> {
    system::local_parts(secs)
}
