//! The Windows back end: a WebView2 control built by wry. It arrives with the web extensions
//! milestone; until then creating one fails and a web extension's tab shows its error state.

use anyhow::{Result, bail};
use futures::channel::mpsc::UnboundedSender;
use gpui::{Action, AnyElement, App, FocusHandle, Window};

use super::{Navigation, WebEvent, WebViewConfig};

pub(super) struct Inner {
    focus: FocusHandle,
}

impl Inner {
    pub(super) fn new(
        _config: WebViewConfig,
        _decide: Box<dyn Fn(&Navigation) -> bool>,
        _events: UnboundedSender<WebEvent>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<Self> {
        bail!("the web view is not available on Windows yet")
    }

    pub(super) fn element(&self) -> AnyElement {
        gpui::IntoElement::into_any_element(gpui::Empty)
    }

    pub(super) fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }

    pub(super) fn reserve_action<A: Action>(&self) {}

    pub(super) fn load_url(&self, _url: &str) {}

    pub(super) fn eval_page(&self, _js: &str) {}

    pub(super) fn eval_inspector(&self, _js: &str) {}

    pub(super) fn set_zoom(&self, _zoom: f64) {}

    pub(super) fn snapshot(&self) -> futures::channel::oneshot::Receiver<Result<Vec<u8>>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = tx.send(Err(anyhow::anyhow!("no web view yet")));
        rx
    }
}
