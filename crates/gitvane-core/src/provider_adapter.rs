use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiCredentialStore, ApiToken, AuthScheme, BoundCredential},
    capability::{Capability, CapabilityOutcome, CapabilitySet, ServerVersion},
    credential_owner::CredentialOwner,
    dto as domain, identity,
    inbox::{InboxSignal, PullRequestInboxCursor, PullRequestInboxPage},
    sync::{
        MAX_SYNC_CURSOR_HISTORY, PullRequestReviewDecision, PullRequestSyncCursor,
        PullRequestSyncItem, PullRequestSyncPage, PullRequestSyncState, SyncPageBudget,
    },
    time::{Clock, SystemClock, Timestamp},
};
use providers::forgejo::ForgejoAdapter;
use providers::github::GithubAdapter;
use providers::github_account_emails::EmailLoginsOutcome;
use providers::github_conversation::{
    GithubConversation, GithubConversationChange, GithubConversationDelta,
};
use providers::github_mutations::{
    MinimizeClassifier, MutatedNode, ReactionContent, ReviewThreadDraft,
};
use providers::github_review_comment::{
    GithubCommentDetail, GithubReviewThread, GithubThreadDetail,
};
pub(crate) use providers::gitlab::holds_quick_action;
use providers::gitlab::{
    GITLAB_QUICK_ACTION_REFUSED, GitlabAdapter, GitlabCachedChangeSize, GitlabChangeSize,
    GitlabDraftNote, TokenExpiryDay, is_quick_action_line,
};
use providers::oauth::config::OAuthClientConfig;
use providers::oauth::secret::OAuthCredentialStore;
use providers::oauth::session::{
    OAuthMetadataSink, OAuthRefreshLock, OAuthSession, OAuthSessionParts,
};
use providers::provider_issues::IssueReport;
use providers::review_capture::ReviewCaptureOutcome;
use providers::review_repository::{ReviewRepositoryCredentialSource, ReviewRepositoryIdentity};
use providers::token_scope::TokenWriteAccess;
use providers::transport::{
    ApiClient, HttpTransport, ReqwestTransport, SpendCaller, TransportConfig,
    conditional::{ConditionalFetch, InboxSignalPoll, ValidatorCapture},
    diagnostics::CredentialSource,
    pagination::{Page, PageCursor},
    refresh::{MAX_REFRESH_CONCURRENCY, MIN_REFRESH_INTERVAL_SECONDS, RefreshLimiter},
};
use shared_errors::{DispatchPhase, Error};
use shared_types::provider::{
    ProviderAccount, ProviderActor, ProviderChangedFile, ProviderCheck, ProviderCheckDiagnostic,
    ProviderCheckPage, ProviderCommentKind, ProviderCommentPage, ProviderCommentPermissions,
    ProviderCompatibility, ProviderDeleteCommentRequest, ProviderDismissReviewRequest,
    ProviderEditCommentRequest, ProviderFilePage, ProviderIssue, ProviderIssueCommentOutcome,
    ProviderIssueCommentRequest, ProviderKind, ProviderMinimizeChange, ProviderMinimizeClassifier,
    ProviderMinimizeRequest, ProviderNewThreadRequest, ProviderPendingReview, ProviderProfile,
    ProviderPullRequestAction, ProviderPullRequestActionReceipt, ProviderReactRequest,
    ProviderReaction, ProviderReplyRequest, ProviderRepository, ProviderResolveThreadRequest,
    ProviderReviewAction, ProviderReviewComment, ProviderReviewReceipt,
    ProviderStartPendingRequest, ProviderSubmitPendingRequest, ProviderThreadAnchor,
    ProviderTokenKind,
};
use shared_types::pull_request_inbox::PrInboxBucket;
use shared_types::pull_request_ipc::PrSyncSummary;
use shared_types::{DiffSide, ViewerTeamsOutcome};
use workspace_runtime::agent_deliveries::{UNSETTLED_DELIVERIES, settle_linked_deliveries};

use crate::provider_commands::{
    CommentPageReport, mapped_repository, profile_scope, repository_identity,
};
use crate::pull_request_sync::{
    self, IncrementalSyncPasses, PullRequestPageSource, SyncProgress, SyncProgressSender,
};
use crate::pull_request_teams::{TeamMembershipSource, refresh_viewer_teams};
use crate::pull_requests::sync_pull_requests_impl;
use crate::review_drafts::ConnectedAccountIdentity;
pub use crate::stack_convert::provider_kind_to_stored as stored_provider_kind;

const CHECK_LOG_NOT_OFFERED: &str =
    "job logs of a check are not offered here; open the check in the browser";
const CHECK_VALIDATOR_MALFORMED: &str = "check validator is not a runs and statuses pair";
const UNCONDITIONAL_NOT_MODIFIED: &str = "unconditional request answered not modified";
const CHECK_VALIDATOR_DELIMITER: char = '\n';
const GITHUB_CONVERSATION_SINGLE_PAGE: &str =
    "GitHub conversations load as one page; no further page exists";
const GITHUB_REVIEW_SUMMARY_UNDATED: &str = "GitHub review summary has no submission time";
const GITHUB_PENDING_REVIEW_UNIDENTIFIED: &str = "GitHub pending review has no node id";
const GITHUB_PENDING_REVIEW_UNPINNED: &str = "GitHub pending review has no commit";
const GITHUB_REVIEW_SUMMARY_UNIDENTIFIED: &str = "GitHub review has no node id";
const PENDING_REVIEW_HEAD_MISMATCH: &str =
    "The pending review was started on another head. Delete it and start a new review.";
const FORGEJO_REVIEW_TEXT_FIXED: &str = "Forgejo cannot change the text of a submitted review.";
const REVIEW_SUMMARY_THREAD_PREFIX: &str = "review-summary:";
const ISSUE_COMMENT_THREAD_PREFIX: &str = "issue-comment:";
const GITHUB_REVIEW_SCOPE: &str = "repo";
const GITLAB_REVIEW_SCOPE: &str = "api";
const REVIEW_COMMENT_KIND_UNSUPPORTED: &str =
    "Only review thread comments can be changed through the provider.";
const READ_ONLY_OAUTH: &str = "This account is connected with read-only OAuth permissions.";
const GITLAB_APPROVAL_BODY_UNSUPPORTED: &str =
    "GitLab approvals do not include comments. Send the comment separately.";
const GITLAB_CHANGES_UNSUPPORTED: &str =
    "GitVane cannot request changes on GitLab; comment on the merge request instead.";
const GITLAB_VERDICT_UNSUPPORTED: &str =
    "This GitLab adapter does not support that review verdict.";
const GITLAB_EMPTY_REVIEW: &str = "A GitLab review needs a comment";
const GITHUB_APPROVALS_UNSUPPORTED: &str = "GitHub approvals are not a separate capability";
const REVIEW_HEAD_CHANGED: &str = "The review head changed. Refresh before replying.";
const COMMENT_NOT_IN_PULL_REQUEST: &str =
    "The comment or thread does not belong to this pull request.";
const UNMINIMIZE_UNAVAILABLE: &str = "Restoring a minimized comment is not available yet.";
const CONFIRMED_COMMENT_DETAIL: &str = "The provider confirmed the comment change";
const CONFIRMED_REVIEW_DETAIL: &str = "The provider confirmed the review";
const CONFIRMED_MERGE_DETAIL: &str = "The provider confirmed the merge";
const AUTO_MERGE_ENABLED: &str = "Auto-merge is enabled";
const AUTO_MERGE_DISABLED: &str = "Auto-merge is disabled";
const MERGE_ENQUEUED: &str = "Added to the merge queue or train";
const MERGE_DEQUEUED: &str = "Removed from the merge queue";
const CONFIRMED_CLOSE_DETAIL: &str = "The provider confirmed the pull request is closed";
const CONFIRMED_REOPEN_DETAIL: &str = "The provider confirmed the pull request is reopened";
const CONFIRMED_MARK_READY_DETAIL: &str = "The provider confirmed the pull request is ready";
const CONFIRMED_CONVERT_TO_DRAFT_DETAIL: &str =
    "The provider confirmed the pull request is a draft";
const CONFIRMED_RERUN_DETAIL: &str = "The provider confirmed the failed checks were rerun";
const CONFIRMED_RERUN_JOB_DETAIL: &str = "The provider confirmed the job was rerun";
const CONFIRMED_REVIEWERS_DETAIL: &str = "The provider confirmed the requested reviewers";
const CONFIRMED_REVIEWERS_REMOVED_DETAIL: &str =
    "The provider confirmed the reviewers were removed";
const CONFIRMED_LABELS_DETAIL: &str = "The provider confirmed the labels";
const CONFIRMED_TEXT_DETAIL: &str = "The provider confirmed the title and text";
const GITLAB_REVIEW_PATH_MISSING: &str = "Review comment path is absent from the GitLab diff";
const GITLAB_REVIEW_PATH_DUPLICATE: &str = "GitLab diff repeats a review comment path";
const GITLAB_REVIEW_PAGE_REPEATED: &str = "GitLab diff pagination repeated a page";
const GITLAB_REVIEW_PAGE_LIMIT: &str = "GitLab diff exceeds the review page limit";
const GITLAB_REVIEW_BASE_MISSING: &str = "GitLab inline review requires the saved diff base";
const MAX_GITLAB_REVIEW_FILE_PAGES: usize = 100;
const GITLAB_LINE_ONLY: &str = "Comment on a line, or a range on one side of the diff";
const LINE_SEPARATOR: &str = "\n";

pub fn gitlab_approval_decision(
    state: &domain::ApprovalState,
) -> Option<shared_types::PrReviewDecision> {
    if state.approved {
        Some(shared_types::PrReviewDecision::Approved)
    } else if state.required.is_some_and(|required| required > state.granted) {
        Some(shared_types::PrReviewDecision::ReviewRequired)
    } else {
        None
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

pub struct VerifiedConnection {
    pub version: ServerVersion,
    pub compatibility: Option<ProviderCompatibility>,
}

pub struct ProviderCheckPages {
    pub runs: ProviderCheckPage,
    pub statuses: ProviderCheckPage,
}

pub enum Adapter {
    GitHub(Box<GithubAdapter>),
    GitLab(Box<GitlabAdapter>),
    Forgejo(Box<ForgejoAdapter>),
}

macro_rules! forward_async_adapter_methods {
    ($(async fn $name:ident($($argument:ident: $argument_type:ty),* $(,)?)
        -> $result:ty => $method:ident;)+) => {
        $(pub async fn $name(&self, $($argument: $argument_type),*) -> $result {
            match self {
                Self::GitHub(adapter) => adapter.$method($($argument),*).await,
                Self::GitLab(adapter) => adapter.$method($($argument),*).await,
                Self::Forgejo(adapter) => adapter.$method($($argument),*).await,
            }
        })+
    };
}

macro_rules! forward_async_adapter_methods_via_forgejo_rest {
    ($(async fn $name:ident($($argument:ident: $argument_type:ty),* $(,)?)
        -> $result:ty => $method:ident;)+) => {
        $(pub async fn $name(&self, $($argument: $argument_type),*) -> $result {
            match self {
                Self::GitHub(adapter) => adapter.$method($($argument),*).await,
                Self::GitLab(adapter) => adapter.$method($($argument),*).await,
                Self::Forgejo(adapter) => adapter.rest().$method($($argument),*).await,
            }
        })+
    };
}

impl Adapter {
    pub async fn branch_protected(
        &self,
        repository: &identity::RepositoryIdentity,
        branch: &str,
    ) -> Result<Option<bool>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.branch_protected(repository, branch).await.map(Some),
            Self::GitLab(adapter) => adapter.branch_protected(repository, branch).await.map(Some),
            Self::Forgejo(_) => Ok(None),
        }
    }

    forward_async_adapter_methods! {
        async fn list_forge_repositories(
            query: &shared_types::forge_repository::ForgeRepositoryQuery,
        ) -> Result<domain::ForgeRepositoryListing, Error> => forge_repositories;

        async fn list_issues(
            repository: &identity::RepositoryIdentity,
            cursor: PageCursor,
            state: shared_types::provider::ProviderIssueState,
        ) -> Result<Page<ProviderIssue>, Error> => list_issues;

        async fn verify_connection() -> Result<ServerVersion, Error> => verify_connection;

        async fn list_pull_request_inbox_page(
            bucket: PrInboxBucket,
            cursor: PullRequestInboxCursor,
        ) -> Result<CapabilityOutcome<PullRequestInboxPage>, Error> => list_pull_request_inbox_page;

        async fn create_change_request(
            repository: &identity::RepositoryIdentity,
            source_branch: &str,
            target_branch: &str,
            title: &str,
            body: &str,
            draft: bool,
        ) -> Result<domain::WriteOutcome<domain::ChangeRequest>, Error> => create_change_request;

        async fn create_fork_change_request(
            repository: &identity::RepositoryIdentity,
            head: (&identity::RepositoryIdentity, &str),
            target_branch: &str,
            title: &str,
            body: &str,
            draft: bool,
        ) -> Result<domain::WriteOutcome<domain::ChangeRequest>, Error> => create_fork_change_request;

        async fn pull_request_action(
            repository: &identity::RepositoryIdentity,
            number: u64,
            expected_head: &str,
            action: &ProviderPullRequestAction,
        ) -> Result<domain::WriteOutcome<()>, Error> => pull_request_action;
    }

    forward_async_adapter_methods_via_forgejo_rest! {
        async fn repository_labels(
            repository: &identity::RepositoryIdentity,
        ) -> Result<Vec<String>, Error> => repository_labels;

        async fn issue(
            repository: &identity::RepositoryIdentity,
            number: u64,
            report: &IssueReport,
        ) -> Result<ProviderIssue, Error> => issue;

        async fn transition_issue(
            repository: &identity::RepositoryIdentity,
            number: u64,
            transition: shared_types::provider::ProviderIssueTransition,
        ) -> Result<ProviderIssue, Error> => transition_issue;
    }

    pub async fn comment_on_issue(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<domain::WriteOutcome<shared_types::IssueComment>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.comment_on_issue(repository, number, body).await,
            Self::GitLab(adapter) => adapter.comment_on_issue(repository, number, body).await,
            Self::Forgejo(adapter) => adapter.comment_on_issue(repository, number, body).await,
        }
    }

    pub async fn viewer_teams(&self) -> Result<ViewerTeamsOutcome, Error> {
        match self {
            Self::GitHub(adapter) => adapter.viewer_teams().await,
            Self::GitLab(adapter) => adapter.viewer_teams().await,
            Self::Forgejo(_) => Ok(ViewerTeamsOutcome::Unavailable(
                shared_types::PrTeamMembershipUnavailableReason::UnsupportedProvider,
            )),
        }
    }

    pub async fn poll_inbox_signal(&self) -> Result<InboxSignalPoll, Error> {
        match self {
            Self::GitHub(adapter) => adapter.poll_inbox_signal().await,
            Self::GitLab(adapter) => adapter.poll_inbox_signal().await,
            Self::Forgejo(_) => {
                Ok(InboxSignalPoll { signal: InboxSignal::Unsupported, pending: Vec::new() })
            }
        }
    }

    forward_async_adapter_methods_via_forgejo_rest! {
        async fn repository(
            locator: &identity::RepositoryLocator,
        ) -> Result<domain::RepositorySummary, Error> => repository;

        async fn requests(
            repository: &identity::RepositoryIdentity,
            cursor: PageCursor,
        ) -> Result<Page<domain::ChangeRequest>, Error> => list_change_requests;

        async fn requests_from(
            repository: &identity::RepositoryIdentity,
            head: (&str, &str),
            cursor: PageCursor,
        ) -> Result<Page<domain::ChangeRequest>, Error> => list_change_requests_from;

        async fn requests_all(
            repository: &identity::RepositoryIdentity,
            cursor: PageCursor,
        ) -> Result<Page<domain::ChangeRequest>, Error> => list_all_change_requests;

        async fn request(
            repository: &identity::RepositoryIdentity,
            number: u64,
        ) -> Result<domain::ChangeRequest, Error> => change_request;

        async fn review_repository_credentials(
            identity: &ReviewRepositoryIdentity,
            login: &str,
        ) -> Result<ReviewRepositoryCredentialSource, Error> => review_repository_credentials;

        async fn capture_review_inventory_with_local(
            repository: &identity::RepositoryIdentity,
            number: u64,
            local_inventory: bool,
        ) -> Result<ReviewCaptureOutcome, Error> => capture_review_inventory_with_local;

        async fn request_if_changed(
            repository: &identity::RepositoryIdentity,
            number: u64,
            validator: Option<&str>,
        ) -> Result<ConditionalFetch<domain::ChangeRequest>, Error> => change_request_if_changed;

        async fn change_request_commit_oids(
            repository: &identity::RepositoryIdentity,
            number: u64,
            cursor: PageCursor,
        ) -> Result<providers::transport::pagination::Page<String>, Error>
            => change_request_commit_oids;
    }

    fn github(&self) -> Result<&GithubAdapter, Error> {
        match self {
            Self::GitHub(adapter) => Ok(adapter),
            Self::GitLab(_) | Self::Forgejo(_) => Err(unsupported(self.scope().instance().kind())),
        }
    }

    pub async fn github_email_logins(
        &self,
        repository: &identity::RepositoryIdentity,
    ) -> Result<EmailLoginsOutcome, Error> {
        match self {
            Self::GitHub(adapter) => Ok(adapter.email_logins(repository).await),
            Self::GitLab(_) | Self::Forgejo(_) => {
                Err(invalid("GitHub email logins are unavailable"))
            }
        }
    }

    pub async fn github_merge_queue_standing(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        expected_head: &str,
        base_branch: &str,
    ) -> Result<domain::MergeQueueStanding, Error> {
        self.github()?.merge_queue_standing(repository, number, expected_head, base_branch).await
    }

    pub async fn github_branch_tip(
        &self,
        repository: &identity::RepositoryIdentity,
        branch_name: &str,
    ) -> Result<String, Error> {
        self.github()?.branch_tip(repository, branch_name).await
    }

    pub async fn close_github_change_request(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        expected_head: &str,
        expected_base: &str,
    ) -> Result<domain::WriteOutcome<domain::ChangeRequest>, Error> {
        self.github()?.close_change_request(repository, number, expected_head, expected_base).await
    }

    pub async fn reference_issue(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<Option<ProviderIssue>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.reference_issue(repository, number).await,
            Self::GitLab(adapter) => adapter.reference_issue(repository, number).await.map(Some),
            Self::Forgejo(adapter) => adapter.rest().reference_issue(repository, number).await,
        }
    }

    pub fn for_kind(kind: identity::ProviderKind, client: ApiClient) -> Result<Self, Error> {
        Ok(match kind {
            identity::ProviderKind::GitHub => Self::GitHub(Box::new(GithubAdapter::new(client)?)),
            identity::ProviderKind::GitLab => Self::GitLab(Box::new(GitlabAdapter::new(client)?)),
            identity::ProviderKind::Forgejo => {
                Self::Forgejo(Box::new(ForgejoAdapter::new(client)?))
            }
        })
    }

    pub async fn repository_within_token_scope(
        &self,
        locator: &identity::RepositoryLocator,
    ) -> Result<domain::RepositorySummary, Error> {
        match self {
            Self::GitHub(adapter) => adapter.repository(locator).await,
            Self::GitLab(adapter) => adapter.repository_within_token_scope(locator).await,
            Self::Forgejo(adapter) => adapter.rest().repository(locator).await,
        }
    }

    pub async fn mapped_repository_within_token_scope(
        &self,
        full_path: &str,
    ) -> Result<ProviderRepository, Error> {
        let locator = identity::RepositoryLocator::parse(full_path)?;
        let summary = self.repository_within_token_scope(&locator).await?;
        mapped_repository(&self.scope().id(), &locator, summary)
    }

    pub async fn token_write_access(&self) -> Result<TokenWriteAccess, Error> {
        match self {
            Self::GitHub(_) | Self::Forgejo(_) => Ok(TokenWriteAccess::Granted),
            Self::GitLab(adapter) => adapter.token_write_access().await,
        }
    }

    pub async fn token_expiry(&self) -> Result<Option<TokenExpiryDay>, Error> {
        match self {
            Self::GitHub(_) | Self::Forgejo(_) => Ok(None),
            Self::GitLab(adapter) => adapter.token_expiry().await,
        }
    }

    pub async fn verify_compatibility(&self) -> Result<VerifiedConnection, Error> {
        match self {
            Self::GitHub(adapter) => Ok(VerifiedConnection {
                version: adapter.verify_connection().await?,
                compatibility: None,
            }),
            Self::GitLab(adapter) => {
                let assessed = adapter.verify_compatibility().await?;
                let compatibility = Some(assessed.report());
                Ok(VerifiedConnection { version: assessed.version, compatibility })
            }
            Self::Forgejo(adapter) => Ok(VerifiedConnection {
                version: adapter.verify_connection().await?,
                compatibility: None,
            }),
        }
    }

    pub async fn repository_by_remote_id_within_token_scope(
        &self,
        remote_id: &identity::RemoteRepositoryId,
    ) -> Result<domain::RepositorySummary, Error> {
        match self {
            Self::GitHub(adapter) => adapter.repository_by_remote_id(remote_id).await,
            Self::Forgejo(_) => Err(invalid("this provider's repositories are looked up by path")),
            Self::GitLab(adapter) => {
                adapter.repository_by_remote_id_within_token_scope(remote_id).await
            }
        }
    }

    pub async fn retarget_change_request_base(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        expected_head: &str,
        target_branch: &str,
    ) -> Result<domain::WriteOutcome<domain::ChangeRequest>, Error> {
        match self {
            Self::GitHub(adapter) => {
                adapter.retarget_base(repository, number, expected_head, target_branch).await
            }
            Self::GitLab(adapter) => {
                adapter
                    .retarget_target_branch(repository, number, expected_head, target_branch)
                    .await
            }
            Self::Forgejo(adapter) => {
                adapter.rest().retarget_base(repository, number, expected_head, target_branch).await
            }
        }
    }

    pub async fn list_all_native_stacks(
        &self,
        repository: &identity::RepositoryIdentity,
    ) -> Result<CapabilityOutcome<Vec<domain::ProviderStack>>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.list_all_stacks(repository).await,
            Self::GitLab(_) | Self::Forgejo(_) => {
                Ok(CapabilityOutcome::unavailable(Capability::NativeStacks))
            }
        }
    }

    pub async fn create_native_stack(
        &self,
        repository: &identity::RepositoryIdentity,
        numbers: &[u64],
    ) -> Result<domain::WriteOutcome<domain::ProviderStack>, Error> {
        self.github()?.create_stack(repository, numbers).await
    }

    pub async fn add_to_native_stack(
        &self,
        repository: &identity::RepositoryIdentity,
        stack_number: u64,
        number: u64,
    ) -> Result<domain::WriteOutcome<domain::ProviderStack>, Error> {
        self.github()?.add_to_stack(repository, stack_number, number).await
    }

    pub async fn unstack_pull_request(
        &self,
        repository: &identity::RepositoryIdentity,
        stack_number: u64,
        number: u64,
    ) -> Result<domain::WriteOutcome<domain::ProviderStack>, Error> {
        self.github()?.unstack(repository, stack_number, number).await
    }

    pub fn scope(&self) -> &identity::AccountScope {
        match self {
            Self::GitHub(adapter) => adapter.scope(),
            Self::GitLab(adapter) => adapter.scope(),
            Self::Forgejo(adapter) => adapter.rest().scope(),
        }
    }

    pub fn capabilities(&self) -> CapabilitySet {
        match self {
            Self::GitHub(adapter) => adapter.capabilities(),
            Self::GitLab(adapter) => adapter.capabilities(),
            Self::Forgejo(adapter) => adapter.capabilities(),
        }
    }

    pub async fn sync_pull_requests_budgeted(
        &self,
        repository: &identity::RepositoryIdentity,
        cursor: PullRequestSyncCursor,
        budget: &SyncPageBudget,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>, Error> {
        match self {
            Self::GitHub(adapter) => {
                adapter.sync_pull_requests_budgeted(repository, cursor, budget).await
            }
            Self::GitLab(adapter) => adapter.sync_pull_requests(repository, cursor).await,
            Self::Forgejo(adapter) => adapter.sync_pull_requests(repository, cursor).await,
        }
    }

    pub async fn forget_cached_pages(
        &self,
        repository: &identity::RepositoryIdentity,
    ) -> Result<(), Error> {
        match self {
            Self::GitHub(adapter) => adapter.forget_cached_pages(repository).await,
            Self::GitLab(_) | Self::Forgejo(_) => Ok(()),
        }
    }

    pub async fn forget_cached_inbox_pages(&self) {
        match self {
            Self::GitHub(adapter) => adapter.forget_cached_inbox_pages().await,
            Self::GitLab(_) | Self::Forgejo(_) => {}
        }
    }

    pub fn commit_inbox_signal(&self, pending: &[ValidatorCapture]) -> Result<(), Error> {
        match self {
            Self::GitHub(adapter) => adapter.commit_inbox_signal(pending),
            Self::GitLab(adapter) => adapter.commit_inbox_signal(pending),
            Self::Forgejo(_) => Ok(()),
        }
    }

    pub fn save(&self, credentials: &dyn ApiCredentialStore) -> Result<(), Error> {
        match self {
            Self::GitHub(adapter) => adapter.save_credential(credentials),
            Self::GitLab(adapter) => adapter.save_credential(credentials),
            Self::Forgejo(adapter) => adapter.rest().save_credential(credentials),
        }
    }

    pub async fn pull_request_events(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>, Error> {
        match self {
            Self::GitHub(adapter) => match adapter.pull_request_events(repository, number).await? {
                CapabilityOutcome::Available(events) => Ok(CapabilityOutcome::Available(
                    shared_types::provider::ProviderPullRequestTimeline {
                        commit_count: None,
                        events,
                    },
                )),
                CapabilityOutcome::Unavailable { capability, detail } => {
                    Ok(CapabilityOutcome::Unavailable { capability, detail })
                }
            },
            Self::GitLab(adapter) => {
                let events = adapter.pull_request_events(repository, number).await?;
                let commit_count = adapter.commit_count(repository, number).await?;
                Ok(CapabilityOutcome::Available(
                    shared_types::provider::ProviderPullRequestTimeline { commit_count, events },
                ))
            }
            Self::Forgejo(_) => Ok(CapabilityOutcome::unavailable(Capability::ChangeRequestSync)),
        }
    }

    pub async fn review_decision(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<Option<shared_types::PrReviewDecision>, Error> {
        match self {
            Self::GitHub(adapter) => adapter.hover_review_decision(repository, number).await,
            Self::GitLab(adapter) => {
                let state = adapter.approvals(repository, number).await?.into_available()?;
                Ok(gitlab_approval_decision(&state))
            }
            Self::Forgejo(adapter) => {
                let decision = adapter.review_decision(repository, number).await?;
                Ok(decision.map(|decision| match decision {
                    PullRequestReviewDecision::Approved => shared_types::PrReviewDecision::Approved,
                    PullRequestReviewDecision::ChangesRequested => {
                        shared_types::PrReviewDecision::ChangesRequested
                    }
                    PullRequestReviewDecision::ReviewRequired => {
                        shared_types::PrReviewDecision::ReviewRequired
                    }
                }))
            }
        }
    }

    pub async fn files(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<ProviderFilePage, Error> {
        let page = match self {
            Self::GitHub(adapter) => adapter.changed_files(repository, number, cursor).await?,
            Self::GitLab(adapter) => adapter.changed_files(repository, number, cursor).await?,
            Self::Forgejo(adapter) => adapter.changed_files(repository, number, cursor).await?,
        };
        Ok(ProviderFilePage {
            items: page.items.into_iter().map(file_dto).collect(),
            next_cursor: page.next.map(|url| url.to_string()),
        })
    }

    pub async fn comments(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
    ) -> Result<ProviderCommentPage, Error> {
        match self {
            Self::GitHub(adapter) => github_comment_page(adapter, repository, number, cursor).await,
            Self::GitLab(adapter) => {
                gitlab_comment_page(adapter.discussions(repository, number, cursor).await?)
            }
            Self::Forgejo(adapter) => {
                require_single_page(&cursor)?;
                github_page(adapter.conversation(repository, number).await?)
            }
        }
    }

    pub async fn comments_reporting(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
        pages: &CommentPageReport,
    ) -> Result<ProviderCommentPage, Error> {
        let Self::GitHub(adapter) = self else {
            return self.comments(repository, number, cursor).await;
        };
        require_single_page(&cursor)?;
        let report = |threads: &[GithubReviewThread]| pages(thread_dtos(threads)?);
        github_page(adapter.conversation_reporting(repository, number, &report).await?)
    }

    async fn conversation(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<GithubConversation, Error> {
        match self {
            Self::GitHub(adapter) => adapter.conversation(repository, number).await,
            Self::Forgejo(adapter) => adapter.conversation(repository, number).await,
            Self::GitLab(_) => Err(unsupported(identity::ProviderKind::GitLab)),
        }
    }

    pub async fn comments_if_changed(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        cursor: PageCursor,
        since: Option<i64>,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<ProviderCommentPage>, Error> {
        let since = since.map(Timestamp::from_epoch_seconds).transpose()?;
        match self {
            Self::GitHub(adapter) => {
                github_comment_delta(adapter, repository, number, cursor, since.as_ref()).await
            }
            Self::GitLab(adapter) => adapter
                .discussions_since(repository, number, cursor, since.as_ref(), validator)
                .await?
                .try_map(gitlab_comment_page),
            Self::Forgejo(_) => Ok(ConditionalFetch::Fresh {
                value: self.comments(repository, number, cursor).await?,
                validator: None,
                server_at: Some(SystemClock.unix_seconds()?),
            }),
        }
    }

    pub async fn change_standing(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<domain::ChangeStanding, Error> {
        match self {
            Self::GitHub(adapter) => adapter.change_standing(repository, number).await,
            Self::GitLab(adapter) => adapter.change_standing(repository, number).await,
            Self::Forgejo(adapter) => adapter.change_standing(repository, number).await,
        }
    }

    pub async fn head_pipeline(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<Option<Option<domain::HeadPipeline>>, Error> {
        match self {
            Self::GitLab(adapter) => {
                adapter.head_pipeline(repository, number, expected_head).await.map(Some)
            }
            Self::GitHub(_) | Self::Forgejo(_) => Ok(None),
        }
    }

    pub async fn unpassed_head_runs(
        &self,
        repository: &identity::RepositoryIdentity,
        expected_head: &str,
    ) -> Result<Vec<ProviderCheck>, Error> {
        match self {
            Self::GitHub(adapter) => {
                let runs = adapter.unpassed_head_runs(repository, expected_head).await?;
                Ok(runs.into_iter().map(check_dto).collect())
            }
            Self::GitLab(_) | Self::Forgejo(_) => Ok(Vec::new()),
        }
    }

    pub async fn pipeline_jobs(
        &self,
        repository: &identity::RepositoryIdentity,
        pipeline: &domain::HeadPipeline,
        cursor: PageCursor,
    ) -> Result<ProviderCheckPage, Error> {
        match self {
            Self::GitLab(adapter) => {
                let page = adapter.jobs(repository, pipeline.id, &pipeline.sha, cursor).await?;
                Ok(check_page(page, Vec::new()))
            }
            Self::GitHub(_) | Self::Forgejo(_) => Err(unsupported(self.scope().instance().kind())),
        }
    }

    pub async fn checks_if_changed(
        &self,
        repository: &identity::RepositoryIdentity,
        request: &domain::ChangeRequest,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<ProviderCheckPages>, Error> {
        match self {
            Self::GitHub(adapter) => {
                let (runs_tag, statuses_tag) = split_check_validator(validator)?;
                let runs =
                    adapter.check_runs_if_changed(repository, &request.head_oid, runs_tag).await?;
                let statuses = adapter
                    .commit_statuses_if_changed(repository, &request.head_oid, statuses_tag)
                    .await?;
                if let (
                    ConditionalFetch::NotModified { server_at: runs_at },
                    ConditionalFetch::NotModified { server_at: statuses_at },
                ) = (&runs, &statuses)
                {
                    return Ok(ConditionalFetch::NotModified {
                        server_at: runs_at.iter().chain(statuses_at).copied().max(),
                    });
                }
                let (runs, runs_tag, runs_at) = refreshed_check_value(
                    runs,
                    adapter.check_runs_if_changed(repository, &request.head_oid, None),
                )
                .await?;
                let (statuses, statuses_tag, statuses_at) = refreshed_check_value(
                    statuses,
                    adapter.commit_statuses_if_changed(repository, &request.head_oid, None),
                )
                .await?;
                Ok(ConditionalFetch::Fresh {
                    value: ProviderCheckPages {
                        runs: check_page(runs.page, runs.errors),
                        statuses: check_page(statuses, Vec::new()),
                    },
                    validator: join_check_validator(runs_tag, statuses_tag),
                    server_at: runs_at.into_iter().chain(statuses_at).max(),
                })
            }
            Self::GitLab(_) | Self::Forgejo(_) => {
                let runs = self.checks(repository, request, PageCursor::First, false).await?;
                let statuses = self.checks(repository, request, PageCursor::First, true).await?;
                Ok(ConditionalFetch::Fresh {
                    value: ProviderCheckPages { runs, statuses },
                    validator: None,
                    server_at: Some(SystemClock.unix_seconds()?),
                })
            }
        }
    }

    pub async fn checks(
        &self,
        repository: &identity::RepositoryIdentity,
        request: &domain::ChangeRequest,
        cursor: PageCursor,
        statuses: bool,
    ) -> Result<ProviderCheckPage, Error> {
        let (page, errors) = match self {
            Self::Forgejo(_) if !statuses => {
                return Ok(crate::provider_commands::empty_check_page());
            }
            Self::Forgejo(adapter) => (
                adapter.rest().commit_statuses(repository, &request.head_oid, cursor).await?,
                Vec::new(),
            ),
            Self::GitHub(adapter) => {
                if statuses {
                    (
                        adapter.commit_statuses(repository, &request.head_oid, cursor).await?,
                        Vec::new(),
                    )
                } else {
                    let checks = adapter.check_runs(repository, &request.head_oid, cursor).await?;
                    (checks.page, checks.errors)
                }
            }
            Self::GitLab(adapter) => {
                if statuses {
                    (
                        adapter.commit_statuses(repository, &request.head_oid, cursor).await?,
                        Vec::new(),
                    )
                } else {
                    let read = adapter
                        .merge_request_pipelines(
                            repository,
                            request.number,
                            &request.head_oid,
                            cursor,
                        )
                        .await?;
                    let mut page = check_page(read.page, Vec::new());
                    for pipeline in &mut page.items {
                        pipeline.superseded = read.superseded.contains(&pipeline.id);
                    }
                    return Ok(ProviderCheckPage { diagnostics: read.uncounted, ..page });
                }
            }
        };
        Ok(check_page(page, errors))
    }

    pub async fn approvals(
        &self,
        repository: &identity::RepositoryIdentity,
        number: u64,
    ) -> Result<CapabilityOutcome<()>, Error> {
        match self {
            Self::GitLab(adapter) => match adapter.approvals(repository, number).await? {
                CapabilityOutcome::Available(_) => Ok(CapabilityOutcome::Available(())),
                CapabilityOutcome::Unavailable { capability, detail } => {
                    Ok(CapabilityOutcome::Unavailable { capability, detail })
                }
            },
            Self::GitHub(_) => Err(invalid(GITHUB_APPROVALS_UNSUPPORTED)),
            Self::Forgejo(_) => Err(unsupported(identity::ProviderKind::Forgejo)),
        }
    }

    pub async fn job_log(
        &self,
        repository: &identity::RepositoryIdentity,
        check_id: &str,
        search_query: Option<&str>,
    ) -> Result<domain::JobLog, Error> {
        let outcome = match self {
            Self::GitHub(adapter) => adapter.job_log(repository, check_id, search_query).await?,
            Self::GitLab(adapter) => adapter.job_log(repository, check_id, search_query).await?,
            Self::Forgejo(_) => {
                return Err(refusal(identity::ProviderKind::Forgejo, CHECK_LOG_NOT_OFFERED));
            }
        };
        match outcome {
            CapabilityOutcome::Available(log) => Ok(log),
            CapabilityOutcome::Unavailable { .. } => Err(Error::ProviderJobLogUnavailable),
        }
    }
}

fn unsupported(kind: identity::ProviderKind) -> Error {
    refusal(kind, providers::contract::capability::UNSUPPORTED_CAPABILITY)
}

fn refusal(kind: identity::ProviderKind, detail: &str) -> Error {
    Error::Provider { provider: kind.label().to_string(), detail: detail.to_string() }
        .with_dispatch_phase(shared_errors::DispatchPhase::PreSend)
}

fn diff_status(kind: domain::FileChangeKind) -> shared_types::DiffFileStatus {
    use domain::FileChangeKind as Kind;
    use shared_types::DiffFileStatus as Status;
    match kind {
        Kind::Added => Status::Added,
        Kind::Modified => Status::Modified,
        Kind::Removed => Status::Deleted,
        Kind::Renamed => Status::Renamed,
        Kind::Copied => Status::Copied,
        Kind::TypeChanged => Status::TypeChanged,
    }
}

fn file_dto(value: domain::ChangedFile) -> ProviderChangedFile {
    ProviderChangedFile {
        path: value.path,
        previous_path: value.previous_path,
        mode_change: value.mode_change,
        kind: diff_status(value.kind),
        additions: value.additions,
        deletions: value.deletions,
        binary: value.binary,
        patch: value.patch,
        blob_oid: value.blob_oid,
        patch_gap: value.patch_gap,
    }
}

fn thread_dtos(threads: &[GithubReviewThread]) -> Result<Vec<ProviderReviewComment>, Error> {
    conversation_dtos(GithubConversation {
        threads: threads.to_vec(),
        reviews: Vec::new(),
        pending_review: None,
        issue_comments: Vec::new(),
        unread_reviews: 0,
    })
}

fn conversation_dtos(
    conversation: GithubConversation,
) -> Result<Vec<ProviderReviewComment>, Error> {
    let mut items = Vec::new();
    for thread in conversation.threads {
        for comment in thread.comments {
            let mut item =
                comment_dto(comment.comment, Some(thread.id.clone()), Some(thread.resolved));
            apply_comment_detail(&mut item, comment.detail);
            apply_thread_detail(&mut item, &thread.detail);
            items.push(item);
        }
    }
    for review in conversation.reviews {
        if review.body.is_empty()
            && !matches!(
                review.verdict,
                domain::ReviewVerdict::Approved | domain::ReviewVerdict::ChangesRequested
            )
        {
            continue;
        }
        let node_id = review.node_id.ok_or_else(|| invalid(GITHUB_REVIEW_SUMMARY_UNIDENTIFIED))?;
        let thread_id = format!("{REVIEW_SUMMARY_THREAD_PREFIX}{}", review.id);
        let created_at =
            review.submitted_at.ok_or_else(|| invalid(GITHUB_REVIEW_SUMMARY_UNDATED))?;
        let summary = domain::ReviewComment {
            id: review.id,
            author: review.author,
            body: review.body,
            created_at,
            anchor: None,
            issue_note: false,
        };
        let mut item = comment_dto(summary, Some(thread_id), None);
        item.last_edited_at = review.last_edited_at.map(|timestamp| timestamp.as_str().to_owned());
        item.head_oid = review.commit_oid;
        item.kind = Some(ProviderCommentKind::ReviewSummary);
        item.review_state = Some(review.verdict.into());
        item.review_id = Some(node_id.clone());
        item.node_id = Some(node_id);
        items.push(item);
    }
    for comment in conversation.issue_comments {
        let thread_id = format!("{ISSUE_COMMENT_THREAD_PREFIX}{}", comment.comment.id);
        let mut item = comment_dto(comment.comment, Some(thread_id), None);
        item.kind = Some(ProviderCommentKind::IssueComment);
        apply_comment_detail(&mut item, comment.detail);
        items.push(item);
    }
    Ok(items)
}

fn apply_comment_detail(item: &mut ProviderReviewComment, detail: GithubCommentDetail) {
    item.node_id = detail.node_id;
    item.author.kind = detail.author_kind;
    item.author_association = detail.author_association;
    item.review_id = detail.review_id;
    item.review_state = detail.review_state;
    item.last_edited_at = detail.last_edited_at;
    item.diff_hunk = detail.diff_hunk;
    item.start_line = detail.start_line;
    item.original_line = detail.original_line;
    item.subject = detail.subject;
    item.minimized = detail.minimized;
    item.reactions = detail.reactions;
    item.permissions = detail.permissions;
}

fn apply_thread_detail(item: &mut ProviderReviewComment, detail: &GithubThreadDetail) {
    item.outdated = detail.outdated;
    item.collapsed = detail.collapsed;
    item.resolved_by = detail.resolved_by.clone();
    item.viewer_can_resolve = detail.viewer_can_resolve;
    item.viewer_can_reply = detail.viewer_can_reply;
}

fn diff_side_dto(side: domain::DiffSide) -> DiffSide {
    match side {
        domain::DiffSide::Original => DiffSide::Old,
        domain::DiffSide::Modified => DiffSide::New,
    }
}

fn comment_dto(
    value: domain::ReviewComment,
    thread_id: Option<String>,
    resolved: Option<bool>,
) -> ProviderReviewComment {
    let (kind, path, line, side, head_oid) = match value.anchor {
        Some(anchor) => (
            Some(ProviderCommentKind::ReviewThreadComment),
            Some(anchor.path),
            anchor.line,
            Some(diff_side_dto(anchor.side)),
            anchor.commit_oid,
        ),
        None => (None, None, None, None, None),
    };
    ProviderReviewComment {
        id: value.id,
        node_id: None,
        kind,
        review_id: None,
        review_state: None,
        author: ProviderActor { login: value.author, kind: None },
        author_association: None,
        body: value.body,
        created_at: value.created_at.as_str().into(),
        last_edited_at: None,
        path,
        line,
        start_line: None,
        original_line: None,
        side,
        diff_hunk: None,
        subject: None,
        head_oid,
        thread_id,
        resolved,
        resolved_by: None,
        outdated: None,
        collapsed: None,
        minimized: None,
        reactions: Vec::new(),
        permissions: None,
        viewer_can_resolve: None,
        viewer_can_reply: None,
    }
}

fn check_dto(value: domain::CheckRun) -> ProviderCheck {
    ProviderCheck {
        id: value.id,
        name: value.name,
        workflow: value.workflow,
        job_id: value.job_id,
        status: format!("{:?}", value.status).to_ascii_lowercase(),
        conclusion: value
            .conclusion
            .map(|conclusion| format!("{conclusion:?}").to_ascii_lowercase()),
        head_oid: value.head_oid,
        web_url: value.web_url,
        started_at: value.started_at.map(|time| time.as_str().to_owned()),
        completed_at: value.completed_at.map(|time| time.as_str().to_owned()),
        run_id: value.run_id,
        run_number: value.run_number,
        attempt: value.attempt,
        failure_excerpt: value.failure_excerpt,
        superseded: false,
    }
}

pub struct SessionDependencies {
    pub oauth_credentials: Arc<dyn OAuthCredentialStore>,
    pub metadata: Arc<dyn OAuthMetadataSink>,
    pub clock: Arc<dyn Clock>,
    pub refresh_limiter: Arc<RefreshLimiter>,
    pub refresh_lock: Arc<dyn OAuthRefreshLock>,
}

pub fn oauth_refresh_limiter(clock: Arc<dyn Clock>) -> Result<Arc<RefreshLimiter>, Error> {
    Ok(Arc::new(RefreshLimiter::new(
        MAX_REFRESH_CONCURRENCY,
        std::time::Duration::from_secs(MIN_REFRESH_INTERVAL_SECONDS),
        clock,
    )?))
}

pub enum AdapterCredential<'a> {
    Stored { credentials: &'a dyn ApiCredentialStore, sessions: &'a SessionDependencies },
    Supplied(ApiToken),
}

pub struct RestoredAdapter {
    pub adapter: Adapter,
    pub session: Option<Arc<OAuthSession>>,
}

pub trait ProviderTransportFactory: Send + Sync {
    fn for_profile(&self, profile: &ProviderProfile) -> Result<Arc<dyn HttpTransport>, Error>;
}

pub struct SystemProviderTransportFactory;

impl ProviderTransportFactory for SystemProviderTransportFactory {
    fn for_profile(&self, profile: &ProviderProfile) -> Result<Arc<dyn HttpTransport>, Error> {
        Ok(Arc::new(ReqwestTransport::new(TransportConfig {
            proxy: profile.proxy.clone(),
            trusted_root_pem: profile
                .trusted_root_pem
                .iter()
                .map(|pem| pem.as_bytes().to_vec())
                .collect(),
            ..TransportConfig::default()
        })?))
    }
}

pub fn restore_adapter(
    profile: &ProviderProfile,
    credential: AdapterCredential<'_>,
    caller: SpendCaller,
) -> Result<RestoredAdapter, Error> {
    let transport = SystemProviderTransportFactory.for_profile(profile)?;
    restore_adapter_with_transport(profile, credential, transport, caller)
}

pub fn restore_adapter_with_transport(
    profile: &ProviderProfile,
    credential: AdapterCredential<'_>,
    transport: Arc<dyn HttpTransport>,
    caller: SpendCaller,
) -> Result<RestoredAdapter, Error> {
    let scope = profile_scope(profile)?;
    let scheme = match (profile.account.kind, profile.token_kind) {
        (ProviderKind::GitLab, ProviderTokenKind::PersonalAccess) => AuthScheme::GitLabPrivateToken,
        _ => AuthScheme::Bearer,
    };
    let bind = |token: ApiToken| {
        BoundCredential::new(scope.clone(), scope.instance().origin().clone(), scheme, token)
    };
    let (client, session) = match (credential, &profile.oauth) {
        (AdapterCredential::Supplied(token), _) => {
            (ApiClient::new(bind(token)?, transport, caller)?, None)
        }
        (AdapterCredential::Stored { credentials, .. }, None) => (
            ApiClient::new(bind(credentials.load(&scope)?)?, transport, caller)?
                .with_credential_source(CredentialSource::Stored)?,
            None,
        ),
        (AdapterCredential::Stored { sessions, .. }, Some(record)) => {
            let (session, token) = OAuthSession::restore(OAuthSessionParts {
                scope: scope.clone(),
                config: OAuthClientConfig::new(scope.instance().kind(), &record.client_id)?,
                grant: record.grant,
                scopes: record.scopes.clone(),
                credentials: Arc::clone(&sessions.oauth_credentials),
                metadata: Arc::clone(&sessions.metadata),
                transport: Arc::clone(&transport),
                clock: Arc::clone(&sessions.clock),
                refresh_limiter: Arc::clone(&sessions.refresh_limiter),
                refresh_lock: Some(Arc::clone(&sessions.refresh_lock)),
            })?;
            let session = Arc::new(session);
            let client = ApiClient::new(bind(token)?, transport, caller)?
                .with_credential_source(CredentialSource::Stored)?
                .with_session(Arc::clone(&session))?;
            (client, Some(session))
        }
    };
    Ok(RestoredAdapter { adapter: Adapter::for_kind(scope.instance().kind(), client)?, session })
}

pub fn review_permitted(kind: identity::ProviderKind, granted: Option<&[String]>) -> bool {
    let required = match kind {
        identity::ProviderKind::GitHub => GITHUB_REVIEW_SCOPE,
        identity::ProviderKind::GitLab => GITLAB_REVIEW_SCOPE,
        identity::ProviderKind::Forgejo => return true,
    };
    match granted {
        None => true,
        Some(scopes) => scopes.iter().any(|scope| scope == required),
    }
}

pub struct ReviewSubmission {
    pub number: u64,
    pub expected_head: String,
    pub expected_base: Option<String>,
    pub verdict: domain::ReviewVerdict,
    pub body: String,
    pub comments: Vec<domain::DraftComment>,
}

fn pending_review_holds(
    threads: &[GithubReviewThread],
    review_id: &str,
    draft: &domain::DraftComment,
) -> bool {
    threads.iter().flat_map(|thread| &thread.comments).any(|held| {
        held.detail.review_id.as_deref() == Some(review_id)
            && held.comment.body == draft.body
            && held.detail.start_line == draft.start_line
            && held.comment.anchor.as_ref().is_some_and(|anchor| {
                anchor.path == draft.path
                    && anchor.side == draft.side
                    && anchor.line == Some(draft.line)
            })
    })
}

async fn submit_viewer_pending_review(
    adapter: &GithubAdapter,
    repository: &identity::RepositoryIdentity,
    submission: ReviewSubmission,
    pending: ProviderPendingReview,
    threads: &[GithubReviewThread],
) -> Result<ProviderReviewReceipt, Error> {
    let ReviewSubmission { number, expected_head, verdict, body, comments, .. } = submission;
    if pending.commit_oid != expected_head {
        return Err(invalid(PENDING_REVIEW_HEAD_MISMATCH));
    }
    let mut written = false;
    for comment in &comments {
        if pending_review_holds(threads, &pending.review_id, comment) {
            continue;
        }
        let side = diff_side_dto(comment.side);
        let anchor = ProviderThreadAnchor::Line {
            side,
            line: comment.line,
            start_line: comment.start_line,
            start_side: comment.start_line.map(|_| side),
        };
        let outcome = adapter
            .create_review_thread(
                repository,
                number,
                &expected_head,
                ReviewThreadDraft { path: &comment.path, anchor: &anchor, body: &comment.body },
                Some(&pending.review_id),
            )
            .await
            .map_err(|source| partial_review_error(source, written))?;
        if matches!(outcome, domain::WriteOutcome::Uncertain { .. }) {
            return Ok(receipt(outcome, CONFIRMED_COMMENT_DETAIL, |node| Some(node.id)));
        }
        written = true;
    }
    let body = Some(body.as_str()).filter(|body| !body.trim().is_empty());
    Ok(receipt(
        adapter
            .submit_pending_review(
                repository,
                number,
                &expected_head,
                &pending.review_id,
                verdict,
                body,
            )
            .await
            .map_err(|source| partial_review_error(source, written))?,
        CONFIRMED_REVIEW_DETAIL,
        |node| Some(node.id),
    ))
}

pub async fn submit_review(
    adapter: &Adapter,
    can_review: bool,
    repository: &ProviderRepository,
    submission: ReviewSubmission,
) -> Result<ProviderReviewReceipt, Error> {
    let ReviewSubmission { number, expected_head, expected_base, verdict, body, comments } =
        submission;
    if !can_review {
        return Err(invalid(READ_ONLY_OAUTH));
    }
    let repository = repository_identity(adapter.scope(), repository)?;
    match adapter {
        Adapter::GitHub(adapter) => {
            let GithubConversation { threads, pending_review, .. } =
                unsent(adapter.conversation(&repository, number).await)?;
            match pending_review {
                Some(pending) => {
                    submit_viewer_pending_review(
                        adapter,
                        &repository,
                        ReviewSubmission {
                            number,
                            expected_head,
                            expected_base,
                            verdict,
                            body,
                            comments,
                        },
                        unsent(pending_review_dto(pending))?,
                        &threads,
                    )
                    .await
                }
                None => Ok(receipt(
                    adapter
                        .submit_review(
                            &repository,
                            number,
                            &expected_head,
                            domain::ReviewDraft {
                                body,
                                verdict,
                                commit_oid: Some(expected_head.clone()),
                                comments,
                            },
                        )
                        .await?,
                    CONFIRMED_REVIEW_DETAIL,
                    |review| Some(review.id),
                )),
            }
        }
        Adapter::GitLab(adapter) => {
            match verdict {
                domain::ReviewVerdict::Commented => {}
                domain::ReviewVerdict::Approved if body.trim().is_empty() => {}
                domain::ReviewVerdict::Approved => {
                    return Err(invalid(GITLAB_APPROVAL_BODY_UNSUPPORTED));
                }
                domain::ReviewVerdict::ChangesRequested => {
                    return Err(invalid(GITLAB_CHANGES_UNSUPPORTED));
                }
                domain::ReviewVerdict::Pending | domain::ReviewVerdict::Dismissed => {
                    return Err(invalid(GITLAB_VERDICT_UNSUPPORTED));
                }
            }
            domain::ReviewDraft {
                body: body.clone(),
                verdict,
                commit_oid: Some(expected_head.clone()),
                comments: comments.clone(),
            }
            .validated()?;
            submit_gitlab_review(
                adapter,
                &repository,
                GitlabReview { number, expected_base, expected_head, verdict, body, comments },
            )
            .await
        }
        Adapter::Forgejo(adapter) => {
            let draft = domain::ReviewDraft {
                body,
                verdict,
                commit_oid: Some(expected_head.clone()),
                comments,
            };
            Ok(receipt(
                adapter.submit_review(&repository, number, &expected_head, draft).await?,
                CONFIRMED_REVIEW_DETAIL,
                |review| Some(review.id),
            ))
        }
    }
}

pub struct NewPullRequest {
    pub source: String,
    pub fork: Option<ProviderRepository>,
    pub target: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

pub async fn open_pull_request(
    adapter: &Adapter,
    can_write: bool,
    repository: &ProviderRepository,
    new: &NewPullRequest,
) -> Result<Option<u64>, Error> {
    if !can_write {
        return Err(invalid(READ_ONLY_OAUTH));
    }
    let repository = repository_identity(adapter.scope(), repository)?;
    let NewPullRequest { source, fork, target, title, body, draft } = new;
    let fork = fork.as_ref().map(|fork| repository_identity(adapter.scope(), fork)).transpose()?;
    let outcome = match &fork {
        Some(fork) => {
            adapter
                .create_fork_change_request(
                    &repository,
                    (fork, source),
                    target,
                    title,
                    body,
                    *draft,
                )
                .await?
        }
        None => {
            adapter.create_change_request(&repository, source, target, title, body, *draft).await?
        }
    };
    Ok(match outcome {
        domain::WriteOutcome::Confirmed(created)
        | domain::WriteOutcome::ConfirmedWithFault { value: created, .. } => {
            (created.source.ref_name == *source && created.target.ref_name == *target)
                .then_some(created.number)
        }
        domain::WriteOutcome::Uncertain { .. } => None,
    })
}

pub async fn pull_request_action(
    adapter: &Adapter,
    can_write: bool,
    repository: &ProviderRepository,
    number: u64,
    expected_head: &str,
    action: &ProviderPullRequestAction,
) -> Result<ProviderPullRequestActionReceipt, Error> {
    if !can_write {
        return Err(invalid(READ_ONLY_OAUTH));
    }
    let repository = repository_identity(adapter.scope(), repository)?;
    let outcome = adapter.pull_request_action(&repository, number, expected_head, action).await?;
    Ok(action_receipt(outcome, action_confirmed_detail(action)))
}

pub fn issue_comment_outcome(
    outcome: domain::WriteOutcome<shared_types::IssueComment>,
) -> ProviderIssueCommentOutcome {
    match outcome {
        domain::WriteOutcome::Confirmed(comment)
        | domain::WriteOutcome::ConfirmedWithFault { value: comment, .. } => {
            ProviderIssueCommentOutcome::Posted { comment }
        }
        domain::WriteOutcome::Uncertain { detail } => {
            ProviderIssueCommentOutcome::Uncertain { detail }
        }
    }
}

pub async fn post_provider_issue_comment(
    adapter: &Adapter,
    can_write: bool,
    request: ProviderIssueCommentRequest,
) -> Result<ProviderIssueCommentOutcome, Error> {
    if !can_write {
        return Err(invalid(READ_ONLY_OAUTH));
    }
    let repository = repository_identity(adapter.scope(), &request.repository)?;
    let outcome = adapter.comment_on_issue(&repository, request.number, &request.body).await?;
    Ok(issue_comment_outcome(outcome))
}

enum TargetScope {
    Thread,
    Comment,
    PendingReview,
    SubmittedReview,
    AnyReview,
}

macro_rules! provider_comment_writes {
    ($($variant:ident($request:ty) => $capability:ident),+ $(,)?) => {
        #[derive(Clone, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "camelCase", tag = "verb", content = "request")]
        pub enum ProviderCommentWrite {
            $($variant($request),)+
        }

        impl ProviderCommentWrite {
            pub fn repository(&self) -> &ProviderRepository {
                match self {
                    $(Self::$variant(request) => &request.repository,)+
                }
            }

            pub fn number(&self) -> u64 {
                match self {
                    $(Self::$variant(request) => request.number,)+
                }
            }

            fn capability(&self) -> Capability {
                match self {
                    $(Self::$variant(_) => Capability::$capability,)+
                }
            }
        }
    };
}

provider_comment_writes! {
    Reply(ProviderReplyRequest) => ReviewCommentReply,
    Resolve(ProviderResolveThreadRequest) => ReviewThreadResolve,
    Edit(ProviderEditCommentRequest) => ReviewCommentEdit,
    Delete(ProviderDeleteCommentRequest) => ReviewCommentDelete,
    React(ProviderReactRequest) => ReviewCommentReaction,
    Minimize(ProviderMinimizeRequest) => ReviewCommentMinimize,
    NewThread(ProviderNewThreadRequest) => ReviewThreadCreate,
    IssueComment(ProviderIssueCommentRequest) => IssueCommentCreate,
    StartPending(ProviderStartPendingRequest) => ReviewPendingCreate,
    SubmitPending(ProviderSubmitPendingRequest) => ReviewPendingSubmit,
    DismissReview(ProviderDismissReviewRequest) => ReviewDismiss,
}

impl ProviderCommentWrite {
    pub fn target(&self) -> Option<&str> {
        match self {
            Self::Reply(request) => Some(&request.thread_id),
            Self::Resolve(request) => Some(&request.thread_id),
            Self::Edit(request) => Some(&request.comment_id),
            Self::Delete(request) => Some(&request.comment_id),
            Self::React(request) => Some(&request.comment_id),
            Self::Minimize(request) => Some(&request.comment_id),
            Self::SubmitPending(request) => Some(&request.review_id),
            Self::DismissReview(request) => Some(&request.review_id),
            Self::NewThread(_) | Self::IssueComment(_) | Self::StartPending(_) => None,
        }
    }

    fn target_scope(&self) -> TargetScope {
        match self {
            Self::Reply(_) | Self::Resolve(_) => TargetScope::Thread,
            Self::Edit(ProviderEditCommentRequest {
                kind: ProviderCommentKind::ReviewSummary,
                ..
            }) => TargetScope::AnyReview,
            Self::Delete(ProviderDeleteCommentRequest {
                kind: ProviderCommentKind::ReviewSummary,
                ..
            })
            | Self::SubmitPending(_) => TargetScope::PendingReview,
            Self::DismissReview(_) => TargetScope::SubmittedReview,
            _ => TargetScope::Comment,
        }
    }
}

pub async fn write_review_comment(
    adapter: &Adapter,
    can_write: bool,
    write: ProviderCommentWrite,
) -> Result<ProviderReviewReceipt, Error> {
    if !can_write {
        return Err(invalid(READ_ONLY_OAUTH));
    }
    adapter.capabilities().require(write.capability())?;
    match &write {
        ProviderCommentWrite::Edit(ProviderEditCommentRequest { kind, .. })
        | ProviderCommentWrite::Delete(ProviderDeleteCommentRequest { kind, .. })
            if !matches!(
                kind,
                ProviderCommentKind::ReviewThreadComment | ProviderCommentKind::ReviewSummary
            ) =>
        {
            return Err(invalid(REVIEW_COMMENT_KIND_UNSUPPORTED));
        }
        ProviderCommentWrite::Minimize(ProviderMinimizeRequest {
            change: ProviderMinimizeChange::Unminimize,
            ..
        }) => return Err(invalid(UNMINIMIZE_UNAVAILABLE)),
        _ => {}
    }
    let repository = repository_identity(adapter.scope(), write.repository())?;
    if let ProviderCommentWrite::Reply(request) = &write {
        require_reply_head(adapter, &repository, request).await?;
    }
    if let Adapter::GitLab(gitlab) = adapter {
        return write_gitlab_comment(gitlab, &repository, write).await;
    }
    let mut review_id = None;
    if let Some(target) = write.target() {
        let conversation = adapter.conversation(&repository, write.number()).await?;
        if !conversation_contains(&conversation, target, write.target_scope()) {
            return Err(invalid(COMMENT_NOT_IN_PULL_REQUEST));
        }
        if let ProviderCommentWrite::SubmitPending(request) = &write {
            let pending_commit = conversation
                .pending_review
                .as_ref()
                .and_then(|review| review.commit_oid.as_deref());
            if pending_commit != Some(request.expected_head.as_str()) {
                return Err(invalid(PENDING_REVIEW_HEAD_MISMATCH));
            }
        }
        review_id = conversation
            .threads
            .into_iter()
            .flat_map(|thread| thread.comments)
            .find(|comment| comment.detail.node_id.as_deref() == Some(target))
            .and_then(|comment| comment.detail.review_id);
    }
    let github = match adapter {
        Adapter::GitHub(github) => github,
        Adapter::Forgejo(forgejo) => {
            return write_forgejo_comment(forgejo, &repository, write, review_id).await;
        }
        Adapter::GitLab(_) => return Err(unsupported(identity::ProviderKind::GitLab)),
    };
    let outcome = match write {
        ProviderCommentWrite::Reply(request) => {
            github.reply_to_review_thread(&request.thread_id, &request.body, None).await?
        }
        ProviderCommentWrite::Resolve(request) if request.resolved => {
            github.resolve_review_thread(&request.thread_id).await?
        }
        ProviderCommentWrite::Resolve(request) => {
            github.unresolve_review_thread(&request.thread_id).await?
        }
        ProviderCommentWrite::Edit(request)
            if request.kind == ProviderCommentKind::ReviewSummary =>
        {
            github.update_review_body(&request.comment_id, &request.body).await?
        }
        ProviderCommentWrite::Edit(request) => {
            github.edit_review_comment(&request.comment_id, &request.body).await?
        }
        ProviderCommentWrite::Delete(request)
            if request.kind == ProviderCommentKind::ReviewSummary =>
        {
            github.delete_pending_review(&request.comment_id).await?
        }
        ProviderCommentWrite::Delete(request) => {
            github.delete_review_comment(&request.comment_id).await?
        }
        ProviderCommentWrite::StartPending(request) => {
            github
                .create_pending_review(
                    &repository,
                    request.number,
                    &request.expected_head,
                    request.body.as_deref(),
                )
                .await?
        }
        ProviderCommentWrite::SubmitPending(request) => {
            github
                .submit_pending_review(
                    &repository,
                    request.number,
                    &request.expected_head,
                    &request.review_id,
                    review_verdict(request.action),
                    request.body.as_deref(),
                )
                .await?
        }
        ProviderCommentWrite::DismissReview(request) => {
            github.dismiss_review(&request.review_id, &request.message).await?
        }
        ProviderCommentWrite::React(request) => {
            let content = reaction_content(request.content);
            if request.add {
                github.add_comment_reaction(&request.comment_id, content).await?
            } else {
                github.remove_comment_reaction(&request.comment_id, content).await?
            }
        }
        ProviderCommentWrite::Minimize(ProviderMinimizeRequest {
            comment_id,
            change: ProviderMinimizeChange::Minimize { classifier },
            ..
        }) => {
            let outcome =
                github.minimize_comment(&comment_id, minimize_classifier(classifier)).await?;
            minimized_node(outcome, comment_id)
        }
        ProviderCommentWrite::Minimize(_) => return Err(invalid(UNMINIMIZE_UNAVAILABLE)),
        ProviderCommentWrite::NewThread(request) => {
            github
                .create_review_thread(
                    &repository,
                    request.number,
                    &request.expected_head,
                    ReviewThreadDraft {
                        path: &request.path,
                        anchor: &request.anchor,
                        body: &request.body,
                    },
                    None,
                )
                .await?
        }
        ProviderCommentWrite::IssueComment(request) => {
            github.create_issue_comment(&repository, request.number, &request.body).await?
        }
    };
    Ok(receipt(outcome, CONFIRMED_COMMENT_DETAIL, |node| Some(node.id)))
}

async fn require_reply_head(
    adapter: &Adapter,
    repository: &identity::RepositoryIdentity,
    request: &ProviderReplyRequest,
) -> Result<(), Error> {
    if adapter.request(repository, request.number).await?.head_oid == request.expected_head {
        Ok(())
    } else {
        Err(Error::ReviewHeadChanged { reason: REVIEW_HEAD_CHANGED.to_owned() })
    }
}

async fn write_gitlab_comment(
    gitlab: &GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    write: ProviderCommentWrite,
) -> Result<ProviderReviewReceipt, Error> {
    let number = write.number();
    let body = match &write {
        ProviderCommentWrite::Reply(request) => Some(&request.body),
        ProviderCommentWrite::Edit(request) => Some(&request.body),
        ProviderCommentWrite::NewThread(request) => Some(&request.body),
        ProviderCommentWrite::IssueComment(request) => Some(&request.body),
        _ => None,
    };
    if body.is_some_and(|body| holds_quick_action(body)) {
        return Err(invalid(GITLAB_QUICK_ACTION_REFUSED));
    }
    let outcome = match write {
        ProviderCommentWrite::Reply(request) => {
            gitlab
                .reply_to_discussion(repository, number, &request.thread_id, &request.body)
                .await?
        }
        ProviderCommentWrite::Resolve(request) => {
            gitlab
                .set_discussion_resolved(repository, number, &request.thread_id, request.resolved)
                .await?
        }
        ProviderCommentWrite::Edit(request)
            if request.kind == ProviderCommentKind::ReviewThreadComment =>
        {
            gitlab
                .edit_merge_request_note(repository, number, &request.comment_id, &request.body)
                .await?
        }
        ProviderCommentWrite::Delete(request)
            if request.kind == ProviderCommentKind::ReviewThreadComment =>
        {
            gitlab.delete_merge_request_note(repository, number, &request.comment_id).await?
        }
        ProviderCommentWrite::IssueComment(request) => {
            gitlab.create_merge_request_note(repository, number, &request.body).await?
        }
        ProviderCommentWrite::NewThread(request) => {
            let ProviderThreadAnchor::Line { side, line, start_line, start_side } = request.anchor
            else {
                return Err(invalid(GITLAB_LINE_ONLY));
            };
            if start_side.is_some_and(|start| start != side) {
                return Err(invalid(GITLAB_LINE_ONLY));
            }
            let draft = domain::DraftComment {
                path: request.path,
                side: match side {
                    DiffSide::Old => domain::DiffSide::Original,
                    DiffSide::New => domain::DiffSide::Modified,
                },
                start_line,
                line,
                body: request.body,
            };
            let note = unsent(
                gitlab_inline_notes(
                    gitlab,
                    repository,
                    number,
                    None,
                    &request.expected_head,
                    vec![draft],
                )
                .await,
            )?
            .pop()
            .ok_or_else(|| invalid(GITLAB_EMPTY_REVIEW))?;
            gitlab.create_discussion(repository, number, note).await?
        }
        _ => return Err(unsupported(identity::ProviderKind::GitLab)),
    };
    Ok(receipt(outcome, CONFIRMED_COMMENT_DETAIL, Some))
}

async fn write_forgejo_comment(
    forgejo: &ForgejoAdapter,
    repository: &identity::RepositoryIdentity,
    write: ProviderCommentWrite,
    review_id: Option<String>,
) -> Result<ProviderReviewReceipt, Error> {
    let number = write.number();
    let outcome = match write {
        ProviderCommentWrite::Reply(request) => {
            forgejo.reply_to_thread(repository, number, &request.thread_id, &request.body).await?
        }
        ProviderCommentWrite::IssueComment(request) => {
            forgejo.create_issue_comment(repository, number, &request.body).await?
        }
        ProviderCommentWrite::NewThread(request) => {
            let draft = ReviewThreadDraft {
                path: &request.path,
                anchor: &request.anchor,
                body: &request.body,
            };
            forgejo.create_review_thread(repository, number, &request.expected_head, draft).await?
        }
        ProviderCommentWrite::Edit(request)
            if request.kind == ProviderCommentKind::ReviewSummary =>
        {
            return Err(invalid(FORGEJO_REVIEW_TEXT_FIXED));
        }
        ProviderCommentWrite::Edit(request) => {
            forgejo.edit_comment(repository, &request.comment_id, &request.body).await?
        }
        ProviderCommentWrite::Delete(request) => {
            let review_id = review_id.ok_or_else(|| invalid(COMMENT_NOT_IN_PULL_REQUEST))?;
            forgejo
                .delete_review_comment(repository, number, &review_id, &request.comment_id)
                .await?
        }
        ProviderCommentWrite::DismissReview(request) => {
            forgejo.dismiss_review(repository, number, &request.review_id, &request.message).await?
        }
        ProviderCommentWrite::StartPending(_)
        | ProviderCommentWrite::SubmitPending(_)
        | ProviderCommentWrite::Resolve(_)
        | ProviderCommentWrite::React(_)
        | ProviderCommentWrite::Minimize(_) => {
            return Err(unsupported(identity::ProviderKind::Forgejo));
        }
    };
    Ok(receipt(outcome, CONFIRMED_COMMENT_DETAIL, |node| Some(node.id)))
}

fn conversation_contains(conversation: &GithubConversation, id: &str, scope: TargetScope) -> bool {
    match scope {
        TargetScope::Thread => conversation.threads.iter().any(|candidate| candidate.id == id),
        TargetScope::Comment => conversation
            .threads
            .iter()
            .flat_map(|candidate| &candidate.comments)
            .chain(&conversation.issue_comments)
            .any(|comment| comment.detail.node_id.as_deref() == Some(id)),
        TargetScope::PendingReview => conversation
            .pending_review
            .as_ref()
            .is_some_and(|review| review.node_id.as_deref() == Some(id)),
        TargetScope::SubmittedReview => submitted_review_contains(conversation, id),
        TargetScope::AnyReview => {
            submitted_review_contains(conversation, id)
                || conversation
                    .pending_review
                    .as_ref()
                    .is_some_and(|review| review.node_id.as_deref() == Some(id))
        }
    }
}

fn submitted_review_contains(conversation: &GithubConversation, id: &str) -> bool {
    conversation.reviews.iter().any(|review| review.node_id.as_deref() == Some(id))
}

pub fn review_verdict(action: ProviderReviewAction) -> domain::ReviewVerdict {
    match action {
        ProviderReviewAction::Comment => domain::ReviewVerdict::Commented,
        ProviderReviewAction::Approve => domain::ReviewVerdict::Approved,
        ProviderReviewAction::RequestChanges => domain::ReviewVerdict::ChangesRequested,
    }
}

fn pending_review_dto(review: domain::ReviewSummary) -> Result<ProviderPendingReview, Error> {
    let review_id = review.node_id.ok_or_else(|| invalid(GITHUB_PENDING_REVIEW_UNIDENTIFIED))?;
    let commit_oid = review.commit_oid.ok_or_else(|| invalid(GITHUB_PENDING_REVIEW_UNPINNED))?;
    Ok(ProviderPendingReview { review_id, commit_oid, body: review.body })
}

fn reaction_content(reaction: ProviderReaction) -> ReactionContent {
    match reaction {
        ProviderReaction::ThumbsUp => ReactionContent::ThumbsUp,
        ProviderReaction::ThumbsDown => ReactionContent::ThumbsDown,
        ProviderReaction::Laugh => ReactionContent::Laugh,
        ProviderReaction::Confused => ReactionContent::Confused,
        ProviderReaction::Heart => ReactionContent::Heart,
        ProviderReaction::Hooray => ReactionContent::Hooray,
        ProviderReaction::Rocket => ReactionContent::Rocket,
        ProviderReaction::Eyes => ReactionContent::Eyes,
    }
}

fn minimize_classifier(classifier: ProviderMinimizeClassifier) -> MinimizeClassifier {
    match classifier {
        ProviderMinimizeClassifier::Abuse => MinimizeClassifier::Abuse,
        ProviderMinimizeClassifier::Duplicate => MinimizeClassifier::Duplicate,
        ProviderMinimizeClassifier::LowQuality => MinimizeClassifier::LowQuality,
        ProviderMinimizeClassifier::OffTopic => MinimizeClassifier::OffTopic,
        ProviderMinimizeClassifier::Outdated => MinimizeClassifier::Outdated,
        ProviderMinimizeClassifier::Resolved => MinimizeClassifier::Resolved,
        ProviderMinimizeClassifier::Spam => MinimizeClassifier::Spam,
    }
}

fn minimized_node(
    outcome: domain::WriteOutcome<()>,
    id: String,
) -> domain::WriteOutcome<MutatedNode> {
    match outcome {
        domain::WriteOutcome::Confirmed(()) => domain::WriteOutcome::Confirmed(MutatedNode { id }),
        domain::WriteOutcome::ConfirmedWithFault { fault, .. } => {
            domain::WriteOutcome::ConfirmedWithFault { value: MutatedNode { id }, fault }
        }
        domain::WriteOutcome::Uncertain { detail } => domain::WriteOutcome::Uncertain { detail },
    }
}

fn action_confirmed_detail(action: &ProviderPullRequestAction) -> &'static str {
    match action {
        ProviderPullRequestAction::Merge { .. } => CONFIRMED_MERGE_DETAIL,
        ProviderPullRequestAction::EnableAutoMerge { .. } => AUTO_MERGE_ENABLED,
        ProviderPullRequestAction::DisableAutoMerge => AUTO_MERGE_DISABLED,
        ProviderPullRequestAction::Enqueue => MERGE_ENQUEUED,
        ProviderPullRequestAction::Dequeue => MERGE_DEQUEUED,
        ProviderPullRequestAction::Close => CONFIRMED_CLOSE_DETAIL,
        ProviderPullRequestAction::Reopen => CONFIRMED_REOPEN_DETAIL,
        ProviderPullRequestAction::MarkReady => CONFIRMED_MARK_READY_DETAIL,
        ProviderPullRequestAction::ConvertToDraft => CONFIRMED_CONVERT_TO_DRAFT_DETAIL,
        ProviderPullRequestAction::RerunFailedChecks => CONFIRMED_RERUN_DETAIL,
        ProviderPullRequestAction::RerunJob { .. } => CONFIRMED_RERUN_JOB_DETAIL,
        ProviderPullRequestAction::RequestReviewers { .. } => CONFIRMED_REVIEWERS_DETAIL,
        ProviderPullRequestAction::RemoveReviewers { .. } => CONFIRMED_REVIEWERS_REMOVED_DETAIL,
        ProviderPullRequestAction::SetLabels { .. } => CONFIRMED_LABELS_DETAIL,
        ProviderPullRequestAction::SetText { .. } => CONFIRMED_TEXT_DETAIL,
    }
}

fn action_receipt(
    outcome: domain::WriteOutcome<()>,
    confirmed_detail: &str,
) -> ProviderPullRequestActionReceipt {
    let review = receipt(outcome, confirmed_detail, |_| None);
    ProviderPullRequestActionReceipt { confirmed: review.confirmed, detail: review.detail }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewPresence {
    Posted { expected: usize },
    NotPosted { expected: usize },
    Partial { posted: usize, expected: usize },
    Staged { staged: usize, expected: usize },
    Undetermined { expected: usize },
}

impl ReviewSubmission {
    pub fn expected_notes(&self, kind: identity::ProviderKind) -> usize {
        let observable = |text: &str| match kind {
            identity::ProviderKind::GitHub | identity::ProviderKind::Forgejo => !text.is_empty(),
            identity::ProviderKind::GitLab => !normalized_note_body(text).is_empty(),
        };
        let inline = self.comments.iter().filter(|comment| observable(&comment.body)).count();
        let summary = usize::from(observable(&self.body));
        let approval = usize::from(self.verdict == domain::ReviewVerdict::Approved);
        inline + summary + approval
    }
}

fn normalized_note_body(text: &str) -> String {
    text.lines()
        .filter(|line| !is_quick_action_line(line))
        .collect::<Vec<_>>()
        .join(LINE_SEPARATOR)
        .trim()
        .to_owned()
}

pub async fn server_clock_seconds(adapter: &Adapter) -> Result<Option<i64>, Error> {
    match adapter {
        Adapter::GitHub(_) | Adapter::Forgejo(_) => Ok(None),
        Adapter::GitLab(adapter) => Ok(adapter.authenticated_user().await?.server_unix_seconds),
    }
}

pub async fn reconcile_review(
    adapter: &Adapter,
    can_review: bool,
    repository: &ProviderRepository,
    submission: ReviewSubmission,
    server_started_at: Option<i64>,
) -> Result<ReviewPresence, Error> {
    if !can_review {
        return Err(invalid(READ_ONLY_OAUTH));
    }
    let repository = repository_identity(adapter.scope(), repository)?;
    match adapter {
        Adapter::GitHub(_) | Adapter::Forgejo(_) => Ok(ReviewPresence::Undetermined {
            expected: submission.expected_notes(identity::ProviderKind::GitHub),
        }),
        Adapter::GitLab(adapter) => {
            reconcile_gitlab_review(adapter, &repository, submission, server_started_at).await
        }
    }
}

fn find_authored_note(
    authored: &[domain::ReviewComment],
    wanted: &str,
    anchored_at: Option<(&domain::DraftComment, &[&str])>,
) -> Option<usize> {
    authored.iter().position(|candidate| {
        normalized_note_body(&candidate.body) == wanted
            && match (&candidate.anchor, anchored_at) {
                (None, None) => true,
                (Some(anchor), Some((comment, heads))) => {
                    anchor.path == comment.path
                        && anchor.side == comment.side
                        && anchor.line == Some(comment.line)
                        && anchor
                            .commit_oid
                            .as_deref()
                            .is_some_and(|commit| heads.contains(&commit))
                }
                _ => false,
            }
    })
}

async fn reconcile_gitlab_review(
    adapter: &GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    submission: ReviewSubmission,
    server_started_at: Option<i64>,
) -> Result<ReviewPresence, Error> {
    let expected = submission.expected_notes(identity::ProviderKind::GitLab);
    let Some(server_started_at) = server_started_at else {
        return Ok(ReviewPresence::Undetermined { expected });
    };
    if expected == 0 {
        return Ok(ReviewPresence::Undetermined { expected });
    }
    let ReviewSubmission { number, expected_head, verdict, body, comments, .. } = submission;
    let user = adapter.authenticated_user().await?;
    let (mut authored, ambiguous): (Vec<_>, Vec<_>) = adapter
        .authored_review_comments(repository, number, &user.username)
        .await?
        .into_iter()
        .filter(|comment| comment.created_at.epoch_seconds() >= server_started_at)
        .partition(|comment| comment.created_at.epoch_seconds() > server_started_at);
    let reading = adapter.review_head_reading(repository, number).await?;
    let anchor_heads = [expected_head.as_str(), reading.tip.as_str()];
    let mut posted = 0usize;
    let mut ambiguous_match = false;
    for comment in &comments {
        let wanted = normalized_note_body(&comment.body);
        if wanted.is_empty() {
            continue;
        }
        if let Some(index) = find_authored_note(&authored, &wanted, Some((comment, &anchor_heads)))
        {
            authored.swap_remove(index);
            posted += 1;
        } else if find_authored_note(&ambiguous, &wanted, Some((comment, &anchor_heads))).is_some()
        {
            ambiguous_match = true;
        }
    }
    let wanted_body = normalized_note_body(&body);
    if !wanted_body.is_empty()
        && let Some(index) = find_authored_note(&authored, &wanted_body, None)
    {
        authored.swap_remove(index);
        posted += 1;
    } else if !wanted_body.is_empty()
        && find_authored_note(&ambiguous, &wanted_body, None).is_some()
    {
        ambiguous_match = true;
    }
    let mut approvals_known = true;
    if verdict == domain::ReviewVerdict::Approved {
        match adapter.approvals(repository, number).await? {
            CapabilityOutcome::Available(state) => {
                if let Some(approval) =
                    state.approvers.iter().find(|approver| approver.username == user.username)
                {
                    match approval.approved_at.as_ref().map(|time| time.epoch_seconds()) {
                        Some(time) if time > server_started_at => posted += 1,
                        Some(time) if time == server_started_at => ambiguous_match = true,
                        Some(_) => {}
                        None => approvals_known = false,
                    }
                }
            }
            CapabilityOutcome::Unavailable { .. } => approvals_known = false,
        }
    }
    if approvals_known && posted == expected {
        return Ok(ReviewPresence::Posted { expected });
    }
    let staged = adapter.pending_draft_note_ids(repository, number).await?.len();
    Ok(if staged > 0 {
        ReviewPresence::Staged { staged, expected }
    } else if ambiguous_match
        || !approvals_known
        || reading.tip != expected_head
        || reading.diff_refs_head != reading.tip
    {
        ReviewPresence::Undetermined { expected }
    } else if posted == 0 {
        ReviewPresence::NotPosted { expected }
    } else {
        ReviewPresence::Partial { posted, expected }
    })
}

struct GitlabReview {
    number: u64,
    expected_base: Option<String>,
    expected_head: String,
    verdict: domain::ReviewVerdict,
    body: String,
    comments: Vec<domain::DraftComment>,
}

async fn submit_gitlab_review(
    adapter: &GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    review: GitlabReview,
) -> Result<ProviderReviewReceipt, Error> {
    let GitlabReview { number, expected_base, expected_head, verdict, body, comments } = review;
    let mut notes = if comments.is_empty() {
        unsent(adapter.verified_review_head(repository, number, &expected_head).await)?;
        Vec::new()
    } else {
        unsent(
            gitlab_inline_notes(
                adapter,
                repository,
                number,
                Some(expected_base.as_deref().ok_or_else(|| invalid(GITLAB_REVIEW_BASE_MISSING))?),
                &expected_head,
                comments,
            )
            .await,
        )?
    };
    if !body.is_empty() {
        notes.push(GitlabDraftNote::body(&body)?);
    }
    let approving = verdict == domain::ReviewVerdict::Approved;
    if notes.is_empty() && !approving {
        return Err(invalid(GITLAB_EMPTY_REVIEW));
    }
    let published = if notes.is_empty() {
        None
    } else {
        Some(receipt(
            adapter
                .publish_review_notes(
                    &workspace_runtime::data_dir::app_data_dir()?,
                    repository,
                    number,
                    &expected_head,
                    notes,
                )
                .await?,
            CONFIRMED_REVIEW_DETAIL,
            |_| None,
        ))
    };
    if let Some(published) = published.as_ref().filter(|receipt| !receipt.confirmed) {
        return Ok(published.clone());
    }
    if approving {
        let approval = adapter
            .approve(repository, number, &expected_head)
            .await
            .map_err(|source| partial_review_error(source, published.is_some()))?;
        return Ok(receipt(approval, CONFIRMED_REVIEW_DETAIL, |_| Some(number.to_string())));
    }
    published.ok_or_else(|| invalid(GITLAB_EMPTY_REVIEW))
}

struct GitlabChangedFile {
    previous_path: Option<String>,
    patch: Option<String>,
}

async fn gitlab_changed_paths(
    adapter: &GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    comments: &[domain::DraftComment],
) -> Result<HashMap<String, GitlabChangedFile>, Error> {
    let wanted: HashSet<&str> = comments.iter().map(|comment| comment.path.as_str()).collect();
    let mut paths = HashMap::with_capacity(wanted.len());
    let mut cursor = PageCursor::First;
    let mut visited = HashSet::new();
    let mut complete = false;
    for _ in 0..MAX_GITLAB_REVIEW_FILE_PAGES {
        let page = adapter.changed_files(repository, number, cursor).await?;
        for file in page.items {
            if wanted.contains(file.path.as_str())
                && paths
                    .insert(
                        file.path,
                        GitlabChangedFile {
                            previous_path: file.previous_path,
                            patch: file.supplied_patch,
                        },
                    )
                    .is_some()
            {
                return Err(invalid(GITLAB_REVIEW_PATH_DUPLICATE));
            }
        }
        match page.next {
            Some(next) if visited.insert(next.to_string()) => cursor = PageCursor::Next(next),
            Some(_) => return Err(invalid(GITLAB_REVIEW_PAGE_REPEATED)),
            None => {
                complete = true;
                break;
            }
        }
    }
    if !complete {
        return Err(invalid(GITLAB_REVIEW_PAGE_LIMIT));
    }
    if paths.len() != wanted.len() {
        return Err(invalid(GITLAB_REVIEW_PATH_MISSING));
    }
    Ok(paths)
}

async fn gitlab_inline_notes(
    adapter: &GitlabAdapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    expected_base: Option<&str>,
    expected_head: &str,
    comments: Vec<domain::DraftComment>,
) -> Result<Vec<GitlabDraftNote>, Error> {
    let version =
        adapter.review_diff_version(repository, number, expected_head, expected_base).await?;
    let paths = gitlab_changed_paths(adapter, repository, number, &comments).await?;
    comments
        .into_iter()
        .map(|comment| {
            let changed =
                paths.get(&comment.path).ok_or_else(|| invalid(GITLAB_REVIEW_PATH_MISSING))?;
            GitlabDraftNote::inline(
                &version,
                comment,
                changed.previous_path.as_deref(),
                changed.patch.as_deref(),
            )
        })
        .collect()
}

fn unsent<T>(read: Result<T, Error>) -> Result<T, Error> {
    read.map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))
}

fn partial_review_error(source: Error, prior_write_confirmed: bool) -> Error {
    if prior_write_confirmed {
        Error::ReviewPartiallySubmitted { source: Box::new(source) }
    } else {
        source
    }
}

fn receipt<T>(
    outcome: domain::WriteOutcome<T>,
    confirmed_detail: &str,
    id: impl FnOnce(T) -> Option<String>,
) -> ProviderReviewReceipt {
    match outcome {
        domain::WriteOutcome::Confirmed(value) => ProviderReviewReceipt {
            confirmed: true,
            receipt_id: id(value),
            detail: format!("{confirmed_detail}."),
        },
        domain::WriteOutcome::ConfirmedWithFault { value, fault } => ProviderReviewReceipt {
            confirmed: true,
            receipt_id: id(value),
            detail: format!("{confirmed_detail}; {fault}"),
        },
        domain::WriteOutcome::Uncertain { detail } => {
            ProviderReviewReceipt { confirmed: false, receipt_id: None, detail }
        }
    }
}

pub fn connected_login(account: &ProviderAccount) -> Option<String> {
    let login = account.login.trim();
    if login.is_empty() {
        return None;
    }
    Some(login.to_string())
}

pub fn account_git_host(scope: &identity::AccountScope) -> Result<store::ProviderHost, Error> {
    store::ProviderHost::parse(scope.instance().web_origin().host())
}

pub fn scope_identity(scope: &identity::AccountScope) -> Result<ConnectedAccountIdentity, Error> {
    let deployment = match scope.instance().deployment() {
        identity::Deployment::Cloud => store::StoredDeployment::Cloud,
        identity::Deployment::SelfHosted => store::StoredDeployment::SelfHosted,
    };
    Ok(ConnectedAccountIdentity {
        provider_kind: stored_provider_kind(scope.instance().kind()),
        deployment,
        host: account_git_host(scope)?,
        origin: scope.instance().web_origin().clone(),
        remote_account_id: scope.account().as_str().to_string(),
    })
}

pub fn account_registration(
    scope: &identity::AccountScope,
    account: &ProviderAccount,
) -> Result<store::ProviderAccountRegistration, Error> {
    let identity = scope_identity(scope)?;
    let credential_reference = CredentialOwner::for_api(scope).reference()?;
    Ok(store::ProviderAccountRegistration {
        provider_kind: identity.provider_kind,
        deployment: identity.deployment,
        host: identity.host,
        origin: identity.origin.canonical(),
        remote_account_id: identity.remote_account_id,
        credential_reference: store::CredentialReference::parse(&credential_reference)?,
        login: connected_login(account),
    })
}

pub async fn adopted_account_registration(
    store: &store::SqlStore,
    scope: &identity::AccountScope,
    account: &ProviderAccount,
) -> Result<store::ProviderAccountRegistration, Error> {
    let registration = account_registration(scope, account)?;
    if let Some(former) = CredentialOwner::for_api(scope).former_reference()? {
        let former = store::CredentialReference::parse(&former)?;
        store.adopt_credential_reference(registration.clone(), former).await?;
    }
    Ok(registration)
}

struct ConflictBackoff {
    retry_after: i64,
    attempts: u32,
}

fn conflict_backoff(
    cached: Option<&store::PullRequestRecord>,
    head_oid: &str,
    now: i64,
) -> Result<ConflictBackoff, Error> {
    let attempted = cached.filter(|record| {
        record.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str)
            == Some(head_oid)
    });
    let Some(record) = attempted else {
        return advance_conflict_backoff(0, now);
    };
    let prior_attempts = record.facts.conflict_attempts;
    if let Some(retry_after) = record.facts.conflict_retry_after.filter(|retry| *retry > now) {
        return Ok(ConflictBackoff { retry_after, attempts: prior_attempts });
    }
    advance_conflict_backoff(prior_attempts, now)
}

fn advance_conflict_backoff(prior_attempts: u32, now: i64) -> Result<ConflictBackoff, Error> {
    let attempts =
        prior_attempts.checked_add(1).ok_or_else(|| invalid(CONFLICT_ATTEMPTS_INVALID))?;
    let delay = conflict_retry_seconds(prior_attempts);
    let retry_after = now.checked_add(delay).ok_or_else(|| invalid(CONFLICT_RETRY_TIME_INVALID))?;
    Ok(ConflictBackoff { retry_after, attempts })
}

pub fn conflict_retry_seconds(attempts: u32) -> i64 {
    CONFLICT_DETAIL_RETRY_SECONDS
        .saturating_mul(CONFLICT_RETRY_MULTIPLIER.saturating_pow(attempts))
        .min(CONFLICT_DETAIL_MAX_RETRY_SECONDS)
}

pub struct AdapterPageSource<'a> {
    adapter: &'a Adapter,
    identity: identity::RepositoryIdentity,
    store: &'a store::SqlStore,
    clock: &'a dyn Clock,
    repository_id: store::RecordId,
    full_refresh: bool,
    page_error: Mutex<Option<Error>>,
    seen_checkpoints: Mutex<BTreeSet<String>>,
    page_budget: SyncPageBudget,
}

pub const CONFLICT_DETAIL_RETRY_SECONDS: i64 = 60;
const CONFLICT_DETAIL_MAX_RETRY_SECONDS: i64 = 900;
const CONFLICT_RETRY_MULTIPLIER: i64 = 2;
const CONFLICT_ATTEMPTS_INVALID: &str = "conflict detail attempt count overflowed";
const CONFLICT_RETRY_TIME_INVALID: &str = "conflict detail retry time overflowed";
const PAGE_ERROR_LOCK_FAILED: &str = "pull request page error lock failed";
const PULL_REQUEST_NUMBER_OUT_OF_RANGE: &str = "pull request number exceeds the store range";
const REPEATED_SYNC_CHECKPOINT: &str = "pull request sync checkpoint repeated a prior page";
const SYNC_CHECKPOINT_HISTORY_LIMIT: &str =
    "pull request sync checkpoint history exceeded its page bound";
const SYNC_CHECKPOINT_HISTORY_LOCK_FAILED: &str =
    "pull request sync checkpoint history lock failed";

impl<'a> AdapterPageSource<'a> {
    pub fn new(
        adapter: &'a Adapter,
        identity: identity::RepositoryIdentity,
        store: &'a store::SqlStore,
        clock: &'a dyn Clock,
        repository_id: store::RecordId,
        full_refresh: bool,
    ) -> Self {
        Self {
            adapter,
            identity,
            store,
            clock,
            repository_id,
            full_refresh,
            page_error: Mutex::new(None),
            seen_checkpoints: Mutex::new(BTreeSet::new()),
            page_budget: SyncPageBudget::unbounded(),
        }
    }

    async fn cached_pull_request(
        &self,
        number: u32,
    ) -> Result<Option<store::PullRequestRecord>, Error> {
        let number =
            i32::try_from(number).map_err(|_| invalid(PULL_REQUEST_NUMBER_OUT_OF_RANGE))?;
        self.store
            .find_pull_request_by_provider_repository_and_number(self.repository_id.clone(), number)
            .await
    }

    fn defer_page_error(&self, error: Error) -> Result<(), Error> {
        let mut page_error = self
            .page_error
            .lock()
            .map_err(|_| Error::Validation { reason: PAGE_ERROR_LOCK_FAILED.to_owned() })?;
        *page_error = Some(error);
        Ok(())
    }

    async fn fill_review_decisions(
        &self,
        adapter: &ForgejoAdapter,
        items: &mut [PullRequestSyncItem],
    ) -> Result<(), Error> {
        let mut outdated = Vec::new();
        let mut recorded = HashMap::new();
        for item in items.iter_mut() {
            let cached = self.cached_pull_request(item.number).await?;
            let current = cached.as_ref().is_some_and(|record| {
                record.provider_updated_at == Some(item.updated_at.epoch_seconds())
                    && record.head_oid.as_str() == item.head_oid
            });
            let recorded_at = cached.as_ref().and_then(|record| record.provider_updated_at);
            item.review_decision = cached
                .and_then(|record| record.review_decision)
                .map(pull_request_sync::provider_review_decision);
            if item.state == PullRequestSyncState::Open && (self.full_refresh || !current) {
                outdated.push(u64::from(item.number));
                let earlier = recorded_at.filter(|at| *at < item.updated_at.epoch_seconds());
                recorded.insert(u64::from(item.number), earlier.or(item.facts.created_at));
            }
        }
        for (number, decision) in adapter.review_decisions(&self.identity, outdated).await? {
            let Some(item) = items.iter_mut().find(|item| u64::from(item.number) == number) else {
                continue;
            };
            match decision {
                Ok(decision) => item.review_decision = decision,
                Err(error) => {
                    if let Some(at) = recorded.remove(&number).flatten() {
                        item.updated_at = Timestamp::from_epoch_seconds(at)?;
                    }
                    self.defer_page_error(error)?;
                }
            }
        }
        Ok(())
    }
}

impl PullRequestPageSource for AdapterPageSource<'_> {
    fn incremental_passes(&self) -> Option<IncrementalSyncPasses> {
        matches!(self.adapter, Adapter::GitHub(_) | Adapter::Forgejo(_)).then_some(
            IncrementalSyncPasses {
                open_start: providers::contract::sync::OPEN_PASS_CHECKPOINT_PREFIX,
                history_prefix: providers::contract::sync::HISTORY_PASS_CHECKPOINT_PREFIX,
            },
        )
    }

    fn begin_attempt(&self) -> Result<(), Error> {
        self.seen_checkpoints
            .lock()
            .map_err(|_| invalid(SYNC_CHECKPOINT_HISTORY_LOCK_FAILED))?
            .clear();
        Ok(())
    }

    fn degraded_page_size(&self) -> Option<usize> {
        self.page_budget.degraded_to()
    }

    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor, Error> {
        match checkpoint {
            Some(cursor) => {
                let mut seen = self
                    .seen_checkpoints
                    .lock()
                    .map_err(|_| invalid(SYNC_CHECKPOINT_HISTORY_LOCK_FAILED))?;
                if seen.contains(cursor) {
                    return Err(invalid(REPEATED_SYNC_CHECKPOINT));
                }
                if seen.len() >= MAX_SYNC_CURSOR_HISTORY {
                    return Err(invalid(SYNC_CHECKPOINT_HISTORY_LIMIT));
                }
                seen.insert(cursor.to_owned());
                PullRequestSyncCursor::next(self.adapter.scope(), self.identity.remote_id(), cursor)
            }
            None => {
                Ok(PullRequestSyncCursor::first(self.adapter.scope(), self.identity.remote_id()))
            }
        }
    }

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage, Error>> + Send + '_>> {
        Box::pin(async move {
            if self.full_refresh {
                self.adapter.forget_cached_pages(&self.identity).await?;
            }
            let mut page = self
                .adapter
                .sync_pull_requests_budgeted(&self.identity, cursor, &self.page_budget)
                .await?
                .into_available()?;
            if let Adapter::GitLab(adapter) = self.adapter {
                let now = self.clock.unix_seconds()?;
                let mut deferred_error = None;
                for item in &mut page.items {
                    if item.state != PullRequestSyncState::Open {
                        continue;
                    }
                    let cached = self.cached_pull_request(item.number).await?;
                    let cached_target_matches = cached.as_ref().is_some_and(|record| {
                        record.head_oid.as_str() == item.head_oid
                            && record.base_oid.as_ref().map(store::CommitOid::as_str)
                                == item.base_oid.as_deref()
                            && record.facts.base_ref_name.as_deref()
                                == item.facts.base_ref_name.as_deref()
                            && item.facts.conflict_target_oid.is_some()
                            && record
                                .facts
                                .conflict_target_oid
                                .as_ref()
                                .map(store::CommitOid::as_str)
                                == item.facts.conflict_target_oid.as_deref()
                    });
                    if item.facts.presence.has_conflict
                        && item.facts.has_conflict.is_none()
                        && let Some(record) = cached.as_ref().filter(|record| {
                            cached_target_matches && record.facts.has_conflict.is_some()
                        })
                    {
                        item.facts.has_conflict = record.facts.has_conflict;
                    }
                    if self.full_refresh
                        && item.facts.presence.has_conflict
                        && item.facts.has_conflict.is_none()
                        && (!cached_target_matches
                            || cached
                                .as_ref()
                                .and_then(|record| record.facts.conflict_attempt_head_oid.as_ref())
                                .map(store::CommitOid::as_str)
                                != Some(item.head_oid.as_str())
                            || cached
                                .as_ref()
                                .and_then(|record| record.facts.conflict_retry_after)
                                .is_none_or(|retry_after| retry_after <= now))
                    {
                        let conflict = match adapter
                            .pull_request_conflict(
                                &self.identity,
                                item.number,
                                item.full_database_id,
                                &item.head_oid,
                                item.facts.conflict_target_oid.as_deref(),
                                item.facts.base_ref_name.as_deref(),
                            )
                            .await
                        {
                            Ok(conflict) => conflict,
                            Err(error) => {
                                if deferred_error.is_none() {
                                    deferred_error = Some(error);
                                }
                                None
                            }
                        };
                        item.facts.has_conflict = conflict;
                        item.facts.presence.has_conflict = true;
                        item.facts.conflict_attempt_head_oid = Some(item.head_oid.clone());
                        match conflict {
                            Some(_) => {
                                item.facts.conflict_retry_after = None;
                                item.facts.conflict_attempts = 0;
                            }
                            None => {
                                let backoff = conflict_backoff(
                                    cached.as_ref().filter(|_| cached_target_matches),
                                    &item.head_oid,
                                    now,
                                )?;
                                item.facts.conflict_retry_after = Some(backoff.retry_after);
                                item.facts.conflict_attempts = backoff.attempts;
                            }
                        }
                    }
                    let cached_head = cached
                        .as_ref()
                        .and_then(|record| record.facts.change_size_head_oid.as_ref())
                        .map(|head| head.as_str());
                    let cached_base = cached
                        .as_ref()
                        .and_then(|record| record.facts.change_size_base_oid.as_ref())
                        .map(|base| base.as_str());
                    match adapter
                        .pull_request_change_size(
                            &self.identity,
                            item.number,
                            &item.head_oid,
                            item.base_oid.as_deref(),
                            GitlabCachedChangeSize {
                                head_oid: cached_head,
                                base_oid: cached_base,
                                status: cached
                                    .as_ref()
                                    .and_then(|record| record.facts.change_size_status),
                            },
                            item.facts.changes_count_capped,
                        )
                        .await?
                    {
                        GitlabChangeSize::Counted { additions, deletions } => {
                            item.facts.additions = Some(additions);
                            item.facts.deletions = Some(deletions);
                            item.facts.presence.additions = true;
                            item.facts.presence.deletions = true;
                            item.facts.change_size_head_oid = Some(item.head_oid.clone());
                            item.facts.change_size_base_oid = item.base_oid.clone();
                            item.facts.change_size_status = Some(
                                shared_types::pull_request_change_size::ChangeSizeStatus::Counted,
                            );
                        }
                        GitlabChangeSize::TooLarge => {
                            item.facts.presence.additions = true;
                            item.facts.presence.deletions = true;
                            item.facts.change_size_head_oid = Some(item.head_oid.clone());
                            item.facts.change_size_base_oid = item.base_oid.clone();
                            item.facts.change_size_status = Some(
                                shared_types::pull_request_change_size::ChangeSizeStatus::TooLarge,
                            );
                        }
                        GitlabChangeSize::Pending => {}
                        GitlabChangeSize::Unchanged => {}
                    }
                }
                if let Some(error) = deferred_error {
                    self.defer_page_error(error)?;
                }
            }
            if let Adapter::Forgejo(adapter) = self.adapter {
                self.fill_review_decisions(adapter, &mut page.items).await?;
            }
            if matches!(self.adapter, Adapter::GitHub(_)) {
                let now = self.clock.unix_seconds()?;
                for item in &mut page.items {
                    if !item.facts.presence.has_conflict || item.facts.has_conflict.is_some() {
                        continue;
                    }
                    let cached = self.cached_pull_request(item.number).await?;
                    let backoff = conflict_backoff(
                        cached.as_ref().filter(|record| {
                            record.base_oid.as_ref().map(store::CommitOid::as_str)
                                == item.base_oid.as_deref()
                                && record.head_oid.as_str() == item.head_oid
                        }),
                        &item.head_oid,
                        now,
                    )?;
                    item.facts.conflict_attempt_head_oid = Some(item.head_oid.clone());
                    item.facts.conflict_retry_after = Some(backoff.retry_after);
                    item.facts.conflict_attempts = backoff.attempts;
                }
            }
            Ok(page)
        })
    }

    fn take_page_error(&self) -> Result<Option<Error>, Error> {
        let mut page_error = self.page_error.lock().map_err(|_| invalid(PAGE_ERROR_LOCK_FAILED))?;
        Ok(page_error.take())
    }
}

impl TeamMembershipSource for AdapterPageSource<'_> {
    fn viewer_teams(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<ViewerTeamsOutcome, Error>> + Send + '_>> {
        Box::pin(self.adapter.viewer_teams())
    }
}

struct CountingPageSource<'a, S: PullRequestPageSource> {
    inner: &'a S,
    pages_walked: AtomicUsize,
    skipped: AtomicUsize,
    progress: Option<SyncProgressSender>,
    receiver_gone: AtomicBool,
}

impl<'a, S: PullRequestPageSource> CountingPageSource<'a, S> {
    fn new(inner: &'a S, progress: Option<SyncProgressSender>) -> Self {
        Self {
            inner,
            pages_walked: AtomicUsize::new(0),
            skipped: AtomicUsize::new(0),
            progress,
            receiver_gone: AtomicBool::new(false),
        }
    }

    fn deliver(&self, event: SyncProgress) {
        let Some(progress) = &self.progress else {
            return;
        };
        if self.receiver_gone.load(Ordering::SeqCst) {
            return;
        }
        if progress.send(event).is_err() {
            self.receiver_gone.store(true, Ordering::SeqCst);
        }
    }

    fn report_degradation(&self) {
        if let Some(page_size) = self.inner.degraded_page_size() {
            self.deliver(SyncProgress::PageDegraded { page_size });
        }
    }

    fn totals(&self) -> (usize, usize) {
        (self.pages_walked.load(Ordering::SeqCst), self.skipped.load(Ordering::SeqCst))
    }
}

impl<S: PullRequestPageSource> PullRequestPageSource for CountingPageSource<'_, S> {
    fn cursor(&self, checkpoint: Option<&str>) -> Result<PullRequestSyncCursor, Error> {
        self.inner.cursor(checkpoint)
    }

    fn fetch_page(
        &self,
        cursor: PullRequestSyncCursor,
    ) -> Pin<Box<dyn Future<Output = Result<PullRequestSyncPage, Error>> + Send + '_>> {
        self.pages_walked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let page = self.inner.fetch_page(cursor).await?;
            self.skipped.fetch_add(page.skipped.len(), Ordering::SeqCst);
            Ok(page)
        })
    }

    fn take_page_error(&self) -> Result<Option<Error>, Error> {
        self.inner.take_page_error()
    }

    fn incremental_passes(&self) -> Option<IncrementalSyncPasses> {
        self.inner.incremental_passes()
    }

    fn begin_attempt(&self) -> Result<(), Error> {
        self.inner.begin_attempt()
    }

    fn page_ingested(&self) {
        self.deliver(SyncProgress::PageIngested);
    }
}

pub async fn resolve_sync_scope(
    store: &store::SqlStore,
    adapter: &Adapter,
    account: &ProviderAccount,
    repository: &ProviderRepository,
) -> Result<store::PullRequestSyncScope, Error> {
    let registration = adopted_account_registration(store, adapter.scope(), account).await?;
    let registered = store
        .register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: registration.provider_kind,
            deployment: registration.deployment,
            host: registration.host,
            origin: registration.origin,
            remote_account_id: registration.remote_account_id,
            credential_reference: registration.credential_reference,
            login: registration.login,
            remote_repository_id: repository.remote_id.clone(),
            display_name: repository.full_path.clone(),
            full_path: repository.full_path.clone(),
        })
        .await?;
    Ok(store::PullRequestSyncScope {
        provider_account_id: registered.account.id,
        provider_repository_id: registered.repository.id,
    })
}

async fn sync_pull_requests_with_progress<S: PullRequestPageSource, T: TeamMembershipSource>(
    store: &store::SqlStore,
    scope: &store::PullRequestSyncScope,
    source: &S,
    teams: &T,
    clock: &dyn Clock,
    progress: Option<SyncProgressSender>,
    refresh_facts: bool,
) -> Result<PrSyncSummary, Error> {
    let team_membership =
        refresh_viewer_teams(store, &scope.provider_account_id, teams, clock.unix_seconds()?)
            .await?;
    let counting = CountingPageSource::new(source, progress);
    let synced =
        pull_request_sync::sync_pull_requests_from(store, scope, &counting, clock, refresh_facts)
            .await;
    counting.report_degradation();
    let state = synced?;
    let (pages_walked, skipped) = counting.totals();
    Ok(sync_pull_requests_impl(scope, &state, pages_walked, skipped, team_membership))
}

pub async fn sync_pull_requests_for_adapter(
    store: &store::SqlStore,
    adapter: &Adapter,
    account: &ProviderAccount,
    repository: &ProviderRepository,
    clock: &dyn Clock,
) -> Result<PrSyncSummary, Error> {
    sync_pull_requests_for_adapter_with_progress(
        store, adapter, account, repository, clock, None, false,
    )
    .await
}

pub async fn sync_pull_requests_for_adapter_with_progress(
    store: &store::SqlStore,
    adapter: &Adapter,
    account: &ProviderAccount,
    repository: &ProviderRepository,
    clock: &dyn Clock,
    progress: Option<SyncProgressSender>,
    refresh_facts: bool,
) -> Result<PrSyncSummary, Error> {
    let identity = repository_identity(adapter.scope(), repository)?;
    if !adapter.capabilities().supports(Capability::ChangeRequestSync) {
        return Ok(PrSyncSummary::Unsupported);
    }
    let scope = resolve_sync_scope(store, adapter, account, repository).await?;
    let source = AdapterPageSource::new(
        adapter,
        identity,
        store,
        clock,
        scope.provider_repository_id.clone(),
        refresh_facts,
    );
    let source = &source;
    let summary = sync_pull_requests_with_progress(
        store,
        &scope,
        source,
        source,
        clock,
        progress,
        refresh_facts,
    )
    .await?;
    if let Err(error) = settle_linked_deliveries(store, scope.provider_repository_id).await {
        tracing::warn!(%error, "{UNSETTLED_DELIVERIES}");
    }
    Ok(summary)
}

fn require_single_page(cursor: &PageCursor) -> Result<(), Error> {
    if *cursor == PageCursor::First {
        Ok(())
    } else {
        Err(Error::Validation { reason: GITHUB_CONVERSATION_SINGLE_PAGE.to_owned() })
    }
}

async fn github_comment_page(
    adapter: &GithubAdapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    cursor: PageCursor,
) -> Result<ProviderCommentPage, Error> {
    require_single_page(&cursor)?;
    github_page(adapter.conversation(repository, number).await?)
}

fn github_page(mut conversation: GithubConversation) -> Result<ProviderCommentPage, Error> {
    let pending_review = conversation.pending_review.take().map(pending_review_dto);
    Ok(ProviderCommentPage {
        unread_reviews: conversation.unread_reviews,
        items: conversation_dtos(conversation)?,
        pending_review: pending_review.transpose()?,
        next_cursor: None,
    })
}

async fn github_comment_delta(
    adapter: &GithubAdapter,
    repository: &identity::RepositoryIdentity,
    number: u64,
    cursor: PageCursor,
    since: Option<&Timestamp>,
) -> Result<ConditionalFetch<ProviderCommentPage>, Error> {
    require_single_page(&cursor)?;
    match adapter.conversation_since(repository, number, since).await? {
        GithubConversationChange::Unchanged { server_at } => {
            Ok(ConditionalFetch::NotModified { server_at: Some(server_at) })
        }
        GithubConversationChange::Changed(delta) => {
            let GithubConversationDelta { conversation, server_at } = *delta;
            Ok(ConditionalFetch::Fresh {
                value: github_page(conversation)?,
                validator: None,
                server_at: Some(server_at),
            })
        }
    }
}

fn check_page(page: Page<domain::CheckRun>, errors: Vec<(String, Error)>) -> ProviderCheckPage {
    ProviderCheckPage {
        items: page.items.into_iter().map(check_dto).collect(),
        next_cursor: page.next.map(|url| url.to_string()),
        diagnostics: errors
            .into_iter()
            .map(|(run_id, error)| ProviderCheckDiagnostic { run_id, message: error.to_string() })
            .collect(),
    }
}

fn split_check_validator(validator: Option<&str>) -> Result<(Option<&str>, Option<&str>), Error> {
    let Some(validator) = validator else {
        return Ok((None, None));
    };
    match validator.split_once(CHECK_VALIDATOR_DELIMITER) {
        Some((runs, statuses)) if !runs.is_empty() && !statuses.is_empty() => {
            Ok((Some(runs), Some(statuses)))
        }
        _ => Err(invalid(CHECK_VALIDATOR_MALFORMED)),
    }
}

fn join_check_validator(runs: Option<String>, statuses: Option<String>) -> Option<String> {
    match (runs, statuses) {
        (Some(runs), Some(statuses)) => {
            Some(format!("{runs}{CHECK_VALIDATOR_DELIMITER}{statuses}"))
        }
        _ => None,
    }
}

async fn refreshed_check_value<T>(
    fetched: ConditionalFetch<T>,
    reload: impl Future<Output = Result<ConditionalFetch<T>, Error>>,
) -> Result<(T, Option<String>, Option<i64>), Error> {
    if let ConditionalFetch::Fresh { value, validator, server_at } = fetched {
        return Ok((value, validator, server_at));
    }
    match reload.await? {
        ConditionalFetch::Fresh { value, validator, server_at } => {
            Ok((value, validator, server_at))
        }
        ConditionalFetch::NotModified { .. } => Err(invalid(UNCONDITIONAL_NOT_MODIFIED)),
    }
}

fn gitlab_comment_page(page: Page<domain::ReviewThread>) -> Result<ProviderCommentPage, Error> {
    let mut items = Vec::new();
    for thread in page.items {
        for comment in thread.comments {
            let issue_note = comment.issue_note;
            let own = thread.viewer_authored.contains(&comment.id);
            let mut item = comment_dto(comment, Some(thread.id.clone()), Some(thread.resolved));
            if issue_note {
                item.kind = Some(ProviderCommentKind::IssueComment);
            }
            item.node_id = Some(item.id.clone());
            item.viewer_can_reply = Some(thread.replyable);
            item.viewer_can_resolve = Some(thread.resolvable);
            item.permissions = Some(ProviderCommentPermissions {
                update: own,
                delete: own,
                react: false,
                minimize: false,
                unminimize: false,
                did_author: own,
            });
            items.push(item);
        }
    }
    Ok(ProviderCommentPage {
        items,
        pending_review: None,
        unread_reviews: 0,
        next_cursor: page.next.map(|url| url.to_string()),
    })
}
