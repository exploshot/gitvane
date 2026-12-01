use std::collections::{HashMap, HashSet};

use serde_json::Value;
use shared_errors::Result;

use crate::contract::sync::FullDatabaseId;
use crate::contract::{
    dto::{CommentAnchor, ReviewComment, ReviewSummary, ReviewThread, ReviewVerdict},
    identity::{RemoteRepositoryId, RepositoryIdentity},
    time::Timestamp,
};
use crate::github::{
    GithubAdapter, borrow_path, login_or_ghost, page_query, parse_comment, parse_diff_side,
    parse_review, positive_number,
};
use crate::github_sync::{required, required_nullable};
use crate::transport::{GitHubGraphQlRequest, GitHubReviewThreadsRequest, pagination::PageCursor};
use crate::wire;

const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for review threads";
const MAX_CONVERSATION_PAGES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubConversation {
    pub threads: Vec<ReviewThread>,
    pub reviews: Vec<ReviewSummary>,
    pub issue_comments: Vec<ReviewComment>,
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
    ) -> Result<Vec<ReviewThread>> {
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
    ) -> Result<Vec<ReviewThread>> {
        let (owner, name) = repository.locator().require_flat()?;
        let mut threads = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_CONVERSATION_PAGES {
            let request = GitHubReviewThreadsRequest::new(owner, name, number, cursor.as_deref())?;
            let response = self
                .client()
                .execute_github_graphql(&GitHubGraphQlRequest::ReviewThreads(request))
                .await?;
            let connection = threads_connection(&response.value, repository, number)?;
            let nodes = wire::list(connection, "nodes")?;
            for node in nodes {
                threads.push(parse_thread(node)?);
            }
            let page_info = required(connection, "pageInfo")?;
            if !wire::flag(page_info, "hasNextPage")? {
                return Ok(threads);
            }
            let next = wire::text(page_info, "endCursor")?;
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

fn threads_connection<'a>(
    response: &'a Value,
    repository: &RepositoryIdentity,
    number: u64,
) -> Result<&'a Value> {
    let data = required(response, "data")?;
    let found =
        required_nullable(data, "repository")?.ok_or_else(|| wire::rejected("repository"))?;
    if RemoteRepositoryId::from_number(wire::count(found, "databaseId")?) != *repository.remote_id()
    {
        return Err(wire::rejected("repository.databaseId"));
    }
    let pull_request =
        required_nullable(found, "pullRequest")?.ok_or_else(|| wire::rejected("pullRequest"))?;
    if wire::count(pull_request, "number")? != number {
        return Err(wire::rejected("pullRequest.number"));
    }
    required(pull_request, "reviewThreads")
}

fn original_commit_oid(value: &Value) -> Result<Option<String>> {
    match wire::optional_object(value, "originalCommit")? {
        Some(commit) => wire::optional_commit_oid(commit, "oid"),
        None => Ok(None),
    }
}

fn parse_thread(node: &Value) -> Result<ReviewThread> {
    let comment_connection = required(node, "comments")?;
    if wire::flag(required(comment_connection, "pageInfo")?, "hasNextPage")? {
        return Err(wire::rejected("review thread comments"));
    }
    let side = parse_diff_side(node, "diffSide")?;
    let outdated = wire::flag(node, "isOutdated")?;
    let line = match wire::optional_count(node, "line")? {
        Some(line) => Some(line),
        None => wire::optional_count(node, "originalLine")?,
    };
    let path = wire::repository_relative_path_field(node, "path")?;
    let mut comments = Vec::new();
    let mut commit_oid = None;
    for comment in wire::list(comment_connection, "nodes")? {
        if outdated && commit_oid.is_none() {
            commit_oid = original_commit_oid(comment)?;
        }
        comments.push(parse_thread_comment(comment)?);
    }
    if outdated && commit_oid.is_none() {
        return Err(wire::rejected("originalCommit"));
    }
    let anchor = CommentAnchor { path, side, line, commit_oid };
    for comment in &mut comments {
        comment.anchor = Some(anchor.clone());
    }
    Ok(ReviewThread {
        id: wire::text(node, "id")?,
        resolved: wire::flag(node, "isResolved")?,
        anchor: Some(anchor),
        comments,
    })
}

fn parse_thread_comment(value: &Value) -> Result<ReviewComment> {
    Ok(ReviewComment {
        id: FullDatabaseId::parse(required(value, "fullDatabaseId")?)?.as_i64().to_string(),
        author: login_or_ghost(value, "author")?,
        body: wire::prose(value, "body")?,
        created_at: Timestamp::from_field(value, "createdAt")?,
        anchor: None,
    })
}

fn parse_issue_comment(value: &Value) -> Result<ReviewComment> {
    Ok(ReviewComment {
        id: wire::count(value, "id")?.to_string(),
        author: login_or_ghost(value, "user")?,
        body: wire::prose(value, "body")?,
        created_at: Timestamp::from_field(value, "created_at")?,
        anchor: None,
    })
}

fn parse_rest_comment(value: &Value) -> Result<(ReviewComment, Option<u64>)> {
    Ok((parse_comment(value)?, wire::optional_count(value, "in_reply_to_id")?))
}

fn group_rest_threads(comments: Vec<(ReviewComment, Option<u64>)>) -> Result<Vec<ReviewThread>> {
    let mut threads: Vec<ReviewThread> = Vec::new();
    let mut thread_of_comment: HashMap<String, usize> = HashMap::new();
    for (comment, parent) in comments {
        let id = comment.id.clone();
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
                threads.push(ReviewThread {
                    id: id.clone(),
                    resolved: false,
                    anchor: comment.anchor.clone(),
                    comments: vec![comment],
                });
                threads.len() - 1
            }
        };
        thread_of_comment.insert(id, index);
    }
    Ok(threads)
}
