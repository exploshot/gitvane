use crate::sql_support::scratch;
use redb::{Database, TableDefinition};
use store::engine::{
    AGENT_RUNS, DEFAULT_COMMIT_LIMITS, Engine, FLOW_EXECUTIONS, MigrationBackup, RecordKey,
};
use store::{DURABLE_ENGINE_FILE_NAME, open_app_sql_store};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 21;
const STORED_VALUE_FORMAT: u8 = 1;
const REPOSITORY: &str = "/repository/.git";
const ABSENT: Option<String> = None;
const NO_TIME: Option<i64> = None;

fn record(value: &impl serde::Serialize) -> Vec<u8> {
    let payload = postcard::to_allocvec(value).expect("payload");
    [1_u64.to_be_bytes().as_slice(), &[STORED_VALUE_FORMAT], &payload].concat()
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

#[tokio::test]
async fn runs_of_earlier_flows_keep_the_pull_request_they_delivered() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    Engine::open_at(
        &path,
        DEFAULT_COMMIT_LIMITS,
        PREVIOUS_ENGINE_FORMAT,
        &[],
        MigrationBackup::Skip,
    )
    .expect("previous engine")
    .close()
    .expect("close");
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            let mut seed = |prefix: &[u8], id: &str, value: Vec<u8>| {
                let key = [prefix, RecordKey::new().text(id).as_bytes()].concat();
                table.insert(key.as_slice(), value.as_slice()).expect("seed");
            };
            for id in ["planner", "delivered", "failed"] {
                seed(AGENT_RUNS.prefix().bytes, id, run(id));
            }
            seed(FLOW_EXECUTIONS.prefix().bytes, "execution", execution());
        }
        transaction.commit().expect("raw commit");
    }
    let store = open_app_sql_store(directory.path()).expect("migrate");
    let deliveries = store.list_agent_run_deliveries(REPOSITORY.to_owned()).await.expect("list");
    let kept: Vec<_> = deliveries
        .iter()
        .map(|kept| (kept.run_id.as_str(), kept.local_pull_request_id.as_str()))
        .collect();
    assert_eq!(kept, [("delivered", "local-one")]);
    assert_eq!((deliveries[0].delivered_at_ms, deliveries[0].commits.is_none()), (20, true));
}
