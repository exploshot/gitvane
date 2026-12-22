use crate::sql_support::scratch;
use redb::{Database, ReadableDatabase, TableDefinition};
use shared_types::RepositorySettings;
use shared_types::repository_settings::{FetchOverrides, GitOverrides, PullRequestOverrides};
use std::path::Path;
use store::engine::{
    AGENT_RUNS, AGENT_TOOL_CALLS, DEFAULT_COMMIT_LIMITS, DURABLE_ACCOUNT_REGISTRY, Engine,
    FLOW_EXECUTIONS, KeyspacePrefix, MigrationBackup, REPOSITORY_SETTINGS, RecordKey,
    stored_engine_format,
};
use store::{DURABLE_ENGINE_FILE_NAME, open_app_sql_store};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 21;
const UPGRADED_ENGINE_FORMAT: u32 = 22;
const STORED_VALUE_FORMAT: u8 = 1;
const SANDBOX_VALUE_FORMAT: u8 = 2;
const REPOSITORY: &str = "/repository/.git";
const ABSENT: Option<String> = None;
const NO_TIME: Option<i64> = None;

fn record(value: &impl serde::Serialize) -> Vec<u8> {
    formatted_record(STORED_VALUE_FORMAT, value)
}

fn formatted_record(format: u8, value: &impl serde::Serialize) -> Vec<u8> {
    let payload = postcard::to_allocvec(value).expect("payload");
    [1_u64.to_be_bytes().as_slice(), &[format], &payload].concat()
}

fn run(id: &str) -> Vec<u8> {
    record(&(
        (id, "group", REPOSITORY, ABSENT, ABSENT, ABSENT, "\"author\"", "author", "\"completed\""),
        ("\"microVm\"", ABSENT, 1_i64, 3_i64, ABSENT, NO_TIME, ABSENT, "\"removed\"", ABSENT),
        (10_i64, 20_i64, Some(20_i64), ABSENT, ABSENT, NO_TIME, ABSENT, ABSENT, ABSENT, ABSENT),
    ))
}

fn execution() -> Vec<u8> {
    let runs = serde_json::json!([
        { "runId": "planner", "role": "planner", "localPullRequestId": null },
        { "runId": "delivered", "role": "author", "localPullRequestId": "local-one" },
        { "runId": "pruned", "role": "author", "localPullRequestId": "local-two" },
        { "runId": "failed", "role": "author", "localPullRequestId": null },
    ]);
    let execution = serde_json::json!({ "id": "execution", "nodes": [{ "runs": runs }] });
    record(&("execution", "flow", 1_i64, 1_u64, execution.to_string()))
}

fn key(prefix: KeyspacePrefix, id: &str) -> Vec<u8> {
    [prefix.bytes, RecordKey::new().text(id).as_bytes()].concat()
}

fn seed_previous_engine(path: &Path, records: &[(Vec<u8>, Vec<u8>)]) {
    Engine::open_at(
        path,
        DEFAULT_COMMIT_LIMITS,
        PREVIOUS_ENGINE_FORMAT,
        &[],
        MigrationBackup::Skip,
    )
    .expect("previous engine")
    .close()
    .expect("close");
    let database = Database::create(path).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        for (key, value) in records {
            table.insert(key.as_slice(), value.as_slice()).expect("seed");
        }
    }
    transaction.commit().expect("raw commit");
}

#[test]
fn tool_calls_and_accounts_stay_unchanged_and_older_versions_are_locked_out() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    let records = [AGENT_TOOL_CALLS.prefix(), DURABLE_ACCOUNT_REGISTRY.prefix()]
        .map(|prefix| (key(prefix, "kept"), record(&"kept")));
    seed_previous_engine(&path, &records);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");
    let format = stored_engine_format(&path).expect("format").expect("stored format");
    assert!(format >= UPGRADED_ENGINE_FORMAT);
    let database = Database::open(&path).expect("raw reopen");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    for (key, value) in &records {
        let stored = table.get(key.as_slice()).expect("get").expect("record");
        assert_eq!(stored.value(), value.as_slice());
    }
}

#[tokio::test]
async fn runs_of_earlier_flows_keep_the_pull_request_they_delivered() {
    let directory = scratch();
    let mut records = ["planner", "delivered", "failed"]
        .map(|id| (key(AGENT_RUNS.prefix(), id), run(id)))
        .to_vec();
    records.push((key(FLOW_EXECUTIONS.prefix(), "execution"), execution()));
    seed_previous_engine(&directory.path().join(DURABLE_ENGINE_FILE_NAME), &records);
    let store = open_app_sql_store(directory.path()).expect("migrate");
    let deliveries = store.list_agent_run_deliveries(REPOSITORY.to_owned()).await.expect("list");
    let runs = vec!["delivered".to_owned()];
    assert!(!store.any_run_spending(runs).await.expect("spending starts empty"));
    let kept: Vec<_> = deliveries
        .iter()
        .map(|kept| (kept.run_id.as_str(), kept.local_pull_request_id.as_str()))
        .collect();
    assert_eq!(kept, [("delivered", "local-one")]);
    assert_eq!((deliveries[0].delivered_at_ms, deliveries[0].commits.is_none()), (20, true));
}

#[test]
fn repository_settings_lose_the_sandbox_choice_and_keep_the_rest() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    let absent: Option<bool> = None;
    let stored = (Some(false), Some(true), Some(false), absent, Some(true));
    let old = formatted_record(SANDBOX_VALUE_FORMAT, &stored);
    seed_previous_engine(&path, &[(key(REPOSITORY_SETTINGS.prefix(), REPOSITORY), old)]);
    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    let kept = engine
        .snapshot()
        .expect("snapshot")
        .get(&REPOSITORY_SETTINGS, &RecordKey::new().text(REPOSITORY))
        .expect("read")
        .expect("record");
    let expected = RepositorySettings {
        structural_merge_enabled: Some(false),
        pull_requests: PullRequestOverrides { automatic_sync: Some(false) },
        git: GitOverrides { fetch: FetchOverrides { prune: None, tags: Some(true) } },
    };
    assert_eq!(kept.value, expected);
}
