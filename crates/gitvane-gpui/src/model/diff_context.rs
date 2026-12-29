use shared_errors::{Error, Result};
use shared_types::{DiffContext, DiffContextRequest, DiffFile, DiffLine, DiffLineOrigin};

use crate::copy;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextIntent {
    Expand(ContextDirection),
    Less,
    Fold,
    FoldAll,
    WholeLine { old: bool },
    ShowTable(bool),
    TableRows,
}

#[derive(Debug, Clone)]
pub struct ContextGap {
    pub old_start: u32,
    pub new_start: u32,
    pub count: u32,
    pub head: Vec<DiffLine>,
    pub tail: Vec<DiffLine>,
    pub loading: Option<u64>,
    pub allow_up: bool,
    pub allow_down: bool,
}

pub(super) fn refusal() -> Error {
    Error::Validation { reason: copy::DIFF_CONTEXT_REFUSED.to_owned() }
}

fn invalid() -> Error {
    Error::Validation { reason: copy::DIFF_CONTEXT_INVALID.to_owned() }
}

impl ContextGap {
    pub fn expanded(&self) -> bool {
        !self.head.is_empty() || !self.tail.is_empty()
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn visible(&self) -> bool {
        self.count > 0 || self.expanded()
    }

    pub fn allows(&self, direction: ContextDirection) -> bool {
        match direction {
            ContextDirection::Up => self.allow_up,
            ContextDirection::Down => self.allow_down,
        }
    }

    pub fn request(
        &self,
        context: &DiffContext,
        direction: ContextDirection,
    ) -> Result<DiffContextRequest> {
        if self.count == 0 || self.is_loading() || !self.allows(direction) {
            return Err(refusal());
        }
        let count = self.count.min(theme::DIFF_CONTEXT_LINES_PER_REQUEST);
        let offset = match direction {
            ContextDirection::Up => self.count - count,
            ContextDirection::Down => 0,
        };
        Ok(DiffContextRequest {
            context: context.clone(),
            old_start: self.old_start.checked_add(offset).ok_or_else(invalid)?,
            new_start: self.new_start.checked_add(offset).ok_or_else(invalid)?,
            count,
        })
    }

    pub fn extend(
        &mut self,
        request: &DiffContextRequest,
        direction: ContextDirection,
        lines: Vec<DiffLine>,
    ) -> Result<()> {
        let matches = u32::try_from(lines.len()).is_ok_and(|len| len == request.count)
            && (0u32..).zip(&lines).all(|(offset, line)| {
                line.origin == DiffLineOrigin::Context
                    && request.old_start.checked_add(offset) == line.old_lineno
                    && request.new_start.checked_add(offset) == line.new_lineno
            });
        if !matches {
            return Err(invalid());
        }
        self.count -= request.count;
        match direction {
            ContextDirection::Up => {
                let mut joined = lines;
                joined.append(&mut self.tail);
                self.tail = joined;
            }
            ContextDirection::Down => {
                self.old_start += request.count;
                self.new_start += request.count;
                self.head.extend(lines);
            }
        }
        Ok(())
    }
}

fn boundary(start: u32, lines: u32) -> Option<u32> {
    if lines > 0 && start == 0 {
        return None;
    }
    start.checked_add(u32::from(lines == 0))
}

pub fn initial_gaps(file: &DiffFile) -> Option<Vec<ContextGap>> {
    let context = file.context.as_ref().filter(|_| !file.binary && !file.hunks.is_empty())?;
    let old_end = context.old_line_count.saturating_add(1);
    let new_end = context.new_line_count.saturating_add(1);
    let mut gaps = Vec::with_capacity(file.hunks.len() + 1);
    let (mut old_start, mut new_start) = (1u32, 1u32);
    for id in 0..=file.hunks.len() {
        let hunk = file.hunks.get(id);
        let (old_boundary, new_boundary) = match hunk {
            Some(hunk) => (
                boundary(hunk.old_start, hunk.old_lines)?,
                boundary(hunk.new_start, hunk.new_lines)?,
            ),
            None => (old_end, new_end),
        };
        let count = old_boundary.checked_sub(old_start)?;
        if count != new_boundary.checked_sub(new_start)?
            || old_boundary > old_end
            || new_boundary > new_end
        {
            return None;
        }
        gaps.push(ContextGap {
            old_start,
            new_start,
            count,
            head: Vec::new(),
            tail: Vec::new(),
            loading: None,
            allow_up: id < file.hunks.len(),
            allow_down: id > 0,
        });
        if let Some(hunk) = hunk {
            old_start = old_boundary.checked_add(hunk.old_lines)?;
            new_start = new_boundary.checked_add(hunk.new_lines)?;
        }
    }
    Some(gaps)
}
