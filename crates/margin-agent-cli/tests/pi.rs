//! Pi, the real release and the vendored pi-acp, against a fake model server on 127.0.0.1.
//!
//! Ignored by default because it needs the Pi release. Download and unpack it, then point
//! `MARGIN_TEST_PI` at the unpacked folder (the one that holds the `pi` executable):
//!
//! ```text
//! curl -LO https://github.com/earendil-works/pi/releases/download/v1.12.0/pi-darwin-arm64.tar.gz
//! shasum -a 256 pi-darwin-arm64.tar.gz   # fbf4a8baf545d3f020c75f69bc4a4222ccad5c30a526c17d54716d7c7069f208
//! mkdir pi-1.12.0 && tar -xzf pi-darwin-arm64.tar.gz -C pi-1.12.0
//! MARGIN_TEST_PI=$PWD/pi-1.12.0/pi cargo test -p margin-agent-cli --test pi -- --ignored --nocapture
//! ```
//!
//! The fake model answers the first request of a turn with a call to
//! `mcp__margin__replace_text` and the next one with text. What to replace comes from a marker in
//! the person's message: `[[replace OLD=>NEW]]`.

// Pi's release is a macOS archive and its launcher is a shell script, so this runs on Unix only.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use margin_agent::client::AgentPool;
use margin_agent::mcp::ShimCommand;
use margin_agent::pi::{PiHome, write_launcher, write_runtime_files};
use margin_agent::policy::AutoPolicy;
use margin_agent::registry::Registry;
use margin_agent::{DataDir, FileChat, FileChatOptions, MemoryDocument, TextBuffer};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Every request body the fake model server got.
type Requests = Arc<Mutex<Vec<Value>>>;

/// An OpenAI-compatible chat completions server on a random 127.0.0.1 port.
async fn fake_model() -> (u16, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests: Requests = Arc::default();
    let seen = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let _ = serve(stream, seen).await;
            });
        }
    });
    (port, requests)
}

async fn serve(mut stream: TcpStream, seen: Requests) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let (head_len, content_len) = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            break (pos + 4, len);
        }
    };
    while buf.len() < head_len + content_len {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf[..head_len]).into_owned();
    let body: Value = serde_json::from_slice(&buf[head_len..]).unwrap_or(Value::Null);
    if !head.starts_with("POST ") || !head.contains("/chat/completions") {
        stream
            .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await?;
        return Ok(());
    }
    seen.lock().unwrap().push(body.clone());
    let sse = reply(&body);
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        sse.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(sse.as_bytes()).await?;
    stream.shutdown().await
}

fn chunk(delta: Value, finish: Option<&str>) -> String {
    let v = json!({
        "id": "chatcmpl-fake", "object": "chat.completion.chunk", "created": 0, "model": "fake-model",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    });
    format!("data: {v}\n\n")
}

/// The reply to one request: a text answer once a tool result is in the conversation, a call to
/// `mcp__margin__replace_text` before.
fn reply(body: &Value) -> String {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let has_tool_result = messages.iter().any(|m| m["role"] == "tool");
    let mut out = String::new();
    if has_tool_result {
        out += &chunk(
            json!({"role": "assistant", "content": "Done, I made the edit."}),
            None,
        );
        out += &chunk(json!({}), Some("stop"));
    } else {
        let user = messages
            .iter()
            .rev()
            .find(|m| m["role"] == "user")
            .map(|m| m["content"].to_string())
            .unwrap_or_default();
        let marker = user
            .split("[[replace ")
            .nth(1)
            .and_then(|rest| rest.split("]]").next())
            .unwrap_or("");
        let (old, new) = marker.split_once("=>").unwrap_or(("", ""));
        let args = json!({"old_text": old, "new_text": new}).to_string();
        out += &chunk(
            json!({"role": "assistant", "tool_calls": [{
                "index": 0, "id": "call_1", "type": "function",
                "function": {"name": "mcp__margin__replace_text", "arguments": args},
            }]}),
            None,
        );
        out += &chunk(json!({}), Some("tool_calls"));
    }
    out + "data: [DONE]\n\n"
}

/// Margin's support folder with the real Pi, the adapter, the launcher and a model config that
/// points at the fake server.
struct Setup {
    root: tempfile::TempDir,
    home: PiHome,
    user_home: PathBuf,
    requests: Requests,
}

fn real_pi() -> PathBuf {
    let dir = std::env::var_os("MARGIN_TEST_PI")
        .map(PathBuf::from)
        .expect("set MARGIN_TEST_PI to the unpacked Pi folder (see the top of this file)");
    assert!(dir.join("pi").is_file(), "{} has no `pi`", dir.display());
    dir
}

impl Setup {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let support = root.path().join("support");
        let home = PiHome::new(&support);
        std::fs::create_dir_all(home.root()).unwrap();
        std::os::unix::fs::symlink(real_pi(), home.runtime_dir()).unwrap();

        let shim = ShimCommand::new(
            env!("CARGO_BIN_EXE_margin-agent-cli"),
            vec!["mcp-shim".into()],
        );
        write_runtime_files(&home, &shim).unwrap();
        write_launcher(&home).unwrap();

        let (port, requests) = fake_model().await;
        let agent = home.agent_dir();
        std::fs::write(
            agent.join("models.json"),
            json!({"providers": {"fake": {
                "baseUrl": format!("http://127.0.0.1:{port}/v1"),
                "api": "openai-completions",
                "apiKey": "not-a-real-key",
                "models": [{"id": "fake-model"}],
            }}})
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            agent.join("settings.json"),
            json!({"defaultProvider": "fake", "defaultModel": "fake-model", "quietStartup": true})
                .to_string(),
        )
        .unwrap();

        // The person's own Pi files, which Margin must never touch.
        let user_home = root.path().join("home");
        let user_agent = user_home.join(".pi/agent");
        std::fs::create_dir_all(&user_agent).unwrap();
        std::fs::write(
            user_agent.join("auth.json"),
            r#"{"openai": {"type": "api_key", "key": "sk-not-real"}}"#,
        )
        .unwrap();
        std::fs::write(user_agent.join("models.json"), r#"{"providers": {}}"#).unwrap();
        std::fs::write(
            user_agent.join("mcp.json"),
            r#"{"mcpServers": {"theirs": {"command": "/bin/false"}}}"#,
        )
        .unwrap();

        Self {
            root,
            home,
            user_home,
            requests,
        }
    }

    fn user_files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        ["auth.json", "models.json", "mcp.json"]
            .iter()
            .map(|n| {
                let p = self.user_home.join(".pi/agent").join(n);
                let bytes = std::fs::read(&p).unwrap();
                (p, bytes)
            })
            .collect()
    }

    fn pool(&self) -> AgentPool {
        self.pool_with(&[("PI_OFFLINE", "1".into())])
    }

    fn pool_with(&self, env: &[(&str, String)]) -> AgentPool {
        let mut spec = self.home.spec();
        spec.env
            .insert("HOME".into(), self.user_home.to_string_lossy().into_owned());
        for (k, v) in env {
            spec.env.insert((*k).into(), v.clone());
        }
        let mut registry = Registry::default();
        registry.add(spec);
        AgentPool::new(registry, Arc::new(AutoPolicy))
    }

    fn options(&self) -> FileChatOptions {
        FileChatOptions::new(
            DataDir::new(self.root.path().join("data")),
            ShimCommand::new(
                env!("CARGO_BIN_EXE_margin-agent-cli"),
                vec!["mcp-shim".into()],
            ),
        )
    }

    async fn open(&self, pool: &AgentPool, file: &Path, doc: &Arc<MemoryDocument>) -> FileChat {
        let buffer: Arc<dyn TextBuffer> = doc.clone();
        let tools = FileChat::text_tools(file, buffer.clone());
        FileChat::open_connecting(pool, "pi", file, buffer, tools, &self.options())
            .await
            .unwrap()
    }
}

fn file_with(setup: &Setup, name: &str, text: &str) -> (PathBuf, Arc<MemoryDocument>) {
    let path = setup.root.path().join(name);
    std::fs::write(&path, text).unwrap();
    (path, Arc::new(MemoryDocument::new(text)))
}

#[tokio::test]
#[ignore = "needs the real Pi release, see the top of this file"]
async fn pi_edits_the_open_document_through_margins_tools_and_only_that_file() {
    let setup = Setup::new().await;
    let before = setup.user_files();
    let pool = setup.pool();

    let (path_a, doc_a) = file_with(&setup, "a.md", "# A\nthe word one stays here\n");
    let (path_b, doc_b) = file_with(&setup, "b.md", "# B\nthe word one stays here\n");
    let mut chat_a = setup.open(&pool, &path_a, &doc_a).await;
    let mut chat_b = setup.open(&pool, &path_b, &doc_b).await;
    assert_eq!(chat_a.agent_id(), "pi");

    // S2: the edit lands in the open document as one history step, and the chat shows a reply.
    let mut events = Vec::new();
    let outcome = chat_a
        .prompt("Please change it [[replace one=>ONE]]", |e| {
            events.push(format!("{e:?}"))
        })
        .await
        .unwrap();
    println!("turn A: {outcome:#?}");
    assert_eq!(doc_a.text(), "# A\nthe word ONE stays here\n");
    assert!(outcome.changed);
    assert!(outcome.entry.is_some());
    assert_eq!(chat_a.history().entries().len(), 1, "one history step");
    assert_eq!(outcome.saves, 1);
    let used: Vec<_> = outcome
        .tools
        .iter()
        .map(|t| (t.tool.as_str(), t.ok))
        .collect();
    assert_eq!(used, [("replace_text", true)], "{events:?}");
    assert!(
        events.iter().any(|e| e.contains("Done, I made the edit.")),
        "the chat shows the reply: {events:?}"
    );
    assert_eq!(std::fs::read_to_string(&path_a).unwrap(), doc_a.text());

    // S3: the other chat's file did not change, and its own tool call changes only it.
    assert_eq!(doc_b.text(), "# B\nthe word one stays here\n");
    assert!(chat_b.history().entries().is_empty());
    let outcome_b = chat_b
        .prompt("And this one [[replace one=>1]]", |_| {})
        .await
        .unwrap();
    assert!(outcome_b.changed);
    assert_eq!(doc_b.text(), "# B\nthe word 1 stays here\n");
    assert_eq!(doc_a.text(), "# A\nthe word ONE stays here\n");
    assert_eq!(chat_b.history().entries().len(), 1);

    // The model saw Margin's tools and the instruction to use them for the open document.
    let first = setup.requests.lock().unwrap()[0].clone();
    assert!(
        first["messages"][0]["content"]
            .to_string()
            .contains("mcp__margin__*"),
        "APPEND_SYSTEM.md reached the system prompt"
    );
    let tools: Vec<String> = first["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["function"]["name"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    println!("tools offered to the model: {tools:?}");
    assert!(tools.iter().any(|t| t == "mcp__margin__replace_text"));

    // S4: the person's own Pi files are byte for byte unchanged.
    assert_eq!(setup.user_files(), before);
}

/// S5: the token and socket go to the process through its environment and never through its
/// command line, and only an agent that asks for them gets them.
#[tokio::test]
async fn the_endpoint_reaches_the_process_by_environment_only() {
    use margin_agent::registry::{AgentSpec, Launch};

    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("env.txt");
    let script = format!(
        "env > '{}'; echo \"$0 $@\" > '{}.args'",
        out.display(),
        out.display()
    );
    let spec = |id: &str, mcp_env: bool| AgentSpec {
        id: id.into(),
        name: id.into(),
        launches: vec![Launch {
            command: "/bin/sh".into(),
            args: vec!["-c".into(), script.clone()],
            requires: Vec::new(),
        }],
        env: Default::default(),
        multi_session: false,
        mcp_env,
    };
    let mut registry = Registry::default();
    registry.add(spec("wants", true));
    registry.add(spec("plain", false));
    let pool = AgentPool::new(registry, Arc::new(AutoPolicy));
    let data = DataDir::new(tmp.path().join("data"));
    let options = FileChatOptions::new(
        data,
        ShimCommand::new(
            env!("CARGO_BIN_EXE_margin-agent-cli"),
            vec!["mcp-shim".into()],
        ),
    );
    let file = tmp.path().join("a.md");
    std::fs::write(&file, "x").unwrap();
    let buffer: Arc<dyn TextBuffer> = Arc::new(MemoryDocument::new("x"));
    let prepared = FileChat::prepare(&file, FileChat::text_tools(&file, buffer), &options)
        .await
        .unwrap();
    let token = prepared.token().to_string();
    let socket = prepared.socket_path().to_string_lossy().into_owned();

    // The shell is not an ACP agent, so connecting fails after it started and wrote its files.
    let _ = pool.connect_for("wants", Some(prepared.endpoint())).await;
    let env = std::fs::read_to_string(&out).unwrap();
    assert!(env.contains(&format!("MARGIN_MCP_TOKEN={token}\n")));
    assert!(env.contains(&format!("MARGIN_MCP_SOCKET={socket}\n")));
    let args = std::fs::read_to_string(format!("{}.args", out.display())).unwrap();
    assert!(!args.contains(&token) && !args.contains(&socket), "{args}");

    std::fs::remove_file(&out).unwrap();
    let _ = pool.connect_for("plain", Some(prepared.endpoint())).await;
    let env = std::fs::read_to_string(&out).unwrap();
    assert!(!env.contains("MARGIN_MCP_TOKEN") && !env.contains(&token));
}

/// A fake `npm` that records each run in `ran` and answers `npm view` with a version far above
/// Pi's. Returns the folder to put first on `PATH`.
fn fake_npm(dir: &Path, ran: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let npm = bin.join("npm");
    std::fs::write(
        &npm,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\necho 99.0.0\n",
            ran.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// Every event the chat reports on its own for a moment after it opened, as text.
async fn startup_events(chat: &mut FileChat) -> String {
    let mut seen = String::new();
    while let Ok(Some(event)) =
        tokio::time::timeout(std::time::Duration::from_secs(3), chat.next_unprompted()).await
    {
        seen += &format!("{event:?}\n");
    }
    seen
}

/// The launcher's `PI_SKIP_VERSION_CHECK` keeps pi-acp from running `npm view` and from posting
/// "New version available" as the first message. `PI_OFFLINE` is not set, because it would turn
/// the check off too and hide the result. A launcher without the export is the control: it must
/// run the fake `npm` and show the notice, or the test would pass for the wrong reason.
#[tokio::test]
#[ignore = "needs the real Pi release, see the top of this file"]
async fn a_new_chat_starts_without_the_update_notice() {
    let setup = Setup::new().await;
    let ran = setup.root.path().join("npm-ran.txt");
    let bin = fake_npm(setup.root.path(), &ran);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let pool = setup.pool_with(&[("PATH", path.clone())]);
    let (file, doc) = file_with(&setup, "a.md", "# A\n");

    let mut chat = setup.open(&pool, &file, &doc).await;
    let seen = startup_events(&mut chat).await;
    println!("events: {seen}");
    assert!(!ran.exists(), "the fake npm ran");
    assert!(!seen.contains("New version available"), "{seen}");
    assert!(
        !seen.contains("AgentMessage"),
        "the chat is not empty: {seen}"
    );

    // Control: the same setup with the export removed.
    let launcher = std::fs::read_to_string(setup.home.launcher()).unwrap();
    std::fs::write(
        setup.home.launcher(),
        launcher.replace("export PI_SKIP_VERSION_CHECK=1\n", ""),
    )
    .unwrap();
    let pool = setup.pool_with(&[("PATH", path)]);
    let (file, doc) = file_with(&setup, "b.md", "# B\n");
    let mut chat = setup.open(&pool, &file, &doc).await;
    let seen = startup_events(&mut chat).await;
    println!("control events: {seen}");
    assert!(ran.exists(), "the control did not run the fake npm");
    assert!(seen.contains("New version available"), "{seen}");
}
