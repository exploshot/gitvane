use std::sync::Arc;

use providers::contract::dto::{ChangeRequestState, ChangeStanding};
use providers::contract::time::Timestamp;
use shared_errors::{CompanionRejection, Result};
use shared_types::PrQueryState;
use shared_types::check_outcome::CheckOutcome;
use shared_types::companion::{
    CompanionCapability, CompanionChange, CompanionCheck, CompanionJobLog, CompanionMergeBlocker,
    CompanionPullRequest, CompanionPullRequestWrite, CompanionReply,
};
use shared_types::provider::{
    ProviderCheck, ProviderJobLog, ProviderJobLogRequest, ProviderMergeMethod, ProviderMergeMode,
    ProviderPullRequestAction, ProviderPullRequestActionRequest, ProviderRepository,
    ProviderReviewDiagnosticKind, ProviderReviewStatus, ProviderReviewerCandidate,
};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use shared_types::text_safety::bounded_indented_line;
use workspace_runtime::pull_request_snapshot::complete_files_at_head;

use super::writing::provider_repository;
use super::{CompanionHost, MAX_DIFF_LINE_CHARACTERS, Right, Work, rejected, text, within_budget};
use crate::provider_commands::{
    get_provider_job_log_impl, get_provider_review_status_impl,
    run_provider_pull_request_action_impl,
};
use crate::provider_environment::ProviderEnvironment;
use crate::provider_service::{
    change_standing_on_provider, merge_options_on_provider, reviewer_candidates_on_provider,
};

const MAX_CHECKS: usize = 100;
const MAX_NAMES: usize = 100;
const MAX_LOG_LINES: usize = 2_000;
const MAX_LOG_BYTES: usize = 96 * 1024;

struct Seen {
    standing: ChangeStanding,
    status: ProviderReviewStatus,
    green: bool,
    methods: Vec<ProviderMergeMethod>,
    blocker: Option<CompanionMergeBlocker>,
}

fn state_of(state: ChangeRequestState) -> PrQueryState {
    match state {
        ChangeRequestState::Open => PrQueryState::Open,
        ChangeRequestState::Merged => PrQueryState::Merged,
        ChangeRequestState::Closed => PrQueryState::Closed,
        ChangeRequestState::Locked => PrQueryState::Locked,
    }
}

fn all_checks(status: &ProviderReviewStatus) -> impl Iterator<Item = &ProviderCheck> + Clone {
    status.checks.items.iter().chain(&status.statuses.items)
}

fn all_green(status: &ProviderReviewStatus, head: &str) -> bool {
    let listed = status.diagnostics.iter().all(|diagnostic| {
        !matches!(
            diagnostic.kind,
            ProviderReviewDiagnosticKind::Checks | ProviderReviewDiagnosticKind::Statuses
        )
    });
    let complete = [&status.checks, &status.statuses]
        .iter()
        .all(|page| page.next_cursor.is_none() && page.diagnostics.is_empty());
    listed
        && complete
        && all_checks(status).any(|check| CheckOutcome::of_check(check) == CheckOutcome::Passed)
        && all_checks(status).all(|check| {
            check.head_oid == head
                && matches!(
                    CheckOutcome::of_check(check),
                    CheckOutcome::Passed | CheckOutcome::Neutral
                )
        })
}

async fn look(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    key: PullRequestSnapshotKey,
    held: &str,
) -> Result<Seen> {
    let provider = environment.provider().as_ref();
    let number = key.number;
    let (standing, status) = tokio::try_join!(
        change_standing_on_provider(provider, repository.clone(), number),
        get_provider_review_status_impl(provider, repository.clone(), number),
    )?;
    let head = standing.change.head_oid.clone();
    if status.head_oid != head {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    let green = all_green(&status, &head);
    let loaded = held == head
        && complete_files_at_head(environment.store(), key, head.clone()).await?.is_some();
    let mut blocker = if standing.change.state != ChangeRequestState::Open {
        Some(CompanionMergeBlocker::NotOpen)
    } else if standing.change.draft {
        Some(CompanionMergeBlocker::Draft)
    } else if held != head {
        Some(CompanionMergeBlocker::HeadChanged)
    } else if !loaded {
        Some(CompanionMergeBlocker::FilesNotLoaded)
    } else if !green {
        Some(CompanionMergeBlocker::ChecksNotGreen)
    } else {
        None
    };
    let methods = match &standing.merge_methods {
        _ if blocker.is_some() => Vec::new(),
        Some(methods) => methods.clone(),
        None => {
            let options =
                merge_options_on_provider(provider, repository.clone(), number, &head).await?;
            match options.mode {
                ProviderMergeMode::Direct => options.methods,
                _ => Vec::new(),
            }
        }
    };
    if blocker.is_none() && methods.is_empty() {
        blocker = Some(CompanionMergeBlocker::Provider);
    }
    Ok(Seen { standing, status, green, methods, blocker })
}

fn require_mergeable(seen: &Seen, head: &str, method: ProviderMergeMethod) -> Result<()> {
    if seen.standing.change.head_oid != head {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    let reason = match seen.blocker {
        None if seen.methods.contains(&method) => return Ok(()),
        Some(CompanionMergeBlocker::HeadChanged) => CompanionRejection::StateChanged,
        Some(CompanionMergeBlocker::FilesNotLoaded) => CompanionRejection::FilesNotLoaded,
        Some(CompanionMergeBlocker::ChecksNotGreen) => CompanionRejection::ChecksNotGreen,
        None
        | Some(
            CompanionMergeBlocker::NotOpen
            | CompanionMergeBlocker::Draft
            | CompanionMergeBlocker::Provider,
        ) => CompanionRejection::ReviewActionUnavailable,
    };
    Err(rejected(reason))
}

fn seconds(check: &ProviderCheck) -> Result<Option<u64>> {
    let (Some(started), Some(completed)) = (&check.started_at, &check.completed_at) else {
        return Ok(None);
    };
    let started = Timestamp::parse(started, "check start")?;
    let completed = Timestamp::parse(completed, "check end")?;
    let spent = completed.seconds_since(&started);
    Ok((!spent.is_negative()).then(|| spent.unsigned_abs()))
}

fn urgency(state: CheckOutcome) -> u8 {
    match state {
        CheckOutcome::Failed => 0,
        CheckOutcome::Cancelled => 1,
        CheckOutcome::Running => 2,
        CheckOutcome::Pending => 3,
        CheckOutcome::Unknown => 4,
        CheckOutcome::Passed => 5,
        CheckOutcome::Neutral => 6,
    }
}

fn shown_checks(status: &ProviderReviewStatus) -> Result<Vec<CompanionCheck>> {
    let mut checks = all_checks(status)
        .map(|check| {
            Ok(CompanionCheck {
                name: text(&check.name),
                state: CheckOutcome::of_check(check),
                seconds: seconds(check)?,
                log: check.job_id.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    checks.sort_by_key(|check| urgency(check.state));
    checks.truncate(MAX_CHECKS);
    Ok(checks)
}

fn shown_names(names: &[String]) -> Vec<String> {
    names.iter().take(MAX_NAMES).map(|name| text(name)).collect()
}

fn named(name: &str) -> Result<String> {
    let kept = text(name);
    if kept.is_empty() || kept != name {
        return Err(rejected(CompanionRejection::MalformedRequest));
    }
    Ok(kept)
}

async fn relabelled(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    number: u64,
    head: &str,
    label: &str,
    add: bool,
) -> Result<ProviderPullRequestAction> {
    let provider = environment.provider().as_ref();
    let standing = change_standing_on_provider(provider, repository.clone(), number).await?;
    let mut labels = standing.labels;
    let held = labels.iter().position(|held| text(held).eq_ignore_ascii_case(label));
    if standing.change.head_oid != head || held.is_some() == add {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    match held {
        Some(position) => drop(labels.remove(position)),
        None => labels.push(label.to_owned()),
    }
    Ok(ProviderPullRequestAction::SetLabels { labels })
}

fn bounded_log(log: ProviderJobLog) -> Result<CompanionJobLog> {
    let tail = log
        .lines
        .iter()
        .rev()
        .take(MAX_LOG_LINES)
        .map(|line| bounded_indented_line(&line.text, MAX_DIFF_LINE_CHARACTERS));
    let mut lines = within_budget(tail, MAX_LOG_BYTES)?;
    lines.reverse();
    Ok(CompanionJobLog {
        missing_before: lines.len() < log.lines.len(),
        missing_after: log.truncated,
        lines,
    })
}

impl CompanionHost {
    pub(super) async fn pull_request_standing(
        &self,
        device: &team_docs::DeviceId,
        repository: &str,
        number: u64,
    ) -> Result<CompanionReply> {
        let (source, stored) = self.stored_repository(repository).await?;
        let (key, held) = self.held_head(&stored, number).await?;
        let repository = provider_repository(&self.providers, &source).await?;
        let seen = look(&self.providers, &repository, key, &held).await?;
        let capabilities = self.require(device)?.capabilities;
        let change = &seen.standing.change;
        let open = change.state == ChangeRequestState::Open;
        let can_rerun = open
            && all_checks(&seen.status).any(|check| {
                check.job_id.is_some()
                    && matches!(
                        CheckOutcome::of_check(check),
                        CheckOutcome::Failed | CheckOutcome::Cancelled
                    )
            });
        Ok(CompanionReply::PullRequest {
            pull_request: CompanionPullRequest {
                head: change.head_oid.clone(),
                state: state_of(change.state),
                draft: change.draft,
                may_manage: capabilities.contains(&CompanionCapability::ManagePullRequests),
                may_merge: capabilities.contains(&CompanionCapability::MergePullRequests),
                can_rerun,
                checks_green: seen.green,
                check_count: all_checks(&seen.status).count(),
                checks: shown_checks(&seen.status)?,
                reviewers: shown_names(&seen.standing.reviewers),
                labels: shown_names(&seen.standing.labels),
                merge_methods: seen.methods,
                merge_blocker: seen.blocker,
            },
        })
    }

    pub(super) async fn reviewer_candidates(
        &self,
        repository: &str,
        query: &str,
    ) -> Result<CompanionReply> {
        let (source, _) = self.stored_repository(repository).await?;
        let repository = provider_repository(&self.providers, &source).await?;
        let provider = self.providers.provider().as_ref();
        let found = reviewer_candidates_on_provider(provider, repository, &text(query)).await?;
        let candidates = found
            .into_iter()
            .take(MAX_NAMES)
            .map(|candidate| ProviderReviewerCandidate {
                login: text(&candidate.login),
                name: candidate.name.map(|name| text(&name)),
            })
            .collect();
        Ok(CompanionReply::ReviewerCandidates { candidates })
    }

    pub(super) async fn job_log(&self, repository: &str, check: String) -> Result<CompanionReply> {
        let (source, _) = self.stored_repository(repository).await?;
        let repository = provider_repository(&self.providers, &source).await?;
        let request = ProviderJobLogRequest { repository, check_id: check, search_query: None };
        let log = get_provider_job_log_impl(self.providers.provider().as_ref(), request).await?;
        Ok(CompanionReply::JobLog { log: bounded_log(log)? })
    }

    pub(super) async fn change_pull_request(
        &self,
        write: CompanionPullRequestWrite,
        right: Right,
    ) -> Result<Work> {
        let CompanionPullRequestWrite { repository, number, head, change } = write;
        let (source, stored) = self.stored_repository(&repository).await?;
        let (key, held) = self.held_head(&stored, number).await?;
        let environment = Arc::clone(&self.providers);
        Ok(Box::pin(async move {
            let repository = provider_repository(&environment, &source).await?;
            let action = match change {
                CompanionChange::RerunFailed => ProviderPullRequestAction::RerunFailedChecks,
                CompanionChange::SetDraft { draft: true } => {
                    ProviderPullRequestAction::ConvertToDraft
                }
                CompanionChange::SetDraft { draft: false } => ProviderPullRequestAction::MarkReady,
                CompanionChange::AddReviewer { login } => {
                    ProviderPullRequestAction::RequestReviewers { reviewers: vec![named(&login)?] }
                }
                CompanionChange::RemoveReviewer { login } => {
                    ProviderPullRequestAction::RemoveReviewers { reviewers: vec![named(&login)?] }
                }
                CompanionChange::AddLabel { label } => {
                    let label = named(&label)?;
                    relabelled(&environment, &repository, number, &head, &label, true).await?
                }
                CompanionChange::RemoveLabel { label } => {
                    let label = named(&label)?;
                    relabelled(&environment, &repository, number, &head, &label, false).await?
                }
                CompanionChange::Merge { method } => {
                    let seen = look(&environment, &repository, key, &held).await?;
                    require_mergeable(&seen, &head, method)?;
                    ProviderPullRequestAction::Merge { method }
                }
            };
            right.require()?;
            let request = ProviderPullRequestActionRequest {
                repository,
                number,
                expected_head: head,
                action,
            };
            let provider = environment.provider().as_ref();
            let receipt = run_provider_pull_request_action_impl(provider, request).await?;
            if !receipt.confirmed {
                return Err(rejected(CompanionRejection::OutcomeUnknown));
            }
            Ok(())
        }))
    }
}
