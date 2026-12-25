//! Sorts the arguments of `margin` that are not a command: help, version, an unknown option, or
//! a start of the app. Pure, so `main` can run it before it touches the log or the shell.

use std::ffi::OsString;

/// What `margin <args>` asks for when the first argument is not a command.
#[derive(Debug, PartialEq, Eq)]
pub enum AppArgs {
    /// `--help` or `-h`: print the help and exit.
    Help,
    /// `--version` or `-V`: print the version and exit.
    Version,
    /// An option Margin does not know, with its text as typed.
    UnknownOption(String),
    /// Start Margin, with files to open. Paths are as typed, not yet made absolute.
    Start {
        background: bool,
        paths: Vec<OsString>,
    },
}

/// Classifies the arguments after `margin`. Before `--`, the first help or version flag wins,
/// even after a file name. `--background` and `-psn_*` (passed by older LaunchServices) are app
/// options. Any other argument that starts with `-` is unknown. After `--`, all are paths.
pub fn classify(args: &[OsString]) -> AppArgs {
    let mut background = false;
    let mut paths = Vec::new();
    let mut unknown: Option<String> = None;
    let mut options_ended = false;
    for arg in args {
        if options_ended {
            paths.push(arg.clone());
            continue;
        }
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--" => options_ended = true,
            "--help" | "-h" => return AppArgs::Help,
            "--version" | "-V" => return AppArgs::Version,
            "--background" => background = true,
            t if t.starts_with("-psn_") => {}
            t if t.starts_with('-') => {
                if unknown.is_none() {
                    unknown = Some(t.to_string());
                }
            }
            _ => paths.push(arg.clone()),
        }
    }
    match unknown {
        Some(option) => AppArgs::UnknownOption(option),
        None => AppArgs::Start { background, paths },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(parts: &[&str]) -> AppArgs {
        let args: Vec<OsString> = parts.iter().map(OsString::from).collect();
        classify(&args)
    }

    fn start(background: bool, paths: &[&str]) -> AppArgs {
        AppArgs::Start {
            background,
            paths: paths.iter().map(OsString::from).collect(),
        }
    }

    #[test]
    fn help_flags() {
        assert_eq!(run(&["--help"]), AppArgs::Help);
        assert_eq!(run(&["-h"]), AppArgs::Help);
    }

    #[test]
    fn version_flags() {
        assert_eq!(run(&["--version"]), AppArgs::Version);
        assert_eq!(run(&["-V"]), AppArgs::Version);
    }

    #[test]
    fn help_and_version_win_after_a_file_name() {
        assert_eq!(run(&["notes.md", "--help"]), AppArgs::Help);
        assert_eq!(run(&["notes.md", "-V"]), AppArgs::Version);
    }

    #[test]
    fn the_first_of_help_and_version_wins() {
        assert_eq!(run(&["--version", "--help"]), AppArgs::Version);
        assert_eq!(run(&["-h", "-V"]), AppArgs::Help);
    }

    #[test]
    fn help_wins_over_an_unknown_option() {
        assert_eq!(run(&["--frobnicate", "--help"]), AppArgs::Help);
    }

    #[test]
    fn an_unknown_option_is_named() {
        assert_eq!(
            run(&["--frobnicate", "notes.md"]),
            AppArgs::UnknownOption("--frobnicate".into())
        );
    }

    #[test]
    fn the_first_unknown_option_is_reported() {
        assert_eq!(run(&["-x", "--y"]), AppArgs::UnknownOption("-x".into()));
    }

    #[test]
    fn a_lone_dash_is_unknown() {
        assert_eq!(run(&["-"]), AppArgs::UnknownOption("-".into()));
    }

    #[test]
    fn background_starts_without_focus() {
        assert_eq!(run(&["--background"]), start(true, &[]));
        assert_eq!(run(&["a.md", "--background"]), start(true, &["a.md"]));
    }

    #[test]
    fn launch_services_arguments_are_ignored() {
        assert_eq!(run(&["-psn_0_12345"]), start(false, &[]));
        assert_eq!(run(&["-psn_0_1", "a.md"]), start(false, &["a.md"]));
    }

    #[test]
    fn files_open_in_order() {
        assert_eq!(run(&["a.md", "b.md"]), start(false, &["a.md", "b.md"]));
        assert_eq!(run(&[]), start(false, &[]));
    }

    #[test]
    fn after_double_dash_everything_is_a_path() {
        assert_eq!(
            run(&["--", "-odd-name.md"]),
            start(false, &["-odd-name.md"])
        );
        assert_eq!(
            run(&["--", "--help", "--background"]),
            start(false, &["--help", "--background"])
        );
        assert_eq!(
            run(&["a.md", "--", "-b.md"]),
            start(false, &["a.md", "-b.md"])
        );
    }
}
