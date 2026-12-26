//! Where SolidCraft keeps its own state, and how the trial keeps it out of the person's real
//! SolidCraft folders. See the README's table.

use std::ffi::OsStr;

/// Points every folder SolidCraft reads from the environment at a temporary one, unless the
/// caller already set it (a test may want to look inside).
///
/// The library itself writes nothing by default: autosave, preferences, the single-instance lock,
/// the update check and the usage statistics belong to SolidCraft's desktop app, which this
/// process does not run. What is left is set here so a feature reached by accident cannot reach
/// the real folders.
pub fn keep_state_in_a_temporary_folder() {
    let root = std::env::temp_dir().join(format!("margin-solidcraft-{}", std::process::id()));
    let set = |name: &str, value: &OsStr| {
        if std::env::var_os(name).is_none() {
            // SAFETY: called first in `main`, before this process starts a thread.
            unsafe { std::env::set_var(name, value) };
        }
    };
    set("SOLIDCRAFT_RECOVERY_DIR", root.join("recovery").as_os_str());
    set("SOLIDCRAFT_CRASH_DIR", root.join("crashes").as_os_str());
    set("SOLIDCRAFT_CONTROL_DIR", root.join("control").as_os_str());
    // No update check and no telemetry, whatever is compiled in.
    set("SOLIDCRAFT_UPDATE_CHECK", OsStr::new("0"));
    set("SOLIDCRAFT_NO_TELEMETRY", OsStr::new("1"));
}
