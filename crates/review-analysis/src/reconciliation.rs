use std::collections::{BTreeMap, BTreeSet};

use git_engine::{
    ReviewDiffFileEvidence, ReviewDiffHunkEvidence, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    exact_tree_to_tree_review_evidence,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::{
    DiffFileStatus, DiffLineOrigin, MAX_REVIEW_ANALYSIS_JSON_BYTES, MAX_REVIEW_ID_BYTES,
    MAX_REVIEW_PATH_BYTES, ReviewAnalysisInventory, ReviewAnalysisScope, ReviewFileLineCoverage,
    ReviewInventoryCompleteness, ReviewInventoryFile, ReviewLineUnavailableReason,
    ReviewNoTextualChangeReason, validate_id, validate_oid, validate_repository_path,
    validate_text,
};

use crate::phase::PhaseTimer;

const CAPTURE_VALIDATION_PHASE: &str = "reconcile-capture-validation";
const LOCAL_DIFF_PHASE: &str = "reconcile-local-diff";
const CORROBORATION_PHASE: &str = "reconcile-corroboration";
const PATCH_HEADER_PREFIX: &[u8] = b"@@ ";
const PATCH_NO_NEWLINE_MARKER: &[u8] = b"\\ No newline at end of file";
const DIGEST_DOMAIN: &[u8] = b"ngg-review-reconciliation-v2";
const MAX_REVIEW_COLLECTOR_ID_BYTES: usize = MAX_REVIEW_ID_BYTES + MAX_REVIEW_PATH_BYTES + 1;
const MAX_PROVIDER_PATCH_HUNKS: usize = 1_024;
const MAX_PROVIDER_PATCH_LINES: usize = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderReviewFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderReviewCandidateSource {
    GithubPinnedCompare,
    GitlabDiffRefs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderReviewFence {
    pub target_repository_id: String,
    pub target_ref: String,
    pub target_tip_oid: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderPatchCoverage {
    Complete { hunk_count: usize, line_count: usize },
    NoTextualChanges { reason: ReviewNoTextualChangeReason },
    Unavailable { reason: ReviewLineUnavailableReason },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderReviewFile {
    pub collector_id: String,
    pub path: String,
    pub previous_path: Option<String>,
    pub status: ProviderReviewFileStatus,
    pub patch: Option<Vec<u8>>,
    pub coverage: ProviderPatchCoverage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderReviewCapture {
    pub scope: ReviewAnalysisScope,
    pub candidate_base_oid: String,
    pub candidate_source: ProviderReviewCandidateSource,
    pub before: ProviderReviewFence,
    pub after: ProviderReviewFence,
    pub complete_inventory: bool,
    pub expected_file_count: usize,
    pub observed_file_count: usize,
    pub terminal_page_observed: bool,
    pub prefer_local: bool,
    pub files: Vec<ProviderReviewFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReconciliationProof {
    pub candidate_base_oid: String,
    pub head_oid: String,
    pub inventory_source: ReviewInventorySource,
    pub discrepancy: ReviewInventoryDiscrepancy,
    pub file_count: usize,
    pub complete_patch_file_count: usize,
    pub unavailable_patch_file_count: usize,
    pub corroborated_file_count: usize,
    pub divergent_file_count: usize,
    pub provider_only_file_count: usize,
    pub digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewInventorySource {
    Provider,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInventoryDiscrepancy {
    pub provider_complete_inventory: bool,
    pub provider_terminal_page_observed: bool,
    pub provider_expected_file_count: usize,
    pub provider_observed_file_count: usize,
    pub local_only_file_count: usize,
    pub provider_only_file_count: usize,
    pub divergent_file_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProviderCorroboration {
    Absent,
    Divergent,
    PatchRejected { reason: String },
    Confirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconciledReviewCapture {
    pub inventory: ReviewAnalysisInventory,
    pub proof: ReviewReconciliationProof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedPatch<'patch> {
    hunks: Vec<ParsedHunk<'patch>>,
    line_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedHunk<'patch> {
    raw_header: &'patch [u8],
    old_start: u32,
    old_lines: u32,
    new_start: u32,
    new_lines: u32,
    old_lines_used: u32,
    new_lines_used: u32,
    lines: Vec<ParsedLine<'patch>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedLine<'patch> {
    origin: DiffLineOrigin,
    old_lineno: Option<u32>,
    new_lineno: Option<u32>,
    raw_content: &'patch [u8],
    no_newline_marker: Option<&'patch [u8]>,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn capture_validation(result: Result<()>, reason: &'static str) -> Result<()> {
    result.map_err(|_| invalid(reason))
}

fn status(value: ProviderReviewFileStatus) -> DiffFileStatus {
    match value {
        ProviderReviewFileStatus::Added => DiffFileStatus::Added,
        ProviderReviewFileStatus::Modified => DiffFileStatus::Modified,
        ProviderReviewFileStatus::Deleted => DiffFileStatus::Deleted,
        ProviderReviewFileStatus::Renamed => DiffFileStatus::Renamed,
        ProviderReviewFileStatus::Copied => DiffFileStatus::Copied,
    }
}

fn evidence_path(path: Option<&Vec<u8>>) -> Result<&str> {
    let path = path.ok_or_else(|| invalid("exact local diff path is unavailable"))?;
    std::str::from_utf8(path).map_err(|_| invalid("exact local diff path is not UTF-8"))
}

fn current_path(file: &ReviewDiffFileEvidence) -> Result<&str> {
    match file.status {
        DiffFileStatus::Deleted => evidence_path(file.old_path.as_ref()),
        _ => match file.new_path.as_ref() {
            Some(path) => evidence_path(Some(path)),
            None => evidence_path(file.old_path.as_ref()),
        },
    }
}

fn local_previous_path(file: &ReviewDiffFileEvidence) -> Result<Option<&str>> {
    match (&file.old_path, &file.new_path) {
        (Some(old_path), Some(new_path)) if old_path != new_path => {
            Ok(Some(evidence_path(Some(old_path))?))
        }
        _ => Ok(None),
    }
}

fn validate_fence(fence: &ProviderReviewFence) -> Result<()> {
    let reason = "provider review acquisition fence is invalid";
    capture_validation(
        validate_text(&fence.target_repository_id, MAX_REVIEW_PATH_BYTES, "target repository id"),
        reason,
    )?;
    capture_validation(
        validate_text(&fence.target_ref, MAX_REVIEW_PATH_BYTES, "target ref"),
        reason,
    )?;
    capture_validation(validate_oid(&fence.target_tip_oid, "target tip oid"), reason)?;
    capture_validation(validate_oid(&fence.head_oid, "head oid"), reason)?;
    Ok(())
}

fn validate_capture(capture: &ProviderReviewCapture) -> Result<()> {
    if capture.observed_file_count != capture.files.len() {
        return Err(invalid("provider review inventory counter does not match its files"));
    }
    let oid_reason = "provider review comparison oid is invalid";
    capture_validation(
        validate_oid(&capture.candidate_base_oid, "candidate base oid"),
        oid_reason,
    )?;
    capture_validation(validate_oid(&capture.scope.head_oid, "head oid"), oid_reason)?;
    let scope_reason = "provider review ownership scope is invalid";
    capture_validation(
        validate_text(
            &capture.scope.provider_account_id,
            MAX_REVIEW_PATH_BYTES,
            "provider account id",
        ),
        scope_reason,
    )?;
    capture_validation(
        validate_text(
            &capture.scope.provider_repository_id,
            MAX_REVIEW_PATH_BYTES,
            "provider repository id",
        ),
        scope_reason,
    )?;
    capture_validation(
        validate_text(&capture.scope.pull_request_id, MAX_REVIEW_PATH_BYTES, "pull request id"),
        scope_reason,
    )?;
    validate_fence(&capture.before)?;
    validate_fence(&capture.after)?;
    if capture.before != capture.after
        || capture.before.target_repository_id != capture.scope.provider_repository_id
        || capture.before.head_oid != capture.scope.head_oid
    {
        return Err(invalid("provider review acquisition fence does not match its scope"));
    }
    for file in &capture.files {
        let identity_reason = "provider review file identity is invalid";
        capture_validation(
            validate_text(&file.collector_id, MAX_REVIEW_COLLECTOR_ID_BYTES, "collector id"),
            identity_reason,
        )?;
        capture_validation(
            validate_repository_path(&file.path, "provider file path"),
            identity_reason,
        )?;
        if let Some(previous_path) = &file.previous_path {
            capture_validation(
                validate_repository_path(previous_path, "provider previous path"),
                "provider review previous path is invalid",
            )?;
        }
    }
    Ok(())
}

fn checked_capture_bytes(capture: &ProviderReviewCapture) -> Result<usize> {
    let mut total = 0usize;
    let mut add = |bytes: usize| {
        total = total
            .checked_add(bytes)
            .ok_or_else(|| invalid("provider review capture byte count overflowed"))?;
        if total > MAX_REVIEW_ANALYSIS_JSON_BYTES {
            return Err(invalid("provider review capture bytes exceed the capture limit"));
        }
        Ok(())
    };
    for value in [
        capture.scope.provider_account_id.as_bytes(),
        capture.scope.provider_repository_id.as_bytes(),
        capture.scope.pull_request_id.as_bytes(),
        capture.scope.base_oid.as_bytes(),
        capture.scope.head_oid.as_bytes(),
        capture.candidate_base_oid.as_bytes(),
        capture.before.target_repository_id.as_bytes(),
        capture.before.target_ref.as_bytes(),
        capture.before.target_tip_oid.as_bytes(),
        capture.before.head_oid.as_bytes(),
        capture.after.target_repository_id.as_bytes(),
        capture.after.target_ref.as_bytes(),
        capture.after.target_tip_oid.as_bytes(),
        capture.after.head_oid.as_bytes(),
    ] {
        add(value.len())?;
    }
    for file in &capture.files {
        add(file.collector_id.len())?;
        add(file.path.len())?;
        if let Some(previous_path) = &file.previous_path {
            add(previous_path.len())?;
        }
        if let Some(patch) = &file.patch {
            add(patch.len())?;
        }
    }
    Ok(total)
}

fn inventory_id(index: usize) -> Result<String> {
    let id = format!("file-{index:04}");
    capture_validation(
        validate_id(&id, "inventory file id"),
        "review inventory identity is invalid",
    )?;
    Ok(id)
}

fn checked_sum(value: usize, addend: usize, field: &str) -> Result<usize> {
    value
        .checked_add(addend)
        .ok_or_else(|| invalid(format!("reconciliation {field} count overflowed")))
}

fn checked_increment(value: usize, field: &str) -> Result<usize> {
    checked_sum(value, 1, field)
}

fn empty_change_reason(local: &ReviewDiffFileEvidence) -> ReviewNoTextualChangeReason {
    match local.status {
        DiffFileStatus::Renamed | DiffFileStatus::Copied => ReviewNoTextualChangeReason::RenameOnly,
        DiffFileStatus::Added | DiffFileStatus::Deleted => ReviewNoTextualChangeReason::Empty,
        _ => ReviewNoTextualChangeReason::ModeOnly,
    }
}

fn projectable_line_evidence(hunks: &[ReviewDiffHunkEvidence]) -> bool {
    hunks.iter().all(|hunk| {
        std::str::from_utf8(&hunk.raw_header).is_ok()
            && hunk.lines.iter().all(|line| std::str::from_utf8(&line.raw_content).is_ok())
    })
}

pub(crate) fn local_line_coverage(local: &ReviewDiffFileEvidence) -> ReviewFileLineCoverage {
    if local.binary {
        return ReviewFileLineCoverage::NoTextualChanges {
            reason: ReviewNoTextualChangeReason::Binary,
        };
    }
    let hunks = match &local.patch {
        ReviewDiffPatchEvidence::Available { hunks } => hunks,
        ReviewDiffPatchEvidence::Unavailable { .. } => {
            return ReviewFileLineCoverage::Unavailable {
                reason: ReviewLineUnavailableReason::AggregateBudget,
            };
        }
    };
    if hunks.is_empty() {
        return ReviewFileLineCoverage::NoTextualChanges { reason: empty_change_reason(local) };
    }
    if !local.textual_blob_sides || !projectable_line_evidence(hunks) {
        return ReviewFileLineCoverage::Unavailable {
            reason: ReviewLineUnavailableReason::AggregateBudget,
        };
    }
    ReviewFileLineCoverage::Complete
}

pub(crate) fn local_line_coverage_supports(
    declared: ReviewFileLineCoverage,
    local: &ReviewDiffFileEvidence,
) -> bool {
    match declared {
        ReviewFileLineCoverage::Unavailable { .. } => {
            matches!(local_line_coverage(local), ReviewFileLineCoverage::Unavailable { .. })
        }
        _ => declared == local_line_coverage(local),
    }
}

fn normalized_previous_path(file: &ProviderReviewFile) -> Option<&str> {
    match file.previous_path.as_deref() {
        Some(previous_path) if previous_path != file.path => Some(previous_path),
        _ => None,
    }
}

fn patch_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut start = 0usize;
    std::iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        let end = match bytes[start..].iter().position(|byte| *byte == b'\n') {
            Some(offset) => start + offset + 1,
            None => bytes.len(),
        };
        let line = &bytes[start..end];
        start = end;
        Some(line)
    })
}

fn parse_unsigned(value: &[u8], field: &str) -> Result<u32> {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return Err(invalid(format!("provider patch {field} is invalid")));
    }
    let mut parsed = 0u32;
    for digit in value {
        parsed = parsed
            .checked_mul(10)
            .and_then(|value| value.checked_add(u32::from(*digit - b'0')))
            .ok_or_else(|| invalid(format!("provider patch {field} overflowed")))?;
    }
    Ok(parsed)
}

fn parse_range(value: &[u8], field: &str) -> Result<(u32, u32)> {
    let (start, count) = match value.iter().position(|byte| *byte == b',') {
        Some(index) => (&value[..index], &value[index + 1..]),
        None => (value, &b"1"[..]),
    };
    Ok((parse_unsigned(start, field)?, parse_unsigned(count, field)?))
}

fn parse_hunk_header(line: &[u8]) -> Result<(u32, u32, u32, u32)> {
    if !line.starts_with(PATCH_HEADER_PREFIX) {
        return Err(invalid("provider patch hunk header is invalid"));
    }
    let body = &line[PATCH_HEADER_PREFIX.len()..];
    let end = body
        .windows(3)
        .position(|window| window == b" @@")
        .ok_or_else(|| invalid("provider patch hunk header is unterminated"))?;
    let coordinates = &body[..end];
    let mut fields = coordinates.split(|byte| *byte == b' ');
    let old = fields
        .next()
        .and_then(|value| value.strip_prefix(b"-"))
        .ok_or_else(|| invalid("provider patch old hunk range is invalid"))?;
    let new = fields
        .next()
        .and_then(|value| value.strip_prefix(b"+"))
        .ok_or_else(|| invalid("provider patch new hunk range is invalid"))?;
    if fields.next().is_some() {
        return Err(invalid("provider patch hunk coordinates are invalid"));
    }
    let (old_start, old_lines) = parse_range(old, "old hunk range")?;
    let (new_start, new_lines) = parse_range(new, "new hunk range")?;
    if (old_start == 0) != (old_lines == 0) || (new_start == 0) != (new_lines == 0) {
        return Err(invalid("provider patch hunk range is invalid"));
    }
    Ok((old_start, old_lines, new_start, new_lines))
}

fn checked_line_number(start: u32, offset: u32, field: &str) -> Result<u32> {
    start.checked_add(offset).ok_or_else(|| invalid(format!("provider patch {field} overflowed")))
}

fn parse_patch(bytes: &[u8]) -> Result<ParsedPatch<'_>> {
    if bytes.is_empty() {
        return Err(invalid("complete provider patch is empty"));
    }
    let mut hunks = Vec::new();
    let mut current: Option<ParsedHunk> = None;
    let mut parsed_line_count = 0usize;
    for line in patch_lines(bytes) {
        if line.starts_with(PATCH_HEADER_PREFIX) {
            if let Some(hunk) = current.take() {
                validate_hunk(&hunk)?;
                hunks.push(hunk);
            }
            if hunks.len() >= MAX_PROVIDER_PATCH_HUNKS {
                return Err(invalid("provider patch hunk count exceeds the limit"));
            }
            let (old_start, old_lines, new_start, new_lines) = parse_hunk_header(line)?;
            current = Some(ParsedHunk {
                raw_header: line,
                old_start,
                old_lines,
                new_start,
                new_lines,
                old_lines_used: 0,
                new_lines_used: 0,
                lines: Vec::new(),
            });
            continue;
        }
        if line.strip_suffix(b"\n") == Some(PATCH_NO_NEWLINE_MARKER)
            || line == PATCH_NO_NEWLINE_MARKER
        {
            let hunk = current
                .as_mut()
                .ok_or_else(|| invalid("provider patch marker precedes its hunk"))?;
            let previous = hunk
                .lines
                .last_mut()
                .ok_or_else(|| invalid("provider patch marker has no preceding line"))?;
            if previous.no_newline_marker.is_some() {
                return Err(invalid("provider patch repeats a no-newline marker"));
            }
            let Some(trimmed) = previous.raw_content.strip_suffix(b"\n") else {
                return Err(invalid("provider patch no-newline marker has no line terminator"));
            };
            previous.raw_content = trimmed;
            previous.no_newline_marker = Some(line);
            continue;
        }
        let hunk =
            current.as_mut().ok_or_else(|| invalid("provider patch data precedes its hunk"))?;
        let (origin, old_lineno, new_lineno) = match line.first() {
            Some(b' ') => {
                let old = checked_line_number(hunk.old_start, hunk.old_lines_used, "old line")?;
                let new = checked_line_number(hunk.new_start, hunk.new_lines_used, "new line")?;
                (DiffLineOrigin::Context, Some(old), Some(new))
            }
            Some(b'+') => {
                let new = checked_line_number(hunk.new_start, hunk.new_lines_used, "new line")?;
                (DiffLineOrigin::Addition, None, Some(new))
            }
            Some(b'-') => {
                let old = checked_line_number(hunk.old_start, hunk.old_lines_used, "old line")?;
                (DiffLineOrigin::Deletion, Some(old), None)
            }
            _ => return Err(invalid("provider patch line origin is invalid")),
        };
        parsed_line_count = parsed_line_count
            .checked_add(1)
            .ok_or_else(|| invalid("provider patch line count overflowed"))?;
        if parsed_line_count > MAX_PROVIDER_PATCH_LINES {
            return Err(invalid("provider patch line count exceeds the limit"));
        }
        hunk.record_line_use(origin)?;
        hunk.lines.push(ParsedLine {
            origin,
            old_lineno,
            new_lineno,
            raw_content: &line[1..],
            no_newline_marker: None,
        });
    }
    if let Some(hunk) = current {
        validate_hunk(&hunk)?;
        hunks.push(hunk);
    }
    if hunks.is_empty() {
        return Err(invalid("complete provider patch has no hunks"));
    }
    let line_count = hunks.iter().try_fold(0usize, |total, hunk| {
        total
            .checked_add(hunk.lines.len())
            .ok_or_else(|| invalid("provider patch line count overflowed"))
    })?;
    Ok(ParsedPatch { hunks, line_count })
}

impl ParsedHunk<'_> {
    fn record_line_use(&mut self, origin: DiffLineOrigin) -> Result<()> {
        if matches!(origin, DiffLineOrigin::Context | DiffLineOrigin::Deletion) {
            self.old_lines_used = self
                .old_lines_used
                .checked_add(1)
                .ok_or_else(|| invalid("provider patch old line count overflowed"))?;
        }
        if matches!(origin, DiffLineOrigin::Context | DiffLineOrigin::Addition) {
            self.new_lines_used = self
                .new_lines_used
                .checked_add(1)
                .ok_or_else(|| invalid("provider patch new line count overflowed"))?;
        }
        Ok(())
    }
}

fn validate_hunk(hunk: &ParsedHunk<'_>) -> Result<()> {
    if hunk.old_lines_used != hunk.old_lines || hunk.new_lines_used != hunk.new_lines {
        return Err(invalid("provider patch hunk line count does not match its header"));
    }
    Ok(())
}

fn exact_origin(origin: DiffLineOrigin) -> ReviewDiffLineOrigin {
    match origin {
        DiffLineOrigin::Context => ReviewDiffLineOrigin::Context,
        DiffLineOrigin::Addition => ReviewDiffLineOrigin::Addition,
        DiffLineOrigin::Deletion => ReviewDiffLineOrigin::Deletion,
    }
}

fn no_newline_origin(origin: DiffLineOrigin) -> ReviewDiffLineOrigin {
    match origin {
        DiffLineOrigin::Context => ReviewDiffLineOrigin::ContextNoNewline,
        DiffLineOrigin::Addition => ReviewDiffLineOrigin::DeletionNoNewline,
        DiffLineOrigin::Deletion => ReviewDiffLineOrigin::AdditionNoNewline,
    }
}

fn no_newline_coordinates(line: &ParsedLine<'_>) -> (Option<u32>, Option<u32>) {
    match line.origin {
        DiffLineOrigin::Context => (line.old_lineno, line.new_lineno),
        DiffLineOrigin::Addition => (None, line.new_lineno),
        DiffLineOrigin::Deletion => (line.old_lineno, None),
    }
}

fn local_no_newline_marker(marker: &[u8]) -> Result<Vec<u8>> {
    let length = marker
        .len()
        .checked_add(1)
        .ok_or_else(|| invalid("provider patch no-newline marker length overflowed"))?;
    let mut local_marker = Vec::with_capacity(length);
    local_marker.push(b'\n');
    local_marker.extend_from_slice(marker);
    Ok(local_marker)
}

fn verify_patch(
    file: &ProviderReviewFile,
    local: &ReviewDiffFileEvidence,
    patch: &ParsedPatch<'_>,
) -> Result<()> {
    let ReviewDiffPatchEvidence::Available { hunks } = &local.patch else {
        return Err(invalid("local exact diff patch evidence is unavailable"));
    };
    if local.binary || hunks.len() != patch.hunks.len() {
        return Err(invalid("provider patch hunk inventory does not match the local diff"));
    }
    for (provider_hunk, local_hunk) in patch.hunks.iter().zip(hunks) {
        if provider_hunk.old_start != local_hunk.old_start
            || provider_hunk.old_lines != local_hunk.old_lines
            || provider_hunk.new_start != local_hunk.new_start
            || provider_hunk.new_lines != local_hunk.new_lines
            || provider_hunk.raw_header != local_hunk.raw_header.as_slice()
        {
            return Err(invalid("provider patch hunk coordinates do not match the local diff"));
        }
        let mut local_lines = local_hunk.lines.iter();
        for provider_line in &provider_hunk.lines {
            let local_line = local_lines
                .next()
                .ok_or_else(|| invalid("provider patch omits a local line evidence"))?;
            if exact_origin(provider_line.origin) != local_line.origin
                || provider_line.old_lineno != local_line.old_lineno
                || provider_line.new_lineno != local_line.new_lineno
                || provider_line.raw_content != local_line.raw_content.as_slice()
            {
                return Err(invalid("provider patch line evidence does not match the local diff"));
            }
            if let Some(marker) = provider_line.no_newline_marker {
                let local_marker = local_lines
                    .next()
                    .ok_or_else(|| invalid("provider patch omits a local no-newline marker"))?;
                let (old_lineno, new_lineno) = no_newline_coordinates(provider_line);
                let expected_marker = local_no_newline_marker(marker)?;
                if no_newline_origin(provider_line.origin) != local_marker.origin
                    || old_lineno != local_marker.old_lineno
                    || new_lineno != local_marker.new_lineno
                    || expected_marker != local_marker.raw_content
                {
                    return Err(invalid(
                        "provider patch no-newline marker does not match the local diff",
                    ));
                }
            }
        }
        if local_lines.next().is_some() {
            return Err(invalid("provider patch omits a local hunk line"));
        }
    }
    if hunks.is_empty() {
        return Err(invalid(format!("provider patch for {} has no local hunks", file.path)));
    }
    Ok(())
}

fn confirm_provider_patch(
    provider: &ProviderReviewFile,
    local: &ReviewDiffFileEvidence,
    hunk_count: usize,
    line_count: usize,
) -> Result<()> {
    let patch = provider
        .patch
        .as_deref()
        .ok_or_else(|| invalid("complete provider patch coverage is missing patch bytes"))?;
    let parsed = parse_patch(patch)?;
    if parsed.hunks.len() != hunk_count || parsed.line_count != line_count {
        return Err(invalid("complete provider patch counters do not match patch bytes"));
    }
    verify_patch(provider, local, &parsed)
}

fn corroborate(
    provider: Option<&&ProviderReviewFile>,
    local: &ReviewDiffFileEvidence,
    previous_path: Option<&str>,
    coverage: ReviewFileLineCoverage,
) -> Result<ProviderCorroboration> {
    let Some(provider) = provider else {
        return Ok(ProviderCorroboration::Absent);
    };
    if status(provider.status) != local.status
        || normalized_previous_path(provider) != previous_path
    {
        return Ok(ProviderCorroboration::Divergent);
    }
    Ok(match provider.coverage {
        ProviderPatchCoverage::Unavailable { .. } => ProviderCorroboration::Absent,
        ProviderPatchCoverage::NoTextualChanges { reason } => match coverage {
            ReviewFileLineCoverage::NoTextualChanges { reason: local_reason }
                if local_reason == reason && provider.patch.is_none() =>
            {
                ProviderCorroboration::Confirmed
            }
            _ => ProviderCorroboration::Divergent,
        },
        ProviderPatchCoverage::Complete { hunk_count, line_count } => {
            match confirm_provider_patch(provider, local, hunk_count, line_count) {
                Ok(()) => ProviderCorroboration::Confirmed,
                Err(Error::Validation { reason }) => {
                    ProviderCorroboration::PatchRejected { reason }
                }
                Err(error) => return Err(error),
            }
        }
    })
}

struct ProofDigest(Sha256);

impl ProofDigest {
    fn new() -> Self {
        let mut digest = Sha256::new();
        digest.update(DIGEST_DOMAIN);
        Self(digest)
    }

    fn bytes(&mut self, value: &[u8]) -> Result<()> {
        let length = u64::try_from(value.len())
            .map_err(|_| invalid("reconciliation digest value length overflowed"))?;
        self.0.update(length.to_be_bytes());
        self.0.update(value);
        Ok(())
    }

    fn text(&mut self, value: &str) -> Result<()> {
        self.bytes(value.as_bytes())
    }

    fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }
}

fn corroboration_tag(value: &ProviderCorroboration) -> &'static str {
    match value {
        ProviderCorroboration::Absent => "absent",
        ProviderCorroboration::Divergent => "divergent",
        ProviderCorroboration::PatchRejected { .. } => "patch-rejected",
        ProviderCorroboration::Confirmed => "confirmed",
    }
}

fn local_status_tag(value: DiffFileStatus) -> &'static str {
    match value {
        DiffFileStatus::Added => "added",
        DiffFileStatus::Modified => "modified",
        DiffFileStatus::Deleted => "deleted",
        DiffFileStatus::Renamed => "renamed",
        DiffFileStatus::Copied => "copied",
    }
}

fn inventory_coverage_tag(coverage: ReviewFileLineCoverage) -> &'static str {
    match coverage {
        ReviewFileLineCoverage::Complete => "complete",
        ReviewFileLineCoverage::NoTextualChanges { reason } => match reason {
            ReviewNoTextualChangeReason::Binary => "binary",
            ReviewNoTextualChangeReason::RenameOnly => "rename-only",
            ReviewNoTextualChangeReason::ModeOnly => "mode-only",
            ReviewNoTextualChangeReason::Empty => "empty",
        },
        ReviewFileLineCoverage::Unavailable { reason } => match reason {
            ReviewLineUnavailableReason::ProviderOmitted => "provider-omitted",
            ReviewLineUnavailableReason::ProviderCollapsed => "provider-collapsed",
            ReviewLineUnavailableReason::ProviderTooLarge => "provider-too-large",
            ReviewLineUnavailableReason::AggregateBudget => "aggregate-budget",
        },
    }
}

fn candidate_source_tag(value: ProviderReviewCandidateSource) -> &'static str {
    match value {
        ProviderReviewCandidateSource::GithubPinnedCompare => "github-pinned-compare",
        ProviderReviewCandidateSource::GitlabDiffRefs => "gitlab-diff-refs",
    }
}

fn provider_kind_tag(value: shared_types::provider::ProviderKind) -> &'static str {
    match value {
        shared_types::provider::ProviderKind::GitHub => "github",
        shared_types::provider::ProviderKind::GitLab => "gitlab",
    }
}

fn digest_fence(digest: &mut ProofDigest, fence: &ProviderReviewFence) -> Result<()> {
    digest.text(&fence.target_repository_id)?;
    digest.text(&fence.target_ref)?;
    digest.text(&fence.target_tip_oid)?;
    digest.text(&fence.head_oid)
}

fn digest_count(digest: &mut ProofDigest, value: usize, field: &str) -> Result<()> {
    let value = u64::try_from(value)
        .map_err(|_| invalid(format!("reconciliation {field} count overflowed")))?;
    digest.bytes(&value.to_be_bytes())
}

fn digest_local_file(
    digest: &mut ProofDigest,
    file: &ReviewInventoryFile,
    local: &ReviewDiffFileEvidence,
    corroboration: ProviderCorroboration,
) -> Result<()> {
    digest.text(&file.id)?;
    digest.text(&file.path)?;
    match &file.previous_path {
        Some(previous_path) => digest.text(previous_path)?,
        None => digest.text("")?,
    }
    digest.text(local_status_tag(local.status))?;
    digest.text(inventory_coverage_tag(file.line_coverage))?;
    digest.text(corroboration_tag(&corroboration))?;
    if let ProviderCorroboration::PatchRejected { reason } = &corroboration {
        digest.text(reason)?;
    }
    match &local.patch {
        ReviewDiffPatchEvidence::Available { hunks } => {
            digest_count(digest, hunks.len(), "digest hunk")?;
            let mut line_count = 0usize;
            for hunk in hunks {
                digest.bytes(&hunk.raw_header)?;
                line_count = checked_sum(line_count, hunk.lines.len(), "digest line")?;
            }
            digest_count(digest, line_count, "digest line")
        }
        ReviewDiffPatchEvidence::Unavailable { .. } => {
            digest_count(digest, 0, "digest hunk")?;
            digest_count(digest, 0, "digest line")
        }
    }
}

pub fn reconcile_review_capture(
    repo_path: &str,
    capture: ProviderReviewCapture,
) -> Result<ReconciledReviewCapture> {
    let capture_phase = PhaseTimer::start();
    checked_capture_bytes(&capture)?;
    validate_capture(&capture)?;
    let mut provider_by_path = BTreeMap::new();
    let mut collector_ids = BTreeSet::new();
    for file in &capture.files {
        if !collector_ids.insert(file.collector_id.as_str()) {
            return Err(invalid("provider review inventory repeats a collector id"));
        }
        if provider_by_path.insert(file.path.as_str(), file).is_some() {
            return Err(invalid("provider review inventory repeats a path"));
        }
    }
    capture_phase.finish(CAPTURE_VALIDATION_PHASE, provider_by_path.len());

    let mut scope = capture.scope.clone();
    scope.base_oid = capture.candidate_base_oid.clone();

    let local_phase = PhaseTimer::start();
    let local_files =
        exact_tree_to_tree_review_evidence(repo_path, &scope.base_oid, &scope.head_oid)?;
    let mut local_by_path = BTreeMap::new();
    for local in local_files {
        let path = current_path(&local)?.to_owned();
        if local_by_path.insert(path, local).is_some() {
            return Err(invalid("local exact diff repeats a path"));
        }
    }
    local_phase.finish(LOCAL_DIFF_PHASE, local_by_path.len());
    if local_by_path.is_empty() {
        return Err(invalid("local exact diff is empty"));
    }

    let corroboration_phase = PhaseTimer::start();
    let mut inventory_files = Vec::with_capacity(local_by_path.len());
    let mut digest = ProofDigest::new();
    digest.text(provider_kind_tag(scope.provider_kind))?;
    digest.text(&scope.provider_account_id)?;
    digest.text(&scope.provider_repository_id)?;
    digest.text(&scope.pull_request_id)?;
    digest.text(&scope.base_oid)?;
    digest.text(&scope.head_oid)?;
    digest.text(candidate_source_tag(capture.candidate_source))?;
    digest_fence(&mut digest, &capture.before)?;
    digest_fence(&mut digest, &capture.after)?;
    let mut complete_patch_file_count = 0usize;
    let mut unavailable_patch_file_count = 0usize;
    let mut corroborated_file_count = 0usize;
    let mut divergent_file_count = 0usize;
    let mut local_only_file_count = 0usize;
    let mut provider_only_file_count = 0usize;
    for (index, (path, local)) in local_by_path.iter().enumerate() {
        let line_coverage = local_line_coverage(local);
        match line_coverage {
            ReviewFileLineCoverage::Complete => {
                complete_patch_file_count =
                    checked_increment(complete_patch_file_count, "complete patch file")?;
            }
            ReviewFileLineCoverage::Unavailable { .. } => {
                unavailable_patch_file_count =
                    checked_increment(unavailable_patch_file_count, "unavailable patch file")?;
            }
            ReviewFileLineCoverage::NoTextualChanges { .. } => {}
        }
        let previous_path = local_previous_path(local)?;
        let corroboration =
            corroborate(provider_by_path.get(path.as_str()), local, previous_path, line_coverage)?;
        match &corroboration {
            ProviderCorroboration::Confirmed => {
                corroborated_file_count =
                    checked_increment(corroborated_file_count, "corroborated file")?;
            }
            ProviderCorroboration::Divergent | ProviderCorroboration::PatchRejected { .. } => {
                divergent_file_count = checked_increment(divergent_file_count, "divergent file")?;
            }
            ProviderCorroboration::Absent => {
                if !provider_by_path.contains_key(path.as_str()) {
                    local_only_file_count =
                        checked_increment(local_only_file_count, "local-only file")?;
                }
            }
        }
        let file = ReviewInventoryFile {
            id: inventory_id(index)?,
            path: path.clone(),
            previous_path: previous_path.map(str::to_owned),
            line_coverage,
        };
        digest_local_file(&mut digest, &file, local, corroboration)?;
        inventory_files.push(file);
    }
    for path in provider_by_path.keys() {
        if !local_by_path.contains_key(*path) {
            provider_only_file_count =
                checked_increment(provider_only_file_count, "provider-only file")?;
            digest.text(path)?;
        }
    }
    digest_count(&mut digest, corroborated_file_count, "digest corroborated")?;
    digest_count(&mut digest, divergent_file_count, "digest divergent")?;
    digest_count(&mut digest, provider_only_file_count, "digest provider-only")?;
    let discrepancy = ReviewInventoryDiscrepancy {
        provider_complete_inventory: capture.complete_inventory,
        provider_terminal_page_observed: capture.terminal_page_observed,
        provider_expected_file_count: capture.expected_file_count,
        provider_observed_file_count: capture.observed_file_count,
        local_only_file_count,
        provider_only_file_count,
        divergent_file_count,
    };
    let inventory_source = if !capture.prefer_local
        && capture.complete_inventory
        && capture.terminal_page_observed
        && capture.expected_file_count == capture.observed_file_count
        && local_only_file_count == 0
        && provider_only_file_count == 0
        && divergent_file_count == 0
    {
        ReviewInventorySource::Provider
    } else {
        ReviewInventorySource::Local
    };
    digest.text(match inventory_source {
        ReviewInventorySource::Provider => "provider",
        ReviewInventorySource::Local => "local",
    })?;
    digest.bytes(&[u8::from(discrepancy.provider_complete_inventory)])?;
    digest.bytes(&[u8::from(discrepancy.provider_terminal_page_observed)])?;
    digest_count(
        &mut digest,
        discrepancy.provider_expected_file_count,
        "digest provider expected",
    )?;
    digest_count(
        &mut digest,
        discrepancy.provider_observed_file_count,
        "digest provider observed",
    )?;
    digest_count(&mut digest, local_only_file_count, "digest local-only")?;
    corroboration_phase.finish(CORROBORATION_PHASE, inventory_files.len());

    let file_count = inventory_files.len();
    Ok(ReconciledReviewCapture {
        inventory: ReviewAnalysisInventory {
            scope: scope.clone(),
            completeness: ReviewInventoryCompleteness::Complete,
            files: inventory_files,
        },
        proof: ReviewReconciliationProof {
            candidate_base_oid: scope.base_oid,
            head_oid: scope.head_oid,
            inventory_source,
            discrepancy,
            file_count,
            complete_patch_file_count,
            unavailable_patch_file_count,
            corroborated_file_count,
            divergent_file_count,
            provider_only_file_count,
            digest: digest.finish(),
        },
    })
}
