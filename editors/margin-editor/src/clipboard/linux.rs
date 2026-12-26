//! The clipboard on Linux goes through Margin. On Wayland only the process with a window may
//! read or set the clipboard, and the editor has none, so it asks the host with `clipboard/read`
//! and `clipboard/write` on the control channel (`designs/PROTOCOL.md`).
//!
//! The calls are blocking, as the system clipboards on the other systems are. The control reader
//! thread hands the host's answers to [`deliver`], because the main loop is the thread that
//! waits. Every write to the socket comes from the main thread, so frames never interleave.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use margin_editor_protocol::protocol::{EditorMessage, HostMessage};
use margin_editor_protocol::transport::write_message;

/// How long a clipboard call waits for the host. The host answers on its UI thread.
const TIMEOUT: Duration = Duration::from_secs(2);

enum Answer {
    Text(u64, Option<String>),
    Written(u64, Option<String>),
}

struct Link {
    writer: Mutex<UnixStream>,
    answers: Mutex<Receiver<Answer>>,
    deliver: Sender<Answer>,
    next: AtomicU64,
}

static LINK: OnceLock<Link> = OnceLock::new();

/// Sets the socket the clipboard calls write their requests to. Called when the control channel
/// opens.
pub fn install(writer: UnixStream) {
    let (deliver, answers) = mpsc::channel();
    let _ = LINK.set(Link {
        writer: Mutex::new(writer),
        answers: Mutex::new(answers),
        deliver,
        next: AtomicU64::new(1),
    });
}

/// Hands the host's answer to the call that waits for it. Returns whether `message` was one.
pub fn deliver(message: &HostMessage) -> bool {
    let answer = match message {
        HostMessage::ClipboardText { id, text } => Answer::Text(*id, text.clone()),
        HostMessage::ClipboardWritten { id, error } => Answer::Written(*id, error.clone()),
        _ => return false,
    };
    if let Some(link) = LINK.get() {
        let _ = link.deliver.send(answer);
    }
    true
}

/// Sends `message` and waits for the answer to request `id`. Answers to older requests that came
/// late are dropped.
fn ask(message: &EditorMessage, id: u64) -> Result<Answer, String> {
    let link = LINK
        .get()
        .ok_or("the clipboard has no channel to Margin yet")?;
    {
        let mut writer = link
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write_message(&mut *writer, message).map_err(|e| format!("asking Margin: {e:#}"))?;
        let _ = writer.flush();
    }
    let answers = link
        .answers
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    loop {
        match answers.recv_timeout(TIMEOUT) {
            Ok(answer @ (Answer::Text(got, _) | Answer::Written(got, _))) if got == id => {
                return Ok(answer);
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Err("Margin did not answer".into()),
            Err(RecvTimeoutError::Disconnected) => return Err("Margin went away".into()),
        }
    }
}

fn next_id() -> Option<u64> {
    Some(LINK.get()?.next.fetch_add(1, Ordering::SeqCst))
}

/// The text on the clipboard, when it holds any.
pub fn read_text() -> Option<String> {
    let id = next_id()?;
    match ask(&EditorMessage::ClipboardRead { id }, id) {
        Ok(Answer::Text(_, text)) => text,
        Ok(Answer::Written(..)) => None,
        Err(error) => {
            log::warn!("reading the clipboard: {error}");
            None
        }
    }
}

/// Puts `text` on the clipboard in place of what it held.
pub fn write_text(text: &str) -> Result<(), String> {
    let id = next_id().ok_or("the clipboard has no channel to Margin yet")?;
    match ask(
        &EditorMessage::ClipboardWrite {
            id,
            text: text.to_string(),
        },
        id,
    )? {
        Answer::Written(_, None) => Ok(()),
        Answer::Written(_, Some(error)) => Err(error),
        Answer::Text(..) => Err("Margin answered the write with text".into()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use margin_editor_protocol::transport::read_message;

    /// The pasteboard over a channel. A thread plays the host: it reads each request from the
    /// socket and answers the way the control reader thread would, through `deliver`.
    #[test]
    fn text_goes_to_the_host_and_comes_back() {
        let (editor, mut host) = UnixStream::pair().unwrap();
        install(editor);
        let server = std::thread::spawn(move || {
            let mut stored = String::new();
            for _ in 0..3 {
                let received = read_message::<EditorMessage>(&mut host).unwrap().unwrap();
                let answer = match received.message {
                    EditorMessage::ClipboardWrite { id, text } => {
                        stored = text;
                        HostMessage::ClipboardWritten { id, error: None }
                    }
                    EditorMessage::ClipboardRead { id } => HostMessage::ClipboardText {
                        id,
                        text: (!stored.is_empty()).then(|| stored.clone()),
                    },
                    other => panic!("unexpected {other:?}"),
                };
                assert!(deliver(&answer));
            }
        });
        assert_eq!(read_text(), None);
        write_text("héllo\nworld").unwrap();
        assert_eq!(read_text().as_deref(), Some("héllo\nworld"));
        server.join().unwrap();
        assert!(!deliver(&HostMessage::Hello { api: "x".into() }));
    }
}
