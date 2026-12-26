//! `margin-webview`, the web view helper (see the docs of `margin-webview-protocol`).
//!
//! - `margin-webview --sock <fd> --mem <fd>` serves one page to Margin.
//! - `margin-webview probe` prints `webkit <version>` and a `sandbox` line. It exits 0 when WebKitGTK
//!   loads and its sandbox can start, 3 when WebKitGTK is too old and 4 when the sandbox cannot start.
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
mod sandbox;

/// Set when the environment had `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS` and `main` removed it.
#[cfg(target_os = "linux")]
static IGNORED_DANGEROUS: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// The variable that makes WebKit run its web processes without the sandbox. No mode of this
/// program honours it.
#[cfg(target_os = "linux")]
const DANGEROUS: &str = "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS";

#[cfg(target_os = "linux")]
fn main() {
    if std::env::var_os(DANGEROUS).is_some() {
        // SAFETY: nothing else runs yet, so no other thread reads the environment. This happens
        // before GTK and WebKit start, so the variable never reaches them or their children.
        unsafe { std::env::remove_var(DANGEROUS) };
        let _ = IGNORED_DANGEROUS.set(());
        // The serving helper logs this through its socket, so one line reaches Margin's log.
        let serving = std::env::args().nth(1).as_deref() == Some("--sock");
        if !serving {
            eprintln!(
                "margin-webview: ignored {DANGEROUS}: the page always runs in WebKit's sandbox"
            );
        }
    }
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
