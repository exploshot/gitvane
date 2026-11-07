use std::collections::HashMap;

use diesel::prelude::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use shared_errors::{AccountRegistryRejection as Rejection, AgentRunError, Error, Result};
use shared_types::account_registry::{
    AccountId, AccountProfile, AccountRegistry, AccountSelection, RepositoryAccountOverride,
    ToolAccountSelection,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::ModelLane;
use shared_types::agent_tooling::{LimitKind, LimitSignal, ModelField, ResetTime};

use crate::account_registry;
use crate::sql::agent_history::AGENT_RETENTION_BATCH_MAX;
use crate::sql::error::{map_backend_error, sql_failure, write_transaction};
use crate::sql::pool_history_retention;
use crate::sql::schema::{
    durable_account_registry, model_account_pool_state, model_pool_bindings,
    model_pool_capacity_samples,
};
use crate::sql::tables::{DURABLE_ACCOUNT_REGISTRY_TABLE, MODEL_POOL_CAPACITY_SAMPLES_TABLE};
use crate::sql::worker::{SqlStore, payload_bytes_of};

pub(crate) const RECORD_KEY: i32 = 1;
const MAX_STATE_BYTES: usize = 1_048_576;
const MODEL_ACCOUNT_POOL_TABLE: &str = "model_account_pool_state";
const MODEL_ACCOUNT_POOL_OPERATION: &str = "model_account_pool";
const REGISTRY_KEY: &str = "current";
const REGISTRY_ENCODING_VERSION: u8 = 1;
const FIELD_ACCOUNTS: &str = "accounts";
const REGISTRY_MUTATION_OPERATION: &str = "model_account_registry_mutation";
const CAPACITY_TRIM_OPERATION: &str = "model_pool_capacity_trim";
const CAPACITY_TRIM_BATCHES_PER_WRITE: u32 =
    MAX_POOL_CAPACITY_SAMPLE_LIMIT / AGENT_RETENTION_BATCH_MAX;
const REGISTRY_RECHECK_LIMIT: usize = 3;
const REGISTRY_CHANGED_DURING_COMPARE: &str = "account registry changed during pool compare";
pub const DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT: u32 = 1_000;
pub const MAX_POOL_CAPACITY_SAMPLE_LIMIT: u32 = 10_000;
pub const MAX_POOL_BINDINGS_PER_RUN: u32 = 1_024;

#[derive(Clone)]
pub struct ModelPoolBindingLane {
    pub lane: ModelLane,
    pub vendor: String,
    pub model: String,
    pub version: String,
}

pub struct PoolTransitionContext {
    pub observed_at_ms: i64,
    pub model: Option<String>,
    pub signal: Option<LimitSignal>,
    pub max_capacity_samples: u32,
}

#[derive(Debug)]
pub enum AccountRegistryMutation {
    Add(AccountProfile),
    Remove(AccountId),
    Reorder(Vec<AccountId>),
    SetEnabled { account: AccountId, enabled: bool },
    SetConcurrency { account: AccountId, concurrency_cap: usize },
    Rename { account: AccountId, label: String },
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = model_account_pool_state)]
struct PoolStateRow {
    state_json: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = durable_account_registry)]
struct RegistryRow {
    record_key: String,
    payload: Vec<u8>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = model_pool_bindings)]
struct LaneRow {
    lane: Option<String>,
    vendor: Option<String>,
    model: Option<String>,
    version: Option<String>,
}

#[derive(Deserialize, PartialEq, Eq)]
struct PoolLeaseGuard {
    account_id: AccountId,
    generation: u64,
}

#[derive(Deserialize)]
struct PoolAccountGuard {
    account: PoolModelAccountGuard,
    held: usize,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    cooling: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct PoolModelAccountGuard {
    id: AccountId,
    #[serde(default)]
    concurrency_cap: usize,
}

#[derive(Deserialize)]
struct PoolStateGuard {
    accounts: Vec<PoolAccountGuard>,
    leases: std::collections::HashMap<String, PoolLeaseGuard>,
}

struct PoolTransitionPlan {
    released: Vec<(String, i64)>,
    acquired: Vec<(String, i64, AccountId)>,
    eligible_slots: i64,
    cooling_slots: i64,
}

enum PoolCompareOutcome {
    RegistryChanged,
    Compared(Option<bool>),
}

fn ensure_account_idle(
    connection: &mut diesel::SqliteConnection,
    account: &AccountId,
) -> Result<()> {
    let rows: Vec<PoolStateRow> = model_account_pool_state::table
        .filter(model_account_pool_state::record_key.eq(RECORD_KEY))
        .select(PoolStateRow::as_select())
        .load(connection)
        .map_err(pool_backend_error)?;
    if rows.len() > 1 {
        return Err(persistence());
    }
    if let Some(row) = rows.into_iter().next() {
        if row.state_json.len() > MAX_STATE_BYTES {
            return Err(persistence());
        }
        let state: PoolStateGuard =
            serde_json::from_str(&row.state_json).map_err(|_| persistence())?;
        let held =
            state.accounts.iter().any(|entry| &entry.account.id == account && entry.held > 0);
        let leased = state.leases.values().any(|lease| &lease.account_id == account);
        if held || leased {
            return Err(refusal(Rejection::AccountInUse { account: account.as_str().to_owned() }));
        }
    }
    Ok(())
}

fn refusal(reason: Rejection) -> Error {
    Error::AccountRegistry { reason }
}

fn revision(payload: &[u8]) -> String {
    format!("{:x}", Sha256::digest(payload))
}

fn registry_rows(connection: &mut diesel::SqliteConnection) -> Result<Vec<RegistryRow>> {
    let rows: Vec<RegistryRow> = durable_account_registry::table
        .select(RegistryRow::as_select())
        .load(connection)
        .map_err(pool_backend_error)?;
    if rows.len() > 1 || rows.first().is_some_and(|row| row.record_key != REGISTRY_KEY) {
        return Err(persistence());
    }
    Ok(rows)
}

fn select_after_removal(
    selection: &AccountSelection,
    removed: &AccountId,
) -> Option<AccountSelection> {
    let mut remaining = selection.ordered_accounts().filter(|id| *id != removed).cloned();
    let default_account = remaining.next()?;
    Some(AccountSelection { default_account, fallbacks: remaining.collect() })
}

fn mutate_registry(
    registry: AccountRegistry,
    mutation: AccountRegistryMutation,
) -> Result<AccountRegistry> {
    let (mut accounts, mut global_selections, mut repository_overrides) = (
        registry.accounts().to_vec(),
        registry.global_selections().to_vec(),
        registry.repository_overrides().to_vec(),
    );
    match mutation {
        AccountRegistryMutation::Add(profile) => accounts.push(profile),
        AccountRegistryMutation::Remove(id) => {
            let original = accounts.len();
            accounts.retain(|account| account.id != id);
            if accounts.len() == original {
                return Err(refusal(Rejection::UnknownAccount {
                    field: FIELD_ACCOUNTS,
                    account: id.as_str().to_owned(),
                }));
            }
            global_selections = global_selections
                .into_iter()
                .filter_map(|entry| {
                    select_after_removal(&entry.selection, &id)
                        .map(|selection| ToolAccountSelection { tool: entry.tool, selection })
                })
                .collect();
            repository_overrides = repository_overrides
                .into_iter()
                .filter_map(|entry| {
                    select_after_removal(&entry.selection, &id).map(|selection| {
                        RepositoryAccountOverride {
                            repository: entry.repository,
                            tool: entry.tool,
                            selection,
                        }
                    })
                })
                .collect();
        }
        AccountRegistryMutation::Reorder(order) => {
            for (index, id) in order.iter().enumerate() {
                if order[..index].contains(id) {
                    return Err(refusal(Rejection::DuplicateEntry { field: FIELD_ACCOUNTS }));
                }
                if !accounts.iter().any(|account| &account.id == id) {
                    return Err(refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: id.as_str().to_owned(),
                    }));
                }
            }
            for account in &accounts {
                if !order.contains(&account.id) {
                    return Err(refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: account.id.as_str().to_owned(),
                    }));
                }
            }
            let mut reordered = Vec::with_capacity(accounts.len());
            for id in order {
                let index =
                    accounts.iter().position(|account| account.id == id).ok_or_else(|| {
                        refusal(Rejection::UnknownAccount {
                            field: FIELD_ACCOUNTS,
                            account: id.as_str().to_owned(),
                        })
                    })?;
                reordered.push(accounts.remove(index));
            }
            accounts = reordered;
        }
        AccountRegistryMutation::SetEnabled { account, enabled } => {
            let profile =
                accounts.iter_mut().find(|profile| profile.id == account).ok_or_else(|| {
                    refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: account.as_str().to_owned(),
                    })
                })?;
            profile.enabled = enabled;
        }
        AccountRegistryMutation::SetConcurrency { account, concurrency_cap } => {
            let profile =
                accounts.iter_mut().find(|profile| profile.id == account).ok_or_else(|| {
                    refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: account.as_str().to_owned(),
                    })
                })?;
            profile.concurrency_cap = concurrency_cap;
        }
        AccountRegistryMutation::Rename { account, label } => {
            let profile =
                accounts.iter_mut().find(|profile| profile.id == account).ok_or_else(|| {
                    refusal(Rejection::UnknownAccount {
                        field: FIELD_ACCOUNTS,
                        account: account.as_str().to_owned(),
                    })
                })?;
            profile.label = label;
        }
    }
    AccountRegistry::new(accounts, global_selections, repository_overrides).map_err(refusal)
}

fn persistence() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn pool_backend_error(error: diesel::result::Error) -> Error {
    let mapped = map_backend_error(MODEL_ACCOUNT_POOL_OPERATION, MODEL_ACCOUNT_POOL_TABLE, error);
    match mapped {
        Error::StoreBusy { .. } => mapped,
        _ => persistence(),
    }
}

fn limit_kind(kind: LimitKind) -> &'static str {
    match kind {
        LimitKind::Rate => "rate",
        LimitKind::SpendCap => "spend_cap",
        LimitKind::Quota => "quota",
        LimitKind::Unknown => "unknown",
    }
}

fn reset_kind(reset: ResetTime) -> &'static str {
    match reset {
        ResetTime::Stated { .. } => "stated",
        ResetTime::Estimated { .. } => "estimated",
        ResetTime::Absent => "absent",
    }
}

fn prepare_pool_transition(
    prior: Option<&PoolStateGuard>,
    proposed: &PoolStateGuard,
    context: &PoolTransitionContext,
) -> Result<PoolTransitionPlan> {
    if context.observed_at_ms <= 0
        || context.max_capacity_samples == 0
        || context.max_capacity_samples > MAX_POOL_CAPACITY_SAMPLE_LIMIT
    {
        return Err(persistence());
    }
    let mut released = Vec::new();
    for (run_id, lease) in prior.into_iter().flat_map(|state| &state.leases) {
        if proposed.leases.get(run_id) == Some(lease) {
            continue;
        }
        let generation = i64::try_from(lease.generation).map_err(|_| persistence())?;
        released.push((run_id.clone(), generation));
    }
    let mut acquired = Vec::new();
    for (run_id, lease) in &proposed.leases {
        if prior.is_some_and(|state| state.leases.get(run_id) == Some(lease)) {
            continue;
        }
        let model = context.model.as_ref().ok_or_else(persistence)?;
        ModelField::new(model.clone())?;
        let generation = i64::try_from(lease.generation).map_err(|_| persistence())?;
        acquired.push((run_id.clone(), generation, lease.account_id.clone()));
    }
    let (eligible, cooling) = proposed.accounts.iter().filter(|entry| entry.enabled).try_fold(
        (0usize, 0usize),
        |(eligible, cooling), entry| {
            let free = entry.account.concurrency_cap.saturating_sub(entry.held);
            if entry.cooling.is_some() {
                Ok::<_, Error>((eligible, cooling.checked_add(free).ok_or_else(persistence)?))
            } else {
                Ok::<_, Error>((eligible.checked_add(free).ok_or_else(persistence)?, cooling))
            }
        },
    )?;
    Ok(PoolTransitionPlan {
        released,
        acquired,
        eligible_slots: i64::try_from(eligible).map_err(|_| persistence())?,
        cooling_slots: i64::try_from(cooling).map_err(|_| persistence())?,
    })
}

fn configured_capacity_sample_limit(
    connection: &mut diesel::SqliteConnection,
    requested_limit: u32,
) -> Result<u32> {
    Ok(match pool_history_retention::load_optional_on_connection(connection)? {
        Some(settings) => settings.capacity_sample_limit,
        None => requested_limit,
    })
}

fn delete_expired_capacity_samples(
    connection: &mut diesel::SqliteConnection,
    max_capacity_samples: u32,
) -> Result<usize> {
    let (retained, expired) = diesel::alias!(
        crate::sql::schema::model_pool_capacity_samples as retained,
        crate::sql::schema::model_pool_capacity_samples as expired
    );
    let retained_ids = retained
        .order(retained.field(model_pool_capacity_samples::id).desc())
        .limit(i64::from(max_capacity_samples))
        .select(retained.field(model_pool_capacity_samples::id));
    let expired_ids = expired
        .filter(expired.field(model_pool_capacity_samples::id).ne_all(retained_ids))
        .order(expired.field(model_pool_capacity_samples::id).asc())
        .limit(i64::from(AGENT_RETENTION_BATCH_MAX))
        .select(expired.field(model_pool_capacity_samples::id));
    diesel::delete(
        model_pool_capacity_samples::table
            .filter(model_pool_capacity_samples::id.eq_any(expired_ids)),
    )
    .execute(connection)
    .map_err(pool_backend_error)
}

fn trim_expired_capacity_samples(
    connection: &mut diesel::SqliteConnection,
    requested_limit: u32,
) -> Result<()> {
    let full_batch = usize::try_from(AGENT_RETENTION_BATCH_MAX).map_err(|_| persistence())?;
    for _ in 0..CAPACITY_TRIM_BATCHES_PER_WRITE {
        let deleted = write_transaction(
            connection,
            CAPACITY_TRIM_OPERATION,
            MODEL_POOL_CAPACITY_SAMPLES_TABLE,
            |connection| {
                let limit = configured_capacity_sample_limit(connection, requested_limit)?;
                delete_expired_capacity_samples(connection, limit)
            },
        )?;
        if deleted < full_batch {
            break;
        }
    }
    Ok(())
}

fn ensure_binding_capacity(connection: &mut diesel::SqliteConnection, run_id: &str) -> Result<()> {
    let recorded: i64 = model_pool_bindings::table
        .filter(model_pool_bindings::run_id.eq(run_id))
        .count()
        .get_result(connection)
        .map_err(pool_backend_error)?;
    let bindings = u64::try_from(recorded).map_err(|_| persistence())?;
    if bindings >= u64::from(MAX_POOL_BINDINGS_PER_RUN) {
        return Err(Error::AgentRun {
            reason: AgentRunError::PoolBindingCapExceeded { run_id: run_id.to_owned(), bindings },
        });
    }
    Ok(())
}

fn record_pool_transition(
    connection: &mut diesel::SqliteConnection,
    plan: &PoolTransitionPlan,
    context: &PoolTransitionContext,
) -> Result<()> {
    let reset_at_ms = context.signal.as_ref().and_then(|signal| match signal.reset() {
        ResetTime::Stated { at_ms } | ResetTime::Estimated { at_ms } => Some(at_ms.value()),
        ResetTime::Absent => None,
    });
    for (run_id, generation) in &plan.released {
        let changed = diesel::update(
            model_pool_bindings::table
                .filter(model_pool_bindings::run_id.eq(run_id))
                .filter(model_pool_bindings::generation.eq(*generation))
                .filter(model_pool_bindings::released_at_ms.is_null()),
        )
        .set((
            model_pool_bindings::released_at_ms.eq(context.observed_at_ms),
            model_pool_bindings::limit_kind
                .eq(context.signal.as_ref().map(|signal| limit_kind(signal.kind()))),
            model_pool_bindings::limit_source.eq(context.signal.as_ref().map(LimitSignal::source)),
            model_pool_bindings::reset_kind
                .eq(context.signal.as_ref().map(|signal| reset_kind(signal.reset()))),
            model_pool_bindings::reset_at_ms.eq(reset_at_ms),
        ))
        .execute(connection)
        .map_err(pool_backend_error)?;
        if changed != 1 {
            return Err(persistence());
        }
    }
    for (run_id, generation, account_id) in &plan.acquired {
        let model = context.model.as_ref().ok_or_else(persistence)?;
        ensure_binding_capacity(connection, run_id)?;
        diesel::insert_into(model_pool_bindings::table)
            .values((
                model_pool_bindings::run_id.eq(run_id),
                model_pool_bindings::generation.eq(*generation),
                model_pool_bindings::account_id.eq(account_id.as_str()),
                model_pool_bindings::model.eq(model),
                model_pool_bindings::taken_at_ms.eq(context.observed_at_ms),
            ))
            .execute(connection)
            .map_err(pool_backend_error)?;
    }
    diesel::insert_into(model_pool_capacity_samples::table)
        .values((
            model_pool_capacity_samples::observed_at_ms.eq(context.observed_at_ms),
            model_pool_capacity_samples::eligible_slots.eq(plan.eligible_slots),
            model_pool_capacity_samples::cooling_slots.eq(plan.cooling_slots),
        ))
        .execute(connection)
        .map_err(pool_backend_error)?;
    delete_expired_capacity_samples(connection, context.max_capacity_samples)?;
    Ok(())
}

impl SqlStore {
    pub fn annotate_model_pool_binding(
        &self,
        run_id: AgentRunId,
        generation: u64,
        account_id: AccountId,
        binding: ModelPoolBindingLane,
    ) -> Result<()> {
        let ModelPoolBindingLane { lane, vendor, model, version } = binding;
        ModelField::new(model.clone())?;
        ModelField::new(version.clone())?;
        if !matches!(vendor.as_str(), "anthropic" | "openai" | "other" | "ollama" | "lmstudio") {
            return Err(persistence());
        }
        let lane = match lane {
            ModelLane::SubscriptionCli => "subscription_cli",
            ModelLane::ApiKey => "api_key",
            ModelLane::LocalInference => "local_inference",
        };
        let generation = i64::try_from(generation).map_err(|_| persistence())?;
        self.write_blocking(
            payload_bytes_of(&(
                &account_id,
                &generation,
                &lane,
                &model,
                &run_id,
                &vendor,
                &version,
            ))?,
            move |connection| {
                let changed = diesel::update(
                    model_pool_bindings::table
                        .filter(model_pool_bindings::run_id.eq(run_id.to_hex()))
                        .filter(model_pool_bindings::generation.eq(generation))
                        .filter(model_pool_bindings::account_id.eq(account_id.as_str()))
                        .filter(model_pool_bindings::lane.is_null()),
                )
                .set((
                    model_pool_bindings::lane.eq(lane),
                    model_pool_bindings::vendor.eq(&vendor),
                    model_pool_bindings::model.eq(&model),
                    model_pool_bindings::version.eq(&version),
                ))
                .execute(connection)
                .map_err(pool_backend_error)?;
                if changed == 0 {
                    let existing: LaneRow = model_pool_bindings::table
                        .filter(model_pool_bindings::run_id.eq(run_id.to_hex()))
                        .filter(model_pool_bindings::generation.eq(generation))
                        .filter(model_pool_bindings::account_id.eq(account_id.as_str()))
                        .select(LaneRow::as_select())
                        .first(connection)
                        .map_err(pool_backend_error)?;
                    if existing.lane.as_deref() != Some(lane)
                        || existing.vendor.as_deref() != Some(vendor.as_str())
                        || existing.model.as_deref() != Some(model.as_str())
                        || existing.version.as_deref() != Some(version.as_str())
                    {
                        return Err(persistence());
                    }
                } else if changed != 1 {
                    return Err(persistence());
                }
                Ok(())
            },
        )
    }

    pub fn load_configured_account_registry(&self) -> Result<AccountRegistry> {
        self.load_configured_account_registry_revision().map(|(registry, _)| registry)
    }

    pub fn load_configured_account_registry_revision(&self) -> Result<(AccountRegistry, String)> {
        self.read_blocking(|connection| match registry_rows(connection)?.into_iter().next() {
            Some(row) => Ok((account_registry::decode(&row.payload)?, revision(&row.payload))),
            None => Ok((AccountRegistry::empty(), revision(&[]))),
        })
    }

    pub fn mutate_configured_account_registry(
        &self,
        expected_revision: String,
        mutation: AccountRegistryMutation,
    ) -> Result<(AccountRegistry, String)> {
        self.write_blocking(
            payload_bytes_of(&(&expected_revision, &mutation))?,
            move |connection| {
                write_transaction(
                    connection,
                    REGISTRY_MUTATION_OPERATION,
                    DURABLE_ACCOUNT_REGISTRY_TABLE,
                    |connection| {
                        let row = registry_rows(connection)?.into_iter().next();
                        let current_revision = match &row {
                            Some(row) => revision(&row.payload),
                            None => revision(&[]),
                        };
                        if current_revision != expected_revision {
                            return Err(refusal(Rejection::RevisionConflict));
                        }
                        if let AccountRegistryMutation::Remove(account) = &mutation {
                            ensure_account_idle(connection, account)?;
                        }
                        let registry = match &row {
                            Some(row) => account_registry::decode(&row.payload)?,
                            None => AccountRegistry::empty(),
                        };
                        let next = mutate_registry(registry, mutation)?;
                        let mut payload = vec![REGISTRY_ENCODING_VERSION];
                        payload.extend(
                            serde_json::to_vec(&next)
                                .map_err(|_| refusal(Rejection::EncodingUnavailable))?,
                        );
                        let changed = match row {
                            Some(row) => diesel::update(
                                durable_account_registry::table
                                    .filter(durable_account_registry::record_key.eq(REGISTRY_KEY))
                                    .filter(durable_account_registry::payload.eq(&row.payload)),
                            )
                            .set(durable_account_registry::payload.eq(&payload))
                            .execute(connection),
                            None => diesel::insert_into(durable_account_registry::table)
                                .values((
                                    durable_account_registry::record_key.eq(REGISTRY_KEY),
                                    durable_account_registry::payload.eq(&payload),
                                ))
                                .on_conflict(durable_account_registry::record_key)
                                .do_nothing()
                                .execute(connection),
                        }
                        .map_err(pool_backend_error)?;
                        if changed != 1 {
                            return Err(refusal(Rejection::RevisionConflict));
                        }
                        if next.accounts().is_empty() {
                            diesel::delete(
                                model_account_pool_state::table
                                    .filter(model_account_pool_state::record_key.eq(RECORD_KEY)),
                            )
                            .execute(connection)
                            .map_err(pool_backend_error)?;
                        }
                        Ok((next, revision(&payload)))
                    },
                )
            },
        )
    }

    pub fn load_model_account_pool_state(&self) -> Result<Option<String>> {
        self.read_blocking(|connection| {
            let rows: Vec<PoolStateRow> = model_account_pool_state::table
                .filter(model_account_pool_state::record_key.eq(RECORD_KEY))
                .select(PoolStateRow::as_select())
                .load(connection)
                .map_err(pool_backend_error)?;
            if rows.len() > 1 {
                return Err(persistence());
            }
            let state = rows.into_iter().next().map(|row| row.state_json);
            if state.as_ref().is_some_and(|value| value.len() > MAX_STATE_BYTES) {
                return Err(persistence());
            }
            Ok(state)
        })
    }

    pub fn compare_model_account_pool_state(
        &self,
        expected: Option<String>,
        state_json: String,
    ) -> Result<bool> {
        self.compare_model_account_pool_state_observed(expected, state_json, None)
    }

    pub fn compare_model_account_pool_state_observed(
        &self,
        expected: Option<String>,
        state_json: String,
        context: Option<PoolTransitionContext>,
    ) -> Result<bool> {
        self.compare_model_account_pool_state_guarded(expected, state_json, context, None)?
            .ok_or_else(persistence)
    }

    pub fn compare_model_account_pool_state_at_registry_revision(
        &self,
        expected: Option<String>,
        state_json: String,
        registry_revision: String,
    ) -> Result<Option<bool>> {
        self.compare_model_account_pool_state_guarded(
            expected,
            state_json,
            None,
            Some(registry_revision),
        )
    }

    fn compare_model_account_pool_state_guarded(
        &self,
        expected: Option<String>,
        state_json: String,
        context: Option<PoolTransitionContext>,
        registry_revision: Option<String>,
    ) -> Result<Option<bool>> {
        if state_json.is_empty()
            || state_json.len() > MAX_STATE_BYTES
            || expected.as_ref().is_some_and(|value| value.len() > MAX_STATE_BYTES)
        {
            return Err(persistence());
        }
        let proposed: PoolStateGuard =
            serde_json::from_str(&state_json).map_err(|_| persistence())?;
        let prior = expected
            .as_ref()
            .map(|value| serde_json::from_str::<PoolStateGuard>(value).map_err(|_| persistence()))
            .transpose()?;
        let mut lease_counts: HashMap<AccountId, usize> = HashMap::new();
        for lease in proposed.leases.values() {
            let count = lease_counts.entry(lease.account_id.clone()).or_default();
            *count = count.checked_add(1).ok_or_else(persistence)?;
        }
        let new_accounts: Vec<AccountId> = proposed
            .leases
            .iter()
            .filter(|(run_id, lease)| {
                prior.as_ref().is_none_or(|state| {
                    state.leases.get(*run_id).is_none_or(|prior_lease| prior_lease != *lease)
                })
            })
            .map(|(_, lease)| lease.account_id.clone())
            .collect();
        let transition = context
            .as_ref()
            .map(|context| prepare_pool_transition(prior.as_ref(), &proposed, context))
            .transpose()?;
        self.write_blocking(
            payload_bytes_of(&(
                &expected,
                &lease_counts,
                &new_accounts,
                &registry_revision,
                &state_json,
            ))?,
            move |connection| {
                if let Some(context) = &context {
                    trim_expired_capacity_samples(connection, context.max_capacity_samples)?;
                }
                for _ in 0..REGISTRY_RECHECK_LIMIT {
                    let registry_row = registry_rows(connection)?.into_iter().next();
                    let registry_payload = registry_row.as_ref().map(|row| row.payload.as_slice());
                    let current_revision = match registry_payload {
                        Some(payload) => revision(payload),
                        None => revision(&[]),
                    };
                    let eligible = if !new_accounts.is_empty() {
                        match registry_row.as_ref() {
                            Some(row) => {
                                let registry = account_registry::decode(&row.payload)?;
                                !new_accounts.iter().any(|account| {
                                    !registry.accounts().iter().any(|profile| {
                                        &profile.id == account
                                            && profile.enabled
                                            && lease_counts.get(&profile.id).is_some_and(|count| {
                                                *count <= profile.concurrency_cap
                                            })
                                    })
                                })
                            }
                            None => false,
                        }
                    } else {
                        true
                    };
                    let outcome = write_transaction(
                        connection,
                        "model_account_pool_compare",
                        MODEL_ACCOUNT_POOL_TABLE,
                        |connection| {
                            let current_row = registry_rows(connection)?.into_iter().next();
                            if current_row.as_ref().map(|row| row.payload.as_slice())
                                != registry_payload
                            {
                                return Ok(PoolCompareOutcome::RegistryChanged);
                            }
                            if registry_revision.as_ref().is_some_and(|expected_revision| {
                                expected_revision != &current_revision
                            }) {
                                return Ok(PoolCompareOutcome::Compared(None));
                            }
                            if !eligible {
                                return Err(Error::AgentRun {
                                    reason: AgentRunError::PoolNoAccounts,
                                });
                            }
                            let changed = match expected.as_ref() {
                                Some(previous) => diesel::update(
                                    model_account_pool_state::table
                                        .filter(model_account_pool_state::record_key.eq(RECORD_KEY))
                                        .filter(model_account_pool_state::state_json.eq(previous)),
                                )
                                .set(model_account_pool_state::state_json.eq(&state_json))
                                .execute(connection),
                                None => diesel::insert_into(model_account_pool_state::table)
                                    .values((
                                        model_account_pool_state::record_key.eq(RECORD_KEY),
                                        model_account_pool_state::state_json.eq(&state_json),
                                    ))
                                    .on_conflict(model_account_pool_state::record_key)
                                    .do_nothing()
                                    .execute(connection),
                            }
                            .map_err(pool_backend_error)?;
                            if changed == 1
                                && let (Some(context), Some(plan)) = (&context, &transition)
                            {
                                let configured_limit = configured_capacity_sample_limit(
                                    connection,
                                    context.max_capacity_samples,
                                )?;
                                let configured = PoolTransitionContext {
                                    observed_at_ms: context.observed_at_ms,
                                    model: context.model.clone(),
                                    signal: context.signal.clone(),
                                    max_capacity_samples: configured_limit,
                                };
                                record_pool_transition(connection, plan, &configured)?;
                            }
                            Ok(PoolCompareOutcome::Compared(Some(changed == 1)))
                        },
                    )?;
                    if let PoolCompareOutcome::Compared(result) = outcome {
                        return Ok(result);
                    }
                }
                Err(sql_failure(
                    MODEL_ACCOUNT_POOL_OPERATION,
                    MODEL_ACCOUNT_POOL_TABLE,
                    REGISTRY_CHANGED_DURING_COMPARE.to_owned(),
                ))
            },
        )
    }
}
