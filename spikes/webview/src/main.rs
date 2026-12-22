//! Spike: a WKWebView as a child NSView of a GPUI window, laid over a GPUI element's bounds.
//! While a GPUI popover overlaps it, the web view is hidden and a snapshot of it is drawn by
//! GPUI instead, so the popover draws on top.
//!
//! Run: `webview-spike <page.html> <out-dir>`. It writes `snapshot.png` (WebKit's snapshot),
//! `gpui-swapped.png` (GPUI's frame with the snapshot and the popover) and prints timings.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use block2::RcBlock;
use gpui::{
    App, AppContext, Bounds, Context, Image, ImageFormat, IntoElement, ParentElement, Render,
    RenderImage, Styled, Window, WindowBounds, WindowOptions, canvas, div, img, point, px, rgb,
    size,
};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSView};
use objc2_foundation::{NSDictionary, NSError, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_web_kit::{WKSnapshotConfiguration, WKWebView, WKWebViewConfiguration};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct Spike {
    page: PathBuf,
    out: PathBuf,
    web: Option<Retained<WKWebView>>,
    /// The GPUI bounds the web view covers, from the last paint.
    area: Rc<RefCell<Option<Bounds<gpui::Pixels>>>>,
    snapshot: Option<Arc<Image>>,
    popover: bool,
}

impl Spike {
    fn attach(&mut self, window: &mut Window) -> Result<()> {
        let mtm = MainThreadMarker::new().context("not on the main thread")?;
        let handle = window.window_handle().map_err(|e| anyhow!("{e}"))?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return Err(anyhow!("not an AppKit window"));
        };
        // SAFETY: GPUI's AppKit handle points at its live GPUIView.
        let parent: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let config = unsafe { WKWebViewConfiguration::new(mtm) };
        let web = unsafe {
            WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::new(NSPoint::new(0., 0.), NSSize::new(10., 10.)),
                &config,
            )
        };
        parent.addSubview(&web);
        let url = NSURL::fileURLWithPath(&NSString::from_str(&self.page.to_string_lossy()));
        let dir = self.page.parent().context("page has no folder")?;
        let dir = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
        unsafe { web.loadFileURL_allowingReadAccessToURL(&url, &dir) };
        self.web = Some(web);
        Ok(())
    }

    /// Moves the web view over `bounds` (GPUI window coordinates, top-left origin).
    fn place(&self, bounds: Bounds<gpui::Pixels>, window: &Window) {
        let Some(web) = &self.web else { return };
        let height = f64::from(f32::from(window.viewport_size().height));
        let frame = NSRect::new(
            NSPoint::new(
                f64::from(f32::from(bounds.origin.x)),
                height - f64::from(f32::from(bounds.origin.y + bounds.size.height)),
            ),
            NSSize::new(
                f64::from(f32::from(bounds.size.width)),
                f64::from(f32::from(bounds.size.height)),
            ),
        );
        web.setFrame(frame);
    }
}

impl Render for Spike {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let area = self.area.clone();
        let entity = cx.entity();
        let page = div()
            .flex_1()
            .relative()
            .child(
                canvas(
                    move |bounds, _, _| {
                        *area.borrow_mut() = Some(bounds);
                    },
                    move |bounds, _, window, cx| {
                        entity.update(cx, |this, _| this.place(bounds, window));
                    },
                )
                .size_full(),
            )
            .when_some(
                self.snapshot.clone().filter(|_| self.popover),
                |el, image| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(img(image).size_full()),
                    )
                },
            );
        let _ = window;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .child(div().h(px(38.)).bg(rgb(0xececec)))
            .child(page)
            .when(self.popover, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(44.))
                        .left(px(120.))
                        .w(px(320.))
                        .h(px(260.))
                        .bg(rgb(0xfbfbfb))
                        .border_1()
                        .border_color(rgb(0xcccccc))
                        .rounded(px(8.))
                        .p(px(12.))
                        .child("History popover, drawn by GPUI"),
                )
            })
    }
}

use gpui::prelude::FluentBuilder as _;

/// Takes a WebKit snapshot of `web` and returns it as PNG bytes.
async fn snapshot_png(web: Retained<WKWebView>, cx: &mut gpui::AsyncApp) -> Result<Vec<u8>> {
    let (tx, rx) = futures::channel::oneshot::channel::<Result<Vec<u8>>>();
    let tx = RefCell::new(Some(tx));
    let block = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let result = if image.is_null() {
            let message = unsafe { error.as_ref() }
                .map(|e| e.localizedDescription().to_string())
                .unwrap_or_else(|| "no image".into());
            Err(anyhow!("snapshot failed: {message}"))
        } else {
            // SAFETY: WebKit passes a live NSImage.
            let image = unsafe { &*image };
            png_of(image)
        };
        if let Some(tx) = tx.borrow_mut().take() {
            let _ = tx.send(result);
        }
    });
    let _ = cx;
    unsafe {
        let config = WKSnapshotConfiguration::new(MainThreadMarker::new_unchecked());
        web.takeSnapshotWithConfiguration_completionHandler(Some(&config), &block);
    }
    rx.await.context("snapshot dropped")?
}

fn png_of(image: &NSImage) -> Result<Vec<u8>> {
    let tiff = image.TIFFRepresentation().context("no TIFF")?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff).context("no bitmap")?;
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .context("no PNG")?;
    Ok(png.to_vec())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let page = PathBuf::from(args.next().unwrap_or_default());
    let out = PathBuf::from(args.next().unwrap_or_else(|| ".".into()));
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1000.), px(700.)), cx);
        let (page, out) = (page.clone(), out.clone());
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_, cx| {
                cx.new(|_| Spike {
                    page: page.clone(),
                    out: out.clone(),
                    web: None,
                    area: Rc::new(RefCell::new(None)),
                    snapshot: None,
                    popover: false,
                })
            },
        );
        cx.spawn(async move |cx| {
            let result = match opened.await {
                Ok(handle) => run(handle, cx).await,
                Err(err) => Err(err),
            };
            if let Err(err) = result {
                eprintln!("spike failed: {err:#}");
            }
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

async fn run(handle: gpui::WindowHandle<Spike>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let start = Instant::now();
    handle.update(cx, |this, window, cx| {
        this.attach(window)?;
        cx.notify();
        anyhow::Ok(())
    })??;
    println!("attached web view in {:?}", start.elapsed());
    cx.background_executor().timer(Duration::from_millis(1500)).await;
    let web = handle.update(cx, |this, _, _| this.web.clone())?.context("no web view")?;
    let out = handle.update(cx, |this, _, _| this.out.clone())?;

    // Snapshot latency, a few times.
    let mut png = Vec::new();
    for i in 0..5 {
        let t = Instant::now();
        png = snapshot_png(web.clone(), cx).await?;
        println!("snapshot {i}: {:?}, {} bytes", t.elapsed(), png.len());
    }
    std::fs::write(out.join("snapshot.png"), &png)?;

    // Open the popover: hide the web view and draw the snapshot under the popover.
    let t = Instant::now();
    handle.update(cx, |this, _, cx| {
        this.snapshot = Some(Arc::new(Image::from_bytes(ImageFormat::Png, png.clone())));
        this.popover = true;
        if let Some(web) = &this.web {
            web.setHidden(true);
        }
        cx.notify();
    })?;
    for _ in 0..3 {
        cx.update_window(handle.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })?;
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    println!("swap to snapshot took {:?} (incl. 300 ms wait)", t.elapsed());
    let frame = cx.update_window(handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.render_to_image()
    })??;
    frame.save(out.join("gpui-swapped.png"))?;
    let hidden = web.isHidden();
    println!("web view hidden while popover open: {hidden}");

    // Close the popover and show the live web view again.
    handle.update(cx, |this, _, cx| {
        this.popover = false;
        if let Some(web) = &this.web {
            web.setHidden(false);
        }
        cx.notify();
    })?;
    cx.background_executor().timer(Duration::from_millis(300)).await;
    let frame = web.frame();
    println!(
        "web view back, frame {}x{} at {},{}",
        frame.size.width, frame.size.height, frame.origin.x, frame.origin.y
    );
    let _: Option<Arc<RenderImage>> = None;
    let _ = point(px(0.), px(0.));
    Ok(())
}
