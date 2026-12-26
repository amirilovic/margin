//! Margin › Add to applications menu…: writes the `.desktop` entry and icons of the AppImage
//! Margin runs from (`desktop_entry.rs`) and tells the person what it wrote.

use std::path::{Path, PathBuf};

use gpui::{AppContext as _, Context, PromptLevel, Window};

use crate::desktop_entry::{self, Plan, Written};
use crate::extensions::ExtensionHost;
use crate::workspace::MarginWindow;

/// What the handler needs, read from the environment: the AppImage file and its mount.
fn appimage_from_env() -> Option<(PathBuf, PathBuf)> {
    let image = PathBuf::from(std::env::var_os("APPIMAGE").filter(|v| !v.is_empty())?);
    let appdir = std::env::var_os("APPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            // <appdir>/usr/bin/margin
            let exe = std::env::current_exe().ok()?;
            Some(exe.parent()?.parent()?.parent()?.to_path_buf())
        })?;
    image.is_absolute().then_some((image, appdir))
}

impl MarginWindow {
    /// "Add to applications menu…".
    pub(in crate::workspace) fn add_to_applications_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_to_applications_menu_at(
            appimage_from_env(),
            desktop_entry::data_home(),
            desktop_entry::mime_tables(),
            window,
            cx,
        );
    }

    /// The flow of `add_to_applications_menu` for a given image, data folder and shared-mime-info
    /// tables. `image` is the AppImage file and its mount, `None` outside an AppImage.
    pub(in crate::workspace) fn add_to_applications_menu_at(
        &mut self,
        image: Option<(PathBuf, PathBuf)>,
        data_home: PathBuf,
        tables: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((appimage, appdir)) = image else {
            drop(window.prompt(
                PromptLevel::Info,
                "Margin is not running from an AppImage, so there is no entry to add.",
                None,
                &["OK"],
                cx,
            ));
            return;
        };
        let extensions: Vec<String> = ExtensionHost::file_types(cx)
            .extensions()
            .into_iter()
            .map(str::to_string)
            .collect();
        let write = cx.background_spawn(async move {
            let tables: Vec<String> = tables
                .iter()
                .filter_map(|table| std::fs::read_to_string(table).ok())
                .collect();
            let names: Vec<&str> = extensions.iter().map(String::as_str).collect();
            let mime_types = desktop_entry::mime_types(&names, &tables);
            desktop_entry::install(&Plan {
                appimage: &appimage,
                appdir: &appdir,
                data_home: &data_home,
                mime_types: &mime_types,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |_, window, cx| match result {
                Ok(written) => {
                    let (message, detail) = summary(&written);
                    drop(window.prompt(PromptLevel::Info, &message, Some(&detail), &["OK"], cx));
                }
                Err(err) => {
                    let detail = format!("{err:#}");
                    drop(window.prompt(
                        PromptLevel::Warning,
                        "Margin can't add itself to the applications menu.",
                        Some(&detail),
                        &["OK"],
                        cx,
                    ));
                }
            })
            .ok();
        })
        .detach();
    }
}

/// The result alert: a headline and what was written, with the home folder as `~`.
fn summary(written: &Written) -> (String, String) {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let shown = crate::command_install::tilde(&written.desktop_file, &home);
    let mut detail = format!("Margin wrote {shown}");
    if let Some(icon) = written
        .icons
        .first()
        .and_then(|p| p.parent()?.parent()?.parent())
    {
        detail.push_str(&format!(
            " and its icons under {}",
            crate::command_install::tilde(Path::new(icon), &home)
        ));
    }
    detail.push('.');
    if !written.database_updated {
        detail.push_str(
            "\n\nThe update-desktop-database command was not found or failed. Some desktops show the entry after the next sign-in.",
        );
    }
    ("Added Margin to the applications menu.".to_string(), detail)
}
