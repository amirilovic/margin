//! `margin-webview print`: the page on stdin, printed to a paginated PDF with WebKitGTK's print
//! operation, as the exporters need. The page loads with JavaScript off, in the light theme, and
//! only the first navigation is allowed, so it fetches nothing and runs nothing.

use std::cell::{Cell, RefCell};
use std::io::Read as _;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use gtk::prelude::*;
use webkit2gtk::{
    LoadEvent, PolicyDecisionExt, PolicyDecisionType, PrintOperation, PrintOperationExt,
    SettingsExt, WebContext, WebContextExt, WebViewExt,
};

/// 18 mm, as the Mac prints.
const MARGIN_MM: f64 = 18.0;

pub fn run(args: &[String]) -> Result<()> {
    let out = match args {
        [flag, path] if flag == "--out" => path.clone(),
        _ => return Err(anyhow!("usage: margin-webview print --out <file.pdf>")),
    };
    let mut markup = String::new();
    std::io::stdin().read_to_string(&mut markup)?;
    // The page is printed in the light theme whatever the desktop uses.
    // SAFETY: nothing else runs yet, so no other thread reads the environment.
    unsafe { std::env::set_var("GTK_THEME", "Adwaita:light") };
    gtk::init().map_err(|e| anyhow!("no display to print on: {e}"))?;

    let window = gtk::OffscreenWindow::new();
    window.set_size_request(794, 1123);
    // A context of its own, with the sandbox on before the first web process starts.
    let context = WebContext::new_ephemeral();
    context.set_sandbox_enabled(true);
    if !context.is_sandbox_enabled() {
        return Err(anyhow!("WebKit's sandbox could not be turned on"));
    }
    let web = webkit2gtk::WebView::builder().web_context(&context).build();
    if let Some(settings) = WebViewExt::settings(&web) {
        settings.set_enable_javascript(false);
        settings.set_enable_developer_extras(false);
        settings.set_print_backgrounds(true);
    }
    window.add(&web);
    window.show_all();

    let first = Rc::new(Cell::new(true));
    web.connect_decide_policy({
        let first = first.clone();
        move |_, decision, kind| {
            if matches!(
                kind,
                PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
            ) {
                if first.replace(false) && kind == PolicyDecisionType::NavigationAction {
                    decision.use_();
                } else {
                    decision.ignore();
                }
                return true;
            }
            false
        }
    });

    let outcome: Rc<RefCell<Option<Result<()>>>> = Rc::default();
    // A web process that ends before the print finished is a failed print, never a retry
    // without the sandbox.
    web.connect_web_process_terminated({
        let outcome = outcome.clone();
        move |_, reason| {
            let mut slot = outcome.borrow_mut();
            if slot.is_none() {
                *slot = Some(Err(anyhow!(
                    "the web process ended before the page was printed ({reason:?}); its sandbox may not have started"
                )));
            }
            gtk::main_quit();
        }
    });
    let started = Rc::new(Cell::new(false));
    let keep: Rc<RefCell<Option<PrintOperation>>> = Rc::default();
    web.connect_load_changed({
        let outcome = outcome.clone();
        let out = out.clone();
        move |web, event| {
            if event != LoadEvent::Finished || started.replace(true) {
                return;
            }
            match start_print(web, &out, outcome.clone()) {
                Ok(operation) => *keep.borrow_mut() = Some(operation),
                Err(err) => {
                    *outcome.borrow_mut() = Some(Err(err));
                    gtk::main_quit();
                }
            }
        }
    });
    web.load_html(&markup, None); // core-names: allow the WebKitGTK method name
    gtk::main();
    let result = outcome.borrow_mut().take();
    result.unwrap_or_else(|| Err(anyhow!("the page was never printed")))
}

fn start_print(
    web: &webkit2gtk::WebView,
    out: &str,
    outcome: Rc<RefCell<Option<Result<()>>>>,
) -> Result<PrintOperation> {
    let settings = gtk::PrintSettings::new();
    settings.set_printer("Print to File");
    settings.set("output-file-format", Some("pdf"));
    settings.set("output-uri", Some(&format!("file://{}", encode(out))));
    let setup = gtk::PageSetup::new();
    setup.set_paper_size(&gtk::PaperSize::new(None));
    setup.set_top_margin(MARGIN_MM, gtk::Unit::Mm);
    setup.set_bottom_margin(MARGIN_MM, gtk::Unit::Mm);
    setup.set_left_margin(MARGIN_MM, gtk::Unit::Mm);
    setup.set_right_margin(MARGIN_MM, gtk::Unit::Mm);
    let operation = PrintOperation::new(web);
    operation.set_print_settings(&settings);
    operation.set_page_setup(&setup);
    let failed = outcome.clone();
    operation.connect_failed(move |_, err| {
        *failed.borrow_mut() = Some(Err(anyhow!("WebKitGTK could not print the page: {err}")));
        gtk::main_quit();
    });
    let finished = outcome;
    operation.connect_finished(move |_| {
        let mut slot = finished.borrow_mut();
        if slot.is_none() {
            *slot = Some(Ok(()));
        }
        gtk::main_quit();
    });
    operation.print();
    Ok(operation)
}

/// A file path as the path part of a `file://` URL.
fn encode(path: &str) -> String {
    let mut url = String::new();
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}
