use std::ops::Range;

use crate::theme;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaletteMatch {
    pub errors: usize,
    pub ranges: Vec<Range<usize>>,
}

#[derive(Debug, Clone)]
pub struct Needle {
    chars: Vec<char>,
    max_errors: usize,
}

struct Folded {
    chars: Vec<char>,
    spans: Vec<Range<usize>>,
}

impl Folded {
    fn new(value: &str) -> Self {
        let (chars, spans): (Vec<char>, Vec<Range<usize>>) = value
            .char_indices()
            .flat_map(|(at, original)| {
                let span = at..at + original.len_utf8();
                original.to_lowercase().map(move |folded| (folded, span.clone()))
            })
            .unzip();
        Self { chars, spans }
    }

    fn ranges(&self, mut positions: Vec<usize>) -> Vec<Range<usize>> {
        positions.sort_unstable();
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for span in positions.into_iter().filter_map(|position| self.spans.get(position)) {
            match ranges.last_mut() {
                Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
                _ => ranges.push(span.clone()),
            }
        }
        ranges
    }
}

impl Needle {
    pub fn new(term: &str) -> Self {
        let chars: Vec<char> = term.trim().chars().flat_map(char::to_lowercase).collect();
        let max_errors = match chars.len() {
            length if length >= theme::PALETTE_TWO_TYPOS_MIN_CHARS => 2,
            length if length >= theme::PALETTE_TYPO_MIN_CHARS => 1,
            _ => 0,
        };
        Self { chars, max_errors }
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn search(&self, value: &str, misspellings: bool) -> Option<PaletteMatch> {
        if misspellings { self.find(value) } else { self.exact(value) }
    }

    pub fn exact(&self, value: &str) -> Option<PaletteMatch> {
        if self.is_empty() {
            return Some(PaletteMatch::default());
        }
        self.contained(&Folded::new(value))
    }

    pub fn find(&self, value: &str) -> Option<PaletteMatch> {
        if self.is_empty() {
            return Some(PaletteMatch::default());
        }
        let folded = Folded::new(value);
        self.contained(&folded).or_else(|| self.misspelled(&folded))
    }

    fn contained(&self, folded: &Folded) -> Option<PaletteMatch> {
        let start =
            folded.chars.windows(self.chars.len()).position(|window| window == self.chars)?;
        let positions = (start..start + self.chars.len()).collect();
        Some(PaletteMatch { errors: 0, ranges: folded.ranges(positions) })
    }

    fn misspelled(&self, folded: &Folded) -> Option<PaletteMatch> {
        if self.max_errors == 0 {
            return None;
        }
        let (needle, hay) = (&self.chars, &folded.chars);
        let width = hay.len() + 1;
        let mut costs = vec![0_usize; (needle.len() + 1) * width];
        let swapped = |row: usize, column: usize| {
            row > 1
                && column > 1
                && needle[row - 1] == hay[column - 2]
                && needle[row - 2] == hay[column - 1]
        };
        for row in 1..=needle.len() {
            costs[row * width] = row;
            for column in 1..width {
                let replaced = usize::from(needle[row - 1] != hay[column - 1]);
                let mut best = (costs[(row - 1) * width + column - 1] + replaced)
                    .min(costs[(row - 1) * width + column] + 1)
                    .min(costs[row * width + column - 1] + 1);
                if swapped(row, column) {
                    best = best.min(costs[(row - 2) * width + column - 2] + 1);
                }
                costs[row * width + column] = best;
            }
        }
        let last = needle.len() * width;
        let (mut column, errors) = (0..width)
            .map(|column| (column, costs[last + column]))
            .min_by_key(|(_, cost)| *cost)?;
        if errors > self.max_errors {
            return None;
        }
        let mut row = needle.len();
        let mut positions = Vec::new();
        while row > 0 && column > 0 {
            let cost = costs[row * width + column];
            let same = needle[row - 1] == hay[column - 1];
            if cost == costs[(row - 1) * width + column - 1] + usize::from(!same) {
                if same {
                    positions.push(column - 1);
                }
                row -= 1;
                column -= 1;
            } else if swapped(row, column) && cost == costs[(row - 2) * width + column - 2] + 1 {
                positions.extend([column - 1, column - 2]);
                row -= 2;
                column -= 2;
            } else if cost == costs[(row - 1) * width + column] + 1 {
                row -= 1;
            } else {
                column -= 1;
            }
        }
        Some(PaletteMatch { errors, ranges: folded.ranges(positions) })
    }
}
