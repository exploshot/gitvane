use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::sql::ids::RecordId;

pub const MAX_TEXT_FIELD_BYTES: usize = 4_096;
pub const MAX_BODY_BYTES: usize = 65_536;
pub const SHORT_OID_LENGTH: usize = 40;
pub const LONG_OID_LENGTH: usize = 64;

const INVALID_OID: &str = "commit oid must be 40 or 64 lowercase hexadecimal characters";
const EMPTY_FIELD: &str = "field must not be empty";
const OVERSIZED_FIELD: &str = "field exceeds its stored budget";
const CONTROL_CHARACTER: &str = "field must not contain control characters";
const INVERTED_LINE_RANGE: &str = "comment line range must not be inverted";
const NEGATIVE_LINE: &str = "comment line numbers must be positive";
const INVALID_LABEL: &str = "stored column label is not a known variant";

macro_rules! labelled_enum {
    ($name:ident { $($variant:ident => $label:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$variant => $label),+
                }
            }

            pub fn parse(raw: &str) -> Result<Self> {
                match raw {
                    $($label => Ok(Self::$variant),)+
                    other => Err(Error::Validation {
                        reason: format!("{INVALID_LABEL}: {other}"),
                    }),
                }
            }
        }

        impl rusqlite::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(rusqlite::types::ToSqlOutput::from(self.label()))
            }
        }
    };
}

labelled_enum!(StoredProviderKind { GitHub => "github", GitLab => "gitlab" });

labelled_enum!(StoredDeployment { Cloud => "cloud", SelfHosted => "self_hosted" });

labelled_enum!(PullRequestState {
    Open => "open",
    Merged => "merged",
    Closed => "closed",
    Locked => "locked",
});

labelled_enum!(ReviewDraftState {
    Drafting => "drafting",
    Submitting => "submitting",
    Submitted => "submitted",
});

labelled_enum!(ReviewDraftVerdict {
    Approved => "approved",
    ChangesRequested => "changes_requested",
    Commented => "commented",
    Pending => "pending",
    Dismissed => "dismissed",
});

labelled_enum!(DiffSide { Original => "original", Modified => "modified" });

labelled_enum!(AnchorState { Fresh => "fresh", Stale => "stale" });

labelled_enum!(WorktreePresence { Present => "present", Missing => "missing" });

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryRecord {
    pub id: RecordId,
    pub canonical_git_dir: String,
    pub display_name: String,
    pub last_opened_at: i64,
    pub pinned_rank: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub id: RecordId,
    pub repository_id: RecordId,
    pub last_known_path: String,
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
    pub credential_reference: String,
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
    pub number: i64,
    pub title: String,
    pub state: PullRequestState,
    pub head_oid: String,
    pub fetched_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDraftRecord {
    pub id: RecordId,
    pub pull_request_id: RecordId,
    pub local_repository_id: RecordId,
    pub worktree_id: Option<RecordId>,
    pub base_oid: String,
    pub head_oid: String,
    pub state: ReviewDraftState,
    pub verdict: ReviewDraftVerdict,
    pub body: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftCommentRecord {
    pub id: RecordId,
    pub review_draft_id: RecordId,
    pub path: String,
    pub side: DiffSide,
    pub line_start: i64,
    pub line_end: i64,
    pub context_hash: String,
    pub body: String,
    pub anchor_head_oid: String,
    pub anchor_state: AnchorState,
    pub updated_at: i64,
}

pub fn validate_commit_oid(oid: &str) -> Result<()> {
    let acceptable = (oid.len() == SHORT_OID_LENGTH || oid.len() == LONG_OID_LENGTH)
        && oid.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
    if acceptable {
        return Ok(());
    }
    Err(Error::Validation { reason: format!("{INVALID_OID}: {oid}") })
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
    Ok(())
}

pub fn validate_locator(value: &str) -> Result<()> {
    validate_text_field(value, MAX_TEXT_FIELD_BYTES)?;
    if value.chars().any(char::is_control) {
        return Err(Error::Validation { reason: CONTROL_CHARACTER.to_string() });
    }
    Ok(())
}

impl RepositoryRecord {
    pub fn validated(&self) -> Result<()> {
        validate_locator(&self.canonical_git_dir)?;
        validate_text_field(&self.display_name, MAX_TEXT_FIELD_BYTES)
    }
}

impl WorktreeRecord {
    pub fn validated(&self) -> Result<()> {
        validate_locator(&self.last_known_path)
    }
}

impl ProviderAccountRecord {
    pub fn validated(&self) -> Result<()> {
        validate_locator(&self.host)?;
        validate_text_field(&self.remote_account_id, MAX_TEXT_FIELD_BYTES)?;
        validate_text_field(&self.credential_reference, MAX_TEXT_FIELD_BYTES)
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
        validate_text_field(&self.title, MAX_TEXT_FIELD_BYTES)?;
        validate_commit_oid(&self.head_oid)
    }
}

impl ReviewDraftRecord {
    pub fn validated(&self) -> Result<()> {
        validate_commit_oid(&self.base_oid)?;
        validate_commit_oid(&self.head_oid)?;
        if self.body.len() > MAX_BODY_BYTES {
            return Err(Error::Validation {
                reason: format!("{OVERSIZED_FIELD}: {} exceeds {MAX_BODY_BYTES}", self.body.len()),
            });
        }
        Ok(())
    }
}

impl DraftCommentRecord {
    pub fn validated(&self) -> Result<()> {
        validate_locator(&self.path)?;
        validate_text_field(&self.context_hash, MAX_TEXT_FIELD_BYTES)?;
        validate_commit_oid(&self.anchor_head_oid)?;
        if self.line_start < 1 || self.line_end < 1 {
            return Err(Error::Validation { reason: NEGATIVE_LINE.to_string() });
        }
        if self.line_start > self.line_end {
            return Err(Error::Validation { reason: INVERTED_LINE_RANGE.to_string() });
        }
        if self.body.len() > MAX_BODY_BYTES {
            return Err(Error::Validation {
                reason: format!("{OVERSIZED_FIELD}: {} exceeds {MAX_BODY_BYTES}", self.body.len()),
            });
        }
        Ok(())
    }
}
