use shared_errors::{Error, Result};

use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, DiffSide, LocalDirectoryPath, PullRequestState,
    RecordId, RepoRelativePath, ReviewDraftState, ReviewDraftVerdict, StoredDeployment,
    StoredProviderKind, WorktreePresence,
};

pub const MAX_TEXT_FIELD_BYTES: usize = 4_096;
pub const MAX_BODY_BYTES: usize = 65_536;
pub const MIN_LINE_NUMBER: i32 = 1;

const EMPTY_FIELD: &str = "field must not be empty";
const OVERSIZED_FIELD: &str = "field exceeds its stored budget";
const CONTROL_CHARACTER: &str = "field must not contain control characters";
const INVERTED_LINE_RANGE: &str = "comment line range must not be inverted";
const NEGATIVE_LINE: &str = "comment line numbers must be positive";
const FOREIGN_DRAFT_COMMENT: &str = "draft comment does not belong to the draft it is saved with";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryRecord {
    pub id: RecordId,
    pub canonical_git_dir: LocalDirectoryPath,
    pub display_name: String,
    pub last_opened_at: i64,
    pub pinned_rank: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub id: RecordId,
    pub repository_id: RecordId,
    pub last_known_path: LocalDirectoryPath,
    pub last_seen_at: i64,
    pub presence: WorktreePresence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountRecord {
    pub id: RecordId,
    pub provider_kind: StoredProviderKind,
    pub deployment: StoredDeployment,
    pub host: String,
    pub remote_account_id: String,
    pub credential_reference: CredentialReference,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRepositoryRecord {
    pub id: RecordId,
    pub provider_account_id: RecordId,
    pub remote_repository_id: String,
    pub display_name: String,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDraftRecord {
    pub id: RecordId,
    pub pull_request_id: RecordId,
    pub local_repository_id: RecordId,
    pub worktree_id: Option<RecordId>,
    pub base_oid: CommitOid,
    pub head_oid: CommitOid,
    pub state: ReviewDraftState,
    pub verdict: ReviewDraftVerdict,
    pub body: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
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
        validate_text_field(&self.host, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.remote_account_id, MAX_TEXT_FIELD_BYTES)
    }
}

impl ProviderRepositoryRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.remote_repository_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.display_name, MAX_TEXT_FIELD_BYTES)
    }
}

impl PullRequestRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.remote_pull_request_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.title, MAX_TEXT_FIELD_BYTES)
    }
}

impl ReviewDraftRecord {
    pub fn validated(&self) -> Result<()> {
        validate_body_field(&self.body)
    }
}

impl DraftCommentRecord {
    pub fn derived_anchor_state(&self, draft_head: &CommitOid) -> AnchorState {
        if &self.anchor_head_oid == draft_head {
            AnchorState::Fresh
        } else {
            AnchorState::Stale
        }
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
