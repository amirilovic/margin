//! `margin <command> ...`: the command line.
//!
//! The binary calls [`run`] when its first argument is a command name ([`is_command`]). Anything
//! else keeps the old behaviour of opening every argument as a file.

use std::ffi::{OsStr, OsString};
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use clap::{ArgMatches, Args, CommandFactory, Parser, Subcommand, error::ErrorKind};
use serde_json::Value;

use crate::commands::files::{ListInput, OpenInput, ReadInput};
use crate::commands::schema::{self, SchemaInput};
use crate::commands::{self, from_input};
use crate::envelope::{Client, ControlError, ErrorCode, Reply, Request, VERSION};
use crate::transport;
use crate::validate;

/// How long the CLI waits for a Margin it started to answer.
const START_TIMEOUT: Duration = Duration::from_secs(20);

/// How long the CLI waits for an answer from Margin.
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// Whether `arg` is the name of a command, so the CLI should run.
pub fn is_command(arg: &OsStr) -> bool {
    let Some(name) = arg.to_str() else {
        return false;
    };
    name == "help" || commands::find(name).is_some()
}

/// Margin's command line. Run `margin schema` for the commands as JSON.
#[derive(Parser)]
#[command(
    name = "margin",
    version,
    about = "Control a running Margin from a terminal"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open a file in a tab, without bringing Margin to the front
    Open {
        #[command(flatten)]
        input: OpenInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// List every open tab with its state
    List {
        #[command(flatten)]
        input: ListInput,
        #[command(flatten)]
        common: Common,
    },
    /// Read a file as the editor holds it, unsaved changes included
    Read {
        #[command(flatten)]
        input: ReadInput,
        #[command(flatten)]
        common: Common,
    },
    /// Print the input, output and errors of a command as JSON
    Schema {
        #[command(flatten)]
        input: SchemaInput,
        #[command(flatten)]
        common: Common,
    },
}

/// Options every command takes.
#[derive(Args, Debug, Clone, Default)]
struct Common {
    /// Print JSON. This is the default when stdout is not a terminal
    #[arg(long)]
    json: bool,
    /// The whole input as one JSON object, or `-` to read it from stdin. Other options of the
    /// command are refused with it
    #[arg(long, value_name = "JSON")]
    input: Option<String>,
    /// Keep only these top-level fields of the result, separated by commas
    #[arg(long, value_name = "a,b", value_delimiter = ',')]
    fields: Option<Vec<String>>,
}

/// The option of commands that change something.
#[derive(Args, Debug, Clone, Default)]
struct DryRun {
    /// Check the request and say what would happen, changing nothing
    #[arg(long)]
    dry_run: bool,
}

/// Option ids that may appear next to `--input`: they are not part of the input object.
const WITH_INPUT: [&str; 4] = ["json", "input", "fields", "dry_run"];

/// A parsed command line.
struct Parsed {
    command: &'static str,
    input: Value,
    dry_run: bool,
    fields: Option<Vec<String>>,
}

/// Runs the command line `args` (the arguments after `margin`) and returns the exit code.
pub fn run(args: Vec<OsString>) -> u8 {
    let stdout_is_terminal = std::io::stdout().is_terminal();
    let json = args.iter().any(|a| a == "--json") || !stdout_is_terminal;
    match execute(&args) {
        Ok(Outcome::Printed) => 0,
        Ok(Outcome::Done(command, result)) => {
            print_result(command, &result, json);
            0
        }
        Err(err) => {
            print_error(&err, json);
            err.exit_code()
        }
    }
}

enum Outcome {
    /// Output already written (help text).
    Printed,
    Done(&'static str, Value),
}

fn execute(args: &[OsString]) -> Result<Outcome, ControlError> {
    let argv: Vec<OsString> = std::iter::once(OsString::from("margin"))
        .chain(args.iter().cloned())
        .collect();
    let parsed = match parse(&argv) {
        Ok(parsed) => parsed,
        Err(ParseFailure::Display(text)) => {
            print!("{text}");
            let _ = std::io::stdout().flush();
            return Ok(Outcome::Printed);
        }
        Err(ParseFailure::Error(err)) => return Err(err),
    };
    if parsed.command == "schema" {
        let input: SchemaInput = from_input(parsed.input)?;
        let result = schema::describe(input.command.as_deref())?;
        return Ok(Outcome::Done("schema", result));
    }
    let result = send(&parsed)?;
    Ok(Outcome::Done(parsed.command, result))
}

enum ParseFailure {
    /// Help or version text to print on stdout, exit 0.
    Display(String),
    Error(ControlError),
}

fn parse(argv: &[OsString]) -> Result<Parsed, ParseFailure> {
    let relaxed = relax(Cli::command());
    let matches = match relaxed.try_get_matches_from(argv) {
        Ok(matches) => matches,
        Err(err) => return Err(clap_failure(err)),
    };
    if let Some((name, sub)) = matches.subcommand()
        && sub.get_one::<String>("input").is_some()
    {
        return from_json_input(name, sub).map_err(ParseFailure::Error);
    }
    // No `--input`: the strict parser, which enforces required arguments.
    let cli = Cli::try_parse_from(argv).map_err(clap_failure)?;
    let to_value = |value: &dyn erased::Serialize| {
        value
            .to_value()
            .map_err(|e| ParseFailure::Error(ControlError::internal(e.to_string())))
    };
    Ok(match cli.command {
        Cmd::Open { input, dry, common } => Parsed {
            command: "open",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
        },
        Cmd::List { input, common } => Parsed {
            command: "list",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
        },
        Cmd::Read { input, common } => Parsed {
            command: "read",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
        },
        Cmd::Schema { input, common } => Parsed {
            command: "schema",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
        },
    })
}

/// A copy of the parser whose arguments are all optional, to read `--input` before the rest is
/// checked.
fn relax(command: clap::Command) -> clap::Command {
    let names: Vec<String> = command
        .get_subcommands()
        .map(|s| s.get_name().to_string())
        .collect();
    let mut command = command;
    for name in names {
        command = command.mut_subcommand(name, |sub| sub.mut_args(|arg| arg.required(false)));
    }
    command
}

fn clap_failure(err: clap::Error) -> ParseFailure {
    match err.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            ParseFailure::Display(err.render().to_string())
        }
        _ => ParseFailure::Error(ControlError::bad_input(
            err.render().to_string().trim().to_string(),
        )),
    }
}

fn from_json_input(name: &str, sub: &ArgMatches) -> Result<Parsed, ControlError> {
    let command = commands::find(name)
        .map(|def| def.name)
        .ok_or_else(|| ControlError::new(ErrorCode::UnknownCommand, "Unknown command."))?;
    // Every other option of the command is refused; the common ones stay.
    let command_def = Cli::command();
    let ids = command_def
        .find_subcommand(name)
        .map(|c| c.get_arguments().map(|a| a.get_id().to_string()).collect())
        .unwrap_or_else(Vec::<String>::new);
    for id in ids.iter().map(String::as_str) {
        if WITH_INPUT.contains(&id) {
            continue;
        }
        if sub.value_source(id) == Some(clap::parser::ValueSource::CommandLine) {
            return Err(ControlError::bad_input(format!(
                "`--input` replaces the other options of the command, but `{}` was given too.",
                id.replace('_', "-")
            )));
        }
    }
    let raw = sub
        .get_one::<String>("input")
        .map(String::as_str)
        .unwrap_or_default();
    let text = if raw == "-" {
        if std::io::stdin().is_terminal() {
            return Err(ControlError::bad_input(
                "`--input -` reads stdin, but stdin is a terminal. Pipe the JSON in.",
            ));
        }
        let mut text = String::new();
        std::io::stdin()
            .take(crate::transport::MAX_REQUEST_BYTES as u64)
            .read_to_string(&mut text)
            .map_err(|e| ControlError::bad_input(format!("Cannot read stdin: {e}")))?;
        text
    } else {
        raw.to_string()
    };
    let input: Value = serde_json::from_str(&text)
        .map_err(|e| ControlError::bad_input(format!("`--input` is not valid JSON: {e}")))?;
    if !input.is_object() {
        return Err(ControlError::bad_input("`--input` must be a JSON object."));
    }
    let flag = |id: &str| {
        sub.try_get_one::<bool>(id)
            .ok()
            .flatten()
            .copied()
            .unwrap_or(false)
    };
    Ok(Parsed {
        command,
        input,
        dry_run: flag("dry_run"),
        fields: sub
            .try_get_many::<String>("fields")
            .ok()
            .flatten()
            .map(|v| v.cloned().collect()),
    })
}

/// Serializing a clap struct to a JSON value, without naming its type in the match above.
mod erased {
    pub trait Serialize {
        fn to_value(&self) -> Result<serde_json::Value, serde_json::Error>;
    }

    impl<T: serde::Serialize> Serialize for T {
        fn to_value(&self) -> Result<serde_json::Value, serde_json::Error> {
            serde_json::to_value(self)
        }
    }
}

/// Builds the request, checks it here, and sends it to Margin, starting Margin when needed.
fn send(parsed: &Parsed) -> Result<Value, ControlError> {
    let cwd = std::env::current_dir()
        .map_err(|e| ControlError::bad_input(format!("Cannot read the current folder: {e}")))?;
    let mut input = parsed.input.clone();
    absolutize(parsed.command, &mut input, &cwd);
    let mut request = Request::new(parsed.command, input);
    request.v = VERSION;
    request.dry_run = parsed.dry_run;
    request.fields = parsed.fields.clone();
    request.cwd = Some(cwd.to_string_lossy().into_owned());
    request.client = Client {
        sender: std::env::var("MARGIN_SENDER")
            .ok()
            .filter(|s| !s.is_empty()),
        inside_agent: std::env::var("MARGIN_AGENT").is_ok_and(|v| v == "1"),
    };
    // The same checks the app makes. A bad request never starts Margin.
    transport::prepare_request(request.clone())?;
    exchange(&request)
}

/// Makes the path fields of `input` absolute against `cwd`. A path that fails the text rules stays
/// as it is, so validation reports it.
fn absolutize(command: &str, input: &mut Value, cwd: &Path) {
    let Some(def) = commands::find(command) else {
        return;
    };
    for field in def.path_fields {
        let Some(Value::String(raw)) = input.get_mut(*field) else {
            continue;
        };
        if validate::check_path_text(raw).is_err() || Path::new(raw.as_str()).is_absolute() {
            continue;
        }
        *raw = cwd.join(raw.as_str()).to_string_lossy().into_owned();
    }
}

#[cfg(unix)]
fn exchange(request: &Request) -> Result<Value, ControlError> {
    let dir = crate::support_dir();
    let stream = match transport::connect(&dir) {
        Some(stream) => stream,
        None => start_and_connect(&dir)?,
    };
    match transport::request(stream, request, Some(REPLY_TIMEOUT), &mut |_| {})? {
        Reply::Ok(result) => Ok(result),
        Reply::Err(err) => Err(err),
    }
}

#[cfg(not(unix))]
fn exchange(request: &Request) -> Result<Value, ControlError> {
    let _ = (request, REPLY_TIMEOUT, START_TIMEOUT);
    Err(ControlError::new(
        ErrorCode::UnsupportedPlatform,
        "The control connection needs a Unix socket.",
    ))
}

/// Starts Margin in the background and waits for its control socket.
#[cfg(unix)]
fn start_and_connect(dir: &Path) -> Result<transport::Stream, ControlError> {
    let mut child = start_margin()?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(stream) = transport::connect(dir) {
            return Ok(stream);
        }
        if let Some(child) = child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
            && !status.success()
        {
            return Err(ControlError::new(
                ErrorCode::StartFailed,
                format!("Margin exited right away with {status}."),
            ));
        }
        if Instant::now() >= deadline {
            return Err(ControlError::new(
                ErrorCode::StartFailed,
                format!(
                    "Margin did not open its control socket within {} s.",
                    START_TIMEOUT.as_secs()
                ),
            ));
        }
    }
}

/// Starts Margin without bringing it to the front. Inside a `.app` bundle, LaunchServices does it
/// with `open -g`; otherwise the CLI spawns its own executable, detached.
#[cfg(unix)]
fn start_margin() -> Result<Option<std::process::Child>, ControlError> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let fail = |e: std::io::Error| {
        ControlError::new(ErrorCode::StartFailed, format!("Cannot start Margin: {e}"))
    };
    let exe = std::env::current_exe().map_err(fail)?;
    if let Some(bundle) = bundle_of(&exe) {
        let mut open = Command::new("open");
        open.arg("-g");
        if let Some(home) = std::env::var_os("MARGIN_HOME") {
            let mut var = OsString::from("MARGIN_HOME=");
            var.push(home);
            open.arg("--env").arg(var);
        }
        open.arg("-a")
            .arg(bundle)
            .args(["--args", "--background"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = open.status().map_err(fail)?;
        if !status.success() {
            return Err(ControlError::new(
                ErrorCode::StartFailed,
                format!("`open` could not start Margin: {status}."),
            ));
        }
        return Ok(None);
    }
    let mut command = Command::new(exe);
    command
        .arg("--background")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and runs between fork and exec. It detaches the new
    // Margin from the terminal, so closing the terminal does not end it.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    command.spawn().map(Some).map_err(fail)
}

/// The `.app` folder that holds `exe`, when it runs from inside one.
#[cfg(unix)]
fn bundle_of(exe: &Path) -> Option<&Path> {
    let bundle = exe.ancestors().nth(3)?;
    (bundle.extension().is_some_and(|e| e == "app")
        && exe.parent()?.file_name()? == "MacOS"
        && exe.parent()?.parent()?.file_name()? == "Contents")
        .then_some(bundle)
}

fn print_result(command: &str, result: &Value, json: bool) {
    let mut out = std::io::stdout().lock();
    if json {
        let _ = writeln!(out, "{}", Reply::Ok(result.clone()).to_value());
        return;
    }
    let _ = match command {
        "read" => {
            let text = result["text"].as_str().unwrap_or_default();
            let _ = out.write_all(text.as_bytes());
            if result["truncated"] == true {
                eprintln!(
                    "margin: lines {}-{} of {}",
                    result["first_line"], result["last_line"], result["total_lines"]
                );
            }
            Ok(())
        }
        "list" => {
            let tabs = result["tabs"].as_array().cloned().unwrap_or_default();
            if tabs.is_empty() {
                writeln!(out, "No open tabs.")
            } else {
                for tab in tabs {
                    let _ = writeln!(
                        out,
                        "{} {}{}  {}  agent: {}",
                        if tab["active"] == true { "*" } else { " " },
                        tab["name"].as_str().unwrap_or_default(),
                        if tab["dirty"] == true {
                            " (unsaved)"
                        } else {
                            ""
                        },
                        tab["path"].as_str().unwrap_or("untitled"),
                        tab["agent_state"].as_str().unwrap_or("idle"),
                    );
                }
                Ok(())
            }
        }
        "open" => writeln!(out, "{}", result["message"].as_str().unwrap_or("Done.")),
        _ => writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(result).unwrap_or_default()
        ),
    };
}

fn print_error(err: &ControlError, json: bool) {
    if json {
        let _ = writeln!(
            std::io::stdout().lock(),
            "{}",
            Reply::Err(err.clone()).to_value()
        );
    } else {
        let value = err.to_value();
        eprintln!("margin: {}", err.message);
        eprintln!("hint: {}", value["hint"].as_str().unwrap_or_default());
    }
}

/// The help text of one command, for tests.
#[cfg(test)]
fn help_of(name: &str) -> String {
    Cli::command()
        .find_subcommand_mut(name)
        .map(|c| c.render_long_help().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    fn argv(parts: &[&str]) -> Vec<OsString> {
        std::iter::once("margin")
            .chain(parts.iter().copied())
            .map(OsString::from)
            .collect()
    }

    fn parse_ok(parts: &[&str]) -> Parsed {
        match parse(&argv(parts)) {
            Ok(parsed) => parsed,
            Err(ParseFailure::Error(err)) => panic!("{err}"),
            Err(ParseFailure::Display(_)) => panic!("help"),
        }
    }

    fn parse_err(parts: &[&str]) -> ControlError {
        match parse(&argv(parts)) {
            Err(ParseFailure::Error(err)) => err,
            _ => panic!("expected an error"),
        }
    }

    #[test]
    fn the_parser_and_the_registry_name_the_same_commands() {
        let cli = Cli::command();
        let mut parsed: Vec<&str> = cli
            .get_subcommands()
            .map(|s| s.get_name())
            .filter(|n| *n != "help")
            .collect();
        let mut registry: Vec<&str> = commands::all().iter().map(|d| d.name).collect();
        parsed.sort_unstable();
        registry.sort_unstable();
        assert_eq!(parsed, registry);
        assert!(is_command(OsStr::new("open")));
        assert!(is_command(OsStr::new("help")));
        assert!(!is_command(OsStr::new("notes.md")));
        assert!(!is_command(OsStr::new("--background")));
    }

    #[test]
    fn short_options_become_the_input_object() {
        let parsed = parse_ok(&[
            "open",
            "n.md",
            "--focus",
            "--dry-run",
            "--fields",
            "path,name",
        ]);
        assert_eq!(parsed.command, "open");
        assert_eq!(parsed.input, json!({"file": "n.md", "focus": true}));
        assert!(parsed.dry_run);
        assert_eq!(parsed.fields, Some(vec!["path".into(), "name".into()]));
        let read = parse_ok(&["read", "n.md", "--lines", "2:3"]);
        assert_eq!(read.input, json!({"file": "n.md", "lines": "2:3"}));
        let list = parse_ok(&["list"]);
        assert_eq!(list.input, json!({}));
    }

    #[test]
    fn input_replaces_the_options() {
        let parsed = parse_ok(&[
            "open",
            "--input",
            r#"{"file":"n.md","focus":true}"#,
            "--dry-run",
        ]);
        assert_eq!(parsed.input, json!({"file": "n.md", "focus": true}));
        assert!(parsed.dry_run);
        // With other options of the command it is refused.
        let err = parse_err(&["open", "--input", r#"{"file":"n.md"}"#, "--focus"]);
        assert_eq!(err.code, ErrorCode::BadInput);
        let err = parse_err(&["open", "n.md", "--input", r#"{"file":"n.md"}"#]);
        assert_eq!(err.code, ErrorCode::BadInput);
        let err = parse_err(&["read", "--input", r#"{"file":"n.md"}"#, "--lines", "1:2"]);
        assert_eq!(err.code, ErrorCode::BadInput);
        // Not an object, not JSON.
        assert_eq!(
            parse_err(&["list", "--input", "[]"]).code,
            ErrorCode::BadInput
        );
        assert_eq!(
            parse_err(&["list", "--input", "{"]).code,
            ErrorCode::BadInput
        );
    }

    #[test]
    fn missing_and_unknown_arguments_are_bad_input() {
        assert_eq!(parse_err(&["open"]).code, ErrorCode::BadInput);
        assert_eq!(
            parse_err(&["open", "a.md", "--nope"]).code,
            ErrorCode::BadInput
        );
        assert_eq!(parse_err(&["list", "--dry-run"]).code, ErrorCode::BadInput);
    }

    #[test]
    fn help_is_shown_not_failed() {
        assert!(matches!(
            parse(&argv(&["open", "--help"])),
            Err(ParseFailure::Display(_))
        ));
        assert!(help_of("open").contains("--focus"));
    }

    // Unix paths (`/tmp`, `/work`) are not absolute on Windows, where the control client is off.
    #[cfg(unix)]
    #[test]
    fn relative_paths_become_absolute() {
        let mut input = json!({"file": "n.md"});
        absolutize("open", &mut input, Path::new("/work"));
        assert_eq!(input, json!({"file": "/work/n.md"}));
        let mut bad = json!({"file": "%2e%2e/x"});
        absolutize("open", &mut bad, Path::new("/work"));
        assert_eq!(bad, json!({"file": "%2e%2e/x"}));
    }

    #[cfg(unix)]
    #[test]
    fn finds_the_bundle_of_an_executable() {
        let exe = Path::new("/Applications/Margin.app/Contents/MacOS/margin");
        assert_eq!(bundle_of(exe), Some(Path::new("/Applications/Margin.app")));
        assert_eq!(bundle_of(Path::new("/repo/target/debug/margin")), None);
    }

    #[test]
    fn a_bad_request_fails_before_any_connection() {
        let parsed = Parsed {
            command: "open",
            input: json!({"file": "a\nb.md"}),
            dry_run: false,
            fields: None,
        };
        assert_eq!(send(&parsed).unwrap_err().code, ErrorCode::BadPath);
        let escaped = Parsed {
            command: "read",
            input: json!({"file": "%2e%2e/x.md"}),
            dry_run: false,
            fields: None,
        };
        assert_eq!(send(&escaped).unwrap_err().code, ErrorCode::BadPath);
    }
}
