//! Margin: window zoom.
//!
//! A window with zoom `z` tells GPUI its scale factor is the display's times `z` and its content
//! size is the view's size in points divided by `z`. Every `px()` value, font and hit test then
//! scales by `z`, and the drawable keeps the display's real resolution. Positions coming from
//! AppKit (mouse, drag and drop, IME queries) are divided by `z` on the way in, and rects going
//! out to AppKit (IME candidate windows, content size requests) are multiplied by it.

use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{
    Bounds, FileDropEvent, Pixels, PlatformInput, Point, ScrollDelta, Size, WindowBounds, point,
    size,
};

/// The smallest and largest zoom a window takes.
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 5.0;

/// The zoom new windows open with, as `f32` bits. 1.0 until the app sets it.
static DEFAULT_ZOOM: AtomicU32 = AtomicU32::new(0x3f80_0000);

pub(crate) fn default_zoom() -> f32 {
    f32::from_bits(DEFAULT_ZOOM.load(Ordering::Relaxed))
}

pub(crate) fn set_default_zoom(zoom: f32) {
    DEFAULT_ZOOM.store(clamp(zoom).to_bits(), Ordering::Relaxed);
}

/// A finite zoom within [`MIN_ZOOM`, `MAX_ZOOM`]; anything else is 1.
pub(crate) fn clamp(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

/// A point in the view's points as GPUI sees it.
pub(crate) fn unzoom_point(position: Point<Pixels>, zoom: f32) -> Point<Pixels> {
    point(position.x / zoom, position.y / zoom)
}

pub(crate) fn unzoom_size(value: Size<Pixels>, zoom: f32) -> Size<Pixels> {
    size(value.width / zoom, value.height / zoom)
}

/// A rect GPUI drew, in the view's points.
pub(crate) fn zoom_bounds(bounds: Bounds<Pixels>, zoom: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(bounds.origin.x * zoom, bounds.origin.y * zoom),
        size(bounds.size.width * zoom, bounds.size.height * zoom),
    )
}

/// The window frame as GPUI sees it: where it is on screen stays in screen points, its size is
/// in GPUI's pixels, so code that sizes an overlay to the window covers all of it.
pub(crate) fn unzoom_window_bounds(bounds: Bounds<Pixels>, zoom: f32) -> Bounds<Pixels> {
    Bounds::new(bounds.origin, unzoom_size(bounds.size, zoom))
}

pub(crate) fn unzoom_window_bounds_enum(bounds: WindowBounds, zoom: f32) -> WindowBounds {
    match bounds {
        WindowBounds::Windowed(b) => WindowBounds::Windowed(unzoom_window_bounds(b, zoom)),
        WindowBounds::Maximized(b) => WindowBounds::Maximized(unzoom_window_bounds(b, zoom)),
        WindowBounds::Fullscreen(b) => WindowBounds::Fullscreen(unzoom_window_bounds(b, zoom)),
    }
}

/// Converts the positions in an event from the view's points to GPUI's pixels. Pixel scroll
/// deltas convert too, so content follows the fingers on a trackpad.
pub(crate) fn unzoom_input(event: &mut PlatformInput, zoom: f32) {
    if zoom == 1.0 {
        return;
    }
    let p = |position: &mut Point<Pixels>| *position = unzoom_point(*position, zoom);
    match event {
        PlatformInput::MouseDown(e) => p(&mut e.position),
        PlatformInput::MouseUp(e) => p(&mut e.position),
        PlatformInput::MousePressure(e) => p(&mut e.position),
        PlatformInput::MouseMove(e) => p(&mut e.position),
        PlatformInput::MouseExited(e) => p(&mut e.position),
        PlatformInput::Scroll(e) => {
            p(&mut e.position);
            if let ScrollDelta::Pixels(delta) = &mut e.delta {
                p(delta);
            }
        }
        PlatformInput::Pinch(e) => p(&mut e.position),
        PlatformInput::FileDrop(
            FileDropEvent::Entered { position, .. }
            | FileDropEvent::Pending { position }
            | FileDropEvent::Submit { position },
        ) => p(position),
        _ => {}
    }
}

/// Where the traffic lights go for `zoom`, given where they go at 100%. The title bar GPUI draws
/// grows with the zoom, so the buttons stay vertically centred in it; they keep their size and
/// their distance from the left edge, as AppKit draws them.
pub(crate) fn traffic_light_position(
    at_100: Point<Pixels>,
    button_height: Pixels,
    zoom: f32,
) -> Point<Pixels> {
    let bar = button_height + at_100.y * 2.0;
    let y = (bar * zoom - button_height) / 2.0;
    point(at_100.x, y.max(Pixels::ZERO))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, MouseButton, MouseDownEvent, px};

    #[test]
    fn a_click_at_150_percent_lands_on_the_gpui_point_under_it() {
        let mut event = PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: point(px(300.), px(150.)),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        unzoom_input(&mut event, 1.5);
        let PlatformInput::MouseDown(e) = event else {
            unreachable!()
        };
        assert_eq!(e.position, point(px(200.), px(100.)));
    }

    #[test]
    fn drops_and_trackpad_scrolls_convert_too() {
        let mut drop = PlatformInput::FileDrop(FileDropEvent::Submit {
            position: point(px(250.), px(125.)),
        });
        unzoom_input(&mut drop, 1.25);
        let PlatformInput::FileDrop(FileDropEvent::Submit { position }) = drop else {
            unreachable!()
        };
        assert_eq!(position, point(px(200.), px(100.)));

        let mut scroll = PlatformInput::Scroll(gpui::ScrollEvent {
            position: point(px(30.), px(60.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-30.))),
            ..Default::default()
        });
        unzoom_input(&mut scroll, 1.5);
        let PlatformInput::Scroll(e) = scroll else {
            unreachable!()
        };
        assert_eq!(e.position, point(px(20.), px(40.)));
        assert!(matches!(e.delta, ScrollDelta::Pixels(d) if d == point(px(0.), px(-20.))));
    }

    #[test]
    fn ime_rects_scale_back_to_points() {
        let b = Bounds::new(point(px(10.), px(20.)), size(px(4.), px(16.)));
        let z = zoom_bounds(b, 1.25);
        assert_eq!(z.origin, point(px(12.5), px(25.)));
        assert_eq!(z.size, size(px(5.), px(20.)));
    }

    #[test]
    fn traffic_lights_stay_centred() {
        let at = point(px(13.), px(13.));
        assert_eq!(traffic_light_position(at, px(14.), 1.0), at);
        // A 40pt bar at 200% is 80pt; the 14pt buttons sit 33pt from its top.
        assert_eq!(traffic_light_position(at, px(14.), 2.0).y, px(33.));
        assert_eq!(traffic_light_position(at, px(14.), 0.25).y, px(0.));
    }

    #[test]
    fn odd_zoom_values_are_clamped() {
        assert_eq!(clamp(f32::NAN), 1.0);
        assert_eq!(clamp(0.0), MIN_ZOOM);
        assert_eq!(clamp(9.0), MAX_ZOOM);
        assert_eq!(default_zoom(), 1.0);
    }
}
