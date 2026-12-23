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
