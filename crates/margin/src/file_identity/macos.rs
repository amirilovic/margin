//! File identity on macOS: `fsgetpath` turns a volume and file number back into a path, and
//! `renamex_np` renames without replacing.

use std::ffi::{CString, c_char, c_int};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::FileIdentity;

#[repr(C)]
struct FsId {
    val: [i32; 2],
}

// core-names: allow the C ABI
unsafe extern "C" {
    // core-names: end
    fn fsgetpath(buf: *mut c_char, buflen: usize, fsid: *mut FsId, obj_id: u64) -> isize;
}

pub(super) fn locate(id: FileIdentity, old: &Path) -> Option<PathBuf> {
    by_fsgetpath(id).or_else(|| scan_folder(id, old))
}

fn by_fsgetpath(id: FileIdentity) -> Option<PathBuf> {
    let mut buf = vec![0u8; 4096];
    let mut fsid = FsId {
        val: [id.volume as i32, 0],
    };
    // SAFETY: `buf` is a live buffer of the length passed, and `fsid` is a live `fsid_t`.
    let len = unsafe {
        fsgetpath(
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len(),
            &mut fsid,
            id.file,
        )
    };
    if len <= 0 {
        return None;
    }
    // The returned length counts the trailing NUL, so cut at the first one.
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    buf.truncate(end);
    let path = PathBuf::from(std::ffi::OsString::from_vec(buf));
    // The path can differ from the old one by `/private`. Accept it only if it names the file.
    (super::identity_of_path(&path) == Some(id)).then_some(path)
}

fn scan_folder(id: FileIdentity, old: &Path) -> Option<PathBuf> {
    let folder = old.parent()?;
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| super::identity_of_path(p) == Some(id))
}

pub(super) fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    let from_c = CString::new(from.as_os_str().as_bytes())?;
    let to_c = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both pointers come from live NUL-terminated `CString`s.
    let result: c_int =
        unsafe { libc::renamex_np(from_c.as_ptr(), to_c.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    // A volume that ignores case reports the same file under a new case as existing. Let
    // `rename` change the case in that one situation.
    if err.kind() == std::io::ErrorKind::AlreadyExists
        && super::differ_only_in_case(from, to)
        && super::same_file(from, to)
    {
        return std::fs::rename(from, to);
    }
    Err(err)
}
