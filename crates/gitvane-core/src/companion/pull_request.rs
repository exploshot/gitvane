use std::collections::BTreeSet;
use std::sync::Arc;

use providers::contract::dto::{ChangeRequest, ChangeRequestState, ChangeStanding};
use providers::contract::time::Timestamp;
use providers::feedback::redact_for_remote;
use shared_errors::{CompanionRejection, DispatchPhase, Error, Result};
use shared_types::check_outcome::CheckOutcome;
use shared_types::companion::{
    CompanionCapability, CompanionChange, CompanionCheck, CompanionJobLog, CompanionMergeBlocker,
    CompanionNewPullRequest, CompanionPullBranches, CompanionPullRequest,
    CompanionPullRequestWrite, CompanionPullText, CompanionReply,
};
use shared_types::provider::{
    ProviderCheck, ProviderJobLog, ProviderJobLogRequest, ProviderMergeMethod, ProviderMergeMode,
    ProviderPullRequestAction, ProviderPullRequestActionRequest, ProviderRepository,
    ProviderReviewDiagnosticKind, ProviderReviewStatus, ProviderReviewerCandidate,
};
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};
use shared_types::text_safety::{bounded_indented_line, bounded_passage};
use shared_types::{PrQueryState, RefKind};
use team_docs::{DeviceId, encode_hex};
use url::Url;
use workspace_runtime::pull_request_snapshot::complete_files_at_head;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::writing::{provider_repository, written};
use super::{
    CompanionHost, MAX_COMMENT_CHARACTERS, MAX_DIFF_LINE_CHARACTERS, Right, Work, digest, rejected,
    sendable, text, within_budget,
};
use crate::new_pull_request::creation_outcome_unknown;
use crate::provider_adapter::NewPullRequest;
use crate::provider_commands::{
    get_provider_job_log_impl, get_provider_review_status_impl,
    run_provider_pull_request_action_impl,
};
use crate::provider_environment::ProviderEnvironment;
use crate::provider_service::{
    ProviderService, change_standing_on_provider, merge_options_on_provider,
    open_pull_request_on_provider, pipeline_checks_on_provider, reviewer_candidates_on_provider,
    unpassed_head_runs_on_provider,
};
use crate::repository_provider_links::require_remote_url_linked;
use crate::repository_pull_requests::cached_repository;

const UNREAD_WORKFLOW_RUNS: &str = "workflow runs could not be read";
const UNKNOWN_CHECK_STATUS: &str = "unknown";
const MAX_CHECKS: usize = 100;
const MAX_NAMES: usize = 100;
const MAX_LOG_LINES: usize = 2_000;
const MAX_LOG_BYTES: usize = 96 * 1024;
const MAX_PULL_TEXT_BYTES: usize = 8 * 1024;
const MAX_BRANCH_NAMES: usize = 200;
const MAX_BRANCH_NAME_BYTES: usize = 32 * 1024;
const DEFAULT_TARGETS: [&str; 2] = ["main", "master"];
const REMOTE_REFERENCE_PREFIX: &str = "refs/remotes/";
const REMOTE_HEAD: &str = "HEAD";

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
        superseded: false,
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

fn text_stamp(change: &ChangeRequest) -> String {
    encode_hex(&digest(format!("{}\0{}", change.title, change.body).as_bytes()))
}

fn pull_text(change: &ChangeRequest) -> CompanionPullText {
    let body = change.body.replace("\r\n", "\n");
    let body = body.trim();
    let whole = text(&change.title) == change.title
        && body.len() <= MAX_PULL_TEXT_BYTES
        && bounded_passage(body, MAX_COMMENT_CHARACTERS) == body;
    if !whole {
        return CompanionPullText::OnComputer;
    }
    CompanionPullText::Whole {
        title: change.title.clone(),
        body: body.to_owned(),
        stamp: text_stamp(change),
    }
}

fn creation_failure(error: Error) -> Error {
    let cause = match &error {
        Error::Dispatch { phase: DispatchPhase::PreSend, .. }
        | Error::MissingCredential { .. }
        | Error::Companion { .. } => return error,
        Error::Dispatch { source, .. } => source.as_ref(),
        other => other,
    };
    let reason = if creation_outcome_unknown(&error) {
        CompanionRejection::OutcomeUnknown
    } else if matches!(cause, Error::RateLimited { .. }) {
        CompanionRejection::ProviderBusy
    } else {
        CompanionRejection::ReviewActionUnavailable
    };
    tracing::warn!(code = error.code(), "a pull request was not confirmed");
    rejected(reason)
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
                reviewer_count: seen.standing.reviewers.len(),
                labels: shown_names(&seen.standing.labels),
                label_count: seen.standing.labels.len(),
                merge_methods: seen.methods,
                merge_blocker: seen.blocker,
                text: (change.state == ChangeRequestState::Open
                    && capabilities.contains(&CompanionCapability::ManagePullRequests))
                .then(|| pull_text(change)),
            },
        })
    }

    async fn server_branches(&self, repository: &str) -> Result<(ProviderRepository, Vec<String>)> {
        let path = self.repository(repository)?.path;
        let (source, _) = self.stored_repository(repository).await?;
        self.providers.provider().restore_once().await?;
        let linked = cached_repository(&self.providers, &source)
            .await?
            .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        let unavailable = || rejected(CompanionRejection::HostUnavailable);
        let origin = self
            .providers
            .provider()
            .accounts()
            .await?
            .accounts
            .into_iter()
            .find(|view| view.provider_account_id == linked.account)
            .ok_or_else(unavailable)?
            .web_origin;
        let url = Url::parse(&origin).map_err(|_| unavailable())?;
        let host = url.host_str().ok_or_else(unavailable)?;
        let remotes = self
            .session
            .read(path.clone(), ReadOperation::Remotes {})
            .await
            .and_then(ReadResult::into_list_remotes)?;
        let prefixes: Vec<String> = remotes
            .iter()
            .filter(|remote| {
                let full_path = &linked.repository.full_path;
                require_remote_url_linked(&remote.sanitized_url, host, &origin, full_path).is_ok()
            })
            .map(|remote| format!("{REMOTE_REFERENCE_PREFIX}{}/", remote.name))
            .collect();
        let branches = self
            .session
            .read(path, ReadOperation::BranchRefs {})
            .await
            .and_then(ReadResult::into_branches)?;
        let names: BTreeSet<String> = branches
            .iter()
            .filter(|branch| matches!(branch.kind, RefKind::RemoteBranch))
            .filter_map(|branch| {
                prefixes.iter().find_map(|prefix| branch.full_name.strip_prefix(prefix.as_str()))
            })
            .filter(|name| *name != REMOTE_HEAD && text(name) == *name)
            .map(str::to_owned)
            .collect();
        Ok((linked.repository, names.into_iter().collect()))
    }

    pub(super) async fn pull_request_branches(
        &self,
        device: &DeviceId,
        repository: &str,
    ) -> Result<CompanionReply> {
        let may_create =
            self.require(device)?.capabilities.contains(&CompanionCapability::ManagePullRequests);
        let (_, mut names) = self.server_branches(repository).await?;
        let total = names.len();
        let default_target = DEFAULT_TARGETS
            .iter()
            .find(|wanted| names.iter().any(|name| name == *wanted))
            .map(|name| (*name).to_owned());
        names.truncate(MAX_BRANCH_NAMES);
        let mut names = within_budget(names.into_iter(), MAX_BRANCH_NAME_BYTES)?;
        if let Some(default) = &default_target
            && !names.contains(default)
        {
            names.pop();
            names.insert(0, default.clone());
        }
        let cut = names.len() < total;
        Ok(CompanionReply::PullRequestBranches {
            branches: CompanionPullBranches { names, default_target, may_create, cut },
        })
    }

    pub(super) async fn new_pull_request(
        &self,
        new: CompanionNewPullRequest,
        right: Right,
    ) -> Result<Work> {
        let CompanionNewPullRequest { repository, source, target, title, body, draft } = new;
        let title = named(&title)?;
        let body = written(&body)?;
        let (repository, names) = self.server_branches(&repository).await?;
        if source == target || !names.contains(&source) || !names.contains(&target) {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        let new = NewPullRequest { source, fork: None, target, title, body, draft };
        let environment = Arc::clone(&self.providers);
        Ok(Box::pin(async move {
            right.require()?;
            let unavailable = CompanionRejection::ReviewActionUnavailable;
            sendable(&environment, &repository.connection_id, &[&new.body], unavailable).await?;
            let provider = environment.provider().as_ref();
            let confirmed = open_pull_request_on_provider(provider, repository, &new)
                .await
                .map_err(creation_failure)?;
            if confirmed.is_none() {
                return Err(rejected(CompanionRejection::OutcomeUnknown));
            }
            Ok(())
        }))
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
                CompanionChange::SetText { title, body, stamp } => {
                    let title = named(&title)?;
                    let body = written(&body)?;
                    let unavailable = CompanionRejection::ReviewActionUnavailable;
                    sendable(&environment, &repository.connection_id, &[&body], unavailable)
                        .await?;
                    let standing = unscheduled(&environment, &repository, number, &head).await?;
                    if text_stamp(&standing.change) != stamp {
                        return Err(rejected(CompanionRejection::StateChanged));
                    }
                    ProviderPullRequestAction::SetText { title, body }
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
