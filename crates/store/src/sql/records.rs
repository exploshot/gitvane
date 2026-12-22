use shared_errors::{Error, Result};

use crate::sql::limits::{
    MAX_LABEL_BYTES, MAX_PULL_REQUEST_LABELS, MAX_PULL_REQUEST_REVIEWERS,
    MAX_SERIALIZED_LABELS_JSON_BYTES,
};
use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, DiffSide, LocalDirectoryPath, OutboxState,
    ProviderHost, PullRequestReviewDecision, PullRequestReviewerKind, PullRequestReviewerState,
    PullRequestState, RecordId, RepoRelativePath, ReviewDraftVerdict, StoredDeployment,
    StoredProviderKind, WorktreePresence,
};

use shared_types::LocalPullRequestRecord;
use shared_types::PullRequestDisplay;
use shared_types::pull_request_change_size::ChangeSizeStatus;

pub const MAX_TEXT_FIELD_BYTES: usize = shared_types::PR_QUERY_MAX_TEXT_BYTES;
pub const MAX_BODY_BYTES: usize = 65_536;
pub const MIN_LINE_NUMBER: i32 = 1;

const EMPTY_FIELD: &str = "field must not be empty";
const OVERSIZED_FIELD: &str = "field exceeds its stored budget";
const CONTROL_CHARACTER: &str = "field must not contain control characters";
const INVERTED_LINE_RANGE: &str = "comment line range must not be inverted";
const NEGATIVE_LINE: &str = "comment line numbers must be positive";
const FOREIGN_DRAFT_COMMENT: &str = "draft comment does not belong to the draft it is saved with";
const NEGATIVE_PROVIDER_TIMESTAMP: &str = "provider updated timestamp must not be negative";
const NEGATIVE_LINK_UPDATED_AT: &str = "repository provider link updated_at must not be negative";
const EMPTY_LABEL: &str = "pull request label must not be empty";
const OVERSIZED_LABEL: &str = "pull request label exceeds byte limit";
const CONTROL_IN_LABEL: &str = "pull request label must not contain control characters";
const DUPLICATE_LABEL: &str = "pull request label list contains duplicate";
const TOO_MANY_LABELS: &str = "pull request label count exceeds limit";
const OVERSIZED_LABELS_JSON: &str = "serialized labels json exceeds byte limit";
const MALFORMED_LABELS_JSON: &str = "serialized labels json is invalid";
const PATH_LIKE_LOGIN: &str = "provider login must not look like a path";
const DUPLICATE_REVIEWER: &str = "pull request reviewer set contains duplicate";
const TOO_MANY_REVIEWERS: &str = "pull request reviewer count exceeds limit";
const LOGIN_FORBIDDEN: [char; 3] = ['/', '\\', ':'];
const HTTPS_SCHEME: &str = "https";
const MAX_PROVIDER_ORIGIN_BYTES: usize = 512;
const MAX_PROVIDER_BASE_PATH_SEGMENTS: usize = 8;
const INVALID_PROVIDER_ORIGIN: &str = "provider account origin is not canonical for its host";
const MAX_PULL_REQUEST_DISPLAY_BYTES: usize = 524_288;
const MAX_AVATAR_URL_BYTES: usize = 2_048;
const LABEL_COLOR_BYTES: usize = 7;
const INVALID_PULL_REQUEST_DISPLAY: &str = "pull request display payload is invalid";

pub(crate) fn serialize_pull_request_display(display: &PullRequestDisplay) -> Result<String> {
    validate_pull_request_display(display)?;
    let raw = serde_json::to_string(display).map_err(|error| Error::Validation {
        reason: format!("{INVALID_PULL_REQUEST_DISPLAY}: {error}"),
    })?;
    if raw.len() > MAX_PULL_REQUEST_DISPLAY_BYTES {
        return Err(Error::Validation { reason: INVALID_PULL_REQUEST_DISPLAY.to_owned() });
    }
    Ok(raw)
}

pub(crate) fn deserialize_pull_request_display(raw: &str) -> Result<PullRequestDisplay> {
    if raw.len() > MAX_PULL_REQUEST_DISPLAY_BYTES {
        return Err(Error::Validation { reason: INVALID_PULL_REQUEST_DISPLAY.to_owned() });
    }
    let display = serde_json::from_str(raw).map_err(|error| Error::Validation {
        reason: format!("{INVALID_PULL_REQUEST_DISPLAY}: {error}"),
    })?;
    validate_pull_request_display(&display)?;
    Ok(display)
}

fn validate_pull_request_display(display: &PullRequestDisplay) -> Result<()> {
    for text in [
        display.head_branch.as_deref(),
        display.base_branch.as_deref(),
        display.ci_rollup.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        validate_text_field(text, MAX_TEXT_FIELD_BYTES)?;
    }
    if let Some(description) = &display.description {
        validate_body_field(description)?;
    }
    for count in [
        display.ci_success_count,
        display.ci_failure_count,
        display.ci_cancelled_count,
        display.ci_pending_count,
        display.comment_count,
        display.additions,
        display.deletions,
        display.changed_file_count,
        display.stack_position,
        display.stack_size,
        display.created_at,
    ]
    .into_iter()
    .flatten()
    {
        if count < 0 {
            return Err(Error::Validation { reason: INVALID_PULL_REQUEST_DISPLAY.to_owned() });
        }
    }
    validate_avatar_url(display.author_avatar_url.as_deref())?;
    for actors in [&display.reviewers, &display.assignees].into_iter().flatten() {
        validate_actor_displays(actors)?;
    }
    if let Some(stack_name) = &display.stack_name {
        validate_text_field(stack_name, MAX_TEXT_FIELD_BYTES)?;
    }
    if let Some(labels) = &display.labels {
        if labels.len() > MAX_PULL_REQUEST_LABELS {
            return Err(Error::Validation { reason: INVALID_PULL_REQUEST_DISPLAY.to_owned() });
        }
        for label in labels {
            validate_text_field(&label.name, MAX_LABEL_BYTES)?;
            if let Some(color) = &label.color
                && (color.len() != LABEL_COLOR_BYTES
                    || !color.starts_with('#')
                    || !color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()))
            {
                return Err(Error::Validation { reason: INVALID_PULL_REQUEST_DISPLAY.to_owned() });
            }
        }
    }
    Ok(())
}

fn validate_actor_displays(actors: &[shared_types::PullRequestReviewerDisplay]) -> Result<()> {
    if actors.len() > MAX_PULL_REQUEST_REVIEWERS {
        return Err(Error::Validation { reason: INVALID_PULL_REQUEST_DISPLAY.to_owned() });
    }
    for actor in actors {
        validate_login(&actor.login)?;
        validate_avatar_url(actor.avatar_url.as_deref())?;
    }
    Ok(())
}

fn validate_avatar_url(avatar_url: Option<&str>) -> Result<()> {
    let Some(avatar_url) = avatar_url else {
        return Ok(());
    };
    validate_text_field(avatar_url, MAX_AVATAR_URL_BYTES)?;
    match url::Url::parse(avatar_url) {
        Ok(parsed) if matches!(parsed.scheme(), "https" | "http") => Ok(()),
        _ => Err(Error::Validation { reason: INVALID_PULL_REQUEST_DISPLAY.to_owned() }),
    }
}

pub(crate) fn validate_provider_origin(host: &ProviderHost, origin: &str) -> Result<()> {
    validate_text_field(origin, MAX_PROVIDER_ORIGIN_BYTES)?;
    let parsed = url::Url::parse(origin)
        .map_err(|_| Error::Validation { reason: INVALID_PROVIDER_ORIGIN.to_string() })?;
    let parsed_host = parsed
        .host_str()
        .ok_or_else(|| Error::Validation { reason: INVALID_PROVIDER_ORIGIN.to_string() })?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| Error::Validation { reason: INVALID_PROVIDER_ORIGIN.to_string() })?;
    let base_path = parsed.path().trim_end_matches('/');
    let segments: Vec<&str> = base_path.split('/').skip(1).collect();
    let canonical = format!("{HTTPS_SCHEME}://{parsed_host}:{port}{base_path}");
    if parsed.scheme() != HTTPS_SCHEME
        || parsed_host != host.as_str()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || base_path.contains('%')
        || segments.len() > MAX_PROVIDER_BASE_PATH_SEGMENTS
        || segments.iter().any(|segment| segment.is_empty())
        || origin != canonical
    {
        return Err(Error::Validation { reason: INVALID_PROVIDER_ORIGIN.to_string() });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RepositoryRecord {
    pub id: RecordId,
    pub canonical_git_dir: LocalDirectoryPath,
    pub display_name: String,
    pub last_opened_at: i64,
    pub pinned_rank: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPullRequestProjectionRecord {
    pub record: LocalPullRequestRecord,
    pub projected_at: i64,
    pub generation: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorktreeRecord {
    pub id: RecordId,
    pub repository_id: RecordId,
    pub last_known_path: LocalDirectoryPath,
    pub last_seen_at: i64,
    pub presence: WorktreePresence,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProviderAccountRecord {
    pub id: RecordId,
    pub provider_kind: StoredProviderKind,
    pub deployment: StoredDeployment,
    pub host: ProviderHost,
    pub origin: String,
    pub remote_account_id: String,
    pub credential_reference: CredentialReference,
    pub login: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProviderRepositoryRecord {
    pub id: RecordId,
    pub provider_account_id: RecordId,
    pub remote_repository_id: String,
    pub display_name: String,
    pub full_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProviderRepositoryHistoryRecord {
    pub repository: ProviderRepositoryRecord,
    pub superseded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRepositoryListing {
    pub repositories: Vec<ProviderRepositoryRecord>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RepositoryProviderLinkRecord {
    pub id: RecordId,
    pub local_repository_id: RecordId,
    pub provider_repository_id: RecordId,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryProviderLinkOutcome {
    Linked(RepositoryProviderLinkRecord),
    AlreadyLinkedElsewhere(RepositoryProviderLinkRecord),
    ProviderRepositoryAlreadyLinked(RepositoryProviderLinkRecord),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRecord {
    pub id: RecordId,
    pub provider_repository_id: RecordId,
    pub remote_pull_request_id: String,
    pub number: i32,
    pub title: String,
    pub state: PullRequestState,
    pub head_oid: CommitOid,
    pub fetched_at: i64,
    pub base_oid: Option<CommitOid>,
    pub author: Option<String>,
    pub labels: Option<Vec<String>>,
    pub review_decision: Option<PullRequestReviewDecision>,
    pub provider_updated_at: Option<i64>,
    pub facts: PullRequestFacts,
    pub display: shared_types::PullRequestDisplay,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestFacts {
    pub created_at: Option<i64>,
    pub closed_at: Option<i64>,
    pub first_review_at: Option<i64>,
    pub review_rounds: Option<i64>,
    pub presence: shared_types::pull_request_fact_presence::PullRequestFactPresence,
    pub assignees: Option<Vec<String>>,
    pub ci_status: Option<String>,
    pub has_conflict: Option<bool>,
    pub conflict_target_oid: Option<CommitOid>,
    pub conflict_attempt_head_oid: Option<CommitOid>,
    pub conflict_retry_after: Option<i64>,
    pub conflict_attempts: u32,
    pub is_stacked: Option<bool>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub change_size_head_oid: Option<CommitOid>,
    pub change_size_base_oid: Option<CommitOid>,
    pub change_size_status: Option<ChangeSizeStatus>,
    pub changes_count: Option<i64>,
    pub head_ref_name: Option<String>,
    pub base_ref_name: Option<String>,
}

impl PullRequestRecord {
    pub fn shared_review_decision(&self) -> Option<shared_types::PrReviewDecision> {
        self.review_decision.map(|decision| match decision {
            PullRequestReviewDecision::Approved => shared_types::PrReviewDecision::Approved,
            PullRequestReviewDecision::ChangesRequested => {
                shared_types::PrReviewDecision::ChangesRequested
            }
            PullRequestReviewDecision::ReviewRequired => {
                shared_types::PrReviewDecision::ReviewRequired
            }
        })
    }

    pub fn mergeability(&self) -> Option<shared_types::PullRequestMergeability> {
        shared_types::PullRequestMergeability::from_conflict(self.facts.has_conflict)
            .or(self.display.mergeability)
    }
}

impl PullRequestFacts {
    pub fn has_pending_conflict(&self) -> bool {
        self.presence.has_conflict && self.has_conflict.is_none()
    }

    pub fn refresh_marker_at(&self, fetched_at: i64, head_oid: &CommitOid) -> Option<i64> {
        (self.has_refresh_evidence()
            && (!self.has_pending_conflict()
                || self.conflict_attempt_head_oid.as_ref() == Some(head_oid)))
        .then_some(fetched_at)
    }

    pub fn has_refresh_evidence(&self) -> bool {
        self.presence.any()
            || self.assignees.is_some()
            || self.ci_status.is_some()
            || self.has_conflict.is_some()
            || self.conflict_target_oid.is_some()
            || self.conflict_attempt_head_oid.is_some()
            || self.conflict_retry_after.is_some()
            || self.is_stacked.is_some()
            || self.additions.is_some()
            || self.deletions.is_some()
            || self.change_size_head_oid.is_some()
            || self.change_size_base_oid.is_some()
            || self.change_size_status.is_some()
            || self.changes_count.is_some()
            || self.head_ref_name.is_some()
            || self.base_ref_name.is_some()
    }

    pub fn validated(&self) -> Result<()> {
        if [self.created_at, self.closed_at, self.first_review_at]
            .into_iter()
            .flatten()
            .any(|timestamp| timestamp < 0)
            || self.review_rounds.is_some_and(|rounds| rounds < 0)
            || self.created_at.zip(self.closed_at).is_some_and(|(created, closed)| closed < created)
            || self
                .created_at
                .zip(self.first_review_at)
                .is_some_and(|(created, reviewed)| reviewed < created)
        {
            return Err(Error::Validation {
                reason: "pull request flow facts are inconsistent".to_owned(),
            });
        }
        if let Some(assignees) = &self.assignees {
            validate_labels(assignees)?;
            for login in assignees {
                validate_login(login)?;
            }
        }
        if let Some(status) = &self.ci_status {
            validate_text_field(status, MAX_TEXT_FIELD_BYTES)?;
        }
        for branch in [&self.head_ref_name, &self.base_ref_name].into_iter().flatten() {
            validate_text_field(branch, MAX_TEXT_FIELD_BYTES)?;
        }
        for size in [self.additions, self.deletions, self.changes_count].into_iter().flatten() {
            if size < 0 {
                return Err(Error::Validation {
                    reason: "pull request change size is negative".to_string(),
                });
            }
        }
        match self.change_size_status {
            Some(ChangeSizeStatus::Counted)
                if self.change_size_head_oid.is_none()
                    || self.additions.is_none()
                    || self.deletions.is_none() =>
            {
                return Err(Error::Validation {
                    reason: "counted pull request change size is incomplete".to_owned(),
                });
            }
            Some(ChangeSizeStatus::TooLarge)
                if self.change_size_head_oid.is_none()
                    || self.additions.is_some()
                    || self.deletions.is_some() =>
            {
                return Err(Error::Validation {
                    reason: "oversized pull request change size is inconsistent".to_owned(),
                });
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct PullRequestReviewer {
    pub login: String,
    pub kind: PullRequestReviewerKind,
    pub state: PullRequestReviewerState,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReviewDraftRecord {
    pub id: RecordId,
    pub pull_request_id: RecordId,
    pub local_repository_id: RecordId,
    pub worktree_id: Option<RecordId>,
    pub base_oid: CommitOid,
    pub head_oid: CommitOid,
    #[serde(with = "crate::sql::types::outbox_label")]
    pub state: OutboxState,
    pub verdict: ReviewDraftVerdict,
    pub body: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DraftCommentRecord {
    pub id: RecordId,
    pub review_draft_id: RecordId,
    pub path: RepoRelativePath,
    pub side: DiffSide,
    pub line_start: i32,
    pub line_end: i32,
    pub context_hash: String,
    pub body: String,
    pub anchor_head_oid: CommitOid,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredDraftComment {
    pub comment: DraftCommentRecord,
    pub anchor_state: AnchorState,
}

pub fn validate_text_field(value: &str, budget: usize) -> Result<()> {
    if value.is_empty() {
        return Err(Error::Validation { reason: EMPTY_FIELD.to_string() });
    }
    if value.len() > budget {
        return Err(Error::Validation {
            reason: format!("{OVERSIZED_FIELD}: {} exceeds {budget}", value.len()),
        });
    }
    if value.chars().any(char::is_control) {
        return Err(Error::Validation { reason: CONTROL_CHARACTER.to_string() });
    }
    Ok(())
}

pub fn validate_body_field(value: &str) -> Result<()> {
    if value.len() > MAX_BODY_BYTES {
        return Err(Error::Validation {
            reason: format!("{OVERSIZED_FIELD}: {} exceeds {MAX_BODY_BYTES}", value.len()),
        });
    }
    Ok(())
}

impl RepositoryRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.display_name, MAX_TEXT_FIELD_BYTES)
    }
}

impl ProviderAccountRecord {
    pub fn validated(&self) -> Result<()> {
        validate_provider_account_fields(
            &self.host,
            &self.origin,
            &self.remote_account_id,
            self.login.as_deref(),
        )
    }
}

pub(crate) fn validate_provider_account_fields(
    host: &ProviderHost,
    origin: &str,
    remote_account_id: &str,
    login: Option<&str>,
) -> Result<()> {
    validate_provider_origin(host, origin)?;
    validate_text_field(remote_account_id, MAX_TEXT_FIELD_BYTES)?;
    match login {
        Some(login) => validate_login(login),
        None => Ok(()),
    }
}

impl ProviderRepositoryRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.remote_repository_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.display_name, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.full_path, MAX_TEXT_FIELD_BYTES)
    }
}

pub(crate) fn validate_labels(labels: &[String]) -> Result<()> {
    if labels.len() > MAX_PULL_REQUEST_LABELS {
        return Err(Error::Validation {
            reason: format!(
                "{TOO_MANY_LABELS}: {} exceeds {MAX_PULL_REQUEST_LABELS}",
                labels.len()
            ),
        });
    }
    let mut seen = std::collections::HashSet::with_capacity(labels.len());
    for label in labels {
        if label.is_empty() {
            return Err(Error::Validation { reason: EMPTY_LABEL.to_string() });
        }
        if label.len() > MAX_LABEL_BYTES {
            return Err(Error::Validation {
                reason: format!("{OVERSIZED_LABEL}: {} exceeds {MAX_LABEL_BYTES}", label.len()),
            });
        }
        if label.chars().any(char::is_control) {
            return Err(Error::Validation { reason: CONTROL_IN_LABEL.to_string() });
        }
        if !seen.insert(label.as_str()) {
            return Err(Error::Validation { reason: format!("{DUPLICATE_LABEL}: {label}") });
        }
    }
    Ok(())
}

pub(crate) fn serialize_labels(labels: &[String]) -> Result<String> {
    validate_labels(labels)?;
    let serialized = serde_json::to_string(labels).map_err(|error| Error::Validation {
        reason: format!("{MALFORMED_LABELS_JSON}: {error}"),
    })?;
    if serialized.len() > MAX_SERIALIZED_LABELS_JSON_BYTES {
        return Err(Error::Validation {
            reason: format!(
                "{OVERSIZED_LABELS_JSON}: {} exceeds {MAX_SERIALIZED_LABELS_JSON_BYTES}",
                serialized.len()
            ),
        });
    }
    Ok(serialized)
}

pub(crate) fn deserialize_labels(raw: &str) -> Result<Vec<String>> {
    if raw.len() > MAX_SERIALIZED_LABELS_JSON_BYTES {
        return Err(Error::Validation {
            reason: format!(
                "{OVERSIZED_LABELS_JSON}: {} exceeds {MAX_SERIALIZED_LABELS_JSON_BYTES}",
                raw.len()
            ),
        });
    }
    let parsed: Vec<String> = serde_json::from_str(raw).map_err(|error| Error::Validation {
        reason: format!("{MALFORMED_LABELS_JSON}: {error}"),
    })?;
    validate_labels(&parsed)?;
    Ok(parsed)
}

pub(crate) fn validate_rich_pr_fields(
    author: &Option<String>,
    labels: &Option<Vec<String>>,
    provider_updated_at: Option<i64>,
) -> Result<()> {
    if let Some(author_text) = author {
        validate_text_field(author_text, MAX_TEXT_FIELD_BYTES)?;
    }
    if let Some(label_list) = labels {
        let _ = serialize_labels(label_list)?;
    }
    if let Some(ts) = provider_updated_at
        && ts < 0
    {
        return Err(Error::Validation { reason: format!("{NEGATIVE_PROVIDER_TIMESTAMP}: {ts}") });
    }
    Ok(())
}

impl RepositoryProviderLinkRecord {
    pub fn validated(&self) -> Result<()> {
        if self.updated_at < 0 {
            return Err(Error::Validation {
                reason: format!("{NEGATIVE_LINK_UPDATED_AT}: {}", self.updated_at),
            });
        }
        Ok(())
    }
}

impl PullRequestRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.remote_pull_request_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.title, MAX_TEXT_FIELD_BYTES)?;
        validate_rich_pr_fields(&self.author, &self.labels, self.provider_updated_at)?;
        self.facts.validated()?;
        validate_pull_request_display(&self.display)
    }
}

impl PullRequestReviewer {
    pub fn validated(&self) -> Result<()> {
        validate_login(&self.login)
    }
}

// see NGG-339: a login is provider-supplied text that a saved filter compares
// against pull_request_reviewer.reviewer_login, so both sides share one guard.
pub(crate) fn validate_login(login: &str) -> Result<()> {
    validate_text_field(login, MAX_TEXT_FIELD_BYTES)?;
    if login.chars().any(|character| LOGIN_FORBIDDEN.contains(&character)) {
        return Err(Error::Validation { reason: format!("{PATH_LIKE_LOGIN}: {login}") });
    }
    Ok(())
}

// see NGG-362: ASCII-only folding matches SQLite lower() in migration 16.
pub(crate) fn fold_login(login: &str) -> String {
    login.to_ascii_lowercase()
}

pub(crate) fn validate_reviewers(reviewers: &[PullRequestReviewer]) -> Result<()> {
    if reviewers.len() > MAX_PULL_REQUEST_REVIEWERS {
        return Err(Error::Validation {
            reason: format!(
                "{TOO_MANY_REVIEWERS}: {} exceeds {MAX_PULL_REQUEST_REVIEWERS}",
                reviewers.len()
            ),
        });
    }
    let mut seen = std::collections::HashSet::with_capacity(reviewers.len());
    for reviewer in reviewers {
        reviewer.validated()?;
        let folded = fold_login(&reviewer.login);
        if !seen.insert((reviewer.kind, folded.clone())) {
            return Err(Error::Validation {
                reason: format!("{DUPLICATE_REVIEWER}: {} {folded}", reviewer.kind),
            });
        }
    }
    Ok(())
}

impl ReviewDraftRecord {
    pub fn validated(&self) -> Result<()> {
        validate_body_field(&self.body)
    }
}

impl DraftCommentRecord {
    pub fn derived_anchor_state(&self, draft_head: &CommitOid) -> AnchorState {
        if &self.anchor_head_oid == draft_head { AnchorState::Fresh } else { AnchorState::Stale }
    }

    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.context_hash, MAX_TEXT_FIELD_BYTES)?;
        if self.line_start < MIN_LINE_NUMBER || self.line_end < MIN_LINE_NUMBER {
            return Err(Error::Validation { reason: NEGATIVE_LINE.to_string() });
        }
        if self.line_start > self.line_end {
            return Err(Error::Validation { reason: INVERTED_LINE_RANGE.to_string() });
        }
        validate_body_field(&self.body)
    }

    pub fn validated_for(&self, draft: &ReviewDraftRecord) -> Result<()> {
        if self.review_draft_id != draft.id {
            return Err(Error::Validation {
                reason: format!("{FOREIGN_DRAFT_COMMENT}: {}", self.review_draft_id),
            });
        }
        self.validated()
    }
}
