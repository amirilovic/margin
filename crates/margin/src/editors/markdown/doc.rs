//! Markdown source as a list of blocks, each with the text it shows and a map back to the
//! source bytes.
//!
//! The source stays the only copy of the document. A block keeps the byte range it came from,
//! and every editable piece of text in it (a [`Field`]) maps each shown character back to a
//! byte offset in the source, so an edit in the rendered view becomes a byte-range replacement
//! of the source and nothing else changes.

use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// Inline formatting of a run of shown text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    /// Raw inline HTML or an image's alt text: shown quietly.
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
    fn empty(at: usize) -> Self {
        Self {
            empty_at: at,
            ..Self::default()
        }
    }

    /// A field that shows `range` of `src` as it is. A `\r\n` line end shows as one line
    /// break the caret can not stop inside.
    fn verbatim(src: &str, range: Range<usize>) -> Self {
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

    fn push(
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
    /// Front matter, raw HTML or anything else shown as its source.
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
    pub fn parse(src: &str) -> Self {
        let nl = match src.find('\n') {
            Some(ix) if ix > 0 && src.as_bytes()[ix - 1] == b'\r' => "\r\n",
            _ => "\n",
        };
        let mut line_starts = vec![0];
        line_starts.extend(src.match_indices('\n').map(|(ix, _)| ix + 1));
        let mut builder = Builder::new(src);
        let options = Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
        for (event, range) in Parser::new_ext(src, options).into_offset_iter() {
            builder.event(event, range);
        }
        builder.flush();
        let mut doc = Self {
            src: src.to_string(),
            blocks: Vec::new(),
            line_starts,
            nl,
        };
        let blocks = builder
            .blocks
            .into_iter()
            .flat_map(|block| doc.split_bare_marker(block))
            .map(|block| doc.unsigned(block))
            .collect();
        doc.blocks = doc.with_gaps(blocks);
        doc
    }

    /// A heading or list item that is only its sign, with no space after it yet (`#`, `-`,
    /// `1.`), shows as the typed text: the sign takes effect when the space is typed.
    fn unsigned(&self, block: Block) -> Block {
        let bare = match &block.kind {
            Kind::Heading(_) | Kind::Item { task: None, .. } => {
                block.fields.first().is_some_and(|f| f.segs.is_empty())
            }
            _ => false,
        };
        if !bare {
            return block;
        }
        let line = self.line_of(block.range.start);
        let text = self.line_text(line);
        let start = self.line_start(line);
        let content = text.trim_start_matches([' ', '\t', '>']);
        let lead = text.len() - content.len();
        let is_sign = match block.kind {
            Kind::Heading(_) => !content.is_empty() && content.chars().all(|c| c == '#'),
            _ => matches!(content, "-" | "*" | "+") || is_number_sign(content),
        };
        if !is_sign || block.range.end != start + text.len() {
            return block;
        }
        Block {
            kind: Kind::Paragraph,
            fields: vec![Field::verbatim(&self.src, start + lead..start + text.len())],
            ..block
        }
    }

    /// An empty list item can not interrupt a paragraph in CommonMark, so a new nested item
    /// (`  - ` under `- two`) parses as part of the item before. It shows as its own item.
    fn split_bare_marker(&self, mut block: Block) -> Vec<Block> {
        if !matches!(block.kind, Kind::Item { .. } | Kind::Paragraph) {
            return vec![block];
        }
        let first = self.line_of(block.range.start);
        let last = self.line_of(block.range.end);
        if last == first {
            return vec![block];
        }
        let text = self.line_text(last);
        let start = self.line_start(last);
        let content = text.trim_start_matches([' ', '\t', '>']);
        let lead = text.len() - content.len();
        let sign = content.trim_end();
        let bullet = matches!(sign, "-" | "*" | "+");
        let ordered = is_number_sign(sign);
        if !(bullet || ordered) || content.len() == sign.len() {
            return vec![block];
        }
        let Some(field) = block.fields.first_mut() else {
            return vec![block];
        };
        // The line break before the marker line ends the text.
        let Some(cut) = field.segs.iter().rposition(|seg| {
            !seg.verbatim
                && seg.source.end <= start + lead
                && self.src[seg.source.clone()].contains('\n')
        }) else {
            return vec![block];
        };
        let display_cut = field.segs[cut].display.start;
        field.segs.truncate(cut);
        field.text.truncate(display_cut);
        field.spans.retain(|span| span.range.start < display_cut);
        for span in &mut field.spans {
            span.range.end = span.range.end.min(display_cut);
        }
        field.wraps.retain(|wrap| wrap.display.end <= display_cut);
        let column = lead - text[..lead].matches('>').count();
        let nested = match block.kind {
            Kind::Item { .. } => {
                let line_start = self.line_start(first);
                let content_col = field.empty_at.max(field.start()).saturating_sub(line_start);
                column >= content_col
            }
            _ => false,
        };
        let indent = if nested {
            block.indent + 1
        } else {
            block.indent.max(1)
        };
        let marker = if ordered {
            sign.to_string()
        } else {
            ["•", "◦", "▪"][(indent - 1) % 3].to_string()
        };
        block.range.end = self.line_end(last - 1);
        let item = Block {
            kind: Kind::Item {
                ordered,
                marker,
                task: None,
            },
            range: start..start + text.len(),
            quote: block.quote,
            indent,
            fields: vec![Field::empty(start + lead + sign.len() + 1)],
            gap_before: false,
        };
        vec![block, item]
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

    fn is_blank(&self, line: usize) -> bool {
        self.line_text(line).trim().is_empty()
    }

    /// Fills the space between blocks: empty paragraphs for extra blank lines, and anything
    /// no block shows (link definitions) as raw source.
    fn with_gaps(&self, blocks: Vec<Block>) -> Vec<Block> {
        let mut out: Vec<Block> = Vec::with_capacity(blocks.len() + 8);
        let mut next_line = 0;
        let mut previous_end: Option<usize> = None;
        let last_line = self.line_count().saturating_sub(1);
        let mut pending_gap = false;
        let push_gap = |out: &mut Vec<Block>, from: usize, to: usize, at_end: bool| {
            // Lines from..to (exclusive) lie between blocks.
            let mut line = from;
            let mut blank_run = 0;
            let mut gap = false;
            while line < to {
                if self.is_blank(line) {
                    blank_run += 1;
                    gap = true;
                    // The first blank line only separates; each further one is an empty
                    // paragraph. At the very end of the file the last line counts too.
                    let first = blank_run == 1 && !(at_end && line == last_line && line > 0);
                    if !first {
                        let start = self.line_start(line);
                        out.push(Block {
                            kind: Kind::Empty,
                            range: start..self.line_end(line),
                            quote: 0,
                            indent: 0,
                            fields: vec![Field::empty(start)],
                            gap_before: true,
                        });
                        gap = false;
                    }
                    line += 1;
                } else {
                    let start_line = line;
                    while line < to && !self.is_blank(line) {
                        line += 1;
                    }
                    let range = self.line_start(start_line)..self.line_end(line - 1);
                    out.push(Block {
                        kind: Kind::Raw {
                            label: "Link references",
                        },
                        range: range.clone(),
                        quote: 0,
                        indent: 0,
                        fields: vec![Field::verbatim(&self.src, range)],
                        gap_before: blank_run > 0 || out.is_empty(),
                    });
                    blank_run = 0;
                    gap = false;
                }
            }
            gap
        };
        for mut block in blocks {
            let first = self.line_of(block.range.start);
            if first >= next_line && previous_end.is_none_or(|end| first > self.line_of(end)) {
                pending_gap = push_gap(&mut out, next_line, first, false) || pending_gap;
            }
            block.gap_before = pending_gap || out.last().is_some_and(|b| b.kind == Kind::Empty);
            pending_gap = false;
            next_line = next_line.max(self.line_of(block.range.end) + 1);
            previous_end = Some(block.range.end);
            out.push(block);
        }
        if next_line <= last_line {
            push_gap(&mut out, next_line, last_line + 1, true);
        }
        out
    }

    /// Every caret position, in document order.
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

struct PendingItem {
    level: usize,
    ordered: bool,
    marker: String,
    task: Option<(bool, Range<usize>)>,
    /// Source offset where the item's text starts.
    content: usize,
    start: usize,
    quote: usize,
    emitted: bool,
}

struct ListCtx {
    ordered: bool,
    next: u64,
}

struct OpenField {
    kind: Kind,
    start: usize,
    field: Field,
    quote: usize,
    indent: usize,
    /// Whether the open field is a tight list item's text, which has no paragraph events.
    item: bool,
}

struct TableBuild {
    start: usize,
    aligns: Vec<Align>,
    rows: Vec<usize>,
    cells: Vec<Field>,
    cell: Option<Field>,
}

struct CodeBuild {
    range: Range<usize>,
    fenced: bool,
    lang: String,
    texts: Vec<(String, Range<usize>)>,
}

struct RawBuild {
    range: Range<usize>,
    label: &'static str,
    texts: Vec<Range<usize>>,
}

struct OpenWrap {
    kind: WrapKind,
    display: usize,
    source: Range<usize>,
}

struct Builder<'a> {
    src: &'a str,
    blocks: Vec<Block>,
    quote: usize,
    lists: Vec<ListCtx>,
    items: Vec<PendingItem>,
    open: Option<OpenField>,
    table: Option<TableBuild>,
    code: Option<CodeBuild>,
    raw: Option<RawBuild>,
    style: Style,
    styles: Vec<Style>,
    wraps: Vec<OpenWrap>,
    url: Option<String>,
    /// The `-` line under a list item's text, which makes a new nested item.
    setext_item: Option<Range<usize>>,
}

impl<'a> Builder<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            blocks: Vec::new(),
            quote: 0,
            lists: Vec::new(),
            items: Vec::new(),
            open: None,
            table: None,
            code: None,
            raw: None,
            style: Style::default(),
            styles: Vec::new(),
            wraps: Vec::new(),
            url: None,
            setext_item: None,
        }
    }

    /// The start of the line `offset` is on.
    fn line_start(&self, offset: usize) -> usize {
        self.src[..offset].rfind('\n').map_or(0, |ix| ix + 1)
    }

    /// The end of the text of the line `offset` is on.
    fn line_end(&self, offset: usize) -> usize {
        let end = self.src[offset..]
            .find('\n')
            .map_or(self.src.len(), |ix| offset + ix);
        if end > offset && self.src.as_bytes()[end - 1] == b'\r' {
            end - 1
        } else {
            end
        }
    }

    /// `range` without a trailing line end.
    fn trim_end(&self, range: Range<usize>) -> Range<usize> {
        let mut end = range.end.min(self.src.len());
        while end > range.start && matches!(self.src.as_bytes()[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        range.start..end
    }

    fn indent(&self) -> usize {
        self.items.len()
    }

    fn push_block(&mut self, kind: Kind, range: Range<usize>, fields: Vec<Field>, indent: usize) {
        let range = self.trim_end(range);
        let start = self.line_start(range.start);
        self.blocks.push(Block {
            kind,
            range: start..range.end.max(start),
            quote: self.quote,
            indent,
            fields,
            gap_before: false,
        });
    }

    /// Emits the innermost list item's line if it has not been yet, with empty text.
    fn emit_item_header(&mut self) {
        let Some(item) = self.items.last_mut() else {
            return;
        };
        if item.emitted {
            return;
        }
        item.emitted = true;
        let kind = Kind::Item {
            ordered: item.ordered,
            marker: item.marker.clone(),
            task: item.task.clone(),
        };
        let content = item.content;
        let start = item.start;
        let level = item.level;
        let quote = item.quote;
        let end = self.line_end(content);
        let line = self.line_start(start);
        self.blocks.push(Block {
            kind,
            range: line..end,
            quote,
            indent: level,
            fields: vec![Field::empty(content)],
            gap_before: false,
        });
    }

    fn open_field(&mut self, kind: Kind, start: usize, empty_at: usize, item: bool) {
        self.finish_field();
        let indent = match kind {
            Kind::Item { .. } => self.items.last().map_or(0, |i| i.level),
            _ => self.indent(),
        };
        self.open = Some(OpenField {
            kind,
            start,
            field: Field::empty(empty_at),
            quote: self.quote,
            indent,
            item,
        });
    }

    /// Starts the innermost item's text, if an item is waiting for it.
    fn open_item_field(&mut self, start: usize, tight: bool) -> bool {
        let Some(item) = self.items.last_mut() else {
            return false;
        };
        if item.emitted {
            return false;
        }
        item.emitted = true;
        let kind = Kind::Item {
            ordered: item.ordered,
            marker: item.marker.clone(),
            task: item.task.clone(),
        };
        let content = item.content;
        let line = item.start;
        self.open_field(kind, line, content.min(start.max(content)), tight);
        true
    }

    fn finish_field(&mut self) {
        let Some(mut open) = self.open.take() else {
            return;
        };
        // Spaces typed at the end of the text belong to it, so the caret can sit after them.
        if !open.field.segs.is_empty() {
            let end = open.field.end();
            let line_end = self.line_end(end);
            let tail = &self.src[end..line_end];
            if !tail.is_empty() && tail.chars().all(|c| c == ' ' || c == '\t') {
                let style = self.style;
                open.field.push(tail, end..line_end, true, style, None);
            }
        }
        let end = open.field.end().max(open.start);
        let mut kind = open.kind;
        if kind == Kind::Paragraph
            && let [wrap] = open.field.wraps.as_slice()
            && wrap.kind == WrapKind::Image
            && wrap.display == (0..open.field.text.len())
            && open.field.segs.len() <= 1
        {
            let source = &self.src[wrap.source.clone()];
            let (alt, dest) = image_parts(source);
            kind = Kind::Image { src: dest, alt };
            let range = self.trim_end(open.start..wrap.source.end.max(end));
            let start = self.line_start(range.start);
            self.blocks.push(Block {
                kind,
                range: start..range.end,
                quote: open.quote,
                indent: open.indent,
                fields: Vec::new(),
                gap_before: false,
            });
            return;
        }
        let range = self.trim_end(open.start..end);
        let start = self.line_start(range.start);
        let range_end = range.end.max(self.line_end(end.min(self.src.len())));
        self.blocks.push(Block {
            kind,
            range: start..range_end,
            quote: open.quote,
            indent: open.indent,
            fields: vec![open.field],
            gap_before: false,
        });
    }

    /// A new empty item on `line`, a line holding only `-`, nested in the current item when
    /// it is indented to the item's text.
    fn push_marker_item(&mut self, line: Range<usize>) {
        let text = &self.src[line.clone()];
        let lead = text.len() - text.trim_start_matches([' ', '\t', '>']).len();
        let column = lead - text[..lead].matches('>').count();
        let (level, content_col) = match self.items.last() {
            Some(item) => (item.level, item.content - self.line_start(item.start)),
            None => (0, usize::MAX),
        };
        let indent = if column >= content_col {
            level + 1
        } else {
            level.max(1)
        };
        let marker = ["•", "◦", "▪"][(indent - 1) % 3].to_string();
        self.blocks.push(Block {
            kind: Kind::Item {
                ordered: false,
                marker,
                task: None,
            },
            range: line.start - (line.start - self.line_start(line.start))..line.end,
            quote: self.quote,
            indent,
            fields: vec![Field::empty((line.start + lead + 2).min(self.src.len()))],
            gap_before: false,
        });
    }

    /// The field inline content goes to.
    fn field_mut(&mut self) -> Option<&mut Field> {
        if let Some(table) = &mut self.table {
            return table.cell.as_mut();
        }
        self.open.as_mut().map(|o| &mut o.field)
    }

    fn inline(&mut self, text: &str, range: Range<usize>, verbatim: bool) {
        if self.open.is_none() && self.table.is_none() {
            // Text straight inside a tight list item.
            if !self.open_item_field(range.start, true) {
                self.open_field(Kind::Paragraph, range.start, range.start, false);
            }
        }
        let style = self.style;
        let url = self.url.clone();
        if let Some(field) = self.field_mut() {
            field.push(text, range, verbatim, style, url.as_deref());
        }
    }

    fn push_style(&mut self, kind: WrapKind, range: Range<usize>) {
        if self.open.is_none() && self.table.is_none() && !self.open_item_field(range.start, true) {
            self.open_field(Kind::Paragraph, range.start, range.start, false);
        }
        self.styles.push(self.style);
        match kind {
            WrapKind::Bold => self.style.bold = true,
            WrapKind::Italic => self.style.italic = true,
            WrapKind::Strike => self.style.strike = true,
            WrapKind::Code => self.style.code = true,
            WrapKind::Link => self.style.link = true,
            WrapKind::Image => self.style.quiet = true,
        }
        let display = self.field_mut().map_or(0, |f| f.text.len());
        self.wraps.push(OpenWrap {
            kind,
            display,
            source: range,
        });
    }

    fn pop_style(&mut self) {
        self.style = self.styles.pop().unwrap_or_default();
        if let Some(open) = self.wraps.pop() {
            let wrap_kind = open.kind;
            if let Some(field) = self.field_mut() {
                let end = field.text.len();
                field.wraps.push(Wrap {
                    kind: wrap_kind,
                    display: open.display..end,
                    source: open.source,
                });
            }
            if wrap_kind == WrapKind::Link {
                self.url = None;
            }
        }
    }

    fn event(&mut self, event: Event<'a>, range: Range<usize>) {
        match event {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag, range),
            Event::Text(text) => {
                if let Some(code) = &mut self.code {
                    code.texts.push((text.to_string(), range));
                } else if let Some(raw) = &mut self.raw {
                    raw.texts.push(range);
                } else {
                    let verbatim = self.src.get(range.clone()) == Some(&*text);
                    self.inline(&text, range, verbatim);
                }
            }
            Event::Code(text) => {
                self.push_style(WrapKind::Code, range.clone());
                let src = &self.src[range.clone()];
                let ticks = src.len() - src.trim_start_matches('`').len();
                let inner =
                    (range.start + ticks)..range.end.saturating_sub(ticks).max(range.start + ticks);
                match self.src[inner.clone()].find(&*text) {
                    Some(at) if !text.is_empty() => {
                        let start = inner.start + at;
                        self.inline(&text, start..start + text.len(), true);
                    }
                    _ => self.inline(&text, inner, false),
                }
                self.pop_style();
            }
            Event::Html(_) => {
                if let Some(raw) = &mut self.raw {
                    raw.texts.push(range);
                }
            }
            Event::InlineHtml(text) => {
                let saved = self.style;
                self.style.quiet = true;
                let verbatim = self.src.get(range.clone()) == Some(&*text);
                self.inline(&text, range, verbatim);
                self.style = saved;
            }
            Event::SoftBreak => self.inline(" ", range, false),
            Event::HardBreak => self.inline("\n", range, false),
            Event::Rule => {
                self.finish_field();
                self.emit_item_header();
                let indent = self.indent();
                self.push_block(Kind::Rule, range, Vec::new(), indent);
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = self.items.last_mut() {
                    item.task = Some((checked, range.clone()));
                    let after = range.end;
                    let rest = &self.src[after..];
                    let skip = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                    item.content =
                        after + skip.min(1).max(usize::from(rest.starts_with([' ', '\t'])));
                }
            }
            Event::FootnoteReference(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                self.inline(&text, range, false)
            }
        }
    }

    fn start(&mut self, tag: Tag<'a>, range: Range<usize>) {
        match tag {
            Tag::Paragraph => {
                if let Some(raw) = &mut self.raw {
                    raw.texts.push(range);
                    return;
                }
                if self.table.is_some() {
                    return;
                }
                if !self.open_item_field(range.start, false) {
                    self.open_field(Kind::Paragraph, range.start, range.start, false);
                } else if let Some(open) = &mut self.open {
                    open.item = false;
                }
            }
            Tag::Heading { level, .. } => {
                let text = &self.src[range.clone()];
                let atx = text.trim_start().starts_with('#');
                // Inside a list, `- two` over a line `  - ` is a new nested item, not a
                // heading underline.
                if !atx && !self.items.is_empty() {
                    let body = self.trim_end(range.clone());
                    let last_start = self.line_start(body.end);
                    if self.src[last_start..body.end].trim() == "-" {
                        self.setext_item = Some(last_start..body.end);
                        if !self.open_item_field(range.start, true) {
                            self.open_field(Kind::Paragraph, range.start, range.start, false);
                        }
                        return;
                    }
                }
                self.close_tight_item();
                self.emit_item_header();
                let empty_at = if atx {
                    let lead = text.len() - text.trim_start().len();
                    let hashes = text[lead..].len() - text[lead..].trim_start_matches('#').len();
                    let after = range.start + lead + hashes;
                    let rest = &self.src[after..];
                    after + usize::from(rest.starts_with([' ', '\t']))
                } else {
                    range.start
                };
                self.open_field(Kind::Heading(level as u8), range.start, empty_at, false);
            }
            Tag::BlockQuote(_) => {
                self.close_tight_item();
                self.emit_item_header();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.close_tight_item();
                self.emit_item_header();
                let (fenced, lang) = match kind {
                    CodeBlockKind::Fenced(info) => (
                        true,
                        info.split_whitespace().next().unwrap_or("").to_string(),
                    ),
                    CodeBlockKind::Indented => (false, String::new()),
                };
                self.code = Some(CodeBuild {
                    range,
                    fenced,
                    lang,
                    texts: Vec::new(),
                });
            }
            Tag::HtmlBlock => {
                self.close_tight_item();
                self.emit_item_header();
                self.raw = Some(RawBuild {
                    range,
                    label: "HTML",
                    texts: Vec::new(),
                });
            }
            Tag::MetadataBlock(_) => {
                self.raw = Some(RawBuild {
                    range,
                    label: "Front matter",
                    texts: Vec::new(),
                });
            }
            Tag::List(start) => {
                self.close_tight_item();
                self.emit_item_header();
                self.lists.push(ListCtx {
                    ordered: start.is_some(),
                    next: start.unwrap_or(1),
                });
            }
            Tag::Item => {
                self.close_tight_item();
                let (ordered, number) = match self.lists.last_mut() {
                    Some(list) => {
                        let n = list.next;
                        list.next += 1;
                        (list.ordered, n)
                    }
                    None => (false, 1),
                };
                let text = &self.src[range.clone()];
                let lead = text.len() - text.trim_start_matches([' ', '\t']).len();
                let rest = &text[lead..];
                let marker_len = if ordered {
                    rest.chars().take_while(char::is_ascii_digit).count() + 1
                } else {
                    1
                };
                let after = range.start + lead + marker_len.min(rest.len());
                let tail = &self.src[after..];
                let content = after + usize::from(tail.starts_with([' ', '\t']));
                let marker = if ordered {
                    let delim =
                        rest.as_bytes().get(marker_len - 1).copied().unwrap_or(b'.') as char;
                    format!("{number}{delim}")
                } else {
                    match self.items.len() % 3 {
                        0 => "•".to_string(),
                        1 => "◦".to_string(),
                        _ => "▪".to_string(),
                    }
                };
                let level = self.items.len() + 1;
                self.items.push(PendingItem {
                    level,
                    ordered,
                    marker,
                    task: None,
                    content,
                    start: range.start,
                    quote: self.quote,
                    emitted: false,
                });
            }
            Tag::Table(aligns) => {
                self.close_tight_item();
                self.emit_item_header();
                let aligns = aligns
                    .iter()
                    .map(|a| match a {
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::Right,
                        Alignment::None | Alignment::Left => Align::Left,
                    })
                    .collect();
                self.table = Some(TableBuild {
                    start: range.start,
                    aligns,
                    rows: Vec::new(),
                    cells: Vec::new(),
                    cell: None,
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(0);
                }
            }
            Tag::TableCell => {
                let text = &self.src[range.clone()];
                let lead = text.len() - text.trim_start_matches(['|', ' ', '\t']).len();
                let trimmed = text.trim_end_matches(['|', ' ', '\t']);
                let mut at = (range.start + lead).min(range.start + trimmed.len().max(lead));
                // An empty cell, `|  |`, takes typing after its first space, so the text gets
                // a space on either side.
                if !text.is_empty() && trimmed.trim_start_matches(['|', ' ', '\t']).is_empty() {
                    let first = range.start + usize::from(text.starts_with('|'));
                    at = first + usize::from(self.src[first..].starts_with(' '));
                }
                if let Some(table) = &mut self.table {
                    table.cell = Some(Field::empty(at));
                }
            }
            Tag::Emphasis => self.push_style(WrapKind::Italic, range),
            Tag::Strong => self.push_style(WrapKind::Bold, range),
            Tag::Strikethrough => self.push_style(WrapKind::Strike, range),
            Tag::Link { dest_url, .. } => {
                self.push_style(WrapKind::Link, range);
                self.url = Some(dest_url.to_string());
            }
            Tag::Image { .. } => self.push_style(WrapKind::Image, range),
            _ => {}
        }
    }

    /// Ends a tight list item's text before a block starts inside the item.
    fn close_tight_item(&mut self) {
        if self.open.as_ref().is_some_and(|o| o.item) {
            self.finish_field();
        }
    }

    fn end(&mut self, tag: TagEnd, range: Range<usize>) {
        match tag {
            TagEnd::Paragraph => {
                if self.raw.is_some() || self.table.is_some() {
                    return;
                }
                self.finish_field();
            }
            TagEnd::Heading(_) => {
                if let Some(line) = self.setext_item.take() {
                    self.finish_field();
                    self.push_marker_item(line);
                } else {
                    self.finish_field();
                }
            }
            TagEnd::BlockQuote(_) => {
                self.close_tight_item();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some(code) = self.code.take() {
                    self.finish_code(code);
                }
            }
            TagEnd::HtmlBlock | TagEnd::MetadataBlock(_) => {
                if let Some(raw) = self.raw.take() {
                    self.finish_raw(raw);
                }
            }
            TagEnd::List(_) => {
                self.close_tight_item();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.close_tight_item();
                self.emit_item_header();
                self.items.pop();
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    let end = range.end;
                    let kind = Kind::Table {
                        aligns: table.aligns,
                        rows: table.rows,
                    };
                    let indent = self.indent();
                    self.push_block(kind, table.start..end, table.cells, indent);
                }
            }
            TagEnd::TableCell => {
                if let Some(table) = &mut self.table
                    && let Some(cell) = table.cell.take()
                {
                    table.cells.push(cell);
                    if let Some(row) = table.rows.last_mut() {
                        *row += 1;
                    }
                }
            }
            TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => self.pop_style(),
            _ => {}
        }
    }

    fn finish_code(&mut self, code: CodeBuild) {
        let mut fields = Vec::new();
        let first_line_end = self.line_end(code.range.start);
        if code.fenced {
            // The info string after the fence on the first line.
            let line = &self.src[code.range.start..first_line_end];
            let lead = line.len() - line.trim_start().len();
            let fence_char = line[lead..].chars().next().unwrap_or('`');
            let fence = line[lead..].len() - line[lead..].trim_start_matches(fence_char).len();
            let after = code.range.start + lead + fence;
            let info = &self.src[after..first_line_end];
            let info_lead = info.len() - info.trim_start().len();
            let info_range =
                (after + info_lead)..(after + info.trim_end().len()).max(after + info_lead);
            let mut info_field = Field::verbatim(self.src, info_range.clone());
            if info_range.is_empty() {
                info_field.empty_at = after;
            }
            fields.push(info_field);
        }
        let mut body = Field::empty(if code.fenced {
            (first_line_end + 1).min(self.src.len())
        } else {
            code.range.start
        });
        if code.fenced && self.src.as_bytes().get(first_line_end) == Some(&b'\r') {
            body.empty_at = (first_line_end + 2).min(self.src.len());
        }
        let style = Style::default();
        let count = code.texts.len();
        for (ix, (text, range)) in code.texts.into_iter().enumerate() {
            let verbatim = self.src.get(range.clone()) == Some(text.as_str());
            if ix + 1 == count {
                // The last line end is the block's, not the code's.
                let trimmed = text.trim_end_matches(['\n', '\r']);
                let cut = text.len() - trimmed.len();
                if verbatim {
                    body.push(trimmed, range.start..range.end - cut, true, style, None);
                } else {
                    body.push(trimmed, range.clone(), false, style, None);
                }
                if body.segs.is_empty() {
                    body.empty_at = range.start;
                }
            } else {
                body.push(&text, range, verbatim, style, None);
            }
        }
        fields.push(body);
        let indent = self.indent();
        self.push_block(
            Kind::Code {
                fenced: code.fenced,
                lang: code.lang,
            },
            code.range,
            fields,
            indent,
        );
    }

    fn finish_raw(&mut self, raw: RawBuild) {
        let range = self.trim_end(raw.range.clone());
        let field = if self.quote == 0 && self.items.is_empty() {
            Field::verbatim(self.src, range.clone())
        } else {
            let mut field = Field::empty(range.start);
            let count = raw.texts.len();
            for (ix, text) in raw.texts.into_iter().enumerate() {
                let text = if ix + 1 == count {
                    self.trim_end(text)
                } else {
                    text
                };
                let s = self.src[text.clone()].to_string();
                field.push(&s, text, true, Style::default(), None);
            }
            field
        };
        let indent = self.indent();
        self.push_block(Kind::Raw { label: raw.label }, range, vec![field], indent);
    }

    fn flush(&mut self) {
        self.finish_field();
        if let Some(code) = self.code.take() {
            self.finish_code(code);
        }
        if let Some(raw) = self.raw.take() {
            self.finish_raw(raw);
        }
        self.blocks.sort_by_key(|b| b.range.start);
    }
}

/// Whether `text` is an ordered list sign: digits and a `.` or `)`.
pub fn is_number_sign(text: &str) -> bool {
    text.strip_suffix(['.', ')'])
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

/// The alt text and target of `![alt](target "title")`.
fn image_parts(source: &str) -> (String, String) {
    let alt = source
        .strip_prefix("![")
        .and_then(|rest| rest.split_once(']'))
        .map(|(alt, _)| alt.to_string())
        .unwrap_or_default();
    let dest = source
        .rsplit_once("](")
        .map(|(_, rest)| rest.trim_end_matches(')'))
        .map(|rest| {
            let rest = rest.trim();
            let rest = rest.strip_prefix('<').unwrap_or(rest);
            let end = rest.find([' ', '>']).unwrap_or(rest.len());
            rest[..end].to_string()
        })
        .unwrap_or_default();
    (alt, dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Kind> {
        Doc::parse(src).blocks.into_iter().map(|b| b.kind).collect()
    }

    fn texts(src: &str) -> Vec<String> {
        Doc::parse(src)
            .blocks
            .iter()
            .map(|b| {
                b.fields
                    .iter()
                    .map(|f| f.text.clone())
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect()
    }

    #[test]
    fn paragraphs_and_headings() {
        let src = "# Title\n\nSome **bold** and *it* text.\n";
        let doc = Doc::parse(src);
        assert_eq!(doc.blocks[0].kind, Kind::Heading(1));
        assert_eq!(doc.blocks[0].fields[0].text, "Title");
        assert_eq!(doc.blocks[1].kind, Kind::Paragraph);
        assert_eq!(doc.blocks[1].fields[0].text, "Some bold and it text.");
        assert!(doc.blocks[1].gap_before);
        let f = &doc.blocks[1].fields[0];
        // "bold" sits at display 5..9 and source 16..20. A caret between "Some " and
        // "bold" belongs to the end of "Some ".
        assert_eq!(f.to_source(5), 14);
        assert_eq!(f.to_source(6), 17);
        assert_eq!(f.to_source(9), 20);
        assert_eq!(f.to_display(16), 5);
        // Inside the closing signs maps to the end of the shown word.
        assert_eq!(f.to_display(21), 9);
        assert_eq!(f.source_for(5..9), 16..20);
        assert_eq!(f.spans.iter().filter(|s| s.style.bold).count(), 1);
    }

    #[test]
    fn empty_heading_types_after_the_hashes() {
        let doc = Doc::parse("### \n");
        assert_eq!(doc.blocks[0].kind, Kind::Heading(3));
        assert_eq!(doc.blocks[0].fields[0].empty_at, 4);
    }

    #[test]
    fn lists_nest_and_number() {
        let src = "- one\n- two\n  - inner\n\n1. a\n2. b\n\n- [ ] todo\n- [x] done\n";
        let doc = Doc::parse(src);
        let items: Vec<(String, usize, String)> = doc
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Kind::Item { marker, .. } => {
                    Some((marker.clone(), b.indent, b.fields[0].text.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            vec![
                ("•".into(), 1, "one".into()),
                ("•".into(), 1, "two".into()),
                ("◦".into(), 2, "inner".into()),
                ("1.".into(), 1, "a".into()),
                ("2.".into(), 1, "b".into()),
                ("•".into(), 1, "todo".into()),
                ("•".into(), 1, "done".into()),
            ]
        );
        let tasks: Vec<bool> = doc
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Kind::Item {
                    task: Some((done, range)),
                    ..
                } => {
                    assert!(src[range.clone()].starts_with('['));
                    Some(*done)
                }
                _ => None,
            })
            .collect();
        assert_eq!(tasks, vec![false, true]);
        let todo = doc
            .blocks
            .iter()
            .find(|b| b.fields.first().is_some_and(|f| f.text == "todo"));
        assert_eq!(
            todo.map(|b| b.fields[0].start()),
            Some(src.find("todo").unwrap_or(0))
        );
    }

    #[test]
    fn empty_list_item_has_a_caret_place() {
        let src = "- one\n- \n";
        let doc = Doc::parse(src);
        let last = doc
            .blocks
            .iter()
            .rfind(|b| matches!(b.kind, Kind::Item { .. }));
        assert_eq!(last.map(|b| b.fields[0].empty_at), Some(8));
    }

    #[test]
    fn code_quote_table_rule_raw() {
        let src = "---\ntitle: x\n---\n\n> quoted\n> more\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|--:|\n| 1 | 2 |\n\n***\n\n<div>hi</div>\n";
        let k = kinds(src);
        assert_eq!(
            k[0],
            Kind::Raw {
                label: "Front matter"
            }
        );
        assert_eq!(k[1], Kind::Paragraph);
        assert_eq!(
            k[2],
            Kind::Code {
                fenced: true,
                lang: "rust".into()
            }
        );
        assert!(matches!(k[3], Kind::Table { .. }));
        assert_eq!(k[4], Kind::Rule);
        assert_eq!(k[5], Kind::Raw { label: "HTML" });
        let doc = Doc::parse(src);
        assert_eq!(doc.blocks[0].fields[0].text, "---\ntitle: x\n---");
        assert_eq!(doc.blocks[1].quote, 1);
        assert_eq!(doc.blocks[1].fields[0].text, "quoted more");
        assert_eq!(doc.blocks[2].fields[0].text, "rust");
        assert_eq!(doc.blocks[2].fields[1].text, "fn main() {}");
        let body = &doc.blocks[2].fields[1];
        assert_eq!(&src[body.source_range()], "fn main() {}");
        assert_eq!(
            doc.blocks[3]
                .fields
                .iter()
                .map(|f| f.text.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "1", "2"]
        );
    }

    #[test]
    fn empty_code_body_takes_typing_on_its_blank_line() {
        let src = "```\n\n```\n";
        let doc = Doc::parse(src);
        let body = &doc.blocks[0].fields[1];
        assert_eq!(body.text, "");
        assert_eq!(body.empty_at, 4);
    }

    #[test]
    fn extra_blank_lines_are_empty_paragraphs() {
        assert_eq!(texts("A\n\nB\n"), ["A", "B", ""]);
        assert_eq!(
            kinds("A\n\n\nB\n"),
            [Kind::Paragraph, Kind::Empty, Kind::Paragraph, Kind::Empty]
        );
        let doc = Doc::parse("A\n\n\nB\n");
        assert_eq!(doc.blocks[1].fields[0].empty_at, 3);
        // No trailing line end: no empty paragraph at the end.
        assert_eq!(kinds("A"), [Kind::Paragraph]);
    }

    #[test]
    fn link_definitions_show_as_raw() {
        let src = "See [x][1].\n\n[1]: http://e.com\n";
        let k = kinds(src);
        assert_eq!(
            k[1],
            Kind::Raw {
                label: "Link references"
            }
        );
    }

    #[test]
    fn escapes_and_breaks_are_atomic() {
        let src = "a \\* b\nc\n";
        let doc = Doc::parse(src);
        let f = &doc.blocks[0].fields[0];
        assert_eq!(f.text, "a * b c");
        assert_eq!(f.to_source(3), 4);
        assert_eq!(f.to_source(2), 2);
    }

    #[test]
    fn image_paragraph_is_an_image_block() {
        let doc = Doc::parse("![Harbour](images/h.png)\n");
        assert_eq!(
            doc.blocks[0].kind,
            Kind::Image {
                src: "images/h.png".into(),
                alt: "Harbour".into()
            }
        );
    }

    #[test]
    fn spot_lookup_prefers_the_hint() {
        let doc = Doc::parse("A\n\nB\n");
        assert_eq!(doc.spot_for(0, None), Some(Spot { block: 0, field: 0 }));
        assert_eq!(doc.spot_for(3, None), Some(Spot { block: 1, field: 0 }));
        assert_eq!(doc.spot_for(5, None), Some(Spot { block: 2, field: 0 }));
    }

    #[test]
    fn bare_signs_show_as_text_until_the_space() {
        for sign in ["#", "###", "-", "*", "1."] {
            let src = format!("A\n\n{sign}\n");
            let doc = Doc::parse(&src);
            assert_eq!(doc.blocks[1].kind, Kind::Paragraph, "{sign}");
            assert_eq!(doc.blocks[1].fields[0].text, sign);
        }
        assert_eq!(Doc::parse("### \n").blocks[0].kind, Kind::Heading(3));
        assert!(matches!(
            Doc::parse("- \n").blocks[0].kind,
            Kind::Item { .. }
        ));
    }

    #[test]
    fn text_with_wide_characters_parses() {
        for src in [
            "Hello\ncafé\n",
            "Done\nshipped ✅\n",
            "- > é\n",
            "- - é\n",
            "1. ü\n2) ö\n",
        ] {
            let doc = Doc::parse(src);
            assert!(!doc.blocks.is_empty(), "{src:?}");
        }
        assert!(is_number_sign("12."));
        assert!(!is_number_sign("é."));
        assert!(!is_number_sign("."));
    }

    #[test]
    fn crlf_files_keep_their_line_end() {
        let doc = Doc::parse("A\r\n\r\nB\r\n");
        assert_eq!(doc.nl, "\r\n");
        let raw = Doc::parse("<div>\r\nx\r\n</div>\r\n");
        assert_eq!(raw.blocks[0].fields[0].text, "<div>\nx\n</div>");
        assert_eq!(raw.blocks[0].fields[0].to_source(6), 7);
        assert_eq!(doc.blocks[0].fields[0].text, "A");
        assert_eq!(doc.blocks[1].fields[0].text, "B");
    }
}
