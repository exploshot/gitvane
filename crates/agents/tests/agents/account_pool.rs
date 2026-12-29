#[path = "../../../store/tests/support/bus_seed.rs"]
mod bus_seed;
use bus_seed::{BusSeed, StoredModelPoolBinding};

use agents::{
    AccountLease, AccountLeaseGuard, AccountPool, AccountPoolClock, AccountPreference,
    CoolingUntil, MAX_POOL_BACKOFF_MS, ModelAccount, PoolAdmission, PoolPackage,
};
use shared_errors::{AgentRunError, Error, InvalidRequestSite, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
    KeyAccountUse,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{LimitKind, LimitSignal, PositiveTimestamp, ResetTime};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use store::{AccountRegistryMutation, MAX_POOL_BINDINGS_PER_RUN, SqlStore, open_app_sql_store};

const FIRST_ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
const SECOND_ACCOUNT: &str = "00000000-0000-0000-0000-000000000002";
const MODEL_FAMILY: &str = "claude";
const NOW_MS: i64 = 10_000;
const RESET_MS: i64 = 20_000;
const CAP: usize = 2;
const ACCOUNT_COUNT: usize = 2;
const RUN_ID_BYTES: usize = 16;
const FIRST_RUN_ID: u8 = 1;
const SECOND_RUN_ID: u8 = 2;
const QUEUED_ID: u8 = 5;
const RUN_IDS: [u8; 4] = [1, 2, 3, 4];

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
            key_account_use: KeyAccountUse::Unasked,
            run_limit: None,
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
            preference: AccountPreference::Included,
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

fn durable_fixture()
-> (tempfile::TempDir, Arc<SqlStore>, Arc<FakeClock>, AccountRegistry, Vec<ModelAccount>) {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let (registry, accounts) = definitions();
    persist_registry(store.as_ref(), &registry);
    (scratch, store, clock, registry, accounts)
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
fn a_virtual_machine_run_takes_the_signed_in_disks_and_then_waits() {
    let (pool, _) = fixture();
    let in_machine = |id| {
        package(id, None, true).in_virtual_machine(
            HashMap::from([(account_id(FIRST_ACCOUNT), 1), (account_id(SECOND_ACCOUNT), 0)]),
            true,
        )
    };
    assert_eq!(pool.capacity(&in_machine(QUEUED_ID)).expect("capacity"), 1);
    let taken = lease(pool.acquire(&in_machine(FIRST_RUN_ID)).expect("free sign-in"));
    assert_eq!(taken.account_id, account_id(FIRST_ACCOUNT));
    assert_eq!(pool.acquire(&in_machine(SECOND_RUN_ID)).expect("busy"), PoolAdmission::Queued);
    lease(pool.acquire(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("host run"));
    pool.release(&taken).expect("release");
    lease(pool.acquire(&in_machine(SECOND_RUN_ID)).expect("freed sign-in"));
}

#[test]
fn a_virtual_machine_run_without_a_sign_in_is_refused() {
    let (pool, _) = fixture();
    let unsigned = package(FIRST_RUN_ID, None, true).in_virtual_machine(
        HashMap::from([(account_id(FIRST_ACCOUNT), 0), (account_id(SECOND_ACCOUNT), 0)]),
        true,
    );
    assert!(matches!(
        pool.acquire(&unsigned),
        Err(Error::AgentRun { reason: AgentRunError::VmSignInRequired { .. } })
    ));
}

#[test]
fn a_virtual_machine_run_changes_the_account_at_a_limit_only_with_consent() {
    for stays in [true, false] {
        let (pool, clock) = fixture();
        let package =
            package(FIRST_RUN_ID, None, true).enable_fallback_on_limit().in_virtual_machine(
                HashMap::from([(account_id(FIRST_ACCOUNT), 1), (account_id(SECOND_ACCOUNT), 1)]),
                stays,
            );
        let first = lease(pool.acquire(&package).expect("first"));
        assert_eq!(first.account_id, account_id(FIRST_ACCOUNT));
        pool.remember_sign_in(&first, NonZeroU32::MIN).expect("remembered");

        let next = pool.limited(&first, &package, &stated_limit()).expect("limit");
        if stays {
            assert_eq!(next, PoolAdmission::Queued);
            clock.set(RESET_MS);
            let resumed = lease(pool.acquire(&package).expect("after the reset"));
            assert_eq!(resumed.account_id, account_id(FIRST_ACCOUNT));
            let number = pool.remembered_sign_in(&resumed).expect("number");
            assert_eq!(number, Some(NonZeroU32::MIN));
        } else {
            let moved = lease(next);
            assert_eq!(moved.account_id, account_id(SECOND_ACCOUNT));
            assert_eq!(pool.remembered_sign_in(&moved).expect("number"), None);
        }
    }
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
    assert_eq!(
        pool.capacity(&package(QUEUED_ID, None, true)).expect("capacity"),
        ACCOUNT_COUNT * CAP
    );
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
fn key_first_accounts_come_before_subscriptions() {
    let (registry, mut accounts) = definitions();
    accounts[0].preference = AccountPreference::KeyFirst;
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let pool = AccountPool::new(&registry, accounts, clock).expect("pool");
    let (first, second) = (account_id(FIRST_ACCOUNT), account_id(SECOND_ACCOUNT));

    let chosen: Vec<_> = RUN_IDS
        .into_iter()
        .map(|id| lease(pool.acquire(&package(id, None, true)).expect("admit")).account_id)
        .collect();
    assert_eq!(chosen, [first.clone(), first, second.clone(), second]);
}

#[test]
fn key_accounts_follow_subscriptions_and_stay_out_unless_allowed() {
    let (registry, mut accounts) = definitions();
    accounts[0].preference = AccountPreference::Metered;
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let pool = AccountPool::new(&registry, accounts.clone(), clock.clone()).expect("pool");
    let chosen: Vec<_> = RUN_IDS
        .into_iter()
        .map(|id| lease(pool.acquire(&package(id, None, true)).expect("admit")).account_id)
        .collect();
    let (first, second) = (account_id(FIRST_ACCOUNT), account_id(SECOND_ACCOUNT));
    assert_eq!(chosen, [second.clone(), second.clone(), first.clone(), first.clone()]);

    accounts[0].preference = AccountPreference::PinnedOnly;
    let pool = AccountPool::new(&registry, accounts, clock).expect("pool");
    assert_eq!(
        pool.capacity(&package(QUEUED_ID, None, true)).expect("capacity"),
        ACCOUNT_COUNT * CAP
    );
    for id in [FIRST_RUN_ID, SECOND_RUN_ID] {
        let automatic = lease(pool.acquire(&package(id, None, true)).expect("admit"));
        assert_eq!(automatic.account_id, second);
    }
    assert_eq!(
        pool.acquire(&package(QUEUED_ID, None, true)).expect("queue"),
        PoolAdmission::Queued
    );
    let pinned = pool.acquire(&package(QUEUED_ID, Some(FIRST_ACCOUNT), true)).expect("pinned");
    assert_eq!(lease(pinned).account_id, first);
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
    assert_eq!(pool.capacity(&package(QUEUED_ID, None, true)).expect("capacity"), CAP);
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
        pool.snapshot()
            .expect("pool snapshot")
            .into_iter()
            .find(|account| account.id == account_id(FIRST_ACCOUNT))
            .expect("first account")
            .cooling,
        Some(CoolingUntil::Stated(PositiveTimestamp::new(RESET_MS).expect("reset")))
    );
    assert_eq!(pool.capacity(&package(QUEUED_ID, None, true)).expect("capacity"), CAP);
    clock.set(RESET_MS - 1);
    assert_eq!(pool.acquire(&package).expect("before reset"), PoolAdmission::Queued);
    clock.set(RESET_MS);
    let next = lease(pool.acquire(&package).expect("at reset"));
    assert_eq!(next.account_id, account_id(FIRST_ACCOUNT));
    assert_eq!(
        pool.capacity(&package(QUEUED_ID, None, true)).expect("capacity"),
        ACCOUNT_COUNT * CAP
    );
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
    assert_eq!(pool.capacity(&package(QUEUED_ID, None, true)).expect("capacity"), CAP);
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
    let (_scratch, store, clock, registry, accounts) = durable_fixture();
    let pool =
        durable_pool(&registry, accounts, clock.clone(), store.clone()).expect("durable pool");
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
fn lowering_cap_below_live_leases_queues_next_admission() {
    let (_scratch, store, clock, registry, mut accounts) = durable_fixture();
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    accounts[1].enabled = false;
    let pool = durable_pool(&registry, accounts.clone(), clock.clone(), Arc::clone(&store))
        .expect("initial pool");
    let first = lease(
        pool.acquire(&package(FIRST_RUN_ID, Some(FIRST_ACCOUNT), true)).expect("first lease"),
    );
    let second = lease(
        pool.acquire(&package(SECOND_RUN_ID, Some(FIRST_ACCOUNT), true)).expect("second lease"),
    );
    accounts[0].concurrency_cap = 1;
    let updated = durable_pool(&registry, accounts, clock, store).expect("lowered cap");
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
        pool.snapshot()
            .expect("pool snapshot")
            .into_iter()
            .find(|account| account.id == account_id(FIRST_ACCOUNT))
            .expect("first account")
            .cooling,
        Some(CoolingUntil::Stated(PositiveTimestamp::new(distant_reset).expect("stated reset")))
    );
}

#[test]
fn durable_instances_admit_one_last_slot_once() {
    let (_scratch, store, clock, registry, mut accounts) = durable_fixture();
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    accounts[0].concurrency_cap = 1;
    accounts[1].enabled = false;
    let first = durable_pool(&registry, accounts.clone(), clock.clone(), store.clone())
        .expect("first instance");
    let second = durable_pool(&registry, accounts, clock, store).expect("second instance");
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
    let (_scratch, store, clock, registry, mut accounts) = durable_fixture();
    assert_eq!(accounts.len(), ACCOUNT_COUNT);
    accounts[0].concurrency_cap = 1;
    accounts[1].enabled = false;
    let pool = Arc::new(
        durable_pool(&registry, accounts, clock.clone(), store.clone()).expect("durable pool"),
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
    assert_eq!(pool.capacity(&package(QUEUED_ID, None, true)).expect("capacity"), 0);
}

#[test]
fn run_at_the_binding_cap_is_refused_without_a_lease_and_other_runs_still_admit() {
    let (scratch, store, clock, registry, accounts) = durable_fixture();
    let pool = durable_pool(&registry, accounts, clock, store).expect("durable pool");
    let capped = package(FIRST_RUN_ID, None, true);
    let bindings: Vec<_> = (0..i64::from(MAX_POOL_BINDINGS_PER_RUN) - 1)
        .map(|offset| StoredModelPoolBinding {
            run_id: capped.run_id.to_hex(),
            generation: RESET_MS + offset,
            account_id: FIRST_ACCOUNT.to_owned(),
            model: None,
            lane: None,
            vendor: None,
            version: None,
            taken_at_ms: Some(1),
            released_at_ms: Some(2),
            limit_kind: None,
            limit_source: None,
            reset_kind: None,
            reset_at_ms: None,
        })
        .collect();
    let fixture = BusSeed::open(scratch.path()).expect("fixture");
    fixture.put_model_pool_bindings(&bindings).expect("seeded bindings");
    let last = lease(pool.acquire_for_dispatch(&capped).expect("last binding"));
    pool.release(&last).expect("release");
    assert!(matches!(
        pool.acquire_for_dispatch(&capped),
        Err(Error::AgentRun { reason: AgentRunError::PoolBindingCapExceeded { bindings, .. } })
            if bindings == u64::from(MAX_POOL_BINDINGS_PER_RUN)
    ));
    assert!(pool.snapshot().expect("snapshot").iter().all(|account| account.running == 0));
    lease(pool.acquire_for_dispatch(&package(SECOND_RUN_ID, None, true)).expect("other run"));
}

fn durable_pool(
    registry: &AccountRegistry,
    accounts: Vec<ModelAccount>,
    clock: Arc<dyn AccountPoolClock>,
    store: Arc<SqlStore>,
) -> Result<AccountPool> {
    let (_, revision) = store.load_configured_account_registry_revision()?;
    AccountPool::new_durable_at_revision(registry, accounts, clock, store, revision)
        .map(|pool| pool.expect("current registry"))
}
