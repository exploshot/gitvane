use graphql_client::GraphQLQuery;
use serde::{Deserialize, Serialize};
use shared_errors::{DispatchPhase, Error, Result};

use crate::contract::dto::{ReviewVerdict, WriteOutcome};
use crate::github::{GithubAdapter, map_write};
use crate::github_graphql::{
    AddPullRequestReview, AddPullRequestReviewThreadReply, AddReaction, DeletePullRequestReview,
    DeletePullRequestReviewComment, DismissPullRequestReview, MinimizeComment, RemoveReaction,
    ResolveReviewThread, SubmitPullRequestReview, UnresolveReviewThread, UpdatePullRequestReview,
    UpdatePullRequestReviewComment, add_pull_request_review, add_pull_request_review_thread_reply,
    add_reaction, delete_pull_request_review, delete_pull_request_review_comment,
    dismiss_pull_request_review, minimize_comment, remove_reaction, resolve_review_thread,
    submit_pull_request_review, unresolve_review_thread, update_pull_request_review,
    update_pull_request_review_comment,
};
use crate::wire;

const MAX_NODE_ID_BYTES: usize = 256;
const NODE_ID_EXTRA_BYTES: &[u8] = b"_-=";
const INVALID_INPUT_SUFFIX: &str = "is not a valid mutation input";

const THREAD_ID_FIELD: &str = "thread id";
const COMMENT_ID_FIELD: &str = "comment id";
const REVIEW_ID_FIELD: &str = "review id";
const SUBJECT_ID_FIELD: &str = "subject id";
const PULL_REQUEST_ID_FIELD: &str = "pull request id";
const BODY_FIELD: &str = "body";
const MESSAGE_FIELD: &str = "message";
const MUTATED_ID_FIELD: &str = "mutated node id";
const REVIEW_STATE_FIELD: &str = "review state";
const REVIEW_VERDICT_FIELD: &str = "review verdict";
const COMMIT_OID_FIELD: &str = "commit oid";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReactionContent {
    ThumbsUp,
    ThumbsDown,
    Laugh,
    Hooray,
    Confused,
    Heart,
    Rocket,
    Eyes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MinimizeClassifier {
    Abuse,
    Duplicate,
    LowQuality,
    OffTopic,
    Outdated,
    Resolved,
    Spam,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum PullRequestReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum PullRequestReviewState {
    Pending,
    Commented,
    Approved,
    ChangesRequested,
    Dismissed,
}

impl From<PullRequestReviewState> for ReviewVerdict {
    fn from(state: PullRequestReviewState) -> Self {
        match state {
            PullRequestReviewState::Pending => Self::Pending,
            PullRequestReviewState::Commented => Self::Commented,
            PullRequestReviewState::Approved => Self::Approved,
            PullRequestReviewState::ChangesRequested => Self::ChangesRequested,
            PullRequestReviewState::Dismissed => Self::Dismissed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutatedNode {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReceipt {
    pub id: String,
    pub state: ReviewVerdict,
}

pub(crate) fn review_event(verdict: ReviewVerdict) -> Result<PullRequestReviewEvent> {
    match verdict {
        ReviewVerdict::Approved => Ok(PullRequestReviewEvent::Approve),
        ReviewVerdict::ChangesRequested => Ok(PullRequestReviewEvent::RequestChanges),
        ReviewVerdict::Commented => Ok(PullRequestReviewEvent::Comment),
        _ => Err(wire::rejected(REVIEW_VERDICT_FIELD)),
    }
}

fn invalid_input(field: &str) -> Error {
    Error::Validation { reason: format!("{field} {INVALID_INPUT_SUFFIX}") }
        .with_dispatch_phase(DispatchPhase::PreSend)
}

pub(crate) fn node_id(raw: &str, field: &str) -> Result<String> {
    let valid = !raw.is_empty()
        && raw.len() <= MAX_NODE_ID_BYTES
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || NODE_ID_EXTRA_BYTES.contains(&byte));
    if valid { Ok(raw.to_owned()) } else { Err(invalid_input(field)) }
}

fn outgoing_text(raw: &str, field: &str) -> Result<String> {
    wire::outgoing_prose(raw, field).map_err(|_| invalid_input(field))
}

fn comment_body(raw: &str, field: &str) -> Result<String> {
    if raw.trim().is_empty() {
        return Err(invalid_input(field));
    }
    outgoing_text(raw, field)
}

fn confirmed_node(
    container: &str,
    id: Option<&str>,
    expected_id: Option<&str>,
) -> Result<MutatedNode> {
    let id = wire::bounded_text(id.ok_or_else(|| wire::rejected(container))?, "id")?;
    match expected_id {
        Some(expected) if expected != id => Err(wire::rejected(MUTATED_ID_FIELD)),
        _ => Ok(MutatedNode { id }),
    }
}

fn thread_resolution(
    thread: Option<(&str, bool)>,
    thread_id: &str,
    resolved: bool,
) -> Result<MutatedNode> {
    let (id, is_resolved) = thread.ok_or_else(|| wire::rejected("thread"))?;
    let node = confirmed_node("thread", Some(id), Some(thread_id))?;
    if is_resolved == resolved { Ok(node) } else { Err(wire::rejected("isResolved")) }
}

fn reaction_receipt(
    reaction: Option<(&str, ReactionContent)>,
    subject: Option<&str>,
    subject_id: &str,
    content: ReactionContent,
) -> Result<MutatedNode> {
    let (id, shown) = reaction.ok_or_else(|| wire::rejected("reaction"))?;
    let shown_subject = subject.ok_or_else(|| wire::rejected("subject"))?;
    if shown == content && shown_subject == subject_id {
        confirmed_node("reaction", Some(id), None)
    } else {
        Err(wire::rejected("reaction"))
    }
}

fn review_receipt(
    review: Option<(&str, PullRequestReviewState)>,
    expected_id: Option<&str>,
    expected_state: Option<ReviewVerdict>,
) -> Result<ReviewReceipt> {
    let (id, raw_state) = review.ok_or_else(|| wire::rejected("pullRequestReview"))?;
    let state = ReviewVerdict::from(raw_state);
    if expected_state.is_some_and(|expected| expected != state) {
        return Err(wire::rejected(REVIEW_STATE_FIELD));
    }
    let node = confirmed_node("pullRequestReview", Some(id), expected_id)?;
    Ok(ReviewReceipt { id: node.id, state })
}

impl GithubAdapter {
    async fn write_mutation<Q: GraphQLQuery, T>(
        &self,
        variables: Q::Variables,
        parse: impl FnOnce(&Q::ResponseData) -> Result<T>,
    ) -> Result<WriteOutcome<T>> {
        map_write(self.client().execute_github_mutation::<Q>(variables).await?, parse)
    }

    pub async fn reply_to_review_thread(
        &self,
        thread_id: &str,
        body: &str,
        review_id: Option<&str>,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let variables = add_pull_request_review_thread_reply::Variables {
            thread_id: node_id(thread_id, THREAD_ID_FIELD)?,
            body: comment_body(body, BODY_FIELD)?,
            review_id: review_id.map(|id| node_id(id, REVIEW_ID_FIELD)).transpose()?,
        };
        self.write_mutation::<AddPullRequestReviewThreadReply, _>(variables, |data| {
            let id = data
                .add_pull_request_review_thread_reply
                .as_ref()
                .and_then(|payload| payload.comment.as_ref())
                .map(|comment| comment.id.as_str());
            confirmed_node("comment", id, None)
        })
        .await
    }

    pub async fn resolve_review_thread(
        &self,
        thread_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let variables =
            resolve_review_thread::Variables { thread_id: node_id(thread_id, THREAD_ID_FIELD)? };
        self.write_mutation::<ResolveReviewThread, _>(variables, |data| {
            let thread = data
                .resolve_review_thread
                .as_ref()
                .and_then(|payload| payload.thread.as_ref())
                .map(|thread| (thread.id.as_str(), thread.is_resolved));
            thread_resolution(thread, thread_id, true)
        })
        .await
    }

    pub async fn unresolve_review_thread(
        &self,
        thread_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let variables =
            unresolve_review_thread::Variables { thread_id: node_id(thread_id, THREAD_ID_FIELD)? };
        self.write_mutation::<UnresolveReviewThread, _>(variables, |data| {
            let thread = data
                .unresolve_review_thread
                .as_ref()
                .and_then(|payload| payload.thread.as_ref())
                .map(|thread| (thread.id.as_str(), thread.is_resolved));
            thread_resolution(thread, thread_id, false)
        })
        .await
    }

    pub async fn edit_review_comment(
        &self,
        comment_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let variables = update_pull_request_review_comment::Variables {
            comment_id: node_id(comment_id, COMMENT_ID_FIELD)?,
            body: comment_body(body, BODY_FIELD)?,
        };
        self.write_mutation::<UpdatePullRequestReviewComment, _>(variables, |data| {
            let id = data
                .update_pull_request_review_comment
                .as_ref()
                .and_then(|payload| payload.pull_request_review_comment.as_ref())
                .map(|comment| comment.id.as_str());
            confirmed_node("pullRequestReviewComment", id, Some(comment_id))
        })
        .await
    }

    pub async fn delete_review_comment(
        &self,
        comment_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let variables = delete_pull_request_review_comment::Variables {
            comment_id: node_id(comment_id, COMMENT_ID_FIELD)?,
        };
        self.write_mutation::<DeletePullRequestReviewComment, _>(variables, |data| {
            let id = data
                .delete_pull_request_review_comment
                .as_ref()
                .and_then(|payload| payload.pull_request_review.as_ref())
                .map(|review| review.id.as_str());
            confirmed_node("pullRequestReview", id, None)
        })
        .await
    }

    pub async fn add_comment_reaction(
        &self,
        subject_id: &str,
        content: ReactionContent,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let variables =
            add_reaction::Variables { subject_id: node_id(subject_id, SUBJECT_ID_FIELD)?, content };
        self.write_mutation::<AddReaction, _>(variables, |data| {
            let payload = data.add_reaction.as_ref();
            let reaction = payload
                .and_then(|payload| payload.reaction.as_ref())
                .map(|reaction| (reaction.id.as_str(), reaction.content));
            let subject = payload
                .and_then(|payload| payload.subject.as_ref())
                .map(|subject| subject.id.as_str());
            reaction_receipt(reaction, subject, subject_id, content)
        })
        .await
    }

    pub async fn remove_comment_reaction(
        &self,
        subject_id: &str,
        content: ReactionContent,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let variables = remove_reaction::Variables {
            subject_id: node_id(subject_id, SUBJECT_ID_FIELD)?,
            content,
        };
        self.write_mutation::<RemoveReaction, _>(variables, |data| {
            let payload = data.remove_reaction.as_ref();
            let reaction = payload
                .and_then(|payload| payload.reaction.as_ref())
                .map(|reaction| (reaction.id.as_str(), reaction.content));
            let subject = payload
                .and_then(|payload| payload.subject.as_ref())
                .map(|subject| subject.id.as_str());
            reaction_receipt(reaction, subject, subject_id, content)
        })
        .await
    }

    pub async fn minimize_comment(
        &self,
        subject_id: &str,
        classifier: MinimizeClassifier,
    ) -> Result<WriteOutcome<()>> {
        let variables = minimize_comment::Variables {
            subject_id: node_id(subject_id, SUBJECT_ID_FIELD)?,
            classifier,
        };
        self.write_mutation::<MinimizeComment, _>(variables, |data| {
            let minimized = data
                .minimize_comment
                .as_ref()
                .and_then(|payload| payload.minimized_comment.as_ref())
                .map(|comment| comment.is_minimized);
            match minimized {
                Some(true) => Ok(()),
                Some(false) => Err(wire::rejected("isMinimized")),
                None => Err(wire::rejected("minimizedComment")),
            }
        })
        .await
    }

    pub async fn create_pending_review(
        &self,
        pull_request_id: &str,
        body: Option<&str>,
        commit_oid: Option<&str>,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let variables = add_pull_request_review::Variables {
            pull_request_id: node_id(pull_request_id, PULL_REQUEST_ID_FIELD)?,
            body: body.map(|body| outgoing_text(body, BODY_FIELD)).transpose()?,
            commit_oid: commit_oid
                .map(|oid| {
                    wire::commit_oid(oid, COMMIT_OID_FIELD)
                        .map_err(|_| invalid_input(COMMIT_OID_FIELD))
                })
                .transpose()?,
        };
        self.write_mutation::<AddPullRequestReview, _>(variables, |data| {
            let review = data
                .add_pull_request_review
                .as_ref()
                .and_then(|payload| payload.pull_request_review.as_ref())
                .map(|review| (review.id.as_str(), review.state));
            review_receipt(review, None, Some(ReviewVerdict::Pending))
        })
        .await
    }

    pub async fn submit_pending_review(
        &self,
        review_id: &str,
        verdict: ReviewVerdict,
        body: Option<&str>,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let event = review_event(verdict)
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        let variables = submit_pull_request_review::Variables {
            review_id: node_id(review_id, REVIEW_ID_FIELD)?,
            event,
            body: body.map(|body| outgoing_text(body, BODY_FIELD)).transpose()?,
        };
        self.write_mutation::<SubmitPullRequestReview, _>(variables, |data| {
            let review = data
                .submit_pull_request_review
                .as_ref()
                .and_then(|payload| payload.pull_request_review.as_ref())
                .map(|review| (review.id.as_str(), review.state));
            review_receipt(review, Some(review_id), Some(verdict))
        })
        .await
    }

    pub async fn delete_pending_review(
        &self,
        review_id: &str,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let variables = delete_pull_request_review::Variables {
            review_id: node_id(review_id, REVIEW_ID_FIELD)?,
        };
        self.write_mutation::<DeletePullRequestReview, _>(variables, |data| {
            let review = data
                .delete_pull_request_review
                .as_ref()
                .and_then(|payload| payload.pull_request_review.as_ref())
                .map(|review| (review.id.as_str(), review.state));
            review_receipt(review, Some(review_id), None)
        })
        .await
    }

    pub async fn update_review_body(
        &self,
        review_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let variables = update_pull_request_review::Variables {
            review_id: node_id(review_id, REVIEW_ID_FIELD)?,
            body: outgoing_text(body, BODY_FIELD)?,
        };
        self.write_mutation::<UpdatePullRequestReview, _>(variables, |data| {
            let review = data
                .update_pull_request_review
                .as_ref()
                .and_then(|payload| payload.pull_request_review.as_ref())
                .map(|review| (review.id.as_str(), review.state));
            review_receipt(review, Some(review_id), None)
        })
        .await
    }

    pub async fn dismiss_review(
        &self,
        review_id: &str,
        message: &str,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let variables = dismiss_pull_request_review::Variables {
            review_id: node_id(review_id, REVIEW_ID_FIELD)?,
            message: comment_body(message, MESSAGE_FIELD)?,
        };
        self.write_mutation::<DismissPullRequestReview, _>(variables, |data| {
            let review = data
                .dismiss_pull_request_review
                .as_ref()
                .and_then(|payload| payload.pull_request_review.as_ref())
                .map(|review| (review.id.as_str(), review.state));
            review_receipt(review, Some(review_id), Some(ReviewVerdict::Dismissed))
        })
        .await
    }
}
