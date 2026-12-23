//! File identity where the system has no way to turn an identity back into a path. It scans the
//! folder the file was last seen in.

use std::path::{Path, PathBuf};

use super::FileIdentity;

pub(super) fn locate(id: FileIdentity, old: &Path) -> Option<PathBuf> {
    let folder = old.parent()?;
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| super::identity_of_path(p) == Some(id))
}

pub(super) fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() && !super::same_file(from, to) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "the target exists",
        ));
    }
    std::fs::rename(from, to)
}
