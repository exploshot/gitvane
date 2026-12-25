use std::collections::{BTreeMap, BTreeSet};

use reqwest::Url;
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::check_outcome::FORK_PIPELINE_NOT_COUNTED;
use shared_types::pull_request_change_size::ChangeSizeStatus;
use shared_types::{
    MAX_AVATAR_URL_BYTES, PullRequestDisplay, PullRequestLabelDisplay, PullRequestMergeability,
    PullRequestReviewerDisplay, PullRequestReviewerDisplayKind,
};

use crate::contract::{
    capability::CapabilityOutcome,
    identity::{ProviderInstance, ProviderKind, RemoteRepositoryId, RepositoryIdentity},
    sync::{
        FullDatabaseId, MAX_PULL_REQUESTS_PER_PAGE, MAX_SYNC_LABELS, MAX_SYNC_REVIEWERS,
        ParseFailure, ParsedPullRequest, ParsedSyncPage, PullRequestLabel,
        PullRequestReviewDecision, PullRequestReviewer, PullRequestReviewerKind,
        PullRequestReviewerState, PullRequestSyncCursor, PullRequestSyncFacts, PullRequestSyncItem,
        PullRequestSyncPage, PullRequestSyncState, SkipReason, SkippedPullRequest, bounded_title,
        checked_labels, checked_pr_number, checked_reviewers, resolve_parsed, skippable,
        split_parsed,
    },
    time::{MIN_EPOCH_SECONDS, Timestamp},
};
use crate::github::{borrow_path, page_query};
use crate::gitlab::{
    GITLAB_QUERY_STATE_ALL, GitlabAdapter, count_hunk_lines, gitlab_merge_requests_query,
};
use crate::transport::pagination::{PAGE_PARAMETER, PageCursor};
use crate::wire;

pub const MAX_GITLAB_PAGE: u32 = crate::transport::pagination::MAX_PROVIDER_PAGE_NUMBER;

pub(crate) const REPOSITORY_IDENTITY_CHANGED: &str =
    "pull request sync repository identity changed";
const DUPLICATE_PULL_REQUEST: &str =
    "the pull request sync page contained a duplicate pull request";
const REPEATED_PAGE: &str = "pagination cursor repeated a fetched page";
const INVALID_CURSOR: &str = "pull request sync cursor is invalid";
const INVALID_PAGE_NUMBER: &str = "pagination page number is invalid";
const MISSING_PAGE_PARAMETER: &str = "pagination page parameter is missing";
const CROSS_ORIGIN_NEXT_PAGE: &str = "next page link left the configured provider origin";
const LOGIN_FIELD: &str = "username";
const GITLAB_CHANGE_COUNT_CAPPED: &str = "1000+";
pub(crate) const MAX_SYNC_DESCRIPTION_BYTES: usize = 65_536;
pub const MAX_GITLAB_DIFF_PAGES: usize = 4;
pub const MAX_GITLAB_DIFF_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_GITLAB_DIFF_READINESS_RETRIES: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitlabChangeSize {
    Unchanged,
    Pending,
    TooLarge,
    Counted { additions: i64, deletions: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GitlabCachedChangeSize<'a> {
    pub head_oid: Option<&'a str>,
    pub base_oid: Option<&'a str>,
    pub status: Option<ChangeSizeStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitlabDiffCoverage {
    Complete,
    Pending,
    TooLarge,
}

enum GitlabMergeStatus {
    CanBeMerged,
    Mergeable,
    CannotBeMerged,
    Conflict,
    Unchecked,
    Checking,
    CannotBeMergedRecheck,
    Preparing,
    Finished,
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
            "checking" | "approvals_syncing" => Self::Checking,
            "cannot_be_merged_recheck" => Self::CannotBeMergedRecheck,
            "preparing" => Self::Preparing,
            "not_approved"
            | "ci_must_pass"
            | "ci_still_running"
            | "commits_status"
            | "discussions_not_resolved"
            | "draft_status"
            | "jira_association_missing"
            | "locked_lfs_files"
            | "locked_paths"
            | "merge_time"
            | "need_rebase"
            | "merge_request_blocked"
            | "not_open"
            | "requested_changes"
            | "security_policy_pipeline_check"
            | "security_policy_violations"
            | "status_checks_must_pass"
            | "title_regex" => Self::Finished,
            _ => Self::Other,
        }
    }

    fn is_pending(&self) -> bool {
        matches!(
            self,
            Self::Unchecked
                | Self::Checking
                | Self::CannotBeMergedRecheck
                | Self::Preparing
                | Self::Other
        )
    }

    fn conflict(&self, has_conflicts: Option<bool>) -> Option<bool> {
        match self {
            Self::Conflict => Some(true),
            Self::CannotBeMerged | Self::CanBeMerged | Self::Mergeable | Self::Finished => {
                has_conflicts
            }
            Self::Unchecked
            | Self::Checking
            | Self::CannotBeMergedRecheck
            | Self::Preparing
            | Self::Other => None,
        }
    }
}

fn gitlab_merge_status(
    value: &Value,
) -> Result<(Option<GitlabMergeStatus>, Option<GitlabMergeStatus>)> {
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
    Ok((detailed, legacy))
}

fn gitlab_has_conflict(value: &Value) -> Result<Option<bool>> {
    let has_conflicts = match value.get("has_conflicts") {
        Some(Value::Bool(has_conflicts)) => Some(*has_conflicts),
        Some(Value::Null) | None => None,
        Some(_) => return Err(wire::rejected("has_conflicts")),
    };
    let (detailed, legacy) = gitlab_merge_status(value)?;
    if detailed.as_ref().is_some_and(GitlabMergeStatus::is_pending)
        || legacy.as_ref().is_some_and(GitlabMergeStatus::is_pending)
    {
        return Ok(None);
    }
    Ok(detailed.or(legacy).and_then(|status| status.conflict(has_conflicts)))
}

impl GitlabAdapter {
    pub async fn pull_request_conflict(
        &self,
        repository: &RepositoryIdentity,
        number: u32,
        full_database_id: FullDatabaseId,
        head_oid: &str,
        target_oid: Option<&str>,
        target_branch: Option<&str>,
    ) -> Result<Option<bool>> {
        let mut path = self.repository_path(repository)?;
        path.extend(["merge_requests".into(), number.to_string()]);
        let value = self.client().get(&borrow_path(&path)).await?;
        let target_id = RemoteRepositoryId::from_number(wire::count(&value, "target_project_id")?);
        if &target_id != repository.remote_id()
            || checked_pr_number(wire::count(&value, "iid")?)? != number
            || FullDatabaseId::parse(wire::present(&value, "id")?)? != full_database_id
        {
            return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
        }
        if wire::commit_oid_field(&value, "sha")? != head_oid {
            return Ok(None);
        }
        let detail_target_oid = wire::optional_object(&value, "diff_refs")?
            .map(|diff| wire::optional_commit_oid(diff, "start_sha"))
            .transpose()?
            .flatten();
        let detail_target_branch = wire::optional_text(&value, "target_branch")?;
        if target_oid.is_some_and(|expected| detail_target_oid.as_deref() != Some(expected))
            || target_branch
                .is_some_and(|expected| detail_target_branch.as_deref() != Some(expected))
        {
            return Ok(None);
        }
        gitlab_has_conflict(&value)
    }

    pub async fn pull_request_change_size(
        &self,
        repository: &RepositoryIdentity,
        number: u32,
        head_oid: &str,
        base_oid: Option<&str>,
        cached: GitlabCachedChangeSize<'_>,
        changes_count_capped: bool,
    ) -> Result<GitlabChangeSize> {
        if changes_count_capped {
            return Ok(GitlabChangeSize::TooLarge);
        }
        if cached.head_oid == Some(head_oid)
            && cached.base_oid == base_oid
            && cached.status.is_some()
        {
            return Ok(GitlabChangeSize::Unchanged);
        }
        let mut diff_path = self.repository_path(repository)?;
        diff_path.extend(["merge_requests".into(), number.to_string()]);
        let mut changes_path = diff_path.clone();
        changes_path.push("changes".into());
        diff_path.push("diffs".into());
        let query = page_query();
        let mut cursor = PageCursor::First;
        let mut pages = 0usize;
        let mut bytes = 0usize;
        let mut files = 0usize;
        let mut additions = 0i64;
        let mut deletions = 0i64;
        let mut readiness_retries = 0u32;
        loop {
            if pages >= MAX_GITLAB_DIFF_PAGES {
                return Ok(GitlabChangeSize::TooLarge);
            }
            let page = self.client().page(&borrow_path(&diff_path), &query, cursor).await?;
            pages += 1;
            let mut pending_page = false;
            for file in &page.items {
                files += 1;
                if wire::optional_flag(file, "too_large")? == Some(true) {
                    return Ok(GitlabChangeSize::TooLarge);
                }
                let collapsed = wire::optional_flag(file, "collapsed")? == Some(true);
                let supplied_diff = match file.get("diff") {
                    Some(Value::String(diff)) => Some(diff.as_str()),
                    None | Some(Value::Null) => None,
                    Some(_) => return Err(wire::rejected("diff")),
                };
                if collapsed && supplied_diff.is_none_or(str::is_empty) {
                    match self
                        .pull_request_raw_change_size(&changes_path, head_oid, base_oid)
                        .await?
                    {
                        GitlabChangeSize::Pending => {
                            pending_page = true;
                            break;
                        }
                        size => return Ok(size),
                    }
                }
                let diff = supplied_diff.ok_or_else(|| wire::rejected("diff"))?;
                bytes = bytes.saturating_add(diff.len());
                if bytes > MAX_GITLAB_DIFF_BYTES {
                    return Ok(GitlabChangeSize::TooLarge);
                }
                count_gitlab_diff_lines(diff, &mut additions, &mut deletions)?;
            }
            let coverage = if pending_page {
                GitlabDiffCoverage::Pending
            } else if let Some(next) = page.next {
                cursor = PageCursor::Next(next);
                continue;
            } else {
                self.pull_request_changes_coverage(&changes_path, files, head_oid, base_oid).await?
            };
            if coverage == GitlabDiffCoverage::TooLarge {
                return Ok(GitlabChangeSize::TooLarge);
            }
            if coverage == GitlabDiffCoverage::Complete {
                return Ok(GitlabChangeSize::Counted { additions, deletions });
            }
            if readiness_retries >= MAX_GITLAB_DIFF_READINESS_RETRIES {
                return Ok(GitlabChangeSize::Pending);
            }
            self.client().wait_for_retry_backoff(readiness_retries).await?;
            readiness_retries += 1;
            cursor = PageCursor::First;
            pages = 0;
            bytes = 0;
            files = 0;
            additions = 0;
            deletions = 0;
        }
    }

    async fn pull_request_changes_coverage(
        &self,
        changes_path: &[String],
        files: usize,
        head_oid: &str,
        base_oid: Option<&str>,
    ) -> Result<GitlabDiffCoverage> {
        let value = self.client().get(&borrow_path(changes_path)).await?;
        let changes = wire::present(&value, "changes")?
            .as_array()
            .ok_or_else(|| wire::rejected("changes"))?;
        match wire::optional_flag(&value, "overflow")? {
            Some(true) => return Ok(GitlabDiffCoverage::TooLarge),
            Some(false) => {}
            None => return Ok(GitlabDiffCoverage::Pending),
        }
        let expected_count = crate::gitlab::parse_changes_count(&value)?;
        let response_head_oid = wire::optional_commit_oid(&value, "sha")?;
        let response_base_oid = wire::optional_object(&value, "diff_refs")?
            .map(|diff| wire::optional_commit_oid(diff, "base_sha"))
            .transpose()?
            .flatten();
        if changes.len() == files
            && expected_count == Some(files as u64)
            && response_head_oid.as_deref() == Some(head_oid)
            && base_oid.is_none_or(|expected| response_base_oid.as_deref() == Some(expected))
        {
            Ok(GitlabDiffCoverage::Complete)
        } else {
            Ok(GitlabDiffCoverage::Pending)
        }
    }

    async fn pull_request_raw_change_size(
        &self,
        changes_path: &[String],
        head_oid: &str,
        base_oid: Option<&str>,
    ) -> Result<GitlabChangeSize> {
        let value = self
            .client()
            .get_with_query(&borrow_path(changes_path), &[("access_raw_diffs", "true".to_owned())])
            .await?;
        match wire::optional_flag(&value, "overflow")? {
            Some(true) => return Ok(GitlabChangeSize::TooLarge),
            Some(false) => {}
            None => return Ok(GitlabChangeSize::Pending),
        }
        let changes = wire::present(&value, "changes")?
            .as_array()
            .ok_or_else(|| wire::rejected("changes"))?;
        let expected_count = crate::gitlab::parse_changes_count(&value)?;
        let response_head_oid = wire::optional_commit_oid(&value, "sha")?;
        let response_base_oid = wire::optional_object(&value, "diff_refs")?
            .map(|diff| wire::optional_commit_oid(diff, "base_sha"))
            .transpose()?
            .flatten();
        if changes.is_empty()
            || expected_count != Some(changes.len() as u64)
            || response_head_oid.as_deref() != Some(head_oid)
            || base_oid.is_some_and(|expected| response_base_oid.as_deref() != Some(expected))
        {
            return Ok(GitlabChangeSize::Pending);
        }
        let mut bytes = 0usize;
        let mut additions = 0i64;
        let mut deletions = 0i64;
        for file in changes {
            if wire::optional_flag(file, "too_large")? == Some(true) {
                return Ok(GitlabChangeSize::TooLarge);
            }
            let diff =
                wire::present(file, "diff")?.as_str().ok_or_else(|| wire::rejected("diff"))?;
            bytes = bytes.saturating_add(diff.len());
            if bytes > MAX_GITLAB_DIFF_BYTES {
                return Ok(GitlabChangeSize::TooLarge);
            }
            count_gitlab_diff_lines(diff, &mut additions, &mut deletions)?;
        }
        Ok(GitlabChangeSize::Counted { additions, deletions })
    }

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
        let (mut items, skipped, next) =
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
                if let Some(reviewers) = &mut item.reviewers
                    && !reviewers.is_empty()
                {
                    let graphql_reviewers = states
                        .remove(&item.number)
                        .ok_or_else(|| wire::rejected("mergeRequests.nodes"))?;
                    let rest_logins: BTreeSet<_> =
                        reviewers.iter().map(|reviewer| reviewer.login.as_str()).collect();
                    let graphql_logins: BTreeSet<_> =
                        graphql_reviewers.iter().map(|reviewer| reviewer.login.as_str()).collect();
                    if rest_logins != graphql_logins {
                        return Err(wire::rejected("mergeRequests.reviewers.nodes"));
                    }
                    if let Some(display) = &mut item.display.reviewers {
                        for shown in display.iter_mut() {
                            shown.state = graphql_reviewers
                                .iter()
                                .find(|reviewer| reviewer.login == shown.login)
                                .map(|reviewer| reviewer.state.into());
                        }
                    }
                    *reviewers = graphql_reviewers;
                }
            }
        }

        let base_iids: Vec<u32> =
            items.iter().filter(|item| item.base_oid.is_none()).map(|item| item.number).collect();
        if !base_iids.is_empty() {
            let response = self
                .client()
                .execute_gitlab_base_refs(&repository.locator().full_path(), &base_iids)
                .await?;
            let base_oids = parse_gitlab_base_oids(&response.value, repository, &base_iids)?;
            for item in &mut items {
                if item.base_oid.is_none() {
                    item.base_oid = base_oids.get(&item.number).cloned();
                }
            }
        }

        Ok(CapabilityOutcome::Available(PullRequestSyncPage {
            items,
            skipped,
            next,
            rate_limit: page.rate_limit,
        }))
    }
}

fn expected_merge_request_nodes<'a>(
    response: &'a Value,
    repository: &RepositoryIdentity,
    expected_iids: &[u32],
) -> Result<(&'a Vec<Value>, BTreeSet<u32>)> {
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
    Ok((nodes, expected_iids.iter().copied().collect()))
}

fn expected_node_iid(node: &Value, expected: &BTreeSet<u32>) -> Result<u32> {
    let iid = wire::text(node, "iid")?
        .parse::<u64>()
        .map_err(|_| wire::rejected("mergeRequests.nodes.iid"))?;
    let iid = checked_pr_number(iid)?;
    if expected.contains(&iid) { Ok(iid) } else { Err(wire::rejected("mergeRequests.nodes.iid")) }
}

fn parse_gitlab_base_oids(
    response: &Value,
    repository: &RepositoryIdentity,
    expected_iids: &[u32],
) -> Result<BTreeMap<u32, String>> {
    let (nodes, expected) = expected_merge_request_nodes(response, repository, expected_iids)?;
    let mut base_oids = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for node in nodes {
        let iid = expected_node_iid(node, &expected)?;
        if !seen.insert(iid) {
            return Err(wire::rejected("mergeRequests.nodes.iid"));
        }
        if let Some(diff_refs) = wire::optional_object(node, "diffRefs")?
            && let Some(base_oid) = wire::optional_commit_oid(diff_refs, "baseSha")?
        {
            base_oids.insert(iid, base_oid);
        }
    }
    Ok(base_oids)
}

fn count_gitlab_diff_lines(diff: &str, additions: &mut i64, deletions: &mut i64) -> Result<()> {
    *additions = add_counted(*additions, count_hunk_lines(diff, '+'), "diff.additions")?;
    *deletions = add_counted(*deletions, count_hunk_lines(diff, '-'), "diff.deletions")?;
    Ok(())
}

fn add_counted(total: i64, counted: u64, field: &str) -> Result<i64> {
    i64::try_from(counted)
        .ok()
        .and_then(|counted| total.checked_add(counted))
        .ok_or_else(|| wire::rejected(field))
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
        if key == PAGE_PARAMETER {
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
) -> Result<ParsedSyncPage> {
    if nodes.len() > MAX_PULL_REQUESTS_PER_PAGE {
        return Err(wire::rejected("merge_requests.nodes"));
    }
    let (mut items, skipped) = split_parsed(
        nodes
            .iter()
            .map(|node| parse_gitlab_pull_request(node, repository.remote_id()))
            .collect::<Result<Vec<_>>>()?,
    );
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

    Ok((items, skipped, next))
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
    match parse_gitlab_pull_request(value, repository_id)? {
        ParsedPullRequest::Synced(item) => Ok(*item),
        ParsedPullRequest::Skipped(_) => Err(wire::rejected("title")),
    }
}

fn parse_gitlab_pull_request(
    value: &Value,
    repository_id: &RemoteRepositoryId,
) -> Result<ParsedPullRequest> {
    resolve_parsed(parse_gitlab_record(value, repository_id))
}

fn parse_gitlab_record(
    value: &Value,
    repository_id: &RemoteRepositoryId,
) -> std::result::Result<PullRequestSyncItem, ParseFailure> {
    if !value.is_object() {
        return Err(wire::rejected("merge_requests.item").into());
    }
    let target_id = RemoteRepositoryId::from_number(wire::count(value, "target_project_id")?);
    if &target_id != repository_id {
        return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() }.into());
    }
    let source_id = RemoteRepositoryId::from_number(wire::count(value, "source_project_id")?);
    let number =
        skippable(wire::count(value, "iid").and_then(checked_pr_number), None, SkipReason::Number)?;
    let known = Some(number);
    let full_database_id = skippable(
        wire::present(value, "id").and_then(FullDatabaseId::parse),
        known,
        SkipReason::DatabaseId,
    )?;
    let title_raw =
        wire::present(value, "title")?.as_str().ok_or_else(|| wire::rejected("title"))?;
    let title = bounded_title(title_raw)
        .map_err(|reason| ParseFailure::Skip(SkippedPullRequest { number: known, reason }))?;
    let state = match wire::text(value, "state")?.as_str() {
        "opened" => PullRequestSyncState::Open,
        "merged" => PullRequestSyncState::Merged,
        "closed" => PullRequestSyncState::Closed,
        "locked" => PullRequestSyncState::Locked,
        _ => return Err(wire::rejected("state").into()),
    };
    let head_oid = wire::commit_oid_field(value, "sha")?;
    let base_oid = wire::optional_object(value, "diff_refs")?
        .map(|diff| wire::commit_oid_field(diff, "base_sha"))
        .transpose()?;
    let conflict_target_oid = wire::optional_object(value, "diff_refs")?
        .map(|diff| wire::optional_commit_oid(diff, "start_sha"))
        .transpose()?
        .flatten();
    let author = skippable(
        match value.get("author") {
            None | Some(Value::Null) => Ok(None),
            Some(author) => wire::text(author, "username").map(Some),
        },
        known,
        SkipReason::Text,
    )?;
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
            _ => return Err(wire::rejected("review_decision").into()),
        },
        Some(_) => return Err(wire::rejected("review_decision").into()),
    };
    let (labels, label_display) = skippable(parse_labels(value), known, SkipReason::Label)?;
    let reviewers =
        skippable(parse_reviewers(value, "reviewers", LOGIN_FIELD), known, SkipReason::Reviewer)?;
    let reviewer_display = skippable(
        parse_actor_display(
            value,
            "reviewers",
            LOGIN_FIELD,
            Some(PullRequestReviewerState::Requested),
        ),
        known,
        SkipReason::Reviewer,
    )?;
    let assignee_display = skippable(
        parse_actor_display(value, "assignees", LOGIN_FIELD, None),
        known,
        SkipReason::Reviewer,
    )?;
    let assignees = assignee_display
        .as_ref()
        .map(|nodes| nodes.iter().map(|assignee| assignee.login.clone()).collect());
    let ci_status = match value.get("head_pipeline") {
        Some(pipeline @ Value::Object(_)) => {
            let status = wire::text(pipeline, "status")?;
            let project =
                wire::optional_count(pipeline, "project_id")?.map(RemoteRepositoryId::from_number);
            let ran_in_fork = source_id != target_id && project.as_ref() != Some(&target_id);
            match status.as_str() {
                "failed" if !ran_in_fork => Some("failure".to_string()),
                "failed"
                | "created"
                | "waiting_for_resource"
                | "preparing"
                | "pending"
                | "running"
                | "success"
                | "canceled"
                | "skipped"
                | "manual"
                | "scheduled" => {
                    Some(if ran_in_fork { FORK_PIPELINE_NOT_COUNTED.to_owned() } else { status })
                }
                _ => return Err(wire::rejected("head_pipeline.status").into()),
            }
        }
        None | Some(Value::Null) => None,
        _ => return Err(wire::rejected("head_pipeline").into()),
    };
    let has_conflict = gitlab_has_conflict(value)?;
    let source_branch =
        skippable(wire::optional_text(value, "source_branch"), known, SkipReason::Text)?;
    let target_branch =
        skippable(wire::optional_text(value, "target_branch"), known, SkipReason::Text)?;
    let head_branch = if source_id == target_id { source_branch } else { None };
    let facts = PullRequestSyncFacts {
        created_at: Timestamp::optional_from_field(value, "created_at")?
            .map(|time| time.epoch_seconds()),
        closed_at: Timestamp::optional_from_field(value, "merged_at")?
            .or(Timestamp::optional_from_field(value, "closed_at")?)
            .map(|time| time.epoch_seconds()),
        first_review_at: None,
        review_rounds: None,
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
        conflict_target_oid,
        conflict_attempt_head_oid: None,
        conflict_retry_after: None,
        conflict_attempts: 0,
        is_stacked: None,
        additions: None,
        deletions: None,
        change_size_head_oid: None,
        change_size_base_oid: None,
        change_size_status: None,
        changes_count: match value.get("changes_count") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) if raw.is_empty() || raw == GITLAB_CHANGE_COUNT_CAPPED => None,
            Some(Value::String(raw)) => {
                let count = raw.parse::<i64>().map_err(|_| wire::rejected("changes_count"))?;
                if count < 0 {
                    return Err(wire::rejected("changes_count").into());
                }
                Some(count)
            }
            Some(_) => return Err(wire::rejected("changes_count").into()),
        },
        changes_count_capped: matches!(value.get("changes_count"),
            Some(Value::String(raw)) if raw == GITLAB_CHANGE_COUNT_CAPPED),
        head_ref_name: head_branch.clone(),
        base_ref_name: target_branch.clone(),
    };
    let updated_at = Timestamp::from_field(value, "updated_at")?;
    if updated_at.epoch_seconds() < MIN_EPOCH_SECONDS {
        return Err(wire::rejected("updated_at").into());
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
        facts: facts.clone(),
        updated_at,
        display: PullRequestDisplay {
            draft: wire::optional_flag(value, "draft")?,
            author_avatar_url: wire::optional_object(value, "author")?
                .map(usable_picture)
                .transpose()?
                .flatten(),
            head_branch,
            base_branch: target_branch,
            ci_rollup: facts.ci_status.clone(),
            ci_success_count: None,
            ci_failure_count: None,
            ci_cancelled_count: None,
            ci_pending_count: None,
            reviewers: reviewer_display,
            assignees: assignee_display,
            comment_count: match value.get("user_notes_count") {
                None | Some(Value::Null) => None,
                Some(_) => Some(
                    i64::try_from(wire::count(value, "user_notes_count")?)
                        .map_err(|_| wire::rejected("user_notes_count"))?,
                ),
            },
            additions: facts.additions,
            deletions: facts.deletions,
            changed_file_count: facts.changes_count,
            labels: label_display,
            description: match value.get("description") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw)) => {
                    Some(wire::bounded_prose(raw, "description", MAX_SYNC_DESCRIPTION_BYTES)?)
                }
                Some(_) => return Err(wire::rejected("description").into()),
            },
            stack_position: None,
            stack_size: None,
            stack_name: None,
            created_at: facts.created_at,
            closed_at: None,
            mergeability: PullRequestMergeability::from_conflict(facts.has_conflict),
        },
    })
}

pub(crate) fn parse_labels(
    value: &Value,
) -> Result<(Vec<PullRequestLabel>, Option<Vec<PullRequestLabelDisplay>>)> {
    match value.get("labels") {
        None | Some(Value::Null) => Ok((Vec::new(), None)),
        Some(Value::Array(nodes)) => {
            if nodes.len() > MAX_SYNC_LABELS {
                return Err(wire::rejected("labels"));
            }
            let mut parsed = Vec::with_capacity(nodes.len());
            let mut display = Vec::with_capacity(nodes.len());
            for node in nodes {
                let (name, color) = match node {
                    Value::String(name) => (name.clone(), None),
                    Value::Object(_) => (
                        wire::text(node, "name")?,
                        wire::optional_text(node, "color")?.as_deref().and_then(wire::label_color),
                    ),
                    _ => return Err(wire::rejected("labels.item")),
                };
                parsed.push(PullRequestLabel::new(&name)?);
                display.push(PullRequestLabelDisplay { name, color });
            }
            Ok((checked_labels(parsed)?, Some(display)))
        }
        Some(_) => Err(wire::rejected("labels")),
    }
}

pub(crate) fn parse_people(
    value: &Value,
    author: &str,
    reviewers: &str,
    login_field: &str,
) -> Result<PullRequestDisplay> {
    Ok(PullRequestDisplay {
        author_avatar_url: wire::optional_object(value, author)?
            .map(usable_picture)
            .transpose()?
            .flatten(),
        labels: parse_labels(value)?.1,
        reviewers: parse_actor_display(
            value,
            reviewers,
            login_field,
            Some(PullRequestReviewerState::Requested),
        )?,
        ..PullRequestDisplay::default()
    })
}

fn usable_picture(person: &Value) -> Result<Option<String>> {
    let address = wire::optional_raw(person, "avatar_url")?.map(Url::parse);
    Ok(match address {
        Some(Ok(url)) if url.scheme() == "https" && url.as_str().len() <= MAX_AVATAR_URL_BYTES => {
            Some(url.into())
        }
        Some(Ok(_) | Err(_)) | None => None,
    })
}

pub(crate) fn parse_actor_display(
    value: &Value,
    key: &str,
    login_field: &str,
    state: Option<PullRequestReviewerState>,
) -> Result<Option<Vec<PullRequestReviewerDisplay>>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(nodes)) if nodes.len() <= MAX_SYNC_REVIEWERS => nodes
            .iter()
            .map(|node| {
                Ok(PullRequestReviewerDisplay {
                    kind: Some(PullRequestReviewerDisplayKind::User),
                    login: wire::text(node, login_field)?,
                    avatar_url: usable_picture(node)?,
                    state: state.map(Into::into),
                })
            })
            .collect::<Result<Vec<_>>>()
            .map(Some),
        _ => Err(wire::rejected(key)),
    }
}

pub(crate) fn parse_reviewers(
    value: &Value,
    key: &str,
    login_field: &str,
) -> Result<Option<Vec<PullRequestReviewer>>> {
    let nodes = match value.get(key) {
        None => return Ok(None),
        Some(Value::Null) => return Ok(Some(Vec::new())),
        Some(Value::Array(nodes)) => nodes,
        Some(_) => return Err(wire::rejected(key)),
    };
    if nodes.len() > MAX_SYNC_REVIEWERS {
        return Err(wire::rejected(key));
    }
    let mut parsed = Vec::with_capacity(nodes.len());
    for node in nodes {
        let login = wire::text(node, login_field)?;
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
    let (nodes, expected) = expected_merge_request_nodes(response, repository, expected_iids)?;
    let mut states = BTreeMap::new();
    for node in nodes {
        let iid = expected_node_iid(node, &expected)?;
        if states.contains_key(&iid) {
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
