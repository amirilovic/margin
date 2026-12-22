//! Changing a Markdown table's shape: rows and columns in and out, and column alignment.
//!
//! Every operation reads the table's own source lines and returns byte-range replacements of
//! them, so the person's style stays: outer pipes or none, the separator row's dashes and
//! colons, the padding inside cells and the line end. Rows an edit does not reach keep their
//! bytes, and adding or removing a column changes each row only where the column is.
//!
//! Markdown has no way to write an empty cell at the edge of a row without the outer pipe on
//! that side (`a | b |` ends with a pipe, not an empty cell), so a new empty row is always
//! `|  |  |`, and a new empty column at the edge of a table without outer pipes gets the pipe
//! on that side.

use std::ops::Range;

use super::doc::{Align, Block, Doc, Kind};
use super::edit::{Change, Edit};

/// A change to a table's shape. Rows count from the header, row 0; columns from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableOp {
    /// A new empty row that becomes row `at` (1 for the first body row).
    InsertRow {
        at: usize,
    },
    /// A new empty column that becomes column `at`.
    InsertColumn {
        at: usize,
    },
    DeleteRow {
        row: usize,
    },
    DeleteColumn {
        col: usize,
    },
    Align {
        col: usize,
        align: Align,
    },
}

/// A table edit and the cell the caret goes to after it, as (row, column): for a new row or
/// column, its cell in the column or row the person acted from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableEdit {
    pub edit: Edit,
    pub cell: (usize, usize),
}

/// What the context menu offers for a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub insert_above: bool,
    pub delete_row: bool,
    pub delete_column: bool,
}

/// One table line split into cells, in source offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    /// Where the row starts after quote signs and indentation.
    start: usize,
    /// The end of the line's text, before its line end.
    end: usize,
    lead: Option<usize>,
    trail: Option<usize>,
    /// Each cell's bytes between its pipes, padding included.
    cells: Vec<Range<usize>>,
}

impl Row {
    fn parse(src: &str, line: Range<usize>) -> Self {
        let text = &src[line.clone()];
        let lead_len = text.len() - text.trim_start_matches([' ', '\t', '>']).len();
        let start = line.start + lead_len;
        let pipes = boundaries(src, start..line.end);
        let trimmed_end = line.start + text.trim_end().len();
        let lead = pipes.first().copied().filter(|&p| p == start);
        let trail = pipes
            .last()
            .copied()
            .filter(|&p| p + 1 == trimmed_end && Some(p) != lead);
        let mut cuts: Vec<usize> = Vec::new();
        cuts.push(lead.map_or(start, |p| p + 1));
        for &p in &pipes {
            if Some(p) != lead && Some(p) != trail {
                cuts.push(p);
                cuts.push(p + 1);
            }
        }
        cuts.push(trail.unwrap_or(line.end));
        let cells = cuts.chunks(2).map(|pair| pair[0]..pair[1]).collect();
        Self {
            start,
            end: line.end,
            lead,
            trail,
            cells,
        }
    }

    /// Whether the cells have spaces inside their pipes, as `| a | b |` has and `|a|b|`
    /// does not.
    fn spaced(&self, src: &str) -> bool {
        self.cells.iter().any(|c| {
            let text = &src[c.clone()];
            !text.trim().is_empty()
                && (text.starts_with([' ', '\t']) || text.ends_with([' ', '\t']))
        })
    }
}

/// The pipes in `range` that separate cells: every pipe not escaped with `\\`. As GFM says
/// and pulldown-cmark does, a bare pipe inside a code span separates cells too.
fn boundaries(src: &str, range: Range<usize>) -> Vec<usize> {
    let bytes = src.as_bytes();
    let mut pipes = Vec::new();
    let mut ix = range.start;
    while ix < range.end {
        match bytes[ix] {
            b'\\' => ix += 2,
            b'|' => {
                pipes.push(ix);
                ix += 1;
            }
            _ => ix += 1,
        }
    }
    pipes
}

/// A table block's lines and its parsed shape.
struct Table<'a> {
    doc: &'a Doc,
    /// The header's line; the separator is the next one.
    first: usize,
    rows: &'a [usize],
    cols: usize,
    nl: &'a str,
}

impl<'a> Table<'a> {
    fn new(doc: &'a Doc, block: &'a Block) -> Option<Self> {
        let Kind::Table { rows, aligns } = &block.kind else {
            return None;
        };
        let first = doc.line_of(block.range.start);
        let last = doc.line_of(block.range.end);
        // One line per row, and the separator.
        if last + 1 - first != rows.len() + 1 {
            return None;
        }
        let end = doc.line_end(first);
        let nl = if doc.src[end..].starts_with("\r\n") {
            "\r\n"
        } else if doc.src[end..].starts_with('\n') {
            "\n"
        } else {
            doc.nl
        };
        let cols = aligns.len().max(rows.first().copied().unwrap_or(0)).max(1);
        Some(Self {
            doc,
            first,
            rows,
            cols,
            nl,
        })
    }

    /// The source line of row `row`.
    fn line_of(&self, row: usize) -> usize {
        if row == 0 {
            self.first
        } else {
            self.first + row + 1
        }
    }

    fn last_line(&self) -> usize {
        self.first + self.rows.len()
    }

    fn separator(&self) -> Row {
        self.row_at_line(self.first + 1)
    }

    fn row_at_line(&self, line: usize) -> Row {
        let doc = self.doc;
        Row::parse(&doc.src, doc.line_start(line)..doc.line_end(line))
    }

    /// Every line of the table with whether it is the separator.
    fn lines(&self) -> impl Iterator<Item = (Row, bool)> + '_ {
        (self.first..=self.last_line()).map(|line| (self.row_at_line(line), line == self.first + 1))
    }

    /// Quote signs and indentation a new line in the table starts with.
    fn prefix(&self, line: usize) -> &str {
        let doc = self.doc;
        let start = doc.line_start(line);
        &doc.src[start..self.row_at_line(line).start]
    }
}

/// The (row, column) of field `field` in a table whose rows have `rows` cells.
pub fn cell_of(rows: &[usize], field: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (row, &count) in rows.iter().enumerate() {
        if field < start + count {
            return Some((row, field - start));
        }
        start += count;
    }
    None
}

/// The field index of the cell at (row, column).
pub fn field_of(rows: &[usize], row: usize, col: usize) -> Option<usize> {
    let count = *rows.get(row)?;
    (col < count).then(|| rows[..row].iter().sum::<usize>() + col)
}

/// What may be done at (row, column) of the table in block `ix`.
pub fn offer(doc: &Doc, ix: usize, row: usize) -> Offer {
    let table = doc.blocks.get(ix).and_then(|b| Table::new(doc, b));
    let body_rows = table.as_ref().map_or(0, |t| t.rows.len().saturating_sub(1));
    let cols = table.as_ref().map_or(1, |t| t.cols);
    Offer {
        insert_above: row > 0,
        delete_row: row > 0 && body_rows > 1,
        delete_column: cols > 1,
    }
}

/// The edit for `op` on the table in block `ix`, from cell (row, column) `from`.
pub fn edit(doc: &Doc, ix: usize, op: TableOp, from: (usize, usize)) -> Option<TableEdit> {
    let block = doc.blocks.get(ix)?;
    let table = Table::new(doc, block)?;
    let (changes, cell) = match op {
        TableOp::InsertRow { at } => (insert_row(&table, at)?, (at, from.1.min(table.cols - 1))),
        TableOp::InsertColumn { at } => (insert_column(&table, at)?, (from.0, at)),
        TableOp::DeleteRow { row } => {
            let changes = delete_row(&table, row)?;
            let rows = table.rows.len() - 1;
            (changes, (row.min(rows - 1), from.1))
        }
        TableOp::DeleteColumn { col } => {
            let changes = delete_column(&table, col)?;
            (changes, (from.0, from.1.min(table.cols - 2)))
        }
        TableOp::Align { col, align } => (vec![align_column(&table, col, align)?], from),
    };
    let caret = changes.first().map_or(block.range.start, |c| c.range.start);
    Some(TableEdit {
        edit: Edit {
            changes,
            caret,
            select_back: 0,
        },
        cell,
    })
}

/// A new empty row: `|  |  |`, one cell per column, with the pipes a row of empty cells needs.
fn insert_row(table: &Table, at: usize) -> Option<Vec<Change>> {
    let count = table.rows.len();
    if at == 0 || at > count {
        return None;
    }
    let row = format!("|{}", "  |".repeat(table.cols));
    let nl = table.nl;
    let doc = table.doc;
    let change = if at < count {
        let line = table.line_of(at);
        let start = doc.line_start(line);
        Change {
            range: start..start,
            text: format!("{}{row}{nl}", table.prefix(line)),
        }
    } else {
        let line = table.last_line();
        let end = doc.line_end(line);
        Change {
            range: end..end,
            text: format!("{nl}{}{row}", table.prefix(line)),
        }
    };
    Some(vec![change])
}

fn insert_column(table: &Table, at: usize) -> Option<Vec<Change>> {
    if at > table.cols {
        return None;
    }
    let src = &table.doc.src;
    let spaced = table.separator().spaced(src);
    let changes = table
        .lines()
        .filter_map(|(row, separator)| insert_cell(src, &row, at, separator, spaced))
        .collect::<Vec<_>>();
    (!changes.is_empty()).then_some(changes)
}

/// Inserts a cell at column `at` of `row`: `---` in the separator, empty elsewhere. A row
/// with fewer cells than `at` stays as it is; the missing cells show empty already.
fn insert_cell(src: &str, row: &Row, at: usize, separator: bool, spaced: bool) -> Option<Change> {
    let count = row.cells.len();
    if at > count {
        return None;
    }
    let dashes = if spaced { " --- " } else { "---" };
    let cell = if separator { dashes } else { "  " };
    let insert = |at: usize, text: String| {
        Some(Change {
            range: at..at,
            text,
        })
    };
    if at < count {
        if at == 0 && row.lead.is_none() {
            // Before the first cell of a row without a leading pipe.
            let gap = if spaced { " " } else { "" };
            return if separator {
                insert(row.start, format!("{}{gap}|{gap}", dashes.trim()))
            } else {
                insert(row.start, format!("|{cell}|{gap}"))
            };
        }
        // Right after the pipe before cell `at`.
        return insert(row.cells[at].start, format!("{cell}|"));
    }
    if let Some(trail) = row.trail {
        return insert(trail + 1, format!("{cell}|"));
    }
    // After the last cell of a row without a trailing pipe.
    let before = src[..row.end].chars().next_back();
    let gap = if spaced && before.is_some_and(|c| !c.is_whitespace()) {
        " "
    } else {
        ""
    };
    if separator {
        let pad = if spaced { " " } else { "" };
        insert(row.end, format!("{gap}|{pad}{}", dashes.trim()))
    } else {
        insert(row.end, format!("{gap}|{cell}|"))
    }
}

fn delete_row(table: &Table, row: usize) -> Option<Vec<Change>> {
    // The header stays, and so does the last body row.
    if row == 0 || row >= table.rows.len() || table.rows.len() <= 2 {
        return None;
    }
    let doc = table.doc;
    let line = table.line_of(row);
    let range = if line + 1 < doc.line_count() {
        doc.line_start(line)..doc.line_start(line + 1)
    } else {
        doc.line_end(line - 1)..doc.line_end(line)
    };
    Some(vec![Change {
        range,
        text: String::new(),
    }])
}

fn delete_column(table: &Table, col: usize) -> Option<Vec<Change>> {
    if table.cols <= 1 || col >= table.cols {
        return None;
    }
    let changes = table
        .lines()
        .filter_map(|(row, _)| delete_cell(&row, col))
        .collect::<Vec<_>>();
    (!changes.is_empty()).then_some(changes)
}

/// Removes cell `col` of `row` with one of the pipes beside it.
fn delete_cell(row: &Row, col: usize) -> Option<Change> {
    let count = row.cells.len();
    let cell = row.cells.get(col)?.clone();
    let remove = |range: Range<usize>, text: &str| {
        Some(Change {
            range,
            text: text.to_string(),
        })
    };
    if count == 1 {
        // A short row's only cell: the row keeps one empty cell, which shows the next
        // column's missing cell.
        return if row.lead.is_some() || row.trail.is_some() {
            remove(cell, "  ")
        } else {
            remove(cell, "|  |")
        };
    }
    let outer = row.lead.is_some() || row.trail.is_some();
    if count == 2 && !outer {
        // One cell will be left: it keeps the pipe beside it, or the line stops being a row.
        return remove(cell, "");
    }
    let last = col + 1 == count;
    if last && row.trail.is_none() {
        remove(cell.start - 1..cell.end, "")
    } else {
        remove(cell.start..cell.end + 1, "")
    }
}

/// Sets column `col`'s alignment in the separator: `:--`, `:-:` or `--:` style, the cell
/// keeping its width where it can.
fn align_column(table: &Table, col: usize, align: Align) -> Option<Change> {
    let separator = table.separator();
    let cell = separator.cells.get(col)?.clone();
    let src = &table.doc.src;
    let text = &src[cell.clone()];
    let inner = text.trim();
    let lead = text.len() - text.trim_start().len();
    let width = inner.len().max(3);
    let new = match align {
        Align::Left => format!(":{}", "-".repeat(width.saturating_sub(1).max(1))),
        Align::Center => format!(":{}:", "-".repeat(width.saturating_sub(2).max(1))),
        Align::Right => format!("{}:", "-".repeat(width.saturating_sub(1).max(1))),
    };
    if new == inner {
        return None;
    }
    let start = cell.start + lead;
    Some(Change {
        range: start..start + inner.len(),
        text: new,
    })
}

/// The alignment column `col` has in the source: `None` when its separator has no colon.
pub fn column_align(doc: &Doc, ix: usize, col: usize) -> Option<Align> {
    let block = doc.blocks.get(ix)?;
    let table = Table::new(doc, block)?;
    let separator = table.separator();
    let inner = doc.src[separator.cells.get(col)?.clone()].trim();
    match (
        inner.starts_with(':'),
        inner.ends_with(':') && inner.len() > 1,
    ) {
        (true, true) => Some(Align::Center),
        (true, false) => Some(Align::Left),
        (false, true) => Some(Align::Right),
        (false, false) => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// Runs `op` on the first table in `src`, from cell (0, 0), and returns the new source.
    fn run(src: &str, op: TableOp) -> Option<String> {
        run_from(src, op, (0, 0)).map(|(out, _)| out)
    }

    fn run_from(src: &str, op: TableOp, from: (usize, usize)) -> Option<(String, TableEdit)> {
        let doc = Doc::parse(src);
        let ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, Kind::Table { .. }))?;
        let edit = edit(&doc, ix, op, from)?;
        Some((edit.edit.apply(src), edit))
    }

    /// The table's cells after parsing, row by row.
    fn cells(src: &str) -> Vec<Vec<String>> {
        let doc = Doc::parse(src);
        let Some(block) = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, Kind::Table { .. }))
        else {
            return Vec::new();
        };
        let Kind::Table { rows, .. } = &block.kind else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut at = 0;
        for &count in rows {
            out.push(
                block.fields[at..at + count]
                    .iter()
                    .map(|f| f.text.clone())
                    .collect(),
            );
            at += count;
        }
        out
    }

    /// The lines of `after` that are not in `before`, and the other way round.
    fn diff(before: &str, after: &str) -> (Vec<String>, Vec<String>) {
        let a: Vec<&str> = before.split_inclusive('\n').collect();
        let b: Vec<&str> = after.split_inclusive('\n').collect();
        let added = b
            .iter()
            .filter(|l| !a.contains(l))
            .map(|l| l.to_string())
            .collect();
        let removed = a
            .iter()
            .filter(|l| !b.contains(l))
            .map(|l| l.to_string())
            .collect();
        (added, removed)
    }

    const PIPED: &str =
        "Intro\n\n| Name | Qty |\n| ---- | --: |\n| Pens | 4 |\n| Ink | 12 |\n\nAfter\n";
    const BARE: &str = "Name | Qty\n--- | ---\nPens | 4\nInk | 12\n";

    #[test]
    fn splits_rows_at_real_pipes_only() {
        let src = "| `x\\|y` | a \\| b | c |";
        let row = Row::parse(src, 0..src.len());
        let cells: Vec<&str> = row.cells.iter().map(|c| &src[c.clone()]).collect();
        assert_eq!(cells, [" `x\\|y` ", " a \\| b ", " c "]);
        assert_eq!(row.lead, Some(0));
        assert_eq!(row.trail, Some(src.len() - 1));
        // A bare pipe in a code span separates cells, as the parser reads it.
        let src = "| `x|y` | c |";
        assert_eq!(Row::parse(src, 0..src.len()).cells.len(), 3);
        let src = "a | b";
        let row = Row::parse(src, 0..src.len());
        let cells: Vec<&str> = row.cells.iter().map(|c| &src[c.clone()]).collect();
        assert_eq!(cells, ["a ", " b"]);
        assert_eq!((row.lead, row.trail), (None, None));
        let src = "> | a | b |";
        let row = Row::parse(src, 0..src.len());
        assert_eq!(row.start, 2);
        assert_eq!(row.cells.len(), 2);
    }

    #[test]
    fn a_row_at_the_end_with_outer_pipes() {
        let out = run(PIPED, TableOp::InsertRow { at: 3 }).unwrap_or_default();
        assert_eq!(
            out,
            "Intro\n\n| Name | Qty |\n| ---- | --: |\n| Pens | 4 |\n| Ink | 12 |\n|  |  |\n\nAfter\n"
        );
        let (added, removed) = diff(PIPED, &out);
        assert_eq!(added, ["|  |  |\n"]);
        assert!(removed.is_empty());
        assert_eq!(cells(&out)[3], ["", ""]);
    }

    #[test]
    fn rows_go_in_above_and_below() {
        let out = run(PIPED, TableOp::InsertRow { at: 1 }).unwrap_or_default();
        assert_eq!(
            out,
            "Intro\n\n| Name | Qty |\n| ---- | --: |\n|  |  |\n| Pens | 4 |\n| Ink | 12 |\n\nAfter\n"
        );
        let out = run(PIPED, TableOp::InsertRow { at: 2 }).unwrap_or_default();
        assert_eq!(cells(&out)[2], ["", ""]);
        assert_eq!(cells(&out)[3], ["Ink", "12"]);
        // Not above the header.
        assert_eq!(run(PIPED, TableOp::InsertRow { at: 0 }), None);
    }

    #[test]
    fn a_row_in_a_table_without_outer_pipes() {
        let out = run(BARE, TableOp::InsertRow { at: 3 }).unwrap_or_default();
        assert_eq!(out, "Name | Qty\n--- | ---\nPens | 4\nInk | 12\n|  |  |\n");
        assert_eq!(cells(&out)[3], ["", ""]);
    }

    #[test]
    fn a_row_at_the_end_of_the_file_without_a_line_end() {
        let src = "| a |\n|---|\n| 1 |";
        let out = run(src, TableOp::InsertRow { at: 2 }).unwrap_or_default();
        assert_eq!(out, "| a |\n|---|\n| 1 |\n|  |");
    }

    #[test]
    fn a_column_right_of_the_second() {
        let out = run(PIPED, TableOp::InsertColumn { at: 2 }).unwrap_or_default();
        assert_eq!(
            out,
            "Intro\n\n| Name | Qty |  |\n| ---- | --: | --- |\n| Pens | 4 |  |\n| Ink | 12 |  |\n\nAfter\n"
        );
        assert_eq!(cells(&out)[0], ["Name", "Qty", ""]);
        assert_eq!(cells(&out)[2], ["Ink", "12", ""]);
        // A column in the middle: each line gains one cell there, the rest keeps its bytes.
        let out = run(PIPED, TableOp::InsertColumn { at: 1 }).unwrap_or_default();
        assert_eq!(
            out,
            "Intro\n\n| Name |  | Qty |\n| ---- | --- | --: |\n| Pens |  | 4 |\n| Ink |  | 12 |\n\nAfter\n"
        );
        let out = run(PIPED, TableOp::InsertColumn { at: 0 }).unwrap_or_default();
        assert_eq!(cells(&out)[1], ["", "Pens", "4"]);
    }

    #[test]
    fn columns_in_a_compact_table() {
        let src = "|a|b|\n|-|:-:|\n|1|2|\n";
        let out = run(src, TableOp::InsertColumn { at: 1 }).unwrap_or_default();
        assert_eq!(out, "|a|  |b|\n|-|---|:-:|\n|1|  |2|\n");
        let doc = Doc::parse(&out);
        assert!(matches!(
            &doc.blocks[0].kind,
            Kind::Table { aligns, .. } if aligns == &[Align::Left, Align::Left, Align::Center]
        ));
    }

    #[test]
    fn columns_without_outer_pipes() {
        // In the middle: no outer pipes appear.
        let out = run(BARE, TableOp::InsertColumn { at: 1 }).unwrap_or_default();
        assert_eq!(
            out,
            "Name |  | Qty\n--- | --- | ---\nPens |  | 4\nInk |  | 12\n"
        );
        assert!(
            out.lines()
                .all(|l| !l.starts_with('|') && !l.ends_with('|'))
        );
        assert_eq!(cells(&out)[1], ["Pens", "", "4"]);
        // At the edges an empty cell needs the pipe on its side; the separator does not.
        let out = run(BARE, TableOp::InsertColumn { at: 2 }).unwrap_or_default();
        assert_eq!(
            out,
            "Name | Qty |  |\n--- | --- | ---\nPens | 4 |  |\nInk | 12 |  |\n"
        );
        assert_eq!(cells(&out)[2], ["Ink", "12", ""]);
        let out = run(BARE, TableOp::InsertColumn { at: 0 }).unwrap_or_default();
        assert_eq!(
            out,
            "|  | Name | Qty\n--- | --- | ---\n|  | Pens | 4\n|  | Ink | 12\n"
        );
        assert_eq!(cells(&out)[0], ["", "Name", "Qty"]);
        assert_eq!(cells(&out)[2], ["", "Ink", "12"]);
    }

    #[test]
    fn deleting_a_row_removes_only_its_line() {
        let out = run(PIPED, TableOp::DeleteRow { row: 1 }).unwrap_or_default();
        assert_eq!(
            out,
            "Intro\n\n| Name | Qty |\n| ---- | --: |\n| Ink | 12 |\n\nAfter\n"
        );
        let (added, removed) = diff(PIPED, &out);
        assert!(added.is_empty());
        assert_eq!(removed, ["| Pens | 4 |\n"]);
        // The last line of a file with no line end after it.
        let src = "| a |\n|---|\n| 1 |\n| 2 |";
        let out = run(src, TableOp::DeleteRow { row: 2 }).unwrap_or_default();
        assert_eq!(out, "| a |\n|---|\n| 1 |");
        // The header and the last body row stay.
        assert_eq!(run(PIPED, TableOp::DeleteRow { row: 0 }), None);
        assert_eq!(
            run("| a |\n|---|\n| 1 |\n", TableOp::DeleteRow { row: 1 }),
            None
        );
    }

    #[test]
    fn deleting_a_column() {
        let out = run(PIPED, TableOp::DeleteColumn { col: 1 }).unwrap_or_default();
        assert_eq!(
            out,
            "Intro\n\n| Name |\n| ---- |\n| Pens |\n| Ink |\n\nAfter\n"
        );
        let out = run(PIPED, TableOp::DeleteColumn { col: 0 }).unwrap_or_default();
        assert_eq!(out, "Intro\n\n| Qty |\n| --: |\n| 4 |\n| 12 |\n\nAfter\n");
        assert_eq!(cells(&out)[1], ["4"]);
        let src = "a | b | c\n--- | --- | ---\n1 | 2 | 3\n";
        let out = run(src, TableOp::DeleteColumn { col: 2 }).unwrap_or_default();
        assert_eq!(out, "a | b \n--- | --- \n1 | 2 \n");
        assert_eq!(cells(&out)[1], ["1", "2"]);
        let out = run(src, TableOp::DeleteColumn { col: 1 }).unwrap_or_default();
        assert_eq!(out, "a | c\n--- | ---\n1 | 3\n");
        // Down to one column without outer pipes: a pipe stays so it is still a table.
        let out = run(BARE, TableOp::DeleteColumn { col: 1 }).unwrap_or_default();
        assert_eq!(out, "Name |\n--- |\nPens |\nInk |\n");
        assert_eq!(cells(&out), [["Name"], ["Pens"], ["Ink"]]);
        let out = run(BARE, TableOp::DeleteColumn { col: 0 }).unwrap_or_default();
        assert_eq!(out, "| Qty\n| ---\n| 4\n| 12\n");
        assert_eq!(cells(&out), [["Qty"], ["4"], ["12"]]);
        // Not the only column.
        assert_eq!(
            run("| a |\n|---|\n| 1 |\n", TableOp::DeleteColumn { col: 0 }),
            None
        );
    }

    #[test]
    fn short_rows_change_only_where_they_have_the_column() {
        let src = "| a | b | c |\n|---|---|---|\n| 1 |\n";
        let out = run(src, TableOp::InsertColumn { at: 3 }).unwrap_or_default();
        assert_eq!(out, "| a | b | c |  |\n|---|---|---|---|\n| 1 |\n");
        let out = run(src, TableOp::DeleteColumn { col: 2 }).unwrap_or_default();
        assert_eq!(out, "| a | b |\n|---|---|\n| 1 |\n");
        let out = run(src, TableOp::DeleteColumn { col: 0 }).unwrap_or_default();
        assert_eq!(out, "| b | c |\n|---|---|\n|  |\n");
    }

    #[test]
    fn alignment_writes_colons() {
        let out = run(
            PIPED,
            TableOp::Align {
                col: 0,
                align: Align::Center,
            },
        )
        .unwrap_or_default();
        assert_eq!(
            out,
            "Intro\n\n| Name | Qty |\n| :--: | --: |\n| Pens | 4 |\n| Ink | 12 |\n\nAfter\n"
        );
        let doc = Doc::parse(&out);
        assert!(doc.blocks.iter().any(|b| matches!(
            &b.kind,
            Kind::Table { aligns, .. } if aligns == &[Align::Center, Align::Right]
        )));
        let src = "|a|b|\n|---|---|\n|1|2|\n";
        let aligned = |align| run(src, TableOp::Align { col: 1, align }).unwrap_or_default();
        assert_eq!(aligned(Align::Center), "|a|b|\n|---|:-:|\n|1|2|\n");
        assert_eq!(aligned(Align::Left), "|a|b|\n|---|:--|\n|1|2|\n");
        assert_eq!(aligned(Align::Right), "|a|b|\n|---|--:|\n|1|2|\n");
        // Already right: nothing to do.
        assert_eq!(
            run(
                PIPED,
                TableOp::Align {
                    col: 1,
                    align: Align::Right
                }
            ),
            None
        );
        let doc = Doc::parse(PIPED);
        let ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, Kind::Table { .. }))
            .unwrap_or(0);
        assert_eq!(column_align(&doc, ix, 0), None);
        assert_eq!(column_align(&doc, ix, 1), Some(Align::Right));
    }

    #[test]
    fn crlf_tables_keep_their_line_end() {
        let src = "| a | b |\r\n|---|---|\r\n| 1 | 2 |\r\n";
        let out = run(src, TableOp::InsertRow { at: 2 }).unwrap_or_default();
        assert_eq!(out, "| a | b |\r\n|---|---|\r\n| 1 | 2 |\r\n|  |  |\r\n");
        let out = run(src, TableOp::InsertRow { at: 1 }).unwrap_or_default();
        assert_eq!(out, "| a | b |\r\n|---|---|\r\n|  |  |\r\n| 1 | 2 |\r\n");
        let out = run(src, TableOp::InsertColumn { at: 1 }).unwrap_or_default();
        assert_eq!(out, "| a |  | b |\r\n|---|---|---|\r\n| 1 |  | 2 |\r\n");
        let out = run(
            &format!("{src}| 3 | 4 |\r\n"),
            TableOp::DeleteRow { row: 1 },
        )
        .unwrap_or_default();
        assert_eq!(out, "| a | b |\r\n|---|---|\r\n| 3 | 4 |\r\n");
        let out = run(src, TableOp::DeleteColumn { col: 0 }).unwrap_or_default();
        assert_eq!(out, "| b |\r\n|---|\r\n| 2 |\r\n");
        let out = run(
            src,
            TableOp::Align {
                col: 0,
                align: Align::Center,
            },
        )
        .unwrap_or_default();
        assert_eq!(out, "| a | b |\r\n|:-:|---|\r\n| 1 | 2 |\r\n");
    }

    #[test]
    fn escaped_pipes_stay_inside_their_cell() {
        let src = "| a | b | c |\n|---|---|---|\n| a \\| b | `x\\|y` | z |\n";
        let out = run(src, TableOp::InsertColumn { at: 3 }).unwrap_or_default();
        assert_eq!(
            out,
            "| a | b | c |  |\n|---|---|---|---|\n| a \\| b | `x\\|y` | z |  |\n"
        );
        let out = run(src, TableOp::InsertColumn { at: 0 }).unwrap_or_default();
        assert_eq!(
            out,
            "|  | a | b | c |\n|---|---|---|---|\n|  | a \\| b | `x\\|y` | z |\n"
        );
        let out = run(src, TableOp::DeleteColumn { col: 2 }).unwrap_or_default();
        assert_eq!(out, "| a | b |\n|---|---|\n| a \\| b | `x\\|y` |\n");
    }

    #[test]
    fn tables_in_quotes_and_lists_keep_their_prefix() {
        let src = "> | a | b |\n> |---|---|\n> | 1 | 2 |\n";
        let out = run(src, TableOp::InsertRow { at: 2 }).unwrap_or_default();
        assert_eq!(out, "> | a | b |\n> |---|---|\n> | 1 | 2 |\n> |  |  |\n");
        let out = run(src, TableOp::InsertColumn { at: 0 }).unwrap_or_default();
        assert_eq!(out, "> |  | a | b |\n> |---|---|---|\n> |  | 1 | 2 |\n");
        let src = "- item\n\n  | a |\n  |---|\n  | 1 |\n";
        let out = run(src, TableOp::InsertRow { at: 2 }).unwrap_or_default();
        assert_eq!(out, "- item\n\n  | a |\n  |---|\n  | 1 |\n  |  |\n");
    }

    #[test]
    fn the_caret_goes_to_the_first_new_cell() {
        let (out, edit) = run_from(PIPED, TableOp::InsertRow { at: 3 }, (2, 1)).unwrap();
        assert_eq!(edit.cell, (3, 1));
        let doc = Doc::parse(&out);
        let ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, Kind::Table { .. }))
            .unwrap_or(0);
        let Kind::Table { rows, .. } = &doc.blocks[ix].kind else {
            panic!("not a table");
        };
        let field = field_of(rows, 3, 0).unwrap_or(0);
        assert_eq!(cell_of(rows, field), Some((3, 0)));
        // An empty cell has a place for the caret inside its row's line.
        let f = &doc.blocks[ix].fields[field];
        let line = doc.line_of(f.start());
        assert_eq!(doc.line_text(line), "|  |  |");
        let (_, edit) = run_from(PIPED, TableOp::InsertColumn { at: 1 }, (2, 0)).unwrap();
        assert_eq!(edit.cell, (2, 1));
        let (_, edit) = run_from(PIPED, TableOp::DeleteRow { row: 2 }, (2, 1)).unwrap();
        assert_eq!(edit.cell, (1, 1));
        let (_, edit) = run_from(PIPED, TableOp::DeleteColumn { col: 1 }, (1, 1)).unwrap();
        assert_eq!(edit.cell, (1, 0));
    }

    #[test]
    fn what_the_menu_offers() {
        let doc = Doc::parse(PIPED);
        let ix = doc
            .blocks
            .iter()
            .position(|b| matches!(b.kind, Kind::Table { .. }))
            .unwrap_or(0);
        let header = offer(&doc, ix, 0);
        assert!(!header.insert_above && !header.delete_row && header.delete_column);
        assert!(offer(&doc, ix, 1).delete_row);
        let doc = Doc::parse("| a |\n|---|\n| 1 |\n");
        let only = offer(&doc, 0, 1);
        assert!(only.insert_above && !only.delete_row && !only.delete_column);
    }
}
