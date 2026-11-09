use shared_errors::{Error, Result};

use crate::sql::error::bounded_value;
use crate::sql::types::{sql_text_column, text_column};

const INVALID_LABEL: &str = "stored column label is not a known variant";

macro_rules! labelled_enum {
    ($name:ident { $($variant:ident => $label:literal),+ $(,)? }) => {
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            diesel::expression::AsExpression,
            diesel::deserialize::FromSqlRow,
        )]
        #[diesel(sql_type = diesel::sql_types::Text)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $label),+
                }
            }

            pub fn parse(raw: &str) -> Result<Self> {
                match raw {
                    $($label => Ok(Self::$variant),)+
                    other => Err(Error::Validation {
                        reason: format!("{INVALID_LABEL}: {}", bounded_value(other)),
                    }),
                }
            }
        }

        text_column!($name);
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
    Discarded => "discarded",
    Unconfirmed => "unconfirmed",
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

labelled_enum!(PullRequestSyncStatus {
    Partial => "partial",
    Complete => "complete",
    Failed => "failed",
});

pub const MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES: usize = 64;
pub const MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES: usize = 240;
pub const MIN_PULL_REQUEST_SYNC_FAILURE_STATUS: u16 = 100;
pub const MAX_PULL_REQUEST_SYNC_FAILURE_STATUS: u16 = 599;

const LEGACY_PROVIDER_FAILURE_CODE: &str = "legacy_provider";
const LEGACY_PROVIDER_FAILURE_MESSAGE: &str =
    "Provider request failed before diagnostics were available";
const UNKNOWN_PROVIDER_FAILURE_CODE: &str = "unclassified_error";
const UNKNOWN_PROVIDER_FAILURE_MESSAGE: &str = "Provider request failed";

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct PullRequestProviderFailure {
    code: String,
    status_code: Option<u16>,
    message: String,
}

impl PullRequestProviderFailure {
    pub fn new(code: &str, status_code: Option<u16>, message: &str) -> Self {
        Self {
            code: sanitized_failure_code(code),
            status_code: status_code.filter(|status| {
                (MIN_PULL_REQUEST_SYNC_FAILURE_STATUS..=MAX_PULL_REQUEST_SYNC_FAILURE_STATUS)
                    .contains(status)
            }),
            message: sanitized_failure_message(message),
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn status_code(&self) -> Option<u16> {
        self.status_code
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
    serde::Serialize,
    serde::Deserialize,
)]
#[diesel(sql_type = diesel::sql_types::Text)]
pub enum PullRequestSyncFailure {
    Offline,
    Authentication,
    RateLimited { reset_at: Option<i64> },
    Provider(PullRequestProviderFailure),
    InvalidPage,
    PageCap,
}

impl PullRequestSyncFailure {
    pub fn provider(code: &str, status_code: Option<u16>, message: &str) -> Self {
        Self::Provider(PullRequestProviderFailure::new(code, status_code, message))
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::Authentication => "authentication",
            Self::RateLimited { .. } => "rate_limited",
            Self::Provider(_) => "provider",
            Self::InvalidPage => "invalid_page",
            Self::PageCap => "page_cap",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "offline" => Ok(Self::Offline),
            "authentication" => Ok(Self::Authentication),
            "rate_limited" => Ok(Self::RateLimited { reset_at: None }),
            "provider" => Ok(Self::provider(
                LEGACY_PROVIDER_FAILURE_CODE,
                None,
                LEGACY_PROVIDER_FAILURE_MESSAGE,
            )),
            "invalid_page" => Ok(Self::InvalidPage),
            "page_cap" => Ok(Self::PageCap),
            other => Err(Error::Validation {
                reason: format!("{INVALID_LABEL}: {}", bounded_value(other)),
            }),
        }
    }

    pub fn provider_cause(&self) -> Option<&PullRequestProviderFailure> {
        match self {
            Self::Provider(cause) => Some(cause),
            Self::Offline
            | Self::Authentication
            | Self::RateLimited { .. }
            | Self::InvalidPage
            | Self::PageCap => None,
        }
    }

    pub fn is_resumable(&self) -> bool {
        match self {
            Self::Offline => true,
            Self::RateLimited { .. } => true,
            Self::PageCap => true,
            Self::Authentication => false,
            Self::Provider(_) => false,
            Self::InvalidPage => false,
        }
    }
}

sql_text_column!(PullRequestSyncFailure);

fn sanitized_failure_code(raw: &str) -> String {
    let code: String = raw
        .bytes()
        .filter(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
        .take(MAX_PULL_REQUEST_SYNC_FAILURE_CODE_BYTES)
        .map(char::from)
        .collect();
    if code.is_empty() { UNKNOWN_PROVIDER_FAILURE_CODE.to_owned() } else { code }
}

fn sanitized_failure_message(raw: &str) -> String {
    let mut message = String::with_capacity(MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES);
    let mut pending_space = false;
    for character in raw.chars() {
        if character.is_whitespace() {
            pending_space = !message.is_empty();
            continue;
        }
        if character.is_control() {
            continue;
        }
        let width = character.len_utf8() + usize::from(pending_space);
        if message.len() + width > MAX_PULL_REQUEST_SYNC_FAILURE_MESSAGE_BYTES {
            break;
        }
        if pending_space {
            message.push(' ');
            pending_space = false;
        }
        message.push(character);
    }
    if message.is_empty() { UNKNOWN_PROVIDER_FAILURE_MESSAGE.to_owned() } else { message }
}

labelled_enum!(PullRequestInboxBucket {
    Authored => "authored",
    ReviewRequested => "review_requested",
});

labelled_enum!(PullRequestInboxStatus {
    Partial => "partial",
    Complete => "complete",
    Truncated => "truncated",
    Failed => "failed",
});

labelled_enum!(PullRequestReviewDecision {
    Approved => "approved",
    ChangesRequested => "changes_requested",
    ReviewRequired => "review_required",
});

labelled_enum!(PullRequestReviewerKind { User => "user", Team => "team" });

labelled_enum!(PullRequestReviewerState {
    Requested => "requested",
    Approved => "approved",
    ChangesRequested => "changes_requested",
    Commented => "commented",
    Pending => "pending",
    Dismissed => "dismissed",
});

labelled_enum!(StoredForeignStackTool {
    GhStack => "gh_stack",
    Graphite => "graphite",
    GitButler => "git_butler",
});

labelled_enum!(StoredStackProvenanceTag {
    Native => "native",
    Discovered => "discovered",
    Imported => "imported",
});

labelled_enum!(StoredProviderRequestState {
    Open => "open",
    Closed => "closed",
    Merged => "merged",
    Locked => "locked",
});

labelled_enum!(StoredStackOperationKind {
    Restack => "restack",
    Submit => "submit",
    Import => "import",
});

labelled_enum!(StoredStackOperationStateTag {
    Planned => "planned",
    Running => "running",
    Paused => "paused",
    Completed => "completed",
    Aborted => "aborted",
    Failed => "failed",
});

impl StoredStackOperationStateTag {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Aborted | Self::Failed)
    }
}

labelled_enum!(StoredStackResolutionTier {
    CherryPick => "cherry_pick",
    SyntheticAnchor => "synthetic_anchor",
    Structural => "structural",
});

labelled_enum!(StoredStackResolutionProvenance {
    Automatic => "automatic",
    HumanApproved => "human_approved",
});

labelled_enum!(StoredStackStepState {
    Pending => "pending",
    Dispatching => "dispatching",
    Applied => "applied",
    NotApplied => "not_applied",
    Diverged => "diverged",
    Failed => "failed",
    Uncertain => "uncertain",
    RolledBack => "rolled_back",
    Skipped => "skipped",
});
