use serde_json::{Value, json};
use shared_errors::{DispatchPhase, Error, Result};

use crate::contract::dto::{ReviewVerdict, WriteOutcome};
use crate::github::{GithubAdapter, map_write};
use crate::wire;

const MAX_NODE_ID_BYTES: usize = 256;
const NODE_ID_EXTRA_BYTES: &[u8] = b"_-=";
const INVALID_INPUT_SUFFIX: &str = "is not a valid mutation input";

struct Spec {
    operation: &'static str,
    selection: &'static str,
}

const REPLY: Spec =
    Spec { operation: "AddPullRequestReviewThreadReply", selection: "comment { id }" };
const RESOLVE: Spec =
    Spec { operation: "ResolveReviewThread", selection: "thread { id isResolved }" };
const UNRESOLVE: Spec =
    Spec { operation: "UnresolveReviewThread", selection: "thread { id isResolved }" };
const UPDATE_COMMENT: Spec = Spec {
    operation: "UpdatePullRequestReviewComment",
    selection: "pullRequestReviewComment { id }",
};
const DELETE_COMMENT: Spec =
    Spec { operation: "DeletePullRequestReviewComment", selection: "pullRequestReview { id }" };
const ADD_REACTION: Spec =
    Spec { operation: "AddReaction", selection: "reaction { id content } subject { id }" };
const REMOVE_REACTION: Spec =
    Spec { operation: "RemoveReaction", selection: "reaction { id content } subject { id }" };
const MINIMIZE: Spec =
    Spec { operation: "MinimizeComment", selection: "minimizedComment { isMinimized }" };
const ADD_REVIEW: Spec =
    Spec { operation: "AddPullRequestReview", selection: "pullRequestReview { id state }" };
const SUBMIT_REVIEW: Spec =
    Spec { operation: "SubmitPullRequestReview", selection: "pullRequestReview { id state }" };
const DELETE_REVIEW: Spec =
    Spec { operation: "DeletePullRequestReview", selection: "pullRequestReview { id state }" };
const UPDATE_REVIEW: Spec =
    Spec { operation: "UpdatePullRequestReview", selection: "pullRequestReview { id state }" };
const DISMISS_REVIEW: Spec =
    Spec { operation: "DismissPullRequestReview", selection: "pullRequestReview { id state }" };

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

impl ReactionContent {
    fn graphql_name(self) -> &'static str {
        match self {
            Self::ThumbsUp => "THUMBS_UP",
            Self::ThumbsDown => "THUMBS_DOWN",
            Self::Laugh => "LAUGH",
            Self::Hooray => "HOORAY",
            Self::Confused => "CONFUSED",
            Self::Heart => "HEART",
            Self::Rocket => "ROCKET",
            Self::Eyes => "EYES",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinimizeClassifier {
    Abuse,
    Duplicate,
    LowQuality,
    OffTopic,
    Outdated,
    Resolved,
    Spam,
}

impl MinimizeClassifier {
    fn graphql_name(self) -> &'static str {
        match self {
            Self::Abuse => "ABUSE",
            Self::Duplicate => "DUPLICATE",
            Self::LowQuality => "LOW_QUALITY",
            Self::OffTopic => "OFF_TOPIC",
            Self::Outdated => "OUTDATED",
            Self::Resolved => "RESOLVED",
            Self::Spam => "SPAM",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitHubMutation {
    operation: &'static str,
    selection: &'static str,
    input: Value,
}

impl GitHubMutation {
    pub(crate) fn operation(&self) -> &'static str {
        self.operation
    }

    pub(crate) fn result_field(&self) -> String {
        let (first, rest) = self.operation.split_at(1);
        format!("{}{rest}", first.to_ascii_lowercase())
    }

    pub(crate) fn payload(&self) -> Value {
        let operation = self.operation;
        let field = self.result_field();
        let selection = self.selection;
        let query = format!(
            "mutation {operation}($input: {operation}Input!) {{ {field}(input: $input) {{ {selection} }} }}"
        );
        json!({ "query": query, "variables": { "input": self.input } })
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

pub(crate) fn review_event(verdict: ReviewVerdict) -> Result<&'static str> {
    match verdict {
        ReviewVerdict::Approved => Ok("APPROVE"),
        ReviewVerdict::ChangesRequested => Ok("REQUEST_CHANGES"),
        ReviewVerdict::Commented => Ok("COMMENT"),
        _ => Err(wire::rejected(REVIEW_VERDICT_FIELD)),
    }
}

fn review_state(raw: &str) -> Result<ReviewVerdict> {
    match raw {
        "APPROVED" => Ok(ReviewVerdict::Approved),
        "CHANGES_REQUESTED" => Ok(ReviewVerdict::ChangesRequested),
        "COMMENTED" => Ok(ReviewVerdict::Commented),
        "PENDING" => Ok(ReviewVerdict::Pending),
        "DISMISSED" => Ok(ReviewVerdict::Dismissed),
        _ => Err(wire::rejected(REVIEW_STATE_FIELD)),
    }
}

fn invalid_input(field: &str) -> Error {
    Error::Validation { reason: format!("{field} {INVALID_INPUT_SUFFIX}") }
        .with_dispatch_phase(DispatchPhase::PreSend)
}

fn node_id(raw: &str, field: &str) -> Result<String> {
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
    value: &Value,
    container: &str,
    expected_id: Option<&str>,
) -> Result<MutatedNode> {
    let id = wire::text(wire::object(value, container)?, "id")?;
    match expected_id {
        Some(expected) if expected != id => Err(wire::rejected(MUTATED_ID_FIELD)),
        _ => Ok(MutatedNode { id }),
    }
}

fn thread_resolution(value: &Value, thread_id: &str, resolved: bool) -> Result<MutatedNode> {
    let node = confirmed_node(value, "thread", Some(thread_id))?;
    if wire::flag(wire::object(value, "thread")?, "isResolved")? == resolved {
        Ok(node)
    } else {
        Err(wire::rejected("isResolved"))
    }
}

fn reaction_receipt(
    value: &Value,
    subject_id: &str,
    content: ReactionContent,
) -> Result<MutatedNode> {
    let matches = wire::text(wire::object(value, "reaction")?, "content")?
        == content.graphql_name()
        && wire::text(wire::object(value, "subject")?, "id")? == subject_id;
    if matches { confirmed_node(value, "reaction", None) } else { Err(wire::rejected("reaction")) }
}

fn review_receipt(
    value: &Value,
    expected_id: Option<&str>,
    expected_state: Option<ReviewVerdict>,
) -> Result<ReviewReceipt> {
    let state = review_state(&wire::text(wire::object(value, "pullRequestReview")?, "state")?)?;
    if expected_state.is_some_and(|expected| expected != state) {
        return Err(wire::rejected(REVIEW_STATE_FIELD));
    }
    let node = confirmed_node(value, "pullRequestReview", expected_id)?;
    Ok(ReviewReceipt { id: node.id, state })
}

impl GithubAdapter {
    async fn write_mutation<T>(
        &self,
        spec: Spec,
        input: Value,
        parse: impl FnOnce(&Value) -> Result<T>,
    ) -> Result<WriteOutcome<T>> {
        let mutation =
            GitHubMutation { operation: spec.operation, selection: spec.selection, input };
        map_write(self.client().execute_github_mutation(&mutation).await?, parse)
    }

    pub async fn reply_to_review_thread(
        &self,
        thread_id: &str,
        body: &str,
        review_id: Option<&str>,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let review_id = review_id.map(|id| node_id(id, REVIEW_ID_FIELD)).transpose()?;
        let input = json!({
            "pullRequestReviewThreadId": node_id(thread_id, THREAD_ID_FIELD)?,
            "body": comment_body(body, BODY_FIELD)?,
            "pullRequestReviewId": review_id,
        });
        self.write_mutation(REPLY, input, |value| confirmed_node(value, "comment", None)).await
    }

    pub async fn resolve_review_thread(
        &self,
        thread_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let input = json!({ "threadId": node_id(thread_id, THREAD_ID_FIELD)? });
        self.write_mutation(RESOLVE, input, |value| thread_resolution(value, thread_id, true)).await
    }

    pub async fn unresolve_review_thread(
        &self,
        thread_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let input = json!({ "threadId": node_id(thread_id, THREAD_ID_FIELD)? });
        self.write_mutation(UNRESOLVE, input, |value| thread_resolution(value, thread_id, false))
            .await
    }

    pub async fn edit_review_comment(
        &self,
        comment_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let input = json!({
            "pullRequestReviewCommentId": node_id(comment_id, COMMENT_ID_FIELD)?,
            "body": comment_body(body, BODY_FIELD)?,
        });
        self.write_mutation(UPDATE_COMMENT, input, |value| {
            confirmed_node(value, "pullRequestReviewComment", Some(comment_id))
        })
        .await
    }

    pub async fn delete_review_comment(
        &self,
        comment_id: &str,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let input = json!({ "id": node_id(comment_id, COMMENT_ID_FIELD)? });
        self.write_mutation(DELETE_COMMENT, input, |value| {
            confirmed_node(value, "pullRequestReview", None)
        })
        .await
    }

    pub async fn add_comment_reaction(
        &self,
        subject_id: &str,
        content: ReactionContent,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let input = json!({
            "subjectId": node_id(subject_id, SUBJECT_ID_FIELD)?,
            "content": content.graphql_name(),
        });
        self.write_mutation(ADD_REACTION, input, |value| {
            reaction_receipt(value, subject_id, content)
        })
        .await
    }

    pub async fn remove_comment_reaction(
        &self,
        subject_id: &str,
        content: ReactionContent,
    ) -> Result<WriteOutcome<MutatedNode>> {
        let input = json!({
            "subjectId": node_id(subject_id, SUBJECT_ID_FIELD)?,
            "content": content.graphql_name(),
        });
        self.write_mutation(REMOVE_REACTION, input, |value| {
            reaction_receipt(value, subject_id, content)
        })
        .await
    }

    pub async fn minimize_comment(
        &self,
        subject_id: &str,
        classifier: MinimizeClassifier,
    ) -> Result<WriteOutcome<()>> {
        let input = json!({
            "subjectId": node_id(subject_id, SUBJECT_ID_FIELD)?,
            "classifier": classifier.graphql_name(),
        });
        self.write_mutation(MINIMIZE, input, |value| {
            let minimized = wire::flag(wire::object(value, "minimizedComment")?, "isMinimized")?;
            if minimized { Ok(()) } else { Err(wire::rejected("isMinimized")) }
        })
        .await
    }

    pub async fn create_pending_review(
        &self,
        pull_request_id: &str,
        body: Option<&str>,
        commit_oid: Option<&str>,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let body = body.map(|body| outgoing_text(body, BODY_FIELD)).transpose()?;
        let commit_oid = commit_oid
            .map(|oid| {
                wire::commit_oid(oid, COMMIT_OID_FIELD).map_err(|_| invalid_input(COMMIT_OID_FIELD))
            })
            .transpose()?;
        let input = json!({
            "pullRequestId": node_id(pull_request_id, PULL_REQUEST_ID_FIELD)?,
            "body": body,
            "commitOID": commit_oid,
        });
        self.write_mutation(ADD_REVIEW, input, |value| {
            review_receipt(value, None, Some(ReviewVerdict::Pending))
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
        let body = body.map(|body| outgoing_text(body, BODY_FIELD)).transpose()?;
        let input = json!({
            "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)?,
            "event": event,
            "body": body,
        });
        self.write_mutation(SUBMIT_REVIEW, input, |value| {
            review_receipt(value, Some(review_id), Some(verdict))
        })
        .await
    }

    pub async fn delete_pending_review(
        &self,
        review_id: &str,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let input = json!({ "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)? });
        self.write_mutation(DELETE_REVIEW, input, |value| {
            review_receipt(value, Some(review_id), None)
        })
        .await
    }

    pub async fn update_review_body(
        &self,
        review_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let input = json!({
            "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)?,
            "body": outgoing_text(body, BODY_FIELD)?,
        });
        self.write_mutation(UPDATE_REVIEW, input, |value| {
            review_receipt(value, Some(review_id), None)
        })
        .await
    }

    pub async fn dismiss_review(
        &self,
        review_id: &str,
        message: &str,
    ) -> Result<WriteOutcome<ReviewReceipt>> {
        let input = json!({
            "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)?,
            "message": comment_body(message, MESSAGE_FIELD)?,
        });
        self.write_mutation(DISMISS_REVIEW, input, |value| {
            review_receipt(value, Some(review_id), Some(ReviewVerdict::Dismissed))
        })
        .await
    }
}
