//! The install card: the file type chips wrap inside the card.

use super::*;
use crate::extensions::catalog;

type Bounds = gpui::Bounds<gpui::Pixels>;

const WORD: &[&str] = &[
    "*.doc", "*.docm", "*.docx", "*.dot", "*.dotm", "*.dotx", "*.odt", "*.rtf",
];

/// Registers an uninstalled catalog extension for `selector` and returns the file to open.
fn setup(cx: &mut TestAppContext, f: &Fixture, selector: &[&str], file: &str) -> PathBuf {
    init(cx);
    let catalog =
        catalog::packed_with_selector_for_tests(f.dir.path(), "wordcraft", "0.1.0", true, selector);
    let installs = f.home.join("extensions");
    cx.update(|cx| {
        ExtensionHost::init_with(Vec::new(), cx);
        ExtensionHost::set_catalog_for_tests(catalog, installs, cx);
    });
    f.file(file, b"x")
}

fn settle(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
    settle(cx);
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds {
    cx.debug_bounds(selector).expect(selector)
}

fn chips(cx: &mut VisualTestContext, count: usize) -> Vec<Bounds> {
    (0..count)
        .map(|ix| bounds(cx, Box::leak(format!("install-chip-{ix}").into_boxed_str())))
        .collect()
}

fn assert_inside(cx: &mut VisualTestContext, count: usize) {
    let card = bounds(cx, "install-card");
    let eps = gpui::px(0.5);
    let (left, right) = (card.left() + gpui::px(16.), card.right() - gpui::px(16.));
    for (ix, chip) in chips(cx, count).iter().enumerate() {
        assert!(
            chip.left() >= left - eps && chip.right() <= right + eps,
            "chip {ix} {chip:?} outside {left:?}..{right:?}"
        );
    }
}

#[gpui::test]
fn eight_chips_wrap_inside_the_card(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let doc = setup(cx, &f, WORD, "letter.docx");
    let (_view, cx, _tx) = open(cx, &f.home, vec![doc]);
    settle(cx);
    assert_inside(cx, 8);
    let chips = chips(cx, 8);
    assert!(
        chips[7].top() > chips[0].top(),
        "chips take more than one line"
    );
    let second = chips
        .iter()
        .find(|c| c.top() > chips[0].top())
        .expect("a second line");
    assert_eq!(second.left(), chips[0].left());
    let label = bounds(cx, "install-opens-label");
    assert_eq!(label.top(), chips[0].top());
}

#[gpui::test]
fn two_chips_share_one_line(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let sheet = setup(cx, &f, &["*.xlsx", "*.csv"], "budget.xlsx");
    let (_view, cx, _tx) = open(cx, &f.home, vec![sheet]);
    settle(cx);
    assert_inside(cx, 2);
    let chips = chips(cx, 2);
    assert_eq!(chips[0].top(), chips[1].top());
    let label = bounds(cx, "install-opens-label");
    assert_eq!(label.size.height, gpui::px(16.));
    assert_eq!(chips[0].size.height, gpui::px(16.));
    let facts = bounds(cx, "install-facts");
    assert_eq!(facts.size.height, gpui::px(16.), "facts row is one line");
}

#[gpui::test]
fn chips_stay_inside_when_narrow_and_with_the_widest_chat(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let doc = setup(cx, &f, WORD, "letter.docx");
    let (view, cx, _tx) = open(cx, &f.home, vec![doc]);
    resize(cx, 640., 600.);
    assert_inside(cx, 8);
    resize(cx, 1100., 800.);
    view.update(cx, |this, _| {
        this.chat_hidden = false;
        this.chat_width = crate::theme::CHAT_MAX;
    });
    settle(cx);
    assert_inside(cx, 8);
    resize(cx, 640., 600.);
    assert_inside(cx, 8);
}
