//! The control server inside the app: `margin <command>` reaches the running window through it.
//!
//! The server runs on its own threads (see `margin_control::transport`). Each request is parsed
//! and validated there, then sent over a channel to the window, which handles it on the GPUI
//! thread (`workspace/control.rs`). The connection thread waits for the answer.

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use margin_control::transport::{self, Peer, Prepared};
use margin_control::{Call, Client, ControlError, ErrorCode, Reply};

use crate::chat::control::{Waiter, run_waiter};

/// How long a connection waits for the window to answer one request.
const HANDLER_TIMEOUT: Duration = Duration::from_secs(30);

/// A validated request on its way to the window.
pub struct ControlRequest {
    pub prepared: Prepared,
    pub peer: Peer,
    /// The window answers here; the connection thread sends the answer on to the client.
    pub reply: mpsc::Sender<Reply>,
    /// Commands that wait or follow (`wait`, `send --wait`, `chat --follow`) send what the
    /// connection thread needs here before they answer, and the thread then runs it to its end.
    pub wait: mpsc::Sender<Waiter>,
}

/// How many parents the inside-agent check follows before it gives up.
const MAX_ANCESTORS: usize = 64;

/// Reads the parent of a process. The real one asks the system; tests use a fixed table.
pub trait ProcessTable {
    /// The parent pid of `pid`, or `None` when it cannot be read.
    fn parent(&self, pid: u32) -> Option<u32>;
}

/// The system's process table.
pub struct SystemProcesses;

impl ProcessTable for SystemProcesses {
    #[cfg(target_os = "macos")]
    fn parent(&self, pid: u32) -> Option<u32> {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a writable buffer of exactly `size` bytes, and PROC_PIDTBSDINFO fills a
        // proc_bsdinfo of that size.
        let written = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written != size {
            return None;
        }
        // SAFETY: proc_pidinfo wrote the whole struct.
        Some(unsafe { info.assume_init() }.pbi_ppid)
    }

    #[cfg(target_os = "linux")]
    fn parent(&self, pid: u32) -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parent_from_stat(&stat)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn parent(&self, _pid: u32) -> Option<u32> {
        None
    }
}

/// The parent pid in a `/proc/<pid>/stat` line: the second field after the command name, which
/// sits in parentheses and may itself hold spaces and parentheses.
#[cfg(any(target_os = "linux", test))]
fn parent_from_stat(stat: &str) -> Option<u32> {
    let after = stat.get(stat.rfind(')')? + 1..)?;
    after.split_whitespace().nth(1)?.parse().ok()
}

/// Whether the process `pid` runs inside Margin: Margin's own pid is one of its ancestors. A
/// process whose parent cannot be read counts as inside, so the check fails closed. A chain that
/// reaches pid 1 (or 0) without meeting Margin is outside.
pub fn is_descendant(table: &dyn ProcessTable, own: u32, pid: u32) -> bool {
    let mut current = pid;
    for _ in 0..MAX_ANCESTORS {
        if current == own {
            return true;
        }
        if current <= 1 {
            return false;
        }
        match table.parent(current) {
            Some(parent) => current = parent,
            None => return true,
        }
    }
    // A chain this long is not a normal shell. Refuse.
    true
}

/// Refuses `approve`, `deny` and `call` from an agent inside Margin. Other commands pass. The CLI's own
/// `MARGIN_AGENT=1` and the ancestor check each refuse alone, and a peer pid the server could not
/// read refuses too.
pub fn check_outside(
    call: &Call,
    client: &Client,
    peer_pid: Option<u32>,
    own: u32,
    table: &dyn ProcessTable,
) -> Result<(), ControlError> {
    if !matches!(call, Call::Answer(_) | Call::CallTool(_)) {
        return Ok(());
    }
    let inside = client.inside_agent || peer_pid.is_none_or(|pid| is_descendant(table, own, pid));
    if !inside {
        return Ok(());
    }
    if matches!(call, Call::CallTool(_)) {
        return Err(ControlError::new(
            ErrorCode::InsideAgent,
            "An agent that runs inside Margin may not run `margin call`. It has the file's tools already.",
        )
        .with_hint("Use your own tools on the file, or ask the person to run the call."));
    }
    Err(ControlError::new(
        ErrorCode::InsideAgent,
        "An agent that runs inside Margin may not approve or deny a request.",
    )
    .with_hint("Leave the answer to the person. The request is still pending."))
}

/// Starts the server. The window reads the returned receiver (`MarginWindow::attach_control`).
pub fn start(dir: &Path) -> Result<UnboundedReceiver<ControlRequest>, ControlError> {
    let (tx, rx) = unbounded();
    transport::serve(dir, move |prepared, peer, emit| {
        if let Err(err) = check_outside(
            &prepared.call,
            &prepared.client,
            peer.pid,
            std::process::id(),
            &SystemProcesses,
        ) {
            return Reply::Err(err);
        }
        let (reply, answer) = mpsc::channel();
        let (wait, waiter) = mpsc::channel();
        let request = ControlRequest {
            prepared,
            peer,
            reply,
            wait,
        };
        if tx.unbounded_send(request).is_err() {
            return Reply::Err(ControlError::internal("Margin is closing."));
        }
        let answered = answer.recv_timeout(HANDLER_TIMEOUT).unwrap_or_else(|_| {
            Reply::Err(ControlError::internal("Margin did not answer in time."))
        });
        // The window sends the waiter before it answers, so it is here already when it exists.
        match (answered, waiter.try_recv()) {
            (Reply::Ok(_), Ok(waiter)) => run_waiter(waiter, emit),
            (answered, _) => answered,
        }
    })?;
    Ok(rx)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::HashMap;

    use margin_control::commands::chat::AnswerCall;

    use super::*;

    struct Table(HashMap<u32, u32>);

    impl ProcessTable for Table {
        fn parent(&self, pid: u32) -> Option<u32> {
            self.0.get(&pid).copied()
        }
    }

    /// Margin is 100. Its agent is 200, and the agent's shell 300 runs the CLI 400. A terminal's
    /// CLI is 900, under a shell 800 under launchd (1).
    fn table() -> Table {
        Table(HashMap::from([
            (400, 300),
            (300, 200),
            (200, 100),
            (100, 1),
            (900, 800),
            (800, 1),
        ]))
    }

    fn approve() -> Call {
        Call::Answer(AnswerCall {
            path: "/n.md".into(),
            request: "r1".into(),
            allow: true,
        })
    }

    fn check(client_flag: bool, pid: Option<u32>) -> Result<(), ControlError> {
        let client = Client {
            sender: None,
            inside_agent: client_flag,
        };
        check_outside(&approve(), &client, pid, 100, &table())
    }

    #[test]
    fn a_process_below_margin_is_inside_and_one_below_a_terminal_is_outside() {
        assert!(is_descendant(&table(), 100, 400));
        assert!(is_descendant(&table(), 100, 100));
        assert!(!is_descendant(&table(), 100, 900));
        assert!(!is_descendant(&table(), 100, 1));
    }

    #[test]
    fn a_chain_that_cannot_be_read_or_never_ends_counts_as_inside() {
        assert!(is_descendant(&Table(HashMap::new()), 100, 500));
        let looping = Table(HashMap::from([(5, 6), (6, 5)]));
        assert!(is_descendant(&looping, 100, 5));
    }

    #[test]
    fn an_agent_started_by_margin_is_refused_with_inside_agent() {
        let err = check(false, Some(400)).unwrap_err();
        assert_eq!(err.code, ErrorCode::InsideAgent);
        assert_eq!(err.exit_code(), 4);
    }

    #[test]
    fn an_outside_process_passes() {
        assert!(check(false, Some(900)).is_ok());
    }

    #[test]
    fn margin_agent_in_the_environment_refuses_even_when_the_pid_check_passes() {
        let err = check(true, Some(900)).unwrap_err();
        assert_eq!(err.code, ErrorCode::InsideAgent);
    }

    #[test]
    fn an_unreadable_peer_pid_is_refused() {
        assert_eq!(check(false, None).unwrap_err().code, ErrorCode::InsideAgent);
    }

    fn call_tool() -> Call {
        Call::CallTool(margin_control::commands::tools::CallToolCall {
            path: "/n.md".into(),
            tool: "replace_text".into(),
            input: serde_json::json!({}),
            out: None,
            timeout: 5,
        })
    }

    #[test]
    fn call_is_refused_inside_margin_and_names_the_command() {
        for (flag, pid) in [(false, Some(400)), (true, Some(900)), (false, None)] {
            let client = Client {
                sender: None,
                inside_agent: flag,
            };
            let err = check_outside(&call_tool(), &client, pid, 100, &table()).unwrap_err();
            assert_eq!(err.code, ErrorCode::InsideAgent);
            assert_eq!(err.exit_code(), 4);
            assert!(err.message.contains("margin call"), "{}", err.message);
        }
        let client = Client::default();
        assert!(check_outside(&call_tool(), &client, Some(900), 100, &table()).is_ok());
    }

    #[test]
    fn tools_is_not_checked() {
        let client = Client {
            sender: None,
            inside_agent: true,
        };
        let tools = Call::Tools(margin_control::commands::tools::ToolsCall {
            path: "/n.md".into(),
            name: None,
        });
        assert!(check_outside(&tools, &client, None, 100, &table()).is_ok());
    }

    #[test]
    fn other_commands_are_not_checked() {
        let client = Client {
            sender: None,
            inside_agent: true,
        };
        assert!(check_outside(&Call::List, &client, None, 100, &table()).is_ok());
    }

    #[test]
    fn the_parent_is_read_from_a_proc_stat_line() {
        assert_eq!(
            parent_from_stat("42 (my (odd) name) S 7 42 42 0 -1"),
            Some(7)
        );
        assert_eq!(parent_from_stat("garbage"), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_system_table_knows_this_process_and_its_parent() {
        let parent = SystemProcesses.parent(std::process::id());
        assert_eq!(
            parent,
            Some(std::os::unix::process::parent_id()),
            "the parent read from the system differs from the one std reports"
        );
        assert!(is_descendant(
            &SystemProcesses,
            std::os::unix::process::parent_id(),
            std::process::id()
        ));
    }
}
