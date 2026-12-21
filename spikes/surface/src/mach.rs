//! The surface channel from `PROTOCOL.md` section 1: IOSurfaces travel from the host to the
//! editor process as Mach ports.
//!
//! A Unix socket can't carry a Mach port, so the two processes first meet through a bootstrap
//! name, the way Chromium's `MachPortRendezvousServer` does:
//!
//! 1. The host checks in a per-process service name with `bootstrap_check_in` and receives on it.
//! 2. It passes that name to the child at spawn in `MARGIN_MACH_RENDEZVOUS`.
//! 3. The child looks the name up, allocates its own receive port and sends a send right to it in
//!    a check-in message.
//! 4. The host reads the sender's pid from the message's audit trailer and accepts the right
//!    only from a process it spawned.
//!
//! After that the host sends each pair of IOSurfaces straight to the child's port, as send rights
//! made by `IOSurfaceCreateMachPort`.

use anyhow::{Context as _, Result, bail};
use mach2::{
    bootstrap::{bootstrap_check_in, bootstrap_look_up, bootstrap_port},
    kern_return::{KERN_SUCCESS, kern_return_t},
    mach_port::{mach_port_allocate, mach_port_deallocate, mach_port_mod_refs},
    message::{
        MACH_MSG_PORT_DESCRIPTOR, MACH_MSG_SUCCESS, MACH_MSG_TIMEOUT_NONE, MACH_MSG_TYPE_COPY_SEND,
        MACH_MSG_TYPE_MAKE_SEND, MACH_MSG_TYPE_MOVE_SEND, MACH_MSGH_BITS, MACH_MSGH_BITS_COMPLEX,
        MACH_RCV_MSG, MACH_RCV_TIMEOUT, MACH_RCV_TRAILER_AUDIT, MACH_SEND_MSG, MACH_SEND_TIMEOUT,
        mach_msg, mach_msg_audit_trailer_t, mach_msg_body_t, mach_msg_destroy, mach_msg_header_t,
        mach_msg_option_t, mach_msg_port_descriptor_t,
    },
    port::{MACH_PORT_NULL, MACH_PORT_RIGHT_RECEIVE, mach_port_t},
    traps::mach_task_self,
};
use objc2_core_foundation::CFRetained;
use objc2_io_surface::IOSurfaceRef;
use std::{
    collections::HashMap,
    ffi::CString,
    mem::size_of,
    ptr,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// The environment variable that carries the rendezvous service name to the child.
pub const RENDEZVOUS_ENV: &str = "MARGIN_MACH_RENDEZVOUS";

const CHECK_IN_ID: i32 = 0x4d47_0001;
const SURFACES_ID: i32 = 0x4d47_0002;

/// The bootstrap service name the host with this pid checks in.
pub fn rendezvous_name(host_pid: u32) -> String {
    format!("dev.margin.surface.rendezvous.{host_pid}")
}

/// An owned send right. Dropping it releases the right.
#[derive(Debug)]
pub struct SendRight(mach_port_t);

impl SendRight {
    pub fn name(&self) -> mach_port_t {
        self.0
    }
}

impl Drop for SendRight {
    fn drop(&mut self) {
        // SAFETY: We own exactly one user reference to this send right.
        unsafe {
            mach_port_deallocate(mach_task_self(), self.0);
        }
    }
}

/// An owned receive right. Dropping it destroys the port.
#[derive(Debug)]
pub struct ReceiveRight(mach_port_t);

impl ReceiveRight {
    pub fn allocate() -> Result<Self> {
        let mut name: mach_port_t = MACH_PORT_NULL;
        // SAFETY: The out pointer is valid for one write.
        let kr =
            unsafe { mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &mut name) };
        check(kr, "mach_port_allocate")?;
        Ok(Self(name))
    }

    pub fn name(&self) -> mach_port_t {
        self.0
    }
}

impl Drop for ReceiveRight {
    fn drop(&mut self) {
        // SAFETY: We own this receive right.
        unsafe {
            mach_port_mod_refs(mach_task_self(), self.0, MACH_PORT_RIGHT_RECEIVE, -1);
        }
    }
}

fn check(kr: kern_return_t, what: &str) -> Result<()> {
    if kr == KERN_SUCCESS {
        Ok(())
    } else {
        bail!("{what} failed: {kr:#x}")
    }
}

/// Receive requests the audit trailer, which carries the sender's pid.
fn trailer_option() -> mach_msg_option_t {
    // MACH_RCV_TRAILER_TYPE(MACH_MSG_TRAILER_FORMAT_0) | MACH_RCV_TRAILER_ELEMENTS(AUDIT)
    (MACH_RCV_TRAILER_AUDIT as mach_msg_option_t & 0xf) << 24
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct CheckInMessage {
    header: mach_msg_header_t,
    body: mach_msg_body_t,
    port: mach_msg_port_descriptor_t,
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
struct SurfacesMessage {
    header: mach_msg_header_t,
    body: mach_msg_body_t,
    ports: [mach_msg_port_descriptor_t; 2],
    ids: [u32; 2],
    width: u32,
    height: u32,
}

/// A receive buffer big enough for any message on these ports plus the audit trailer.
#[repr(C, align(8))]
struct ReceiveBuffer([u8; 512]);

impl ReceiveBuffer {
    fn new() -> Self {
        Self([0; 512])
    }

    fn header(&self) -> mach_msg_header_t {
        // SAFETY: The buffer is larger than a header and the read is unaligned-safe.
        unsafe { ptr::read_unaligned(self.0.as_ptr().cast()) }
    }

    fn read<T: Copy>(&self) -> Option<T> {
        let header = self.header();
        if (header.msgh_size as usize) < size_of::<T>() || size_of::<T>() > self.0.len() {
            return None;
        }
        // SAFETY: The message is at least size_of::<T>() bytes, T is plain old data.
        Some(unsafe { ptr::read_unaligned(self.0.as_ptr().cast()) })
    }

    fn audit_pid(&self) -> Option<i32> {
        let header = self.header();
        let offset = (header.msgh_size as usize).next_multiple_of(4);
        if offset + size_of::<mach_msg_audit_trailer_t>() > self.0.len() {
            return None;
        }
        // SAFETY: The kernel appends the requested trailer right after the message body.
        let trailer: mach_msg_audit_trailer_t =
            unsafe { ptr::read_unaligned(self.0.as_ptr().add(offset).cast()) };
        if (trailer.msgh_trailer_size as usize) < size_of::<mach_msg_audit_trailer_t>() {
            return None;
        }
        // audit_token_to_pid reads val[5].
        Some(trailer.msgh_audit.val[5] as i32)
    }

    /// Releases any rights a message we are not going to use carried.
    fn destroy(&mut self) {
        // SAFETY: The buffer holds a message the kernel delivered.
        unsafe { mach_msg_destroy(self.0.as_mut_ptr().cast()) }
    }

    fn receive(&mut self, port: mach_port_t, timeout: Option<Duration>) -> Result<()> {
        let mut option = MACH_RCV_MSG | trailer_option();
        let timeout_ms = match timeout {
            Some(timeout) => {
                option |= MACH_RCV_TIMEOUT;
                u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX)
            }
            None => MACH_MSG_TIMEOUT_NONE,
        };
        // SAFETY: The buffer is writable for its full length.
        let kr = unsafe {
            mach_msg(
                self.0.as_mut_ptr().cast(),
                option,
                0,
                self.0.len() as u32,
                port,
                timeout_ms,
                MACH_PORT_NULL,
            )
        };
        if kr != MACH_MSG_SUCCESS {
            bail!("mach_msg receive failed: {kr:#x}");
        }
        Ok(())
    }
}

type Registry = Arc<(Mutex<HashMap<i32, SendRight>>, Condvar)>;

/// The host's end of the rendezvous. One per host process.
pub struct RendezvousServer {
    name: String,
    registry: Registry,
}

impl RendezvousServer {
    /// Checks in the service name and starts the thread that accepts check-ins.
    pub fn start() -> Result<Self> {
        let name = rendezvous_name(std::process::id());
        let c_name = CString::new(name.clone())?;
        let mut port: mach_port_t = MACH_PORT_NULL;
        // SAFETY: The name is a valid C string and the out pointer is valid.
        let kr = unsafe { bootstrap_check_in(bootstrap_port, c_name.as_ptr(), &mut port) };
        check(kr, "bootstrap_check_in")?;
        let receive = ReceiveRight(port);
        let registry: Registry = Arc::default();
        let thread_registry = registry.clone();
        std::thread::Builder::new()
            .name("mach-rendezvous".into())
            .spawn(move || accept_check_ins(receive, thread_registry))?;
        Ok(Self { name, registry })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Waits for the process with this pid to check in and returns its surface port.
    pub fn wait_for(&self, pid: i32, timeout: Duration) -> Result<SendRight> {
        let (lock, condvar) = &*self.registry;
        let deadline = Instant::now() + timeout;
        let mut map = lock
            .lock()
            .map_err(|_| anyhow::anyhow!("rendezvous registry poisoned"))?;
        loop {
            if let Some(right) = map.remove(&pid) {
                return Ok(right);
            }
            let now = Instant::now();
            if now >= deadline {
                bail!("child {pid} did not check in within {timeout:?}");
            }
            map = condvar
                .wait_timeout(map, deadline - now)
                .map_err(|_| anyhow::anyhow!("rendezvous registry poisoned"))?
                .0;
        }
    }

    /// Drops a check-in that will never be claimed, for example from a child that died.
    pub fn forget(&self, pid: i32) {
        if let Ok(mut map) = self.registry.0.lock() {
            map.remove(&pid);
        }
    }
}

fn accept_check_ins(port: ReceiveRight, registry: Registry) {
    let mut buffer = ReceiveBuffer::new();
    loop {
        if let Err(error) = buffer.receive(port.name(), None) {
            log::error!("rendezvous: {error:#}");
            continue;
        }
        let header = buffer.header();
        let message = buffer.read::<CheckInMessage>();
        let pid = buffer.audit_pid();
        match (header.msgh_id, message, pid) {
            (CHECK_IN_ID, Some(message), Some(pid))
                if header.msgh_bits & MACH_MSGH_BITS_COMPLEX != 0
                    && message.body.msgh_descriptor_count == 1
                    && message.port.type_ == MACH_MSG_PORT_DESCRIPTOR as u8 =>
            {
                log::debug!("rendezvous: pid {pid} checked in");
                let right = SendRight(message.port.name);
                let (lock, condvar) = &*registry;
                if let Ok(mut map) = lock.lock() {
                    map.insert(pid, right);
                    condvar.notify_all();
                }
            }
            _ => {
                log::warn!("rendezvous: ignoring message {:#x}", header.msgh_id);
                buffer.destroy();
            }
        }
    }
}

/// The child's end of the rendezvous: looks up the host's service and hands it a send right to
/// a new receive port, on which the surfaces will arrive.
pub fn check_in(service_name: &str) -> Result<ReceiveRight> {
    let c_name = CString::new(service_name)?;
    let mut server: mach_port_t = MACH_PORT_NULL;
    // SAFETY: The name is a valid C string and the out pointer is valid.
    let kr = unsafe { bootstrap_look_up(bootstrap_port, c_name.as_ptr(), &mut server) };
    check(kr, "bootstrap_look_up")?;
    let server = SendRight(server);
    let inbox = ReceiveRight::allocate()?;
    let mut message = CheckInMessage {
        header: mach_msg_header_t {
            msgh_bits: MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0) | MACH_MSGH_BITS_COMPLEX,
            msgh_size: size_of::<CheckInMessage>() as u32,
            msgh_remote_port: server.name(),
            msgh_local_port: MACH_PORT_NULL,
            msgh_voucher_port: MACH_PORT_NULL,
            msgh_id: CHECK_IN_ID,
        },
        body: mach_msg_body_t {
            msgh_descriptor_count: 1,
        },
        port: mach_msg_port_descriptor_t::new(inbox.name(), MACH_MSG_TYPE_MAKE_SEND),
    };
    send(&mut message.header, size_of::<CheckInMessage>())?;
    Ok(inbox)
}

fn send(header: &mut mach_msg_header_t, size: usize) -> Result<()> {
    // SAFETY: The header starts a message of `size` bytes that lives for this call.
    let kr = unsafe {
        mach_msg(
            header,
            MACH_SEND_MSG | MACH_SEND_TIMEOUT,
            size as u32,
            0,
            MACH_PORT_NULL,
            1000,
            MACH_PORT_NULL,
        )
    };
    if kr != MACH_MSG_SUCCESS {
        bail!("mach_msg send failed: {kr:#x}");
    }
    Ok(())
}

/// Sends a pair of IOSurfaces, tagged with their protocol ids, to the child's port.
pub fn send_surfaces(
    destination: &SendRight,
    ids: [u32; 2],
    surfaces: [&IOSurfaceRef; 2],
    width: u32,
    height: u32,
) -> Result<()> {
    let ports = surfaces.map(|surface| surface.create_mach_port());
    if ports.contains(&MACH_PORT_NULL) {
        for port in ports.into_iter().filter(|port| *port != MACH_PORT_NULL) {
            drop(SendRight(port));
        }
        bail!("IOSurfaceCreateMachPort returned no port");
    }
    let mut message = SurfacesMessage {
        header: mach_msg_header_t {
            msgh_bits: MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0) | MACH_MSGH_BITS_COMPLEX,
            msgh_size: size_of::<SurfacesMessage>() as u32,
            msgh_remote_port: destination.name(),
            msgh_local_port: MACH_PORT_NULL,
            msgh_voucher_port: MACH_PORT_NULL,
            msgh_id: SURFACES_ID,
        },
        body: mach_msg_body_t {
            msgh_descriptor_count: 2,
        },
        ports: ports.map(|port| mach_msg_port_descriptor_t::new(port, MACH_MSG_TYPE_MOVE_SEND)),
        ids,
        width,
        height,
    };
    let result = send(&mut message.header, size_of::<SurfacesMessage>());
    if result.is_err() {
        // A failed send leaves the moved rights with us. After a timeout the kernel
        // pseudo-receives the message and may hand the rights back under new names, which it
        // writes into the descriptors, so read the names from there.
        let returned = message.ports;
        for port in returned {
            if port.name != MACH_PORT_NULL {
                drop(SendRight(port.name));
            }
        }
    }
    result
}

/// A pair of IOSurfaces received from the host.
pub struct ReceivedSurfaces {
    pub ids: [u32; 2],
    pub width: u32,
    pub height: u32,
    pub surfaces: [CFRetained<IOSurfaceRef>; 2],
}

/// Waits for the pair of surfaces whose first id is `first_id`. Older pairs still queued, from
/// resizes that were superseded, are released.
pub fn receive_surfaces(
    inbox: &ReceiveRight,
    first_id: u32,
    timeout: Duration,
) -> Result<ReceivedSurfaces> {
    let deadline = Instant::now() + timeout;
    let mut buffer = ReceiveBuffer::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        buffer
            .receive(inbox.name(), Some(left.max(Duration::from_millis(1))))
            .with_context(|| format!("waiting for surfaces {first_id}"))?;
        let header = buffer.header();
        let Some(message) = buffer.read::<SurfacesMessage>() else {
            buffer.destroy();
            continue;
        };
        let valid = header.msgh_id == SURFACES_ID
            && header.msgh_bits & MACH_MSGH_BITS_COMPLEX != 0
            && message.body.msgh_descriptor_count == 2
            && message
                .ports
                .iter()
                .all(|port| port.type_ == MACH_MSG_PORT_DESCRIPTOR as u8);
        if !valid {
            buffer.destroy();
            continue;
        }
        let rights = message.ports.map(|port| SendRight(port.name));
        let ids = message.ids;
        if ids[0] != first_id {
            log::debug!("dropping superseded surfaces {ids:?}");
            continue;
        }
        let [a, b] = &rights;
        let surfaces = [
            IOSurfaceRef::lookup_from_mach_port(a.name()).context("IOSurfaceLookupFromMachPort")?,
            IOSurfaceRef::lookup_from_mach_port(b.name()).context("IOSurfaceLookupFromMachPort")?,
        ];
        return Ok(ReceivedSurfaces {
            ids,
            width: message.width,
            height: message.height,
            surfaces,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::surfaces::SharedSurface;

    /// The whole surface channel inside one process: check in by name, then send a pair of
    /// IOSurfaces and look them up on the other side.
    #[test]
    fn surfaces_travel_over_the_rendezvous() -> Result<()> {
        let server = RendezvousServer::start()?;
        let inbox = check_in(server.name())?;
        let port = server.wait_for(std::process::id() as i32, Duration::from_secs(2))?;

        let a = SharedSurface::new(5, 32, 16, 1.0)?;
        let b = SharedSurface::new(6, 32, 16, 1.0)?;
        send_surfaces(&port, [3, 4], [&a.surface, &b.surface], 32, 16)?;
        send_surfaces(&port, [5, 6], [&a.surface, &b.surface], 32, 16)?;

        // The superseded pair 3, 4 is skipped.
        let received = receive_surfaces(&inbox, 5, Duration::from_secs(2))?;
        assert_eq!(received.ids, [5, 6]);
        assert_eq!((received.width, received.height), (32, 16));
        assert_eq!(received.surfaces[0].id(), a.surface.id());
        assert_eq!(received.surfaces[1].id(), b.surface.id());
        assert!(receive_surfaces(&inbox, 7, Duration::from_millis(50)).is_err());
        Ok(())
    }
}
