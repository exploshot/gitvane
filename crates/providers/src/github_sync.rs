use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::{
    PullRequestDisplay, PullRequestLabelDisplay, PullRequestMergeability,
    PullRequestReviewerDisplay, PullRequestReviewerDisplayKind,
};

use crate::contract::{
    capability::{Capability, CapabilityOutcome},
    identity::{AccountScope, RemoteRepositoryId, RepositoryIdentity},
    sync::{
        FullDatabaseId, HISTORY_PASS_CHECKPOINT_PREFIX, MAX_PULL_REQUESTS_PER_PAGE,
        MAX_SYNC_LABELS, MAX_SYNC_REVIEWERS, ParseFailure, ParsedPullRequest, ParsedSyncPage,
        PullRequestLabel, PullRequestReviewDecision, PullRequestReviewer, PullRequestReviewerKind,
        PullRequestReviewerState, PullRequestSyncCursor, PullRequestSyncFacts, PullRequestSyncItem,
        PullRequestSyncPage, PullRequestSyncPass, PullRequestSyncState, SkipReason,
        SkippedPullRequest, SyncPageBudget, bounded_title, checked_labels, checked_pr_number,
        checked_reviewers, resolve_parsed, skippable, split_parsed,
    },
    time::{MIN_EPOCH_SECONDS, Timestamp},
};
use crate::github::{GHOST_LOGIN, GithubAdapter};
use crate::github_graphql::{PullRequestHoverReview, pull_request_hover_review};
use crate::transport::{GitHubHoverReviewRequest, GitHubSyncRequest};
use crate::wire;

const REPOSITORY_IDENTITY_CHANGED: &str = "pull request sync repository identity changed";
const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for cloud sync";
const MAX_SYNC_DESCRIPTION_BYTES: usize = 65_536;
const CI_COUNT_FIELD: &str = "count";

impl GithubAdapter {
    pub async fn hover_review_decision(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<Option<shared_types::PrReviewDecision>> {
        if !self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return Err(wire::rejected("reviewDecision unavailable for this GitHub origin"));
        }
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let request = GitHubHoverReviewRequest::new(owner, name, number)?;
        let data = self
            .client()
            .execute_github_query::<PullRequestHoverReview>(request.variables())
            .await?;
        let remote = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        let database_id = remote.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
        let database_id = u64::try_from(database_id).map_err(|_| wire::rejected("databaseId"))?;
        if RemoteRepositoryId::from_number(database_id) != *repository.remote_id() {
            return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
        }
        let pull_request = remote.pull_request.ok_or_else(|| wire::rejected("pullRequest"))?;
        let pull_request_number =
            u64::try_from(pull_request.number).map_err(|_| wire::rejected("pullRequest.number"))?;
        if u64::from(checked_pr_number(pull_request_number)?) != number {
            return Err(wire::rejected("pullRequest.number"));
        }
        pull_request
            .review_decision
            .map(|decision| match decision {
                pull_request_hover_review::PullRequestReviewDecision::APPROVED => {
                    Ok(shared_types::PrReviewDecision::Approved)
                }
                pull_request_hover_review::PullRequestReviewDecision::CHANGES_REQUESTED => {
                    Ok(shared_types::PrReviewDecision::ChangesRequested)
                }
                pull_request_hover_review::PullRequestReviewDecision::REVIEW_REQUIRED => {
                    Ok(shared_types::PrReviewDecision::ReviewRequired)
                }
                pull_request_hover_review::PullRequestReviewDecision::Other(_) => {
                    Err(wire::rejected("reviewDecision"))
                }
            })
            .transpose()
    }

    // see NGG-226: cloud-only pull request sync page via fixed GraphQL query.
    pub async fn sync_pull_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PullRequestSyncCursor,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>> {
        self.sync_pull_requests_budgeted(repository, cursor, &SyncPageBudget::unbounded()).await
    }

    pub async fn sync_pull_requests_budgeted(
        &self,
        repository: &RepositoryIdentity,
        cursor: PullRequestSyncCursor,
        budget: &SyncPageBudget,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>> {
        if !self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return Ok(CapabilityOutcome::unavailable(Capability::ChangeRequestSync));
        }
        cursor.verify(self.scope(), repository.remote_id())?;
        let (owner, name) = repository.locator().require_flat()?;
        let (pass, remote_cursor) = PullRequestSyncPass::from_checkpoint(cursor.end_cursor());
        let request = GitHubSyncRequest::new(owner, name, remote_cursor, pass)?;
        let response = self.client().execute_github_sync(&request, budget).await?;
        let (items, skipped, next) =
            parse_sync_page(&response.value, self.scope(), repository, &cursor, pass)?;
        Ok(CapabilityOutcome::Available(PullRequestSyncPage {
            items,
            skipped,
            next,
            rate_limit: response.rate_limit,
        }))
    }
}

pub(crate) fn required<'a>(value: &'a Value, field: &str) -> Result<&'a Value> {
    value.get(field).ok_or_else(|| wire::rejected(field))
}

// see NGG-226: distinguishes an absent field from an explicit JSON null.
pub(crate) fn required_nullable<'a>(value: &'a Value, field: &str) -> Result<Option<&'a Value>> {
    match value.get(field) {
        None => Err(wire::rejected(field)),
        Some(Value::Null) => Ok(None),
        Some(inner) => Ok(Some(inner)),
    }
}

const REQUESTED_REVIEWER_USER_TYPES: [&str; 3] = ["User", "Bot", "Mannequin"];
const REQUESTED_REVIEWER_TEAM_TYPE: &str = "Team";

fn bounded_connection_nodes<'a>(
    value: &'a Value,
    field: &str,
    limit: usize,
) -> Result<&'a Vec<Value>> {
    let connection = required(value, field)?;
    let page_info = required(connection, "pageInfo")?;
    if wire::flag(page_info, "hasNextPage")? {
        return Err(wire::rejected(field));
    }
    let nodes = required(connection, "nodes")?.as_array().ok_or_else(|| wire::rejected(field))?;
    if nodes.len() > limit {
        return Err(wire::rejected(field));
    }
    Ok(nodes)
}

fn parse_requested_reviewer(node: &Value) -> Result<(PullRequestReviewerKind, String)> {
    let reviewer = required_nullable(node, "requestedReviewer")?
        .ok_or_else(|| wire::rejected("reviewRequests.requestedReviewer"))?;
    let type_name = wire::text(reviewer, "__typename")?;
    if REQUESTED_REVIEWER_USER_TYPES.contains(&type_name.as_str()) {
        return Ok((PullRequestReviewerKind::User, wire::text(reviewer, "login")?));
    }
    if type_name == REQUESTED_REVIEWER_TEAM_TYPE {
        return Ok((PullRequestReviewerKind::Team, wire::text(reviewer, "slug")?));
    }
    Err(wire::rejected("reviewRequests.requestedReviewer.__typename"))
}

fn parse_review_state(raw: &str) -> Result<PullRequestReviewerState> {
    match raw {
        "PENDING" => Ok(PullRequestReviewerState::Pending),
        "COMMENTED" => Ok(PullRequestReviewerState::Commented),
        "APPROVED" => Ok(PullRequestReviewerState::Approved),
        "CHANGES_REQUESTED" => Ok(PullRequestReviewerState::ChangesRequested),
        "DISMISSED" => Ok(PullRequestReviewerState::Dismissed),
        _ => Err(wire::rejected("latestReviews.state")),
    }
}

// see NGG-339: reviewRequests wins over latestReviews, so a re-request after a
// submitted review reads as outstanding rather than as the stale verdict.
fn parse_reviewers(value: &Value) -> Result<Vec<PullRequestReviewer>> {
    let mut merged: BTreeMap<(PullRequestReviewerKind, String), PullRequestReviewerState> =
        BTreeMap::new();
    let mut latest_authors = BTreeSet::new();
    for node in bounded_connection_nodes(value, "latestReviews", MAX_SYNC_REVIEWERS)? {
        let state = parse_review_state(
            required(node, "state")?
                .as_str()
                .ok_or_else(|| wire::rejected("latestReviews.state"))?,
        )?;
        match required_nullable(node, "author")? {
            None => (),
            Some(author) => {
                let login = wire::text(author, "login")?;
                if !latest_authors.insert(login.clone()) {
                    return Err(wire::rejected("latestReviews.author"));
                }
                merged.insert((PullRequestReviewerKind::User, login), state);
            }
        }
    }
    for node in bounded_connection_nodes(value, "reviewRequests", MAX_SYNC_REVIEWERS)? {
        let (kind, login) = parse_requested_reviewer(node)?;
        merged.insert((kind, login), PullRequestReviewerState::Requested);
    }
    let reviewers = merged
        .into_iter()
        .map(|((kind, login), state)| PullRequestReviewer::new(kind, &login, state))
        .collect::<Result<Vec<_>>>()?;
    checked_reviewers(reviewers)
}

fn parse_ci_status(value: &Value) -> Result<Option<String>> {
    let rollup = match value.get("statusCheckRollup") {
        None | Some(Value::Null) => return Ok(None),
        Some(rollup) => rollup,
    };
    let state = wire::text(rollup, "state")?;
    match state.as_str() {
        "ERROR" => Ok(Some("failure".to_string())),
        "SUCCESS" | "FAILURE" | "PENDING" | "EXPECTED" => Ok(Some(state.to_ascii_lowercase())),
        _ => Err(wire::rejected("statusCheckRollup.state")),
    }
}

fn parse_review_flow(value: &Value) -> Result<(Option<i64>, Option<i64>)> {
    let reviews = match value.get("reviews") {
        None | Some(Value::Null) => return Ok((None, None)),
        Some(reviews @ Value::Object(_)) => reviews,
        Some(_) => return Err(wire::rejected("reviews")),
    };
    let rounds = i64::try_from(wire::count(reviews, "totalCount")?)
        .map_err(|_| wire::rejected("reviews.totalCount"))?;
    let nodes =
        required(reviews, "nodes")?.as_array().ok_or_else(|| wire::rejected("reviews.nodes"))?;
    if nodes.len() > 1 || (rounds == 0 && !nodes.is_empty()) {
        return Err(wire::rejected("reviews.nodes"));
    }
    let first = nodes
        .first()
        .map(|node| Timestamp::optional_from_field(node, "submittedAt"))
        .transpose()?
        .flatten()
        .map(|time| time.epoch_seconds());
    Ok((first, Some(rounds)))
}

fn optional_count(value: &Value, field: &str) -> Result<Option<i64>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => {
            i64::try_from(wire::count(value, field)?).map(Some).map_err(|_| wire::rejected(field))
        }
    }
}

fn parse_ci_counts(value: &Value) -> Result<(Option<i64>, Option<i64>, Option<i64>)> {
    let Some(rollup) = value.get("statusCheckRollup").filter(|value| !value.is_null()) else {
        return Ok((None, None, None));
    };
    let Some(contexts) = rollup.get("contexts").filter(|value| !value.is_null()) else {
        return Ok((None, None, None));
    };
    let mut success = 0i64;
    let mut failure = 0i64;
    let mut pending = 0i64;
    for field in ["checkRunCountsByState", "statusContextCountsByState"] {
        let Some(rows) = contexts.get(field).filter(|value| !value.is_null()) else {
            return Ok((None, None, None));
        };
        let rows = rows.as_array().ok_or_else(|| wire::rejected(field))?;
        for row in rows {
            let count = i64::try_from(wire::count(row, CI_COUNT_FIELD)?)
                .map_err(|_| wire::rejected(CI_COUNT_FIELD))?;
            let total = match wire::text(row, "state")?.as_str() {
                "SUCCESS" => Some(&mut success),
                "FAILURE" | "ERROR" | "ACTION_REQUIRED" | "STARTUP_FAILURE" | "TIMED_OUT" => {
                    Some(&mut failure)
                }
                "PENDING" | "IN_PROGRESS" | "QUEUED" | "WAITING" | "EXPECTED" => Some(&mut pending),
                "CANCELLED" | "COMPLETED" | "NEUTRAL" | "SKIPPED" | "STALE" => None,
                _ => return Err(wire::rejected("statusCheckRollup.contexts.state")),
            };
            if let Some(total) = total {
                *total = total.checked_add(count).ok_or_else(|| wire::rejected(CI_COUNT_FIELD))?;
            }
        }
    }
    Ok((Some(success), Some(failure), Some(pending)))
}

fn parse_reviewer_display(value: &Value) -> Result<Vec<PullRequestReviewerDisplay>> {
    let mut reviewers = BTreeMap::new();
    for node in bounded_connection_nodes(value, "latestReviews", MAX_SYNC_REVIEWERS)? {
        if let Some(author) = required_nullable(node, "author")? {
            let state = parse_review_state(
                required(node, "state")?
                    .as_str()
                    .ok_or_else(|| wire::rejected("latestReviews.state"))?,
            )?;
            reviewers.insert(
                (PullRequestReviewerKind::User, wire::text(author, "login")?),
                (wire::optional_text(author, "avatarUrl")?, state),
            );
        }
    }
    for node in bounded_connection_nodes(value, "reviewRequests", MAX_SYNC_REVIEWERS)? {
        let reviewer = required_nullable(node, "requestedReviewer")?
            .ok_or_else(|| wire::rejected("reviewRequests.requestedReviewer"))?;
        let identity = parse_requested_reviewer(node)?;
        reviewers.insert(
            identity,
            (wire::optional_text(reviewer, "avatarUrl")?, PullRequestReviewerState::Requested),
        );
    }
    Ok(reviewers
        .into_iter()
        .map(|((kind, login), (avatar_url, state))| {
            let display_kind = match kind {
                PullRequestReviewerKind::User => PullRequestReviewerDisplayKind::User,
                PullRequestReviewerKind::Team => PullRequestReviewerDisplayKind::Team,
            };
            actor_display(display_kind, login, avatar_url, Some(state))
        })
        .collect())
}
fn actor_display(
    kind: PullRequestReviewerDisplayKind,
    login: String,
    avatar_url: Option<String>,
    state: Option<PullRequestReviewerState>,
) -> PullRequestReviewerDisplay {
    PullRequestReviewerDisplay { kind: Some(kind), login, avatar_url, state: state.map(Into::into) }
}

fn parse_assignee_display(value: &Value) -> Result<Option<Vec<PullRequestReviewerDisplay>>> {
    if value.get("assignees").is_none() {
        return Ok(None);
    }
    bounded_connection_nodes(value, "assignees", MAX_SYNC_REVIEWERS)?
        .iter()
        .map(|node| {
            Ok(actor_display(
                PullRequestReviewerDisplayKind::User,
                wire::text(node, "login")?,
                wire::optional_text(node, "avatarUrl")?,
                None,
            ))
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

fn parse_stack_name(value: &Value) -> Result<Option<String>> {
    let Some(stack) = value.get("stackEntry").and_then(|entry| entry.get("stack")) else {
        return Ok(None);
    };
    match stack {
        Value::Null => Ok(None),
        Value::Object(_) => Ok(optional_count(stack, "number")?.map(|number| number.to_string())),
        _ => Err(wire::rejected("stackEntry.stack")),
    }
}

pub(crate) fn parse_item(value: &Value) -> Result<PullRequestSyncItem> {
    match parse_pull_request(value)? {
        ParsedPullRequest::Synced(item) => Ok(*item),
        ParsedPullRequest::Skipped(_) => Err(wire::rejected("title")),
    }
}

fn parse_pull_request(value: &Value) -> Result<ParsedPullRequest> {
    resolve_parsed(parse_record(value))
}

fn parse_record(value: &Value) -> std::result::Result<PullRequestSyncItem, ParseFailure> {
    if !value.is_object() {
        return Err(wire::rejected("pullRequests.nodes.item").into());
    }
    let number = skippable(
        wire::count(value, "number").and_then(checked_pr_number),
        None,
        SkipReason::Number,
    )?;
    let known = Some(number);
    let full_database_id = skippable(
        required(value, "fullDatabaseId").and_then(FullDatabaseId::parse),
        known,
        SkipReason::DatabaseId,
    )?;
    let title_raw = required(value, "title")?.as_str().ok_or_else(|| wire::rejected("title"))?;
    let title = bounded_title(title_raw)
        .map_err(|reason| ParseFailure::Skip(SkippedPullRequest { number: known, reason }))?;
    let state = match required(value, "state")?.as_str().ok_or_else(|| wire::rejected("state"))? {
        "OPEN" => PullRequestSyncState::Open,
        "MERGED" => PullRequestSyncState::Merged,
        "CLOSED" => PullRequestSyncState::Closed,
        _ => return Err(wire::rejected("state").into()),
    };
    let head_oid = wire::commit_oid_field(value, "headRefOid")?;
    let base_oid = Some(wire::commit_oid_field(value, "baseRefOid")?);
    let author = skippable(
        required_nullable(value, "author")
            .and_then(|author| match author {
                Some(author) => wire::text(author, "login"),
                None => Ok(GHOST_LOGIN.to_owned()),
            })
            .map(Some),
        known,
        SkipReason::Text,
    )?;
    let review_decision = required_nullable(value, "reviewDecision")?
        .map(|decision| {
            let raw = decision.as_str().ok_or_else(|| wire::rejected("reviewDecision"))?;
            match raw {
                "APPROVED" => Ok(PullRequestReviewDecision::Approved),
                "CHANGES_REQUESTED" => Ok(PullRequestReviewDecision::ChangesRequested),
                "REVIEW_REQUIRED" => Ok(PullRequestReviewDecision::ReviewRequired),
                _ => Err(wire::rejected("reviewDecision")),
            }
        })
        .transpose()?;
    let labels_value = required(value, "labels")?;
    let label_page_info = required(labels_value, "pageInfo")?;
    let labels_has_next = wire::flag(label_page_info, "hasNextPage")?;
    let label_nodes = required(labels_value, "nodes")?
        .as_array()
        .ok_or_else(|| wire::rejected("labels.nodes"))?;
    let (labels, label_display) =
        skippable(parse_labels(label_nodes, labels_has_next), known, SkipReason::Label)?;
    let reviewers = Some(skippable(parse_reviewers(value), known, SkipReason::Reviewer)?);
    let reviewer_display =
        Some(skippable(parse_reviewer_display(value), known, SkipReason::Reviewer)?);
    let assignee_display = skippable(parse_assignee_display(value), known, SkipReason::Reviewer)?;
    let assignees = assignee_display
        .as_ref()
        .map(|nodes| nodes.iter().map(|assignee| assignee.login.clone()).collect());
    let ci_status = parse_ci_status(value)?;
    let (ci_success_count, ci_failure_count, ci_pending_count) = parse_ci_counts(value)?;
    let has_conflict = match value.get("mergeable") {
        Some(Value::String(state)) if state == "CONFLICTING" => Some(true),
        Some(Value::String(state)) if state == "MERGEABLE" => Some(false),
        Some(Value::String(state)) if state == "UNKNOWN" => None,
        None | Some(Value::Null) => None,
        _ => return Err(wire::rejected("mergeable").into()),
    };
    let is_stacked = match value.get("stackEntry") {
        Some(Value::Object(_)) => Some(true),
        Some(Value::Null) => None,
        None => None,
        _ => return Err(wire::rejected("stackEntry").into()),
    };
    let additions = value
        .get("additions")
        .filter(|field| !field.is_null())
        .map(|_| {
            i64::try_from(wire::count(value, "additions")?).map_err(|_| wire::rejected("additions"))
        })
        .transpose()?;
    let deletions = value
        .get("deletions")
        .filter(|field| !field.is_null())
        .map(|_| {
            i64::try_from(wire::count(value, "deletions")?).map_err(|_| wire::rejected("deletions"))
        })
        .transpose()?;
    let (first_review_at, review_rounds) = parse_review_flow(value)?;
    let head_branch =
        skippable(wire::optional_text(value, "headRefName"), known, SkipReason::Text)?;
    let base_branch =
        skippable(wire::optional_text(value, "baseRefName"), known, SkipReason::Text)?;
    let facts = PullRequestSyncFacts {
        created_at: Timestamp::optional_from_field(value, "createdAt")?
            .map(|time| time.epoch_seconds()),
        closed_at: Timestamp::optional_from_field(value, "mergedAt")?
            .or(Timestamp::optional_from_field(value, "closedAt")?)
            .map(|time| time.epoch_seconds()),
        first_review_at,
        review_rounds,
        presence: shared_types::pull_request_fact_presence::PullRequestFactPresence {
            assignees: value.get("assignees").is_some(),
            ci_status: value.get("statusCheckRollup").is_some(),
            has_conflict: value.get("mergeable").is_some(),
            is_stacked: value.get("stackEntry").is_some(),
            additions: value.get("additions").is_some(),
            deletions: value.get("deletions").is_some(),
            changes_count: false,
            head_ref_name: value.get("headRefName").is_some(),
            base_ref_name: value.get("baseRefName").is_some(),
        },
        assignees,
        ci_status,
        has_conflict,
        conflict_target_oid: None,
        conflict_attempt_head_oid: None,
        conflict_retry_after: None,
        is_stacked,
        additions,
        deletions,
        change_size_head_oid: None,
        change_size_base_oid: None,
        change_size_status: None,
        changes_count: None,
        changes_count_capped: false,
        head_ref_name: head_branch.clone(),
        base_ref_name: base_branch.clone(),
    };
    let updated_at = Timestamp::from_field(value, "updatedAt")?;
    if updated_at.epoch_seconds() < MIN_EPOCH_SECONDS {
        return Err(wire::rejected("updatedAt").into());
    }
    let created_at = facts.created_at;
    let mergeability = PullRequestMergeability::from_conflict(facts.has_conflict);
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
        display: PullRequestDisplay {
            draft: wire::optional_flag(value, "isDraft")?,
            head_branch,
            base_branch,
            ci_rollup: parse_ci_status(value)?,
            ci_success_count,
            ci_failure_count,
            ci_pending_count,
            reviewers: reviewer_display,
            assignees: assignee_display,
            comment_count: optional_count(value, "totalCommentsCount")?,
            additions,
            deletions,
            changed_file_count: optional_count(value, "changedFiles")?,
            labels: Some(label_display),
            description: match value.get("body") {
                None | Some(Value::Null) => None,
                Some(_) => Some(wire::bounded_prose(
                    value
                        .get("body")
                        .and_then(Value::as_str)
                        .ok_or_else(|| wire::rejected("body"))?,
                    "body",
                    MAX_SYNC_DESCRIPTION_BYTES,
                )?),
            },
            stack_position: match value.get("stackEntry") {
                Some(entry @ Value::Object(_)) => optional_count(entry, "position")?,
                None | Some(Value::Null) => None,
                Some(_) => return Err(wire::rejected("stackEntry").into()),
            },
            stack_name: parse_stack_name(value)?,
            created_at,
            mergeability,
        },
    })
}

fn parse_labels(
    label_nodes: &[Value],
    has_next: bool,
) -> Result<(Vec<PullRequestLabel>, Vec<PullRequestLabelDisplay>)> {
    if has_next || label_nodes.len() > MAX_SYNC_LABELS {
        return Err(wire::rejected("labels"));
    }
    let labels = label_nodes
        .iter()
        .map(|node| PullRequestLabel::new(&wire::text(node, "name")?))
        .collect::<Result<Vec<_>>>()?;
    let labels = checked_labels(labels)?;
    let display = label_nodes
        .iter()
        .map(|node| {
            let color = wire::optional_text(node, "color")?.map(|color| format!("#{color}"));
            Ok(PullRequestLabelDisplay { name: wire::text(node, "name")?, color })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((labels, display))
}

fn parse_sync_page(
    value: &Value,
    scope: &AccountScope,
    repository: &RepositoryIdentity,
    cursor: &PullRequestSyncCursor,
    pass: PullRequestSyncPass,
) -> Result<ParsedSyncPage> {
    let data = required(value, "data")?;
    let repository_value =
        required_nullable(data, "repository")?.ok_or_else(|| wire::rejected("repository"))?;
    let repository_id = wire::count(repository_value, "databaseId")?;
    if RemoteRepositoryId::from_number(repository_id) != *repository.remote_id() {
        return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
    }
    let pull_requests = required(repository_value, "pullRequests")?;
    let nodes = required(pull_requests, "nodes")?
        .as_array()
        .ok_or_else(|| wire::rejected("pullRequests.nodes"))?;
    if nodes.len() > MAX_PULL_REQUESTS_PER_PAGE {
        return Err(wire::rejected("pullRequests.nodes"));
    }
    let (items, skipped) =
        split_parsed(nodes.iter().map(parse_pull_request).collect::<Result<Vec<_>>>()?);
    let page_info = required(pull_requests, "pageInfo")?;
    let has_next = wire::flag(page_info, "hasNextPage")?;
    let parsed_cursor = required_nullable(page_info, "endCursor")?
        .map(|value| {
            let end_cursor =
                value.as_str().ok_or_else(|| wire::rejected("pullRequests.pageInfo.endCursor"))?;
            let checkpoint = match pass.checkpoint_prefix() {
                Some(prefix) => format!("{prefix}{end_cursor}"),
                None => end_cursor.to_owned(),
            };
            if has_next {
                cursor.next_page(scope, repository.remote_id(), &checkpoint)
            } else {
                PullRequestSyncCursor::next(scope, repository.remote_id(), &checkpoint)
            }
        })
        .transpose()?;
    let next = if has_next {
        Some(parsed_cursor.ok_or_else(|| wire::rejected("pullRequests.pageInfo.endCursor"))?)
    } else if pass == PullRequestSyncPass::Open {
        Some(cursor.next_page(scope, repository.remote_id(), HISTORY_PASS_CHECKPOINT_PREFIX)?)
    } else {
        None
    };
    Ok((items, skipped, next))
}
