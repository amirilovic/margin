//! Editing operations on the Markdown source.
//!
//! Each operation reads the parsed [`Doc`] and returns the byte ranges of the source to
//! replace and where the caret goes, so it only ever rewrites the block being edited. The view
//! applies the changes to the code editor's text, as one undo step.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use super::doc::{Block, Doc, Field, Kind, Spot, WrapKind};

/// One replacement in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub range: Range<usize>,
    pub text: String,
}

/// Replacements that do not overlap, and the caret's source offset after them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub changes: Vec<Change>,
    pub caret: usize,
    /// Text to select after the edit, from the caret back, in bytes.
    pub select_back: usize,
}

impl Edit {
    fn one(range: Range<usize>, text: impl Into<String>, caret: usize) -> Self {
        Self {
            changes: vec![Change {
                range,
                text: text.into(),
            }],
            caret,
            select_back: 0,
        }
    }

    /// The changes from the last to the first, the order to apply them in.
    pub fn ordered(&self) -> Vec<Change> {
        let mut changes = self.changes.clone();
        changes.sort_by_key(|c| std::cmp::Reverse(c.range.start));
        changes
    }

    /// The source after the edit.
    pub fn apply(&self, src: &str) -> String {
        let mut out = src.to_string();
        for change in self.ordered() {
            out.replace_range(change.range, &change.text);
        }
        out
    }
}

/// What a key does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Edit(Edit),
    /// Only moves the caret, to a source offset in `Spot`.
    Move(Spot, usize),
    None,
}

/// Where the caret is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caret {
    pub spot: Spot,
    /// Shown offset in the spot's field.
    pub at: usize,
}

fn field(doc: &Doc, spot: Spot) -> Option<&Field> {
    doc.field(spot)
}

/// The text before `offset` on its line.
fn line_head(doc: &Doc, offset: usize) -> &str {
    let line = doc.line_of(offset);
    &doc.src[doc.line_start(line)..offset]
}

fn is_blank_line(doc: &Doc, line: usize) -> bool {
    doc.line_text(line).trim().is_empty()
}

/// Typing `text` with the selection `selection` (source bytes) and the caret in `spot`.
pub fn insert(doc: &Doc, spot: Spot, selection: Range<usize>, text: &str) -> Edit {
    let block = doc.blocks.get(spot.block);
    if selection.is_empty()
        && let Some(block) = block
    {
        let at = selection.start;
        if block.kind == Kind::Empty {
            return into_empty_line(doc, at, text);
        }
        // An empty code block with no line for its code yet.
        if let Some(code) = block.code_field()
            && code.segs.is_empty()
            && std::ptr::eq(code, &block.fields[spot.field])
            && doc.src[at..].starts_with(['`', '~'])
        {
            let caret = at + text.len();
            return Edit::one(at..at, format!("{text}{}", doc.nl), caret);
        }
    }
    if let Some(changes) = delete_in_field(doc, spot, selection.clone()) {
        return with_text_at_start(changes, text, selection.start);
    }
    Edit::one(selection.clone(), text, selection.start + text.len())
}

/// The changes that delete a selection inside one field: the shown characters only, so the
/// signs of formatting that keeps some of its text stay. A formatted run selected whole goes
/// with its signs. `None` when the selection leaves the field.
fn delete_in_field(doc: &Doc, spot: Spot, selection: Range<usize>) -> Option<Vec<Change>> {
    let f = doc.field(spot)?;
    if selection.is_empty() || selection.start < f.start() || selection.end > f.end() {
        return None;
    }
    let shown = f.to_display(selection.start)..f.to_display(selection.end);
    if shown.is_empty() {
        return None;
    }
    // Formatted runs inside the selection, outermost only.
    let covered: Vec<Range<usize>> = f
        .wraps
        .iter()
        .filter(|w| {
            !w.display.is_empty() && shown.start <= w.display.start && w.display.end <= shown.end
        })
        .map(|w| w.source.clone())
        .collect();
    let outer: Vec<Range<usize>> = covered
        .iter()
        .filter(|r| {
            !covered
                .iter()
                .any(|o| o != *r && o.start <= r.start && r.end <= o.end)
        })
        .cloned()
        .collect();
    let mut changes: Vec<Change> = Vec::new();
    for seg in &f.segs {
        let start = seg.display.start.max(shown.start);
        let end = seg.display.end.min(shown.end);
        if start >= end {
            continue;
        }
        let source = if seg.verbatim {
            seg.source.start + (start - seg.display.start)
                ..seg.source.start + (end - seg.display.start)
        } else {
            seg.source.clone()
        };
        if outer
            .iter()
            .any(|o| o.start <= source.start && source.end <= o.end)
        {
            continue;
        }
        changes.push(Change {
            range: source,
            text: String::new(),
        });
    }
    changes.extend(outer.into_iter().map(|range| Change {
        range,
        text: String::new(),
    }));
    // Pieces that touch become one change.
    changes.sort_by_key(|c| c.range.start);
    let mut merged: Vec<Change> = Vec::new();
    for change in changes {
        match merged.last_mut() {
            Some(last) if last.range.end >= change.range.start => {
                last.range.end = last.range.end.max(change.range.end);
            }
            _ => merged.push(change),
        }
    }
    (!merged.is_empty()).then_some(merged)
}

/// `changes` (deletions, in order) with `text` typed where the first one starts.
fn with_text_at_start(mut changes: Vec<Change>, text: &str, fallback: usize) -> Edit {
    let at = changes.first().map_or(fallback, |c| c.range.start);
    if let Some(first) = changes.first_mut() {
        first.text = text.to_string();
    }
    Edit {
        changes,
        caret: at + text.len(),
        select_back: 0,
    }
}

/// Deletes a selection: inside one field it keeps formatting signs, across blocks it removes
/// the source between the ends.
fn delete_selection(doc: &Doc, spot: Spot, selection: Range<usize>) -> Edit {
    match delete_in_field(doc, spot, selection.clone()) {
        Some(changes) => with_text_at_start(changes, "", selection.start),
        None => Edit::one(selection.clone(), "", selection.start),
    }
}

/// Typing into an empty paragraph: the text gets blank lines around it, so it stays its own
/// paragraph.
fn into_empty_line(doc: &Doc, at: usize, text: &str) -> Edit {
    let nl = doc.nl;
    let before = &doc.src[..at];
    let prefix = if before.is_empty() || before.ends_with(&format!("{nl}{nl}")) {
        String::new()
    } else if before.ends_with(nl) {
        nl.to_string()
    } else {
        format!("{nl}{nl}")
    };
    let after = &doc.src[at..];
    let suffix = match after.strip_prefix(nl) {
        Some(rest) if !rest.is_empty() && !rest.starts_with(nl) => nl.to_string(),
        _ => String::new(),
    };
    let caret = at + prefix.len() + text.len();
    Edit::one(at..at, format!("{prefix}{text}{suffix}"), caret)
}

/// After typing at `caret`, the Markdown sign the typing completed, if it needs more than the
/// typed text: `[ ] ` becomes a task item and three backticks a code block.
pub fn after_typing(doc: &Doc, caret: usize) -> Option<Edit> {
    if let Some(edit) = open_fence(doc, caret) {
        return Some(edit);
    }
    let spot = doc.spot_for(caret, None)?;
    let block = doc.blocks.get(spot.block)?;
    if block.kind != Kind::Paragraph {
        return None;
    }
    let field = block.field()?;
    let head = &doc.src[field.start()..caret];
    if field.to_display(caret) != field.text.len() && head != "[ ] " && head != "[x] " {
        return None;
    }
    let line_head = line_head(doc, field.start());
    if !line_head.trim_start_matches([' ', '>']).is_empty() && block.indent == 0 {
        return None;
    }
    match head {
        "[ ] " | "[x] " | "[X] " => {
            let at = field.start();
            Some(Edit::one(at..at, "- ", caret + 2))
        }
        _ => None,
    }
}

/// Three backticks typed on their own line open a code block that runs to the end of the
/// file. The closing fence goes in at once, with an empty line for the code.
fn open_fence(doc: &Doc, caret: usize) -> Option<Edit> {
    let line = doc.line_of(caret);
    if doc.line_end(line) != caret {
        return None;
    }
    let text = doc.line_text(line);
    let content = text.trim_start_matches([' ', '>']);
    let fence = content.trim_end();
    if fence != "```" && fence != "~~~" {
        return None;
    }
    let ix = doc.block_at(caret)?;
    let block = doc.blocks.get(ix)?;
    if !matches!(block.kind, Kind::Code { fenced: true, .. })
        || doc.line_of(block.range.start) != line
    {
        return None;
    }
    let last = doc.line_of(block.range.end);
    let closed = last > line && {
        let t = doc.line_text(last).trim_start_matches([' ', '>']);
        t.starts_with(&fence[..1].repeat(3))
    };
    if closed {
        return None;
    }
    let nl = doc.nl;
    let prefix = continuation(&text[..text.len() - content.len()]);
    Some(Edit::one(
        caret..caret,
        format!("{nl}{prefix}{nl}{prefix}{fence}"),
        caret,
    ))
}

/// After typing `---` into its own paragraph, the divider takes it and the caret moves to an
/// empty paragraph below.
pub fn after_divider(doc: &Doc, caret: usize) -> Option<Edit> {
    let ix = doc.block_at(caret)?;
    let block = doc.blocks.get(ix)?;
    if block.kind != Kind::Rule || block.range.end != caret {
        return None;
    }
    Some(empty_after(doc, ix))
}

/// A new empty paragraph after block `ix`, with the caret in it.
pub fn empty_after(doc: &Doc, ix: usize) -> Edit {
    let end = subtree_end(doc, ix);
    let nl = doc.nl;
    let after = &doc.src[end.min(doc.src.len())..];
    match after.strip_prefix(nl) {
        // The end of the file: one line end makes the empty last line.
        None if after.is_empty() => Edit::one(end..end, nl, end + nl.len()),
        // The next block follows on the next line: a blank line and the empty paragraph.
        Some(rest)
            if !rest.is_empty()
                && !rest
                    .trim_start_matches([' ', '\t'])
                    .starts_with(['\n', '\r']) =>
        {
            Edit::one(end..end, format!("{nl}{nl}"), end + 2 * nl.len())
        }
        // A blank line follows already: one more line for the paragraph.
        _ => Edit::one(
            end..end,
            nl,
            (end + 2 * nl.len()).min(doc.src.len() + nl.len()),
        ),
    }
}

/// The end of block `ix` with the list items nested in it.
fn subtree_end(doc: &Doc, ix: usize) -> usize {
    let Some(block) = doc.blocks.get(ix) else {
        return doc.src.len();
    };
    if !matches!(block.kind, Kind::Item { .. }) {
        return block.range.end;
    }
    let mut end = block.range.end;
    for next in &doc.blocks[ix + 1..] {
        if next.indent > block.indent && next.kind != Kind::Empty {
            end = next.range.end;
        } else {
            break;
        }
    }
    end
}

/// The text between a block's line start and its content: quote signs, indentation and a
/// list marker.
fn prefix(doc: &Doc, block: &Block) -> String {
    let start = block.fields.first().map_or(block.range.start, Field::start);
    let line = doc.line_of(start);
    doc.src[doc.line_start(line)..start].to_string()
}

/// The prefix a new line inside the same quote and list item continues with: quote signs and
/// spaces only.
fn continuation(prefix: &str) -> String {
    prefix
        .chars()
        .map(|c| {
            if c == '>' || c == ' ' || c == '\t' {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
}

/// The marker for the item after one whose line starts with `prefix`.
fn next_marker(prefix: &str) -> String {
    let lead = prefix.len() - prefix.trim_start_matches([' ', '\t', '>']).len();
    let (head, rest) = prefix.split_at(lead);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let rest_after = &rest[digits.len()..];
    let (marker, tail) = if digits.is_empty() {
        let marker = rest.chars().next().unwrap_or('-');
        (
            marker.to_string(),
            &rest[marker.len_utf8().min(rest.len())..],
        )
    } else {
        let number = digits.parse::<u64>().map_or(1, |n| n + 1);
        let delim = rest_after.chars().next().unwrap_or('.');
        (
            format!("{number}{delim}"),
            &rest_after[delim.len_utf8().min(rest_after.len())..],
        )
    };
    // Keep a task box, unchecked.
    let task = if tail.trim_start().starts_with('[') {
        "[ ] "
    } else {
        ""
    };
    format!("{head}{marker} {task}")
}

/// Return at `caret`.
pub fn enter(doc: &Doc, caret: Caret, selection: Range<usize>) -> Action {
    let Some(block) = doc.blocks.get(caret.spot.block) else {
        return Action::None;
    };
    let Some(f) = field(doc, caret.spot) else {
        return Action::None;
    };
    let nl = doc.nl;
    let at = f.to_source(caret.at);
    let selection = if selection.is_empty() {
        at..at
    } else {
        selection
    };
    match &block.kind {
        Kind::Empty => Action::Edit(Edit::one(at..at, nl, at + nl.len())),
        Kind::Code { fenced, .. } => {
            if *fenced && caret.spot.field == 0 {
                let body = &block.fields[1];
                return Action::Move(
                    Spot {
                        block: caret.spot.block,
                        field: 1,
                    },
                    body.start(),
                );
            }
            let text = format!("{nl}{}", continuation(&prefix(doc, block)));
            Action::Edit(Edit::one(
                selection.clone(),
                text.clone(),
                selection.start + text.len(),
            ))
        }
        Kind::Raw { .. } => {
            Action::Edit(Edit::one(selection.clone(), nl, selection.start + nl.len()))
        }
        Kind::Table { rows, .. } => {
            // Down to the same column in the next row.
            let cols = rows.first().copied().unwrap_or(1).max(1);
            let next = caret.spot.field + cols;
            match block.fields.get(next) {
                Some(cell) => Action::Move(
                    Spot {
                        block: caret.spot.block,
                        field: next,
                    },
                    cell.end(),
                ),
                None => Action::Edit(empty_after(doc, caret.spot.block)),
            }
        }
        Kind::Rule | Kind::Image { .. } => Action::Edit(empty_after(doc, caret.spot.block)),
        Kind::Item { .. } => {
            if f.text.is_empty() {
                return end_item(doc, caret.spot.block);
            }
            let prefix = prefix(doc, block);
            let text = format!("{nl}{}", next_marker(&prefix));
            Action::Edit(Edit::one(
                selection.clone(),
                text.clone(),
                selection.start + text.len(),
            ))
        }
        Kind::Paragraph | Kind::Heading(_) => {
            let shown_end = f.to_display(selection.end) >= f.text.len();
            if shown_end && selection.is_empty() {
                return Action::Edit(empty_after(doc, caret.spot.block));
            }
            let prefix = prefix(doc, block);
            let cont = continuation(&prefix);
            if caret.at == 0 && selection.is_empty() && !f.text.is_empty() {
                // A new empty paragraph above; the caret stays with the text.
                let line_start = doc.line_start(doc.line_of(f.start()));
                let text = format!("{}{nl}", cont.trim_end());
                return Action::Edit(Edit::one(
                    line_start..line_start,
                    text.clone(),
                    at + text.len(),
                ));
            }
            // Split: the rest becomes a paragraph after a blank line.
            let text = format!("{nl}{}{nl}{cont}", cont.trim_end());
            Action::Edit(Edit::one(
                selection.clone(),
                text.clone(),
                selection.start + text.len(),
            ))
        }
    }
}

/// Return or Backspace in an empty list item: a nested item moves out a level, a top-level
/// item becomes an empty paragraph and ends the list.
fn end_item(doc: &Doc, ix: usize) -> Action {
    let Some(block) = doc.blocks.get(ix) else {
        return Action::None;
    };
    if block.indent > 1 {
        return outdent(doc, ix);
    }
    Action::Edit(line_to_empty(doc, ix))
}

/// Clears block `ix`'s line and leaves an empty paragraph there.
fn line_to_empty(doc: &Doc, ix: usize) -> Edit {
    let nl = doc.nl;
    let Some(block) = doc.blocks.get(ix) else {
        return Edit::one(0..0, "", 0);
    };
    let line = doc.line_of(block.range.start);
    let start = doc.line_start(line);
    let end = doc.line_end(line);
    let blank_before = line == 0 || is_blank_line(doc, line - 1);
    let text = if blank_before {
        String::new()
    } else {
        nl.to_string()
    };
    // Without a blank line before, the cleared line only separates; the empty paragraph is
    // the line after it, which the blank line before the next block provides.
    let needs_after = line + 1 < doc.line_count() && !is_blank_line(doc, line + 1);
    let text = if needs_after && !blank_before {
        format!("{text}{nl}")
    } else {
        text
    };
    let caret = start + if blank_before { 0 } else { nl.len() };
    Edit::one(start..end, text, caret)
}

/// Backspace with the caret at `caret` and the selection `selection`.
pub fn backspace(doc: &Doc, caret: Caret, selection: Range<usize>) -> Action {
    if !selection.is_empty() {
        return Action::Edit(delete_selection(doc, caret.spot, selection));
    }
    let Some(block) = doc.blocks.get(caret.spot.block) else {
        return Action::None;
    };
    let Some(f) = field(doc, caret.spot) else {
        return Action::None;
    };
    if caret.at > 0 {
        return Action::Edit(delete_shown(
            f,
            previous_boundary(&f.text, caret.at)..caret.at,
        ));
    }
    let start = f.start();
    let line = doc.line_of(start);
    let line_start = doc.line_start(line);
    match &block.kind {
        Kind::Empty => {
            let at = block.range.start;
            if at == 0 {
                let end = doc.nl.len().min(doc.src.len());
                return Action::Edit(Edit::one(0..end, "", 0));
            }
            let nl = doc.nl.len();
            // The caret goes to the end of the block before.
            let previous = doc.step(caret.spot, true);
            let caret_to = previous
                .and_then(|s| doc.field(s))
                .map_or(at - nl, |f| f.end().min(at - nl));
            Action::Edit(Edit::one(at - nl..at, "", caret_to))
        }
        Kind::Heading(_) => {
            // The hashes go; quote signs before them stay.
            let quote = continuation_quote(&doc.src[line_start..start]);
            let from = line_start + quote.len();
            Action::Edit(Edit::one(from..start, "", from))
        }
        Kind::Item { .. } if f.text.is_empty() => end_item(doc, caret.spot.block),
        Kind::Item { .. } => {
            if block.indent > 1 {
                return outdent(doc, caret.spot.block);
            }
            Action::Edit(item_to_paragraph(doc, caret.spot.block))
        }
        Kind::Paragraph if block.quote > 0 => Action::Edit(unquote(doc, caret.spot.block)),
        Kind::Paragraph => merge_back(doc, caret.spot),
        Kind::Code { .. } => {
            let code = block.code_field();
            let is_code = code.is_some_and(|c| std::ptr::eq(c, f));
            let empty = code.is_some_and(|c| c.text.is_empty());
            let info_empty = match block.kind {
                Kind::Code { fenced: true, .. } => block.fields[0].text.is_empty(),
                _ => true,
            };
            if empty && (info_empty || is_code) {
                return Action::Edit(line_to_empty_range(doc, block.range.clone()));
            }
            step_back(doc, caret.spot)
        }
        Kind::Table { .. } | Kind::Raw { .. } | Kind::Rule | Kind::Image { .. } => {
            step_back(doc, caret.spot)
        }
    }
}

/// Moves the caret to the end of the field before.
fn step_back(doc: &Doc, spot: Spot) -> Action {
    match doc.step(spot, true) {
        Some(previous) => match doc.field(previous) {
            Some(f) => Action::Move(previous, f.end()),
            None => Action::None,
        },
        None => Action::None,
    }
}

/// Replaces the lines of `range` with one empty paragraph.
fn line_to_empty_range(doc: &Doc, range: Range<usize>) -> Edit {
    let start = doc.line_start(doc.line_of(range.start));
    let end = range.end;
    Edit::one(start..end, "", start)
}

/// Backspace at the start of a paragraph: joins it to the text block before, removes an empty
/// paragraph, divider or image before it, or moves into a block that cannot take the text.
fn merge_back(doc: &Doc, spot: Spot) -> Action {
    let Some(block) = doc.blocks.get(spot.block) else {
        return Action::None;
    };
    let Some(f) = block.field() else {
        return Action::None;
    };
    let Some(previous_ix) = spot.block.checked_sub(1) else {
        return Action::None;
    };
    let previous = &doc.blocks[previous_ix];
    let nl = doc.nl.len();
    match &previous.kind {
        Kind::Empty => {
            let at = previous.range.start;
            if at < nl {
                let end = (at + nl).min(doc.src.len());
                return Action::Edit(Edit::one(at..end, "", f.start() - (end - at)));
            }
            Action::Edit(Edit::one(at - nl..at, "", f.start() - nl))
        }
        Kind::Paragraph | Kind::Heading(_) | Kind::Item { .. } => {
            let Some(pf) = previous.field() else {
                return Action::None;
            };
            let end = pf.end();
            Action::Edit(Edit::one(end..f.start(), "", end))
        }
        Kind::Rule | Kind::Image { .. } => {
            let start = previous.range.start;
            let line_start = doc.line_start(doc.line_of(f.start()));
            Action::Edit(Edit::one(start..line_start, "", start))
        }
        _ => step_back(doc, spot),
    }
}

/// A top-level list item becomes a paragraph, with blank lines that end the list around it.
fn item_to_paragraph(doc: &Doc, ix: usize) -> Edit {
    let nl = doc.nl;
    let Some(block) = doc.blocks.get(ix) else {
        return Edit::one(0..0, "", 0);
    };
    let Some(f) = block.field() else {
        return Edit::one(0..0, "", 0);
    };
    let line = doc.line_of(f.start());
    let line_start = doc.line_start(line);
    let quote_lead = continuation_quote(&doc.src[line_start..f.start()]);
    let blank_before = line == 0 || is_blank_line(doc, line - 1);
    let mut changes = vec![Change {
        range: line_start..f.start(),
        text: format!("{}{quote_lead}", if blank_before { "" } else { nl }),
    }];
    let last_line = doc.line_of(block.range.end);
    if last_line + 1 < doc.line_count() && !is_blank_line(doc, last_line + 1) {
        let end = doc.line_end(last_line);
        changes.push(Change {
            range: end..end,
            text: nl.to_string(),
        });
    }
    let shift = if blank_before { 0 } else { nl.len() };
    Edit {
        changes,
        caret: line_start + shift + quote_lead.len(),
        select_back: 0,
    }
}

/// The quote signs at the start of a line prefix, without list markers.
fn continuation_quote(prefix: &str) -> String {
    let content = prefix.trim_start_matches([' ', '>']);
    let quote = &prefix[..prefix.len() - content.len()];
    if quote.contains('>') {
        quote.to_string()
    } else {
        String::new()
    }
}

/// A quoted paragraph leaves the quote.
fn unquote(doc: &Doc, ix: usize) -> Edit {
    let nl = doc.nl;
    let Some(block) = doc.blocks.get(ix) else {
        return Edit::one(0..0, "", 0);
    };
    let first = doc.line_of(block.range.start);
    let last = doc.line_of(block.range.end);
    let mut changes = Vec::new();
    for line in first..=last {
        let start = doc.line_start(line);
        let text = doc.line_text(line);
        let content = text.trim_start_matches([' ', '>']);
        let lead = text.len() - content.len();
        let lead = if text[..lead].contains('>') { lead } else { 0 };
        if lead > 0 {
            changes.push(Change {
                range: start..start + lead,
                text: String::new(),
            });
        }
    }
    let quoted = |line: usize| doc.line_text(line).trim_start().starts_with('>');
    let mut shift = 0;
    if first > 0 && quoted(first - 1) {
        let start = doc.line_start(first);
        changes.push(Change {
            range: start..start,
            text: nl.to_string(),
        });
        shift = nl.len();
    }
    if last + 1 < doc.line_count() && quoted(last + 1) {
        let end = doc.line_end(last);
        changes.push(Change {
            range: end..end,
            text: nl.to_string(),
        });
    }
    Edit {
        changes,
        caret: doc.line_start(first) + shift,
        select_back: 0,
    }
}

/// Deletes the shown `range` of `f`. A formatted run that loses its last character loses its
/// signs too.
fn delete_shown(f: &Field, range: Range<usize>) -> Edit {
    if let Some(wrap) = f.wraps.iter().find(|w| w.display == range) {
        return Edit::one(wrap.source.clone(), "", wrap.source.start);
    }
    let source = f.source_for(range);
    Edit::one(source.clone(), "", source.start)
}

/// Forward Delete.
pub fn delete(doc: &Doc, caret: Caret, selection: Range<usize>) -> Action {
    if !selection.is_empty() {
        return Action::Edit(delete_selection(doc, caret.spot, selection));
    }
    let Some(block) = doc.blocks.get(caret.spot.block) else {
        return Action::None;
    };
    let Some(f) = field(doc, caret.spot) else {
        return Action::None;
    };
    if caret.at < f.text.len() {
        return Action::Edit(delete_shown(f, caret.at..next_boundary(&f.text, caret.at)));
    }
    if !block.is_text() || caret.spot.field + 1 < block.fields.len() {
        return Action::None;
    }
    let Some(next) = doc.blocks.get(caret.spot.block + 1) else {
        return Action::None;
    };
    let end = f.end();
    match &next.kind {
        Kind::Empty => {
            let at = next.range.start;
            let nl = doc.nl.len();
            Action::Edit(Edit::one(at.saturating_sub(nl)..at, "", end))
        }
        Kind::Paragraph | Kind::Heading(_) | Kind::Item { .. } if next.quote == block.quote => {
            match next.field() {
                Some(nf) if block.kind != Kind::Empty => {
                    Action::Edit(Edit::one(end..nf.start(), "", end))
                }
                _ => Action::None,
            }
        }
        _ => Action::None,
    }
}

/// The list items in block `ix`'s subtree, as lines.
fn subtree_lines(doc: &Doc, ix: usize) -> Range<usize> {
    let Some(block) = doc.blocks.get(ix) else {
        return 0..0;
    };
    let first = doc.line_of(block.range.start);
    let last = doc.line_of(subtree_end(doc, ix));
    first..last + 1
}

/// The leading quote signs of a line, which indentation goes after.
fn quote_len(text: &str) -> usize {
    let mut len = 0;
    let bytes = text.as_bytes();
    let mut ix = 0;
    while ix < bytes.len() {
        match bytes[ix] {
            b'>' => {
                ix += 1;
                if bytes.get(ix) == Some(&b' ') {
                    ix += 1;
                }
                len = ix;
            }
            b' ' if text[ix..].trim_start().starts_with('>') => ix += 1,
            _ => break,
        }
    }
    len
}

/// The column of a list item's marker, after quote signs.
fn marker_column(doc: &Doc, block: &Block) -> usize {
    let line = doc.line_of(block.range.start);
    let text = doc.line_text(line);
    let q = quote_len(text);
    let rest = &text[q..];
    rest.len() - rest.trim_start().len()
}

/// The column of a list item's text, after quote signs.
fn content_column(doc: &Doc, block: &Block) -> usize {
    let line = doc.line_of(block.range.start);
    let start = doc.line_start(line);
    let text = doc.line_text(line);
    let q = quote_len(text);
    let content = block
        .fields
        .first()
        .map_or(start + text.len(), |f| f.start().min(start + text.len()));
    // The task box belongs to the marker for nesting.
    let content = match &block.kind {
        Kind::Item {
            task: Some((_, range)),
            ..
        } => range.start.min(content),
        _ => content,
    };
    content.saturating_sub(start + q)
}

/// Tab on a list item: it nests under the item before it.
pub fn indent(doc: &Doc, ix: usize) -> Action {
    let Some(block) = doc.blocks.get(ix) else {
        return Action::None;
    };
    if !matches!(block.kind, Kind::Item { .. }) {
        return Action::None;
    }
    let previous = doc.blocks[..ix]
        .iter()
        .rev()
        .take_while(|b| b.indent >= block.indent || b.kind == Kind::Empty)
        .find(|b| b.indent == block.indent && matches!(b.kind, Kind::Item { .. }));
    let Some(previous) = previous else {
        return Action::None;
    };
    let target = content_column(doc, previous);
    let current = marker_column(doc, block);
    if target <= current {
        return Action::None;
    }
    let pad = " ".repeat(target - current);
    let mut changes = Vec::new();
    let lines = subtree_lines(doc, ix);
    for line in lines.clone() {
        if is_blank_line(doc, line) {
            continue;
        }
        let at = doc.line_start(line) + quote_len(doc.line_text(line));
        changes.push(Change {
            range: at..at,
            text: pad.clone(),
        });
    }
    let caret = block.fields.first().map_or(block.range.start, Field::start) + pad.len();
    Action::Edit(Edit {
        changes,
        caret,
        select_back: 0,
    })
}

/// Shift+Tab on a list item: it moves out to its parent's level. A top-level item becomes a
/// paragraph.
pub fn outdent(doc: &Doc, ix: usize) -> Action {
    let Some(block) = doc.blocks.get(ix) else {
        return Action::None;
    };
    if !matches!(block.kind, Kind::Item { .. }) {
        return Action::None;
    }
    if block.indent <= 1 {
        if block.field().is_some_and(|f| f.text.is_empty()) {
            return Action::Edit(line_to_empty(doc, ix));
        }
        return Action::Edit(item_to_paragraph(doc, ix));
    }
    let parent = doc.blocks[..ix]
        .iter()
        .rev()
        .find(|b| b.indent < block.indent && matches!(b.kind, Kind::Item { .. }));
    let target = parent.map_or(0, |p| marker_column(doc, p));
    let current = marker_column(doc, block);
    let remove = current.saturating_sub(target);
    if remove == 0 {
        return Action::None;
    }
    let mut changes = Vec::new();
    for line in subtree_lines(doc, ix) {
        let text = doc.line_text(line);
        let q = quote_len(text);
        let rest = &text[q..];
        let spaces = (rest.len() - rest.trim_start_matches(' ').len()).min(remove);
        if spaces > 0 {
            let at = doc.line_start(line) + q;
            changes.push(Change {
                range: at..at + spaces,
                text: String::new(),
            });
        }
    }
    let caret = block
        .fields
        .first()
        .map_or(block.range.start, Field::start)
        .saturating_sub(remove);
    Action::Edit(Edit {
        changes,
        caret,
        select_back: 0,
    })
}

/// Clicking a task's box.
pub fn toggle_task(doc: &Doc, ix: usize) -> Option<Edit> {
    let block = doc.blocks.get(ix)?;
    let Kind::Item {
        task: Some((done, range)),
        ..
    } = &block.kind
    else {
        return None;
    };
    let inner = range.start + 1..range.start + 2;
    let caret = block.fields.first().map_or(range.end, Field::end);
    Some(Edit::one(inner, if *done { " " } else { "x" }, caret))
}

/// The signs for a formatting shortcut.
fn signs(kind: WrapKind) -> (&'static str, &'static str) {
    match kind {
        WrapKind::Bold => ("**", "**"),
        WrapKind::Italic => ("*", "*"),
        WrapKind::Strike => ("~~", "~~"),
        WrapKind::Code => ("`", "`"),
        WrapKind::Link => ("[", "]()"),
        WrapKind::Image => ("![", "]()"),
    }
}

/// ⌘B, ⌘I, ⌘E, ⇧⌘X and ⌘K on the shown `range` of the field at `spot`: removes the
/// formatting when the range already has it, adds it otherwise. An empty range takes the word
/// at the caret. For a link, `url` goes in the parentheses.
pub fn format(
    doc: &Doc,
    spot: Spot,
    range: Range<usize>,
    kind: WrapKind,
    url: &str,
) -> Option<Edit> {
    let f = field(doc, spot)?;
    if range.end > f.text.len()
        || !f.text.is_char_boundary(range.start)
        || !f.text.is_char_boundary(range.end)
    {
        return None;
    }
    let range = if range.is_empty() {
        word_at(&f.text, range.start)
    } else {
        // Signs must touch the text: spaces at either end stay outside.
        let text = &f.text[range.clone()];
        let start = range.start + (text.len() - text.trim_start().len());
        let end = range.end - (text.len() - text.trim_end().len());
        if start < end { start..end } else { range }
    };
    if let Some(wrap) = f.wrap_around(kind, &range) {
        let inner = f.source_for(wrap.display.clone());
        let changes = vec![
            Change {
                range: wrap.source.start..inner.start,
                text: String::new(),
            },
            Change {
                range: inner.end..wrap.source.end,
                text: String::new(),
            },
        ];
        let removed_before = inner.start - wrap.source.start;
        return Some(Edit {
            changes,
            caret: inner.end - removed_before,
            select_back: inner.len(),
        });
    }
    let source = f.source_for(range.clone());
    let (open, close) = signs(kind);
    let close = if kind == WrapKind::Link {
        format!("]({url})")
    } else {
        close.to_string()
    };
    if source.is_empty() {
        let at = source.start;
        return Some(Edit::one(at..at, format!("{open}{close}"), at + open.len()));
    }
    let changes = vec![
        Change {
            range: source.start..source.start,
            text: open.to_string(),
        },
        Change {
            range: source.end..source.end,
            text: close,
        },
    ];
    Some(Edit {
        changes,
        caret: source.end + open.len(),
        select_back: source.len(),
    })
}

/// The block kinds the slash menu makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewBlock {
    Text,
    Heading(u8),
    Bulleted,
    Numbered,
    Todo,
    Quote,
    Code,
    Divider,
    Table,
    Image,
}

/// Turns the text block at `ix` into `kind`, replacing the slash command at `command` (the
/// `/` and what was typed after it). A block with other text keeps it and gets the new block
/// after it. `image` is the image's path, for [`NewBlock::Image`]. After a divider the caller
/// runs [`after_divider`] to move the caret below it.
pub fn make_block(
    doc: &Doc,
    ix: usize,
    command: Range<usize>,
    kind: NewBlock,
    image: Option<&str>,
) -> Option<Edit> {
    let block = doc.blocks.get(ix)?;
    let f = block.field()?;
    // The command must still be there: a `/` inside this block.
    if !doc.src.get(command.clone())?.starts_with('/')
        || command.start < f.start()
        || command.end > block.range.end.max(f.end())
    {
        return None;
    }
    let nl = doc.nl;
    let rest_empty = doc.src[f.start()..command.start].trim().is_empty()
        && doc.src[command.end..f.end().max(command.end)]
            .trim()
            .is_empty();
    let line = doc.line_of(f.start());
    let line_start = doc.line_start(line);
    let quote = continuation_quote(&doc.src[line_start..f.start()]);
    let new_text = |kind: NewBlock| -> (String, usize) {
        // The new block's source and where the caret goes in it.
        match kind {
            NewBlock::Text => (String::new(), 0),
            NewBlock::Heading(level) => {
                let signs = format!("{} ", "#".repeat(level as usize));
                (signs.clone(), signs.len())
            }
            NewBlock::Bulleted => ("- ".into(), 2),
            NewBlock::Numbered => ("1. ".into(), 3),
            NewBlock::Todo => ("- [ ] ".into(), 6),
            NewBlock::Quote => ("> ".into(), 2),
            NewBlock::Code => {
                let text = format!("```{nl}{quote}{nl}{quote}```");
                (text, 3)
            }
            NewBlock::Divider => ("---".into(), 3),
            NewBlock::Table => {
                let text =
                    format!("| Column 1 | Column 2 |{nl}{quote}| --- | --- |{nl}{quote}|  |  |");
                (text, 2)
            }
            NewBlock::Image => {
                let path = image.unwrap_or("");
                let text = format!("![]({path})");
                (text.clone(), text.len())
            }
        }
    };
    let (text, caret_in) = new_text(kind);
    if rest_empty {
        // Replace the whole block's line with the new block.
        let start = match block.kind {
            Kind::Heading(_) | Kind::Item { .. } => line_start + quote.len(),
            _ => f.start(),
        };
        let end = f.end().max(command.end);
        let mut edit = if block.kind == Kind::Empty {
            into_empty_line(doc, block.range.start, &text)
        } else {
            Edit::one(start..end, text.clone(), start + text.len())
        };
        let base = edit.caret - text.len();
        edit.caret = base + caret_in;
        return Some(edit);
    }
    // Remove the command and add the block after this one.
    let without = Change {
        range: command.clone(),
        text: String::new(),
    };
    let end = subtree_end(doc, ix);
    let insert = format!("{nl}{quote}{nl}{quote}{text}");
    let caret = end - command.len() + nl.len() * 2 + quote.len() * 2 + caret_in;
    Some(Edit {
        changes: vec![
            without,
            Change {
                range: end..end,
                text: insert,
            },
        ],
        caret,
        select_back: 0,
    })
}

/// Moves block `from` (with the items nested in it) to before block `to`, or to the end when
/// `to` is past the last block.
pub fn move_block(doc: &Doc, from: usize, to: usize) -> Option<Edit> {
    let block = doc.blocks.get(from)?;
    if block.kind == Kind::Empty || to == from || to == from + 1 {
        return None;
    }
    let nl = doc.nl;
    let start = doc.line_start(doc.line_of(block.range.start));
    let end = subtree_end(doc, from);
    let moved = doc.src[start..end].to_string();
    // Remove the block's lines with one line end.
    let remove_end = (end + nl.len()).min(doc.src.len());
    let target_start = match doc.blocks.get(to) {
        Some(target) => doc.line_start(doc.line_of(target.range.start)),
        None => doc.src.len(),
    };
    if (start..remove_end).contains(&target_start) && target_start != start {
        return None;
    }
    let tight = |a: &Block| matches!(a.kind, Kind::Item { .. });
    // Before an empty paragraph the block joins the one above it.
    let neighbour = match doc.blocks.get(to) {
        Some(target) if target.kind == Kind::Empty => {
            to.checked_sub(1).and_then(|i| doc.blocks.get(i))
        }
        other => other,
    };
    let target_is_item = neighbour.is_some_and(tight);
    let sep = if tight(block) && target_is_item {
        nl.to_string()
    } else {
        format!("{nl}{nl}")
    };
    let (insert_at, text) = match doc.blocks.get(to) {
        Some(_) => (target_start, format!("{moved}{sep}")),
        None => {
            let ends_nl = doc.src.ends_with(nl);
            let after_item = doc.blocks.last().is_some_and(tight) && tight(block);
            let lead = match (ends_nl, after_item) {
                (true, true) => String::new(),
                (true, false) => nl.to_string(),
                (false, true) => nl.to_string(),
                (false, false) => format!("{nl}{nl}"),
            };
            (
                doc.src.len(),
                format!("{lead}{moved}{}", if ends_nl { nl } else { "" }),
            )
        }
    };
    // The block's old place keeps no extra blank line.
    let blank_after = remove_end < doc.src.len() && doc.src[remove_end..].starts_with(nl);
    let (start, remove_end) = if tight(block) {
        (start, remove_end)
    } else if blank_after {
        (start, remove_end + nl.len())
    } else if doc.src[..start].ends_with(&format!("{nl}{nl}")) {
        // The last block: the blank line before it goes with it.
        (start - nl.len(), remove_end)
    } else {
        (start, remove_end)
    };
    let changes = vec![
        Change {
            range: start..remove_end,
            text: String::new(),
        },
        Change {
            range: insert_at..insert_at,
            text: text.clone(),
        },
    ];
    let caret = if insert_at > start {
        insert_at - (remove_end - start)
    } else {
        insert_at
    };
    // The moved text may come after the line ends that separate it.
    let lead = text.find(moved.as_str()).unwrap_or(0);
    Some(Edit {
        changes,
        caret: caret + lead + moved.len(),
        select_back: 0,
    })
}

pub fn previous_boundary(text: &str, at: usize) -> usize {
    text[..at]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(ix, _)| ix)
}

pub fn next_boundary(text: &str, at: usize) -> usize {
    text[at..]
        .graphemes(true)
        .next()
        .map_or(text.len(), |g| at + g.len())
}

/// The start of the word before `at`, for ⌥←.
pub fn previous_word(text: &str, at: usize) -> usize {
    let mut last = 0;
    for (ix, word) in text[..at].split_word_bound_indices() {
        if !word.trim().is_empty() {
            last = ix;
        }
    }
    last
}

/// The end of the word after `at`, for ⌥→.
pub fn next_word(text: &str, at: usize) -> usize {
    for (ix, word) in text[at..].split_word_bound_indices() {
        if !word.trim().is_empty() {
            return at + ix + word.len();
        }
    }
    text.len()
}

/// The word around `at`, for a double click and formatting with nothing selected.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    for (ix, word) in text.split_word_bound_indices() {
        let range = ix..ix + word.len();
        if range.start <= at && at <= range.end && !word.trim().is_empty() {
            return range;
        }
    }
    at..at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caret_at(doc: &Doc, offset: usize) -> Caret {
        let spot = doc
            .spot_for(offset, None)
            .unwrap_or(Spot { block: 0, field: 0 });
        let at = doc.field(spot).map_or(0, |f| f.to_display(offset));
        Caret { spot, at }
    }

    /// Runs `op` with the caret at `|` in `src`, and returns the new source with `|` at the
    /// new caret.
    fn run(src: &str, op: impl Fn(&Doc, Caret) -> Action) -> String {
        let at = src.find('|').unwrap_or(0);
        let clean = src.replacen('|', "", 1);
        let doc = Doc::parse(&clean);
        let caret = caret_at(&doc, at);
        match op(&doc, caret) {
            Action::Edit(edit) => {
                let mut out = edit.apply(&clean);
                out.insert(edit.caret.min(out.len()), '|');
                out
            }
            Action::Move(_, to) => {
                let mut out = clean.clone();
                out.insert(to, '|');
                out
            }
            Action::None => src.to_string(),
        }
    }

    fn type_text(src: &str, text: &str) -> String {
        let mut current = src.to_string();
        for ch in text.chars() {
            current = run(&current, |doc, caret| {
                let at = doc.field(caret.spot).map_or(0, |f| f.to_source(caret.at));
                let edit = insert(doc, caret.spot, at..at, &ch.to_string());
                let after = edit.apply(&doc.src);
                let doc2 = Doc::parse(&after);
                if let Some(more) = after_typing(&doc2, edit.caret) {
                    let combined = more.apply(&after);
                    return Action::Edit(Edit::one(0..doc.src.len(), combined, more.caret));
                }
                Action::Edit(edit)
            });
        }
        current
    }

    #[test]
    fn typing_a_heading_sign() {
        assert_eq!(type_text("A\n\n|", "### Plan"), "A\n\n### Plan|");
        let doc = Doc::parse("A\n\n### Plan");
        assert_eq!(doc.blocks[1].kind, Kind::Heading(3));
        assert_eq!(doc.blocks[1].fields[0].text, "Plan");
    }

    #[test]
    fn typing_into_an_empty_paragraph_adds_blank_lines() {
        // The empty paragraph between A and B.
        assert_eq!(type_text("A\n\n|\nB\n", "x"), "A\n\nx|\n\nB\n");
        // The empty paragraph at the end of the file.
        assert_eq!(type_text("A\n|", "x"), "A\n\nx|");
    }

    #[test]
    fn task_and_code_signs() {
        assert_eq!(type_text("|", "[ ] "), "- [ ] |");
        assert_eq!(type_text("|", "```"), "```|\n\n```");
    }

    #[test]
    fn return_splits_and_adds() {
        assert_eq!(
            run("Hello| world\n", |d, c| enter(d, c, 0..0)),
            "Hello\n\n| world\n"
        );
        assert_eq!(
            run("# Head|\n\nNext\n", |d, c| enter(d, c, 0..0)),
            "# Head\n\n|\nNext\n"
        );
        assert_eq!(run("- one|\n", |d, c| enter(d, c, 0..0)), "- one\n- |\n");
        assert_eq!(run("1. one|\n", |d, c| enter(d, c, 0..0)), "1. one\n2. |\n");
        assert_eq!(
            run("- [x] a|\n", |d, c| enter(d, c, 0..0)),
            "- [x] a\n- [ ] |\n"
        );
        assert_eq!(
            run("> quote| here\n", |d, c| enter(d, c, 0..0)),
            "> quote\n>\n> | here\n"
        );
    }

    #[test]
    fn nested_list_and_ending_it() {
        // Return in the last item, then Tab: a nested item.
        let after_return = run("- one\n- two|\n", |d, c| enter(d, c, 0..0));
        assert_eq!(after_return, "- one\n- two\n- |\n");
        let nested = run(&after_return, |d, c| indent(d, c.spot.block));
        assert_eq!(nested, "- one\n- two\n  - |\n");
        let doc = Doc::parse(&nested.replace('|', ""));
        assert_eq!(doc.blocks[2].indent, 2);
        // Backspace on the empty nested item moves it out, and again ends the list.
        let out = run(&nested, |d, c| backspace(d, c, 0..0));
        assert_eq!(out, "- one\n- two\n- |\n");
        let ended = run(&out, |d, c| backspace(d, c, 0..0));
        assert_eq!(ended, "- one\n- two\n\n|\n");
        let doc = Doc::parse(&ended.replace('|', ""));
        assert_eq!(doc.blocks.last().map(|b| &b.kind), Some(&Kind::Empty));
    }

    #[test]
    fn backspace_merges_and_unwraps() {
        assert_eq!(
            run("One\n\n|Two\n", |d, c| backspace(d, c, 0..0)),
            "One|Two\n"
        );
        assert_eq!(run("## |Head\n", |d, c| backspace(d, c, 0..0)), "|Head\n");
        assert_eq!(
            run("- a\n- |b\n", |d, c| backspace(d, c, 0..0)),
            "- a\n\n|b\n"
        );
        assert_eq!(run("a **b|** c\n", |d, c| backspace(d, c, 0..0)), "a | c\n");
        assert_eq!(
            run("A\n\n\n|\nB\n", |d, c| backspace(d, c, 0..0)),
            "A\n\n|\nB\n"
        );
    }

    #[test]
    fn tasks_toggle_in_the_source() {
        let src = "- [ ] todo\n";
        let doc = Doc::parse(src);
        let edit = toggle_task(&doc, 0).map(|e| e.apply(src));
        assert_eq!(edit.as_deref(), Some("- [x] todo\n"));
    }

    #[test]
    fn formatting_wraps_and_unwraps() {
        let src = "say hello now\n";
        let doc = Doc::parse(src);
        let spot = Spot { block: 0, field: 0 };
        let bold = format(&doc, spot, 4..9, WrapKind::Bold, "").map(|e| e.apply(src));
        assert_eq!(bold.as_deref(), Some("say **hello** now\n"));
        let src = "say **hello** now\n";
        let doc = Doc::parse(src);
        let plain = format(&doc, spot, 4..9, WrapKind::Bold, "").map(|e| e.apply(src));
        assert_eq!(plain.as_deref(), Some("say hello now\n"));
        let spaced = format(
            &Doc::parse("say hello now\n"),
            spot,
            3..10,
            WrapKind::Italic,
            "",
        )
        .map(|e| e.apply("say hello now\n"));
        assert_eq!(spaced.as_deref(), Some("say *hello* now\n"));
        let link = format(
            &Doc::parse("go here\n"),
            spot,
            3..7,
            WrapKind::Link,
            "http://x",
        )
        .map(|e| e.apply("go here\n"));
        assert_eq!(link.as_deref(), Some("go [here](http://x)\n"));
    }

    #[test]
    fn slash_menu_makes_blocks() {
        let src = "A\n\n/to\n";
        let doc = Doc::parse(src);
        let ix = 1;
        let edit = make_block(&doc, ix, 3..6, NewBlock::Todo, None);
        assert_eq!(
            edit.as_ref().map(|e| e.apply(src)).as_deref(),
            Some("A\n\n- [ ] \n")
        );
        assert_eq!(edit.map(|e| e.caret), Some(9));
        let src = "Text /h1\n";
        let doc = Doc::parse(src);
        let edit = make_block(&doc, 0, 5..8, NewBlock::Heading(1), None);
        assert_eq!(
            edit.as_ref().map(|e| e.apply(src)).as_deref(),
            Some("Text \n\n# \n")
        );
    }

    #[test]
    fn blocks_move_with_their_lines() {
        let src = "A\n\nB\n\nC\n";
        let doc = Doc::parse(src);
        let edit = move_block(&doc, 2, 0).map(|e| e.apply(src));
        assert_eq!(edit.as_deref(), Some("C\n\nA\n\nB\n"));
        let src = "- a\n- b\n- c\n";
        let doc = Doc::parse(src);
        let edit = move_block(&doc, 0, 3).map(|e| e.apply(src));
        assert_eq!(edit.as_deref(), Some("- b\n- c\n- a\n"));
    }

    #[test]
    fn deleting_a_selection_keeps_formatting_signs() {
        let src = "**bold** text\n";
        let doc = Doc::parse(src);
        let spot = Spot { block: 0, field: 0 };
        // "ld te": the end of the bold run and the start of the plain text.
        let sel = 4..11;
        assert_eq!(&src[sel.clone()], "ld** te");
        let edit = match backspace(&doc, Caret { spot, at: 2 }, sel) {
            Action::Edit(e) => e.apply(src),
            other => format!("{other:?}"),
        };
        assert_eq!(edit, "**bo**xt\n");
        // The whole bold run goes with its signs.
        let edit = insert(&doc, spot, 0..9, "A ").apply(src);
        assert_eq!(edit, "A text\n");
    }

    #[test]
    fn a_new_paragraph_after_a_block_with_no_blank_line() {
        let src = "# H\ntext\n";
        let doc = Doc::parse(src);
        let edit = empty_after(&doc, 0);
        let out = edit.apply(src);
        assert_eq!(out, "# H\n\n\ntext\n");
        let doc = Doc::parse(&out);
        let spot = doc.spot_for(edit.caret, None);
        assert_eq!(
            spot.map(|s| doc.blocks[s.block].kind.clone()),
            Some(Kind::Empty)
        );
    }

    #[test]
    fn backspace_in_a_quoted_heading_keeps_the_quote() {
        assert_eq!(
            run("> # |Title\n", |d, c| backspace(d, c, 0..0)),
            "> |Title\n"
        );
    }

    #[test]
    fn untouched_bytes_stay() {
        // A file with `*` bullets and `__bold__`: editing one paragraph changes only it.
        let src = "* one\n* two\n\nSome __bold__ text.\n\nOther para.\n";
        let doc = Doc::parse(src);
        let ix = doc
            .blocks
            .iter()
            .position(|b| b.fields.first().is_some_and(|f| f.text == "Other para."))
            .unwrap_or(0);
        let f = &doc.blocks[ix].fields[0];
        let at = f.to_source(5);
        let edit = insert(
            &doc,
            Spot {
                block: ix,
                field: 0,
            },
            at..at,
            "X",
        );
        assert_eq!(
            edit.apply(src),
            "* one\n* two\n\nSome __bold__ text.\n\nOtherX para.\n"
        );
    }
}
