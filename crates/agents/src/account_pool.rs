use serde::{Deserialize, Serialize};
use shared_errors::{AgentRunError, AgentToolingRejection, Error, InvalidRequestSite, Result};
use shared_types::account_registry::{AccountId, AccountRegistry, AccountToolKind, MAX_ACCOUNTS};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::ModelLane;
use shared_types::agent_tooling::{LimitSignal, ModelField, PositiveTimestamp, ResetTime};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use store::{
    DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT, ModelPoolBindingLane, PoolTransitionContext, SqlStore,
};

pub const MIN_POOL_BACKOFF_MS: i64 = 1_000;
pub const MAX_POOL_BACKOFF_MS: i64 = 300_000;
const MAX_POOL_BACKOFF_SHIFT: u32 = 9;
const MAX_MODEL_FAMILIES_PER_ACCOUNT: usize = 8;
const POOL_STATE_VERSION: u16 = 1;
const MAX_POOL_CAS_RETRIES: usize = 16;

fn invalid(site: InvalidRequestSite) -> Error {
    Error::invalid_agent_run(site)
}

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

pub trait AccountPoolClock: Send + Sync {
    fn now_ms(&self) -> Result<i64>;
}

pub struct SystemAccountPoolClock;

impl AccountPoolClock for SystemAccountPoolClock {
    fn now_ms(&self) -> Result<i64> {
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| unavailable())?;
        i64::try_from(elapsed.as_millis()).map_err(|_| unavailable())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AccountPreference {
    KeyFirst,
    Included,
    Metered,
    #[default]
    PinnedOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelAccount {
    pub id: AccountId,
    pub credential_id: AccountId,
    pub tool: AccountToolKind,
    pub enabled: bool,
    pub concurrency_cap: usize,
    pub model_families: Vec<String>,
    #[serde(default)]
    pub preference: AccountPreference,
}

impl ModelAccount {
    fn admits(&self, model_family: &str, pin: Option<&AccountId>) -> bool {
        self.model_families.iter().any(|family| family == model_family)
            && match pin {
                Some(pin) => pin == &self.id,
                None => self.preference != AccountPreference::PinnedOnly,
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolPackage {
    pub run_id: AgentRunId,
    pub model_family: String,
    pub pin: Option<AccountId>,
    pub wait_for_cooling: bool,
    allow_fallback_on_limit: bool,
    keep_sign_in_at_limit: bool,
    sign_ins: HashMap<AccountId, usize>,
}

impl PoolPackage {
    pub fn new(
        run_id: AgentRunId,
        model_family: String,
        pin: Option<AccountId>,
        wait_for_cooling: bool,
    ) -> Result<Self> {
        ModelField::new(model_family.clone())?;
        Ok(Self {
            run_id,
            model_family,
            pin,
            wait_for_cooling,
            allow_fallback_on_limit: false,
            keep_sign_in_at_limit: false,
            sign_ins: HashMap::new(),
        })
    }

    pub fn in_virtual_machine(
        mut self,
        sign_ins: HashMap<AccountId, usize>,
        keep_sign_in_at_limit: bool,
    ) -> Self {
        self.sign_ins = sign_ins;
        self.keep_sign_in_at_limit = keep_sign_in_at_limit;
        self
    }

    pub fn enable_fallback_on_limit(mut self) -> Self {
        self.allow_fallback_on_limit = true;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLease {
    pub run_id: AgentRunId,
    pub account_id: AccountId,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoolingUntil {
    Stated(PositiveTimestamp),
    Estimated(PositiveTimestamp),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolAccountStatus {
    pub id: AccountId,
    pub enabled: bool,
    pub concurrency_cap: usize,
    pub model_families: Vec<String>,
    pub running: usize,
    pub sign_ins_in_use: usize,
    pub cooling: Option<CoolingUntil>,
}

impl CoolingUntil {
    pub fn at_ms(self) -> i64 {
        match self {
            Self::Stated(at) | Self::Estimated(at) => at.value(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolAdmission {
    Leased(AccountLease),
    Queued,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AccountState {
    account: ModelAccount,
    enabled: bool,
    cooling: Option<CoolingUntil>,
    last_limited_ms: Option<i64>,
    limit_count: u32,
    held: usize,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RunSignIn {
    account_id: AccountId,
    number: NonZeroU32,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PoolState {
    version: u16,
    accounts: Vec<AccountState>,
    leases: HashMap<AgentRunId, AccountLease>,
    #[serde(default)]
    sign_in_leases: HashSet<AgentRunId>,
    sticky_accounts: HashMap<AgentRunId, AccountId>,
    #[serde(default)]
    run_sign_ins: HashMap<AgentRunId, RunSignIn>,
    completed: HashSet<AgentRunId>,
    next_generation: u64,
}

pub struct AccountPool {
    clock: Arc<dyn AccountPoolClock>,
    state: Mutex<PoolState>,
    store: Option<Arc<SqlStore>>,
    capacity_sample_limit: u32,
}

pub struct AccountLeaseGuard {
    pool: Arc<AccountPool>,
    lease: Option<AccountLease>,
}

impl AccountLeaseGuard {
    pub fn new(pool: Arc<AccountPool>, lease: AccountLease) -> Self {
        Self { pool, lease: Some(lease) }
    }

    pub fn lease(&self) -> Result<&AccountLease> {
        self.lease.as_ref().ok_or_else(|| invalid(InvalidRequestSite::PoolLeaseNotHeld))
    }

    pub fn leased_account(&self) -> Result<ModelAccount> {
        self.pool.leased_account(self.lease()?)
    }

    pub fn complete(&mut self) -> Result<()> {
        let lease = self.lease()?;
        self.pool.complete(lease)?;
        self.lease = None;
        Ok(())
    }

    pub fn release(&mut self) -> Result<()> {
        let lease = self.lease()?;
        self.pool.release(lease)?;
        self.lease = None;
        Ok(())
    }

    pub fn preserve_for_recovery(&mut self) -> Result<()> {
        self.lease.take().ok_or_else(|| invalid(InvalidRequestSite::PoolLeaseNotHeld))?;
        Ok(())
    }

    pub fn limited(
        &mut self,
        package: &PoolPackage,
        signal: &LimitSignal,
    ) -> Result<PoolAdmission> {
        let admission = match self.pool.limited(self.lease()?, package, signal) {
            Ok(admission) => admission,
            Err(error @ Error::AgentRun { reason: AgentRunError::PoolCooling }) => {
                self.lease = None;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        self.lease = match &admission {
            PoolAdmission::Leased(lease) => Some(lease.clone()),
            PoolAdmission::Queued => None,
        };
        Ok(admission)
    }
}

impl Drop for AccountLeaseGuard {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take()
            && let Err(error) = self.pool.release(&lease)
        {
            eprintln!("model account lease release failed: {error}");
        }
    }
}

impl AccountPool {
    pub fn record_lane(
        &self,
        lease: &AccountLease,
        lane: ModelLane,
        vendor: &str,
        model: &str,
        version: &str,
    ) -> Result<()> {
        if let Some(store) = &self.store {
            store.annotate_model_pool_binding(
                lease.run_id,
                lease.generation,
                lease.account_id.clone(),
                ModelPoolBindingLane {
                    lane,
                    vendor: vendor.to_owned(),
                    model: model.to_owned(),
                    version: version.to_owned(),
                },
            )?;
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Result<Vec<PoolAccountStatus>> {
        let now = self.clock.now_ms()?;
        self.change(|state| {
            state.refresh(now);
            Ok(state
                .accounts
                .iter()
                .map(|entry| PoolAccountStatus {
                    id: entry.account.id.clone(),
                    enabled: entry.enabled,
                    concurrency_cap: entry.account.concurrency_cap,
                    model_families: entry.account.model_families.clone(),
                    running: entry.held,
                    sign_ins_in_use: state.sign_ins_in_use(&entry.account.id),
                    cooling: entry.cooling,
                })
                .collect())
        })
    }

    pub fn lease_holders(&self) -> Result<Vec<AgentRunId>> {
        self.change(|state| Ok(state.leases.keys().copied().collect()))
    }

    pub fn held_runs(&self) -> Result<HashSet<AgentRunId>> {
        Ok(self.state.lock().map_err(|_| unavailable())?.leases.keys().copied().collect())
    }

    pub fn sign_in_holders(&self) -> Result<Vec<(AccountId, AgentRunId)>> {
        self.change(|state| {
            Ok(state
                .leases
                .values()
                .filter(|lease| state.sign_in_leases.contains(&lease.run_id))
                .map(|lease| (lease.account_id.clone(), lease.run_id))
                .collect())
        })
    }

    pub fn new(
        registry: &AccountRegistry,
        accounts: Vec<ModelAccount>,
        clock: Arc<dyn AccountPoolClock>,
    ) -> Result<Self> {
        registry.validate().map_err(|reason| Error::AccountRegistry { reason })?;
        if accounts.is_empty() || accounts.len() > MAX_ACCOUNTS {
            return Err(invalid(InvalidRequestSite::PoolAccountCountOutOfRange));
        }
        let mut states = Vec::with_capacity(accounts.len());
        for account in accounts {
            let profile = registry
                .accounts()
                .iter()
                .find(|profile| profile.id == account.credential_id)
                .ok_or_else(|| invalid(InvalidRequestSite::PoolAccountDefinitionInvalid))?;
            if account.tool != profile.tool
                || account.concurrency_cap == 0
                || account.model_families.is_empty()
                || account.model_families.len() > MAX_MODEL_FAMILIES_PER_ACCOUNT
                || account
                    .model_families
                    .iter()
                    .enumerate()
                    .any(|(index, family)| account.model_families[..index].contains(family))
                || states.iter().any(|state: &AccountState| state.account.id == account.id)
            {
                return Err(invalid(InvalidRequestSite::PoolAccountDefinitionInvalid));
            }
            for family in &account.model_families {
                ModelField::new(family.clone())?;
            }
            let enabled = profile.enabled && account.enabled;
            states.push(AccountState {
                account,
                enabled,
                cooling: None,
                last_limited_ms: None,
                limit_count: 0,
                held: 0,
            });
        }
        Ok(Self {
            clock,
            state: Mutex::new(PoolState {
                version: POOL_STATE_VERSION,
                accounts: states,
                leases: HashMap::new(),
                sign_in_leases: HashSet::new(),
                sticky_accounts: HashMap::new(),
                run_sign_ins: HashMap::new(),
                completed: HashSet::new(),
                next_generation: 0,
            }),
            store: None,
            capacity_sample_limit: DEFAULT_POOL_CAPACITY_SAMPLE_LIMIT,
        })
    }

    pub fn new_durable_at_revision(
        registry: &AccountRegistry,
        accounts: Vec<ModelAccount>,
        clock: Arc<dyn AccountPoolClock>,
        store: Arc<SqlStore>,
        revision: String,
    ) -> Result<Option<Self>> {
        let mut pool = Self::new(registry, accounts, clock)?;
        pool.capacity_sample_limit = store.load_pool_history_retention()?.capacity_sample_limit;
        let baseline = pool.state.lock().map_err(|_| unavailable())?.clone();
        for _ in 0..MAX_POOL_CAS_RETRIES {
            let previous = store.load_model_account_pool_state()?;
            let mut next = match &previous {
                Some(encoded) => serde_json::from_str(encoded).map_err(|_| unavailable())?,
                None => baseline.clone(),
            };
            if let Err(error) = next.reconcile_config(&baseline) {
                let (_, current_revision) = store.load_configured_account_registry_revision()?;
                if current_revision != revision {
                    return Ok(None);
                }
                return Err(error);
            }
            let encoded = serde_json::to_string(&next).map_err(|_| unavailable())?;
            let written = store.compare_model_account_pool_state_at_registry_revision(
                previous,
                encoded,
                revision.clone(),
            )?;
            match written {
                Some(true) => {
                    *pool.state.lock().map_err(|_| unavailable())? = next;
                    pool.store = Some(store);
                    return Ok(Some(pool));
                }
                Some(false) => continue,
                None => return Ok(None),
            }
        }
        Err(unavailable())
    }

    pub fn load_existing(
        store: Arc<SqlStore>,
        clock: Arc<dyn AccountPoolClock>,
    ) -> Result<Option<Self>> {
        let capacity_sample_limit = store.load_pool_history_retention()?.capacity_sample_limit;
        let Some(encoded) = store.load_model_account_pool_state()? else {
            return Ok(None);
        };
        let state: PoolState = serde_json::from_str(&encoded).map_err(|_| unavailable())?;
        state.validate_structure()?;
        Ok(Some(Self {
            clock,
            state: Mutex::new(state),
            store: Some(store),
            capacity_sample_limit,
        }))
    }

    fn change<T>(&self, mut update: impl FnMut(&mut PoolState) -> Result<T>) -> Result<T> {
        self.change_observed(None, None, &mut update)
    }

    fn change_observed<T>(
        &self,
        model: Option<String>,
        signal: Option<LimitSignal>,
        mut update: impl FnMut(&mut PoolState) -> Result<T>,
    ) -> Result<T> {
        let observed_at_ms = self.clock.now_ms()?;
        let mut guard = self.state.lock().map_err(|_| unavailable())?;
        if let Some(store) = &self.store {
            for _ in 0..MAX_POOL_CAS_RETRIES {
                let previous = store.load_model_account_pool_state()?.ok_or_else(unavailable)?;
                let current: PoolState =
                    serde_json::from_str(&previous).map_err(|_| unavailable())?;
                current.validate_structure()?;
                let mut next = current.clone();
                let result = update(&mut next)?;
                let encoded = serde_json::to_string(&next).map_err(|_| unavailable())?;
                let observation = (next != current).then(|| PoolTransitionContext {
                    observed_at_ms,
                    model: model.clone(),
                    signal: signal.clone(),
                    max_capacity_samples: self.capacity_sample_limit,
                });
                if store.compare_model_account_pool_state_observed(
                    Some(previous),
                    encoded,
                    observation,
                )? {
                    *guard = next;
                    return Ok(result);
                }
            }
            return Err(unavailable());
        }
        let mut next = guard.clone();
        let result = update(&mut next)?;
        *guard = next;
        Ok(result)
    }

    pub fn earliest_reset(&self, package: &PoolPackage) -> Result<Option<CoolingUntil>> {
        let now = self.clock.now_ms()?;
        self.change(|state| {
            state.refresh(now);
            let home = state.home(package);
            let eligible: Vec<_> = state
                .accounts
                .iter()
                .filter(|entry| entry.enabled && entry.account.admits(&package.model_family, home))
                .collect();
            if eligible.is_empty() {
                return Err(invalid(InvalidRequestSite::PoolNoEligibleAccountForResume));
            }
            if eligible.iter().any(|entry| entry.cooling.is_none()) {
                return Ok(None);
            }
            Ok(eligible.iter().filter_map(|entry| entry.cooling).min_by_key(|reset| reset.at_ms()))
        })
    }

    pub fn acquire(&self, package: &PoolPackage) -> Result<PoolAdmission> {
        let now = self.clock.now_ms()?;
        self.change_observed(Some(package.model_family.clone()), None, |state| {
            state.refresh(now);
            state.acquire(package)
        })
    }

    pub fn acquire_for_dispatch(&self, package: &PoolPackage) -> Result<PoolAdmission> {
        let now = self.clock.now_ms()?;
        self.change_observed(Some(package.model_family.clone()), None, |state| {
            state.refresh(now);
            if state.leases.contains_key(&package.run_id) {
                return Ok(PoolAdmission::Queued);
            }
            state.acquire(package)
        })
    }

    pub fn remember_sign_in(&self, lease: &AccountLease, number: NonZeroU32) -> Result<()> {
        self.change(|state| {
            state.check_lease(lease)?;
            state
                .run_sign_ins
                .insert(lease.run_id, RunSignIn { account_id: lease.account_id.clone(), number });
            Ok(())
        })
    }

    pub fn remembered_sign_in(&self, lease: &AccountLease) -> Result<Option<NonZeroU32>> {
        self.change(|state| {
            state.check_lease(lease)?;
            Ok(state
                .run_sign_ins
                .get(&lease.run_id)
                .filter(|home| home.account_id == lease.account_id)
                .map(|home| home.number))
        })
    }

    pub fn leased_account(&self, lease: &AccountLease) -> Result<ModelAccount> {
        let state = self.state.lock().map_err(|_| unavailable())?;
        state.check_lease(lease)?;
        state
            .accounts
            .iter()
            .find(|entry| entry.account.id == lease.account_id)
            .map(|entry| entry.account.clone())
            .ok_or_else(unavailable)
    }

    pub fn limited(
        &self,
        lease: &AccountLease,
        package: &PoolPackage,
        signal: &LimitSignal,
    ) -> Result<PoolAdmission> {
        if lease.run_id != package.run_id {
            return Err(invalid(InvalidRequestSite::PoolLimitSignalRunMismatch));
        }
        let now = self.clock.now_ms()?;
        self.change_observed(Some(package.model_family.clone()), Some(signal.clone()), |state| {
            state.refresh(now);
            state.check_lease(lease)?;
            let entry = state
                .accounts
                .iter_mut()
                .find(|entry| entry.account.id == lease.account_id)
                .ok_or_else(unavailable)?;
            let until = match signal.reset() {
                ResetTime::Stated { at_ms } => CoolingUntil::Stated(at_ms),
                ResetTime::Estimated { at_ms } => {
                    let maximum = now.checked_add(MAX_POOL_BACKOFF_MS).ok_or_else(unavailable)?;
                    CoolingUntil::Estimated(PositiveTimestamp::new(at_ms.value().min(maximum))?)
                }
                ResetTime::Absent => {
                    let shift = entry.limit_count.min(MAX_POOL_BACKOFF_SHIFT);
                    let backoff = MIN_POOL_BACKOFF_MS
                        .checked_shl(shift)
                        .ok_or_else(unavailable)?
                        .min(MAX_POOL_BACKOFF_MS);
                    let at = now.checked_add(backoff).ok_or_else(unavailable)?;
                    CoolingUntil::Estimated(PositiveTimestamp::new(at)?)
                }
            };
            entry.cooling = Some(until);
            entry.last_limited_ms = Some(now);
            entry.limit_count = entry.limit_count.checked_add(1).ok_or_else(unavailable)?;
            let kept =
                package.keep_sign_in_at_limit && state.sign_in_leases.contains(&package.run_id);
            state.release(lease)?;
            if package.allow_fallback_on_limit && package.pin.is_none() && !kept {
                state.sticky_accounts.remove(&package.run_id);
                state.run_sign_ins.remove(&package.run_id);
            } else {
                state.sticky_accounts.insert(package.run_id, lease.account_id.clone());
            }
            state.refresh(now);
            match state.acquire(package) {
                Err(error @ Error::AgentRun { reason: AgentRunError::PoolCooling }) => {
                    Ok(Err(error))
                }
                Ok(admission) => Ok(Ok(admission)),
                Err(error) => Err(error),
            }
        })?
    }

    pub fn complete(&self, lease: &AccountLease) -> Result<()> {
        self.change(|state| {
            state.release(lease)?;
            state.sticky_accounts.remove(&lease.run_id);
            state.run_sign_ins.remove(&lease.run_id);
            state.completed.insert(lease.run_id);
            Ok(())
        })
    }

    pub fn release(&self, lease: &AccountLease) -> Result<()> {
        self.change(|state| {
            state.release(lease)?;
            state.sticky_accounts.remove(&lease.run_id);
            Ok(())
        })
    }

    pub fn cancel(&self, run_id: AgentRunId) -> Result<()> {
        self.change(|state| {
            if let Some(lease) = state.leases.get(&run_id).cloned() {
                state.release(&lease)?;
            }
            state.sticky_accounts.remove(&run_id);
            state.run_sign_ins.remove(&run_id);
            state.completed.insert(run_id);
            Ok(())
        })
    }

    pub fn reconcile(&self, live_agents: &HashSet<AgentRunId>) -> Result<usize> {
        self.change(|state| {
            let stale: Vec<_> = state
                .leases
                .values()
                .filter(|lease| !live_agents.contains(&lease.run_id))
                .cloned()
                .collect();
            let count = stale.len();
            for lease in stale {
                state.release(&lease)?;
                state.sticky_accounts.remove(&lease.run_id);
            }
            Ok(count)
        })
    }
}

impl AccountState {
    fn limit(&self, package: &PoolPackage) -> usize {
        match package.sign_ins.get(&self.account.credential_id) {
            Some(sign_ins) if self.account.tool == AccountToolKind::Antigravity => {
                self.account.concurrency_cap.min(*sign_ins)
            }
            Some(sign_ins) => *sign_ins,
            None => self.account.concurrency_cap,
        }
    }
}

impl PoolState {
    fn home<'a>(&'a self, package: &'a PoolPackage) -> Option<&'a AccountId> {
        package
            .pin
            .as_ref()
            .or_else(|| self.sticky_accounts.get(&package.run_id))
            .or_else(|| self.run_sign_ins.get(&package.run_id).map(|home| &home.account_id))
    }

    fn reconcile_config(&mut self, baseline: &Self) -> Result<()> {
        if self.version != POOL_STATE_VERSION {
            return Err(unavailable());
        }
        let mut updated = Vec::with_capacity(baseline.accounts.len());
        for expected in &baseline.accounts {
            let Some(stored) =
                self.accounts.iter().find(|entry| entry.account.id == expected.account.id)
            else {
                updated.push(expected.clone());
                continue;
            };
            if stored.account.credential_id != expected.account.credential_id
                || stored.account.tool != expected.account.tool
            {
                return Err(unavailable());
            }
            let mut entry = stored.clone();
            entry.account = expected.account.clone();
            entry.enabled = expected.enabled;
            updated.push(entry);
        }
        if self.accounts.iter().any(|entry| {
            !updated.iter().any(|current| current.account.id == entry.account.id) && entry.held > 0
        }) {
            return Err(unavailable());
        }
        self.accounts = updated;
        self.sticky_accounts.retain(|_, account_id| {
            self.accounts.iter().any(|entry| &entry.account.id == account_id)
        });
        self.run_sign_ins.retain(|_, home| {
            self.accounts.iter().any(|entry| entry.account.id == home.account_id)
        });
        self.validate_structure()
    }

    fn validate_structure(&self) -> Result<()> {
        if self.version != POOL_STATE_VERSION
            || self.accounts.is_empty()
            || self.accounts.len() > MAX_ACCOUNTS
            || self.accounts.iter().enumerate().any(|(index, entry)| {
                entry.account.concurrency_cap == 0
                    || entry.account.model_families.is_empty()
                    || entry.account.model_families.len() > MAX_MODEL_FAMILIES_PER_ACCOUNT
                    || entry.account.model_families.iter().enumerate().any(
                        |(family_index, family)| {
                            entry.account.model_families[..family_index].contains(family)
                        },
                    )
                    || entry.last_limited_ms.is_some_and(|at| at < 0)
                    || self.accounts[..index]
                        .iter()
                        .any(|prior| prior.account.id == entry.account.id)
            })
        {
            return Err(unavailable());
        }
        for entry in &self.accounts {
            for family in &entry.account.model_families {
                ModelField::new(family.clone()).map_err(|_| unavailable())?;
            }
            let held =
                self.leases.values().filter(|lease| lease.account_id == entry.account.id).count();
            if held != entry.held {
                return Err(unavailable());
            }
        }
        if self.leases.values().any(|lease| {
            lease.generation == 0
                || lease.generation > self.next_generation
                || self.completed.contains(&lease.run_id)
                || self.leases.get(&lease.run_id) != Some(lease)
                || !self.accounts.iter().any(|entry| entry.account.id == lease.account_id)
        }) || self.sign_in_leases.iter().any(|run_id| !self.leases.contains_key(run_id))
            || self.sticky_accounts.iter().any(|(run_id, account_id)| {
                self.completed.contains(run_id)
                    || !self.accounts.iter().any(|entry| &entry.account.id == account_id)
            })
        {
            return Err(unavailable());
        }
        Ok(())
    }

    fn refresh(&mut self, now: i64) {
        for entry in &mut self.accounts {
            if entry.cooling.is_some_and(|until| now >= until.at_ms()) {
                entry.cooling = None;
            }
        }
    }

    fn acquire(&mut self, package: &PoolPackage) -> Result<PoolAdmission> {
        if package.model_family.trim().is_empty()
            || self.leases.contains_key(&package.run_id)
            || self.completed.contains(&package.run_id)
        {
            return Err(invalid(InvalidRequestSite::PoolPackageInvalid));
        }
        let pin = self.home(package);
        let (unsigned, eligible): (Vec<usize>, Vec<usize>) = self
            .accounts
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.enabled && entry.account.admits(&package.model_family, pin))
            .map(|(index, _)| index)
            .partition(|index| self.accounts[*index].limit(package) == 0);
        if eligible.is_empty() {
            if let Some(index) = unsigned.first() {
                let account = &self.accounts[*index].account;
                return Err(Error::AgentRun {
                    reason: AgentRunError::VmSignInRequired {
                        account: account.credential_id.to_string(),
                        tool: account.tool,
                    },
                });
            }
            if pin.is_none() && self.only_key_accounts_await_a_preference(&package.model_family) {
                return Err(Error::AgentTooling {
                    reason: AgentToolingRejection::KeyAccountAnswerRequired,
                });
            }
            return Err(invalid(InvalidRequestSite::PoolNoEligibleAccount));
        }
        let chosen = if pin.is_some() {
            let index = eligible[0];
            let entry = &self.accounts[index];
            if entry.cooling.is_some() || self.free(entry, package) == 0 {
                return Ok(PoolAdmission::Queued);
            }
            index
        } else {
            let available = eligible
                .iter()
                .copied()
                .filter(|index| {
                    let entry = &self.accounts[*index];
                    entry.cooling.is_none() && self.free(entry, package) > 0
                })
                .max_by(|left, right| {
                    let a = &self.accounts[*left];
                    let b = &self.accounts[*right];
                    b.account
                        .preference
                        .cmp(&a.account.preference)
                        .then_with(|| self.free(a, package).cmp(&self.free(b, package)))
                        .then_with(|| b.last_limited_ms.cmp(&a.last_limited_ms))
                        .then_with(|| b.account.id.cmp(&a.account.id))
                });
            match available {
                Some(index) => index,
                None if !package.wait_for_cooling
                    && eligible.iter().all(|index| self.accounts[*index].cooling.is_some()) =>
                {
                    return Err(Error::AgentRun { reason: AgentRunError::PoolCooling });
                }
                None => return Ok(PoolAdmission::Queued),
            }
        };
        self.next_generation = self.next_generation.checked_add(1).ok_or_else(unavailable)?;
        let entry = &mut self.accounts[chosen];
        entry.held = entry.held.checked_add(1).ok_or_else(unavailable)?;
        let lease = AccountLease {
            run_id: package.run_id,
            account_id: entry.account.id.clone(),
            generation: self.next_generation,
        };
        self.leases.insert(package.run_id, lease.clone());
        if package.sign_ins.contains_key(&self.accounts[chosen].account.credential_id) {
            self.sign_in_leases.insert(package.run_id);
        }
        Ok(PoolAdmission::Leased(lease))
    }

    fn sign_ins_in_use(&self, account: &AccountId) -> usize {
        self.leases
            .values()
            .filter(|lease| {
                &lease.account_id == account && self.sign_in_leases.contains(&lease.run_id)
            })
            .count()
    }

    fn free(&self, entry: &AccountState, package: &PoolPackage) -> usize {
        let signed_in = self.sign_ins_in_use(&entry.account.id);
        let used = if package.sign_ins.contains_key(&entry.account.credential_id) {
            signed_in
        } else {
            entry.held.saturating_sub(signed_in)
        };
        entry.limit(package).saturating_sub(used)
    }

    fn only_key_accounts_await_a_preference(&self, model_family: &str) -> bool {
        let mut matching = self
            .accounts
            .iter()
            .filter(|entry| {
                entry.enabled
                    && entry.account.model_families.iter().any(|family| family == model_family)
            })
            .peekable();
        matching.peek().is_some()
            && matching.all(|entry| entry.account.preference == AccountPreference::PinnedOnly)
    }

    fn check_lease(&self, lease: &AccountLease) -> Result<()> {
        if self.leases.get(&lease.run_id) != Some(lease) {
            return Err(invalid(InvalidRequestSite::PoolLeaseNotHeld));
        }
        Ok(())
    }

    fn release(&mut self, lease: &AccountLease) -> Result<()> {
        self.check_lease(lease)?;
        let entry = self
            .accounts
            .iter_mut()
            .find(|entry| entry.account.id == lease.account_id)
            .ok_or_else(unavailable)?;
        entry.held = entry.held.checked_sub(1).ok_or_else(unavailable)?;
        self.leases.remove(&lease.run_id);
        self.sign_in_leases.remove(&lease.run_id);
        Ok(())
    }
}
