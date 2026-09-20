use std::collections::BTreeMap;

use git_engine::{
    exact_tree_to_tree_review_evidence, ReviewDiffFileEvidence, ReviewDiffLineOrigin,
    ReviewDiffPatchEvidence,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::{
    DiffFileStatus, DiffLineOrigin, ReviewAnalysisInventory, ReviewAnalysisScope,
    ReviewFileLineCoverage, ReviewInventoryCompleteness, ReviewInventoryFile,
    ReviewLineUnavailableReason, ReviewNoTextualChangeReason, MAX_REVIEW_ANALYSIS_FILES,
    MAX_REVIEW_ANALYSIS_JSON_BYTES,
};

const PATCH_HEADER_PREFIX: &[u8] = b"@@ ";
const PATCH_NO_NEWLINE_MARKER: &[u8] = b"\\ No newline at end of file";
const DIGEST_DOMAIN: &[u8] = b"ngg-review-reconciliation-v1";
const MAX_REVIEW_ID_BYTES: usize = 64;
const MAX_REVIEW_PATH_BYTES: usize = 4_096;
const MAX_REVIEW_COLLECTOR_ID_BYTES: usize = MAX_REVIEW_ID_BYTES + MAX_REVIEW_PATH_BYTES + 1;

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
    pub files: Vec<ProviderReviewFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReconciliationProof {
    pub candidate_base_oid: String,
    pub head_oid: String,
    pub file_count: usize,
    pub complete_patch_file_count: usize,
    pub unavailable_patch_file_count: usize,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconciledReviewCapture {
    pub inventory: ReviewAnalysisInventory,
    pub proof: ReviewReconciliationProof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedPatch {
    hunks: Vec<ParsedHunk>,
    line_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedHunk {
    raw_header: Vec<u8>,
    old_start: u32,
    old_lines: u32,
    new_start: u32,
    new_lines: u32,
    lines: Vec<ParsedLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedLine {
    origin: DiffLineOrigin,
    old_lineno: Option<u32>,
    new_lineno: Option<u32>,
    raw_content: Vec<u8>,
    no_newline_marker: Option<Vec<u8>>,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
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

fn valid_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_text(value: &str, maximum: usize) -> bool {
    !value.is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}

fn valid_inventory_id(value: &str) -> bool {
    valid_text(value, MAX_REVIEW_ID_BYTES)
        && value.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || (byte == b'-' && index > 0 && index + 1 < value.len())
        })
}

fn valid_collector_id(value: &str) -> bool {
    valid_text(value, MAX_REVIEW_COLLECTOR_ID_BYTES)
}

fn valid_repository_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    let drive_prefixed = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    valid_text(value, MAX_REVIEW_PATH_BYTES)
        && !value.starts_with('/')
        && !value.contains('\\')
        && !drive_prefixed
        && !value.split('/').any(|part| {
            part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git")
        })
}

fn validate_fence(fence: &ProviderReviewFence) -> Result<()> {
    if !valid_text(&fence.target_repository_id, MAX_REVIEW_PATH_BYTES)
        || !valid_text(&fence.target_ref, MAX_REVIEW_PATH_BYTES)
        || !valid_oid(&fence.target_tip_oid)
        || !valid_oid(&fence.head_oid)
    {
        return Err(invalid("provider review acquisition fence is invalid"));
    }
    Ok(())
}

fn validate_capture(capture: &ProviderReviewCapture) -> Result<()> {
    if !capture.complete_inventory
        || !capture.terminal_page_observed
        || capture.expected_file_count != capture.observed_file_count
        || capture.observed_file_count != capture.files.len()
    {
        return Err(invalid("provider review inventory is incomplete"));
    }
    if capture.files.is_empty() || capture.files.len() > MAX_REVIEW_ANALYSIS_FILES {
        return Err(invalid("provider review inventory file count is invalid"));
    }
    if !valid_oid(&capture.candidate_base_oid) || !valid_oid(&capture.scope.head_oid) {
        return Err(invalid("provider review comparison oid is invalid"));
    }
    if !valid_text(&capture.scope.provider_account_id, MAX_REVIEW_PATH_BYTES)
        || !valid_text(&capture.scope.provider_repository_id, MAX_REVIEW_PATH_BYTES)
        || !valid_text(&capture.scope.pull_request_id, MAX_REVIEW_PATH_BYTES)
    {
        return Err(invalid("provider review ownership scope is invalid"));
    }
    validate_fence(&capture.before)?;
    validate_fence(&capture.after)?;
    if capture.before != capture.after
        || capture.before.target_repository_id != capture.scope.provider_repository_id
        || capture.before.head_oid != capture.scope.head_oid
    {
        return Err(invalid("provider review acquisition fence does not match its scope"));
    }
    for file in &capture.files {
        if !valid_collector_id(&file.collector_id) || !valid_repository_path(&file.path) {
            return Err(invalid("provider review file identity is invalid"));
        }
        if let Some(previous_path) = &file.previous_path {
            if !valid_repository_path(previous_path) {
                return Err(invalid("provider review previous path is invalid"));
            }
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

fn inventory_id(index: usize, file: &ProviderReviewFile) -> Result<String> {
    let expected = format!("{index}:{}", file.path);
    if file.collector_id != expected {
        return Err(invalid("provider review collector identity is invalid"));
    }
    let id = format!("file-{index:04}");
    if !valid_inventory_id(&id) {
        return Err(invalid("provider review inventory identity is invalid"));
    }
    Ok(id)
}

fn normalized_previous_path(file: &ProviderReviewFile) -> Option<&str> {
    match file.previous_path.as_deref() {
        Some(previous_path) if previous_path != file.path => Some(previous_path),
        _ => None,
    }
}

fn patch_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            lines.push(&bytes[start..=index]);
            start = index + 1;
        }
    }
    if start < bytes.len() {
        lines.push(&bytes[start..]);
    }
    lines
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

fn parse_patch(bytes: &[u8]) -> Result<ParsedPatch> {
    if bytes.is_empty() {
        return Err(invalid("complete provider patch is empty"));
    }
    let mut hunks = Vec::new();
    let mut current: Option<ParsedHunk> = None;
    for line in patch_lines(bytes) {
        if line.starts_with(PATCH_HEADER_PREFIX) {
            if let Some(hunk) = current.take() {
                validate_hunk(&hunk)?;
                hunks.push(hunk);
            }
            let (old_start, old_lines, new_start, new_lines) = parse_hunk_header(line)?;
            current = Some(ParsedHunk {
                raw_header: line.to_vec(),
                old_start,
                old_lines,
                new_start,
                new_lines,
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
            if previous.raw_content.pop() != Some(b'\n') {
                return Err(invalid("provider patch no-newline marker has no line terminator"));
            }
            previous.no_newline_marker = Some(line.to_vec());
            continue;
        }
        let hunk =
            current.as_mut().ok_or_else(|| invalid("provider patch data precedes its hunk"))?;
        let (origin, old_lineno, new_lineno) = match line.first() {
            Some(b' ') => {
                let old = checked_line_number(hunk.old_start, hunk.old_lines_used()?, "old line")?;
                let new = checked_line_number(hunk.new_start, hunk.new_lines_used()?, "new line")?;
                (DiffLineOrigin::Context, Some(old), Some(new))
            }
            Some(b'+') => {
                let new = checked_line_number(hunk.new_start, hunk.new_lines_used()?, "new line")?;
                (DiffLineOrigin::Addition, None, Some(new))
            }
            Some(b'-') => {
                let old = checked_line_number(hunk.old_start, hunk.old_lines_used()?, "old line")?;
                (DiffLineOrigin::Deletion, Some(old), None)
            }
            _ => return Err(invalid("provider patch line origin is invalid")),
        };
        hunk.lines.push(ParsedLine {
            origin,
            old_lineno,
            new_lineno,
            raw_content: line[1..].to_vec(),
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

impl ParsedHunk {
    fn old_lines_used(&self) -> Result<u32> {
        self.lines.iter().try_fold(0u32, |count, line| {
            let increment = u32::from(matches!(
                line.origin,
                DiffLineOrigin::Context | DiffLineOrigin::Deletion
            ));
            count
                .checked_add(increment)
                .ok_or_else(|| invalid("provider patch old line count overflowed"))
        })
    }

    fn new_lines_used(&self) -> Result<u32> {
        self.lines.iter().try_fold(0u32, |count, line| {
            let increment = u32::from(matches!(
                line.origin,
                DiffLineOrigin::Context | DiffLineOrigin::Addition
            ));
            count
                .checked_add(increment)
                .ok_or_else(|| invalid("provider patch new line count overflowed"))
        })
    }
}

fn validate_hunk(hunk: &ParsedHunk) -> Result<()> {
    if hunk.old_lines_used()? != hunk.old_lines || hunk.new_lines_used()? != hunk.new_lines {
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

fn no_newline_coordinates(line: &ParsedLine) -> (Option<u32>, Option<u32>) {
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
    patch: &ParsedPatch,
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
            || provider_hunk.raw_header != local_hunk.raw_header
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
                || provider_line.raw_content != local_line.raw_content
            {
                return Err(invalid("provider patch line evidence does not match the local diff"));
            }
            if let Some(marker) = &provider_line.no_newline_marker {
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

fn verify_no_textual_changes(
    repo_path: &str,
    scope: &ReviewAnalysisScope,
    file: &ProviderReviewFile,
    local: &ReviewDiffFileEvidence,
    reason: ReviewNoTextualChangeReason,
) -> Result<()> {
    if file.patch.is_some() {
        return Err(invalid("no-text provider coverage contains patch evidence"));
    }
    match reason {
        ReviewNoTextualChangeReason::Binary if local.binary => Ok(()),
        _ => {
            let local_hunks = match &local.patch {
                ReviewDiffPatchEvidence::Available { hunks } => hunks,
                ReviewDiffPatchEvidence::Unavailable { .. } => {
                    return Err(invalid("local exact diff patch evidence is unavailable"));
                }
            };
            if !local_hunks.is_empty() {
                return Err(invalid("no-text provider coverage contains local patch evidence"));
            }
            match reason {
                ReviewNoTextualChangeReason::RenameOnly
                    if !local.binary
                        && local.status == DiffFileStatus::Renamed
                        && local_previous_path(local)?.is_some() =>
                {
                    Ok(())
                }
                ReviewNoTextualChangeReason::ModeOnly if !local.binary => {
                    if git_engine::is_mode_only_change(
                        repo_path,
                        &scope.base_oid,
                        &scope.head_oid,
                        &file.path,
                    )? {
                        Ok(())
                    } else {
                        Err(invalid("mode-only provider coverage contradicts the local diff"))
                    }
                }
                ReviewNoTextualChangeReason::Empty if !local.binary => {
                    let (oid, path) = match local.status {
                        DiffFileStatus::Added => {
                            (&scope.head_oid, evidence_path(local.new_path.as_ref()))
                        }
                        DiffFileStatus::Deleted => {
                            (&scope.base_oid, evidence_path(local.old_path.as_ref()))
                        }
                        _ => {
                            return Err(invalid(
                                "empty provider coverage has an invalid local status",
                            ));
                        }
                    };
                    let text = git_engine::read_blob_text_at(repo_path, oid, path?)?
                        .ok_or_else(|| invalid("empty provider coverage text is unavailable"))?;
                    if text.is_empty() {
                        Ok(())
                    } else {
                        Err(invalid("empty provider coverage contains revision text"))
                    }
                }
                _ => Err(invalid("no-text provider coverage contradicts the local diff")),
            }
        }
    }
}

fn coverage_to_inventory(coverage: ProviderPatchCoverage) -> ReviewFileLineCoverage {
    match coverage {
        ProviderPatchCoverage::Complete { .. } => ReviewFileLineCoverage::Complete,
        ProviderPatchCoverage::NoTextualChanges { reason } => {
            ReviewFileLineCoverage::NoTextualChanges { reason }
        }
        ProviderPatchCoverage::Unavailable { reason } => {
            ReviewFileLineCoverage::Unavailable { reason }
        }
    }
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

fn coverage_tag(coverage: ProviderPatchCoverage) -> &'static str {
    match coverage {
        ProviderPatchCoverage::Complete { .. } => "complete",
        ProviderPatchCoverage::NoTextualChanges { .. } => "no-textual-changes",
        ProviderPatchCoverage::Unavailable { .. } => "unavailable",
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

fn digest_file(digest: &mut ProofDigest, file: &ProviderReviewFile) -> Result<()> {
    digest.text(&file.collector_id)?;
    digest.text(&file.path)?;
    match normalized_previous_path(file) {
        Some(previous_path) => digest.text(previous_path)?,
        None => digest.text("")?,
    }
    digest.text(match file.status {
        ProviderReviewFileStatus::Added => "added",
        ProviderReviewFileStatus::Modified => "modified",
        ProviderReviewFileStatus::Deleted => "deleted",
        ProviderReviewFileStatus::Renamed => "renamed",
        ProviderReviewFileStatus::Copied => "copied",
    })?;
    digest.text(coverage_tag(file.coverage))?;
    match file.coverage {
        ProviderPatchCoverage::Complete { hunk_count, line_count } => {
            digest.bytes(
                &u64::try_from(hunk_count)
                    .map_err(|_| invalid("reconciliation hunk count overflowed"))?
                    .to_be_bytes(),
            )?;
            digest.bytes(
                &u64::try_from(line_count)
                    .map_err(|_| invalid("reconciliation line count overflowed"))?
                    .to_be_bytes(),
            )?;
        }
        ProviderPatchCoverage::NoTextualChanges { reason } => digest.text(match reason {
            ReviewNoTextualChangeReason::Binary => "binary",
            ReviewNoTextualChangeReason::RenameOnly => "rename-only",
            ReviewNoTextualChangeReason::ModeOnly => "mode-only",
            ReviewNoTextualChangeReason::Empty => "empty",
        })?,
        ProviderPatchCoverage::Unavailable { reason } => digest.text(match reason {
            ReviewLineUnavailableReason::ProviderOmitted => "provider-omitted",
            ReviewLineUnavailableReason::ProviderCollapsed => "provider-collapsed",
            ReviewLineUnavailableReason::ProviderTooLarge => "provider-too-large",
            ReviewLineUnavailableReason::AggregateBudget => "aggregate-budget",
        })?,
    }
    match &file.patch {
        Some(patch) => digest.bytes(patch),
        None => digest.bytes(&[]),
    }
}

pub fn reconcile_review_capture(
    repo_path: &str,
    capture: ProviderReviewCapture,
) -> Result<ReconciledReviewCapture> {
    validate_capture(&capture)?;
    checked_capture_bytes(&capture)?;
    let mut scope = capture.scope.clone();
    scope.base_oid = capture.candidate_base_oid.clone();
    let local_files =
        exact_tree_to_tree_review_evidence(repo_path, &scope.base_oid, &scope.head_oid)?;
    if local_files.len() != capture.files.len() {
        return Err(invalid("provider review inventory does not match the local diff count"));
    }
    let mut provider_paths = BTreeMap::new();
    for file in &capture.files {
        if provider_paths.insert(file.path.as_str(), ()).is_some() {
            return Err(invalid("provider review inventory repeats a path"));
        }
    }
    let mut local_by_path = BTreeMap::new();
    for local in local_files {
        let path = current_path(&local)?.to_owned();
        if local_by_path.insert(path, local).is_some() {
            return Err(invalid("local exact diff repeats a path"));
        }
    }
    if provider_paths.len() != local_by_path.len() {
        return Err(invalid("provider review inventory is not bijective with the local diff"));
    }
    let mut inventory_files = Vec::with_capacity(capture.files.len());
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
    for (index, file) in capture.files.iter().enumerate() {
        let inventory_id = inventory_id(index, file)?;
        let local = local_by_path
            .get(&file.path)
            .ok_or_else(|| invalid("provider review inventory omits a local changed file"))?;
        if status(file.status) != local.status
            || normalized_previous_path(file) != local_previous_path(local)?
        {
            return Err(invalid(
                "provider review status or rename mapping does not match the local diff",
            ));
        }
        match file.coverage {
            ProviderPatchCoverage::Complete { hunk_count, line_count } => {
                let patch = file.patch.as_deref().ok_or_else(|| {
                    invalid("complete provider patch coverage is missing patch bytes")
                })?;
                let parsed = parse_patch(patch)?;
                if parsed.hunks.len() != hunk_count || parsed.line_count != line_count {
                    return Err(invalid(
                        "complete provider patch counters do not match patch bytes",
                    ));
                }
                verify_patch(file, local, &parsed)?;
                complete_patch_file_count = complete_patch_file_count
                    .checked_add(1)
                    .ok_or_else(|| invalid("complete provider patch count overflowed"))?;
            }
            ProviderPatchCoverage::NoTextualChanges { reason } => {
                verify_no_textual_changes(repo_path, &scope, file, local, reason)?;
            }
            ProviderPatchCoverage::Unavailable { .. } => {
                if file.patch.is_some() {
                    return Err(invalid(
                        "unavailable provider patch coverage contains patch bytes",
                    ));
                }
                unavailable_patch_file_count = unavailable_patch_file_count
                    .checked_add(1)
                    .ok_or_else(|| invalid("unavailable provider patch count overflowed"))?;
            }
        }
        digest_file(&mut digest, file)?;
        inventory_files.push(ReviewInventoryFile {
            id: inventory_id,
            path: file.path.clone(),
            previous_path: normalized_previous_path(file).map(str::to_owned),
            line_coverage: coverage_to_inventory(file.coverage),
        });
    }
    if local_by_path.keys().any(|path| !provider_paths.contains_key(path.as_str())) {
        return Err(invalid("local exact diff contains an unconsumed path"));
    }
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
            file_count,
            complete_patch_file_count,
            unavailable_patch_file_count,
            digest: digest.finish(),
        },
    })
}
