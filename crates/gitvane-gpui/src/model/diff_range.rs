use std::borrow::Cow;
use std::cmp::Ordering;

use shared_types::{DiffLine, DiffLineOrigin, DiffSide};

use super::diff::comment_line;
use crate::model::{CommentTarget, LineAnchor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeGesture {
    Begin { anchor: LineAnchor, extend: bool },
    Extend(LineAnchor),
    Activate(LineAnchor),
    Clear,
}

pub trait RangeSource {
    fn range_lines(&self, anchor: LineAnchor) -> Option<(&str, Cow<'_, [DiffLine]>)>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineRange(Option<RangeSelection>);

impl LineRange {
    pub fn apply(
        &mut self,
        source: &impl RangeSource,
        gesture: RangeGesture,
    ) -> Option<CommentTarget> {
        match gesture {
            RangeGesture::Begin { anchor, extend } => {
                self.begin(source, anchor, extend);
                None
            }
            RangeGesture::Extend(anchor) => {
                self.extend(source, anchor);
                None
            }
            RangeGesture::Activate(anchor) => {
                self.begin(source, anchor, false);
                self.finish(source, anchor)
            }
            RangeGesture::Clear => {
                self.clear();
                None
            }
        }
    }

    pub fn held(&self) -> bool {
        self.0.is_some_and(|range| range.held())
    }

    pub fn side(&self) -> Option<DiffSide> {
        self.0.map(|range| range.side())
    }

    fn begin(&mut self, source: &impl RangeSource, anchor: LineAnchor, extend: bool) {
        let side = source
            .range_lines(anchor)
            .and_then(|(_, lines)| comment_line(lines.get(anchor.index as usize)?));
        let Some((side, _)) = side else {
            return;
        };
        match self.0.filter(|_| extend) {
            Some(range) => {
                self.0 = Some(range.hold());
                self.extend(source, anchor);
            }
            None => self.0 = Some(RangeSelection::start(anchor, side)),
        }
    }

    pub fn extend(&mut self, source: &impl RangeSource, requested: LineAnchor) -> bool {
        let Some(range) = self.0.filter(RangeSelection::held) else {
            return false;
        };
        let anchor = range.anchor();
        let head = source
            .range_lines(anchor)
            .and_then(|(_, lines)| clamp_head(&lines, range.side(), anchor, requested));
        let Some(head) = head else {
            return false;
        };
        let moved = range.with_head(head);
        self.0 = Some(moved);
        moved != range
    }

    pub fn finish(&mut self, source: &impl RangeSource, at: LineAnchor) -> Option<CommentTarget> {
        self.0.filter(RangeSelection::held)?;
        self.extend(source, at);
        self.release(source)
    }

    pub fn release(&mut self, source: &impl RangeSource) -> Option<CommentTarget> {
        let range = self.0?.release();
        self.0 = Some(range);
        let anchor = range.anchor();
        let (low, high) = range.bounds();
        let (path, lines) = source.range_lines(anchor)?;
        let first = line_on(lines.get(low as usize)?, range.side())?;
        let line = line_on(lines.get(high as usize)?, range.side())?;
        Some(CommentTarget { path: path.to_owned(), side: range.side(), first, line })
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn abandon(&mut self) {
        self.0 = self.0.filter(|range| !range.held());
    }

    pub fn marks(
        &self,
        at: LineAnchor,
        origin: DiffLineOrigin,
        old: Option<u32>,
        new: Option<u32>,
        cell: Option<DiffSide>,
    ) -> bool {
        self.0.is_some_and(|range| {
            range.contains(at)
                && cell.is_none_or(|cell| cell == range.side())
                && number_on(origin, old, new, range.side()).is_some()
        })
    }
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

fn number_on(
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

fn line_on(line: &DiffLine, side: DiffSide) -> Option<u32> {
    number_on(line.origin, line.old_lineno, line.new_lineno, side)
}

fn clamp_head(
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
