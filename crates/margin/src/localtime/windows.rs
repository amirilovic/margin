//! A FILETIME converted to local time with `FileTimeToSystemTime` and the time zone functions.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// Seconds between 1601-01-01, which FILETIME counts from, and 1970-01-01.
const EPOCH_GAP_SECS: u64 = 11_644_473_600;

pub fn local_parts(secs: u64) -> Option<[i64; 5]> {
    let ticks = secs.checked_add(EPOCH_GAP_SECS)?.checked_mul(10_000_000)?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: Both calls only read and write the structs they are given.
    unsafe {
        FileTimeToSystemTime(&file_time, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some([
        i64::from(local.wYear),
        i64::from(local.wMonth),
        i64::from(local.wDay),
        i64::from(local.wHour),
        i64::from(local.wMinute),
    ])
}
