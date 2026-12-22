//! The guest of the media controls (`media-view` world). The core owns the element that decodes
//! and draws. The guest lays out the controls around it and answers a press with commands.
//!
//! The core sends two kinds of change to the worker: the element's state, and a press. The
//! worker answers once for everything that waits, with the layout for the newest state and every
//! command the presses produced, in order. A command is applied even when a newer state was sent
//! since, because a press is the person's act. Only the layout is dropped as stale.

use std::path::PathBuf;

use wasmtime::Store;
use wasmtime::component::{Component, ResourceAny};

use super::runtime::{Ctx, EDIT_DEADLINE, GuestError, OPEN_DEADLINE, Runtime};
use super::worker::Guest;

mod bindings {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "media-view",
        additional_derives: [Clone, PartialEq],
    });
}

use bindings::MediaView;
pub use bindings::exports::margin::ext::media as wit;

/// What the core tells the guest.
#[derive(Clone, Debug)]
pub enum Input {
    /// The element's state changed, or the bar got another width.
    State(wit::State),
    /// A control was pressed. `value` is the slider position, and 0 for other controls.
    Press { id: u32, value: f64 },
}

/// What the guest answers.
#[derive(Clone, Debug)]
pub struct Reply {
    pub layout: wit::Layout,
    /// What the presses in the batch asked for, in order. The core applies all of them.
    pub commands: Vec<wit::Command>,
}

/// What every instance of the guest is made from.
#[derive(Clone)]
pub struct Env {
    pub id: String,
    pub version: String,
    /// The `.wasm` file.
    pub module: PathBuf,
    /// The state the first instance starts from.
    pub state: wit::State,
}

pub struct MediaGuest {
    bindings: MediaView,
    view: ResourceAny,
    /// The layout the guest drew for the state it heard last.
    layout: wit::Layout,
}

impl MediaGuest {
    fn layout(
        &self,
        store: &mut Store<Ctx>,
        state: &wit::State,
    ) -> Result<wit::Layout, GuestError> {
        self.bindings
            .margin_ext_media()
            .view()
            .call_layout(&mut *store, self.view, state)
            .map_err(|e| GuestError::classify(e, EDIT_DEADLINE))
    }
}

impl Guest for MediaGuest {
    type Change = Input;
    type Answer = Reply;
    type Env = Env;

    fn open(
        runtime: &Runtime,
        env: &Env,
        store: &mut Store<Ctx>,
        _text: &str,
    ) -> Result<(Self, Reply), GuestError> {
        let fail = |e: wasmtime::Error| GuestError::classify(e, OPEN_DEADLINE);
        let component: Component = runtime
            .load(&env.id, &env.version, &env.module)
            .map_err(|e| GuestError::Failed(format!("{e:#}")))?;
        // Compiling a module the first time can take longer than the deadline: the clock for
        // the guest's own work starts now.
        store.set_epoch_deadline(super::runtime::ticks(OPEN_DEADLINE));
        let linker = runtime
            .linker()
            .map_err(|e| GuestError::Failed(format!("{e:#}")))?;
        let bindings = MediaView::instantiate(&mut *store, &component, &linker).map_err(fail)?;
        let view = bindings
            .margin_ext_media()
            .view()
            .call_constructor(&mut *store, &env.state)
            .map_err(fail)?;
        let mut guest = Self {
            bindings,
            view,
            layout: wit::Layout {
                controls: Vec::new(),
                bar_height: 0.,
                max_hz: 4,
            },
        };
        let layout = guest.layout(store, &env.state)?;
        guest.layout = layout.clone();
        Ok((
            guest,
            Reply {
                layout,
                commands: Vec::new(),
            },
        ))
    }

    fn apply(&mut self, store: &mut Store<Ctx>, changes: &[Input]) -> Result<Reply, GuestError> {
        let mut commands = Vec::new();
        for change in changes {
            match change {
                // Each state goes to the guest in order, so a press after it sees it.
                Input::State(state) => {
                    self.layout = self.layout(store, state)?;
                }
                Input::Press { id, value } => {
                    let more = self
                        .bindings
                        .margin_ext_media()
                        .view()
                        .call_press(&mut *store, self.view, *id, *value)
                        .map_err(|e| GuestError::classify(e, EDIT_DEADLINE))?;
                    commands.extend(more);
                }
            }
        }
        Ok(Reply {
            layout: self.layout.clone(),
            commands,
        })
    }
}
