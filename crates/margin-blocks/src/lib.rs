//! A text document as a list of blocks, each with the text it shows and a map back to the
//! source bytes.
//!
//! The source stays the only copy of the document. A block keeps the byte range it came from,
//! and every editable piece of text in it (a [`Field`]) maps each shown character back to a
//! byte offset in the source, so an edit in the rendered view becomes a byte-range replacement
//! of the source and nothing else changes.

pub mod edit;
pub mod table;
pub mod text;

use std::ops::Range;

/// Inline formatting of a run of shown text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    /// Raw inline markup or an image's alt text: shown quietly.
    pub quiet: bool,
}

/// A run of shown text with one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub style: Style,
    /// The link target, for links.
    pub url: Option<String>,
}

/// One piece of shown text and where it comes from. A verbatim piece copies its source byte
/// for byte, so offsets inside it map one to one. Any other piece (an escape, an entity, a
/// line break) is atomic: the caret never stops inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seg {
    pub display: Range<usize>,
    pub source: Range<usize>,
    pub verbatim: bool,
}

/// The kind of an inline container, for the formatting shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapKind {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
    Image,
}

/// An inline container: its shown text and its whole source, signs included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wrap {
    pub kind: WrapKind,
    pub display: Range<usize>,
    pub source: Range<usize>,
}

/// Editable text inside a block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub text: String,
    pub segs: Vec<Seg>,
    pub spans: Vec<Span>,
    pub wraps: Vec<Wrap>,
    /// Where typing goes when the field shows nothing.
    pub empty_at: usize,
}

impl Field {
    pub fn empty(at: usize) -> Self {
        Self {
            empty_at: at,
            ..Self::default()
        }
    }

    /// A field that shows `range` of `src` as it is. A `\r\n` line end shows as one line
    /// break the caret can not stop inside.
    pub fn verbatim(src: &str, range: Range<usize>) -> Self {
        let mut field = Self::empty(range.start);
        let mut at = range.start;
        let style = Style::default();
        while at < range.end {
            match src[at..range.end].find("\r\n") {
                Some(0) => {
                    field.push("\n", at..at + 2, false, style, None);
                    at += 2;
                }
                Some(n) => {
                    field.push(&src[at..at + n], at..at + n, true, style, None);
                    at += n;
                }
                None => {
                    field.push(&src[at..range.end], at..range.end, true, style, None);
                    at = range.end;
                }
            }
        }
        field
    }

    /// The first source byte the field shows, or where it would.
    pub fn start(&self) -> usize {
        self.segs.first().map_or(self.empty_at, |s| s.source.start)
    }

    /// The source byte after the last one the field shows.
    pub fn end(&self) -> usize {
        self.segs.last().map_or(self.empty_at, |s| s.source.end)
    }

    pub fn source_range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    pub fn contains(&self, offset: usize) -> bool {
        (self.start()..=self.end()).contains(&offset)
    }

    /// The source offset for a caret at `display`. Between two pieces the caret belongs to the
    /// end of the earlier one, so typing after bold text stays bold.
    pub fn to_source(&self, display: usize) -> usize {
        let Some(first) = self.segs.first() else {
            return self.empty_at;
        };
        if display <= first.display.start {
            return first.source.start;
        }
        for seg in &self.segs {
            if display <= seg.display.end {
                if display == seg.display.end {
                    return seg.source.end;
                }
                if display > seg.display.start {
                    return if seg.verbatim {
                        seg.source.start + (display - seg.display.start)
                    } else {
                        seg.source.end
                    };
                }
                return seg.source.start;
            }
        }
        self.end()
    }

    /// The shown offset for a caret at source `offset`. Hidden signs map to the edge of the
    /// shown text next to them.
    pub fn to_display(&self, offset: usize) -> usize {
        let mut last = 0;
        for seg in &self.segs {
            if offset < seg.source.start {
                return last;
            }
            if offset <= seg.source.end {
                return if seg.verbatim {
                    seg.display.start + (offset - seg.source.start)
                } else if offset == seg.source.start {
                    seg.display.start
                } else {
                    seg.display.end
                };
            }
            last = seg.display.end;
        }
        last
    }

    /// The source bytes behind shown `range`, widened to whole atomic pieces.
    pub fn source_for(&self, range: Range<usize>) -> Range<usize> {
        let mut start = self.to_source(range.start);
        // A caret at a boundary maps to the earlier piece's end; a range starting there
        // starts at the later piece's start, so hidden signs between stay out.
        if let Some(seg) = self.segs.iter().find(|s| s.display.start == range.start) {
            start = seg.source.start;
        }
        for seg in &self.segs {
            if !seg.verbatim && seg.display.start < range.start && range.start < seg.display.end {
                start = seg.source.start;
            }
        }
        let end = self.to_source(range.end);
        start.min(end)..end
    }

    /// The innermost container of `kind` whose shown text covers `range`.
    pub fn wrap_around(&self, kind: WrapKind, range: &Range<usize>) -> Option<&Wrap> {
        self.wraps
            .iter()
            .filter(|w| {
                w.kind == kind && w.display.start <= range.start && range.end <= w.display.end
            })
            .min_by_key(|w| w.display.len())
    }

    /// The style at shown `offset`, for the character before it.
    pub fn style_at(&self, offset: usize) -> Style {
        self.spans
            .iter()
            .find(|s| s.range.start < offset && offset <= s.range.end)
            .map(|s| s.style)
            .unwrap_or_default()
    }

    pub fn push(
        &mut self,
        text: &str,
        source: Range<usize>,
        verbatim: bool,
        style: Style,
        url: Option<&str>,
    ) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        let display = start..self.text.len();
        self.segs.push(Seg {
            display: display.clone(),
            source,
            verbatim,
        });
        let url = url.map(str::to_string);
        match self.spans.last_mut() {
            Some(last) if last.style == style && last.url == url && last.range.end == start => {
                last.range.end = display.end;
            }
            _ => self.spans.push(Span {
                range: display,
                style,
                url,
            }),
        }
    }
}

/// How a table column lines up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Paragraph,
    Heading(u8),
    /// A list item. `marker` is what the gutter shows: a bullet or the item's number.
    Item {
        ordered: bool,
        marker: String,
        /// The task box and the source of its `[ ]` or `[x]`.
        task: Option<(bool, Range<usize>)>,
    },
    /// A code block. Fenced blocks have two fields, the info string and the code; indented
    /// blocks only the code.
    Code {
        fenced: bool,
        lang: String,
    },
    /// A table, its fields the cells row by row.
    Table {
        aligns: Vec<Align>,
        rows: Vec<usize>,
    },
    Rule,
    Image {
        src: String,
        alt: String,
    },
    /// Front matter, raw markup or anything else shown as its source.
    Raw {
        label: &'static str,
    },
    /// An empty paragraph: a blank line the caret can sit on.
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    /// From the start of the block's first line to the end of its last line, without the
    /// line end.
    pub range: Range<usize>,
    /// Quote nesting.
    pub quote: usize,
    /// List nesting: 1 for a top-level item, 2 for an item inside it, and the same for
    /// paragraphs that continue an item.
    pub indent: usize,
    pub fields: Vec<Field>,
    /// A blank line separates this block from the one before.
    pub gap_before: bool,
}

impl Block {
    /// Moves every source offset in the block by `delta` bytes. Shown offsets stay.
    pub fn shift(&mut self, delta: isize) {
        let by = |n: usize| (n as isize + delta) as usize;
        let range = |r: &mut Range<usize>| *r = by(r.start)..by(r.end);
        range(&mut self.range);
        if let Kind::Item {
            task: Some((_, source)),
            ..
        } = &mut self.kind
        {
            range(source);
        }
        for field in &mut self.fields {
            field.empty_at = by(field.empty_at);
            for seg in &mut field.segs {
                range(&mut seg.source);
            }
            for wrap in &mut field.wraps {
                range(&mut wrap.source);
            }
        }
    }

    /// Makes the block describe the source after `range` became `len` bytes, as far as it can
    /// without parsing: offsets move, and a change inside one verbatim piece of one field
    /// edits the shown text too. Anything else leaves the shown text for the parser's
    /// answer to fix. `grows` lets the block's end take text typed at its very end.
    ///
    /// Returns false when a field's pieces do not match its shown text, so the change could not
    /// be followed. The block is then out of step with the source and needs [`Block::refit`].
    pub fn patch(&mut self, range: &Range<usize>, text: &str, grows: bool) -> bool {
        let mut fit = true;
        let delta = text.len() as isize - range.len() as isize;
        let new_end = range.start + text.len();
        let map = |pos: usize, end: bool| -> usize {
            if pos < range.start || (pos == range.start && !(end && grows && range.is_empty())) {
                pos
            } else if pos >= range.end && !(pos == range.end && range.is_empty() && end && grows) {
                (pos as isize + delta) as usize
            } else {
                new_end
            }
        };
        let inside = range.start >= self.range.start && range.end <= self.range.end;
        let simple = inside && !text.contains(['\n', '\r']);
        let mut shown = None;
        if simple {
            for (ix, field) in self.fields.iter().enumerate() {
                let fits = field.segs.iter().any(|s| {
                    s.verbatim && s.source.start <= range.start && range.end <= s.source.end
                }) || (field.segs.is_empty()
                    && range.is_empty()
                    && range.start == field.empty_at);
                if fits {
                    shown = Some(ix);
                    break;
                }
            }
        }
        let on_range = |r: &mut Range<usize>, whole: bool| {
            r.start = map(r.start, false);
            r.end = map(r.end, whole);
        };
        on_range(&mut self.range, true);
        if let Kind::Item {
            task: Some((_, source)),
            ..
        } = &mut self.kind
        {
            on_range(source, false);
        }
        for (ix, field) in self.fields.iter_mut().enumerate() {
            let mut target = shown == Some(ix);
            if target && !fits_text(field, range) {
                // The pieces claim bytes the shown text does not have.
                fit = false;
                target = false;
            }
            let old_empty = field.empty_at;
            field.empty_at = map(old_empty, false);
            if target && field.segs.is_empty() {
                let display = 0..text.len();
                field.text = text.to_string();
                field.segs.push(Seg {
                    display: display.clone(),
                    source: range.start..new_end,
                    verbatim: true,
                });
                field.spans.push(Span {
                    range: display,
                    style: Style::default(),
                    url: None,
                });
                continue;
            }
            if target {
                // The piece that holds the change.
                let Some(at) = field.segs.iter().position(|s| {
                    s.verbatim && s.source.start <= range.start && range.end <= s.source.end
                }) else {
                    continue;
                };
                let seg = field.segs[at].clone();
                let d_start = seg.display.start + (range.start - seg.source.start);
                let d_end = d_start + range.len();
                field.text.replace_range(d_start..d_end, text);
                let ddelta = delta;
                let shown_map = |pos: usize, end: bool| -> usize {
                    if pos < d_start || (pos == d_start && !(end && range.is_empty())) {
                        pos
                    } else if pos >= d_end && !(pos == d_end && range.is_empty() && end) {
                        (pos as isize + ddelta) as usize
                    } else {
                        d_start + text.len()
                    }
                };
                for (i, s) in field.segs.iter_mut().enumerate() {
                    if i < at {
                        continue;
                    }
                    if i == at {
                        s.source.end = (s.source.end as isize + delta) as usize;
                        s.display.end = (s.display.end as isize + delta) as usize;
                    } else {
                        // Every later piece starts at or after the end of the one that holds
                        // the change, so it moves whole, also when the change sat on their edge.
                        let by = |n: usize| (n as isize + delta) as usize;
                        s.source = by(s.source.start)..by(s.source.end);
                        s.display = by(s.display.start)..by(s.display.end);
                    }
                }
                for span in &mut field.spans {
                    span.range =
                        shown_map(span.range.start, false)..shown_map(span.range.end, true);
                }
                for wrap in &mut field.wraps {
                    wrap.display =
                        shown_map(wrap.display.start, false)..shown_map(wrap.display.end, true);
                    wrap.source = map(wrap.source.start, false)..map(wrap.source.end, true);
                }
                continue;
            }
            for seg in &mut field.segs {
                // A change over a piece that the shown text did not follow leaves the piece
                // showing old bytes. It is no longer a verbatim copy, so a later edit inside it
                // must not be mapped one to one.
                let touched = if range.is_empty() {
                    seg.source.start < range.start && range.start < seg.source.end
                } else {
                    seg.source.start < range.end && range.start < seg.source.end
                };
                if touched {
                    seg.verbatim = false;
                }
                on_range(&mut seg.source, false);
            }
            for wrap in &mut field.wraps {
                on_range(&mut wrap.source, true);
            }
        }
        fit
    }

    /// Rebuilds every field as plain source text, for a block whose pieces no longer match its
    /// shown text. The caret and the drawing stay inside `src` until the parser answers again.
    pub fn refit(&mut self, src: &str) {
        let floor = |mut at: usize| {
            at = at.min(src.len());
            while !src.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        let start = floor(self.range.start);
        let end = floor(self.range.end).max(start);
        self.range = start..end;
        if let [field] = self.fields.as_mut_slice() {
            // One field: it shows the whole block, signs included.
            *field = Field::verbatim(src, start..end);
            return;
        }
        for field in &mut self.fields {
            let from = floor(field.start()).clamp(start, end);
            let to = floor(field.end()).clamp(from, end);
            *field = Field::verbatim(src, from..to);
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(
            self.kind,
            Kind::Paragraph | Kind::Heading(_) | Kind::Item { .. } | Kind::Empty
        )
    }

    pub fn field(&self) -> Option<&Field> {
        self.fields.first()
    }

    /// The code field of a code block.
    pub fn code_field(&self) -> Option<&Field> {
        match self.kind {
            Kind::Code { fenced: true, .. } => self.fields.get(1),
            Kind::Code { fenced: false, .. } => self.fields.first(),
            _ => None,
        }
    }
}

/// Whether the piece of `field` that a change inside it lands in lies inside the shown text, on
/// character boundaries.
fn fits_text(field: &Field, range: &Range<usize>) -> bool {
    if field.segs.is_empty() {
        return true;
    }
    let Some(seg) = field
        .segs
        .iter()
        .find(|s| s.verbatim && s.source.start <= range.start && range.end <= s.source.end)
    else {
        return false;
    };
    let d_start = seg.display.start + (range.start - seg.source.start);
    let d_end = d_start + range.len();
    seg.display.end <= field.text.len()
        && d_end <= field.text.len()
        && field.text.is_char_boundary(d_start)
        && field.text.is_char_boundary(d_end)
}

/// The parsed document.
#[derive(Clone, Debug, Default)]
pub struct Doc {
    pub src: String,
    pub blocks: Vec<Block>,
    line_starts: Vec<usize>,
    /// The file's line end, `\n` or `\r\n`.
    pub nl: &'static str,
}

/// A caret position: a field in a block, and a shown offset in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub block: usize,
    pub field: usize,
}

impl Doc {
    /// Applies an edit and the blocks an extension's parser returned for it: the text of
    /// `range` becomes `text`, blocks `first..first + removed` become `blocks`, and every
    /// later block moves by the change in length. The result equals what a parser gives for the new
    /// text when the parser is right.
    pub fn apply_splice(
        &mut self,
        range: Range<usize>,
        text: &str,
        first: usize,
        removed: usize,
        blocks: Vec<Block>,
    ) {
        self.drop_placeholder();
        let first = first.min(self.blocks.len());
        let shift = text.len() as isize - range.len() as isize;
        self.src.replace_range(range, text);
        let end = (first + removed).min(self.blocks.len());
        let added = blocks.len();
        self.blocks.splice(first.min(end)..end, blocks);
        if shift != 0 {
            for block in self.blocks.iter_mut().skip(first + added) {
                block.shift(shift);
            }
        }
        self.line_starts.clear();
        self.line_starts.push(0);
        self.line_starts
            .extend(self.src.match_indices('\n').map(|(ix, _)| ix + 1));
        self.nl = match self.src.find('\n') {
            Some(ix) if ix > 0 && self.src.as_bytes()[ix - 1] == b'\r' => "\r\n",
            _ => "\n",
        };
        self.fill_placeholder();
    }

    /// An empty document has no block from a parser, but the caret needs a line to stand on. This
    /// gives it one, an empty paragraph. It is dropped when the text is no longer empty, and the
    /// parser never returns it, so the document and the parser count the same blocks.
    fn fill_placeholder(&mut self) {
        if self.src.is_empty() && self.blocks.is_empty() {
            self.blocks.push(Block {
                kind: Kind::Empty,
                range: 0..0,
                quote: 0,
                indent: 1,
                fields: vec![Field::empty(0)],
                gap_before: false,
            });
        }
    }

    fn drop_placeholder(&mut self) {
        if self.src.is_empty()
            && self.blocks.len() == 1
            && self.blocks[0].kind == Kind::Empty
            && self.blocks[0].range == (0..0)
        {
            self.blocks.clear();
        }
    }

    /// Replaces blocks `first..first + removed` with `blocks`, which a parser made of the text as
    /// it is. The text is not touched.
    pub fn replace_blocks(&mut self, first: usize, removed: usize, blocks: Vec<Block>) {
        self.drop_placeholder();
        let first = first.min(self.blocks.len());
        let end = (first + removed).min(self.blocks.len());
        self.blocks.splice(first..end, blocks);
        self.fill_placeholder();
    }

    /// Makes the document describe the source after `range` became `text`, without parsing.
    /// The blocks stay as many as they were. A parser's answer for the new text replaces the
    /// blocks this could not describe.
    ///
    /// Returns false when the document could not follow the change exactly: the range does not
    /// fit the source, or a block did not fit. In the first case the source is left as it was and
    /// the caller must take the text from its own copy. In the second the source has the change
    /// and the misfit blocks are plain source text, until a new parse replaces them.
    pub fn patch(&mut self, range: Range<usize>, text: &str) -> bool {
        if range.start > range.end
            || range.end > self.src.len()
            || !self.src.is_char_boundary(range.start)
            || !self.src.is_char_boundary(range.end)
        {
            return false;
        }
        self.drop_placeholder();
        let owner = self
            .blocks
            .iter()
            .position(|b| b.range.start <= range.start && range.end <= b.range.end);
        let mut misfit = Vec::new();
        for (ix, block) in self.blocks.iter_mut().enumerate() {
            if !block.patch(&range, text, owner == Some(ix)) {
                misfit.push(ix);
            }
        }
        self.src.replace_range(range, text);
        for ix in &misfit {
            if let Some(block) = self.blocks.get_mut(*ix) {
                block.refit(&self.src);
            }
        }
        self.line_starts.clear();
        self.line_starts.push(0);
        self.line_starts
            .extend(self.src.match_indices('\n').map(|(ix, _)| ix + 1));
        self.nl = match self.src.find('\n') {
            Some(ix) if ix > 0 && self.src.as_bytes()[ix - 1] == b'\r' => "\r\n",
            _ => "\n",
        };
        self.fill_placeholder();
        misfit.is_empty()
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.line_starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1)
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.line_starts
            .get(line)
            .copied()
            .unwrap_or(self.src.len())
    }

    /// The end of `line`'s text, before its line end.
    pub fn line_end(&self, line: usize) -> usize {
        let end = match self.line_starts.get(line + 1) {
            Some(next) => next - 1,
            None => self.src.len(),
        };
        let start = self.line_start(line);
        if end > start && self.src.as_bytes()[end - 1] == b'\r' {
            end - 1
        } else {
            end
        }
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn line_text(&self, line: usize) -> &str {
        &self.src[self.line_start(line)..self.line_end(line)]
    }

    /// Every place a caret can be, in document order.
    pub fn spots(&self) -> impl Iterator<Item = Spot> + '_ {
        self.blocks
            .iter()
            .enumerate()
            .flat_map(|(block, b)| (0..b.fields.len()).map(move |field| Spot { block, field }))
    }

    pub fn field(&self, spot: Spot) -> Option<&Field> {
        self.blocks.get(spot.block)?.fields.get(spot.field)
    }

    /// The field a caret at source `offset` is in. `hint` breaks ties, for an offset two
    /// fields share.
    pub fn spot_for(&self, offset: usize, hint: Option<Spot>) -> Option<Spot> {
        if let Some(hint) = hint
            && self.field(hint).is_some_and(|f| f.contains(offset))
        {
            return Some(hint);
        }
        // The block whose range starts at or before the offset, searching back.
        let ix = self
            .blocks
            .partition_point(|b| b.range.start <= offset)
            .saturating_sub(1);
        let lo = ix.saturating_sub(2);
        let hi = (ix + 3).min(self.blocks.len());
        for block in (lo..hi).rev() {
            for (field, f) in self.blocks[block].fields.iter().enumerate().rev() {
                if f.contains(offset) {
                    return Some(Spot { block, field });
                }
            }
        }
        // Not in any field: the nearest one before, or the first.
        let mut best = None;
        for spot in self.spots() {
            let Some(field) = self.field(spot) else {
                continue;
            };
            if field.start() <= offset {
                best = Some(spot);
            } else {
                return best.or(Some(spot));
            }
        }
        best
    }

    /// The next caret position after `spot`, or before it with `back`.
    pub fn step(&self, spot: Spot, back: bool) -> Option<Spot> {
        let all: Vec<Spot> = self.spots().collect();
        let ix = all.iter().position(|s| *s == spot)?;
        if back {
            ix.checked_sub(1).and_then(|i| all.get(i)).copied()
        } else {
            all.get(ix + 1).copied()
        }
    }

    /// The index of the block containing source `offset`.
    pub fn block_at(&self, offset: usize) -> Option<usize> {
        let ix = self.blocks.partition_point(|b| b.range.start <= offset);
        ix.checked_sub(1)
    }
}

/// Whether `text` is an ordered list sign: digits and a `.` or `)`.
pub fn is_number_sign(text: &str) -> bool {
    text.strip_suffix(['.', ')'])
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

impl Doc {
    /// A document of `src` with `blocks` a parser made of it.
    pub fn from_parts(src: &str, blocks: Vec<Block>) -> Self {
        let nl = match src.find('\n') {
            Some(ix) if ix > 0 && src.as_bytes()[ix - 1] == b'\r' => "\r\n",
            _ => "\n",
        };
        let mut line_starts = vec![0];
        line_starts.extend(src.match_indices('\n').map(|(ix, _)| ix + 1));
        let mut doc = Self {
            src: src.to_string(),
            blocks,
            line_starts,
            nl,
        };
        doc.fill_placeholder();
        doc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A paragraph whose field shows `parts` as one verbatim piece each, as a parser makes it
    /// when it splits at an escape or a sign.
    fn paragraph(parts: &[&str]) -> Doc {
        let src: String = parts.concat();
        let mut field = Field::empty(0);
        let mut at = 0;
        for part in parts {
            field.push(part, at..at + part.len(), true, Style::default(), None);
            at += part.len();
        }
        let block = Block {
            kind: Kind::Paragraph,
            range: 0..src.len(),
            quote: 0,
            indent: 1,
            fields: vec![field],
            gap_before: false,
        };
        Doc::from_parts(&src, vec![block])
    }

    /// Every block, piece and shown text lies inside the source, and a verbatim piece shows the
    /// bytes it comes from.
    fn assert_agrees(doc: &Doc) {
        for block in &doc.blocks {
            assert!(block.range.end <= doc.src.len(), "{block:?}");
            for field in &block.fields {
                for pair in field.segs.windows(2) {
                    assert!(pair[0].source.end <= pair[1].source.start, "{pair:?}");
                    assert!(pair[0].display.end <= pair[1].display.start, "{pair:?}");
                }
                for seg in &field.segs {
                    assert!(seg.source.end <= doc.src.len(), "{seg:?}");
                    assert!(seg.display.end <= field.text.len(), "{seg:?}");
                    if seg.verbatim {
                        assert_eq!(
                            field.text.get(seg.display.clone()),
                            doc.src.get(seg.source.clone()),
                            "{seg:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn an_edit_over_two_pieces_does_not_leave_a_later_edit_out_of_range() {
        // "ab" "c" "de": delete "bc" across two pieces, type at the new spot, then at the end.
        // The pieces kept their old shown length, so the last edit used to reach past the text
        // and panic with "range end index 7 out of range for slice of length 6" at the logged site.
        let mut doc = paragraph(&["ab", "c", "de"]);
        doc.patch(1..3, "");
        doc.patch(1..1, "x");
        doc.patch(4..4, "x");
        assert_eq!(doc.src, "axdex");
        assert_agrees(&doc);
    }

    #[test]
    fn typing_on_the_edge_between_two_pieces_moves_the_next_piece() {
        // "ab" "c": a key typed between the pieces used to leave the second one overlapping the
        // first, which left later edits mapped onto the wrong text.
        let mut doc = paragraph(&["ab", "c"]);
        doc.patch(2..2, "x");
        assert_agrees(&doc);
        doc.patch(4..4, "y");
        doc.patch(4..4, "z");
        assert_eq!(doc.src, "abxczy");
        assert_agrees(&doc);
    }

    #[test]
    fn a_piece_longer_than_its_text_is_refitted_and_the_edit_is_kept() {
        let mut doc = paragraph(&["abc"]);
        // The shown text lost a byte the piece still claims.
        doc.blocks[0].fields[0].text.pop();
        assert!(!doc.patch(3..3, "x"));
        assert_eq!(doc.src, "abcx");
        assert_agrees(&doc);
        assert_eq!(doc.blocks[0].fields[0].text, "abcx");
    }

    #[test]
    fn an_edit_inside_a_multi_byte_character_of_the_text_is_refitted() {
        let mut doc = paragraph(&["a\u{e9}b"]);
        // The shown text is off by one byte, so the mapped range falls inside the \u{e9}.
        doc.blocks[0].fields[0].text = "\u{e9}ab".into();
        assert!(!doc.patch(1..1, "x"));
        assert_eq!(doc.src, "ax\u{e9}b");
        assert_agrees(&doc);
        let mut doc = paragraph(&["a\u{1f600}b"]);
        doc.blocks[0].fields[0].text = "\u{1f600}ab".into();
        assert!(!doc.patch(1..1, "x"));
        assert_agrees(&doc);
    }

    #[test]
    fn a_range_that_does_not_fit_the_source_leaves_it_alone() {
        let mut doc = paragraph(&["a\u{e9}b"]);
        assert!(!doc.patch(2..2, "x"));
        assert!(!doc.patch(9..9, "x"));
        assert_eq!(doc.src, "a\u{e9}b");
    }

    #[test]
    fn random_edits_keep_blocks_and_source_in_step() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        for _ in 0..3000 {
            let parts = ["ab", "c", "d\u{e9}", "f"];
            let k = 1 + next(4);
            let mut doc = paragraph(&parts[..k]);
            let mut edits = Vec::new();
            for _ in 0..8 {
                let len = doc.src.len();
                let from = next(len + 1);
                let to = (from + next(4)).min(len);
                let text = ["x", "yz", "", "\u{1f600}"][next(4)];
                if !doc.src.is_char_boundary(from) || !doc.src.is_char_boundary(to) {
                    continue;
                }
                edits.push((from..to, text));
                doc.patch(from..to, text);
                let ok =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| assert_agrees(&doc)));
                assert!(ok.is_ok(), "pieces {k}, edits {edits:?}, doc {doc:?}");
            }
        }
    }
}
