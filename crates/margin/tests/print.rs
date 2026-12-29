//! Printing a page to PDF with the system web view, through the export service and the test
//! exporter's `printed` format.
//!
//! The print needs the main thread's queue, which `cargo test`'s harness does not run, so this
//! binary has no harness: the main thread runs the AppKit run loop and a worker thread runs the
//! tests one after another, as the app's export thread does.

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {}

/// Linux: the print helper (`margin-webview print`) needs the helper binary next to the test
/// binary's `margin` build, WebKitGTK and a display. Without one of them the check says so and
/// passes, because a machine without WebKitGTK is a supported machine.
#[cfg(target_os = "linux")]
fn main() {
    use std::time::Duration;

    if std::env::var_os("MARGIN_WEBVIEW_HELPER").is_none() {
        let helper = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.parent()?.join("margin-webview")));
        match helper {
            Some(path) if path.exists() => {
                // SAFETY: no other thread runs yet.
                unsafe { std::env::set_var("MARGIN_WEBVIEW_HELPER", &path) };
            }
            _ => {
                println!("print: no margin-webview next to the tests; skipped");
                return;
            }
        }
    }
    if let Some(reason) = margin::webview::unavailable_reason() {
        println!("print: skipped, {reason}");
        return;
    }
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        println!("print: no display; skipped");
        return;
    }
    let mut page = String::from("<!doctype html><meta charset=utf-8><title>t</title><body>");
    for n in 0..120 {
        page.push_str(&format!(
            "<p style='font-size:18pt'>Line {n} of the page</p>"
        ));
    }
    let pdf = margin::export::print::print_page(&page, Duration::from_secs(120));
    let pdf = match pdf {
        Ok(pdf) => pdf,
        Err(err) => {
            eprintln!("print failed: {err:?}");
            std::process::exit(1);
        }
    };
    println!("print: {} bytes", pdf.len());
    if !pdf.starts_with(b"%PDF") {
        eprintln!("print: not a PDF");
        std::process::exit(1);
    }
    // A long page must be paginated: more than one page object besides the page tree.
    if String::from_utf8_lossy(&pdf).matches("/Type /Page").count() < 3 {
        eprintln!("print: the page was not paginated");
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
#[path = "support/exporter.rs"]
mod support;

#[cfg(target_os = "macos")]
mod mac {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::support;

    use std::ffi::c_void;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use margin::export::text::{TextProducer, Themes};
    use margin::export::{ErrorKind, ExportError, Exported, export};
    use margin::extensions::manifest::{FileEditor, load_extension};
    use support::Setup;

    const LONG: Duration = Duration::from_secs(120);

    // CoreGraphics, for reading the PDF and drawing a page into pixels.

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreate(alloc: *const c_void, bytes: *const u8, len: isize) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDataProviderCreateWithCFData(data: *const c_void) -> *mut c_void;
        fn CGDataProviderRelease(provider: *mut c_void);
        fn CGPDFDocumentCreateWithProvider(provider: *mut c_void) -> *mut c_void;
        fn CGPDFDocumentRelease(document: *mut c_void);
        fn CGPDFDocumentGetNumberOfPages(document: *mut c_void) -> usize;
        fn CGPDFDocumentGetPage(document: *mut c_void, number: usize) -> *mut c_void;
        fn CGPDFPageGetBoxRect(page: *mut c_void, kind: i32) -> Rect;
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits: usize,
            row: usize,
            space: *mut c_void,
            info: u32,
        ) -> *mut c_void;
        fn CGContextRelease(context: *mut c_void);
        fn CGContextSetRGBFillColor(context: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(context: *mut c_void, rect: Rect);
        fn CGContextTranslateCTM(context: *mut c_void, x: f64, y: f64);
        fn CGContextDrawPDFPage(context: *mut c_void, page: *mut c_void);
    }

    /// A PDF opened with CoreGraphics.
    struct Pdf {
        provider: *mut c_void,
        document: *mut c_void,
    }

    impl Pdf {
        fn open(bytes: &[u8]) -> Self {
            // SAFETY: plain CoreGraphics calls on objects made here and released in `drop`.
            unsafe {
                let data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
                let provider = CGDataProviderCreateWithCFData(data);
                CFRelease(data);
                let document = CGPDFDocumentCreateWithProvider(provider);
                assert!(!document.is_null(), "CoreGraphics could not open the PDF");
                Self { provider, document }
            }
        }

        fn pages(&self) -> usize {
            // SAFETY: the document is live.
            unsafe { CGPDFDocumentGetNumberOfPages(self.document) }
        }

        /// The media box of page `number` (from 1), in points.
        fn media_box(&self, number: usize) -> Rect {
            // SAFETY: the page belongs to the live document.
            unsafe { CGPDFPageGetBoxRect(CGPDFDocumentGetPage(self.document, number), 0) }
        }

        /// Page `number` drawn on white at one pixel per point.
        fn raster(&self, number: usize) -> Raster {
            let media = self.media_box(number);
            let (w, h) = (media.w.round() as usize, media.h.round() as usize);
            let mut data = vec![0u8; w * h * 4];
            // SAFETY: the bitmap context draws into `data`, which outlives it.
            unsafe {
                let space = CGColorSpaceCreateDeviceRGB();
                // Premultiplied last: RGBA bytes.
                let context =
                    CGBitmapContextCreate(data.as_mut_ptr().cast(), w, h, 8, w * 4, space, 1);
                assert!(!context.is_null());
                CGContextSetRGBFillColor(context, 1.0, 1.0, 1.0, 1.0);
                CGContextFillRect(
                    context,
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        w: w as f64,
                        h: h as f64,
                    },
                );
                CGContextTranslateCTM(context, -media.x, -media.y);
                CGContextDrawPDFPage(context, CGPDFDocumentGetPage(self.document, number));
                CGContextRelease(context);
                CGColorSpaceRelease(space);
            }
            Raster { w, h, data }
        }
    }

    impl Drop for Pdf {
        fn drop(&mut self) {
            // SAFETY: made in `open`.
            unsafe {
                CGPDFDocumentRelease(self.document);
                CGDataProviderRelease(self.provider);
            }
        }
    }

    /// Pixels, the top row first.
    struct Raster {
        w: usize,
        h: usize,
        data: Vec<u8>,
    }

    impl Raster {
        fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
            let at = (y * self.w + x) * 4;
            [self.data[at], self.data[at + 1], self.data[at + 2]]
        }

        fn is_white(&self, x: usize, y: usize) -> bool {
            self.pixel(x, y).iter().all(|c| *c >= 250)
        }

        /// The rectangle of the pixels that are not white: left, top, right, bottom (exclusive).
        fn content(&self) -> Option<(usize, usize, usize, usize)> {
            let (mut l, mut t, mut r, mut b) = (usize::MAX, usize::MAX, 0, 0);
            for y in 0..self.h {
                for x in 0..self.w {
                    if !self.is_white(x, y) {
                        l = l.min(x);
                        t = t.min(y);
                        r = r.max(x + 1);
                        b = b.max(y + 1);
                    }
                }
            }
            (r > l).then_some((l, t, r, b))
        }

        /// The colour of the first row of content, by the pixel in its middle.
        fn colour_at_row(&self, y: usize) -> [u8; 3] {
            self.pixel(self.w / 2, y)
        }
    }

    /// The text of a PDF, from PDFKit (loaded when asked, so the test needs no link flag).
    fn pdf_text(bytes: &[u8]) -> String {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2_foundation::{NSData, NSString};
        // SAFETY: dlopen of a system framework, then plain Objective-C calls.
        unsafe {
            unsafe extern "C" {
                fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut c_void;
            }
            dlopen(
                c"/System/Library/Frameworks/PDFKit.framework/PDFKit".as_ptr(),
                2,
            );
            let class = AnyClass::get(c"PDFDocument").expect("PDFKit has PDFDocument");
            let data = NSData::with_bytes(bytes);
            let alloc: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
            let document: Option<Retained<AnyObject>> = msg_send![alloc, initWithData: &*data];
            let document = document.expect("PDFKit could not open the PDF");
            let text: Option<Retained<NSString>> = msg_send![&*document, string];
            text.map(|t| t.to_string()).unwrap_or_default()
        }
    }

    /// The default paper size the system gives, read on the main thread.
    fn default_paper() -> (f64, f64) {
        let (tx, rx) = std::sync::mpsc::channel();
        dispatch2::DispatchQueue::main().exec_async(move || {
            let size = objc2_app_kit::NSPrintInfo::sharedPrintInfo().paperSize();
            let _ = tx.send((size.width, size.height));
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    fn isolate() {
        static CACHE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        let dir = CACHE.get_or_init(|| tempfile::tempdir().unwrap());
        margin::component::shared_with(|| Some(dir.path().join("cache")));
    }

    struct Case {
        dir: tempfile::TempDir,
        editor: FileEditor,
    }

    impl Case {
        fn new() -> Self {
            isolate();
            let extension = support::install(&Setup {
                printed: true,
                ..Setup::default()
            });
            Self {
                dir: tempfile::tempdir().unwrap(),
                editor: load_extension(&extension).unwrap().remove(0),
            }
        }

        fn producer(&self, html: &str) -> TextProducer {
            let html = html.to_string();
            TextProducer::for_editor(
                &self.editor,
                None,
                "note.xexp".into(),
                Arc::new(move || html.clone()),
                Themes::default(),
                None,
            )
            .expect("an exporter")
        }

        fn export(&self, html: &str, timeout: Duration) -> Result<Exported, ExportError> {
            export(
                &self.producer(html),
                "printed",
                &Default::default(),
                &self.dir.path().join("out.pdf"),
                false,
                timeout,
            )
        }

        /// The PDF the export wrote.
        fn print(&self, html: &str) -> Vec<u8> {
            let target = self.dir.path().join(format!("{}.pdf", rand_id()));
            let done = export(
                &self.producer(html),
                "printed",
                &Default::default(),
                &target,
                false,
                LONG,
            )
            .unwrap();
            std::fs::read(done.path).unwrap()
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(self.dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    /// The folder every temporary file of the process goes to, set in `main`.
    fn temp_root() -> PathBuf {
        PathBuf::from(std::env::var("TMPDIR").unwrap())
    }

    fn temp_names() -> Vec<String> {
        std::fs::read_dir(temp_root())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("margin-print-"))
            .collect()
    }

    const BLUE: &str =
        "print-color-adjust: exact; -webkit-print-color-adjust: exact; background: #0000ff;";

    /// A page about three screens long: a solid blue block, so its edges show the margins.
    fn long_page() -> String {
        format!(
            "<!doctype html><html><head><style>html,body{{margin:0;padding:0}}\
             .tall{{height:3000px;{BLUE}}}</style></head><body><div class=tall></div></body></html>"
        )
    }

    fn s1_pdf_pages_paper_margins_and_warnings() {
        let case = Case::new();
        let done = case.export(&long_page(), LONG).unwrap();
        assert_eq!(done.warnings, ["a printed warning"]);
        assert_eq!(done.format, "printed");
        assert_eq!(case.names(), ["out.pdf"]);
        let bytes = std::fs::read(&done.path).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert_eq!(done.bytes, bytes.len());
        let pdf = Pdf::open(&bytes);
        assert!(pdf.pages() >= 2, "{} pages", pdf.pages());

        let (paper_w, paper_h) = default_paper();
        let media = pdf.media_box(1);
        assert!(
            (media.w - paper_w).abs() < 1.5 && (media.h - paper_h).abs() < 1.5,
            "media box {media:?} against the paper {paper_w} x {paper_h}"
        );

        // The block fills the page inside 18 mm margins (51 pt), and nothing else is printed in
        // them: no header, no footer.
        let mm18 = 18.0 * 72.0 / 25.4;
        for number in 1..=pdf.pages() {
            let raster = pdf.raster(number);
            let (l, t, r, b) = raster.content().expect("content on every page");
            assert!(
                (l as f64 - mm18).abs() <= 3.0,
                "page {number}: left edge at {l}, wanted {mm18}"
            );
            assert!(
                (raster.w as f64 - r as f64 - mm18).abs() <= 3.0,
                "page {number}: right edge at {r} of {}",
                raster.w
            );
            if number == 1 {
                assert!((t as f64 - mm18).abs() <= 3.0, "top edge at {t}");
            }
            if number < pdf.pages() {
                assert!(
                    (raster.h as f64 - b as f64 - mm18).abs() <= 3.0,
                    "page {number}: bottom edge at {b} of {}",
                    raster.h
                );
            }
        }
        assert!(temp_names().is_empty(), "{:?}", temp_names());
    }

    /// Sets the application's appearance to dark (or back to the system's) on the main thread.
    fn app_dark(dark: bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        dispatch2::DispatchQueue::main().exec_async(move || {
            use objc2::MainThreadMarker;
            use objc2_app_kit::{NSAppearance, NSAppearanceNameDarkAqua, NSApplication};
            let mtm = MainThreadMarker::new().unwrap();
            let app = NSApplication::sharedApplication(mtm);
            let appearance = dark
                .then(|| NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }))
                .flatten();
            app.setAppearance(appearance.as_deref());
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    fn s2_a_page_prints_in_the_light_appearance() {
        app_dark(true);
        let result = std::panic::catch_unwind(s2_body);
        app_dark(false);
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    fn s2_body() {
        let case = Case::new();
        // The probe: a dark-only rule shows when the page sees a dark appearance.
        let dark_probe = "<!doctype html><html><head><style>\
            html,body{margin:0;print-color-adjust:exact;-webkit-print-color-adjust:exact}\
            body{background:#fff}\
            @media (prefers-color-scheme: dark){body{background:#000}}\
            </style></head><body><div style='height:300px'>x</div></body></html>";
        let raster = Pdf::open(&case.print(dark_probe)).raster(1);
        assert!(
            raster.is_white(raster.w / 2, 150),
            "{:?}",
            raster.pixel(raster.w / 2, 150)
        );
        let html = "<!doctype html><html><head><style>\
            html,body{margin:0;print-color-adjust:exact;-webkit-print-color-adjust:exact}\
            body{background:#fff;height:400px}\
            @media (prefers-color-scheme: dark){body{background:#000}}\
            </style></head><body><p>light</p></body></html>";
        let pdf = Pdf::open(&case.print(html));
        let raster = pdf.raster(1);
        // The body is white, so a dark appearance would have printed a black page.
        assert!(raster.content().is_none_or(|(l, t, r, b)| {
            // Only the text may be dark.
            (r - l) * (b - t) < raster.w * raster.h / 20
        }));
        assert!(raster.is_white(raster.w / 2, raster.h / 2));
        assert!(raster.is_white(raster.w / 2, 200));
        // A light-only rule prints, to show backgrounds do print.
        let probe = "<!doctype html><html><head><style>\
            html,body{margin:0;print-color-adjust:exact;-webkit-print-color-adjust:exact}\
            body{background:#fff}\
            @media (prefers-color-scheme: light){body{background:#00ff00}}\
            </style></head><body><div style='height:300px'>x</div></body></html>";
        let pdf = Pdf::open(&case.print(probe));
        let raster = pdf.raster(1);
        assert_eq!(raster.pixel(raster.w / 2, 150), [0, 255, 0]);
    }

    fn s3_a_page_fetches_nothing_and_runs_no_script() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let server = {
            let (requests, stop) = (requests.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    if let Ok((mut stream, _)) = listener.accept() {
                        requests.fetch_add(1, Ordering::SeqCst);
                        let mut buffer = [0u8; 512];
                        let _ = stream.read(&mut buffer);
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            })
        };
        let case = Case::new();
        let html = format!(
            "<!doctype html><html><head>\
             <link rel=stylesheet href='http://127.0.0.1:{port}/style.css'>\
             <link rel=stylesheet href='http://127.0.0.1:{port}/style2.css'>\
             <script src='http://127.0.0.1:{port}/app.js'></script></head><body>\
             <p>The page text.</p>\
             <img src='http://127.0.0.1:{port}/a.png' width=40 height=40>\
             <script>document.body.append('SCRIPT RAN')</script>\
             <iframe src='http://127.0.0.1:{port}/frame.html'></iframe>\
             <a href='http://127.0.0.1:{port}/link'>a link</a>\
             </body></html>"
        );
        let bytes = case.print(&html);
        std::thread::sleep(Duration::from_millis(300));
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 0, "the page fetched");
        let text = pdf_text(&bytes);
        assert!(text.contains("The page text."), "{text:?}");
        assert!(!text.contains("SCRIPT RAN"), "{text:?}");
    }

    /// Blocks of one colour each, `height` px tall.
    fn blocks(height: u32, colours: &[&str]) -> String {
        let mut body = String::new();
        for colour in colours {
            body.push_str(&format!("<div class=b style='background:{colour}'></div>"));
        }
        format!(
            "<!doctype html><html><head><style>html,body{{margin:0}}\
             .b{{height:{height}px;break-inside:avoid;print-color-adjust:exact;\
             -webkit-print-color-adjust:exact}}</style></head><body>{body}</body></html>"
        )
    }

    /// The colours of `palette` that fill at least five rows of the middle column of each page.
    /// Blended edge pixels match none of them.
    fn palette_per_page(pdf: &Pdf, palette: &[[u8; 3]]) -> (Vec<Vec<[u8; 3]>>, bool) {
        let mut seen = Vec::new();
        let mut gap = false;
        for number in 1..=pdf.pages() {
            let raster = pdf.raster(number);
            let mut present = Vec::new();
            for colour in palette {
                let rows = (0..raster.h)
                    .filter(|y| {
                        let p = raster.colour_at_row(*y);
                        (0..3).all(|i| p[i].abs_diff(colour[i]) <= 3)
                    })
                    .count();
                if rows >= 5 {
                    present.push(*colour);
                }
            }
            if let Some((_, _, _, b)) = raster.content()
                && (raster.h as f64 - b as f64) > 18.0 * 72.0 / 25.4 + 20.0
            {
                gap = true;
            }
            seen.push(present);
        }
        (seen, gap)
    }

    const PALETTE: [[u8; 3]; 7] = [
        [255, 0, 0],
        [0, 170, 0],
        [0, 0, 255],
        [255, 136, 0],
        [170, 0, 170],
        [0, 170, 170],
        [136, 136, 0],
    ];
    const PALETTE_CSS: [&str; 7] = [
        "#ff0000", "#00aa00", "#0000ff", "#ff8800", "#aa00aa", "#00aaaa", "#888800",
    ];

    /// Whether every colour is on exactly one page, and some page ends early.
    fn blocks_whole(pdf: &Pdf) -> (bool, Vec<Vec<[u8; 3]>>) {
        let (seen, gap) = palette_per_page(pdf, &PALETTE);
        let all: Vec<[u8; 3]> = seen.iter().flatten().copied().collect();
        let mut unique = all.clone();
        unique.sort();
        unique.dedup();
        (
            gap && all.len() == unique.len() && unique.len() == PALETTE.len(),
            seen,
        )
    }

    fn s4_a_block_that_would_straddle_a_break_moves_to_the_next_page() {
        let case = Case::new();
        // 400 px blocks: two fit on a page, the third would straddle.
        let pdf = Pdf::open(&case.print(&blocks(400, &PALETTE_CSS)));
        assert!(pdf.pages() >= 3, "{} pages", pdf.pages());
        let (whole, seen) = blocks_whole(&pdf);
        assert!(whole, "a block is cut, or no page ends early: {seen:?}");
    }

    /// Whether WebKit keeps the rows of a table whole with `break-inside: avoid` on `<tr>`, and
    /// with a block in each cell. The result goes to the PR and `EXTENSIONS.md`.
    fn table_rows_whole(wrapper: bool) -> bool {
        let case = Case::new();
        let mut rows = String::new();
        for colour in PALETTE_CSS {
            let cell = if wrapper {
                format!(
                    "<td><div style='height:400px;break-inside:avoid;background:{colour}'></div></td>"
                )
            } else {
                format!("<td style='height:400px;background:{colour}'></td>")
            };
            rows.push_str(&format!("<tr style='break-inside:avoid'>{cell}</tr>"));
        }
        let html = format!(
            "<!doctype html><html><head><style>html,body{{margin:0}}\
             table{{border-collapse:collapse;width:100%}}td{{padding:0;\
             print-color-adjust:exact;-webkit-print-color-adjust:exact}}\
             div{{print-color-adjust:exact;-webkit-print-color-adjust:exact}}\
             </style></head><body><table>{rows}</table></body></html>"
        );
        let pdf = Pdf::open(&case.print(&html));
        let (whole, seen) = blocks_whole(&pdf);
        eprintln!(
            "table rows (wrapper: {wrapper}): pages {}, whole {whole}, {seen:?}",
            pdf.pages()
        );
        whole
    }

    fn s4_table_rows_are_reported() {
        let plain = table_rows_whole(false);
        let wrapped = table_rows_whole(true);
        eprintln!(
            "TABLE: rows whole with break-inside on tr: {plain}; with a block in each cell: {wrapped}"
        );
        assert!(
            wrapped,
            "a block in each cell does not keep a table row whole"
        );
    }

    fn s5_failures_leave_nothing_behind() {
        let case = Case::new();
        // A format whose media type is not PDF.
        let mut editor = case.editor.clone();
        for format in &mut editor.exports {
            if format.id == "printed" {
                format.media_type = "text/plain".into();
            }
        }
        let html = "<p>x</p>".to_string();
        let producer = TextProducer::for_editor(
            &editor,
            None,
            "note.xexp".into(),
            Arc::new(move || html.clone()),
            Themes::default(),
            None,
        )
        .unwrap();
        let target = case.dir.path().join("wrong.pdf");
        let err = export(
            &producer,
            "printed",
            &Default::default(),
            &target,
            false,
            LONG,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::ExportFailed, "{err}");
        assert!(err.message.contains("application/pdf"), "{err}");
        assert!(case.names().is_empty(), "{:?}", case.names());
        assert!(temp_names().is_empty());

        // A page that does not finish before the deadline.
        let err = case
            .export(&long_page(), Duration::from_millis(1))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
        assert!(case.names().is_empty(), "{:?}", case.names());
        std::thread::sleep(Duration::from_millis(500));
        assert!(case.names().is_empty(), "{:?}", case.names());
        assert!(temp_names().is_empty(), "{:?}", temp_names());

        // The next print still works after one that timed out.
        let bytes = case.print(&long_page());
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(temp_names().is_empty());

        // An existing target is refused before anything prints, and keeps its bytes.
        case.export(&long_page(), LONG).unwrap();
        let before = std::fs::read(case.dir.path().join("out.pdf")).unwrap();
        let err = case.export(&long_page(), LONG).unwrap_err();
        assert_eq!(
            std::fs::read(case.dir.path().join("out.pdf")).unwrap(),
            before
        );
        assert_eq!(err.kind, ErrorKind::FileExists);
        assert!(case.names().iter().all(|n| n.ends_with(".pdf")));
        assert!(temp_names().is_empty(), "{:?}", temp_names());
    }

    fn s6_the_first_print_does_not_need_the_window() {
        // Printing twice in a row from the same process reuses nothing and leaves no windows.
        let case = Case::new();
        for _ in 0..2 {
            let name = case.dir.path().join(format!("{}.pdf", rand_id()));
            export(
                &case.producer(&long_page()),
                "printed",
                &Default::default(),
                &name,
                false,
                LONG,
            )
            .unwrap();
        }
        assert!(temp_names().is_empty());
    }

    fn rand_id() -> usize {
        static N: AtomicUsize = AtomicUsize::new(0);
        N.fetch_add(1, Ordering::SeqCst)
    }

    pub fn main() {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

        let temp = tempfile::tempdir().unwrap();
        // SAFETY: nothing else runs yet.
        unsafe { std::env::set_var("TMPDIR", temp.path()) };
        let mtm = MainThreadMarker::new().expect("main runs on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        let only: Option<String> = std::env::args().nth(1);
        let tests: Vec<(&str, fn())> = vec![
            ("s1", s1_pdf_pages_paper_margins_and_warnings),
            ("s2", s2_a_page_prints_in_the_light_appearance),
            ("s3", s3_a_page_fetches_nothing_and_runs_no_script),
            (
                "s4",
                s4_a_block_that_would_straddle_a_break_moves_to_the_next_page,
            ),
            ("s4t", s4_table_rows_are_reported),
            ("s5", s5_failures_leave_nothing_behind),
            ("s6", s6_the_first_print_does_not_need_the_window),
        ];
        let done = Arc::new(AtomicBool::new(false));
        let worker = {
            let done = done.clone();
            std::thread::spawn(move || {
                let mut failed = 0;
                for (name, test) in tests {
                    if only.as_deref().is_some_and(|o| o != name) {
                        continue;
                    }
                    let result = std::panic::catch_unwind(test);
                    match result {
                        Ok(()) => eprintln!("test {name} ... ok"),
                        Err(_) => {
                            failed += 1;
                            eprintln!("test {name} ... FAILED");
                        }
                    }
                }
                done.store(true, Ordering::SeqCst);
                failed
            })
        };
        // The main thread runs its queue until the tests end.
        unsafe extern "C" {
            fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, returns: u8) -> i32;
            static kCFRunLoopDefaultMode: *const c_void;
        }
        while !done.load(Ordering::SeqCst) {
            // SAFETY: the default mode constant and a short run of the main loop.
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 0) };
        }
        let failed = worker.join().unwrap_or(1);
        drop(temp);
        std::process::exit(if failed == 0 { 0 } else { 1 });
    }
}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}
