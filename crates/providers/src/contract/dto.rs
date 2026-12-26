use shared_errors::{Error, Result};
use shared_types::PullRequestDisplay;
use shared_types::provider::ProviderMergeMethod;
use shared_types::text_safety::is_bidi_control;

use crate::{
    contract::{identity::RemoteRepositoryId, time::Timestamp},
    transport::origin::InstanceOrigin,
};

const PULL_REF_PREFIX: &str = "refs/pull/";
const PULL_REF_SUFFIX: &str = "/head";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeRequestState {
    Open,
    Merged,
    Closed,
    Locked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchAnchor {
    pub repository_id: Option<RemoteRepositoryId>,
    pub full_path: Option<String>,
    pub ref_name: String,
    pub commit_oid: Option<String>,
}

impl BranchAnchor {
    // A deleted or AGit head is only a pull request ref.
    pub fn branch_name(&self) -> Option<&str> {
        (!is_pull_ref(&self.ref_name)).then_some(self.ref_name.as_str())
    }
}

pub(crate) fn is_pull_ref(name: &str) -> bool {
    name.strip_prefix(PULL_REF_PREFIX)
        .and_then(|rest| rest.strip_suffix(PULL_REF_SUFFIX))
        .is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequest {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: ChangeRequestState,
    pub draft: bool,
    pub author: String,
    pub source: BranchAnchor,
    pub target: BranchAnchor,
    pub from_fork: bool,
    pub maintainers_can_edit: Option<bool>,
    pub head_oid: String,
    pub base_oid: Option<String>,
    pub changed_files: Option<u64>,
    pub commit_count: Option<u32>,
    pub web_url: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub native_stack: Option<NativeStackMembership>,
    pub display: PullRequestDisplay,
}

impl ChangeRequest {
    pub fn anchors_to(&self, head_oid: &str) -> bool {
        self.head_oid == head_oid
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeStanding {
    pub change: ChangeRequest,
    pub labels: Vec<String>,
    pub reviewers: Vec<String>,
    pub merge_methods: Option<Vec<ProviderMergeMethod>>,
    pub auto_merge: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadPipeline {
    pub id: u64,
    pub sha: String,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeStackMembership {
    pub id: u64,
    pub number: u64,
    pub base_ref: Option<String>,
    pub base_oid: Option<String>,
    pub size: Option<u64>,
    pub position: Option<u64>,
}

// GitHub native Stacks preview; a Stack's embedded PR summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackPullRequestState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackPullRequestRef {
    pub number: u64,
    pub state: StackPullRequestState,
    pub draft: bool,
    pub head_ref: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeQueueStanding {
    NotRequired,
    Absent,
    ChecksPending,
    Conflicting,
    Queued { position: i64 },
    Merging,
    Merged { commit: String },
    MergedUnsettled { commit: String },
    MergedUnproven { commit: String, removal: Option<String> },
    MergedOutsideQueue { commit: String },
    Removed { reason: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderStack {
    pub number: u64,
    pub base_ref: String,
    pub open: bool,
    pub pull_requests: Vec<StackPullRequestRef>,
}

pub const MAX_NATIVE_STACK_PULL_REQUESTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChangeKind {
    Added,
    Modified,
    Removed,
    Renamed,
    Copied,
    TypeChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub mode_change: Option<shared_types::provider::ProviderModeChange>,
    pub kind: FileChangeKind,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: Option<bool>,
    pub patch: Option<String>,
    pub supplied_patch: Option<String>,
    pub blob_oid: Option<String>,
    pub patch_gap: Option<shared_types::provider::ProviderPatchGap>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffVersion {
    pub head_oid: String,
    pub base_oid: Option<String>,
    pub start_oid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSide {
    Original,
    Modified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentAnchor {
    pub path: String,
    pub side: DiffSide,
    pub line: Option<u64>,
    pub commit_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComment {
    pub id: String,
    pub author: String,
    pub body: String,
    pub created_at: Timestamp,
    pub anchor: Option<CommentAnchor>,
    pub issue_note: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    pub id: String,
    pub resolved: bool,
    pub anchor: Option<CommentAnchor>,
    pub comments: Vec<ReviewComment>,
    pub resolvable: bool,
    pub replyable: bool,
    pub viewer_authored: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
    Commented,
    Pending,
    Dismissed,
}

impl From<ReviewVerdict> for shared_types::provider::ProviderReviewState {
    fn from(verdict: ReviewVerdict) -> Self {
        match verdict {
            ReviewVerdict::Approved => Self::Approved,
            ReviewVerdict::ChangesRequested => Self::ChangesRequested,
            ReviewVerdict::Commented => Self::Commented,
            ReviewVerdict::Pending => Self::Pending,
            ReviewVerdict::Dismissed => Self::Dismissed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSummary {
    pub last_edited_at: Option<Timestamp>,
    pub id: String,
    pub node_id: Option<String>,
    pub author: String,
    pub verdict: ReviewVerdict,
    pub body: String,
    pub commit_oid: Option<String>,
    pub submitted_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalState {
    pub required: Option<u64>,
    pub granted: u64,
    pub approvers: Vec<Approval>,
    pub approved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub username: String,
    pub approved_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Queued,
    Running,
    Completed,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckConclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    ActionRequired,
    Neutral,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
    pub id: String,
    pub name: String,
    pub workflow: Option<String>,
    pub job_id: Option<String>,
    pub status: CheckStatus,
    pub conclusion: Option<CheckConclusion>,
    pub head_oid: String,
    pub web_url: Option<String>,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub run_id: Option<String>,
    pub run_number: Option<u64>,
    pub attempt: Option<u32>,
    pub failure_excerpt: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryPermissions {
    pub read: bool,
    pub write: bool,
    pub review: bool,
    pub administer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySummary {
    pub remote_id: RemoteRepositoryId,
    pub full_path: String,
    pub default_branch: Option<String>,
    pub is_fork: bool,
    pub upstream: Option<RemoteRepositoryId>,
    pub upstream_full_path: Option<String>,
    pub permissions: RepositoryPermissions,
    pub web_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRepositorySummary {
    pub summary: RepositorySummary,
    pub visibility: shared_types::forge_repository::ForgeVisibility,
    pub stars: u64,
    pub pushed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRepositoryListing {
    pub items: Vec<ForgeRepositorySummary>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome<T> {
    Confirmed(T),
    ConfirmedWithFault { value: T, fault: String },
    Uncertain { detail: String },
}

pub const UNCERTAIN_WRITE: &str =
    "the provider did not confirm the submission; check the change request before retrying";

impl<T> WriteOutcome<T> {
    pub fn uncertain() -> Self {
        Self::Uncertain { detail: UNCERTAIN_WRITE.to_owned() }
    }

    pub fn confirmed(value: T, fault: Option<String>) -> Self {
        match fault {
            Some(fault) => Self::ConfirmedWithFault { value, fault },
            None => Self::Confirmed(value),
        }
    }

    pub fn into_parts<U>(self) -> std::result::Result<(T, Option<String>), WriteOutcome<U>> {
        match self {
            Self::Confirmed(value) => Ok((value, None)),
            Self::ConfirmedWithFault { value, fault } => Ok((value, Some(fault))),
            Self::Uncertain { detail } => Err(WriteOutcome::Uncertain { detail }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDraft {
    pub body: String,
    pub verdict: ReviewVerdict,
    pub commit_oid: Option<String>,
    pub comments: Vec<DraftComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftComment {
    pub path: String,
    pub side: DiffSide,
    pub start_line: Option<u64>,
    pub line: u64,
    pub body: String,
}

pub const MAX_DRAFT_COMMENTS: usize = 250;
pub const MAX_DRAFT_BODY_BYTES: usize = 65_536;

const EMPTY_DRAFT: &str = "a review submission needs a body or at least one comment";
const OVERSIZED_DRAFT: &str = "the review draft exceeds the provider submission limits";

impl ReviewDraft {
    pub fn validated(self) -> Result<Self> {
        if self.body.is_empty()
            && self.comments.is_empty()
            && self.verdict != ReviewVerdict::Approved
        {
            return Err(Error::Validation { reason: EMPTY_DRAFT.to_owned() });
        }
        let oversized = self.body.len() > MAX_DRAFT_BODY_BYTES
            || self.comments.len() > MAX_DRAFT_COMMENTS
            || self.comments.iter().any(|comment| comment.body.len() > MAX_DRAFT_BODY_BYTES);
        if oversized {
            return Err(Error::Validation { reason: OVERSIZED_DRAFT.to_owned() });
        }
        Ok(self)
    }
}

pub const MAX_JOB_LOG_BODY_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_JOB_LOG_SEARCH_QUERY_BYTES: usize = 256;
pub const MAX_JOB_LOG_SEARCH_HITS: usize = 200;
pub const MAX_FAILURE_EXCERPT_CHARS: usize = 400;
pub const FAILURE_EXCERPT_SEPARATOR: &str = " ";

const OVERSIZED_SEARCH_QUERY: &str = "the job log search query exceeds its size limit";
const ANSI_ESCAPE: char = '\u{1b}';
const SPACE: char = ' ';
const NEWLINE: char = '\n';
const TAB: char = '\t';
const CARRIAGE_RETURN: char = '\r';
const MARKER_CLOSE: char = ']';
const MARKER_HASHES: &str = "##";
const MARKER_OPEN: char = '[';
const MARKERS: [(&str, JobLogMarker); 7] = [
    ("group", JobLogMarker::Group),
    ("endgroup", JobLogMarker::EndGroup),
    ("error", JobLogMarker::Error),
    ("warning", JobLogMarker::Warning),
    ("command", JobLogMarker::Command),
    ("debug", JobLogMarker::Debug),
    ("notice", JobLogMarker::Notice),
];
const BYTE_ORDER_MARK: char = '\u{feff}';
const CSI_FINAL_LOW: u8 = 0x40;
const CSI_FINAL_HIGH: u8 = 0x7e;
const CSI_INTRODUCER: char = '[';
const OSC_INTRODUCER: char = ']';
const DCS_INTRODUCER: char = 'P';
const SGR_FINAL: char = 'm';
const SGR_PARAMETER_SEPARATORS: [char; 2] = [';', ':'];
const MAX_SGR_PARAMETER_CHARS: usize = 64;
const MAX_STRING_SEQUENCE_CHARS: usize = 4096;
const C1_CONTROL_LOW: u32 = 0x80;
const C1_CONTROL_HIGH: u32 = 0x9f;
const DELETE_CONTROL: char = '\u{7f}';
const OSC_BEL_TERMINATOR: char = '\u{7}';
const OSC_ST_TERMINATOR: char = '\\';
const MAX_UTF8_CONTINUATION_BYTES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLogLine {
    pub number: u64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobLogSearchHit {
    pub line: u64,
    pub column: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLog {
    pub check_id: String,
    pub lines: Vec<JobLogLine>,
    pub truncated: bool,
    pub byte_length: u64,
    pub ansi_stripped: bool,
    pub search_hits: Vec<JobLogSearchHit>,
    pub search_hits_truncated: bool,
}

fn truncate_to_cap(bytes: Vec<u8>, cap: usize) -> (Vec<u8>, bool) {
    if bytes.len() <= cap {
        return (bytes, false);
    }
    let mut truncated = bytes;
    truncated.truncate(cap);
    let tail_start = truncated.len().saturating_sub(MAX_UTF8_CONTINUATION_BYTES);
    for start in tail_start..truncated.len() {
        if let Err(error) = std::str::from_utf8(&truncated[start..])
            && error.valid_up_to() == 0
            && error.error_len().is_none()
        {
            truncated.truncate(start);
            break;
        }
    }
    (truncated, true)
}

fn is_stripped_control(character: char) -> bool {
    let code = character as u32;
    is_bidi_control(character)
        || character == DELETE_CONTROL
        || (code < SPACE as u32 && character != NEWLINE && character != TAB)
        || (C1_CONTROL_LOW..=C1_CONTROL_HIGH).contains(&code)
}

fn read_control_sequence(
    characters: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Option<(String, char)> {
    let mut parameters = String::new();
    while let Some(next) = characters.next_if(|next| *next != NEWLINE) {
        if (CSI_FINAL_LOW as u32..=CSI_FINAL_HIGH as u32).contains(&(next as u32)) {
            return Some((parameters, next));
        }
        if parameters.len() <= MAX_SGR_PARAMETER_CHARS {
            parameters.push(next);
        }
    }
    None
}

fn skip_string_sequence(characters: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    let mut consumed = 0;
    while consumed < MAX_STRING_SEQUENCE_CHARS {
        let Some(next) = characters.next_if(|next| *next != NEWLINE) else {
            return;
        };
        consumed += 1;
        if next == OSC_BEL_TERMINATOR
            || (next == ANSI_ESCAPE && characters.next_if_eq(&OSC_ST_TERMINATOR).is_some())
        {
            return;
        }
    }
}

fn is_sgr_parameters(parameters: &str) -> bool {
    parameters.len() <= MAX_SGR_PARAMETER_CHARS
        && parameters.chars().all(|character| {
            character.is_ascii_digit() || SGR_PARAMETER_SEPARATORS.contains(&character)
        })
}

pub fn split_job_log_timestamp(line: &str) -> (Option<&str>, &str) {
    line.split_once(SPACE)
        .filter(|(token, _)| chrono::DateTime::parse_from_rfc3339(token).is_ok())
        .map_or((None, line), |(token, rest)| (Some(token), rest))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum JobLogMarker {
    Group,
    EndGroup,
    Error,
    Warning,
    Command,
    Debug,
    Notice,
}

pub fn split_job_log_marker(body: &str) -> (Option<JobLogMarker>, &str) {
    let trimmed = body.trim_start();
    let (hashed, candidate) =
        trimmed.strip_prefix(MARKER_HASHES).map_or((false, trimmed), |rest| (true, rest));
    let named = marker_parts(candidate);
    for (name, marker) in MARKERS {
        if let Some((found, rest)) = named
            && found == name
            && (hashed || marker == JobLogMarker::Command)
        {
            return (Some(marker), rest.trim_start());
        }
    }
    (None, body)
}

fn marker_parts(body: &str) -> Option<(&str, &str)> {
    body.strip_prefix(MARKER_OPEN).and_then(|inner| inner.split_once(MARKER_CLOSE))
}

fn overwrite_prefix_len(line: &str) -> usize {
    let (_, body) = split_job_log_timestamp(line);
    let rest =
        body.strip_prefix(MARKER_HASHES).and_then(marker_parts).map_or(body, |(_, rest)| rest);
    line.len() - rest.len()
}

fn strip_ansi_escapes(raw: &str) -> (String, bool) {
    let mut kept = String::with_capacity(raw.len());
    let mut present = false;
    let mut overwrite_end: Option<usize> = None;
    let mut characters = raw.chars().peekable();
    while let Some(character) = characters.next() {
        if character != ANSI_ESCAPE {
            if character == CARRIAGE_RETURN {
                present = true;
                if characters.peek() != Some(&NEWLINE) {
                    overwrite_end = Some(kept.len());
                }
            } else if is_stripped_control(character) {
                present = true;
            } else {
                if character == NEWLINE {
                    overwrite_end = None;
                }
                if let Some(end) = overwrite_end.take() {
                    let line_start =
                        kept.rfind(NEWLINE).map_or(0, |index| index + NEWLINE.len_utf8());
                    let kept_prefix = overwrite_prefix_len(&kept[line_start..end]);
                    kept.drain(line_start + kept_prefix..end);
                }
                kept.push(character);
            }
            continue;
        }
        match characters.peek().copied() {
            Some(CSI_INTRODUCER) => {
                characters.next();
                match read_control_sequence(&mut characters) {
                    Some((parameters, SGR_FINAL)) if is_sgr_parameters(&parameters) => {
                        kept.push(ANSI_ESCAPE);
                        kept.push(CSI_INTRODUCER);
                        kept.push_str(&parameters);
                        kept.push(SGR_FINAL);
                    }
                    _ => present = true,
                }
            }
            Some(OSC_INTRODUCER | DCS_INTRODUCER) => {
                characters.next();
                skip_string_sequence(&mut characters);
                present = true;
            }
            Some(NEWLINE) | None => present = true,
            Some(_) => {
                characters.next();
                present = true;
            }
        }
    }
    (kept, present)
}

fn split_lines(text: &str) -> Vec<JobLogLine> {
    text.lines()
        .enumerate()
        .map(|(index, line)| JobLogLine { number: index as u64 + 1, text: line.to_owned() })
        .collect()
}

pub fn visible_text(line: &str) -> String {
    let mut visible = String::with_capacity(line.len());
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character == ANSI_ESCAPE {
            for next in characters.by_ref() {
                if next == SGR_FINAL {
                    break;
                }
            }
        } else {
            visible.push(character);
        }
    }
    visible
}

pub fn failure_excerpt(raw: &str) -> Option<String> {
    let (stripped, _) = strip_ansi_escapes(raw);
    let visible = visible_text(&stripped);
    let collapsed = visible.split_whitespace().collect::<Vec<_>>().join(FAILURE_EXCERPT_SEPARATOR);
    let bounded: String = collapsed.chars().take(MAX_FAILURE_EXCERPT_CHARS).collect();
    let trimmed = bounded.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn search_body(line: &str) -> &str {
    let (_, body) = split_job_log_timestamp(line.trim_start_matches(BYTE_ORDER_MARK));
    match split_job_log_marker(body) {
        (Some(JobLogMarker::EndGroup), _) => "",
        (_, body) => body,
    }
}

fn search_bounded(
    lines: &[JobLogLine],
    query: &str,
    max_hits: usize,
) -> (Vec<JobLogSearchHit>, bool) {
    let needle = query.to_ascii_lowercase();
    let mut hits = Vec::new();
    let mut truncated = false;
    'lines: for line in lines {
        let haystack = visible_text(search_body(&line.text)).to_ascii_lowercase();
        let mut start = 0usize;
        while let Some(offset) = haystack[start..].find(&needle) {
            let column = start + offset;
            if hits.len() >= max_hits {
                truncated = true;
                break 'lines;
            }
            hits.push(JobLogSearchHit { line: line.number, column: column as u64 + 1 });
            start = column + needle.len().max(1);
            if start >= haystack.len() {
                break;
            }
        }
    }
    (hits, truncated)
}

impl JobLog {
    pub fn build(check_id: String, raw_bytes: Vec<u8>, query: Option<&str>) -> Result<Self> {
        if let Some(query) = query
            && (query.is_empty() || query.len() > MAX_JOB_LOG_SEARCH_QUERY_BYTES)
        {
            return Err(Error::Validation { reason: OVERSIZED_SEARCH_QUERY.to_owned() });
        }
        let byte_length = raw_bytes.len() as u64;
        let (bounded, truncated) = truncate_to_cap(raw_bytes, MAX_JOB_LOG_BODY_BYTES);
        let text = String::from_utf8_lossy(&bounded).into_owned();
        let (stripped, ansi_stripped) = strip_ansi_escapes(&text);
        let lines = split_lines(&stripped);
        let (search_hits, search_hits_truncated) = match query {
            Some(query) => search_bounded(&lines, query, MAX_JOB_LOG_SEARCH_HITS),
            None => (Vec::new(), false),
        };
        Ok(Self {
            check_id,
            lines,
            truncated,
            byte_length,
            ansi_stripped,
            search_hits,
            search_hits_truncated,
        })
    }
}

pub fn web_url_within(
    raw: &str,
    origin: &InstanceOrigin,
    field: &str,
    resource_path: &[&str],
) -> Result<String> {
    let url = reqwest::Url::parse(raw).map_err(|_| crate::wire::rejected(field))?;
    let expected = origin.resolve(resource_path, &[]).map_err(|_| crate::wire::rejected(field))?;
    if !origin.contains(&url) || url.path() != expected.path() {
        return Err(crate::wire::rejected(field));
    }
    Ok(url.to_string())
}
