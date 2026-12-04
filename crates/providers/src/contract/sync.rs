use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::pull_request_change_size::ChangeSizeStatus;

use crate::contract::{
    cursor_history::advance_cursor_history,
    identity::{AccountScope, RemoteRepositoryId},
    time::Timestamp,
};
use crate::transport::pagination::RateLimit;
use crate::wire::invalid;

pub const MAX_SYNC_LABELS: usize = 100;
pub const MAX_LABEL_BYTES: usize = 256;
pub const MAX_LABELS_SERIALIZED_BYTES: usize = 16_384;
pub const MAX_TITLE_BYTES: usize = 4_096;
pub const MAX_SYNC_CURSOR_BYTES: usize = 2_048;
pub const MAX_PULL_REQUESTS_PER_PAGE: usize = 100;
pub const MAX_SYNC_CURSOR_HISTORY: usize = 500;
pub const MAX_SYNC_REVIEWERS: usize = 100;
pub const MAX_REVIEWER_LOGIN_BYTES: usize = 256;
const MAX_FULL_DATABASE_ID_DIGITS: usize = 19;
const TITLE_CONTROL_REPLACEMENT: char = ' ';

const INVALID_FULL_DATABASE_ID: &str = "pull request fullDatabaseId is invalid";
const INVALID_PR_NUMBER: &str = "pull request number is invalid";
const INVALID_LABEL: &str = "pull request label is invalid";
const INVALID_LABELS: &str = "pull request labels are invalid";
const INVALID_REVIEWER: &str = "pull request reviewer is invalid";
const INVALID_REVIEWERS: &str = "pull request reviewers are invalid";
const INVALID_CURSOR: &str = "pull request sync cursor is invalid";
const REPEATED_CURSOR: &str = "pagination cursor repeated the provider page";
const CURSOR_HISTORY_LIMIT: &str = "pagination cursor history exceeded its page bound";
const CURSOR_SCOPE_MISMATCH: &str = "pull request sync cursor does not match the current account";
const CURSOR_REPOSITORY_MISMATCH: &str =
    "pull request sync cursor does not match the current repository";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FullDatabaseId(i64);

impl FullDatabaseId {
    pub fn parse(value: &Value) -> Result<Self> {
        let parsed = match value {
            Value::Number(number) => {
                number.as_i64().ok_or_else(|| invalid(INVALID_FULL_DATABASE_ID))?
            }
            Value::String(raw) => return Self::parse_decimal(raw),
            _ => return Err(invalid(INVALID_FULL_DATABASE_ID)),
        };
        if parsed <= 0 {
            return Err(invalid(INVALID_FULL_DATABASE_ID));
        }
        Ok(Self(parsed))
    }

    pub fn parse_decimal(raw: &str) -> Result<Self> {
        let acceptable = !raw.is_empty()
            && raw.len() <= MAX_FULL_DATABASE_ID_DIGITS
            && raw.bytes().all(|byte| byte.is_ascii_digit());
        if !acceptable {
            return Err(invalid(INVALID_FULL_DATABASE_ID));
        }
        let parsed = raw.parse::<i64>().map_err(|_| invalid(INVALID_FULL_DATABASE_ID))?;
        if parsed.to_string() != raw || parsed <= 0 {
            return Err(invalid(INVALID_FULL_DATABASE_ID));
        }
        Ok(Self(parsed))
    }

    pub fn as_i64(&self) -> i64 {
        self.0
    }

    pub fn to_canonical_decimal(&self) -> String {
        self.0.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestSyncState {
    Open,
    Merged,
    Closed,
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PullRequestReviewerKind {
    User,
    Team,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PullRequestReviewerState {
    Requested,
    Pending,
    Commented,
    Approved,
    ChangesRequested,
    Dismissed,
}

impl From<PullRequestReviewerState> for shared_types::PullRequestReviewerDisplayState {
    fn from(state: PullRequestReviewerState) -> Self {
        match state {
            PullRequestReviewerState::Requested => Self::Requested,
            PullRequestReviewerState::Pending => Self::Pending,
            PullRequestReviewerState::Commented => Self::Commented,
            PullRequestReviewerState::Approved => Self::Approved,
            PullRequestReviewerState::ChangesRequested => Self::ChangesRequested,
            PullRequestReviewerState::Dismissed => Self::Dismissed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PullRequestReviewer {
    pub kind: PullRequestReviewerKind,
    pub login: String,
    pub state: PullRequestReviewerState,
}

impl PullRequestReviewer {
    pub fn new(
        kind: PullRequestReviewerKind,
        raw_login: &str,
        state: PullRequestReviewerState,
    ) -> Result<Self> {
        let acceptable = !raw_login.is_empty()
            && raw_login.len() <= MAX_REVIEWER_LOGIN_BYTES
            && !raw_login.chars().any(char::is_control)
            && !raw_login.contains('/')
            && !raw_login.contains('\\')
            && !raw_login.contains(':')
            && !raw_login.contains("..");
        if !acceptable {
            return Err(invalid(INVALID_REVIEWER));
        }
        Ok(Self { kind, login: raw_login.to_owned(), state })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PullRequestLabel(String);

impl PullRequestLabel {
    pub fn new(raw: &str) -> Result<Self> {
        if raw.is_empty() || raw.len() > MAX_LABEL_BYTES || raw.chars().any(char::is_control) {
            return Err(invalid(INVALID_LABEL));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn checked_pr_number(raw: u64) -> Result<u32> {
    if raw == 0 || raw > i32::MAX as u64 {
        return Err(invalid(INVALID_PR_NUMBER));
    }
    Ok(raw as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    EmptyTitle,
    OversizedTitle,
    Label,
    Reviewer,
    Number,
    DatabaseId,
    Text,
    DuplicateId,
}

pub fn bounded_title(raw: &str) -> std::result::Result<String, SkipReason> {
    let normalised: String = raw
        .chars()
        .map(|ch| if ch.is_control() { TITLE_CONTROL_REPLACEMENT } else { ch })
        .collect();
    let trimmed = normalised.trim();
    if trimmed.is_empty() {
        return Err(SkipReason::EmptyTitle);
    }
    if trimmed.len() > MAX_TITLE_BYTES {
        return Err(SkipReason::OversizedTitle);
    }
    Ok(trimmed.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedPullRequest {
    pub number: Option<u32>,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedPullRequest {
    Synced(Box<PullRequestSyncItem>),
    Skipped(SkippedPullRequest),
}

#[derive(Debug)]
pub enum ParseFailure {
    Fatal(Error),
    Skip(SkippedPullRequest),
}

impl From<Error> for ParseFailure {
    fn from(error: Error) -> Self {
        Self::Fatal(error)
    }
}

pub fn skippable<T>(
    result: Result<T>,
    number: Option<u32>,
    reason: SkipReason,
) -> std::result::Result<T, ParseFailure> {
    result.map_err(|_| ParseFailure::Skip(SkippedPullRequest { number, reason }))
}

pub fn resolve_parsed(
    parsed: std::result::Result<PullRequestSyncItem, ParseFailure>,
) -> Result<ParsedPullRequest> {
    match parsed {
        Ok(item) => Ok(ParsedPullRequest::Synced(Box::new(item))),
        Err(ParseFailure::Skip(skipped)) => Ok(ParsedPullRequest::Skipped(skipped)),
        Err(ParseFailure::Fatal(error)) => Err(error),
    }
}

pub(crate) type ParsedSyncPage =
    (Vec<PullRequestSyncItem>, Vec<SkippedPullRequest>, Option<PullRequestSyncCursor>);

pub fn split_parsed(
    parsed: Vec<ParsedPullRequest>,
) -> (Vec<PullRequestSyncItem>, Vec<SkippedPullRequest>) {
    let mut items = Vec::with_capacity(parsed.len());
    let mut skipped = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in parsed {
        match entry {
            ParsedPullRequest::Synced(item) if seen.insert(item.full_database_id.as_i64()) => {
                items.push(*item)
            }
            ParsedPullRequest::Synced(item) => skipped.push(SkippedPullRequest {
                number: Some(item.number),
                reason: SkipReason::DuplicateId,
            }),
            ParsedPullRequest::Skipped(entry) => skipped.push(entry),
        }
    }
    (items, skipped)
}

pub fn checked_labels(labels: Vec<PullRequestLabel>) -> Result<Vec<PullRequestLabel>> {
    if labels.len() > MAX_SYNC_LABELS {
        return Err(invalid(INVALID_LABELS));
    }
    let label_strs: Vec<&str> = labels.iter().map(|label| label.as_str()).collect();
    let encoded = serde_json::to_string(&label_strs).map_err(|_| invalid(INVALID_LABELS))?;
    if encoded.len() > MAX_LABELS_SERIALIZED_BYTES {
        return Err(invalid(INVALID_LABELS));
    }
    let mut seen = BTreeSet::new();
    for label in &labels {
        if !seen.insert(label.as_str()) {
            return Err(invalid(INVALID_LABELS));
        }
    }
    Ok(labels)
}

pub fn checked_reviewers(reviewers: Vec<PullRequestReviewer>) -> Result<Vec<PullRequestReviewer>> {
    if reviewers.len() > MAX_SYNC_REVIEWERS {
        return Err(invalid(INVALID_REVIEWERS));
    }
    let mut seen = BTreeSet::new();
    for reviewer in &reviewers {
        if !seen.insert((reviewer.kind, reviewer.login.as_str())) {
            return Err(invalid(INVALID_REVIEWERS));
        }
    }
    Ok(reviewers)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestSyncItem {
    pub full_database_id: FullDatabaseId,
    pub number: u32,
    pub title: String,
    pub state: PullRequestSyncState,
    pub head_oid: String,
    pub base_oid: Option<String>,
    pub author: Option<String>,
    pub review_decision: Option<PullRequestReviewDecision>,
    pub labels: Vec<PullRequestLabel>,
    pub reviewers: Option<Vec<PullRequestReviewer>>,
    pub facts: PullRequestSyncFacts,
    pub updated_at: Timestamp,
    pub display: shared_types::PullRequestDisplay,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestSyncFacts {
    pub created_at: Option<i64>,
    pub closed_at: Option<i64>,
    pub first_review_at: Option<i64>,
    pub review_rounds: Option<i64>,
    pub presence: shared_types::pull_request_fact_presence::PullRequestFactPresence,
    pub assignees: Option<Vec<String>>,
    pub ci_status: Option<String>,
    pub has_conflict: Option<bool>,
    pub conflict_target_oid: Option<String>,
    pub conflict_attempt_head_oid: Option<String>,
    pub conflict_retry_after: Option<i64>,
    pub conflict_attempts: u32,
    pub is_stacked: Option<bool>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub change_size_head_oid: Option<String>,
    pub change_size_base_oid: Option<String>,
    pub change_size_status: Option<ChangeSizeStatus>,
    pub changes_count: Option<i64>,
    pub changes_count_capped: bool,
    pub head_ref_name: Option<String>,
    pub base_ref_name: Option<String>,
}

// see NGG-226: bound to exact account scope and remote repository ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestSyncToken {
    scope: AccountScope,
    repository_id: RemoteRepositoryId,
    end_cursor: String,
    seen_cursors: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestSyncCursor {
    First { scope: AccountScope, repository_id: RemoteRepositoryId },
    Next(PullRequestSyncToken),
}

pub const OPEN_PASS_CHECKPOINT_PREFIX: &str = "o:";
pub const HISTORY_PASS_CHECKPOINT_PREFIX: &str = "h:";
pub const HISTORY_SYNC_PAGE_SIZE: usize = 50;
pub const SYNC_PAGE_SIZE_FLOOR: usize = 10;
pub const SYNC_PAGE_SIZE_DIVISOR: usize = 2;
pub(crate) const MAX_CACHED_PAGES: usize = 64;
pub(crate) const MAX_HEAVY_FETCH_AGE: std::time::Duration = std::time::Duration::from_secs(1800);
pub(crate) const MAX_CACHED_PAGE_AGE: std::time::Duration = std::time::Duration::from_secs(600);

#[derive(Debug)]
pub struct SyncPageBudget {
    cap: AtomicUsize,
}

impl SyncPageBudget {
    pub fn unbounded() -> Self {
        Self { cap: AtomicUsize::new(usize::MAX) }
    }

    pub(crate) fn cap(&self) -> usize {
        self.cap.load(Ordering::SeqCst)
    }

    pub fn degraded_to(&self) -> Option<usize> {
        Some(self.cap()).filter(|cap| *cap != usize::MAX)
    }

    pub(crate) fn lower_to(&self, size: usize) {
        self.cap.fetch_min(size, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestSyncPass {
    Open,
    History,
    Full,
}

impl PullRequestSyncPass {
    pub(crate) fn from_checkpoint(checkpoint: Option<&str>) -> (Self, Option<&str>) {
        let Some(value) = checkpoint else {
            return (Self::Full, None);
        };
        let (pass, rest) = if let Some(rest) = value.strip_prefix(OPEN_PASS_CHECKPOINT_PREFIX) {
            (Self::Open, rest)
        } else if let Some(rest) = value.strip_prefix(HISTORY_PASS_CHECKPOINT_PREFIX) {
            (Self::History, rest)
        } else {
            (Self::Full, value)
        };
        (pass, Some(rest).filter(|remote| !remote.is_empty()))
    }

    pub(crate) fn checkpoint_prefix(self) -> Option<&'static str> {
        match self {
            Self::Open => Some(OPEN_PASS_CHECKPOINT_PREFIX),
            Self::History => Some(HISTORY_PASS_CHECKPOINT_PREFIX),
            Self::Full => None,
        }
    }

    pub(crate) fn page_size(self) -> usize {
        match self {
            Self::Open | Self::Full => MAX_PULL_REQUESTS_PER_PAGE,
            Self::History => HISTORY_SYNC_PAGE_SIZE,
        }
    }
}

impl PullRequestSyncCursor {
    pub fn first(scope: &AccountScope, repository_id: &RemoteRepositoryId) -> Self {
        Self::First { scope: scope.clone(), repository_id: repository_id.clone() }
    }

    pub fn next(
        scope: &AccountScope,
        repository_id: &RemoteRepositoryId,
        end_cursor: &str,
    ) -> Result<Self> {
        let acceptable = !end_cursor.is_empty()
            && end_cursor.len() <= MAX_SYNC_CURSOR_BYTES
            && end_cursor.is_ascii()
            && !end_cursor.chars().any(char::is_control);
        if !acceptable {
            return Err(invalid(INVALID_CURSOR));
        }
        Ok(Self::Next(PullRequestSyncToken {
            scope: scope.clone(),
            repository_id: repository_id.clone(),
            end_cursor: end_cursor.to_owned(),
            seen_cursors: BTreeSet::from([end_cursor.to_owned()]),
        }))
    }

    pub(crate) fn next_page(
        &self,
        scope: &AccountScope,
        repository_id: &RemoteRepositoryId,
        end_cursor: &str,
    ) -> Result<Self> {
        let mut next = Self::next(scope, repository_id, end_cursor)?;
        let next_token = match &mut next {
            Self::Next(token) => token,
            Self::First { .. } => return Err(invalid(INVALID_CURSOR)),
        };
        next_token.seen_cursors = match self {
            Self::First { .. } => next_token.seen_cursors.clone(),
            Self::Next(token) => advance_cursor_history(
                &token.seen_cursors,
                end_cursor,
                MAX_SYNC_CURSOR_HISTORY,
                REPEATED_CURSOR,
                CURSOR_HISTORY_LIMIT,
            )?,
        };
        Ok(next)
    }

    pub(crate) fn end_cursor(&self) -> Option<&str> {
        match self {
            Self::First { .. } => None,
            Self::Next(token) => Some(&token.end_cursor),
        }
    }

    // see NGG-226: public read-only checkpoint accessor for durable sync state.
    pub fn checkpoint(&self) -> Option<&str> {
        self.end_cursor()
    }

    pub fn verify(&self, scope: &AccountScope, repository_id: &RemoteRepositoryId) -> Result<()> {
        let (bound_scope, bound_repository_id) = match self {
            Self::First { scope, repository_id } => (scope, repository_id),
            Self::Next(token) => (&token.scope, &token.repository_id),
        };
        if bound_scope != scope {
            return Err(invalid(CURSOR_SCOPE_MISMATCH));
        }
        if bound_repository_id != repository_id {
            return Err(invalid(CURSOR_REPOSITORY_MISMATCH));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestSyncPage {
    pub items: Vec<PullRequestSyncItem>,
    pub skipped: Vec<SkippedPullRequest>,
    pub next: Option<PullRequestSyncCursor>,
    pub rate_limit: RateLimit,
}
