//! One field's text, drawn with its selection, caret and inline-code backgrounds, and
//! recorded so the view can hit-test it and move the caret by lines.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, LayoutId, Pixels,
    Point, SharedString, StyledText, TextLayout, TextRun, Window, fill, point, px, size,
};

use super::doc::Spot;

/// A field as painted in the last frame.
#[derive(Clone)]
pub struct Painted {
    pub spot: Spot,
    pub bounds: Bounds<Pixels>,
    pub layout: TextLayout,
    pub len: usize,
}

impl Painted {
    /// The shown offset nearest to `position`.
    pub fn index_for(&self, position: Point<Pixels>) -> usize {
        let line = self.layout.line_height();
        let y = position
            .y
            .clamp(self.bounds.top(), self.bounds.bottom() - px(1.).min(line));
        let x = position.x.clamp(self.bounds.left(), self.bounds.right());
        match self.layout.index_for_position(point(x, y)) {
            Ok(ix) | Err(ix) => ix.min(self.len),
        }
    }

    /// Where the caret at `index` is drawn, its top left corner.
    pub fn position_for(&self, index: usize) -> Point<Pixels> {
        self.layout
            .position_for_index(index.min(self.len))
            .unwrap_or(self.bounds.origin)
    }

    pub fn line_height(&self) -> Pixels {
        self.layout.line_height()
    }
}

/// The colours a field paints with.
#[derive(Clone, Copy)]
pub struct FieldColors {
    pub selection: Hsla,
    pub caret: Hsla,
    pub code_bg: Hsla,
    pub find: Hsla,
}

/// `runs` made to cover exactly `text`, each run ending on a character boundary. The spans of a
/// field can lag behind its text for a moment after a change the view could not follow; drawing
/// them must not panic while the parser's answer is on its way.
fn fit_runs(runs: Vec<TextRun>, text: &str) -> Vec<TextRun> {
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len());
    let mut at = 0;
    for mut run in runs {
        let mut end = (at + run.len).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        run.len = end - at;
        at = end;
        if run.len > 0 {
            out.push(run);
        }
    }
    if at < text.len() {
        if let Some(last) = out.last_mut() {
            last.len += text.len() - at;
        } else {
            out.push(TextRun {
                len: text.len(),
                ..TextRun::default()
            });
        }
    }
    out
}

pub struct FieldText {
    spot: Spot,
    text: StyledText,
    len: usize,
    selection: Option<Range<usize>>,
    /// Selected but empty: drawn as a thin mark.
    empty_selected: bool,
    caret: Option<usize>,
    code: Vec<Range<usize>>,
    found: Vec<Range<usize>>,
    colors: FieldColors,
    registry: Rc<RefCell<Vec<Painted>>>,
    /// Where the caret was drawn, for the slash menu.
    caret_out: Option<Rc<RefCell<Option<Bounds<Pixels>>>>>,
}

impl FieldText {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        spot: Spot,
        text: SharedString,
        runs: Vec<TextRun>,
        colors: FieldColors,
        registry: Rc<RefCell<Vec<Painted>>>,
    ) -> Self {
        let len = text.len();
        let runs = fit_runs(runs, &text);
        Self {
            spot,
            text: StyledText::new(text).with_runs(runs),
            len,
            selection: None,
            empty_selected: false,
            caret: None,
            code: Vec::new(),
            found: Vec::new(),
            colors,
            registry,
            caret_out: None,
        }
    }

    pub fn selection(mut self, range: Option<Range<usize>>, empty_selected: bool) -> Self {
        self.selection = range.filter(|r| !r.is_empty());
        self.empty_selected = empty_selected;
        self
    }

    pub fn caret(mut self, at: Option<usize>, out: Rc<RefCell<Option<Bounds<Pixels>>>>) -> Self {
        self.caret = at;
        self.caret_out = Some(out);
        self
    }

    pub fn code_spans(mut self, ranges: Vec<Range<usize>>) -> Self {
        self.code = ranges;
        self
    }

    pub fn found(mut self, ranges: Vec<Range<usize>>) -> Self {
        self.found = ranges;
        self
    }
}

/// The rectangles covering shown `range` of a laid-out text.
pub fn range_rects(
    layout: &TextLayout,
    bounds: Bounds<Pixels>,
    range: Range<usize>,
    len: usize,
) -> Vec<Bounds<Pixels>> {
    let line = layout.line_height();
    let start = range.start.min(len);
    let end = range.end.min(len);
    let (Some(a), Some(b)) = (
        layout.position_for_index(start),
        layout.position_for_index(end),
    ) else {
        return Vec::new();
    };
    if (a.y - b.y).abs() < px(0.5) {
        return vec![Bounds::new(a, size((b.x - a.x).max(px(0.)), line))];
    }
    let mut rects = vec![Bounds::new(a, size(bounds.right() - a.x, line))];
    let mut y = a.y + line;
    while y + px(0.5) < b.y {
        rects.push(Bounds::new(
            point(bounds.left(), y),
            size(bounds.size.width, line),
        ));
        y += line;
    }
    rects.push(Bounds::new(
        point(bounds.left(), b.y),
        size(b.x - bounds.left(), line),
    ));
    rects
}

impl Element for FieldText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .prepaint(id, inspector_id, bounds, state, window, cx);
        self.registry.borrow_mut().push(Painted {
            spot: self.spot,
            bounds,
            layout: self.text.layout().clone(),
            len: self.len,
        });
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.text.layout().clone();
        for range in &self.code {
            for rect in range_rects(&layout, bounds, range.clone(), self.len) {
                let rect = Bounds::new(
                    point(rect.origin.x - px(3.), rect.origin.y + px(1.)),
                    size(rect.size.width + px(6.), rect.size.height - px(2.)),
                );
                window.paint_quad(fill(rect, self.colors.code_bg).corner_radii(px(4.)));
            }
        }
        for range in &self.found {
            for rect in range_rects(&layout, bounds, range.clone(), self.len) {
                window.paint_quad(fill(rect, self.colors.find).corner_radii(px(2.)));
            }
        }
        if let Some(range) = &self.selection {
            for rect in range_rects(&layout, bounds, range.clone(), self.len) {
                window.paint_quad(fill(rect, self.colors.selection));
            }
        } else if self.empty_selected {
            let line = layout.line_height();
            window.paint_quad(fill(
                Bounds::new(bounds.origin, size(px(6.), line)),
                self.colors.selection,
            ));
        }
        self.text
            .paint(id, inspector_id, bounds, state, prepaint, window, cx);
        if let Some(at) = self.caret {
            let line = layout.line_height();
            let origin = layout
                .position_for_index(at.min(self.len))
                .unwrap_or(bounds.origin);
            let caret = Bounds::new(origin, size(px(1.5), line));
            window.paint_quad(fill(caret, self.colors.caret));
            if let Some(out) = &self.caret_out {
                *out.borrow_mut() = Some(caret);
            }
        }
    }
}
