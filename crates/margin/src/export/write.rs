//! Writing an export: the bytes go to a temporary file in the target's folder, are synced, and
//! then take the target's name. A failure drops the temporary file, so no partial file stays and
//! an existing target keeps its bytes and modification time.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::{ErrorKind, ExportError};

fn bad_path(message: impl Into<String>) -> ExportError {
    ExportError::new(ErrorKind::BadPath, message)
}

/// The folder a target sits in. A bare file name sits in the current folder.
fn folder_of(target: &Path) -> &Path {
    match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// A path that is the same for every way to name the file: the real path of the file, or of its
/// folder plus its name when the file does not exist yet.
fn real(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    match (folder_of(path).canonicalize(), path.file_name()) {
        (Ok(folder), Some(name)) => folder.join(name),
        _ => path.to_path_buf(),
    }
}

/// The file an export goes to when the person names none: the document's name with the format's
/// extension, in the document's folder. When that is the document's own file, because the format
/// has the document's extension, the format id joins the name: `contract-flattened.pdf`.
pub fn default_target(document: &Path, format_id: &str, extension: &str) -> PathBuf {
    let stem = document
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let plain = document.with_file_name(format!("{stem}.{extension}"));
    if real(&plain) == real(document) {
        document.with_file_name(format!("{stem}-{format_id}.{extension}"))
    } else {
        plain
    }
}

/// Refuses a target that cannot be written, before the editor does any work: the document's own
/// file, a folder that does not exist, a folder where a file should be, and an existing file
/// when `overwrite` is false.
pub fn check_target(
    target: &Path,
    document: Option<&Path>,
    overwrite: bool,
) -> Result<(), ExportError> {
    if target.file_name().is_none() {
        return Err(bad_path(format!("{} is not a file path", target.display())));
    }
    if let Some(document) = document
        && real(target) == real(document)
    {
        return Err(bad_path(format!(
            "{} is the document itself; choose another file",
            target.display()
        )));
    }
    let folder = folder_of(target);
    if !folder.is_dir() {
        return Err(bad_path(format!(
            "the folder {} does not exist",
            folder.display()
        )));
    }
    if target.is_dir() {
        return Err(bad_path(format!("{} is a folder", target.display())));
    }
    if !overwrite && target.exists() {
        return Err(ExportError::new(
            ErrorKind::FileExists,
            format!("{} already exists", target.display()),
        ));
    }
    Ok(())
}

/// A hidden name for the file an editor writes an export into, in the target's folder, such as
/// `.clip.mp4.margin-export-k3x9a1bq`. The returned guard removes the file when it drops, so
/// every failure path cleans up. Nothing exists at the path yet.
pub fn temp_for(target: &Path) -> Result<tempfile::TempPath, ExportError> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let failed = |error: std::io::Error| {
        ExportError::new(
            ErrorKind::ExportFailed,
            format!(
                "couldn't create a temporary file next to {}: {error}",
                target.display()
            ),
        )
    };
    let placeholder = tempfile::Builder::new()
        .prefix(&format!(".{name}.margin-export-"))
        .tempfile_in(folder_of(target))
        .map_err(failed)?
        .into_temp_path();
    // Reserve the name only: the editor creates the file itself.
    std::fs::remove_file(&placeholder).map_err(failed)?;
    Ok(placeholder)
}

/// Gives the file an editor wrote the name `target`. With `overwrite` false it never replaces a
/// file, even one that appeared after [`check_target`]. Fails when the editor left no file.
pub fn finish_file(
    temp: tempfile::TempPath,
    target: &Path,
    overwrite: bool,
) -> Result<u64, ExportError> {
    let failed = |what: &str, error: std::io::Error| {
        ExportError::new(
            ErrorKind::ExportFailed,
            format!("couldn't {what} {}: {error}", target.display()),
        )
    };
    let size = match std::fs::metadata(&temp) {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(_) => {
            return Err(ExportError::new(
                ErrorKind::ExportFailed,
                "the editor said it wrote the export, but what it wrote is not a file",
            ));
        }
        Err(_) => {
            return Err(ExportError::new(
                ErrorKind::ExportFailed,
                "the editor said it wrote the export, but there is no file",
            ));
        }
    };
    set_mode(&temp, target);
    if overwrite {
        temp.persist(target)
            .map_err(|e| failed("replace", e.error))?;
    } else {
        temp.persist_noclobber(target).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                ExportError::new(
                    ErrorKind::FileExists,
                    format!("{} already exists", target.display()),
                )
            } else {
                failed("write", e.error)
            }
        })?;
    }
    Ok(size)
}

/// Writes `bytes` as `target`. With `overwrite` false it never replaces a file, even one that
/// appeared after [`check_target`].
pub fn write_file(target: &Path, bytes: &[u8], overwrite: bool) -> Result<(), ExportError> {
    let failed = |what: &str, error: std::io::Error| {
        ExportError::new(
            ErrorKind::ExportFailed,
            format!("couldn't {what} {}: {error}", target.display()),
        )
    };
    let mut temp = tempfile::Builder::new()
        .prefix(".margin-export-")
        .tempfile_in(folder_of(target))
        .map_err(|e| failed("create a temporary file next to", e))?;
    temp.write_all(bytes).map_err(|e| failed("write", e))?;
    temp.as_file().sync_all().map_err(|e| failed("write", e))?;
    set_mode(temp.path(), target);
    if overwrite {
        temp.persist(target)
            .map_err(|e| failed("replace", e.error))?;
    } else {
        temp.persist_noclobber(target).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                ExportError::new(
                    ErrorKind::FileExists,
                    format!("{} already exists", target.display()),
                )
            } else {
                failed("write", e.error)
            }
        })?;
    }
    Ok(())
}

/// A temporary file is private to its owner. The export gets the mode of the file it replaces,
/// or the usual 0644 for a new one.
#[cfg(unix)]
fn set_mode(temp: &Path, target: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(target)
        .map(|m| m.permissions().mode() & 0o7777)
        .unwrap_or(0o644);
    let _ = std::fs::set_permissions(temp, std::fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_temp: &Path, _target: &Path) {}
