use std::collections::{HashMap, HashSet};
use std::path::Path;

use shared_errors::{AgentRunError, Error, Result};
use shared_types::AgentCli;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, RunKind, RunState, validate_agent_run_repository_path,
};
use shared_types::repository_insights::{
    AgentRunUsage, AgentToolRunStats, AgentTypeRunStats, RepositoryAgentRunStats,
    RepositoryAgentRunStatsOutcome,
};
use store::{AgentRunTool, StoredAgentRunDelivery};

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

pub fn merge_agent_type_stats<'a>(
    rows: impl IntoIterator<Item = &'a AgentTypeRunStats>,
) -> Result<Vec<AgentTypeRunStats>> {
    let mut merged: Vec<AgentTypeRunStats> = Vec::new();
    for row in rows {
        let Some(total) = merged.iter_mut().find(|total| total.kind == row.kind) else {
            merged.push(row.clone());
            continue;
        };
        add(&mut total.run_count, row.run_count)?;
        add(&mut total.completed_count, row.completed_count)?;
        add(&mut total.failed_count, row.failed_count)?;
        add(&mut total.cancelled_count, row.cancelled_count)?;
        add(&mut total.active_count, row.active_count)?;
        add(&mut total.total_duration_ms, row.total_duration_ms)?;
        add(&mut total.measured_duration_count, row.measured_duration_count)?;
        add_reported(&mut total.input_tokens, row.input_tokens)?;
        add_reported(&mut total.output_tokens, row.output_tokens)?;
        add_reported(&mut total.cached_input_tokens, row.cached_input_tokens)?;
        add_reported(&mut total.cache_creation_input_tokens, row.cache_creation_input_tokens)?;
        add(&mut total.measured_usage_count, row.measured_usage_count)?;
        add_reported(&mut total.cost_micros_usd, row.cost_micros_usd)?;
        add(&mut total.measured_cost_count, row.measured_cost_count)?;
        add(&mut total.subscription_run_count, row.subscription_run_count)?;
    }
    Ok(merged)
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

const fn subscription_provider(cli: AgentCli) -> &'static str {
    match cli {
        AgentCli::Codex => "openai",
        AgentCli::ClaudeCode => "anthropic",
        AgentCli::Antigravity => "google",
    }
}

fn elapsed_ms(run: &AgentRun) -> Result<u64> {
    let elapsed = run.updated_at_ms.checked_sub(run.created_at_ms).ok_or_else(invalid_stats)?;
    u64::try_from(elapsed).map_err(|_| invalid_stats())
}

pub fn counted_state(state: RunState, delivered: bool) -> RunState {
    match state {
        RunState::Cancelled if delivered => RunState::Completed,
        state => state,
    }
}

pub(crate) fn tally(
    rows: &mut Vec<AgentToolRunStats>,
    tool: AgentRunTool,
    run: &AgentRun,
    delivery: Option<&StoredAgentRunDelivery>,
) -> Result<()> {
    let AgentRunTool { cli: agent, provider, .. } = tool;
    let known = rows.iter().position(|row| row.agent == agent && row.provider == provider);
    let index = match known {
        Some(index) => index,
        None => {
            rows.push(AgentToolRunStats { agent, provider, ..AgentToolRunStats::default() });
            rows.len() - 1
        }
    };
    let row = &mut rows[index];
    add(&mut row.run_count, 1)?;
    let state = counted_state(run.state, delivery.is_some());
    if matches!(state, RunState::Completed | RunState::Failed | RunState::Cancelled) {
        add(&mut row.finished_count, 1)?;
        add(&mut row.completed_count, u64::from(state == RunState::Completed))?;
        add(&mut row.total_duration_ms, elapsed_ms(run)?)?;
    }
    if let Some(delivery) = delivery {
        let merge = delivery.merge();
        let edited = merge.and_then(|merge| merge.edited);
        add(&mut row.delivered_count, 1)?;
        add(&mut row.merged_count, u64::from(merge.is_some()))?;
        add(&mut row.edited_count, u64::from(edited == Some(true)))?;
        add(&mut row.edit_known_count, u64::from(edited.is_some()))?;
    }
    Ok(())
}

async fn runs_by_agent(
    store: &store::SqlStore,
    repository_id: &str,
    runs: &[AgentRun],
    kinds: &mut [AgentTypeRunStats],
) -> Result<Vec<AgentToolRunStats>> {
    let mut tools = store.list_agent_run_tools(repository_id.to_owned()).await?;
    let deliveries = store.list_agent_run_deliveries(repository_id.to_owned()).await?;
    let deliveries: HashMap<&str, &StoredAgentRunDelivery> =
        deliveries.iter().map(|delivery| (delivery.run_id.as_str(), delivery)).collect();
    let mut rows = Vec::new();
    for run in runs {
        let delivery = deliveries.get(run.run_id.to_hex().as_str()).copied();
        if counted_state(run.state, delivery.is_some()) != run.state {
            for kind in kinds.iter_mut().filter(|stats| stats.kind == run.kind) {
                kind.cancelled_count =
                    kind.cancelled_count.checked_sub(1).ok_or_else(invalid_stats)?;
                add(&mut kind.completed_count, 1)?;
            }
        }
        let Some(mut tool) = tools.remove(&run.run_id) else {
            continue;
        };
        if tool.subscription {
            for kind in kinds.iter_mut().filter(|stats| stats.kind == run.kind) {
                add(&mut kind.subscription_run_count, 1)?;
            }
        }
        let implied = tool.cli.map(|cli| subscription_provider(cli).to_owned());
        tool.provider = tool.provider.or(implied);
        tally(&mut rows, tool, run, delivery)?;
    }
    rows.sort_by(|left, right| {
        (right.run_count, &left.provider).cmp(&(left.run_count, &right.provider))
    });
    Ok(rows)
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
            subscription_run_count: 0,
        });
        Self { repository_id, by_agent_type }
    }

    fn observe(&mut self, run: &AgentRun, usage: Option<AgentRunUsage>) -> Result<()> {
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
            add(&mut stats.total_duration_ms, elapsed_ms(run)?)?;
            add(&mut stats.measured_duration_count, 1)?;
            return Ok(());
        }
        Err(invalid_stats())
    }

    fn finish(self, by_agent: Vec<AgentToolRunStats>) -> RepositoryAgentRunStats {
        RepositoryAgentRunStats {
            repository_id: self.repository_id,
            by_agent_type: self
                .by_agent_type
                .into_iter()
                .filter(|stats| stats.run_count > 0)
                .collect(),
            by_agent,
        }
    }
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
    let mut runs = Vec::new();
    let mut cursor = None;
    let mut seen = HashSet::new();
    loop {
        let page = match services
            .list_since(repository_path.clone(), created_since_ms, cursor, STATS_PAGE_LIMIT)
            .await
        {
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
        for run in &rows {
            stats.observe(run, usage.get(&run.run_id).copied())?;
        }
        runs.extend(rows);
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
            let by_agent = runs_by_agent(
                &services.store,
                &stats.repository_id,
                &runs,
                &mut stats.by_agent_type,
            )
            .await?;
            Ok(RepositoryAgentRunStatsOutcome::Ready(stats.finish(by_agent)))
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
