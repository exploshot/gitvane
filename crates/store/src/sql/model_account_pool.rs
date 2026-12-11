use std::collections::HashMap;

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
use crate::agent_records::{
    StoredModelPoolBinding, StoredModelPoolCapacitySample, StoredPoolState,
};
use crate::engine::{
    DURABLE_ACCOUNT_REGISTRY, MODEL_ACCOUNT_POOL_STATE, MODEL_POOL_BINDINGS,
    MODEL_POOL_BINDINGS_BY_ACCOUNT, MODEL_POOL_BINDINGS_BY_RELEASE, MODEL_POOL_CAPACITY_SAMPLES,
    Record, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::pool_history_retention;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const MAX_STATE_BYTES: usize = 1_048_576;
const REGISTRY_ENCODING_VERSION: u8 = 1;
const FIELD_ACCOUNTS: &str = "accounts";
const CAPACITY_TRIM_DELETES_PER_COMMIT: usize = 128;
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

#[derive(Debug, Clone)]
pub enum AccountRegistryMutation {
    Add(AccountProfile),
    Remove(AccountId),
    Reorder(Vec<AccountId>),
    SetEnabled { account: AccountId, enabled: bool },
    SetConcurrency { account: AccountId, concurrency_cap: usize },
    Rename { account: AccountId, label: String },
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

pub(crate) fn singleton_key() -> RecordKey {
    RecordKey::new()
}

pub(crate) fn binding_key(run_id: &str, generation: i64) -> RecordKey {
    RecordKey::new().text(run_id).i64(generation)
}

fn account_index_key(binding: &StoredModelPoolBinding) -> Option<RecordKey> {
    binding.taken_at_ms.map(|taken_at_ms| {
        RecordKey::new()
            .text(&binding.account_id)
            .i64(taken_at_ms)
            .text(&binding.run_id)
            .i64(binding.generation)
    })
}

fn release_index_key(binding: &StoredModelPoolBinding) -> Option<RecordKey> {
    binding.released_at_ms.map(|released_at_ms| {
        RecordKey::new().i64(released_at_ms).text(&binding.run_id).i64(binding.generation)
    })
}

fn binding_reference(binding: &StoredModelPoolBinding) -> (String, i64) {
    (binding.run_id.clone(), binding.generation)
}

pub(crate) fn stage_binding_put(
    writes: &mut WriteSet,
    previous: Option<&Record<StoredModelPoolBinding>>,
    next: &StoredModelPoolBinding,
) -> Result<()> {
    let reference = binding_reference(next);
    let key = binding_key(&next.run_id, next.generation);
    match previous {
        Some(record) => writes.put_if(&MODEL_POOL_BINDINGS, &key, record.version, next)?,
        None => writes.put_if(&MODEL_POOL_BINDINGS, &key, RecordVersion::ABSENT, next)?,
    }
    if let Some(record) = previous {
        if let Some(index) = account_index_key(&record.value) {
            writes.delete(&MODEL_POOL_BINDINGS_BY_ACCOUNT, &index)?;
        }
        if let Some(index) = release_index_key(&record.value) {
            writes.delete(&MODEL_POOL_BINDINGS_BY_RELEASE, &index)?;
        }
    }
    if let Some(index) = account_index_key(next) {
        writes.put(&MODEL_POOL_BINDINGS_BY_ACCOUNT, &index, &reference)?;
    }
    if let Some(index) = release_index_key(next) {
        writes.put(&MODEL_POOL_BINDINGS_BY_RELEASE, &index, &reference)?;
    }
    Ok(())
}

pub(crate) fn stage_binding_delete(
    writes: &mut WriteSet,
    record: &Record<StoredModelPoolBinding>,
) -> Result<()> {
    writes.delete_if(
        &MODEL_POOL_BINDINGS,
        &binding_key(&record.value.run_id, record.value.generation),
        record.version,
    )?;
    if let Some(index) = account_index_key(&record.value) {
        writes.delete(&MODEL_POOL_BINDINGS_BY_ACCOUNT, &index)?;
    }
    if let Some(index) = release_index_key(&record.value) {
        writes.delete(&MODEL_POOL_BINDINGS_BY_RELEASE, &index)?;
    }
    Ok(())
}

pub(crate) fn run_bindings(
    snapshot: &Snapshot,
    run_id: &str,
) -> Result<Vec<Record<StoredModelPoolBinding>>> {
    Ok(snapshot
        .scan_prefix(&MODEL_POOL_BINDINGS, &RecordKey::new().text(run_id))?
        .into_iter()
        .map(|(_, record)| record)
        .collect())
}

pub(crate) fn capacity_samples(
    snapshot: &Snapshot,
) -> Result<Vec<(RecordKey, Record<StoredModelPoolCapacitySample>)>> {
    snapshot.scan_prefix(&MODEL_POOL_CAPACITY_SAMPLES, &RecordKey::new())
}

fn load_pool_state(snapshot: &Snapshot) -> Result<Option<Record<StoredPoolState>>> {
    let record = snapshot.get(&MODEL_ACCOUNT_POOL_STATE, &singleton_key())?;
    if record.as_ref().is_some_and(|record| record.value.state_json.len() > MAX_STATE_BYTES) {
        return Err(persistence());
    }
    Ok(record)
}

fn ensure_account_idle(snapshot: &Snapshot, account: &AccountId) -> Result<()> {
    if let Some(record) = load_pool_state(snapshot)? {
        let state: PoolStateGuard =
            serde_json::from_str(&record.value.state_json).map_err(|_| persistence())?;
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

fn registry_record(snapshot: &Snapshot) -> Result<Option<Record<Vec<u8>>>> {
    snapshot.get(&DURABLE_ACCOUNT_REGISTRY, &singleton_key())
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

pub(crate) fn capacity_sample_key(snapshot: &Snapshot, observed_at_ms: i64) -> Result<RecordKey> {
    let highest_surviving = snapshot
        .scan_prefix(&MODEL_POOL_CAPACITY_SAMPLES, &RecordKey::new().i64(observed_at_ms))?
        .last()
        .map(|(key, _)| key.trailing_u64().ok_or_else(persistence))
        .transpose()?;
    let ordinal = match highest_surviving {
        Some(highest) => highest.checked_add(1).ok_or_else(persistence)?,
        None => 0,
    };
    Ok(RecordKey::new().i64(observed_at_ms).u64(ordinal))
}

fn configured_capacity_sample_limit(snapshot: &Snapshot, requested_limit: u32) -> Result<u32> {
    Ok(match pool_history_retention::load_optional(snapshot)? {
        Some(settings) => settings.capacity_sample_limit,
        None => requested_limit,
    })
}

fn stage_capacity_sample(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    sample: &StoredModelPoolCapacitySample,
    limit: u32,
) -> Result<()> {
    let mut keys: Vec<RecordKey> =
        capacity_samples(snapshot)?.into_iter().map(|(key, _)| key).collect();
    let new_key = capacity_sample_key(snapshot, sample.observed_at_ms)?;
    writes.put(&MODEL_POOL_CAPACITY_SAMPLES, &new_key, sample)?;
    keys.push(new_key);
    keys.sort();
    let retained = usize::try_from(limit).map_err(|_| persistence())?;
    let excess = keys.len().saturating_sub(retained).min(CAPACITY_TRIM_DELETES_PER_COMMIT);
    for key in keys.iter().take(excess) {
        writes.delete(&MODEL_POOL_CAPACITY_SAMPLES, key)?;
    }
    Ok(())
}

fn ensure_binding_capacity(snapshot: &Snapshot, run_id: &str) -> Result<()> {
    let bindings =
        u64::try_from(run_bindings(snapshot, run_id)?.len()).map_err(|_| persistence())?;
    if bindings >= u64::from(MAX_POOL_BINDINGS_PER_RUN) {
        return Err(Error::AgentRun {
            reason: AgentRunError::PoolBindingCapExceeded { run_id: run_id.to_owned(), bindings },
        });
    }
    Ok(())
}

fn record_pool_transition(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    plan: &PoolTransitionPlan,
    context: &PoolTransitionContext,
) -> Result<()> {
    let reset_at_ms = context.signal.as_ref().and_then(|signal| match signal.reset() {
        ResetTime::Stated { at_ms } | ResetTime::Estimated { at_ms } => Some(at_ms.value()),
        ResetTime::Absent => None,
    });
    for (run_id, generation) in &plan.released {
        let record = snapshot
            .get(&MODEL_POOL_BINDINGS, &binding_key(run_id, *generation))?
            .filter(|record| record.value.released_at_ms.is_none())
            .ok_or_else(persistence)?;
        let mut released = record.value.clone();
        released.released_at_ms = Some(context.observed_at_ms);
        released.limit_kind =
            context.signal.as_ref().map(|signal| limit_kind(signal.kind()).to_owned());
        released.limit_source = context.signal.as_ref().map(|signal| signal.source().to_owned());
        released.reset_kind =
            context.signal.as_ref().map(|signal| reset_kind(signal.reset()).to_owned());
        released.reset_at_ms = reset_at_ms;
        stage_binding_put(writes, Some(&record), &released)?;
    }
    for (run_id, generation, account_id) in &plan.acquired {
        let model = context.model.as_ref().ok_or_else(persistence)?;
        ensure_binding_capacity(snapshot, run_id)?;
        if snapshot.version(&MODEL_POOL_BINDINGS, &binding_key(run_id, *generation))?
            != RecordVersion::ABSENT
        {
            return Err(persistence());
        }
        let binding = StoredModelPoolBinding {
            run_id: run_id.clone(),
            generation: *generation,
            account_id: account_id.as_str().to_owned(),
            model: Some(model.clone()),
            lane: None,
            vendor: None,
            version: None,
            taken_at_ms: Some(context.observed_at_ms),
            released_at_ms: None,
            limit_kind: None,
            limit_source: None,
            reset_kind: None,
            reset_at_ms: None,
        };
        stage_binding_put(writes, None, &binding)?;
    }
    stage_capacity_sample(
        snapshot,
        writes,
        &StoredModelPoolCapacitySample {
            observed_at_ms: context.observed_at_ms,
            eligible_slots: plan.eligible_slots,
            cooling_slots: plan.cooling_slots,
        },
        context.max_capacity_samples,
    )
}

fn registry_allows(
    registry: Option<&Record<Vec<u8>>>,
    new_accounts: &[AccountId],
    lease_counts: &HashMap<AccountId, usize>,
) -> Result<bool> {
    if new_accounts.is_empty() {
        return Ok(true);
    }
    let Some(record) = registry else {
        return Ok(false);
    };
    let registry = account_registry::decode(&record.value)?;
    Ok(new_accounts.iter().all(|account| {
        registry.accounts().iter().any(|profile| {
            &profile.id == account
                && profile.enabled
                && lease_counts
                    .get(&profile.id)
                    .is_some_and(|count| *count <= profile.concurrency_cap)
        })
    }))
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
        let run_id = run_id.to_hex();
        let durable = self.durable_handle();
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
            move || {
                durable.commit_optimistic(|snapshot| {
                    let record = snapshot
                        .get(&MODEL_POOL_BINDINGS, &binding_key(&run_id, generation))?
                        .filter(|record| record.value.account_id == account_id.as_str())
                        .ok_or_else(persistence)?;
                    if record.value.lane.is_some() {
                        let same = record.value.lane.as_deref() == Some(lane)
                            && record.value.vendor.as_deref() == Some(vendor.as_str())
                            && record.value.model.as_deref() == Some(model.as_str())
                            && record.value.version.as_deref() == Some(version.as_str());
                        return if same { Ok((WriteSet::new(), ())) } else { Err(persistence()) };
                    }
                    let mut annotated = record.value.clone();
                    annotated.lane = Some(lane.to_owned());
                    annotated.vendor = Some(vendor.clone());
                    annotated.model = Some(model.clone());
                    annotated.version = Some(version.clone());
                    let mut writes = WriteSet::new();
                    stage_binding_put(&mut writes, Some(&record), &annotated)?;
                    Ok((writes, ()))
                })
            },
        )
    }

    pub fn load_configured_account_registry(&self) -> Result<AccountRegistry> {
        self.load_configured_account_registry_revision().map(|(registry, _)| registry)
    }

    pub fn load_configured_account_registry_revision(&self) -> Result<(AccountRegistry, String)> {
        let durable = self.durable_handle();
        self.read_blocking(move || match registry_record(&durable.snapshot()?)? {
            Some(record) => Ok((account_registry::decode(&record.value)?, revision(&record.value))),
            None => Ok((AccountRegistry::empty(), revision(&[]))),
        })
    }

    pub fn mutate_configured_account_registry(
        &self,
        expected_revision: String,
        mutation: AccountRegistryMutation,
    ) -> Result<(AccountRegistry, String)> {
        let durable = self.durable_handle();
        self.write_blocking(payload_bytes_of(&(&expected_revision, &mutation))?, move || {
            durable.commit_optimistic(|snapshot| {
                let row = registry_record(snapshot)?;
                let current_revision = match &row {
                    Some(record) => revision(&record.value),
                    None => revision(&[]),
                };
                if current_revision != expected_revision {
                    return Err(refusal(Rejection::RevisionConflict));
                }
                if let AccountRegistryMutation::Remove(account) = &mutation {
                    ensure_account_idle(snapshot, account)?;
                }
                let registry = match &row {
                    Some(record) => account_registry::decode(&record.value)?,
                    None => AccountRegistry::empty(),
                };
                let next = mutate_registry(registry, mutation.clone())?;
                let mut payload = vec![REGISTRY_ENCODING_VERSION];
                payload.extend(
                    serde_json::to_vec(&next)
                        .map_err(|_| refusal(Rejection::EncodingUnavailable))?,
                );
                let version = row.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
                let mut writes = WriteSet::new();
                writes.put_if(&DURABLE_ACCOUNT_REGISTRY, &singleton_key(), version, &payload)?;
                if next.accounts().is_empty() {
                    writes.delete(&MODEL_ACCOUNT_POOL_STATE, &singleton_key())?;
                }
                let next_revision = revision(&payload);
                Ok((writes, (next, next_revision)))
            })
        })
    }

    pub fn load_model_account_pool_state(&self) -> Result<Option<String>> {
        let durable = self.durable_handle();
        self.read_blocking(move || {
            Ok(load_pool_state(&durable.snapshot()?)?.map(|record| record.value.state_json))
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
        let durable = self.durable_handle();
        self.write_blocking(
            payload_bytes_of(&(
                &expected,
                &lease_counts,
                &new_accounts,
                &registry_revision,
                &state_json,
            ))?,
            move || {
                durable.commit_optimistic(|snapshot| {
                    let registry = registry_record(snapshot)?;
                    let current_revision = match &registry {
                        Some(record) => revision(&record.value),
                        None => revision(&[]),
                    };
                    if registry_revision
                        .as_ref()
                        .is_some_and(|expected_revision| expected_revision != &current_revision)
                    {
                        return Ok((WriteSet::new(), None));
                    }
                    if !registry_allows(registry.as_ref(), &new_accounts, &lease_counts)? {
                        return Err(Error::AgentRun { reason: AgentRunError::PoolNoAccounts });
                    }
                    let current = load_pool_state(snapshot)?;
                    let matches = match (&expected, &current) {
                        (Some(previous), Some(record)) => &record.value.state_json == previous,
                        (None, None) => true,
                        (Some(_), None) | (None, Some(_)) => false,
                    };
                    if !matches {
                        return Ok((WriteSet::new(), Some(false)));
                    }
                    let mut writes = WriteSet::new();
                    let version =
                        current.as_ref().map_or(RecordVersion::ABSENT, |record| record.version);
                    writes.put_if(
                        &MODEL_ACCOUNT_POOL_STATE,
                        &singleton_key(),
                        version,
                        &StoredPoolState { state_json: state_json.clone() },
                    )?;
                    if let Some(record) = &registry {
                        writes.put_if(
                            &DURABLE_ACCOUNT_REGISTRY,
                            &singleton_key(),
                            record.version,
                            &record.value,
                        )?;
                    }
                    if let (Some(context), Some(plan)) = (&context, &transition) {
                        let configured = PoolTransitionContext {
                            observed_at_ms: context.observed_at_ms,
                            model: context.model.clone(),
                            signal: context.signal.clone(),
                            max_capacity_samples: configured_capacity_sample_limit(
                                snapshot,
                                context.max_capacity_samples,
                            )?,
                        };
                        record_pool_transition(snapshot, &mut writes, plan, &configured)?;
                    }
                    Ok((writes, Some(true)))
                })
            },
        )
    }
}
