//! File identity: which file a path names, independent of its name. Margin uses it to follow a
//! file that another program renamed or moved. The per-system code lives in `macos.rs` and
//! `fallback.rs`, and nothing outside this folder touches system-specific APIs.

use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as sys;

#[cfg(not(target_os = "macos"))]
mod fallback;
#[cfg(not(target_os = "macos"))]
use fallback as sys;

/// The volume and the file number of a file. They stay the same when the file is renamed or
/// moved on its volume, and change when a program replaces the file with a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileIdentity {
    volume: u64,
    file: u64,
}

/// The identity of the file at `path`, following symlinks, or `None` where the system gives none.
#[cfg(unix)]
pub fn identity_of_path(path: &Path) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    Some(FileIdentity {
        volume: meta.dev(),
        file: meta.ino(),
    })
}

/// The identity of the file at `path`, following symlinks.
#[cfg(windows)]
pub fn identity_of_path(path: &Path) -> Option<FileIdentity> {
    windows::identity_of_path(path)
}

#[cfg(windows)]
mod windows;

/// The current path of the file with identity `id`, which was last seen at `old`. `None` when
/// the file is gone or cannot be found. The caller still has to check that the result is
/// not in the Trash, still has this identity and is not open elsewhere, because a freed file
/// number can be handed to a new file.
pub fn locate(id: FileIdentity, old: &Path) -> Option<PathBuf> {
    sys::locate(id, old)
}

/// Renames `from` to `to` and fails when `to` exists. A rename that only changes the case of the
/// name is allowed, also on a volume that ignores case.
pub fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    sys::rename_no_replace(from, to)
}

/// True when `a` and `b` are the same file, so also when they differ only by case on a volume
/// that ignores case, or reach the file through a link.
pub fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (identity_of_path(a), identity_of_path(b)) {
        (Some(x), Some(y)) => x == y,
        _ => match (a.canonicalize(), b.canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        },
    }
}

/// True when any part of `path` is a Trash folder.
pub fn in_trash(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    if path.ancestors().any(|a| a.ends_with(".local/share/Trash")) {
        return true;
    }
    path.components().any(|c| {
        let part = c.as_os_str();
        part == ".Trash" || part == ".Trashes"
    })
}

/// True when both paths are the same text except for case. Only the macOS code asks.
#[cfg(target_os = "macos")]
pub(crate) fn differ_only_in_case(a: &Path, b: &Path) -> bool {
    a != b && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn trash_folders_are_recognised() {
        assert!(in_trash(Path::new("/Users/a/.Trash/notes.md")));
        assert!(in_trash(Path::new("/Volumes/X/.Trashes/501/notes.md")));
        assert!(!in_trash(Path::new("/Users/a/Trash/notes.md")));
        assert!(!in_trash(Path::new("/Users/a/notes.md")));
        #[cfg(target_os = "linux")]
        {
            assert!(in_trash(Path::new(
                "/home/a/.local/share/Trash/files/notes.md"
            )));
            assert!(!in_trash(Path::new("/home/a/.local/share/notes.md")));
        }
    }

    #[test]
    fn locate_follows_a_move_into_a_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("a.md");
        std::fs::write(&old, "x").unwrap();
        let id = identity_of_path(&old).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let new = dir.path().join("sub").join("b.md");
        std::fs::rename(&old, &new).unwrap();
        let found = locate(id, &old);
        #[cfg(target_os = "macos")]
        assert!(found.as_deref().is_some_and(|p| same_file(p, &new)));
        // The fallback only scans the old folder, so it does not find a file in a subfolder.
        #[cfg(not(target_os = "macos"))]
        assert!(found.is_none());
    }

    #[test]
    fn locate_follows_a_rename_in_the_same_folder() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("a.md");
        std::fs::write(&old, "x").unwrap();
        let id = identity_of_path(&old).unwrap();
        let new = dir.path().join("b.md");
        std::fs::rename(&old, &new).unwrap();
        let found = locate(id, &old).unwrap();
        assert!(same_file(&found, &new));
    }

    #[test]
    fn locate_finds_nothing_after_a_delete() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("a.md");
        std::fs::write(&old, "x").unwrap();
        let id = identity_of_path(&old).unwrap();
        std::fs::remove_file(&old).unwrap();
        assert!(locate(id, &old).is_none());
    }

    #[test]
    fn rename_no_replace_refuses_an_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(rename_no_replace(&a, &b).is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        let c = dir.path().join("c.md");
        rename_no_replace(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(std::fs::read_to_string(&c).unwrap(), "a");
    }

    #[test]
    fn rename_no_replace_changes_only_the_case() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("notes.md"), dir.path().join("Notes.md"));
        std::fs::write(&a, "a").unwrap();
        rename_no_replace(&a, &b).unwrap();
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Notes.md".to_string()]);
    }
}
