//! Watches the folders of open files and reports changed file paths.
//!
//! Folders are watched rather than files, so editors that save by writing a
//! temporary file and renaming it over the original are still seen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

pub struct FileWatcher {
    watcher: Option<RecommendedWatcher>,
    /// How many watched files live in each folder.
    folders: HashMap<PathBuf, usize>,
}

impl FileWatcher {
    /// Starts the watcher. Changed paths arrive on the returned receiver.
    pub fn new() -> (Self, UnboundedReceiver<PathBuf>) {
        let (tx, rx) = unbounded::<PathBuf>();
        // gpui's test scheduler rejects wakeups from foreign threads, so unit
        // tests drive `on_disk_change` directly instead.
        let watcher = if cfg!(test) {
            None
        } else {
            Self::spawn(tx)
                .inspect_err(|err| log::warn!("file watching is off: {err}"))
                .ok()
        };
        (
            Self {
                watcher,
                folders: HashMap::new(),
            },
            rx,
        )
    }

    fn spawn(tx: UnboundedSender<PathBuf>) -> notify::Result<RecommendedWatcher> {
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            for path in event.paths {
                if tx.unbounded_send(path).is_err() {
                    return;
                }
            }
        })
    }

    pub fn watch(&mut self, file: &Path) {
        let Some(folder) = file.parent() else { return };
        let count = self.folders.entry(folder.to_path_buf()).or_insert(0);
        *count += 1;
        if *count == 1
            && let Some(watcher) = self.watcher.as_mut()
            && let Err(err) = watcher.watch(folder, RecursiveMode::NonRecursive)
        {
            log::warn!("cannot watch {}: {err}", folder.display());
        }
    }

    pub fn unwatch(&mut self, file: &Path) {
        let Some(folder) = file.parent() else { return };
        let Some(count) = self.folders.get_mut(folder) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            self.folders.remove(folder);
            if let Some(watcher) = self.watcher.as_mut() {
                let _ = watcher.unwatch(folder);
            }
        }
    }
}
