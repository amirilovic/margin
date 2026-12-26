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
                drop(crate::alert::prompt(
                    window,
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
                    drop(crate::alert::prompt(
                        window,
                        PromptLevel::Warning,
                        "Margin can't install the command.",
                        Some(&detail),
                        &["OK"],
                        cx,
                    ));
                }
                Existing::Foreign(what) => {
                    let message = format!("{shown} is {}. Replace it?", what.describe());
                    let rx = crate::alert::prompt(
                        window,
                        PromptLevel::Warning,
                        &message,
                        Some(
                            "Margin did not put it there. Replace removes it and links margin to this app.",
                        ),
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
                Ok(
                    installed @ (Installed::Created | Installed::Repaired | Installed::Unchanged),
                ) => headline(&installed, &shown),
                Ok(Installed::Refused(_)) => {
                    drop(crate::alert::prompt(
                        window,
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
                    drop(crate::alert::prompt(
                        window,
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
                    let rx = crate::alert::prompt(
                        window,
                        PromptLevel::Info,
                        &headline,
                        detail,
                        buttons,
                        cx,
                    );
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

    /// The result alert's headline.
    pub(in crate::workspace) fn headline(installed: &Installed, shown: &str) -> String {
        match installed {
            Installed::Created => format!("Installed the margin command at {shown}."),
            Installed::Repaired => format!("Pointed the margin command at {shown} to this app."),
            Installed::Unchanged => format!("The margin command is already set up at {shown}."),
            Installed::Refused(_) => format!("{shown} changed while Margin was asking."),
        }
    }

    fn home() -> PathBuf {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
    }
}

#[cfg(all(unix, test))]
#[allow(clippy::unwrap_used, clippy::panic)]
mod alert_tests {
    use super::imp::headline;
    use crate::alert::{DETAIL_EM, MESSAGE_EM, break_long_words, widest_line, widest_word, wrap};
    use crate::command_install::{Foreign, Installed};

    #[test]
    fn the_result_headlines_fit_the_box_with_a_long_path() {
        for shown in [
            "~/.local/bin/margin",
            "/home/averyveryverylongusername/.local/bin/margin",
        ] {
            for installed in [
                Installed::Created,
                Installed::Repaired,
                Installed::Unchanged,
            ] {
                let text = break_long_words(&headline(&installed, shown), MESSAGE_EM);
                assert!(widest_word(&text) <= MESSAGE_EM, "{text}");
                assert!(text.contains("margin"), "{text}");
            }
        }
    }

    #[test]
    fn the_replace_question_fits_the_box_with_a_long_link_target() {
        let target = std::path::PathBuf::from(
            "/home/averyveryverylongusername/Downloads/Margin-0.1.0-linux-x64.AppImage",
        );
        let message = format!(
            "{} is {}. Replace it?",
            "/home/averyveryverylongusername/.local/bin/margin",
            Foreign::Link(target).describe()
        );
        let text = break_long_words(&message, MESSAGE_EM);
        assert!(widest_word(&text) <= MESSAGE_EM, "{text}");
        let folder = wrap(
            "~/.local/bin/margin is a folder. Margin never removes a folder, so move it away and choose this again.",
            DETAIL_EM,
        );
        assert!(widest_line(&folder) <= DETAIL_EM, "{folder}");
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
