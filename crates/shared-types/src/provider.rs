use std::fmt;

use zeroize::Zeroizing;

use crate::check_outcome::FORK_PIPELINE_NOT_COUNTED;

const GITHUB_LABEL: &str = "github";
const GITLAB_LABEL: &str = "gitlab";
const FORGEJO_LABEL: &str = "forgejo";
const GITHUB_PULL_REQUEST_SEGMENT: &str = "pull";
const GITLAB_MERGE_REQUEST_SEGMENT: &str = "merge_requests";
const FORGEJO_PULL_REQUEST_SEGMENT: &str = "pulls";
const GITHUB_CHANGE_REQUEST_PATH: &[&str] = &[GITHUB_PULL_REQUEST_SEGMENT];
const GITLAB_CHANGE_REQUEST_PATH: &[&str] = &["-", GITLAB_MERGE_REQUEST_SEGMENT];
const FORGEJO_CHANGE_REQUEST_PATH: &[&str] = &[FORGEJO_PULL_REQUEST_SEGMENT];

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    GitHub,
    GitLab,
    Forgejo,
}

impl ProviderKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => GITHUB_LABEL,
            Self::GitLab => GITLAB_LABEL,
            Self::Forgejo => FORGEJO_LABEL,
        }
    }

    pub fn pull_request_segment(self) -> &'static str {
        match self {
            Self::GitHub => GITHUB_PULL_REQUEST_SEGMENT,
            Self::GitLab => GITLAB_MERGE_REQUEST_SEGMENT,
            Self::Forgejo => FORGEJO_PULL_REQUEST_SEGMENT,
        }
    }

    pub const fn change_request_path(self) -> &'static [&'static str] {
        match self {
            Self::GitHub => GITHUB_CHANGE_REQUEST_PATH,
            Self::GitLab => GITLAB_CHANGE_REQUEST_PATH,
            Self::Forgejo => FORGEJO_CHANGE_REQUEST_PATH,
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ProviderDeployment {
    Cloud,
    SelfHosted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderTokenKind {
    PersonalAccess,
    #[serde(rename = "oAuth")]
    OAuth,
}

fn secret<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    <String as serde::Deserialize>::deserialize(deserializer).map(Zeroizing::new)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderConnectRequest {
    pub kind: ProviderKind,
    pub deployment: ProviderDeployment,
    pub api_origin: String,
    pub web_origin: String,
    #[serde(deserialize_with = "secret")]
    pub token: Zeroizing<String>,
    pub token_kind: ProviderTokenKind,
    pub proxy: Option<String>,
    pub trusted_root_pem: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAccount {
    pub connection_id: String,
    pub kind: ProviderKind,
    pub deployment: ProviderDeployment,
    pub account_id: String,
    pub login: String,
    pub api_origin: String,
    pub web_origin: String,
    pub server_version: Option<String>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ProviderCapability {
    RepositoryDiscovery,
    ChangeRequestList,
    ChangeRequestSync,
    ChangeRequestDetail,
    ChangeRequestDiff,
    ForkRelationship,
    DraftChangeRequest,
    ReviewThreads,
    ReviewSummaries,
    ReviewSubmission,
    InlineComment,
    Approvals,
    CheckRuns,
    CommitStatuses,
    CommitPullRequests,
    Pipelines,
    ServerVersionReport,
    JobLogs,
    TeamMembership,
    NativeStacks,
    #[serde(skip)]
    ReviewCommentReply,
    #[serde(skip)]
    ReviewThreadResolve,
    #[serde(skip)]
    ReviewCommentReaction,
    #[serde(skip)]
    ReviewCommentEdit,
    #[serde(skip)]
    ReviewCommentDelete,
    #[serde(skip)]
    ReviewCommentMinimize,
    #[serde(skip)]
    ReviewThreadCreate,
    #[serde(skip)]
    IssueCommentCreate,
    #[serde(skip)]
    ReviewPendingCreate,
    #[serde(skip)]
    ReviewPendingSubmit,
    #[serde(skip)]
    ReviewDismiss,
}

impl ProviderCapability {
    pub fn label(self) -> &'static str {
        match self {
            Self::RepositoryDiscovery => "repository discovery",
            Self::ChangeRequestList => "pull or merge request listing",
            Self::ChangeRequestSync => "pull or merge request cloud sync page",
            Self::ChangeRequestDetail => "pull or merge request detail",
            Self::ChangeRequestDiff => "pull or merge request diff",
            Self::ForkRelationship => "fork relationship",
            Self::DraftChangeRequest => "draft pull or merge request",
            Self::ReviewThreads => "inline review threads",
            Self::ReviewSummaries => "review summaries",
            Self::ReviewSubmission => "review submission",
            Self::InlineComment => "inline comment",
            Self::Approvals => "approval rules",
            Self::CheckRuns => "check runs",
            Self::CommitStatuses => "commit statuses",
            Self::CommitPullRequests => "pull requests containing a commit",
            Self::Pipelines => "pipelines",
            Self::ServerVersionReport => "server version report",
            Self::JobLogs => "job logs",
            Self::TeamMembership => "viewer team membership",
            // GitHub native Stacks REST API (public preview).
            Self::NativeStacks => "native stacked pull request API",
            Self::ReviewCommentReply => "review comment reply",
            Self::ReviewThreadResolve => "review thread resolution",
            Self::ReviewCommentReaction => "review comment reaction",
            Self::ReviewCommentEdit => "review comment edit",
            Self::ReviewCommentDelete => "review comment deletion",
            Self::ReviewCommentMinimize => "review comment minimization",
            Self::ReviewThreadCreate => "review thread creation",
            Self::IssueCommentCreate => "conversation comment creation",
            Self::ReviewPendingCreate => "pending review creation",
            Self::ReviewPendingSubmit => "pending review submission",
            Self::ReviewDismiss => "review dismissal",
        }
    }

    pub fn provider_capability(self) -> Option<Self> {
        match self {
            Self::ReviewCommentReply
            | Self::ReviewThreadResolve
            | Self::ReviewCommentReaction
            | Self::ReviewCommentEdit
            | Self::ReviewCommentDelete
            | Self::ReviewCommentMinimize
            | Self::ReviewThreadCreate
            | Self::IssueCommentCreate
            | Self::ReviewPendingCreate
            | Self::ReviewPendingSubmit
            | Self::ReviewDismiss => None,
            capability => Some(capability),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderCompatibilityVerdict {
    Compatible,
    BelowMinimum,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderCompatibility {
    pub verdict: ProviderCompatibilityVerdict,
    pub minimum_version: String,
    pub server_version: Option<String>,
    pub unavailable_capabilities: Vec<ProviderCapability>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderAccountView {
    pub connection_id: String,
    pub kind: ProviderKind,
    pub deployment: ProviderDeployment,
    pub account_id: String,
    pub login: String,
    pub api_origin: String,
    pub web_origin: String,
    pub server_version: Option<String>,
    pub provider_account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<ProviderCompatibility>,
}

impl ProviderAccountView {
    pub fn new(account: ProviderAccount, provider_account_id: String) -> Self {
        let ProviderAccount {
            connection_id,
            kind,
            deployment,
            account_id,
            login,
            api_origin,
            web_origin,
            server_version,
        } = account;
        Self {
            connection_id,
            kind,
            deployment,
            account_id,
            login,
            api_origin,
            web_origin,
            server_version,
            provider_account_id,
            compatibility: None,
        }
    }

    pub fn with_compatibility(self, compatibility: Option<ProviderCompatibility>) -> Self {
        Self { compatibility, ..self }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRepository {
    pub connection_id: String,
    pub remote_id: String,
    pub full_path: String,
    pub web_url: String,
    pub can_write: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderIssue {
    pub number: u64,
    pub id: String,
    pub title: String,
    pub author: String,
    pub state: ProviderRequestState,
    pub assignee: Option<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more_assignees: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more_labels: bool,
    pub source: ProviderKind,
    pub web_url: String,
    pub updated_at_millis: Option<i64>,
    pub description: Option<String>,
    pub comment_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<crate::IssueDetails>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderIssuePage {
    pub items: Vec<ProviderIssue>,
    pub records: Vec<crate::ConnectedIssue>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ProviderReferenceOutcome {
    Issue {
        issue: Box<ProviderIssue>,
    },
    PullRequest {
        request: Box<ProviderChangeRequest>,
        checks: Option<ProviderCheckPage>,
        statuses: Option<ProviderCheckPage>,
        #[serde(rename = "reviewDecision")]
        review_decision: Option<crate::PrReviewDecision>,
        diagnostics: Vec<ProviderReviewDiagnostic>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderIssueState {
    Open,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderIssueTransition {
    Reopen,
    Close,
    CloseNotPlanned,
}

const GITHUB_TRANSITIONS: [ProviderIssueTransition; 3] = [
    ProviderIssueTransition::Reopen,
    ProviderIssueTransition::Close,
    ProviderIssueTransition::CloseNotPlanned,
];
const OPEN_CLOSE_TRANSITIONS: [ProviderIssueTransition; 2] =
    [ProviderIssueTransition::Reopen, ProviderIssueTransition::Close];

impl ProviderIssueTransition {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Reopen => "reopen",
            Self::Close => "close",
            Self::CloseNotPlanned => "close-not-planned",
        }
    }

    pub fn offered(kind: ProviderKind) -> &'static [Self] {
        match kind {
            ProviderKind::GitHub => &GITHUB_TRANSITIONS,
            ProviderKind::GitLab | ProviderKind::Forgejo => &OPEN_CLOSE_TRANSITIONS,
        }
    }

    pub fn resolve(kind: ProviderKind, id: &str) -> Option<Self> {
        Self::offered(kind).iter().copied().find(|transition| transition.id() == id)
    }

    pub const fn resulting_state(self) -> ProviderRequestState {
        match self {
            Self::Reopen => ProviderRequestState::Open,
            Self::Close | Self::CloseNotPlanned => ProviderRequestState::Closed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderRequestState {
    Open,
    Closed,
    Merged,
    Locked,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderChangeRequest {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: ProviderRequestState,
    pub draft: bool,
    pub author: String,
    pub source_branch: Option<String>,
    pub target_branch: String,
    pub head_oid: String,
    pub base_oid: Option<String>,
    pub changed_files: Option<u64>,
    pub commit_count: Option<u32>,
    pub from_fork: bool,
    pub web_url: String,
    pub updated_at: String,
    #[serde(default)]
    pub display: crate::PullRequestDisplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderPullRequestEventKind {
    Opened,
    CommitsPushed,
    ReviewRequested,
    Reviewed,
    Labeled,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPullRequestEvent {
    pub kind: ProviderPullRequestEventKind,
    pub actor: ProviderActor,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPullRequestTimeline {
    pub commit_count: Option<u32>,
    pub events: Vec<ProviderPullRequestEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModeChange {
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderChangedFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub mode_change: Option<ProviderModeChange>,
    pub kind: crate::DiffFileStatus,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub binary: Option<bool>,
    pub patch: Option<String>,
    pub blob_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_gap: Option<ProviderPatchGap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderPatchGap {
    Collapsed,
    TooLarge,
    ReadLimit,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderFilePage {
    pub items: Vec<ProviderChangedFile>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderCommentKind {
    ReviewThreadComment,
    ReviewSummary,
    IssueComment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderReviewState {
    Pending,
    Commented,
    Approved,
    ChangesRequested,
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderActorKind {
    User,
    Bot,
    Mannequin,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderActor {
    pub login: String,
    pub kind: Option<ProviderActorKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderAuthorAssociation {
    Collaborator,
    Contributor,
    FirstTimer,
    FirstTimeContributor,
    Mannequin,
    Member,
    None,
    Owner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderThreadSubject {
    Line,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderMinimizeClassifier {
    Abuse,
    Duplicate,
    LowQuality,
    OffTopic,
    Outdated,
    Resolved,
    Spam,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum ProviderMinimizedReason {
    Known { classifier: ProviderMinimizeClassifier },
    Other { reason: String },
    Unspecified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderReaction {
    ThumbsUp,
    ThumbsDown,
    Laugh,
    Confused,
    Heart,
    Hooray,
    Rocket,
    Eyes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReactionGroup {
    pub content: ProviderReaction,
    pub count: u32,
    pub viewer_reacted: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCommentPermissions {
    pub update: bool,
    pub delete: bool,
    pub react: bool,
    pub minimize: bool,
    pub unminimize: bool,
    pub did_author: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReviewComment {
    pub id: String,
    pub node_id: Option<String>,
    pub kind: Option<ProviderCommentKind>,
    pub review_id: Option<String>,
    pub review_state: Option<ProviderReviewState>,
    pub author: ProviderActor,
    pub author_association: Option<ProviderAuthorAssociation>,
    pub body: String,
    pub created_at: String,
    pub last_edited_at: Option<String>,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub start_line: Option<u64>,
    pub original_line: Option<u64>,
    pub side: Option<crate::DiffSide>,
    pub diff_hunk: Option<String>,
    pub subject: Option<ProviderThreadSubject>,
    pub head_oid: Option<String>,
    pub thread_id: Option<String>,
    pub resolved: Option<bool>,
    pub resolved_by: Option<String>,
    pub outdated: Option<bool>,
    pub collapsed: Option<bool>,
    pub minimized: Option<ProviderMinimizedReason>,
    pub reactions: Vec<ProviderReactionGroup>,
    pub permissions: Option<ProviderCommentPermissions>,
    pub viewer_can_resolve: Option<bool>,
    pub viewer_can_reply: Option<bool>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReviewThread {
    pub thread_id: Option<String>,
    pub resolved: Option<bool>,
    pub outdated: Option<bool>,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub side: Option<crate::DiffSide>,
    pub comments: Vec<ProviderReviewComment>,
}

impl ProviderReviewThread {
    pub fn group(comments: &[ProviderReviewComment]) -> Vec<Self> {
        let mut threads: Vec<Self> = Vec::new();
        for comment in comments {
            let existing = comment.thread_id.as_ref().and_then(|id| {
                threads.iter().position(|thread| thread.thread_id.as_ref() == Some(id))
            });
            match existing {
                Some(index) => threads[index].comments.push(comment.clone()),
                None => threads.push(Self {
                    thread_id: comment.thread_id.clone(),
                    resolved: comment.resolved,
                    outdated: comment.outdated,
                    path: comment.path.clone(),
                    line: comment.line,
                    side: comment.side,
                    comments: vec![comment.clone()],
                }),
            }
        }
        threads
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPendingReview {
    pub review_id: String,
    pub commit_oid: String,
    pub body: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderReplyRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub thread_id: String,
    pub root_comment_id: String,
    pub body: String,
    pub expected_head: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ProviderThreadAnchor {
    File,
    Line {
        side: crate::DiffSide,
        line: u64,
        #[serde(rename = "startLine")]
        start_line: Option<u64>,
        #[serde(rename = "startSide")]
        start_side: Option<crate::DiffSide>,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderNewThreadRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub expected_head: String,
    pub path: String,
    pub anchor: ProviderThreadAnchor,
    pub body: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderEditCommentRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub kind: ProviderCommentKind,
    pub comment_id: String,
    pub body: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDeleteCommentRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub kind: ProviderCommentKind,
    pub comment_id: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderResolveThreadRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub thread_id: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderReactRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub kind: ProviderCommentKind,
    pub comment_id: String,
    pub content: ProviderReaction,
    pub add: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ProviderMinimizeChange {
    Minimize { classifier: ProviderMinimizeClassifier },
    Unminimize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderMinimizeRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub kind: ProviderCommentKind,
    pub comment_id: String,
    pub change: ProviderMinimizeChange,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderIssueCommentRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub body: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum ProviderIssueCommentOutcome {
    Posted { comment: crate::IssueComment },
    Uncertain { detail: String },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderStartPendingRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub expected_head: String,
    pub body: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDismissReviewRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub review_id: String,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSubmitPendingRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub review_id: String,
    pub expected_head: String,
    pub action: ProviderReviewAction,
    pub body: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCommentPage {
    pub items: Vec<ProviderReviewComment>,
    pub pending_review: Option<ProviderPendingReview>,
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub unread_reviews: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCheck {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub workflow: Option<String>,
    #[serde(default)]
    pub job_id: Option<String>,
    pub status: String,
    pub conclusion: Option<String>,
    pub head_oid: String,
    pub web_url: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub run_number: Option<u64>,
    #[serde(default)]
    pub attempt: Option<u32>,
    #[serde(default)]
    pub failure_excerpt: Option<String>,
    #[serde(default)]
    pub superseded: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCheckPage {
    pub items: Vec<ProviderCheck>,
    pub next_cursor: Option<String>,
    pub diagnostics: Vec<ProviderCheckDiagnostic>,
}

impl ProviderCheckPage {
    pub fn only_in_fork(&self) -> bool {
        self.items.is_empty()
            && self.diagnostics.iter().any(|note| note.message == FORK_PIPELINE_NOT_COUNTED)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCheckDiagnostic {
    pub run_id: String,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderJobLogLine {
    pub number: u64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderJobLogSearchHit {
    pub line: u64,
    pub column: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderJobLog {
    pub check_id: String,
    pub lines: Vec<ProviderJobLogLine>,
    pub truncated: bool,
    pub byte_length: u64,
    pub ansi_stripped: bool,
    pub search_hits: Vec<ProviderJobLogSearchHit>,
    pub search_hits_truncated: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderJobLogRequest {
    pub repository: ProviderRepository,
    pub check_id: String,
    pub search_query: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderReviewAction {
    Comment,
    Approve,
    RequestChanges,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReviewDetail {
    pub request: ProviderChangeRequest,
    pub files: ProviderFilePage,
    pub comments: ProviderCommentPage,
    pub checks: ProviderCheckPage,
    pub statuses: ProviderCheckPage,
    pub actions: Vec<ProviderReviewAction>,
    pub diagnostics: Vec<ProviderReviewDiagnostic>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReviewStatus {
    pub head_oid: String,
    pub checks: ProviderCheckPage,
    pub statuses: ProviderCheckPage,
    pub actions: Vec<ProviderReviewAction>,
    pub diagnostics: Vec<ProviderReviewDiagnostic>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReviewDiagnostic {
    pub kind: ProviderReviewDiagnosticKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderReviewDiagnosticKind {
    Files,
    Comments,
    Checks,
    Statuses,
    Approvals,
    TokenScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderReviewSection {
    Files,
    Comments,
    Checks,
    Statuses,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "page")]
pub enum ProviderReviewPage {
    Files(ProviderFilePage),
    Comments(ProviderCommentPage),
    Checks(ProviderCheckPage),
    Statuses(ProviderCheckPage),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderReviewSubmit {
    pub repository: ProviderRepository,
    pub number: u64,
    pub expected_head: String,
    pub action: ProviderReviewAction,
    pub body: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReviewReceipt {
    pub confirmed: bool,
    pub receipt_id: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProviderMergeMode {
    #[default]
    Direct,
    EnableAuto,
    EnableAutoQueue,
    DisableAuto,
    Enqueue,
    Dequeue,
    Blocked,
}

pub const REVIEWER_CANDIDATE_LIMIT: u32 = 20;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderReviewerCandidate {
    pub login: String,
    pub name: Option<String>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct ProviderMergeOptions {
    pub mode: ProviderMergeMode,
    pub methods: Vec<ProviderMergeMethod>,
    pub admin_direct: bool,
    pub past_train: bool,
    pub fast_forward: bool,
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderMergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ProviderPullRequestAction {
    EnableAutoMerge {
        method: Option<ProviderMergeMethod>,
    },
    DisableAutoMerge,
    Enqueue,
    Dequeue,
    Merge {
        method: ProviderMergeMethod,
    },
    Close,
    Reopen,
    MarkReady,
    ConvertToDraft,
    RerunFailedChecks,
    RerunJob {
        #[serde(rename = "jobId")]
        job_id: String,
    },
    RequestReviewers {
        reviewers: Vec<String>,
    },
    RemoveReviewers {
        reviewers: Vec<String>,
    },
    SetLabels {
        labels: Vec<String>,
    },
    SetText {
        title: String,
        body: String,
    },
}

impl ProviderPullRequestAction {
    pub fn is_scheduled_merge(&self) -> bool {
        matches!(
            self,
            Self::EnableAutoMerge { .. } | Self::DisableAutoMerge | Self::Enqueue | Self::Dequeue
        )
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderPullRequestActionRequest {
    pub repository: ProviderRepository,
    pub number: u64,
    pub expected_head: String,
    pub action: ProviderPullRequestAction,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPullRequestActionReceipt {
    pub confirmed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderOAuthGrant {
    #[default]
    None,
    DeviceCode,
    AuthorizationCodePkce,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderOAuthGrantRecord {
    pub grant: ProviderOAuthGrant,
    pub client_id: String,
    pub scopes: Vec<String>,
    pub expires_at: Option<i64>,
    pub refreshable: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderProfile {
    pub account: ProviderAccount,
    pub token_kind: ProviderTokenKind,
    pub proxy: Option<String>,
    pub trusted_root_pem: Option<String>,
    #[serde(default)]
    pub oauth: Option<ProviderOAuthGrantRecord>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccountUnavailable {
    pub connection_id: String,
    pub detail: String,
    pub error_code: String,
    pub can_disconnect: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_store_reason: Option<shared_errors::CredentialStoreUnavailableReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_account_id: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccountListing {
    pub accounts: Vec<ProviderAccountView>,
    pub unavailable: Vec<ProviderAccountUnavailable>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderScopeProfile {
    Full,
    ReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderSignInState {
    Idle,
    Opening,
    Waiting,
    Exchanging,
    Connected,
    Cancelled,
    Expired,
    Denied,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderSignInErrorCode {
    NotConfigured,
    BrowserLaunchFailed,
    ProviderRejected,
    Network,
    CallbackRejected,
    Cancelled,
    Expired,
    Denied,
    AttemptLimit,
    AccountInUse,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSignInFailure {
    pub code: ProviderSignInErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSignInRequest {
    pub kind: ProviderKind,
    pub scope_profile: ProviderScopeProfile,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSignInStatus {
    pub attempt_id: String,
    pub kind: ProviderKind,
    pub state: ProviderSignInState,
    pub verification_url: Option<String>,
    pub user_code: Option<String>,
    pub expires_in_seconds: Option<u32>,
    pub poll_interval_seconds: Option<u32>,
    pub account: Option<ProviderAccountView>,
    pub failure: Option<ProviderSignInFailure>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOAuthProviderAvailability {
    pub kind: ProviderKind,
    pub configured: bool,
    pub configuration_error: Option<String>,
    pub client_id_variable: String,
    pub scopes: Vec<String>,
    pub read_only_scopes: Vec<String>,
    pub grant: ProviderOAuthGrant,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOAuthAvailability {
    pub providers: Vec<ProviderOAuthProviderAvailability>,
}
