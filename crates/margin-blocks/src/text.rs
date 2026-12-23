//! Moving through shown text: characters, words.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// `at` as a byte offset inside `text`, on a character boundary. A caret that a late change
/// left past the end or inside a character lands on the nearest one before it.
fn inside(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

pub fn previous_boundary(text: &str, at: usize) -> usize {
    text[..inside(text, at)]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(ix, _)| ix)
}

pub fn next_boundary(text: &str, at: usize) -> usize {
    let at = inside(text, at);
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

    #[test]
    fn a_caret_past_the_text_or_inside_a_character_does_not_panic() {
        assert_eq!(previous_boundary("ab", 3), 1);
        assert_eq!(next_boundary("ab", 3), 2);
        assert_eq!(previous_boundary("\u{e9}", 1), 0);
        assert_eq!(next_boundary("a\u{e9}", 2), 3);
    }
}
