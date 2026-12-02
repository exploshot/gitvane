use std::fmt;
use std::string::{String as DateTime, String as GitObjectID, String as URI};

use graphql_client::GraphQLQuery;
use serde::{Deserialize, Deserializer, de};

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
impl ReadQuery for PullRequestTimeline {}
impl ReadQuery for PullRequestSyncPage {}
impl ReadQuery for PullRequestInboxPage {}
impl ReadQuery for PullRequestReviewThreads {}
impl ReadQuery for ReviewThreadComments {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BigInt(String);

impl BigInt {
    pub(crate) fn into_decimal(self) -> String {
        self.0
    }
}

struct BigIntVisitor;

impl de::Visitor<'_> for BigIntVisitor {
    type Value = BigInt;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a decimal integer as a string or a number")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<BigInt, E> {
        Ok(BigInt(value.to_owned()))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<BigInt, E> {
        Ok(BigInt(value.to_string()))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<BigInt, E> {
        Ok(BigInt(value.to_string()))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<BigInt, E> {
        Ok(BigInt(value.to_string()))
    }
}

impl<'de> Deserialize<'de> for BigInt {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(BigIntVisitor)
    }
}

#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/octokit/schema.graphql",
    query_path = "graphql/github/add_pull_request_review_thread_reply.graphql"
)]
pub(crate) struct AddPullRequestReviewThreadReply;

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
    query_path = "graphql/github/minimize_comment.graphql",
    extern_enums("ReportedContentClassifiers")
)]
pub(crate) struct MinimizeComment;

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
    query_path = "graphql/github/update_pull_request_review.graphql",
    extern_enums("PullRequestReviewState")
)]
pub(crate) struct UpdatePullRequestReview;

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
