use graphql_client::GraphQLQuery;
use serde::{Deserialize, Serialize};
use shared_errors::{DispatchPhase, Error, Result};

use crate::contract::dto::{DiffSide, ReviewVerdict, WriteOutcome};
use crate::contract::identity::RepositoryIdentity;
use crate::github::{GithubAdapter, borrow_path, map_write, parse_change_request, positive_number};
use crate::github_graphql::{
    AddComment, AddPullRequestReviewThread, AddPullRequestReviewThreadReply, AddReaction,
    DeletePullRequestReviewComment, MarkPullRequestReadyForReview, MinimizeComment, RemoveReaction,
    ResolveReviewThread, UnresolveReviewThread, UpdatePullRequestReviewComment, add_comment,
    add_pull_request_review_thread, add_pull_request_review_thread_reply, add_reaction,
    delete_pull_request_review_comment, mark_pull_request_ready_for_review, minimize_comment,
    remove_reaction, resolve_review_thread, unresolve_review_thread,
    update_pull_request_review_comment,
};
use crate::github_review_comment::{ThreadDiffSide, ThreadSubjectType};
use crate::wire;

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
const HEAD_CHANGED: &str = "review head changed";
const REVIEW_VERDICT_FIELD: &str = "review verdict";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewThreadAnchor {
    File,
    Line { side: DiffSide, line: u64, range_start: Option<(u64, DiffSide)> },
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
        DiffSide::Original => ThreadDiffSide::Left,
        DiffSide::Modified => ThreadDiffSide::Right,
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

impl GithubAdapter {
    async fn write_mutation<Q: GraphQLQuery, T>(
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
        let mut path = self.repository_path(repository).await?;
        path.extend(["pulls".to_owned(), positive_number(number)?]);
        let value = self.client().get(&borrow_path(&path)).await?;
        let change = parse_change_request(&value, self.scope().instance(), repository.remote_id())?;
        if change.number != number {
            return Err(wire::rejected("pull request number"));
        }
        let id = node_id(&wire::text(&value, NODE_ID_KEY)?, PULL_REQUEST_ID_FIELD)?;
        Ok((id, change.head_oid))
    }

    pub async fn create_review_thread(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        path: &str,
        anchor: NewThreadAnchor,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let expected_head = wire::commit_oid(expected_head, EXPECTED_HEAD_FIELD)?;
        let path = wire::repository_relative_path(path, THREAD_PATH_FIELD)
            .map_err(|_| invalid_input(THREAD_PATH_FIELD))?;
        let body = comment_body(body, BODY_FIELD)?;
        let (subject_type, line, side, start_line, start_side) = match anchor {
            NewThreadAnchor::File => (ThreadSubjectType::File, None, None, None, None),
            NewThreadAnchor::Line { side, line: end, range_start } => {
                let end_line = thread_line(end)?;
                let (start_line, start_side) = match range_start {
                    Some((start, start_side)) => {
                        let start = thread_line(start)?;
                        if start >= end_line {
                            return Err(invalid_input(THREAD_RANGE_FIELD));
                        }
                        (Some(start), Some(thread_side(start_side)))
                    }
                    None => (None, None),
                };
                (
                    ThreadSubjectType::Line,
                    Some(end_line),
                    Some(thread_side(side)),
                    start_line,
                    start_side,
                )
            }
        };
        let (pull_request_id, head_oid) = self
            .pull_request_node(repository, number)
            .await
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        if head_oid != expected_head {
            return Err(Error::Validation { reason: HEAD_CHANGED.to_owned() }
                .with_dispatch_phase(DispatchPhase::PreSend));
        }
        let variables = add_pull_request_review_thread::Variables {
            pull_request_id,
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
            confirmed_node("thread", id, None)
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
        let (subject_id, _) = self
            .pull_request_node(repository, number)
            .await
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        let variables = add_comment::Variables { subject_id, body };
        self.write_mutation::<AddComment, _>(variables, |data| {
            let id = data
                .add_comment
                .as_ref()
                .and_then(|payload| payload.comment_edge.as_ref())
                .and_then(|edge| edge.node.as_ref())
                .map(|node| node.id.as_str());
            confirmed_node("commentEdge", id, None)
        })
        .await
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
}
