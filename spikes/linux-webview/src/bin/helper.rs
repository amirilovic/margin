//! The helper: WebKitGTK draws a page into a GtkOffscreenWindow and copies the damaged rows into
//! a memfd the host maps. It takes input from the host as synthetic GDK events. See the crate
//! docs in `lib.rs` for the wire format.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("linux-webview-helper runs on Linux only");
}

#[cfg(target_os = "linux")]
fn main() {
    if let Err(err) = imp::run() {
        eprintln!("helper failed: {err:#}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::borrow::Cow;
    use std::cell::RefCell;
    use std::io::BufReader;
    use std::os::fd::FromRawFd;
    use std::os::unix::net::UnixStream;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use anyhow::{Context as _, Result, anyhow};
    use gtk::glib::translate::ToGlibPtr;
    use gtk::prelude::*;
    use gtk::{cairo, gdk, glib};
    use linux_webview::{MAX_H, MAX_W, Shm, ToHelper, ToHost, recv, send};
    use webkit2gtk::{HardwareAccelerationPolicy, SettingsExt, WebViewExt};
    use wry::http::Response;
    use wry::{WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

    const INDEX: &str = include_str!("../../pages/index.html");
    const LONG: &str = include_str!("../../pages/long.html");

    type Out = Arc<Mutex<UnixStream>>;

    struct Args {
        sock: i32,
        mem: i32,
        w: u32,
        h: u32,
        page: String,
        hw: String,
    }

    fn parse_args() -> Result<Args> {
        let mut a = Args { sock: -1, mem: -1, w: 1280, h: 768, page: "spike://localhost/index.html".into(), hw: "default".into() };
        let mut it = std::env::args().skip(1);
        while let Some(flag) = it.next() {
            let value = it.next().with_context(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--sock" => a.sock = value.parse()?,
                "--mem" => a.mem = value.parse()?,
                "--size" => {
                    let (w, h) = value.split_once('x').context("--size WxH")?;
                    a.w = w.parse()?;
                    a.h = h.parse()?;
                }
                "--page" => a.page = value,
                "--hw" => a.hw = value,
                other => return Err(anyhow!("unknown flag {other}")),
            }
        }
        if a.sock < 0 || a.mem < 0 {
            return Err(anyhow!("--sock and --mem are required"));
        }
        a.w = a.w.clamp(1, MAX_W);
        a.h = a.h.clamp(1, MAX_H);
        Ok(a)
    }

    fn tell(out: &Out, msg: &ToHost) {
        if let Ok(mut stream) = out.lock() {
            if let Err(err) = send(&mut *stream, msg) {
                eprintln!("helper: cannot reach the host: {err:#}");
                std::process::exit(0);
            }
        }
    }

    fn log(out: &Out, msg: impl Into<String>) {
        tell(out, &ToHost::Log { msg: msg.into() });
    }

    struct State {
        shm: Shm,
        out: Out,
        offscreen: gtk::OffscreenWindow,
        web: webkit2gtk::WebView,
        wry: wry::WebView,
        w: u32,
        h: u32,
        seq: u64,
        /// The changed rectangle since the last frame sent: x0, y0, x1, y1.
        pending: Option<(u32, u32, u32, u32)>,
        awaiting_ack: bool,
        flush_scheduled: bool,
    }

    type Shared = Rc<RefCell<State>>;

    pub fn run() -> Result<()> {
        let args = parse_args()?;
        if args.hw == "never" {
            // SAFETY: nothing else runs yet, so no other thread reads the environment.
            unsafe { std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1") };
        }
        // SAFETY: both descriptors were inherited from the host and are ours alone.
        let stream = unsafe { UnixStream::from_raw_fd(args.sock) };
        let reader_stream = stream.try_clone().context("clone socket")?;
        let out: Out = Arc::new(Mutex::new(stream));
        let shm = Shm::map(args.mem)?;

        gtk::init().map_err(|e| anyhow!("gtk::init: {e}"))?;
        let offscreen = gtk::OffscreenWindow::new();
        offscreen.set_size_request(args.w as i32, args.h as i32);

        let ipc_out = out.clone();
        let wry_view = WebViewBuilder::new()
            .with_custom_protocol("spike".into(), |_id, request| {
                let body = match request.uri().path() {
                    "/long.html" => LONG,
                    _ => INDEX,
                };
                Response::builder()
                    .header("Content-Type", "text/html; charset=utf-8")
                    .body(Cow::Borrowed(body.as_bytes()))
                    .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[][..])))
            })
            .with_ipc_handler(move |request| {
                tell(&ipc_out, &ToHost::Ipc { body: request.body().clone() });
            })
            .build_gtk(&offscreen)
            .map_err(|e| anyhow!("wry build_gtk: {e}"))?;
        let web = wry_view.webview();
        if let Some(settings) = WebViewExt::settings(&web) {
            let policy = match args.hw.as_str() {
                "never" => Some(HardwareAccelerationPolicy::Never),
                "always" => Some(HardwareAccelerationPolicy::Always),
                "ondemand" => Some(HardwareAccelerationPolicy::OnDemand),
                _ => None,
            };
            if let Some(policy) = policy {
                settings.set_hardware_acceleration_policy(policy);
            }
        }
        offscreen.show_all();
        web.grab_focus();

        let state: Shared = Rc::new(RefCell::new(State {
            shm,
            out: out.clone(),
            offscreen: offscreen.clone(),
            web: web.clone(),
            wry: wry_view,
            w: args.w,
            h: args.h,
            seq: 0,
            pending: Some((0, 0, args.w, args.h)),
            awaiting_ack: false,
            flush_scheduled: false,
        }));

        let damage_state = state.clone();
        offscreen.connect_damage_event(move |_, event| {
            let area = event.area();
            let (x0, y0) = (area.x().max(0) as u32, area.y().max(0) as u32);
            let (x1, y1) = ((area.x() + area.width()).max(0) as u32, (area.y() + area.height()).max(0) as u32);
            add_damage(&damage_state, (x0, y0, x1, y1));
            false
        });

        let (webkit_version, hw) = {
            // SAFETY: plain version getters.
            let v = unsafe {
                (
                    webkit2gtk::ffi::webkit_get_major_version(),
                    webkit2gtk::ffi::webkit_get_minor_version(),
                    webkit2gtk::ffi::webkit_get_micro_version(),
                )
            };
            (format!("{}.{}.{}", v.0, v.1, v.2), args.hw.clone())
        };
        tell(
            &out,
            &ToHost::Ready {
                webkit: webkit_version,
                gtk: format!("{}.{}.{}", gtk::major_version(), gtk::minor_version(), gtk::micro_version()),
                hw,
                display: gdk::Display::default().map(|d| d.name().to_string()).unwrap_or_default(),
            },
        );
        state.borrow().wry.load_url(&args.page).map_err(|e| anyhow!("load: {e}"))?;
        // A first full frame even if the page never damages the window.
        schedule_flush(&state);

        // The host's messages come from a thread and reach the main loop through a channel.
        let (tx, rx) = async_channel::unbounded::<ToHelper>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader_stream);
            loop {
                match recv::<ToHelper>(&mut reader) {
                    Ok(Some(msg)) => {
                        if tx.send_blocking(msg).is_err() {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => {
                        let _ = tx.send_blocking(ToHelper::Quit);
                        break;
                    }
                }
            }
        });
        let loop_state = state.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Ok(msg) = rx.recv().await {
                if matches!(msg, ToHelper::Quit) {
                    break;
                }
                handle(&loop_state, msg);
            }
            gtk::main_quit();
        });

        gtk::main();
        Ok(())
    }

    fn add_damage(state: &Shared, rect: (u32, u32, u32, u32)) {
        {
            let mut s = state.borrow_mut();
            s.pending = Some(match s.pending {
                None => rect,
                Some(p) => (p.0.min(rect.0), p.1.min(rect.1), p.2.max(rect.2), p.3.max(rect.3)),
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

    /// Copies the surface rows that changed into the shared memory and tells the host.
    fn flush(state: &Shared) {
        let mut s = state.borrow_mut();
        s.flush_scheduled = false;
        if s.awaiting_ack {
            return;
        }
        if s.pending.is_none() {
            return;
        }
        let Some(surface) = s.offscreen.surface() else {
            log(&s.out, "offscreen window has no surface yet");
            return;
        };
        let started = Instant::now();
        // The surface's own size is the truth: it changes a moment after a resize request.
        if let Ok(image) = cairo::ImageSurface::try_from(surface.clone()) {
            let (sw, sh) = (image.width().max(1) as u32, image.height().max(1) as u32);
            if (sw, sh) != (s.w, s.h) {
                s.w = sw;
                s.h = sh;
                s.pending = Some((0, 0, sw, sh));
            }
        }
        let Some((x0, y0, x1, y1)) = s.pending else { return };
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
            s.shm.write_rect(w, x0, y0, x1 - x0, y1 - y0, &data[origin..], stride);
            if opaque {
                // An RGB24 surface leaves the fourth byte undefined, and the host blends it.
                s.shm.set_opaque(w, x0, y0, x1 - x0, y1 - y0);
            }
        });
        if let Err(err) = copied {
            log(&s.out, format!("cannot read the surface: {err:#}"));
            return;
        }
        s.pending = None;
        s.seq += 1;
        s.awaiting_ack = true;
        let msg = ToHost::Frame {
            seq: s.seq,
            w,
            h,
            x: x0,
            y: y0,
            rw: x1 - x0,
            rh: y1 - y0,
            copy_us: started.elapsed().as_micros() as u64,
        };
        tell(&s.out, &msg);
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
            let image = cairo::ImageSurface::try_from(surface.clone()).map_err(|_| anyhow!("not an image surface"))?;
            let (stride, opaque) = (image.stride() as usize, image.format() != cairo::Format::ARgb32);
            image.with_data(|data| f(data, stride, opaque)).map_err(|e| anyhow!("{e}"))?;
            return Ok(());
        }
        // Another kind of surface (an X11 pixmap): paint it onto an image we own.
        let scratch = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32)?;
        {
            let cr = cairo::Context::new(&scratch)?;
            cr.set_source_surface(surface, 0.0, 0.0)?;
            cr.paint()?;
        }
        let stride = scratch.stride() as usize;
        scratch.with_data(|data| f(data, stride, false)).map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }

    /// The event's memory as one of its concrete C structs.
    fn raw_event<T>(ev: &gdk::Event) -> *mut T {
        let stash: gtk::glib::translate::Stash<'_, *const gdk::ffi::GdkEvent, gdk::Event> = ev.to_glib_none();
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

    fn handle(state: &Shared, msg: ToHelper) {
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
                let _ = state.borrow().wry.load_url(&url);
            }
            ToHelper::Eval { id, js } => {
                let out = state.borrow().out.clone();
                let result = state.borrow().wry.evaluate_script_with_callback(&js, move |value| {
                    tell(&out, &ToHost::EvalResult { id, value });
                });
                if let Err(err) = result {
                    let out = state.borrow().out.clone();
                    tell(&out, &ToHost::EvalResult { id, value: format!("error: {err}") });
                }
            }
            ToHelper::ReadClipboard { id } => {
                let out = state.borrow().out.clone();
                gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).request_text(move |_, text| {
                    tell(&out, &ToHost::Clipboard { id, text: text.map(str::to_owned) });
                });
            }
            ToHelper::Focus { on } => {
                let (window, web) = {
                    let s = state.borrow();
                    (s.offscreen.window(), s.web.clone())
                };
                // On X11 a synthetic focus event reaches XISetFocus for a window the X server does not
                // have, and GDK's X error handler ends the process. Only Wayland takes the event.
                let synthetic = gdk::Display::default().is_some_and(|d| d.type_().name().contains("Wayland"));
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
                let Some(window) = event_window(state) else { return };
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
            ToHelper::MouseButton { x, y, button, down, state: mods } => {
                let Some(window) = event_window(state) else { return };
                let kind = if down { gdk::EventType::ButtonPress } else { gdk::EventType::ButtonRelease };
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
            ToHelper::Wheel { x, y, dx, dy, state: mods } => {
                let Some(window) = event_window(state) else { return };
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
            ToHelper::Key { down, keyval, state: mods } => {
                let Some(window) = state.borrow().offscreen.window() else { return };
                let kind = if down { gdk::EventType::KeyPress } else { gdk::EventType::KeyRelease };
                let mut ev = gdk::Event::new(kind);
                let keycode = gdk::Display::default()
                    .and_then(|d| gdk::Keymap::for_display(&d))
                    .and_then(|m| m.entries_for_keyval(keyval).first().map(|k| k.keycode()))
                    .unwrap_or(0);
                let text = char::from_u32(keyval).filter(|c| !c.is_control() && (' '..='~').contains(c));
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
                    if let Some(c) = text {
                        let mut buf = [0u8; 2];
                        buf[0] = c as u8;
                        (*p).string = glib::ffi::g_strdup(buf.as_ptr().cast());
                        (*p).length = 1;
                    } else {
                        (*p).string = glib::ffi::g_strdup(c"".as_ptr());
                        (*p).length = 0;
                    }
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
}
