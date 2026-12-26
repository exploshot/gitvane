use std::collections::HashSet;

use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::{
    dto::{ReviewComment, ReviewSummary, ReviewVerdict},
    identity::{RemoteRepositoryId, RepositoryIdentity},
    time::Timestamp,
};
use crate::github::{GithubAdapter, borrow_path, login_or_ghost, parse_review, positive_number};
use crate::github_graphql::{
    PullRequestConversationProbe, PullRequestReviewThreads, ReviewSummaryEdits,
    ReviewThreadComments, pull_request_conversation_probe, pull_request_review_threads,
    review_summary_edits, review_thread_comments,
};
use crate::github_review_comment::{
    GithubCommentDetail, GithubReviewComment, GithubReviewThread, RawThread, raw_comment,
};
use crate::transport::headers::server_date_seconds;
use crate::transport::{
    GitHubConversationProbeRequest, GitHubReviewThreadsRequest, GitHubThreadCommentsRequest,
    pagination::PageCursor,
};
use crate::wire;

const MAX_CONVERSATION_PAGES: usize = 100;
const REVIEW_EDIT_BATCH_SIZE: usize = 100;
const REVIEW_EDIT_FIELD: &str = "review.lastEditedAt";
const THREADS_SUBJECT: &str = "review threads";
const THREAD_COMMENTS_SUBJECT: &str = "review thread comments";
const CONVERSATION_PAGES_SUBJECT: &str = "conversation pages";
const THREAD_NODE_FIELD: &str = "thread";
const PENDING_REVIEW_FIELD: &str = "pending review";
const PULL_REQUEST_UPDATED_FIELD: &str = "pullRequest.updatedAt";
const MAX_SERVER_CLOCK_SKEW_SECONDS: i64 = 300;
const SERVER_DATE_FIELD: &str = "Date";

pub type ThreadPageReport<'a> = dyn Fn(&[GithubReviewThread]) -> Result<()> + Send + Sync + 'a;

pub(crate) fn truncated(subject: &'static str, retrieved: usize) -> Error {
    Error::ProviderConversationTruncated { subject, retrieved }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubConversation {
    pub threads: Vec<GithubReviewThread>,
    pub reviews: Vec<ReviewSummary>,
    pub pending_review: Option<ReviewSummary>,
    pub issue_comments: Vec<GithubReviewComment>,
    pub unread_reviews: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubConversationDelta {
    pub conversation: GithubConversation,
    pub server_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GithubConversationChange {
    Unchanged { server_at: i64 },
    Changed(Box<GithubConversationDelta>),
}

struct ConversationProbe {
    updated_at: Timestamp,
    server_at: i64,
}

impl GithubAdapter {
    pub async fn conversation_since(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        since: Option<&Timestamp>,
    ) -> Result<GithubConversationChange> {
        let probe = self.conversation_probe(repository, number).await?;
        if since.is_some_and(|since| probe.updated_at.is_unchanged_since(since)) {
            return Ok(GithubConversationChange::Unchanged { server_at: probe.server_at });
        }
        let conversation = self.conversation(repository, number).await?;
        Ok(GithubConversationChange::Changed(Box::new(GithubConversationDelta {
            conversation,
            server_at: probe.server_at,
        })))
    }

    async fn conversation_probe(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<ConversationProbe> {
        let (owner, name) = repository.locator().require_flat()?;
        let request = GitHubConversationProbeRequest::new(owner, name, number)?;
        let response = self
            .client()
            .execute_github_response::<PullRequestConversationProbe>(
                request.conversation_probe_variables(),
            )
            .await?;
        let server_at = server_date_seconds(&response.headers)?
            .ok_or_else(|| wire::rejected(SERVER_DATE_FIELD))?;
        let (data, _) = response.into_data::<pull_request_conversation_probe::ResponseData>()?;
        let found = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        let database_id = found.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
        let database_id = u64::try_from(database_id).map_err(|_| wire::rejected("databaseId"))?;
        if RemoteRepositoryId::from_number(database_id) != *repository.remote_id() {
            return Err(wire::rejected("repository.databaseId"));
        }
        let pull_request = found.pull_request.ok_or_else(|| wire::rejected("pullRequest"))?;
        if u64::try_from(pull_request.number).ok() != Some(number) {
            return Err(wire::rejected("pullRequest.number"));
        }
        let updated_at = Timestamp::parse(&pull_request.updated_at, PULL_REQUEST_UPDATED_FIELD)?;
        let skew_seconds = updated_at.epoch_seconds().saturating_sub(server_at);
        if skew_seconds > MAX_SERVER_CLOCK_SKEW_SECONDS {
            return Err(Error::ProviderClockSkew {
                skew_seconds,
                bound_seconds: MAX_SERVER_CLOCK_SKEW_SECONDS,
            });
        }
        Ok(ConversationProbe { updated_at, server_at })
    }

    pub async fn conversation(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<GithubConversation> {
        self.conversation_reporting(repository, number, &|_| Ok(())).await
    }

    pub async fn conversation_reporting(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        report: &ThreadPageReport<'_>,
    ) -> Result<GithubConversation> {
        let base = self.repository_path(repository).await?;
        let number_segment = positive_number(number)?;
        let mut reviews_path = base.clone();
        reviews_path.extend(["pulls".into(), number_segment.clone(), "reviews".into()]);
        let mut issue_path = base.clone();
        issue_path.extend(["issues".into(), number_segment.clone(), "comments".into()]);
        let (threads, mut reviews, issue_comments) = tokio::try_join!(
            self.graphql_review_threads(repository, number, report),
            self.collect_pages(&reviews_path, parse_review),
            self.collect_pages(&issue_path, parse_issue_comment),
        )?;
        for batch in reviews.chunks_mut(REVIEW_EDIT_BATCH_SIZE) {
            let ids = batch
                .iter()
                .map(|review| {
                    review.node_id.clone().ok_or_else(|| wire::rejected("review.node_id"))
                })
                .collect::<Result<Vec<_>>>()?;
            let data = self
                .client()
                .execute_github_query::<ReviewSummaryEdits>(review_summary_edits::Variables { ids })
                .await?;
            if data.nodes.len() != batch.len() {
                return Err(wire::rejected(REVIEW_EDIT_FIELD));
            }
            for (review, node) in batch.iter_mut().zip(data.nodes) {
                let Some(review_summary_edits::ReviewSummaryEditsNodes::PullRequestReview(node)) =
                    node
                else {
                    return Err(wire::rejected(REVIEW_EDIT_FIELD));
                };
                if Some(&node.id) != review.node_id.as_ref() {
                    return Err(wire::rejected(REVIEW_EDIT_FIELD));
                }
                review.last_edited_at = node
                    .last_edited_at
                    .map(|raw| Timestamp::parse(&raw, REVIEW_EDIT_FIELD))
                    .transpose()?;
            }
        }
        let (pending, reviews): (Vec<_>, Vec<_>) =
            reviews.into_iter().partition(|review| review.verdict == ReviewVerdict::Pending);
        let mut pending = pending.into_iter();
        let pending_review = pending.next();
        if pending.next().is_some() {
            return Err(wire::rejected(PENDING_REVIEW_FIELD));
        }
        Ok(GithubConversation {
            threads,
            reviews,
            pending_review,
            issue_comments,
            unread_reviews: 0,
        })
    }

    async fn graphql_review_threads(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        report: &ThreadPageReport<'_>,
    ) -> Result<Vec<GithubReviewThread>> {
        let (owner, name) = repository.locator().require_flat()?;
        let mut threads = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_CONVERSATION_PAGES {
            let request = GitHubReviewThreadsRequest::new_with_cursor(
                owner,
                name,
                number,
                cursor.as_deref(),
            )?;
            let data = self
                .client()
                .execute_github_query::<PullRequestReviewThreads>(
                    request.review_threads_variables()?,
                )
                .await?;
            let found = data.repository.ok_or_else(|| wire::rejected("repository"))?;
            let database_id = found.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
            let database_id =
                u64::try_from(database_id).map_err(|_| wire::rejected("databaseId"))?;
            if RemoteRepositoryId::from_number(database_id) != *repository.remote_id() {
                return Err(wire::rejected("repository.databaseId"));
            }
            let pull_request = found.pull_request.ok_or_else(|| wire::rejected("pullRequest"))?;
            if u64::try_from(pull_request.number).ok() != Some(number) {
                return Err(wire::rejected("pullRequest.number"));
            }
            let connection = pull_request.review_threads;
            let nodes = connection.nodes.ok_or_else(|| wire::rejected("reviewThreads.nodes"))?;
            let page_start = threads.len();
            for node in nodes {
                let thread = node.ok_or_else(|| wire::rejected("reviewThreads.nodes"))?;
                let comments = thread.comments;
                let mut raw_comments = Vec::new();
                for comment in comments.nodes.ok_or_else(|| wire::rejected("comments.nodes"))? {
                    let comment = comment.ok_or_else(|| wire::rejected("comments.nodes"))?;
                    raw_comments.push(raw_comment!(
                        comment,
                        pull_request_review_threads,
                        PullRequestReviewThreadsRepositoryPullRequestReviewThreadsNodesCommentsNodesAuthorOn
                    ));
                }
                let comments_cursor = if comments.page_info.has_next_page {
                    Some(
                        comments
                            .page_info
                            .end_cursor
                            .ok_or_else(|| wire::rejected("comments.endCursor"))?,
                    )
                } else {
                    None
                };
                let raw = RawThread {
                    id: thread.id,
                    resolved: thread.is_resolved,
                    outdated: thread.is_outdated,
                    collapsed: thread.is_collapsed,
                    subject: thread.subject_type,
                    path: thread.path,
                    line: thread.line,
                    start_line: thread.start_line,
                    original_line: thread.original_line,
                    side: thread.diff_side,
                    resolved_by: thread.resolved_by.map(|user| user.login),
                    can_reply: thread.viewer_can_reply,
                    can_resolve: thread.viewer_can_resolve,
                    can_unresolve: thread.viewer_can_unresolve,
                    comments_cursor,
                    comments: raw_comments,
                };
                threads.push(self.complete_thread_comments(raw).await?.into_thread()?);
            }
            report(&threads[page_start..])?;
            if !connection.page_info.has_next_page {
                return Ok(threads);
            }
            let next = connection
                .page_info
                .end_cursor
                .ok_or_else(|| wire::rejected("reviewThreads.endCursor"))?;
            if !seen.insert(next.clone()) {
                return Err(wire::rejected("reviewThreads cursor"));
            }
            cursor = Some(next);
        }
        Err(truncated(THREADS_SUBJECT, threads.len()))
    }

    async fn complete_thread_comments(&self, mut thread: RawThread) -> Result<RawThread> {
        let mut seen = HashSet::new();
        for _ in 0..MAX_CONVERSATION_PAGES {
            let Some(cursor) = thread.comments_cursor.take() else {
                return Ok(thread);
            };
            if !seen.insert(cursor.clone()) {
                return Err(wire::rejected("review thread comments cursor"));
            }
            let request = GitHubThreadCommentsRequest::new(&thread.id, &cursor)?;
            let data = self
                .client()
                .execute_github_query::<ReviewThreadComments>(request.variables()?)
                .await?;
            let node = data.node.ok_or_else(|| wire::rejected(THREAD_NODE_FIELD))?;
            let review_thread_comments::ReviewThreadCommentsNode::PullRequestReviewThread(found) =
                node
            else {
                return Err(wire::rejected(THREAD_NODE_FIELD));
            };
            let comments = found.comments;
            for comment in comments.nodes.ok_or_else(|| wire::rejected("comments.nodes"))? {
                let comment = comment.ok_or_else(|| wire::rejected("comments.nodes"))?;
                thread.comments.push(raw_comment!(
                    comment,
                    review_thread_comments,
                    ReviewThreadCommentsNodeOnPullRequestReviewThreadCommentsNodesAuthorOn
                ));
            }
            if comments.page_info.has_next_page {
                thread.comments_cursor = Some(
                    comments
                        .page_info
                        .end_cursor
                        .ok_or_else(|| wire::rejected("comments.endCursor"))?,
                );
            }
        }
        if thread.comments_cursor.is_none() {
            return Ok(thread);
        }
        Err(truncated(THREAD_COMMENTS_SUBJECT, thread.comments.len()))
    }

    pub(crate) async fn collect_pages<T>(
        &self,
        path: &[String],
        parse: impl Fn(&Value) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut items = Vec::new();
        let mut cursor = PageCursor::First;
        for _ in 0..MAX_CONVERSATION_PAGES {
            let page =
                self.client().page(&borrow_path(path), &self.client().page_query(), cursor).await?;
            let following = page.cursor();
            for value in &page.items {
                items.push(parse(value)?);
            }
            match following {
                Some(next) => cursor = next,
                None => return Ok(items),
            }
        }
        Err(truncated(CONVERSATION_PAGES_SUBJECT, items.len()))
    }
}

pub(crate) fn parse_issue_comment(value: &Value) -> Result<GithubReviewComment> {
    Ok(GithubReviewComment {
        comment: ReviewComment {
            id: wire::count(value, "id")?.to_string(),
            author: login_or_ghost(value, "user")?,
            body: wire::prose(value, "body")?,
            created_at: Timestamp::from_field(value, "created_at")?,
            anchor: None,
            issue_note: true,
        },
        detail: GithubCommentDetail::from_rest(value)?,
    })
}
