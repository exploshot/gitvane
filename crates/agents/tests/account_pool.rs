use agents::{
    AccountLease, AccountLeaseGuard, AccountPool, AccountPoolClock, CoolingUntil,
    MAX_POOL_BACKOFF_MS, MIN_POOL_BACKOFF_MS, ModelAccount, PoolAdmission, PoolPackage,
};
use diesel::prelude::*;
use diesel::sql_types::BigInt;
use shared_errors::{AgentRunError, Error, InvalidRequestSite, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_history::PoolHistoryRetentionSettings;
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{LimitKind, LimitSignal, PositiveTimestamp, ResetTime};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use store::{
    AccountRegistryMutation, MAX_POOL_CAPACITY_SAMPLE_LIMIT, SqlStore, open_app_sql_store,
};

const FIRST_ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
const SECOND_ACCOUNT: &str = "00000000-0000-0000-0000-000000000002";
const MODEL_FAMILY: &str = "claude";
const NOW_MS: i64 = 10_000;
const RESET_MS: i64 = 20_000;
const CAP: usize = 2;
const SAMPLE_LIMIT: u32 = 2;
const ACCOUNT_COUNT: usize = 2;
const RUN_ID_BYTES: usize = 16;
const FIRST_RUN_ID: u8 = 1;
const SECOND_RUN_ID: u8 = 2;
const QUEUED_ID: u8 = 5;
const RUN_IDS: [u8; 4] = [1, 2, 3, 4];
const INITIAL_SAMPLE_COUNT: i64 = 0;
const ACQUIRED_SAMPLE_COUNT: i64 = 1;
const LIMITED_SAMPLE_COUNT: i64 = 2;
const REFRESHED_SAMPLE_COUNT: i64 = 3;

#[derive(QueryableByName)]
struct SampleCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

fn sample_count(directory: &std::path::Path) -> i64 {
    let path = store::sql_database_path(directory);
    let mut connection = diesel::SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("database connection");
    let row: SampleCount =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .expect("sample count");
    row.count
}

struct FakeClock(AtomicI64);

#[derive(Default)]
struct FakeVendorLane {
    attempts: Vec<(AgentRunId, AccountId)>,
    completed: HashSet<AgentRunId>,
}

impl FakeVendorLane {
    fn run(&mut self, lease: &AccountLease) -> Option<LimitSignal> {
        self.attempts.push((lease.run_id, lease.account_id.clone()));
        if self.attempts.len() == 1 {
            Some(stated_limit())
        } else {
            self.completed.insert(lease.run_id);
            None
        }
    }
}

impl FakeClock {
    fn set(&self, at_ms: i64) {
        self.0.store(at_ms, Ordering::SeqCst);
    }
}

impl AccountPoolClock for FakeClock {
    fn now_ms(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

#[test]
fn capacity_sample_retention_requires_a_positive_bound() {
    let (registry, accounts) = definitions();
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let pool = AccountPool::new(&registry, accounts, clock).expect("pool");
    assert!(pool.with_capacity_sample_limit(0).is_err());
    let (registry, accounts) = definitions();
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let pool = AccountPool::new(&registry, accounts, clock).expect("pool");
    assert!(pool.with_capacity_sample_limit(MAX_POOL_CAPACITY_SAMPLE_LIMIT + 1).is_err());
    let (registry, accounts) = definitions();
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let pool = AccountPool::new(&registry, accounts, clock).expect("pool");
    assert!(pool.with_capacity_sample_limit(SAMPLE_LIMIT).is_ok());
}

#[test]
fn durable_pool_samples_only_when_state_changes() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    let pool =
        AccountPool::new_durable(&registry, accounts, clock.clone(), store).expect("durable pool");
    let first_package = package(FIRST_RUN_ID, Some(FIRST_ACCOUNT), true);
    assert_eq!(pool.snapshot().expect("snapshot").len(), ACCOUNT_COUNT);
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), ACCOUNT_COUNT * CAP);
    assert_eq!(pool.cooling_until(&account_id(FIRST_ACCOUNT)).expect("cooling"), None);
    assert_eq!(sample_count(directory.path()), INITIAL_SAMPLE_COUNT);

    let first = lease(pool.acquire(&first_package).expect("lease"));
    assert_eq!(sample_count(directory.path()), ACQUIRED_SAMPLE_COUNT);
    assert_eq!(pool.snapshot().expect("snapshot").len(), ACCOUNT_COUNT);
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), ACCOUNT_COUNT * CAP);
    assert_eq!(pool.cooling_until(&account_id(FIRST_ACCOUNT)).expect("cooling"), None);
    assert_eq!(sample_count(directory.path()), ACQUIRED_SAMPLE_COUNT);

    assert_eq!(
        pool.limited(&first, &first_package, &stated_limit()).expect("limit"),
        PoolAdmission::Queued
    );
    assert_eq!(sample_count(directory.path()), LIMITED_SAMPLE_COUNT);
    assert!(pool.cooling_until(&account_id(FIRST_ACCOUNT)).expect("cooling").is_some());
    assert_eq!(sample_count(directory.path()), LIMITED_SAMPLE_COUNT);

    clock.set(RESET_MS);
    assert_eq!(pool.snapshot().expect("refresh").len(), ACCOUNT_COUNT);
    assert_eq!(sample_count(directory.path()), REFRESHED_SAMPLE_COUNT);
    assert_eq!(pool.cooling_until(&account_id(FIRST_ACCOUNT)).expect("cooling"), None);
    assert_eq!(sample_count(directory.path()), REFRESHED_SAMPLE_COUNT);
}

#[test]
fn stale_registry_reconciliation_skips_newer_leased_account() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (latest_registry, accounts) = definitions();
    let first_profile = latest_registry.accounts()[0].clone();
    let second_profile = latest_registry.accounts()[1].clone();
    let stale_registry = AccountRegistry::new(vec![first_profile.clone()], Vec::new(), Vec::new())
        .expect("first registry");
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty registry");
    let (_, stale_revision) = store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(first_profile))
        .expect("first account");
    let (_, latest_revision) = store
        .mutate_configured_account_registry(
            stale_revision.clone(),
            AccountRegistryMutation::Add(second_profile),
        )
        .expect("second account");
    let pool = AccountPool::new_durable_at_revision(
        &latest_registry,
        accounts.clone(),
        clock.clone(),
        Arc::clone(&store),
        latest_revision,
    )
    .expect("latest reconciliation")
    .expect("latest registry");
    let latest_state = store.load_model_account_pool_state().expect("latest pool state");
    let stale_unguarded = AccountPool::new_durable(
        &stale_registry,
        vec![accounts[0].clone()],
        clock.clone(),
        Arc::clone(&store),
    );
    assert!(matches!(stale_unguarded, Err(Error::AgentRun { reason: AgentRunError::Persistence })));
    assert_eq!(store.load_model_account_pool_state().expect("preserved pool"), latest_state);

    let _lease = lease(
        pool.acquire(&package(SECOND_RUN_ID, Some(SECOND_ACCOUNT), true))
            .expect("second account lease"),
    );
    let latest_state = store.load_model_account_pool_state().expect("latest pool state");

    let stale = AccountPool::new_durable_at_revision(
        &stale_registry,
        vec![accounts[0].clone()],
        clock,
        Arc::clone(&store),
        stale_revision,
    )
    .expect("stale reconciliation");
    assert!(stale.is_none());
    assert_eq!(store.load_model_account_pool_state().expect("preserved pool"), latest_state);
}

#[test]
fn configured_pool_history_retention_survives_restart() {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let settings = PoolHistoryRetentionSettings {
        terminal_run_age_ms: NOW_MS,
        max_terminal_runs: 1,
        binding_age_ms: Some(NOW_MS),
        max_bindings: Some(2),
        capacity_sample_limit: SAMPLE_LIMIT,
    };
    store.set_pool_history_retention(settings).expect("configured policy");
    let (registry, accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let pool = AccountPool::new_durable(&registry, accounts, clock.clone(), Arc::clone(&store))
        .expect("configured pool");
    let first = lease(pool.acquire(&package(FIRST_RUN_ID, None, true)).expect("first lease"));
    pool.release(&first).expect("first release");
    drop(pool);
    drop(store);
    let reopened = Arc::new(open_app_sql_store(directory.path()).expect("reopened store"));
    assert_eq!(reopened.load_pool_history_retention().expect("persisted policy"), settings);
    let pool = AccountPool::load_existing(Arc::clone(&reopened), clock)
        .expect("reopened pool")
        .expect("saved pool");
    for run in [SECOND_RUN_ID, QUEUED_ID] {
        let held = lease(pool.acquire(&package(run, None, true)).expect("lease"));
        pool.release(&held).expect("release");
    }
    assert_eq!(sample_count(directory.path()), i64::from(SAMPLE_LIMIT));
    let mut connection = diesel::SqliteConnection::establish(
        store::sql_database_path(directory.path()).to_str().expect("database path"),
    )
    .expect("connection");
    for (index, run) in [FIRST_RUN_ID, SECOND_RUN_ID].into_iter().enumerate() {
        diesel::sql_query("INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES (?, 'group', 'repository', 'local_task', 'task', 'completed', 'direct_process', 0, 0, 'none', ?, ?)")
            .bind::<diesel::sql_types::Text, _>(AgentRunId::from_bytes([run; RUN_ID_BYTES]).to_hex())
            .bind::<BigInt, _>(NOW_MS + index as i64)
            .bind::<BigInt, _>(NOW_MS + index as i64)
            .execute(&mut connection)
            .expect("terminal run");
    }
    drop(connection);
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let outcome = runtime
        .block_on(reopened.sweep_configured_agent_retention(
            directory.path(),
            NOW_MS + 2,
            store::AGENT_RETENTION_BATCH_MAX,
        ))
        .expect("configured sweep");
    assert_eq!(outcome.removed_runs, 1);
}

fn account_id(raw: &str) -> AccountId {
    AccountId::try_from(raw.to_owned()).expect("valid account")
}

fn definitions() -> (AccountRegistry, Vec<ModelAccount>) {
    let profiles: Vec<_> = [FIRST_ACCOUNT, SECOND_ACCOUNT]
        .into_iter()
        .map(|raw| AccountProfile {
            id: account_id(raw),
            tool: AccountToolKind::ClaudeCode,
            label: raw.to_owned(),
            credential: AccountCredentialReference::SubscriptionProfile,
            enabled: true,
            concurrency_cap: CAP,
            created_at_unix_seconds: 1,
            updated_at_unix_seconds: 1,
        })
        .collect();
    assert_eq!(profiles.len(), ACCOUNT_COUNT);
    let accounts = profiles
        .iter()
        .map(|profile| ModelAccount {
            id: profile.id.clone(),
            credential_id: profile.id.clone(),
            tool: profile.tool,
            enabled: true,
            concurrency_cap: CAP,
            model_families: vec![MODEL_FAMILY.to_owned()],
        })
        .collect();
    let registry = AccountRegistry::new(profiles, Vec::new(), Vec::new()).expect("registry");
    (registry, accounts)
}

fn fixture() -> (AccountPool, Arc<FakeClock>) {
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, accounts) = definitions();
    let pool = AccountPool::new(&registry, accounts, clock.clone()).expect("pool");
    (pool, clock)
}

fn persist_registry(store: &SqlStore, registry: &AccountRegistry) {
    assert_eq!(registry.accounts().len(), ACCOUNT_COUNT);
    let (_, mut revision) = store.load_configured_account_registry_revision().expect("empty");
    for profile in registry.accounts() {
        revision = store
            .mutate_configured_account_registry(
                revision,
                AccountRegistryMutation::Add(profile.clone()),
            )
            .expect("account persisted")
            .1;
    }
}

fn package(id: u8, pin: Option<&str>, wait_for_cooling: bool) -> PoolPackage {
    PoolPackage::new(
        AgentRunId::from_bytes([id; RUN_ID_BYTES]),
        MODEL_FAMILY.to_owned(),
        pin.map(account_id),
        wait_for_cooling,
    )
    .expect("package")
}

fn lease(admission: PoolAdmission) -> AccountLease {
    match admission {
        PoolAdmission::Leased(lease) => lease,
        PoolAdmission::Queued => panic!("expected lease"),
    }
}

fn stated_limit() -> LimitSignal {
    LimitSignal::new(
        LimitKind::Rate,
        ResetTime::Stated { at_ms: PositiveTimestamp::new(RESET_MS).expect("reset") },
        "fake_vendor".to_owned(),
    )
    .expect("signal")
}

#[test]
fn accounts_times_cap_run_and_next_queues() {
    let (pool, _) = fixture();
    let mut leases = Vec::new();
    assert_eq!(RUN_IDS.len(), ACCOUNT_COUNT * CAP);
    for id in RUN_IDS {
        leases.push(lease(pool.acquire(&package(id, None, true)).expect("admit")));
    }
    assert_eq!(leases.len(), ACCOUNT_COUNT * CAP);
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), ACCOUNT_COUNT * CAP);
    assert_eq!(
        pool.acquire(&package(QUEUED_ID, None, true)).expect("queue"),
        PoolAdmission::Queued
    );
    assert_eq!(
        leases.iter().filter(|item| item.account_id == account_id(FIRST_ACCOUNT)).count(),
        CAP
    );
    assert_eq!(
        leases.iter().filter(|item| item.account_id == account_id(SECOND_ACCOUNT)).count(),
        CAP
    );
}

#[test]
fn queued_dispatch_waits_for_its_own_account_lease_handoff() {
    let (pool, _) = fixture();
    let request = package(FIRST_RUN_ID, None, true);
    let first = lease(pool.acquire(&request).expect("initial lease"));
    assert!(matches!(
        pool.acquire(&request),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::PoolPackageInvalid }
        })
    ));
    assert_eq!(pool.acquire_for_dispatch(&request).expect("queued handoff"), PoolAdmission::Queued);
    pool.release(&first).expect("release handoff lease");
    let resumed = lease(pool.acquire_for_dispatch(&request).expect("dispatch after handoff"));
    assert_eq!(resumed.run_id, first.run_id);
    pool.release(&resumed).expect("release resumed lease");
}

#[test]
fn vendor_429_requeues_to_another_account_and_completes_once() {
    let (pool, _) = fixture();
    let package = package(FIRST_RUN_ID, None, true).enable_fallback_on_limit();
    let mut vendor = FakeVendorLane::default();
    let first = lease(pool.acquire(&package).expect("first"));
    let signal = vendor.run(&first).expect("fake 429");
    let second = lease(pool.limited(&first, &package, &signal).expect("requeue"));
    assert_ne!(first.account_id, second.account_id);
    assert_ne!(first.generation, second.generation);
    assert_eq!(vendor.run(&second), None);
    pool.complete(&second).expect("complete");
    assert_eq!(vendor.attempts.len(), 2);
    assert_eq!(vendor.completed.len(), 1);
    assert!(vendor.completed.contains(&package.run_id));
    assert!(pool.complete(&second).is_err());
    assert!(pool.acquire(&package).is_err());
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), CAP);
}

#[test]
fn default_limit_handling_resumes_the_same_account_after_reset() {
    let (pool, clock) = fixture();
    let first_package = package(FIRST_RUN_ID, None, true);
    let first = lease(pool.acquire(&first_package).expect("first"));
    assert_eq!(
        pool.limited(&first, &first_package, &stated_limit()).expect("cool"),
        PoolAdmission::Queued
    );
    let available = lease(pool.acquire(&package(SECOND_RUN_ID, None, true)).expect("available"));
    assert_ne!(available.account_id, first.account_id);
    clock.set(RESET_MS);
    let resumed = lease(pool.acquire(&first_package).expect("resumed"));
    assert_eq!(resumed.account_id, first.account_id);
}

#[test]
fn equal_headroom_prefers_the_least_recently_limited_account() {
    let (pool, clock) = fixture();
    let first_package = package(FIRST_RUN_ID, Some(FIRST_ACCOUNT), true);
    let first = lease(pool.acquire(&first_package).expect("first"));
    assert_eq!(
        pool.limited(&first, &first_package, &stated_limit()).expect("limit"),
        PoolAdmission::Queued
    );
    clock.set(RESET_MS);
    let chosen = lease(pool.acquire(&package(SECOND_RUN_ID, None, true)).expect("chosen"));
    assert_eq!(chosen.account_id, account_id(SECOND_ACCOUNT));
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), ACCOUNT_COUNT * CAP);
}

#[test]
fn cooling_expires_at_the_stated_reset() {
    let (pool, clock) = fixture();
    let package = package(1, Some(FIRST_ACCOUNT), true);
    let first = lease(pool.acquire(&package).expect("first"));
    assert_eq!(
        pool.limited(&first, &package, &stated_limit()).expect("cool"),
        PoolAdmission::Queued
    );
    assert_eq!(
        pool.cooling_until(&account_id(FIRST_ACCOUNT)).expect("cooling"),
        Some(CoolingUntil::Stated(PositiveTimestamp::new(RESET_MS).expect("reset")))
    );
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), CAP);
    clock.set(RESET_MS - 1);
    assert_eq!(pool.acquire(&package).expect("before reset"), PoolAdmission::Queued);
    clock.set(RESET_MS);
    let next = lease(pool.acquire(&package).expect("at reset"));
    assert_eq!(next.account_id, account_id(FIRST_ACCOUNT));
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), ACCOUNT_COUNT * CAP);
}

#[test]
fn pinned_package_waits_while_its_account_cools() {
    let (pool, _) = fixture();
    let pinned = package(1, Some(FIRST_ACCOUNT), false);
    let first = lease(pool.acquire(&pinned).expect("first"));
    assert_eq!(
        pool.limited(&first, &pinned, &stated_limit()).expect("wait"),
        PoolAdmission::Queued
    );
    assert_eq!(pool.acquire(&pinned).expect("wait"), PoolAdmission::Queued);
    let other = lease(pool.acquire(&package(2, None, true)).expect("other"));
    assert_eq!(other.account_id, account_id(SECOND_ACCOUNT));
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), CAP);
}

#[test]
fn cancelling_a_package_releases_its_account_lease() {
    let (pool, _) = fixture();
    let first = lease(pool.acquire(&package(1, Some(FIRST_ACCOUNT), true)).expect("first"));
    let second = lease(pool.acquire(&package(2, Some(FIRST_ACCOUNT), true)).expect("second"));
    assert_ne!(first.run_id, second.run_id);
    assert_eq!(
        pool.acquire(&package(3, Some(FIRST_ACCOUNT), true)).expect("queue"),
        PoolAdmission::Queued
    );
    pool.cancel(first.run_id).expect("cancel");
    let replacement =
        lease(pool.acquire(&package(3, Some(FIRST_ACCOUNT), true)).expect("replacement"));
    assert_eq!(replacement.account_id, first.account_id);
    assert!(pool.acquire(&package(1, Some(FIRST_ACCOUNT), true)).is_err());
}

#[test]
fn crash_reconciliation_releases_only_stale_leases() {
    let (pool, _) = fixture();
    let lost = lease(pool.acquire(&package(1, Some(FIRST_ACCOUNT), true)).expect("lost"));
    let live = lease(pool.acquire(&package(2, Some(FIRST_ACCOUNT), true)).expect("live"));
    let live_agents = HashSet::from([live.run_id]);
    assert_eq!(live_agents.len(), 1);
    assert_eq!(pool.reconcile(&live_agents).expect("reconcile"), 1);
    let replacement =
        lease(pool.acquire(&package(3, Some(FIRST_ACCOUNT), true)).expect("replacement"));
    assert_eq!(replacement.account_id, lost.account_id);
    assert!(pool.complete(&lost).is_err());
    assert_eq!(
        pool.acquire(&package(4, Some(FIRST_ACCOUNT), true)).expect("queue"),
        PoolAdmission::Queued
    );
}

#[test]
fn durable_restart_reconciles_held_leases_against_live_agents() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    let pool = AccountPool::new_durable(&registry, accounts, clock.clone(), store.clone())
        .expect("durable pool");
    let lost = lease(pool.acquire(&package(1, Some(FIRST_ACCOUNT), true)).expect("lost"));
    let live = lease(pool.acquire(&package(2, Some(FIRST_ACCOUNT), true)).expect("live"));
    assert_ne!(lost.run_id, live.run_id);
    drop(pool);
    let restored =
        AccountPool::load_existing(store, clock).expect("load pool").expect("restored pool");
    let live_agents = HashSet::from([live.run_id]);
    assert_eq!(live_agents.len(), 1);
    assert_eq!(restored.reconcile(&live_agents).expect("reconcile"), 1);
    let replacement =
        lease(restored.acquire(&package(3, Some(FIRST_ACCOUNT), true)).expect("replacement"));
    assert_eq!(replacement.account_id, lost.account_id);
    assert!(restored.complete(&lost).is_err());
}

#[test]
fn durable_pool_applies_changed_account_capacity_and_enabled_state() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, mut accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    let initial =
        AccountPool::new_durable(&registry, accounts.clone(), clock.clone(), store.clone())
            .expect("initial pool");
    assert_eq!(initial.capacity(MODEL_FAMILY).expect("initial capacity"), ACCOUNT_COUNT * CAP);
    drop(initial);
    accounts[0].concurrency_cap = 1;
    accounts[1].enabled = false;
    let restored =
        AccountPool::new_durable(&registry, accounts, clock, store).expect("updated pool");
    assert_eq!(restored.capacity(MODEL_FAMILY).expect("updated capacity"), 1);
}

#[test]
fn lowering_cap_below_live_leases_queues_next_admission() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, mut accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    accounts[1].enabled = false;
    let pool =
        AccountPool::new_durable(&registry, accounts.clone(), clock.clone(), Arc::clone(&store))
            .expect("initial pool");
    let first = lease(
        pool.acquire(&package(FIRST_RUN_ID, Some(FIRST_ACCOUNT), true)).expect("first lease"),
    );
    let second = lease(
        pool.acquire(&package(SECOND_RUN_ID, Some(FIRST_ACCOUNT), true)).expect("second lease"),
    );
    accounts[0].concurrency_cap = 1;
    let updated = AccountPool::new_durable(&registry, accounts, clock, store).expect("lowered cap");
    assert_eq!(updated.snapshot().expect("snapshot")[0].running, CAP);
    assert_eq!(
        updated.acquire(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("queued"),
        PoolAdmission::Queued
    );
    updated.release(&first).expect("release first");
    assert_eq!(
        updated.acquire(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("still queued"),
        PoolAdmission::Queued
    );
    updated.release(&second).expect("release second");
    assert!(matches!(
        updated.acquire(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("admitted"),
        PoolAdmission::Leased(_)
    ));
}

#[test]
fn no_wait_errors_only_when_every_eligible_account_cools() {
    let (pool, _) = fixture();
    let first_package = package(1, Some(FIRST_ACCOUNT), true);
    let second_package = package(2, Some(SECOND_ACCOUNT), true);
    let first = lease(pool.acquire(&first_package).expect("first"));
    let second = lease(pool.acquire(&second_package).expect("second"));
    assert_eq!(
        pool.limited(&first, &first_package, &stated_limit()).expect("first cool"),
        PoolAdmission::Queued
    );
    assert_eq!(
        pool.limited(&second, &second_package, &stated_limit()).expect("second cool"),
        PoolAdmission::Queued
    );
    let result = pool.acquire(&package(3, None, false));
    assert!(matches!(result, Err(Error::AgentRun { reason: AgentRunError::PoolCooling })));
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), 0);
}

#[test]
fn absent_vendor_reset_uses_a_typed_estimate() {
    let (pool, _) = fixture();
    let package = package(1, Some(FIRST_ACCOUNT), true);
    let first = lease(pool.acquire(&package).expect("first"));
    let signal = LimitSignal::new(LimitKind::Quota, ResetTime::Absent, "fake_vendor".to_owned())
        .expect("signal");
    assert_eq!(pool.limited(&first, &package, &signal).expect("cool"), PoolAdmission::Queued);
    assert_eq!(
        pool.cooling_until(&account_id(FIRST_ACCOUNT)).expect("cooling"),
        Some(CoolingUntil::Estimated(
            PositiveTimestamp::new(NOW_MS + MIN_POOL_BACKOFF_MS).expect("estimate")
        ))
    );
}

#[test]
fn dropping_a_held_account_lease_releases_capacity() {
    let (pool, _) = fixture();
    let pool = Arc::new(pool);
    let first_package = package(FIRST_RUN_ID, Some(FIRST_ACCOUNT), true);
    let first = lease(pool.acquire(&first_package).expect("first"));
    let guard = AccountLeaseGuard::new(Arc::clone(&pool), first);
    let second =
        lease(pool.acquire(&package(SECOND_RUN_ID, Some(FIRST_ACCOUNT), true)).expect("second"));
    assert_eq!(
        pool.acquire(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("queued"),
        PoolAdmission::Queued
    );
    drop(guard);
    let replacement =
        lease(pool.acquire(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("replacement"));
    assert_eq!(replacement.account_id, second.account_id);
}

#[test]
fn vendor_stated_reset_is_preserved_beyond_estimated_backoff() {
    let (pool, _) = fixture();
    let package = package(FIRST_RUN_ID, Some(FIRST_ACCOUNT), true);
    let first = lease(pool.acquire(&package).expect("first"));
    let distant_reset = NOW_MS + MAX_POOL_BACKOFF_MS + MAX_POOL_BACKOFF_MS;
    let signal = LimitSignal::new(
        LimitKind::Rate,
        ResetTime::Stated { at_ms: PositiveTimestamp::new(distant_reset).expect("reset") },
        "fake_vendor".to_owned(),
    )
    .expect("signal");
    assert_eq!(pool.limited(&first, &package, &signal).expect("limited"), PoolAdmission::Queued);
    assert_eq!(
        pool.cooling_until(&account_id(FIRST_ACCOUNT)).expect("cooling"),
        Some(CoolingUntil::Stated(PositiveTimestamp::new(distant_reset).expect("stated reset")))
    );
}

#[test]
fn earliest_reset_tracks_the_next_eligible_account() {
    let (pool, clock) = fixture();
    let accounts = [FIRST_ACCOUNT, SECOND_ACCOUNT];
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    let resets = [RESET_MS + MIN_POOL_BACKOFF_MS, RESET_MS];
    assert_eq!(resets.len(), ACCOUNT_COUNT);
    for (index, account) in accounts.iter().enumerate() {
        let package = package(RUN_IDS[index], Some(account), true);
        let first = lease(pool.acquire(&package).expect("lease"));
        let signal = LimitSignal::new(
            LimitKind::Rate,
            ResetTime::Stated { at_ms: PositiveTimestamp::new(resets[index]).expect("reset") },
            "fake_vendor".to_owned(),
        )
        .expect("signal");
        assert_eq!(pool.limited(&first, &package, &signal).expect("cool"), PoolAdmission::Queued);
    }
    let unpinned = package(QUEUED_ID, None, true);
    assert_eq!(
        pool.earliest_reset(&unpinned).expect("earliest"),
        Some(CoolingUntil::Stated(PositiveTimestamp::new(RESET_MS).expect("reset")))
    );
    assert_eq!(
        pool.earliest_reset(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("pinned reset"),
        Some(CoolingUntil::Stated(
            PositiveTimestamp::new(RESET_MS + MIN_POOL_BACKOFF_MS).expect("reset")
        ))
    );
    clock.set(RESET_MS);
    assert_eq!(pool.earliest_reset(&unpinned).expect("refreshed"), None);
    assert_eq!(
        pool.earliest_reset(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("pinned reset"),
        Some(CoolingUntil::Stated(
            PositiveTimestamp::new(RESET_MS + MIN_POOL_BACKOFF_MS).expect("reset")
        ))
    );
}

#[test]
fn durable_instances_admit_one_last_slot_once() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, mut accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    accounts[0].concurrency_cap = 1;
    accounts[1].enabled = false;
    let first = AccountPool::new_durable(&registry, accounts.clone(), clock.clone(), store.clone())
        .expect("first instance");
    let second =
        AccountPool::new_durable(&registry, accounts, clock, store).expect("second instance");
    let held = lease(first.acquire(&package(FIRST_RUN_ID, None, true)).expect("first lease"));
    assert_eq!(
        second.acquire(&package(SECOND_RUN_ID, None, true)).expect("second admission"),
        PoolAdmission::Queued
    );
    first.release(&held).expect("release");
    let next = lease(second.acquire(&package(SECOND_RUN_ID, None, true)).expect("new lease"));
    assert_eq!(next.account_id, held.account_id);
}

#[test]
fn unconfirmed_stop_keeps_durable_lease_until_reconciliation() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, mut accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    accounts[0].concurrency_cap = 1;
    accounts[1].enabled = false;
    let pool = Arc::new(
        AccountPool::new_durable(&registry, accounts, clock.clone(), store.clone())
            .expect("durable pool"),
    );
    let held = lease(pool.acquire(&package(FIRST_RUN_ID, None, true)).expect("lease"));
    let mut guard = AccountLeaseGuard::new(Arc::clone(&pool), held.clone());
    guard.preserve_for_recovery().expect("preserve");
    drop(guard);
    drop(pool);
    let restored = AccountPool::load_existing(store, clock).expect("load").expect("durable state");
    assert_eq!(
        restored.acquire(&package(SECOND_RUN_ID, None, true)).expect("before recovery"),
        PoolAdmission::Queued
    );
    let live = HashSet::from([held.run_id]);
    assert_eq!(live.len(), 1);
    assert_eq!(restored.reconcile(&live).expect("unconfirmed recovery"), 0);
    assert_eq!(restored.reconcile(&HashSet::new()).expect("confirmed recovery"), 1);
    assert!(matches!(
        restored.acquire(&package(SECOND_RUN_ID, None, true)).expect("after recovery"),
        PoolAdmission::Leased(_)
    ));
}

#[test]
fn all_cooling_after_a_limit_releases_the_guard_and_reports_the_limit() {
    let (pool, _) = fixture();
    let pool = Arc::new(pool);
    let first_package = package(FIRST_RUN_ID, None, false).enable_fallback_on_limit();
    let first = lease(pool.acquire(&first_package).expect("first"));
    let second_package = package(SECOND_RUN_ID, Some(SECOND_ACCOUNT), true);
    let second = lease(pool.acquire(&second_package).expect("second"));
    assert_eq!(
        pool.limited(&second, &second_package, &stated_limit()).expect("second limit"),
        PoolAdmission::Queued
    );
    let mut guard = AccountLeaseGuard::new(Arc::clone(&pool), first);
    assert!(matches!(
        guard.limited(&first_package, &stated_limit()),
        Err(Error::AgentRun { reason: AgentRunError::PoolCooling })
    ));
    assert!(guard.lease().is_err());
    assert_eq!(pool.capacity(MODEL_FAMILY).expect("capacity"), 0);
}
