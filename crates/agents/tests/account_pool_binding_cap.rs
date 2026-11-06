use agents::{AccountPool, AccountPoolClock, ModelAccount, PoolAdmission, PoolPackage};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::AgentRunId;
use std::sync::Arc;
use store::{
    AccountRegistryMutation, MAX_POOL_BINDINGS_PER_RUN, SqlStore, open_app_sql_store,
    sql_database_path,
};

const ACCOUNT: &str = "00000000-0000-0000-0000-000000000001";
const MODEL_FAMILY: &str = "claude";
const NOW_MS: i64 = 10_000;
const CAP: usize = 2;
const RUN_ID_BYTES: usize = 16;
const CAPPED_RUN: u8 = 1;
const OTHER_RUN: u8 = 2;
const CHURN_ITERATIONS: usize = 40;
const SEEDED_GENERATION_BASE: i64 = 1_000_000;
const SEEDED_TAKEN_AT_MS: i64 = 1;
const SEEDED_RELEASED_AT_MS: i64 = 2;
const SEEDED_MODEL: &str = "claude";

struct FixedClock;

impl AccountPoolClock for FixedClock {
    fn now_ms(&self) -> Result<i64> {
        Ok(NOW_MS)
    }
}

#[derive(QueryableByName)]
struct BindingCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

struct Fixture {
    directory: tempfile::TempDir,
    pool: AccountPool,
}

fn account_id() -> AccountId {
    AccountId::try_from(ACCOUNT.to_owned()).expect("account id")
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let profile = AccountProfile {
        id: account_id(),
        tool: AccountToolKind::ClaudeCode,
        label: ACCOUNT.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: CAP,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    };
    persist_profile(store.as_ref(), &profile);
    let registry =
        AccountRegistry::new(vec![profile.clone()], Vec::new(), Vec::new()).expect("registry");
    let accounts = vec![ModelAccount {
        id: profile.id.clone(),
        credential_id: profile.id,
        tool: profile.tool,
        enabled: true,
        concurrency_cap: CAP,
        model_families: vec![MODEL_FAMILY.to_owned()],
    }];
    let pool = AccountPool::new_durable(&registry, accounts, Arc::new(FixedClock), store)
        .expect("durable pool");
    Fixture { directory, pool }
}

fn persist_profile(store: &SqlStore, profile: &AccountProfile) {
    let (_, revision) = store.load_configured_account_registry_revision().expect("empty");
    store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(profile.clone()))
        .expect("account persisted");
}

fn connection(fixture: &Fixture) -> diesel::SqliteConnection {
    let path = sql_database_path(fixture.directory.path());
    diesel::SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("database connection")
}

fn run_id(id: u8) -> AgentRunId {
    AgentRunId::from_bytes([id; RUN_ID_BYTES])
}

fn package(id: u8) -> PoolPackage {
    PoolPackage::new(run_id(id), MODEL_FAMILY.to_owned(), None, true).expect("package")
}

fn binding_count(fixture: &Fixture, id: u8) -> i64 {
    let row: BindingCount =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_bindings WHERE run_id = ?")
            .bind::<Text, _>(run_id(id).to_hex())
            .get_result(&mut connection(fixture))
            .expect("binding count");
    row.count
}

fn seed_bindings(fixture: &Fixture, id: u8, count: i64) {
    let mut connection = connection(fixture);
    for offset in 0..count {
        diesel::sql_query(
            "INSERT INTO model_pool_bindings \
             (run_id, generation, account_id, model, taken_at_ms, released_at_ms) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind::<Text, _>(run_id(id).to_hex())
        .bind::<BigInt, _>(SEEDED_GENERATION_BASE + offset)
        .bind::<Text, _>(ACCOUNT)
        .bind::<Text, _>(SEEDED_MODEL)
        .bind::<BigInt, _>(SEEDED_TAKEN_AT_MS)
        .bind::<BigInt, _>(SEEDED_RELEASED_AT_MS)
        .execute(&mut connection)
        .expect("seeded binding");
    }
}

fn acquire_and_release(fixture: &Fixture, id: u8) -> Result<()> {
    match fixture.pool.acquire_for_dispatch(&package(id))? {
        PoolAdmission::Leased(lease) => fixture.pool.release(&lease),
        PoolAdmission::Queued => Err(Error::AgentRun { reason: AgentRunError::Capacity }),
    }
}

fn cap() -> i64 {
    i64::from(MAX_POOL_BINDINGS_PER_RUN)
}

#[test]
fn each_real_acquisition_records_exactly_one_binding() {
    let fixture = fixture();
    let mut iterations = 0_usize;
    for _ in 0..CHURN_ITERATIONS {
        acquire_and_release(&fixture, CAPPED_RUN).expect("acquisition");
        iterations += 1;
    }
    assert_eq!(iterations, CHURN_ITERATIONS);
    assert!(iterations > 0);
    let recorded = binding_count(&fixture, CAPPED_RUN);
    assert_eq!(recorded, i64::try_from(iterations).expect("iteration count"));
    assert!(recorded < cap());
}

#[test]
fn run_at_the_binding_cap_is_refused_with_a_typed_error() {
    let fixture = fixture();
    seed_bindings(&fixture, CAPPED_RUN, cap() - 1);
    assert_eq!(binding_count(&fixture, CAPPED_RUN), cap() - 1);
    acquire_and_release(&fixture, CAPPED_RUN).expect("acquisition below the cap");
    assert_eq!(binding_count(&fixture, CAPPED_RUN), cap());
    let refused = acquire_and_release(&fixture, CAPPED_RUN);
    assert!(matches!(
        refused,
        Err(Error::AgentRun { reason: AgentRunError::PoolBindingCapExceeded { bindings, .. } })
            if bindings == u64::from(MAX_POOL_BINDINGS_PER_RUN)
    ));
    assert_eq!(binding_count(&fixture, CAPPED_RUN), cap());
}

#[test]
fn refused_acquisition_holds_no_lease_and_other_runs_still_admit() {
    let fixture = fixture();
    seed_bindings(&fixture, CAPPED_RUN, cap());
    assert_eq!(binding_count(&fixture, CAPPED_RUN), cap());
    assert!(acquire_and_release(&fixture, CAPPED_RUN).is_err());
    let snapshot = fixture.pool.snapshot().expect("snapshot");
    assert!(!snapshot.is_empty());
    assert!(snapshot.iter().all(|account| account.running == 0));
    acquire_and_release(&fixture, OTHER_RUN).expect("unrelated run admits");
    assert_eq!(binding_count(&fixture, OTHER_RUN), 1);
    assert_eq!(binding_count(&fixture, CAPPED_RUN), cap());
}
