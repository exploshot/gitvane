use shared_errors::{Error, SuggestionApplyRejection};
use shared_types::{
    SuggestionApplyRequest, WorkingFileRead, WorkingFileSave, WorkingFileSaveRequest,
};

use crate::review_anchor::MAX_ANCHOR_SPAN_LINES;
use crate::revision::resolve_revision;
use crate::working_file::{read_working_file, save_working_file};

const HEAD_REVISION: &str = "HEAD";
const CRLF: &str = "\r\n";
const LF: &str = "\n";
const NO_TERMINATOR: &str = "";

fn rejected(reason: SuggestionApplyRejection) -> Error {
    Error::SuggestionApply { reason }
}

fn terminator(segment: &str) -> &'static str {
    if segment.ends_with(CRLF) {
        CRLF
    } else if segment.ends_with(LF) {
        LF
    } else {
        NO_TERMINATOR
    }
}

fn line_text(segment: &str) -> &str {
    segment.split_at(segment.len() - terminator(segment).len()).0
}

fn zero_based_range(request: &SuggestionApplyRequest) -> Result<(usize, usize), Error> {
    let invalid = || rejected(SuggestionApplyRejection::LineRangeInvalid);
    let first = request.line_start.checked_sub(1).ok_or_else(invalid)?;
    let last = request.line_end.checked_sub(1).ok_or_else(invalid)?;
    let span = last.checked_sub(first).and_then(|gap| gap.checked_add(1)).ok_or_else(invalid)?;
    if span > MAX_ANCHOR_SPAN_LINES
        || usize::try_from(span).ok() != Some(request.expected_lines.len())
    {
        return Err(invalid());
    }
    Ok((
        usize::try_from(first).map_err(|_| invalid())?,
        usize::try_from(last).map_err(|_| invalid())?,
    ))
}

fn spliced(content: &str, request: &SuggestionApplyRequest) -> Result<String, Error> {
    let (first, last) = zero_based_range(request)?;
    let segments: Vec<&str> = content.split_inclusive(LF).collect();
    let replaced = segments
        .get(first..=last)
        .ok_or_else(|| rejected(SuggestionApplyRejection::LineRangeInvalid))?;
    let unchanged = replaced
        .iter()
        .map(|segment| line_text(segment))
        .eq(request.expected_lines.iter().map(String::as_str));
    if !unchanged {
        return Err(rejected(SuggestionApplyRejection::LinesChanged));
    }
    let separator = match replaced.first().map(|segment| terminator(segment)) {
        Some(CRLF) => CRLF,
        _ => LF,
    };
    let closing = match replaced.last().map(|segment| terminator(segment)) {
        Some(closing) => closing,
        None => return Err(rejected(SuggestionApplyRejection::LineRangeInvalid)),
    };
    let mut text = String::with_capacity(content.len());
    text.extend(segments.iter().take(first).copied());
    text.push_str(&request.replacement.join(separator));
    if !request.replacement.is_empty() {
        text.push_str(closing);
    }
    text.extend(segments.iter().skip(last + 1).copied());
    Ok(text)
}

pub fn apply_suggestion(
    repo_path: &str,
    request: &SuggestionApplyRequest,
) -> Result<WorkingFileSave, Error> {
    if request.replacement.iter().any(|line| line.contains('\0')) {
        return Err(rejected(SuggestionApplyRejection::ReplacementNotText));
    }
    if resolve_revision(repo_path, HEAD_REVISION)? != request.expected_head {
        return Err(rejected(SuggestionApplyRejection::HeadMismatch));
    }
    match read_working_file(repo_path, &request.path)? {
        WorkingFileRead::Editable { path, content, version } => {
            let content = spliced(&content, request)?;
            save_working_file(repo_path, &WorkingFileSaveRequest { path, content, version })
        }
        WorkingFileRead::Unavailable { .. } => {
            Err(rejected(SuggestionApplyRejection::FileUnavailable))
        }
    }
}
