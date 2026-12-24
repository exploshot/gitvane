use graphql_client::GraphQLQuery;
use serde::{Deserialize, Serialize};
use shared_errors::{DispatchPhase, Error, Result};

use crate::contract::dto::{ReviewVerdict, WriteOutcome};
use crate::contract::identity::RepositoryIdentity;
use crate::github::{GithubAdapter, map_write, positive_number, pre_send};
use crate::github_graphql::{
    AddComment, AddPullRequestReview, AddPullRequestReviewThread, AddPullRequestReviewThreadReply,
    AddReaction, ConvertPullRequestToDraft, DeletePullRequestReview,
    DeletePullRequestReviewComment, DismissPullRequestReview, MarkPullRequestReadyForReview,
    MinimizeComment, RemoveReaction, ResolveReviewThread, SubmitPullRequestReview,
    UnresolveReviewThread, UpdatePullRequestReview, UpdatePullRequestReviewComment, add_comment,
    add_pull_request_review, add_pull_request_review_thread, add_pull_request_review_thread_reply,
    add_reaction, convert_pull_request_to_draft, delete_pull_request_review,
    delete_pull_request_review_comment, dismiss_pull_request_review,
    mark_pull_request_ready_for_review, minimize_comment, remove_reaction, resolve_review_thread,
    submit_pull_request_review, unresolve_review_thread, update_pull_request_review,
    update_pull_request_review_comment,
};
use crate::github_review_comment::{ThreadDiffSide, ThreadSubjectType};
use crate::provider_issues::post_issue_comment as post_comment;
use crate::wire;
use shared_types::DiffSide;
use shared_types::provider::ProviderThreadAnchor;

const REVIEW_HEAD_CHANGED: &str = "review head changed";
const MAX_NODE_ID_BYTES: usize = 256;
const NODE_ID_EXTRA_BYTES: &[u8] = b"_-=";
const INVALID_INPUT_SUFFIX: &str = "is not a valid mutation input";

const THREAD_ID_FIELD: &str = "thread id";
const COMMENT_ID_FIELD: &str = "comment id";
const REVIEW_ID_FIELD: &str = "review id";
const SUBJECT_ID_FIELD: &str = "subject id";
const BODY_FIELD: &str = "body";
const MUTATED_ID_FIELD: &str = "mutated node id";
const PULL_REQUEST_ID_FIELD: &str = "pull request id";
const THREAD_PATH_FIELD: &str = "thread path";
const THREAD_LINE_FIELD: &str = "thread line";
const THREAD_RANGE_FIELD: &str = "thread range";
const EXPECTED_HEAD_FIELD: &str = "expected_head";
const NODE_ID_KEY: &str = "node_id";
const THREAD_CONTAINER: &str = "thread";
const COMMENT_EDGE_CONTAINER: &str = "commentEdge";
const REVIEW_VERDICT_FIELD: &str = "review verdict";
const REVIEW_CONTAINER: &str = "pullRequestReview";
const REVIEW_STATE_FIELD: &str = "pullRequestReview state";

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

pub(crate) fn review_event(verdict: ReviewVerdict) -> Result<PullRequestReviewEvent> {
    match verdict {
        ReviewVerdict::Approved => Ok(PullRequestReviewEvent::Approve),
        ReviewVerdict::ChangesRequested => Ok(PullRequestReviewEvent::RequestChanges),
        ReviewVerdict::Commented => Ok(PullRequestReviewEvent::Comment),
        _ => Err(wire::rejected(REVIEW_VERDICT_FIELD)),
    }
}

fn thread_side(side: DiffSide) -> ThreadDiffSide {
    match side {
        DiffSide::Old => ThreadDiffSide::Left,
        DiffSide::New => ThreadDiffSide::Right,
    }
}

fn thread_line(line: u64) -> Result<i64> {
    match i64::try_from(line) {
        Ok(line) if line > 0 => Ok(line),
        _ => Err(invalid_input(THREAD_LINE_FIELD)),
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
    wire::prose_str(raw, field).map_err(|_| invalid_input(field))
}

pub(crate) fn comment_body(raw: &str, field: &str) -> Result<String> {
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

fn review_receipt(
    review: Option<(&str, PullRequestReviewState)>,
    review_id: Option<&str>,
    accepts: impl FnOnce(PullRequestReviewState) -> bool,
) -> Result<MutatedNode> {
    let (id, state) = review.ok_or_else(|| wire::rejected(REVIEW_CONTAINER))?;
    let node = confirmed_node(REVIEW_CONTAINER, Some(id), review_id)?;
    if accepts(state) { Ok(node) } else { Err(wire::rejected(REVIEW_STATE_FIELD)) }
}

macro_rules! review_receipt_of {
    ($data:expr, $payload:ident, $review_id:expr, $accepts:expr) => {{
        let review = $data
            .$payload
            .as_ref()
            .and_then(|payload| payload.pull_request_review.as_ref())
            .map(|review| (review.id.as_str(), review.state));
        review_receipt(review, $review_id, $accepts)
    }};
}

fn optional_review_body(raw: Option<&str>) -> Result<Option<String>> {
    raw.map(|raw| comment_body(raw, BODY_FIELD)).transpose()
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

#[derive(Debug, Clone, Copy)]
pub struct ReviewThreadDraft<'a> {
    pub path: &'a str,
    pub anchor: &'a ProviderThreadAnchor,
    pub body: &'a str,
}

impl GithubAdapter {
    pub(crate) async fn write_mutation<Q: GraphQLQuery, T>(
        &self,
        variables: Q::Variables,
        parse: impl FnOnce(&Q::ResponseData) -> Result<T>,
    ) -> Result<WriteOutcome<T>> {
        map_write(self.client().execute_github_mutation::<Q>(variables).await?, parse)
    }

    async fn pull_request_node(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<(String, String)> {
        let (value, change) = self
            .pull_request_value(repository, number)
            .await
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        let id = wire::text(&value, NODE_ID_KEY)
            .and_then(|raw| node_id(&raw, PULL_REQUEST_ID_FIELD))
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        Ok((id, change.head_oid))
    }

    async fn pinned_pull_request_node(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<String> {
        let (id, head_oid) = self.pull_request_node(repository, number).await?;
        if head_oid == expected_head {
            Ok(id)
        } else {
            Err(Error::ReviewHeadChanged { reason: REVIEW_HEAD_CHANGED.to_owned() }
                .with_dispatch_phase(DispatchPhase::PreSend))
        }
    }

    pub async fn create_review_thread(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        draft: ReviewThreadDraft<'_>,
        pending_review_id: Option<&str>,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let expected_head = wire::commit_oid(expected_head, EXPECTED_HEAD_FIELD)
            .map_err(|_| invalid_input(EXPECTED_HEAD_FIELD))?;
        let path = wire::repository_relative_path(draft.path, THREAD_PATH_FIELD)
            .map_err(|_| invalid_input(THREAD_PATH_FIELD))?;
        let body = comment_body(draft.body, BODY_FIELD)?;
        let (subject_type, line, side, start_line, start_side) = match *draft.anchor {
            ProviderThreadAnchor::File => (ThreadSubjectType::File, None, None, None, None),
            ProviderThreadAnchor::Line { side, line, start_line, start_side } => {
                let end_line = thread_line(line)?;
                let start_line = match (start_line, start_side) {
                    (None, None) => None,
                    (Some(start), Some(start_side)) if start_side == side => {
                        let start = thread_line(start)?;
                        if start >= end_line {
                            return Err(invalid_input(THREAD_RANGE_FIELD));
                        }
                        Some(start)
                    }
                    _ => return Err(invalid_input(THREAD_RANGE_FIELD)),
                };
                let side = thread_side(side);
                (
                    ThreadSubjectType::Line,
                    Some(end_line),
                    Some(side),
                    start_line,
                    start_line.map(|_| side),
                )
            }
        };
        let pull_request_id =
            self.pinned_pull_request_node(repository, number, &expected_head).await?;
        let pull_request_review_id =
            pending_review_id.map(|id| node_id(id, REVIEW_ID_FIELD)).transpose()?;
        let variables = add_pull_request_review_thread::Variables {
            pull_request_id: pull_request_review_id.is_none().then_some(pull_request_id),
            pull_request_review_id,
            path,
            body,
            subject_type,
            line,
            side,
            start_line,
            start_side,
        };
        self.write_mutation::<AddPullRequestReviewThread, _>(variables, |data| {
            let id = data
                .add_pull_request_review_thread
                .as_ref()
                .and_then(|payload| payload.thread.as_ref())
                .map(|thread| thread.id.as_str());
            confirmed_node(THREAD_CONTAINER, id, None)
        })
        .await
    }

    pub async fn create_pending_review(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        body: Option<&str>,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let expected_head = wire::commit_oid(expected_head, EXPECTED_HEAD_FIELD)
            .map_err(|_| invalid_input(EXPECTED_HEAD_FIELD))?;
        let body = optional_review_body(body)?;
        let pull_request_id =
            self.pinned_pull_request_node(repository, number, &expected_head).await?;
        let variables =
            add_pull_request_review::Variables { pull_request_id, commit_oid: expected_head, body };
        self.write_mutation::<AddPullRequestReview, _>(variables, |data| {
            review_receipt_of!(data, add_pull_request_review, None, |state| state
                == PullRequestReviewState::Pending)
        })
        .await
    }

    pub async fn submit_pending_review(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        review_id: &str,
        verdict: ReviewVerdict,
        body: Option<&str>,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let expected_head = wire::commit_oid(expected_head, EXPECTED_HEAD_FIELD)
            .map_err(|_| invalid_input(EXPECTED_HEAD_FIELD))?;
        let review_id = node_id(review_id, REVIEW_ID_FIELD)?;
        let event = review_event(verdict)?;
        let body = optional_review_body(body)?;
        self.pinned_pull_request_node(repository, number, &expected_head).await?;
        let variables =
            submit_pull_request_review::Variables { review_id: review_id.clone(), event, body };
        self.write_mutation::<SubmitPullRequestReview, _>(variables, |data| {
            review_receipt_of!(data, submit_pull_request_review, Some(&review_id), |state| state
                != PullRequestReviewState::Pending)
        })
        .await
    }

    pub async fn delete_pending_review(
        &self,
        review_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let review_id = node_id(review_id, REVIEW_ID_FIELD)?;
        let variables = delete_pull_request_review::Variables { review_id: review_id.clone() };
        self.write_mutation::<DeletePullRequestReview, _>(variables, |data| {
            review_receipt_of!(data, delete_pull_request_review, Some(&review_id), |state| state
                == PullRequestReviewState::Pending)
        })
        .await
    }

    pub async fn dismiss_review(
        &self,
        review_id: &str,
        message: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let review_id = node_id(review_id, REVIEW_ID_FIELD)?;
        let variables = dismiss_pull_request_review::Variables {
            review_id: review_id.clone(),
            message: comment_body(message, BODY_FIELD)?,
        };
        self.write_mutation::<DismissPullRequestReview, _>(variables, |data| {
            review_receipt_of!(data, dismiss_pull_request_review, Some(&review_id), |state| state
                == PullRequestReviewState::Dismissed)
        })
        .await
    }

    pub async fn update_review_body(
        &self,
        review_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let review_id = node_id(review_id, REVIEW_ID_FIELD)?;
        let variables = update_pull_request_review::Variables {
            review_id: review_id.clone(),
            body: comment_body(body, BODY_FIELD)?,
        };
        self.write_mutation::<UpdatePullRequestReview, _>(variables, |data| {
            review_receipt_of!(data, update_pull_request_review, Some(&review_id), |_| true)
        })
        .await
    }

    pub async fn create_issue_comment(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let body = comment_body(body, BODY_FIELD)?;
        let (subject_id, _) = self.pull_request_node(repository, number).await?;
        let variables = add_comment::Variables { subject_id, body };
        self.write_mutation::<AddComment, _>(variables, |data| {
            let id = data
                .add_comment
                .as_ref()
                .and_then(|payload| payload.comment_edge.as_ref())
                .and_then(|edge| edge.node.as_ref())
                .map(|node| node.id.as_str());
            confirmed_node(COMMENT_EDGE_CONTAINER, id, None)
        })
        .await
    }

    pub async fn comment_on_issue(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        body: &str,
    ) -> Result<WriteOutcome<shared_types::IssueComment>> {
        let body = pre_send(comment_body(body, BODY_FIELD))?;
        let path = pre_send(self.repository_path(repository).await)?;
        let number = pre_send(positive_number(number))?;
        let outcome = post_comment(self.client(), path, number, "comments", body).await?;
        map_write(outcome, |value| {
            crate::provider_issues::github_comment(value)?.ok_or_else(|| wire::rejected("comment"))
        })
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

    pub(crate) async fn mark_pull_request_ready(
        &self,
        pull_request_id: &str,
    ) -> Result<WriteOutcome<()>> {
        let variables = mark_pull_request_ready_for_review::Variables {
            pull_request_id: node_id(pull_request_id, PULL_REQUEST_ID_FIELD)?,
        };
        self.write_mutation::<MarkPullRequestReadyForReview, _>(variables, |data| {
            let pull_request = data
                .mark_pull_request_ready_for_review
                .as_ref()
                .and_then(|payload| payload.pull_request.as_ref())
                .ok_or_else(|| wire::rejected("pullRequest"))?;
            confirmed_node("pullRequest", Some(&pull_request.id), Some(pull_request_id))?;
            if pull_request.is_draft { Err(wire::rejected("isDraft")) } else { Ok(()) }
        })
        .await
    }

    pub(crate) async fn convert_pull_request_to_draft(
        &self,
        pull_request_id: &str,
    ) -> Result<WriteOutcome<()>> {
        let variables = convert_pull_request_to_draft::Variables {
            pull_request_id: node_id(pull_request_id, PULL_REQUEST_ID_FIELD)?,
        };
        self.write_mutation::<ConvertPullRequestToDraft, _>(variables, |data| {
            let pull_request = data
                .convert_pull_request_to_draft
                .as_ref()
                .and_then(|payload| payload.pull_request.as_ref())
                .ok_or_else(|| wire::rejected("pullRequest"))?;
            confirmed_node("pullRequest", Some(&pull_request.id), Some(pull_request_id))?;
            if pull_request.is_draft { Ok(()) } else { Err(wire::rejected("isDraft")) }
        })
        .await
    }
}
