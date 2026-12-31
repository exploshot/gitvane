use std::fmt;
use std::sync::Arc;

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};
use shared_errors::{AgentRunError, Error, MultiplanRejection, Result};
use shared_types::agent_runtime::{AgentRunId, RunState};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowNodeExecution, FlowNodeState};
use shared_types::multiplan::{
    MultiplanBuildState, MultiplanBuildWindow, MultiplanPr, MultiplanPrStatus, MultiplanSnapshot,
};

use crate::flow_execution::FlowNodeRunner;
use crate::flow_live::RUN_WAIT;
use crate::multiplan;
use crate::repository_scope::RepositoryScope;

pub const DEFAULT_LOCAL_START: &str = "23:00";
pub const DEFAULT_DAYS: [i32; 7] = [0, 1, 2, 3, 4, 5, 6];

const BUILD_WINDOW_CONCURRENCY: usize = 1;
const RETRY_PAUSES_MS: [i64; 2] = [5 * 60 * 1000, 20 * 60 * 1000];
const STOPPED_CANCELLED: &str = "the scheduled build was cancelled and is not restarted";
const STOPPED_EXHAUSTED: &str = "scheduled attempts failed in the window that opened";
const STOPPED_RESTART: &str =
    "start the build from the pull request in the programme to run it again";
const CLOCK_SEPARATOR: char = ':';
const CANDIDATE_START_DAYS_BACK: [i64; 2] = [0, 1];

#[derive(Debug)]
pub struct DueBuildFailure {
    pub multiplan_id: String,
    pub pr_id: Option<String>,
    pub error: Error,
}

impl fmt::Display for DueBuildFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pr_id {
            Some(pr_id) => write!(formatter, "{} {}: {}", self.multiplan_id, pr_id, self.error),
            None => write!(formatter, "{}: {}", self.multiplan_id, self.error),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DueBuildStopReason {
    Cancelled,
    Exhausted { opened: Timestamp, cause: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueBuildStop {
    pub multiplan_id: String,
    pub pr_id: String,
    pub title: String,
    pub reason: DueBuildStopReason,
}

impl fmt::Display for DueBuildStop {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: ", self.title)?;
        match &self.reason {
            DueBuildStopReason::Cancelled => formatter.write_str(STOPPED_CANCELLED)?,
            DueBuildStopReason::Exhausted { opened, cause } => {
                let attempts = RETRY_PAUSES_MS.len() + 1;
                write!(formatter, "{attempts} {STOPPED_EXHAUSTED} {opened}")?;
                if let Some(cause) = cause {
                    write!(formatter, " ({cause})")?;
                }
            }
        }
        write!(formatter, "; {STOPPED_RESTART}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueBuildWaiting {
    pub multiplan_id: String,
    pub pr_id: String,
}

#[derive(Debug, Default)]
pub struct DueBuildReport {
    pub started: Vec<FlowExecution>,
    pub failures: Vec<DueBuildFailure>,
    pub stopped: Vec<DueBuildStop>,
    pub waiting: Vec<DueBuildWaiting>,
}

pub(crate) fn waits_on_agent_choice(error: &Error) -> bool {
    matches!(
        error,
        Error::AgentRun {
            reason: AgentRunError::ChoiceRequired { .. }
                | AgentRunError::ForkConfirmationRequired { .. }
        }
    )
}

enum Due {
    Start,
    Wait,
    Stopped(DueBuildStopReason),
}

enum LastAttempt {
    Going,
    Cancelled,
    Failed { ended_at_ms: i64 },
}

fn invalid() -> Error {
    Error::Multiplan { reason: MultiplanRejection::InvalidState }
}

fn clock(value: &str) -> Result<Time> {
    let (hours, minutes) = value.split_once(CLOCK_SEPARATOR).ok_or_else(invalid)?;
    let hours = hours.parse::<i8>().map_err(|_| invalid())?;
    let minutes = minutes.parse::<i8>().map_err(|_| invalid())?;
    Time::new(hours, minutes, 0, 0).map_err(|_| invalid())
}

fn local_instant(date: Date, time: Time, zone: &TimeZone) -> Result<Zoned> {
    date.to_datetime(time).to_zoned(zone.clone()).map_err(|_| invalid())
}

pub fn window_open(window: &MultiplanBuildWindow, now: Timestamp) -> Result<bool> {
    Ok(window_opened(window, now)?.is_some())
}

fn window_opened(window: &MultiplanBuildWindow, now: Timestamp) -> Result<Option<Timestamp>> {
    store::validate_multiplan_build_window(window)?;
    if !window.enabled {
        return Ok(None);
    }
    let zone = TimeZone::get(&window.zone).map_err(|_| invalid())?;
    let start = clock(&window.local_start)?;
    let end = window.local_end.as_deref().map(clock).transpose()?;
    let instant = now.to_zoned(zone.clone());
    for days_back in CANDIDATE_START_DAYS_BACK {
        let start_date =
            instant.date().checked_sub(Span::new().days(days_back)).map_err(|_| invalid())?;
        if !window.days.contains(&i32::from(start_date.weekday().to_monday_zero_offset())) {
            continue;
        }
        let (close_date, close_time) = match end {
            Some(end) if end > start => (start_date, end),
            Some(end) => (start_date.tomorrow().map_err(|_| invalid())?, end),
            None => (start_date.tomorrow().map_err(|_| invalid())?, Time::midnight()),
        };
        let opens = local_instant(start_date, start, &zone)?;
        let closes = local_instant(close_date, close_time, &zone)?;
        if opens <= instant && instant < closes {
            return Ok(Some(opens.timestamp()));
        }
    }
    Ok(None)
}

pub fn window_open_at_ms(window: &MultiplanBuildWindow, now_ms: i64) -> Result<bool> {
    let now = Timestamp::from_millisecond(now_ms).map_err(|_| invalid())?;
    window_open(window, now)
}

pub async fn run_due_builds<F>(
    store: Arc<store::SqlStore>,
    runner_for: &F,
    scope: &RepositoryScope,
    multiplan_id: &str,
    clock: &(dyn Fn() -> Timestamp + Sync),
) -> Result<DueBuildReport>
where
    F: Fn(&str) -> Result<Arc<dyn FlowNodeRunner>>,
{
    let mut report = DueBuildReport::default();
    let snapshot = store::load_multiplan(&store, multiplan_id)?
        .ok_or(Error::Multiplan { reason: MultiplanRejection::NotFound })?;
    let Some(window) = &snapshot.build_window else {
        return Ok(report);
    };
    if !window_open(window, clock())? {
        return Ok(report);
    }
    let mut slots = BUILD_WINDOW_CONCURRENCY;
    let queue = multiplan::load_queued_builds(&store, multiplan_id).await?;
    for build in queue.iter().filter(|build| build.build_state == MultiplanBuildState::Ready) {
        let current = store::load_multiplan(&store, multiplan_id)?
            .ok_or(Error::Multiplan { reason: MultiplanRejection::NotFound })?;
        let running =
            current.prs.iter().filter(|pr| pr.status == MultiplanPrStatus::InProgress).count();
        if slots == 0 || running >= BUILD_WINDOW_CONCURRENCY {
            break;
        }
        let now = clock();
        let opened =
            current.build_window.as_ref().map(|window| window_opened(window, now)).transpose()?;
        let Some(opened) = opened.flatten() else {
            break;
        };
        let pr = current
            .prs
            .iter()
            .find(|pr| pr.id == build.pr_id)
            .ok_or(Error::Multiplan { reason: MultiplanRejection::PullRequestNotFound })?;
        let started = match due(&store, &current, pr, opened, now).await {
            Ok(Due::Start) => start_unbuilt(&store, runner_for, scope, &current, pr).await,
            Ok(Due::Wait) => Ok(None),
            Ok(Due::Stopped(reason)) => {
                report.stopped.push(DueBuildStop {
                    multiplan_id: multiplan_id.to_owned(),
                    pr_id: pr.id.clone(),
                    title: pr.title.clone(),
                    reason,
                });
                Ok(None)
            }
            Err(error) => Err(error),
        };
        match started {
            Ok(Some(execution)) => {
                if holds_slot(execution.state) {
                    slots -= 1;
                }
                report.started.push(execution);
            }
            Ok(None) => {}
            Err(error) if waits_on_agent_choice(&error) => {
                report.waiting.push(DueBuildWaiting {
                    multiplan_id: multiplan_id.to_owned(),
                    pr_id: build.pr_id.clone(),
                });
            }
            Err(error) => report.failures.push(DueBuildFailure {
                multiplan_id: multiplan_id.to_owned(),
                pr_id: Some(build.pr_id.clone()),
                error,
            }),
        }
    }
    Ok(report)
}

fn holds_slot(state: FlowExecutionState) -> bool {
    match state {
        FlowExecutionState::Running
        | FlowExecutionState::WaitingReview
        | FlowExecutionState::WaitingDelivery
        | FlowExecutionState::WaitingGateRetry
        | FlowExecutionState::Completed => true,
        FlowExecutionState::Interrupted
        | FlowExecutionState::Rejected
        | FlowExecutionState::Stopped
        | FlowExecutionState::NeedsAttention
        | FlowExecutionState::Unavailable => false,
    }
}

fn failed_attempt(state: FlowExecutionState) -> bool {
    matches!(state, FlowExecutionState::Interrupted | FlowExecutionState::Unavailable)
}

async fn due(
    store: &store::SqlStore,
    snapshot: &MultiplanSnapshot,
    pr: &MultiplanPr,
    opened: Timestamp,
    now: Timestamp,
) -> Result<Due> {
    let executions =
        store.list_multiplan_flow_executions(snapshot.multiplan.id.clone(), pr.id.clone()).await?;
    let failed: Vec<&FlowExecution> = executions
        .iter()
        .filter(|execution| {
            failed_attempt(execution.state)
                && execution
                    .package
                    .multiplan_approval
                    .as_ref()
                    .is_some_and(|gate| gate.approved_content_hash == pr.content_hash)
        })
        .collect();
    let Some(latest) = failed.first() else {
        return Ok(Due::Start);
    };
    let ended_at_ms = match last_attempt(store, latest).await? {
        LastAttempt::Going => return Ok(Due::Wait),
        LastAttempt::Cancelled => return Ok(Due::Stopped(DueBuildStopReason::Cancelled)),
        LastAttempt::Failed { ended_at_ms } => ended_at_ms,
    };
    let attempts = failed
        .iter()
        .filter(|execution| execution.created_at_ms >= opened.as_millisecond())
        .count();
    let Some(last) = attempts.checked_sub(1) else {
        return Ok(Due::Start);
    };
    let Some(pause) = RETRY_PAUSES_MS.get(last) else {
        let cause = latest
            .events
            .iter()
            .rev()
            .find(|event| event.state == FlowNodeState::Failed)
            .and_then(|event| event.outcome.clone());
        return Ok(Due::Stopped(DueBuildStopReason::Exhausted { opened, cause }));
    };
    if now.as_millisecond() < ended_at_ms.saturating_add(*pause) {
        Ok(Due::Wait)
    } else {
        Ok(Due::Start)
    }
}

async fn last_attempt(store: &store::SqlStore, execution: &FlowExecution) -> Result<LastAttempt> {
    let run_ids: Vec<String> =
        execution.nodes.iter().flat_map(FlowNodeExecution::run_ids).cloned().collect();
    let mut ended_at_ms = execution.updated_at_ms;
    let (mut cancelled, mut failed) = (false, false);
    for run_id in run_ids {
        let record = match store.get_agent_run(AgentRunId::try_from(run_id)?).await {
            Ok(record) => record,
            Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => continue,
            Err(error) => return Err(error),
        };
        ended_at_ms = ended_at_ms.max(record.run.updated_at_ms);
        match record.run.state {
            RunState::Queued
            | RunState::WaitingForAccount
            | RunState::Preparing
            | RunState::Running
            | RunState::Pausing
            | RunState::Paused
            | RunState::Cancelling => {
                return Ok(LastAttempt::Going);
            }
            RunState::Cancelled if !flow_timed_out(execution, &record) => cancelled = true,
            RunState::Cancelled | RunState::Failed | RunState::RecoveryBlocked => failed = true,
            _ => {}
        }
    }
    Ok(if cancelled && !failed {
        LastAttempt::Cancelled
    } else {
        LastAttempt::Failed { ended_at_ms }
    })
}

fn flow_timed_out(execution: &FlowExecution, record: &store::AgentRunRecord) -> bool {
    execution.state == FlowExecutionState::Unavailable
        && record.ended_at_ms.is_some_and(|ended_at_ms| {
            u128::from(ended_at_ms.abs_diff(record.run.created_at_ms)) >= RUN_WAIT.as_millis()
        })
}

async fn start_unbuilt<F>(
    store: &Arc<store::SqlStore>,
    runner_for: &F,
    scope: &RepositoryScope,
    snapshot: &MultiplanSnapshot,
    pr: &MultiplanPr,
) -> Result<Option<FlowExecution>>
where
    F: Fn(&str) -> Result<Arc<dyn FlowNodeRunner>>,
{
    let multiplan_id = &snapshot.multiplan.id;
    let built =
        || store.has_multiplan_build(multiplan_id.clone(), pr.id.clone(), pr.content_hash.clone());
    if built().await? {
        return Ok(None);
    }
    let admitted = |path: &str| -> Result<Arc<dyn FlowNodeRunner>> {
        let runner = runner_for(path)?;
        runner.admit_repository(path)?;
        Ok(runner)
    };
    let started = multiplan::start_approved_build(
        Arc::clone(store),
        scope,
        admitted,
        multiplan_id,
        &pr.key,
        &pr.repository_id,
        None,
    )
    .await;
    match started {
        Ok(execution) => Ok(Some(execution)),
        Err(
            error @ Error::Multiplan {
                reason: MultiplanRejection::BuildBlocked | MultiplanRejection::StaleRevision,
            },
        ) => {
            if built().await? {
                Ok(None)
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

pub async fn run_all_due_builds<F>(
    store: Arc<store::SqlStore>,
    runner_for: &F,
    scope: &RepositoryScope,
    clock: &(dyn Fn() -> Timestamp + Sync),
) -> Result<DueBuildReport>
where
    F: Fn(&str) -> Result<Arc<dyn FlowNodeRunner>>,
{
    let mut report = DueBuildReport::default();
    for plan in store::list_multiplans(&store)? {
        match run_due_builds(Arc::clone(&store), runner_for, scope, &plan.id, clock).await {
            Ok(mut outcome) => {
                report.started.append(&mut outcome.started);
                report.failures.append(&mut outcome.failures);
                report.stopped.append(&mut outcome.stopped);
                report.waiting.append(&mut outcome.waiting);
            }
            Err(error) => {
                report.failures.push(DueBuildFailure { multiplan_id: plan.id, pr_id: None, error })
            }
        }
    }
    Ok(report)
}
