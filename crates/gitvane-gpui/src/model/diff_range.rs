use std::cmp::Ordering;

use shared_types::{DiffLine, DiffLineOrigin, DiffSide};

use crate::model::LineAnchor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSpan {
    pub path: String,
    pub side: DiffSide,
    pub first: u32,
    pub last: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeSelection {
    anchor: LineAnchor,
    head: u32,
    side: DiffSide,
    held: bool,
}

impl RangeSelection {
    pub fn start(anchor: LineAnchor, side: DiffSide) -> Self {
        Self { anchor, head: anchor.index, side, held: true }
    }

    pub fn anchor(&self) -> LineAnchor {
        self.anchor
    }

    pub fn side(&self) -> DiffSide {
        self.side
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn hold(self) -> Self {
        Self { held: true, ..self }
    }

    pub fn release(self) -> Self {
        Self { held: false, ..self }
    }

    pub fn with_head(self, head: u32) -> Self {
        Self { head, ..self }
    }

    pub fn bounds(&self) -> (u32, u32) {
        (self.anchor.index.min(self.head), self.anchor.index.max(self.head))
    }

    pub fn contains(&self, at: LineAnchor) -> bool {
        let (low, high) = self.bounds();
        at.file == self.anchor.file
            && at.hunk == self.anchor.hunk
            && (low..=high).contains(&at.index)
    }
}

pub fn number_on(
    origin: DiffLineOrigin,
    old: Option<u32>,
    new: Option<u32>,
    side: DiffSide,
) -> Option<u32> {
    match (side, origin) {
        (DiffSide::Old, DiffLineOrigin::Addition) | (DiffSide::New, DiffLineOrigin::Deletion) => {
            None
        }
        (DiffSide::Old, _) => old,
        (DiffSide::New, _) => new,
    }
}

pub fn line_on(line: &DiffLine, side: DiffSide) -> Option<u32> {
    number_on(line.origin, line.old_lineno, line.new_lineno, side)
}

pub fn clamp_head(
    lines: &[DiffLine],
    side: DiffSide,
    anchor: LineAnchor,
    requested: LineAnchor,
) -> Option<u32> {
    let last = lines.len().checked_sub(1)?;
    let wanted = match (requested.file, requested.hunk).cmp(&(anchor.file, anchor.hunk)) {
        Ordering::Equal => (requested.index as usize).min(last),
        Ordering::Greater => last,
        Ordering::Less => 0,
    };
    let from = anchor.index as usize;
    let on_side =
        |index: &usize| lines.get(*index).is_some_and(|line| line_on(line, side).is_some());
    let found = if wanted >= from {
        (from..=wanted).rev().find(on_side)
    } else {
        (wanted..=from).find(on_side)
    };
    found.and_then(|index| u32::try_from(index).ok())
}
