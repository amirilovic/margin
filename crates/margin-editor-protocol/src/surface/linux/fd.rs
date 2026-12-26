//! File descriptors between the host and the editor: `SCM_RIGHTS` on the control socket, memfds
//! and shared mappings.
//!
//! The control channel is a `SOCK_STREAM` Unix socket on descriptor 3. A message that carries
//! descriptors is sent with `sendmsg`, the descriptors attached to the first bytes of its frame.
//! The editor reads with `recvmsg` all the time, so descriptors that arrive with a frame are
//! kept in a queue instead of being dropped by a plain `read`. Linux never merges bytes from
//! before and after a descriptor-carrying segment in one read, so the descriptors of a frame are
//! in the queue once its length prefix was read.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

/// The most descriptors one message carries.
pub const MAX_FDS: usize = 8;

/// Descriptors that arrived on a socket and were not yet claimed by the message they belong to.
pub type FdQueue = Arc<Mutex<VecDeque<OwnedFd>>>;

/// Sends `data` once, with `fds` attached. Returns how many bytes of `data` were sent.
pub fn send_with_fds(sock: RawFd, data: &[u8], fds: &[RawFd]) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    let payload = std::mem::size_of_val(fds);
    // SAFETY: CMSG_SPACE only computes a size.
    let space = unsafe { libc::CMSG_SPACE(payload as u32) } as usize;
    let mut control = vec![0u8; if fds.is_empty() { 0 } else { space }];
    // SAFETY: A zeroed msghdr is valid; the fields used are set below.
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    header.msg_iov = &mut iov;
    header.msg_iovlen = 1;
    if !fds.is_empty() {
        header.msg_control = control.as_mut_ptr().cast();
        header.msg_controllen = space as _;
        // SAFETY: `control` holds `space` bytes, enough for one header and the descriptors.
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&header);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(payload as u32) as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr().cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                payload,
            );
        }
    }
    loop {
        // SAFETY: `header` points at `iov` and `control`, which outlive the call.
        let sent = unsafe { libc::sendmsg(sock, &header, libc::MSG_NOSIGNAL) };
        if sent >= 0 {
            return Ok(sent as usize);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Reads once into `buf`. Descriptors that came with the bytes are appended to `fds`.
pub fn recv_with_fds(sock: RawFd, buf: &mut [u8], fds: &mut Vec<OwnedFd>) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    // SAFETY: CMSG_SPACE only computes a size.
    let space = unsafe { libc::CMSG_SPACE((MAX_FDS * size_of::<RawFd>()) as u32) } as usize;
    let mut control = vec![0u8; space];
    // SAFETY: A zeroed msghdr is valid; the fields used are set below.
    let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
    header.msg_iov = &mut iov;
    header.msg_iovlen = 1;
    header.msg_control = control.as_mut_ptr().cast();
    header.msg_controllen = space as _;
    let received = loop {
        // SAFETY: `header` points at `iov` and `control`, which outlive the call.
        let n = unsafe { libc::recvmsg(sock, &mut header, libc::MSG_CMSG_CLOEXEC) };
        if n >= 0 {
            break n as usize;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    // SAFETY: The kernel filled `control` with well-formed headers; each SCM_RIGHTS payload is a
    // list of descriptors that this process now owns.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&header);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(cmsg);
                let len = ((*cmsg).cmsg_len as usize).saturating_sub(libc::CMSG_LEN(0) as usize);
                for i in 0..len / size_of::<RawFd>() {
                    let mut raw: RawFd = 0;
                    std::ptr::copy_nonoverlapping(
                        data.add(i * size_of::<RawFd>()),
                        (&mut raw as *mut RawFd).cast::<u8>(),
                        size_of::<RawFd>(),
                    );
                    fds.push(OwnedFd::from_raw_fd(raw));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&header, cmsg);
        }
    }
    if header.msg_flags & libc::MSG_CTRUNC != 0 {
        // Some descriptors were dropped, so the queue no longer matches the messages. The ones
        // that arrived are in `fds` and close with it.
        return Err(io::Error::other("control data truncated, descriptors lost"));
    }
    Ok(received)
}

/// The host's write end of the control socket. [`FdWriter::attach`] sets descriptors that go out
/// with the next write, which is the first bytes of the next frame.
pub struct FdWriter {
    stream: UnixStream,
    pending: Vec<OwnedFd>,
}

impl FdWriter {
    pub fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            pending: Vec::new(),
        }
    }

    /// Sends `fds` with the next write. They close here once sent.
    pub fn attach(&mut self, fds: Vec<OwnedFd>) {
        self.pending = fds;
    }

    /// Ends the host's side of the channel, so the editor reads the end of its input.
    pub fn shutdown(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Write);
    }
}

impl Write for FdWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            return self.stream.write(buf);
        }
        let raw: Vec<RawFd> = self.pending.iter().map(AsRawFd::as_raw_fd).collect();
        let sent = send_with_fds(self.stream.as_raw_fd(), buf, &raw)?;
        self.pending.clear();
        Ok(sent)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// The editor's read end of the control socket. Descriptors that arrive are put in the queue.
pub struct FdReader {
    stream: UnixStream,
    fds: FdQueue,
}

impl FdReader {
    pub fn new(stream: UnixStream, fds: FdQueue) -> Self {
        Self { stream, fds }
    }
}

impl Read for FdReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut got = Vec::new();
        let n = recv_with_fds(self.stream.as_raw_fd(), buf, &mut got);
        if !got.is_empty() {
            self.fds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(got);
        }
        n
    }
}

/// An anonymous file of `len` bytes, closed on exec.
pub fn memfd(name: &str, len: u64) -> io::Result<OwnedFd> {
    let name = std::ffi::CString::new(name).map_err(io::Error::other)?;
    // SAFETY: `name` is NUL-terminated.
    let fd =
        unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: memfd_create returned a new descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let len = libc::off_t::try_from(len).map_err(io::Error::other)?;
    // SAFETY: A plain ftruncate on a descriptor we own.
    if unsafe { libc::ftruncate(fd.as_raw_fd(), len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // The other process holds a duplicate. Without the seals it could shrink the file, and the
    // next access through the mapping would raise SIGBUS in this one.
    // SAFETY: A plain fcntl on a descriptor we own.
    let sealed = unsafe {
        libc::fcntl(
            fd.as_raw_fd(),
            libc::F_ADD_SEALS,
            libc::F_SEAL_SHRINK | libc::F_SEAL_GROW,
        )
    };
    if sealed != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

/// A duplicate of `fd`, closed on exec, numbered above the standard three.
pub fn dup(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: A plain fcntl on a descriptor the caller keeps open.
    let new = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if new < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fcntl returned a new descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(new) })
}

/// A shared mapping of a whole memfd. It unmaps on drop.
pub struct Mapping {
    ptr: *mut u8,
    len: usize,
}

// SAFETY: The mapping is plain memory that its owner reads or writes from one thread at a time.
unsafe impl Send for Mapping {}

impl Mapping {
    pub fn new(fd: RawFd, len: usize, writable: bool) -> io::Result<Self> {
        let prot = if writable {
            libc::PROT_READ | libc::PROT_WRITE
        } else {
            libc::PROT_READ
        };
        // A file shorter than the mapping would raise SIGBUS on access.
        // SAFETY: A zeroed stat is valid, and fstat fills it for a descriptor the caller keeps open.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `stat` is a valid out pointer.
        if unsafe { libc::fstat(fd, &mut stat) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if u64::try_from(stat.st_size).map_or(true, |size| size < len as u64) {
            return Err(io::Error::other("the memfd is shorter than the surface"));
        }
        // SAFETY: A fresh shared mapping of a descriptor the caller keeps open for the call.
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, prot, libc::MAP_SHARED, fd, 0) };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            ptr: ptr.cast(),
            len,
        })
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` maps `len` bytes until drop.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `ptr` maps `len` bytes until drop, and `&mut self` is the only way in.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: Unmaps exactly the range `new` mapped.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

/// The number of open descriptors of a process, from `/proc/<pid>/fd`.
pub fn fd_count(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/fd")).map_or(0, |d| d.count())
}

/// `CLOCK_MONOTONIC` in nanoseconds. It is the same clock in every process of the machine.
pub fn now_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: A valid out value.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn a_memfd_crosses_a_socketpair_between_two_threads_with_its_contents() {
        let (host, editor) = UnixStream::pair().unwrap();
        let fd = memfd("test", 4096).unwrap();
        let mut map = Mapping::new(fd.as_raw_fd(), 4096, true).unwrap();
        map.as_mut_slice()[..5].copy_from_slice(b"hello");

        let queue: FdQueue = FdQueue::default();
        let reader_queue = queue.clone();
        let reader = std::thread::spawn(move || {
            let mut reader = FdReader::new(editor, reader_queue);
            let mut head = [0u8; 4];
            reader.read_exact(&mut head).unwrap();
            let mut rest = [0u8; 3];
            reader.read_exact(&mut rest).unwrap();
            (head, rest)
        });
        let mut writer = FdWriter::new(host);
        writer.attach(vec![dup(fd.as_raw_fd()).unwrap()]);
        writer.write_all(b"abcdefg").unwrap();
        let (head, rest) = reader.join().unwrap();
        assert_eq!((&head, &rest), (b"abcd", b"efg"));

        let received = queue.lock().unwrap().pop_front().unwrap();
        let again = Mapping::new(received.as_raw_fd(), 4096, false).unwrap();
        assert_eq!(&again.as_slice()[..5], b"hello");
        assert!(queue.lock().unwrap().is_empty());
        // The writer closed its copy once sent: only `fd` is left on this side.
        assert!(writer.pending.is_empty());
    }

    #[test]
    fn descriptors_arrive_with_their_own_frame_and_not_the_next() {
        let (host, editor) = UnixStream::pair().unwrap();
        let a = memfd("a", 16).unwrap();
        let mut writer = FdWriter::new(host);
        writer.attach(vec![dup(a.as_raw_fd()).unwrap()]);
        writer.write_all(b"one").unwrap();
        writer.write_all(b"two").unwrap();
        let queue = FdQueue::default();
        let mut reader = FdReader::new(editor, queue.clone());
        let mut buf = [0u8; 3];
        reader.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"one");
        assert_eq!(queue.lock().unwrap().len(), 1);
        reader.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"two");
        assert_eq!(queue.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_plain_write_carries_no_descriptor() {
        let (host, editor) = UnixStream::pair().unwrap();
        let mut writer = FdWriter::new(host);
        writer.write_all(b"x").unwrap();
        let queue = FdQueue::default();
        let mut buf = [0u8; 1];
        FdReader::new(editor, queue.clone())
            .read_exact(&mut buf)
            .unwrap();
        assert!(queue.lock().unwrap().is_empty());
    }
}
