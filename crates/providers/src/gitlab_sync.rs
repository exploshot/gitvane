use std::collections::{BTreeMap, BTreeSet};

use reqwest::Url;
use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::{
    capability::CapabilityOutcome,
    identity::{ProviderInstance, ProviderKind, RemoteRepositoryId, RepositoryIdentity},
    sync::{
        bounded_title, checked_labels, checked_pr_number, checked_reviewers, FullDatabaseId,
        PullRequestLabel, PullRequestReviewDecision, PullRequestReviewer, PullRequestReviewerKind,
        PullRequestReviewerState, PullRequestSyncCursor, PullRequestSyncFacts, PullRequestSyncItem,
        PullRequestSyncPage, PullRequestSyncState, MAX_PULL_REQUESTS_PER_PAGE, MAX_SYNC_LABELS,
        MAX_SYNC_REVIEWERS,
    },
    time::{Timestamp, MIN_EPOCH_SECONDS},
};
use crate::github::borrow_path;
use crate::gitlab::{gitlab_merge_requests_query, GitlabAdapter, GITLAB_QUERY_STATE_ALL};
use crate::transport::pagination::PageCursor;
use crate::wire;

pub const MAX_GITLAB_PAGE: u32 = crate::transport::pagination::MAX_PROVIDER_PAGE_NUMBER;

const REPOSITORY_IDENTITY_CHANGED: &str = "pull request sync repository identity changed";
const DUPLICATE_PULL_REQUEST: &str =
    "the pull request sync page contained a duplicate pull request";
const REPEATED_PAGE: &str = "pagination cursor repeated a fetched page";
const INVALID_CURSOR: &str = "pull request sync cursor is invalid";
const INVALID_PAGE_NUMBER: &str = "pagination page number is invalid";
const MISSING_PAGE_PARAMETER: &str = "pagination page parameter is missing";
const CROSS_ORIGIN_NEXT_PAGE: &str = "next page link left the configured provider origin";
const GITLAB_CHANGE_COUNT_CAPPED: &str = "1000+";

enum GitlabMergeStatus {
    CanBeMerged,
    Mergeable,
    CannotBeMerged,
    Conflict,
    Unchecked,
    Checking,
    CannotBeMergedRecheck,
    Preparing,
    Other,
}

impl GitlabMergeStatus {
    fn parse(raw: &str) -> Self {
        match raw {
            "can_be_merged" => Self::CanBeMerged,
            "mergeable" => Self::Mergeable,
            "cannot_be_merged" => Self::CannotBeMerged,
            "conflict" => Self::Conflict,
            "unchecked" => Self::Unchecked,
            "checking" => Self::Checking,
            "cannot_be_merged_recheck" => Self::CannotBeMergedRecheck,
            "preparing" => Self::Preparing,
            _ => Self::Other,
        }
    }

    fn conflict(&self) -> Option<bool> {
        match self {
            Self::CannotBeMerged | Self::Conflict => Some(true),
            Self::CanBeMerged | Self::Mergeable => Some(false),
            Self::Unchecked
            | Self::Checking
            | Self::CannotBeMergedRecheck
            | Self::Preparing
            | Self::Other => None,
        }
    }
}

fn gitlab_merge_status(value: &Value) -> Result<Option<GitlabMergeStatus>> {
    let detailed = match value.get("detailed_merge_status") {
        Some(Value::String(status)) => Some(GitlabMergeStatus::parse(status)),
        Some(Value::Null) | None => None,
        Some(_) => return Err(wire::rejected("detailed_merge_status")),
    };
    let legacy = match value.get("merge_status") {
        Some(Value::String(status)) => Some(GitlabMergeStatus::parse(status)),
        Some(Value::Null) | None => None,
        Some(_) => return Err(wire::rejected("merge_status")),
    };
    Ok(detailed.or(legacy))
}

fn gitlab_has_conflict(value: &Value) -> Result<Option<bool>> {
    let has_conflicts = match value.get("has_conflicts") {
        Some(Value::Bool(has_conflicts)) => Some(*has_conflicts),
        Some(Value::Null) | None => None,
        Some(_) => return Err(wire::rejected("has_conflicts")),
    };
    let status = gitlab_merge_status(value)?;
    if has_conflicts == Some(true) {
        return Ok(Some(true));
    }
    Ok(status.and_then(|status| status.conflict()))
}

impl GitlabAdapter {
    pub async fn sync_pull_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PullRequestSyncCursor,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>> {
        if self.scope().instance().kind() != ProviderKind::GitLab {
            return Err(wire::rejected("provider kind"));
        }
        cursor.verify(self.scope(), repository.remote_id())?;
        let mut path = self.repository_path(repository)?;
        path.push("merge_requests".into());

        let (current_page, page_cursor) = match cursor.end_cursor() {
            None => (1u32, PageCursor::First),
            Some(end_cursor) => {
                let url = parse_gitlab_cursor_url(self.scope().instance(), end_cursor)?;
                let page_number = extract_page_number(&url)?;
                (page_number, PageCursor::Next(url))
            }
        };

        let query = gitlab_merge_requests_query(GITLAB_QUERY_STATE_ALL);
        let page = self.client().page(&borrow_path(&path), &query, page_cursor).await?;
        let (mut items, next) =
            parse_gitlab_sync_page(page.items, page.next, self.scope(), repository, current_page)?;
        let reviewer_iids: Vec<u32> = items
            .iter()
            .filter(|item| item.reviewers.as_ref().is_some_and(|reviewers| !reviewers.is_empty()))
            .map(|item| item.number)
            .collect();
        if !reviewer_iids.is_empty() {
            let response = self
                .client()
                .execute_gitlab_reviewer_states(&repository.locator().full_path(), &reviewer_iids)
                .await?;
            let mut states =
                parse_gitlab_reviewer_states(&response.value, repository, &reviewer_iids)?;
            for item in &mut items {
                if let Some(reviewers) = &mut item.reviewers {
                    if !reviewers.is_empty() {
                        let graphql_reviewers = states
                            .remove(&item.number)
                            .ok_or_else(|| wire::rejected("mergeRequests.nodes"))?;
                        let rest_logins: BTreeSet<_> =
                            reviewers.iter().map(|reviewer| reviewer.login.as_str()).collect();
                        let graphql_logins: BTreeSet<_> = graphql_reviewers
                            .iter()
                            .map(|reviewer| reviewer.login.as_str())
                            .collect();
                        if rest_logins != graphql_logins {
                            return Err(wire::rejected("mergeRequests.reviewers.nodes"));
                        }
                        *reviewers = graphql_reviewers;
                    }
                }
            }
        }

        Ok(CapabilityOutcome::Available(PullRequestSyncPage {
            items,
            next,
            rate_limit: page.rate_limit,
        }))
    }
}

fn parse_gitlab_cursor_url(instance: &ProviderInstance, raw: &str) -> Result<Url> {
    if raw.is_empty() || raw.len() > crate::transport::origin::MAX_REQUEST_URL_BYTES {
        return Err(Error::Validation { reason: INVALID_CURSOR.to_owned() });
    }
    let url =
        Url::parse(raw).map_err(|_| Error::Validation { reason: INVALID_CURSOR.to_owned() })?;
    if !instance.origin().contains(&url) {
        return Err(Error::Validation { reason: CROSS_ORIGIN_NEXT_PAGE.to_owned() });
    }
    Ok(url)
}

pub(crate) fn extract_page_number(url: &Url) -> Result<u32> {
    for (key, val) in url.query_pairs() {
        if key == "page" {
            let parsed = val
                .parse::<u32>()
                .map_err(|_| Error::Validation { reason: INVALID_PAGE_NUMBER.to_owned() })?;
            if parsed == 0 || parsed > MAX_GITLAB_PAGE {
                return Err(Error::Validation { reason: INVALID_PAGE_NUMBER.to_owned() });
            }
            return Ok(parsed);
        }
    }
    Err(Error::Validation { reason: MISSING_PAGE_PARAMETER.to_owned() })
}

fn parse_gitlab_sync_page(
    nodes: Vec<Value>,
    page_next: Option<Url>,
    scope: &crate::contract::identity::AccountScope,
    repository: &RepositoryIdentity,
    current_page: u32,
) -> Result<(Vec<PullRequestSyncItem>, Option<PullRequestSyncCursor>)> {
    if nodes.len() > MAX_PULL_REQUESTS_PER_PAGE {
        return Err(wire::rejected("merge_requests.nodes"));
    }
    let mut items = nodes
        .iter()
        .map(|node| parse_gitlab_item_for_project(node, repository.remote_id()))
        .collect::<Result<Vec<_>>>()?;
    reject_duplicate_items(items.iter())?;
    items.sort_unstable_by_key(|item| item.full_database_id.as_i64());

    let next = match page_next {
        Some(next_url) => {
            let next_page = extract_page_number(&next_url)?;
            if next_page <= current_page {
                return Err(Error::Validation { reason: REPEATED_PAGE.to_owned() });
            }
            let next_cursor =
                PullRequestSyncCursor::next(scope, repository.remote_id(), next_url.as_str())?;
            Some(next_cursor)
        }
        None => None,
    };

    Ok((items, next))
}

pub(crate) fn reject_duplicate_items<'a>(
    items: impl Iterator<Item = &'a PullRequestSyncItem>,
) -> Result<()> {
    let mut seen = BTreeSet::new();
    for item in items {
        if !seen.insert(item.full_database_id.as_i64()) {
            return Err(Error::Validation { reason: DUPLICATE_PULL_REQUEST.to_owned() });
        }
    }
    Ok(())
}

pub(crate) fn parse_gitlab_item_for_project(
    value: &Value,
    repository_id: &RemoteRepositoryId,
) -> Result<PullRequestSyncItem> {
    if !value.is_object() {
        return Err(wire::rejected("merge_requests.item"));
    }
    let target_id = RemoteRepositoryId::from_number(wire::count(value, "target_project_id")?);
    if &target_id != repository_id {
        return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
    }
    let source_id = RemoteRepositoryId::from_number(wire::count(value, "source_project_id")?);
    let full_database_id = FullDatabaseId::parse(wire::present(value, "id")?)?;
    let number = checked_pr_number(wire::count(value, "iid")?)?;
    let title_raw =
        wire::present(value, "title")?.as_str().ok_or_else(|| wire::rejected("title"))?;
    let title = bounded_title(title_raw)?;
    let state = match wire::text(value, "state")?.as_str() {
        "opened" => PullRequestSyncState::Open,
        "merged" => PullRequestSyncState::Merged,
        "closed" => PullRequestSyncState::Closed,
        "locked" => PullRequestSyncState::Locked,
        _ => return Err(wire::rejected("state")),
    };
    let head_oid = wire::commit_oid_field(value, "sha")?;
    let base_oid = wire::optional_object(value, "diff_refs")?
        .map(|diff| wire::commit_oid_field(diff, "base_sha"))
        .transpose()?;
    let author = match value.get("author") {
        None | Some(Value::Null) => None,
        Some(author) => Some(wire::text(author, "username")?),
    };
    let review_decision = match value.get("review_decision") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match raw.as_str() {
            "approved" | "APPROVED" => Some(PullRequestReviewDecision::Approved),
            "changes_requested" | "CHANGES_REQUESTED" => {
                Some(PullRequestReviewDecision::ChangesRequested)
            }
            "review_required" | "REVIEW_REQUIRED" => {
                Some(PullRequestReviewDecision::ReviewRequired)
            }
            _ => return Err(wire::rejected("review_decision")),
        },
        Some(_) => return Err(wire::rejected("review_decision")),
    };
    let labels = match value.get("labels") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(nodes)) => {
            if nodes.len() > MAX_SYNC_LABELS {
                return Err(wire::rejected("labels"));
            }
            let mut parsed = Vec::with_capacity(nodes.len());
            for node in nodes {
                let text = node.as_str().ok_or_else(|| wire::rejected("labels.item"))?;
                parsed.push(PullRequestLabel::new(text)?);
            }
            checked_labels(parsed)?
        }
        Some(_) => return Err(wire::rejected("labels")),
    };
    let reviewers = parse_gitlab_reviewers(value)?;
    let assignees = match value.get("assignees") {
        Some(Value::Array(nodes)) if nodes.len() <= MAX_SYNC_REVIEWERS => Some(
            nodes.iter().map(|node| wire::text(node, "username")).collect::<Result<Vec<_>>>()?,
        ),
        None | Some(Value::Null) => None,
        _ => return Err(wire::rejected("assignees")),
    };
    let ci_status = match value.get("head_pipeline") {
        Some(pipeline @ Value::Object(_)) => {
            let status = wire::text(pipeline, "status")?;
            match status.as_str() {
                "failed" => Some("failure".to_string()),
                "created"
                | "waiting_for_resource"
                | "preparing"
                | "pending"
                | "running"
                | "success"
                | "canceled"
                | "skipped"
                | "manual"
                | "scheduled" => Some(status),
                _ => return Err(wire::rejected("head_pipeline.status")),
            }
        }
        None | Some(Value::Null) => None,
        _ => return Err(wire::rejected("head_pipeline")),
    };
    let has_conflict = gitlab_has_conflict(value)?;
    let source_branch = wire::optional_text(value, "source_branch")?;
    let facts = PullRequestSyncFacts {
        presence: shared_types::pull_request_fact_presence::PullRequestFactPresence {
            assignees: value.get("assignees").is_some(),
            ci_status: value.get("head_pipeline").is_some(),
            has_conflict: value.get("has_conflicts").is_some()
                || value.get("detailed_merge_status").is_some()
                || value.get("merge_status").is_some(),
            is_stacked: false,
            additions: false,
            deletions: false,
            changes_count: value.get("changes_count").is_some(),
            head_ref_name: value.get("source_branch").is_some(),
            base_ref_name: value.get("target_branch").is_some(),
        },
        assignees,
        ci_status,
        has_conflict,
        is_stacked: None,
        additions: None,
        deletions: None,
        changes_count: match value.get("changes_count") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) if raw.is_empty() || raw == GITLAB_CHANGE_COUNT_CAPPED => None,
            Some(Value::String(raw)) => {
                let count = raw.parse::<i64>().map_err(|_| wire::rejected("changes_count"))?;
                if count < 0 {
                    return Err(wire::rejected("changes_count"));
                }
                Some(count)
            }
            Some(_) => return Err(wire::rejected("changes_count")),
        },
        head_ref_name: if source_id == target_id { source_branch } else { None },
        base_ref_name: wire::optional_text(value, "target_branch")?,
    };
    let updated_at = Timestamp::from_field(value, "updated_at")?;
    if updated_at.epoch_seconds() < MIN_EPOCH_SECONDS {
        return Err(wire::rejected("updated_at"));
    }
    Ok(PullRequestSyncItem {
        full_database_id,
        number,
        title,
        state,
        head_oid,
        base_oid,
        author,
        review_decision,
        labels,
        reviewers,
        facts,
        updated_at,
    })
}

// see NGG-339, NGG-387
fn parse_gitlab_reviewers(value: &Value) -> Result<Option<Vec<PullRequestReviewer>>> {
    let nodes = match value.get("reviewers") {
        None => return Ok(None),
        Some(Value::Null) => return Ok(Some(Vec::new())),
        Some(Value::Array(nodes)) => nodes,
        Some(_) => return Err(wire::rejected("reviewers")),
    };
    if nodes.len() > MAX_SYNC_REVIEWERS {
        return Err(wire::rejected("reviewers"));
    }
    let mut parsed = Vec::with_capacity(nodes.len());
    for node in nodes {
        let login = wire::text(node, "username")?;
        parsed.push(PullRequestReviewer::new(
            PullRequestReviewerKind::User,
            &login,
            PullRequestReviewerState::Requested,
        )?);
    }
    Ok(Some(checked_reviewers(parsed)?))
}

fn parse_gitlab_reviewer_states(
    response: &Value,
    repository: &RepositoryIdentity,
    expected_iids: &[u32],
) -> Result<BTreeMap<u32, Vec<PullRequestReviewer>>> {
    let data = wire::object(response, "data")?;
    let project = wire::object(data, "project")?;
    if wire::text(project, "fullPath")? != repository.locator().full_path() {
        return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
    }
    let merge_requests = wire::object(project, "mergeRequests")?;
    if wire::flag(wire::object(merge_requests, "pageInfo")?, "hasNextPage")? {
        return Err(wire::rejected("mergeRequests.pageInfo"));
    }
    let nodes = wire::list(merge_requests, "nodes")?;
    if nodes.len() != expected_iids.len() {
        return Err(wire::rejected("mergeRequests.nodes"));
    }
    let expected: BTreeSet<_> = expected_iids.iter().copied().collect();
    let mut states = BTreeMap::new();
    for node in nodes {
        let iid = wire::text(node, "iid")?
            .parse::<u64>()
            .map_err(|_| wire::rejected("mergeRequests.nodes.iid"))?;
        let iid = checked_pr_number(iid)?;
        if !expected.contains(&iid) || states.contains_key(&iid) {
            return Err(wire::rejected("mergeRequests.nodes.iid"));
        }
        let connection = wire::object(node, "reviewers")?;
        if wire::flag(wire::object(connection, "pageInfo")?, "hasNextPage")? {
            return Err(wire::rejected("mergeRequests.reviewers.pageInfo"));
        }
        let reviewers = wire::list(connection, "nodes")?;
        if reviewers.len() > MAX_SYNC_REVIEWERS {
            return Err(wire::rejected("mergeRequests.reviewers.nodes"));
        }
        let parsed =
            reviewers.iter().map(parse_gitlab_graphql_reviewer).collect::<Result<Vec<_>>>()?;
        states.insert(iid, checked_reviewers(parsed)?);
    }
    Ok(states)
}

fn parse_gitlab_graphql_reviewer(node: &Value) -> Result<PullRequestReviewer> {
    let login = wire::text(node, "username")?;
    let state = match node.get("mergeRequestInteraction") {
        Some(Value::Null) => PullRequestReviewerState::Requested,
        Some(interaction) if interaction.is_object() => {
            match wire::present(interaction, "reviewState")? {
                Value::Null => PullRequestReviewerState::Requested,
                Value::String(raw) => match raw.as_str() {
                    "UNREVIEWED" | "UNAPPROVED" => PullRequestReviewerState::Requested,
                    "REVIEW_STARTED" => PullRequestReviewerState::Pending,
                    "REVIEWED" => PullRequestReviewerState::Commented,
                    "APPROVED" => PullRequestReviewerState::Approved,
                    "REQUESTED_CHANGES" => PullRequestReviewerState::ChangesRequested,
                    _ => return Err(wire::rejected("reviewState")),
                },
                _ => return Err(wire::rejected("reviewState")),
            }
        }
        _ => return Err(wire::rejected("mergeRequestInteraction")),
    };
    PullRequestReviewer::new(PullRequestReviewerKind::User, &login, state)
}
