//! The messages between the host and the child. Each one is one JSON text sent as one
//! `SOCK_SEQPACKET` message, with the descriptors of a surface attached through `SCM_RIGHTS`.

use serde::{Deserialize, Serialize};

/// How frames reach the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// A linear BGRA8 Vulkan image whose memory is a dma-buf.
    Dmabuf,
    /// A memfd the child writes after a GPU copy and the host uploads.
    Memfd,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Dmabuf => "dmabuf",
            Mode::Memfd => "memfd",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToChild {
    /// First message. `adapter_uuid` is the host's Vulkan device UUID in hex, so the child picks
    /// the same GPU.
    Hello { mode: Mode, adapter_uuid: String },
    /// A new surface; its descriptor is attached. The child draws into it from its next frame.
    Surface {
        id: u64,
        width: u32,
        height: u32,
        mode: Mode,
        /// `Config::name` for a dma-buf, empty for a memfd.
        tiling: String,
        stride: u32,
    },
    /// The child drops its import of the surface and answers `Released`.
    Release { id: u64 },
    /// The host presented frame `seq`; the child may draw the next one.
    Ack { seq: u64 },
    Quit,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToHost {
    /// The child's device is up. `uuid_matched` says whether it found the host's GPU.
    Ready {
        adapter: String,
        backend: String,
        adapter_uuid: String,
        uuid_matched: bool,
        /// `Ok` when its device has the dma-buf extensions, else why not.
        dmabuf: Result<(), String>,
    },
    /// The child could not use surface `id`.
    ImportFailed { id: u64, reason: String },
    /// The child finished drawing frame `seq` into surface `id`. `t_ns` is `CLOCK_MONOTONIC`.
    Frame { id: u64, seq: u64, t_ns: u64 },
    Released { id: u64 },
    Bye,
}
