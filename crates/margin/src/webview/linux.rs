//! The Linux back end: a stub. Linux has no web view yet (a later task adds one), so creating a
//! view fails with a message the page editor shows while its source mode keeps working.

use anyhow::{Result, anyhow};
use futures::channel::mpsc::UnboundedSender;
use gpui::{Action, AnyElement, App, FocusHandle, IntoElement as _, Window, div};

use super::{Navigation, WebEvent, WebViewConfig};

/// What the editor says when it asks for a view.
pub(super) const UNAVAILABLE: &str = "The rendered view is not available on Linux yet";

/// A URL as the page sees it: the schemes are served as they are.
pub(super) fn address(url: &str) -> String {
    url.to_string()
}

/// The content security policy for the extension's page at `host`: scheme sources as they are.
pub(super) fn csp(policy: &str, _host: &str) -> String {
    policy.to_string()
}

/// Never built: [`Inner::new`] always fails.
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
        Err(anyhow!(UNAVAILABLE))
    }

    pub(super) fn element(&self) -> AnyElement {
        div().into_any_element()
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
        let _ = tx.send(Err(anyhow!(UNAVAILABLE)));
        rx
    }
}
