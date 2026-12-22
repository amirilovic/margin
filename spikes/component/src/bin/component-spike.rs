//! The measurement run for the component spike.
//!
//!   component-spike <scenario> [options]
//!
//! Scenarios:
//!   markdown   <large.md> <dir>      the Markdown extension in <dir> (`extensions/markdown`), as the app runs it
//!   code-native <large.rs>           gpui-component's editor with the native Rust grammar
//!   code-wasm  <large.rs> <grammar>  the same editor with the grammar loaded from a .wasm file
//!   ts-bench   <large.rs> <grammar>  tree-sitter alone: incremental parse and highlight query
//!   media-video <file> [--builtin]   the core's media element with the guest's controls
//!   media-image <file> [--builtin]
//!   media-video|media-image <file> --shipped   the controls of extensions/media, as the core draws them
//!
//! Options: `--keys N` (default 600), `--out file.json`.
//! Every run prints one JSON object. Run it from a release build.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use component_spike::stats::{Summary, summarize};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{FutureExt as _, StreamExt as _};
use gpui::{
    AnyView, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, Focusable,
    IntoElement, Keystroke, Modifiers, ParentElement as _, PlatformInput, Render, ScrollDelta,
    ScrollEvent, Styled as _, TouchPhase, Window, WindowBounds, WindowOptions, canvas, div, point,
    px, size,
};
use gpui_component::Root;
use gpui_component::input::{Editor, EditorState, TabSize};
use margin::editors::markdown::bind_keys as bind_markdown_keys;
use margin::editors::{TextEditor, TextKind};
use margin::theme;
use serde_json::{Value, json};

/// One painted frame: when its render started and when its last element finished painting.
#[derive(Clone, Copy)]
struct Frame {
    start: Instant,
    end: Instant,
}

/// The view that holds what is measured, with a marker element painted last.
struct Bench {
    child: AnyView,
    started: Rc<Cell<Option<Instant>>>,
    frames: UnboundedSender<Frame>,
}

impl Render for Bench {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let start = Instant::now();
        self.started.set(Some(start));
        let frames = self.frames.clone();
        div().size_full().child(self.child.clone()).child(
            canvas(
                |_, _, _| {},
                move |_, _, _, _| {
                    let _ = frames.unbounded_send(Frame {
                        start,
                        end: Instant::now(),
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }
}

struct Args {
    scenario: String,
    inputs: Vec<PathBuf>,
    keys: usize,
    out: Option<PathBuf>,
    builtin: bool,
    /// Use the media extension that ships in `extensions/media`, through the core's own bar.
    shipped: bool,
    /// Use only the first N lines of the code file.
    lines: Option<usize>,
    /// Pause after each keystroke, and watch for a later frame from the highlighter.
    gap_ms: u64,
}

fn parse_args() -> Result<Args> {
    let mut it = std::env::args().skip(1);
    let scenario = it.next().context("a scenario name")?;
    let mut inputs = Vec::new();
    let mut keys = 600;
    let mut out = None;
    let mut builtin = false;
    let mut shipped = false;
    let mut lines = None;
    let mut gap_ms = 20;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--keys" => keys = it.next().context("--keys N")?.parse()?,
            "--out" => out = Some(PathBuf::from(it.next().context("--out file")?)),
            "--builtin" => builtin = true,
            "--shipped" => shipped = true,
            "--lines" => lines = Some(it.next().context("--lines N")?.parse()?),
            "--gap-ms" => gap_ms = it.next().context("--gap-ms N")?.parse()?,
            _ => inputs.push(PathBuf::from(arg)),
        }
    }
    Ok(Args {
        scenario,
        inputs,
        keys,
        out,
        builtin,
        shipped,
        lines,
        gap_ms,
    })
}

fn main() -> Result<()> {
    let args = parse_args()?;
    if args.scenario == "ts-bench" {
        #[cfg(feature = "wasm")]
        return tsbench::run(&args);
        #[cfg(not(feature = "wasm"))]
        bail!("ts-bench needs the wasm feature");
    }
    let app_args = Rc::new(args);
    gpui_platform::application()
        .with_assets(margin::assets::Assets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            theme::apply_for_window(cx.window_appearance(), cx);
            bind_markdown_keys(cx);
            cx.bind_keys(margin::preview::key_bindings());
            let (tx, rx) = unbounded::<Frame>();
            let started = Rc::new(Cell::new(None));
            let bounds = Bounds::centered(None, size(px(1100.), px(800.)), cx);
            let args = app_args.clone();
            let window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |window, cx| {
                    let (child, setup) = match build(&args, window, cx) {
                        Ok(built) => built,
                        Err(err) => {
                            report(&args, Err(err));
                            cx.quit();
                            return cx
                                .new(|cx| Root::new(AnyView::from(cx.new(|_| Empty)), window, cx));
                        }
                    };
                    let bench = cx.new(|_| Bench {
                        child,
                        started: started.clone(),
                        frames: tx.clone(),
                    });
                    let handle = window.window_handle();
                    let args2 = args.clone();
                    let rx = Rc::new(RefCell::new(Some(rx)));
                    cx.spawn(async move |cx| {
                        let rx = rx.borrow_mut().take();
                        let out = match rx {
                            Some(rx) => drive(&args2, setup, handle, rx, cx).await,
                            None => Err(anyhow::anyhow!("no frame channel")),
                        };
                        // gpui ends the process when the app quits, so report first.
                        report(&args2, out);
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                    cx.new(|cx| Root::new(AnyView::from(bench), window, cx))
                },
            );
            cx.spawn(async move |cx| {
                if let Err(err) = window.await {
                    eprintln!("cannot open the window: {err:#}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.activate(true);
        });
    Ok(())
}

fn report(args: &Args, outcome: Result<Value>) {
    match outcome {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_default();
            println!("{text}");
            if let Some(path) = &args.out {
                let _ = std::fs::write(path, text);
            }
        }
        Err(err) => {
            eprintln!("the run failed: {err:#}");
            std::process::exit(1);
        }
    }
}

struct Empty;
impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// What a scenario needs besides its view, to drive the run.
enum Setup {
    Markdown {
        editor: Entity<TextEditor>,
        caret: usize,
        build_time: Duration,
    },
    Code {
        state: Entity<EditorState>,
        caret: usize,
        build_time: Duration,
        #[cfg(feature = "wasm")]
        wasm_load: Option<Duration>,
    },
    #[cfg(feature = "wasm")]
    Media(media::Setup),
}

fn build(args: &Args, window: &mut Window, cx: &mut App) -> Result<(AnyView, Setup)> {
    let started = Instant::now();
    match args.scenario.as_str() {
        "markdown" => {
            let path = args.inputs.first().context("the Markdown file")?;
            let dir = args.inputs.get(1).context("the extension folder")?;
            let text = std::fs::read_to_string(path)?;
            let extension = Arc::new(
                margin::extensions::manifest::load_extension(std::path::Path::new(dir))?
                    .into_iter()
                    .next()
                    .context("no extension in the folder")?,
            );
            let editor = cx.new(|cx| {
                TextEditor::with_extensions(
                    TextKind::Markdown,
                    text.clone(),
                    None,
                    Some(extension),
                    window,
                    cx,
                )
            });
            // Near the middle of the file, at the end of a line.
            let mid = text.len() / 2;
            let caret = text[mid..].find('\n').map_or(mid, |n| mid + n);
            let setup = Setup::Markdown {
                editor: editor.clone(),
                caret,
                build_time: started.elapsed(),
            };
            Ok((editor.into(), setup))
        }
        "code-native" | "code-wasm" => {
            let path = args.inputs.first().context("the Rust file")?;
            let mut text = std::fs::read_to_string(path)?;
            if let Some(n) = args.lines {
                text = text.lines().take(n).collect::<Vec<_>>().join("\n") + "\n";
            }
            let language = if args.scenario == "code-wasm" {
                "rust-wasm"
            } else {
                "rust"
            };
            #[cfg(feature = "wasm")]
            let wasm_load = if args.scenario == "code-wasm" {
                let grammar = args.inputs.get(1).context("the grammar .wasm")?;
                let begun = Instant::now();
                let bytes = std::fs::read(grammar)?;
                let g = component_spike::wasm_grammar::WasmGrammar::new("rust", bytes);
                g.register(language, component_spike::wasm_grammar::rust_highlights());
                Some(begun.elapsed())
            } else {
                None
            };
            #[cfg(not(feature = "wasm"))]
            if args.scenario == "code-wasm" {
                bail!("code-wasm needs the wasm feature");
            }
            let initial = text.clone();
            let state = cx.new(|cx| {
                EditorState::new(window, cx)
                    .tab_size(TabSize {
                        tab_size: 4,
                        hard_tabs: false,
                    })
                    .default_value(initial)
                    .language(language)
                    .line_number(true)
                    .soft_wrap(false)
                    .indent_guides(true)
            });
            // After the 10,000th line, inside a function body.
            let marker = "        let mut sum = 0.0;\n";
            let from = text
                .match_indices(marker)
                .nth(text.matches(marker).count() / 2)
                .map(|(i, m)| i + m.len())
                .unwrap_or(text.len() / 2);
            let view = {
                let state = state.clone();
                cx.new(move |_| CodeView { state })
            };
            Ok((
                view.into(),
                Setup::Code {
                    state,
                    caret: from,
                    build_time: started.elapsed(),
                    #[cfg(feature = "wasm")]
                    wasm_load,
                },
            ))
        }
        #[cfg(feature = "wasm")]
        "media-video" | "media-image" => media::build(args, window, cx),
        other => bail!("unknown scenario {other}"),
    }
}

struct CodeView {
    state: Entity<EditorState>,
}

impl Render for CodeView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            Editor::new(&self.state)
                .bordered(false)
                .appearance(false)
                .h_full(),
        )
    }
}

fn rss_mb() -> f64 {
    let pid = std::process::id().to_string();
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map_or(0., |kb| kb / 1024.)
}

fn cpu_seconds() -> f64 {
    // SAFETY: getrusage fills the struct it is given.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
        t(usage.ru_utime) + t(usage.ru_stime)
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}

fn keystroke(ch: char) -> Keystroke {
    let key = match ch {
        ' ' => "space".to_string(),
        c => c.to_string(),
    };
    Keystroke {
        modifiers: Modifiers::default(),
        key,
        key_char: Some(ch.to_string()),
    }
}

/// Waits for the first frame whose render started at or after `since`, at most two seconds.
async fn frame_after(
    rx: &mut UnboundedReceiver<Frame>,
    since: Instant,
    cx: &gpui::AsyncApp,
) -> Frame {
    let timeout = cx
        .background_executor()
        .timer(Duration::from_secs(2))
        .fuse();
    futures::pin_mut!(timeout);
    loop {
        futures::select_biased! {
            frame = rx.next() => match frame {
                Some(frame) if frame.start >= since => return frame,
                Some(_) => {}
                None => return Frame { start: since, end: since },
            },
            _ = timeout => return Frame { start: since, end: Instant::now() },
        }
    }
}

#[derive(serde::Serialize, Default)]
struct Typing {
    /// Keystroke dispatched to the editor having handled it, which includes the parse that
    /// brings blocks or highlights up to date when that is done in the handler.
    handler_ms: Summary,
    /// Keystroke to the end of the first frame that shows it.
    key_to_frame_ms: Summary,
    /// The frame's own CPU time, from the start of its render to the end of its paint.
    frame_cpu_ms: Summary,
    /// With a gap after each key: keystrokes that were followed by another frame no input
    /// caused, within the gap. That frame is the highlighter's background parse landing.
    late_frames: usize,
    /// For those keystrokes, the keystroke to the end of that later frame.
    late_frame_ms: Summary,
}

async fn type_script(
    handle: AnyWindowHandle,
    rx: &mut UnboundedReceiver<Frame>,
    cx: &mut gpui::AsyncApp,
    script: &str,
    n: usize,
    gap: Duration,
) -> Result<Typing> {
    let (mut handler, mut wall, mut cpu, mut late) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ch in script.chars().cycle().take(n) {
        let t0 = Instant::now();
        handle.update(cx, |_, window, cx| {
            window.dispatch_keystroke(keystroke(ch), cx);
        })?;
        let handled = t0.elapsed();
        let frame = frame_after(rx, t0, cx).await;
        handler.push(ms(handled));
        wall.push(ms(frame.end - t0));
        cpu.push(ms(frame.end - frame.start));
        // Anything that draws within the gap, with no input behind it, is a later update.
        let timer = cx.background_executor().timer(gap).fuse();
        futures::pin_mut!(timer);
        loop {
            futures::select_biased! {
                f = rx.next() => match f {
                    Some(f) if f.start >= t0 && f.end > frame.end => late.push(ms(f.end - t0)),
                    Some(_) => continue,
                    None => break,
                },
                _ = timer => break,
            }
            // Wait out the rest of the gap.
            let rest = gap.saturating_sub(t0.elapsed());
            cx.background_executor().timer(rest).await;
            break;
        }
    }
    Ok(Typing {
        handler_ms: summarize(&handler),
        key_to_frame_ms: summarize(&wall),
        frame_cpu_ms: summarize(&cpu),
        late_frames: late.len(),
        late_frame_ms: summarize(&late),
    })
}

#[derive(serde::Serialize, Default)]
struct Scrolling {
    /// The CPU time of each frame while scrolling steadily.
    frame_cpu_ms: Summary,
    /// The time between the end of one frame and the end of the next.
    frame_interval_ms: Summary,
}

async fn scroll_run(
    handle: AnyWindowHandle,
    rx: &mut UnboundedReceiver<Frame>,
    cx: &mut gpui::AsyncApp,
    steps: usize,
    dy: f32,
) -> Result<Scrolling> {
    let (mut cpu, mut interval) = (Vec::new(), Vec::new());
    let mut last_end: Option<Instant> = None;
    for _ in 0..steps {
        let t0 = Instant::now();
        handle.update(cx, |_, window, cx| {
            let event = ScrollEvent {
                position: point(px(500.), px(400.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                modifiers: Modifiers::default(),
                touch_phase: TouchPhase::Moved,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::Scroll(event), cx);
        })?;
        let frame = frame_after(rx, t0, cx).await;
        cpu.push(ms(frame.end - frame.start));
        if let Some(prev) = last_end {
            interval.push(ms(frame.end - prev));
        }
        last_end = Some(frame.end);
    }
    Ok(Scrolling {
        frame_cpu_ms: summarize(&cpu),
        frame_interval_ms: summarize(&interval),
    })
}

async fn drive(
    args: &Args,
    setup: Setup,
    handle: AnyWindowHandle,
    mut rx: UnboundedReceiver<Frame>,
    cx: &mut gpui::AsyncApp,
) -> Result<Value> {
    let launched = Instant::now();
    // The first frame: open time, from the build to the end of the first paint.
    let first = frame_after(&mut rx, launched - Duration::from_secs(3600), cx).await;
    let rss_open = rss_mb();
    cx.background_executor()
        .timer(Duration::from_millis(500))
        .await;
    match setup {
        Setup::Markdown {
            editor,
            caret,
            build_time,
        } => {
            let view = cx
                .update(|cx| editor.read(cx).markdown_view().cloned())
                .context("no Markdown view")?;
            // The extension opens the document on a thread of its own. Wait for its answer and
            // for the diagrams to draw, so the memory at open is the memory of an open file.
            for _ in 0..200 {
                if cx.update(|cx| view.read(cx).is_idle()) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let rss_open = rss_mb();
            handle.update(cx, |_, window, cx| {
                view.update(cx, |v, cx| v.select_source(caret, caret, window, cx));
            })?;
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let script = "The quick brown fox jumps over the lazy dog and keeps typing. ";
            let typing = type_script(
                handle,
                &mut rx,
                cx,
                script,
                args.keys,
                Duration::from_millis(args.gap_ms),
            )
            .await?;
            let rss_typed = rss_mb();
            // Scroll from the top.
            handle.update(cx, |_, window, cx| {
                view.update(cx, |v, cx| v.reveal_offset(0, cx));
                let _ = window;
            })?;
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let scrolling = scroll_run(handle, &mut rx, cx, 300, -40.).await?;
            let rss_scrolled = rss_mb();
            let text_after = cx.update(|cx| editor.read(cx).text(cx));
            Ok(json!({
                "scenario": args.scenario,
                "bytes": text_after.len(),
                "build_ms": ms(build_time),
                "first_frame_ms": ms(first.end.saturating_duration_since(first.start)),
                "rss_mb": { "after_open": rss_open, "after_typing": rss_typed, "after_scroll": rss_scrolled },
                "typing": typing,
                "scrolling": scrolling,
            }))
        }
        Setup::Code {
            state,
            caret,
            build_time,
            #[cfg(feature = "wasm")]
            wasm_load,
        } => {
            handle.update(cx, |_, window, cx| {
                state.update(cx, |s, cx| s.set_selected_range(caret..caret, cx));
                let focus = state.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            })?;
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let script_owned = std::env::var("SPIKE_SCRIPT")
                .unwrap_or_else(|_| "let value = compute(1, 2) + other[3]; // note ".into());
            let script = script_owned.as_str();
            let typing = type_script(
                handle,
                &mut rx,
                cx,
                script,
                args.keys,
                Duration::from_millis(args.gap_ms),
            )
            .await?;
            let rss_typed = rss_mb();
            handle.update(cx, |_, _, cx| {
                state.update(cx, |s, cx| s.set_selected_range(0..0, cx));
            })?;
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let scrolling = scroll_run(handle, &mut rx, cx, 300, -60.).await?;
            let rss_scrolled = rss_mb();
            #[allow(unused_mut)]
            let mut extra = json!({});
            #[cfg(feature = "wasm")]
            if let Some(load) = wasm_load {
                extra = json!({
                    "grammar_read_and_register_ms": ms(load),
                    "parsers_made_by_the_factory": component_spike::wasm_grammar::PARSERS_MADE.load(std::sync::atomic::Ordering::Relaxed),
                });
            }
            Ok(json!({
                "scenario": args.scenario,
                "build_ms": ms(build_time),
                "first_frame_ms": ms(first.end.saturating_duration_since(first.start)),
                "rss_mb": { "after_open": rss_open, "after_typing": rss_typed, "after_scroll": rss_scrolled },
                "typing": typing,
                "scrolling": scrolling,
                "wasm": extra,
            }))
        }
        #[cfg(feature = "wasm")]
        Setup::Media(setup) => media::drive(args, setup, handle, rx, cx, first).await,
    }
}

#[cfg(feature = "wasm")]
#[path = "component-spike/media.rs"]
mod media;
#[cfg(feature = "wasm")]
#[path = "component-spike/tsbench.rs"]
mod tsbench;
