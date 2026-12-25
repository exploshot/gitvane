use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use git_engine::BlobSymbol;

use super::secrets::secret_lines;

const CHUNK_MIN_LINES: usize = 8;
const CHUNK_MAX_LINES: usize = 80;
const TERM_MIN_BYTES: usize = 2;
const TERM_MAX_BYTES: usize = 64;
const SYMBOL_NAME_WEIGHT: u32 = 4;
const WORD_JOINER: char = '_';

pub(super) struct TextChunk {
    pub lines: Range<usize>,
    pub frequencies: BTreeMap<String, u32>,
    pub terms: u32,
}

pub(super) fn chunks(text: &str, symbols: &[BlobSymbol]) -> Vec<TextChunk> {
    let lines: Vec<&str> = text.lines().collect();
    let secret = secret_lines(&lines);
    chunk_ranges(&lines, symbols)
        .into_iter()
        .filter(|range| !secret[range.clone()].contains(&true))
        .map(|range| {
            let mut frequencies = BTreeMap::new();
            let mut terms = 0_u32;
            for term in lines[range.clone()].iter().flat_map(|line| terms_of(line)) {
                *frequencies.entry(term).or_insert(0_u32) += 1;
                terms += 1;
            }
            let named = symbols.iter().filter(|symbol| range.contains(&first_line(symbol)));
            for term in named.flat_map(|symbol| terms_of(&symbol.name)) {
                *frequencies.entry(term).or_insert(0) += SYMBOL_NAME_WEIGHT;
            }
            TextChunk { lines: range, frequencies, terms }
        })
        .filter(|chunk| chunk.terms > 0)
        .collect()
}

fn first_line(symbol: &BlobSymbol) -> usize {
    symbol.lines.start.saturating_sub(1)
}

fn chunk_ranges(lines: &[&str], symbols: &[BlobSymbol]) -> Vec<Range<usize>> {
    let starts: BTreeSet<usize> =
        symbols.iter().map(|symbol| paragraph_start(lines, first_line(symbol))).collect();
    let mut ranges = Vec::new();
    let mut first = 0;
    for line in 1..lines.len() {
        let length = line - first;
        if length >= CHUNK_MAX_LINES || (length >= CHUNK_MIN_LINES && starts.contains(&line)) {
            ranges.push(first..line);
            first = line;
        }
    }
    if first < lines.len() {
        ranges.push(first..lines.len());
    }
    ranges
}

fn paragraph_start(lines: &[&str], line: usize) -> usize {
    let mut start = line;
    while start > 0
        && line - start < CHUNK_MAX_LINES
        && lines.get(start - 1).is_some_and(|previous| !previous.trim().is_empty())
    {
        start -= 1;
    }
    start
}

pub(super) fn terms_of(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for word in text.split(|c: char| !(c.is_alphanumeric() || c == WORD_JOINER)) {
        let word = word.trim_matches(WORD_JOINER);
        let parts = word_parts(word);
        let compound = parts.len() > 1;
        for candidate in std::iter::once(word).chain(parts.into_iter().filter(|_| compound)) {
            let term = candidate.to_lowercase();
            if (TERM_MIN_BYTES..=TERM_MAX_BYTES).contains(&term.len()) {
                terms.push(term);
            }
        }
    }
    terms
}

pub(super) fn word_parts(word: &str) -> Vec<&str> {
    let characters: Vec<(usize, char)> = word.char_indices().collect();
    let mut parts = Vec::new();
    let mut start = 0;
    for window in 1..characters.len() {
        let (_, previous) = characters[window - 1];
        let (offset, current) = characters[window];
        let next_is_lower = characters.get(window + 1).is_some_and(|(_, next)| next.is_lowercase());
        let starts_part = previous == WORD_JOINER
            || (current.is_uppercase() && (!previous.is_uppercase() || next_is_lower));
        if starts_part {
            parts.push(word[start..offset].trim_matches(WORD_JOINER));
            start = offset;
        }
    }
    parts.push(word[start..].trim_matches(WORD_JOINER));
    parts.retain(|part| !part.is_empty());
    parts
}
