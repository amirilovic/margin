//! `localtime_r`.

pub fn local_parts(secs: u64) -> Option<[i64; 5]> {
    let time = libc::time_t::try_from(secs).ok()?;
    // SAFETY: localtime_r only writes the `tm` it is given, which is a plain C struct that
    // zeroed memory initialises.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&time, &mut tm).is_null() {
            return None;
        }
        tm
    };
    Some([
        i64::from(tm.tm_year) + 1900,
        i64::from(tm.tm_mon) + 1,
        i64::from(tm.tm_mday),
        i64::from(tm.tm_hour),
        i64::from(tm.tm_min),
    ])
}
