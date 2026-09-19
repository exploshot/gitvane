use shared_errors::{Error, Result};

use crate::sql::error::bounded_value;
use crate::sql::types::text_column;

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

labelled_enum!(PullRequestSyncFailure {
    Offline => "offline",
    Authentication => "authentication",
    RateLimited => "rate_limited",
    Provider => "provider",
    InvalidPage => "invalid_page",
    PageCap => "page_cap",
});

impl PullRequestSyncFailure {
    pub fn is_resumable(&self) -> bool {
        match self {
            Self::Offline => true,
            Self::RateLimited => true,
            Self::PageCap => true,
            Self::Authentication => false,
            Self::Provider => false,
            Self::InvalidPage => false,
        }
    }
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
});

labelled_enum!(StoredStackStepState {
    Pending => "pending",
    Applied => "applied",
    Failed => "failed",
    RolledBack => "rolled_back",
    Skipped => "skipped",
});
