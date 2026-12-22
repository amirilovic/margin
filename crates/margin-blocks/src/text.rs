//! Moving through shown text: characters, words.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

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
