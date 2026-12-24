//! Settings › Extensions with a window: updates, removing from Settings, and "Opens with".

use super::*;
use crate::extensions::InstallStatus;
use crate::extensions::catalog::{self, Catalog};
use crate::settings_view::Section;

/// One catalog with the extensions of `parts`, each packed in its own folder. Archive URLs
/// become absolute, so they still resolve.
fn catalog_of(parts: Vec<Catalog>) -> Catalog {
    let mut out = Catalog {
        url: parts.first().map(|c| c.url.clone()).unwrap_or_default(),
        ..Catalog::default()
    };
    for part in parts {
        for mut entry in part.extensions.clone() {
            for archive in entry.platforms.values_mut() {
                archive.url = part.resolve(&archive.url);
            }
            out.extensions.push(entry);
        }
    }
    out
}

/// Extension `id` at `version`, opening `selector`, packed in its own folder under `dir`.
fn packed(dir: &Path, id: &str, version: &str, selector: &[&str]) -> Catalog {
    let folder = dir.join(format!("{id}-{version}"));
    std::fs::create_dir_all(&folder).unwrap();
    catalog::packed_with_selector_for_tests(&folder, id, version, true, selector)
}

fn setup(cx: &mut TestAppContext, f: &Fixture) {
    init(cx);
    let home = f.home.clone();
    cx.update(|cx| crate::settings::init(&home, cx));
}

fn dialog(
    view: &Entity<MarginWindow>,
    cx: &mut VisualTestContext,
) -> Entity<crate::settings_view::SettingsDialog> {
    view.update_in(cx, |this, window, cx| {
        this.open_settings(Section::Extensions, window, cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |this, _| this.settings_dialog())
        .unwrap()
}

#[gpui::test]
fn all_extensions_are_listed_by_name(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let parts: Vec<Catalog> = [
        ("deckcraft", "*.pptx"),
        ("figcraft", "*.figcraft"),
        ("gridcraft", "*.xlsx"),
        ("pdfcraft", "*.pdf"),
        ("wordcraft", "*.docx"),
    ]
    .iter()
    .map(|(id, sel)| packed(f.dir.path(), id, "0.21.0", &[sel]))
    .collect();
    let catalog = catalog_of(parts);
    for id in ["wordcraft", "figcraft"] {
        let entry = catalog.get(id).unwrap().clone();
        catalog::install(&catalog, &entry, &installs).unwrap();
    }
    cx.update(|cx| ExtensionHost::init_installed_for_tests(catalog, installs.clone(), cx));
    let (view, cx, _tx) = open(cx, &f.home, Vec::new());
    let _dialog = dialog(&view, cx);
    let rows = cx.update(|_, cx| crate::settings_view::extension_rows(cx));
    let summary: Vec<(String, bool)> = rows.iter().map(|r| (r.id.clone(), r.installed)).collect();
    assert_eq!(
        summary,
        [
            ("code".to_string(), true),
            ("figcraft".to_string(), true),
            ("wordcraft".to_string(), true),
            ("deckcraft".to_string(), false),
            ("gridcraft".to_string(), false),
            ("pdfcraft".to_string(), false),
            ("html".to_string(), true),
            ("markdown".to_string(), true),
            ("media".to_string(), true),
            ("plain".to_string(), true),
        ]
    );
    // Installed rows show their size on disk, the others their download size, and each its
    // file types.
    assert!(
        rows.iter()
            .filter(|r| !r.core)
            .all(|r| r.size.is_some_and(|s| s > 0))
    );
    let word = rows.iter().find(|r| r.id == "wordcraft");
    assert_eq!(
        word.map(|r| r.types.clone()),
        Some(vec!["docx".to_string()])
    );
    // The editors still in the core are listed as included, with no actions.
    assert!(
        rows.iter()
            .filter(|r| r.core)
            .all(|r| r.included && r.update.is_none())
    );
    assert!(rows.iter().all(|r| r.update.is_none()));
}

#[gpui::test]
fn an_update_replaces_the_version_and_the_tab_restarts_once_saved(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let old = packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]);
    let entry = old.extensions[0].clone();
    catalog::install(&old, &entry, &installs).unwrap();
    cx.update(|cx| ExtensionHost::init_installed_for_tests(old, installs.clone(), cx));
    let sheet = f.file("budget.xlsx", b"PK\x03\x04\0\0");
    let (view, cx, _tx) = open(cx, &f.home, vec![sheet.clone()]);
    assert_eq!(editor_kinds(&view, cx), ["extension"]);
    let ext_view = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let chat = view.read_with(cx, |this, _| this.tabs[0].chat.clone());
    let exe = |cx: &mut VisualTestContext| {
        ext_view.read_with(cx, |v, _| {
            v.editor()
                .executable
                .display()
                .to_string()
                .replace('\\', "/")
        })
    };
    assert!(exe(cx).contains("/0.21.0/"), "{}", exe(cx));

    // The catalog publishes 0.21.1.
    let new = packed(f.dir.path(), "gridcraft", "0.21.1", &["*.xlsx"]);
    cx.update(|_, cx| ExtensionHost::set_catalog_for_tests(new, installs.clone(), cx));
    let dialog = dialog(&view, cx);
    let rows = cx.update(|_, cx| crate::settings_view::extension_rows(cx));
    let grid = rows.iter().find(|r| r.id == "gridcraft");
    assert_eq!(grid.and_then(|r| r.update.as_deref()), Some("0.21.1"));
    assert_eq!(cx.update(|_, cx| ExtensionHost::updates(cx)).len(), 1);

    // The tab has unsaved edits, so it keeps the old editor after the update.
    ext_view.update(cx, |v, cx| v.set_dirty_for_tests(true, cx));
    dialog.update(cx, |d, cx| d.update_all_extensions(cx));
    cx.run_until_parked();
    assert!(
        installs
            .join("gridcraft/0.21.1/margin-extension.json")
            .is_file()
    );
    assert!(!installs.join("gridcraft/0.21.0").exists());
    let installed = cx.update(|_, cx| ExtensionHost::installed(cx));
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].version, "0.21.1");
    assert!(cx.update(|_, cx| ExtensionHost::updates(cx)).is_empty());
    assert!(exe(cx).contains("/0.21.0/"), "{}", exe(cx));

    // Saved: the tab moves to 0.21.1 in the same view, with the same chat.
    ext_view.update(cx, |v, cx| v.set_dirty_for_tests(false, cx));
    cx.run_until_parked();
    assert!(exe(cx).contains("/0.21.1/"), "{}", exe(cx));
    let same = view.read_with(cx, |this, _| {
        this.extension_view_at(0).is_some_and(|v| v == ext_view) && this.tabs[0].chat == chat
    });
    assert!(same);
    assert!(std::fs::read(&sheet).is_ok_and(|b| b.starts_with(b"PK")));
}

#[gpui::test]
fn a_failed_or_cancelled_update_keeps_the_installed_version(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let old = packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]);
    let entry = old.extensions[0].clone();
    catalog::install(&old, &entry, &installs).unwrap();
    cx.update(|cx| ExtensionHost::init_installed_for_tests(old, installs.clone(), cx));
    let mut new = packed(f.dir.path(), "gridcraft", "0.21.1", &["*.xlsx"]);
    for archive in new.extensions[0].platforms.values_mut() {
        archive.sha256 = "0".repeat(64);
    }
    cx.update(|cx| ExtensionHost::set_catalog_for_tests(new, installs.clone(), cx));
    let (view, cx, _tx) = open(cx, &f.home, Vec::new());
    let dialog = dialog(&view, cx);

    dialog.update(cx, |d, cx| d.install_extension("gridcraft", cx));
    cx.run_until_parked();
    let status = cx.update(|_, cx| ExtensionHost::install_status("gridcraft", cx));
    assert!(
        matches!(&status, Some(InstallStatus::Failed(m)) if m.contains("checksum")),
        "{status:?}"
    );
    let installed = cx.update(|_, cx| ExtensionHost::installed(cx));
    assert_eq!(installed[0].version, "0.21.0");
    assert!(installs.join("gridcraft/0.21.0").is_dir());
    assert!(!installs.join("gridcraft/0.21.1").exists());
    assert!(cx.update(|_, cx| ExtensionHost::has_extension("gridcraft", cx)));

    // Cancelled before the download ran: nothing changes and no error shows.
    dialog.update(cx, |d, cx| {
        d.install_extension("gridcraft", cx);
        d.cancel_extension_install("gridcraft", cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| ExtensionHost::install_status("gridcraft", cx)),
        None
    );
    assert_eq!(
        cx.update(|_, cx| ExtensionHost::installed(cx))[0].version,
        "0.21.0"
    );
}

#[gpui::test]
fn a_cancelled_install_leaves_nothing_installed(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let catalog = packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]);
    cx.update(|cx| ExtensionHost::init_installed_for_tests(catalog, installs.clone(), cx));
    let (view, cx, _tx) = open(cx, &f.home, Vec::new());
    let dialog = dialog(&view, cx);
    dialog.update(cx, |d, cx| d.install_extension("gridcraft", cx));
    assert_eq!(
        cx.update(|_, cx| ExtensionHost::install_status("gridcraft", cx)),
        Some(InstallStatus::Installing)
    );
    assert!(
        cx.update(|_, cx| ExtensionHost::install_progress("gridcraft", cx))
            .is_some()
    );
    dialog.update(cx, |d, cx| d.cancel_extension_install("gridcraft", cx));
    cx.run_until_parked();
    assert!(cx.update(|_, cx| ExtensionHost::installed(cx)).is_empty());
    assert_eq!(
        cx.update(|_, cx| ExtensionHost::install_status("gridcraft", cx)),
        None
    );
    assert!(!installs.join("gridcraft").exists());

    // Install again, to the end.
    dialog.update(cx, |d, cx| d.install_extension("gridcraft", cx));
    cx.run_until_parked();
    let status = cx.update(|_, cx| ExtensionHost::install_status("gridcraft", cx));
    assert_eq!(status, None);
    assert_eq!(cx.update(|_, cx| ExtensionHost::installed(cx)).len(), 1);
    let rows = cx.update(|_, cx| crate::settings_view::extension_rows(cx));
    assert!(rows[0].installed);
}

#[gpui::test]
fn removing_an_extension_a_tab_uses_asks_first(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let catalog = packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]);
    let entry = catalog.extensions[0].clone();
    catalog::install(&catalog, &entry, &installs).unwrap();
    cx.update(|cx| ExtensionHost::init_installed_for_tests(catalog, installs.clone(), cx));
    let sheet = f.file("budget.xlsx", b"PK\x03\x04\0\0");
    let (view, cx, _tx) = open(cx, &f.home, vec![sheet]);
    assert_eq!(editor_kinds(&view, cx), ["extension"]);
    let dialog = dialog(&view, cx);

    dialog.update(cx, |d, cx| d.request_remove_extension("gridcraft", cx));
    cx.run_until_parked();
    let prompt = dialog.read_with(cx, |d, _| d.remove_prompt().cloned());
    assert_eq!(
        prompt.map(|p| (p.id, p.tabs)),
        Some(("gridcraft".to_string(), vec!["budget.xlsx".to_string()]))
    );
    assert!(installs.join("gridcraft").exists());

    dialog.update(cx, |d, cx| d.confirm_remove(cx));
    cx.run_until_parked();
    assert!(dialog.read_with(cx, |d, _| d.remove_prompt().is_none()));
    assert!(!installs.join("gridcraft").exists());
    assert_eq!(editor_kinds(&view, cx), ["install gridcraft"]);
    let rows = cx.update(|_, cx| crate::settings_view::extension_rows(cx));
    assert!(rows.iter().any(|r| r.id == "gridcraft" && !r.installed));
}

#[gpui::test]
fn opens_with_chooses_the_editor_for_new_tabs(cx: &mut TestAppContext) {
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let catalog = catalog_of(vec![
        packed(f.dir.path(), "wordcraft", "0.21.0", &["*.docx", "*.rtf"]),
        packed(f.dir.path(), "rtfpad", "1.0.0", &["*.rtf"]),
    ]);
    for id in ["wordcraft", "rtfpad"] {
        let entry = catalog.get(id).unwrap().clone();
        catalog::install(&catalog, &entry, &installs).unwrap();
    }
    cx.update(|cx| ExtensionHost::init_installed_for_tests(catalog, installs.clone(), cx));
    let letter = f.file("letter.rtf", b"{\\rtf1 Hi}");
    let note = f.file("note.rtf", b"{\\rtf1 Yo}");
    let (view, cx, _tx) = open(cx, &f.home, vec![letter]);
    let editor_id = |ix: usize, cx: &mut VisualTestContext| {
        view.read_with(cx, |this, cx| {
            this.extension_view_at(ix)
                .map(|v| v.read(cx).editor().id.clone())
        })
    };
    let rtf = cx.update(|_, cx| {
        crate::settings_view::opens_with_rows(cx)
            .into_iter()
            .find(|r| r.ext == "rtf")
    });
    let rtf = rtf.unwrap();
    let mut choices: Vec<String> = rtf.choices.iter().map(|c| c.editor.clone()).collect();
    choices.sort();
    assert_eq!(choices, ["rtfpad.sheet", "wordcraft.sheet"]);
    assert_eq!(rtf.current, editor_id(0, cx).unwrap());

    // Choose the other one: new tabs open in it, and the choice is in settings.json.
    let other = if rtf.current == "wordcraft.sheet" {
        "rtfpad.sheet"
    } else {
        "wordcraft.sheet"
    };
    let dialog = dialog(&view, cx);
    dialog.update(cx, |d, cx| d.set_opens_with("rtf", other, cx));
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| this.open_path(&note, window, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(editor_id(1, cx).as_deref(), Some(other));
    let saved = std::fs::read_to_string(f.home.join("settings.json")).unwrap();
    assert!(
        saved.contains("opens_with") && saved.contains(other),
        "{saved}"
    );
    let current = cx.update(|_, cx| {
        crate::settings_view::opens_with_rows(cx)
            .into_iter()
            .find(|r| r.ext == "rtf")
            .map(|r| r.current)
    });
    assert_eq!(current.as_deref(), Some(other));
    // .docx has one editor, so it has no row.
    let docx = cx.update(|_, cx| {
        crate::settings_view::opens_with_rows(cx)
            .into_iter()
            .any(|r| r.ext == "docx")
    });
    assert!(!docx);
}

/// A web extension that ships in the app, laid out as `<dir>/<id>/<version>`.
fn bundled_extension(dir: &Path, id: &str, version: &str, ext: &str) {
    let folder = dir.join(id).join(version);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("index.html"), b"<html></html>").unwrap();
    std::fs::write(
        folder.join(crate::extensions::manifest::MANIFEST),
        format!(
            r#"{{"id":"{id}","name":"Notes","version":"{version}","type":"web","marginApi":2,
            "web":{{"entry":"index.html"}},
            "contributes":{{"fileEditors":[{{"id":"editor","label":"Notes","selector":["*.{ext}"],"text":true}}]}}}}"#
        ),
    )
    .unwrap();
}

#[gpui::test]
fn a_bundled_default_shows_as_included_with_no_remove_and_replaces_the_core_row(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let app = f.dir.path().join("app-extensions");
    // The id of an editor that is still in the core, so the core row gives way to it.
    bundled_extension(&app, "html", "1.0.0", "html");
    // No catalog, as with no network.
    cx.update(|cx| {
        ExtensionHost::init_installed_with_bundled_for_tests(
            Catalog::default(),
            installs.clone(),
            Some(app.clone()),
            cx,
        )
    });
    let (view, cx, _tx) = open(cx, &f.home, Vec::new());
    let _dialog = dialog(&view, cx);
    let rows = cx.update(|_, cx| crate::settings_view::extension_rows(cx));
    let html: Vec<_> = rows.iter().filter(|r| r.id == "html").collect();
    assert_eq!(
        html.len(),
        1,
        "one row for html, not a core row and an extension row"
    );
    assert!(html[0].included && html[0].installed && !html[0].core);
    assert_eq!(html[0].version, "1.0.0");
    // Remove is refused for a bundled version.
    let removed = cx.update(|_, cx| ExtensionHost::remove("html", cx));
    assert!(
        removed
            .unwrap_err()
            .to_string()
            .contains("can't be removed")
    );
    // No separate "Built in" list: every row is in the one list.
    assert!(
        rows.iter()
            .any(|r| r.id == "markdown" && r.core && r.included)
    );
}

#[gpui::test]
fn without_a_catalog_installed_extensions_open_and_retry_turns_the_tab_into_the_install_card(
    cx: &mut TestAppContext,
) {
    use crate::extensions::catalog::file_url;
    let f = Fixture::new();
    setup(cx, &f);
    let installs = f.home.join("extensions");
    let catalog = catalog_of(vec![
        packed(f.dir.path(), "gridcraft", "0.21.0", &["*.xlsx"]),
        packed(f.dir.path(), "deckcraft", "0.21.0", &["*.pptx"]),
    ]);
    let entry = catalog.get("gridcraft").unwrap().clone();
    catalog::install(&catalog, &entry, &installs).unwrap();

    // Two addresses that do not exist yet. The second is where the catalog turns up later.
    let missing = file_url(&f.dir.path().join("nowhere/index.json"));
    let later_path = f.dir.path().join("later/index.json");
    std::fs::create_dir_all(later_path.parent().unwrap()).unwrap();
    let urls = vec![missing, file_url(&later_path)];
    let home = f.home.clone();
    cx.update(|cx| ExtensionHost::init_with_bundled(&home, None, &urls, cx));

    let sheet = f.file("budget.xlsx", b"PK\0\0");
    let deck = f.file("talk.pptx", b"PK\0\0");
    let (view, cx, _tx) = open(cx, &f.home, vec![sheet, deck]);
    let kinds = |view: &Entity<MarginWindow>, cx: &mut VisualTestContext| -> Vec<&'static str> {
        view.read_with(cx, |this, _| {
            this.tabs
                .iter()
                .map(|t| match &t.editor {
                    TabEditor::Extension(_) => "extension",
                    TabEditor::Install(_) => "install",
                    TabEditor::Unsupported => "unsupported",
                    _ => "other",
                })
                .collect()
        })
    };
    // The installed extension still opens its file; the other file has no editor, and the
    // catalog says why.
    assert_eq!(kinds(&view, cx), ["extension", "unsupported"]);
    let (checking, error) = cx.update(|_, cx| ExtensionHost::catalog_state(cx));
    assert!(!checking);
    let error = error.expect("the catalog failed to load");
    assert!(
        error.contains("can't load the extension catalog"),
        "{error}"
    );
    assert!(cx.update(|_, cx| ExtensionHost::catalog(cx)).is_none());

    // The no-editor card shows Retry.
    view.update_in(cx, |this, window, cx| this.activate(1, window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("retry-catalog-card").is_some());

    // So does Settings > Extensions.
    let _dialog = dialog(&view, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("retry-catalog-settings").is_some());

    // The catalog turns up; Retry from the card reads it and the tab becomes the install card.
    std::fs::copy(
        f.dir.path().join("deckcraft-0.21.0/catalog/index.json"),
        &later_path,
    )
    .unwrap();
    let retry = cx.debug_bounds("retry-catalog-settings").unwrap();
    cx.simulate_click(retry.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(kinds(&view, cx), ["extension", "install"]);
    assert!(
        cx.update(|_, cx| ExtensionHost::catalog_state(cx))
            .1
            .is_none()
    );
}
