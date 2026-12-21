//! Opens a GPUI window that hosts surface-child.

use gpui::{App, Bounds, Focusable, WindowBounds, WindowOptions, prelude::*, px, size};
use std::sync::Arc;
use surface::{host::view::SurfaceView, mach::RendezvousServer};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_target(false)
        .init();
    let server = match RendezvousServer::start() {
        Ok(server) => Arc::new(server),
        Err(error) => {
            log::error!("starting the Mach rendezvous: {error:#}");
            std::process::exit(1);
        }
    };
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(720.), px(560.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| SurfaceView::new(server, window, cx));
                window.focus(&view.read(cx).focus_handle(cx), cx);
                view
            },
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
