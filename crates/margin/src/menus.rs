//! The macOS menu bar: Margin, File, Edit, View, Window and Help, with the standard items and
//! shortcuts.
//!
//! An item is enabled when the focused view handles its action (GPUI asks
//! `is_action_available` as the menu opens), so items the focused view can't perform are
//! disabled. Edit items are gpui-base's `input::` actions, which the text editors and the chat
//! composer handle; an extension editor handles them by forwarding the same key event the person
//! would press. Margin's own window-wide shortcuts are the `margin::` bindings without a context,
//! the list `margin_owns` reads; the Edit and Find keys are bound only inside editors, so they
//! still reach extension editors as keys. ⌘+, ⌘− and ⌘0 zoom the whole window everywhere
//! ([`crate::zoom`]), extension editors included.

use std::path::{Path, PathBuf};

use gpui::{Action, App, Menu, MenuItem, SystemMenuType, actions};
use gpui_component::input;

#[cfg(target_os = "linux")]
use crate::workspace::AddToApplicationsMenu;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::workspace::InstallCommand;
use crate::workspace::{
    ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
    ActivateTab7, ActivateTab8, ActivateTab9, CloseTab, NewFile, OpenFile, Quit, RemoveExtension,
    Save, SaveAs, ToggleHistory, ToggleSource,
};

actions!(
    margin,
    [
        About,
        CheckForUpdates,
        OpenSettings,
        OpenAgentSettings,
        OpenPiSetup,
        HideMargin,
        HideOthers,
        ShowAll,
        RevertToSaved,
        ClearRecent,
        ToggleChat,
        ToggleFullScreen,
        Minimize,
        Zoom,
        ZoomIn,
        ZoomOut,
        ActualSize,
        ShowNextTab,
        ShowPreviousTab,
        BringAllToFront,
        ShowExportScreen,
        OpenHelp,
        OpenAppMenu,
    ]
);

// Editor actions, bound only in the editors' own key contexts.
actions!(edit, [FindNext, FindPrevious, PasteAndMatchStyle, Copy]);

/// A key context no view has: bindings in it only give a menu item its shortcut to show.
const MENU_ONLY: &str = "MenuShortcutOnly";

/// Opens a file from File › Open Recent.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = margin, no_json)]
pub struct OpenRecent {
    pub path: PathBuf,
}

/// Exports the active tab in the format with this id, from File › Export.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = margin, no_json)]
pub struct ExportAs {
    pub format: String,
}

/// Switches to the tab at `index` from the Window menu, past the ninth tab.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = margin, no_json)]
pub struct ActivateTabAt {
    pub index: usize,
}

/// How many recent files File › Open Recent shows; the start screen lists more.
pub const RECENT_IN_MENU: usize = 10;

/// The key context of gpui-base's text inputs: the text and code editors and the composer.
const INPUT_CONTEXT: &str = "Input";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        // Margin's own, window-wide.
        crate::keys::binding(cx, "secondary-,", OpenSettings, None),
        crate::keys::binding(cx, "f10", OpenAppMenu, None),
        crate::keys::binding(cx, "alt-secondary-b", ToggleChat, None),
        crate::keys::binding(cx, "cmd-h", HideMargin, None),
        crate::keys::binding(cx, "alt-cmd-h", HideOthers, None),
        crate::keys::binding(cx, "ctrl-cmd-f", ToggleFullScreen, None),
        crate::keys::binding(cx, "cmd-m", Minimize, None),
        crate::keys::binding(cx, "ctrl-tab", ShowNextTab, None),
        crate::keys::binding(cx, "ctrl-shift-tab", ShowPreviousTab, None),
        // Find Next and Previous in the text editors. Extension editors get the keys as keys.
        crate::keys::binding(cx, "secondary-g", FindNext, Some(INPUT_CONTEXT)),
        crate::keys::binding(cx, "secondary-shift-g", FindPrevious, Some(INPUT_CONTEXT)),
        // Window zoom. The menu shows the first binding, ⌘+; ⌘= is the same key unshifted.
        crate::keys::binding(cx, "secondary-+", ZoomIn, None),
        crate::keys::binding(cx, "secondary-=", ZoomIn, None),
        crate::keys::binding(cx, "secondary-shift-=", ZoomIn, None),
        crate::keys::binding(cx, "secondary--", ZoomOut, None),
        crate::keys::binding(cx, "secondary-0", ActualSize, None),
        // ⌘C itself stays gpui-base's input::Copy; see the Copy item.
        crate::keys::binding(cx, "secondary-c", Copy, Some(MENU_ONLY)),
    ]);
    // In an extension editor the Edit keys are bound to the Edit items' actions, which the view
    // forwards as the same key. Unbound, the key would go to the editor and then, reported as
    // unhandled, also to the menu item with that key equivalent, and act twice.
    let ext = Some(crate::extensions::view::KEY_CONTEXT);
    cx.bind_keys([
        crate::keys::binding(cx, "secondary-z", input::Undo, ext),
        crate::keys::binding(cx, "secondary-shift-z", input::Redo, ext),
        crate::keys::binding(cx, "secondary-x", input::Cut, ext),
        crate::keys::binding(cx, "secondary-c", input::Copy, ext),
        crate::keys::binding(cx, "secondary-v", input::Paste, ext),
        crate::keys::binding(cx, "secondary-a", input::SelectAll, ext),
        crate::keys::binding(cx, "delete", input::Delete, ext),
        crate::keys::binding(cx, "secondary-f", input::Search, ext),
        crate::keys::binding(cx, "secondary-g", FindNext, ext),
        crate::keys::binding(cx, "secondary-shift-g", FindPrevious, ext),
    ]);
}

/// The app-wide actions that need no window: hiding and showing apps.
pub fn register_global_actions(cx: &mut App) {
    cx.on_action(|_: &HideMargin, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &BringAllToFront, cx| cx.activate(true));
}

/// What the menus show that changes while Margin runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuState {
    /// Tab names in order, and the active one.
    pub tabs: Vec<String>,
    pub active: Option<usize>,
    /// Most recent first, at most [`RECENT_IN_MENU`].
    pub recent: Vec<PathBuf>,
    pub chat_hidden: bool,
    /// ⌘Z would undo the last agent turn, and ⇧⌘Z would put it back.
    pub undo_agent: bool,
    pub redo_agent: bool,
    /// The label of the editor that gives the active file a rendered and a source mode, for
    /// "Show <label> Source". `None` when the active tab has no such mode: the item reads "Show
    /// Source".
    pub source_label: Option<String>,
    /// The active file is shown as source.
    pub source_shown: bool,
    /// The formats the active tab's editor exports to, as (id, label), in manifest order.
    pub exports: Vec<(String, String)>,
    /// An export of the active tab is running.
    pub exporting: bool,
    /// The active tab's editor shows its own export screen: File › Export is one "Export…" item
    /// that opens it, and `exports` is not listed.
    pub export_screen: bool,
    /// Margin runs from an AppImage (`$APPIMAGE` is set), so it can add itself to the
    /// applications menu. Linux only.
    pub appimage: bool,
}

/// The items of the Margin menu.
fn margin_items(state: &MenuState) -> Vec<MenuItem> {
    // Only Linux reads the state here: the entry shows when Margin runs from an AppImage.
    let _ = state;
    let mut items = vec![
        MenuItem::action("About Margin", About),
        MenuItem::action("Check for Updates…", CheckForUpdates),
        MenuItem::separator(),
        MenuItem::action("Settings…", OpenSettings),
        MenuItem::action("Remove extension…", RemoveExtension),
    ];
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    items.push(MenuItem::action("Install margin command…", InstallCommand));
    #[cfg(target_os = "linux")]
    if state.appimage {
        items.push(MenuItem::action(
            "Add to applications menu…",
            AddToApplicationsMenu,
        ));
    }
    items.extend([
        MenuItem::separator(),
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action("Hide Margin", HideMargin),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action("Quit Margin", Quit),
    ]);
    items
}

/// The whole menu bar.
pub fn app_menus(state: &MenuState) -> Vec<Menu> {
    vec![
        Menu::new("Margin").items(margin_items(state)),
        Menu::new("File").items([
            MenuItem::action("New File…", NewFile),
            MenuItem::action("Open…", OpenFile),
            MenuItem::submenu(Menu::new("Open Recent").items(recent_items(&state.recent))),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Save", Save),
            MenuItem::action("Save As…", SaveAs),
            export_item(state),
            MenuItem::action("Revert to Saved", RevertToSaved),
        ]),
        Menu::new("Edit").items([
            // Right after an agent turn ⌘Z undoes the whole turn; the item says so.
            MenuItem::action(
                if state.undo_agent {
                    "Undo Agent Edit"
                } else {
                    "Undo"
                },
                input::Undo,
            ),
            MenuItem::action(
                if state.redo_agent {
                    "Redo Agent Edit"
                } else {
                    "Redo"
                },
                input::Redo,
            ),
            MenuItem::separator(),
            MenuItem::action("Cut", input::Cut),
            // Margin's own Copy: gpui-base's Root takes input::Copy everywhere (for selected
            // labels), which would leave Copy enabled with no tab. The window handles this one
            // only while a tab is open, by sending input::Copy to the focused view.
            MenuItem::action("Copy", Copy),
            MenuItem::action("Paste", input::Paste),
            MenuItem::action("Paste and Match Style", PasteAndMatchStyle),
            MenuItem::action("Delete", input::Delete),
            MenuItem::action("Select All", input::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Find…", input::Search),
            MenuItem::action("Find Next", FindNext),
            MenuItem::action("Find Previous", FindPrevious),
            // macOS adds Emoji & Symbols, AutoFill and Start Dictation to a menu titled Edit.
        ]),
        Menu::new("View").items([
            MenuItem::action(
                if state.chat_hidden {
                    "Show Chat"
                } else {
                    "Hide Chat"
                },
                ToggleChat,
            ),
            MenuItem::action("Show History", ToggleHistory),
            MenuItem::Action {
                name: match &state.source_label {
                    Some(label) => format!("Show {label} Source").into(),
                    None => "Show Source".into(),
                },
                action: Box::new(ToggleSource),
                os_action: None,
                checked: state.source_label.is_some() && state.source_shown,
                disabled: false,
            },
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Actual Size", ActualSize),
            MenuItem::separator(),
            MenuItem::action("Enter Full Screen", ToggleFullScreen),
        ]),
        // GPUI registers the menu titled Window as the app's windows menu.
        Menu::new("Window").items(window_items(state)),
        Menu::new("Help").items([MenuItem::action("Margin Help", OpenHelp)]),
    ]
}

/// File › Export: one "Export…" item for an editor with its own export screen, otherwise a
/// submenu with one item per format, or one disabled item without formats.
fn export_item(state: &MenuState) -> MenuItem {
    if state.export_screen {
        return MenuItem::Action {
            name: "Export…".into(),
            action: Box::new(ShowExportScreen),
            os_action: None,
            checked: false,
            disabled: state.exporting,
        };
    }
    if state.exports.is_empty() {
        return MenuItem::Action {
            name: "Export".into(),
            action: Box::new(ExportAs {
                format: String::new(),
            }),
            os_action: None,
            checked: false,
            disabled: true,
        };
    }
    let items = state.exports.iter().map(|(id, label)| MenuItem::Action {
        name: format!("{label}…").into(),
        action: Box::new(ExportAs { format: id.clone() }),
        os_action: None,
        checked: false,
        disabled: state.exporting,
    });
    MenuItem::submenu(Menu::new("Export").items(items))
}

fn recent_items(recent: &[PathBuf]) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = recent
        .iter()
        .map(|path| MenuItem::action(recent_label(path), OpenRecent { path: path.clone() }))
        .collect();
    if !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::action("Clear Menu", ClearRecent));
    items
}

/// The file name, with its folder when that helps tell files apart.
fn recent_label(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match path.parent().and_then(|p| p.file_name()) {
        Some(folder) => format!("{name} — {}", folder.to_string_lossy()),
        None => name,
    }
}

fn window_items(state: &MenuState) -> Vec<MenuItem> {
    let mut items = vec![
        MenuItem::action("Minimize", Minimize),
        MenuItem::action("Zoom", Zoom),
        MenuItem::separator(),
        MenuItem::action("Show Previous Tab", ShowPreviousTab),
        MenuItem::action("Show Next Tab", ShowNextTab),
    ];
    if !state.tabs.is_empty() {
        items.push(MenuItem::separator());
    }
    for (ix, name) in state.tabs.iter().enumerate() {
        items.push(MenuItem::Action {
            name: name.clone().into(),
            action: tab_action(ix),
            os_action: None,
            checked: state.active == Some(ix),
            disabled: false,
        });
    }
    items.push(MenuItem::separator());
    items.push(MenuItem::action("Bring All to Front", BringAllToFront));
    items
}

/// ⌘1 to ⌘9 for the first nine tabs, so the menu shows their shortcuts.
fn tab_action(ix: usize) -> Box<dyn Action> {
    match ix {
        0 => Box::new(ActivateTab1),
        1 => Box::new(ActivateTab2),
        2 => Box::new(ActivateTab3),
        3 => Box::new(ActivateTab4),
        4 => Box::new(ActivateTab5),
        5 => Box::new(ActivateTab6),
        6 => Box::new(ActivateTab7),
        7 => Box::new(ActivateTab8),
        8 => Box::new(ActivateTab9),
        index => Box::new(ActivateTabAt { index }),
    }
}

/// The help page: in the app bundle (`Resources`, or `share/margin` in an AppImage), or this
/// source tree's copy.
pub fn help_path() -> PathBuf {
    let exe = std::env::current_exe().ok();
    let bundled = |folder: &str| {
        // core-names: allow the help document's own file name
        let name = format!("{folder}/Margin Help.md");
        // core-names: end
        let root = exe.as_deref()?.parent()?.parent()?;
        Some(root.join(name))
    };
    bundled("Resources")
        .into_iter()
        .chain(bundled("share/margin"))
        .find(|p| p.is_file())
        // core-names: allow the help document's own file name
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("HELP.md"))
    // core-names: end
}

/// The title of each menu and of each item in it, for tests and captures. Separators are "-",
/// and a submenu's items follow its title, indented.
pub fn describe(menus: &[Menu]) -> Vec<(String, Vec<String>)> {
    fn items(list: &[MenuItem], indent: &str, out: &mut Vec<String>) {
        for item in list {
            match item {
                MenuItem::Separator => out.push(format!("{indent}-")),
                MenuItem::Action {
                    name,
                    action,
                    checked,
                    ..
                } => out.push(format!(
                    "{indent}{name} [{}]{}",
                    action.name(),
                    if *checked { " ✓" } else { "" }
                )),
                MenuItem::Submenu(menu) => {
                    out.push(format!("{indent}{} ›", menu.name));
                    items(&menu.items, &format!("{indent}  "), out);
                }
                MenuItem::SystemMenu(menu) => out.push(format!("{indent}{} (system)", menu.name)),
            }
        }
    }
    menus
        .iter()
        .map(|menu| {
            let mut out = Vec::new();
            items(&menu.items, "", &mut out);
            (menu.name.to_string(), out)
        })
        .collect()
}

/// Every action item in `menus` by "Menu › Item", for captures.
pub fn menu_actions(menus: &[Menu]) -> Vec<(String, Box<dyn Action>)> {
    fn walk(path: &str, items: &[MenuItem], out: &mut Vec<(String, Box<dyn Action>)>) {
        for item in items {
            match item {
                MenuItem::Action { name, action, .. } => {
                    out.push((format!("{path} › {name}"), action.boxed_clone()))
                }
                MenuItem::Submenu(menu) => {
                    walk(&format!("{path} › {}", menu.name), &menu.items, out)
                }
                MenuItem::Separator | MenuItem::SystemMenu(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    for menu in menus {
        walk(&menu.name, &menu.items, &mut out);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The View menu's Show Source item, as `describe` prints it.
    fn source_item(state: &MenuState) -> String {
        let menus = describe(&app_menus(state));
        let (_, items) = menus.iter().find(|(name, _)| name == "View").unwrap();
        items
            .iter()
            .find(|i| i.contains("Source"))
            .cloned()
            .unwrap()
    }

    fn file_items(state: &MenuState) -> Vec<String> {
        let menus = describe(&app_menus(state));
        let (_, items) = menus.iter().find(|(name, _)| name == "File").unwrap();
        items.clone()
    }

    #[test]
    fn export_is_a_submenu_of_the_formats_in_order() {
        let state = MenuState {
            exports: vec![
                ("text".into(), "Plain text".into()),
                ("page".into(), "Web page".into()),
            ],
            ..MenuState::default()
        };
        let items = file_items(&state);
        let at = items.iter().position(|i| i == "Export ›").unwrap();
        assert_eq!(items[at + 1], "  Plain text… [margin::ExportAs]");
        assert_eq!(items[at + 2], "  Web page… [margin::ExportAs]");
        assert!(items[at - 1].starts_with("Save As"));
    }

    #[test]
    fn an_editor_with_an_export_screen_gets_one_export_item_and_no_submenu() {
        let state = MenuState {
            exports: vec![("text".into(), "Plain text".into())],
            export_screen: true,
            ..MenuState::default()
        };
        let items = file_items(&state);
        assert!(items.contains(&"Export… [margin::ShowExportScreen]".to_string()));
        assert!(!items.iter().any(|i| i == "Export ›"));
        assert!(!items.iter().any(|i| i.contains("Plain text")));
    }

    #[test]
    fn export_without_formats_is_one_disabled_item() {
        let menus = app_menus(&MenuState::default());
        let file = menus.iter().find(|m| m.name == "File").unwrap();
        let item = file
            .items
            .iter()
            .find_map(|i| match i {
                MenuItem::Action { name, disabled, .. } if name.as_ref() == "Export" => {
                    Some(*disabled)
                }
                _ => None,
            })
            .unwrap();
        assert!(item);
        assert!(
            !file_items(&MenuState::default())
                .iter()
                .any(|i| i == "Export ›")
        );
    }

    #[test]
    fn show_source_is_named_by_the_editor_that_renders_the_file() {
        let state = |label: Option<&str>, shown| MenuState {
            source_label: label.map(str::to_string),
            source_shown: shown,
            ..MenuState::default()
        };
        assert!(source_item(&state(Some("Markdown"), false)).starts_with("Show Markdown Source ["));
        assert!(source_item(&state(Some("HTML"), true)).starts_with("Show HTML Source ["));
        assert!(source_item(&state(Some("HTML"), true)).ends_with(" ✓"));
        assert!(!source_item(&state(Some("HTML"), false)).ends_with(" ✓"));
        assert!(source_item(&state(None, false)).starts_with("Show Source ["));
        // Without a rendered mode nothing is checked.
        assert!(!source_item(&state(None, true)).ends_with(" ✓"));
    }

    #[test]
    fn install_command_follows_remove_extension_on_macos_and_linux_only() {
        let menus = describe(&app_menus(&MenuState::default()));
        let (_, items) = menus.iter().find(|(name, _)| name == "Margin").unwrap();
        let at = items
            .iter()
            .position(|i| i.starts_with("Remove extension…"))
            .unwrap();
        let installs = items
            .iter()
            .position(|i| i.starts_with("Install margin command…"));
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert_eq!(installs, Some(at + 1), "{items:?}");
        } else {
            assert_eq!(installs, None);
        }
    }

    #[test]
    fn add_to_applications_menu_shows_on_linux_when_margin_runs_from_an_appimage() {
        let item = |appimage| {
            let menus = describe(&app_menus(&MenuState {
                appimage,
                ..MenuState::default()
            }));
            let (_, items) = menus
                .into_iter()
                .find(|(name, _)| name == "Margin")
                .unwrap();
            items
                .iter()
                .position(|i| i.starts_with("Add to applications menu…"))
                .map(|at| (at, items))
        };
        assert_eq!(item(false), None);
        let shown = item(true);
        if cfg!(target_os = "linux") {
            let (at, items) = shown.unwrap();
            assert!(
                items[at - 1].starts_with("Install margin command…"),
                "{items:?}"
            );
        } else {
            assert_eq!(shown, None);
        }
    }
}
