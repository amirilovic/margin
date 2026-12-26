//! Prints an exporter's page to a paginated PDF with the system web view, so a format needs no PDF
//! engine of its own. Every text format that answers with a page gets its PDF from here.
//!
//! The page loads in a fresh, unshown `WKWebView` with JavaScript off, the light appearance and a
//! navigation delegate that allows only the first load, so it fetches nothing and runs nothing.
//! The core also gives the page the Content-Security-Policy of every web page export. Pages come from
//! `WKWebView.printOperationWithPrintInfo`, because `createPDF` makes one long page. The
//! operation runs modally for an offscreen window, with no print or progress panel, and saves to
//! a file in a private temporary folder. The caller's thread blocks until the PDF exists, and
//! every AppKit and WebKit call runs on the main thread, so the main thread must be running its
//! queue (the app is, and the integration tests pump it).
//!
//! The paper is the person's default paper (`NSPrintInfo.sharedPrintInfo`) with 18 mm margins and
//! no header or footer.

use std::time::Duration;

use super::ExportError;

/// The media type a printed page produces.
pub const PDF_MEDIA_TYPE: &str = "application/pdf";

/// Prints `page` to a PDF and returns its bytes. Blocks until the PDF exists or `timeout` passes.
/// A page that does not finish in time is [`ErrorKind::Timeout`](super::ErrorKind::Timeout), and
/// no file is left behind.
pub fn print_page(page: &str, timeout: Duration) -> Result<Vec<u8>, ExportError> {
    #[cfg(test)]
    if let Some(fake) = *fake::PRINTER.lock().unwrap_or_else(|e| e.into_inner()) {
        return fake(page);
    }
    system::print_page(page, timeout)
}

/// A printer for the tests of this crate, which run without a main thread queue. They check that
/// the menu, the chat tool and the command reach the printer and write what it returns. The real
/// print is tested in `tests/print.rs`.
#[cfg(test)]
pub(crate) mod fake {
    use std::sync::Mutex;

    use crate::export::ExportError;

    pub type Printer = fn(&str) -> Result<Vec<u8>, ExportError>;

    pub static PRINTER: Mutex<Option<Printer>> = Mutex::new(None);

    /// A printer that answers `%PDF-fake` and the page it was given.
    pub fn echo(html: &str) -> Result<Vec<u8>, ExportError> {
        Ok(format!("%PDF-fake\n{html}").into_bytes())
    }

    pub fn install(printer: Printer) {
        *PRINTER.lock().unwrap_or_else(|e| e.into_inner()) = Some(printer);
    }
}

/// Whether `media_type` is PDF, ignoring case, spaces and parameters.
pub fn is_pdf_media_type(media_type: &str) -> bool {
    media_type
        .split(';')
        .next()
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case(PDF_MEDIA_TYPE))
}

#[cfg(target_os = "macos")]
use macos as system;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod unavailable {
    use std::time::Duration;

    use crate::export::{ErrorKind, ExportError};

    pub fn print_page(_: &str, _: Duration) -> Result<Vec<u8>, ExportError> {
        let message = if cfg!(windows) {
            "PDF export is not available on Windows yet."
        } else {
            "PDF export is not available on this platform yet."
        };
        Err(ExportError::new(ErrorKind::ExportFailed, message))
    }
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use unavailable as system;

#[cfg(target_os = "linux")]
use linux as system;

/// The Linux print: the `margin-webview print` helper prints the page with WebKitGTK's print
/// operation to a file, as the Mac prints with WebKit. The page loads with JavaScript off, in the
/// light theme, and only its first navigation is allowed. The helper is a process of its own
/// because WebKitGTK needs GTK, which Margin does not link. It needs a display, which Margin has.
#[cfg(target_os = "linux")]
mod linux {
    use std::io::Write as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use crate::export::page::apply_policy;
    use crate::export::{ErrorKind, ExportError};

    pub fn print_page(page: &str, timeout: Duration) -> Result<Vec<u8>, ExportError> {
        let failed = |message: String| ExportError::new(ErrorKind::ExportFailed, message);
        let policed = apply_policy(page.as_bytes(), &[]).map_err(failed)?;
        if let Some(reason) = crate::webview::unavailable_reason() {
            return Err(failed(reason));
        }
        let folder = tempfile::Builder::new()
            .prefix("margin-print-")
            .tempdir()
            .map_err(|e| {
                failed(format!(
                    "could not make a temporary folder to print in: {e}"
                ))
            })?;
        let file = folder.path().join("page.pdf");
        let log = std::fs::File::create(folder.path().join("helper.log"))
            .map_err(|e| failed(format!("could not make the print log: {e}")))?;
        let mut child = Command::new(crate::webview::helper_path())
            .arg("print")
            .arg("--out")
            .arg(&file)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .map_err(|e| failed(format!("could not start the print helper: {e}")))?;
        if let Some(mut stdin) = child.stdin.take()
            && let Err(e) = stdin.write_all(&policed)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed(format!(
                "could not give the page to the print helper: {e}"
            )));
        }
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ExportError::new(
                        ErrorKind::Timeout,
                        "the page did not finish printing in time",
                    ));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(e) => return Err(failed(format!("the print helper stopped: {e}"))),
            }
        };
        if !status.success() {
            let said =
                std::fs::read_to_string(folder.path().join("helper.log")).unwrap_or_default();
            let said = said.lines().next().unwrap_or("").trim();
            return Err(failed(format!(
                "the system could not print the page to a PDF ({status}){}{said}",
                if said.is_empty() { "" } else { ": " }
            )));
        }
        std::fs::read(&file).map_err(|e| failed(format!("the printed PDF is missing: {e}")))
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
    use std::time::Duration;

    use dispatch2::DispatchQueue;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
    use objc2::{DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSBackingStoreType,
        NSPrintHeaderAndFooter, NSPrintInfo, NSPrintJobSavingURL, NSPrintOperation, NSPrintSaveJob,
        NSPrintingPaginationMode, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{
        NSError, NSNumber, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
    };
    use objc2_web_kit::{
        WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
        WKWebView, WKWebViewConfiguration, WKWebpagePreferences,
    };

    use crate::export::page::apply_policy;
    use crate::export::{ErrorKind, ExportError};

    /// 18 mm in points.
    const MARGIN_PT: f64 = 18.0 * 72.0 / 25.4;

    /// What the main thread tells the waiting caller.
    type Done = Result<(), ExportError>;

    pub fn print_page(page: &str, timeout: Duration) -> Result<Vec<u8>, ExportError> {
        let failed = |message: String| ExportError::new(ErrorKind::ExportFailed, message);
        let policed = apply_policy(page.as_bytes(), &[]).map_err(failed)?;
        let policed = String::from_utf8(policed)
            .map_err(|_| failed("the page to print is not valid UTF-8".into()))?;
        if MainThreadMarker::new().is_some() {
            return Err(failed(
                "printing blocks its caller until the main thread has printed, so it cannot run on the main thread".into(),
            ));
        }
        let folder = tempfile::Builder::new()
            .prefix("margin-print-")
            .tempdir()
            .map_err(|e| {
                failed(format!(
                    "could not make a temporary folder to print in: {e}"
                ))
            })?;
        let file = folder.path().join("page.pdf");

        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel::<Done>();
        let target = file.clone();
        DispatchQueue::main().exec_async(move || start(id, policed, target, tx));

        let outcome = rx.recv_timeout(timeout);
        // The job's window and web view go whatever the outcome, so a page that is still loading
        // stops. The temporary folder goes when `folder` drops.
        let (done_tx, done_rx) = channel::<()>();
        DispatchQueue::main().exec_async(move || {
            finish(id);
            let _ = done_tx.send(());
        });
        // Wait for the teardown, so a print in flight cannot write into the folder after it is
        // deleted. The main thread is free here, because the print runs as a modal sheet.
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
        match outcome {
            Ok(Ok(())) => std::fs::read(&file)
                .map_err(|e| failed(format!("the printed PDF could not be read: {e}"))),
            Ok(Err(error)) => Err(error),
            Err(RecvTimeoutError::Timeout) => Err(ExportError::new(
                ErrorKind::Timeout,
                format!("the page did not finish printing within {timeout:?}"),
            )),
            Err(RecvTimeoutError::Disconnected) => Err(failed(
                "printing the page stopped before it finished".into(),
            )),
        }
    }

    /// The objects of one print, alive from the start to `finish`.
    struct Job {
        window: Retained<NSWindow>,
        web: Retained<WKWebView>,
        _delegate: Retained<Delegate>,
    }

    thread_local! {
        /// The jobs of the main thread. Their objects cannot leave it.
        static JOBS: RefCell<HashMap<u64, Job>> = RefCell::new(HashMap::new());
    }

    fn finish(id: u64) {
        let job = JOBS.with(|jobs| jobs.borrow_mut().remove(&id));
        if let Some(job) = job {
            // SAFETY: on the main thread, with the live view.
            unsafe {
                job.web.stopLoading();
                job.web.setNavigationDelegate(None);
            }
            job.window.close();
        }
    }

    struct Ivars {
        tx: Sender<Done>,
        file: PathBuf,
        /// Whether the one allowed navigation, the page itself, has been decided.
        loaded_page: Cell<bool>,
        /// Whether the print has started, so a second finish does not print twice.
        printing: Cell<bool>,
        window: RefCell<Option<Retained<NSWindow>>>,
    }

    impl Ivars {
        fn fail_load(&self, error: &NSError) {
            self.fail(format!(
                "the page failed to load: {}",
                error.localizedDescription()
            ));
        }

        fn fail(&self, message: String) {
            let _ = self
                .tx
                .send(Err(ExportError::new(ErrorKind::ExportFailed, message)));
        }
    }

    define_class!(
        /// The navigation delegate of the print view, and the delegate its print operation
        /// reports to.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "MarginPrintDelegate"]
        #[ivars = Ivars]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl WKNavigationDelegate for Delegate {
            #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
            fn decide_policy(
                &self,
                _web_view: &WKWebView,
                _action: &WKNavigationAction,
                handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
            ) {
                // The page loads once, from the load call. Any other navigation, a frame, a
                // link or a redirect, is refused.
                let first = !self.ivars().loaded_page.replace(true);
                handler.call((if first {
                    WKNavigationActionPolicy::Allow
                } else {
                    WKNavigationActionPolicy::Cancel
                },));
            }

            #[unsafe(method(webView:didFinishNavigation:))]
            fn did_finish(&self, web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
                if self.ivars().printing.replace(true) {
                    return;
                }
                self.print(web_view);
            }

            #[unsafe(method(webView:didFailNavigation:withError:))]
            fn did_fail(&self, _w: &WKWebView, _n: Option<&WKNavigation>, error: &NSError) {
                self.ivars().fail_load(error);
            }

            #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
            fn did_fail_provisional(
                &self,
                _w: &WKWebView,
                _n: Option<&WKNavigation>,
                error: &NSError,
            ) {
                self.ivars().fail_load(error);
            }

            #[unsafe(method(webViewWebContentProcessDidTerminate:))]
            fn terminated(&self, _web_view: &WKWebView) {
                self.ivars()
                    .fail("the web view's content process ended while printing".into());
            }
        }

        impl Delegate {
            #[unsafe(method(printOperationDidRun:success:contextInfo:))]
            fn did_run(&self, _op: &NSPrintOperation, success: bool, _context: *mut AnyObject) {
                let result = if success {
                    Ok(())
                } else {
                    Err(ExportError::new(
                        ErrorKind::ExportFailed,
                        "the system could not print the page to a PDF",
                    ))
                };
                let _ = self.ivars().tx.send(result);
            }
        }
    );

    impl Delegate {
        fn print(&self, web_view: &WKWebView) {
            let ivars = self.ivars();
            let Some(window) = ivars.window.borrow().clone() else {
                ivars.fail("the print window is gone".into());
                return;
            };
            // SAFETY: the main thread, with live AppKit objects.
            unsafe {
                let shared = NSPrintInfo::sharedPrintInfo();
                let copy: Option<Retained<NSPrintInfo>> = msg_send![&*shared, copy];
                let Some(info) = copy else {
                    ivars.fail("could not copy the print settings".into());
                    return;
                };
                info.setLeftMargin(MARGIN_PT);
                info.setRightMargin(MARGIN_PT);
                info.setTopMargin(MARGIN_PT);
                info.setBottomMargin(MARGIN_PT);
                info.setHorizontallyCentered(false);
                info.setVerticallyCentered(false);
                info.setHorizontalPagination(NSPrintingPaginationMode::Fit);
                info.setVerticalPagination(NSPrintingPaginationMode::Automatic);
                info.setScalingFactor(1.0);
                info.setJobDisposition(NSPrintSaveJob);
                let dictionary = info.dictionary();
                let url =
                    NSURL::fileURLWithPath(&NSString::from_str(&ivars.file.to_string_lossy()));
                dictionary.setObject_forKey(&url, ProtocolObject::from_ref(NSPrintJobSavingURL));
                dictionary.setObject_forKey(
                    &NSNumber::numberWithBool(false),
                    ProtocolObject::from_ref(NSPrintHeaderAndFooter),
                );

                let operation = web_view.printOperationWithPrintInfo(&info);
                operation.setShowsPrintPanel(false);
                operation.setShowsProgressPanel(false);
                // WebKit computes the pages from a thread of its own when the operation may spawn one,
                // and the operation hangs when it may not.
                operation.setCanSpawnSeparateThread(true);
                let paper = info.paperSize();
                if let Some(view) = operation.view() {
                    view.setFrame(NSRect::new(
                        NSPoint::new(0.0, 0.0),
                        NSSize::new(
                            paper.width - 2.0 * MARGIN_PT,
                            paper.height - 2.0 * MARGIN_PT,
                        ),
                    ));
                }
                operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                    &window,
                    Some(self),
                    Some(objc2::sel!(printOperationDidRun:success:contextInfo:)),
                    std::ptr::null_mut(),
                );
            }
        }
    }

    fn start(id: u64, page: String, file: PathBuf, tx: Sender<Done>) {
        let Some(mtm) = MainThreadMarker::new() else {
            let _ = tx.send(Err(ExportError::new(
                ErrorKind::ExportFailed,
                "printing must start on the main thread",
            )));
            return;
        };
        // SAFETY: the main thread, with objects made here and used only here.
        unsafe {
            let aqua = NSAppearance::appearanceNamed(NSAppearanceNameAqua);

            let preferences = WKWebpagePreferences::new(mtm);
            preferences.setAllowsContentJavaScript(false);
            let configuration = WKWebViewConfiguration::new(mtm);
            configuration.setDefaultWebpagePreferences(Some(&preferences));

            // A print of a view that is not in a window often comes out blank, so the view has a
            // frame and a window that is never shown, off every screen.
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(595.0, 842.0));
            let web = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                frame,
                &configuration,
            );
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(-30000.0, -30000.0), frame.size),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window.orderBack(None);
            window.setContentView(Some(&web));
            if let Some(aqua) = &aqua {
                window.setAppearance(Some(aqua));
                web.setAppearance(Some(aqua));
            }

            let delegate: Retained<Delegate> = {
                let this = Delegate::alloc(mtm).set_ivars(Ivars {
                    tx,
                    file,
                    loaded_page: Cell::new(false),
                    printing: Cell::new(false),
                    window: RefCell::new(Some(window.clone())),
                });
                msg_send![super(this), init]
            };
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            // No base URL: the page is `about:blank`, with no origin to reach.
            web.loadHTMLString_baseURL(&NSString::from_str(&page), None); // core-names: allow WebKit's own method name
            JOBS.with(|jobs| {
                jobs.borrow_mut().insert(
                    id,
                    Job {
                        window,
                        web,
                        _delegate: delegate,
                    },
                );
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_media_types_ignore_case_spaces_and_parameters() {
        assert!(is_pdf_media_type("application/pdf"));
        assert!(is_pdf_media_type(" Application/PDF ; charset=x"));
        assert!(!is_pdf_media_type("text/html"));
        assert!(!is_pdf_media_type("application/pdfx"));
    }
}
