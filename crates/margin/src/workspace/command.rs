//! Margin › Install margin command…: links `margin` into `~/.local/bin` (`command_install.rs`)
//! to the app, or on Linux to the AppImage, and tells the person what happened and, when the folder is not on their PATH, what to add.

#[cfg(unix)]
mod imp {
    use std::path::{Path, PathBuf};

    use gpui::{AppContext as _, ClipboardItem, Context, PromptLevel, Window};

    use crate::command_install::{
        self as install, Existing, Installed, Shell, bin_dir, command_target, path_note, tilde,
    };
    use crate::workspace::MarginWindow;

    /// The login shell's PATH. A parameter so tests need not start a shell.
    pub(in crate::workspace) type ReadPath = fn() -> Option<String>;

    impl MarginWindow {
        /// "Install margin command…".
        pub(in crate::workspace) fn install_command(
            &mut self,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let running = std::env::current_exe().and_then(std::fs::canonicalize).ok();
            let exe = command_target(std::env::var_os("APPIMAGE").as_deref(), running);
            self.install_command_at(
                exe,
                bin_dir(),
                crate::shell_env::login_shell_path,
                window,
                cx,
            );
        }

        /// The flow of `install_command` for a given file to link and folder. `exe` is `None`
        /// when there is none: Margin cannot find its own binary, or on a Mac it is not in an app.
        pub(in crate::workspace) fn install_command_at(
            &mut self,
            exe: Option<PathBuf>,
            dir: PathBuf,
            read_path: ReadPath,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let Some(exe) = exe else {
                drop(window.prompt(
                    PromptLevel::Info,
                    "Margin is not running from its app, so there is no command to install.",
                    None,
                    &["OK"],
                    cx,
                ));
                return;
            };
            let home = home();
            let shown = tilde(&dir.join("margin"), &home);
            match install::inspect(&dir, &exe) {
                Existing::Folder => {
                    let detail = format!(
                        "{shown} is a folder. Margin never removes a folder, so move it away and choose this again."
                    );
                    drop(window.prompt(
                        PromptLevel::Warning,
                        "Margin can't install the command.",
                        Some(&detail),
                        &["OK"],
                        cx,
                    ));
                }
                Existing::Foreign(what) => {
                    let message = format!("{shown} is {}. Replace it?", what.describe());
                    let rx = window.prompt(
                        PromptLevel::Warning,
                        &message,
                        Some("Margin did not put it there. Replace removes it and links margin to this app."),
                        &["Replace", "Cancel"],
                        cx,
                    );
                    cx.spawn_in(window, async move |this, cx| {
                        if rx.await.ok() != Some(0) {
                            return;
                        }
                        this.update_in(cx, |this, window, cx| {
                            this.run_install(&dir, &exe, true, read_path, window, cx)
                        })
                        .ok();
                    })
                    .detach();
                }
                Existing::Missing | Existing::Ours { .. } => {
                    self.run_install(&dir, &exe, false, read_path, window, cx)
                }
            }
        }

        fn run_install(
            &mut self,
            dir: &Path,
            exe: &Path,
            replace: bool,
            read_path: ReadPath,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let home = home();
            let shown = tilde(&dir.join("margin"), &home);
            let headline = match install::install(dir, exe, replace) {
                Ok(Installed::Created) => format!("Installed the margin command at {shown}."),
                Ok(Installed::Repaired) => {
                    format!("Pointed the margin command at {shown} to this app.")
                }
                Ok(Installed::Unchanged) => {
                    format!("The margin command is already set up at {shown}.")
                }
                Ok(Installed::Refused(_)) => {
                    drop(window.prompt(
                        PromptLevel::Warning,
                        "Margin can't install the command.",
                        Some(&format!(
                            "{shown} changed while Margin was asking. Choose this again."
                        )),
                        &["OK"],
                        cx,
                    ));
                    return;
                }
                Err(err) => {
                    let detail = format!("{err:#}");
                    drop(window.prompt(
                        PromptLevel::Warning,
                        "Margin can't install the command.",
                        Some(&detail),
                        &["OK"],
                        cx,
                    ));
                    return;
                }
            };
            // Reading the login shell's PATH can take seconds, so it runs off the UI thread and
            // the alert shows when it returns.
            let dir = dir.to_path_buf();
            let read = cx.background_spawn(async move { read_path() });
            cx.spawn_in(window, async move |this, cx| {
                let path = read.await;
                let shell = Shell::from_path(&crate::shell_env::login_shell());
                let note = path_note(path.as_deref(), &dir, shell, &home);
                this.update_in(cx, |_, window, cx| {
                    let detail = note.as_ref().map(|(text, _)| text.as_str());
                    let buttons: &[&str] = if note.is_some() {
                        &["Copy line", "OK"]
                    } else {
                        &["OK"]
                    };
                    let rx = window.prompt(PromptLevel::Info, &headline, detail, buttons, cx);
                    let Some((_, line)) = note else { return };
                    cx.spawn(async move |_, cx| {
                        if rx.await.ok() == Some(0) {
                            cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(line)));
                        }
                    })
                    .detach();
                })
                .ok();
            })
            .detach();
        }
    }

    fn home() -> PathBuf {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
    }
}

#[cfg(not(unix))]
use super::MarginWindow;
#[cfg(not(unix))]
use gpui::{Context, Window};

#[cfg(not(unix))]
impl MarginWindow {
    /// The menu item exists on macOS and Linux only.
    pub(super) fn install_command(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}
}
