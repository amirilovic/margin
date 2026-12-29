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

use crate::commands::app::{AgentsInput, ExtensionsInput, ModelsInput, SettingsInput};
use crate::commands::chat::{
    AnswerInput, ChatInput, DEFAULT_TIMEOUT, SendInput, StopInput, WaitInput, exit_code_for,
};
use crate::commands::document::{HistoryInput, ScreenshotInput, SelectionInput, UndoInput};
use crate::commands::export::{self, ExportInput};
use crate::commands::files::{
    CloseInput, ListInput, NewInput, OpenInput, ReadInput, RevertInput, SaveInput,
};
use crate::commands::schema::{self, SchemaInput};
use crate::commands::tools::{self, ToolsInput};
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
    about = "Control a running Margin from a terminal",
    after_help = "Run margin <file>... to open files in Margin."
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
    /// Send a message to the agent of a file
    Send {
        #[command(flatten)]
        input: SendInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Wait until the agent's turn is done, failed, stopped or needs approval
    Wait {
        #[command(flatten)]
        input: WaitInput,
        #[command(flatten)]
        common: Common,
    },
    /// Stop the agent's running turn
    Stop {
        #[command(flatten)]
        input: StopInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Read the chat of a file, or follow it
    Chat {
        #[command(flatten)]
        input: ChatInput,
        #[command(flatten)]
        common: Common,
    },
    /// Allow the agent's permission request, as the Allow button does. Refused for agents inside Margin
    Approve {
        #[command(flatten)]
        input: AnswerInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Deny the agent's permission request, as the Deny button does. Refused for agents inside Margin
    Deny {
        #[command(flatten)]
        input: AnswerInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Create a file with the starting bytes of the New file menu and open it behind the tab in front
    New {
        #[command(flatten)]
        input: NewInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Save an open file as the Save menu item does
    Save {
        #[command(flatten)]
        input: SaveInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Close the tab of a file that has no unsaved changes
    Close {
        #[command(flatten)]
        input: CloseInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Throw away unsaved changes and show the file as it is on disk
    Revert {
        #[command(flatten)]
        input: RevertInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// List the export formats of a file, or export it as one, as File > Export does
    Export {
        #[command(flatten)]
        input: ExportInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// List the agents Margin can use, as Settings > Chat lists them
    Agents {
        #[command(flatten)]
        input: AgentsInput,
        #[command(flatten)]
        common: Common,
    },
    /// List the models an agent offered in its last session
    Models {
        #[command(flatten)]
        input: ModelsInput,
        #[command(flatten)]
        common: Common,
    },
    /// List extensions, or install or remove one, as Settings > Extensions does. Installing runs downloaded code
    Extensions {
        #[command(flatten)]
        input: ExtensionsInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Read or change a setting, as Settings does
    Settings {
        #[command(flatten)]
        input: SettingsInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// Return what the person selected in a file's tab
    Selection {
        #[command(flatten)]
        input: SelectionInput,
        #[command(flatten)]
        common: Common,
    },
    /// Write a PNG of a file's tab to a file inside the current folder
    Screenshot {
        #[command(flatten)]
        input: ScreenshotInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// List a file's history, newest first
    History {
        #[command(flatten)]
        input: HistoryInput,
        #[command(flatten)]
        common: Common,
    },
    /// Undo an agent step of a file, as the Edited card's Undo does
    Undo {
        #[command(flatten)]
        input: UndoInput,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: Common,
    },
    /// List the document tools of a file's editor, or show one with its input schema
    Tools {
        #[command(flatten)]
        input: ToolsInput,
        #[command(flatten)]
        common: Common,
    },
    /// Run one document tool of a file's editor without a turn of its agent. Refused for agents inside Margin
    Call {
        #[command(flatten)]
        args: CallArgs,
        #[command(flatten)]
        dry: DryRun,
        #[command(flatten)]
        common: CallCommon,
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
    // core-names: allow the core's own data file names
    #[arg(long, value_name = "JSON")]
    // core-names: end
    input: Option<String>,
    /// Keep only these top-level fields of the result, separated by commas
    #[arg(long, value_name = "a,b", value_delimiter = ',')]
    fields: Option<Vec<String>>,
    /// Who the chat shows as the sender of a message. `MARGIN_SENDER` and then the parent
    /// process's name are used when it is not given
    #[arg(long, value_name = "NAME")]
    sender: Option<String>,
}

/// What `call` takes besides the options of every command. `--input` is the tool's arguments
/// here, not the whole request, so `call` has its own copy of [`Common`] without it.
#[derive(Args, Debug, Clone)]
struct CallArgs {
    /// The file. A file without a tab opens in one behind the tab in front
    file: String,
    /// The tool, a name from `margin tools <file>`
    tool: String,
    /// The tool's arguments as a JSON object, or `-` to read them from stdin. Default `{}`
    // core-names: allow the core's own data file names
    #[arg(long = "input", id = "tool_input", value_name = "JSON")]
    // core-names: end
    input: Option<String>,
    /// Where to write the picture a tool returns, such as `render_page`. Inside the current folder
    #[arg(short = 'o', long = "out", value_name = "PATH")]
    out: Option<String>,
    /// Give up after this many seconds. Default 180
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,
}

/// The options of `call` that [`Common`] also has.
#[derive(Args, Debug, Clone, Default)]
struct CallCommon {
    /// Print JSON. This is the default when stdout is not a terminal
    #[arg(long)]
    json: bool,
    /// Keep only these top-level fields of the result, separated by commas
    #[arg(long, value_name = "a,b", value_delimiter = ',')]
    fields: Option<Vec<String>>,
    /// Who the chat shows as the sender of a message
    #[arg(long, value_name = "NAME")]
    sender: Option<String>,
}

/// The option of commands that change something.
#[derive(Args, Debug, Clone, Default)]
struct DryRun {
    /// Check the request and say what would happen, changing nothing
    #[arg(long)]
    dry_run: bool,
}

/// Option ids that may appear next to `--input`: they are not part of the input object.
// core-names: allow the core's own data file names
const WITH_INPUT: [&str; 5] = ["json", "input", "fields", "dry_run", "sender"];
// core-names: end

/// A parsed command line.
struct Parsed {
    command: &'static str,
    input: Value,
    dry_run: bool,
    fields: Option<Vec<String>>,
    sender: Option<String>,
}

/// Runs the command line `args` (the arguments after `margin`) and returns the exit code.
pub fn run(args: Vec<OsString>) -> u8 {
    let stdout_is_terminal = std::io::stdout().is_terminal();
    let json = args.iter().any(|a| a == "--json") || !stdout_is_terminal;
    match execute(&args) {
        Ok(Outcome::Printed) => 0,
        Ok(Outcome::Done(command, result, code)) => {
            print_result(command, &result, json);
            code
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
    /// The command, its result and the exit code the result calls for.
    Done(&'static str, Value, u8),
}

fn execute(args: &[OsString]) -> Result<Outcome, ControlError> {
    // `margin help agent` prints the guide for agents, the same text as the shipped SKILL.md.
    if args.len() == 2 && args[0] == "help" && args[1] == "agent" {
        print!("{}", crate::SKILL);
        let _ = std::io::stdout().flush();
        return Ok(Outcome::Printed);
    }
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
        return Ok(Outcome::Done("schema", result, 0));
    }
    // `chat --follow` writes each event as one line while the command runs.
    let follow = parsed.command == "chat" && parsed.input["follow"] == true;
    let mut on_event = |event: Value| {
        if follow {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{event}");
            let _ = out.flush();
        }
    };
    let result = send(&parsed, &mut on_event)?;
    if follow {
        return Ok(Outcome::Printed);
    }
    // Only a command that waited for the turn ends with the turn's exit code.
    let waited = parsed.command == "wait" || parsed.input["wait"] == true;
    let code = if waited { exit_code_for(&result) } else { 0 };
    Ok(Outcome::Done(parsed.command, result, code))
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
        && name != "call"
        && sub.try_get_one::<String>("input").ok().flatten().is_some()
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
            sender: common.sender,
        },
        Cmd::List { input, common } => Parsed {
            command: "list",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Read { input, common } => Parsed {
            command: "read",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Send { input, dry, common } => Parsed {
            command: "send",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Wait { input, common } => Parsed {
            command: "wait",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Stop { input, dry, common } => Parsed {
            command: "stop",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Chat { input, common } => Parsed {
            command: "chat",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Approve { input, dry, common } => Parsed {
            command: "approve",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Deny { input, dry, common } => Parsed {
            command: "deny",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::New { input, dry, common } => Parsed {
            command: "new",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Save { input, dry, common } => Parsed {
            command: "save",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Close { input, dry, common } => Parsed {
            command: "close",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Revert { input, dry, common } => Parsed {
            command: "revert",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Export {
            mut input,
            dry,
            common,
        } => {
            export::merge_options(&mut input).map_err(ParseFailure::Error)?;
            Parsed {
                command: "export",
                input: to_value(&input)?,
                dry_run: dry.dry_run,
                fields: common.fields,
                sender: common.sender,
            }
        }
        Cmd::Agents { input, common } => Parsed {
            command: "agents",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Models { input, common } => Parsed {
            command: "models",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Extensions { input, dry, common } => Parsed {
            command: "extensions",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Settings { input, dry, common } => Parsed {
            command: "settings",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Selection { input, common } => Parsed {
            command: "selection",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Screenshot { input, dry, common } => Parsed {
            command: "screenshot",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::History { input, common } => Parsed {
            command: "history",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Undo { input, dry, common } => Parsed {
            command: "undo",
            input: to_value(&input)?,
            dry_run: dry.dry_run,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Tools { input, common } => Parsed {
            command: "tools",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
        },
        Cmd::Call { args, dry, common } => {
            let tool_input = match &args.input {
                Some(raw) => read_object(raw, "--input").map_err(ParseFailure::Error)?,
                None => serde_json::json!({}),
            };
            Parsed {
                command: "call",
                input: serde_json::json!({
                    "file": args.file,
                    "tool": args.tool,
                    "input": tool_input,
                    "out": args.out,
                    "timeout": args.timeout,
                }),
                dry_run: dry.dry_run,
                fields: common.fields,
                sender: common.sender,
            }
        }
        Cmd::Schema { input, common } => Parsed {
            command: "schema",
            input: to_value(&input)?,
            dry_run: false,
            fields: common.fields,
            sender: common.sender,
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
    let input = read_object(raw, "--input")?;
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
        sender: sub.try_get_one::<String>("sender").ok().flatten().cloned(),
    })
}

/// A JSON object given on the command line: the text itself, or `-` for stdin. `option` names the
/// option in messages.
fn read_object(raw: &str, option: &str) -> Result<Value, ControlError> {
    let text = if raw == "-" {
        if std::io::stdin().is_terminal() {
            return Err(ControlError::bad_input(format!(
                "`{option} -` reads stdin, but stdin is a terminal. Pipe the JSON in."
            )));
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
        .map_err(|e| ControlError::bad_input(format!("`{option}` is not valid JSON: {e}")))?;
    if !input.is_object() {
        return Err(ControlError::bad_input(format!(
            "`{option}` must be a JSON object."
        )));
    }
    Ok(input)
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
fn send(parsed: &Parsed, on_event: &mut dyn FnMut(Value)) -> Result<Value, ControlError> {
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
        sender: sender_name(parsed),
        inside_agent: std::env::var("MARGIN_AGENT").is_ok_and(|v| v == "1"),
    };
    // The same checks the app makes. A bad request never starts Margin.
    transport::prepare_request(request.clone())?;
    exchange(&request, reply_timeout(parsed), on_event)
}

/// How long to wait for each line of the answer. A command that waits for the turn gets its own
/// `--timeout` plus a margin, so the server's `timeout` error arrives before this one. `chat
/// --follow` without `--timeout` waits for as long as the connection stays open.
fn reply_timeout(parsed: &Parsed) -> Option<Duration> {
    let seconds = parsed.input.get("timeout").and_then(Value::as_u64);
    let margin = Duration::from_secs(30);
    match parsed.command {
        "wait" => Some(Duration::from_secs(seconds.unwrap_or(DEFAULT_TIMEOUT)) + margin),
        "send" if parsed.input["wait"] == true => {
            Some(Duration::from_secs(seconds.unwrap_or(DEFAULT_TIMEOUT)) + margin)
        }
        "chat" if parsed.input["follow"] == true => {
            seconds.map(|s| Duration::from_secs(s) + margin)
        }
        "export" if parsed.input["list"] != true => {
            Some(Duration::from_secs(seconds.unwrap_or(export::DEFAULT_TIMEOUT)) + margin)
        }
        "call" if !parsed.dry_run => {
            Some(Duration::from_secs(seconds.unwrap_or(tools::DEFAULT_TIMEOUT)) + margin)
        }
        "extensions" if parsed.input["action"] == "install" => {
            Some(Duration::from_secs(seconds.unwrap_or(DEFAULT_TIMEOUT)) + margin)
        }
        _ => Some(REPLY_TIMEOUT),
    }
}

/// The name a message shows as its sender: `--sender`, then `MARGIN_SENDER`, then for `send` the
/// name of the parent process. `None` lets Margin use `CLI`.
fn sender_name(parsed: &Parsed) -> Option<String> {
    let given = parsed
        .sender
        .clone()
        .or_else(|| std::env::var("MARGIN_SENDER").ok())
        .filter(|s| !s.is_empty());
    if given.is_some() || parsed.command != "send" {
        return given;
    }
    parent_name().filter(|name| validate::check_name(name).is_ok())
}

/// The executable name of the parent process, for example `claude`.
#[cfg(unix)]
fn parent_name() -> Option<String> {
    // SAFETY: getppid has no preconditions.
    let ppid = unsafe { libc::getppid() };
    let out = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &ppid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let comm = String::from_utf8(out.stdout).ok()?;
    let name = Path::new(comm.trim()).file_name()?.to_str()?.to_string();
    Some(name.trim_start_matches('-').to_string()).filter(|n| !n.is_empty())
}

#[cfg(not(unix))]
fn parent_name() -> Option<String> {
    None
}

/// Makes the path fields of `input` absolute against `cwd`. A path that fails the text rules stays
/// as it is, so validation reports it.
fn absolutize(command: &str, input: &mut Value, cwd: &Path) {
    let Some(def) = commands::find(command) else {
        return;
    };
    let absolute = |raw: &mut String| {
        if validate::check_path_text(raw).is_err() || Path::new(raw.as_str()).is_absolute() {
            return;
        }
        *raw = cwd.join(raw.as_str()).to_string_lossy().into_owned();
    };
    for field in def.path_fields {
        match input.get_mut(*field) {
            Some(Value::String(raw)) => absolute(raw),
            Some(Value::Array(items)) => {
                for item in items {
                    if let Value::String(raw) = item {
                        absolute(raw);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(unix)]
fn exchange(
    request: &Request,
    timeout: Option<Duration>,
    on_event: &mut dyn FnMut(Value),
) -> Result<Value, ControlError> {
    let dir = crate::support_dir();
    let stream = match transport::connect(&dir) {
        Some(stream) => stream,
        None => start_and_connect(&dir)?,
    };
    match transport::request(stream, request, timeout, on_event)? {
        Reply::Ok(result) => Ok(result),
        Reply::Err(err) => Err(err),
    }
}

#[cfg(not(unix))]
fn exchange(
    request: &Request,
    timeout: Option<Duration>,
    on_event: &mut dyn FnMut(Value),
) -> Result<Value, ControlError> {
    let _ = (request, timeout, on_event, START_TIMEOUT);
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
        "screenshot" | "undo" => {
            writeln!(out, "{}", result["message"].as_str().unwrap_or("Done."))
        }
        "selection" => match result["selection"].as_object() {
            None => writeln!(out, "Nothing is selected."),
            Some(selection) => {
                let _ = writeln!(
                    out,
                    "{}",
                    selection
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                );
                if let Some(address) = selection.get("address").and_then(Value::as_str) {
                    let _ = writeln!(out, "address: {address}");
                }
                if let Some(text) = selection.get("text").and_then(Value::as_str) {
                    let _ = writeln!(out, "{text}");
                }
                Ok(())
            }
        },
        "history" => {
            let entries = result["entries"].as_array().cloned().unwrap_or_default();
            if entries.is_empty() {
                return {
                    let _ = writeln!(out, "No history yet.");
                };
            }
            for entry in entries {
                let _ = writeln!(
                    out,
                    "{}  {}  {}{}{}  {}",
                    entry["id"].as_str().unwrap_or_default(),
                    entry["when"].as_str().unwrap_or_default(),
                    entry["kind"].as_str().unwrap_or_default(),
                    if entry["undone"] == true {
                        " (undone)"
                    } else {
                        ""
                    },
                    if entry["can_undo"] == true {
                        " (can undo)"
                    } else {
                        ""
                    },
                    entry["summary"].as_str().unwrap_or_default(),
                );
            }
            Ok(())
        }
        "open" | "stop" | "new" | "save" | "close" | "revert" => {
            writeln!(out, "{}", result["message"].as_str().unwrap_or("Done."))
        }
        "export" => {
            if let Some(formats) = result["formats"].as_array() {
                if formats.is_empty() {
                    let _ = writeln!(out, "This file's editor exports to no format.");
                }
                for format in formats {
                    let _ = writeln!(
                        out,
                        "{}  {} (.{}, {})",
                        format["id"].as_str().unwrap_or_default(),
                        format["label"].as_str().unwrap_or_default(),
                        format["extension"].as_str().unwrap_or_default(),
                        format["media_type"].as_str().unwrap_or_default(),
                    );
                    for option in format["options"].as_array().into_iter().flatten() {
                        let _ = writeln!(
                            out,
                            "  --option {}=<{}>  {} (default {})",
                            option["id"].as_str().unwrap_or_default(),
                            option["type"].as_str().unwrap_or_default(),
                            option["label"].as_str().unwrap_or_default(),
                            option["default"],
                        );
                    }
                }
                return;
            }
            let _ = writeln!(out, "{}", result["message"].as_str().unwrap_or("Done."));
            for warning in result["warnings"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "Warning: {}", warning.as_str().unwrap_or_default());
            }
            Ok(())
        }
        "tools" => {
            if let Some(tool) = result["tool"].as_object() {
                let text = |key: &str| tool.get(key).and_then(Value::as_str).unwrap_or_default();
                let _ = writeln!(
                    out,
                    "{}  ({})",
                    text("name"),
                    if tool.get("read_only") == Some(&Value::Bool(true)) {
                        "reads the file"
                    } else {
                        "changes the file"
                    }
                );
                let _ = writeln!(out, "{}", text("description"));
                let _ = writeln!(
                    out,
                    "input_schema: {}",
                    serde_json::to_string_pretty(&tool["input_schema"]).unwrap_or_default()
                );
                return;
            }
            let list = result["tools"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                let _ = writeln!(out, "This file's editor has no tools for agents.");
            }
            let width = list
                .iter()
                .filter_map(|t| t["name"].as_str())
                .map(|n| n.chars().count())
                .max()
                .unwrap_or(0);
            for tool in list {
                let _ = writeln!(
                    out,
                    "{:width$}  {}  {}",
                    tool["name"].as_str().unwrap_or_default(),
                    if tool["read_only"] == true {
                        "read "
                    } else {
                        "write"
                    },
                    tool["summary"].as_str().unwrap_or_default(),
                );
            }
            Ok(())
        }
        "call" => match &result["result"] {
            Value::String(text) => {
                let _ = out.write_all(text.as_bytes());
                if !text.ends_with('\n') {
                    let _ = writeln!(out);
                }
                Ok(())
            }
            Value::Null => writeln!(out, "{}", result["message"].as_str().unwrap_or("Done.")),
            other => writeln!(
                out,
                "{}",
                serde_json::to_string_pretty(other).unwrap_or_default()
            ),
        },
        "agents" => {
            for agent in result["agents"].as_array().into_iter().flatten() {
                let mut notes: Vec<&str> = Vec::new();
                if agent["default"] == true {
                    notes.push("default");
                }
                if agent["installed"] != true {
                    notes.push("not installed");
                }
                if agent["hidden"] == true {
                    notes.push("hidden");
                }
                match agent["takes_images"].as_bool() {
                    Some(true) => notes.push("takes images"),
                    Some(false) => notes.push("no images"),
                    None => {}
                }
                let _ = writeln!(
                    out,
                    "{}  {}  ({})",
                    agent["id"].as_str().unwrap_or_default(),
                    agent["name"].as_str().unwrap_or_default(),
                    notes.join(", ")
                );
            }
            Ok(())
        }
        "models" => {
            if result["known"] != true {
                writeln!(
                    out,
                    "The models of {} are not known yet. They show once the agent has started in a chat.",
                    result["agent"].as_str().unwrap_or_default()
                )
            } else {
                for model in result["models"].as_array().into_iter().flatten() {
                    let id = model["id"].as_str().unwrap_or_default();
                    let mark = if result["current"].as_str() == Some(id) {
                        "*"
                    } else {
                        " "
                    };
                    let _ = writeln!(
                        out,
                        "{mark} {id}  {}",
                        model["name"].as_str().unwrap_or_default()
                    );
                }
                Ok(())
            }
        }
        "extensions" => {
            if let Some(list) = result["extensions"].as_array() {
                for ext in list {
                    let installed = ext["installed_version"].as_str();
                    let latest = ext["latest_version"].as_str().unwrap_or("?");
                    let state = match installed {
                        Some(v) if ext["update_available"] == true => {
                            format!("installed {v}, update {latest}")
                        }
                        Some(v) => format!("installed {v}"),
                        None => format!("not installed, {latest} available"),
                    };
                    let types: Vec<&str> = ext["file_types"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    let opens = if types.is_empty() {
                        "no file types".to_string()
                    } else {
                        types.join(" ")
                    };
                    let _ = writeln!(
                        out,
                        "{}  {}  {state}  opens: {opens}",
                        ext["id"].as_str().unwrap_or_default(),
                        ext["name"].as_str().unwrap_or_default(),
                    );
                }
                if let Some(note) = catalog_note(result) {
                    let _ = writeln!(out, "{note}");
                }
                Ok(())
            } else {
                writeln!(out, "{}", result["message"].as_str().unwrap_or("Done."))
            }
        }
        "settings" => {
            if let Some(settings) = result["settings"].as_object() {
                for (key, value) in settings {
                    let text = match value {
                        Value::String(s) => s.clone(),
                        Value::Null => "(agent's own)".to_string(),
                        other => other.to_string(),
                    };
                    let _ = writeln!(out, "{key} = {text}");
                }
                Ok(())
            } else {
                writeln!(out, "{}", result["message"].as_str().unwrap_or("Done."))
            }
        }
        "send" | "wait" => {
            if let Some(message) = result["message"].as_str() {
                let _ = writeln!(out, "{message}");
            }
            let state = result["state"].as_str().unwrap_or_default();
            if matches!(
                state,
                "done" | "failed" | "stopped" | "needs_approval" | "idle"
            ) {
                let _ = writeln!(out, "State: {state}");
            }
            if let Some(request) = result["request"].as_object() {
                let _ = writeln!(
                    out,
                    "Request {} ({}): {}",
                    request
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    request
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    request
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
            }
            match result["text"].as_str().filter(|t| !t.is_empty()) {
                Some(text) => writeln!(out, "\n{text}"),
                None => Ok(()),
            }
        }
        "chat" => {
            for item in result["items"].as_array().cloned().unwrap_or_default() {
                let who = match item["sender"].as_str() {
                    Some(sender) => format!("user from {sender}"),
                    None => item["kind"].as_str().unwrap_or_default().to_string(),
                };
                let _ = writeln!(out, "[{who}] {}", item["text"].as_str().unwrap_or_default());
            }
            if result["truncated"] == true {
                eprintln!(
                    "margin: last {} of {} items",
                    result["items"].as_array().map_or(0, Vec::len),
                    result["total_items"]
                );
            }
            Ok(())
        }
        _ => writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(result).unwrap_or_default()
        ),
    };
}

/// The line `margin extensions` prints when the last read of the catalog failed. With a list in
/// use the failure only means the list may be old.
fn catalog_note(result: &Value) -> Option<String> {
    let error = result["catalog_error"].as_str()?;
    if result["catalog_loaded"].as_bool() != Some(true) {
        return Some(format!("The catalog could not be read: {error}"));
    }
    let error = error.trim_end_matches('.');
    let age = match result["catalog_age_seconds"].as_u64() {
        Some(s) if s >= 60 => format!("{} min ago", s / 60),
        _ => "less than a minute ago".to_string(),
    };
    Some(format!(
        "The extension list could not be refreshed: {error}. It was read {age}."
    ))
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
    fn file_commands_refuse_bad_options_with_a_json_error_not_the_app() {
        for name in ["new", "save", "close", "revert"] {
            assert!(is_command(OsStr::new(name)), "{name}");
            let err = parse_err(&[name, "--bogus", "x"]);
            assert_eq!(err.code, ErrorCode::BadInput, "{name}");
            assert_eq!(err.exit_code(), 2, "{name}");
            assert_eq!(parse_err(&[name]).code, ErrorCode::BadInput, "{name}");
            let ok = parse_ok(&[name, "a.md", "--dry-run"]);
            assert_eq!(ok.command, name);
            assert!(ok.dry_run);
        }
    }

    #[test]
    fn approve_and_deny_take_a_file_and_a_request() {
        for name in ["approve", "deny"] {
            let ok = parse_ok(&[name, "n.md", "r3", "--dry-run"]);
            assert_eq!(ok.command, name);
            assert!(ok.dry_run);
            assert_eq!(ok.input["request"], "r3");
            assert_eq!(parse_err(&[name, "n.md"]).code, ErrorCode::BadInput);
        }
    }

    #[test]
    fn help_agent_is_the_shipped_skill_file() {
        let shipped =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/SKILL.md")).unwrap();
        assert_eq!(crate::SKILL, shipped);
        assert!(crate::SKILL.contains("--dry-run"));
        assert!(!crate::SKILL.contains('\u{2014}'));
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
    fn send_options_become_the_input_object() {
        let parsed = parse_ok(&[
            "send",
            "n.md",
            "Shorten the intro",
            "--attach",
            "a.png",
            "--attach",
            "b.png",
            "--agent",
            "claude",
            "--wait",
            "--timeout",
            "5",
            "--sender",
            "me",
        ]);
        assert_eq!(parsed.command, "send");
        assert_eq!(
            parsed.input,
            json!({
                "file": "n.md", "text": "Shorten the intro", "prompt_file": null,
                "attach": ["a.png", "b.png"], "agent": "claude", "model": null,
                "wait": true, "timeout": 5
            })
        );
        assert_eq!(parsed.sender.as_deref(), Some("me"));
        // The message may come from a prompt file alone.
        let file = parse_ok(&["send", "n.md", "--prompt-file", "brief.md", "--dry-run"]);
        assert_eq!(file.input["text"], "");
        assert!(file.dry_run);
        let follow = parse_ok(&["chat", "n.md", "--last", "10", "--follow"]);
        assert_eq!(follow.input["last"], 10);
        assert_eq!(follow.input["follow"], true);
    }

    #[test]
    fn tools_takes_a_file_and_an_optional_name() {
        let all = parse_ok(&["tools", "f.md"]);
        assert_eq!(all.command, "tools");
        assert_eq!(all.input, json!({"file": "f.md", "name": null}));
        let one = parse_ok(&["tools", "f.md", "write_range", "--json"]);
        assert_eq!(one.input, json!({"file": "f.md", "name": "write_range"}));
        assert!(!one.dry_run);
    }

    #[test]
    fn call_input_is_the_tools_arguments_not_the_whole_request() {
        let call = parse_ok(&[
            "call",
            "f.md",
            "replace_text",
            "--input",
            r#"{"old_text":"a","new_text":"b"}"#,
            "--dry-run",
            "-o",
            "shot.png",
            "--timeout",
            "9",
        ]);
        assert_eq!(call.command, "call");
        assert!(call.dry_run);
        assert_eq!(
            call.input,
            json!({
                "file": "f.md", "tool": "replace_text",
                "input": {"old_text": "a", "new_text": "b"},
                "out": "shot.png", "timeout": 9
            })
        );
        // The positional arguments next to `--input` are not refused, and the arguments default
        // to an empty object.
        let bare = parse_ok(&["call", "f.md", "read_document"]);
        assert_eq!(bare.input["input"], json!({}));
        assert_eq!(bare.input["out"], Value::Null);
    }

    #[test]
    fn call_refuses_arguments_that_are_not_a_json_object() {
        for bad in ["[1]", "nope", "\"text\""] {
            let err = parse_err(&["call", "f.md", "t", "--input", bad]);
            assert_eq!(err.code, ErrorCode::BadInput, "{bad}");
        }
        let err = parse_err(&["call", "f.md"]);
        assert_eq!(err.code, ErrorCode::BadInput);
    }

    #[test]
    fn a_call_waits_for_its_own_timeout_and_a_dry_run_does_not() {
        let call = parse_ok(&["call", "f.md", "t", "--timeout", "10"]);
        assert_eq!(reply_timeout(&call), Some(Duration::from_secs(10 + 30)),);
        let default = parse_ok(&["call", "f.md", "t"]);
        assert_eq!(
            reply_timeout(&default),
            Some(Duration::from_secs(tools::DEFAULT_TIMEOUT + 30))
        );
        let dry = parse_ok(&["call", "f.md", "t", "--dry-run"]);
        assert_eq!(reply_timeout(&dry), Some(REPLY_TIMEOUT));
    }

    #[test]
    fn export_options_become_the_input_object() {
        let list = parse_ok(&["export", "f.xtest", "--list", "--json"]);
        assert_eq!(list.command, "export");
        assert_eq!(
            list.input,
            json!({"file": "f.xtest", "list": true, "format": null, "out": null, "overwrite": false, "timeout": null})
        );
        let run = parse_ok(&[
            "export",
            "f.xtest",
            "--format",
            "page",
            "--out",
            "o.html",
            "--force",
            "--timeout",
            "9",
            "--dry-run",
        ]);
        assert_eq!(
            run.input,
            json!({
                "file": "f.xtest", "list": false, "format": "page", "out": "o.html",
                "overwrite": true, "timeout": 9
            })
        );
        assert!(run.dry_run);
        assert_eq!(
            reply_timeout(&run),
            Some(Duration::from_secs(9) + Duration::from_secs(30))
        );
        assert_eq!(reply_timeout(&list), Some(REPLY_TIMEOUT));
        let bare = parse_ok(&["export", "f.xtest", "--format", "page"]);
        assert_eq!(
            reply_timeout(&bare),
            Some(Duration::from_secs(commands::export::DEFAULT_TIMEOUT + 30))
        );
    }

    #[test]
    fn export_option_flags_become_the_options_map() {
        let run = parse_ok(&[
            "export",
            "f.xtest",
            "--format",
            "text",
            "--option",
            "upper=true",
            "--option",
            "width=80",
        ]);
        assert_eq!(
            run.input,
            json!({
                "file": "f.xtest", "list": false, "format": "text", "out": null,
                "overwrite": false, "timeout": null,
                "options": {"upper": "true", "width": "80"}
            })
        );
        for bad in [
            &["export", "f.xtest", "--format", "text", "--option", "upper"][..],
            &["export", "f.xtest", "--format", "text", "--option", "=x"][..],
            &[
                "export", "f.xtest", "--format", "text", "--option", "a=1", "--option", "a=2",
            ][..],
        ] {
            assert!(parse(&bad.iter().map(OsString::from).collect::<Vec<_>>()).is_err());
        }
    }

    #[test]
    fn the_app_commands_become_input_objects() {
        let agents = parse_ok(&["agents"]);
        assert_eq!(agents.command, "agents");
        assert_eq!(agents.input, json!({}));
        let models = parse_ok(&["models", "--agent", "fake"]);
        assert_eq!(models.input, json!({"agent": "fake"}));
        let list = parse_ok(&["extensions"]);
        assert_eq!(
            list.input,
            json!({"action": null, "id": null, "timeout": null})
        );
        let install = parse_ok(&["extensions", "install", "wordcraft", "--dry-run"]);
        assert_eq!(
            install.input,
            json!({"action": "install", "id": "wordcraft", "timeout": null})
        );
        assert!(install.dry_run);
        assert_eq!(
            reply_timeout(&install),
            Some(Duration::from_secs(DEFAULT_TIMEOUT + 30))
        );
        assert_eq!(
            reply_timeout(&parse_ok(&["extensions"])),
            Some(REPLY_TIMEOUT)
        );
        let remove = parse_ok(&["extensions", "remove", "wordcraft"]);
        assert_eq!(remove.input["action"], "remove");
        let set = parse_ok(&["settings", "set", "theme", "dark"]);
        assert_eq!(
            set.input,
            json!({"action": "set", "key": "theme", "value": "dark"})
        );
        let get = parse_ok(&["settings", "get"]);
        assert_eq!(get.input["action"], "get");
        let from_json = parse_ok(&[
            "settings",
            "--input",
            r#"{"action":"set","key":"text_size","value":16}"#,
        ]);
        assert_eq!(from_json.input["value"], 16);
        assert_eq!(
            parse_err(&["extensions", "frobnicate"]).code,
            ErrorCode::BadInput
        );
        assert_eq!(
            parse_err(&["settings", "set", "theme", "dark", "--input", "{}"]).code,
            ErrorCode::BadInput
        );
    }

    #[test]
    fn document_commands_become_the_input_object() {
        let shot = parse_ok(&[
            "screenshot",
            "f.md",
            "-o",
            "out.png",
            "--focus",
            "--dry-run",
        ]);
        assert_eq!(shot.command, "screenshot");
        assert_eq!(
            shot.input,
            json!({"file": "f.md", "out": "out.png", "focus": true})
        );
        assert!(shot.dry_run);
        let undo = parse_ok(&["undo", "f.md", "s4"]);
        assert_eq!(undo.input, json!({"file": "f.md", "step": "s4"}));
        let selection = parse_ok(&["selection", "f.md"]);
        assert_eq!(selection.input, json!({"file": "f.md"}));
        let history = parse_ok(&["history", "f.md", "--json"]);
        assert_eq!(history.command, "history");
    }

    #[test]
    fn extensions_says_when_the_list_could_not_be_refreshed() {
        let stale = json!({
            "catalog_loaded": true,
            "catalog_error": "Margin can't load the extension catalog. no network.",
            "catalog_age_seconds": 5 * 60 + 10,
        });
        assert_eq!(
            catalog_note(&stale).as_deref(),
            Some(
                "The extension list could not be refreshed: Margin can't load the extension catalog. no network. It was read 5 min ago."
            )
        );
        let fresh =
            json!({"catalog_loaded": true, "catalog_error": "x", "catalog_age_seconds": 59});
        assert!(
            catalog_note(&fresh)
                .unwrap()
                .ends_with("It was read less than a minute ago.")
        );
        let none = json!({"catalog_loaded": false, "catalog_error": "offline"});
        assert_eq!(
            catalog_note(&none).as_deref(),
            Some("The catalog could not be read: offline")
        );
        assert_eq!(catalog_note(&json!({"catalog_loaded": true})), None);
    }

    #[test]
    fn a_waiting_command_gets_a_longer_read_timeout() {
        let wait = parse_ok(&["wait", "n.md", "--timeout", "100"]);
        assert_eq!(reply_timeout(&wait), Some(Duration::from_secs(130)));
        let plain = parse_ok(&["send", "n.md", "x"]);
        assert_eq!(reply_timeout(&plain), Some(REPLY_TIMEOUT));
        let follow = parse_ok(&["chat", "n.md", "--follow"]);
        assert_eq!(reply_timeout(&follow), None);
    }

    #[test]
    fn relative_attachments_become_absolute() {
        let work = crate::abs("work");
        let (b, a) = (crate::abs("abs/b.png"), crate::abs("work/a.png"));
        let mut input =
            json!({"file": "n.md", "attach": ["a.png", b.to_str().unwrap(), "%2e%2e/c"]});
        absolutize("send", &mut input, &work);
        assert_eq!(
            input["attach"],
            json!([a.to_str().unwrap(), b.to_str().unwrap(), "%2e%2e/c"])
        );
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
    fn export_help_says_the_timeout_counts_from_the_last_progress() {
        let help = help_of("export");
        assert!(help.contains("without news from the editor"), "{help}");
        assert!(help.contains("counted again from each report"), "{help}");
    }

    #[test]
    fn top_level_help_says_files_open() {
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("Run margin <file>... to open files in Margin."));
    }

    #[test]
    fn help_is_shown_not_failed() {
        assert!(matches!(
            parse(&argv(&["open", "--help"])),
            Err(ParseFailure::Display(_))
        ));
        assert!(help_of("open").contains("--focus"));
    }

    #[test]
    fn relative_paths_become_absolute() {
        let work = crate::abs("work");
        let mut input = json!({"file": "n.md"});
        absolutize("open", &mut input, &work);
        assert_eq!(
            input,
            json!({"file": crate::abs("work/n.md").to_str().unwrap()})
        );
        let mut bad = json!({"file": "%2e%2e/x"});
        absolutize("open", &mut bad, &work);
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
            sender: None,
        };
        assert_eq!(
            send(&parsed, &mut |_| {}).unwrap_err().code,
            ErrorCode::BadPath
        );
        let escaped = Parsed {
            command: "read",
            input: json!({"file": "%2e%2e/x.md"}),
            dry_run: false,
            fields: None,
            sender: None,
        };
        assert_eq!(
            send(&escaped, &mut |_| {}).unwrap_err().code,
            ErrorCode::BadPath
        );
    }
}
