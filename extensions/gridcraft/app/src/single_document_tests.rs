//! Tests of the vendored single-document mode (`vendor/PATCHES.md`). They live here because the
//! vendored crate carries none of GridCraft's dev-dependencies.

use gridcraft_ui_egui::single_document::refused;
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;

#[test]
fn refuses_what_makes_opens_switches_or_closes_workbooks() {
    for id in [
        "file.new",
        "file.open",
        "file.close",
        "file.saveAs",
        "window.activate",
        "window.close",
        "view.newWindow",
        "app.quit",
    ] {
        assert!(refused(id, &json!({})).is_some(), "{id}");
    }
    assert!(refused("view.switchWindows", &json!({"window": 2})).is_some());
    assert!(refused("file.exportCsv", &json!({"path": "/tmp/x.csv"})).is_some());
    assert!(refused("file.save", &json!({"path": "/tmp/x.xlsx"})).is_some());
}

#[test]
fn lets_editing_and_the_hosts_save_through() {
    for id in [
        "cell.set",
        "home.bold",
        "sheet.insert",
        "file.save",
        "file.saveBytes",
        "file.properties",
        "view.switchWindows",
    ] {
        assert!(refused(id, &json!({})).is_none(), "{id}");
    }
}

#[test]
fn the_host_still_opens_and_closes_its_workbook() {
    let mut app = SheetApp::new(gridcraft_engine::Session::new(), Services::default());
    app.set_single_document(true);
    assert!(app.run("file.new", json!({})).is_err());
    assert!(app.host_run("file.new", json!({})).is_ok());
    assert_eq!(app.session.documents().len(), 1);
    assert!(app.run("file.close", json!({"force": true})).is_err());
    assert!(
        app.host_run("file.close", json!({"force": true, "document": true}))
            .is_ok()
    );
    assert!(app.session.documents().is_empty());
}
