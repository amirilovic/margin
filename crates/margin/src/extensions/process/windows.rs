//! Windows: the control channel is two anonymous pipes whose child ends the editor inherits, and
//! surfaces are D3D11 textures whose NT handles are duplicated into the editor's process.
//!
//! The editor gets exactly the handles it needs. `CreateProcessW` is called with a handle list
//! (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`), so nothing else this process holds open, such as a
//! file or another editor's pipe, leaks into the child. Their values are named in the
//! environment, see `margin_editor_protocol::transport`.

use std::ffi::{OsString, c_void};
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result};
use margin_editor_protocol::protocol::HostMessage;
use margin_editor_protocol::surface::TargetProcess;
use margin_editor_protocol::transport::{CONTROL_IN_ENV, CONTROL_OUT_ENV};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, PROCESS_INFORMATION, PROCESS_TERMINATE,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use super::Started;
use crate::extensions::surface::Native;

/// `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`: `ProcThreadAttributeHandleList` (2) with the input flag.
const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;

/// The host's ends of the control channel.
pub struct Control {
    pub reader: File,
    pub writer: Writer,
}

pub struct Writer(File);

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Writer {
    /// Nothing travels with a message on this system.
    pub fn prepare(&mut self, _message: &HostMessage) {}

    /// Closes the pipe, so the editor reads the end of its input.
    pub fn close(self) {
        drop(self.0);
    }
}

/// The child process, to wait for.
pub struct Child {
    process: OwnedHandle,
}

impl Child {
    /// Waits for the process to end and describes how it ended.
    pub fn wait(&mut self) -> String {
        let handle = HANDLE(self.process.as_raw_handle());
        // SAFETY: `handle` is a live process handle that this struct owns.
        unsafe {
            if WaitForSingleObject(handle, INFINITE) != WAIT_OBJECT_0 {
                return "wait failed".into();
            }
            let mut code = 0u32;
            match GetExitCodeProcess(handle, &mut code) {
                Ok(()) => format!("exit code: {code}"),
                Err(error) => format!("no exit code: {error}"),
            }
        }
    }
}

/// The duplicating side of the surface channel.
pub struct SurfaceLink {
    target: TargetProcess,
}

impl SurfaceLink {
    /// The editor opens its surfaces from handles in its own table, so it is ready to take
    /// them as soon as it runs.
    pub fn wait_ready(&self, _timeout: Duration) -> Result<()> {
        Ok(())
    }

    pub fn forget(&self) {}

    /// Duplicates the pair's handles into the editor and returns the `surfaces` message that
    /// names them there.
    pub fn send(
        &self,
        doc: &str,
        ids: [u32; 2],
        surfaces: [&Native; 2],
        width: u32,
        height: u32,
    ) -> Result<Option<HostMessage>> {
        let handles = [
            surfaces[0].duplicate_into(&self.target)?,
            surfaces[1].duplicate_into(&self.target)?,
        ];
        Ok(Some(HostMessage::Surfaces {
            doc: doc.to_string(),
            ids,
            handles,
            width,
            height,
        }))
    }
}

/// One end of an anonymous pipe, owned.
struct Pipe {
    read: OwnedHandle,
    write: OwnedHandle,
}

/// Makes a pipe whose ends are both inheritable; the caller clears the flag on the host's end.
fn pipe() -> Result<Pipe> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // SAFETY: Valid out slots and attributes.
    unsafe { CreatePipe(&mut read, &mut write, Some(&attributes), 0) }.context("CreatePipe")?;
    // SAFETY: CreatePipe returned two new handles that nothing else owns.
    Ok(unsafe {
        Pipe {
            read: OwnedHandle::from_raw_handle(read.0 as RawHandle),
            write: OwnedHandle::from_raw_handle(write.0 as RawHandle),
        }
    })
}

fn no_inherit(handle: &OwnedHandle) -> Result<()> {
    // SAFETY: A live handle that this process owns.
    unsafe {
        SetHandleInformation(
            HANDLE(handle.as_raw_handle()),
            HANDLE_FLAG_INHERIT.0,
            windows::Win32::Foundation::HANDLE_FLAGS(0),
        )
    }
    .context("SetHandleInformation")
}

/// An inheritable handle to the NUL device, for the editor's stdin and stdout.
fn nul() -> Result<OwnedHandle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: true.into(),
    };
    let name: Vec<u16> = "NUL".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `name` is NUL-terminated and the attributes are valid.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            Some(&attributes),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .context("opening NUL")?;
    // SAFETY: CreateFileW returned a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0 as RawHandle) })
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// The environment block of this process plus the control channel variables.
fn environment(control_in: HANDLE, control_out: HANDLE) -> Vec<u16> {
    let mut block: Vec<u16> = Vec::new();
    let mut push = |entry: OsString| {
        block.extend(entry.encode_wide());
        block.push(0);
    };
    for (key, value) in std::env::vars_os() {
        if key == CONTROL_IN_ENV || key == CONTROL_OUT_ENV {
            continue;
        }
        let mut entry = key;
        entry.push("=");
        entry.push(value);
        push(entry);
    }
    push(format!("{CONTROL_IN_ENV}={}", control_in.0 as usize).into());
    push(format!("{CONTROL_OUT_ENV}={}", control_out.0 as usize).into());
    block.push(0);
    block
}

/// `"<path>" <arg>`, quoted as CommandLineToArgvW reads it.
fn command_line(executable: &Path, arg: &str) -> Vec<u16> {
    let mut line = OsString::from("\"");
    line.push(executable.as_os_str());
    line.push("\" ");
    line.push(arg);
    let mut wide: Vec<u16> = line.encode_wide().collect();
    wide.push(0);
    wide
}

/// Starts `executable <arg>` with the control channel in inherited pipe handles.
pub(super) fn spawn(executable: &Path, arg: &str) -> Result<Started> {
    let to_child = pipe()?;
    let from_child = pipe()?;
    let errors = pipe()?;
    no_inherit(&to_child.write)?;
    no_inherit(&from_child.read)?;
    no_inherit(&errors.read)?;
    let null = nul()?;

    // The handle list: only these cross into the child.
    let mut inherited = [
        raw(&null),
        raw(&to_child.read),
        raw(&from_child.write),
        raw(&errors.write),
    ];

    // SAFETY: The attribute list is built, filled and freed in this block, and everything it
    // points at (the handle array, the strings, the environment) outlives CreateProcessW.
    let process = unsafe {
        let mut size = 0usize;
        // The first call fails and reports the size the list needs.
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut storage = vec![0u8; size];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)
            .context("InitializeProcThreadAttributeList")?;
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            Some(inherited.as_mut_ptr().cast::<c_void>()),
            std::mem::size_of_val(&inherited),
            None,
            None,
        )
        .context("UpdateProcThreadAttribute")?;

        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = raw(&null);
        startup.StartupInfo.hStdOutput = raw(&null);
        startup.StartupInfo.hStdError = raw(&errors.write);
        startup.lpAttributeList = list;

        let mut environment = environment(raw(&to_child.read), raw(&from_child.write));
        let mut line = command_line(executable, arg);
        let application: Vec<u16> = executable
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut info = PROCESS_INFORMATION::default();
        let created = CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            Some(environment.as_mut_ptr().cast::<c_void>()),
            PCWSTR::null(),
            &startup.StartupInfo,
            &mut info,
        );
        DeleteProcThreadAttributeList(list);
        created.context("CreateProcessW")?;
        let _ = CloseHandle(info.hThread);
        (
            OwnedHandle::from_raw_handle(info.hProcess.0 as RawHandle),
            info.dwProcessId,
        )
    };
    let (process, pid) = process;

    // The child holds its ends now; closing ours lets a dead child end the reads.
    drop((to_child.read, from_child.write, errors.write, null));
    let target = TargetProcess::open(pid).context("opening the editor process")?;
    let stderr: Box<dyn Read + Send> = Box::new(File::from(errors.read));
    Ok(Started {
        pid,
        control: Control {
            reader: File::from(from_child.read),
            writer: Writer(File::from(to_child.write)),
        },
        stderr: Some(stderr),
        child: Child { process },
        link: SurfaceLink { target },
    })
}

/// Ends the process `pid` at once.
pub(super) fn kill(pid: u32) {
    // SAFETY: A plain OpenProcess and TerminateProcess on our own child.
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(handle, 1);
            let _ = CloseHandle(handle);
        }
    }
}
