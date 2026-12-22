use std::collections::VecDeque;

use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderReviewComment, ProviderThreadSubject};
use shared_types::{DiffLine, DiffLineOrigin, DiffSide};

use crate::copy;
use crate::model::{
    BodySegment, CommentPromptKind, ReviewThread, ReviewThreadComment, ThreadDisplay, diff_text,
};
use crate::theme;

pub const HUNK_LINE_LIMIT: usize = 500;
const HUNK_HEADER_PREFIX: &str = "@@ -";
const HUNK_HEADER_MIDDLE: &str = " +";
const HUNK_HEADER_SUFFIX: &str = " @@";
const HUNK_RANGE_SEPARATOR: char = ',';
const NO_NEWLINE_MARK: char = '\\';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadSlot {
    Line { side: DiffSide, first: u32, line: u32 },
    Outdated,
    File,
}

impl ThreadSlot {
    pub fn spanning(side: DiffSide, from: u32, to: u32) -> Self {
        Self::Line { side, first: from.min(to), line: from.max(to) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadAnchor {
    pub path: String,
    pub slot: ThreadSlot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkLine {
    pub origin: DiffLineOrigin,
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub text: SharedString,
    pub raw: SharedString,
}

fn strip_line_ending(text: &str) -> &str {
    text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).map_or(text, |stripped| stripped)
}

impl HunkLine {
    pub fn to_diff(&self) -> DiffLine {
        DiffLine {
            origin: self.origin,
            old_lineno: self.old_lineno,
            new_lineno: self.new_lineno,
            content: self.text.to_string(),
            raw_content: Vec::new(),
        }
    }

    pub fn from_diff(line: &DiffLine) -> Self {
        let raw = strip_line_ending(&line.content);
        Self {
            origin: line.origin,
            old_lineno: line.old_lineno,
            new_lineno: line.new_lineno,
            text: SharedString::from(diff_text(raw).into_owned()),
            raw: SharedString::from(raw.to_owned()),
        }
    }
}

pub fn place(comment: &ProviderReviewComment, outdated: bool) -> Result<Option<ThreadAnchor>> {
    let Some(path) = comment.path.clone() else {
        return Ok(None);
    };
    let slot = match (&comment.subject, outdated) {
        (Some(ProviderThreadSubject::File), _) => ThreadSlot::File,
        (_, true) => ThreadSlot::Outdated,
        _ => line_slot(comment)?,
    };
    Ok(Some(ThreadAnchor { path, slot }))
}

fn invalid_line() -> Error {
    Error::Validation { reason: copy::REVIEW_THREAD_LINE_INVALID.to_owned() }
}

fn line_number(value: u64) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid_line())
}

fn line_slot(comment: &ProviderReviewComment) -> Result<ThreadSlot> {
    let (Some(side), Some(line)) = (comment.side, comment.line) else {
        return Ok(ThreadSlot::Outdated);
    };
    let line = line_number(line)?;
    let from = match comment.start_line {
        Some(start) => line_number(start)?,
        None => line,
    };
    Ok(ThreadSlot::spanning(side, from, line))
}

pub fn draft_lines(start: i32, end: i32) -> Result<(u32, u32)> {
    let number = |value: i32| {
        u32::try_from(value)
            .map_err(|_| Error::Validation { reason: copy::REVIEW_DRAFT_LINE_INVALID.to_owned() })
    };
    let (from, to) = (number(start)?, number(end)?);
    Ok((from.min(to), from.max(to)))
}

pub fn draft_anchor(path: &str, side: DiffSide, start: i32, end: i32) -> Result<ThreadAnchor> {
    let (first, line) = draft_lines(start, end)?;
    Ok(ThreadAnchor { path: path.to_owned(), slot: ThreadSlot::Line { side, first, line } })
}

fn range_start(range: &str) -> Result<Option<u32>> {
    let Some(start) = range
        .split(HUNK_RANGE_SEPARATOR)
        .next()
        .filter(|start| !start.is_empty() && start.bytes().all(|byte| byte.is_ascii_digit()))
    else {
        return Ok(None);
    };
    start.parse::<u32>().map(Some).map_err(|_| invalid_line())
}

fn header_starts(line: &str) -> Result<Option<(u32, u32)>> {
    let Some(ranges) = line
        .strip_prefix(HUNK_HEADER_PREFIX)
        .and_then(|rest| rest.split_once(HUNK_HEADER_SUFFIX))
        .map(|(ranges, _)| ranges)
    else {
        return Ok(None);
    };
    let Some((old, new)) = ranges.split_once(HUNK_HEADER_MIDDLE) else {
        return Ok(None);
    };
    Ok(range_start(old)?.zip(range_start(new)?))
}

fn split_mark(line: &str) -> Option<(DiffLineOrigin, &str)> {
    if line.is_empty() {
        return Some((DiffLineOrigin::Context, line));
    }
    let mut chars = line.chars();
    let origin = match chars.next()? {
        ' ' => DiffLineOrigin::Context,
        '+' => DiffLineOrigin::Addition,
        '-' => DiffLineOrigin::Deletion,
        _ => return None,
    };
    Some((origin, chars.as_str()))
}

pub fn parse_hunk(hunk: &str) -> Result<Option<Vec<HunkLine>>> {
    let mut lines = hunk.lines();
    let Some(header) = lines.next() else {
        return Ok(None);
    };
    Ok(header_starts(header)?.and_then(|(old, new)| hunk_lines(lines, old, new)))
}

fn hunk_lines<'a>(
    lines: impl Iterator<Item = &'a str>,
    mut old: u32,
    mut new: u32,
) -> Option<Vec<HunkLine>> {
    let mut parsed = VecDeque::new();
    for line in lines.filter(|line| !line.starts_with(NO_NEWLINE_MARK)) {
        if parsed.len() == HUNK_LINE_LIMIT {
            parsed.pop_front();
        }
        let (origin, text) = split_mark(line)?;
        let old_lineno = (origin != DiffLineOrigin::Addition).then_some(old);
        let new_lineno = (origin != DiffLineOrigin::Deletion).then_some(new);
        if old_lineno.is_some() {
            old = old.checked_add(1)?;
        }
        if new_lineno.is_some() {
            new = new.checked_add(1)?;
        }
        parsed.push_back(HunkLine {
            origin,
            old_lineno,
            new_lineno,
            text: SharedString::from(diff_text(text).into_owned()),
            raw: SharedString::from(text.to_owned()),
        });
    }
    (!parsed.is_empty()).then(|| Vec::from(parsed))
}

pub fn anchored_original<'a>(
    anchor: &ThreadAnchor,
    hunk: &'a [HunkLine],
    original_line: Option<u64>,
) -> Result<Option<Vec<&'a HunkLine>>> {
    let (ThreadSlot::Line { side, first, line }, Some(raw)) = (anchor.slot, original_line) else {
        return Ok(None);
    };
    Ok(anchored_lines(side, (first, line), hunk, line_number(raw)?))
}

pub fn anchored_lines(
    side: DiffSide,
    (first, line): (u32, u32),
    hunk: &[HunkLine],
    end: u32,
) -> Option<Vec<&HunkLine>> {
    let count = line.checked_sub(first)?.checked_add(1)?;
    if usize::try_from(count).ok()? > HUNK_LINE_LIMIT {
        return None;
    }
    let begin = end.checked_add(1)?.checked_sub(count)?;
    let numbered = |hunk_line: &HunkLine| match (side, hunk_line.origin) {
        (DiffSide::Old, DiffLineOrigin::Context | DiffLineOrigin::Deletion) => hunk_line.old_lineno,
        (DiffSide::New, DiffLineOrigin::Context | DiffLineOrigin::Addition) => hunk_line.new_lineno,
        _ => None,
    };
    let on_side: Vec<(u32, &HunkLine)> =
        hunk.iter().filter_map(|hunk_line| Some((numbered(hunk_line)?, hunk_line))).collect();
    let tail = on_side.get(on_side.len().checked_sub(usize::try_from(count).ok()?)?..)?;
    let matches = tail.iter().zip(begin..=end).all(|((number, _), expected)| *number == expected);
    matches.then(|| tail.iter().map(|(_, hunk_line)| *hunk_line).collect())
}

pub fn hunk_tail<T>(lines: &[T]) -> &[T] {
    lines.split_at(lines.len().saturating_sub(theme::INLINE_THREAD_HUNK_ROWS)).1
}

fn segment_rows(segment: &BodySegment, wrap_chars: usize) -> usize {
    match segment {
        BodySegment::Markdown(text) => {
            text.lines().map(|line| line.chars().count().div_ceil(wrap_chars).max(1)).sum()
        }
        BodySegment::Suggestion { original, suggested, .. } => {
            theme::INLINE_THREAD_LABEL_ROWS + original.len() + suggested.len().max(1)
        }
        BodySegment::Diagram { source } => {
            theme::INLINE_THREAD_LABEL_ROWS + source.lines().count().max(1)
        }
    }
}

fn comment_rows(
    comment: &ReviewThreadComment,
    wrap_chars: usize,
    display: &ThreadDisplay,
    index: usize,
) -> usize {
    if comment.is_minimized() && !display.expanded.contains(&index) {
        return theme::INLINE_THREAD_COLLAPSED_COMMENT_ROWS;
    }
    let prompt_rows = usize::from(matches!(
        display.prompt_for(index),
        Some(CommentPromptKind::Minimize | CommentPromptKind::React)
    )) * theme::INLINE_THREAD_MINIMIZE_PROMPT_EXTRA_ROWS;
    theme::INLINE_THREAD_COMMENT_CHROME_ROWS
        + prompt_rows
        + comment.control_rows()
        + comment.segments.iter().map(|segment| segment_rows(segment, wrap_chars)).sum::<usize>()
}

pub fn estimated_rows(
    thread: &ReviewThread,
    grouped: bool,
    open: bool,
    wrap_chars: usize,
    display: &ThreadDisplay,
) -> usize {
    if !open {
        return theme::INLINE_THREAD_HEADER_ROWS;
    }
    let hunk = thread.hunk.iter().filter(|_| grouped).flat_map(|lines| hunk_tail(lines)).count();
    let comments: usize = thread
        .comments
        .iter()
        .enumerate()
        .map(|(index, comment)| comment_rows(comment, wrap_chars, display, index))
        .sum();
    theme::INLINE_THREAD_HEADER_ROWS + hunk + comments + thread.control_rows()
}

pub fn block_rows(estimated: usize) -> usize {
    estimated.min(theme::INLINE_THREAD_MAX_ROWS)
}
