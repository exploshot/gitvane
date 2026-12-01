use std::collections::{HashMap, HashSet};

use serde_json::Value;
use shared_errors::Result;

use crate::contract::{
    dto::{ReviewComment, ReviewSummary, ReviewVerdict},
    identity::{RemoteRepositoryId, RepositoryIdentity},
    time::Timestamp,
};
use crate::github::{
    GithubAdapter, borrow_path, login_or_ghost, page_query, parse_comment, parse_review,
    positive_number,
};
use crate::github_graphql::PullRequestReviewThreads;
use crate::github_review_comment::{
    GithubCommentDetail, GithubReviewComment, GithubReviewThread, GithubThreadDetail, RawThread,
    raw_comment,
};
use crate::transport::{GitHubReviewThreadsRequest, pagination::PageCursor};
use crate::wire;

const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for review threads";
const MAX_CONVERSATION_PAGES: usize = 100;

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
        if self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return self.graphql_review_threads(repository, number).await;
        }
        let mut path = base.to_vec();
        path.extend(["pulls".into(), number_segment, "comments".into()]);
        let comments = self.collect_pages(&path, parse_rest_comment).await?;
        group_rest_threads(comments)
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
                if comments.page_info.has_next_page {
                    return Err(wire::rejected("review thread comments"));
                }
                let mut raw_comments = Vec::new();
                for comment in comments.nodes.ok_or_else(|| wire::rejected("comments.nodes"))? {
                    let comment = comment.ok_or_else(|| wire::rejected("comments.nodes"))?;
                    raw_comments.push(raw_comment!(comment));
                }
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
                    comments: raw_comments,
                };
                threads.push(raw.into_thread()?);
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
        Err(wire::rejected("reviewThreads"))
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
        Err(wire::rejected("conversation pages"))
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
                    anchor: comment.comment.anchor.clone(),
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
