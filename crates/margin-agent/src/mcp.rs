//! The per-file MCP server.
//!
//! Each file's session gets its own [`McpEndpoint`]: an `rmcp` server bound to
//! a local transport only this user can open (a Unix socket in a mode 0700 folder, or a named pipe
//! on Windows, see [`crate::platform`]), guarded by a random token.
//! The agent starts it as an ordinary stdio MCP server: the command is a small
//! shim ([`run_shim`]) that connects to the socket, sends the token and then
//! copies bytes between its stdio and the socket. The token travels in the
//! shim's environment, not on its command line.
//!
//! Only the session that was given the endpoint's `McpServer` entry knows the
//! socket path and token, and the server only exposes that file's document,
//! so tools of one file cannot reach another.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::Duration;

use agent_client_protocol::v1::schema::{EnvVariable, McpServer, McpServerStdio};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::client::IMAGE_LIMIT;
use crate::draft::{DRAFT_INSTRUCTIONS, DraftTools, SAVE_DRAFT, save_draft_tool};
use crate::platform::{self, Listener};
use crate::tools::{CONTENT_RESULT, FilteredTools, IMAGE_RESULT, is_read_only};

/// Environment variable the shim reads the token from.
pub const TOKEN_ENV: &str = "MARGIN_MCP_TOKEN";

/// Environment variable the shim reads the socket path from when it gets no argument.
pub const SOCKET_ENV: &str = "MARGIN_MCP_SOCKET";

/// The MCP server name the agent sees. Claude Code shows tools as
/// `mcp__margin__<tool>`.
pub const SERVER_NAME: &str = "margin";

/// How the agent starts the shim: a program and the arguments that come
/// before the socket path. The CLI uses `margin-agent-cli mcp-shim`; the app
/// can use its own binary with a flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl ShimCommand {
    pub fn new(program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
        }
    }
}

/// One tool call the agent made through the MCP server.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolActivity {
    pub tool: String,
    pub read_only: bool,
    pub ok: bool,
    /// The error message when the call failed.
    pub error: Option<String>,
}

/// A running per-file MCP server. Dropping it stops the server and removes
/// the socket.
pub struct McpEndpoint {
    socket: PathBuf,
    token: String,
    _cleanup: platform::Cleanup,
    accept_task: JoinHandle<()>,
    in_flight: Arc<AtomicUsize>,
    /// Whether the agent takes images: [`IMAGES_UNKNOWN`], [`IMAGES_YES`] or [`IMAGES_NO`].
    images: Arc<AtomicU8>,
}

/// The agent has not said whether it takes images, so a tool's image goes through.
const IMAGES_UNKNOWN: u8 = 0;
const IMAGES_YES: u8 = 1;
const IMAGES_NO: u8 = 2;

impl McpEndpoint {
    /// Start a server for `tools`. Every tool call is reported on `activity`.
    pub async fn start(
        tools: Arc<FilteredTools>,
        activity: mpsc::UnboundedSender<ToolActivity>,
    ) -> anyhow::Result<Self> {
        Self::start_with_draft(tools, activity, None).await
    }

    /// [`McpEndpoint::start`] for the chat of an untitled draft: the server also lists
    /// `save_draft` while the document is a draft.
    pub async fn start_with_draft(
        tools: Arc<FilteredTools>,
        activity: mpsc::UnboundedSender<ToolActivity>,
        draft: Option<DraftTools>,
    ) -> anyhow::Result<Self> {
        let mut listener = Listener::bind()?;
        let socket = listener.address().to_path_buf();
        let cleanup = listener.cleanup();
        let token = random_hex(16)?;
        let expected = token.clone();
        let in_flight = Arc::new(AtomicUsize::new(0));
        let server_in_flight = in_flight.clone();
        let images = Arc::new(AtomicU8::new(IMAGES_UNKNOWN));
        let server_images = images.clone();
        let accept_task = tokio::spawn(async move {
            // Connection tasks live in this set, so aborting the accept task
            // on drop also ends every open connection.
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let stream = tokio::select! {
                    accepted = listener.accept() => match accepted {
                        Ok(Some(stream)) => stream,
                        // A peer of another user.
                        Ok(None) => continue,
                        Err(_) => break,
                    },
                    Some(_) = connections.join_next(), if !connections.is_empty() => continue,
                };
                let server = DocumentServer {
                    tools: tools.clone(),
                    activity: activity.clone(),
                    in_flight: server_in_flight.clone(),
                    draft: draft.clone(),
                    images: server_images.clone(),
                };
                let expected = expected.clone();
                connections.spawn(async move {
                    if let Err(e) = serve_connection(stream, &expected, server).await {
                        log::warn!("margin mcp connection ended: {e:#}");
                    }
                });
            }
        });
        Ok(Self {
            socket,
            token,
            _cleanup: cleanup,
            accept_task,
            in_flight,
            images,
        })
    }

    /// Tells the server whether the agent takes images. Until then an image goes through. When
    /// the agent does not, a tool's image becomes a text block that says so.
    pub fn set_takes_images(&self, takes: bool) {
        let value = if takes { IMAGES_YES } else { IMAGES_NO };
        self.images.store(value, Ordering::SeqCst);
    }

    /// Wait until no tool call is running, for at most `timeout`. Returns
    /// whether the server is idle.
    pub async fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        while self.in_flight.load(Ordering::SeqCst) > 0 {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        true
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// The socket and token as environment variables, for an agent that starts the shim from
    /// its own config and passes its environment on.
    pub fn env(&self) -> std::collections::BTreeMap<String, String> {
        std::collections::BTreeMap::from([
            (
                SOCKET_ENV.to_string(),
                self.socket.to_string_lossy().into_owned(),
            ),
            (TOKEN_ENV.to_string(), self.token.clone()),
        ])
    }

    /// The `mcpServers` entry for `session/new` and `session/load`.
    pub fn acp_server(&self, shim: &ShimCommand) -> McpServer {
        let mut args = shim.args.clone();
        args.push(self.socket.to_string_lossy().into_owned());
        McpServer::Stdio(
            McpServerStdio::new(SERVER_NAME, shim.program.clone())
                .args(args)
                .env(vec![EnvVariable::new(TOKEN_ENV, self.token.clone())]),
        )
    }
}

impl Drop for McpEndpoint {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn serve_connection<S>(
    mut stream: S,
    expected: &str,
    server: DocumentServer,
) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let token = tokio::time::timeout(Duration::from_secs(5), read_token_line(&mut stream))
        .await
        .map_err(|_| anyhow::anyhow!("no token within 5 s"))??;
    if !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        let _ = stream.shutdown().await;
        anyhow::bail!("wrong token");
    }
    let running = rmcp::serve_server(server, stream).await?;
    running.waiting().await?;
    Ok(())
}

/// Read bytes up to the first newline, without buffering past it.
async fn read_token_line<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut S,
) -> anyhow::Result<String> {
    let mut line = Vec::new();
    loop {
        let byte = stream.read_u8().await?;
        if byte == b'\n' {
            break;
        }
        line.push(byte);
        if line.len() > 256 {
            anyhow::bail!("token line too long");
        }
    }
    Ok(String::from_utf8(line)?)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

struct DocumentServer {
    tools: Arc<FilteredTools>,
    activity: mpsc::UnboundedSender<ToolActivity>,
    in_flight: Arc<AtomicUsize>,
    /// The `save_draft` tool, for the chat of an untitled draft.
    draft: Option<DraftTools>,
    /// Whether the agent takes images, shared with the endpoint.
    images: Arc<AtomicU8>,
}

/// Counts a running tool call until dropped.
struct InFlight(Arc<AtomicUsize>);

impl InFlight {
    fn start(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter.clone())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl DocumentServer {
    /// The draft tools, while the document is still an untitled draft.
    fn open_draft(&self) -> Option<&DraftTools> {
        self.draft
            .as_ref()
            .filter(|draft| draft.saver.saved_at().is_none())
    }

    fn to_rmcp_tools(&self) -> Vec<Tool> {
        let draft = self.open_draft().map(|_| save_draft_tool());
        self.tools
            .visible_tools()
            .into_iter()
            .chain(draft)
            .filter_map(|tool| match serde_json::from_value::<Tool>(tool.clone()) {
                Ok(t) => Some(t),
                Err(e) => {
                    log::warn!("skipping tool that is not valid MCP: {e}: {tool}");
                    None
                }
            })
            .collect()
    }
}

impl ServerHandler for DocumentServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("margin", env!("CARGO_PKG_VERSION")))
            .with_instructions(instructions(self.open_draft().is_some()))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.to_rmcp_tools()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        if name == SAVE_DRAFT {
            return self
                .open_draft()
                .and_then(|_| serde_json::from_value(save_draft_tool()).ok());
        }
        self.tools
            .visible_tool(name)
            .and_then(|t| serde_json::from_value(t).ok())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let _in_flight = InFlight::start(&self.in_flight);
        let name = request.name.to_string();
        if name == SAVE_DRAFT
            && let Some(draft) = self.draft.clone()
        {
            return Ok(self.call_save_draft(draft, request.arguments).await.into());
        }
        let Some(tool) = self.tools.visible_tool(&name) else {
            return Err(ErrorData::invalid_params(
                format!("unknown tool `{name}`"),
                None,
            ));
        };
        let args = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        let tools = self.tools.clone();
        let call_name = name.clone();
        let result = tokio::task::spawn_blocking(move || tools.call(&call_name, args))
            .await
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let read_only = is_read_only(&tool);
        let response = match result {
            Ok(value) => {
                let _ = self.activity.send(ToolActivity {
                    tool: name.clone(),
                    read_only,
                    ok: true,
                    error: None,
                });
                let takes = self.images.load(Ordering::SeqCst) != IMAGES_NO;
                CallToolResult::success(content_blocks(&name, value, takes))
            }
            Err(e) => {
                let _ = self.activity.send(ToolActivity {
                    tool: name,
                    read_only,
                    ok: false,
                    error: Some(e.0.clone()),
                });
                CallToolResult::error(vec![ContentBlock::text(e.0)])
            }
        };
        Ok(response.into())
    }
}

/// The MCP content blocks of a tool's result. A text result is one text block. An image
/// result, or a list of content blocks, keeps its images unless the agent does not take them
/// or one is over [`IMAGE_LIMIT`]. Each of those becomes a text block in its place.
fn content_blocks(tool: &str, value: Value, takes_images: bool) -> Vec<ContentBlock> {
    let image_block = |image: &Value| -> ContentBlock {
        let data = image
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let mime = image
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("image/png");
        if !takes_images {
            return ContentBlock::text(format!(
                "{tool} returned an image. This agent does not take images, so it is left out."
            ));
        }
        // Base64 carries 3 bytes in 4 characters, less the padding.
        let padding = data.bytes().rev().take_while(|b| *b == b'=').count();
        let size = (data.len() / 4 * 3).saturating_sub(padding) as u64;
        if size > IMAGE_LIMIT {
            return ContentBlock::text(format!(
                "{tool} returned an image of {:.1} MB, which is over the {} MB limit, so it is left out. Call it again with a smaller max_side.",
                size as f64 / (1024.0 * 1024.0),
                IMAGE_LIMIT / (1024 * 1024)
            ));
        }
        ContentBlock::image(data, mime)
    };
    if let Some(one) = value.get(IMAGE_RESULT) {
        return vec![image_block(one)];
    }
    if let Some(blocks) = value.get(CONTENT_RESULT).and_then(Value::as_array) {
        return blocks
            .iter()
            .map(|block| match block.get("type").and_then(Value::as_str) {
                Some("image") => image_block(block),
                _ => ContentBlock::text(
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ),
            })
            .collect();
    }
    let text = match value {
        Value::String(s) => s,
        other => serde_json::to_string_pretty(&other).unwrap_or_default(),
    };
    vec![ContentBlock::text(text)]
}

impl DocumentServer {
    /// Calls `save_draft`. A call after the save is an error that says where the file is, even
    /// when the agent still has the tool in a list it fetched earlier.
    async fn call_save_draft(
        &self,
        draft: DraftTools,
        arguments: Option<serde_json::Map<String, Value>>,
    ) -> CallToolResult {
        let args = arguments.map(Value::Object).unwrap_or(Value::Null);
        let result = tokio::task::spawn_blocking(move || draft.call(args))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        let _ = self.activity.send(ToolActivity {
            tool: SAVE_DRAFT.into(),
            read_only: false,
            ok: result.is_ok(),
            error: result.as_ref().err().cloned(),
        });
        match result {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        }
    }
}

/// What the server tells the agent about its tools.
fn instructions(draft: bool) -> String {
    let mut text = "Tools for the document open in Margin. Edit the document only through these \
         tools: they change what the person sees right away, and Margin saves the file \
         after your turn."
        .to_string();
    if draft {
        text.push(' ');
        text.push_str(DRAFT_INSTRUCTIONS);
    }
    text
}

/// The shim's main loop: connect to `socket`, send `token`, then copy stdin to
/// the socket and the socket to stdout until either side closes.
pub async fn run_shim(socket: &Path, token: &str) -> anyhow::Result<()> {
    let stream = platform::connect(socket).await?;
    let (mut read, mut write) = tokio::io::split(stream);
    write.write_all(token.as_bytes()).await?;
    write.write_all(b"\n").await?;
    let upstream = async move {
        let mut stdin = tokio::io::stdin();
        tokio::io::copy(&mut stdin, &mut write).await?;
        write.shutdown().await?;
        anyhow::Ok(())
    };
    let downstream = async move {
        let mut stdout = tokio::io::stdout();
        tokio::io::copy(&mut read, &mut stdout).await?;
        stdout.flush().await?;
        anyhow::Ok(())
    };
    tokio::select! {
        r = upstream => r,
        r = downstream => r,
    }
}

/// [`run_shim`] with the token from [`TOKEN_ENV`] and, without a `socket` argument, the socket
/// from [`SOCKET_ENV`].
pub async fn run_shim_from_env(socket: Option<&Path>) -> anyhow::Result<()> {
    let token = std::env::var(TOKEN_ENV).map_err(|_| anyhow::anyhow!("{TOKEN_ENV} is not set"))?;
    let from_env;
    let socket = match socket {
        Some(socket) => socket,
        None => {
            from_env = std::env::var_os(SOCKET_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("no socket path and {SOCKET_ENV} is not set"))?;
            &from_env
        }
    };
    run_shim(socket, &token).await
}

pub(crate) use crate::platform::random_hex;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::document::MemoryDocument;
    use crate::draft::DraftTools;
    use crate::tools::TextDocumentTools;
    use tokio::io::{AsyncBufReadExt, BufReader};

    fn endpoint_tools(text: &str) -> Arc<FilteredTools> {
        let doc = Arc::new(MemoryDocument::new(text));
        Arc::new(FilteredTools::new(
            Arc::new(TextDocumentTools::new(doc, "a.md")),
            "a.md",
        ))
    }

    async fn rpc(
        lines: &mut tokio::io::Lines<BufReader<tokio::io::ReadHalf<platform::Connected>>>,
        write: &mut tokio::io::WriteHalf<platform::Connected>,
        msg: Value,
    ) -> Option<Value> {
        let mut text = msg.to_string();
        text.push('\n');
        write.write_all(text.as_bytes()).await.unwrap();
        msg.get("id")?;
        let line = lines.next_line().await.unwrap().unwrap();
        Some(serde_json::from_str(&line).unwrap())
    }

    #[tokio::test]
    async fn token_guards_the_socket_and_tools_work() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ep = McpEndpoint::start(endpoint_tools("hello\n"), tx)
            .await
            .unwrap();

        // Wrong token: the server closes the connection.
        let mut bad = platform::connect(ep.socket_path()).await.unwrap();
        bad.write_all(b"not-the-token\n").await.unwrap();
        let mut buf = Vec::new();
        let n = tokio::time::timeout(Duration::from_secs(5), bad.read_to_end(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 0);

        // Right token: a full MCP exchange.
        let stream = platform::connect(ep.socket_path()).await.unwrap();
        let (read, mut write) = tokio::io::split(stream);
        write
            .write_all(format!("{}\n", ep.token()).as_bytes())
            .await
            .unwrap();
        let mut lines = BufReader::new(read).lines();
        let init = rpc(
            &mut lines,
            &mut write,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "test", "version": "1"}}}),
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "margin");
        rpc(
            &mut lines,
            &mut write,
            serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .await;
        let list = rpc(
            &mut lines,
            &mut write,
            serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        )
        .await
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "read_document",
                "replace_text",
                "insert_text",
                "get_selection"
            ]
        );
        let call = rpc(
            &mut lines,
            &mut write,
            serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "read_document", "arguments": {}}}),
        )
        .await
        .unwrap();
        assert_eq!(call["result"]["content"][0]["text"], "1\thello\n");
        let activity = rx.recv().await.unwrap();
        assert_eq!(activity.tool, "read_document");
        assert!(activity.read_only && activity.ok);

        let socket = ep.socket_path().to_path_buf();
        drop(ep);
        // The accept task stops at its next poll, so give it a moment. A Unix socket file is
        // removed with the endpoint. A pipe name has no file to check, so there a new connection
        // must fail instead.
        for _ in 0..100 {
            if platform::connect(&socket).await.is_err() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        #[cfg(unix)]
        assert!(!socket.exists());
        assert!(platform::connect(&socket).await.is_err());
    }

    /// Connects to `ep`, initializes, and returns the instructions, the tool names and a function
    /// to call a tool.
    struct Client {
        lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<platform::Connected>>>,
        write: tokio::io::WriteHalf<platform::Connected>,
        next_id: u64,
    }

    impl Client {
        async fn connect(ep: &McpEndpoint) -> (Self, Value) {
            let stream = platform::connect(ep.socket_path()).await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            write
                .write_all(format!("{}\n", ep.token()).as_bytes())
                .await
                .unwrap();
            let mut lines = BufReader::new(read).lines();
            let init = rpc(
                &mut lines,
                &mut write,
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "1"}}}),
            )
            .await
            .unwrap();
            rpc(
                &mut lines,
                &mut write,
                serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            )
            .await;
            (
                Self {
                    lines,
                    write,
                    next_id: 2,
                },
                init,
            )
        }

        async fn request(&mut self, method: &str, params: Value) -> Value {
            self.next_id += 1;
            rpc(
                &mut self.lines,
                &mut self.write,
                serde_json::json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}),
            )
            .await
            .unwrap()
        }

        async fn tool_names(&mut self) -> Vec<String> {
            let list = self.request("tools/list", serde_json::json!({})).await;
            list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect()
        }
    }

    struct TestSaver {
        saved: std::sync::Mutex<Option<PathBuf>>,
    }

    impl crate::draft::DraftSaver for TestSaver {
        fn saved_at(&self) -> Option<PathBuf> {
            self.saved.lock().unwrap().clone()
        }
        fn save(&self, path: &str) -> Result<PathBuf, String> {
            if path.starts_with('/') {
                *self.saved.lock().unwrap() = Some(PathBuf::from(path));
                Ok(PathBuf::from(path))
            } else {
                Err("Give an absolute path.".into())
            }
        }
    }

    #[tokio::test]
    async fn save_draft_is_listed_and_explained_only_for_an_untitled_draft() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let saved_file = endpoint_tools("hello\n");
        let saver = Arc::new(TestSaver {
            saved: std::sync::Mutex::new(None),
        });
        let (relocated, mut relocations) = mpsc::unbounded_channel();
        let draft = DraftTools {
            saver: saver.clone(),
            relocated,
        };
        let draft_ep = McpEndpoint::start_with_draft(saved_file.clone(), tx.clone(), Some(draft))
            .await
            .unwrap();
        let file_ep = McpEndpoint::start(saved_file, tx).await.unwrap();

        // The chat of a saved file has neither the tool nor the sentence about drafts.
        let (mut client, init) = Client::connect(&file_ep).await;
        assert!(!client.tool_names().await.contains(&"save_draft".into()));
        let text = init["result"]["instructions"].as_str().unwrap();
        assert!(!text.contains("save_draft"), "{text}");
        let call = client
            .request(
                "tools/call",
                serde_json::json!({"name": "save_draft", "arguments": {"path": "/a.md"}}),
            )
            .await;
        assert!(call["error"].is_object(), "{call}");

        // The chat of an untitled draft has the tool, last, and is told to use it.
        let (mut client, init) = Client::connect(&draft_ep).await;
        assert_eq!(
            client.tool_names().await,
            [
                "read_document",
                "replace_text",
                "insert_text",
                "get_selection",
                "save_draft"
            ]
        );
        let text = init["result"]["instructions"].as_str().unwrap();
        assert!(text.contains("save_draft"), "{text}");
        assert!(text.contains("Never write a copy"), "{text}");
        assert!(text.contains("may not exist on disk yet"), "{text}");

        // A refused save is a tool error and moves nothing.
        let refused = client
            .request(
                "tools/call",
                serde_json::json!({"name": "save_draft", "arguments": {"path": "a.md"}}),
            )
            .await;
        assert_eq!(refused["result"]["isError"], true);
        assert_eq!(
            refused["result"]["content"][0]["text"],
            "Give an absolute path."
        );
        assert!(relocations.try_recv().is_err());

        // A save tells the chat to move. The tool leaves the list, and a later call says why.
        let saved = client
            .request(
                "tools/call",
                serde_json::json!({"name": "save_draft", "arguments": {"path": "/notes/a.md"}}),
            )
            .await;
        assert_ne!(saved["result"]["isError"], true, "{saved}");
        assert!(
            saved["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("/notes/a.md")
        );
        assert_eq!(
            relocations.try_recv().unwrap(),
            PathBuf::from("/notes/a.md")
        );
        assert!(!client.tool_names().await.contains(&"save_draft".into()));
        let again = client
            .request(
                "tools/call",
                serde_json::json!({"name": "save_draft", "arguments": {"path": "/notes/b.md"}}),
            )
            .await;
        assert_eq!(again["result"]["isError"], true, "{again}");
        assert!(
            again["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("already saved at /notes/a.md")
        );
    }

    #[tokio::test]
    async fn one_sessions_token_does_not_open_another_sessions_server() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let a = McpEndpoint::start(endpoint_tools("A\n"), tx.clone())
            .await
            .unwrap();
        let b = McpEndpoint::start(endpoint_tools("B\n"), tx).await.unwrap();
        assert_ne!(a.socket_path(), b.socket_path());
        assert_ne!(a.token(), b.token());
        let mut s = platform::connect(b.socket_path()).await.unwrap();
        s.write_all(format!("{}\n", a.token()).as_bytes())
            .await
            .unwrap();
        s.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n")
            .await
            .unwrap_or(());
        let mut buf = Vec::new();
        let n = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf))
            .await
            .unwrap()
            .unwrap_or(0);
        assert_eq!(n, 0, "got {:?}", String::from_utf8_lossy(&buf));
        // The address is private to this user.
        assert!(platform::address_is_private(a.socket_path()));
    }

    /// A tool that returns what the test hands it.
    struct Canned(Value);

    impl crate::tools::EditorTools for Canned {
        fn tools(&self) -> Vec<Value> {
            vec![serde_json::json!({
                "name": "render_preview",
                "description": "A picture.",
                "inputSchema": {"type": "object"},
                "annotations": {"readOnlyHint": true},
            })]
        }
        fn call(&self, _name: &str, _args: Value) -> Result<Value, crate::tools::ToolError> {
            Ok(self.0.clone())
        }
    }

    async fn call_canned(result: Value, takes_images: Option<bool>) -> Value {
        let (tx, _rx) = mpsc::unbounded_channel();
        let tools = Arc::new(FilteredTools::new(Arc::new(Canned(result)), "a.md"));
        let ep = McpEndpoint::start(tools, tx).await.unwrap();
        if let Some(takes) = takes_images {
            ep.set_takes_images(takes);
        }
        let (mut client, _) = Client::connect(&ep).await;
        let call = client
            .request(
                "tools/call",
                serde_json::json!({"name": "render_preview", "arguments": {}}),
            )
            .await;
        call["result"].clone()
    }

    fn mixed() -> Value {
        crate::tools::content_result(vec![
            serde_json::json!({"type": "text", "text": "first"}),
            serde_json::json!({"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}),
            serde_json::json!({"type": "text", "text": "second"}),
        ])
    }

    #[tokio::test]
    async fn content_blocks_reach_the_agent_in_order() {
        let result = call_canned(mixed(), None).await;
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 3, "{result}");
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "first");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["data"], "iVBORw0KGgo=");
        assert_eq!(content[1]["mimeType"], "image/png");
        assert_eq!(content[2]["type"], "text");
        assert_eq!(content[2]["text"], "second");
    }

    #[tokio::test]
    async fn an_agent_that_takes_no_images_gets_text_in_the_images_place() {
        let no = call_canned(mixed(), Some(false)).await;
        let content = no["content"].as_array().unwrap();
        assert_eq!(content.len(), 3, "{no}");
        assert_eq!(content[0]["text"], "first");
        let note = content[1]["text"].as_str().unwrap();
        assert!(note.contains("render_preview"), "{note}");
        assert!(note.contains("returned an image"), "{note}");
        assert!(note.contains("does not take images"), "{note}");
        assert_eq!(content[2]["text"], "second");
        for flag in [Some(true), None] {
            let yes = call_canned(mixed(), flag).await;
            assert_eq!(yes["content"][1]["type"], "image", "{yes}");
        }
        // The single-image result of `render_page` follows the same rule.
        let png = crate::tools::png_result(b"\x89PNG");
        let no = call_canned(png.clone(), Some(false)).await;
        assert_eq!(no["content"][0]["type"], "text");
        let yes = call_canned(png, Some(true)).await;
        assert_eq!(yes["content"][0]["type"], "image");
    }

    #[test]
    fn an_image_over_five_megabytes_becomes_a_note() {
        use base64::Engine as _;
        let big = base64::engine::general_purpose::STANDARD.encode(vec![0u8; 5 * 1024 * 1024 + 1]);
        let value = crate::tools::content_result(vec![
            serde_json::json!({"type": "image", "data": big, "mimeType": "image/png"}),
        ]);
        let blocks = serde_json::to_value(content_blocks("render_preview", value, true)).unwrap();
        assert_eq!(blocks[0]["type"], "text", "{blocks}");
        let note = blocks[0]["text"].as_str().unwrap();
        assert!(note.contains("5.0 MB"), "{note}");
        assert!(note.contains("smaller max_side"), "{note}");
        let exact = base64::engine::general_purpose::STANDARD.encode(vec![0u8; 5 * 1024 * 1024]);
        let value = crate::tools::content_result(vec![
            serde_json::json!({"type": "image", "data": exact, "mimeType": "image/png"}),
        ]);
        let blocks = serde_json::to_value(content_blocks("t", value, true)).unwrap();
        assert_eq!(blocks[0]["type"], "image");
    }

    #[test]
    fn acp_entry_carries_token_in_env() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (tx, _rx) = mpsc::unbounded_channel();
            let ep = McpEndpoint::start(endpoint_tools(""), tx).await.unwrap();
            let shim = ShimCommand::new("/bin/margin", vec!["--mcp-shim".into()]);
            let McpServer::Stdio(stdio) = ep.acp_server(&shim) else {
                panic!("expected stdio");
            };
            assert_eq!(stdio.name, SERVER_NAME);
            assert_eq!(stdio.args.len(), 2);
            assert!(!stdio.args.iter().any(|a| a.contains(ep.token())));
            assert_eq!(stdio.env[0].value, ep.token());
        });
    }
}
