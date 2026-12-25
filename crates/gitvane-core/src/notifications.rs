use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, NotificationRejection, Result};
use shared_types::agent_runtime::{AgentRun, AgentRunId, RunAttempt, RunState};
use shared_types::agent_tooling::WaitingToolCall;
use shared_types::check_outcome::CheckOutcome;
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::notifications::{CheckNotices, NotificationSettings, minute_of_day};
use shared_types::pull_request_inbox::PrInboxBucket;
use shared_types::pull_request_ipc::PrReviewDecision;
use workspace_runtime::build_window::DueBuildReport;

use crate::dashboard_pull_requests::DashboardPullRequests;

const MAX_HELD_EVENTS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    ChecksPassed,
    ChecksFailed,
    AgentWaiting,
    AgentFinished,
    AgentFailed,
    NightBuild { started: usize, failed: usize },
    ReviewRequested,
    Approved,
    ChangesRequested,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "place",
    deny_unknown_fields
)]
pub enum NotificationTarget {
    PullRequest { identity: ProviderPrIdentity },
    AgentRun { repository: String, run_id: AgentRunId },
    Programme { multiplan_id: String },
    Programmes,
    Messages,
}

impl NotificationTarget {
    pub fn tag(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|error| Error::Validation { reason: error.to_string() })
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        serde_json::from_str(tag)
            .map_err(|_| Error::Notification { reason: NotificationRejection::TargetUnknown })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationEvent {
    pub kind: NotificationKind,
    pub repository: Option<String>,
    pub number: Option<u64>,
    pub title: Option<String>,
    pub target: NotificationTarget,
}

pub fn wanted(kind: NotificationKind, settings: &NotificationSettings) -> bool {
    match kind {
        NotificationKind::ChecksPassed => settings.checks == CheckNotices::All,
        NotificationKind::ChecksFailed => settings.checks != CheckNotices::Off,
        NotificationKind::AgentWaiting => settings.agent_waiting,
        NotificationKind::AgentFinished => settings.agent_finished,
        NotificationKind::AgentFailed => settings.agent_failed,
        NotificationKind::NightBuild { .. } => settings.night_build,
        NotificationKind::ReviewRequested => settings.review_requested,
        NotificationKind::Approved | NotificationKind::ChangesRequested => settings.review_received,
    }
}

pub fn quiet_at(settings: &NotificationSettings, minute: u16) -> Result<bool> {
    if !settings.quiet_hours {
        return Ok(false);
    }
    let from = minute_of_day(&settings.quiet_from)?;
    let until = minute_of_day(&settings.quiet_until)?;
    Ok(if from <= until {
        (from..until).contains(&minute)
    } else {
        minute >= from || minute < until
    })
}

pub fn group_target(events: &[NotificationEvent]) -> NotificationTarget {
    match events.split_first() {
        Some((first, rest)) if rest.iter().all(|event| event.target == first.target) => {
            first.target.clone()
        }
        Some(_) | None => NotificationTarget::Messages,
    }
}

#[derive(Debug, Default)]
pub struct NotificationQueue {
    held: Vec<NotificationEvent>,
    gathering: bool,
}

impl NotificationQueue {
    pub fn admit(
        &mut self,
        events: Vec<NotificationEvent>,
        settings: &NotificationSettings,
        window_in_front: bool,
    ) -> Vec<NotificationEvent> {
        let listed: Vec<_> =
            events.into_iter().filter(|event| wanted(event.kind, settings)).collect();
        if !window_in_front && !listed.is_empty() {
            self.gathering = true;
            self.held.extend(listed.iter().cloned());
            let excess = self.held.len().saturating_sub(MAX_HELD_EVENTS);
            self.held.drain(..excess);
        }
        listed
    }

    pub fn release(
        &mut self,
        settings: &NotificationSettings,
        minute: u16,
        window_in_front: bool,
    ) -> Result<Option<Vec<NotificationEvent>>> {
        if window_in_front {
            self.held.clear();
        }
        self.held.retain(|event| wanted(event.kind, settings));
        let gathering = std::mem::take(&mut self.gathering);
        if gathering || self.held.is_empty() || quiet_at(settings, minute)? {
            return Ok(None);
        }
        Ok(Some(std::mem::take(&mut self.held)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestFact {
    pub identity: ProviderPrIdentity,
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub bucket: PrInboxBucket,
    pub checks: Option<String>,
    pub head_oid: String,
    pub review: Option<PrReviewDecision>,
}

impl PullRequestFact {
    fn event(&self, kind: NotificationKind) -> NotificationEvent {
        NotificationEvent {
            kind,
            repository: Some(self.repository.clone()),
            number: Some(self.number),
            title: Some(self.title.clone()),
            target: NotificationTarget::PullRequest { identity: self.identity.clone() },
        }
    }

    fn key(&self) -> (String, String) {
        (self.identity.provider_account_id.clone(), self.identity.remote_pull_request_id.clone())
    }

    fn settled_checks(&self) -> Option<NotificationKind> {
        match CheckOutcome::of(self.checks.as_deref()?) {
            CheckOutcome::Passed => Some(NotificationKind::ChecksPassed),
            CheckOutcome::Failed => Some(NotificationKind::ChecksFailed),
            CheckOutcome::Cancelled
            | CheckOutcome::Neutral
            | CheckOutcome::Running
            | CheckOutcome::Pending
            | CheckOutcome::Unknown => None,
        }
    }
}

pub fn pull_request_facts(loaded: &DashboardPullRequests) -> Option<Vec<PullRequestFact>> {
    if loaded.needs_initial_sweep {
        return None;
    }
    Some(
        loaded
            .groups
            .iter()
            .flat_map(|group| {
                group.rows.iter().map(|row| {
                    let inbox = &row.inbox_row;
                    PullRequestFact {
                        identity: ProviderPrIdentity {
                            provider_account_id: inbox.provider_account_id.clone(),
                            repository_remote_id: inbox.repository_remote_id.clone(),
                            remote_pull_request_id: inbox
                                .pull_request
                                .remote_pull_request_id
                                .clone(),
                        },
                        repository: inbox.repository_full_path.clone(),
                        number: row.number,
                        title: inbox.pull_request.title.clone(),
                        bucket: group.bucket,
                        checks: inbox.ci_status.clone(),
                        head_oid: inbox.pull_request.head_oid.clone(),
                        review: inbox.pull_request.review_decision,
                    }
                })
            })
            .collect(),
    )
}

#[derive(Debug, Default)]
pub struct PullRequestWatch {
    seen: Option<HashMap<(String, String), PullRequestFact>>,
}

impl PullRequestWatch {
    pub fn observe(&mut self, facts: Vec<PullRequestFact>) -> Vec<NotificationEvent> {
        let baseline = self.seen.is_none();
        let seen = self.seen.get_or_insert_default();
        let listed: HashSet<_> = facts.iter().map(PullRequestFact::key).collect();
        seen.retain(|key, held| {
            held.bucket != PrInboxBucket::ReviewRequested || listed.contains(key)
        });
        let mut events = Vec::new();
        for fact in facts {
            let previous = seen.insert(fact.key(), fact.clone());
            if baseline {
                continue;
            }
            let requested = |fact: &PullRequestFact| fact.bucket == PrInboxBucket::ReviewRequested;
            if requested(&fact) && !previous.as_ref().is_some_and(requested) {
                events.push(fact.event(NotificationKind::ReviewRequested));
            }
            let Some(previous) = previous else {
                continue;
            };
            if let Some(kind) = fact.settled_checks()
                && (previous.settled_checks() != Some(kind) || previous.head_oid != fact.head_oid)
            {
                events.push(fact.event(kind));
            }
            if fact.bucket == PrInboxBucket::Authored && previous.review != fact.review {
                match fact.review {
                    Some(PrReviewDecision::Approved) => {
                        events.push(fact.event(NotificationKind::Approved));
                    }
                    Some(PrReviewDecision::ChangesRequested) => {
                        events.push(fact.event(NotificationKind::ChangesRequested));
                    }
                    Some(PrReviewDecision::ReviewRequired) | None => {}
                }
            }
        }
        events
    }
}

#[derive(Debug)]
struct KnownRun {
    state: RunState,
    attempt: RunAttempt,
    repository: String,
}

#[derive(Debug, Default)]
pub struct AgentRunWatch {
    listed: HashSet<String>,
    asked: HashSet<String>,
    runs: HashMap<AgentRunId, KnownRun>,
    calls: HashSet<(AgentRunId, String)>,
}

fn folder_name(repository: &str) -> String {
    match Path::new(repository).file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => repository.to_owned(),
    }
}

fn run_event(
    kind: NotificationKind,
    repository: &str,
    title: Option<String>,
    run_id: AgentRunId,
) -> NotificationEvent {
    NotificationEvent {
        kind,
        repository: Some(folder_name(repository)),
        number: None,
        title,
        target: NotificationTarget::AgentRun { repository: repository.to_owned(), run_id },
    }
}

impl AgentRunWatch {
    pub fn observe_runs(&mut self, repository: &str, runs: &[AgentRun]) -> Vec<NotificationEvent> {
        let baseline = self.listed.insert(repository.to_owned());
        let mut events = Vec::new();
        for run in runs {
            let previous = self.runs.insert(
                run.run_id,
                KnownRun {
                    state: run.state,
                    attempt: run.attempt,
                    repository: repository.to_owned(),
                },
            );
            let changed = match previous {
                Some(known) => (known.state, known.attempt) != (run.state, run.attempt),
                None => !baseline,
            };
            if !changed {
                continue;
            }
            let kind = match run.state {
                RunState::Completed => NotificationKind::AgentFinished,
                RunState::Failed | RunState::RecoveryBlocked => NotificationKind::AgentFailed,
                RunState::Queued
                | RunState::WaitingForAccount
                | RunState::Preparing
                | RunState::Running
                | RunState::Idle
                | RunState::Pausing
                | RunState::Paused
                | RunState::Cancelling
                | RunState::Cancelled => continue,
            };
            events.push(run_event(kind, repository, run.display_name.clone(), run.run_id));
        }
        events
    }

    pub fn observe_calls(
        &mut self,
        repository: &str,
        calls: &[WaitingToolCall],
    ) -> Vec<NotificationEvent> {
        let baseline = self.asked.insert(repository.to_owned());
        let mut events = Vec::new();
        for call in calls {
            let Some(run) = self.runs.get(&call.run_id) else {
                continue;
            };
            if self.calls.insert((call.run_id, call.call_id.clone())) && !baseline {
                events.push(run_event(
                    NotificationKind::AgentWaiting,
                    &run.repository,
                    None,
                    call.run_id,
                ));
            }
        }
        events
    }
}

#[derive(Debug, Default)]
pub struct NightBuildTally {
    started: BTreeSet<String>,
    failed: BTreeSet<(String, Option<String>)>,
    counted: BTreeSet<(String, Option<String>)>,
    unannounced_started: usize,
}

impl NightBuildTally {
    pub fn add(&mut self, report: &DueBuildReport) {
        for execution in &report.started {
            if self.started.insert(execution.id.clone()) {
                self.unannounced_started += 1;
            }
        }
        let failing: BTreeSet<_> = report
            .failures
            .iter()
            .map(|failure| (failure.multiplan_id.clone(), failure.pr_id.clone()))
            .chain(
                report
                    .stopped
                    .iter()
                    .map(|stop| (stop.multiplan_id.clone(), Some(stop.pr_id.clone()))),
            )
            .collect();
        self.counted.retain(|key| failing.contains(key));
        for key in failing {
            if self.counted.insert(key.clone()) {
                self.failed.insert(key);
            }
        }
    }

    pub fn take_due(&mut self, previous: u16, minute: u16, at: u16) -> Option<NotificationEvent> {
        let crossed = if previous <= minute {
            previous < at && at <= minute
        } else {
            at > previous || at <= minute
        };
        let (started, failed) = (self.unannounced_started, self.failed.len());
        if !crossed || (started == 0 && failed == 0) {
            return None;
        }
        let mut programmes: BTreeSet<_> = self.failed.iter().map(|(plan, _)| plan).collect();
        let target = match programmes.pop_first() {
            Some(plan) if programmes.is_empty() && started == 0 => {
                NotificationTarget::Programme { multiplan_id: plan.clone() }
            }
            Some(_) | None => NotificationTarget::Programmes,
        };
        self.unannounced_started = 0;
        self.failed.clear();
        Some(NotificationEvent {
            kind: NotificationKind::NightBuild { started, failed },
            repository: None,
            number: None,
            title: None,
            target,
        })
    }
}
