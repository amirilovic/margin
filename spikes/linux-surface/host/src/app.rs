use crate::alloc::Allocator;
use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    App, Bounds, Context, ObjectFit, Render, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, rgb, size, surface,
};
use gpui_renderer_wgpu::{SurfaceHooks, set_surface_hooks, surface_support};
use linux_surface_vk::{
    self as vk, Config, ipc,
    proto::{Mode, ToChild, ToHost},
};
use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

struct Options {
    mode: Option<Mode>,
    size: (u32, u32),
    bench: Option<u64>,
    resize_test: Option<u32>,
    child: Option<String>,
}

fn parse_args() -> Options {
    let args: Vec<String> = std::env::args().collect();
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let size = value("--size")
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1600, 1000));
    Options {
        mode: match value("--mode").as_deref() {
            Some("dmabuf") => Some(Mode::Dmabuf),
            Some("memfd") => Some(Mode::Memfd),
            _ => None,
        },
        size,
        bench: value("--bench").and_then(|v| v.parse().ok()),
        resize_test: value("--resize-test").and_then(|v| v.parse().ok()),
        child: value("--child"),
    }
}

/// One shared frame buffer, with what the host keeps for it.
struct Surface {
    id: u64,
    width: u32,
    height: u32,
    mode: Mode,
    stride: u32,
    tiling: Option<Config>,
    fd: OwnedFd,
    /// The allocator's image, destroyed when the surface is freed.
    image: Option<vk::Image>,
}

struct Retiring {
    surface: Surface,
    released: bool,
    /// Free it after this many presented frames, so that no frame still in flight paints it.
    free_at: u64,
}

struct Inner {
    mode: Mode,
    next_id: u64,
    current: Option<Surface>,
    pending: Option<Surface>,
    retiring: Vec<Retiring>,
    latest_frame: u64,
    frame_ts: HashMap<u64, u64>,
    presented: u64,
    first_present_ns: Option<u64>,
    last_present_ns: u64,
    latencies_ms: Vec<f64>,
    presented_by_mode: HashMap<&'static str, u64>,
    switched_at: Option<u64>,
    finishing: bool,
}

struct Shared {
    sock: OwnedFd,
    allocator: Option<Allocator>,
    inner: Mutex<Inner>,
    notify: mpsc::UnboundedSender<()>,
    child: Mutex<Option<Child>>,
    options: Options,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

impl Shared {
    fn send(&self, message: &ToChild, fds: &[i32]) {
        if let Err(error) = ipc::send_to_child(self.sock.as_raw_fd(), message, fds) {
            eprintln!("host: sending {message:?} failed: {error}");
        }
    }

    /// Allocates a surface in the current mode.
    fn make_surface(&self, inner: &mut Inner, width: u32, height: u32) -> Result<Surface, String> {
        let id = inner.next_id;
        inner.next_id += 1;
        match inner.mode {
            Mode::Dmabuf => {
                let allocator = self.allocator.as_ref().ok_or("no allocator")?;
                let exported = allocator.export(width, height)?;
                Ok(Surface {
                    id,
                    width,
                    height,
                    mode: Mode::Dmabuf,
                    stride: exported.stride,
                    tiling: Some(allocator.config),
                    fd: exported.fd,
                    image: Some(exported.image),
                })
            }
            Mode::Memfd => {
                let stride = width * 4;
                let fd = ipc::memfd("surface", u64::from(stride) * u64::from(height))
                    .map_err(|e| format!("memfd: {e}"))?;
                Ok(Surface {
                    id,
                    width,
                    height,
                    mode: Mode::Memfd,
                    stride,
                    tiling: None,
                    fd,
                    image: None,
                })
            }
        }
    }

    fn announce(&self, surface: &Surface) {
        self.send(
            &ToChild::Surface {
                id: surface.id,
                width: surface.width,
                height: surface.height,
                mode: surface.mode,
                tiling: surface.tiling.map(|t| t.name()).unwrap_or_default(),
                stride: surface.stride,
            },
            &[surface.fd.as_raw_fd()],
        );
    }

    fn retire(&self, inner: &mut Inner, surface: Surface, free_at: u64) {
        self.send(&ToChild::Release { id: surface.id }, &[]);
        inner.retiring.push(Retiring {
            surface,
            released: false,
            free_at,
        });
    }

    fn free(&self, surface: Surface) {
        if let (Some(image), Some(allocator)) = (surface.image, self.allocator.as_ref()) {
            allocator.destroy(image);
        }
        // The descriptor closes when `surface.fd` drops here.
    }

    fn sweep(&self, inner: &mut Inner) {
        let presented = inner.presented;
        let mut index = 0;
        while index < inner.retiring.len() {
            let entry = &inner.retiring[index];
            if entry.released && presented >= entry.free_at {
                let entry = inner.retiring.remove(index);
                self.free(entry.surface);
            } else {
                index += 1;
            }
        }
    }

    /// Makes new surfaces of this size. The child switches on its next frame.
    fn resize(&self, width: u32, height: u32) {
        let mut inner = lock(&self.inner);
        match self.make_surface(&mut inner, width, height) {
            Ok(surface) => {
                self.announce(&surface);
                if let Some(old) = inner.pending.replace(surface) {
                    self.retire(&mut inner, old, 0);
                }
            }
            Err(error) => eprintln!("host: making a {width}x{height} surface failed: {error}"),
        }
    }

    /// The dma-buf did not work. Switch to a memfd for good, without restarting anything.
    fn fall_back(&self, id: u64, reason: &str) {
        let mut inner = lock(&self.inner);
        if inner.mode == Mode::Memfd {
            eprintln!("host: surface {id} failed in memfd mode: {reason}");
            return;
        }
        eprintln!("host: dma-buf surface {id} failed ({reason}); switching to the memfd fallback");
        inner.mode = Mode::Memfd;
        inner.switched_at = Some(inner.presented);
        let (width, height) = match (&inner.pending, &inner.current) {
            (Some(s), _) | (None, Some(s)) => (s.width, s.height),
            _ => self.options.size,
        };
        if inner.pending.as_ref().is_some_and(|s| s.id == id) {
            // The child never took it, so there is nothing to release in the child.
            if let Some(failed) = inner.pending.take() {
                self.free(failed);
            }
        }
        match self.make_surface(&mut inner, width, height) {
            Ok(surface) => {
                self.announce(&surface);
                if let Some(old) = inner.pending.replace(surface) {
                    self.retire(&mut inner, old, 0);
                }
            }
            Err(error) => eprintln!("host: the memfd fallback failed too: {error}"),
        }
    }

    fn on_message(&self, message: ToHost) {
        match message {
            ToHost::Ready {
                adapter,
                backend,
                adapter_uuid,
                uuid_matched,
                dmabuf,
            } => eprintln!(
                "host: child ready on {adapter} ({backend}, uuid {adapter_uuid}, matched: {uuid_matched}), dma-buf: {dmabuf:?}"
            ),
            ToHost::ImportFailed { id, reason } => {
                eprintln!("host: child says it cannot use surface {id}: {reason}");
                self.fall_back(id, &reason);
            }
            ToHost::Frame { id, seq, t_ns } => {
                {
                    let mut inner = lock(&self.inner);
                    if inner.pending.as_ref().is_some_and(|s| s.id == id) {
                        if let Some(new) = inner.pending.take() {
                            let presented = inner.presented;
                            if let Some(old) = inner.current.replace(new) {
                                self.retire(&mut inner, old, presented + 3);
                            }
                        }
                    }
                    inner.frame_ts.insert(seq, t_ns);
                    inner.latest_frame = seq;
                }
                let _ = self.notify.unbounded_send(());
            }
            ToHost::Released { id } => {
                let mut inner = lock(&self.inner);
                for entry in &mut inner.retiring {
                    if entry.surface.id == id {
                        entry.released = true;
                    }
                }
                self.sweep(&mut inner);
            }
            ToHost::Bye => {}
        }
    }

    /// A frame with `frame` was shown. Acks it and counts it.
    fn on_presented(self: &Arc<Self>, _id: u64, frame: u64) {
        let now = ipc::now_ns();
        let mut ack = None;
        let mut finish = false;
        {
            let mut inner = lock(&self.inner);
            if let Some(sent) = inner.frame_ts.remove(&frame) {
                ack = Some(frame);
                inner.presented += 1;
                inner.first_present_ns.get_or_insert(now);
                inner.last_present_ns = now;
                inner
                    .latencies_ms
                    .push(now.saturating_sub(sent) as f64 / 1e6);
                let mode = inner.mode.name();
                *inner.presented_by_mode.entry(mode).or_default() += 1;
                self.sweep(&mut inner);
                if inner.presented == 1 || inner.presented == 30 {
                    println!("READY presented={}", inner.presented);
                }
                if self.options.bench.is_some_and(|n| inner.presented >= n) && !inner.finishing {
                    inner.finishing = true;
                    finish = true;
                }
            }
        }
        if let Some(seq) = ack {
            self.send(&ToChild::Ack { seq }, &[]);
        }
        if finish {
            let this = Arc::clone(self);
            std::thread::spawn(move || this.finish_bench());
        }
    }

    fn finish_bench(&self) {
        {
            let inner = lock(&self.inner);
            let mut sorted = inner.latencies_ms.clone();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let seconds = inner.last_present_ns.saturating_sub(inner.first_present_ns.unwrap_or(0))
                as f64
                / 1e9;
            let frames = inner.presented.saturating_sub(1);
            let fps = if seconds > 0.0 { frames as f64 / seconds } else { 0.0 };
            let (width, height) = inner
                .current
                .as_ref()
                .map_or(self.options.size, |s| (s.width, s.height));
            let mut by_mode: Vec<String> = inner
                .presented_by_mode
                .iter()
                .map(|(m, n)| format!("{m}:{n}"))
                .collect();
            by_mode.sort();
            println!(
                "RESULT bench mode={} size={width}x{height} frames={} fps={fps:.1} p50_ms={:.2} p95_ms={:.2} by_mode={} switched_at={:?}",
                inner.mode.name(),
                inner.presented,
                percentile(&sorted, 0.50),
                percentile(&sorted, 0.95),
                by_mode.join(","),
                inner.switched_at,
            );
        }
        self.shutdown(0);
    }

    fn shutdown(&self, code: i32) -> ! {
        self.send(&ToChild::Quit, &[]);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let mut child = lock(&self.child);
            let gone = child
                .as_mut()
                .is_none_or(|c| matches!(c.try_wait(), Ok(Some(_))));
            if gone {
                break;
            }
            if Instant::now() > deadline {
                if let Some(c) = child.as_mut() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                break;
            }
            drop(child);
            std::thread::sleep(Duration::from_millis(20));
        }
        std::process::exit(code);
    }

    fn wait_until(&self, what: &str, timeout: Duration, test: impl Fn(&Inner) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if test(&lock(&self.inner)) {
                return true;
            }
            if Instant::now() > deadline {
                eprintln!("host: timed out waiting for {what}");
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn child_pid(&self) -> u32 {
        lock(&self.child).as_ref().map_or(0, |c| c.id())
    }

    /// Resizes between 1600x1000 and 800x600 `count` times and compares descriptor counts.
    fn run_resize_test(self: &Arc<Self>, count: u32) {
        let big = self.options.size;
        let small = (800, 600);
        if !self.wait_until("30 presented frames", Duration::from_secs(120), |i| {
            i.presented >= 30 && i.pending.is_none()
        }) {
            self.shutdown(1);
        }
        let pid = self.child_pid();
        let before = (ipc::fd_count(std::process::id()), ipc::fd_count(pid));
        println!("RESULT resize before host_fds={} child_fds={}", before.0, before.1);
        for step in 0..count {
            let (width, height) = if step % 2 == 0 { small } else { big };
            self.resize(width, height);
            let ok = self.wait_until("the new surface", Duration::from_secs(60), |i| {
                i.pending.is_none()
                    && i.retiring.is_empty()
                    && i.current.as_ref().is_some_and(|s| s.width == width)
            });
            if !ok {
                self.shutdown(1);
            }
            let target = lock(&self.inner).presented + 2;
            self.wait_until("two more frames", Duration::from_secs(60), |i| i.presented >= target);
        }
        // Let wgpu and the driver release what they held back.
        let target = lock(&self.inner).presented + 30;
        self.wait_until("settling frames", Duration::from_secs(60), |i| i.presented >= target);
        let after = (ipc::fd_count(std::process::id()), ipc::fd_count(pid));
        let (width, height) = lock(&self.inner)
            .current
            .as_ref()
            .map_or((0, 0), |s| (s.width, s.height));
        println!(
            "RESULT resize after {count} resizes (now {width}x{height}) host_fds={} child_fds={} host_delta={} child_delta={}",
            after.0,
            after.1,
            after.0 as i64 - before.0 as i64,
            after.1 as i64 - before.1 as i64,
        );
        self.shutdown(0);
    }

    /// The surface to paint now, with the mode and frame counter.
    fn paint_info(&self) -> Option<(gpui::SharedSurface, Mode)> {
        let inner = lock(&self.inner);
        let current = inner.current.as_ref()?;
        Some((
            gpui::SharedSurface {
                id: current.id,
                fd: current.fd.as_raw_fd(),
                width: current.width,
                height: current.height,
                mode: match current.mode {
                    Mode::Dmabuf => gpui::SharedSurfaceMode::DmaBuf,
                    Mode::Memfd => gpui::SharedSurfaceMode::Memfd,
                },
                stride: current.stride,
                frame: inner.latest_frame,
            },
            current.mode,
        ))
    }
}

/// Picks the mode from what the renderer's adapter can do, and says why.
fn choose_mode(forced: Option<Mode>) -> (Mode, Option<[u8; 16]>, String) {
    let support = surface_support();
    let uuid = support.as_ref().and_then(|s| s.device_uuid);
    let decision = if std::env::var_os("SURFACE_SIM_NO_DMABUF").is_some() {
        Err("simulated: the adapter lacks VK_EXT_external_memory_dma_buf (SURFACE_SIM_NO_DMABUF)".to_string())
    } else {
        match &support {
            None => Err("the renderer has not reported its adapter".to_string()),
            Some(s) => match &s.dmabuf {
                Ok(_) if uuid.is_some() => Ok(()),
                Ok(_) => Err("no device UUID".to_string()),
                Err(reason) => Err(format!("{} ({:?}): {reason}", s.adapter_name, s.backend)),
            },
        }
    };
    match (forced, decision) {
        (Some(Mode::Memfd), _) => (Mode::Memfd, uuid, "forced by --mode memfd".into()),
        (_, Ok(())) => (Mode::Dmabuf, uuid, "the adapter can export and import dma-bufs".into()),
        (_, Err(reason)) => (Mode::Memfd, uuid, format!("fallback: {reason}")),
    }
}

fn start(options: Options) -> Result<(Arc<Shared>, mpsc::UnboundedReceiver<()>), String> {
    let (mut mode, uuid, mut why) = choose_mode(options.mode);
    let mut allocator = None;
    if mode == Mode::Dmabuf {
        match uuid.ok_or_else(|| "no UUID".to_string()).and_then(Allocator::new) {
            Ok(a) => allocator = Some(a),
            Err(reason) => {
                mode = Mode::Memfd;
                why = format!("fallback: the host allocator failed: {reason}");
            }
        }
    }
    let config = allocator.as_ref().map_or("none".to_string(), |a| a.config.name());
    eprintln!("host: mode {} config {config} ({why})", mode.name());
    println!("RESULT mode={} config={config} reason={why}", mode.name());

    let (host_end, child_end) = ipc::socketpair().map_err(|e| format!("socketpair: {e}"))?;
    let child_path = options.child.clone().unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("surface-child")))
            .map_or_else(|| "surface-child".into(), |p| p.to_string_lossy().into_owned())
    });
    let child = Command::new(&child_path)
        .env("LINUX_SURFACE_FD", child_end.as_raw_fd().to_string())
        .spawn()
        .map_err(|e| format!("starting {child_path}: {e}"))?;
    drop(child_end);

    let (notify, receiver) = mpsc::unbounded();
    let (width, height) = options.size;
    let shared = Arc::new(Shared {
        sock: host_end,
        allocator,
        inner: Mutex::new(Inner {
            mode,
            next_id: 1,
            current: None,
            pending: None,
            retiring: Vec::new(),
            latest_frame: 0,
            frame_ts: HashMap::new(),
            presented: 0,
            first_present_ns: None,
            last_present_ns: 0,
            latencies_ms: Vec::new(),
            presented_by_mode: HashMap::new(),
            switched_at: None,
            finishing: false,
        }),
        notify,
        child: Mutex::new(Some(child)),
        options,
    });

    let hooks_shared = Arc::clone(&shared);
    let failed_shared = Arc::clone(&shared);
    set_surface_hooks(SurfaceHooks {
        presented: Box::new(move |id, frame| hooks_shared.on_presented(id, frame)),
        failed: Box::new(move |id, reason| failed_shared.fall_back(id, &reason)),
    });

    shared.send(
        &ToChild::Hello {
            mode,
            adapter_uuid: uuid.map(|u| vk::uuid_hex(&u)).unwrap_or_default(),
        },
        &[],
    );
    shared.resize(width, height);

    let reader = Arc::clone(&shared);
    std::thread::spawn(move || {
        loop {
            match ipc::recv::<ToHost>(reader.sock.as_raw_fd()) {
                Ok(Some((message, _fds))) => reader.on_message(message),
                Ok(None) => {
                    eprintln!("host: the child closed the socket");
                    if reader.options.bench.is_some() || reader.options.resize_test.is_some() {
                        reader.shutdown(1);
                    }
                    break;
                }
                Err(error) => {
                    eprintln!("host: reading from the child failed: {error}");
                    break;
                }
            }
        }
    });

    if let Some(count) = shared.options.resize_test {
        let runner = Arc::clone(&shared);
        std::thread::spawn(move || runner.run_resize_test(count));
    }
    Ok((shared, receiver))
}

struct HostView {
    shared: Arc<Shared>,
}

impl Render for HostView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let paint = self.shared.paint_info();
        let text = match &paint {
            Some((shared, mode)) => format!(
                "GPUI label | mode {} | surface {} {}x{} | frame {}",
                mode.name(),
                shared.id,
                shared.width,
                shared.height,
                shared.frame
            ),
            None => "GPUI label | waiting for the child".to_string(),
        };
        let content = match paint {
            Some((shared, _)) => surface(shared)
                .object_fit(ObjectFit::Fill)
                .size_full()
                .into_any_element(),
            None => div().into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x101820))
            .child(
                div()
                    .h(px(48.))
                    .w_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(16.))
                    .bg(rgb(0x204060))
                    .text_color(rgb(0xffffff))
                    .text_size(px(18.))
                    .child(text),
            )
            .child(div().flex_1().w_full().child(content))
    }
}

pub fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_target(false)
        .init();
    let options = parse_args();
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        let mut options = Some(options);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let options = options.take().unwrap_or_else(parse_args);
                // The window and its renderer exist now, so the renderer has chosen its adapter.
                let (shared, mut receiver) = match start(options) {
                    Ok(started) => started,
                    Err(error) => {
                        eprintln!("host: {error}");
                        std::process::exit(1);
                    }
                };
                cx.new(|cx| {
                    cx.spawn_in(window, async move |this, cx| {
                        while receiver.next().await.is_some() {
                            let alive = this.update_in(cx, |_, window, cx| {
                                cx.notify();
                                window.refresh();
                            });
                            if alive.is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                    HostView { shared }
                })
            },
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
