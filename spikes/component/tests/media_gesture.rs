#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A zoom or pan gesture takes effect in the core's element at once. The guest hears about the
//! new zoom afterwards, at the throttled rate (acceptance A4).

use std::path::PathBuf;
use std::time::Duration;

use component_spike::media::{MediaGuest, MediaHost, state_of};
use component_spike::runtime::Runtime;
use gpui::{
    AppContext as _, Modifiers, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext,
    TouchPhase, VisualTestContext, point, px,
};
use margin::editors::MediaKind;
use margin::preview::MediaView as MediaPreview;

fn guest_wasm() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guests");
    let path = dir.join("out/media.wasm");
    if !path.exists() {
        let status = std::process::Command::new(dir.join("build.sh"))
            .status()
            .expect("running guests/build.sh");
        assert!(status.success());
    }
    path
}

fn picture(dir: &std::path::Path) -> PathBuf {
    let path = dir.join("picture.png");
    let (w, h) = (1600u32, 1200u32);
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            data.extend([(x % 256) as u8, (y % 256) as u8, 128, 255]);
        }
    }
    let file = std::fs::File::create(&path).unwrap();
    let mut encoder = png::Encoder::new(file, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&data)
        .unwrap();
    path
}

fn scroll(cx: &mut VisualTestContext, dy: f32, platform: bool) {
    cx.update(|window, cx| {
        let event = ScrollEvent {
            position: point(px(300.), px(200.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            modifiers: Modifiers {
                platform,
                ..Default::default()
            },
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::Scroll(event), cx);
    });
}

#[gpui::test]
fn a_zoom_gesture_takes_effect_before_the_guest_answers(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        margin::theme::apply(margin::theme::Appearance::Light, cx);
    });
    let dir = tempfile::tempdir().unwrap();
    let path = picture(dir.path());
    let runtime = Runtime::new().unwrap();
    let component = runtime.load(&guest_wasm()).unwrap();
    let preview = cx.new(|cx| MediaPreview::new(path, MediaKind::Image, cx));
    let state = cx.update(|cx| state_of(preview.read(cx), (600., 44.)));
    let guest = MediaGuest::open(&runtime, &component, &state, Duration::from_millis(100)).unwrap();
    let host = {
        let preview = preview.clone();
        cx.new(|cx| MediaHost::new(preview, guest, (600., 44.), cx))
    };
    let root = host.clone();
    let (_, vcx) = cx.add_window_view(move |_, _| ViewOf(root.clone()));
    for _ in 0..50 {
        vcx.run_until_parked();
        vcx.executor().advance_clock(Duration::from_millis(50));
        if preview.read_with(&*vcx, |p, _| p.pixel_size().is_some()) {
            break;
        }
    }
    assert!(
        preview.read_with(&*vcx, |p, _| p.pixel_size().is_some()),
        "the picture did not decode"
    );
    // Let the first throttled push settle, then note what the guest has heard.
    // A push now starts a throttle interval, so the gesture below lands inside it.
    host.update(&mut *vcx, |h, cx| h.push(true, cx));
    let heard_before = host.read_with(&*vcx, |h, _| h.counters.layouts);
    let zoom_before = preview.read_with(&*vcx, |p, _| p.zoom().map(|z| z.scale()));

    // ⌘-scroll up: a zoom gesture over the picture.
    scroll(vcx, 60., true);

    // The element has the new zoom now, and the guest has not been asked.
    let zoom_after = preview.read_with(&*vcx, |p, _| p.zoom().map(|z| z.scale()));
    assert_ne!(
        zoom_before, zoom_after,
        "the gesture did not change the zoom"
    );
    assert_eq!(
        host.read_with(&*vcx, |h, _| h.counters.layouts),
        heard_before,
        "the guest was asked before the gesture took effect"
    );

    // Later, inside the throttle, it hears the new state once.
    // The host measures the throttle with the wall clock, the timer runs on the test clock.
    std::thread::sleep(Duration::from_millis(300));
    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    assert_eq!(
        host.read_with(&*vcx, |h, _| h.counters.layouts),
        heard_before + 1
    );
    let label = host.read_with(&*vcx, |h, _| {
        h.layout
            .controls
            .iter()
            .find_map(|c| match &c.widget {
                component_spike::media::wit::Widget::Label(t) => Some(t.clone()),
                _ => None,
            })
            .unwrap_or_default()
    });
    assert!(
        label.ends_with('%'),
        "the guest shows the zoom after it hears it: {label}"
    );
}

struct ViewOf(gpui::Entity<MediaHost>);

impl gpui::Render for ViewOf {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div().size_full().child(self.0.clone())
    }
}

use gpui::{ParentElement as _, Styled as _};
