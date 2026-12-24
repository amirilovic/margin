//! Capture steps that go through AppKit: `sheetok`, `sheetcancel`, `nsclick` and `nsdrag`.

use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use gpui::{AnyWindowHandle, AppContext as _, AsyncApp};

pub fn window_zoom(window: &gpui::Window) -> f32 {
    // SAFETY: the window's own live content view, on the main thread.
    ns_view(window)
        .map(|v| unsafe { gpui_platform_macos::window_zoom(v) })
        .unwrap_or(1.0)
}

/// Runs one of the steps that only AppKit can do.
pub async fn native_step(
    verb: &str,
    arg: &str,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<()> {
    match verb {
        "sheetok" | "sheetcancel" => {
            let name = arg.to_string();
            let ok = verb == "sheetok";
            cx.update_window(window, move |_, window, _| -> Result<()> {
                end_sheet(ns_view(window)?, &name, ok)
            })??;
        }
        "nsclick" | "nsdrag" => {
            // `x,y` (a click) or `x1,y1,x2,y2` (a drag) at window points (points from the
            // top left, where the pointer is on screen), sent through AppKit so the platform
            // layer converts them as it does real input.
            let n: Vec<f64> = arg
                .split(',')
                .map(|v| v.trim().parse::<f64>())
                .collect::<Result<_, _>>()
                .context("coordinates")?;
            let events: Vec<(usize, f64, f64)> = match (verb, n.as_slice()) {
                ("nsclick", [x, y]) => vec![
                    (NS_MOUSE_MOVED, *x, *y),
                    (NS_LEFT_MOUSE_DOWN, *x, *y),
                    (NS_LEFT_MOUSE_UP, *x, *y),
                ],
                ("nsdrag", [x1, y1, x2, y2]) => {
                    let mut events =
                        vec![(NS_MOUSE_MOVED, *x1, *y1), (NS_LEFT_MOUSE_DOWN, *x1, *y1)];
                    for i in 1..=8 {
                        let t = f64::from(i) / 8.0;
                        events.push((
                            NS_LEFT_MOUSE_DRAGGED,
                            x1 + (x2 - x1) * t,
                            y1 + (y2 - y1) * t,
                        ));
                    }
                    events.push((NS_LEFT_MOUSE_UP, *x2, *y2));
                    events
                }
                _ => return Err(anyhow!("{verb} needs x,y or x1,y1,x2,y2")),
            };
            let view = cx.update_window(window, |_, window, _| ns_view(window))??;
            for (kind, x, y) in events {
                // With no App borrow held, as AppKit delivers it: this task runs on the main
                // thread between updates.
                send_mouse_event(view, kind, x, y);
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
            }
        }
        _ => return Err(anyhow!("{verb} is not a native step")),
    }
    Ok(())
}

const NS_LEFT_MOUSE_DOWN: usize = 1;
const NS_LEFT_MOUSE_UP: usize = 2;
const NS_MOUSE_MOVED: usize = 5;
const NS_LEFT_MOUSE_DRAGGED: usize = 6;

/// Ends the panel attached to the view's window as a sheet, as OK (after typing `name` into a
/// save panel's name field) or Cancel does.
fn end_sheet(view: std::ptr::NonNull<std::ffi::c_void>, name: &str, ok: bool) -> Result<()> {
    use objc2::msg_send;
    use objc2::runtime::{AnyObject, Bool};
    // SAFETY: `view` is the live content view of Margin's window, on the main thread, and the
    // sheet is the live panel AppKit attached to it.
    unsafe {
        let view = view.cast::<AnyObject>().as_ptr();
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return Err(anyhow!("the view has no window"));
        }
        let sheet: *mut AnyObject = msg_send![ns_window, attachedSheet];
        if sheet.is_null() {
            return Err(anyhow!("no sheet is attached to the window"));
        }
        if !name.is_empty() {
            let field = objc2_foundation::NSString::from_str(name);
            let _: () = msg_send![sheet, setNameFieldStringValue: &*field];
        }
        let is_panel: Bool = msg_send![sheet, isKindOfClass: objc2::class!(NSSavePanel)];
        if !is_panel.as_bool() {
            return Err(anyhow!("the sheet is not a file panel"));
        }
        // The panel's own `ok:` is not implemented on current macOS: ending the sheet with the
        // OK response is what its default button does.
        let code: isize = if ok { 1 } else { 0 };
        let _: () = msg_send![ns_window, endSheet: sheet, returnCode: code];
    }
    Ok(())
}

/// The window's content view, the `NSView` GPUI draws into.
fn ns_view(window: &gpui::Window) -> Result<std::ptr::NonNull<std::ffi::c_void>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).map_err(|e| anyhow!("{e:?}"))?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => Ok(appkit.ns_view),
        _ => Err(anyhow!("not an AppKit window")),
    }
}

/// Sends a mouse event of `kind` at `x`, `y` points from the content view's top left to the
/// view's window, as AppKit sends a real click.
fn send_mouse_event(view: std::ptr::NonNull<std::ffi::c_void>, kind: usize, x: f64, y: f64) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_core_foundation::{CGPoint, CGRect};
    // SAFETY: `view` is the live content view of Margin's window; this runs on the main thread.
    unsafe {
        let view = view.cast::<AnyObject>().as_ptr();
        let ns_window: *mut AnyObject = msg_send![view, window];
        if ns_window.is_null() {
            return;
        }
        let frame: CGRect = msg_send![view, frame];
        let location = CGPoint::new(x, frame.size.height - y);
        let number: isize = msg_send![ns_window, windowNumber];
        // A real timestamp, so AppKit and GPUI tell separate clicks apart.
        let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
        let timestamp: f64 = msg_send![info, systemUptime];
        let event: *mut AnyObject = msg_send![
            class!(NSEvent),
            mouseEventWithType: kind,
            location: location,
            modifierFlags: 0usize,
            timestamp: timestamp,
            windowNumber: number,
            context: std::ptr::null_mut::<AnyObject>(),
            eventNumber: 0isize,
            clickCount: if kind == NS_MOUSE_MOVED { 0isize } else { 1isize },
            pressure: if kind == NS_MOUSE_MOVED { 0.0f32 } else { 1.0f32 }
        ];
        if !event.is_null() {
            let _: () = msg_send![ns_window, sendEvent: event];
        }
    }
}
