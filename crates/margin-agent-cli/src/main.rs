//! `margin-agent-cli`: drives margin-agent end to end without a UI.
//!
//! ```text
//! margin-agent-cli --agent fake --file notes.md "add a summary heading"
//! margin-agent-cli --file notes.md --undo
//! margin-agent-cli --file notes.md --history
//! margin-agent-cli --file notes.md                 # resume and show the chat
//! margin-agent-cli --list-agents
//! margin-agent-cli mcp-shim <socket>                # started by the agent
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use margin_agent::client::AgentPool;
use margin_agent::events::SessionEvent;
use margin_agent::file_chat::{self, SessionStart};
use margin_agent::mcp::{ShimCommand, run_shim_from_env};
use margin_agent::policy::AutoPolicy;
use margin_agent::registry::{AgentSpec, Launch, Registry};
use margin_agent::{DataDir, FileChat, FileChatOptions, MemoryDocument};

const USAGE: &str = "usage:
  margin-agent-cli [--agent ID] --file PATH [--file PATH ...] [--model ID] [--new] [--json]
                   [--cancel-after MS] [PROMPT]
  margin-agent-cli --file PATH --undo [--entry ID]
  margin-agent-cli --file PATH --history | --transcript
  margin-agent-cli --list-agents
  margin-agent-cli mcp-shim SOCKET

Without a prompt, the CLI opens (and resumes) each file's chat and prints its transcript.
Data lives in $MARGIN_DATA_DIR, default ~/Library/Application Support/Margin
(on Linux $XDG_DATA_HOME/margin, default ~/.local/share/margin).";

#[derive(Debug, Default)]
struct Args {
    agent: Option<String>,
    files: Vec<PathBuf>,
    model: Option<String>,
    prompt: Option<String>,
    undo: bool,
    entry: Option<String>,
    history: bool,
    transcript: bool,
    list_agents: bool,
    new_session: bool,
    json: bool,
    cancel_after: Option<u64>,
}

fn parse_args(mut it: impl Iterator<Item = String>) -> anyhow::Result<Args> {
    let mut args = Args::default();
    let mut rest = Vec::new();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .ok_or_else(|| anyhow::anyhow!("{name} needs a value\n\n{USAGE}"))
        };
        match arg.as_str() {
            "--agent" => args.agent = Some(value("--agent")?),
            "--file" => args.files.push(PathBuf::from(value("--file")?)),
            "--model" => args.model = Some(value("--model")?),
            "--entry" => args.entry = Some(value("--entry")?),
            "--cancel-after" => args.cancel_after = Some(value("--cancel-after")?.parse()?),
            "--undo" => args.undo = true,
            "--history" => args.history = true,
            "--transcript" => args.transcript = true,
            "--list-agents" => args.list_agents = true,
            "--new" => args.new_session = true,
            "--json" => args.json = true,
            "-h" | "--help" => anyhow::bail!("{USAGE}"),
            s if s.starts_with("--") => anyhow::bail!("unknown option {s}\n\n{USAGE}"),
            _ => rest.push(arg),
        }
    }
    if !rest.is_empty() {
        args.prompt = Some(rest.join(" "));
    }
    Ok(args)
}

fn main() -> std::process::ExitCode {
    init_log();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let result = runtime.block_on(async move {
        if argv.first().map(String::as_str) == Some("mcp-shim") {
            // Without a socket argument the shim reads MARGIN_MCP_SOCKET.
            return run_shim_from_env(argv.get(1).map(Path::new)).await;
        }
        run(parse_args(argv.into_iter())?).await
    });
    // Agent processes and MCP tasks end with the runtime.
    runtime.shutdown_timeout(Duration::from_secs(2));
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn registry(data: &DataDir) -> anyhow::Result<Registry> {
    let mut registry = Registry::load(&data.agents_config())?;
    let fake = std::env::var_os("MARGIN_FAKE_AGENT")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|d| d.join("margin-fake-agent")))
        });
    if let Some(fake) = fake {
        registry.add(AgentSpec {
            id: "fake".into(),
            name: "Fake agent (tests)".into(),
            launches: vec![Launch {
                command: fake.to_string_lossy().into_owned(),
                args: Vec::new(),
                requires: Vec::new(),
            }],
            env: Default::default(),
            multi_session: true,
            mcp_env: false,
        });
    }
    Ok(registry)
}

async fn run(args: Args) -> anyhow::Result<()> {
    let data = DataDir::from_env()?;
    let registry = registry(&data)?;

    if args.list_agents {
        for agent in registry.detect() {
            match agent.launch {
                Some(l) => println!(
                    "{:<12} {:<20} installed: {} {}",
                    agent.spec.id,
                    agent.spec.name,
                    l.program.display(),
                    l.args.join(" ")
                ),
                None => println!(
                    "{:<12} {:<20} not installed",
                    agent.spec.id, agent.spec.name
                ),
            }
        }
        return Ok(());
    }

    if args.files.is_empty() {
        anyhow::bail!("give at least one --file\n\n{USAGE}");
    }
    let files: Vec<PathBuf> = args
        .files
        .iter()
        .map(|f| absolute(f))
        .collect::<anyhow::Result<_>>()?;

    if args.undo {
        for path in &files {
            let doc = MemoryDocument::new(read_text(path)?);
            let entry = file_chat::undo(&data, path, &doc, args.entry.as_deref())?;
            println!("{}: {} ({})", path.display(), entry.summary, entry.id);
        }
        return Ok(());
    }
    if args.history {
        for path in &files {
            let history = margin_agent::history::History::open(&data, &canonical(path))?;
            println!("{}", path.display());
            for e in history.entries() {
                let by = match &e.by {
                    margin_agent::history::Author::Agent { agent } => agent.as_str(),
                    margin_agent::history::Author::Person => "person",
                };
                let kind = match &e.kind {
                    margin_agent::history::EntryKind::Change => "change".to_string(),
                    margin_agent::history::EntryKind::Undo { undoes } => {
                        format!("undo of {undoes}")
                    }
                };
                println!("  {}  {:<12} {:<24} {}", e.id, by, kind, e.summary);
            }
        }
        return Ok(());
    }
    if args.transcript {
        let store = margin_agent::chat_store::ChatStore::new(&data);
        for path in &files {
            match store.load(&canonical(path))? {
                Some(record) => print_record(&record, args.json)?,
                None => println!("{}: no saved chat", path.display()),
            }
        }
        return Ok(());
    }

    let store = margin_agent::chat_store::ChatStore::new(&data);
    let agent_id = match &args.agent {
        Some(a) => a.clone(),
        None => store
            .load(&canonical(&files[0]))?
            .and_then(|r| r.agent)
            .unwrap_or_else(|| "claude-code".into()),
    };
    let pool = AgentPool::new(registry, Arc::new(AutoPolicy));
    let conn = pool.connect(&agent_id).await?;
    let exe = std::env::current_exe()?;
    let mut options =
        FileChatOptions::new(data.clone(), ShimCommand::new(exe, vec!["mcp-shim".into()]));
    options.resume = !args.new_session;

    let mut chats = Vec::new();
    for path in &files {
        let doc = Arc::new(MemoryDocument::new(read_text(path)?));
        let chat = FileChat::open(conn.clone(), path, doc, &options).await?;
        let start = match chat.start() {
            SessionStart::New => "new session".to_string(),
            SessionStart::Loaded { replayed } => {
                format!("resumed session (agent replayed {replayed} updates)")
            }
            SessionStart::LoadFailed { reason } => {
                format!("new session; could not resume: {reason}")
            }
        };
        status(
            args.json,
            serde_json::json!({"type": "session", "file": chat.path(), "agent": agent_id,
                "session_id": chat.session_id(), "start": start,
                "models": chat.models()}),
            &format!(
                "[session] {} · {} · {} · {}",
                chat.path().display(),
                agent_id,
                chat.session_id(),
                start
            ),
        );
        chats.push(chat);
    }

    for chat in &mut chats {
        if let Some(model) = &args.model {
            chat.set_model(model).await?;
            let current = chat.models().map(|m| m.current_name().to_string());
            status(
                args.json,
                serde_json::json!({"type": "model", "current": current}),
                &format!("[model] {}", current.unwrap_or_default()),
            );
        }
        let Some(prompt) = &args.prompt else {
            print_record(chat.transcript(), args.json)?;
            continue;
        };
        if let Some(ms) = args.cancel_after {
            let canceller = chat.canceller();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                let _ = canceller.cancel();
            });
        }
        let json = args.json;
        let mut in_message = false;
        let outcome = chat
            .prompt(prompt, |event| print_event(event, json, &mut in_message))
            .await?;
        if in_message {
            println!();
        }
        status(
            args.json,
            serde_json::json!({"type": "turn", "file": chat.path(), "stop_reason": outcome.stop_reason,
                "changed": outcome.changed, "saves": outcome.saves,
                "entry": outcome.entry, "tools": outcome.tools.iter().map(|t| &t.tool).collect::<Vec<_>>(),
                "external_reload": outcome.external_reload,
                "external_conflict": outcome.external_conflict}),
            &format!(
                "[turn] stop: {} · changed: {} · saves: {} · history: {}",
                outcome.stop_reason,
                outcome.changed,
                outcome.saves,
                outcome
                    .entry
                    .as_ref()
                    .map(|e| e.id.as_str())
                    .unwrap_or("none")
            ),
        );
    }
    Ok(())
}

fn status(json: bool, value: serde_json::Value, text: &str) {
    if json {
        println!("{value}");
    } else {
        println!("{text}");
    }
}

fn print_event(event: &SessionEvent, json: bool, in_message: &mut bool) {
    if json {
        if let Ok(line) = serde_json::to_string(event) {
            println!("{line}");
        }
        return;
    }
    if let SessionEvent::AgentMessage { text } = event {
        print!("{text}");
        *in_message = true;
        return;
    }
    if *in_message {
        println!();
        *in_message = false;
    }
    match event {
        SessionEvent::AgentThought { text } => println!("[thought] {text}"),
        SessionEvent::UserMessage { text } => println!("[you] {text}"),
        SessionEvent::ToolCall {
            title,
            kind,
            status,
            ..
        } => println!("[tool] {title} ({kind}, {status:?})"),
        SessionEvent::ToolCallUpdate {
            id,
            status: Some(status),
            ..
        } => println!("[tool] {id} → {status:?}"),
        SessionEvent::Plan { entries } => {
            for e in entries {
                println!("[plan] {} ({})", e.content, e.status);
            }
        }
        SessionEvent::DocumentChanged { change } => println!("[document] changed via {change:?}"),
        SessionEvent::PermissionDecided { title, allowed } => {
            println!(
                "[permission] {title}: {}",
                if *allowed { "allowed" } else { "rejected" }
            )
        }
        SessionEvent::Saved { bytes } => println!("[saved] {bytes} bytes"),
        SessionEvent::HistoryRecorded { entry } => {
            println!("[history] {} {}", entry.id, entry.summary)
        }
        SessionEvent::Notice { text } => println!("[notice] {text}"),
        SessionEvent::Commands { commands } => println!("[commands] {}", commands.len()),
        SessionEvent::ExternalChangeConflict => {
            println!("[notice] the file changed on disk too; kept Margin's version")
        }
        _ => {}
    }
}

fn print_record(record: &margin_agent::chat_store::ChatRecord, json: bool) -> anyhow::Result<()> {
    use margin_agent::chat_store::TranscriptItem;
    // The current agent's chat; an empty one when it has none yet.
    let empty = margin_agent::chat_store::AgentChat::default();
    let chat = record.current().unwrap_or(&empty);
    if json {
        println!(
            "{}",
            serde_json::json!({"type": "transcript", "file": record.path, "agent": record.agent,
                "session_id": chat.session_id, "items": chat.items})
        );
        return Ok(());
    }
    println!("[transcript] {} items", chat.items.len());
    for item in &chat.items {
        match item {
            TranscriptItem::User { text, .. } => println!("  you: {text}"),
            TranscriptItem::Agent { text } => println!("  agent: {text}"),
            TranscriptItem::Thought { text } => println!("  thought: {text}"),
            TranscriptItem::ToolCall { title, status, .. } => {
                println!("  tool: {title} ({status:?})")
            }
            TranscriptItem::Plan { entries } => println!("  plan: {} steps", entries.len()),
            TranscriptItem::Edited { summary, bytes, .. } => {
                println!("  edited: {summary} ({bytes} bytes)")
            }
            TranscriptItem::Notice { text } => println!("  notice: {text}"),
        }
    }
    Ok(())
}

fn absolute(path: &Path) -> anyhow::Result<PathBuf> {
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    })
}

fn canonical(path: &Path) -> PathBuf {
    margin_agent::policy::canonical(path)
}

fn read_text(path: &Path) -> anyhow::Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!("{} is not UTF-8 text", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(anyhow::anyhow!("{}: {e}", path.display())),
    }
}

/// Log to stderr when `MARGIN_LOG` is `debug` or `trace`.
fn init_log() {
    struct Stderr;
    impl log::Log for Stderr {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            eprintln!("[{}] {}", record.level(), record.args());
        }
        fn flush(&self) {}
    }
    let level = match std::env::var("MARGIN_LOG").as_deref() {
        Ok("trace") => log::LevelFilter::Trace,
        Ok("debug") => log::LevelFilter::Debug,
        Ok("info") => log::LevelFilter::Info,
        _ => return,
    };
    if log::set_logger(&Stderr).is_ok() {
        log::set_max_level(level);
    }
}
