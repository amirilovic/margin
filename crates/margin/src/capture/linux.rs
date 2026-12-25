//! Capture steps that only the macOS platform layer can do. On Linux they report that.

use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{AnyWindowHandle, AsyncApp};

/// The zoom the window runs at.
pub fn window_zoom(window: &gpui::Window) -> f32 {
    crate::zoom::window_zoom(window)
}

/// `sheetok`, `sheetcancel`, `nsclick` and `nsdrag` go through AppKit and have no Linux form.
pub async fn native_step(
    verb: &str,
    _arg: &str,
    _window: AnyWindowHandle,
    _cx: &mut AsyncApp,
) -> Result<()> {
    Err(anyhow!("{verb} is a macOS-only capture step"))
}

/// Saves a PNG of the whole display to `path` with `grim` (Wayland) or `import` (X11, from
/// ImageMagick). The sessions of `scripts/linux/session.sh` have both.
pub async fn screenshot(path: &str, cx: &mut AsyncApp) -> Result<()> {
    let path = path.to_string();
    let path_for_tree = path.clone();
    let output = cx
        .background_executor()
        .spawn(async move {
            let mut command = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                let mut command = std::process::Command::new("grim");
                command.arg(&path);
                command
            } else {
                let mut command = std::process::Command::new("import");
                command.args(["-window", "root"]).arg(&path);
                command
            };
            command.output()
        })
        .await
        .context("starting the screenshot tool (grim or import)")?;
    // On X11, list the windows next to the picture, so a black picture can be told from a
    // window that never mapped.
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        let tree = std::process::Command::new("xwininfo")
            .args(["-root", "-tree"])
            .output();
        if let Ok(tree) = tree {
            let _ = std::fs::write(format!("{path_for_tree}.windows.txt"), tree.stdout);
        }
    }
    if !output.status.success() {
        bail!(
            "the screenshot tool failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}
