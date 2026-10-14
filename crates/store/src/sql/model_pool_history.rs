use std::collections::HashMap;

use diesel::dsl::{case_when, count, count_star, max, min};
use diesel::prelude::*;
use serde::Deserialize;
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{AgentRunId, RunState, RunStepKind};
use shared_types::agent_tooling::{
    LimitKind, LimitSignal, ModelLane, PositiveTimestamp, ResetTime,
};
use shared_types::model_pool_history::{
    ModelAccountWindow, ModelPoolBinding, ModelPoolCapacitySample, ModelPoolLimitOutcome,
    ModelPoolObservability,
};

use crate::sql::schema::{
    agent_run_steps, agent_runs, model_account_pool_state, model_pool_bindings,
    model_pool_capacity_samples,
};
use crate::sql::worker::SqlStore;

pub const MODEL_POOL_WINDOW_MS: i64 = 60 * 60 * 1_000;
pub const MODEL_POOL_READ_LIMIT: i64 = 256;
const RUNNING_STATE: &str = "running";
const RUNNER_START_KIND: &str = "runnerStart";
const RATE_LIMIT_KIND: &str = "rate";
const SPEND_CAP_LIMIT_KIND: &str = "spend_cap";
const QUOTA_LIMIT_KIND: &str = "quota";
const UNKNOWN_LIMIT_KIND: &str = "unknown";
const NEXT_ATTEMPT_INCREMENT: i64 = 1;

#[derive(Deserialize)]
struct PoolView {
    accounts: Vec<PoolAccountView>,
}

#[derive(Deserialize)]
struct PoolAccountView {
    account: PoolAccountIdView,
}

#[derive(Deserialize)]
struct PoolAccountIdView {
    id: AccountId,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = model_pool_bindings)]
struct BindingRow {
    run_id: String,
    generation: i64,
    account_id: String,
    model: Option<String>,
    lane: Option<String>,
    vendor: Option<String>,
    version: Option<String>,
    taken_at_ms: Option<i64>,
    released_at_ms: Option<i64>,
    limit_kind: Option<String>,
    limit_source: Option<String>,
    reset_kind: Option<String>,
    reset_at_ms: Option<i64>,
}

#[derive(Clone, Copy, Default)]
struct WindowRow {
    lease_count: i64,
    rate_failures: i64,
    spend_cap_failures: i64,
    quota_failures: i64,
    unknown_failures: i64,
    observed_reset_at_ms: Option<i64>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = model_pool_capacity_samples)]
struct CapacityRow {
    observed_at_ms: i64,
    eligible_slots: i64,
    cooling_slots: i64,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = agent_run_steps)]
struct StepRow {
    revision: i64,
    run_state: String,
    kind: String,
    attempt: i64,
    started_at_ms: i64,
}

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn binding(row: BindingRow) -> Result<ModelPoolBinding> {
    let lane = row
        .lane
        .map(|lane| match lane.as_str() {
            "subscription_cli" => Ok(ModelLane::SubscriptionCli),
            "api_key" => Ok(ModelLane::ApiKey),
            "local_inference" => Ok(ModelLane::LocalInference),
            _ => Err(unavailable()),
        })
        .transpose()?;
    let limit_signal = match (row.limit_kind, row.limit_source, row.reset_kind, row.reset_at_ms) {
        (None, None, None, None) => None,
        (Some(kind), Some(source), Some(reset), at_ms) => {
            let kind = match kind.as_str() {
                RATE_LIMIT_KIND => LimitKind::Rate,
                SPEND_CAP_LIMIT_KIND => LimitKind::SpendCap,
                QUOTA_LIMIT_KIND => LimitKind::Quota,
                UNKNOWN_LIMIT_KIND => LimitKind::Unknown,
                _ => return Err(unavailable()),
            };
            let reset = match (reset.as_str(), at_ms) {
                ("stated", Some(at_ms)) => ResetTime::Stated {
                    at_ms: PositiveTimestamp::new(at_ms).map_err(|_| unavailable())?,
                },
                ("estimated", Some(at_ms)) => ResetTime::Estimated {
                    at_ms: PositiveTimestamp::new(at_ms).map_err(|_| unavailable())?,
                },
                ("absent", None) => ResetTime::Absent,
                _ => return Err(unavailable()),
            };
            Some(LimitSignal::new(kind, reset, source).map_err(|_| unavailable())?)
        }
        _ => return Err(unavailable()),
    };
    Ok(ModelPoolBinding {
        run_id: AgentRunId::try_from(row.run_id).map_err(|_| unavailable())?,
        account_id: AccountId::try_from(row.account_id).map_err(|_| unavailable())?,
        generation: u64::try_from(row.generation).map_err(|_| unavailable())?,
        lane,
        vendor: row.vendor,
        model: row.model,
        version: row.version,
        taken_at_ms: row.taken_at_ms,
        released_at_ms: row.released_at_ms,
        limit_signal,
        limit_outcome: None,
    })
}

fn outcome_steps(
    connection: &mut diesel::SqliteConnection,
    after_revision: i64,
    run_id: AgentRunId,
    earliest_taken_at_ms: i64,
    earliest_released_at_ms: i64,
    latest_released_at_ms: i64,
) -> Result<Vec<StepRow>> {
    let run_id = run_id.to_hex();
    let first_transition: Option<i64> = agent_run_steps::table
        .filter(agent_run_steps::run_id.eq(&run_id))
        .filter(agent_run_steps::run_state.ne(RUNNING_STATE))
        .filter(agent_run_steps::started_at_ms.ge(latest_released_at_ms))
        .select(min(agent_run_steps::revision))
        .first(connection)
        .map_err(|_| unavailable())?;
    let cutoff = match first_transition {
        Some(revision) => revision,
        None => {
            let last_revision: Option<i64> = agent_run_steps::table
                .filter(agent_run_steps::run_id.eq(&run_id))
                .select(max(agent_run_steps::revision))
                .first(connection)
                .map_err(|_| unavailable())?;
            let Some(revision) = last_revision else { return Ok(Vec::new()) };
            revision
        }
    };
    agent_run_steps::table
        .filter(agent_run_steps::run_id.eq(run_id))
        .filter(agent_run_steps::revision.gt(after_revision))
        .filter(
            agent_run_steps::run_state
                .eq(RUNNING_STATE)
                .and(agent_run_steps::kind.eq(RUNNER_START_KIND))
                .and(agent_run_steps::started_at_ms.ge(earliest_taken_at_ms))
                .and(agent_run_steps::started_at_ms.le(latest_released_at_ms))
                .or(agent_run_steps::run_state
                    .ne(RUNNING_STATE)
                    .and(agent_run_steps::started_at_ms.ge(earliest_released_at_ms))
                    .and(agent_run_steps::revision.le(cutoff))),
        )
        .order(agent_run_steps::revision.asc())
        .select(StepRow::as_select())
        .load(connection)
        .map_err(|_| unavailable())
}

fn limit_outcome(
    binding: &ModelPoolBinding,
    runner: Option<&StepRow>,
    steps: &[StepRow],
) -> Result<Option<ModelPoolLimitOutcome>> {
    let (Some(released_at_ms), Some(runner)) =
        (binding.released_at_ms.filter(|_| binding.limit_signal.is_some()), runner)
    else {
        return Ok(None);
    };
    let Some(transition) = steps.iter().find(|step| {
        step.revision > runner.revision
            && step.started_at_ms >= released_at_ms
            && step.run_state != RUNNING_STATE
    }) else {
        return Ok(None);
    };
    let state: RunState =
        serde_json::from_value(serde_json::Value::String(transition.run_state.clone()))
            .map_err(|_| unavailable())?;
    let kind: RunStepKind =
        serde_json::from_value(serde_json::Value::String(transition.kind.clone()))
            .map_err(|_| unavailable())?;
    Ok(match (state, kind) {
        (RunState::Queued, RunStepKind::Reconcile)
            if runner.attempt.checked_add(NEXT_ATTEMPT_INCREMENT) == Some(transition.attempt) =>
        {
            Some(ModelPoolLimitOutcome::Requeued)
        }
        (RunState::WaitingForAccount, RunStepKind::Reconcile)
            if runner.attempt == transition.attempt =>
        {
            Some(ModelPoolLimitOutcome::WaitingForAccount)
        }
        _ => None,
    })
}

impl SqlStore {
    pub async fn get_model_pool_observability(
        &self,
        run_id: AgentRunId,
        now_ms: i64,
    ) -> Result<ModelPoolObservability> {
        let window_start_ms = now_ms.checked_sub(MODEL_POOL_WINDOW_MS).ok_or_else(unavailable)?;
        self.call(move |connection| {
            let state: Vec<String> = model_account_pool_state::table
                .filter(
                    model_account_pool_state::record_key
                        .eq(crate::sql::model_account_pool::RECORD_KEY),
                )
                .select(model_account_pool_state::state_json)
                .load(connection)
                .map_err(|_| unavailable())?;
            if state.len() > 1 {
                return Err(unavailable());
            }
            let known = agent_runs::table
                .filter(agent_runs::run_id.eq(run_id.to_hex()))
                .count()
                .get_result::<i64>(connection)
                .map_err(|_| unavailable())?;
            if known == 0 {
                return Ok(ModelPoolObservability::Unavailable);
            }
            if known != 1 {
                return Err(unavailable());
            }
            let mut bindings = Vec::new();
            let mut last_generation = 0_i64;
            let mut last_runner_revision = 0_i64;
            loop {
                let rows: Vec<BindingRow> = model_pool_bindings::table
                    .filter(model_pool_bindings::run_id.eq(run_id.to_hex()))
                    .filter(model_pool_bindings::generation.gt(last_generation))
                    .order(model_pool_bindings::generation.asc())
                    .limit(MODEL_POOL_READ_LIMIT)
                    .select(BindingRow::as_select())
                    .load(connection)
                    .map_err(|_| unavailable())?;
                let count = rows.len();
                let mut page = rows.into_iter().map(binding).collect::<Result<Vec<_>>>()?;
                let timed_limits: Vec<(i64, i64)> = page
                    .iter()
                    .filter_map(|binding| {
                        binding
                            .limit_signal
                            .as_ref()
                            .and_then(|_| binding.taken_at_ms.zip(binding.released_at_ms))
                    })
                    .collect();
                if let Some(&(first_taken_at_ms, first_released_at_ms)) = timed_limits.first() {
                    let (earliest_taken_at_ms, earliest_released_at_ms, latest_released_at_ms) =
                        timed_limits.iter().copied().fold(
                            (first_taken_at_ms, first_released_at_ms, first_released_at_ms),
                            |(earliest_taken, earliest_released, latest_released),
                             (taken, released)| {
                                (
                                    earliest_taken.min(taken),
                                    earliest_released.min(released),
                                    latest_released.max(released),
                                )
                            },
                        );
                    let steps = outcome_steps(
                        connection,
                        last_runner_revision,
                        run_id,
                        earliest_taken_at_ms,
                        earliest_released_at_ms,
                        latest_released_at_ms,
                    )?;
                    for binding in &mut page {
                        if binding.limit_signal.is_none() {
                            continue;
                        }
                        let Some(taken_at_ms) = binding.taken_at_ms else {
                            continue;
                        };
                        let Some(released_at_ms) = binding.released_at_ms else {
                            continue;
                        };
                        let runner = steps.iter().find(|step| {
                            step.revision > last_runner_revision
                                && step.run_state == RUNNING_STATE
                                && step.kind == RUNNER_START_KIND
                                && step.started_at_ms >= taken_at_ms
                                && step.started_at_ms <= released_at_ms
                        });
                        if let Some(runner) = runner {
                            last_runner_revision = runner.revision;
                        }
                        binding.limit_outcome = limit_outcome(binding, runner, &steps)?;
                    }
                }
                if let Some(last) = page.last() {
                    last_generation = i64::try_from(last.generation).map_err(|_| unavailable())?;
                }
                bindings.extend(page);
                if count < MODEL_POOL_READ_LIMIT as usize {
                    break;
                }
            }
            let state = state
                .into_iter()
                .next()
                .map(|json| serde_json::from_str::<PoolView>(&json).map_err(|_| unavailable()))
                .transpose()?;
            if state.is_none() && bindings.is_empty() {
                return Ok(ModelPoolObservability::Unavailable);
            }
            let mut account_ids: Vec<AccountId> = state
                .into_iter()
                .flat_map(|state| state.accounts.into_iter().map(|entry| entry.account.id))
                .collect();
            for binding in &bindings {
                if !account_ids.contains(&binding.account_id) {
                    account_ids.push(binding.account_id.clone());
                }
            }
            let mut accounts = Vec::with_capacity(account_ids.len());
            let account_keys: Vec<String> =
                account_ids.iter().map(|id| id.as_str().to_owned()).collect();
            let mut windows = HashMap::new();
            for account_chunk in account_keys.chunks(MODEL_POOL_READ_LIMIT as usize) {
                let window_rows: Vec<(String, i64, i64, i64, i64, i64, Option<i64>)> =
                    model_pool_bindings::table
                        .filter(model_pool_bindings::account_id.eq_any(account_chunk))
                        .filter(model_pool_bindings::taken_at_ms.ge(window_start_ms))
                        .group_by(model_pool_bindings::account_id)
                        .select((
                            model_pool_bindings::account_id,
                            count_star(),
                            count(
                                case_when(
                                    model_pool_bindings::limit_kind.eq(RATE_LIMIT_KIND),
                                    Some(1_i64),
                                )
                                .otherwise(None::<i64>),
                            ),
                            count(
                                case_when(
                                    model_pool_bindings::limit_kind.eq(SPEND_CAP_LIMIT_KIND),
                                    Some(1_i64),
                                )
                                .otherwise(None::<i64>),
                            ),
                            count(
                                case_when(
                                    model_pool_bindings::limit_kind.eq(QUOTA_LIMIT_KIND),
                                    Some(1_i64),
                                )
                                .otherwise(None::<i64>),
                            ),
                            count(
                                case_when(
                                    model_pool_bindings::limit_kind.eq(UNKNOWN_LIMIT_KIND),
                                    Some(1_i64),
                                )
                                .otherwise(None::<i64>),
                            ),
                            max(model_pool_bindings::reset_at_ms),
                        ))
                        .load(connection)
                        .map_err(|_| unavailable())?;
                for (id, lease_count, rate, spend_cap, quota, unknown, reset) in window_rows {
                    windows.insert(
                        id,
                        WindowRow {
                            lease_count,
                            rate_failures: rate,
                            spend_cap_failures: spend_cap,
                            quota_failures: quota,
                            unknown_failures: unknown,
                            observed_reset_at_ms: reset,
                        },
                    );
                }
            }
            for id in account_ids {
                let window = match windows.get(id.as_str()) {
                    Some(window) => *window,
                    None => WindowRow::default(),
                };
                accounts.push(ModelAccountWindow {
                    account_id: id,
                    window_start_ms,
                    lease_count: u32::try_from(window.lease_count).map_err(|_| unavailable())?,
                    rate_failures: u32::try_from(window.rate_failures)
                        .map_err(|_| unavailable())?,
                    spend_cap_failures: u32::try_from(window.spend_cap_failures)
                        .map_err(|_| unavailable())?,
                    quota_failures: u32::try_from(window.quota_failures)
                        .map_err(|_| unavailable())?,
                    unknown_failures: u32::try_from(window.unknown_failures)
                        .map_err(|_| unavailable())?,
                    observed_reset_at_ms: window.observed_reset_at_ms,
                });
            }
            let samples: Vec<CapacityRow> = model_pool_capacity_samples::table
                .order(model_pool_capacity_samples::id.desc())
                .limit(MODEL_POOL_READ_LIMIT)
                .select(CapacityRow::as_select())
                .load(connection)
                .map_err(|_| unavailable())?;
            let capacity = samples
                .into_iter()
                .map(|row| {
                    Ok(ModelPoolCapacitySample {
                        observed_at_ms: row.observed_at_ms,
                        eligible_slots: u32::try_from(row.eligible_slots)
                            .map_err(|_| unavailable())?,
                        cooling_slots: u32::try_from(row.cooling_slots)
                            .map_err(|_| unavailable())?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(ModelPoolObservability::Available { bindings, accounts, capacity })
        })
        .await
    }
}
