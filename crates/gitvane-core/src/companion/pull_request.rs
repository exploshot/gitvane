use std::sync::Arc;

use providers::contract::dto::{ChangeRequestState, ChangeStanding};
use providers::contract::time::Timestamp;
use providers::feedback::redact_for_remote;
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
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};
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
    ProviderService, change_standing_on_provider, merge_options_on_provider,
    pipeline_checks_on_provider, reviewer_candidates_on_provider, unpassed_head_runs_on_provider,
};

const UNREAD_WORKFLOW_RUNS: &str = "workflow runs could not be read";
const UNKNOWN_CHECK_STATUS: &str = "unknown";
const MAX_CHECKS: usize = 100;
const MAX_NAMES: usize = 100;
const MAX_LOG_LINES: usize = 2_000;
const MAX_LOG_BYTES: usize = 96 * 1024;

struct Checks {
    runs: Vec<ProviderCheck>,
    count: usize,
    green: bool,
    rerunnable: bool,
}

struct Seen {
    standing: ChangeStanding,
    checks: Checks,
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

fn failed_job(check: &ProviderCheck) -> bool {
    check.job_id.is_some()
        && matches!(CheckOutcome::of_check(check), CheckOutcome::Failed | CheckOutcome::Cancelled)
}

async fn deciding_checks(
    provider: &ProviderService,
    repository: &ProviderRepository,
    number: u64,
    head: &str,
) -> Result<Checks> {
    let pipeline = pipeline_checks_on_provider(provider, repository.clone(), number, head).await?;
    if let Some(pipeline) = pipeline {
        return Ok(Checks {
            green: pipeline.passed,
            rerunnable: pipeline.rerunnable && pipeline.jobs.iter().any(failed_job),
            count: pipeline.count,
            runs: pipeline.jobs,
        });
    }
    let status = get_provider_review_status_impl(provider, repository.clone(), number).await?;
    if status.head_oid != head {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    let unpassed = unpassed_head_runs_on_provider(provider, repository.clone(), head).await;
    let green = all_green(&status, head) && matches!(&unpassed, Ok(held_up) if held_up.is_empty());
    let mut runs: Vec<_> = status.checks.items.into_iter().chain(status.statuses.items).collect();
    let rerunnable = runs.iter().any(failed_job);
    match unpassed {
        Ok(held_up) => runs.extend(held_up),
        Err(_) => runs.push(unread_workflow_runs(head)),
    }
    Ok(Checks { green, rerunnable, count: runs.len(), runs })
}

fn unread_workflow_runs(head: &str) -> ProviderCheck {
    ProviderCheck {
        id: UNREAD_WORKFLOW_RUNS.to_owned(),
        name: UNREAD_WORKFLOW_RUNS.to_owned(),
        workflow: None,
        job_id: None,
        status: UNKNOWN_CHECK_STATUS.to_owned(),
        conclusion: None,
        head_oid: head.to_owned(),
        web_url: None,
        started_at: None,
        completed_at: None,
        run_id: None,
        run_number: None,
        attempt: None,
        failure_excerpt: None,
    }
}

async fn look(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    key: PullRequestSnapshotKey,
    held: &PullRequestSnapshotManifest,
) -> Result<Seen> {
    let provider = environment.provider().as_ref();
    let number = key.number;
    let standing = change_standing_on_provider(provider, repository.clone(), number).await?;
    let change = &standing.change;
    let head = change.head_oid.clone();
    let loaded = held.head_oid == head
        && change.base_oid.is_some()
        && held.base_oid == change.base_oid
        && complete_files_at_head(environment.store(), key, head.clone()).await?.is_some();
    let unready = if change.state != ChangeRequestState::Open {
        Some(CompanionMergeBlocker::NotOpen)
    } else if change.draft {
        Some(CompanionMergeBlocker::Draft)
    } else if held.head_oid != head {
        Some(CompanionMergeBlocker::HeadChanged)
    } else if !loaded {
        Some(CompanionMergeBlocker::FilesNotLoaded)
    } else {
        None
    };
    let methods = match &standing.merge_methods {
        _ if unready.is_some() => Vec::new(),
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
    let checks = deciding_checks(provider, repository, number, &head).await?;
    let blocker = match unready {
        Some(blocker) => Some(blocker),
        None if !checks.green => Some(CompanionMergeBlocker::ChecksNotGreen),
        None if methods.is_empty() => Some(CompanionMergeBlocker::Provider),
        None => None,
    };
    Ok(Seen { standing, checks, methods, blocker })
}

fn require_mergeable(
    seen: &Seen,
    head: &str,
    method: ProviderMergeMethod,
    target_branch: &str,
) -> Result<()> {
    let change = &seen.standing.change;
    if change.head_oid != head || text(&change.target.ref_name) != target_branch {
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

pub(super) async fn unscheduled(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    number: u64,
    head: &str,
) -> Result<ChangeStanding> {
    let provider = environment.provider().as_ref();
    let standing = change_standing_on_provider(provider, repository.clone(), number).await?;
    if standing.change.head_oid != head {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    if standing.auto_merge {
        return Err(rejected(CompanionRejection::AutoMergeOn));
    }
    Ok(standing)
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

fn shown_checks(runs: &[ProviderCheck]) -> Result<Vec<CompanionCheck>> {
    let mut checks = runs
        .iter()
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

fn relabelled(
    standing: ChangeStanding,
    label: &str,
    add: bool,
) -> Result<ProviderPullRequestAction> {
    let mut labels = standing.labels;
    let held = labels.iter().position(|held| text(held).eq_ignore_ascii_case(label));
    if held.is_some() == add {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    match held {
        Some(position) => drop(labels.remove(position)),
        None => labels.push(label.to_owned()),
    }
    Ok(ProviderPullRequestAction::SetLabels { labels })
}

fn bounded_log(log: ProviderJobLog) -> Result<CompanionJobLog> {
    let tail = &log.lines[log.lines.len().saturating_sub(MAX_LOG_LINES)..];
    let raw = tail.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n");
    let redacted = redact_for_remote(&raw)?;
    let newest =
        redacted.lines().rev().map(|line| bounded_indented_line(line, MAX_DIFF_LINE_CHARACTERS));
    let mut lines = within_budget(newest, MAX_LOG_BYTES)?;
    lines.reverse();
    Ok(CompanionJobLog {
        missing_before: tail.len() < log.lines.len() || lines.len() < redacted.lines().count(),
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
        let auto_merge = seen.standing.auto_merge;
        let source_branch = match &change.source.full_path {
            Some(path) if change.from_fork => format!("{path}:{}", change.source.ref_name),
            _ => change.source.ref_name.clone(),
        };
        Ok(CompanionReply::PullRequest {
            pull_request: CompanionPullRequest {
                head: change.head_oid.clone(),
                state: state_of(change.state),
                draft: change.draft,
                source_branch: text(&source_branch),
                target_branch: text(&change.target.ref_name),
                auto_merge,
                may_manage: capabilities.contains(&CompanionCapability::ManagePullRequests),
                may_merge: capabilities.contains(&CompanionCapability::MergePullRequests),
                can_rerun: change.state == ChangeRequestState::Open
                    && !auto_merge
                    && seen.checks.rerunnable,
                checks_green: seen.checks.green,
                check_count: seen.checks.count,
                checks: shown_checks(&seen.checks.runs)?,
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
                CompanionChange::RerunFailed => {
                    unscheduled(&environment, &repository, number, &head).await?;
                    ProviderPullRequestAction::RerunFailedChecks
                }
                CompanionChange::SetDraft { draft: true } => {
                    ProviderPullRequestAction::ConvertToDraft
                }
                CompanionChange::SetDraft { draft: false } => {
                    unscheduled(&environment, &repository, number, &head).await?;
                    ProviderPullRequestAction::MarkReady
                }
                CompanionChange::AddReviewer { login } => {
                    unscheduled(&environment, &repository, number, &head).await?;
                    ProviderPullRequestAction::RequestReviewers { reviewers: vec![named(&login)?] }
                }
                CompanionChange::RemoveReviewer { login } => {
                    unscheduled(&environment, &repository, number, &head).await?;
                    ProviderPullRequestAction::RemoveReviewers { reviewers: vec![named(&login)?] }
                }
                CompanionChange::AddLabel { label } => {
                    let label = named(&label)?;
                    let standing = unscheduled(&environment, &repository, number, &head).await?;
                    relabelled(standing, &label, true)?
                }
                CompanionChange::RemoveLabel { label } => {
                    let label = named(&label)?;
                    let standing = unscheduled(&environment, &repository, number, &head).await?;
                    relabelled(standing, &label, false)?
                }
                CompanionChange::Merge { method, target_branch } => {
                    let seen = look(&environment, &repository, key, &held).await?;
                    require_mergeable(&seen, &head, method, &target_branch)?;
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
