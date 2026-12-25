//! Reading the `.cmd` shims that npm writes for installed commands.
//!
//! A shim ends with a line such as
//!
//! ```text
// core-names: allow node script launchers on Windows
//! endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%"  "%dp0%\..\pkg\bin\cli.js" %*
// core-names: end
//! ```
//!
//! It runs `node` on a script next to the shim. Starting that script ourselves skips `cmd.exe`,
//! which has its own quoting rules and expands `%` in arguments. The parser is plain text work,
//! so it is built and tested on every system, though only the Windows back end calls it.

/// The script a shim runs, as the text after `%dp0%\`, for example `..\pkg\bin\cli.js`.
///
/// `None` when the file is not a shim of this shape. The caller then starts the `.cmd` itself.
pub fn script_of_shim(text: &str) -> Option<String> {
    text.lines().rev().find_map(script_in_line)
}

fn script_in_line(line: &str) -> Option<String> {
    // The last line of a shim passes the caller's arguments on.
    if !line.contains("%*") {
        return None;
    }
    let mut rest = line;
    while let Some(start) = rest.find("\"%dp0%") {
        let after = &rest[start + "\"%dp0%".len()..];
        let end = after.find('"')?;
        let path = after[..end].trim_start_matches(['\\', '/']);
        let lower = path.to_ascii_lowercase();
        // core-names: allow node script launchers on Windows
        if [".js", ".mjs", ".cjs"].iter().any(|e| lower.ends_with(e)) {
            // core-names: end
            return Some(path.to_string());
        }
        rest = &after[end + 1..];
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const NPM_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\..\\@scope\\pkg\\bin\\cli.js\" %*\r\n";

    #[test]
    fn reads_the_script_of_an_npm_shim() {
        assert_eq!(
            script_of_shim(NPM_SHIM).as_deref(),
            Some(r"..\@scope\pkg\bin\cli.js")
        );
    }

    #[test]
    fn reads_an_older_shim_that_names_node_directly() {
        let text = "@\"%dp0%\\node.exe\" \"%dp0%\\node_modules\\x\\bin\\x.mjs\" %*\r\n";
        assert_eq!(
            script_of_shim(text).as_deref(),
            Some(r"node_modules\x\bin\x.mjs")
        );
    }

    #[test]
    fn a_plain_batch_file_is_not_a_shim() {
        assert_eq!(script_of_shim("@echo off\r\nmy-tool.exe %*\r\n"), None);
        assert_eq!(script_of_shim(""), None);
        // Mentions the folder but runs no script.
        assert_eq!(script_of_shim("\"%dp0%\\tool.exe\" %*\r\n"), None);
    }
}
