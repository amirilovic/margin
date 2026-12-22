//! Table blocks: the cell a field is, and what a cell's menu offers.

use crate::Kind;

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

/// What the context menu offers for a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub insert_above: bool,
    pub delete_row: bool,
    pub delete_column: bool,
}

/// What may be done in row `row` of a table block of kind `kind`.
pub fn offer(kind: &Kind, row: usize) -> Offer {
    let Kind::Table { aligns, rows } = kind else {
        return Offer {
            insert_above: false,
            delete_row: false,
            delete_column: false,
        };
    };
    let body_rows = rows.len().saturating_sub(1);
    let cols = aligns
        .len()
        .max(rows.iter().copied().max().unwrap_or(1))
        .max(1);
    Offer {
        insert_above: row > 0,
        delete_row: row > 0 && body_rows > 1,
        delete_column: cols > 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_and_fields_map_both_ways() {
        let rows = [2, 2, 2];
        assert_eq!(cell_of(&rows, 3), Some((1, 1)));
        assert_eq!(field_of(&rows, 2, 0), Some(4));
        assert_eq!(field_of(&rows, 3, 0), None);
    }

    #[test]
    fn the_header_row_cannot_go_and_the_last_body_row_stays() {
        let kind = Kind::Table {
            aligns: vec![crate::Align::Left; 2],
            rows: vec![2, 2],
        };
        assert!(!offer(&kind, 0).insert_above);
        assert!(!offer(&kind, 1).delete_row);
        assert!(offer(&kind, 1).delete_column);
    }
}
