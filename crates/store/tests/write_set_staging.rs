use shared_errors::Error;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, PROBE_SYNCED, PROVIDER_ACCOUNTS, RecordKey, WriteSet,
};
use store::{ProviderRepositoryRecord, stage_provider_repository_for_test};

use crate::sql_support::{provider_account, provider_repository, scratch};

const STAGED_VALUE: &str = "staged";
const SIBLING_KEY: &str = "sibling";
const PREFIX_KEY: &str = "prefix";
const NESTED_KEY: &str = "nested";

fn key(name: &str) -> RecordKey {
    RecordKey::new().text(name)
}

fn value() -> String {
    STAGED_VALUE.to_owned()
}

#[test]
fn an_empty_set_stages_nothing() {
    let writes = WriteSet::new();
    assert!(!writes.stages_put(&PROBE_SYNCED, &key(PREFIX_KEY)));
    assert!(!writes.stages_delete(&PROBE_SYNCED, &key(PREFIX_KEY)));
}

#[test]
fn a_put_is_staged_as_a_put_only() {
    let mut writes = WriteSet::new();
    writes.put(&PROBE_SYNCED, &key(PREFIX_KEY), &value()).expect("stage put");
    assert!(writes.stages_put(&PROBE_SYNCED, &key(PREFIX_KEY)));
    assert!(!writes.stages_delete(&PROBE_SYNCED, &key(PREFIX_KEY)));
    assert!(!writes.stages_put(&PROBE_SYNCED, &key(SIBLING_KEY)));
}

#[test]
fn a_delete_is_staged_as_a_delete_only() {
    let mut writes = WriteSet::new();
    writes.delete(&PROBE_SYNCED, &key(PREFIX_KEY)).expect("stage delete");
    assert!(!writes.stages_put(&PROBE_SYNCED, &key(PREFIX_KEY)));
    assert!(writes.stages_delete(&PROBE_SYNCED, &key(PREFIX_KEY)));
    assert!(!writes.stages_delete(&PROBE_SYNCED, &key(SIBLING_KEY)));
}

#[test]
fn a_delete_after_a_put_wins() {
    let mut writes = WriteSet::new();
    writes.put(&PROBE_SYNCED, &key(PREFIX_KEY), &value()).expect("stage put");
    writes.delete(&PROBE_SYNCED, &key(PREFIX_KEY)).expect("stage delete");
    assert!(!writes.stages_put(&PROBE_SYNCED, &key(PREFIX_KEY)));
    assert!(writes.stages_delete(&PROBE_SYNCED, &key(PREFIX_KEY)));
}

#[test]
fn a_put_after_a_delete_wins() {
    let mut writes = WriteSet::new();
    writes.delete(&PROBE_SYNCED, &key(PREFIX_KEY)).expect("stage delete");
    writes.put(&PROBE_SYNCED, &key(PREFIX_KEY), &value()).expect("stage put");
    assert!(writes.stages_put(&PROBE_SYNCED, &key(PREFIX_KEY)));
    assert!(!writes.stages_delete(&PROBE_SYNCED, &key(PREFIX_KEY)));
}

#[test]
fn a_prefix_delete_after_a_put_removes_the_staged_put() {
    let nested = RecordKey::new().text(PREFIX_KEY).text(NESTED_KEY);
    let mut writes = WriteSet::new();
    writes.put(&PROBE_SYNCED, &nested, &value()).expect("stage put");
    writes.delete_prefix(&PROBE_SYNCED, &key(PREFIX_KEY)).expect("stage prefix delete");
    assert!(!writes.stages_put(&PROBE_SYNCED, &nested));
    assert!(writes.stages_delete(&PROBE_SYNCED, &nested));
    assert!(!writes.stages_delete(&PROBE_SYNCED, &key(SIBLING_KEY)));
}

#[test]
fn a_put_after_a_prefix_delete_is_staged() {
    let nested = RecordKey::new().text(PREFIX_KEY).text(NESTED_KEY);
    let mut writes = WriteSet::new();
    writes.delete_prefix(&PROBE_SYNCED, &key(PREFIX_KEY)).expect("stage prefix delete");
    writes.put(&PROBE_SYNCED, &nested, &value()).expect("stage put");
    assert!(writes.stages_put(&PROBE_SYNCED, &nested));
    assert!(!writes.stages_delete(&PROBE_SYNCED, &nested));
}

fn seeded_account_engine(directory: &tempfile::TempDir) -> Engine {
    let engine = Engine::open(&directory.path().join("account.redb"), DEFAULT_COMMIT_LIMITS)
        .expect("engine");
    let account = provider_account();
    let mut seed = WriteSet::new();
    seed.put(&PROVIDER_ACCOUNTS, &key(account.id.as_str()), &account).expect("stage account");
    engine.submit(seed).expect("submit").wait().expect("commit");
    engine
}

fn stage_repository(
    engine: &Engine,
    repository: &ProviderRepositoryRecord,
    account_deleted: bool,
) -> Result<(), Error> {
    let snapshot = engine.snapshot().expect("snapshot");
    let mut writes = WriteSet::new();
    if account_deleted {
        writes
            .delete(&PROVIDER_ACCOUNTS, &key(repository.provider_account_id.as_str()))
            .expect("stage account delete");
    }
    stage_provider_repository_for_test(&snapshot, &mut writes, repository)
}

#[test]
fn a_repository_of_a_recorded_account_stages() {
    let directory = scratch();
    let engine = seeded_account_engine(&directory);
    stage_repository(&engine, &provider_repository(), false).expect("recorded account accepted");
}

#[test]
fn a_repository_of_an_account_deleted_in_the_same_write_set_is_rejected() {
    let directory = scratch();
    let engine = seeded_account_engine(&directory);
    let outcome = stage_repository(&engine, &provider_repository(), true);
    assert!(matches!(outcome, Err(Error::RecordNotFound { .. })), "{outcome:?}");
}
