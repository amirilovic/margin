//! The Linux back end: WebKitGTK in a helper process (`margin-webview`, a crate of its own), shown
//! through GPUI.
//!
//! WebKitGTK needs GTK 3, and Margin's window is GPUI on Wayland or X11, with no GTK. So the page
//! lives in the helper, which draws it into a GTK offscreen window and copies the changed rows
//! into a memfd both processes map. Each frame becomes a GPUI image painted by [`Inner::element`],
//! so a popover or a menu GPUI paints afterwards covers the page, as on the Mac. Input goes the
//! other way: GPUI's mouse, wheel and key events become messages that the helper turns into GDK
//! events. The wire and the helper's own security rules are in the `margin-webview-protocol` crate.
//!
//! Margin's `SchemeHandler`s stay in this process: the helper forwards each request for
//! `margin-ext` and `margin-user` over the socket and answers the web view with the reply. The
//! helper exits when the socket closes, and [`Host`] kills it when the view is dropped.
//!
//! Without WebKitGTK 4.1 (2.44 or newer), or when WebKit's sandbox cannot start (no bubblewrap, or
//! unprivileged user namespaces blocked), [`Inner::new`] fails with the command that fixes it on
//! the running system (see `margin_webview_protocol::hint`), and the tab shows it next to the
//! source. The page never runs without the sandbox.
//!
//! Known differences from the Mac and Windows: a `<select>` popup, `alert()`, a file chooser, the
//! context menu and drag and drop into the page do not work (they would be windows of the helper,
//! outside the frames), there is no input method, and the keys of Margin's own shortcuts never
//! reach the page.

use std::cell::{Cell, RefCell};
use std::io::{BufReader, Cursor};
use std::os::fd::AsRawFd as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context as _, Result, anyhow};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    Action, AnyElement, App, AppContext as _, Bounds, FocusHandle, InteractiveElement as _,
    IntoElement as _, Keystroke, MouseButton, ParentElement as _, Pixels, Point, RenderImage,
    ScrollDelta, Styled as _, Window, canvas, div, img, px,
};
use margin_webview_protocol::hint::{Distro, Problem, SandboxReason, classify_probe, message};
use margin_webview_protocol::shm::Shm;
use margin_webview_protocol::{Config, MAX_H, MAX_W, NavTarget, ToHelper, ToHost, recv, send};

use super::{Navigation, SchemeHandler, Target, WebEvent, WebViewConfig};

/// A URL as the page sees it: the schemes are served as they are.
pub(super) fn address(url: &str) -> String {
    url.to_string()
}

/// The content security policy for the extension's page at `host`: scheme sources as they are.
pub(super) fn csp(policy: &str, _host: &str) -> String {
    policy.to_string()
}

/// GDK modifier bits.
const SHIFT: u32 = 1;
const CONTROL: u32 = 4;
const ALT: u32 = 8;
const SUPER: u32 = 1 << 26;
const BUTTON1: u32 = 256;

/// Where the helper is: next to the `margin` binary, or where `MARGIN_WEBVIEW_HELPER` says.
pub fn helper_path() -> PathBuf {
    if let Some(path) = std::env::var_os("MARGIN_WEBVIEW_HELPER") {
        return PathBuf::from(path);
    }
    std::env::current_exe()
        .map(|exe| exe.with_file_name("margin-webview"))
        .unwrap_or_else(|_| PathBuf::from("margin-webview"))
}

/// Whether the helper can load WebKitGTK, asked once with `margin-webview probe`.
fn availability() -> &'static std::result::Result<String, Problem> {
    static PROBE: OnceLock<std::result::Result<String, Problem>> = OnceLock::new();
    PROBE.get_or_init(|| {
        let helper = helper_path();
        match Command::new(&helper)
            .arg("probe")
            .stdin(Stdio::null())
            .output()
        {
            Ok(output) => classify_probe(
                output.status.code(),
                &String::from_utf8_lossy(&output.stdout),
                &String::from_utf8_lossy(&output.stderr),
            ),
            Err(err) => Err(Problem::Helper(format!("{}: {err}", helper.display()))),
        }
    })
}

/// Set when a web process ended before it loaded anything although the probe passed: the
/// sandbox did not start. From then on every page and every export shows the card.
static SANDBOX_FAILED: OnceLock<()> = OnceLock::new();

/// What stops the web view, from the probe or from a web process that did not start.
fn problem() -> Option<Problem> {
    if SANDBOX_FAILED.get().is_some() {
        return Some(Problem::Sandbox(SandboxReason::WebProcessFailed));
    }
    availability().as_ref().err().cloned()
}

/// Why the web view cannot start, in words for the person, or `None` when it can.
pub fn unavailable_reason() -> Option<String> {
    problem().as_ref().map(unavailable)
}

/// What the Rendered view says when the web view cannot start.
fn unavailable(problem: &Problem) -> String {
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    message(problem, &Distro::parse(&os))
}

/// The state both the view and the task that reads the helper share.
struct Host {
    out: Mutex<UnixStream>,
    shm: Shm,
    child: RefCell<Child>,
    /// The latest frame.
    image: RefCell<Option<Arc<RenderImage>>>,
    /// Where the element was laid out, and the scale it was laid out at.
    bounds: Cell<Option<Bounds<Pixels>>>,
    scale: Cell<f32>,
    /// The size and zoom last sent to the helper, so a repeat is not sent.
    sent_size: Cell<(u32, u32)>,
    sent_zoom: Cell<f64>,
    /// Whether the helper's view has the keyboard.
    focused: Cell<bool>,
    /// When the oldest wheel event without a frame after it was sent, for the latency log.
    wheel_sent: Cell<Option<std::time::Instant>>,
    /// Whether the helper ended (it was killed, or it said it cannot go on).
    ended: Cell<bool>,
}

impl Host {
    fn tell(&self, msg: &ToHelper) {
        self.tell_with(msg, &[]);
    }

    fn tell_with(&self, msg: &ToHelper, blob: &[u8]) {
        if let Ok(mut stream) = self.out.lock()
            && let Err(err) = send(&mut *stream, msg, blob)
        {
            log::debug!("cannot reach the web view helper: {err:#}");
        }
    }

    /// Records where the page is and tells the helper when its size or scale changed.
    fn layout(&self, bounds: Bounds<Pixels>, scale: f32) {
        self.bounds.set(Some(bounds));
        self.scale.set(scale);
        let pixels =
            |length: Pixels, max: u32| ((length.as_f32() * scale).round() as u32).clamp(1, max);
        let size = (
            pixels(bounds.size.width, MAX_W),
            pixels(bounds.size.height, MAX_H),
        );
        if self.sent_size.replace(size) != size {
            self.tell(&ToHelper::Resize {
                w: size.0,
                h: size.1,
            });
        }
        // The window's scale is the display's times Margin's zoom, so it is also the page's zoom:
        // a CSS pixel is one logical pixel.
        if (self.sent_zoom.replace(f64::from(scale)) - f64::from(scale)).abs() > 1e-6 {
            self.tell(&ToHelper::Zoom {
                level: f64::from(scale),
            });
        }
    }

    /// A window position as a position in the page, in the helper's pixels.
    fn page_point(&self, position: Point<Pixels>) -> (f64, f64) {
        let origin = self.bounds.get().map(|b| b.origin).unwrap_or_default();
        let scale = self.scale.get();
        (
            f64::from((position.x - origin.x).as_f32() * scale),
            f64::from((position.y - origin.y).as_f32() * scale),
        )
    }

    fn give_focus(&self) {
        if !self.focused.replace(true) {
            self.tell(&ToHelper::Focus { on: true });
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.tell(&ToHelper::Quit);
        let mut child = self.child.borrow_mut();
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub(super) struct Inner {
    host: Rc<Host>,
    focus: FocusHandle,
}

impl Inner {
    pub(super) fn new(
        config: WebViewConfig,
        decide: Box<dyn Fn(&Navigation) -> bool>,
        events: UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self> {
        if let Some(problem) = problem() {
            return Err(anyhow!(unavailable(&problem)));
        }
        let (host_end, child_end) = UnixStream::pair().context("making the helper's socket")?;
        let shm = Shm::create().context("making the frame memory")?;
        let (sock_fd, mem_fd) = (child_end.as_raw_fd(), shm.fd);
        let helper = helper_path();
        let mut command = Command::new(&helper);
        command
            .args(["--sock", &sock_fd.to_string(), "--mem", &mem_fd.to_string()])
            .stdin(Stdio::null());
        // SAFETY: the closure only calls fcntl, which is async-signal-safe. It keeps the two
        // descriptors open across exec (Rust opens them close-on-exec).
        unsafe {
            command.pre_exec(move || {
                libc::fcntl(sock_fd, libc::F_SETFD, 0);
                libc::fcntl(mem_fd, libc::F_SETFD, 0);
                Ok(())
            });
        }
        let child = command
            .spawn()
            .with_context(|| format!("starting {}", helper.display()))?;
        drop(child_end);

        let host = Rc::new(Host {
            out: Mutex::new(host_end.try_clone().context("cloning the socket")?),
            shm,
            child: RefCell::new(child),
            image: RefCell::default(),
            bounds: Cell::new(None),
            scale: Cell::new(1.0),
            sent_size: Cell::new((0, 0)),
            sent_zoom: Cell::new(0.0),
            focused: Cell::new(false),
            wheel_sent: Cell::new(None),
            ended: Cell::new(false),
        });
        // The first message is the configuration.
        let first = Config {
            host: config.host.clone(),
            page_script: config.page_script.clone(),
            inspector_script: config.inspector_script.clone(),
            width: 1280,
            height: 800,
            hw: std::env::var("MARGIN_WEBVIEW_HW").unwrap_or_else(|_| "default".into()),
        };
        if let Ok(mut stream) = host.out.lock() {
            send(&mut *stream, &first, &[]).context("configuring the helper")?;
        }

        // The helper's messages come from a thread and reach the main thread through a channel.
        let (tx, mut rx) = unbounded::<(ToHost, Vec<u8>)>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(host_end);
            loop {
                match recv::<ToHost>(&mut reader) {
                    Ok(Some(message)) => {
                        if tx.unbounded_send(message).is_err() {
                            return;
                        }
                    }
                    Ok(None) | Err(_) => {
                        let _ = tx.unbounded_send((
                            ToHost::Fatal {
                                msg: "the web view helper stopped".into(),
                            },
                            Vec::new(),
                        ));
                        return;
                    }
                }
            }
        });

        let weak = Rc::downgrade(&host);
        let handle = window.window_handle();
        let (ext, user) = (config.ext.clone(), config.user.clone());
        cx.spawn(async move |cx| {
            while let Some((message, blob)) = rx.next().await {
                let Some(host) = weak.upgrade() else { break };
                match message {
                    ToHost::Ready { webkit, gtk } => {
                        log::info!("web view helper ready: WebKitGTK {webkit}, GTK {gtk}");
                    }
                    ToHost::Frame { seq, w, h, .. } => {
                        let bytes = host.shm.bytes(w as usize * h as usize * 4).to_vec();
                        host.tell(&ToHelper::Ack { seq });
                        if let Some(sent) = host.wheel_sent.take() {
                            log::info!(
                                "web view wheel to frame: {:.1} ms",
                                sent.elapsed().as_secs_f64() * 1000.0
                            );
                        }
                        if let Some(buffer) = image::RgbaImage::from_raw(w, h, bytes) {
                            let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                            let old = host.image.borrow_mut().replace(image);
                            cx.update(|cx| {
                                if let Some(old) = old {
                                    cx.drop_image(old, None);
                                }
                            });
                            let _ = cx.update_window(handle, |_, window, _| window.refresh());
                        }
                    }
                    ToHost::Page { body } => {
                        let _ = events.unbounded_send(WebEvent::Page(body));
                    }
                    ToHost::Inspector { body } => {
                        let _ = events.unbounded_send(WebEvent::Inspector(body));
                    }
                    ToHost::Committed => {
                        let _ = events.unbounded_send(WebEvent::Committed);
                    }
                    ToHost::Loaded => {
                        let _ = events.unbounded_send(WebEvent::Loaded);
                    }
                    ToHost::Crashed => {
                        let _ = events.unbounded_send(WebEvent::Crashed);
                    }
                    ToHost::SandboxFailed => {
                        let _ = SANDBOX_FAILED.set(());
                        let reason = unavailable_reason().unwrap_or_default();
                        log::warn!("web view helper: the sandbox did not start: {reason}");
                        let _ = events.unbounded_send(WebEvent::Unavailable(reason));
                    }
                    ToHost::Scheme {
                        id,
                        method,
                        uri,
                        headers,
                    } => {
                        let (status, headers, body) =
                            answer(&ext, &user, &method, &uri, &headers, blob);
                        host.tell_with(
                            &ToHelper::SchemeReply {
                                id,
                                status,
                                headers,
                            },
                            &body,
                        );
                    }
                    ToHost::Navigate {
                        id,
                        url,
                        target,
                        clicked,
                    } => {
                        let navigation = Navigation {
                            url,
                            target: match target {
                                NavTarget::Main => Target::Main,
                                NavTarget::Frame => Target::Frame,
                                NavTarget::NewWindow => Target::NewWindow,
                            },
                            clicked,
                        };
                        let allow = decide(&navigation);
                        host.tell(&ToHelper::NavDecision { id, allow });
                    }
                    ToHost::Fatal { msg } => {
                        log::warn!("web view helper: {msg}");
                        host.ended.set(true);
                        let _ = events.unbounded_send(WebEvent::Crashed);
                    }
                    ToHost::Log { msg } => log::info!("web view helper: {msg}"),
                }
            }
        })
        .detach();
        Ok(Self {
            host,
            focus: cx.focus_handle(),
        })
    }

    /// The element that shows the page: the latest frame as an image, with the input handlers
    /// that send the page its mouse and keys.
    pub(super) fn element(&self) -> AnyElement {
        let host = &self.host;
        let place = {
            let host = host.clone();
            canvas(
                move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
                    host.layout(bounds, window.scale_factor());
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let scale = host.scale.get().max(0.1);
        let picture = host.image.borrow().clone().map(|image| {
            let size = image.size(0);
            img(image)
                .absolute()
                .top_0()
                .left_0()
                .w(px(size.width.0 as f32 / scale))
                .h(px(size.height.0 as f32 / scale))
        });
        let mut page = div()
            .id("margin-linux-web")
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(place)
            .children(picture);

        for (button, number) in [
            (MouseButton::Left, 1u32),
            (MouseButton::Middle, 2),
            (MouseButton::Right, 3),
        ] {
            let down = host.clone();
            let focus = self.focus.clone();
            page = page.on_mouse_down(button, move |event, window, cx| {
                window.focus(&focus, cx);
                down.give_focus();
                let (x, y) = down.page_point(event.position);
                down.tell(&ToHelper::MouseButton {
                    x,
                    y,
                    button: number,
                    down: true,
                    clicks: event.click_count as u32,
                    state: gdk_state(&event.modifiers),
                });
            });
            let up = host.clone();
            page = page.on_mouse_up(button, move |event, _, _| {
                let (x, y) = up.page_point(event.position);
                up.tell(&ToHelper::MouseButton {
                    x,
                    y,
                    button: number,
                    down: false,
                    clicks: 1,
                    state: gdk_state(&event.modifiers) | BUTTON1,
                });
            });
        }
        let moved = host.clone();
        page = page.on_mouse_move(move |event, _, _| {
            let (x, y) = moved.page_point(event.position);
            let held = if event.pressed_button.is_some() {
                BUTTON1
            } else {
                0
            };
            moved.tell(&ToHelper::MouseMove {
                x,
                y,
                state: gdk_state(&event.modifiers) | held,
            });
        });
        let scrolled = host.clone();
        page = page.on_scroll(move |event, _, _| {
            let (x, y) = scrolled.page_point(event.position);
            let (dx, dy) = match event.delta {
                ScrollDelta::Lines(p) => (f64::from(-p.x), f64::from(-p.y)),
                ScrollDelta::Pixels(p) => (
                    f64::from(-p.x.as_f32()) / 40.0,
                    f64::from(-p.y.as_f32()) / 40.0,
                ),
            };
            if scrolled.wheel_sent.get().is_none() {
                scrolled.wheel_sent.set(Some(std::time::Instant::now()));
            }
            scrolled.tell(&ToHelper::Wheel {
                x,
                y,
                dx,
                dy,
                state: gdk_state(&event.modifiers),
            });
        });
        for down in [true, false] {
            let keys = host.clone();
            let send_key = move |keystroke: &Keystroke| {
                if let Some((keyval, text)) = key_of(keystroke) {
                    keys.give_focus();
                    keys.tell(&ToHelper::Key {
                        down,
                        keyval,
                        state: gdk_state(&keystroke.modifiers),
                        text,
                    });
                }
            };
            page = if down {
                page.on_key_down(move |event, _, _| send_key(&event.keystroke))
            } else {
                page.on_key_up(move |event, _, _| send_key(&event.keystroke))
            };
        }
        page.into_any_element()
    }

    /// Whether the helper still runs. A view whose helper ended is replaced on Reload.
    pub(super) fn is_alive(&self) -> bool {
        !self.host.ended.get()
    }

    pub(super) fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }

    /// Margin's shortcuts are key bindings, which GPUI runs before the page's key listener, so
    /// there is nothing to reserve per action.
    pub(super) fn reserve_action<A: Action>(&self) {}

    pub(super) fn load_url(&self, url: &str) {
        self.host.tell(&ToHelper::Load { url: address(url) });
    }

    pub(super) fn eval_page(&self, js: &str) {
        self.host.tell(&ToHelper::EvalPage { js: js.to_string() });
    }

    pub(super) fn eval_inspector(&self, js: &str) {
        self.host
            .tell(&ToHelper::EvalInspector { js: js.to_string() });
    }

    /// The page's zoom follows the window's scale (see [`Host::layout`]), so this does nothing.
    pub(super) fn set_zoom(&self, _zoom: f64) {}

    /// The latest frame, encoded as a PNG, at the view's size in device pixels.
    pub(super) fn snapshot(&self) -> futures::channel::oneshot::Receiver<Result<Vec<u8>>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = tx.send(self.png());
        rx
    }

    fn png(&self) -> Result<Vec<u8>> {
        let image = self
            .host
            .image
            .borrow()
            .clone()
            .context("the page has not drawn yet")?;
        let size = image.size(0);
        let bytes = image.as_bytes(0).context("the frame has no pixels")?;
        let mut rgba = bytes.to_vec();
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let buffer = image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, rgba)
            .context("the frame has the wrong size")?;
        let mut png = Cursor::new(Vec::new());
        buffer
            .write_to(&mut png, image::ImageFormat::Png)
            .context("encoding the snapshot")?;
        Ok(png.into_inner())
    }
}

/// Answers one scheme request with Margin's handler for its scheme: status, headers and body.
fn answer(
    ext: &SchemeHandler,
    user: &SchemeHandler,
    method: &str,
    uri: &str,
    headers: &[(String, String)],
    body: Vec<u8>,
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let handler = match uri.split_once("://").map(|(scheme, _)| scheme) {
        Some(super::EXT_SCHEME) => ext,
        Some(super::USER_SCHEME) => user,
        _ => return (404, Vec::new(), Vec::new()),
    };
    let mut builder = super::http::Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    let Ok(request) = builder.body(body) else {
        return (400, Vec::new(), Vec::new());
    };
    let response = handler(&request);
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_string())))
        .collect();
    (
        response.status().as_u16(),
        headers,
        response.into_body().into_owned(),
    )
}

/// GDK's modifier bits for GPUI's.
fn gdk_state(modifiers: &gpui::Modifiers) -> u32 {
    let mut state = 0;
    if modifiers.shift {
        state |= SHIFT;
    }
    if modifiers.control {
        state |= CONTROL;
    }
    if modifiers.alt {
        state |= ALT;
    }
    if modifiers.platform {
        state |= SUPER;
    }
    state
}

/// The X keysym and the typed text of a keystroke, or `None` for a key the page never needs.
fn key_of(keystroke: &Keystroke) -> Option<(u32, Option<String>)> {
    let named = match keystroke.key.as_str() {
        "enter" => Some(0xff0d),
        "backspace" => Some(0xff08),
        "tab" => Some(0xff09),
        "escape" => Some(0xff1b),
        "delete" => Some(0xffff),
        "insert" => Some(0xff63),
        "home" => Some(0xff50),
        "left" => Some(0xff51),
        "up" => Some(0xff52),
        "right" => Some(0xff53),
        "down" => Some(0xff54),
        "pageup" => Some(0xff55),
        "pagedown" => Some(0xff56),
        "end" => Some(0xff57),
        "space" => Some(0x20),
        other => other
            .strip_prefix('f')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| (1..=12).contains(n))
            .map(|n| 0xffbe + n - 1),
    };
    let typed = keystroke
        .key_char
        .clone()
        .filter(|text| !text.chars().any(char::is_control))
        .filter(|_| !keystroke.modifiers.control && !keystroke.modifiers.alt);
    if let Some(keyval) = named {
        let text = (keyval == 0x20).then(|| " ".to_string());
        return Some((keyval, text));
    }
    let character = typed
        .as_deref()
        .or(Some(keystroke.key.as_str()))
        .and_then(|s| {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            }
        })?;
    // Latin-1 keysyms are the code points; the rest are the code point plus 0x01000000.
    let keyval = if (character as u32) < 0x100 {
        character as u32
    } else {
        character as u32 + 0x0100_0000
    };
    Some((keyval, typed))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn stroke(key: &str, key_char: Option<&str>, modifiers: gpui::Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(str::to_string),
        }
    }

    #[test]
    fn keys_become_keysyms_and_text() {
        let none = gpui::Modifiers::default();
        assert_eq!(
            key_of(&stroke("a", Some("a"), none)),
            Some((0x61, Some("a".into())))
        );
        assert_eq!(
            key_of(&stroke("a", Some("A"), gpui::Modifiers::shift())),
            Some((0x41, Some("A".into())))
        );
        assert_eq!(key_of(&stroke("enter", None, none)), Some((0xff0d, None)));
        assert_eq!(
            key_of(&stroke("space", Some(" "), none)),
            Some((0x20, Some(" ".into())))
        );
        assert_eq!(key_of(&stroke("f5", None, none)), Some((0xffc2, None)));
        assert_eq!(
            key_of(&stroke("ä", Some("ä"), none)),
            Some((0xe4, Some("ä".into())))
        );
        assert_eq!(
            key_of(&stroke("ł", Some("ł"), none)),
            Some((0x0100_0142, Some("ł".into())))
        );
        // A control chord types nothing.
        assert_eq!(
            key_of(&stroke("c", Some("c"), gpui::Modifiers::control())),
            Some((0x63, None))
        );
        assert_eq!(key_of(&stroke("shift", None, none)), None);
    }

    #[test]
    fn modifiers_become_gdk_bits() {
        let mut modifiers = gpui::Modifiers::shift();
        modifiers.control = true;
        assert_eq!(gdk_state(&modifiers), SHIFT | CONTROL);
        assert_eq!(gdk_state(&gpui::Modifiers::default()), 0);
    }

    #[test]
    fn a_scheme_request_without_a_handler_is_not_found() {
        let none: SchemeHandler = Arc::new(|_| panic!("not called"));
        let (status, _, body) =
            answer(&none, &none, "GET", "https://example.com/", &[], Vec::new());
        assert_eq!((status, body.len()), (404, 0));
    }

    #[test]
    fn a_scheme_request_reaches_the_handler_of_its_scheme() {
        let ext: SchemeHandler = Arc::new(|request| {
            assert_eq!(request.uri(), "margin-ext://html/1/index.html");
            assert_eq!(request.headers()["accept"], "*/*");
            super::super::http::Response::builder()
                .status(200)
                .header("content-type", "text/html")
                .body(std::borrow::Cow::Borrowed(&b"<p>hi"[..]))
                .unwrap()
        });
        let user: SchemeHandler = Arc::new(|_| panic!("the user handler is not called"));
        let (status, headers, body) = answer(
            &ext,
            &user,
            "GET",
            "margin-ext://html/1/index.html",
            &[("accept".into(), "*/*".into())],
            Vec::new(),
        );
        assert_eq!(status, 200);
        assert_eq!(body, b"<p>hi");
        assert!(headers.contains(&("content-type".into(), "text/html".into())));
    }
}
