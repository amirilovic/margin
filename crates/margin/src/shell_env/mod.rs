//! The person's environment as a fresh shell or login would see it, for a Margin started from
//! the Finder or the Start menu.
//!
//! On macOS an app started from Finder gets launchd's short `PATH`, so Margin runs the login
//! shell once (`unix.rs`). On Windows an app started before an agent was installed has an old
//! `PATH`, so Margin reads the current one from the registry (`windows.rs`).

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{import_login_shell_env, login_shell, login_shell_path, started_from_terminal};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{import_login_shell_env, started_from_terminal};

/// Joins `PATH` lists into one, keeping the first occurrence of each folder. Windows compares
/// folders without regard to case, so `merge_path_lists` does too when `ignore_case` is set.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn merge_path_lists(lists: &[&str], separator: char, ignore_case: bool) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<&str> = Vec::new();
    for list in lists {
        for entry in list
            .split(separator)
            .map(str::trim)
            .filter(|e| !e.is_empty())
        {
            let key = if ignore_case {
                entry.to_lowercase()
            } else {
                entry.to_string()
            };
            if seen.insert(key) {
                out.push(entry);
            }
        }
    }
    out.join(&separator.to_string())
}

#[cfg(test)]
mod tests {
    use super::merge_path_lists;

    #[test]
    fn merging_keeps_the_first_of_each_folder_in_order() {
        let merged = merge_path_lists(
            &[
                r"C:\Windows;C:\Tools",
                r"c:\tools;D:\Bin;",
                r"D:\bin;E:\New",
            ],
            ';',
            true,
        );
        assert_eq!(merged, r"C:\Windows;C:\Tools;D:\Bin;E:\New");
        assert_eq!(
            merge_path_lists(&["/a:/b", "/B:/a"], ':', false),
            "/a:/b:/B"
        );
    }
}
