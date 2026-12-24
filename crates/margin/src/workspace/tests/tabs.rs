//! The tabs in the title bar: pills that keep their size under the pointer, and a row that
//! scrolls the active tab into view.

use gpui::{Bounds, Modifiers, Pixels, px, size};

use super::*;

#[test]
fn edge_fades_follow_the_scroll_offset() {
    let none = (false, false);
    // Everything fits.
    assert_eq!(edge_fades(px(0.), px(0.)), none);
    // At the start only the right edge hides tabs.
    assert_eq!(edge_fades(px(0.), px(300.)), (false, true));
    // In between both do.
    assert_eq!(edge_fades(px(-120.), px(300.)), (true, true));
    // At the end only the left edge does.
    assert_eq!(edge_fades(px(-300.), px(300.)), (true, false));
}

fn tab_bounds(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
    view.read_with(cx, |this, _| {
        (0..this.tabs.len())
            .filter_map(|ix| this.tabs_scroll.bounds_for_item(ix))
            .collect()
    })
}

fn files(f: &Fixture, count: usize) -> Vec<PathBuf> {
    (0..count)
        .map(|n| f.file(&format!("file-{n:02}.md"), b"text\n"))
        .collect()
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn a_tab_keeps_its_place_and_width_under_the_pointer(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let (view, cx, _tx) = open(cx, &f.home, files(&f, 4));
    cx.simulate_resize(size(px(1200.), px(800.)));
    draw(cx);
    let before = tab_bounds(&view, cx);
    assert_eq!(before.len(), 4);
    // The active tab is the last one, so the pointer goes over the first, which is inactive.
    let over = before[0].center();
    cx.simulate_mouse_move(over, None, Modifiers::default());
    draw(cx);
    assert_eq!(tab_bounds(&view, cx), before);
    for bounds in &before {
        assert_eq!(bounds.size.height, px(26.));
    }
}

#[gpui::test]
fn the_last_tab_is_in_view_after_cmd_9(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let (view, cx, _tx) = open(cx, &f.home, files(&f, 12));
    cx.simulate_resize(size(px(1200.), px(800.)));
    draw(cx);
    view.update_in(cx, |this, window, cx| this.activate(0, window, cx));
    draw(cx);
    view.update_in(cx, |this, window, cx| this.activate_number(9, window, cx));
    draw(cx);
    draw(cx);
    view.read_with(cx, |this, _| {
        let visible = this.tabs_scroll.bounds();
        // The handle keeps child bounds as laid out, before the scroll offset.
        let mut last = this
            .tabs_scroll
            .bounds_for_item(11)
            .expect("the last tab has bounds");
        last.origin.x += this.tabs_scroll.offset().x;
        assert!(
            last.left() >= visible.left() - px(0.5) && last.right() <= visible.right() + px(0.5),
            "tab {last:?} is outside {visible:?}"
        );
        assert!(this.tabs_scroll.max_offset().x > px(0.), "the row scrolls");
    });
}

fn named(f: &Fixture, names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|n| f.file(n, b"text\n")).collect()
}

fn widths_and_xs(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<(Pixels, Pixels)> {
    view.read_with(cx, |this, _| {
        (0..this.tabs.len())
            .filter_map(|ix| this.tabs_scroll.bounds_for_item(ix))
            .map(|b| (b.size.width, b.origin.x))
            .collect()
    })
}

fn activate_and_draw(view: &Entity<MarginWindow>, cx: &mut VisualTestContext, ix: usize) {
    view.update_in(cx, |this, window, cx| this.activate(ix, window, cx));
    draw(cx);
    draw(cx);
}

#[gpui::test]
fn switching_tabs_moves_nothing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let (view, cx, _tx) = open(cx, &f.home, named(&f, &["a.md", "b.md"]));
    cx.simulate_resize(size(px(1200.), px(800.)));
    activate_and_draw(&view, cx, 0);
    let first = widths_and_xs(&view, cx);
    assert_eq!(first.len(), 2);
    activate_and_draw(&view, cx, 1);
    assert_eq!(widths_and_xs(&view, cx), first);
}

#[gpui::test]
fn tabs_of_any_name_length_keep_their_width_when_active(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let long = format!("{}.md", "n".repeat(47));
    let names = ["a.md", "medium-name-0.md", long.as_str()];
    let (view, cx, _tx) = open(cx, &f.home, named(&f, &names));
    cx.simulate_resize(size(px(1200.), px(800.)));
    activate_and_draw(&view, cx, 0);
    let first = widths_and_xs(&view, cx);
    for ix in 0..names.len() {
        activate_and_draw(&view, cx, ix);
        assert_eq!(widths_and_xs(&view, cx), first, "active tab {ix}");
    }
}

#[gpui::test]
fn inactive_tabs_shrink_to_120_px_or_their_own_width(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let long = |n: usize| format!("{}-long-name-for-the-tab.md", n);
    let names: Vec<String> = (0..12)
        .map(|n| {
            if n % 3 == 0 {
                format!("a{n}.md")
            } else {
                long(n)
            }
        })
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (view, cx, _tx) = open(cx, &f.home, named(&f, &refs));
    cx.simulate_resize(size(px(6000.), px(800.)));
    activate_and_draw(&view, cx, 0);
    let natural = widths_and_xs(&view, cx);
    cx.simulate_resize(size(px(1200.), px(800.)));
    activate_and_draw(&view, cx, 0);
    let narrow = widths_and_xs(&view, cx);
    assert_eq!(narrow.len(), 12);
    // The row is really full: some long tab shrank below its natural width.
    assert!(
        (1..12).any(|ix| narrow[ix].0 < natural[ix].0 - px(0.5)),
        "no tab shrank, so the floor was not exercised"
    );
    // A name slot stops at 200 px, so no tab is wider than the slot plus its chrome.
    assert!(natural.iter().all(|(w, _)| *w <= px(200. + 58.) + px(0.5)));
    // The active tab keeps its natural width.
    assert_eq!(narrow[0].0, natural[0].0);
    for ix in 1..12 {
        let floor = natural[ix].0.min(TAB_MIN_WIDTH);
        assert!(
            narrow[ix].0 >= floor - px(0.5),
            "tab {ix} is {:?}, below {floor:?}",
            narrow[ix].0
        );
    }
}
