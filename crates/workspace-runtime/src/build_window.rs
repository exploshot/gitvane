use std::path::Path;
use std::sync::Arc;

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::flow::FlowExecution;
use shared_types::multiplan::{MultiplanBuildState, MultiplanBuildWindow, MultiplanPrStatus};

use crate::flow_execution::FlowNodeRunner;
use crate::multiplan;
use crate::repository_scope::RepositoryScope;

pub const BUILD_WINDOW_CONCURRENCY: usize = 1;
const CLOCK_SEPARATOR: char = ':';
const CANDIDATE_START_DAYS_BACK: [i64; 2] = [0, 1];

#[derive(Debug)]
pub struct DueBuildFailure {
    pub multiplan_id: String,
    pub pr_id: Option<String>,
    pub error: Error,
}

#[derive(Debug, Default)]
pub struct DueBuildReport {
    pub started: Vec<FlowExecution>,
    pub failures: Vec<DueBuildFailure>,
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
    store::validate_multiplan_build_window(window)?;
    if !window.enabled {
        return Ok(false);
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
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn window_open_at_ms(window: &MultiplanBuildWindow, now_ms: i64) -> Result<bool> {
    let now = Timestamp::from_millisecond(now_ms).map_err(|_| invalid())?;
    window_open(window, now)
}

pub async fn run_due_builds(
    store: Arc<store::SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    scope: &RepositoryScope,
    multiplan_id: &str,
    now: Timestamp,
) -> Result<DueBuildReport> {
    let mut report = DueBuildReport::default();
    let snapshot = store::load_multiplan(&store, multiplan_id)?
        .ok_or(Error::Multiplan { reason: MultiplanRejection::NotFound })?;
    let Some(window) = &snapshot.build_window else {
        return Ok(report);
    };
    if !window_open(window, now)? {
        return Ok(report);
    }
    let running =
        snapshot.prs.iter().filter(|pr| pr.status == MultiplanPrStatus::InProgress).count();
    let mut slots = BUILD_WINDOW_CONCURRENCY.saturating_sub(running);
    let queue = multiplan::load_queued_builds(&store, multiplan_id).await?;
    for build in queue.iter().filter(|build| build.build_state == MultiplanBuildState::Ready) {
        if slots == 0 {
            break;
        }
        let started = start_when_unbuilt(&store, &runner, scope, &snapshot, &build.pr_id).await;
        match started {
            Ok(Some(execution)) => {
                slots -= 1;
                report.started.push(execution);
            }
            Ok(None) => {}
            Err(error) => report.failures.push(DueBuildFailure {
                multiplan_id: multiplan_id.to_owned(),
                pr_id: Some(build.pr_id.clone()),
                error,
            }),
        }
    }
    Ok(report)
}

async fn start_when_unbuilt(
    store: &Arc<store::SqlStore>,
    runner: &Arc<dyn FlowNodeRunner>,
    scope: &RepositoryScope,
    snapshot: &shared_types::multiplan::MultiplanSnapshot,
    pr_id: &str,
) -> Result<Option<FlowExecution>> {
    let multiplan_id = &snapshot.multiplan.id;
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or(Error::Multiplan { reason: MultiplanRejection::PullRequestNotFound })?;
    let executions =
        store.list_multiplan_flow_executions(multiplan_id.clone(), pr.id.clone()).await?;
    let already_built = executions.iter().any(|execution| {
        execution
            .package
            .multiplan_approval
            .as_ref()
            .is_some_and(|gate| gate.approved_content_hash == pr.content_hash)
    });
    if already_built {
        return Ok(None);
    }
    let path = multiplan::repository_path(store, &pr.repository_id).await?;
    scope.require_granted_repository_path(Path::new(&path))?;
    let gate = multiplan::ready_build_gate(store, multiplan_id, &pr.key)?;
    let package = multiplan::ready_build_package(store, &gate, path.clone()).await?;
    let execution = multiplan::start_ready_build(
        Arc::clone(store),
        Arc::clone(runner),
        gate,
        path,
        package.target_branch,
        None,
    )
    .await?;
    Ok(Some(execution))
}

pub async fn run_all_due_builds(
    store: Arc<store::SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    scope: &RepositoryScope,
    now: Timestamp,
) -> Result<DueBuildReport> {
    let mut report = DueBuildReport::default();
    for plan in store::list_multiplans(&store)? {
        match run_due_builds(Arc::clone(&store), Arc::clone(&runner), scope, &plan.id, now).await {
            Ok(mut outcome) => {
                report.started.append(&mut outcome.started);
                report.failures.append(&mut outcome.failures);
            }
            Err(error) => {
                report.failures.push(DueBuildFailure { multiplan_id: plan.id, pr_id: None, error })
            }
        }
    }
    Ok(report)
}
