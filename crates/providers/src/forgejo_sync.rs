use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::pull_request_fact_presence::PullRequestFactPresence;
use shared_types::{PullRequestDisplay, PullRequestMergeability};

use crate::contract::{
    capability::CapabilityOutcome,
    dto::ChangeRequestState,
    identity::{ProviderInstance, RepositoryIdentity},
    sync::{
        FullDatabaseId, HISTORY_PASS_CHECKPOINT_PREFIX, MAX_PULL_REQUESTS_PER_PAGE, ParseFailure,
        PullRequestReviewerState, PullRequestSyncCursor, PullRequestSyncFacts, PullRequestSyncItem,
        PullRequestSyncPage, PullRequestSyncPass, PullRequestSyncState, SkipReason,
        SkippedPullRequest, bounded_title, checked_pr_number, resolve_parsed, skippable,
        split_parsed,
    },
    time::Timestamp,
};
use crate::forgejo::ForgejoAdapter;
use crate::github::{borrow_path, login_or_ghost, parse_change_request};
use crate::gitlab_sync::{
    MAX_SYNC_DESCRIPTION_BYTES, REPOSITORY_IDENTITY_CHANGED, parse_actor_display, parse_labels,
    parse_reviewers,
};
use crate::transport::pagination::{MAX_PROVIDER_PAGE_NUMBER, PAGE_PARAMETER, PageCursor};
use crate::wire;

const FIRST_PAGE: u32 = 1;
const LOGIN_FIELD: &str = "login";
const INVALID_CHECKPOINT: &str = "pull request sync checkpoint is invalid";

impl ForgejoAdapter {
    pub async fn sync_pull_requests(
        &self,
        repository: &RepositoryIdentity,
        cursor: PullRequestSyncCursor,
    ) -> Result<CapabilityOutcome<PullRequestSyncPage>> {
        let scope = self.rest().scope();
        cursor.verify(scope, repository.remote_id())?;
        let (pass, checkpoint) = PullRequestSyncPass::from_checkpoint(cursor.end_cursor());
        let number = checkpoint.map_or(Ok(FIRST_PAGE), checkpoint_page)?;
        let state = match pass {
            PullRequestSyncPass::Open => "open",
            PullRequestSyncPass::History => "closed",
            PullRequestSyncPass::Full => "all",
        };
        let mut path = self.rest().repository_path(repository).await?;
        path.push("pulls".to_owned());
        let mut query = self.client().page_query();
        query.extend([
            ("state", state.to_owned()),
            ("sort", "recentupdate".to_owned()),
            (PAGE_PARAMETER, number.to_string()),
        ]);
        let page = self.client().page(&borrow_path(&path), &query, PageCursor::First).await?;
        if page.items.len() > MAX_PULL_REQUESTS_PER_PAGE {
            return Err(wire::rejected("pulls"));
        }
        let (items, skipped) = split_parsed(
            page.items
                .iter()
                .map(|value| resolve_parsed(parse_record(value, scope.instance(), repository)))
                .collect::<Result<Vec<_>>>()?,
        );
        let next = if page.next.is_some() {
            let following = number.saturating_add(1);
            let checkpoint = match pass.checkpoint_prefix() {
                Some(prefix) => format!("{prefix}{following}"),
                None => following.to_string(),
            };
            Some(cursor.next_page(scope, repository.remote_id(), &checkpoint)?)
        } else if pass == PullRequestSyncPass::Open {
            Some(cursor.next_page(scope, repository.remote_id(), HISTORY_PASS_CHECKPOINT_PREFIX)?)
        } else {
            None
        };
        Ok(CapabilityOutcome::Available(PullRequestSyncPage {
            items,
            skipped,
            next,
            rate_limit: page.rate_limit,
        }))
    }
}

fn checkpoint_page(raw: &str) -> Result<u32> {
    raw.parse::<u32>()
        .ok()
        .filter(|page| (FIRST_PAGE..=MAX_PROVIDER_PAGE_NUMBER).contains(page))
        .ok_or_else(|| Error::Validation { reason: INVALID_CHECKPOINT.to_owned() })
}

fn parse_record(
    value: &Value,
    instance: &ProviderInstance,
    repository: &RepositoryIdentity,
) -> std::result::Result<PullRequestSyncItem, ParseFailure> {
    let target = wire::object(wire::object(value, "base")?, "repo")?;
    if wire::count(target, "id")?.to_string() != repository.remote_id().as_str() {
        return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() }.into());
    }
    let number = skippable(
        wire::count(value, "number").and_then(checked_pr_number),
        None,
        SkipReason::Number,
    )?;
    let known = Some(number);
    let request = skippable(
        parse_change_request(value, instance, repository.remote_id()),
        known,
        SkipReason::Text,
    )?;
    let title = bounded_title(&request.title)
        .map_err(|reason| ParseFailure::Skip(SkippedPullRequest { number: known, reason }))?;
    let full_database_id = skippable(
        wire::present(value, "id").and_then(FullDatabaseId::parse),
        known,
        SkipReason::DatabaseId,
    )?;
    let (labels, label_display) = skippable(parse_labels(value), known, SkipReason::Label)?;
    let actors = |key, state| {
        skippable(parse_actor_display(value, key, LOGIN_FIELD, state), known, SkipReason::Reviewer)
    };
    let reviewer_display =
        actors("requested_reviewers", Some(PullRequestReviewerState::Requested))?;
    let assignees = actors("assignees", None)?;
    let reviewers = skippable(
        parse_reviewers(value, "requested_reviewers", LOGIN_FIELD),
        known,
        SkipReason::Reviewer,
    )?;
    let has_conflict =
        wire::optional_flag(value, "mergeable")?.filter(|mergeable| *mergeable).map(|_| false);
    let created_at = Some(request.created_at.epoch_seconds());
    let closed_at = Timestamp::optional_from_field(value, "closed_at")?
        .map(|timestamp| timestamp.epoch_seconds());
    let head_branch = if request.source.repository_id.as_ref() == Some(repository.remote_id()) {
        Some(request.source.ref_name)
    } else {
        None
    };
    let base_branch = Some(request.target.ref_name);
    let facts = PullRequestSyncFacts {
        created_at,
        closed_at,
        presence: PullRequestFactPresence {
            assignees: value.get("assignees").is_some(),
            ci_status: false,
            has_conflict: has_conflict.is_some(),
            is_stacked: false,
            additions: value.get("additions").is_some(),
            deletions: value.get("deletions").is_some(),
            changes_count: value.get("changed_files").is_some(),
            head_ref_name: true,
            base_ref_name: true,
        },
        assignees: assignees
            .as_ref()
            .map(|nodes| nodes.iter().map(|assignee| assignee.login.clone()).collect()),
        has_conflict,
        additions: signed_count(value, "additions")?,
        deletions: signed_count(value, "deletions")?,
        changes_count: signed_count(value, "changed_files")?,
        head_ref_name: head_branch.clone(),
        base_ref_name: base_branch.clone(),
        ..PullRequestSyncFacts::default()
    };
    Ok(PullRequestSyncItem {
        full_database_id,
        number,
        title,
        state: match request.state {
            ChangeRequestState::Open => PullRequestSyncState::Open,
            ChangeRequestState::Merged => PullRequestSyncState::Merged,
            ChangeRequestState::Closed => PullRequestSyncState::Closed,
            ChangeRequestState::Locked => PullRequestSyncState::Locked,
        },
        head_oid: request.head_oid,
        base_oid: request.base_oid,
        author: Some(login_or_ghost(value, "user")?),
        review_decision: None,
        labels,
        reviewers,
        updated_at: request.updated_at,
        display: PullRequestDisplay {
            draft: Some(request.draft),
            head_branch,
            base_branch,
            ci_rollup: None,
            ci_success_count: None,
            ci_failure_count: None,
            ci_pending_count: None,
            reviewers: reviewer_display,
            assignees,
            comment_count: signed_count(value, "comments")?,
            additions: facts.additions,
            deletions: facts.deletions,
            changed_file_count: facts.changes_count,
            labels: label_display,
            description: Some(request.body)
                .filter(|description| description.len() <= MAX_SYNC_DESCRIPTION_BYTES),
            stack_position: None,
            stack_size: None,
            stack_name: None,
            created_at,
            closed_at,
            mergeability: PullRequestMergeability::from_conflict(has_conflict),
        },
        facts,
    })
}

fn signed_count(value: &Value, field: &str) -> Result<Option<i64>> {
    wire::optional_count(value, field)?
        .map(|count| i64::try_from(count).map_err(|_| wire::rejected(field)))
        .transpose()
}
