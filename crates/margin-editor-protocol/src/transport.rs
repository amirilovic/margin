//! The control channel framing from `PROTOCOL.md` section 1: a 4-byte little-endian length,
//! then that many bytes of JSON. A message with `"bytesLen": n` is followed by `n` raw bytes.

use anyhow::{Context as _, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use std::io::{ErrorKind, Read, Write};

/// Windows: the environment variables that carry the control channel to the editor. Each holds
/// the value of an inheritable handle: the pipe the editor reads host messages from, and the pipe
/// it writes its own to. (On macOS the channel is file descriptor 3.)
pub const CONTROL_IN_ENV: &str = "MARGIN_CONTROL_IN";
pub const CONTROL_OUT_ENV: &str = "MARGIN_CONTROL_OUT";

/// The most bytes one message, or the bytes after it, may carry. Messages larger than this are
/// treated as a broken stream.
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// One message read from the stream.
pub struct Received<T> {
    pub message: T,
    /// The raw bytes that followed the JSON, when it carried `bytesLen`.
    pub bytes: Option<Vec<u8>>,
}

/// Writes one JSON message.
pub fn write_message(writer: &mut impl Write, message: &impl Serialize) -> Result<()> {
    write_message_with_bytes(writer, message, None)
}

/// Writes one JSON message followed by raw bytes. The JSON gets `"bytesLen": n`.
pub fn write_message_with_bytes(
    writer: &mut impl Write,
    message: &impl Serialize,
    bytes: Option<&[u8]>,
) -> Result<()> {
    let mut value = serde_json::to_value(message).context("encoding message")?;
    if let Some(bytes) = bytes {
        if bytes.len() > MAX_MESSAGE {
            bail!("binary content of {} bytes is over the limit", bytes.len());
        }
        let object = value
            .as_object_mut()
            .context("a message with bytes must be a JSON object")?;
        object.insert("bytesLen".into(), serde_json::Value::from(bytes.len()));
    }
    let json = serde_json::to_vec(&value).context("encoding message")?;
    let len = u32::try_from(json.len()).context("message too large")?;
    let mut frame = Vec::with_capacity(4 + json.len() + bytes.map_or(0, <[u8]>::len));
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&json);
    if let Some(bytes) = bytes {
        frame.extend_from_slice(bytes);
    }
    writer.write_all(&frame).context("writing message")?;
    writer.flush().context("flushing message")?;
    Ok(())
}

/// Reads one message. Returns `None` on a clean end of stream between messages.
pub fn read_message<T: DeserializeOwned>(reader: &mut impl Read) -> Result<Option<Received<T>>> {
    let mut len = [0u8; 4];
    match reader.read_exact(&mut len) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error).context("reading message length"),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MESSAGE {
        bail!("message of {len} bytes is over the limit");
    }
    let mut json = vec![0u8; len];
    reader
        .read_exact(&mut json)
        .context("reading message body")?;
    let value: serde_json::Value = serde_json::from_slice(&json).context("parsing message")?;
    let bytes = match value.get("bytesLen").and_then(serde_json::Value::as_u64) {
        Some(n) => {
            let n = usize::try_from(n).context("bytesLen too large")?;
            if n > MAX_MESSAGE {
                bail!("binary content of {n} bytes is over the limit");
            }
            let mut bytes = vec![0u8; n];
            reader
                .read_exact(&mut bytes)
                .context("reading binary content")?;
            Some(bytes)
        }
        None => None,
    };
    let message = serde_json::from_value(value).context("decoding message")?;
    Ok(Some(Received { message, bytes }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{EditorMessage, HostMessage};
    use std::io::Cursor;

    #[test]
    fn frames_round_trip() -> Result<()> {
        let mut buffer = Vec::new();
        write_message(
            &mut buffer,
            &HostMessage::Hello {
                api: "margin-1".into(),
            },
        )?;
        write_message(&mut buffer, &HostMessage::Suspend { doc: "d1".into() })?;
        let hello_len = br#"{"type":"hello","api":"margin-1"}"#.len() as u32;
        assert_eq!(&buffer[..4], &hello_len.to_le_bytes());
        let mut reader = Cursor::new(buffer);
        let first = read_message::<HostMessage>(&mut reader)?.context("first")?;
        assert_eq!(
            first.message,
            HostMessage::Hello {
                api: "margin-1".into()
            }
        );
        let second = read_message::<HostMessage>(&mut reader)?.context("second")?;
        assert_eq!(second.message, HostMessage::Suspend { doc: "d1".into() });
        assert!(read_message::<HostMessage>(&mut reader)?.is_none());
        Ok(())
    }

    #[test]
    fn bytes_round_trip() -> Result<()> {
        let mut buffer = Vec::new();
        let message = EditorMessage::Save {
            doc: "d".into(),
            id: Some(3),
            error: None,
        };
        write_message_with_bytes(&mut buffer, &message, Some(b"\x00\x01board"))?;
        write_message(&mut buffer, &HostMessage::Saved { doc: "d".into() })?;
        let mut reader = Cursor::new(buffer);
        let first = read_message::<EditorMessage>(&mut reader)?.context("first")?;
        assert_eq!(first.message, message);
        assert_eq!(first.bytes.as_deref(), Some(&b"\x00\x01board"[..]));
        let second = read_message::<HostMessage>(&mut reader)?.context("second")?;
        assert_eq!(second.message, HostMessage::Saved { doc: "d".into() });
        assert!(second.bytes.is_none());
        Ok(())
    }

    #[test]
    fn binary_content_follows_json() -> Result<()> {
        let json = br#"{"type":"cursor","doc":"d","shape":"text","bytesLen":3}"#;
        let mut buffer = (json.len() as u32).to_le_bytes().to_vec();
        buffer.extend_from_slice(json);
        buffer.extend_from_slice(b"abc");
        let received =
            read_message::<EditorMessage>(&mut Cursor::new(buffer))?.context("message")?;
        assert_eq!(received.bytes.as_deref(), Some(&b"abc"[..]));
        Ok(())
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let mut buffer = 10u32.to_le_bytes().to_vec();
        buffer.extend_from_slice(b"{}");
        assert!(read_message::<HostMessage>(&mut Cursor::new(buffer)).is_err());
    }
}
