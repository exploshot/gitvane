use std::string::{String as BigInt, String as DateTime, String as GitObjectID, String as URI};

use graphql_client::GraphQLQuery;

use self::pull_request_sync_page::PullRequestState;
use crate::github_mutations::{
    MinimizeClassifier as ReportedContentClassifiers, PullRequestReviewEvent,
    PullRequestReviewState, ReactionContent,
};
use crate::github_review_comment::{
    CommentAuthorAssociation, ThreadDiffSide as DiffSide,
    ThreadSubjectType as PullRequestReviewThreadSubjectType,
};

pub(crate) trait ReadQuery: GraphQLQuery {}

impl ReadQuery for PullRequestHoverReview {}
impl ReadQuery for RepositoryIssues {}
impl ReadQuery for PullRequestMergeOptions {}
impl ReadQuery for PullRequestQueueStanding {}
impl ReadQuery for RepositoryCollaborators {}
impl ReadQuery for RepositoryAssignableUsers {}
impl ReadQuery for RepositoryViewerPermission {}
impl ReadQuery for PullRequestTimeline {}
impl ReadQuery for PullRequestConversationProbe {}
impl ReadQuery for PullRequestSyncPage {}
impl ReadQuery for PullRequestInboxPage {}
impl ReadQuery for PullRequestSyncProbe {}
impl ReadQuery for PullRequestInboxProbe {}
impl ReadQuery for PullRequestReviewThreads {}
impl ReadQuery for ReviewThreadComments {}

impl ReadQuery for ReviewSummaryEdits {}

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/review_summary_edits.graphql"
)]
pub(crate) struct ReviewSummaryEdits;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/add_pull_request_review_thread_reply.graphql"
)]
pub(crate) struct AddPullRequestReviewThreadReply;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/add_pull_request_review_thread.graphql",
    extern_enums("DiffSide", "PullRequestReviewThreadSubjectType")
)]
pub(crate) struct AddPullRequestReviewThread;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/add_comment.graphql"
)]
pub(crate) struct AddComment;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/resolve_review_thread.graphql"
)]
pub(crate) struct ResolveReviewThread;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/unresolve_review_thread.graphql"
)]
pub(crate) struct UnresolveReviewThread;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/update_pull_request_review_comment.graphql"
)]
pub(crate) struct UpdatePullRequestReviewComment;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/delete_pull_request_review_comment.graphql"
)]
pub(crate) struct DeletePullRequestReviewComment;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/add_pull_request_review.graphql",
    extern_enums("PullRequestReviewState")
)]
pub(crate) struct AddPullRequestReview;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/submit_pull_request_review.graphql",
    extern_enums("PullRequestReviewEvent", "PullRequestReviewState")
)]
pub(crate) struct SubmitPullRequestReview;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/delete_pull_request_review.graphql",
    extern_enums("PullRequestReviewState")
)]
pub(crate) struct DeletePullRequestReview;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/dismiss_pull_request_review.graphql",
    extern_enums("PullRequestReviewState")
)]
pub(crate) struct DismissPullRequestReview;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/update_pull_request_review.graphql",
    extern_enums("PullRequestReviewState")
)]
pub(crate) struct UpdatePullRequestReview;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/add_reaction.graphql",
    extern_enums("ReactionContent")
)]
pub(crate) struct AddReaction;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/remove_reaction.graphql",
    extern_enums("ReactionContent")
)]
pub(crate) struct RemoveReaction;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/mark_pull_request_ready_for_review.graphql"
)]
pub(crate) struct MarkPullRequestReadyForReview;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/convert_pull_request_to_draft.graphql"
)]
pub(crate) struct ConvertPullRequestToDraft;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/minimize_comment.graphql",
    extern_enums("ReportedContentClassifiers")
)]
pub(crate) struct MinimizeComment;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_hover_review.graphql"
)]
pub(crate) struct PullRequestHoverReview;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_timeline.graphql"
)]
pub(crate) struct PullRequestTimeline;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_conversation_probe.graphql"
)]
pub(crate) struct PullRequestConversationProbe;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_sync_page.graphql"
)]
pub(crate) struct PullRequestSyncPage;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_inbox_page.graphql"
)]
pub(crate) struct PullRequestInboxPage;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_sync_probe.graphql",
    extern_enums("PullRequestState")
)]
pub(crate) struct PullRequestSyncProbe;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_inbox_probe.graphql"
)]
pub(crate) struct PullRequestInboxProbe;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_review_threads.graphql",
    extern_enums(
        "DiffSide",
        "PullRequestReviewThreadSubjectType",
        "CommentAuthorAssociation",
        "ReactionContent",
        "PullRequestReviewState"
    )
)]
pub(crate) struct PullRequestReviewThreads;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/review_thread_comments.graphql",
    extern_enums("CommentAuthorAssociation", "ReactionContent", "PullRequestReviewState")
)]
pub(crate) struct ReviewThreadComments;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_merge_options.graphql"
)]
pub(crate) struct PullRequestMergeOptions;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/pull_request_queue_standing.graphql"
)]
pub(crate) struct PullRequestQueueStanding;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/repository_collaborators.graphql"
)]
pub(crate) struct RepositoryCollaborators;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/repository_assignable_users.graphql"
)]
pub(crate) struct RepositoryAssignableUsers;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/repository_viewer_permission.graphql"
)]
pub(crate) struct RepositoryViewerPermission;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/enable_pull_request_auto_merge.graphql"
)]
pub(crate) struct EnablePullRequestAutoMerge;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/disable_pull_request_auto_merge.graphql"
)]
pub(crate) struct DisablePullRequestAutoMerge;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/enqueue_pull_request.graphql"
)]
pub(crate) struct EnqueuePullRequest;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/dequeue_pull_request.graphql"
)]
pub(crate) struct DequeuePullRequest;

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/repository_issues.graphql"
)]
pub(crate) struct RepositoryIssues;
