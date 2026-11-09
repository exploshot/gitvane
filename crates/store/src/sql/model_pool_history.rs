use std::collections::HashMap;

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

use crate::agent_records::{StoredAgentRunStep, StoredModelPoolBinding};
use crate::engine::{
    AGENT_RUN_STEPS, AGENT_RUN_STEPS_BY_RUN, AGENT_RUNS, MODEL_ACCOUNT_POOL_STATE,
    MODEL_POOL_BINDINGS, MODEL_POOL_BINDINGS_BY_ACCOUNT, RecordKey, Snapshot,
};
use crate::sql::model_account_pool::{binding_key, capacity_samples, run_bindings, singleton_key};
use crate::sql::worker::SqlStore;

pub const MODEL_POOL_WINDOW_MS: i64 = 60 * 60 * 1_000;
pub const MODEL_POOL_READ_LIMIT: usize = 256;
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

#[derive(Clone, Copy, Default)]
struct WindowRow {
    lease_count: i64,
    rate_failures: i64,
    spend_cap_failures: i64,
    quota_failures: i64,
    unknown_failures: i64,
    observed_reset_at_ms: Option<i64>,
}

pub(crate) type StepRow = StoredAgentRunStep;

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn binding(row: StoredModelPoolBinding) -> Result<ModelPoolBinding> {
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

fn run_steps(snapshot: &Snapshot, run_id: &str) -> Result<Vec<StepRow>> {
    let mut steps = Vec::new();
    for (_, record) in
        snapshot.scan_prefix(&AGENT_RUN_STEPS_BY_RUN, &RecordKey::new().text(run_id))?
    {
        let key = RecordKey::new().u64(record.value);
        steps.push(snapshot.get(&AGENT_RUN_STEPS, &key)?.ok_or_else(unavailable)?.value);
    }
    steps.sort_by_key(|step| step.revision);
    Ok(steps)
}

fn outcome_steps(
    snapshot: &Snapshot,
    after_revision: i64,
    run_id: &str,
    earliest_taken_at_ms: i64,
    earliest_released_at_ms: i64,
    latest_released_at_ms: i64,
) -> Result<Vec<StepRow>> {
    let steps = run_steps(snapshot, run_id)?;
    let first_transition = steps
        .iter()
        .filter(|step| {
            step.run_state != RUNNING_STATE && step.started_at_ms >= latest_released_at_ms
        })
        .map(|step| step.revision)
        .min();
    let last_revision = steps.iter().map(|step| step.revision).max();
    let Some(cutoff) = first_transition.or(last_revision) else {
        return Ok(Vec::new());
    };
    Ok(steps
        .into_iter()
        .filter(|step| step.revision > after_revision)
        .filter(|step| {
            step.run_state == RUNNING_STATE
                && step.kind == RUNNER_START_KIND
                && step.started_at_ms >= earliest_taken_at_ms
                && step.started_at_ms <= latest_released_at_ms
                || step.run_state != RUNNING_STATE
                    && step.started_at_ms >= earliest_released_at_ms
                    && step.revision <= cutoff
        })
        .collect())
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

fn window_start_from(now_ms: i64) -> Result<i64> {
    now_ms.checked_sub(MODEL_POOL_WINDOW_MS).ok_or_else(unavailable)
}

fn account_windows(
    snapshot: &Snapshot,
    account_ids: &[AccountId],
    window_start_ms: i64,
) -> Result<HashMap<String, WindowRow>> {
    let mut windows = HashMap::new();
    for id in account_ids {
        let prefix = RecordKey::new().text(id.as_str());
        let from = RecordKey::new().text(id.as_str()).i64(window_start_ms);
        let mut window = WindowRow::default();
        let mut present = false;
        for (_, entry) in snapshot.scan_prefix_from(
            &MODEL_POOL_BINDINGS_BY_ACCOUNT,
            &prefix,
            &from,
            usize::MAX,
        )? {
            let (run_id, generation) = entry.value;
            let stored = snapshot
                .get(&MODEL_POOL_BINDINGS, &binding_key(&run_id, generation))?
                .ok_or_else(unavailable)?
                .value;
            present = true;
            window.lease_count = window.lease_count.checked_add(1).ok_or_else(unavailable)?;
            let counter = match stored.limit_kind.as_deref() {
                Some(RATE_LIMIT_KIND) => Some(&mut window.rate_failures),
                Some(SPEND_CAP_LIMIT_KIND) => Some(&mut window.spend_cap_failures),
                Some(QUOTA_LIMIT_KIND) => Some(&mut window.quota_failures),
                Some(UNKNOWN_LIMIT_KIND) => Some(&mut window.unknown_failures),
                _ => None,
            };
            if let Some(counter) = counter {
                *counter = counter.checked_add(1).ok_or_else(unavailable)?;
            }
            window.observed_reset_at_ms = window.observed_reset_at_ms.max(stored.reset_at_ms);
        }
        if present {
            windows.insert(id.as_str().to_owned(), window);
        }
    }
    Ok(windows)
}

fn read_observability(
    snapshot: &Snapshot,
    run_id: AgentRunId,
    window_start_ms: i64,
) -> Result<ModelPoolObservability> {
    let run_key = run_id.to_hex();
    if snapshot.get(&AGENT_RUNS, &RecordKey::new().text(&run_key))?.is_none() {
        return Ok(ModelPoolObservability::Unavailable);
    }
    let state = snapshot.get(&MODEL_ACCOUNT_POOL_STATE, &singleton_key())?;
    let mut bindings = Vec::new();
    let mut last_runner_revision = 0_i64;
    for stored in run_bindings(snapshot, &run_key)? {
        let mut page = vec![binding(stored.value)?];
        let timed = page.iter().find_map(|binding| {
            binding
                .limit_signal
                .as_ref()
                .and_then(|_| binding.taken_at_ms.zip(binding.released_at_ms))
        });
        if let Some((taken_at_ms, released_at_ms)) = timed {
            let steps = outcome_steps(
                snapshot,
                last_runner_revision,
                &run_key,
                taken_at_ms,
                released_at_ms,
                released_at_ms,
            )?;
            for binding in &mut page {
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
        bindings.extend(page);
    }
    let state = state
        .map(|record| {
            serde_json::from_str::<PoolView>(&record.value.state_json).map_err(|_| unavailable())
        })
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
    let windows = account_windows(snapshot, &account_ids, window_start_ms)?;
    let mut accounts = Vec::with_capacity(account_ids.len());
    for id in account_ids {
        let window = match windows.get(id.as_str()) {
            Some(window) => *window,
            None => WindowRow::default(),
        };
        accounts.push(ModelAccountWindow {
            account_id: id,
            window_start_ms,
            lease_count: u32::try_from(window.lease_count).map_err(|_| unavailable())?,
            rate_failures: u32::try_from(window.rate_failures).map_err(|_| unavailable())?,
            spend_cap_failures: u32::try_from(window.spend_cap_failures)
                .map_err(|_| unavailable())?,
            quota_failures: u32::try_from(window.quota_failures).map_err(|_| unavailable())?,
            unknown_failures: u32::try_from(window.unknown_failures).map_err(|_| unavailable())?,
            observed_reset_at_ms: window.observed_reset_at_ms,
        });
    }
    let mut samples = capacity_samples(snapshot)?;
    samples.reverse();
    samples.truncate(MODEL_POOL_READ_LIMIT);
    let capacity = samples
        .into_iter()
        .map(|(_, record)| {
            Ok(ModelPoolCapacitySample {
                observed_at_ms: record.value.observed_at_ms,
                eligible_slots: u32::try_from(record.value.eligible_slots)
                    .map_err(|_| unavailable())?,
                cooling_slots: u32::try_from(record.value.cooling_slots)
                    .map_err(|_| unavailable())?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ModelPoolObservability::Available { bindings, accounts, capacity })
}

impl SqlStore {
    pub async fn get_model_pool_observability(
        &self,
        run_id: AgentRunId,
        now_ms: i64,
    ) -> Result<ModelPoolObservability> {
        let window_start_ms = window_start_from(now_ms)?;
        let durable = self.durable_handle();
        self.read(move |_| read_observability(&durable.snapshot()?, run_id, window_start_ms)).await
    }
}
