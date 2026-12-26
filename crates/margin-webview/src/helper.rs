//! The helper proper: one WebKitGTK view in a GTK offscreen window, driven over a socket. See
//! the docs of `margin-webview-protocol` for the wire.
//!
//! Security rules, the same as on the other systems:
//!
//! - The extension's bridge is a message handler named `marginPage`. Frames share the main
//!   frame's JavaScript world, and WebKitGTK does not say which frame posted, so the page script
//!   carries a random token that only the main frame's script can read. A message without the
//!   token is dropped, and so is one when the main frame is not the extension's own page.
//! - The inspector runs in a content world of its own (`margin-inspector`) with its own handler.
//!   Its script starts only in a direct child frame of the main frame that was loaded from the
//!   user's scheme. Commands reach it through the main frame's inspector world, which posts them
//!   to the frame; the frame's listener takes only a message whose source is its parent.
//! - Navigations wait for Margin's decision. New windows, script dialogs, file choosers, context
//!   menus and developer extras are off.
//! - Every web process runs inside WebKit's bubblewrap sandbox. The helper owns the
//!   `WebContext`, turns the sandbox on before any view exists, and never turns it off: no
//!   `set_sandbox_enabled(false)`, no `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS` (`main` removes
//!   it), and no retry without the sandbox. When the sandbox cannot start, `probe` says why and
//!   Margin shows a card instead of the page. The document reaches the page through
//!   `margin-user://`, answered here, so the web process needs no file access and the helper adds
//!   no path to the sandbox.
//!
//!   The sandbox needs `bwrap` at the path WebKit was built with (see `sandbox.rs`) and
//!   unprivileged user namespaces. Ubuntu 24.04 and later restrict those with AppArmor until a
//!   profile for `bwrap` is loaded (see `margin_webview_protocol::hint`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::CString;
use std::io::Read as _;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context as _, Result, anyhow};
use gtk::gio::prelude::InputStreamExtManual as _;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use margin_webview_protocol::hint::{MIN_WEBKIT, sandbox_line};
use margin_webview_protocol::shm::Shm;
use margin_webview_protocol::{Config, MAX_H, MAX_W, NavTarget, ToHelper, ToHost, recv, send};
use webkit2gtk::{
    FileChooserRequestExt, HardwareAccelerationPolicy, InputMethodContextExt, LoadEvent,
    NavigationAction, NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType,
    PolicyDecision, PolicyDecisionExt, PolicyDecisionType, ScriptDialogType, SecurityManagerExt,
    SettingsExt, URIRequestExt, URISchemeRequest, URISchemeRequestExt, URISchemeResponse,
    URISchemeResponseExt, UserContentInjectedFrames, UserContentManager, UserContentManagerExt,
    UserScript, UserScriptInjectionTime, WebContext, WebContextExt, WebViewExt,
};

const EXT_SCHEME: &str = "margin-ext";
const USER_SCHEME: &str = "margin-user";
const INSPECTOR_WORLD: &str = "margin-inspector";

type Out = Arc<Mutex<UnixStream>>;

static OUT: OnceLock<Out> = OnceLock::new();

thread_local! {
    /// Scheme requests waiting for Margin's answer, by id.
    static RESPONDERS: RefCell<HashMap<u64, URISchemeRequest>> = RefCell::default();
    /// Navigations waiting for Margin's decision, by id.
    static DECISIONS: RefCell<HashMap<u64, PolicyDecision>> = RefCell::default();
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
    /// The URL of the load Margin asked for and the view has not asked about yet.
    static EXPECTED: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn next_id() -> u64 {
    NEXT_ID.with(|n| n.replace(n.get() + 1))
}

fn tell_with(msg: &ToHost, blob: &[u8]) {
    let Some(out) = OUT.get() else { return };
    if let Ok(mut stream) = out.lock()
        && let Err(err) = send(&mut *stream, msg, blob)
    {
        eprintln!("margin-webview: cannot reach Margin: {err:#}");
        std::process::exit(0);
    }
}

fn tell(msg: &ToHost) {
    tell_with(msg, &[]);
}

fn log(msg: impl Into<String>) {
    tell(&ToHost::Log { msg: msg.into() });
}

fn webkit_version() -> (u32, u32, u32) {
    // SAFETY: plain version getters.
    unsafe {
        (
            webkit2gtk::ffi::webkit_get_major_version(),
            webkit2gtk::ffi::webkit_get_minor_version(),
            webkit2gtk::ffi::webkit_get_micro_version(),
        )
    }
}

/// `margin-webview probe`: the library loaded, so say which version.
pub fn probe() -> Result<()> {
    let (major, minor, micro) = webkit_version();
    println!("webkit {major}.{minor}.{micro}");
    if (major, minor) < MIN_WEBKIT {
        std::process::exit(3);
    }
    match crate::sandbox::check() {
        Ok(()) => println!("sandbox ok"),
        Err(reason) => {
            println!("{}", sandbox_line(&reason));
            std::process::exit(4);
        }
    }
    Ok(())
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .context("reading /dev/urandom")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

struct State {
    shm: Shm,
    offscreen: gtk::OffscreenWindow,
    web: webkit2gtk::WebView,
    w: u32,
    h: u32,
    seq: u64,
    /// The changed rectangle since the last frame sent: x0, y0, x1, y1.
    pending: Option<(u32, u32, u32, u32)>,
    awaiting_ack: bool,
    flush_scheduled: bool,
}

type Shared = Rc<RefCell<State>>;

fn arg(args: &[String], flag: &str) -> Result<i32> {
    let at = args
        .iter()
        .position(|a| a == flag)
        .with_context(|| format!("{flag} is required"))?;
    args.get(at + 1)
        .with_context(|| format!("{flag} needs a value"))?
        .parse()
        .with_context(|| format!("{flag} is not a number"))
}

pub fn run(args: &[String]) -> Result<()> {
    let sock = arg(args, "--sock")?;
    let mem = arg(args, "--mem")?;
    // SAFETY: both descriptors were inherited from Margin and are ours alone.
    let stream = unsafe { UnixStream::from_raw_fd(sock) };
    // WebKit starts its own processes. They must not inherit the socket.
    // SAFETY: plain fcntl on the descriptor owned just above.
    unsafe { libc::fcntl(sock, libc::F_SETFD, libc::FD_CLOEXEC) };
    let mut reader = stream.try_clone().context("clone socket")?;
    let (config, _): (Config, _) = recv(&mut reader)?.context("Margin sent no configuration")?;
    let _ = OUT.set(Arc::new(Mutex::new(stream)));
    match serve(config, reader, mem) {
        Ok(()) => Ok(()),
        Err(err) => {
            tell(&ToHost::Fatal {
                msg: format!("{err:#}"),
            });
            Err(err)
        }
    }
}

fn serve(config: Config, reader: UnixStream, mem: i32) -> Result<()> {
    if config.hw == "never" {
        // SAFETY: nothing else runs yet, so no other thread reads the environment.
        unsafe { std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1") };
    }
    if crate::IGNORED_DANGEROUS.get().is_some() {
        log(
            "ignored WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS: the page always runs in WebKit's sandbox",
        );
    }
    let shm = Shm::map(mem)?;
    gtk::init().map_err(|e| anyhow!("no display for GTK: {e}"))?;
    let (w, h) = (config.width.clamp(1, MAX_W), config.height.clamp(1, MAX_H));
    let offscreen = gtk::OffscreenWindow::new();
    offscreen.set_size_request(w as i32, h as i32);

    let token = random_token()?;
    let page_script = format!(
        "(function(){{if(window.top!==window)return;\
         var __marginPost=function(m){{window.webkit.messageHandlers.marginPage.postMessage({token:?}+String(m))}};\
         {}\n}})();",
        config.page_script
    );
    // The context is ours, so the sandbox is on before the first web process starts. Nothing
    // is stored: the page gets an ephemeral cookie jar and cache.
    let context = WebContext::new_ephemeral();
    context.set_sandbox_enabled(true);
    if !context.is_sandbox_enabled() {
        return Err(anyhow!("WebKit's sandbox could not be turned on"));
    }
    context.set_use_system_appearance_for_scrollbars(false);
    for scheme in [EXT_SCHEME, USER_SCHEME] {
        context.register_uri_scheme(scheme, on_scheme);
    }
    let manager = UserContentManager::new();
    manager.add_script(&UserScript::new(
        &page_script,
        UserContentInjectedFrames::TopFrame,
        UserScriptInjectionTime::Start,
        &[],
        &[],
    ));
    let web = webkit2gtk::WebView::builder()
        .web_context(&context)
        .user_content_manager(&manager)
        .build();
    if let Some(input) = web.input_method_context() {
        input.set_enable_preedit(false);
    }
    offscreen.add(&web);

    if let Some(settings) = WebViewExt::settings(&web) {
        settings.set_enable_developer_extras(false);
        settings.set_javascript_can_open_windows_automatically(false);
        settings.set_enable_webgl(true);
        settings.set_enable_webaudio(true);
        settings.set_enable_page_cache(true);
        match config.hw.as_str() {
            "never" => settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never),
            "always" => {
                settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always)
            }
            _ => {}
        }
    }
    if let Some(security) = context.security_manager() {
        for scheme in [EXT_SCHEME, USER_SCHEME] {
            security.register_uri_scheme_as_cors_enabled(scheme);
            security.register_uri_scheme_as_secure(scheme);
        }
    }
    install_handlers(&web);
    install_bridge(&web, &config, token)?;

    let version = webkit_version();
    tell(&ToHost::Ready {
        webkit: format!("{}.{}.{}", version.0, version.1, version.2),
        gtk: format!(
            "{}.{}.{}",
            gtk::major_version(),
            gtk::minor_version(),
            gtk::micro_version()
        ),
    });
    offscreen.show_all();
    web.grab_focus();

    let state: Shared = Rc::new(RefCell::new(State {
        shm,
        offscreen: offscreen.clone(),
        web: web.clone(),
        w,
        h,
        seq: 0,
        pending: Some((0, 0, w, h)),
        awaiting_ack: false,
        flush_scheduled: false,
    }));
    let damage_state = state.clone();
    offscreen.connect_damage_event(move |_, event| {
        let area = event.area();
        let (x0, y0) = (area.x().max(0) as u32, area.y().max(0) as u32);
        let (x1, y1) = (
            (area.x() + area.width()).max(0) as u32,
            (area.y() + area.height()).max(0) as u32,
        );
        add_damage(&damage_state, (x0, y0, x1, y1));
        false
    });
    schedule_flush(&state);

    // Margin's messages come from a thread and reach the main loop through a channel.
    let (tx, rx) = async_channel::unbounded::<(ToHelper, Vec<u8>)>();
    std::thread::spawn(move || {
        let mut reader = reader;
        loop {
            match recv::<ToHelper>(&mut reader) {
                Ok(Some(message)) => {
                    if tx.send_blocking(message).is_err() {
                        break;
                    }
                }
                Ok(None) | Err(_) => {
                    let _ = tx.send_blocking((ToHelper::Quit, Vec::new()));
                    break;
                }
            }
        }
    });
    let loop_state = state.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Ok((msg, blob)) = rx.recv().await {
            if matches!(msg, ToHelper::Quit) {
                break;
            }
            handle(&loop_state, msg, blob);
        }
        gtk::main_quit();
    });
    // The context's scheme handlers live with it; keep it for the loop.
    let _keep = context;
    gtk::main();
    Ok(())
}

/// A scheme request: Margin answers it, in the main process.
fn on_scheme(request: &URISchemeRequest) {
    let Some(uri) = request.uri().map(|u| u.to_string()) else {
        request.finish_error(&mut glib::Error::new(
            glib::FileError::Inval,
            "the request has no URI",
        ));
        return;
    };
    let mut headers = Vec::new();
    if let Some(found) = request.http_headers() {
        found.foreach(|name, value| headers.push((name.to_string(), value.to_string())));
    }
    let mut body = Vec::new();
    if let Some(stream) = request.http_body() {
        let mut buffer = vec![0u8; 8192];
        // A short read is not the end of the stream; only 0 is.
        while let Ok(count) = stream.read(&mut buffer[..], None::<&gtk::gio::Cancellable>) {
            if count == 0 {
                break;
            }
            body.extend_from_slice(&buffer[..count]);
        }
    }
    let method = request
        .http_method()
        .map_or_else(|| "GET".to_string(), |m| m.to_string());
    let id = next_id();
    RESPONDERS.with(|r| r.borrow_mut().insert(id, request.clone()));
    tell_with(
        &ToHost::Scheme {
            id,
            method,
            uri,
            headers,
        },
        &body,
    );
}

/// Gives the web view Margin's answer to a scheme request.
fn reply(request: &URISchemeRequest, status: u16, headers: &[(String, String)], body: &[u8]) {
    let bytes = glib::Bytes::from(body);
    let input = gtk::gio::MemoryInputStream::from_bytes(&bytes);
    let response = URISchemeResponse::new(&input, body.len() as i64);
    response.set_status(u32::from(status), None);
    let sent = soup::MessageHeaders::new(soup::MessageHeadersType::Response);
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-type") {
            response.set_content_type(value);
        }
        sent.append(name, value);
    }
    response.set_http_headers(sent);
    request.finish_with_response(&response);
}

/// Loads, crashes, navigations, dialogs and menus.
fn install_handlers(web: &webkit2gtk::WebView) {
    web.connect_load_changed(|_, event| match event {
        LoadEvent::Committed => {
            COMMITTED.with(|c| c.set(true));
            SEEN_LOAD.with(|c| c.set(true));
            tell(&ToHost::Committed);
        }
        LoadEvent::Finished => tell(&ToHost::Loaded),
        _ => {}
    });
    web.connect_web_process_terminated(|_, reason| {
        // The first web process ending before anything loaded means it never started in its
        // sandbox. That is a card, never a retry without the sandbox.
        if SEEN_LOAD.with(Cell::get) {
            tell(&ToHost::Crashed);
        } else {
            log(format!(
                "the web process ended before the page loaded ({reason:?})"
            ));
            tell(&ToHost::SandboxFailed);
        }
    });
    web.connect_decide_policy(|_, decision, kind| match kind {
        PolicyDecisionType::NewWindowAction => {
            decision.ignore();
            true
        }
        PolicyDecisionType::NavigationAction => {
            ask(decision);
            true
        }
        _ => false,
    });
    // The page cannot open a dialog, a file chooser or a menu of its own: they would be
    // windows of the helper, outside the frames (a known difference).
    web.connect_script_dialog(|_, dialog| {
        if dialog.dialog_type() == ScriptDialogType::Confirm {
            dialog.confirm_set_confirmed(false);
        }
        true
    });
    web.connect_run_file_chooser(|_, request| {
        request.cancel();
        true
    });
    web.connect_context_menu(|_, _, _, _| true);
}

/// Hands a navigation to Margin and keeps the decision until the answer comes.
fn ask(decision: &PolicyDecision) {
    let Some(nav) = decision.downcast_ref::<NavigationPolicyDecision>() else {
        decision.ignore();
        return;
    };
    let Some(action) = nav.navigation_action() else {
        decision.ignore();
        return;
    };
    let url = action
        .request()
        .and_then(|r| r.uri())
        .map(|u| u.to_string())
        .unwrap_or_default();
    let id = next_id();
    let target = if is_main_frame(&action, &url) {
        NavTarget::Main
    } else {
        NavTarget::Frame
    };
    DECISIONS.with(|d| d.borrow_mut().insert(id, decision.clone()));
    tell(&ToHost::Navigate {
        id,
        url,
        target,
        clicked: action.navigation_type() == NavigationType::LinkClicked,
    });
}

/// Whether the navigation is the main frame's. Newer WebKitGTK has a call for it, which is looked
/// up at run time. Without it, a navigation is the main frame's when it is the load Margin asked
/// for or when the view shows no document yet; every other navigation counts as a frame's, and
/// Margin lets a frame load only its own schemes' documents, so the worst a script in the main
/// page can do is send the main frame to a user document, where the bridge does not answer.
fn is_main_frame(action: &NavigationAction, url: &str) -> bool {
    type IsMain = unsafe extern "C" fn(*mut webkit2gtk::ffi::WebKitNavigationAction) -> i32; // core-names: allow the C calling convention
    static SYMBOL: OnceLock<Option<IsMain>> = OnceLock::new();
    let function = SYMBOL.get_or_init(|| {
        // SAFETY: looks a symbol up in the already loaded libraries.
        let found = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"webkit_navigation_action_is_for_main_frame".as_ptr(),
            )
        };
        if found.is_null() {
            log("webkit_navigation_action_is_for_main_frame is missing; telling frames apart by the load Margin asked for");
            None
        } else {
            // SAFETY: the symbol has this signature where it exists.
            Some(unsafe { std::mem::transmute::<*mut libc::c_void, IsMain>(found) })
        }
    });
    if let Some(f) = function {
        let stash: gtk::glib::translate::Stash<
            '_,
            *const webkit2gtk::ffi::WebKitNavigationAction,
            NavigationAction,
        > = action.to_glib_none();
        // SAFETY: `action` is a live navigation action, and the call only reads it.
        return unsafe { f(stash.0 as *mut _) != 0 };
    }
    let asked = EXPECTED.with(|e| {
        let mut e = e.borrow_mut();
        if e.as_deref() == Some(url) {
            *e = None;
            true
        } else {
            false
        }
    });
    let main = asked || !has_document();
    log(format!(
        "navigation to {url}: main frame {main}, asked {asked}"
    ));
    main
}

thread_local! {
    /// Whether a web process got as far as loading something.
    static SEEN_LOAD: Cell<bool> = const { Cell::new(false) };
    /// Whether the main frame has committed a document.
    static COMMITTED: Cell<bool> = const { Cell::new(false) };
}

fn has_document() -> bool {
    COMMITTED.with(Cell::get)
}

/// The page's bridge and the inspector's world.
/// Whether `uri` (lower case) is a page of the extension's own host on the extension scheme.
fn from_own_page(uri: &str, host: &str) -> bool {
    let own = format!("{EXT_SCHEME}://{host}");
    uri == own || uri.starts_with(&format!("{own}/")) || uri.starts_with(&format!("{own}?"))
}

fn install_bridge(web: &webkit2gtk::WebView, config: &Config, token: String) -> Result<()> {
    let manager = web
        .user_content_manager()
        .context("the web view has no user content manager")?;

    let host = config.host.to_ascii_lowercase();
    let page_web = web.clone();
    manager.connect_script_message_received(Some("marginPage"), move |_, message| {
        let Some(text) = message.js_value().map(|v| v.to_string()) else {
            return;
        };
        let Some(body) = text.strip_prefix(token.as_str()) else {
            log("a bridge message without the page's token was dropped");
            return;
        };
        let uri = page_web
            .uri()
            .map(|u| u.to_ascii_lowercase())
            .unwrap_or_default();
        if !from_own_page(&uri, &host) {
            log(format!(
                "a bridge message from another host or scheme ({uri}) was dropped"
            ));
            return;
        }
        tell(&ToHost::Page {
            body: body.to_string(),
        });
    });
    manager.register_script_message_handler("marginPage");

    manager.connect_script_message_received(Some("marginInspector"), |_, message| {
        if let Some(text) = message.js_value().map(|v| v.to_string()) {
            tell(&ToHost::Inspector { body: text });
        }
    });
    manager.register_script_message_handler_in_world("marginInspector", INSPECTOR_WORLD);

    let script = format!(
        "(function(){{\
         if(location.protocol!=='{USER_SCHEME}:'||window.top===window||window.parent!==window.top)return;\
         var __marginPost=function(m){{window.webkit.messageHandlers.marginInspector.postMessage(String(m))}};\
         window.addEventListener('message',function(e){{\
           if(e.source!==window.parent)return;var d=e.data;\
           if(d&&typeof d.__marginEval==='string'){{try{{(0,eval)(d.__marginEval)}}catch(x){{}}}}\
         }},true);\
         {}\n}})();",
        config.inspector_script
    );
    manager.add_script(&UserScript::for_world(
        &script,
        UserContentInjectedFrames::AllFrames,
        UserScriptInjectionTime::Start,
        INSPECTOR_WORLD,
        &[],
        &[],
    ));
    Ok(())
}

fn add_damage(state: &Shared, rect: (u32, u32, u32, u32)) {
    {
        let mut s = state.borrow_mut();
        s.pending = Some(match s.pending {
            None => rect,
            Some(p) => (
                p.0.min(rect.0),
                p.1.min(rect.1),
                p.2.max(rect.2),
                p.3.max(rect.3),
            ),
        });
    }
    schedule_flush(state);
}

fn schedule_flush(state: &Shared) {
    {
        let mut s = state.borrow_mut();
        if s.flush_scheduled || s.awaiting_ack {
            return;
        }
        s.flush_scheduled = true;
    }
    let state = state.clone();
    glib::idle_add_local_once(move || flush(&state));
}

/// Copies the surface rows that changed into the shared memory and tells Margin.
fn flush(state: &Shared) {
    let mut s = state.borrow_mut();
    s.flush_scheduled = false;
    if s.awaiting_ack || s.pending.is_none() {
        return;
    }
    let Some(surface) = s.offscreen.surface() else {
        log("the offscreen window has no surface yet");
        return;
    };
    // The surface's own size is the truth: it changes a moment after a resize request.
    if let Ok(image) = cairo::ImageSurface::try_from(surface.clone()) {
        let (sw, sh) = (image.width().max(1) as u32, image.height().max(1) as u32);
        if (sw, sh) != (s.w, s.h) {
            s.w = sw;
            s.h = sh;
            s.pending = Some((0, 0, sw, sh));
        }
    }
    let Some((x0, y0, x1, y1)) = s.pending else {
        return;
    };
    let (w, h) = (s.w, s.h);
    let (x0, y0, x1, y1) = (x0.min(w), y0.min(h), x1.min(w), y1.min(h));
    if x1 <= x0 || y1 <= y0 {
        s.pending = None;
        return;
    }
    let copied = with_pixels(&surface, w, h, |data, stride, opaque| {
        let origin = y0 as usize * stride + x0 as usize * 4;
        if origin >= data.len() {
            return;
        }
        s.shm.write_rect(
            w,
            (x0, y0, x1 - x0, y1 - y0),
            &data[origin..],
            stride,
            opaque,
        );
    });
    if let Err(err) = copied {
        log(format!("cannot read the surface: {err:#}"));
        return;
    }
    s.pending = None;
    s.seq += 1;
    s.awaiting_ack = true;
    tell(&ToHost::Frame {
        seq: s.seq,
        w,
        h,
        x: x0,
        y: y0,
        rw: x1 - x0,
        rh: y1 - y0,
    });
}

/// Calls `f` with the surface's pixels, the row stride and whether the alpha byte is unused.
fn with_pixels(
    surface: &cairo::Surface,
    w: u32,
    h: u32,
    f: impl FnOnce(&[u8], usize, bool),
) -> Result<()> {
    surface.flush();
    if surface.type_() == cairo::SurfaceType::Image {
        let image = cairo::ImageSurface::try_from(surface.clone())
            .map_err(|_| anyhow!("not an image surface"))?;
        let (stride, opaque) = (
            image.stride() as usize,
            image.format() != cairo::Format::ARgb32,
        );
        image
            .with_data(|data| f(data, stride, opaque))
            .map_err(|e| anyhow!("{e}"))?;
        return Ok(());
    }
    // Another kind of surface (an X11 pixmap): paint it onto an image of ours.
    let scratch = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32)?;
    {
        let cr = cairo::Context::new(&scratch)?;
        cr.set_source_surface(surface, 0.0, 0.0)?;
        cr.paint()?;
    }
    let stride = scratch.stride() as usize;
    scratch
        .with_data(|data| f(data, stride, false))
        .map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

/// The event's memory as one of its concrete C structs.
fn raw_event<T>(ev: &gdk::Event) -> *mut T {
    let stash: gtk::glib::translate::Stash<'_, *const gdk::ffi::GdkEvent, gdk::Event> =
        ev.to_glib_none();
    stash.0 as *mut T
}

fn now_ms() -> u32 {
    (glib::monotonic_time() / 1000) as u32
}

fn pointer() -> Option<gdk::Device> {
    gdk::Display::default()?.default_seat()?.pointer()
}

fn keyboard() -> Option<gdk::Device> {
    gdk::Display::default()?.default_seat()?.keyboard()
}

fn handle(state: &Shared, msg: ToHelper, blob: Vec<u8>) {
    match msg {
        ToHelper::Quit => {}
        ToHelper::Ack { seq } => {
            let more = {
                let mut s = state.borrow_mut();
                if seq == s.seq {
                    s.awaiting_ack = false;
                }
                s.pending.is_some()
            };
            if more {
                schedule_flush(state);
            }
        }
        ToHelper::Resize { w, h } => {
            let (w, h) = (w.clamp(1, MAX_W), h.clamp(1, MAX_H));
            let offscreen = {
                let mut s = state.borrow_mut();
                s.w = w;
                s.h = h;
                s.pending = Some((0, 0, w, h));
                s.offscreen.clone()
            };
            offscreen.set_size_request(w as i32, h as i32);
            offscreen.resize(w as i32, h as i32);
            schedule_flush(state);
        }
        ToHelper::Load { url } => {
            EXPECTED.with(|e| *e.borrow_mut() = Some(url.clone()));
            state.borrow().web.load_uri(&url);
        }
        ToHelper::EvalPage { js } => {
            state.borrow().web.evaluate_javascript(
                &js,
                None,
                None,
                None::<&gtk::gio::Cancellable>,
                |_| {},
            );
        }
        ToHelper::EvalInspector { js } => {
            // The main frame's inspector world posts the script to its frames; the one that was
            // loaded from the user's scheme takes it (see the module docs).
            let relay = format!(
                "(function(js){{for(var i=0;i<window.frames.length;i++){{\
                 try{{window.frames[i].postMessage({{__marginEval:js}},'*')}}catch(e){{}}}}}})({})",
                serde_json::Value::String(js)
            );
            state.borrow().web.evaluate_javascript(
                &relay,
                Some(INSPECTOR_WORLD),
                None,
                None::<&gtk::gio::Cancellable>,
                |_| {},
            );
        }
        ToHelper::Zoom { level } => state.borrow().web.set_zoom_level(level),
        ToHelper::SchemeReply {
            id,
            status,
            headers,
        } => {
            let Some(request) = RESPONDERS.with(|r| r.borrow_mut().remove(&id)) else {
                return;
            };
            reply(&request, status, &headers, &blob);
        }
        ToHelper::NavDecision { id, allow } => {
            if let Some(decision) = DECISIONS.with(|d| d.borrow_mut().remove(&id)) {
                if allow {
                    decision.use_();
                } else {
                    decision.ignore();
                }
            }
        }
        ToHelper::Focus { on } => {
            let (window, web) = {
                let s = state.borrow();
                (s.offscreen.window(), s.web.clone())
            };
            // On X11 a synthetic focus event reaches XISetFocus for a window the X server does
            // not have, and GDK's error handler ends the process. Only Wayland takes the event.
            let synthetic =
                gdk::Display::default().is_some_and(|d| d.type_().name().contains("Wayland"));
            if let Some(window) = window.filter(|_| synthetic) {
                let mut ev = gdk::Event::new(gdk::EventType::FocusChange);
                // SAFETY: the event was allocated as a GdkEventFocus.
                unsafe {
                    let p = raw_event::<gdk::ffi::GdkEventFocus>(&ev);
                    (*p).window = window.to_glib_full();
                    (*p).send_event = 1;
                    (*p).in_ = i16::from(on);
                }
                set_devices(&mut ev, keyboard());
                gtk::main_do_event(&mut ev);
            }
            if on {
                web.grab_focus();
            }
        }
        ToHelper::MouseMove { x, y, state: mods } => {
            let Some(window) = event_window(state) else {
                return;
            };
            let mut ev = gdk::Event::new(gdk::EventType::MotionNotify);
            // SAFETY: the event was allocated as a GdkEventMotion.
            unsafe {
                let p = raw_event::<gdk::ffi::GdkEventMotion>(&ev);
                (*p).window = window.to_glib_full();
                (*p).send_event = 1;
                (*p).time = now_ms();
                (*p).x = x;
                (*p).y = y;
                (*p).x_root = x;
                (*p).y_root = y;
                (*p).state = mods;
                (*p).is_hint = 0;
                (*p).axes = std::ptr::null_mut();
            }
            set_devices(&mut ev, pointer());
            gtk::main_do_event(&mut ev);
        }
        ToHelper::MouseButton {
            x,
            y,
            button,
            down,
            clicks,
            state: mods,
        } => {
            let Some(window) = event_window(state) else {
                return;
            };
            // WebKitGTK takes the click count from the event type, which GDK sets on a second and
            // third press, so a synthetic press has to carry it.
            let kind = if down {
                match clicks {
                    2 => gdk::EventType::DoubleButtonPress,
                    3 => gdk::EventType::TripleButtonPress,
                    _ => gdk::EventType::ButtonPress,
                }
            } else {
                gdk::EventType::ButtonRelease
            };
            let mut ev = gdk::Event::new(kind);
            // SAFETY: the event was allocated as a GdkEventButton.
            unsafe {
                let p = raw_event::<gdk::ffi::GdkEventButton>(&ev);
                (*p).window = window.to_glib_full();
                (*p).send_event = 1;
                (*p).time = now_ms();
                (*p).x = x;
                (*p).y = y;
                (*p).x_root = x;
                (*p).y_root = y;
                (*p).state = mods;
                (*p).button = button;
                (*p).axes = std::ptr::null_mut();
            }
            set_devices(&mut ev, pointer());
            gtk::main_do_event(&mut ev);
        }
        ToHelper::Wheel {
            x,
            y,
            dx,
            dy,
            state: mods,
        } => {
            let Some(window) = event_window(state) else {
                return;
            };
            let mut ev = gdk::Event::new(gdk::EventType::Scroll);
            // SAFETY: the event was allocated as a GdkEventScroll.
            unsafe {
                let p = raw_event::<gdk::ffi::GdkEventScroll>(&ev);
                (*p).window = window.to_glib_full();
                (*p).send_event = 1;
                (*p).time = now_ms();
                (*p).x = x;
                (*p).y = y;
                (*p).x_root = x;
                (*p).y_root = y;
                (*p).state = mods;
                (*p).direction = gdk::ffi::GDK_SCROLL_SMOOTH;
                (*p).delta_x = dx;
                (*p).delta_y = dy;
                (*p).is_stop = 0;
            }
            set_devices(&mut ev, pointer());
            gtk::main_do_event(&mut ev);
        }
        ToHelper::Key {
            down,
            keyval,
            state: mods,
            text,
        } => {
            let Some(window) = state.borrow().offscreen.window() else {
                return;
            };
            let kind = if down {
                gdk::EventType::KeyPress
            } else {
                gdk::EventType::KeyRelease
            };
            let mut ev = gdk::Event::new(kind);
            let keycode = gdk::Display::default()
                .and_then(|d| gdk::Keymap::for_display(&d))
                .and_then(|m| m.entries_for_keyval(keyval).first().map(|k| k.keycode()))
                .unwrap_or(0);
            let text = CString::new(text.unwrap_or_default()).unwrap_or_default();
            // SAFETY: the event was allocated as a GdkEventKey; `string` is freed with g_free.
            unsafe {
                let p = raw_event::<gdk::ffi::GdkEventKey>(&ev);
                (*p).window = window.to_glib_full();
                (*p).send_event = 1;
                (*p).time = now_ms();
                (*p).state = mods;
                (*p).keyval = keyval;
                (*p).hardware_keycode = keycode as u16;
                (*p).group = 0;
                (*p).is_modifier = 0;
                (*p).string = glib::ffi::g_strdup(text.as_ptr());
                (*p).length = text.as_bytes().len() as i32;
            }
            set_devices(&mut ev, keyboard());
            gtk::main_do_event(&mut ev);
        }
    }
}

fn event_window(state: &Shared) -> Option<gdk::Window> {
    let s = state.borrow();
    s.web.window().or_else(|| s.offscreen.window())
}

fn set_devices(ev: &mut gdk::Event, device: Option<gdk::Device>) {
    if let Some(device) = device {
        ev.set_device(Some(&device));
        ev.set_source_device(Some(&device));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bridge_answers_only_the_extensions_own_pages() {
        assert!(from_own_page("margin-ext://x/1.0.0/index.html", "x"));
        assert!(from_own_page("margin-ext://x", "x"));
        assert!(!from_own_page("margin-ext://other/index.html", "x"));
        assert!(!from_own_page("margin-ext://xx/index.html", "x"));
        assert!(!from_own_page("margin-user://x/page.html", "x"));
        assert!(!from_own_page("https://x/", "x"));
        assert!(!from_own_page("about:blank", "x"));
        assert!(!from_own_page("", "x"));
    }
}
