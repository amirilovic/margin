//! The media scenarios: the core's element with the guest's controls, or with its own
//! (`--builtin`), driven the way a person uses it.

use std::io::Read as _;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use component_spike::media::{MediaGuest, MediaHost, state_of};
use component_spike::runtime::Runtime;
use component_spike::stats::summarize;
use futures::channel::mpsc::UnboundedReceiver;
use futures::{FutureExt as _, StreamExt as _};
use gpui::{
    AnyView, AnyWindowHandle, App, AppContext as _, Entity, Modifiers, PlatformInput, ScrollDelta,
    ScrollEvent, TouchPhase, Window, point, px,
};
use margin::editors::{EditorKind, EditorRegistry, MediaKind};
use margin::preview::MediaView as MediaPreview;
use margin::preview::bar::MediaBar;
use serde_json::{Value, json};

use crate::{Args, Frame, cpu_seconds, frame_after, ms, rss_mb};

pub struct Setup {
    host: Option<Entity<MediaHost>>,
    /// The product's controls, when the run is `--shipped`.
    bar: Option<Entity<MediaBar>>,
    preview: Entity<MediaPreview>,
    kind: MediaKind,
    build: Duration,
}

// The control ids the media guest uses.
const PLAY: u32 = 1;
const SEEK: u32 = 4;
const ZOOM_OUT: u32 = 10;
const ZOOM_IN: u32 = 11;
const ZOOM_FIT: u32 = 12;
const ZOOM_ACTUAL: u32 = 13;

pub fn build(args: &Args, window: &mut Window, cx: &mut App) -> Result<(AnyView, super::Setup)> {
    let begun = Instant::now();
    let path = args.inputs.first().context("the media file")?.clone();
    let mut head = vec![0u8; 4096];
    let n = std::fs::File::open(&path)?.read(&mut head)?;
    head.truncate(n);
    // The media extension's manifest says which types are media and what their bytes look like.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/media");
    let editors = margin::extensions::manifest::load_extension(&root)?;
    let registered: Vec<_> = editors
        .iter()
        .cloned()
        .map(|e| (0, std::sync::Arc::new(e)))
        .collect();
    let kind = match EditorRegistry::empty()
        .with_extensions(&registered)
        .resolve_claimed(&path, Some(&head))
        .map(|spec| spec.kind)
    {
        Some(EditorKind::Preview(kind)) => kind,
        _ => anyhow::bail!("not a media file"),
    };
    let preview = cx.new(|cx| MediaPreview::new(path.clone(), kind, cx));
    if args.shipped {
        // The shipped path: the loaded extension, the worker, the core's bar.
        margin::extensions::ExtensionHost::init_with(editors, cx);
        margin::preview::bar::attach(&preview, cx);
        let bar = preview
            .read(cx)
            .bar()
            .cloned()
            .context("the media extension did not load")?;
        let view: AnyView = preview.clone().into();
        return Ok((
            view,
            super::Setup::Media(Setup {
                host: None,
                bar: Some(bar),
                preview,
                kind,
                build: begun.elapsed(),
            }),
        ));
    }
    if args.builtin {
        let view: AnyView = preview.clone().into();
        return Ok((
            view,
            super::Setup::Media(Setup {
                host: None,
                bar: None,
                preview,
                kind,
                build: begun.elapsed(),
            }),
        ));
    }
    let guest_path = args.inputs.get(1).context("the media guest .wasm")?;
    let runtime = Runtime::new()?;
    let component = runtime.load(guest_path)?;
    let size = window.bounds().size;
    let stage = (size.width.as_f32(), size.height.as_f32());
    let state = state_of(preview.read(cx), stage);
    let guest = MediaGuest::open(&runtime, &component, &state, Duration::from_millis(50))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    std::mem::forget(runtime);
    let host = {
        let preview = preview.clone();
        cx.new(|cx| MediaHost::new(preview, guest, stage, cx))
    };
    Ok((
        host.clone().into(),
        super::Setup::Media(Setup {
            host: Some(host),
            bar: None,
            preview,
            kind,
            build: begun.elapsed(),
        }),
    ))
}

fn frame_ptr(preview: &MediaPreview) -> usize {
    preview.frame().map_or(0, |f| {
        objc2_core_foundation::CFRetained::as_ptr(&f).as_ptr() as usize
    })
}

/// Presses control `id` through the guest, or applies the same command straight to the element
/// when the guest is off (`--builtin`).
fn press(
    setup: &Setup,
    handle: AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
    id: u32,
    value: f64,
) -> Result<()> {
    handle.update(cx, |_, _, cx| match (&setup.host, &setup.bar) {
        (Some(host), _) => host.update(cx, |h, cx| h.press(id, value, cx)),
        // The shipped guest has the play, seek and mute controls. Zoom is the core's keys.
        (None, Some(bar)) => match id {
            PLAY => bar.update(cx, |b, cx| b.press(1, 0., cx)),
            SEEK => bar.update(cx, |b, cx| b.press(2, value, cx)),
            ZOOM_IN => setup.preview.update(cx, |p, cx| p.zoom_action("in", cx)),
            ZOOM_OUT => setup.preview.update(cx, |p, cx| p.zoom_action("out", cx)),
            ZOOM_FIT => setup.preview.update(cx, |p, cx| p.zoom_action("fit", cx)),
            ZOOM_ACTUAL => setup.preview.update(cx, |p, cx| p.zoom_action("100", cx)),
            _ => {}
        },
        (None, None) => setup.preview.update(cx, |p, cx| match id {
            PLAY => p.toggle_playback(cx),
            SEEK => p.seek(value, cx),
            ZOOM_IN => p.zoom_action("in", cx),
            ZOOM_OUT => p.zoom_action("out", cx),
            ZOOM_FIT => p.zoom_action("fit", cx),
            ZOOM_ACTUAL => p.zoom_action("100", cx),
            _ => {}
        }),
    })?;
    Ok(())
}

fn layouts(setup: &Setup, cx: &gpui::AsyncApp) -> u32 {
    if let Some(bar) = &setup.bar {
        return cx.update(|cx| bar.read(cx).sent().0);
    }
    setup
        .host
        .as_ref()
        .map(|h| cx.update(|cx| h.read(cx).counters.layouts))
        .unwrap_or(0)
}

pub async fn drive(
    args: &Args,
    setup: Setup,
    handle: AnyWindowHandle,
    mut rx: UnboundedReceiver<Frame>,
    cx: &mut gpui::AsyncApp,
    first: Frame,
) -> Result<Value> {
    let began = Instant::now();
    // Until the element has something to show.
    let shown = loop {
        let ready = cx.update(|cx| {
            let p = setup.preview.read(cx);
            match setup.kind {
                MediaKind::Image => p.pixel_size().is_some(),
                _ => p.has_frame() && p.duration().is_some(),
            }
        });
        if ready {
            break began.elapsed();
        }
        if began.elapsed() > Duration::from_secs(60) {
            anyhow::bail!("the media did not open within a minute");
        }
        cx.background_executor()
            .timer(Duration::from_millis(5))
            .await;
    };
    let open_ms = ms(setup.build + shown);
    cx.background_executor()
        .timer(Duration::from_millis(500))
        .await;
    let mode = if setup.bar.is_some() {
        "shipped guest controls"
    } else if setup.host.is_some() {
        "guest controls"
    } else {
        "built-in controls"
    };
    let mut out = json!({
        "scenario": args.scenario,
        "mode": mode,
        "kind": setup.kind.label(),
        "open_to_shown_ms": open_ms,
        "first_frame_paint_ms": ms(first.end - first.start),
        "rss_mb_open": rss_mb(),
    });
    match setup.kind {
        MediaKind::Image => image_run(&setup, handle, &mut rx, cx, &mut out).await?,
        _ => video_run(&setup, handle, &mut rx, cx, &mut out).await?,
    }
    out["rss_mb_end"] = json!(rss_mb());
    if let Some(host) = &setup.host {
        let counters = cx.update(|cx| host.read(cx).counters.clone());
        out["guest"] = json!({
            "layout_calls": counters.layouts,
            "press_calls": counters.presses,
            "errors": counters.errors,
        });
    }
    Ok(out)
}

async fn video_run(
    setup: &Setup,
    handle: AnyWindowHandle,
    rx: &mut UnboundedReceiver<Frame>,
    cx: &mut gpui::AsyncApp,
    out: &mut Value,
) -> Result<()> {
    let duration = cx
        .update(|cx| setup.preview.read(cx).duration())
        .unwrap_or(0.);
    out["duration_s"] = json!(duration);
    out["size_px"] = json!(cx.update(|cx| setup.preview.read(cx).pixel_size()));
    // Play for ten seconds: CPU of the whole process, frames drawn and guest updates.
    press(setup, handle, cx, PLAY, 0.)?;
    cx.background_executor()
        .timer(Duration::from_millis(1500))
        .await;
    let playing = cx.update(|cx| setup.preview.read(cx).is_playing());
    let (cpu0, wall0, layouts0) = (cpu_seconds(), Instant::now(), layouts(setup, cx));
    let mut frames = 0u32;
    let mut cpu_frames = Vec::new();
    while wall0.elapsed() < Duration::from_secs(10) {
        let sleep = cx
            .background_executor()
            .timer(Duration::from_millis(100))
            .fuse();
        futures::pin_mut!(sleep);
        loop {
            futures::select_biased! {
                f = rx.next() => {
                    if let Some(f) = f { frames += 1; cpu_frames.push(ms(f.end - f.start)); }
                }
                _ = sleep => break,
            }
        }
    }
    let wall = wall0.elapsed().as_secs_f64();
    let cpu = cpu_seconds() - cpu0;
    let layout_calls = layouts(setup, cx) - layouts0;
    let position_after = cx.update(|cx| setup.preview.read(cx).position());
    out["playback_10s"] = json!({
        "was_playing": playing,
        "cpu_percent_of_one_core": cpu / wall * 100.,
        "frames_per_second": f64::from(frames) / wall,
        "frame_cpu_ms": summarize(&cpu_frames),
        "guest_state_updates_per_second": f64::from(layout_calls) / wall,
        "position_after_s": position_after,
    });
    press(setup, handle, cx, PLAY, 0.)?;
    cx.background_executor()
        .timer(Duration::from_millis(500))
        .await;
    // Seeks while paused: the time to a new frame on screen.
    let mut seeks = Vec::new();
    for fraction in [0.0, 0.1, 0.5, 0.9, 0.99, 0.3, 0.7] {
        let target = fraction * duration;
        let before = cx.update(|cx| frame_ptr(setup.preview.read(cx)));
        let t0 = Instant::now();
        press(setup, handle, cx, SEEK, target)?;
        let mut took = None;
        while t0.elapsed() < Duration::from_secs(20) {
            let now = handle.update(cx, |_, window, cx| {
                window.refresh();
                frame_ptr(setup.preview.read(cx))
            })?;
            if now != before && now != 0 {
                took = Some(ms(t0.elapsed()));
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
        }
        let position = cx.update(|cx| setup.preview.read(cx).position());
        seeks.push(json!({ "to_s": target, "position_s": position, "first_frame_ms": took }));
        cx.background_executor()
            .timer(Duration::from_millis(400))
            .await;
    }
    out["seeks"] = json!(seeks);
    Ok(())
}

async fn image_run(
    setup: &Setup,
    handle: AnyWindowHandle,
    rx: &mut UnboundedReceiver<Frame>,
    cx: &mut gpui::AsyncApp,
    out: &mut Value,
) -> Result<()> {
    out["size_px"] = json!(cx.update(|cx| setup.preview.read(cx).pixel_size()));
    let scale = |cx: &gpui::AsyncApp| {
        cx.update(|cx| setup.preview.read(cx).zoom().map(|z| (z.scale(), z.origin)))
    };
    let (mut effect_in_handler, mut to_frame, mut guest_heard) = (0u32, Vec::new(), Vec::new());
    let gestures = 20;
    for i in 0..gestures {
        let before = scale(cx).context("no zoom")?;
        let layouts_before = layouts(setup, cx);
        let t0 = Instant::now();
        // A pinch-like gesture, as ⌘-scroll: in for ten, out for ten.
        let dy = if i < 10 { 30. } else { -30. };
        let (changed, guest_calls_in_handler) = handle.update(cx, |_, window, cx| {
            let event = ScrollEvent {
                position: point(px(500.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                modifiers: Modifiers {
                    platform: true,
                    ..Default::default()
                },
                touch_phase: TouchPhase::Moved,
                ..Default::default()
            };
            window.dispatch_event(PlatformInput::Scroll(event), cx);
            let after = setup.preview.read(cx).zoom().map(|z| z.scale());
            let calls = match (&setup.bar, &setup.host) {
                (Some(bar), _) => bar.read(cx).sent().0,
                (_, Some(h)) => h.read(cx).counters.layouts,
                _ => 0,
            };
            (after != Some(before.0), calls)
        })?;
        if changed && guest_calls_in_handler == layouts_before {
            effect_in_handler += 1;
        }
        let frame = frame_after(rx, t0, cx).await;
        to_frame.push(ms(frame.end - t0));
        if setup.host.is_some() || setup.bar.is_some() {
            let heard = Instant::now();
            while layouts(setup, cx) == layouts_before && heard.elapsed() < Duration::from_secs(2) {
                cx.background_executor()
                    .timer(Duration::from_millis(2))
                    .await;
            }
            guest_heard.push(ms(t0.elapsed()));
        }
        cx.background_executor()
            .timer(Duration::from_millis(60))
            .await;
    }
    // Pan: scroll without a modifier while zoomed in.
    press(setup, handle, cx, ZOOM_ACTUAL, 0.)?;
    cx.background_executor()
        .timer(Duration::from_millis(200))
        .await;
    let origin0 = scale(cx).map(|s| s.1);
    handle.update(cx, |_, window, cx| {
        let event = ScrollEvent {
            position: point(px(500.), px(300.)),
            delta: ScrollDelta::Pixels(point(px(-40.), px(-40.))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::Scroll(event), cx);
    })?;
    let origin1 = scale(cx).map(|s| s.1);
    // The guest's own controls.
    let mut buttons = Vec::new();
    for (name, id) in [
        ("zoom in", ZOOM_IN),
        ("zoom out", ZOOM_OUT),
        ("fit", ZOOM_FIT),
        ("100%", ZOOM_ACTUAL),
    ] {
        let t0 = Instant::now();
        press(setup, handle, cx, id, 0.)?;
        let frame = frame_after(rx, t0, cx).await;
        buttons.push(json!({ "control": name, "press_to_frame_ms": ms(frame.end - t0), "scale": scale(cx).map(|s| s.0) }));
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    }
    out["zoom_gestures"] = json!({
        "count": gestures,
        "applied_before_the_guest_was_asked": effect_in_handler,
        "gesture_to_frame_ms": summarize(&to_frame),
        "gesture_to_guest_state_ms": summarize(&guest_heard),
    });
    out["pan"] = json!({ "origin_before": origin0, "origin_after": origin1 });
    out["guest_controls"] = json!(buttons);
    Ok(())
}
