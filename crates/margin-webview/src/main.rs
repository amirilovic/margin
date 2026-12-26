//! `margin-webview`, the web view helper (see the docs of `margin-webview-protocol`).
//!
//! - `margin-webview --sock <fd> --mem <fd>` serves one page to Margin.
//! - `margin-webview probe` prints `webkit <version>` and exits 0 when WebKitGTK loads.
//! - `margin-webview print --out <pdf>` prints the page markup on stdin to a paginated PDF.
//!
//! macOS and Windows have no use for it: it is a stub there.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("margin-webview runs on Linux only");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
mod helper;
#[cfg(target_os = "linux")]
mod print;

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("probe") => helper::probe(),
        Some("print") => print::run(&args[1..]),
        _ => helper::run(&args),
    };
    if let Err(err) = result {
        eprintln!("margin-webview: {err:#}");
        std::process::exit(1);
    }
}
