//! FilmCraft's file service for one tab: the native file system, except for the project file,
//! which Margin reads and writes.
//!
//! A read of the project path answers with the bytes Margin sent, and a write to it keeps the
//! bytes in memory for the editor's `save` to hand to Margin. Everything else (the media, the
//! export target, previews) is the native file system.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use filmcraft_engine::Services;

#[derive(Default)]
struct Slot {
    /// The project file's path.
    path: String,
    /// What a read of it returns. `None` reads the disk.
    read: Option<Vec<u8>>,
    /// What the last write to it carried.
    written: Option<Vec<u8>>,
}

#[derive(Clone)]
pub struct ProjectServices {
    inner: Arc<dyn Services>,
    slot: Arc<Mutex<Slot>>,
}

impl ProjectServices {
    pub fn new(inner: Arc<dyn Services>) -> Self {
        Self {
            inner,
            slot: Arc::default(),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The project file is `path`; a read of it returns `bytes`.
    pub fn set_project(&self, path: &str, bytes: Option<Vec<u8>>) {
        let mut slot = self.slot();
        slot.path = path.to_string();
        slot.read = bytes;
        slot.written = None;
    }

    pub fn clear_written(&self) {
        self.slot().written = None;
    }

    /// The bytes of the last write to the project path, once.
    pub fn take_written(&self) -> Option<Vec<u8>> {
        self.slot().written.take()
    }

    fn is_project(&self, path: &str) -> bool {
        let slot = self.slot();
        !slot.path.is_empty() && slot.path == path
    }
}

impl Services for ProjectServices {
    fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
        if self.is_project(path)
            && let Some(bytes) = self.slot().read.clone()
        {
            return Ok(bytes);
        }
        self.inner.read_file(path)
    }

    fn read_file_bounded(&self, path: &str, max: u64) -> std::io::Result<Vec<u8>> {
        if self.is_project(path)
            && let Some(bytes) = self.slot().read.clone()
        {
            if bytes.len() as u64 > max {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("{path}: {} bytes is over the {max} byte limit", bytes.len()),
                ));
            }
            return Ok(bytes);
        }
        self.inner.read_file_bounded(path, max)
    }

    fn write_file(&self, path: &str, data: &[u8]) -> std::io::Result<()> {
        if self.is_project(path) {
            self.slot().written = Some(data.to_vec());
            return Ok(());
        }
        self.inner.write_file(path, data)
    }

    fn write_file_new(&self, path: &str, data: &[u8]) -> std::io::Result<()> {
        if self.is_project(path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Margin writes the project file",
            ));
        }
        self.inner.write_file_new(path, data)
    }

    fn file_size(&self, path: &str) -> std::io::Result<u64> {
        if self.is_project(path)
            && let Some(bytes) = &self.slot().read
        {
            return Ok(bytes.len() as u64);
        }
        self.inner.file_size(path)
    }

    fn read_range(&self, path: &str, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
        self.inner.read_range(path, offset, len)
    }

    fn reader(&self, path: &str) -> Option<std::io::Result<filmcraft_media::SharedReader>> {
        self.inner.reader(path)
    }

    fn list_dir(&self, dir: &str) -> Option<std::io::Result<Vec<String>>> {
        self.inner.list_dir(dir)
    }

    fn file_loader(&self) -> Option<filmcraft_media::sequence::FrameLoader> {
        self.inner.file_loader()
    }

    fn export_in_memory(&self) -> bool {
        self.inner.export_in_memory()
    }

    fn list_entries(
        &self,
        dir: &str,
    ) -> Option<std::io::Result<Vec<filmcraft_engine::media_browser::DirEntry>>> {
        self.inner.list_entries(dir)
    }

    fn volumes(&self) -> Vec<filmcraft_engine::media_browser::Volume> {
        self.inner.volumes()
    }

    fn home_dir(&self) -> Option<String> {
        self.inner.home_dir()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use filmcraft_engine::FsServices;

    #[test]
    fn the_project_path_reads_and_writes_in_memory() {
        let services = ProjectServices::new(Arc::new(FsServices));
        let path = "/nonexistent-margin-test/clip.fcproj";
        services.set_project(path, Some(b"project".to_vec()));
        assert_eq!(services.read_file(path).unwrap(), b"project");
        assert_eq!(services.file_size(path).unwrap(), 7);
        services.write_file(path, b"saved").unwrap();
        assert_eq!(services.take_written().as_deref(), Some(&b"saved"[..]));
        assert!(services.take_written().is_none());
        assert!(!std::path::Path::new(path).exists());
    }

    #[test]
    fn other_paths_are_the_file_system() {
        let services = ProjectServices::new(Arc::new(FsServices));
        services.set_project("/nonexistent-margin-test/clip.fcproj", None);
        let dir = std::env::temp_dir().join(format!("fc-services-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let other = dir.join("other.bin");
        services
            .write_file(other.to_str().unwrap(), b"disk")
            .unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"disk");
        assert!(services.take_written().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
