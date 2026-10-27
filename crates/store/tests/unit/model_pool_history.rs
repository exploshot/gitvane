use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_errors::Error;
use shared_types::agent_runtime::AgentRunId;

use crate::sql::model_pool_history::outcome_steps;

const RUN_SEED: u8 = 61;

#[test]
fn locked_outcome_steps_query_reports_store_busy() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = crate::open_app_sql_store(directory.path()).expect("sql store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime.block_on(store.close()).expect("close sql store");
    drop(store);
    let path = crate::sql_database_path(directory.path());
    let mut writer = SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("writer connection");
    writer
        .batch_execute("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE")
        .expect("exclusive writer");
    let mut reader = SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("reader connection");
    reader.batch_execute("PRAGMA busy_timeout = 0").expect("reader timeout");
    let error = outcome_steps(&mut reader, 0, AgentRunId::from_bytes([RUN_SEED; 16]), 0, 0, 0)
        .expect_err("exclusive writer must block history reads");
    assert!(matches!(error, Error::StoreBusy { .. }));
    assert_eq!(error.code(), "store_busy");
    writer.batch_execute("COMMIT").expect("writer release");
}
