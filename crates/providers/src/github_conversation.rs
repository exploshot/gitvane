use std::collections::{HashMap, HashSet};

use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;

use crate::contract::{
    dto::{ReviewComment, ReviewSummary, ReviewVerdict},
    identity::{Deployment, RemoteRepositoryId, RepositoryIdentity},
    time::Timestamp,
};
use crate::github::{
    GHES_3_21_REVIEW_THREAD_FIELDS_VERSION, GithubAdapter, borrow_path, login_or_ghost, page_query,
    parse_comment, parse_review, positive_number,
};
use crate::github_graphql::{
    PullRequestReviewThreads, ReviewThreadComments, pull_request_review_threads,
    review_thread_comments,
};
use crate::github_review_comment::{
    GithubCommentDetail, GithubReviewComment, GithubReviewThread, GithubThreadDetail, RawThread,
    raw_comment,
};
use crate::transport::{
    GitHubReviewThreadsRequest, GitHubThreadCommentsRequest, pagination::PageCursor,
};
use crate::wire;

const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for review threads";
const MAX_CONVERSATION_PAGES: usize = 100;
const THREADS_SUBJECT: &str = "review threads";
const THREAD_COMMENTS_SUBJECT: &str = "review thread comments";
const CONVERSATION_PAGES_SUBJECT: &str = "conversation pages";
const THREAD_NODE_FIELD: &str = "thread";

fn truncated(subject: &str, retrieved: usize) -> Error {
    Error::Provider {
        provider: ProviderKind::GitHub.label().to_string(),
        detail: format!("conversation truncated: {subject} stopped after {retrieved} items"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubConversation {
    pub threads: Vec<GithubReviewThread>,
    pub reviews: Vec<ReviewSummary>,
    pub issue_comments: Vec<GithubReviewComment>,
}

impl GithubAdapter {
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
            self.review_threads(repository, number, &base, number_segment),
            self.collect_pages(&reviews_path, parse_review),
            self.collect_pages(&issue_path, parse_issue_comment),
        )?;
        let reviews = reviews
            .into_iter()
            .filter(|review| review.verdict != ReviewVerdict::Pending && !review.body.is_empty())
            .collect();
        Ok(GithubConversation { threads, reviews, issue_comments })
    }

    async fn review_threads(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        base: &[String],
        number_segment: String,
    ) -> Result<Vec<GithubReviewThread>> {
        if self.graphql_review_threads_available().await? {
            return self.graphql_review_threads(repository, number).await;
        }
        let mut path = base.to_vec();
        path.extend(["pulls".into(), number_segment, "comments".into()]);
        let comments = self.collect_pages(&path, parse_rest_comment).await?;
        group_rest_threads(comments)
    }

    async fn graphql_review_threads_available(&self) -> Result<bool> {
        match self.scope().instance().deployment() {
            Deployment::Cloud => self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN),
            Deployment::SelfHosted => self
                .read_self_hosted_version()
                .await?
                .at_least(&GHES_3_21_REVIEW_THREAD_FIELDS_VERSION),
        }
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

fn parse_rest_comment(value: &Value) -> Result<(GithubReviewComment, Option<u64>)> {
    let comment = GithubReviewComment {
        comment: parse_comment(value)?,
        detail: GithubCommentDetail::from_rest(value)?,
    };
    Ok((comment, wire::optional_count(value, "in_reply_to_id")?))
}

fn group_rest_threads(
    comments: Vec<(GithubReviewComment, Option<u64>)>,
) -> Result<Vec<GithubReviewThread>> {
    let mut threads: Vec<GithubReviewThread> = Vec::new();
    let mut thread_of_comment: HashMap<String, usize> = HashMap::new();
    for (comment, parent) in comments {
        let id = comment.comment.id.clone();
        let host = parent.and_then(|parent_id| thread_of_comment.get(&parent_id.to_string()));
        let index = match host.copied() {
            Some(index) => {
                threads
                    .get_mut(index)
                    .ok_or_else(|| wire::rejected("review thread"))?
                    .comments
                    .push(comment);
                index
            }
            None => {
                threads.push(GithubReviewThread {
                    id: id.clone(),
                    resolved: false,
                    detail: GithubThreadDetail::default(),
                    comments: vec![comment],
                });
                threads.len() - 1
            }
        };
        thread_of_comment.insert(id, index);
    }
    Ok(threads)
}
