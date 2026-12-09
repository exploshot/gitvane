use std::collections::{HashMap, HashSet};
use std::path::Path;

use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, RunKind, RunState, validate_agent_run_repository_path,
    validate_repository_id,
};
use shared_types::repository_insights::{
    AgentRunUsage, AgentTypeRunStats, RepositoryAgentRunStats, RepositoryAgentRunStatsOutcome,
};

use crate::agent_runs::{RunServices, path_available};

const AGENT_KINDS: [RunKind; 4] =
    [RunKind::LocalTask, RunKind::Author, RunKind::Reviewer, RunKind::Conflict];
const STATS_PAGE_LIMIT: u32 = store::AGENT_RUN_PAGE_LIMIT;

fn invalid_stats() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn repository_unavailable(error: &Error) -> bool {
    error.is_repository_unavailable()
        || matches!(error, Error::Repo { .. } | Error::WorktreeNotAWorkingTree { .. })
}

fn scope_refusal_or_missing_repository(
    error: Error,
    repository_path: &str,
) -> Result<RepositoryAgentRunStatsOutcome> {
    match git_engine::repository_metadata(repository_path) {
        Err(cause) if cause.is_repository_unavailable() => {
            Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable)
        }
        _ => Err(error),
    }
}

fn add(value: &mut u64, increment: u64) -> Result<()> {
    *value = value.checked_add(increment).ok_or_else(invalid_stats)?;
    Ok(())
}

fn add_reported(value: &mut Option<u64>, increment: Option<u64>) -> Result<()> {
    *value = match (*value, increment) {
        (Some(total), Some(increment)) => {
            Some(total.checked_add(increment).ok_or_else(invalid_stats)?)
        }
        (None, Some(increment)) => Some(increment),
        (previous, None) => previous,
    };
    Ok(())
}

struct StatsAccumulator {
    repository_id: String,
    by_agent_type: [AgentTypeRunStats; AGENT_KINDS.len()],
}

impl StatsAccumulator {
    fn new(repository_id: String) -> Self {
        let by_agent_type = AGENT_KINDS.map(|kind| AgentTypeRunStats {
            kind,
            run_count: 0,
            completed_count: 0,
            failed_count: 0,
            cancelled_count: 0,
            active_count: 0,
            total_duration_ms: 0,
            measured_duration_count: 0,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            cache_creation_input_tokens: None,
            measured_usage_count: 0,
            cost_micros_usd: None,
            measured_cost_count: 0,
        });
        Self { repository_id, by_agent_type }
    }

    fn observe(&mut self, run: AgentRun, usage: Option<AgentRunUsage>) -> Result<()> {
        run.validate()?;
        if run.repository_id != self.repository_id {
            return Err(invalid_stats());
        }
        for stats in &mut self.by_agent_type {
            if stats.kind != run.kind {
                continue;
            }
            add(&mut stats.run_count, 1)?;
            if let Some(usage) = usage {
                if !usage.valid() {
                    return Err(invalid_stats());
                }
                add_reported(&mut stats.input_tokens, usage.input_tokens)?;
                add_reported(&mut stats.output_tokens, usage.output_tokens)?;
                add_reported(&mut stats.cached_input_tokens, usage.cached_input_tokens)?;
                add_reported(
                    &mut stats.cache_creation_input_tokens,
                    usage.cache_creation_input_tokens,
                )?;
                add(&mut stats.measured_usage_count, 1)?;
                if let Some(cost) = usage.cost_micros_usd {
                    add_reported(&mut stats.cost_micros_usd, Some(cost))?;
                    add(&mut stats.measured_cost_count, 1)?;
                }
            }
            match run.state {
                RunState::Completed => add(&mut stats.completed_count, 1)?,
                RunState::Failed => add(&mut stats.failed_count, 1)?,
                RunState::Cancelled => add(&mut stats.cancelled_count, 1)?,
                _ => {
                    add(&mut stats.active_count, 1)?;
                    return Ok(());
                }
            }
            let elapsed =
                run.updated_at_ms.checked_sub(run.created_at_ms).ok_or_else(invalid_stats)?;
            let duration = u64::try_from(elapsed).map_err(|_| invalid_stats())?;
            add(&mut stats.total_duration_ms, duration)?;
            add(&mut stats.measured_duration_count, 1)?;
            return Ok(());
        }
        Err(invalid_stats())
    }

    fn finish(self) -> RepositoryAgentRunStats {
        RepositoryAgentRunStats {
            repository_id: self.repository_id,
            by_agent_type: self
                .by_agent_type
                .into_iter()
                .filter(|stats| stats.run_count > 0)
                .collect(),
        }
    }
}

pub fn aggregate_agent_runs(
    repository_id: String,
    runs: impl IntoIterator<Item = AgentRun>,
) -> Result<RepositoryAgentRunStats> {
    validate_repository_id(&repository_id)?;
    let mut stats = StatsAccumulator::new(repository_id);
    for run in runs {
        stats.observe(run, None)?;
    }
    Ok(stats.finish())
}

pub async fn repository_agent_run_stats(
    services: &RunServices,
    repository_path: String,
    created_since_ms: Option<i64>,
) -> Result<RepositoryAgentRunStatsOutcome> {
    validate_agent_run_repository_path(&repository_path)?;
    match path_available(Path::new(&repository_path)) {
        Ok(true) => {}
        Ok(false) | Err(Error::Repo { .. }) => {
            return Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
        }
        Err(error) => return Err(error),
    }
    let repository_id = match services.admit_path(&repository_path) {
        Ok(repository_id) => repository_id,
        Err(error @ Error::RepositoryNotInSession { .. }) => {
            return scope_refusal_or_missing_repository(error, &repository_path);
        }
        Err(error) if repository_unavailable(&error) => {
            return Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
        }
        Err(error) => return Err(error),
    };
    let mut stats = StatsAccumulator::new(repository_id);
    let reported = match services.store.list_agent_run_usage(stats.repository_id.clone()).await {
        Ok(reported) => reported,
        Err(_) if !matches!(path_available(Path::new(&repository_path)), Ok(true)) => {
            return Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
        }
        Err(error) => return Err(error),
    };
    let usage: HashMap<AgentRunId, AgentRunUsage> = reported.into_iter().collect();
    let mut cursor = None;
    let mut seen = HashSet::new();
    loop {
        let page = match services.list(repository_path.clone(), cursor, STATS_PAGE_LIMIT).await {
            Ok(page) => page,
            Err(error @ Error::RepositoryNotInSession { .. }) => {
                return scope_refusal_or_missing_repository(error, &repository_path);
            }
            Err(error)
                if repository_unavailable(&error)
                    || !matches!(path_available(Path::new(&repository_path)), Ok(true)) =>
            {
                return Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
            }
            Err(error) => return Err(error),
        };
        let (rows, next) = page.into_parts();
        for run in rows {
            if created_since_ms.is_some_and(|since| run.created_at_ms < since) {
                continue;
            }
            let reported = usage.get(&run.run_id).copied();
            stats.observe(run, reported)?;
        }
        let Some(next) = next else {
            break;
        };
        if !seen.insert(next.clone()) {
            return Err(invalid_stats());
        }
        cursor = Some(next);
    }
    if !matches!(path_available(Path::new(&repository_path)), Ok(true)) {
        return Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable);
    }
    match services.admit_path(&repository_path) {
        Ok(current_repository_id) if current_repository_id == stats.repository_id => {
            Ok(RepositoryAgentRunStatsOutcome::Ready(stats.finish()))
        }
        Ok(_) => Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable),
        Err(error @ Error::RepositoryNotInSession { .. }) => {
            scope_refusal_or_missing_repository(error, &repository_path)
        }
        Err(error) if repository_unavailable(&error) => {
            Ok(RepositoryAgentRunStatsOutcome::RepositoryUnavailable)
        }
        Err(error) => Err(error),
    }
}
