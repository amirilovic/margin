//! A Markdown session: the document the core edits, kept current by the core's changes, and
//! the answers to what the person did.
//!
//! The core applies every edit first and tells the session afterwards. The session keeps the
//! blocks of the text it was told about, re-parses only the window an edit touches, and answers
//! an input with the blocks that changed and the edit that completes what the core already did.

use std::ops::Range;

use margin_blocks::edit::{Action as Act, Caret, Change, Edit};
use margin_blocks::text::{previous_word, word_at};
use margin_blocks::{Block, Doc, Field, Kind, Spot, WrapKind, is_number_sign};

use crate::edit::{self, NewBlock};
use crate::parse::parse;
use crate::paste;
use crate::table::{self, TableOp};

/// The blocks that replace `first..first + removed` after an edit.
#[derive(Clone, Debug, Default)]
pub struct Splice {
    pub first: usize,
    pub removed: usize,
    pub blocks: Vec<Block>,
    /// How far the blocks after the replaced ones moved.
    pub shift: isize,
}

/// The selection the core had, with the start of the field its head was in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    pub field_start: Option<usize>,
}

/// What the core did to the text before it asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub range: Range<usize>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Typed(String),
    Enter,
    Backspace,
    Delete,
    DeleteWord,
    Tab {
        outdent: bool,
    },
    Wrap {
        kind: WrapKind,
        url: String,
    },
    ToggleTask(usize),
    MoveBlock {
        source: usize,
        target: usize,
        after: bool,
    },
    Table {
        at: usize,
        op: TableOp,
        from: (usize, usize),
    },
    InsertAfter(usize),
    Paste(PasteInput),
    Choose(Choice),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteInput {
    pub plain: Option<String>,
    pub html: Option<String>,
    pub match_style: bool,
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub anchor: usize,
    pub caret: usize,
    pub file: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Input {
    pub action: Action,
    pub default: Option<Applied>,
    pub before: Selection,
    pub after: Selection,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditResult {
    pub changes: Vec<Change>,
    pub caret: usize,
    pub select_back: usize,
    pub field_start: Option<usize>,
    pub keep_selection: bool,
    pub own_step: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub icon: &'static str,
    pub keywords: &'static [&'static str],
    pub wants_image: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Popover {
    pub anchor: usize,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub edit: Option<EditResult>,
    pub caret_to: Option<(usize, Option<usize>)>,
    pub popover: Option<Popover>,
    pub on_undo: Option<EditResult>,
}

#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub splice: Splice,
    pub outcome: Outcome,
}

/// The slash menu's entries.
pub fn slash_items() -> Vec<Item> {
    const fn item(
        id: &'static str,
        label: &'static str,
        keywords: &'static [&'static str],
        hint: &'static str,
        icon: &'static str,
    ) -> Item {
        Item {
            id,
            label,
            hint,
            icon,
            keywords,
            wants_image: false,
        }
    }
    let mut items = vec![
        item("text", "Text", &["paragraph", "plain"], "", "T"),
        item("heading1", "Heading 1", &["h1", "title"], "#", "H1"),
        item("heading2", "Heading 2", &["h2", "subtitle"], "##", "H2"),
        item("heading3", "Heading 3", &["h3"], "###", "H3"),
        item(
            "bulleted",
            "Bulleted list",
            &["ul", "bullet", "unordered"],
            "-",
            "•",
        ),
        item(
            "numbered",
            "Numbered list",
            &["ol", "ordered", "number"],
            "1.",
            "1.",
        ),
        item("todo", "To-do", &["todo", "task", "checkbox"], "[ ]", "☐"),
        item("quote", "Quote", &["blockquote"], ">", "“"),
        item("code", "Code", &["pre", "fence", "snippet"], "```", "</>"),
        item(
            "divider",
            "Divider",
            &["hr", "rule", "line", "separator"],
            "---",
            "—",
        ),
        item("table", "Table", &["grid"], "", "▦"),
        item("image", "Image", &["picture", "photo"], "", "▣"),
    ];
    if let Some(last) = items.last_mut() {
        last.wants_image = true;
    }
    items
}

fn new_block(id: &str) -> Option<NewBlock> {
    Some(match id {
        "text" => NewBlock::Text,
        "heading1" => NewBlock::Heading(1),
        "heading2" => NewBlock::Heading(2),
        "heading3" => NewBlock::Heading(3),
        "bulleted" => NewBlock::Bulleted,
        "numbered" => NewBlock::Numbered,
        "todo" => NewBlock::Todo,
        "quote" => NewBlock::Quote,
        "code" => NewBlock::Code,
        "divider" => NewBlock::Divider,
        "table" => NewBlock::Table,
        "image" => NewBlock::Image,
        _ => return None,
    })
}

pub struct Session {
    doc: Doc,
    parsed: bool,
}

/// The one replacement that turns `from` into `to`.
pub fn diff(from: &str, to: &str) -> Option<Change> {
    if from == to {
        return None;
    }
    let mut start = from
        .bytes()
        .zip(to.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !from.is_char_boundary(start) || !to.is_char_boundary(start) {
        start -= 1;
    }
    let max = from.len().min(to.len()) - start;
    let mut tail = from
        .bytes()
        .rev()
        .zip(to.bytes().rev())
        .take(max)
        .take_while(|(a, b)| a == b)
        .count();
    while !from.is_char_boundary(from.len() - tail) || !to.is_char_boundary(to.len() - tail) {
        tail -= 1;
    }
    Some(Change {
        range: start..from.len() - tail,
        text: to[start..to.len() - tail].to_string(),
    })
}

/// Whether `text` has an odd number of fence lines, so a window parse could not match a parse
/// of the whole file.
fn unbalanced_fence(text: &str) -> bool {
    let fences = text
        .lines()
        .filter(|l| {
            let t = l.trim_start_matches(' ');
            l.len() - t.len() < 4 && (t.starts_with("```") || t.starts_with("~~~"))
        })
        .count();
    fences % 2 == 1
}

fn is_block_sign(head: &str) -> bool {
    let h = head.trim_start();
    (!h.is_empty() && h.len() <= 6 && h.chars().all(|c| c == '#'))
        || matches!(h, "-" | "*" | "+" | ">" | "[ ]" | "[x]")
        || is_number_sign(h)
}

fn caret_in(doc: &Doc, sel: &Selection) -> Option<(Caret, Spot)> {
    let spot = spot_at(doc, sel.head, sel.field_start)?;
    let at = doc.field(spot)?.to_display(sel.head);
    Some((Caret { spot, at }, spot))
}

/// The field a caret at `offset` is in, taking the one that starts at `field_start` when
/// more than one fits.
fn spot_at(doc: &Doc, offset: usize, field_start: Option<usize>) -> Option<Spot> {
    let hint = field_start.and_then(|start| {
        let ix = doc.block_at(offset)?;
        (ix.saturating_sub(1)..(ix + 2).min(doc.blocks.len())).find_map(|block| {
            doc.blocks[block]
                .fields
                .iter()
                .position(|f| f.start() == start && f.contains(offset))
                .map(|field| Spot { block, field })
        })
    });
    doc.spot_for(offset, hint)
}

fn field_start_of(doc: &Doc, offset: usize, hint: Option<usize>) -> Option<usize> {
    let spot = spot_at(doc, offset, hint)?;
    Some(doc.field(spot)?.start())
}

impl Session {
    pub fn new(text: &str) -> Self {
        Self {
            doc: Doc::from_parts(text, Vec::new()),
            parsed: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.doc.src
    }

    pub fn doc(&self) -> &Doc {
        &self.doc
    }

    /// Every block of the text.
    pub fn parse(&mut self) -> Vec<Block> {
        let src = std::mem::take(&mut self.doc.src);
        self.doc = parse(&src);
        self.parsed = true;
        self.doc.blocks.clone()
    }

    /// The core replaced `range` of the text with `text`. Returns the blocks that changed.
    pub fn edit(&mut self, range: Range<usize>, text: &str) -> Splice {
        let range = range.start.min(self.doc.src.len())..range.end.min(self.doc.src.len());
        let range =
            floor_boundary(&self.doc.src, range.start)..floor_boundary(&self.doc.src, range.end);
        let delta = text.len() as isize - range.len() as isize;
        if !self.parsed || self.doc.blocks.is_empty() {
            self.doc.src.replace_range(range, text);
            let blocks = self.parse();
            return Splice {
                first: 0,
                removed: 0,
                blocks,
                shift: 0,
            };
        }
        // The blocks the edit touches, one more on each side for context, widened to whole
        // lines and to any block that starts inside the window.
        let blocks = &self.doc.blocks;
        let n = blocks.len();
        let mut a = blocks
            .partition_point(|b| b.range.end < range.start)
            .min(n - 1);
        a = a.saturating_sub(1);
        // A run of blank lines parses differently on its own: its first line only separates and
        // each further one is an empty block. The window starts at the block before the run, so
        // the parse sees the run from its first line.
        while a > 0 && blocks[a].kind == Kind::Empty {
            a -= 1;
        }
        let mut b = blocks
            .partition_point(|b| b.range.start <= range.end)
            .min(n);
        b = (b + 1).min(n).max(a + 1);
        loop {
            let end = blocks[b - 1].range.end;
            let more = blocks[b..]
                .iter()
                .take_while(|e| e.range.start <= end)
                .count();
            if more == 0 {
                break;
            }
            b += more;
        }
        let old_start = blocks[a].range.start;
        let old_end = blocks[b - 1].range.end.max(range.end);
        let gap = blocks[a].gap_before;
        let mut next = String::with_capacity(self.doc.src.len() + text.len());
        next.push_str(&self.doc.src[..range.start]);
        next.push_str(text);
        next.push_str(&self.doc.src[range.end..]);
        let ws = if a == 0 {
            0
        } else {
            next[..old_start.min(next.len())]
                .rfind('\n')
                .map_or(0, |i| i + 1)
        };
        let we = {
            let e = ((old_end as isize + delta).max(0) as usize).min(next.len());
            let e = floor_boundary(&next, e);
            next[e..].find('\n').map_or(next.len(), |i| e + i)
        };
        let window = &next[ws..we.max(ws)];
        let (first, removed, fresh, shift) = if unbalanced_fence(window) {
            let doc = parse(&next);
            (0, n, doc.blocks, 0)
        } else {
            let mut fresh = parse(window).blocks;
            for blk in &mut fresh {
                blk.shift(ws as isize);
            }
            if let (Some(first_block), true) = (fresh.first_mut(), old_start >= ws) {
                first_block.gap_before = gap;
            }
            (a, b - a, fresh, delta)
        };
        self.doc
            .apply_splice(range, text, first, removed, fresh.clone());
        Splice {
            first,
            removed,
            blocks: fresh,
            shift,
        }
    }

    /// Does what the person did, on top of the core's own default edit. Returns the blocks the
    /// default changed and what completes it.
    pub fn input(&mut self, input: Input) -> Reply {
        let Input {
            action,
            default,
            before,
            after,
        } = input;
        let plan = self.plan(&action, &before, default.as_ref());
        let pre = plan.as_ref().map(|_| self.doc.src.clone());
        // The core's default edit goes into the session first: it is what the core now has.
        let splice = match &default {
            Some(applied) => self.edit(applied.range.clone(), &applied.text),
            None => Splice::default(),
        };
        let post = self.doc.src.clone();
        let (Some(plan), Some(pre)) = (plan, pre) else {
            return Reply {
                splice,
                outcome: Outcome::default(),
            };
        };
        let outcome = self.finish(plan, &pre, &before, &after, &post);
        Reply { splice, outcome }
    }
}

/// What the first stage of an action decided, from the text before the default edit.
struct Plan {
    /// The edit the action asks for, relative to the text before the default.
    edit: Option<Edit>,
    caret_to: Option<(usize, Option<usize>)>,
    /// Typed text, for the follow-ups only typing has.
    typed: Option<Typed>,
    /// A table cell to put the caret in, as (block start, row, column).
    cell: Option<(usize, usize, usize)>,
    /// Put the caret back where it was after the edit.
    keep_selection: bool,
    /// The edit is a divider's, which the caret moves below.
    divider: bool,
    /// The slash menu opens after an empty paragraph was made.
    open_slash_after: bool,
    /// Keep the caret at the same shown offset in the block's text.
    keep_shown: Option<usize>,
}

struct Typed {
    block_sign: bool,
    converts: Option<Conversion>,
    slash: bool,
}

struct Conversion {
    opener: Range<usize>,
    closer: String,
    caret: usize,
}

impl Plan {
    fn new(edit: Option<Edit>) -> Self {
        Self {
            edit,
            caret_to: None,
            typed: None,
            cell: None,
            keep_selection: false,
            divider: false,
            open_slash_after: false,
            keep_shown: None,
        }
    }
}

impl Session {
    fn plan(&self, action: &Action, sel: &Selection, default: Option<&Applied>) -> Option<Plan> {
        let doc = &self.doc;
        let selection = sel.anchor.min(sel.head)..sel.anchor.max(sel.head);
        let caret = caret_in(doc, sel);
        let from_act = |act: Act| -> Option<Plan> {
            match act {
                Act::Edit(e) => Some(Plan::new(Some(e))),
                Act::Move(spot, offset) => {
                    let mut plan = Plan::new(None);
                    plan.caret_to = Some((offset, doc.field(spot).map(Field::start)));
                    Some(plan)
                }
                Act::None => None,
            }
        };
        match action {
            Action::Typed(text) => self.plan_typed(text, sel, &selection, caret),
            Action::Enter => {
                let (caret, _) = caret?;
                from_act(edit::enter(doc, caret, selection))
            }
            Action::Backspace => {
                let (caret, _) = caret?;
                from_act(edit::backspace(doc, caret, selection))
            }
            Action::Delete => {
                let (caret, _) = caret?;
                from_act(edit::delete(doc, caret, selection))
            }
            Action::DeleteWord => {
                let (caret, _) = caret?;
                if !selection.is_empty() || caret.at == 0 {
                    return from_act(edit::backspace(doc, caret, selection));
                }
                let field = doc.field(caret.spot)?;
                let start = previous_word(&field.text, caret.at);
                let range = field.source_for(start..caret.at);
                Some(Plan::new(Some(Edit {
                    changes: vec![Change {
                        range: range.clone(),
                        text: String::new(),
                    }],
                    caret: range.start,
                    select_back: 0,
                })))
            }
            Action::Tab { outdent } => {
                let (caret, _) = caret?;
                let block = doc.blocks.get(caret.spot.block)?;
                match &block.kind {
                    Kind::Item { .. } => {
                        let act = if *outdent {
                            edit::outdent(doc, caret.spot.block)
                        } else {
                            edit::indent(doc, caret.spot.block)
                        };
                        let mut plan = from_act(act)?;
                        plan.keep_shown = Some(caret.at);
                        Some(plan)
                    }
                    Kind::Code { .. } if !outdent => {
                        let code = block.code_field()?;
                        if std::ptr::eq(code, &block.fields[caret.spot.field]) {
                            self.plan_typed("    ", sel, &selection, Some((caret, caret.spot)))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            Action::Wrap { kind, url } => {
                let (caret, _) = caret?;
                let field = doc.field(caret.spot)?;
                // A selection reaching past this field formats only its part here.
                let start = if selection.start < field.start() {
                    0
                } else {
                    field.to_display(selection.start)
                };
                let end = if selection.end > field.end() {
                    field.text.len()
                } else {
                    field.to_display(selection.end)
                };
                let range = start.min(end)..end.max(start);
                let range = if range.is_empty() {
                    caret.at..caret.at
                } else {
                    range
                };
                Some(Plan::new(edit::format(doc, caret.spot, range, *kind, url)))
            }
            Action::ToggleTask(at) => {
                let ix = doc.block_at(*at)?;
                let mut plan = Plan::new(edit::toggle_task(doc, ix));
                plan.keep_selection = true;
                Some(plan)
            }
            Action::MoveBlock {
                source,
                target,
                after,
            } => {
                let from = doc.block_at(*source)?;
                let to = doc.block_at(*target)? + usize::from(*after);
                Some(Plan::new(edit::move_block(doc, from, to)))
            }
            Action::Table { at, op, from } => {
                let ix = doc.block_at(*at)?;
                let start = doc.blocks.get(ix)?.range.start;
                let edit = table::edit(doc, ix, *op, *from)?;
                let mut plan = Plan::new(Some(edit.edit));
                plan.cell = Some((start, edit.cell.0, edit.cell.1));
                Some(plan)
            }
            Action::InsertAfter(at) => {
                let ix = doc.block_at(*at)?;
                let mut plan = Plan::new(Some(edit::empty_after(doc, ix)));
                plan.open_slash_after = true;
                Some(plan)
            }
            Action::Paste(paste) => {
                let text = self.paste_text(paste, caret.as_ref().map(|c| &c.0), &selection)?;
                // The core's default put the plain text in; the converted text replaces it.
                let _ = default;
                self.plan_typed(&text, sel, &selection, caret)
            }
            Action::Choose(choice) => {
                let planned = (|| {
                    let kind = new_block(&choice.id)?;
                    let ix = doc.block_at(choice.anchor)?;
                    let hint = sel.field_start;
                    let ix = spot_at(doc, choice.anchor, hint).map_or(ix, |s| s.block);
                    let edit = edit::make_block(
                        doc,
                        ix,
                        choice.anchor..choice.caret,
                        kind,
                        choice.file.as_deref(),
                    )?;
                    let mut plan = Plan::new(Some(edit));
                    plan.divider = kind == NewBlock::Divider;
                    Some(plan)
                })();
                // The command was edited away while the Open panel was up: the chosen image
                // goes in at the caret instead, so the pick is not lost.
                planned.or_else(|| {
                    let file = choice.file.as_deref()?;
                    let at = sel.head.min(doc.src.len());
                    let at = (0..=at).rev().find(|i| doc.src.is_char_boundary(*i))?;
                    let text = format!("![]({file})");
                    let caret = at + text.len();
                    Some(Plan::new(Some(Edit::one(at..at, text, caret))))
                })
            }
        }
    }

    fn paste_text(
        &self,
        paste: &PasteInput,
        caret: Option<&Caret>,
        selection: &Range<usize>,
    ) -> Option<String> {
        let doc = &self.doc;
        let text = if let Some(path) = &paste.image {
            format!("![]({path})")
        } else {
            let converted = (!paste.match_style)
                .then_some(paste.html.as_deref())
                .flatten()
                .filter(|html| paste::has_formatting(html))
                .map(paste::html_to_markdown)
                .filter(|md| !md.trim().is_empty());
            converted.or_else(|| paste.plain.clone())?
        };
        let text = text.replace("\r\n", "\n");
        let text = if doc.nl == "\r\n" {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        // Several lines pasted at the edge of a block with text become blocks of their own.
        let nl = doc.nl;
        Some(match caret {
            Some(caret) if text.contains('\n') && selection.is_empty() => {
                let block = doc.blocks.get(caret.spot.block);
                let field = doc.field(caret.spot);
                let text_block = block.is_some_and(|b| b.is_text() && b.kind != Kind::Empty);
                match field {
                    Some(f) if text_block && !f.text.is_empty() && caret.at == f.text.len() => {
                        format!("{nl}{nl}{}", text.trim_end_matches(['\n', '\r']))
                    }
                    Some(f) if text_block && !f.text.is_empty() && caret.at == 0 => {
                        format!("{}{nl}{nl}", text.trim_end_matches(['\n', '\r']))
                    }
                    _ => text,
                }
            }
            _ => text,
        })
    }

    fn plan_typed(
        &self,
        text: &str,
        sel: &Selection,
        selection: &Range<usize>,
        caret: Option<(Caret, Spot)>,
    ) -> Option<Plan> {
        let doc = &self.doc;
        let Some((caret, spot)) = caret else {
            // An empty document: the text is the document.
            return Some(Plan::new(Some(Edit {
                changes: vec![Change {
                    range: 0..doc.src.len(),
                    text: text.to_string(),
                }],
                caret: text.len(),
                select_back: 0,
            })));
        };
        let _ = sel;
        if doc
            .blocks
            .get(spot.block)
            .is_some_and(|b| matches!(b.kind, Kind::Rule | Kind::Image { .. }))
        {
            return None;
        }
        let edit = edit::insert(doc, spot, selection.clone(), text);
        let field_head = doc
            .field(spot)
            .map(|f| doc.src[f.start()..selection.start.max(f.start())].to_string())
            .unwrap_or_default();
        let block_sign = text == " " && is_block_sign(&field_head);
        let closer = text.len() == 1 && "*_~`)]".contains(text);
        let converts = closer
            .then(|| inline_conversion(doc, &edit, caret))
            .flatten();
        let mut plan = Plan::new(Some(edit));
        plan.typed = Some(Typed {
            block_sign,
            converts,
            slash: text == "/",
        });
        Some(plan)
    }

    /// The second stage: the plan against the text as it is after the default edit, and the
    /// answer it makes.
    fn finish(
        &mut self,
        plan: Plan,
        pre: &str,
        before: &Selection,
        after: &Selection,
        post: &str,
    ) -> Outcome {
        let mut outcome = Outcome {
            caret_to: plan.caret_to,
            ..Outcome::default()
        };
        let Some(edit1) = plan.edit else {
            return outcome;
        };
        // The text after the edit the action asks for, from the text before the default.
        let base = pre.to_string();
        let first = edit1.apply(&base);
        let mut caret = edit1.caret.min(first.len());
        let mut select_back = edit1.select_back;
        let mut final_text = first.clone();
        let mut own_step = false;
        let mut on_undo = None;
        let mut popover = None;
        let mut field_hint = None;

        if let Some(typed) = &plan.typed {
            own_step = typed.block_sign;
            let doc1 = if first == self.doc.src {
                None
            } else {
                Some(parse(&first))
            };
            let doc1 = doc1.as_ref().unwrap_or(&self.doc);
            if let Some(more) =
                edit::after_typing(doc1, caret).or_else(|| edit::after_divider(doc1, caret))
            {
                final_text = more.apply(&first);
                caret = more.caret.min(final_text.len());
                select_back = more.select_back;
            }
            if let Some(conversion) = &typed.converts {
                on_undo = Some(undo_conversion(conversion, &base));
            }
            if typed.slash {
                let at = caret.saturating_sub(1);
                let starts = spot_at(doc1, caret, None)
                    .and_then(|s| doc1.field(s))
                    .is_some_and(|f| {
                        f.start() == at
                            || first[..at]
                                .chars()
                                .next_back()
                                .is_some_and(char::is_whitespace)
                    });
                let in_text = spot_at(doc1, caret, None)
                    .and_then(|s| doc1.blocks.get(s.block))
                    .is_some_and(Block::is_text);
                if starts && in_text && first.as_bytes().get(at) == Some(&b'/') {
                    popover = Some(Popover {
                        anchor: at,
                        items: slash_items(),
                    });
                }
            }
        }
        if plan.divider || plan.open_slash_after || plan.keep_shown.is_some() || plan.cell.is_some()
        {
            let doc1 = parse(&final_text);
            if plan.divider
                && let Some(more) = edit::after_divider(&doc1, caret)
            {
                let next = more.apply(&final_text);
                caret = more.caret.min(next.len());
                final_text = next;
            }
            if plan.open_slash_after {
                // Typing `/` into the new paragraph opens the menu there.
                let doc2 = parse(&final_text);
                if let Some(spot) = spot_at(&doc2, caret, None) {
                    let selection = caret..caret;
                    let edit = edit::insert(&doc2, spot, selection, "/");
                    let next = edit.apply(&final_text);
                    caret = edit.caret.min(next.len());
                    final_text = next;
                    popover = Some(Popover {
                        anchor: caret.saturating_sub(1),
                        items: slash_items(),
                    });
                }
            }
            let doc_final = parse(&final_text);
            if let Some(at) = plan.keep_shown
                && let Some(spot) = spot_at(&doc_final, caret, None)
                && let Some(f) = doc_final.field(spot)
            {
                caret = f.to_source(at.min(f.text.len()));
                field_hint = Some(f.start());
            }
            if let Some((start, row, col)) = plan.cell
                && let Some(ix) = doc_final.block_at(start)
                && let Some(block) = doc_final.blocks.get(ix)
                && let Kind::Table { rows, .. } = &block.kind
                && let Some(field) = table::field_of(rows, row, col)
                && let Some(f) = block.fields.get(field)
            {
                caret = f.start();
                field_hint = Some(f.start());
                select_back = 0;
            }
        }
        let _ = (before, after);
        let change = diff(post, &final_text);
        let keep = plan.keep_selection;
        let hint = field_hint.or_else(|| {
            let doc_final;
            let doc = if final_text == self.doc.src {
                &self.doc
            } else {
                doc_final = parse(&final_text);
                &doc_final
            };
            field_start_of(doc, caret, None).filter(|_| self.is_ambiguous(doc, caret))
        });
        let unchanged = change.is_none()
            && select_back == 0
            && !keep
            && caret == after.head
            && after.anchor == after.head;
        if !unchanged || own_step {
            outcome.edit = Some(EditResult {
                changes: change.into_iter().collect(),
                caret,
                select_back,
                field_start: hint,
                keep_selection: keep,
                own_step,
            });
        }
        outcome.popover = popover;
        outcome.on_undo = on_undo;
        outcome
    }

    /// Whether more than one field fits `offset`, so a hint is worth sending.
    fn is_ambiguous(&self, doc: &Doc, offset: usize) -> bool {
        let Some(ix) = doc.block_at(offset) else {
            return false;
        };
        doc.blocks[ix.saturating_sub(1)..(ix + 2).min(doc.blocks.len())]
            .iter()
            .flat_map(|b| b.fields.iter())
            .filter(|f| f.contains(offset))
            .count()
            > 1
    }
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Whether typing `edit` completes inline formatting: a new formatted run ending at the caret.
fn inline_conversion(doc: &Doc, edit: &Edit, caret: Caret) -> Option<Conversion> {
    let before = doc.field(caret.spot)?;
    let after_src = edit.apply(&doc.src);
    let after = parse(&after_src);
    let spot = after.spot_for(edit.caret, None)?;
    let field = after.field(spot)?;
    let wrap = field
        .wraps
        .iter()
        .find(|w| w.source.end == edit.caret && w.kind != WrapKind::Image)?;
    if before
        .wraps
        .iter()
        .any(|w| w.kind == wrap.kind && w.source.start == wrap.source.start)
    {
        return None;
    }
    let inner = field.source_for(wrap.display.clone());
    Some(Conversion {
        opener: wrap.source.start..inner.start,
        closer: edit.changes.first()?.text.clone(),
        caret: edit.caret,
    })
}

/// What undo does right after the typing that made `conversion`: the opening signs are
/// escaped, so the closing ones match nothing, and the closing character goes back in.
fn undo_conversion(conversion: &Conversion, text: &str) -> EditResult {
    let opener = text.get(conversion.opener.clone()).unwrap_or_default();
    let escaped: String = opener.chars().flat_map(|c| ['\\', c]).collect();
    let at = conversion.caret.saturating_sub(conversion.closer.len());
    let added = escaped.len() - opener.len();
    EditResult {
        changes: vec![
            Change {
                range: conversion.opener.clone(),
                text: escaped,
            },
            Change {
                range: at..at,
                text: conversion.closer.clone(),
            },
        ],
        caret: at + added + conversion.closer.len(),
        select_back: 0,
        field_start: None,
        keep_selection: false,
        own_step: false,
    }
}

/// A word, for a caller that needs the shown word around a place.
pub fn word_around(text: &str, at: usize) -> Range<usize> {
    word_at(text, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The core's side of an input: `src` has the caret at `|`. Applies `default` the way the
    /// core would, asks the session, applies the answer and returns the text with `|` at the
    /// caret, and the reply.
    fn run(
        src: &str,
        action: Action,
        default: impl Fn(&str, usize) -> Option<Applied>,
    ) -> (String, Reply) {
        let at = src.find('‸').unwrap_or(0);
        let clean = src.replacen('‸', "", 1);
        let mut session = Session::new(&clean);
        session.parse();
        let doc = parse(&clean);
        let field_start = doc
            .spot_for(at, None)
            .and_then(|s| doc.field(s))
            .map(Field::start);
        let sel = Selection {
            anchor: at,
            head: at,
            field_start,
        };
        let applied = default(&clean, at);
        let mut text = clean.clone();
        let mut head = at;
        if let Some(a) = &applied {
            text.replace_range(a.range.clone(), &a.text);
            head = a.range.start + a.text.len();
        }
        let after = Selection {
            anchor: head,
            head,
            field_start: None,
        };
        let reply = session.input(Input {
            action,
            default: applied,
            before: sel,
            after,
        });
        // The session's text is the core's text after the default.
        assert_eq!(session.text(), text);
        let mut caret = head;
        if let Some(edit) = &reply.outcome.edit {
            for change in edit.changes.iter().rev() {
                text.replace_range(change.range.clone(), &change.text);
            }
            caret = edit.caret;
        } else if let Some((offset, _)) = reply.outcome.caret_to {
            caret = offset;
        }
        text.insert(caret.min(text.len()), '‸');
        (text, reply)
    }

    fn typed(text: &'static str) -> impl Fn(&str, usize) -> Option<Applied> {
        move |_, at| {
            Some(Applied {
                range: at..at,
                text: text.to_string(),
            })
        }
    }

    fn none(_: &str, _: usize) -> Option<Applied> {
        None
    }

    #[test]
    fn plain_typing_needs_no_answer() {
        let (text, reply) = run("hello‸", Action::Typed("x".into()), typed("x"));
        assert_eq!(text, "hellox‸");
        assert!(reply.outcome.edit.is_none());
    }

    #[test]
    fn a_task_sign_becomes_a_task_item() {
        let (text, _) = run("[ ]‸", Action::Typed(" ".into()), typed(" "));
        assert_eq!(text, "- [ ] ‸");
    }

    #[test]
    fn enter_in_a_list_continues_it() {
        let (text, _) = run("- one‸", Action::Enter, none);
        assert_eq!(text, "- one\n- ‸");
    }

    #[test]
    fn enter_in_a_paragraph_starts_the_next() {
        let (text, _) = run("one‸", Action::Enter, none);
        assert_eq!(text, "one\n‸");
    }

    #[test]
    fn enter_before_spaces_puts_the_caret_where_the_rest_starts() {
        let (text, _) = run("Hello‸ world", Action::Enter, none);
        assert_eq!(text, "Hello\n\n ‸world");
        // An indent of four columns makes the rest code: the caret stays in front of it.
        let (text, _) = run("Hello‸     world", Action::Enter, none);
        assert_eq!(text, "Hello\n\n‸     world");
    }

    #[test]
    fn enter_before_trailing_spaces_keeps_the_caret_in_front_of_them() {
        let (text, _) = run("Hello‸ \nnext", Action::Enter, none);
        assert!(text.contains('‸'), "{text:?}");
        assert!(!text.contains(" ‸"), "{text:?}");
    }

    #[test]
    fn backspace_the_core_already_did_is_not_repeated() {
        let (text, reply) = run("abc‸", Action::Backspace, |_, at| {
            Some(Applied {
                range: at - 1..at,
                text: String::new(),
            })
        });
        assert_eq!(text, "ab‸");
        assert!(reply.outcome.edit.is_none());
    }

    #[test]
    fn backspace_at_the_start_of_an_item_makes_it_a_paragraph() {
        let (text, _) = run("- ‸one", Action::Backspace, none);
        assert_eq!(text, "‸one");
    }

    #[test]
    fn a_chosen_image_lands_at_the_caret_when_the_command_is_gone() {
        let (text, _) = run(
            "word‸",
            Action::Choose(Choice {
                id: "image".into(),
                anchor: 40,
                caret: 44,
                file: Some("pics/a.png".into()),
            }),
            none,
        );
        assert_eq!(text, "word![](pics/a.png)‸");
    }

    #[test]
    fn typing_on_the_empty_last_line_starts_a_block() {
        let (text, _) = run(
            "# Notes\n\nFirst.\n‸",
            Action::Typed("#".into()),
            typed("#"),
        );
        assert_eq!(text, "# Notes\n\nFirst.\n\n#‸");
    }

    #[test]
    fn a_slash_at_the_start_opens_the_menu() {
        let (_, reply) = run("a\n\n‸", Action::Typed("/".into()), typed("/"));
        let popover = reply.outcome.popover;
        assert_eq!(popover.as_ref().map(|p| p.anchor), Some(3));
        assert_eq!(popover.map(|p| p.items.len()), Some(12));
    }

    #[test]
    fn choosing_heading_replaces_the_command() {
        let (text, _) = run(
            "/h1‸",
            Action::Choose(Choice {
                id: "heading1".into(),
                anchor: 0,
                caret: 3,
                file: None,
            }),
            none,
        );
        assert_eq!(text, "# ‸");
    }

    #[test]
    fn a_table_row_goes_in_and_the_caret_follows() {
        let (text, _) = run(
            "| a | b |\n| --- | --- |\n| 1 | 2 |‸",
            Action::Table {
                at: 0,
                op: TableOp::InsertRow { at: 2 },
                from: (1, 0),
            },
            none,
        );
        assert_eq!(
            text.replace('‸', ""),
            "| a | b |\n| --- | --- |\n| 1 | 2 |\n|  |  |"
        );
        // In the first cell of the new row.
        assert!(text.contains("|‸ ") || text.contains("| ‸"), "{text}");
    }

    #[test]
    fn rich_text_pastes_as_markdown() {
        let (text, _) = run(
            "‸",
            Action::Paste(PasteInput {
                plain: Some("bold".into()),
                html: Some("<p><b>bold</b></p>".into()),
                match_style: false,
                image: None,
            }),
            |_, at| {
                Some(Applied {
                    range: at..at,
                    text: "bold".into(),
                })
            },
        );
        assert_eq!(text, "**bold**‸");
    }

    #[test]
    fn match_style_pastes_the_plain_text() {
        let (text, _) = run(
            "‸",
            Action::Paste(PasteInput {
                plain: Some("bold".into()),
                html: Some("<p><b>bold</b></p>".into()),
                match_style: true,
                image: None,
            }),
            |_, at| {
                Some(Applied {
                    range: at..at,
                    text: "bold".into(),
                })
            },
        );
        assert_eq!(text, "bold‸");
    }

    #[test]
    fn closing_inline_formatting_offers_the_undo() {
        let (_, reply) = run("**bold*‸", Action::Typed("*".into()), typed("*"));
        assert!(reply.outcome.on_undo.is_some());
    }

    #[test]
    fn splices_keep_the_blocks_equal_to_a_parse() {
        let text = "# Title\n\n- one\n- two\n\n```rs\nfn a() {}\n```\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\nend\n";
        let mut session = Session::new(text);
        session.parse();
        let mut now = text.to_string();
        let steps: &[(Range<usize>, &str)] = &[
            (9..9, "x"),
            (12..12, "\n"),
            (20..21, ""),
            (30..30, "```\n"),
            (3..9, ""),
            (0..0, "para\n\n"),
        ];
        for (range, with) in steps {
            let r = range.start.min(now.len())..range.end.min(now.len());
            now.replace_range(r.clone(), with);
            session.edit(r, with);
            let expect = parse(&now);
            assert_eq!(session.text(), now);
            assert_eq!(
                format!("{:?}", session.doc().blocks),
                format!("{:?}", expect.blocks),
                "after {range:?} {with:?}"
            );
        }
    }

    /// Return ten times in an empty document, then type, then take it all back: each blank line
    /// after the first is an empty block, as a parse of the whole text gives.
    #[test]
    fn splices_of_blank_lines_keep_the_blocks_equal_to_a_parse() {
        let mut session = Session::new("");
        session.parse();
        let mut now = String::new();
        let mut steps: Vec<(Range<usize>, &str)> = (0..10).map(|n| (n..n, "\n")).collect();
        steps.push((10..10, "x"));
        steps.push((10..11, ""));
        steps.extend((0..10).rev().map(|n| (n..n + 1, "")));
        for (range, with) in steps {
            now.replace_range(range.clone(), with);
            session.edit(range.clone(), with);
            assert_eq!(session.text(), now);
            // An empty text has the placeholder block, which a parse never returns.
            if now.is_empty() {
                continue;
            }
            assert_eq!(
                format!("{:?}", session.doc().blocks),
                format!("{:?}", parse(&now).blocks),
                "after {range:?} {with:?}"
            );
        }
    }

    #[test]
    fn the_core_patch_describes_typing_like_a_parse() {
        let text = "# Title\n\nsome text here\n\n- item\n";
        let mut doc = parse(text);
        let at = text.find("text").unwrap_or(0) + 4;
        doc.patch(at..at, "s");
        let expect = parse(&doc.src);
        assert_eq!(format!("{:?}", doc.blocks), format!("{:?}", expect.blocks));
        doc.patch(at..at + 1, "");
        let expect = parse(&doc.src);
        assert_eq!(format!("{:?}", doc.blocks), format!("{:?}", expect.blocks));
    }
}
