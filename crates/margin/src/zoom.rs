//! Window zoom: ⌘+ and ⌘− scale everything in the window, as zooming a page in Chrome does.
//!
//! The zoom is one level for the app, saved under `zoom` in `settings.json`. The vendored macOS
//! platform layer does the scaling (`vendor/gpui_platform_macos/src/zoom.rs`): GPUI sees a larger
//! scale factor and a smaller window, so every `px()` size, font and hit test scales together and
//! the drawable keeps the display's resolution. Extension editors get the zoomed scale factor
//! through the editor protocol, so they scale too.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{App, BorrowAppContext as _, Global, Task, Window};

/// The levels ⌘+ and ⌘− step through, in percent, as Chrome's.
pub const LEVELS: [u32; 11] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];

/// How long the title bar shows the new level after a change.
pub const INDICATOR: Duration = Duration::from_millis(1500);

/// The key in `settings.json`.
const KEY: &str = "zoom";

/// The next level up from `percent`, or the largest.
pub fn zoom_in(percent: u32) -> u32 {
    LEVELS
        .iter()
        .copied()
        .find(|&l| l > percent)
        .unwrap_or(LEVELS[LEVELS.len() - 1])
}

/// The next level down from `percent`, or the smallest.
pub fn zoom_out(percent: u32) -> u32 {
    LEVELS
        .iter()
        .rev()
        .copied()
        .find(|&l| l < percent)
        .unwrap_or(LEVELS[0])
}

/// The level nearest to `percent`.
fn nearest(percent: f64) -> u32 {
    LEVELS
        .iter()
        .copied()
        .min_by(|a, b| {
            (f64::from(*a) - percent)
                .abs()
                .total_cmp(&(f64::from(*b) - percent).abs())
        })
        .unwrap_or(100)
}

fn settings_path(dir: &Path) -> PathBuf {
    // core-names: allow the core's own data file names
    dir.join("settings.json")
    // core-names: end
}

/// The saved level: 100 when the file or the key is missing or not a number.
pub fn load(dir: &Path) -> u32 {
    std::fs::read(settings_path(dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|v| v.get(KEY)?.as_f64())
        .filter(|p| p.is_finite())
        .map_or(100, nearest)
}

/// Saves the level under its own key, keeping every other key in the file.
pub fn save(dir: &Path, percent: u32) -> Result<()> {
    let path = settings_path(dir);
    // A file that is there but not a JSON object (a hand edit gone wrong) is left alone rather
    // than replaced, so the person's other settings survive.
    let mut settings = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .filter(serde_json::Value::is_object)
            .with_context(|| format!("{} is not a JSON object; not saving", path.display()))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
    };
    settings[KEY] = percent.into();
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    margin_agent::data_dir::write_atomic(&path, &serde_json::to_vec_pretty(&settings)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// The app's zoom level and the indicator's state.
pub struct Zoom {
    percent: u32,
    dir: PathBuf,
    /// The title bar shows the level while this is set.
    showing: bool,
    _hide: Option<Task<()>>,
}

impl Global for Zoom {}

impl Zoom {
    /// Reads the saved level and makes it the level windows open with. Call before opening
    /// windows, so the first frame is drawn at the saved level.
    pub fn init(dir: &Path, cx: &mut App) {
        let percent = load(dir);
        set_default(percent);
        cx.set_global(Zoom {
            percent,
            dir: dir.to_path_buf(),
            showing: false,
            _hide: None,
        });
    }

    /// The current level in percent; 100 before [`Zoom::init`].
    pub fn percent(cx: &App) -> u32 {
        cx.try_global::<Zoom>().map_or(100, |z| z.percent)
    }

    /// Whether the title bar should show the level now.
    pub fn showing(cx: &App) -> bool {
        cx.try_global::<Zoom>().is_some_and(|z| z.showing)
    }

    /// Sets the level, saves it, shows it briefly and lets the windows apply it as they render.
    pub fn set(percent: u32, cx: &mut App) {
        let percent = nearest(f64::from(percent));
        set_default(percent);
        let hide = cx.spawn(async move |cx| {
            cx.background_executor().timer(INDICATOR).await;
            cx.update(|cx| {
                if let Some(zoom) = cx.try_global::<Zoom>()
                    && zoom.showing
                {
                    cx.update_global::<Zoom, _>(|z, _| z.showing = false);
                    cx.refresh_windows();
                }
            });
        });
        let dir = match cx.try_global::<Zoom>() {
            Some(zoom) => zoom.dir.clone(),
            None => return,
        };
        cx.set_global(Zoom {
            percent,
            dir: dir.clone(),
            showing: true,
            _hide: Some(hide),
        });
        if let Err(err) = save(&dir, percent) {
            log::warn!("cannot save the zoom level: {err:#}");
        }
        cx.refresh_windows();
    }
}

fn set_default(percent: u32) {
    #[cfg(target_os = "macos")]
    gpui_platform_macos::set_default_zoom(percent as f32 / 100.0);
    #[cfg(windows)]
    gpui_platform_windows::set_default_zoom(percent as f32 / 100.0);
    #[cfg(target_os = "linux")]
    gpui_platform_linux::set_default_zoom(percent as f32 / 100.0);
}

/// Applies the app's level to `window`, or 100% when `actual` is set (a presentation fills the
/// display at its real resolution). Cheap when nothing changed, so windows call it as they
/// render. The platform layer lays the window out again after the current update.
pub fn sync_window(window: &Window, actual: bool, cx: &App) {
    let zoom = if actual {
        1.0
    } else {
        Zoom::percent(cx) as f32 / 100.0
    };
    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::AppKit(appkit) = handle.as_raw()
        {
            // SAFETY: the handle is the live content view of a GPUI window, and rendering runs
            // on the main thread.
            unsafe { gpui_platform_macos::set_window_zoom(appkit.ns_view, zoom) };
        }
    }
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            // SAFETY: the handle is the live HWND of a GPUI window, and rendering runs on the
            // thread that owns it.
            unsafe { gpui_platform_windows::set_window_zoom(win32.hwnd.get(), zoom) };
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(key) = window_key(window) {
        gpui_platform_linux::set_window_zoom(key, zoom);
    }
}

/// The key the Linux platform layer knows `window` by: its `wl_surface` pointer on Wayland and
/// its window id on X11.
#[cfg(target_os = "linux")]
fn window_key(window: &Window) -> Option<usize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Wayland(wayland) => Some(wayland.surface.as_ptr() as usize),
        RawWindowHandle::Xcb(xcb) => Some(xcb.window.get() as usize),
        _ => None,
    }
}

/// The zoom the platform layer applies to `window`, 1 when it applies none.
#[cfg(target_os = "linux")]
pub fn window_zoom(window: &Window) -> f32 {
    window_key(window).map_or(1.0, gpui_platform_linux::window_zoom)
}

/// The zoom the platform layer applies to `window`, 1 when it applies none.
#[cfg(windows)]
pub fn window_zoom(window: &Window) -> f32 {
    window.scale_factor() / dpi_scale(window)
}

#[cfg(windows)]
fn dpi_scale(window: &Window) -> f32 {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{Foundation::HWND, UI::HiDpi::GetDpiForWindow};
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        // SAFETY: the handle is a live window.
        let dpi = unsafe { GetDpiForWindow(HWND(win32.hwnd.get() as *mut _)) };
        if dpi > 0 {
            return dpi as f32 / 96.0;
        }
    }
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_through_chromes_levels() {
        let mut up = vec![50];
        while *up.last().unwrap_or(&0) < 200 {
            up.push(zoom_in(*up.last().unwrap_or(&0)));
        }
        assert_eq!(up, LEVELS);
        assert_eq!(zoom_in(200), 200);
        assert_eq!(zoom_out(50), 50);
        assert_eq!(zoom_out(100), 90);
        assert_eq!(zoom_in(100), 110);
        // Two steps up from 100 is 125 and three is 150, as in Chrome.
        assert_eq!(zoom_in(zoom_in(100)), 125);
        assert_eq!(zoom_in(zoom_in(zoom_in(100))), 150);
    }

    #[test]
    fn saves_under_its_own_key_and_keeps_the_others() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(load(dir.path()), 100);
        std::fs::write(
            settings_path(dir.path()),
            br#"{"default_agent":"claude","text_size":"large","future":{"a":1}}"#,
        )?;
        save(dir.path(), 80)?;
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(settings_path(dir.path()))?)?;
        assert_eq!(v["zoom"], 80);
        assert_eq!(v["default_agent"], "claude");
        assert_eq!(v["text_size"], "large");
        assert_eq!(v["future"]["a"], 1);
        assert_eq!(load(dir.path()), 80);
        // The agent settings still read the file.
        assert_eq!(
            crate::agents::Settings::load(dir.path())
                .default_agent
                .as_deref(),
            Some("claude")
        );
        Ok(())
    }

    #[test]
    fn odd_saved_values_snap_to_a_level() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (raw, want) in [("81", 80), ("1000", 200), ("\"big\"", 100), ("-5", 50)] {
            std::fs::write(settings_path(dir.path()), format!("{{\"zoom\":{raw}}}"))?;
            assert_eq!(load(dir.path()), want, "{raw}");
        }
        std::fs::write(settings_path(dir.path()), b"{\"default_agent\": \"x\",}")?;
        assert_eq!(load(dir.path()), 100);
        // A broken file is not replaced: the person can still fix it by hand.
        assert!(save(dir.path(), 125).is_err());
        assert_eq!(
            std::fs::read(settings_path(dir.path()))?,
            b"{\"default_agent\": \"x\",}"
        );
        std::fs::remove_file(settings_path(dir.path()))?;
        save(dir.path(), 125)?;
        assert_eq!(load(dir.path()), 125);
        Ok(())
    }
}
