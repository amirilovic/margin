//! Margin › Add to applications menu…: the `.desktop` entry and the icons of an AppImage.
//!
//! An AppImage is one file the person can keep anywhere, so desktops do not list it. This module
//! writes `~/.local/share/applications/margin.desktop` with `Exec` set to the AppImage and copies
//! the icons from the mounted image into `~/.local/share/icons/hicolor`. The `MimeType` line lists
//! the types of every file extension Margin knows, found in the system's shared-mime-info table.
//! This module holds the text and file logic without GPUI; the menu handler is
//! `workspace/applications_menu.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result};

/// The icon sizes the AppImage carries, as `<size>x<size>`.
pub const ICON_SIZES: [u32; 2] = [256, 512];

/// The window class and icon name. It matches the window's `app_id`, so desktops tie the open
/// window to the entry.
pub const APP_ID: &str = "margin";

/// The folder of `applications/` and `icons/`: `XDG_DATA_HOME`, else `~/.local/share`.
pub fn data_home() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME").filter(|d| Path::new(d).is_absolute()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    Path::new(&home).join(".local/share")
}

/// The shared-mime-info tables of this system: the person's, then the system's.
pub fn mime_tables() -> Vec<PathBuf> {
    let mut dirs = vec![data_home()];
    match std::env::var("XDG_DATA_DIRS") {
        Ok(list) if !list.is_empty() => dirs.extend(list.split(':').map(PathBuf::from)),
        _ => dirs.extend(["/usr/local/share".into(), "/usr/share".into()]),
    }
    dirs.into_iter()
        .map(|dir| dir.join("mime/globs2"))
        .filter(|table| table.is_file())
        .collect()
}

/// The MIME types of the file extensions in `extensions` (lowercase, no dot), looked up in
/// `globs2` tables (`weight:type:glob` per line, as shared-mime-info writes them). An extension
/// a table does not know has no type and is left out. The result is sorted.
pub fn mime_types(extensions: &[&str], tables: &[String]) -> Vec<String> {
    let mut best: std::collections::HashMap<&str, (u32, &str)> = std::collections::HashMap::new();
    for line in tables.iter().flat_map(|table| table.lines()) {
        if line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(4, ':');
        let (Some(weight), Some(mime), Some(glob)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(ext) = glob.strip_prefix("*.") else {
            continue;
        };
        if ext.is_empty() || ext.contains(['*', '?', '[', '.']) {
            continue;
        }
        let weight: u32 = weight.parse().unwrap_or(50);
        let slot = best.entry(ext).or_insert((0, mime));
        if weight > slot.0 {
            *slot = (weight, mime);
        }
    }
    let types: BTreeSet<String> = extensions
        .iter()
        .filter_map(|ext| best.get(ext.to_ascii_lowercase().as_str()))
        .map(|(_, mime)| (*mime).to_string())
        .collect();
    types.into_iter().collect()
}

/// `path` as the `Exec` key's quoted argument: wrapped in `"`, with `"`, `` ` ``, `$` and `\`
/// escaped for the exec layer and every `\` escaped again for the string layer, and `%` doubled.
/// See the Desktop Entry specification, "The Exec key".
pub fn exec_argument(path: &Path) -> String {
    let mut out = String::from("\"");
    for ch in path.to_string_lossy().chars() {
        match ch {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(ch);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// The text of `margin.desktop` for an AppImage at `appimage` that opens `mime_types`.
pub fn desktop_text(appimage: &Path, mime_types: &[String]) -> String {
    let mut text = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Margin\n\
         Comment=An editor for any file, with a coding agent for each\n\
         Exec={} %F\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=Utility;TextEditor;\n\
         StartupWMClass={APP_ID}\n\
         StartupNotify=true\n",
        exec_argument(appimage)
    );
    if !mime_types.is_empty() {
        text.push_str("MimeType=");
        for mime in mime_types {
            text.push_str(mime);
            text.push(';');
        }
        text.push('\n');
    }
    text
}

/// What to write and where.
pub struct Plan<'a> {
    /// The AppImage file (`$APPIMAGE`).
    pub appimage: &'a Path,
    /// The mounted image (`$APPDIR`), which holds the icons.
    pub appdir: &'a Path,
    /// `~/.local/share` or `XDG_DATA_HOME`.
    pub data_home: &'a Path,
    pub mime_types: &'a [String],
}

/// What `install` wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub desktop_file: PathBuf,
    pub icons: Vec<PathBuf>,
    /// `update-desktop-database` was found and exited with success.
    pub database_updated: bool,
}

/// Where the entry goes.
pub fn desktop_path(data_home: &Path) -> PathBuf {
    data_home.join("applications/margin.desktop")
}

// core-names: allow the icon's own file name
/// Where an icon of `size` goes.
pub fn icon_path(data_home: &Path, size: u32) -> PathBuf {
    data_home.join(format!("icons/hicolor/{size}x{size}/apps/{APP_ID}.png"))
}

/// Where the image holds the icon of `size`.
pub fn icon_source(appdir: &Path, size: u32) -> PathBuf {
    appdir.join(format!(
        "usr/share/icons/hicolor/{size}x{size}/apps/{APP_ID}.png"
    ))
}
// core-names: end

/// Writes the entry and the icons, replacing what an earlier run wrote, then runs
/// `update-desktop-database` when the system has it.
pub fn install(plan: &Plan<'_>) -> Result<Written> {
    let desktop_file = desktop_path(plan.data_home);
    write_replacing(
        &desktop_file,
        desktop_text(plan.appimage, plan.mime_types).as_bytes(),
    )?;
    let mut icons = Vec::new();
    for size in ICON_SIZES {
        let source = icon_source(plan.appdir, size);
        let Ok(bytes) = std::fs::read(&source) else {
            continue;
        };
        let target = icon_path(plan.data_home, size);
        write_replacing(&target, &bytes)?;
        icons.push(target);
    }
    let database_updated = update_desktop_database(&plan.data_home.join("applications"));
    Ok(Written {
        desktop_file,
        icons,
        database_updated,
    })
}

/// A temporary file next to `path`, renamed over it, so a reader never sees half a file.
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("a path without a folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let temp = dir.join(format!(".margin.{}.tmp", std::process::id()));
    std::fs::write(&temp, bytes).with_context(|| format!("writing {}", temp.display()))?;
    if let Err(err) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(err).with_context(|| format!("replacing {}", path.display()));
    }
    Ok(())
}

fn update_desktop_database(applications: &Path) -> bool {
    Command::new("update-desktop-database")
        .arg(applications)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A shared-mime-info table with a few lines, as the fixture catalog's types need them.
    const GLOBS: &str = "# This file was automatically generated by the\n\
        # update-mime-database command. DO NOT EDIT!\n\
        50:text/markdown:*.md\n\
        50:text/markdown:*.markdown\n\
        50:text/html:*.html\n\
        10:text/x-fake:*.html\n\
        50:image/png:*.png\n\
        50:text/plain:*.txt\n\
        50:text/x-makefile:Makefile\n\
        50:application/x-tar:*.tar.gz\n\
        50:video/mp4:*.mp4:cs\n";

    #[test]
    fn extensions_become_the_types_of_the_table_sorted_and_without_repeats() {
        let types = mime_types(
            &["md", "markdown", "png", "html", "txt", "mp4"],
            &[GLOBS.to_string()],
        );
        assert_eq!(
            types,
            [
                "image/png",
                "text/html",
                "text/markdown",
                "text/plain",
                "video/mp4"
            ]
        );
    }

    #[test]
    fn an_extension_the_table_does_not_know_is_left_out() {
        assert_eq!(
            mime_types(&["zzz", "gz"], &[GLOBS.to_string()]),
            [] as [&str; 0]
        );
    }

    #[test]
    fn the_heavier_glob_wins_and_the_case_of_the_extension_does_not_matter() {
        let table = "10:text/x-light:*.abc\n90:text/x-heavy:*.abc\n".to_string();
        assert_eq!(mime_types(&["ABC"], &[table]), ["text/x-heavy"]);
    }

    #[test]
    fn the_exec_line_quotes_the_path_and_escapes_what_the_specification_names() {
        assert_eq!(
            exec_argument(Path::new("/home/me/Apps/Margin.AppImage")),
            "\"/home/me/Apps/Margin.AppImage\""
        );
        assert_eq!(
            exec_argument(Path::new("/home/me/My Apps/100%/a$b`c\"d\\e")),
            "\"/home/me/My Apps/100%%/a\\\\$b\\\\`c\\\\\"d\\\\\\\\e\""
        );
    }

    #[test]
    fn the_entry_text_has_the_keys_a_desktop_needs() {
        let text = desktop_text(
            Path::new("/home/me/Margin.AppImage"),
            &["text/markdown".into(), "text/plain".into()],
        );
        assert!(
            text.starts_with("[Desktop Entry]\nType=Application\n"),
            "{text}"
        );
        assert!(text.contains("\nName=Margin\n"));
        assert!(text.contains("\nExec=\"/home/me/Margin.AppImage\" %F\n"));
        assert!(text.contains("\nIcon=margin\n"));
        assert!(text.contains("\nStartupWMClass=margin\n"));
        assert!(text.contains("\nMimeType=text/markdown;text/plain;\n"));
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn no_types_means_no_mime_line() {
        let text = desktop_text(Path::new("/a/M.AppImage"), &[]);
        assert!(!text.contains("MimeType"), "{text}");
    }

    #[test]
    fn install_writes_the_entry_and_the_icons_and_replaces_them_on_a_second_run() {
        let tmp = tempfile::tempdir().unwrap();
        let appdir = tmp.path().join("mnt");
        for size in ICON_SIZES {
            let source = icon_source(&appdir, size);
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, format!("png {size}")).unwrap();
        }
        let data = tmp.path().join("data");
        let image = tmp.path().join("Margin.AppImage");
        let mime = vec!["text/markdown".to_string()];
        fn plan<'a>(
            image: &'a Path,
            appdir: &'a Path,
            data: &'a Path,
            mime: &'a [String],
        ) -> Plan<'a> {
            Plan {
                appimage: image,
                appdir,
                data_home: data,
                mime_types: mime,
            }
        }
        let first = install(&plan(&image, &appdir, &data, &mime)).unwrap();
        assert_eq!(first.desktop_file, data.join("applications/margin.desktop"));
        let text = std::fs::read_to_string(&first.desktop_file).unwrap();
        assert!(
            text.contains(&format!("Exec=\"{}\" %F", image.display())),
            "{text}"
        );
        assert_eq!(first.icons.len(), 2);
        assert_eq!(
            std::fs::read_to_string(data.join("icons/hicolor/512x512/apps/margin.png")).unwrap(),
            "png 512"
        );

        let moved = tmp.path().join("elsewhere/Margin.AppImage");
        install(&plan(&moved, &appdir, &data, &mime)).unwrap();
        let text = std::fs::read_to_string(&first.desktop_file).unwrap();
        assert!(
            text.contains(&format!("Exec=\"{}\" %F", moved.display())),
            "{text}"
        );
        assert!(!text.contains(&image.display().to_string()));
        // No temporary file is left behind.
        let left: Vec<_> = std::fs::read_dir(data.join("applications"))
            .unwrap()
            .collect();
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn an_image_without_icons_still_gets_its_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let written = install(&Plan {
            appimage: Path::new("/a/M.AppImage"),
            appdir: &tmp.path().join("none"),
            data_home: &tmp.path().join("data"),
            mime_types: &[],
        })
        .unwrap();
        assert!(written.desktop_file.is_file());
        assert!(written.icons.is_empty());
    }
}
