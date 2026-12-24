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
use margin_control::{ControlError, Reply};

/// How long a connection waits for the window to answer one request.
const HANDLER_TIMEOUT: Duration = Duration::from_secs(30);

/// A validated request on its way to the window.
pub struct ControlRequest {
    pub prepared: Prepared,
    pub peer: Peer,
    /// The window answers here; the connection thread sends the answer on to the client.
    pub reply: mpsc::Sender<Reply>,
}

/// Starts the server. The window reads the returned receiver (`MarginWindow::attach_control`).
pub fn start(dir: &Path) -> Result<UnboundedReceiver<ControlRequest>, ControlError> {
    let (tx, rx) = unbounded();
    transport::serve(dir, move |prepared, peer, _emit| {
        let (reply, answer) = mpsc::channel();
        let request = ControlRequest {
            prepared,
            peer,
            reply,
        };
        if tx.unbounded_send(request).is_err() {
            return Reply::Err(ControlError::internal("Margin is closing."));
        }
        answer.recv_timeout(HANDLER_TIMEOUT).unwrap_or_else(|_| {
            Reply::Err(ControlError::internal("Margin did not answer in time."))
        })
    })?;
    Ok(rx)
}
