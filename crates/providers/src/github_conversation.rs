use std::collections::HashSet;

use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::{
    dto::{ReviewComment, ReviewSummary, ReviewVerdict},
    identity::{RemoteRepositoryId, RepositoryIdentity},
    time::Timestamp,
};
use crate::github::{
    GithubAdapter, borrow_path, login_or_ghost, page_query, parse_review, positive_number,
};
use crate::github_graphql::{
    PullRequestConversationProbe, PullRequestReviewThreads, ReviewThreadComments,
    pull_request_review_threads, review_thread_comments,
};
use crate::github_review_comment::{
    GithubCommentDetail, GithubReviewComment, GithubReviewThread, RawThread, raw_comment,
};
use crate::transport::{
    GitHubConversationProbeRequest, GitHubReviewThreadsRequest, GitHubThreadCommentsRequest,
    pagination::PageCursor,
};
use crate::wire;

const MAX_CONVERSATION_PAGES: usize = 100;
const THREADS_SUBJECT: &str = "review threads";
const THREAD_COMMENTS_SUBJECT: &str = "review thread comments";
const CONVERSATION_PAGES_SUBJECT: &str = "conversation pages";
const THREAD_NODE_FIELD: &str = "thread";
const PENDING_REVIEW_FIELD: &str = "pending review";
const PULL_REQUEST_UPDATED_FIELD: &str = "pullRequest.updatedAt";
const COMMENT_EDITED_FIELD: &str = "lastEditedAt";
const FORCE_PUSH_COUNT_FIELD: &str = "timelineItems.totalCount";

fn truncated(subject: &'static str, retrieved: usize) -> Error {
    Error::ProviderConversationTruncated { subject, retrieved }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubConversation {
    pub threads: Vec<GithubReviewThread>,
    pub reviews: Vec<ReviewSummary>,
    pub pending_review: Option<ReviewSummary>,
    pub issue_comments: Vec<GithubReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubConversationDelta {
    pub full: GithubConversation,
    pub changed: GithubConversation,
    pub updated_at: Timestamp,
    pub replace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GithubConversationChange {
    Unchanged,
    Changed(Box<GithubConversationDelta>),
}

struct ConversationProbe {
    updated_at: Timestamp,
    force_pushed: bool,
}

fn touched_since(comment: &GithubReviewComment, since: &Timestamp) -> Result<bool> {
    if comment.comment.created_at.epoch_seconds() >= since.epoch_seconds() {
        return Ok(true);
    }
    match &comment.detail.last_edited_at {
        Some(raw) => {
            Ok(Timestamp::parse(raw, COMMENT_EDITED_FIELD)?.epoch_seconds()
                >= since.epoch_seconds())
        }
        None => Ok(false),
    }
}

impl GithubConversation {
    pub fn changed_since(&self, since: &Timestamp) -> Result<Self> {
        let mut threads = Vec::new();
        for thread in &self.threads {
            let mut touched = false;
            for comment in &thread.comments {
                touched |= touched_since(comment, since)?;
            }
            if touched {
                threads.push(thread.clone());
            }
        }
        let mut issue_comments = Vec::new();
        for comment in &self.issue_comments {
            if touched_since(comment, since)? {
                issue_comments.push(comment.clone());
            }
        }
        let reviews = self
            .reviews
            .iter()
            .filter(|review| {
                review
                    .submitted_at
                    .as_ref()
                    .is_none_or(|submitted| submitted.epoch_seconds() >= since.epoch_seconds())
            })
            .cloned()
            .collect();
        Ok(Self { threads, reviews, pending_review: self.pending_review.clone(), issue_comments })
    }
}

impl GithubAdapter {
    pub async fn conversation_since(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        since: Option<&Timestamp>,
    ) -> Result<GithubConversationChange> {
        let probe = self.conversation_probe(repository, number, since).await?;
        let Some(since) = since else {
            return self.conversation_delta(repository, number, probe, None).await;
        };
        if probe.force_pushed {
            return self.conversation_delta(repository, number, probe, None).await;
        }
        if probe.updated_at.epoch_seconds() <= since.epoch_seconds() {
            return Ok(GithubConversationChange::Unchanged);
        }
        self.conversation_delta(repository, number, probe, Some(since)).await
    }

    async fn conversation_delta(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        probe: ConversationProbe,
        since: Option<&Timestamp>,
    ) -> Result<GithubConversationChange> {
        let full = self.conversation(repository, number).await?;
        let (changed, replace) = match since {
            Some(since) => (full.changed_since(since)?, false),
            None => (full.clone(), true),
        };
        Ok(GithubConversationChange::Changed(Box::new(GithubConversationDelta {
            full,
            changed,
            updated_at: probe.updated_at,
            replace,
        })))
    }

    async fn conversation_probe(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        since: Option<&Timestamp>,
    ) -> Result<ConversationProbe> {
        let (owner, name) = repository.locator().require_flat()?;
        let request =
            GitHubConversationProbeRequest::new(owner, name, number, since.map(Timestamp::as_str))?;
        let data = self
            .client()
            .execute_github_query::<PullRequestConversationProbe>(request.variables())
            .await?;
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
        let force_pushes = u64::try_from(pull_request.timeline_items.total_count)
            .map_err(|_| wire::rejected(FORCE_PUSH_COUNT_FIELD))?;
        Ok(ConversationProbe {
            updated_at: Timestamp::parse(&pull_request.updated_at, PULL_REQUEST_UPDATED_FIELD)?,
            force_pushed: force_pushes > 0,
        })
    }

    pub async fn conversation(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<GithubConversation> {
        let base = self.repository_path(repository).await?;
        let number_segment = positive_number(number)?;
        let mut reviews_path = base.clone();
        reviews_path.extend(["pulls".into(), number_segment.clone(), "reviews".into()]);
        let mut issue_path = base.clone();
        issue_path.extend(["issues".into(), number_segment.clone(), "comments".into()]);
        let (threads, reviews, issue_comments) = tokio::try_join!(
            self.graphql_review_threads(repository, number),
            self.collect_pages(&reviews_path, parse_review),
            self.collect_pages(&issue_path, parse_issue_comment),
        )?;
        let (pending, reviews): (Vec<_>, Vec<_>) =
            reviews.into_iter().partition(|review| review.verdict == ReviewVerdict::Pending);
        let mut pending = pending.into_iter();
        let pending_review = pending.next();
        if pending.next().is_some() {
            return Err(wire::rejected(PENDING_REVIEW_FIELD));
        }
        Ok(GithubConversation { threads, reviews, pending_review, issue_comments })
    }

    async fn graphql_review_threads(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Vec<GithubReviewThread>> {
        let (owner, name) = repository.locator().require_flat()?;
        let mut threads = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_CONVERSATION_PAGES {
            let request = GitHubReviewThreadsRequest::new(owner, name, number, cursor.as_deref())?;
            let data = self
                .client()
                .execute_github_query::<PullRequestReviewThreads>(request.variables()?)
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

    async fn collect_pages<T>(
        &self,
        path: &[String],
        parse: impl Fn(&Value) -> Result<T>,
    ) -> Result<Vec<T>> {
        let mut items = Vec::new();
        let mut cursor = PageCursor::First;
        for _ in 0..MAX_CONVERSATION_PAGES {
            let page = self.client().page(&borrow_path(path), &page_query(), cursor).await?;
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

fn parse_issue_comment(value: &Value) -> Result<GithubReviewComment> {
    Ok(GithubReviewComment {
        comment: ReviewComment {
            id: wire::count(value, "id")?.to_string(),
            author: login_or_ghost(value, "user")?,
            body: wire::prose(value, "body")?,
            created_at: Timestamp::from_field(value, "created_at")?,
            anchor: None,
        },
        detail: GithubCommentDetail::from_rest(value)?,
    })
}
