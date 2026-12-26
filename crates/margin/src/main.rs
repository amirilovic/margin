//! Margin: an editor for any file type where each file has its own chat.

// A Windows release build is a window app with no console, so its log goes to a file (see
// `StderrLogger`). The capture build keeps the console, because its evidence comes from it.
#![cfg_attr(all(windows, not(feature = "capture")), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use gpui_component::Root;

use margin_control::app_args::AppArgs;

use margin::agents::Settings;
use margin::agents::{AgentHub, SHIM_ARG};
use margin::workspace::{self, MarginWindow, Quit};
use margin::{ipc, menus, session, shell_env, theme};

/// Logs to stderr and, where Margin has no console (Windows), to `margin.log` in the support
/// folder, which each start replaces.
struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let ms = START.get_or_init(Instant::now).elapsed().as_millis();
            let line = format!(
                "{ms:>6} ms {} {}: {}",
                record.level(),
                record.target(),
                record.args()
            );
            eprintln!("{line}");
            if let Some(file) = LOG_FILE.get()
                && let Ok(mut file) = file.lock()
            {
                use std::io::Write as _;
                let _ = writeln!(file, "{line}");
            }
        }
    }

    fn flush(&self) {}
}

static LOGGER: StderrLogger = StderrLogger;
static START: OnceLock<Instant> = OnceLock::new();
static LOG_FILE: OnceLock<std::sync::Mutex<std::fs::File>> = OnceLock::new();

/// Turns a `file://` URL from an open-document event into a path.
fn path_from_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

/// `margin mcp-shim [socket]`: the stdio shim an agent starts to reach the
/// MCP server of one file's chat. Agents run it; people never need to.
fn run_mcp_shim(socket: Option<std::ffi::OsString>) -> std::process::ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("margin {SHIM_ARG}: {err}");
            return std::process::ExitCode::FAILURE;
        }
    };
    match runtime.block_on(margin_agent::mcp::run_shim_from_env(
        socket.as_deref().map(std::path::Path::new),
    )) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("margin {SHIM_ARG}: {err:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn main() -> std::process::ExitCode {
    // Started through the `margin` link from Install margin command…: hand over to the real binary.
    #[cfg(unix)]
    if let Some(code) = margin::launch::resolve_link() {
        return code;
    }
    // `margin open|list|read|schema ...` is the command line for a running Margin.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|first| margin_control::cli::is_command(&first))
    {
        return std::process::ExitCode::from(margin_control::cli::run(
            std::env::args_os().skip(1).collect(),
        ));
    }
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(first) if first == SHIM_ARG => return run_mcp_shim(args.next()),
        // The installer of an update, started from the new app's binary. It never starts GPUI.
        Some(first) if first == margin::update::apply::APPLY_ARG => {
            return margin::update::run_helper(&args.collect::<Vec<_>>());
        }
        _ => {}
    }
    // Help, version and a bad option end here, before the log, the panic hook and the shell
    // import, so they write nothing and start nothing.
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let (background, paths) = match margin_control::app_args::classify(&args) {
        AppArgs::Help => {
            return std::process::ExitCode::from(margin_control::cli::run(vec!["--help".into()]));
        }
        AppArgs::Version => {
            return std::process::ExitCode::from(margin_control::cli::run(vec![
                "--version".into(),
            ]));
        }
        AppArgs::UnknownOption(option) => {
            eprintln!("margin: unknown option '{option}'. Run margin --help to see the commands.");
            return std::process::ExitCode::from(2);
        }
        AppArgs::Start { background, paths } => (background, paths),
    };
    START.get_or_init(Instant::now);
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
    margin::panic_log::install(&session::support_dir());
    // Started from Finder, Margin has launchd's short PATH and would find no agents. No other
    // thread runs yet, which setting the environment needs.
    if !shell_env::started_from_terminal() {
        shell_env::import_login_shell_env();
    }

    // Started by the CLI for a command: `background` means no focus, and Margin does not become
    // the front app.
    let cwd = std::env::current_dir().unwrap_or_default();
    let paths: Vec<PathBuf> = paths.into_iter().map(|arg| cwd.join(arg)).collect();
    let support_dir = session::support_dir();
    if let Some(path) = session::log_path(&support_dir)
        && std::fs::create_dir_all(&support_dir).is_ok()
        && let Ok(file) = std::fs::File::create(&path)
    {
        let _ = LOG_FILE.set(std::sync::Mutex::new(file));
    }

    // Hand the files to a running Margin when there is one.
    if background {
        // A running Margin stays as it is: sending it nothing must not bring it to the front.
        if ipc::is_running(&support_dir) {
            return std::process::ExitCode::SUCCESS;
        }
    } else {
        match ipc::send_to_running(&support_dir, &paths) {
            Ok(true) => return std::process::ExitCode::SUCCESS,
            Ok(false) => {}
            Err(err) => {
                log::warn!("a running Margin did not answer, starting a new one: {err:#}")
            }
        }
    }

    let (open_tx, open_rx) = futures::channel::mpsc::unbounded::<Vec<PathBuf>>();
    if let Err(err) = ipc::listen(&support_dir, open_tx.clone()) {
        log::warn!("single-instance socket is off: {err:#}");
    }

    let mut control_rx = match margin::control::start(&support_dir) {
        Ok(rx) => Some(rx),
        Err(err) => {
            log::warn!("the control socket is off: {err}");
            None
        }
    };

    let app = gpui_platform::application().with_assets(margin::assets::Assets);
    let url_tx = open_tx;
    app.on_open_urls(move |urls| {
        let paths: Vec<PathBuf> = urls.iter().filter_map(|u| path_from_file_url(u)).collect();
        if !paths.is_empty() {
            let _ = url_tx.unbounded_send(paths);
        }
    });

    let catalog_urls = Settings::load(&support_dir).catalog_urls();
    let extensions_dir = support_dir.clone();
    let settings_dir = support_dir.clone();
    let hub = AgentHub::own_shim().and_then(|shim| AgentHub::new(&support_dir, shim));
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        margin::settings::init(&settings_dir, cx);
        match hub {
            Ok(hub) => {
                // Pi setup needs a pseudo-terminal for its sign-in, so Windows does not offer it.
                #[cfg(unix)]
                margin::pi_setup::PiSetup::init(&support_dir, hub.shim(), cx);
                hub.install(cx);
            }
            Err(err) => log::error!("agents are off: {err:#}"),
        }
        theme::apply_for_window(cx.window_appearance(), cx);
        margin::extensions::ExtensionHost::init(&extensions_dir, &catalog_urls, cx);
        margin::update::Updates::install(cx);
        workspace::bind_keys(cx);
        menus::bind_keys(cx);
        menus::register_global_actions(cx);
        cx.on_action(|_: &Quit, cx| workspace::quit_app(cx));
        // The window sets the menus again whenever its tabs or recent files change.
        cx.set_menus(menus::app_menus(&menus::MenuState::default()));

        // Before the window opens, so its first frame is drawn at the saved zoom.
        margin::zoom::Zoom::init(&support_dir, cx);
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(margin::chrome::titlebar_options()),
            window_min_size: Some(size(px(720.), px(480.))),
            // The tabs sit in the title bar, so the window must not move when a tab is dragged: Margin
            // moves it from its own empty title bar areas (`window_drag_area`) where the platform
            // leaves that to the app.
            app_owns_titlebar_drag: margin::chrome::APP_OWNS_TITLEBAR_DRAG,
            focus: !background,
            // Margin draws the frame itself, as on Windows.
            #[cfg(target_os = "linux")]
            window_decorations: Some(margin::chrome::DECORATIONS),
            // Matches StartupWMClass in the AppImage's margin.desktop, so a desktop ties the
            // window to the entry and its icon.
            #[cfg(target_os = "linux")]
            app_id: Some(margin::desktop_entry::APP_ID.to_string()),
            ..Default::default()
        };
        let window = cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| MarginWindow::new(support_dir, paths, open_rx, window, cx));
            if let Some(requests) = control_rx.take() {
                view.update(cx, |this, cx| this.attach_control(requests, window, cx));
            }
            #[cfg(feature = "capture")]
            if let Ok(steps) = std::env::var("MARGIN_CAPTURE") {
                margin::capture::start(steps, view.downgrade(), window.window_handle(), cx);
            }
            cx.new(|cx| Root::new(view, window, cx))
        });
        let started_in = settings_dir.clone();
        cx.spawn(async move |cx| {
            match window.await {
                // The new version's window is open: tell the update helper, and remove what the
                // update left behind.
                Ok(_) => {
                    cx.background_executor()
                        .spawn(async move { margin::update::started(&started_in) })
                        .await
                }
                Err(err) => log::error!("cannot open the Margin window: {err:#}"),
            }
        })
        .detach();
        if !background {
            cx.activate(true);
        }
    });
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_urls() {
        assert_eq!(
            path_from_file_url("file:///Users/me/My%20Notes/a.md"),
            Some(PathBuf::from("/Users/me/My Notes/a.md"))
        );
        assert_eq!(
            path_from_file_url("file://localhost/tmp/b.rs"),
            Some(PathBuf::from("/tmp/b.rs"))
        );
        assert_eq!(path_from_file_url("https://example.com"), None);
    }
}
