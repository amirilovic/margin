//! Linux: the control channel is file descriptor 3, a Unix socket, as on macOS. The surfaces
//! come over the same socket: a `surfaceFds` message with the descriptors of two surfaces
//! attached to it.

use std::os::fd::FromRawFd as _;
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use margin_editor_protocol::protocol::{CONTROL_FD, SurfaceMode};
use margin_editor_protocol::surface::fd::{FdQueue, FdReader};
use margin_editor_protocol::surface::{ReceivedSurfaces, SurfaceInbox, vk};

pub type Reader = FdReader;
pub type Writer = UnixStream;
pub type Received = ReceivedSurfaces;

/// The descriptors that arrived on the control socket and wait for their message.
static QUEUE: OnceLock<FdQueue> = OnceLock::new();

/// The two ends of the control channel. The clipboard calls of this process go over the same
/// socket (see `clipboard::linux`).
pub fn open_control() -> Result<(Reader, Writer)> {
    // SAFETY: Margin passes the control socket as fd 3, and nothing else in this process owns it.
    let stream = unsafe { UnixStream::from_raw_fd(CONTROL_FD) };
    let queue = FdQueue::default();
    QUEUE
        .set(queue.clone())
        .map_err(|_| anyhow::anyhow!("the control channel was opened twice"))?;
    crate::clipboard::install(stream.try_clone()?);
    let reader = FdReader::new(stream.try_clone()?, queue);
    Ok((reader, stream))
}

pub struct Inbox {
    inbox: SurfaceInbox,
    queue: FdQueue,
}

impl Inbox {
    pub fn check_in() -> Result<Self> {
        Ok(Self {
            inbox: SurfaceInbox::new(),
            queue: QUEUE
                .get()
                .cloned()
                .context("the control channel is not open")?,
        })
    }

    /// Keeps the pair that a `surfaceFds` message announced, taking its two descriptors from
    /// the socket's queue.
    pub fn insert(
        &mut self,
        ids: [u32; 2],
        width: u32,
        height: u32,
        stride: u32,
        mode: SurfaceMode,
        config: Option<&str>,
    ) -> Result<()> {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if queue.len() < 2 {
            bail!(
                "the surfaces {ids:?} came with {} descriptors, not 2",
                queue.len()
            );
        }
        let (Some(a), Some(b)) = (queue.pop_front(), queue.pop_front()) else {
            bail!("the descriptor queue emptied while it was read");
        };
        drop(queue);
        let config = match config {
            Some(name) => Some(
                vk::Config::from_name(name)
                    .with_context(|| format!("unknown surface layout {name}"))?,
            ),
            None => None,
        };
        self.inbox.insert(ReceivedSurfaces {
            ids,
            width,
            height,
            stride,
            mode,
            config,
            fds: [a, b],
        });
        Ok(())
    }

    pub fn take(&mut self, ids: [u32; 2], timeout: Duration) -> Result<Received> {
        self.inbox.take(ids, timeout)
    }
}
