//! Windows: take `PATH` and `PATHEXT` from the registry, where an installer writes them, so
//! an agent installed after Margin's parent started is found.

use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::{HSTRING, PCWSTR};

use super::merge_path_lists;

const USER_ENVIRONMENT: &str = "Environment";
const SYSTEM_ENVIRONMENT: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// Windows has no launcher whose environment is stale in the way macOS's is, so the registry is
/// always read.
pub fn started_from_terminal() -> bool {
    false
}

/// Sets `PATH` to the system and user values from the registry followed by what this process
/// already had, and `PATHEXT` from the system value when this process has none.
///
/// Call it first thing in `main`, before any other thread starts.
pub fn import_login_shell_env() {
    let system = registry_string(HKEY_LOCAL_MACHINE, SYSTEM_ENVIRONMENT, "Path");
    let user = registry_string(HKEY_CURRENT_USER, USER_ENVIRONMENT, "Path");
    let current = std::env::var("PATH").unwrap_or_default();
    let merged = merge_path_lists(
        &[
            system.as_deref().unwrap_or(""),
            user.as_deref().unwrap_or(""),
            &current,
        ],
        ';',
        true,
    );
    if !merged.is_empty() {
        // SAFETY: main calls this before it starts any thread.
        unsafe { std::env::set_var("PATH", &merged) };
    }
    if std::env::var_os("PATHEXT").is_none()
        && let Some(ext) = registry_string(HKEY_LOCAL_MACHINE, SYSTEM_ENVIRONMENT, "PATHEXT")
    {
        // SAFETY: as above.
        unsafe { std::env::set_var("PATHEXT", ext) };
    }
    log::info!("PATH is {merged}");
}

/// A string value, with `%VAR%` references expanded. `None` when it is not set.
fn registry_string(root: HKEY, key: &str, name: &str) -> Option<String> {
    let key = HSTRING::from(key);
    let name = HSTRING::from(name);
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut bytes: u32 = 0;
    // SAFETY: The first call only asks for the size of the value.
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            flags,
            None,
            None,
            Some(&mut bytes),
        )
    };
    if status.is_err() || bytes == 0 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    // SAFETY: `buffer` has room for `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            flags,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}
