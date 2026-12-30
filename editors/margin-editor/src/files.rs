//! File panels through Margin (`files/pick` in `designs/PROTOCOL.md`), and the files dropped on
//! the view.
//!
//! [`MarginFiles`] is the document's file service. A pick never blocks the frame: it returns an
//! id at once, the request goes to Margin on the document's next pass, and the answer arrives on a
//! later pass through [`MarginFiles::take_answer`]. One panel shows at a time; later requests
//! wait in order. Reading and writing the chosen files uses the access the editor process already
//! has.
//!
//! The type knows nothing of an app's own file service. An extension wraps it in a small adapter
//! for its app's trait (for the ArtCraft apps, `craft::host::Files`), because each app pins its
//! own version of that trait.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub use margin_editor_protocol::protocol::{FileFilter, PickKind, PickRequest};

/// The answer to a pick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    /// The person cancelled, the panel could not show, or the pick was refused.
    Cancelled,
    /// The chosen paths: one for open, save and folder, one or more for open many. For
    /// [`MarginFiles::save`], the bytes are already written there.
    Paths(Vec<PathBuf>),
    /// [`MarginFiles::save`] could not write the chosen file.
    Failed(String),
}

impl Picked {
    /// The first chosen path, if any.
    pub fn first_path(&self) -> Option<&Path> {
        match self {
            Picked::Paths(paths) => paths.first().map(PathBuf::as_path),
            Picked::Cancelled | Picked::Failed(_) => None,
        }
    }
}

/// One request that waits for its turn, or is on screen.
struct Pending {
    id: u64,
    request: PickRequest,
    /// For [`MarginFiles::save`]: written to the chosen path.
    bytes: Option<Vec<u8>>,
    /// The editor forgot it while it was on screen: its answer is dropped.
    forgotten: bool,
}

#[derive(Default)]
struct State {
    next: u64,
    /// Requests not sent to Margin yet, oldest first.
    waiting: VecDeque<Pending>,
    /// The request on screen: sent, not answered.
    open: Option<Pending>,
    answers: HashMap<u64, Picked>,
}

/// A document's file service over Margin's panels. Cheap to clone; every clone is the same
/// service.
#[derive(Clone)]
pub struct MarginFiles {
    state: Arc<Mutex<State>>,
    /// Asked for a pass when a request is made, so it goes out even when nothing else moves.
    ctx: egui::Context,
}

impl MarginFiles {
    /// Margin's `run` makes one per document. One made by hand sends its requests nowhere, which is
    /// what tests of an adapter need.
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            state: Arc::default(),
            ctx,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enqueue(&self, request: PickRequest, bytes: Option<Vec<u8>>) -> u64 {
        let id = {
            let mut state = self.state();
            state.next += 1;
            let id = state.next;
            state.waiting.push_back(Pending {
                id,
                request,
                bytes,
                forgotten: false,
            });
            id
        };
        self.ctx.request_repaint();
        id
    }

    /// Asks Margin for a panel. The answer comes through [`Self::take_answer`].
    pub fn pick(&self, request: PickRequest) -> u64 {
        self.enqueue(request, None)
    }

    /// Asks Margin for a save panel and writes `bytes` to the chosen path. The answer is the path
    /// once written, [`Picked::Failed`] when the write failed, or [`Picked::Cancelled`].
    pub fn save(&self, request: PickRequest, bytes: Vec<u8>) -> u64 {
        let request = PickRequest {
            kind: PickKind::Save,
            ..request
        };
        self.enqueue(request, Some(bytes))
    }

    /// A pick answered [`Picked::Cancelled`] at once, without a panel: for requests the extension
    /// refuses quietly, such as opening another document.
    pub fn refuse(&self) -> u64 {
        let mut state = self.state();
        state.next += 1;
        let id = state.next;
        state.answers.insert(id, Picked::Cancelled);
        id
    }

    /// The answer to `id`, once it came. Taken: a second call returns `None`.
    pub fn take_answer(&self, id: u64) -> Option<Picked> {
        self.state().answers.remove(&id)
    }

    /// Drops `id`: a waiting request is never shown, and the answer of one on screen is dropped
    /// (a save then writes nothing).
    pub fn forget(&self, id: u64) {
        let mut state = self.state();
        state.waiting.retain(|pending| pending.id != id);
        state.answers.remove(&id);
        if let Some(open) = state.open.as_mut()
            && open.id == id
        {
            open.forgotten = true;
        }
    }

    /// Whether a panel is on screen or waiting for its turn.
    pub fn pending(&self) -> bool {
        let state = self.state();
        state.open.is_some() || !state.waiting.is_empty()
    }

    /// Reads a file, with the access the editor process has.
    pub fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    /// Writes a file whole: into a temporary file next to it, then renamed over it.
    pub fn write(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        write_whole(path, bytes)
    }

    /// The next request to send to Margin, when none is on screen. The run loop calls it, and a
    /// test of an adapter calls it to play Margin.
    pub fn next_request(&self) -> Option<(u64, PickRequest)> {
        let mut state = self.state();
        if state.open.is_some() {
            return None;
        }
        let next = state.waiting.pop_front()?;
        let out = (next.id, next.request.clone());
        state.open = Some(next);
        Some(out)
    }

    /// Margin answered `id`, with the paths it picked (none for a cancel). Returns whether the
    /// editor should see a new pass.
    pub fn answered(&self, id: u64, paths: Option<Vec<String>>) -> bool {
        let mut state = self.state();
        let Some(open) = state.open.take_if(|open| open.id == id) else {
            log::warn!("an answer to pick {id}, which is not on screen");
            return false;
        };
        if open.forgotten {
            return false;
        }
        let paths: Vec<PathBuf> = paths
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let picked = if paths.is_empty() {
            Picked::Cancelled
        } else {
            match (&open.bytes, paths.first()) {
                (Some(bytes), Some(path)) => match write_whole(path, bytes) {
                    Ok(()) => Picked::Paths(vec![path.clone()]),
                    Err(error) => {
                        log::warn!("writing {}: {error}", path.display());
                        Picked::Failed(format!("{} could not be written: {error}", path.display()))
                    }
                },
                _ => Picked::Paths(paths),
            }
        };
        state.answers.insert(id, picked);
        true
    }
}

fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.margin-tmp"));
    std::fs::write(&tmp, bytes)?;
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

/// A file dropped on the view, as egui's dropped files carry it: a path the editor reads with the
/// access it has.
#[derive(Debug)]
pub(crate) struct DroppedPath(pub(crate) PathBuf);

impl egui::DroppedFile for DroppedPath {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn open(kind: PickKind) -> PickRequest {
        PickRequest {
            kind,
            ..Default::default()
        }
    }

    #[test]
    fn one_panel_at_a_time_in_order() {
        let files = MarginFiles::new(egui::Context::default());
        let a = files.pick(open(PickKind::Open));
        let b = files.pick(open(PickKind::Folder));
        assert!(files.pending());
        let (first, _) = files.next_request().unwrap();
        assert_eq!(first, a);
        assert!(files.next_request().is_none(), "the second waits");
        assert!(files.answered(a, Some(vec!["/x.png".into()])));
        assert_eq!(
            files.take_answer(a),
            Some(Picked::Paths(vec![PathBuf::from("/x.png")]))
        );
        assert_eq!(files.take_answer(a), None);
        let (second, request) = files.next_request().unwrap();
        assert_eq!((second, request.kind), (b, PickKind::Folder));
        assert!(files.answered(b, None));
        assert_eq!(files.take_answer(b), Some(Picked::Cancelled));
        assert!(!files.pending());
    }

    #[test]
    fn save_writes_the_bytes_where_chosen() {
        let dir = std::env::temp_dir().join(format!("margin-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("page 1.png");
        let files = MarginFiles::new(egui::Context::default());
        let id = files.save(open(PickKind::Open), b"png".to_vec());
        let (sent, request) = files.next_request().unwrap();
        assert_eq!((sent, request.kind), (id, PickKind::Save));
        files.answered(id, Some(vec![path.to_string_lossy().into_owned()]));
        assert_eq!(
            files.take_answer(id),
            Some(Picked::Paths(vec![path.clone()]))
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"png");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn forgotten_and_refused_picks() {
        let files = MarginFiles::new(egui::Context::default());
        let refused = files.refuse();
        assert_eq!(files.take_answer(refused), Some(Picked::Cancelled));
        assert!(!files.pending(), "a refused pick shows nothing");

        let shown = files.save(open(PickKind::Save), b"x".to_vec());
        let waiting = files.pick(open(PickKind::Open));
        files.next_request().unwrap();
        files.forget(shown);
        files.forget(waiting);
        assert!(!files.answered(shown, Some(vec!["/nowhere/x".into()])));
        assert_eq!(files.take_answer(shown), None);
        assert!(
            files.next_request().is_none(),
            "the forgotten request never shows"
        );
    }
}
