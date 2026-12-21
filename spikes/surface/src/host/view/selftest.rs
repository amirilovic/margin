//! `surface-host --selftest <dir>`: drives the host's real handlers with synthetic GPUI events
//! and IME calls, checks what the child did, and writes PNGs of the shown surface plus
//! `selftest.json` into `<dir>`. It exists because this machine gives the test no Accessibility
//! or Screen Recording permission, so real clicks and screenshots are a manual step.

use super::{CursorShape, Status, SurfaceView};
use gpui::{
    AsyncWindowContext, EntityInputHandler as _, KeyDownEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Point, ScrollDelta, ScrollEvent,
    TouchPhase, WeakEntity, point, px, size,
};
use serde::Serialize;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// Widget positions in view points, read off the first frame of the demo UI.
const BUTTON: (f32, f32) = (30.0, 67.0);
const SINGLE_FIELD: (f32, f32) = (200.0, 115.0);
/// The single-line field's vertical extent, for checking the caret rectangle.
const SINGLE_FIELD_Y: (f32, f32) = (102.0, 128.0);
const LIST: (f32, f32) = (200.0, 400.0);

#[derive(Serialize)]
struct Check {
    name: &'static str,
    pass: bool,
    detail: String,
}

struct Test {
    view: WeakEntity<SurfaceView>,
    out: PathBuf,
    checks: Vec<Check>,
}

pub fn start(
    view: WeakEntity<SurfaceView>,
    out: PathBuf,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    window
        .spawn(cx, async move |cx| {
            let mut test = Test {
                view,
                out,
                checks: Vec::new(),
            };
            test.run(cx).await;
            test.finish(cx);
        })
        .detach();
}

impl Test {
    fn check(&mut self, name: &'static str, pass: bool, detail: impl Into<String>) {
        let detail = detail.into();
        log::info!(
            "selftest {} {name}: {detail}",
            if pass { "PASS" } else { "FAIL" }
        );
        self.checks.push(Check { name, pass, detail });
    }

    fn read<R>(&self, cx: &mut AsyncWindowContext, f: impl FnOnce(&SurfaceView) -> R) -> Option<R> {
        self.view.read_with(cx, |view, _| f(view)).ok()
    }

    async fn sleep(cx: &mut AsyncWindowContext, ms: u64) {
        cx.background_executor()
            .timer(Duration::from_millis(ms))
            .await;
    }

    async fn wait(
        &self,
        cx: &mut AsyncWindowContext,
        timeout_ms: u64,
        mut done: impl FnMut(&SurfaceView) -> bool,
    ) -> bool {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while Instant::now() < deadline {
            if self.read(cx, &mut done).unwrap_or(false) {
                return true;
            }
            Self::sleep(cx, 5).await;
        }
        false
    }

    /// Waits until the child has stopped sending frames for 200 ms.
    async fn settle(&self, cx: &mut AsyncWindowContext) {
        let mut last = self.read(cx, |view| view.frames).unwrap_or(0);
        let mut quiet_since = Instant::now();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            Self::sleep(cx, 20).await;
            let frames = self.read(cx, |view| view.frames).unwrap_or(0);
            if frames != last {
                last = frames;
                quiet_since = Instant::now();
            } else if quiet_since.elapsed() > Duration::from_millis(200) {
                return;
            }
        }
    }

    fn state(&self, cx: &mut AsyncWindowContext) -> String {
        self.read(cx, |view| {
            view.session
                .as_ref()
                .and_then(|session| session.last_state.lock().ok().map(|s| s.clone()))
                .unwrap_or_default()
        })
        .unwrap_or_default()
    }

    fn at(&self, cx: &mut AsyncWindowContext, local: (f32, f32)) -> Point<gpui::Pixels> {
        let origin = self.read(cx, |view| view.origin).unwrap_or_default();
        origin + point(px(local.0), px(local.1))
    }

    fn dispatch(&self, cx: &mut AsyncWindowContext, event: PlatformInput) {
        let _ = cx.update(|window, cx| {
            window.dispatch_event(event, cx);
        });
    }

    fn move_to(&self, cx: &mut AsyncWindowContext, local: (f32, f32)) {
        let position = self.at(cx, local);
        self.dispatch(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
        );
    }

    async fn click(&self, cx: &mut AsyncWindowContext, local: (f32, f32)) {
        self.move_to(cx, local);
        Self::sleep(cx, 30).await;
        let position = self.at(cx, local);
        self.dispatch(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
        );
        Self::sleep(cx, 30).await;
        self.dispatch(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        );
    }

    fn key(&self, cx: &mut AsyncWindowContext, key: &'static str) {
        if let Ok(keystroke) = Keystroke::parse(key) {
            self.dispatch(
                cx,
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke,
                    is_held: false,
                    prefer_character_input: false,
                }),
            );
        }
    }

    /// What AppKit's `insertText:` does: commit text through the input handler.
    fn insert_text(&self, cx: &mut AsyncWindowContext, text: &str) {
        let _ = self.view.update_in(cx, |view, window, cx| {
            view.replace_text_in_range(None, text, window, cx);
        });
    }

    /// What AppKit's `setMarkedText:` does while an IME composes.
    fn mark_text(&self, cx: &mut AsyncWindowContext, text: &str) {
        let _ = self.view.update_in(cx, |view, window, cx| {
            let len = text.encode_utf16().count();
            view.replace_and_mark_text_in_range(None, text, Some(len..len), window, cx);
        });
    }

    fn dump(&self, cx: &mut AsyncWindowContext, name: &str) -> Option<(u32, u32, u64)> {
        let path = self.out.join(name);
        let result = self.read(cx, |view| {
            let surface = view.displayed.and_then(|id| view.surfaces.get(&id))?;
            surface.write_png(&path).ok()?;
            let width = surface.surface.width() as u32;
            let height = surface.surface.height() as u32;
            Some((width, height))
        })??;
        let bytes = std::fs::read(&path).ok()?;
        let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
        });
        Some((result.0, result.1, hash))
    }

    fn cpu_time(pid: i32) -> Option<f64> {
        let output = std::process::Command::new("ps")
            .args(["-o", "time=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let text = text.trim();
        let (minutes, seconds) = text.split_once(':')?;
        Some(minutes.trim().parse::<f64>().ok()? * 60.0 + seconds.parse::<f64>().ok()?)
    }

    async fn run(&mut self, cx: &mut AsyncWindowContext) {
        // 1. First frame.
        let running = self
            .wait(cx, 5000, |view| matches!(view.status, Status::Running))
            .await;
        let first = self.read(cx, |view| view.first_frame).flatten();
        self.check(
            "first_frame",
            running && first.is_some_and(|d| d < Duration::from_millis(100)),
            format!("{:?}", first.map(|d| d.as_secs_f64() * 1000.0)),
        );
        if !running {
            return;
        }
        self.settle(cx).await;
        let first_png = self.dump(cx, "01-first.png");

        // 2. Button click raises the counter.
        self.click(cx, BUTTON).await;
        self.settle(cx).await;
        let state = self.state(cx);
        self.check("click_counter", state.starts_with("count=1 "), state);
        self.dump(cx, "02-clicked.png");

        // 3. Hovering the text field turns the cursor into an I-beam.
        self.move_to(cx, SINGLE_FIELD);
        self.settle(cx).await;
        let cursor = self.read(cx, |view| view.cursor);
        self.check(
            "hover_ibeam",
            cursor == Some(CursorShape::Text),
            format!("cursor {cursor:?}"),
        );

        // 4. Typing, as AppKit delivers it: a key event, then insertText.
        self.click(cx, SINGLE_FIELD).await;
        self.settle(cx).await;
        for (key, text) in [("a", "a"), ("b", "b"), ("c", "c")] {
            self.key(cx, key);
            self.insert_text(cx, text);
            Self::sleep(cx, 20).await;
        }
        self.settle(cx).await;
        let state = self.state(cx);
        self.check("typing", state.contains(r#"single="abc""#), state);

        // 5. Option+e then e: AppKit marks "´", then commits "é".
        self.mark_text(cx, "´");
        self.settle(cx).await;
        let marked = self
            .view
            .update_in(cx, |view, window, cx| view.marked_text_range(window, cx))
            .ok()
            .flatten();
        self.insert_text(cx, "é");
        self.settle(cx).await;
        let state = self.state(cx);
        self.check(
            "dead_key",
            marked == Some(0..1) && state.contains(r#"single="abcé""#),
            format!("marked {marked:?}, {state}"),
        );

        // 6. Japanese IME: compose kana, convert to kanji, commit; then commit kana.
        for preedit in ["k", "か", "かn", "かん", "漢"] {
            self.mark_text(cx, preedit);
            Self::sleep(cx, 20).await;
        }
        self.settle(cx).await;
        self.dump(cx, "03-preedit.png");
        let caret = self
            .view
            .update_in(cx, |view, window, cx| {
                let bounds = gpui::Bounds::new(view.origin, size(px(1.), px(1.)));
                view.bounds_for_range(0..1, bounds, window, cx)
            })
            .ok()
            .flatten();
        let origin = self.read(cx, |view| view.origin).unwrap_or_default();
        let caret_ok = caret.is_some_and(|rect| {
            let top = f32::from(rect.origin.y - origin.y);
            let bottom = top + f32::from(rect.size.height);
            top >= SINGLE_FIELD_Y.0
                && bottom <= SINGLE_FIELD_Y.1
                && f32::from(rect.origin.x - origin.x) > 8.0
        });
        self.check(
            "ime_caret_rect",
            caret_ok,
            format!("{caret:?} (view origin {origin:?})"),
        );
        self.insert_text(cx, "漢");
        self.mark_text(cx, "かな");
        self.insert_text(cx, "かな");
        self.settle(cx).await;
        let state = self.state(cx);
        self.check(
            "ime_commit",
            state.contains(r#"single="abcé漢かな""#),
            state,
        );

        // 7. Editing keys travel as key events.
        self.key(cx, "backspace");
        self.settle(cx).await;
        let state = self.state(cx);
        self.check("backspace", state.contains(r#"single="abcé漢か""#), state);
        self.dump(cx, "04-text.png");

        // 8. Scrolling the long list.
        let before = self.dump(cx, "05a-before-scroll.png");
        self.move_to(cx, LIST);
        let position = self.at(cx, LIST);
        for _ in 0..6 {
            self.dispatch(
                cx,
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
                    modifiers: Modifiers::default(),
                    touch_phase: TouchPhase::Moved,
                    source: Default::default(),
                }),
            );
            Self::sleep(cx, 16).await;
        }
        self.settle(cx).await;
        let after = self.dump(cx, "05b-scrolled.png");
        self.check(
            "scroll",
            before.is_some() && after.is_some() && before.map(|b| b.2) != after.map(|a| a.2),
            "list frame changed after wheel events",
        );

        // 9. Resize: the child re-renders at the new pixel size.
        let _ = cx.update(|window, _| window.resize(size(px(900.), px(700.))));
        let resized = self
            .wait(cx, 3000, |view| {
                !view.resize_in_flight
                    && view.wanted == view.sent
                    && view.sent.is_some_and(|s| s.width >= 890)
            })
            .await;
        self.settle(cx).await;
        let png = self.dump(cx, "06-resized.png");
        let sent = self.read(cx, |view| view.sent).flatten();
        self.check(
            "resize",
            resized
                && png
                    .zip(sent)
                    .is_some_and(|(p, s)| p.0 == s.width && p.1 == s.height),
            format!("png {png:?}, view {sent:?}"),
        );

        // 10. Backing scale change, as moving to a 2x display would cause.
        let _ = self.view.update_in(cx, |view, window, cx| {
            view.scale_override = Some(2.0);
            // An occluded window draws no frames, so apply the layout directly.
            if let Some((bounds, scale)) = view.last_layout {
                view.layout_changed(bounds, scale);
            }
            window.refresh();
            cx.notify();
        });
        let scaled = self
            .wait(cx, 3000, |view| {
                !view.resize_in_flight && view.sent.is_some_and(|s| s.scale == 2.0)
            })
            .await;
        self.settle(cx).await;
        let png = self.dump(cx, "07-scale-2x.png");
        let sent = self.read(cx, |view| view.sent).flatten();
        self.check(
            "scale_change",
            scaled
                && png
                    .zip(sent)
                    .is_some_and(|(p, s)| p.0 == s.width && p.1 == s.height && s.width >= 2 * 890),
            format!("png {png:?}, view {sent:?}"),
        );
        let _ = self.view.update_in(cx, |view, window, cx| {
            view.scale_override = None;
            // An occluded window draws no frames, so apply the layout directly.
            if let Some((bounds, scale)) = view.last_layout {
                view.layout_changed(bounds, scale);
            }
            window.refresh();
            cx.notify();
        });
        self.wait(cx, 3000, |view| {
            !view.resize_in_flight && view.sent.is_some_and(|s| s.scale != 2.0)
        })
        .await;
        self.settle(cx).await;

        // 11. Idle: no frames and no CPU time for 10 s.
        self.move_to(cx, (-50.0, -50.0));
        self.settle(cx).await;
        Self::sleep(cx, 500).await;
        let host_pid = std::process::id() as i32;
        let child_pid = self
            .read(cx, |view| view.session.as_ref().map(|s| s.pid))
            .flatten()
            .unwrap_or(0);
        let frames_before = self.read(cx, |view| view.frames).unwrap_or(0);
        let cpu_before = (Self::cpu_time(host_pid), Self::cpu_time(child_pid));
        Self::sleep(cx, 10_000).await;
        let frames_after = self.read(cx, |view| view.frames).unwrap_or(0);
        let cpu_after = (Self::cpu_time(host_pid), Self::cpu_time(child_pid));
        let delta = |a: Option<f64>, b: Option<f64>| b.zip(a).map(|(b, a)| b - a);
        let host_cpu = delta(cpu_before.0, cpu_after.0);
        let child_cpu = delta(cpu_before.1, cpu_after.1);
        self.check(
            "idle",
            frames_after == frames_before
                && host_cpu.is_some_and(|d| d <= 0.02)
                && child_cpu.is_some_and(|d| d <= 0.02),
            format!(
                "frames {frames_before}->{frames_after}, cpu seconds in 10 s: host {host_cpu:?}, child {child_cpu:?}"
            ),
        );

        // 12. Suspend and resume.
        let _ = self
            .view
            .update_in(cx, |view, window, cx| view.toggle_suspend(window, cx));
        Self::sleep(cx, 300).await;
        let held = self.read(cx, |view| view.surfaces.len()).unwrap_or(0);
        let frames = self.read(cx, |view| view.frames).unwrap_or(0);
        let _ = self
            .view
            .update_in(cx, |view, window, cx| view.toggle_suspend(window, cx));
        let resumed = self.wait(cx, 3000, |view| view.frames > frames).await;
        self.settle(cx).await;
        self.check(
            "suspend_resume",
            held == 1 && resumed,
            format!("surfaces held while suspended {held}, frame after resume {resumed}"),
        );

        // 13. Kill the child, then restart it.
        let _ = self
            .view
            .update_in(cx, |view, window, cx| view.kill(window, cx));
        let stopped = self
            .wait(cx, 3000, |view| matches!(view.status, Status::Stopped(_)))
            .await;
        self.check(
            "killed_shows_stopped",
            stopped,
            "status Stopped after SIGKILL",
        );
        let _ = self
            .view
            .update_in(cx, |view, window, cx| view.restart(window, cx));
        let restarted = self
            .wait(cx, 5000, |view| matches!(view.status, Status::Running))
            .await;
        let first = self.read(cx, |view| view.first_frame).flatten();
        self.settle(cx).await;
        self.dump(cx, "08-restarted.png");
        self.check(
            "restart",
            restarted,
            format!(
                "first frame after restart {:?} ms",
                first.map(|d| d.as_secs_f64() * 1000.0)
            ),
        );
        let _ = first_png;
    }

    fn finish(&self, cx: &mut AsyncWindowContext) {
        let path = self.out.join("selftest.json");
        match serde_json::to_string_pretty(&self.checks) {
            Ok(json) => {
                if let Err(error) = std::fs::write(&path, json) {
                    log::error!("writing {}: {error}", path.display());
                }
            }
            Err(error) => log::error!("encoding results: {error}"),
        }
        let failed = self.checks.iter().filter(|c| !c.pass).count();
        log::info!(
            "selftest done: {} checks, {failed} failed, results in {}",
            self.checks.len(),
            path.display()
        );
        let _ = cx.update(|_, cx| cx.quit());
    }
}
