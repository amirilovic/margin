//! The Linux web view helper and the protocol Margin speaks to it.
//!
//! WebKitGTK needs GTK 3, and Margin's own window is GPUI. So the page lives in a second process,
//! the `margin-webview` binary of this crate. It draws the page into a GTK offscreen window and
//! copies the changed rows into a memfd both processes map. Margin turns each frame into a GPUI
//! image and sends input back. The helper exits when its socket closes.
//!
//! The wire is a Unix socket pair. A message is a frame of
//! `u32 json length, json, u32 blob length, blob` (lengths big endian). The blob carries a
//! scheme request or response body, or a PNG. Pixels never travel on the socket: the helper
//! writes the damaged rows of the current frame into the shared memory, stride `w * 4`, BGRA, and
//! sends [`ToHost::Frame`]. It sends the next frame only after the host answers with
//! [`ToHelper::Ack`], so the host never reads a half-written frame.
//!
//! This library is plain data and runs everywhere. The helper itself is Linux only.

use std::io::{Read, Write};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub mod hint;

#[cfg(target_os = "linux")]
pub mod shm;

/// The largest frame the shared memory holds.
pub const MAX_W: u32 = 4096;
pub const MAX_H: u32 = 4096;
pub const SHM_BYTES: usize = (MAX_W * MAX_H * 4) as usize;

/// The most a message's JSON or blob may hold. A longer one is a broken stream.
const MAX_PART: u32 = 64 * 1024 * 1024;

/// Where a navigation would load, as the host's `Target` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavTarget {
    Main,
    Frame,
    NewWindow,
}

/// What the helper needs to build the view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// The host of the extension's page, which a bridge message must come from.
    pub host: String,
    /// The page's script, without the wrapper that defines `__marginPost`.
    pub page_script: String,
    /// The inspector's script, without its wrapper.
    pub inspector_script: String,
    /// The first size of the page in pixels.
    pub width: u32,
    pub height: u32,
    /// WebKit's hardware acceleration policy: `default`, `never`, `always`.
    pub hw: String,
}

/// Messages from Margin to the helper.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToHelper {
    Resize {
        w: u32,
        h: u32,
    },
    Load {
        url: String,
    },
    /// Runs a script in the page's world.
    EvalPage {
        js: String,
    },
    /// Runs a script in the user's frame, in the inspector's world.
    EvalInspector {
        js: String,
    },
    Zoom {
        level: f64,
    },
    MouseMove {
        x: f64,
        y: f64,
        state: u32,
    },
    MouseButton {
        x: f64,
        y: f64,
        button: u32,
        down: bool,
        /// The click count of a press: 2 is a double click, 3 a triple click.
        clicks: u32,
        state: u32,
    },
    Wheel {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        state: u32,
    },
    /// A key. `text` is what it types, if anything.
    Key {
        down: bool,
        keyval: u32,
        state: u32,
        text: Option<String>,
    },
    Focus {
        on: bool,
    },
    Ack {
        seq: u64,
    },
    /// The answer to [`ToHost::Scheme`]; the blob is the body.
    SchemeReply {
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
    },
    /// The answer to [`ToHost::Navigate`].
    NavDecision {
        id: u64,
        allow: bool,
    },
    Quit,
}

/// Messages from the helper to Margin.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToHost {
    Ready {
        webkit: String,
        gtk: String,
    },
    /// A frame is in the shared memory. `x, y, rw, rh` is the rectangle that changed.
    Frame {
        seq: u64,
        w: u32,
        h: u32,
        x: u32,
        y: u32,
        rw: u32,
        rh: u32,
    },
    /// A bridge message from the extension's own main frame.
    Page {
        body: String,
    },
    /// A message from the inspector in the user's frame.
    Inspector {
        body: String,
    },
    Committed,
    Loaded,
    Crashed,
    /// The web process ended before the view loaded anything, so WebKit's sandbox did not start.
    /// The helper never goes on without it.
    SandboxFailed,
    /// A request for a custom scheme; the blob is the request body.
    Scheme {
        id: u64,
        method: String,
        uri: String,
        headers: Vec<(String, String)>,
    },
    /// A navigation Margin must decide on. The view waits for the [`ToHelper::NavDecision`].
    Navigate {
        id: u64,
        url: String,
        target: NavTarget,
        clicked: bool,
    },
    /// The helper cannot go on; it exits after this.
    Fatal {
        msg: String,
    },
    Log {
        msg: String,
    },
}

/// Writes one message and its blob.
pub fn send<T: Serialize>(out: &mut impl Write, msg: &T, blob: &[u8]) -> Result<()> {
    let json = serde_json::to_vec(msg).context("encode message")?;
    let mut buf = Vec::with_capacity(8 + json.len() + blob.len());
    buf.extend_from_slice(&(json.len() as u32).to_be_bytes());
    buf.extend_from_slice(&json);
    buf.extend_from_slice(&(blob.len() as u32).to_be_bytes());
    buf.extend_from_slice(blob);
    out.write_all(&buf).context("write message")?;
    out.flush().context("flush message")
}

/// Reads one message and its blob. `Ok(None)` is the end of the stream.
pub fn recv<T: DeserializeOwned>(input: &mut impl Read) -> Result<Option<(T, Vec<u8>)>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err).context("read message"),
    }
    let json = read_part(input, u32::from_be_bytes(len))?;
    input.read_exact(&mut len).context("read blob length")?;
    let blob = read_part(input, u32::from_be_bytes(len))?;
    let msg = serde_json::from_slice(&json).context("decode message")?;
    Ok(Some((msg, blob)))
}

fn read_part(input: &mut impl Read, len: u32) -> Result<Vec<u8>> {
    if len > MAX_PART {
        bail!("a message part of {len} bytes is too long");
    }
    let mut part = vec![0u8; len as usize];
    input.read_exact(&mut part).context("read message part")?;
    Ok(part)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_message_and_its_blob_round_trip() {
        let mut wire = Vec::new();
        send(
            &mut wire,
            &ToHost::Scheme {
                id: 7,
                method: "GET".into(),
                uri: "margin-ext://html/1/index.html".into(),
                headers: vec![("accept".into(), "*/*".into())],
            },
            b"body",
        )
        .unwrap();
        send(&mut wire, &ToHost::Loaded, &[]).unwrap();
        let mut input = wire.as_slice();
        let (first, blob): (ToHost, _) = recv(&mut input).unwrap().unwrap();
        assert!(matches!(first, ToHost::Scheme { id: 7, .. }));
        assert_eq!(blob, b"body");
        let (second, blob): (ToHost, _) = recv(&mut input).unwrap().unwrap();
        assert!(matches!(second, ToHost::Loaded) && blob.is_empty());
        assert!(recv::<ToHost>(&mut input).unwrap().is_none());
    }

    #[test]
    fn a_huge_length_is_refused() {
        let mut wire = u32::MAX.to_be_bytes().to_vec();
        wire.extend_from_slice(b"x");
        assert!(recv::<ToHost>(&mut wire.as_slice()).is_err());
    }
}
