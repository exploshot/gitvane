use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};
use crate::sql_support::{
    BASE_TIMESTAMP, open_store, provider_account, pull_request, scratch, seed_chain, seeded_oid,
};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, PULL_REQUEST_REFRESH_FACTS, PULL_REQUESTS};
use store::{ConflictRetrySchedule, DURABLE_ENGINE_FILE_NAME, SqlStore};

const BEFORE_REFRESH_FACTS_CONFLICT_ATTEMPTS_FORMAT: u32 = 21;
const STORED_ATTEMPTS: u32 = 4;
const STORED_ATTEMPTS_BYTES: usize = 1;

async fn current_store_path() -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = scratch();
    {
        let store: SqlStore = open_store(directory.path());
        let head = seeded_oid("aa");
        seed_chain(&store, &head).await;
        let mut waiting = pull_request(&head);
        waiting.facts.conflict_attempt_head_oid = Some(head);
        waiting.facts.conflict_retry_after = Some(BASE_TIMESTAMP);
        waiting.facts.conflict_attempts = STORED_ATTEMPTS;
        store.upsert_pull_request(waiting).await.expect("pull request waits");
        assert_eq!(
            store.next_conflict_retry_after(provider_account().id).await.expect("schedule"),
            Some(ConflictRetrySchedule { deadline: BASE_TIMESTAMP, attempts: STORED_ATTEMPTS }),
        );
    }
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    (directory, path)
}

fn without_attempts(records: &[RawRecord]) -> Vec<RawRecord> {
    records
        .iter()
        .map(|(key, value)| (key.clone(), value[..value.len() - STORED_ATTEMPTS_BYTES].to_vec()))
        .collect()
}

#[tokio::test]
async fn format_twentyone_refresh_facts_take_the_conflict_attempts_of_their_pull_request() {
    let (current_directory, current_path) = current_store_path().await;
    let current = records_with_prefix(&current_path, PULL_REQUEST_REFRESH_FACTS.prefix().bytes);
    assert_eq!(current.len(), 1);
    let directory = scratch();
    let path = directory.path().join("engine.redb");
    let mut legacy = records_with_prefix(&current_path, PULL_REQUESTS.prefix().bytes);
    legacy.extend(without_attempts(&current));
    legacy_engine(&path, BEFORE_REFRESH_FACTS_CONFLICT_ATTEMPTS_FORMAT, &legacy);

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    assert_eq!(records_with_prefix(&path, PULL_REQUEST_REFRESH_FACTS.prefix().bytes), current);
    drop(current_directory);
}
