//! Spike, second way: the WKWebView shown through GPUI's own `NativeView`, which composites it
//! beneath GPUI's content, so GPUI elements painted after it (a popover) cover the live page.
//! Checks the view's frame and a synthetic click at 50%, 100% and 150% window zoom (T13).
//!
//! Run: `native <page.html> <out-dir>`. The page must have `#target`; the spike clicks its centre.

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use block2::RcBlock;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, Bounds, Context, InteractiveElement, IntoElement, NativeView, ParentElement,
    Render, Styled, Window, WindowBounds, WindowOptions, div, px, rgb, size,
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSView};
use objc2_foundation::{NSError, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct Spike {
    /// The wry web view, when built through wry; owns the WKWebView.
    _wry: Option<wry::WebView>,
    web: Retained<WKWebView>,
    native: NativeView,
    popover: bool,
}

impl Render for Spike {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .child(div().h(px(38.)).flex_none().bg(rgb(0xececec)))
            .child(div().flex_1().child(self.native.clone()))
            .when(self.popover, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(44.))
                        .left(px(120.))
                        .w(px(320.))
                        .h(px(200.))
                        .bg(rgb(0xfbfbfb))
                        .border_1()
                        .border_color(rgb(0xcccccc))
                        .rounded(px(8.))
                        .p(px(12.))
                        .occlude()
                        .child("Popover drawn by GPUI"),
                )
            })
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let page = PathBuf::from(args.next().unwrap_or_default());
    let out = PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1000.), px(700.)), cx);
        let page2 = page.clone();
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let mtm = MainThreadMarker::new().unwrap_or_else(|| unreachable!());
                let (wry_view, web) = if std::env::var_os("WRY").is_some() {
                    use wry::WebViewExtMacOS as _;
                    let built = wry::WebViewBuilder::new()
                        .with_ipc_handler(|req| println!("ipc: {}", req.body()))
                        .with_navigation_handler(|url| {
                            println!("navigate: {url}");
                            true
                        })
                        .with_initialization_script("window.ipc.postMessage('init script ran')")
                        .build_as_child(&*window);
                    let wv = match built {
                        Ok(wv) => wv,
                        Err(err) => {
                            eprintln!("wry failed: {err}");
                            std::process::exit(1)
                        }
                    };
                    let web: Retained<WKWebView> = Retained::into_super(wv.webview());
                    println!("built with wry");
                    (Some(wv), web)
                } else {
                    let config = unsafe { WKWebViewConfiguration::new(mtm) };
                    let web = unsafe {
                        WKWebView::initWithFrame_configuration(
                            WKWebView::alloc(mtm),
                            NSRect::new(NSPoint::new(0., 0.), NSSize::new(10., 10.)),
                            &config,
                        )
                    };
                    (None, web)
                };
                let url = NSURL::fileURLWithPath(&NSString::from_str(&page2.to_string_lossy()));
                let dir = page2
                    .parent()
                    .map(|d| d.to_string_lossy().to_string())
                    .unwrap_or_default();
                let dir = NSURL::fileURLWithPath(&NSString::from_str(&dir));
                unsafe { web.loadFileURL_allowingReadAccessToURL(&url, &dir) };
                let ptr = NonNull::from(&*web).cast();
                let native = match unsafe { NativeView::new(ptr, window, cx) } {
                    Ok(native) => native,
                    Err(err) => {
                        eprintln!("NativeView::new failed: {err:#}");
                        std::process::exit(1);
                    }
                };
                cx.new(|_| Spike {
                    _wry: wry_view,
                    web,
                    native,
                    popover: false,
                })
            },
        );
        cx.spawn(async move |cx| {
            let result = match opened.await {
                Ok(handle) => run(handle, out, cx).await,
                Err(err) => Err(err),
            };
            if let Err(err) = result {
                eprintln!("spike failed: {err:#}");
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

async fn eval(web: &WKWebView, js: &str, cx: &mut gpui::AsyncApp) -> Result<String> {
    let (tx, rx) = futures::channel::oneshot::channel::<Result<String>>();
    let tx = RefCell::new(Some(tx));
    let block = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
        let result = if let Some(err) = unsafe { error.as_ref() } {
            Err(anyhow!("js: {}", err.localizedDescription()))
        } else if let Some(value) = unsafe { value.as_ref() } {
            let text: Retained<NSString> = unsafe { msg_send![value, description] };
            Ok(text.to_string())
        } else {
            Ok("null".into())
        };
        if let Some(tx) = tx.borrow_mut().take() {
            let _ = tx.send(result);
        }
    });
    let _ = cx;
    unsafe { web.evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&block)) };
    rx.await.context("js dropped")?
}

fn draw(handle: gpui::WindowHandle<Spike>, cx: &mut gpui::AsyncApp) -> Result<()> {
    // Only ask for a frame: the display link draws and presents it, which places native views.
    cx.update_window(handle.into(), |_, window, _| window.refresh())
}

/// Sends a left click at `p`, in window points from the bottom left, through NSApp.
fn click(window_number: isize, p: NSPoint) -> Result<()> {
    let mtm = MainThreadMarker::new().context("main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, p, NSEventModifierFlags::empty(), 0., window_number, None, 0, 1, 1.,
        )
        .context("no event")?;
        app.sendEvent(&event);
    }
    Ok(())
}

async fn run(
    handle: gpui::WindowHandle<Spike>,
    out: PathBuf,
    cx: &mut gpui::AsyncApp,
) -> Result<()> {
    let (web, gpui_view): (Retained<WKWebView>, NonNull<std::ffi::c_void>) = cx
        .update_window(handle.into(), |_, window, _| {
            let RawWindowHandle::AppKit(h) =
                window.window_handle().map_err(|e| anyhow!("{e}"))?.as_raw()
            else {
                return Err(anyhow!("not AppKit"));
            };
            anyhow::Ok((NonNull::new(h.ns_view.as_ptr()).context("view")?,))
        })?
        .map(|(v,)| v)
        .and_then(|v| Ok((handle.update(cx, |this, _, _| this.web.clone())?, v)))?;
    cx.update(|cx| cx.activate(true));
    cx.update_window(handle.into(), |_, window, _| window.activate_window())?;
    cx.background_executor()
        .timer(Duration::from_millis(1200))
        .await;
    let occlusion = cx.update_window(handle.into(), |_, window, _| window.is_window_active())?;
    println!("window active: {occlusion}");

    let order: Vec<f32> = std::env::var("ZOOMS")
        .unwrap_or("1.5,1,0.5".into())
        .split(',')
        .filter_map(|z| z.parse().ok())
        .collect();
    for zoom in order {
        cx.update_window(handle.into(), |_, window, _| window.activate_window())?;
        unsafe { gpui_platform_macos::set_window_zoom(gpui_view, zoom) };
        unsafe { web.setPageZoom(f64::from(zoom)) };
        for _ in 0..3 {
            draw(handle, cx)?;
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
        }
        let frame = web.convertRect_toView(web.bounds(), None);
        let window = web.window().context("web view has no window")?;
        let content = window.contentView().context("no content view")?.frame();
        let viewport = cx.update_window(handle.into(), |_, w, _| w.viewport_size())?;
        // The element starts 38 GPUI px below the top and fills the rest.
        let expect_h = (f32::from(viewport.height) - 38.) * zoom;
        println!(
            "zoom {zoom}: content {}x{}, gpui viewport {:?}, web frame in window {:.1},{:.1} {:.1}x{:.1}, expected height {:.1}",
            content.size.width,
            content.size.height,
            viewport,
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
            expect_h
        );
        // Click the centre of #target: CSS px times page zoom is points from the web view's top left.
        let rect = eval(&web, "(()=>{const r=document.getElementById('target').getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2].join(',')})()", cx).await?;
        let mut it = rect.split(',').filter_map(|v| v.trim().parse::<f64>().ok());
        let (cxs, cys) = (it.next().context("x")?, it.next().context("y")?);
        let z = f64::from(zoom);
        let p = NSPoint::new(
            frame.origin.x + cxs * z,
            frame.origin.y + frame.size.height - cys * z,
        );
        eval(&web, "window.hit='none'", cx).await?;
        click(window.windowNumber(), p)?;
        cx.background_executor()
            .timer(Duration::from_millis(200))
            .await;
        let hit = eval(&web, "window.hit", cx).await?;
        let active = cx.update_window(handle.into(), |_, w, _| w.is_window_active())?;
        println!("zoom {zoom}: active {active}");
        println!(
            "zoom {zoom}: clicked window point {:.1},{:.1}, page saw click on: {hit}",
            p.x, p.y
        );
    }

    // A popover over the live view: GPUI's frame must hold the popover's pixels there.
    unsafe { gpui_platform_macos::set_window_zoom(gpui_view, 1.0) };
    unsafe { web.setPageZoom(1.0) };
    handle.update(cx, |this, _, cx| {
        this.popover = true;
        cx.notify();
    })?;
    for _ in 0..3 {
        draw(handle, cx)?;
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
    }
    let image = cx.update_window(handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.render_to_image()
    })??;
    image.save(out.join("native-popover.png"))?;
    let inside = image.get_pixel(200, 150).0;
    let page = image.get_pixel(700, 400).0;
    println!("GPUI pixel inside popover {inside:?}, over the page (hole) {page:?}");
    let superview = unsafe { web.superview() }.context("no superview")?;
    let gpui: &NSView = unsafe { gpui_view.cast::<NSView>().as_ref() };
    let siblings = unsafe { superview.superview() }
        .map(|s| s.subviews().len())
        .unwrap_or(0);
    println!(
        "web view's container is below GPUI's view: container index {:?}, gpui index {:?} of {siblings}",
        unsafe { superview.superview() }
            .and_then(|s| s.subviews().iter().position(|v| *v == *superview)),
        unsafe { gpui.superview() }.and_then(|s| s.subviews().iter().position(|v| &*v == gpui)),
    );
    Ok(())
}
