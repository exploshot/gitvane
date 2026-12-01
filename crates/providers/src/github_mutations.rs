use serde_json::{Value, json};
use shared_errors::{DispatchPhase, Error, Result};

use crate::contract::dto::WriteOutcome;
use crate::github::GithubAdapter;
use crate::wire;

const MAX_NODE_ID_BYTES: usize = 256;
const NODE_ID_EXTRA_BYTES: &[u8] = b"_-=";
const INVALID_INPUT_SUFFIX: &str = "is not a valid mutation input";

const REPLY_OPERATION: &str = "AddPullRequestReviewThreadReply";
const RESOLVE_OPERATION: &str = "ResolveReviewThread";
const UNRESOLVE_OPERATION: &str = "UnresolveReviewThread";
const UPDATE_COMMENT_OPERATION: &str = "UpdatePullRequestReviewComment";
const DELETE_COMMENT_OPERATION: &str = "DeletePullRequestReviewComment";
const ADD_REACTION_OPERATION: &str = "AddReaction";
const REMOVE_REACTION_OPERATION: &str = "RemoveReaction";
const MINIMIZE_OPERATION: &str = "MinimizeComment";
const ADD_REVIEW_OPERATION: &str = "AddPullRequestReview";
const SUBMIT_REVIEW_OPERATION: &str = "SubmitPullRequestReview";
const DELETE_REVIEW_OPERATION: &str = "DeletePullRequestReview";
const UPDATE_REVIEW_OPERATION: &str = "UpdatePullRequestReview";
const DISMISS_REVIEW_OPERATION: &str = "DismissPullRequestReview";

const REPLY_FIELD: &str = "addPullRequestReviewThreadReply";
const RESOLVE_FIELD: &str = "resolveReviewThread";
const UNRESOLVE_FIELD: &str = "unresolveReviewThread";
const UPDATE_COMMENT_FIELD: &str = "updatePullRequestReviewComment";
const DELETE_COMMENT_FIELD: &str = "deletePullRequestReviewComment";
const ADD_REACTION_FIELD: &str = "addReaction";
const REMOVE_REACTION_FIELD: &str = "removeReaction";
const MINIMIZE_FIELD: &str = "minimizeComment";
const ADD_REVIEW_FIELD: &str = "addPullRequestReview";
const SUBMIT_REVIEW_FIELD: &str = "submitPullRequestReview";
const DELETE_REVIEW_FIELD: &str = "deletePullRequestReview";
const UPDATE_REVIEW_FIELD: &str = "updatePullRequestReview";
const DISMISS_REVIEW_FIELD: &str = "dismissPullRequestReview";

const REPLY_QUERY: &str = r#"mutation AddPullRequestReviewThreadReply($input: AddPullRequestReviewThreadReplyInput!) {
  addPullRequestReviewThreadReply(input: $input) { comment { id } }
}"#;
const RESOLVE_QUERY: &str = r#"mutation ResolveReviewThread($input: ResolveReviewThreadInput!) {
  resolveReviewThread(input: $input) { thread { id isResolved } }
}"#;
const UNRESOLVE_QUERY: &str = r#"mutation UnresolveReviewThread($input: UnresolveReviewThreadInput!) {
  unresolveReviewThread(input: $input) { thread { id isResolved } }
}"#;
const UPDATE_COMMENT_QUERY: &str = r#"mutation UpdatePullRequestReviewComment($input: UpdatePullRequestReviewCommentInput!) {
  updatePullRequestReviewComment(input: $input) { pullRequestReviewComment { id } }
}"#;
const DELETE_COMMENT_QUERY: &str = r#"mutation DeletePullRequestReviewComment($input: DeletePullRequestReviewCommentInput!) {
  deletePullRequestReviewComment(input: $input) { pullRequestReview { id } }
}"#;
const ADD_REACTION_QUERY: &str = r#"mutation AddReaction($input: AddReactionInput!) {
  addReaction(input: $input) { reaction { id content } subject { id } }
}"#;
const REMOVE_REACTION_QUERY: &str = r#"mutation RemoveReaction($input: RemoveReactionInput!) {
  removeReaction(input: $input) { reaction { id content } subject { id } }
}"#;
const MINIMIZE_QUERY: &str = r#"mutation MinimizeComment($input: MinimizeCommentInput!) {
  minimizeComment(input: $input) { minimizedComment { isMinimized } }
}"#;
const ADD_REVIEW_QUERY: &str = r#"mutation AddPullRequestReview($input: AddPullRequestReviewInput!) {
  addPullRequestReview(input: $input) { pullRequestReview { id state } }
}"#;
const SUBMIT_REVIEW_QUERY: &str = r#"mutation SubmitPullRequestReview($input: SubmitPullRequestReviewInput!) {
  submitPullRequestReview(input: $input) { pullRequestReview { id state } }
}"#;
const DELETE_REVIEW_QUERY: &str = r#"mutation DeletePullRequestReview($input: DeletePullRequestReviewInput!) {
  deletePullRequestReview(input: $input) { pullRequestReview { id state } }
}"#;
const UPDATE_REVIEW_QUERY: &str = r#"mutation UpdatePullRequestReview($input: UpdatePullRequestReviewInput!) {
  updatePullRequestReview(input: $input) { pullRequestReview { id state } }
}"#;
const DISMISS_REVIEW_QUERY: &str = r#"mutation DismissPullRequestReview($input: DismissPullRequestReviewInput!) {
  dismissPullRequestReview(input: $input) { pullRequestReview { id state } }
}"#;

const THREAD_ID_FIELD: &str = "thread id";
const COMMENT_ID_FIELD: &str = "comment id";
const REVIEW_ID_FIELD: &str = "review id";
const SUBJECT_ID_FIELD: &str = "subject id";
const PULL_REQUEST_ID_FIELD: &str = "pull request id";
const BODY_FIELD: &str = "body";
const MESSAGE_FIELD: &str = "message";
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

impl ReviewEvent {
    fn graphql_name(self) -> &'static str {
        match self {
            Self::Approve => "APPROVE",
            Self::RequestChanges => "REQUEST_CHANGES",
            Self::Comment => "COMMENT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitHubMutation {
    operation: &'static str,
    query: &'static str,
    result_field: &'static str,
    input: Value,
}

impl GitHubMutation {
    pub(crate) fn operation(&self) -> &'static str {
        self.operation
    }

    pub(crate) fn result_field(&self) -> &'static str {
        self.result_field
    }

    pub(crate) fn payload(&self) -> Value {
        json!({ "query": self.query, "variables": { "input": self.input } })
    }

    fn new(
        operation: &'static str,
        query: &'static str,
        result_field: &'static str,
        input: Value,
    ) -> Self {
        Self { operation, query, result_field, input }
    }

    fn reply_to_thread(thread_id: &str, body: &str, review_id: Option<&str>) -> Result<Self> {
        let review_id = review_id.map(|id| node_id(id, REVIEW_ID_FIELD)).transpose()?;
        Ok(Self::new(
            REPLY_OPERATION,
            REPLY_QUERY,
            REPLY_FIELD,
            json!({
                "pullRequestReviewThreadId": node_id(thread_id, THREAD_ID_FIELD)?,
                "body": comment_body(body, BODY_FIELD)?,
                "pullRequestReviewId": review_id,
            }),
        ))
    }

    fn resolve_thread(thread_id: &str) -> Result<Self> {
        Ok(Self::new(
            RESOLVE_OPERATION,
            RESOLVE_QUERY,
            RESOLVE_FIELD,
            json!({ "threadId": node_id(thread_id, THREAD_ID_FIELD)? }),
        ))
    }

    fn unresolve_thread(thread_id: &str) -> Result<Self> {
        Ok(Self::new(
            UNRESOLVE_OPERATION,
            UNRESOLVE_QUERY,
            UNRESOLVE_FIELD,
            json!({ "threadId": node_id(thread_id, THREAD_ID_FIELD)? }),
        ))
    }

    fn update_review_comment(comment_id: &str, body: &str) -> Result<Self> {
        Ok(Self::new(
            UPDATE_COMMENT_OPERATION,
            UPDATE_COMMENT_QUERY,
            UPDATE_COMMENT_FIELD,
            json!({
                "pullRequestReviewCommentId": node_id(comment_id, COMMENT_ID_FIELD)?,
                "body": comment_body(body, BODY_FIELD)?,
            }),
        ))
    }

    fn delete_review_comment(comment_id: &str) -> Result<Self> {
        Ok(Self::new(
            DELETE_COMMENT_OPERATION,
            DELETE_COMMENT_QUERY,
            DELETE_COMMENT_FIELD,
            json!({ "id": node_id(comment_id, COMMENT_ID_FIELD)? }),
        ))
    }

    fn add_reaction(subject_id: &str, content: ReactionContent) -> Result<Self> {
        Ok(Self::new(
            ADD_REACTION_OPERATION,
            ADD_REACTION_QUERY,
            ADD_REACTION_FIELD,
            json!({
                "subjectId": node_id(subject_id, SUBJECT_ID_FIELD)?,
                "content": content.graphql_name(),
            }),
        ))
    }

    fn remove_reaction(subject_id: &str, content: ReactionContent) -> Result<Self> {
        Ok(Self::new(
            REMOVE_REACTION_OPERATION,
            REMOVE_REACTION_QUERY,
            REMOVE_REACTION_FIELD,
            json!({
                "subjectId": node_id(subject_id, SUBJECT_ID_FIELD)?,
                "content": content.graphql_name(),
            }),
        ))
    }

    fn minimize_comment(subject_id: &str, classifier: MinimizeClassifier) -> Result<Self> {
        Ok(Self::new(
            MINIMIZE_OPERATION,
            MINIMIZE_QUERY,
            MINIMIZE_FIELD,
            json!({
                "subjectId": node_id(subject_id, SUBJECT_ID_FIELD)?,
                "classifier": classifier.graphql_name(),
            }),
        ))
    }

    fn add_pending_review(
        pull_request_id: &str,
        body: Option<&str>,
        commit_oid: Option<&str>,
    ) -> Result<Self> {
        let body = body.map(|body| outgoing_text(body, BODY_FIELD)).transpose()?;
        let commit_oid = commit_oid
            .map(|oid| {
                wire::commit_oid(oid, COMMIT_OID_FIELD).map_err(|_| invalid_input(COMMIT_OID_FIELD))
            })
            .transpose()?;
        Ok(Self::new(
            ADD_REVIEW_OPERATION,
            ADD_REVIEW_QUERY,
            ADD_REVIEW_FIELD,
            json!({
                "pullRequestId": node_id(pull_request_id, PULL_REQUEST_ID_FIELD)?,
                "body": body,
                "commitOID": commit_oid,
            }),
        ))
    }

    fn submit_review(review_id: &str, event: ReviewEvent, body: Option<&str>) -> Result<Self> {
        let body = body.map(|body| outgoing_text(body, BODY_FIELD)).transpose()?;
        Ok(Self::new(
            SUBMIT_REVIEW_OPERATION,
            SUBMIT_REVIEW_QUERY,
            SUBMIT_REVIEW_FIELD,
            json!({
                "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)?,
                "event": event.graphql_name(),
                "body": body,
            }),
        ))
    }

    fn delete_review(review_id: &str) -> Result<Self> {
        Ok(Self::new(
            DELETE_REVIEW_OPERATION,
            DELETE_REVIEW_QUERY,
            DELETE_REVIEW_FIELD,
            json!({ "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)? }),
        ))
    }

    fn update_review(review_id: &str, body: &str) -> Result<Self> {
        Ok(Self::new(
            UPDATE_REVIEW_OPERATION,
            UPDATE_REVIEW_QUERY,
            UPDATE_REVIEW_FIELD,
            json!({
                "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)?,
                "body": outgoing_text(body, BODY_FIELD)?,
            }),
        ))
    }

    fn dismiss_review(review_id: &str, message: &str) -> Result<Self> {
        Ok(Self::new(
            DISMISS_REVIEW_OPERATION,
            DISMISS_REVIEW_QUERY,
            DISMISS_REVIEW_FIELD,
            json!({
                "pullRequestReviewId": node_id(review_id, REVIEW_ID_FIELD)?,
                "message": comment_body(message, MESSAGE_FIELD)?,
            }),
        ))
    }
}

fn invalid_input(field: &str) -> Error {
    Error::Validation { reason: format!("{field} {INVALID_INPUT_SUFFIX}") }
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

fn pre_send<T>(result: Result<T>) -> Result<T> {
    result.map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))
}

impl GithubAdapter {
    async fn write_mutation(
        &self,
        mutation: Result<GitHubMutation>,
    ) -> Result<WriteOutcome<Value>> {
        let mutation = pre_send(mutation)?;
        self.client().execute_github_mutation(&mutation).await
    }

    pub async fn reply_to_review_thread(
        &self,
        thread_id: &str,
        body: &str,
        review_id: Option<&str>,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::reply_to_thread(thread_id, body, review_id)).await
    }

    pub async fn resolve_review_thread(&self, thread_id: &str) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::resolve_thread(thread_id)).await
    }

    pub async fn unresolve_review_thread(&self, thread_id: &str) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::unresolve_thread(thread_id)).await
    }

    pub async fn edit_review_comment(
        &self,
        comment_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::update_review_comment(comment_id, body)).await
    }

    pub async fn delete_review_comment(&self, comment_id: &str) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::delete_review_comment(comment_id)).await
    }

    pub async fn add_comment_reaction(
        &self,
        subject_id: &str,
        content: ReactionContent,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::add_reaction(subject_id, content)).await
    }

    pub async fn remove_comment_reaction(
        &self,
        subject_id: &str,
        content: ReactionContent,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::remove_reaction(subject_id, content)).await
    }

    pub async fn minimize_comment(
        &self,
        subject_id: &str,
        classifier: MinimizeClassifier,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::minimize_comment(subject_id, classifier)).await
    }

    pub async fn create_pending_review(
        &self,
        pull_request_id: &str,
        body: Option<&str>,
        commit_oid: Option<&str>,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::add_pending_review(pull_request_id, body, commit_oid))
            .await
    }

    pub async fn submit_pending_review(
        &self,
        review_id: &str,
        event: ReviewEvent,
        body: Option<&str>,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::submit_review(review_id, event, body)).await
    }

    pub async fn delete_pending_review(&self, review_id: &str) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::delete_review(review_id)).await
    }

    pub async fn update_review_body(
        &self,
        review_id: &str,
        body: &str,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::update_review(review_id, body)).await
    }

    pub async fn dismiss_review(
        &self,
        review_id: &str,
        message: &str,
    ) -> Result<WriteOutcome<Value>> {
        self.write_mutation(GitHubMutation::dismiss_review(review_id, message)).await
    }
}
