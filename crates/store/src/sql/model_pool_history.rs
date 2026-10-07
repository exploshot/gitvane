use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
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

use crate::sql::worker::SqlStore;

pub const MODEL_POOL_WINDOW_MS: i64 = 60 * 60 * 1_000;
pub const MODEL_POOL_READ_LIMIT: i64 = 256;
const RUNNING_STATE: &str = "running";
const RUNNER_START_KIND: &str = "runnerStart";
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

#[derive(QueryableByName)]
struct StateRow {
    #[diesel(sql_type = Text)]
    state_json: String,
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct BindingRow {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Text)]
    account_id: String,
    #[diesel(sql_type = Nullable<Text>)]
    model: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    lane: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    vendor: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    version: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    taken_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<BigInt>)]
    released_at_ms: Option<i64>,
    #[diesel(sql_type = Nullable<Text>)]
    limit_kind: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    limit_source: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    reset_kind: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    reset_at_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct WindowRow {
    #[diesel(sql_type = BigInt)]
    lease_count: i64,
    #[diesel(sql_type = BigInt)]
    rate_failures: i64,
    #[diesel(sql_type = BigInt)]
    spend_cap_failures: i64,
    #[diesel(sql_type = BigInt)]
    quota_failures: i64,
    #[diesel(sql_type = BigInt)]
    unknown_failures: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    observed_reset_at_ms: Option<i64>,
}

#[derive(QueryableByName)]
struct CapacityRow {
    #[diesel(sql_type = BigInt)]
    observed_at_ms: i64,
    #[diesel(sql_type = BigInt)]
    eligible_slots: i64,
    #[diesel(sql_type = BigInt)]
    cooling_slots: i64,
}

#[derive(QueryableByName)]
struct TransitionRow {
    #[diesel(sql_type = Text)]
    run_state: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = BigInt)]
    attempt: i64,
}

#[derive(QueryableByName)]
struct RunnerRow {
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = BigInt)]
    attempt: i64,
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
                "rate" => LimitKind::Rate,
                "spend_cap" => LimitKind::SpendCap,
                "quota" => LimitKind::Quota,
                "unknown" => LimitKind::Unknown,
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

fn runner_step(
    connection: &mut diesel::SqliteConnection,
    binding: &ModelPoolBinding,
    after_revision: i64,
) -> Result<Option<RunnerRow>> {
    let Some(taken_at_ms) = binding.taken_at_ms else {
        return Ok(None);
    };
    diesel::sql_query(
        "SELECT revision, attempt FROM agent_run_steps WHERE run_id = ? AND revision > ? AND started_at_ms >= ? AND (? IS NULL OR started_at_ms <= ?) AND run_state = ? AND kind = ? ORDER BY revision ASC LIMIT 1",
    )
    .bind::<Text, _>(binding.run_id.to_hex())
    .bind::<BigInt, _>(after_revision)
    .bind::<BigInt, _>(taken_at_ms)
    .bind::<Nullable<BigInt>, _>(binding.released_at_ms)
    .bind::<Nullable<BigInt>, _>(binding.released_at_ms)
    .bind::<Text, _>(RUNNING_STATE)
    .bind::<Text, _>(RUNNER_START_KIND)
    .get_result(connection)
    .optional()
    .map_err(|_| unavailable())
}

fn limit_outcome(
    connection: &mut diesel::SqliteConnection,
    binding: &ModelPoolBinding,
    runner: Option<&RunnerRow>,
) -> Result<Option<ModelPoolLimitOutcome>> {
    let (Some(released_at_ms), Some(runner)) =
        (binding.released_at_ms.filter(|_| binding.limit_signal.is_some()), runner)
    else {
        return Ok(None);
    };
    let transition: Option<TransitionRow> = diesel::sql_query(
        "SELECT run_state, kind, attempt FROM agent_run_steps WHERE run_id = ? AND revision > ? AND started_at_ms >= ? AND run_state != ? ORDER BY revision ASC LIMIT 1",
    )
    .bind::<Text, _>(binding.run_id.to_hex())
    .bind::<BigInt, _>(runner.revision)
    .bind::<BigInt, _>(released_at_ms)
    .bind::<Text, _>(RUNNING_STATE)
    .get_result(connection)
    .optional()
    .map_err(|_| unavailable())?;
    let Some(transition) = transition else {
        return Ok(None);
    };
    let state: RunState = serde_json::from_value(serde_json::Value::String(transition.run_state))
        .map_err(|_| unavailable())?;
    let kind: RunStepKind = serde_json::from_value(serde_json::Value::String(transition.kind))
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
            let state: Vec<StateRow> = diesel::sql_query(
                "SELECT state_json FROM model_account_pool_state WHERE record_key = 1",
            )
            .load(connection)
            .map_err(|_| unavailable())?;
            if state.len() > 1 {
                return Err(unavailable());
            }
            let known: CountRow = diesel::sql_query("SELECT COUNT(*) AS count FROM agent_runs WHERE run_id = ?")
                .bind::<Text, _>(run_id.to_hex())
                .get_result(connection)
                .map_err(|_| unavailable())?;
            if known.count == 0 {
                return Ok(ModelPoolObservability::Unavailable);
            }
            if known.count != 1 {
                return Err(unavailable());
            }
            let mut bindings = Vec::new();
            let mut last_generation = 0_i64;
            let mut last_runner_revision = 0_i64;
            loop {
                let rows: Vec<BindingRow> = diesel::sql_query(
                    "SELECT run_id, generation, account_id, model, lane, vendor, version, taken_at_ms, released_at_ms, limit_kind, limit_source, reset_kind, reset_at_ms FROM model_pool_bindings WHERE run_id = ? AND generation > ? ORDER BY generation ASC LIMIT ?",
                )
                .bind::<Text, _>(run_id.to_hex())
                .bind::<BigInt, _>(last_generation)
                .bind::<BigInt, _>(MODEL_POOL_READ_LIMIT)
                .load(connection)
                .map_err(|_| unavailable())?;
                let count = rows.len();
                for row in rows {
                    last_generation = row.generation;
                    let mut binding = binding(row)?;
                    let runner = runner_step(connection, &binding, last_runner_revision)?;
                    if let Some(runner) = &runner {
                        last_runner_revision = runner.revision;
                    }
                    binding.limit_outcome = limit_outcome(connection, &binding, runner.as_ref())?;
                    bindings.push(binding);
                }
                if count < MODEL_POOL_READ_LIMIT as usize {
                    break;
                }
            }
            let state = state.into_iter().next().map(|row| serde_json::from_str::<PoolView>(&row.state_json).map_err(|_| unavailable())).transpose()?;
            if state.is_none() && bindings.is_empty() {
                return Ok(ModelPoolObservability::Unavailable);
            }
            let mut account_ids: Vec<AccountId> = state.into_iter().flat_map(|state| state.accounts.into_iter().map(|entry| entry.account.id)).collect();
            for binding in &bindings {
                if !account_ids.contains(&binding.account_id) {
                    account_ids.push(binding.account_id.clone());
                }
            }
            let mut accounts = Vec::with_capacity(account_ids.len());
            for id in account_ids {
                let window: WindowRow = diesel::sql_query(
                    "SELECT COUNT(*) AS lease_count, COALESCE(SUM(limit_kind = 'rate'), 0) AS rate_failures, COALESCE(SUM(limit_kind = 'spend_cap'), 0) AS spend_cap_failures, COALESCE(SUM(limit_kind = 'quota'), 0) AS quota_failures, COALESCE(SUM(limit_kind = 'unknown'), 0) AS unknown_failures, MAX(reset_at_ms) AS observed_reset_at_ms FROM model_pool_bindings WHERE account_id = ? AND taken_at_ms >= ?",
                )
                .bind::<Text, _>(id.as_str())
                .bind::<BigInt, _>(window_start_ms)
                .get_result(connection)
                .map_err(|_| unavailable())?;
                accounts.push(ModelAccountWindow {
                    account_id: id,
                    window_start_ms,
                    lease_count: u32::try_from(window.lease_count).map_err(|_| unavailable())?,
                    rate_failures: u32::try_from(window.rate_failures).map_err(|_| unavailable())?,
                    spend_cap_failures: u32::try_from(window.spend_cap_failures).map_err(|_| unavailable())?,
                    quota_failures: u32::try_from(window.quota_failures).map_err(|_| unavailable())?,
                    unknown_failures: u32::try_from(window.unknown_failures).map_err(|_| unavailable())?,
                    observed_reset_at_ms: window.observed_reset_at_ms,
                });
            }
            let samples: Vec<CapacityRow> = diesel::sql_query(
                "SELECT observed_at_ms, eligible_slots, cooling_slots FROM model_pool_capacity_samples ORDER BY id DESC LIMIT ?",
            )
            .bind::<BigInt, _>(MODEL_POOL_READ_LIMIT)
            .load(connection)
            .map_err(|_| unavailable())?;
            let capacity = samples.into_iter().map(|row| Ok(ModelPoolCapacitySample {
                observed_at_ms: row.observed_at_ms,
                eligible_slots: u32::try_from(row.eligible_slots).map_err(|_| unavailable())?,
                cooling_slots: u32::try_from(row.cooling_slots).map_err(|_| unavailable())?,
            })).collect::<Result<Vec<_>>>()?;
            Ok(ModelPoolObservability::Available { bindings, accounts, capacity })
        }).await
    }
}
