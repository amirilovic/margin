//! The start screen: layout at the design's sizes, the first-row highlight, the filter, the
//! scrolling list, the empty state and the keys.

use super::*;

/// Saves `paths` as the recent files, newest first, with opened times an hour apart.
fn save_recent(f: &Fixture, paths: &[PathBuf]) {
    let recent = paths
        .iter()
        .enumerate()
        .map(|(ix, path)| RecentFile {
            path: path.clone(),
            opened: Some(1_766_400_000 - ix as u64 * 3600),
        })
        .collect();
    Session {
        recent,
        ..Session::default()
    }
    .save(&f.home)
    .unwrap();
}

fn file_in(f: &Fixture, folder: &str, name: &str) -> PathBuf {
    let dir = f.dir.path().join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, b"x").unwrap();
    path
}

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(selector).expect(selector)
}

fn highlight(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Option<usize> {
    view.read_with(cx, |this, cx| this.start_highlight(cx))
}

/// [`init`], with the extensions whose types the start screen's chips come from.
fn init_typed(cx: &mut TestAppContext) {
    init(cx);
    // The Markdown fixture's guest answers on a thread of its own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::extensions::init_fixtures(
            &[
                "markdown",
                "html",
                "code",
                "media",
                "wordcraft",
                "figcraft",
                "gridcraft",
                "deckcraft",
                "pdfcraft",
            ],
            cx,
        )
    });
}

fn eleven_files(f: &Fixture) -> Vec<PathBuf> {
    let files = [
        ("Projects/alpine-trails", "trail-guide.md"),
        ("Documents/Posters", "summit-poster.figcraft"),
        ("Documents/Cabin", "hut-booking-letter.docx"),
        ("Projects/alpine-trails", "trails.toml"),
        ("Documents/Hiking notes", "packing-list.md"),
        ("Documents/Hiking notes", "weather-notes.md"),
        ("Documents/Hiking notes", "route-ideas.md"),
        ("Projects/alpine-trails", "changelog.md"),
        ("Projects/alpine-trails", "waypoints.json"),
        ("Documents/Hiking notes", "gear-checklist.txt"),
        ("Documents/Cabin", "cabin-agreement.doc"),
    ];
    let paths: Vec<PathBuf> = files.iter().map(|(d, n)| file_in(f, d, n)).collect();
    save_recent(f, &paths);
    paths
}

fn thirty_files(f: &Fixture) -> Vec<PathBuf> {
    let paths: Vec<PathBuf> = (0..30)
        .map(|ix| file_in(f, "many", &format!("note-{ix:02}.md")))
        .collect();
    save_recent(f, &paths);
    paths
}

#[gpui::test]
fn the_design_sizes_hold_at_1100_by_822(cx: &mut TestAppContext) {
    init_typed(cx);
    let f = Fixture::new();
    eleven_files(&f);
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    resize(cx, 1100., 822.);
    let list = bounds(cx, "recent-list");
    assert_eq!(list.size.width, gpui::px(720.));
    assert_eq!(list.origin.x, gpui::px(190.));
    assert_eq!(bounds(cx, "recent-row-0").size.height, gpui::px(51.));
    assert_eq!(bounds(cx, "recent-row-10").size.height, gpui::px(51.));
    let header = bounds(cx, "start-header");
    assert_eq!(header.size.height, gpui::px(40.));
    assert_eq!(header.size.width, gpui::px(720.));
    let footer = bounds(cx, "start-footer");
    assert_eq!(footer.size.height, gpui::px(44.));
    assert_eq!(footer.size.width, gpui::px(720.));
    let window_height = cx.update(|window, _| window.viewport_size().height);
    assert_eq!(footer.bottom(), window_height);
    // The card hugs its rows: 11 rows of 51 px and the two border lines.
    assert_eq!(list.size.height, gpui::px(11. * 51. + 2.));
    assert!(list.bottom() < footer.top());
    assert_eq!(highlight(&view, cx), Some(0));
    // Chips carry counts, and the types present are the design's.
    for chip in [
        "chip-All",
        "chip-Markdown",
        "chip-Text",
        "chip-Code",
        "chip-Documents",
        "chip-Boards",
    ] {
        assert!(cx.debug_bounds(chip).is_some(), "{chip} is drawn");
    }
}

#[gpui::test]
fn return_opens_the_newest_file_on_a_fresh_start_screen(cx: &mut TestAppContext) {
    init_typed(cx);
    let f = Fixture::new();
    eleven_files(&f);
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    redraw(cx);
    assert_eq!(highlight(&view, cx), Some(0));
    cx.simulate_keystrokes("enter");
    assert_eq!(tab_names(&view, cx), ["trail-guide.md"]);
    // The start screen returns with the first row highlighted again.
    cx.simulate_keystrokes("down down");
    dispatch(CloseTab, cx);
    assert_eq!(highlight(&view, cx), Some(0));
}

#[gpui::test]
fn a_folder_filter_lists_that_folder_and_return_opens_its_first_file(cx: &mut TestAppContext) {
    init_typed(cx);
    let f = Fixture::new();
    eleven_files(&f);
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    redraw(cx);
    cx.simulate_keystrokes("down down down");
    view.update_in(cx, |this, window, cx| {
        this.set_start_filter("hiking notes", window, cx)
    });
    redraw(cx);
    assert_eq!(
        start_names(&view, cx),
        [
            "packing-list.md",
            "weather-notes.md",
            "route-ideas.md",
            "gear-checklist.txt"
        ]
    );
    assert_eq!(highlight(&view, cx), Some(0));
    cx.simulate_keystrokes("enter");
    assert_eq!(tab_names(&view, cx), ["packing-list.md"]);
}

#[gpui::test]
fn a_filter_that_matches_nothing_highlights_nothing_and_return_opens_nothing(
    cx: &mut TestAppContext,
) {
    init_typed(cx);
    let f = Fixture::new();
    eleven_files(&f);
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    redraw(cx);
    view.update_in(cx, |this, window, cx| {
        this.set_start_filter("zzz", window, cx)
    });
    redraw(cx);
    assert!(start_names(&view, cx).is_empty());
    assert_eq!(highlight(&view, cx), None);
    assert!(cx.debug_bounds("recent-list").is_none());
    cx.simulate_keystrokes("down enter");
    assert!(tab_names(&view, cx).is_empty());
    assert_eq!(highlight(&view, cx), None);
}

#[gpui::test]
fn the_list_scrolls_inside_its_card_while_header_and_footer_stay(cx: &mut TestAppContext) {
    init_typed(cx);
    let f = Fixture::new();
    thirty_files(&f);
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    resize(cx, 720., 480.);
    let header = bounds(cx, "start-header");
    let footer = bounds(cx, "start-footer");
    let list = bounds(cx, "recent-list");
    assert!(list.bottom() <= footer.top());
    assert_eq!(
        view.read_with(cx, |this, _| this.start_scroll_offset().y),
        gpui::px(0.)
    );
    for _ in 0..20 {
        cx.simulate_keystrokes("down");
        redraw(cx);
    }
    assert_eq!(highlight(&view, cx), Some(20));
    assert!(view.read_with(cx, |this, _| this.start_scroll_offset().y) < gpui::px(0.));
    let row = bounds(cx, "recent-row-20");
    assert!(row.top() >= list.top() && row.bottom() <= list.bottom());
    assert_eq!(bounds(cx, "start-header"), header);
    assert_eq!(bounds(cx, "start-footer"), footer);
    assert_eq!(bounds(cx, "recent-list"), list);
    // A new filter scrolls back to the top.
    view.update_in(cx, |this, window, cx| {
        this.set_start_filter("note", window, cx)
    });
    redraw(cx);
    assert_eq!(
        view.read_with(cx, |this, _| this.start_scroll_offset().y),
        gpui::px(0.)
    );
    assert_eq!(highlight(&view, cx), Some(0));
}

#[gpui::test]
fn with_no_recent_files_the_drop_area_shows_and_a_drop_on_the_header_opens(
    cx: &mut TestAppContext,
) {
    init_typed(cx);
    let f = Fixture::new();
    let file = f.file("b.rs", b"b");
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    resize(cx, 1100., 822.);
    let zone = bounds(cx, "drop-zone");
    assert_eq!(zone.size.height, gpui::px(320.));
    assert_eq!(zone.size.width, gpui::px(720.));
    assert!(cx.debug_bounds("recent-list").is_none());
    assert!(cx.debug_bounds("start-settings").is_some());
    let header = bounds(cx, "start-header");
    let at = gpui::point(header.center().x, header.top() + gpui::px(2.));
    assert!(!zone.contains(&at));
    let dropped = gpui::ExternalPaths(std::iter::once(file.clone()).collect());
    cx.update(|window, cx| {
        for event in [
            gpui::FileDropEvent::Entered {
                position: at,
                paths: dropped,
            },
            gpui::FileDropEvent::Pending { position: at },
            gpui::FileDropEvent::Submit { position: at },
        ] {
            window.dispatch_event(gpui::PlatformInput::FileDrop(event), cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(tab_names(&view, cx), ["b.rs"]);
}

#[gpui::test]
fn a_long_name_and_folder_end_in_an_ellipsis_and_the_time_stays_whole(cx: &mut TestAppContext) {
    init_typed(cx);
    let f = Fixture::new();
    let folder = (0..12)
        .map(|ix| format!("deeply-nested-folder-{ix}"))
        .collect::<Vec<_>>()
        .join("/");
    let long = file_in(
        &f,
        &folder,
        &format!("{}.md", "a-very-long-file-name-".repeat(5)),
    );
    let short = file_in(&f, "short", "short.md");
    save_recent(&f, &[long, short]);
    let (_view, cx, _tx) = open(cx, &f.home, vec![]);
    resize(cx, 720., 480.);
    let list = bounds(cx, "recent-list");
    assert_eq!(list.size.width, gpui::px(656.));
    let name = bounds(cx, "recent-name-0");
    let opened = bounds(cx, "recent-opened-0");
    assert!(name.right() <= opened.left(), "{name:?} {opened:?}");
    assert!(opened.right() <= list.right());
    assert!(opened.size.width > gpui::px(40.));
    for ix in 0..2 {
        let row = cx
            .debug_bounds(["recent-row-0", "recent-row-1"][ix])
            .unwrap();
        assert!(row.left() >= list.left() && row.right() <= list.right());
    }
}

#[gpui::test]
fn the_start_screen_keys_and_buttons_work(cx: &mut TestAppContext) {
    init_typed(cx);
    let f = Fixture::new();
    eleven_files(&f);
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    redraw(cx);
    let filter_text = |view: &Entity<MarginWindow>, cx: &mut VisualTestContext| {
        view.read_with(cx, |this, cx| {
            this.start.filter.read(cx).value().to_string()
        })
    };
    let filter_focused = |view: &Entity<MarginWindow>, cx: &mut VisualTestContext| {
        let state = view.read_with(cx, |this, _| this.start.filter.clone());
        cx.update(|window, cx| state.read(cx).focus_handle(cx).is_focused(window))
    };
    // Arrows move the highlight and stop at both ends.
    cx.simulate_keystrokes("up");
    assert_eq!(highlight(&view, cx), Some(0));
    cx.simulate_keystrokes("down down");
    assert_eq!(highlight(&view, cx), Some(2));
    // Typing goes to the filter, which keeps the arrows.
    cx.simulate_input("trail");
    assert_eq!(filter_text(&view, cx), "trail");
    assert!(filter_focused(&view, cx));
    cx.simulate_keystrokes("down");
    assert_eq!(highlight(&view, cx), Some(1));
    // Escape clears the filter, then leaves it.
    cx.simulate_keystrokes("escape");
    assert_eq!(filter_text(&view, cx), "");
    assert!(filter_focused(&view, cx));
    cx.simulate_keystrokes("escape");
    assert!(!filter_focused(&view, cx));
    // ⌘F focuses it again.
    cx.simulate_keystrokes("secondary-f");
    assert!(filter_focused(&view, cx));
    cx.simulate_keystrokes("escape");
    // ⌘N opens the new-file menu, and New file does the same.
    cx.simulate_keystrokes("secondary-n");
    assert!(view.read_with(cx, |this, _| this.new_file_menu_open()));
    cx.simulate_keystrokes("secondary-n");
    assert!(!view.read_with(cx, |this, _| this.new_file_menu_open()));
    click_at(cx, "new-file");
    assert!(view.read_with(cx, |this, _| this.new_file_menu_open()));
    dispatch(NewFile, cx);
    // ⌘O and Open file ask for a file.
    assert!(!cx.did_prompt_for_paths());
    cx.simulate_keystrokes("secondary-o");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    click_at(cx, "open-file");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    // ⌘, and Settings open Settings.
    cx.simulate_keystrokes("secondary-,");
    assert!(view.read_with(cx, |this, _| this.settings_dialog().is_some()));
    view.update_in(cx, |this, window, cx| this.close_settings(window, cx));
    redraw(cx);
    assert!(view.read_with(cx, |this, _| this.settings_dialog().is_none()));
    click_at(cx, "start-settings");
    assert!(view.read_with(cx, |this, _| this.settings_dialog().is_some()));
}

#[gpui::test]
fn turning_a_chip_on_highlights_the_first_row_again(cx: &mut TestAppContext) {
    init_typed(cx);
    let f = Fixture::new();
    eleven_files(&f);
    let (view, cx, _tx) = open(cx, &f.home, vec![]);
    redraw(cx);
    cx.simulate_keystrokes("down down down");
    assert_eq!(highlight(&view, cx), Some(3));
    view.update(cx, |this, cx| {
        this.set_start_group(
            Some(crate::workspace::start::FileGroup::new("Markdown", 10)),
            cx,
        )
    });
    redraw(cx);
    assert_eq!(highlight(&view, cx), Some(0));
}
