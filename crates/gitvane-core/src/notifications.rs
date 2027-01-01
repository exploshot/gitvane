use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, NotificationRejection, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunKind, RunState,
};
use shared_types::agent_tooling::WaitingToolCall;
use shared_types::check_outcome::CheckOutcome;
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::notifications::{CheckNotices, NotificationSettings, minute_of_day};
use shared_types::provider::ProviderKind;
use shared_types::pull_request_ipc::PrReviewDecision;
use workspace_runtime::build_window::DueBuildReport;

const MAX_HELD_EVENTS: usize = 100;
const ENDED_OVERLAP_MS: i64 = 60 * 1000;
const LOCK_FILE: &str = "notifier.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    ChecksPassed,
    ChecksFailed,
    AgentWaiting { hosted_here: bool },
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
    Repository { repository: String },
    Messages,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NotificationTag {
    sequence: i64,
    target: NotificationTarget,
}

impl NotificationTarget {
    pub fn tag(&self, sequence: i64) -> Result<String> {
        serde_json::to_string(&NotificationTag { sequence, target: self.clone() })
            .map_err(|error| Error::Validation { reason: error.to_string() })
    }

    pub fn from_tag(tag: &str) -> Result<Self> {
        serde_json::from_str::<NotificationTag>(tag)
            .map(|tag| tag.target)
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

impl NotificationEvent {
    pub fn known_only_here(&self) -> bool {
        matches!(
            self.kind,
            NotificationKind::NightBuild { .. }
                | NotificationKind::AgentWaiting { hosted_here: true }
        ) || matches!(self.target, NotificationTarget::Repository { .. })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontView {
    pub review: Option<(String, u64)>,
    pub run: Option<AgentRunId>,
    pub programme: Option<String>,
    pub programmes: bool,
    pub repository: Option<String>,
}

impl FrontView {
    pub fn shows(&self, event: &NotificationEvent) -> bool {
        match &event.target {
            NotificationTarget::PullRequest { identity } => {
                self.review.as_ref().is_some_and(|(remote, number)| {
                    *remote == identity.repository_remote_id && event.number == Some(*number)
                })
            }
            NotificationTarget::AgentRun { run_id, .. } => self.run == Some(*run_id),
            NotificationTarget::Programme { multiplan_id } => {
                self.programme.as_ref() == Some(multiplan_id)
            }
            NotificationTarget::Programmes => self.programmes,
            NotificationTarget::Repository { repository } => {
                self.repository.as_ref() == Some(repository)
            }
            NotificationTarget::Messages => false,
        }
    }
}

#[derive(Debug)]
pub struct NotifierLock {
    path: PathBuf,
    held: Option<File>,
}

impl NotifierLock {
    pub fn new(directory: &Path) -> Self {
        Self::named(directory, LOCK_FILE)
    }

    pub fn named(directory: &Path, file_name: &str) -> Self {
        Self { path: directory.join(file_name), held: None }
    }

    pub fn hold(&mut self) -> Result<bool> {
        if self.held.is_some() {
            return Ok(true);
        }
        let unavailable = || Error::Notification { reason: NotificationRejection::LockUnavailable };
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.path)
            .map_err(|_| unavailable())?;
        match file.try_lock() {
            Ok(()) => {
                self.held = Some(file);
                Ok(true)
            }
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(_)) => Err(unavailable()),
        }
    }
}

pub fn wanted(kind: NotificationKind, settings: &NotificationSettings) -> bool {
    match kind {
        NotificationKind::ChecksPassed => settings.checks == CheckNotices::All,
        NotificationKind::ChecksFailed => settings.checks != CheckNotices::Off,
        NotificationKind::AgentWaiting { .. } => settings.agent_waiting,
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
        front: &FrontView,
    ) -> Vec<NotificationEvent> {
        let listed: Vec<_> =
            events.into_iter().filter(|event| wanted(event.kind, settings)).collect();
        let before = self.held.len();
        self.held.extend(listed.iter().filter(|event| !front.shows(event)).cloned());
        self.gathering |= self.held.len() > before;
        let excess = self.held.len().saturating_sub(MAX_HELD_EVENTS);
        self.held.drain(..excess);
        listed
    }

    pub fn release(
        &mut self,
        settings: &NotificationSettings,
        minute: u16,
        front: &FrontView,
    ) -> Result<Option<Vec<NotificationEvent>>> {
        self.held.retain(|event| wanted(event.kind, settings) && !front.shows(event));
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
    pub provider_kind: ProviderKind,
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub authored: bool,
    pub review_requested: bool,
    pub checks: Option<String>,
    pub head_oid: String,
    pub head_branch: Option<String>,
    pub review: Option<PrReviewDecision>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestScan {
    pub facts: Vec<PullRequestFact>,
    pub synced_accounts: BTreeSet<String>,
    pub truncated: bool,
}

impl PullRequestFact {
    pub fn event(&self, kind: NotificationKind) -> NotificationEvent {
        NotificationEvent {
            kind,
            repository: Some(self.repository.clone()),
            number: Some(self.number),
            title: Some(self.title.clone()),
            target: NotificationTarget::PullRequest { identity: self.identity.clone() },
        }
    }

    pub fn key(&self) -> (String, String) {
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

pub(crate) fn merged(facts: Vec<PullRequestFact>) -> BTreeMap<(String, String), PullRequestFact> {
    let mut merged = BTreeMap::<(String, String), PullRequestFact>::new();
    for fact in facts {
        match merged.entry(fact.key()) {
            Entry::Vacant(slot) => {
                slot.insert(fact);
            }
            Entry::Occupied(mut slot) => {
                let held = slot.get_mut();
                held.authored |= fact.authored;
                held.review_requested |= fact.review_requested;
            }
        }
    }
    merged
}

#[derive(Debug, Default)]
pub struct PullRequestWatch {
    accounts: HashSet<String>,
    seen: HashMap<(String, String), PullRequestFact>,
}

impl PullRequestWatch {
    pub fn observe(&mut self, scan: PullRequestScan) -> Vec<NotificationEvent> {
        let facts = merged(scan.facts);
        self.seen.retain(|key, held| !held.review_requested || facts.contains_key(key));
        let mut events = Vec::new();
        for (key, fact) in facts {
            let account = &fact.identity.provider_account_id;
            if !scan.synced_accounts.contains(account) {
                continue;
            }
            let baseline = !self.accounts.contains(account);
            let previous = self.seen.insert(key, fact.clone());
            if baseline {
                continue;
            }
            if fact.review_requested && !previous.as_ref().is_some_and(|held| held.review_requested)
            {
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
            if fact.authored && previous.review != fact.review {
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
        self.accounts.extend(scan.synced_accounts);
        events
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedRun {
    pub run: AgentRun,
    pub repository: Option<String>,
    pub automatic: bool,
}

#[derive(Debug)]
struct KnownRun {
    state: RunState,
    attempt: RunAttempt,
    title: Option<String>,
    repository: Option<String>,
}

fn is_active(state: RunState) -> bool {
    matches!(
        state,
        RunState::Preparing | RunState::Running | RunState::Pausing | RunState::Cancelling
    )
}

#[derive(Debug, Default)]
pub struct AgentRunWatch {
    first_scan_ms: Option<i64>,
    last_scan_ms: Option<i64>,
    asked: bool,
    runs: HashMap<AgentRunId, KnownRun>,
    calls: HashSet<(AgentRunId, String)>,
    host_running: HashSet<String>,
}

fn run_event(kind: NotificationKind, run: &KnownRun, run_id: AgentRunId) -> NotificationEvent {
    let target = match &run.repository {
        Some(repository) => NotificationTarget::AgentRun { repository: repository.clone(), run_id },
        None => NotificationTarget::Messages,
    };
    NotificationEvent {
        kind,
        repository: run.repository.as_deref().and_then(folder_name),
        number: None,
        title: run.title.clone(),
        target,
    }
}

pub fn folder_name(repository: &str) -> Option<String> {
    Path::new(repository).file_name().map(|name| name.to_string_lossy().into_owned())
}

impl AgentRunWatch {
    pub fn host_running(&self, repository: &str) -> bool {
        self.host_running.contains(repository)
    }

    pub fn ended_since_ms(&self) -> Option<i64> {
        let first = self.first_scan_ms?;
        self.last_scan_ms.map(|last| last.saturating_sub(ENDED_OVERLAP_MS).max(first))
    }

    pub fn observe_runs(
        &mut self,
        runs: Vec<WatchedRun>,
        scanned_at_ms: i64,
    ) -> Vec<NotificationEvent> {
        let baseline = self.first_scan_ms.is_none();
        self.first_scan_ms.get_or_insert(scanned_at_ms);
        self.last_scan_ms = Some(scanned_at_ms);
        self.host_running = runs
            .iter()
            .filter(|watched| {
                watched.run.actual_isolation == Some(IsolationClass::Host)
                    && is_active(watched.run.state)
            })
            .filter_map(|watched| watched.repository.clone())
            .collect();
        let mut events = Vec::new();
        for WatchedRun { run, repository, automatic } in runs {
            if automatic || matches!(run.kind, RunKind::AccountSignIn | RunKind::UserLayerBuild) {
                continue;
            }
            let known = KnownRun {
                state: run.state,
                attempt: run.attempt,
                title: run.display_name,
                repository,
            };
            let held = self.runs.get(&run.run_id);
            let finished_by_hand = held.is_some_and(|held| held.state == RunState::Idle);
            let changed = match held {
                Some(held) => (held.state, held.attempt) != (known.state, known.attempt),
                None => !baseline,
            };
            let kind = match known.state {
                RunState::Idle => Some(NotificationKind::AgentFinished),
                RunState::Completed => {
                    (!finished_by_hand).then_some(NotificationKind::AgentFinished)
                }
                RunState::Failed | RunState::RecoveryBlocked => Some(NotificationKind::AgentFailed),
                RunState::Queued
                | RunState::WaitingForAccount
                | RunState::Preparing
                | RunState::Running
                | RunState::Pausing
                | RunState::Paused
                | RunState::Cancelling
                | RunState::Cancelled => None,
            };
            if let Some(kind) = kind.filter(|_| changed) {
                events.push(run_event(kind, &known, run.run_id));
            }
            self.runs.insert(run.run_id, known);
        }
        events
    }

    pub fn observe_calls(
        &mut self,
        hosted_here: &[WaitingToolCall],
        hosted_elsewhere: &[WaitingToolCall],
    ) -> Vec<NotificationEvent> {
        let baseline = !std::mem::replace(&mut self.asked, true);
        let mut events = Vec::new();
        let calls = hosted_here
            .iter()
            .map(|call| (call, true))
            .chain(hosted_elsewhere.iter().map(|call| (call, false)));
        for (call, hosted_here) in calls {
            let Some(run) = self.runs.get(&call.run_id) else {
                continue;
            };
            if self.calls.insert((call.run_id, call.call_id.clone())) && !baseline {
                let kind = NotificationKind::AgentWaiting { hosted_here };
                events.push(run_event(kind, run, call.run_id));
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
    summarised: Option<String>,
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

    pub fn take_due(&mut self, date: &str, minute: u16, at: u16) -> Option<NotificationEvent> {
        if minute < at || self.summarised.as_deref() == Some(date) {
            return None;
        }
        self.summarised = Some(date.to_owned());
        let (started, failed) = (self.unannounced_started, self.failed.len());
        if started == 0 && failed == 0 {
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
