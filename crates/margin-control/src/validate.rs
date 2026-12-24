//! The rules for paths, names and text. The CLI applies them before it sends, and the app applies
//! them again to every request that arrives, so a request sent straight to the socket is refused
//! the same way.

use std::path::{Path, PathBuf};

use crate::envelope::ControlError;

/// The longest sender or other name.
pub const MAX_NAME: usize = 64;

/// Whether `s` has a `%` followed by two hex digits: a percent escape.
pub fn has_percent_escape(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes
        .windows(3)
        .any(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
}

/// Checks the text of a path before it is resolved.
pub fn check_path_text(raw: &str) -> Result<(), ControlError> {
    if raw.trim().is_empty() {
        return Err(ControlError::bad_path("The path is empty."));
    }
    if raw.chars().any(char::is_control) {
        return Err(ControlError::bad_path("The path has a control character."));
    }
    if has_percent_escape(raw) {
        return Err(ControlError::bad_path(
            "The path has a percent escape such as %2e. Pass the plain path.",
        ));
    }
    Ok(())
}

/// Turns `raw` into an absolute path of a file. A relative path is taken against `cwd`, which
/// must itself be absolute.
pub fn resolve_path(raw: &str, cwd: Option<&Path>) -> Result<PathBuf, ControlError> {
    check_path_text(raw)?;
    let path = Path::new(raw);
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match cwd {
            Some(cwd) if cwd.is_absolute() => cwd.join(path),
            _ => {
                return Err(ControlError::bad_input(
                    "A relative path needs `cwd`, an absolute folder.",
                ));
            }
        }
    };
    if raw.ends_with('/') || raw.ends_with(std::path::MAIN_SEPARATOR) {
        return Err(ControlError::bad_path(
            "The path ends with a separator, so it names a folder.",
        ));
    }
    if full.file_name().is_none() {
        return Err(ControlError::bad_path("The path has no file name."));
    }
    if full.is_dir() {
        return Err(ControlError::bad_path(
            "The path is a folder. Margin opens files.",
        ));
    }
    Ok(full)
}

/// Checks a name such as a sender: not empty, no control characters, at most [`MAX_NAME`]
/// characters.
pub fn check_name(name: &str) -> Result<(), ControlError> {
    if name.trim().is_empty() {
        return Err(ControlError::bad_input("The name is empty."));
    }
    if name.chars().any(char::is_control) {
        return Err(ControlError::bad_input("The name has a control character."));
    }
    if name.chars().count() > MAX_NAME {
        return Err(ControlError::bad_input(format!(
            "The name is longer than {MAX_NAME} characters."
        )));
    }
    Ok(())
}

/// Checks message text: line breaks (`\n`, `\r`) and tabs are fine, other control characters are
/// not.
pub fn check_text(text: &str) -> Result<(), ControlError> {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(ControlError::bad_input(
            "The text has a control character other than a line break or a tab.",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::envelope::ErrorCode;

    fn code(result: Result<PathBuf, ControlError>) -> Option<ErrorCode> {
        result.err().map(|e| e.code)
    }

    // Unix paths (`/tmp`, `/work`) are not absolute on Windows, where the control client is off.
    #[cfg(unix)]
    #[test]
    fn refuses_control_characters_and_escapes() {
        let cwd = Path::new("/tmp");
        assert_eq!(
            code(resolve_path("a\nb.md", Some(cwd))),
            Some(ErrorCode::BadPath)
        );
        assert_eq!(
            code(resolve_path("a\u{7f}.md", Some(cwd))),
            Some(ErrorCode::BadPath)
        );
        assert_eq!(
            code(resolve_path("a\0.md", Some(cwd))),
            Some(ErrorCode::BadPath)
        );
        assert_eq!(
            code(resolve_path("%2e%2e/x.md", Some(cwd))),
            Some(ErrorCode::BadPath)
        );
        assert_eq!(
            code(resolve_path("dir/%2E%2E/x", Some(cwd))),
            Some(ErrorCode::BadPath)
        );
        assert_eq!(code(resolve_path("", Some(cwd))), Some(ErrorCode::BadPath));
        assert_eq!(
            code(resolve_path("   ", Some(cwd))),
            Some(ErrorCode::BadPath)
        );
        assert_eq!(
            code(resolve_path("dir/", Some(cwd))),
            Some(ErrorCode::BadPath)
        );
        assert_eq!(code(resolve_path("/", Some(cwd))), Some(ErrorCode::BadPath));
    }

    // Unix paths (`/tmp`, `/work`) are not absolute on Windows, where the control client is off.
    #[cfg(unix)]
    #[test]
    fn a_percent_without_two_hex_digits_is_fine() {
        assert!(!has_percent_escape("100%"));
        assert!(!has_percent_escape("50%x"));
        assert!(has_percent_escape("a%20b"));
        assert!(resolve_path("/tmp/100%.md", None).is_ok());
    }

    #[test]
    fn a_folder_is_not_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().to_string_lossy().into_owned();
        assert_eq!(code(resolve_path(&raw, None)), Some(ErrorCode::BadPath));
    }

    // Unix paths (`/tmp`, `/work`) are not absolute on Windows, where the control client is off.
    #[cfg(unix)]
    #[test]
    fn relative_paths_need_an_absolute_cwd() {
        assert_eq!(
            resolve_path("a.md", Some(Path::new("/work"))).unwrap(),
            PathBuf::from("/work/a.md")
        );
        assert_eq!(code(resolve_path("a.md", None)), Some(ErrorCode::BadInput));
        assert_eq!(
            code(resolve_path("a.md", Some(Path::new("rel")))),
            Some(ErrorCode::BadInput)
        );
        assert_eq!(
            resolve_path("/abs/a.md", None).unwrap(),
            PathBuf::from("/abs/a.md")
        );
    }

    #[test]
    fn text_allows_breaks_and_tabs_only() {
        assert!(check_text("a\nb\r\n\tc").is_ok());
        assert_eq!(
            check_text("a\u{1b}[0m").err().map(|e| e.code),
            Some(ErrorCode::BadInput)
        );
        assert_eq!(
            check_text("a\0").err().map(|e| e.code),
            Some(ErrorCode::BadInput)
        );
    }

    #[test]
    fn names_are_short_and_plain() {
        assert!(check_name("claude").is_ok());
        assert!(check_name("").is_err());
        assert!(check_name("a\nb").is_err());
        assert!(check_name(&"x".repeat(64)).is_ok());
        assert!(check_name(&"x".repeat(65)).is_err());
    }
}
