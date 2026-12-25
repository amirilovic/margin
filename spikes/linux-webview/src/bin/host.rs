//! The host: a GPUI window with its own title bar. It starts the helper, draws the latest frame
//! from the shared memory with GPUI's image path and forwards input to the helper. With
//! `SPIKE_SCENARIO` set it also drives acceptance scenarios S1 to S6, the S9 limit probes and prints the numbers.
//!
//! Environment:
//! - `SPIKE_SCENARIO`: `all`, or a list such as `s1,s2`. Unset: an interactive window.
//! - `SPIKE_OUT`: folder for screenshots and frame dumps (default `.`).
//! - `SPIKE_SHOT_CMD`: a command that takes a PNG path, for example `grim` or `import -window root`.
//! - `SPIKE_RESIZE_CMD`: a command that resizes the window to 900x600 when `Window::resize` cannot.
//! - `SPIKE_PAGE_SIZE`: `WxH`, a fixed page size instead of the window's content area.
//! - `SPIKE_HW`: `default`, `never`, `always` or `ondemand`, WebKit's hardware acceleration policy.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("linux-webview-host runs on Linux only");
}

#[cfg(target_os = "linux")]
fn main() {
    imp::main();
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io::BufReader;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result};
    use futures::StreamExt as _;
    use gpui::prelude::*;
    use gpui::{
        App, AsyncApp, Bounds, Context, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
        MouseUpEvent, Render, RenderImage, ScrollDelta, ScrollWheelEvent, Window,
        WindowBounds, WindowDecorations, WindowHandle, WindowOptions, div, img, px, rgb, size,
    };
    use linux_webview::{MAX_H, MAX_W, Shm, ToHelper, ToHost, recv, send};

    const TITLE_H: f32 = 32.0;
    /// GDK modifier bits.
    const SHIFT: u32 = 1;
    const CONTROL: u32 = 4;
    const BUTTON1: u32 = 256;

    struct FrameRec {
        at: Instant,
        w: u32,
        h: u32,
    }

    struct Host {
        t0: Instant,
        helper_started: Instant,
        out: Arc<Mutex<UnixStream>>,
        shm: Arc<Shm>,
        _child: Child,
        image: Option<Arc<RenderImage>>,
        /// The size of the page the helper draws.
        page: (u32, u32),
        fixed_page: Option<(u32, u32)>,
        frames: Vec<FrameRec>,
        renders: Vec<(u64, Instant)>,
        last_rendered_seq: u64,
        image_seq: u64,
        ipc: Vec<(Instant, String)>,
        evals: Vec<(u64, String)>,
        clips: Vec<(u64, Option<String>)>,
        versions: Option<String>,
        first_frame: Option<Duration>,
        loaded: Option<Duration>,
        build_us: Vec<u64>,
        copy_us: Vec<u64>,
        pointer: (f64, f64),
        next_id: u64,
        out_dir: PathBuf,
    }

    fn env_size(name: &str) -> Option<(u32, u32)> {
        let value = std::env::var(name).ok()?;
        let (w, h) = value.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    }

    pub fn main() {
        if let Err(err) = start() {
            eprintln!("host failed: {err:#}");
            std::process::exit(1);
        }
    }

    fn start() -> Result<()> {
        let t0 = Instant::now();
        let fixed_page = env_size("SPIKE_PAGE_SIZE");
        let start_size = fixed_page.unwrap_or((1280, 768));
        let hw = std::env::var("SPIKE_HW").unwrap_or_else(|_| "default".into());
        let out_dir = PathBuf::from(std::env::var("SPIKE_OUT").unwrap_or_else(|_| ".".into()));
        std::fs::create_dir_all(&out_dir).ok();

        let shm = Arc::new(Shm::create()?);
        let (host_end, child_end) = UnixStream::pair().context("socketpair")?;
        let helper_exe = std::env::current_exe()?.with_file_name("linux-webview-helper");
        let (sock_fd, mem_fd) = (child_end.as_raw_fd(), shm.fd);
        let mut cmd = Command::new(helper_exe);
        cmd.args([
            "--sock",
            &sock_fd.to_string(),
            "--mem",
            &mem_fd.to_string(),
            "--size",
            &format!("{}x{}", start_size.0, start_size.1),
            "--hw",
            &hw,
        ])
        .stdin(Stdio::null());
        // SAFETY: the closure only calls fcntl, which is async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                libc::fcntl(sock_fd, libc::F_SETFD, 0);
                libc::fcntl(mem_fd, libc::F_SETFD, 0);
                Ok(())
            });
        }
        let helper_started = Instant::now();
        let child = cmd.spawn().context("start linux-webview-helper")?;
        drop(child_end);

        let (tx, mut rx) = futures::channel::mpsc::unbounded::<ToHost>();
        let reader = host_end.try_clone().context("clone socket")?;
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            loop {
                match recv::<ToHost>(&mut reader) {
                    Ok(Some(msg)) => {
                        if tx.unbounded_send(msg).is_err() {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => {
                        let _ = tx.unbounded_send(ToHost::Log { msg: "helper closed the socket".into() });
                        break;
                    }
                }
            }
        });

        let out = Arc::new(Mutex::new(host_end));
        let scenarios = std::env::var("SPIKE_SCENARIO").ok();
        gpui_platform::application().run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let host = Host {
                t0,
                helper_started,
                out: out.clone(),
                shm: shm.clone(),
                _child: child,
                image: None,
                page: start_size,
                fixed_page,
                frames: Vec::new(),
                renders: Vec::new(),
                last_rendered_seq: 0,
                image_seq: 0,
                ipc: Vec::new(),
                evals: Vec::new(),
                clips: Vec::new(),
                versions: None,
                first_frame: None,
                loaded: None,
                build_us: Vec::new(),
                copy_us: Vec::new(),
                pointer: (0.0, 0.0),
                next_id: 1,
                out_dir,
            };
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_decorations: Some(WindowDecorations::Client),
                    ..Default::default()
                },
                move |window, cx| {
                    window.set_window_title("Margin WebKit spike");
                    cx.new(|_| host)
                },
            );
            cx.spawn(async move |cx| {
                let handle = match opened.await {
                    Ok(handle) => handle,
                    Err(err) => {
                        eprintln!("cannot open a window: {err:#}");
                        cx.update(|cx| cx.quit());
                        return;
                    }
                };
                cx.update(|cx| {
                    cx.spawn(async move |cx| {
                        while let Some(msg) = rx.next().await {
                            if handle.update(cx, |host, _, cx| host.on_message(msg, cx)).is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                });
                if let Some(list) = scenarios {
                    if let Err(err) = run_scenarios(handle, cx, &list).await {
                        println!("SCENARIO ERROR {err:#}");
                    }
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
        Ok(())
    }

    impl Host {
        fn tell(&self, msg: &ToHelper) {
            if let Ok(mut stream) = self.out.lock() {
                if let Err(err) = send(&mut *stream, msg) {
                    println!("cannot reach the helper: {err:#}");
                }
            }
        }

        fn since_start(&self) -> f64 {
            self.t0.elapsed().as_secs_f64() * 1000.0
        }

        fn on_message(&mut self, msg: ToHost, cx: &mut Context<Self>) {
            match msg {
                ToHost::Ready { webkit, gtk, hw, display } => {
                    println!(
                        "helper ready after {:.0} ms: WebKitGTK {webkit}, GTK {gtk}, hw policy {hw}, display {display}",
                        self.helper_started.elapsed().as_secs_f64() * 1000.0
                    );
                    self.versions = Some(format!("WebKitGTK {webkit}, GTK {gtk}"));
                }
                ToHost::Frame { seq, w, h, x, y, rw, rh, copy_us } => {
                    let at = Instant::now();
                    let started = Instant::now();
                    let len = w as usize * h as usize * 4;
                    let bytes = self.shm.bytes(len).to_vec();
                    self.tell(&ToHelper::Ack { seq });
                    if let Some(buffer) = image::RgbaImage::from_raw(w, h, bytes) {
                        let frame = image::Frame::new(buffer);
                        let image = Arc::new(RenderImage::new(vec![frame]));
                        if let Some(old) = self.image.replace(image) {
                            cx.drop_image(old, None);
                        }
                        self.image_seq = seq;
                    }
                    self.build_us.push(started.elapsed().as_micros() as u64);
                    self.copy_us.push(copy_us);
                    if self.first_frame.is_none() {
                        self.first_frame = Some(self.t0.elapsed());
                        println!("first frame {w}x{h} at {:.0} ms after the host started (damage {rw}x{rh} at {x},{y})", self.since_start());
                    }
                    self.frames.push(FrameRec { at, w, h });
                    cx.notify();
                }
                ToHost::Ipc { body } => {
                    if self.loaded.is_none() && body.contains("\"loaded\"") {
                        self.loaded = Some(self.t0.elapsed());
                        println!("page loaded at {:.0} ms", self.since_start());
                    }
                    println!("ipc {body}");
                    self.ipc.push((Instant::now(), body));
                }
                ToHost::EvalResult { id, value } => self.evals.push((id, value)),
                ToHost::Clipboard { id, text } => self.clips.push((id, text)),
                ToHost::Log { msg } => println!("helper: {msg}"),
            }
        }

        fn id(&mut self) -> u64 {
            self.next_id += 1;
            self.next_id
        }

        /// The fraction of pixels in the latest frame that differ from its top-left pixel.
        fn non_background(&self) -> f64 {
            let Some(image) = &self.image else { return 0.0 };
            let Some(bytes) = image.as_bytes(0) else { return 0.0 };
            let Some(first) = bytes.get(0..4) else { return 0.0 };
            let total = bytes.len() / 4;
            let differing = bytes.chunks_exact(4).filter(|p| *p != first).count();
            differing as f64 / total.max(1) as f64
        }

        fn dump_png(&self, name: &str) {
            let Some(image) = &self.image else { return };
            let (Some(bytes), size) = (image.as_bytes(0), image.size(0)) else { return };
            let (w, h) = (size.width.0 as u32, size.height.0 as u32);
            let mut rgba = bytes.to_vec();
            for px in rgba.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
            if let Some(buffer) = image::RgbaImage::from_raw(w, h, rgba) {
                let path = self.out_dir.join(format!("frame-{name}.png"));
                if let Err(err) = buffer.save(&path) {
                    println!("cannot save {}: {err}", path.display());
                }
            }
        }

        fn key(&self, down: bool, keyval: u32, state: u32) {
            self.tell(&ToHelper::Key { down, keyval, state });
        }

        fn click(&self, x: f64, y: f64) {
            self.tell(&ToHelper::MouseMove { x, y, state: 0 });
            self.tell(&ToHelper::MouseButton { x, y, button: 1, down: true, state: 0 });
            self.tell(&ToHelper::MouseButton { x, y, button: 1, down: false, state: BUTTON1 });
        }

        fn page_point(&self, p: gpui::Point<gpui::Pixels>) -> (f64, f64) {
            (f64::from(f32::from(p.x)), f64::from(f32::from(p.y)) - f64::from(TITLE_H))
        }
    }

    fn keyval_for(key: &str) -> Option<u32> {
        let mut chars = key.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c as u32),
            _ => match key {
                "enter" => Some(0xff0d),
                "backspace" => Some(0xff08),
                "tab" => Some(0xff09),
                "escape" => Some(0xff1b),
                "left" => Some(0xff51),
                "up" => Some(0xff52),
                "right" => Some(0xff53),
                "down" => Some(0xff54),
                "space" => Some(0x20),
                _ => None,
            },
        }
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let scale = window.scale_factor();
            let view = window.viewport_size();
            let area = (
                (f32::from(view.width) * scale) as u32,
                ((f32::from(view.height) - TITLE_H) * scale).max(1.0) as u32,
            );
            let want = self.fixed_page.unwrap_or((area.0.clamp(1, MAX_W), area.1.clamp(1, MAX_H)));
            if want != self.page {
                self.page = want;
                self.tell(&ToHelper::Resize { w: want.0, h: want.1 });
            }
            if self.image_seq != self.last_rendered_seq {
                self.last_rendered_seq = self.image_seq;
                self.renders.push((self.image_seq, Instant::now()));
            }
            let picture = match &self.image {
                Some(image) => {
                    let (w, h) = (image.size(0).width.0 as f32 / scale, image.size(0).height.0 as f32 / scale);
                    div().w(px(w)).h(px(h)).child(img(image.clone()).w(px(w)).h(px(h))).into_any_element()
                }
                None => div().child("waiting for the first frame").into_any_element(),
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(0xffffff))
                .child(
                    div()
                        .h(px(TITLE_H))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px(px(12.))
                        .bg(rgb(0x2b2d31))
                        .text_color(rgb(0xe8e8e8))
                        .child("Margin WebKit spike, GPUI title bar"),
                )
                .child(
                    div()
                        .id("page")
                        .flex_1()
                        .overflow_hidden()
                        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| {
                            let (x, y) = this.page_point(e.position);
                            this.pointer = (x, y);
                            let state = if e.pressed_button.is_some() { BUTTON1 } else { 0 };
                            this.tell(&ToHelper::MouseMove { x, y, state });
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseDownEvent, window, _| {
                                let (x, y) = this.page_point(e.position);
                                this.tell(&ToHelper::Focus { on: true });
                                this.tell(&ToHelper::MouseButton { x, y, button: 1, down: true, state: 0 });
                                let _ = window;
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseUpEvent, _, _| {
                                let (x, y) = this.page_point(e.position);
                                this.tell(&ToHelper::MouseButton { x, y, button: 1, down: false, state: BUTTON1 });
                            }),
                        )
                        .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, _| {
                            let (x, y) = this.page_point(e.position);
                            let (dx, dy) = match e.delta {
                                ScrollDelta::Lines(p) => (f64::from(-p.x), f64::from(-p.y)),
                                ScrollDelta::Pixels(p) => (f64::from(f32::from(-p.x)) / 40.0, f64::from(f32::from(-p.y)) / 40.0),
                            };
                            this.tell(&ToHelper::Wheel { x, y, dx, dy, state: 0 });
                        }))
                        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, _| {
                            let m = e.keystroke.modifiers;
                            let state = if m.control { CONTROL } else { 0 } | if m.shift { SHIFT } else { 0 };
                            if let Some(keyval) = keyval_for(&e.keystroke.key) {
                                this.key(true, keyval, state);
                                this.key(false, keyval, state);
                            }
                        }))
                        .child(picture),
                )
        }
    }

    // ---- scenarios ----

    type Handle = WindowHandle<Host>;

    async fn sleep(cx: &mut AsyncApp, ms: u64) {
        cx.background_executor().timer(Duration::from_millis(ms)).await;
    }

    async fn wait_for(
        handle: Handle,
        cx: &mut AsyncApp,
        timeout_ms: u64,
        mut done: impl FnMut(&mut Host) -> bool,
    ) -> bool {
        let started = Instant::now();
        loop {
            if handle.update(cx, |host, _, _| done(host)).unwrap_or(true) {
                return true;
            }
            if started.elapsed() > Duration::from_millis(timeout_ms) {
                return false;
            }
            sleep(cx, 10).await;
        }
    }

    async fn shot(handle: Handle, cx: &mut AsyncApp, name: &str) {
        let dir = handle.update(cx, |host, _, _| {
            host.dump_png(name);
            host.out_dir.clone()
        });
        let (Ok(dir), Ok(cmd)) = (dir, std::env::var("SPIKE_SHOT_CMD")) else { return };
        let path = dir.join(format!("screen-{name}.png"));
        let status = cx
            .background_executor()
            .spawn(async move {
                Command::new("sh").arg("-c").arg(format!("{cmd} \"$1\"")).arg("sh").arg(path).status()
            })
            .await;
        println!("screenshot {name}: {status:?}");
    }

    async fn eval(handle: Handle, cx: &mut AsyncApp, js: &str) -> Option<String> {
        let id = handle
            .update(cx, |host, _, _| {
                let id = host.id();
                host.tell(&ToHelper::Eval { id, js: js.to_owned() });
                id
            })
            .ok()?;
        let mut value = None;
        wait_for(handle, cx, 3000, |host| {
            if let Some(pos) = host.evals.iter().position(|(i, _)| *i == id) {
                value = Some(host.evals.remove(pos).1);
                return true;
            }
            false
        })
        .await;
        value
    }

    fn percentile(sorted: &[f64], p: f64) -> f64 {
        if sorted.is_empty() {
            return f64::NAN;
        }
        let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    }

    async fn run_scenarios(handle: Handle, cx: &mut AsyncApp, list: &str) -> Result<()> {
        let want = |name: &str| list == "all" || list.split(',').any(|s| s.trim() == name);
        // S1: the first frame.
        let got = wait_for(handle, cx, 15_000, |h| h.first_frame.is_some() && h.loaded.is_some()).await;
        sleep(cx, 700).await;
        let (first, loaded, nonbg, versions) = handle.update(cx, |h, _, _| {
            (h.first_frame, h.loaded, h.non_background(), h.versions.clone())
        })?;
        println!(
            "S1 first_frame_ms={:?} loaded_ms={:?} page_drawn_fraction={:.3} within_2s={} versions={:?}",
            first.map(|d| d.as_millis()),
            loaded.map(|d| d.as_millis()),
            nonbg,
            first.is_some_and(|d| d.as_millis() <= 2000) && got,
            versions
        );
        if want("s1") {
            shot(handle, cx, "s1").await;
        }
        if want("s2") {
            s2(handle, cx).await?;
        }
        if want("s5") {
            s5(handle, cx).await?;
        }
        if want("s4") {
            s4(handle, cx).await?;
        }
        if want("s3") {
            s3(handle, cx).await?;
        }
        for name in ["s9select", "s9menu", "s9file", "s9alert"] {
            if want(name) {
                limits(handle, cx, name).await?;
            }
        }
        println!("SCENARIOS DONE");
        Ok(())
    }

    /// Popups and dialogs: what shows up where. The frame dump is the page as the host got it, the
    /// screenshot is the whole screen, so a popup that is its own window shows only in the second.
    async fn limits(handle: Handle, cx: &mut AsyncApp, name: &str) -> Result<()> {
        let before = handle.update(cx, |h, _, _| h.frames.len())?;
        match name {
            "s9select" => handle.update(cx, |h, _, _| h.click(380.0, 40.0))?,
            "s9menu" => handle.update(cx, |h, _, _| {
                h.tell(&ToHelper::MouseMove { x: 700.0, y: 300.0, state: 0 });
                h.tell(&ToHelper::MouseButton { x: 700.0, y: 300.0, button: 3, down: true, state: 0 });
                h.tell(&ToHelper::MouseButton { x: 700.0, y: 300.0, button: 3, down: false, state: 1024 });
            })?,
            "s9file" => handle.update(cx, |h, _, _| h.click(60.0, 342.0))?,
            _ => {
                let _ = eval(handle, cx, "setTimeout(function(){alert('alert from the page')},0);1").await;
            }
        }
        sleep(cx, 1200).await;
        let after = handle.update(cx, |h, _, _| h.frames.len())?;
        println!("S9 {name} frames_after_action={}", after - before);
        shot(handle, cx, name).await;
        Ok(())
    }

    async fn s2(handle: Handle, cx: &mut AsyncApp) -> Result<()> {
        handle.update(cx, |h, _, _| {
            h.ipc.clear();
            h.click(100.0, 40.0);
        })?;
        let clicked = wait_for(handle, cx, 3000, |h| h.ipc.iter().any(|(_, b)| b.contains("\"click\""))).await;
        handle.update(cx, |h, _, _| h.click(170.0, 98.0))?;
        sleep(cx, 200).await;
        for c in "hello".chars() {
            handle.update(cx, |h, _, _| {
                h.key(true, c as u32, 0);
                h.key(false, c as u32, 0);
            })?;
            sleep(cx, 30).await;
        }
        let typed = wait_for(handle, cx, 3000, |h| h.ipc.iter().any(|(_, b)| b.contains("\"hello\""))).await;
        sleep(cx, 300).await;
        let value = eval(handle, cx, "document.getElementById('field').value").await;
        println!("S2 click_reported={clicked} typed_reported={typed} field_value={value:?}");
        shot(handle, cx, "s2").await;
        Ok(())
    }

    async fn s5(handle: Handle, cx: &mut AsyncApp) -> Result<()> {
        let selected = eval(
            handle,
            cx,
            "(function(){document.activeElement.blur();var r=document.createRange();r.selectNodeContents(document.getElementById('sel'));var s=window.getSelection();s.removeAllRanges();s.addRange(r);return s.toString();})()",
        )
        .await;
        handle.update(cx, |h, _, _| {
            h.tell(&ToHelper::Focus { on: true });
            h.key(true, 0xffe3, 0);
            h.key(true, 'c' as u32, CONTROL);
            h.key(false, 'c' as u32, CONTROL);
            h.key(false, 0xffe3, CONTROL);
        })?;
        sleep(cx, 400).await;
        let id = handle.update(cx, |h, _, _| {
            let id = h.id();
            h.tell(&ToHelper::ReadClipboard { id });
            id
        })?;
        let mut clip = None;
        wait_for(handle, cx, 2000, |h| {
            if let Some(pos) = h.clips.iter().position(|(i, _)| *i == id) {
                clip = Some(h.clips.remove(pos).1);
                return true;
            }
            false
        })
        .await;
        let bridge = eval(handle, cx, "window.getSelection().toString()").await;
        println!("S5 selection={selected:?} via_ctrl_c_clipboard={clip:?} via_bridge_getSelection={bridge:?}");
        Ok(())
    }

    async fn s4(handle: Handle, cx: &mut AsyncApp) -> Result<()> {
        let before = handle.update(cx, |h, window, _| {
            h.ipc.clear();
            (h.page, window.viewport_size())
        })?;
        let t_resize = Instant::now();
        handle.update(cx, |_, window, _| window.resize(size(px(900.), px(600.))))?;
        let mut how = "Window::resize";
        sleep(cx, 1500).await;
        let mut changed = false;
        let viewport = |handle: Handle, cx: &mut AsyncApp| {
            handle.update(cx, |_, window, _| f32::from(window.viewport_size().width)).unwrap_or(0.0)
        };
        if (viewport(handle, cx) - 900.0).abs() > 1.0 {
            if let Ok(cmd) = std::env::var("SPIKE_RESIZE_CMD") {
                how = "SPIKE_RESIZE_CMD";
                let _ = cx.background_executor().spawn(async move { Command::new("sh").arg("-c").arg(cmd).status() }).await;
            }
        }
        for _ in 0..100 {
            if (viewport(handle, cx) - 900.0).abs() <= 1.0 {
                changed = true;
                break;
            }
            sleep(cx, 20).await;
        }
        let t_viewport = t_resize.elapsed();
        let want_w = 900;
        let got_frame = wait_for(handle, cx, 3000, |h| h.frames.iter().any(|f| f.at >= t_resize && f.w == want_w)).await;
        let frame_ms = handle.update(cx, |h, _, _| {
            h.frames.iter().find(|f| f.at >= t_resize && f.w == want_w).map(|f| (f.at - t_resize).as_secs_f64() * 1000.0)
        })?;
        let inner = eval(handle, cx, "window.innerWidth + 'x' + window.innerHeight").await;
        let after = handle.update(cx, |h, window, _| (h.page, window.viewport_size()))?;
        println!(
            "S4 before_page={:?} before_viewport={:?} after_page={:?} after_viewport={:?} via={how} viewport_changed={changed} viewport_ms={:.0} new_size_frame={got_frame} frame_ms_after_resize={frame_ms:?} page_innerSize={inner:?}",
            before.0,
            before.1,
            after.0,
            after.1,
            t_viewport.as_secs_f64() * 1000.0
        );
        sleep(cx, 300).await;
        shot(handle, cx, "s4").await;
        Ok(())
    }

    async fn s3(handle: Handle, cx: &mut AsyncApp) -> Result<()> {
        handle.update(cx, |h, _, _| {
            h.ipc.clear();
            h.tell(&ToHelper::Load { url: "spike://localhost/long.html".into() });
        })?;
        let ok = wait_for(handle, cx, 10_000, |h| h.ipc.iter().any(|(_, b)| b.contains("\"long\""))).await;
        sleep(cx, 800).await;
        let (page, scale) = handle.update(cx, |h, window, _| (h.page, window.scale_factor()))?;
        let mut sent = Vec::new();
        for _ in 0..60 {
            let t = Instant::now();
            handle.update(cx, |h, _, _| {
                h.tell(&ToHelper::Wheel { x: f64::from(page.0) / 2.0, y: f64::from(page.1) / 2.0, dx: 0.0, dy: 3.0, state: 0 });
            })?;
            sent.push(t);
            sleep(cx, 16).await;
        }
        sleep(cx, 800).await;
        let first = sent[0];
        let last = sent[sent.len() - 1];
        let (arrivals, renders, build, copy) = handle.update(cx, |h, _, _| {
            let arrivals: Vec<Instant> = h.frames.iter().map(|f| f.at).filter(|t| *t >= first).collect();
            let renders: Vec<Instant> = h.renders.iter().map(|r| r.1).filter(|t| *t >= first).collect();
            let n = h.build_us.len();
            (arrivals.clone(), renders, h.build_us[n.saturating_sub(arrivals.len())..].to_vec(), h.copy_us[n.saturating_sub(arrivals.len())..].to_vec())
        })?;
        let latency = |times: &[Instant]| {
            let mut v: Vec<f64> = sent
                .iter()
                .filter_map(|s| times.iter().find(|t| **t > *s).map(|t| (*t - *s).as_secs_f64() * 1000.0))
                .collect();
            v.sort_by(|a, b| a.total_cmp(b));
            v
        };
        let arrive = latency(&arrivals);
        let render = latency(&renders);
        let during: Vec<&Instant> = arrivals.iter().filter(|t| **t <= last + Duration::from_millis(16)).collect();
        let span = (last - first).as_secs_f64() + 0.016;
        let total_span = arrivals.last().map(|t| (*t - first).as_secs_f64()).unwrap_or(0.0);
        let mean = |v: &[u64]| if v.is_empty() { f64::NAN } else { v.iter().sum::<u64>() as f64 / v.len() as f64 / 1000.0 };
        let scroll_y = eval(handle, cx, "window.scrollY").await;
        println!(
            "S3 page={}x{} scale={scale} loaded={ok} wheel_events=60 frames_received={} frames_during_events={} fps_during_events={:.1} fps_whole_run={:.1} event_to_frame_ms_p50={:.1} p95={:.1} event_to_render_ms_p50={:.1} p95={:.1} mean_helper_copy_ms={:.2} mean_host_build_ms={:.2} scrollY={scroll_y:?}",
            page.0,
            page.1,
            arrivals.len(),
            during.len(),
            during.len() as f64 / span,
            arrivals.len() as f64 / total_span.max(0.001),
            percentile(&arrive, 0.5),
            percentile(&arrive, 0.95),
            percentile(&render, 0.5),
            percentile(&render, 0.95),
            mean(&copy),
            mean(&build),
        );
        shot(handle, cx, "s3").await;
        Ok(())
    }
}
